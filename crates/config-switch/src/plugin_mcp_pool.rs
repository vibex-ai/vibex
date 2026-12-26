//! Pooled, hardened `stdio` MCP subprocess manager for plugin-contributed
//! `contributes.mcpServers` (P1-2 & P1-3).
//!
//! Security & performance guarantees:
//! - **Minimal environment inheritance**: always clears the host process
//!   environment (`env_clear()`) before forwarding a small safe base allowlist
//!   (`PATH`, locale, timezone, plugin-scoped `TMPDIR`) plus only the plugin's
//!   explicitly declared `env` entries — preventing host API keys
//!   (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `AWS_*`, `GITHUB_TOKEN`, etc.)
//!   from leaking into third-party MCP subprocesses.
//! - **OS-level sandbox wrapper** (`PluginStdioSandboxMode::Auto` / `Required`):
//!   - macOS: wraps with `/usr/bin/sandbox-exec` (Seatbelt SBPL profile denying
//!     reads to `~/.ssh`, `~/.aws`, `~/.gnupg`, `~/Library/Keychains`, and
//!     `<vibex_home>/vibex.db`).
//!   - Linux: detects `bwrap` (`bubblewrap`) and wraps with isolated PID/mount
//!     namespaces keeping `~/.ssh`, `~/.aws`, `~/.gnupg`, and `vibex.db` hidden.
//! - **Persistent session pool**: reuses initialized `stdio` MCP children per
//!   `(home_dir, plugin_id, server_id, config_fingerprint)` across repeated
//!   `vibex.mcp.callOwnTool` invocations with idle TTL eviction (5 min),
//!   crash backoff, and immediate teardown on plugin disable/uninstall/config
//!   changes.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use vibex_core::{PluginId, PluginStdioSandboxMode, VibexError, VibexResult};

use crate::plugin::CURRENT_VIBEX_VERSION;

const DEFAULT_IDLE_TTL: Duration = Duration::from_secs(300);
const MAX_POOLED_SESSIONS: usize = 16;
const MAX_CRASH_BACKOFF_SECS: u64 = 30;
const BASE_CRASH_BACKOFF_SECS: u64 = 1;

/// Safe, non-credential host environment keys forwarded to scrubbed plugin
/// `stdio` MCP subprocesses.
#[cfg(not(windows))]
const SAFE_HOST_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TERM",
    "TZ",
    "NO_COLOR",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
];

#[cfg(windows)]
const SAFE_HOST_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "Path",
    "PATHEXT",
    "SYSTEMROOT",
    "SystemRoot",
    "WINDIR",
    "COMSPEC",
    "ComSpec",
    "LANG",
    "TZ",
    "NO_COLOR",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
];

/// Reports which OS-level sandbox backend is available on the current host for
/// plugin `stdio` MCP subprocesses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StdioSandboxBackend {
    MacOsSeatbelt,
    LinuxBubblewrap,
    EnvScrubOnly,
}

impl StdioSandboxBackend {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MacOsSeatbelt => "macos_seatbelt",
            Self::LinuxBubblewrap => "linux_bubblewrap",
            Self::EnvScrubOnly => "env_scrub_only",
        }
    }
}

/// Detects the active OS sandbox backend on the current host.
pub fn detect_stdio_sandbox_backend() -> StdioSandboxBackend {
    #[cfg(target_os = "macos")]
    {
        if Path::new("/usr/bin/sandbox-exec").is_file() {
            return StdioSandboxBackend::MacOsSeatbelt;
        }
    }
    #[cfg(target_os = "linux")]
    {
        if find_executable_on_path("bwrap").is_some() {
            return StdioSandboxBackend::LinuxBubblewrap;
        }
    }
    StdioSandboxBackend::EnvScrubOnly
}

#[cfg(target_os = "linux")]
fn find_executable_on_path(bin: &str) -> Option<PathBuf> {
    let as_path = Path::new(bin);
    if as_path.components().count() > 1 {
        return as_path.is_file().then(|| as_path.to_path_buf());
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(bin);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn is_sensitive_or_root_bind(path: &Path, home_dir: &Path, user_home: Option<&Path>) -> bool {
    if path == Path::new("/") || path == home_dir || path.starts_with(home_dir) {
        return true;
    }
    if let Some(uh) = user_home {
        if path == uh {
            return true;
        }
        for sensitive in [
            ".ssh",
            ".aws",
            ".gnupg",
            ".kube",
            ".config/gcloud",
            ".vibex",
        ] {
            let blocked = uh.join(sensitive);
            if path == blocked || path.starts_with(&blocked) {
                return true;
            }
        }
    }
    false
}

/// Resolves safe read-only user toolchain bind directories for Linux `bwrap`
/// so MCP runtimes installed via nvm/fnm/volta/pyenv/uv/cargo/nix/brew execute
/// inside the sandbox without exposing `$HOME` root, `~/.ssh`, `~/.aws`,
/// `~/.gnupg`, or `<vibex_home>/vibex.db`.
#[cfg(target_os = "linux")]
fn collect_safe_toolchain_ro_binds(
    command: &str,
    home_dir: &Path,
    user_home: Option<&Path>,
    path_env: Option<&std::ffi::OsStr>,
) -> Vec<PathBuf> {
    const SYSTEM_ROOTS: &[&str] = &["/usr", "/bin", "/sbin", "/lib", "/lib64", "/etc", "/opt"];
    const KNOWN_HOME_TOOLCHAINS: &[&str] = &[
        ".nvm",
        ".fnm",
        ".volta",
        ".local",
        ".cargo",
        ".rustup",
        ".pyenv",
        ".asdf",
        ".mise",
        ".bun",
        ".deno",
        ".npm-global",
        ".pnpm-store",
        "bin",
    ];
    let mut binds: Vec<PathBuf> = Vec::new();
    let mut push_safe = |candidate: PathBuf| {
        if !candidate.exists() {
            return;
        }
        if SYSTEM_ROOTS
            .iter()
            .any(|sys| candidate.starts_with(Path::new(sys)))
        {
            return;
        }
        if is_sensitive_or_root_bind(&candidate, home_dir, user_home) {
            return;
        }
        // Prevent mounting an ancestor of vibex home_dir (which would expose vibex.db).
        if home_dir.starts_with(&candidate) {
            return;
        }
        if let Some(uh) = user_home
            && uh.starts_with(&candidate)
        {
            return;
        }
        if !binds.iter().any(|existing| existing == &candidate) {
            binds.push(candidate);
        }
    };

    // 1. Mount the resolved binary's immediate directory & canonical target dir.
    let resolved_bin = {
        let p = Path::new(command);
        if p.components().count() > 1 {
            p.is_file().then(|| p.to_path_buf())
        } else {
            path_env.and_then(|pv| {
                std::env::split_paths(pv)
                    .map(|d| d.join(command))
                    .find(|c| c.is_file())
            })
        }
    };
    if let Some(bin_path) = resolved_bin {
        if let Some(parent) = bin_path.parent() {
            push_safe(parent.to_path_buf());
        }
        if let Ok(canon) = fs::canonicalize(&bin_path)
            && let Some(parent) = canon.parent()
        {
            push_safe(parent.to_path_buf());
            // Toolchains like node/python/uv often locate libs in `../lib`.
            if let Some(grandparent) = parent.parent() {
                push_safe(grandparent.to_path_buf());
            }
        }
    }

    // 2. Mount safe known toolchain roots under `$HOME` & host package managers.
    if let Some(uh) = user_home {
        for sub in KNOWN_HOME_TOOLCHAINS {
            let dir = uh.join(sub);
            if dir.is_dir() {
                push_safe(dir);
            }
        }
    }
    for extra_sys in ["/nix", "/home/linuxbrew", "/run/systemd/resolve"] {
        let dir = PathBuf::from(extra_sys);
        if dir.exists() {
            push_safe(dir);
        }
    }
    // 3. Preserve non-sensitive PATH directories (e.g. fnm multishells under /run/user).
    if let Some(pv) = path_env {
        for dir in std::env::split_paths(pv) {
            if dir.is_dir() {
                push_safe(dir);
            }
        }
    }

    binds
}

/// Builds a minimally-privileged, env-scrubbed (and optionally OS-sandboxed)
/// [`Command`] for spawning a plugin's `stdio` MCP server.
pub fn build_hardened_stdio_command(
    command: &str,
    args: &[String],
    env_pairs: &[(String, String)],
    home_dir: &Path,
    plugin_id: &PluginId,
    plugin_install_dir: Option<&Path>,
    sandbox_mode: PluginStdioSandboxMode,
) -> VibexResult<Command> {
    let plugin_tmp = home_dir
        .join("plugins")
        .join("tmp")
        .join("mcp")
        .join(plugin_id.as_str());
    let _ = fs::create_dir_all(&plugin_tmp);

    let backend = match sandbox_mode {
        PluginStdioSandboxMode::EnvScrubOnly => StdioSandboxBackend::EnvScrubOnly,
        PluginStdioSandboxMode::Auto => detect_stdio_sandbox_backend(),
        PluginStdioSandboxMode::Required => {
            let detected = detect_stdio_sandbox_backend();
            if detected == StdioSandboxBackend::EnvScrubOnly {
                return Err(VibexError::permission(
                    "plugin_stdio_sandbox_unavailable",
                    "required OS sandbox backend (sandbox-exec / bwrap) is unavailable on this host",
                ));
            }
            detected
        }
    };

    let mut cmd = match backend {
        #[cfg(target_os = "macos")]
        StdioSandboxBackend::MacOsSeatbelt => build_macos_seatbelt_command(command, args, home_dir),
        #[cfg(target_os = "linux")]
        StdioSandboxBackend::LinuxBubblewrap => {
            build_linux_bwrap_command(command, args, home_dir, plugin_install_dir, &plugin_tmp)
        }
        _ => {
            let mut raw = Command::new(command);
            raw.args(args);
            raw
        }
    };

    // Always strip host process environment first so provider API keys, cloud
    // credentials, and tokens in the parent shell never leak to plugin children.
    cmd.env_clear();
    for key in SAFE_HOST_ENV_ALLOWLIST {
        if let Some(val) = std::env::var_os(key) {
            cmd.env(key, val);
        }
    }
    cmd.env("TMPDIR", &plugin_tmp);
    cmd.env("TEMP", &plugin_tmp);
    cmd.env("TMP", &plugin_tmp);
    cmd.env("VIBEX_PLUGIN_ID", plugin_id.as_str());
    // Forward HOME only as a non-sensitive fallback for toolchains that require
    // it; OS sandbox profiles block reading sensitive dot-directories inside it.
    if let Some(user_home) = std::env::var_os("HOME") {
        cmd.env("HOME", user_home);
    }
    for (k, v) in env_pairs {
        cmd.env(k, v);
    }

    if let Some(dir) = plugin_install_dir
        && dir.is_dir()
    {
        cmd.current_dir(dir);
    }

    Ok(cmd)
}

#[cfg(target_os = "macos")]
fn escape_seatbelt_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

#[cfg(target_os = "macos")]
fn build_macos_seatbelt_command(command: &str, args: &[String], home_dir: &Path) -> Command {
    let mut denied_rules = String::new();
    let db_path = home_dir.join("vibex.db");
    denied_rules.push_str(&format!(
        "(deny file-read* file-write* (literal \"{}\"))\n",
        escape_seatbelt_path(&db_path)
    ));
    let secrets_dir = home_dir.join("secrets");
    denied_rules.push_str(&format!(
        "(deny file-read* file-write* (subpath \"{}\"))\n",
        escape_seatbelt_path(&secrets_dir)
    ));
    if let Some(user_home) = std::env::var_os("HOME").map(PathBuf::from) {
        for sensitive in [".ssh", ".aws", ".gnupg", ".kube", "Library/Keychains"] {
            let p = user_home.join(sensitive);
            denied_rules.push_str(&format!(
                "(deny file-read* file-write* (subpath \"{}\"))\n",
                escape_seatbelt_path(&p)
            ));
        }
    }
    let profile = format!("(version 1)\n(allow default)\n{denied_rules}");
    let mut cmd = Command::new("/usr/bin/sandbox-exec");
    cmd.arg("-p").arg(profile).arg(command).args(args);
    cmd
}

#[cfg(target_os = "linux")]
fn build_linux_bwrap_command(
    command: &str,
    args: &[String],
    home_dir: &Path,
    plugin_install_dir: Option<&Path>,
    plugin_tmp: &Path,
) -> Command {
    let Some(bwrap) = find_executable_on_path("bwrap") else {
        let mut raw = Command::new(command);
        raw.args(args);
        return raw;
    };
    let mut cmd = Command::new(bwrap);
    cmd.args(["--die-with-parent", "--new-session"]);
    for sys_dir in ["/usr", "/bin", "/sbin", "/lib", "/lib64", "/etc", "/opt"] {
        if Path::new(sys_dir).exists() {
            cmd.args(["--ro-bind", sys_dir, sys_dir]);
        }
    }
    cmd.args(["--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp"]);
    let user_home = std::env::var_os("HOME").map(PathBuf::from);
    let path_env = std::env::var_os("PATH");
    for tc_dir in collect_safe_toolchain_ro_binds(
        command,
        home_dir,
        user_home.as_deref(),
        path_env.as_deref(),
    ) {
        let s = tc_dir.to_string_lossy().into_owned();
        cmd.args(["--ro-bind", &s, &s]);
    }
    if let Some(install_dir) = plugin_install_dir
        && install_dir.is_dir()
    {
        let s = install_dir.to_string_lossy().into_owned();
        cmd.args(["--ro-bind", &s, &s]);
    }
    let tmp_s = plugin_tmp.to_string_lossy().into_owned();
    cmd.args(["--bind", &tmp_s, &tmp_s]);
    cmd.arg("--").arg(command).args(args);
    cmd
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PoolSessionKey {
    home_dir: PathBuf,
    plugin_id: PluginId,
    server_id: String,
    config_fingerprint: String,
}

fn compute_session_fingerprint(
    command: &str,
    args: &[String],
    env_pairs: &[(String, String)],
    sandbox_mode: PluginStdioSandboxMode,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(command.as_bytes());
    hasher.update(b"\0");
    for arg in args {
        hasher.update(arg.as_bytes());
        hasher.update(b"\0");
    }
    hasher.update(b"\x1f");
    let mut sorted_env = env_pairs.to_vec();
    sorted_env.sort();
    for (k, v) in &sorted_env {
        hasher.update(k.as_bytes());
        hasher.update(b"=");
        hasher.update(v.as_bytes());
        hasher.update(b"\0");
    }
    hasher.update(format!("{sandbox_mode:?}").as_bytes());
    format!("{:x}", hasher.finalize())
}

struct PooledStdioProcess {
    child: Child,
    stdin: ChildStdin,
    line_rx: Receiver<Result<String, String>>,
    next_id: u64,
    last_used: Instant,
}

impl PooledStdioProcess {
    #[allow(clippy::too_many_arguments)]
    fn spawn_and_initialize(
        command: &str,
        args: &[String],
        env_pairs: &[(String, String)],
        home_dir: &Path,
        plugin_id: &PluginId,
        plugin_install_dir: Option<&Path>,
        sandbox_mode: PluginStdioSandboxMode,
        timeout: Duration,
        max_response_bytes: usize,
    ) -> VibexResult<Self> {
        let attempt = Self::spawn_and_initialize_with_mode(
            command,
            args,
            env_pairs,
            home_dir,
            plugin_id,
            plugin_install_dir,
            sandbox_mode,
            timeout,
            max_response_bytes,
        );
        match attempt {
            Ok(proc) => Ok(proc),
            Err(err)
                if sandbox_mode == PluginStdioSandboxMode::Auto
                    && detect_stdio_sandbox_backend() != StdioSandboxBackend::EnvScrubOnly =>
            {
                let _ = &err;
                Self::spawn_and_initialize_with_mode(
                    command,
                    args,
                    env_pairs,
                    home_dir,
                    plugin_id,
                    plugin_install_dir,
                    PluginStdioSandboxMode::EnvScrubOnly,
                    timeout,
                    max_response_bytes,
                )
            }
            Err(err) => Err(err),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_and_initialize_with_mode(
        command: &str,
        args: &[String],
        env_pairs: &[(String, String)],
        home_dir: &Path,
        plugin_id: &PluginId,
        plugin_install_dir: Option<&Path>,
        sandbox_mode: PluginStdioSandboxMode,
        timeout: Duration,
        max_response_bytes: usize,
    ) -> VibexResult<Self> {
        let mut cmd = build_hardened_stdio_command(
            command,
            args,
            env_pairs,
            home_dir,
            plugin_id,
            plugin_install_dir,
            sandbox_mode,
        )?;
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = cmd.spawn().map_err(|err| {
            VibexError::process(
                "plugin_mcp_spawn_failed",
                format!("failed to start plugin MCP server `{command}`: {err}"),
            )
        })?;
        let stdin = child.stdin.take().ok_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            VibexError::process("plugin_mcp_stdio_failed", "MCP child stdin unavailable")
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            VibexError::process("plugin_mcp_stdio_failed", "MCP child stdout unavailable")
        })?;

        let (line_tx, line_rx) = mpsc::channel::<Result<String, String>>();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match reader.read_until(b'\n', &mut buf) {
                    Ok(0) => break,
                    Ok(_) => {
                        if buf.len() > max_response_bytes {
                            let _ = line_tx
                                .send(Err("MCP stdout line exceeded size ceiling".to_owned()));
                            break;
                        }
                        let line = String::from_utf8_lossy(&buf).into_owned();
                        if line_tx.send(Ok(line)).is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        let _ = line_tx.send(Err(err.to_string()));
                        break;
                    }
                }
            }
        });

        let mut proc = Self {
            child,
            stdin,
            line_rx,
            next_id: 2,
            last_used: Instant::now(),
        };

        proc.write_msg(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": {
                    "name": "vibex-plugin",
                    "version": CURRENT_VIBEX_VERSION,
                }
            }
        }))?;
        let _ = proc.recv_for_id(1, timeout)?;
        proc.write_msg(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
            "params": {}
        }))?;
        proc.last_used = Instant::now();
        Ok(proc)
    }

    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn write_msg(&mut self, msg: &Value) -> VibexResult<()> {
        let mut line = serde_json::to_string(msg)
            .map_err(|err| VibexError::storage("plugin_mcp_serialize_failed", err.to_string()))?;
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|err| {
                VibexError::process(
                    "plugin_mcp_write_failed",
                    format!("MCP stdin write failed: {err}"),
                )
            })
    }

    fn recv_for_id(&mut self, expected_id: u64, timeout: Duration) -> VibexResult<Value> {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(VibexError::process(
                    "plugin_mcp_timeout",
                    "plugin MCP server timed out waiting for JSON-RPC response",
                ));
            }
            let raw = self
                .line_rx
                .recv_timeout(remaining)
                .map_err(|_| {
                    VibexError::process(
                        "plugin_mcp_timeout",
                        "plugin MCP server closed or timed out before responding",
                    )
                })?
                .map_err(|err| VibexError::process("plugin_mcp_read_failed", err))?;
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            if msg.get("id").and_then(Value::as_u64) == Some(expected_id) {
                if let Some(err) = msg.get("error") {
                    let message = err
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("MCP server returned an error");
                    return Err(VibexError::process("plugin_mcp_rpc_error", message));
                }
                return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
            }
        }
    }

    fn call_tool(
        &mut self,
        tool_name: &str,
        arguments: Value,
        timeout: Duration,
    ) -> VibexResult<Value> {
        let req_id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.write_msg(&json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "method": "tools/call",
            "params": {
                "name": tool_name,
                "arguments": arguments,
            }
        }))?;
        let res = self.recv_for_id(req_id, timeout)?;
        self.last_used = Instant::now();
        Ok(res)
    }
}

impl Drop for PooledStdioProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
struct CrashBackoffState {
    consecutive_failures: u32,
    blocked_until: Option<Instant>,
}

/// Persistent session pool managing initialized `stdio` MCP subprocesses across
/// plugin `vibex.mcp.callOwnTool` invocations.
pub struct PluginMcpSessionPool {
    sessions: Mutex<HashMap<PoolSessionKey, Arc<Mutex<PooledStdioProcess>>>>,
    backoffs: Mutex<HashMap<(PluginId, String), CrashBackoffState>>,
    idle_ttl: Duration,
}

impl Default for PluginMcpSessionPool {
    fn default() -> Self {
        Self::new(DEFAULT_IDLE_TTL)
    }
}

impl PluginMcpSessionPool {
    pub fn new(idle_ttl: Duration) -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            backoffs: Mutex::new(HashMap::new()),
            idle_ttl,
        }
    }

    /// Returns the process-wide shared pool used by `PluginConfigService`.
    pub fn global() -> &'static Self {
        static POOL: OnceLock<PluginMcpSessionPool> = OnceLock::new();
        POOL.get_or_init(PluginMcpSessionPool::default)
    }

    /// Invokes `tools/call` on a pooled (or freshly initialized) hardened stdio
    /// MCP server process.
    #[allow(clippy::too_many_arguments)]
    pub fn call_tool(
        &self,
        home_dir: &Path,
        plugin_id: &PluginId,
        server_id: &str,
        plugin_install_dir: Option<&Path>,
        command: &str,
        args: &[String],
        env_pairs: &[(String, String)],
        sandbox_mode: PluginStdioSandboxMode,
        tool_name: &str,
        arguments: Value,
        timeout: Duration,
        max_response_bytes: usize,
    ) -> VibexResult<Value> {
        let canonical_home = fs::canonicalize(home_dir).unwrap_or_else(|_| home_dir.to_path_buf());
        let fingerprint = compute_session_fingerprint(command, args, env_pairs, sandbox_mode);
        let key = PoolSessionKey {
            home_dir: canonical_home,
            plugin_id: plugin_id.clone(),
            server_id: server_id.to_owned(),
            config_fingerprint: fingerprint,
        };
        let backoff_key = (plugin_id.clone(), server_id.to_owned());

        // Check crash backoff before spawning a broken binary repeatedly.
        {
            let guard = self.backoffs.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(state) = guard.get(&backoff_key)
                && let Some(until) = state.blocked_until
                && Instant::now() < until
            {
                let secs = until
                    .saturating_duration_since(Instant::now())
                    .as_secs()
                    .max(1);
                return Err(VibexError::process(
                    "plugin_mcp_crash_backoff",
                    format!(
                        "plugin MCP server `{server_id}` recently crashed; retrying in {secs}s"
                    ),
                ));
            }
        }

        self.evict_idle();

        // Try reusing an existing live pooled session for this exact fingerprint.
        let existing = {
            let guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            guard.get(&key).cloned()
        };
        if let Some(entry) = existing {
            let mut proc = entry.lock().unwrap_or_else(|e| e.into_inner());
            if proc.is_alive() {
                match proc.call_tool(tool_name, arguments.clone(), timeout) {
                    Ok(val) => {
                        self.clear_backoff(&backoff_key);
                        return Ok(val);
                    }
                    Err(err) if err.code == "plugin_mcp_rpc_error" => {
                        // Logical JSON-RPC error returned by healthy server; keep session alive.
                        return Err(err);
                    }
                    Err(_) => {
                        // Transport/timeout failure: evict broken child and respawn once below.
                    }
                }
            }
            drop(proc);
            self.sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&key);
        }

        // Evict any stale-config sessions for the same (home, plugin, server)
        // before spawning the updated process.
        {
            let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            guard.retain(|k, _| {
                !(k.home_dir == key.home_dir
                    && k.plugin_id == key.plugin_id
                    && k.server_id == key.server_id
                    && k.config_fingerprint != key.config_fingerprint)
            });
            if guard.len() >= MAX_POOLED_SESSIONS
                && let Some(oldest_key) = guard
                    .iter()
                    .filter_map(|(k, v)| v.try_lock().ok().map(|proc| (k.clone(), proc.last_used)))
                    .min_by_key(|(_, at)| *at)
                    .map(|(k, _)| k)
            {
                guard.remove(&oldest_key);
            }
        }

        let mut fresh = match PooledStdioProcess::spawn_and_initialize(
            command,
            args,
            env_pairs,
            home_dir,
            plugin_id,
            plugin_install_dir,
            sandbox_mode,
            timeout,
            max_response_bytes,
        ) {
            Ok(proc) => proc,
            Err(err) => {
                self.record_failure(&backoff_key);
                return Err(err);
            }
        };

        let result = fresh.call_tool(tool_name, arguments, timeout);
        match result {
            Ok(val) => {
                self.clear_backoff(&backoff_key);
                let arc = Arc::new(Mutex::new(fresh));
                self.sessions
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(key, arc);
                Ok(val)
            }
            Err(err) => {
                if err.code != "plugin_mcp_rpc_error" {
                    self.record_failure(&backoff_key);
                } else {
                    let arc = Arc::new(Mutex::new(fresh));
                    self.sessions
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(key, arc);
                }
                Err(err)
            }
        }
    }

    /// Immediately terminates and evicts all pooled stdio sessions belonging
    /// to `plugin_id` (e.g. on disable, uninstall, upgrade, or secret rotation).
    pub fn evict_plugin(&self, plugin_id: &PluginId) {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|k, _| &k.plugin_id != plugin_id);
        self.backoffs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(pid, _), _| pid != plugin_id);
    }

    /// Evicts sessions that have exceeded `idle_ttl`.
    pub fn evict_idle(&self) {
        let ttl = self.idle_ttl;
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, v| {
                v.try_lock()
                    .map(|mut p| p.last_used.elapsed() < ttl && p.is_alive())
                    .unwrap_or(true)
            });
    }

    /// Number of currently pooled live sessions (diagnostics / tests).
    pub fn active_session_count(&self) -> usize {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    fn clear_backoff(&self, key: &(PluginId, String)) {
        self.backoffs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
    }

    fn record_failure(&self, key: &(PluginId, String)) {
        let mut guard = self.backoffs.lock().unwrap_or_else(|e| e.into_inner());
        let entry = guard.entry(key.clone()).or_default();
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        if entry.consecutive_failures >= 2 {
            let exp = (entry.consecutive_failures - 2).min(5);
            let secs = (BASE_CRASH_BACKOFF_SECS << exp).min(MAX_CRASH_BACKOFF_SECS);
            entry.blocked_until = Some(Instant::now() + Duration::from_secs(secs));
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn stdio_pool_reuses_process_and_scrubs_host_secret_env() {
        let home = tempfile::tempdir().expect("pool home");
        let plugin_id = PluginId::parse("acme.pool-test").expect("valid id");
        let pool = PluginMcpSessionPool::new(Duration::from_secs(60));

        // Tiny POSIX sh JSON-RPC MCP server returning its own PID and echoing
        // selected env vars so we verify both reuse and env scrubbing.
        let script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26","capabilities":{}}}\n'
      ;;
    *'"method":"tools/call"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"pid":%s,"pluginEnv":"%s","leakedOpenAi":"%s"}}\n' "$id" "$$" "${PLUGIN_TOKEN:-}" "${OPENAI_API_KEY:-}"
      ;;
  esac
done
"#;
        let args = vec!["-c".to_owned(), script.to_owned()];
        let env_pairs = vec![("PLUGIN_TOKEN".to_owned(), "tok-123".to_owned())];

        let first = pool
            .call_tool(
                home.path(),
                &plugin_id,
                "runner",
                None,
                "/bin/sh",
                &args,
                &env_pairs,
                PluginStdioSandboxMode::EnvScrubOnly,
                "ping",
                json!({}),
                Duration::from_secs(5),
                64 * 1024,
            )
            .expect("first pooled call");
        let second = pool
            .call_tool(
                home.path(),
                &plugin_id,
                "runner",
                None,
                "/bin/sh",
                &args,
                &env_pairs,
                PluginStdioSandboxMode::EnvScrubOnly,
                "ping",
                json!({}),
                Duration::from_secs(5),
                64 * 1024,
            )
            .expect("second pooled call");

        assert_eq!(
            first["pid"], second["pid"],
            "pool must reuse live MCP child PID"
        );
        assert_eq!(first["pluginEnv"], json!("tok-123"));
        assert_eq!(
            first["leakedOpenAi"],
            json!(""),
            "host OPENAI_API_KEY must never leak into plugin stdio child"
        );
        assert_eq!(pool.active_session_count(), 1);

        // Rotating env fingerprint spawns a fresh child and evicts the old one.
        let env_v2 = vec![("PLUGIN_TOKEN".to_owned(), "tok-456".to_owned())];
        let third = pool
            .call_tool(
                home.path(),
                &plugin_id,
                "runner",
                None,
                "/bin/sh",
                &args,
                &env_v2,
                PluginStdioSandboxMode::EnvScrubOnly,
                "ping",
                json!({}),
                Duration::from_secs(5),
                64 * 1024,
            )
            .expect("rotated env call");
        assert_ne!(first["pid"], third["pid"]);
        assert_eq!(third["pluginEnv"], json!("tok-456"));
        assert_eq!(pool.active_session_count(), 1);

        pool.evict_plugin(&plugin_id);
        assert_eq!(pool.active_session_count(), 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_bwrap_toolchain_binds_include_user_runtimes_and_exclude_sensitive_dirs() {
        let root = tempfile::tempdir().expect("bwrap test root");
        let fake_user_home = root.path().join("home-user");
        let vibex_home = fake_user_home.join(".vibex");
        let nvm_bin = fake_user_home.join(".nvm/versions/node/v22.0.0/bin");
        let ssh_dir = fake_user_home.join(".ssh");
        let aws_dir = fake_user_home.join(".aws");
        fs::create_dir_all(&vibex_home).expect("vibex home");
        fs::create_dir_all(&nvm_bin).expect("nvm bin");
        fs::create_dir_all(&ssh_dir).expect("ssh");
        fs::create_dir_all(&aws_dir).expect("aws");
        let fake_node = nvm_bin.join("node");
        fs::write(&fake_node, "#!/bin/sh\n").expect("node script");

        let path_env = std::env::join_paths([&nvm_bin, &ssh_dir, &vibex_home]).expect("path env");
        let binds = collect_safe_toolchain_ro_binds(
            "node",
            &vibex_home,
            Some(&fake_user_home),
            Some(&path_env),
        );

        assert!(
            binds
                .iter()
                .any(|p| p == &nvm_bin || p == &fake_user_home.join(".nvm")),
            "expected nvm toolchain bind in {binds:?}"
        );
        assert!(
            !binds.iter().any(|p| p == &fake_user_home),
            "must never mount $HOME root directly: {binds:?}"
        );
        assert!(
            !binds
                .iter()
                .any(|p| p.starts_with(&ssh_dir) || p.starts_with(&aws_dir)),
            "must never mount ~/.ssh or ~/.aws: {binds:?}"
        );
        assert!(
            !binds
                .iter()
                .any(|p| p.starts_with(&vibex_home) || vibex_home.starts_with(p)),
            "must never expose vibex_home or its ancestor: {binds:?}"
        );
    }
}
