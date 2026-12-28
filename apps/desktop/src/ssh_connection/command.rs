//! Fixed-argument SSH child processes.
//!
//! Nothing here goes through a shell. Local options are discrete argv entries,
//! the destination is validated before it can look like an option, and remote
//! work is a fixed `sh -s` script supplied on stdin.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread;
use std::time::{Duration, Instant};

use vibex_core::{VibexError, VibexResult};

use super::console::hidden_command;
use super::error::{SshFailure, SshFailureKind};

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
pub const SSH_ASKPASS_HELPER_ARG: &str = "--ssh-askpass-helper";
const ASKPASS_PORT_ENV: &str = "VIBEX_SSH_ASKPASS_PORT";
const ASKPASS_TOKEN_ENV: &str = "VIBEX_SSH_ASKPASS_TOKEN";
const CONNECT_TIMEOUT_SECONDS: u32 = 10;
const ALIVE_INTERVAL_SECONDS: u32 = 15;
const ALIVE_COUNT_MAX: u32 = 3;
const MAX_SCRIPT_BYTES: usize = 256 * 1024;
pub(crate) const MAX_SSH_STDOUT_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const MAX_SSH_STDERR_BYTES: usize = 1024 * 1024;

/// Request dispatched to the desktop UI when OpenSSH invokes `SSH_ASKPASS` for
/// an encrypted key passphrase, password, or keyboard-interactive 2FA OTP.
pub struct SshAskpassRequest {
    pub prompt: String,
    pub destination: String,
    pub response: mpsc::SyncSender<Option<String>>,
}

type SshAskpassHandler = Arc<dyn Fn(SshAskpassRequest) + Send + Sync>;

static SSH_ASKPASS_HANDLER: OnceLock<Mutex<Option<SshAskpassHandler>>> = OnceLock::new();

/// Registers the desktop UI callback that prompts the user for SSH passphrases,
/// passwords, or 2FA verification codes when non-interactive key auth fails.
pub fn register_ssh_askpass_handler(handler: SshAskpassHandler) {
    let slot = SSH_ASKPASS_HANDLER.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = slot.lock() {
        *guard = Some(handler);
    }
}

fn current_ssh_askpass_handler() -> Option<SshAskpassHandler> {
    let slot = SSH_ASKPASS_HANDLER.get()?;
    slot.lock().ok().and_then(|g| g.clone())
}

/// Self-exec helper invoked by OpenSSH via `SSH_ASKPASS`. Talks over loopback
/// to the parent Vibex Desktop process with a one-time token so no secret ever
/// touches disk or command-line arguments.
pub fn run_ssh_askpass_helper_from_env(prompt: &str) -> Result<String, String> {
    let port: u16 = std::env::var(ASKPASS_PORT_ENV)
        .map_err(|_| "missing VIBEX_SSH_ASKPASS_PORT".to_string())?
        .trim()
        .parse()
        .map_err(|_| "invalid VIBEX_SSH_ASKPASS_PORT".to_string())?;
    let token = std::env::var(ASKPASS_TOKEN_ENV)
        .map_err(|_| "missing VIBEX_SSH_ASKPASS_TOKEN".to_string())?;
    run_ssh_askpass_helper_against(port, &token, prompt)
}

fn run_ssh_askpass_helper_against(port: u16, token: &str, prompt: &str) -> Result<String, String> {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .map_err(|e| format!("failed to connect to askpass bridge: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(180)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let clean_prompt = prompt.replace(['\r', '\n'], " ");
    writeln!(stream, "{token}\t{clean_prompt}")
        .map_err(|e| format!("failed to send askpass prompt: {e}"))?;
    let _ = stream.flush();
    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    reader
        .read_line(&mut status_line)
        .map_err(|e| format!("failed to read askpass reply: {e}"))?;
    let status = status_line.trim_end_matches(['\r', '\n']);
    if let Some(secret) = status.strip_prefix("OK\t") {
        Ok(secret.to_string())
    } else {
        Err("SSH authentication prompt was cancelled".to_string())
    }
}

/// Returns the private `0700` Unix `ControlPath` template used by Vibex-managed
/// SSH multiplexing (`%C` keeps socket filenames short and collision-free).
#[cfg(unix)]
pub(crate) fn managed_ssh_control_socket_template() -> Option<String> {
    use std::os::unix::fs::PermissionsExt as _;

    // Unix domain socket paths are capped at 104 bytes on macOS (`sun_path`).
    // `%C` expands to 40 hex chars, so keep the directory prefix <= 56 bytes.
    let mut candidates = Vec::new();
    if let Some(xdg) = std::env::var_os("XDG_RUNTIME_DIR")
        && !xdg.is_empty()
    {
        candidates.push(PathBuf::from(xdg).join("vx-ssh"));
    }
    if let Some(home) = std::env::var_os("HOME")
        && !home.is_empty()
    {
        candidates.push(PathBuf::from(home).join(".vibex").join("ssh"));
    }
    let uid = unsafe { libc::geteuid() };
    candidates.push(std::env::temp_dir().join(format!("vxssh-{uid}")));

    for dir in candidates {
        let dir_str = dir.to_string_lossy();
        if dir_str.len() + 44 > 98 {
            continue;
        }
        if std::fs::create_dir_all(&dir).is_err() {
            continue;
        }
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        return Some(format!("{}/%C", dir_str.trim_end_matches('/')));
    }
    None
}

/// Closes any stale Vibex-managed SSH `ControlMaster` socket for `destination`
/// (for example after system sleep/wake or a Wi-Fi/VPN switch) so the next
/// connection establishes a fresh TCP handshake immediately.
pub fn cleanup_managed_control_socket(
    program: &Path,
    destination: &SshDestination,
    config_path: Option<&Path>,
) {
    #[cfg(unix)]
    if let Some(control_path) = managed_ssh_control_socket_template()
        && let Ok(mut cmd) = SshCommand::for_destination(program, destination, config_path)
    {
        for arg in &mut cmd.args {
            if arg == "ControlPath=none" {
                *arg = OsString::from(format!("ControlPath={control_path}"));
            }
        }
        if let Some(pos) = cmd.args.iter().position(|a| a == "--") {
            cmd.args
                .splice(pos..pos, [OsString::from("-O"), OsString::from("exit")]);
        }
        let _ = cmd.run_with_timeout(Duration::from_secs(2));
    }
    #[cfg(not(unix))]
    let _ = (program, destination, config_path);
}

struct AskpassBridgeGuard {
    shutdown: Arc<AtomicBool>,
    port: u16,
    script_path: Option<PathBuf>,
}

impl Drop for AskpassBridgeGuard {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port));
        if let Some(path) = self.script_path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn ensure_askpass_launcher_script() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let base_dir = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|h| PathBuf::from(h).join(".vibex").join("ssh"))
        .unwrap_or_else(|| std::env::temp_dir().join("vibex-ssh"));
    std::fs::create_dir_all(&base_dir).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&base_dir, std::fs::Permissions::from_mode(0o700));
        let token = vibex_core::RequestId::new();
        let path = base_dir.join(format!("askpass-{}.sh", token.as_str()));
        let escaped_exe = shell_quote(&exe.to_string_lossy());
        let body = format!("#!/bin/sh\nexec {escaped_exe} {SSH_ASKPASS_HELPER_ARG} \"$1\"\n");
        std::fs::write(&path, body).ok()?;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700));
        Some(path)
    }
    #[cfg(windows)]
    {
        let token = vibex_core::RequestId::new();
        let path = base_dir.join(format!("askpass-{}.cmd", token.as_str()));
        let body = format!(
            "@echo off\r\n\"{}\" {} \"%~1\"\r\n",
            exe.display(),
            SSH_ASKPASS_HELPER_ARG
        );
        std::fs::write(&path, body).ok()?;
        Some(path)
    }
}

fn install_askpass_env_for_command(
    command: &mut Command,
    destination_label: String,
    active: bool,
) -> Option<AskpassBridgeGuard> {
    if !active {
        return None;
    }
    let handler = current_ssh_askpass_handler()?;
    let script_path = ensure_askpass_launcher_script()?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
    let port = listener.local_addr().ok()?.port();
    let token = format!(
        "{}{}",
        vibex_core::RequestId::new().as_str(),
        vibex_core::RequestId::new().as_str()
    );
    let expected_token = token.clone();
    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_flag = shutdown.clone();

    thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            if shutdown_flag.load(Ordering::SeqCst) {
                break;
            }
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut reader = BufReader::new(match stream.try_clone() {
                Ok(s) => s,
                Err(_) => continue,
            });
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() {
                continue;
            }
            let trimmed = line.trim_end_matches(['\r', '\n']);
            let Some((recv_token, prompt)) = trimmed.split_once('\t') else {
                let _ = writeln!(stream, "CANCEL");
                continue;
            };
            if recv_token != expected_token {
                let _ = writeln!(stream, "CANCEL");
                continue;
            }
            let (tx, rx) = mpsc::sync_channel(1);
            handler(SshAskpassRequest {
                prompt: prompt.to_string(),
                destination: destination_label.clone(),
                response: tx,
            });
            match rx.recv_timeout(Duration::from_secs(180)) {
                Ok(Some(secret)) => {
                    let clean_secret = secret.replace(['\r', '\n'], "");
                    let _ = writeln!(stream, "OK\t{clean_secret}");
                }
                _ => {
                    let _ = writeln!(stream, "CANCEL");
                }
            }
            let _ = stream.flush();
        }
    });

    command.env("SSH_ASKPASS", &script_path);
    command.env("SSH_ASKPASS_REQUIRE", "force");
    if std::env::var_os("DISPLAY").is_none() {
        command.env("DISPLAY", "vibex:0");
    }
    command.env(ASKPASS_PORT_ENV, port.to_string());
    command.env(ASKPASS_TOKEN_ENV, token);
    Some(AskpassBridgeGuard {
        shutdown,
        port,
        script_path: Some(script_path),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshDestination {
    pub host: String,
    pub user: Option<String>,
    pub port: u16,
}

impl SshDestination {
    pub fn validate(&self) -> VibexResult<()> {
        if !host_is_valid(&self.host) {
            return Err(invalid("host"));
        }
        if let Some(user) = &self.user
            && (user.is_empty()
                || user.len() > 64
                || user.starts_with('-')
                || user.contains('@')
                || !user.chars().all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-')
                }))
        {
            return Err(invalid("user"));
        }
        if self.port == 0 {
            return Err(invalid("port"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub stdin: Option<Vec<u8>>,
    /// Index of the first remote-script positional argument. Arguments from
    /// here on are shell-quoted before OpenSSH joins them into its remote
    /// command string.
    pub(crate) remote_arg_start: Option<usize>,
    /// When true, `run_with_timeout` will retry once with `SSH_ASKPASS` if
    /// `BatchMode=yes` fails with `SshFailureKind::Authentication` and the
    /// desktop UI has registered an askpass handler.
    pub(crate) allow_interactive_retry: bool,
    /// True on the interactive `SSH_ASKPASS` attempt itself.
    pub(crate) interactive_askpass: bool,
}

#[derive(Debug)]
pub struct SshOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl SshOutput {
    pub fn success(&self) -> bool {
        self.status.success()
    }

    pub fn stdout_lossy(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    pub fn stderr_lossy(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

impl SshCommand {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            stdin: None,
            remote_arg_start: None,
            allow_interactive_retry: false,
            interactive_askpass: false,
        }
    }

    /// Builds the common preflight command for one destination.
    pub fn for_destination(
        program: impl Into<PathBuf>,
        destination: &SshDestination,
        config_path: Option<&Path>,
    ) -> VibexResult<Self> {
        destination.validate()?;
        let mut args = Vec::new();
        if let Some(path) = config_path {
            args.push(OsString::from("-F"));
            args.push(super::config::expand_tilde_path(path).into_os_string());
        }
        for option in [
            "BatchMode=yes".to_string(),
            format!("ConnectTimeout={CONNECT_TIMEOUT_SECONDS}"),
            format!("ServerAliveInterval={ALIVE_INTERVAL_SECONDS}"),
            format!("ServerAliveCountMax={ALIVE_COUNT_MAX}"),
            "StrictHostKeyChecking=yes".to_string(),
            "ControlMaster=no".to_string(),
            "ControlPath=none".to_string(),
            "ClearAllForwardings=yes".to_string(),
        ] {
            args.push(OsString::from("-o"));
            args.push(OsString::from(option));
        }
        args.push(OsString::from("-p"));
        args.push(OsString::from(destination.port.to_string()));
        args.push(OsString::from("--"));
        let bare_host = destination
            .host
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
            .unwrap_or(&destination.host);
        let target = match &destination.user {
            Some(user) => format!("{user}@{bare_host}"),
            None => bare_host.to_string(),
        };
        args.push(OsString::from(target));
        Ok(Self {
            program: program.into(),
            args,
            stdin: None,
            remote_arg_start: None,
            allow_interactive_retry: false,
            interactive_askpass: false,
        })
    }

    /// Appends the fixed remote command. User input must go through `stdin`,
    /// never into the remote command string.
    pub fn remote_script(&mut self, script: &str) -> VibexResult<&mut Self> {
        if script.len() > MAX_SCRIPT_BYTES {
            return Err(VibexError::validation(
                "ssh_script_too_large",
                "the SSH script is too large",
            ));
        }
        if script.contains('\0') {
            return Err(VibexError::validation(
                "ssh_script_invalid",
                "the SSH script contains a NUL byte",
            ));
        }
        self.args.push(OsString::from("sh"));
        self.args.push(OsString::from("-s"));
        self.remote_arg_start = Some(self.args.len());
        self.stdin = Some(script.as_bytes().to_vec());
        Ok(self)
    }

    pub fn with_remote_script(mut self, script: &str) -> VibexResult<Self> {
        self.remote_script(script)?;
        Ok(self)
    }

    /// Opts this command into a Vibex-managed private `0700` Unix SSH
    /// `ControlMaster` directory so multi-step provisioning, home inspection,
    /// startup, pairing, and tunnel setup over slow jump-hosts/VPNs share one
    /// authenticated SSH connection instead of repeating handshakes. Also
    /// enables a single interactive `SSH_ASKPASS` retry when `BatchMode=yes`
    /// fails because a key passphrase, password, or 2FA OTP is required.
    pub fn with_managed_control_master(mut self) -> Self {
        self.allow_interactive_retry = true;
        #[cfg(unix)]
        if let Some(control_path) = managed_ssh_control_socket_template() {
            let mut has_persist = false;
            for arg in &mut self.args {
                if arg == "ControlMaster=no" {
                    *arg = OsString::from("ControlMaster=auto");
                } else if arg == "ControlPath=none" {
                    *arg = OsString::from(format!("ControlPath={control_path}"));
                } else if arg.to_string_lossy().starts_with("ControlPersist=") {
                    has_persist = true;
                }
            }
            if !has_persist && let Some(pos) = self.args.iter().position(|a| a == "-p") {
                self.args.splice(
                    pos..pos,
                    [OsString::from("-o"), OsString::from("ControlPersist=60")],
                );
                if let Some(start) = self.remote_arg_start.as_mut() {
                    *start += 2;
                }
            }
        }
        self
    }

    /// Enables a single non-TTY `SSH_ASKPASS` prompt for passphrase, password,
    /// or 2FA OTP retry when `BatchMode=yes` failed with `Permission denied`.
    pub fn enable_interactive_askpass(&mut self) {
        self.interactive_askpass = true;
        for arg in &mut self.args {
            if arg == "BatchMode=yes" {
                *arg = OsString::from("BatchMode=no");
            }
        }
        if !self
            .args
            .iter()
            .any(|a| a.to_string_lossy().starts_with("NumberOfPasswordPrompts="))
            && let Some(pos) = self.args.iter().position(|a| a == "--")
        {
            self.args.splice(
                pos..pos,
                [
                    OsString::from("-o"),
                    OsString::from("NumberOfPasswordPrompts=1"),
                ],
            );
            if let Some(start) = self.remote_arg_start.as_mut() {
                *start += 2;
            }
        }
    }

    fn destination_label(&self) -> String {
        if let Some(pos) = self.args.iter().position(|a| a == "--")
            && let Some(target) = self.args.get(pos + 1)
        {
            return target.to_string_lossy().into_owned();
        }
        "SSH host".to_string()
    }

    fn append_args(&self, command: &mut Command) {
        for (index, arg) in self.args.iter().enumerate() {
            if self.remote_arg_start.is_some_and(|start| index >= start) {
                command.arg(shell_quote(&arg.to_string_lossy()));
            } else {
                command.arg(arg);
            }
        }
    }

    pub fn run(&self) -> Result<SshOutput, SshFailure> {
        self.run_with_timeout(DEFAULT_TIMEOUT)
    }

    pub fn run_with_timeout(&self, timeout: Duration) -> Result<SshOutput, SshFailure> {
        match self.run_with_timeout_once(timeout) {
            Ok(out) => Ok(out),
            Err(err)
                if err.kind == SshFailureKind::Authentication
                    && self.allow_interactive_retry
                    && !self.interactive_askpass
                    && current_ssh_askpass_handler().is_some() =>
            {
                let mut interactive = self.clone();
                interactive.enable_interactive_askpass();
                interactive.run_with_timeout_once(timeout.max(Duration::from_secs(180)))
            }
            Err(err) => Err(err),
        }
    }

    fn run_with_timeout_once(&self, timeout: Duration) -> Result<SshOutput, SshFailure> {
        #[cfg(test)]
        let _process_guard = crate::ssh_connection::test_support::process_guard();
        let mut command = hidden_command(&self.program);
        self.append_args(&mut command);
        command.env("LC_ALL", "C");
        let _askpass_guard = install_askpass_env_for_command(
            &mut command,
            self.destination_label(),
            self.interactive_askpass,
        );
        command.stdin(if self.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        command.stdout(Stdio::piped());
        command.stderr(Stdio::piped());

        let mut child = command.spawn().map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                SshFailure::client_missing(&error.to_string())
            } else {
                SshFailure::spawn(&error.to_string())
            }
        })?;

        let stdin_thread = match &self.stdin {
            Some(input) => {
                let Some(mut stdin) = child.stdin.take() else {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(SshFailure::spawn("the SSH stdin pipe is unavailable"));
                };
                let input = input.clone();
                Some(thread::spawn(move || {
                    let _ = stdin.write_all(&input);
                }))
            }
            None => None,
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(SshFailure::spawn("the SSH stdout pipe is unavailable"));
        };
        let Some(stderr) = child.stderr.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(SshFailure::spawn("the SSH stderr pipe is unavailable"));
        };
        let (stdout_tx, stdout_rx) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let _ = stdout_tx.send(read_bounded_and_drain(stdout, MAX_SSH_STDOUT_BYTES));
        });
        let (stderr_tx, stderr_rx) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let _ = stderr_tx.send(read_bounded_and_drain(stderr, MAX_SSH_STDERR_BYTES));
        });

        let started = Instant::now();
        let mut timed_out = false;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {}
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(SshFailure::spawn(&error.to_string()));
                }
            }
            if started.elapsed() >= timeout {
                let _ = child.kill();
                let _ = child.wait();
                timed_out = true;
                break None;
            }
            thread::sleep(Duration::from_millis(25));
        };

        if timed_out {
            let stderr = stderr_rx
                .recv_timeout(Duration::from_millis(200))
                .unwrap_or_default();
            return Err(SshFailure::timeout(&String::from_utf8_lossy(&stderr)));
        }
        let stdout = stdout_rx.recv().unwrap_or_default();
        let stderr = stderr_rx.recv().unwrap_or_default();
        if let Some(handle) = stdin_thread {
            let _ = handle.join();
        }
        let Some(status) = status else {
            return Err(SshFailure::spawn("the SSH process status is unavailable"));
        };
        if status.success() {
            Ok(SshOutput {
                status,
                stdout,
                stderr,
            })
        } else {
            Err(SshFailure::from_parts(
                status.code(),
                &String::from_utf8_lossy(&stderr),
            ))
        }
    }

    /// Same execution contract as `run_with_timeout`, but reports stdin bytes
    /// written so a large artifact upload can drive a progress surface.
    ///
    /// The callback runs on the stdin writer thread; callers that update UI
    /// must forward it to their own thread.
    pub fn run_with_progress(
        &self,
        timeout: Duration,
        mut progress: impl FnMut(u64, u64) + Send + 'static,
    ) -> Result<SshOutput, SshFailure> {
        #[cfg(test)]
        let _process_guard = crate::ssh_connection::test_support::process_guard();
        let mut command = hidden_command(&self.program);
        self.append_args(&mut command);
        command.env("LC_ALL", "C");
        let _askpass_guard = install_askpass_env_for_command(
            &mut command,
            self.destination_label(),
            self.interactive_askpass,
        );
        command.stdin(if self.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        command.stdout(Stdio::piped());
        command.stderr(Stdio::piped());

        let mut child = command.spawn().map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                SshFailure::client_missing(&error.to_string())
            } else {
                SshFailure::spawn(&error.to_string())
            }
        })?;

        let stdin_thread = match &self.stdin {
            Some(input) => {
                let Some(mut stdin) = child.stdin.take() else {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(SshFailure::spawn("the SSH stdin pipe is unavailable"));
                };
                let input = input.clone();
                Some(thread::spawn(move || {
                    let total = input.len() as u64;
                    let mut written = 0;
                    for chunk in input.chunks(64 * 1024) {
                        if stdin.write_all(chunk).is_err() {
                            break;
                        }
                        written += chunk.len() as u64;
                        progress(written, total);
                    }
                }))
            }
            None => None,
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(SshFailure::spawn("the SSH stdout pipe is unavailable"));
        };
        let Some(stderr) = child.stderr.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(SshFailure::spawn("the SSH stderr pipe is unavailable"));
        };
        let (stdout_tx, stdout_rx) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let _ = stdout_tx.send(read_bounded_and_drain(stdout, MAX_SSH_STDOUT_BYTES));
        });
        let (stderr_tx, stderr_rx) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let _ = stderr_tx.send(read_bounded_and_drain(stderr, MAX_SSH_STDERR_BYTES));
        });

        let started = Instant::now();
        let mut timed_out = false;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {}
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(SshFailure::spawn(&error.to_string()));
                }
            }
            if started.elapsed() >= timeout {
                let _ = child.kill();
                let _ = child.wait();
                timed_out = true;
                break None;
            }
            thread::sleep(Duration::from_millis(25));
        };

        if timed_out {
            let stderr = stderr_rx
                .recv_timeout(Duration::from_millis(200))
                .unwrap_or_default();
            return Err(SshFailure::timeout(&String::from_utf8_lossy(&stderr)));
        }
        let stdout = stdout_rx.recv().unwrap_or_default();
        let stderr = stderr_rx.recv().unwrap_or_default();
        if let Some(handle) = stdin_thread {
            let _ = handle.join();
        }
        let Some(status) = status else {
            return Err(SshFailure::spawn("the SSH process status is unavailable"));
        };
        if status.success() {
            Ok(SshOutput {
                status,
                stdout,
                stderr,
            })
        } else {
            Err(SshFailure::from_parts(
                status.code(),
                &String::from_utf8_lossy(&stderr),
            ))
        }
    }
}

/// Hostnames are DNS labels; bracketed IPv6 literals are the one exception.
/// Shell metacharacters are rejected even though no shell is involved, so a
/// hostile value cannot be mistaken for a command by a future caller.
pub(crate) fn host_is_valid(host: &str) -> bool {
    if host.is_empty() || host.len() > 255 || host.starts_with('-') {
        return false;
    }
    if let Some(inner) = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    {
        return !inner.is_empty()
            && inner.chars().all(|character| {
                character.is_ascii_hexdigit() || matches!(character, ':' | '.' | '%' | '-' | '_')
            });
    }
    host.chars()
        .all(|character| character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_'))
}

fn invalid(field: &str) -> VibexError {
    VibexError::validation("ssh_destination_invalid", "the SSH destination is invalid")
        .with_diagnostic("field", field)
}

pub(crate) fn read_bounded_and_drain(mut reader: impl Read, max_bytes: usize) -> Vec<u8> {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 8192];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                let remaining = max_bytes.saturating_sub(buffer.len());
                if remaining > 0 {
                    let keep = read.min(remaining);
                    buffer.extend_from_slice(&chunk[..keep]);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    buffer
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssh_connection::error::SshFailureKind;

    fn has_pair(args: &[String], left: &str, right: &str) -> bool {
        args.windows(2)
            .any(|pair| pair[0] == left && pair[1] == right)
    }

    fn destination(host: &str) -> SshDestination {
        SshDestination {
            host: host.to_string(),
            user: Some("dev".to_string()),
            port: 22,
        }
    }

    #[test]
    fn builds_discrete_batch_mode_arguments() {
        let command = SshCommand::for_destination(
            Path::new("ssh"),
            &destination("build.example.com"),
            Some(Path::new("/tmp/ssh_config")),
        )
        .unwrap()
        .with_remote_script("set -eu\nuname -s\n")
        .unwrap();
        let args = command
            .args
            .iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(args[0], "-F");
        assert_eq!(args[1], "/tmp/ssh_config");
        assert!(has_pair(&args, "-o", "BatchMode=yes"));
        assert!(has_pair(&args, "-o", "ConnectTimeout=10"));
        assert!(has_pair(&args, "-o", "ServerAliveInterval=15"));
        assert!(has_pair(&args, "-o", "ServerAliveCountMax=3"));
        assert!(has_pair(&args, "-o", "StrictHostKeyChecking=yes"));
        assert!(has_pair(&args, "-p", "22"));
        assert!(args.contains(&"--".to_string()));
        assert!(args.contains(&"dev@build.example.com".to_string()));
        assert_eq!(args[args.len() - 2], "sh");
        assert_eq!(args[args.len() - 1], "-s");
        assert_eq!(
            command.stdin.as_deref(),
            Some(b"set -eu\nuname -s\n".as_slice())
        );
        assert!(!args.contains(&"-c".to_string()));
    }

    #[test]
    fn rejects_injection_shaped_destinations_before_spawning() {
        for host in [
            "host; rm -rf /",
            "$(id)",
            "a\nb",
            "-oProxyCommand=id",
            "user@host",
            "host name",
            "host*",
            "-host",
        ] {
            let error = SshCommand::for_destination(Path::new("ssh"), &destination(host), None)
                .unwrap_err();
            assert_eq!(error.code, "ssh_destination_invalid", "host={host:?}");
        }
        for user in ["dev;id", "dev user", "-dev", "dev@host"] {
            let error = SshCommand::for_destination(
                Path::new("ssh"),
                &SshDestination {
                    host: "build.example.com".to_string(),
                    user: Some(user.to_string()),
                    port: 22,
                },
                None,
            )
            .unwrap_err();
            assert_eq!(error.code, "ssh_destination_invalid", "user={user:?}");
        }
        let error = SshCommand::for_destination(
            Path::new("ssh"),
            &SshDestination {
                host: "build.example.com".to_string(),
                user: None,
                port: 0,
            },
            None,
        )
        .unwrap_err();
        assert_eq!(error.code, "ssh_destination_invalid");
    }

    #[cfg(unix)]
    #[test]
    fn quotes_every_positional_argument_after_a_remote_script() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let ssh = dir.path().join("fake-ssh");
        let capture = dir.path().join("args");
        std::fs::write(
            &ssh,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{}\"\ncat >/dev/null\n",
                capture.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut command = SshCommand::new(&ssh);
        command.remote_script("set -eu").unwrap();
        let value = "/tmp/a b;$(touch /tmp/pwned)'quoted";
        command.args.push(value.into());
        command.run().unwrap();
        let args = std::fs::read_to_string(&capture).unwrap();
        assert!(args.contains(shell_quote(value).as_str()), "{args}");
        assert!(args.lines().any(|line| line == "sh"), "{args}");
        assert!(args.lines().any(|line| line == "-s"), "{args}");
    }

    /// sshd joins the remote arguments with spaces and hands the result to the
    /// login shell. The fake client does the same, so this proves hostile
    /// values reach the script as one literal argument and never run.
    #[cfg(unix)]
    #[test]
    fn hostile_arguments_survive_the_remote_shell_verbatim() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = fake_ssh(dir.path(), "exec /bin/sh -c \"$*\"");
        let capture = dir.path().join("argument");
        let pwned = dir.path().join("pwned");
        let values = [
            format!("a b;touch {}", pwned.display()),
            format!("$(touch {})", pwned.display()),
            format!("`touch {}`", pwned.display()),
            format!("it's \"quoted\"\ntouch {}", pwned.display()),
            "&& || | > < * ? ~ # ! \\".to_string(),
        ];
        for value in values {
            let mut command = SshCommand::new(&ssh);
            command
                .remote_script("printf '%s' \"$1\" > \"$2\"")
                .unwrap();
            command.args.push(value.clone().into());
            command.args.push(capture.clone().into());
            command.run().unwrap();
            assert_eq!(std::fs::read_to_string(&capture).unwrap(), value);
            assert!(!pwned.exists(), "{value:?} was executed");
        }
    }

    #[test]
    fn rejects_a_script_with_a_nul_byte() {
        let mut command = SshCommand::new("ssh");
        assert_eq!(
            command.remote_script("echo \0").unwrap_err().code,
            "ssh_script_invalid"
        );
    }

    #[cfg(unix)]
    fn fake_ssh(dir: &Path, body: &str) -> PathBuf {
        let path = crate::ssh_connection::test_support::unique_path(dir, "fake-ssh");
        crate::ssh_connection::test_support::write_executable(
            &path,
            &format!("#!/bin/sh\n{body}\n"),
        );
        path
    }

    #[cfg(unix)]
    #[test]
    fn captures_stdout_and_stderr() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = fake_ssh(dir.path(), "printf 'out\\n'; printf 'err\\n' >&2");
        let output = SshCommand::new(&ssh).run().unwrap();
        assert!(output.success());
        assert_eq!(output.stdout_lossy(), "out\n");
        assert_eq!(output.stderr_lossy(), "err\n");
    }

    #[cfg(unix)]
    #[test]
    fn classifies_auth_and_remote_failures() {
        let dir = tempfile::tempdir().unwrap();
        let auth = fake_ssh(
            dir.path(),
            "printf 'dev@host: Permission denied (publickey).\\n' >&2; exit 255",
        );
        let Err(failure) = SshCommand::new(&auth).run() else {
            panic!("expected an authentication failure");
        };
        assert_eq!(
            failure.kind,
            SshFailureKind::Authentication,
            "auth detail: {}",
            failure.stderr_tail
        );

        let remote = fake_ssh(
            dir.path(),
            "printf 'bash: nope: command not found\\n' >&2; exit 1",
        );
        let failure = SshCommand::new(&remote).run().unwrap_err();
        assert_eq!(failure.kind, SshFailureKind::RemoteCommand);
    }

    #[cfg(unix)]
    #[test]
    fn kills_a_command_that_exceeds_the_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = fake_ssh(dir.path(), "exec sleep 5");
        let started = Instant::now();
        let failure = SshCommand::new(&ssh)
            .run_with_timeout(Duration::from_millis(100))
            .unwrap_err();
        assert_eq!(
            failure.kind,
            SshFailureKind::Timeout,
            "spawn detail: {}",
            failure.stderr_tail
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn reports_upload_progress_for_stdin() {
        use std::sync::{Arc, Mutex};

        let dir = tempfile::tempdir().unwrap();
        let ssh = fake_ssh(dir.path(), "cat >/dev/null");
        let mut command = SshCommand::new(&ssh);
        command.stdin = Some(vec![0; 200 * 1024]);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let progress_seen = seen.clone();
        command
            .run_with_progress(Duration::from_secs(5), move |done, total| {
                progress_seen.lock().unwrap().push((done, total));
            })
            .unwrap();
        let seen = seen.lock().unwrap();
        assert!(!seen.is_empty());
        assert_eq!(seen.last().copied(), Some((200 * 1024, 200 * 1024)));
    }

    #[test]
    fn reports_a_missing_client() {
        let failure = SshCommand::new("/definitely/not/ssh")
            .run_with_timeout(Duration::from_millis(100))
            .unwrap_err();
        assert_eq!(failure.kind, SshFailureKind::ClientMissing);
    }

    #[test]
    fn strips_ipv6_brackets_and_disables_control_master_and_config_forwardings() {
        let command = SshCommand::for_destination(
            Path::new("ssh"),
            &destination("[2001:db8::1]"),
            Some(Path::new("~/.ssh/config")),
        )
        .unwrap();
        let args = command
            .args
            .iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(has_pair(&args, "-o", "ControlMaster=no"));
        assert!(has_pair(&args, "-o", "ControlPath=none"));
        assert!(has_pair(&args, "-o", "ClearAllForwardings=yes"));
        assert!(args.contains(&"dev@2001:db8::1".to_string()));
        assert!(!args.contains(&"dev@[2001:db8::1]".to_string()));
        if std::env::var_os("HOME").is_some() {
            assert_eq!(args[0], "-F");
            assert!(
                !args[1].starts_with("~/"),
                "config path must expand tilde: {}",
                args[1]
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn timeout_returns_promptly_even_when_grandchild_holds_pipes() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = fake_ssh(dir.path(), "sleep 5 &\nwait");
        let started = Instant::now();
        let failure = SshCommand::new(&ssh)
            .run_with_timeout(Duration::from_millis(120))
            .unwrap_err();
        assert_eq!(failure.kind, SshFailureKind::Timeout);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn read_bounded_and_drain_caps_buffer_and_drains_reader_to_eof() {
        let mut payload = Vec::with_capacity(64 * 1024);
        for index in 0..(64 * 1024) {
            payload.push((index % 251) as u8);
        }
        let mut cursor = std::io::Cursor::new(payload.as_slice());
        let captured = read_bounded_and_drain(&mut cursor, 1024);

        assert_eq!(captured.len(), 1024);
        assert_eq!(captured.as_slice(), &payload[..1024]);
        assert_eq!(
            cursor.position() as usize,
            payload.len(),
            "excess bytes must be drained to EOF so children never block or receive SIGPIPE"
        );
    }

    #[cfg(unix)]
    #[test]
    fn oversized_stderr_is_capped_and_drained_without_blocking_child() {
        let dir = tempfile::tempdir().unwrap();
        // Emit 1.25 MiB (> MAX_SSH_STDERR_BYTES) to stderr, then write a sentinel to stdout.
        let ssh = fake_ssh(
            dir.path(),
            "dd if=/dev/zero bs=1024 count=1280 2>/dev/null | tr '\\0' 'e' >&2\nprintf 'done\\n'",
        );
        let output = SshCommand::new(&ssh)
            .run_with_timeout(Duration::from_secs(10))
            .unwrap();
        assert!(output.success());
        assert_eq!(output.stdout_lossy(), "done\n");
        assert_eq!(output.stderr.len(), MAX_SSH_STDERR_BYTES);
        assert!(output.stderr.iter().all(|&byte| byte == b'e'));
    }

    #[test]
    fn managed_control_master_and_interactive_askpass_preserve_remote_arg_alignment() {
        let mut command = SshCommand::for_destination(Path::new("ssh"), &destination("host"), None)
            .unwrap()
            .with_remote_script("echo ok")
            .unwrap()
            .with_managed_control_master();
        assert!(command.allow_interactive_retry);
        #[cfg(unix)]
        {
            let args = command
                .args
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>();
            assert!(has_pair(&args, "-o", "ControlMaster=auto"));
            assert!(has_pair(&args, "-o", "ControlPersist=60"));
            assert!(!has_pair(&args, "-o", "ControlMaster=no"));
            let control_path = args
                .iter()
                .find_map(|arg| arg.strip_prefix("ControlPath="))
                .expect("ControlPath must be set");
            assert!(control_path.ends_with("/%C"), "path={control_path}");
            assert!(
                control_path.len() + 40 <= 98,
                "control socket path must stay within Unix sun_path limit: {control_path}"
            );
        }
        assert_eq!(
            command.remote_arg_start,
            Some(command.args.len()),
            "remote_arg_start must stay shifted past 'sh -s' after inserting ControlPersist"
        );

        command.enable_interactive_askpass();
        command.enable_interactive_askpass();
        let interactive_args = command
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(has_pair(&interactive_args, "-o", "BatchMode=no"));
        assert!(!has_pair(&interactive_args, "-o", "BatchMode=yes"));
        assert_eq!(
            interactive_args
                .iter()
                .filter(|arg| arg.as_str() == "NumberOfPasswordPrompts=1")
                .count(),
            1,
            "enable_interactive_askpass must be idempotent"
        );
        assert_eq!(command.remote_arg_start, Some(command.args.len()));
    }

    #[test]
    fn askpass_helper_round_trips_secret_and_rejects_invalid_token_over_loopback() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let expected_token = "one-time-askpass-token";
        let server = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let trimmed = line.trim_end_matches(['\r', '\n']);
                if let Some((tok, prompt)) = trimmed.split_once('\t')
                    && tok == expected_token
                    && prompt.contains("Enter passphrase")
                {
                    writeln!(stream, "OK\tsuper-secret-otp").unwrap();
                } else {
                    writeln!(stream, "CANCEL").unwrap();
                }
            }
        });

        let secret = run_ssh_askpass_helper_against(
            port,
            expected_token,
            "Enter passphrase for key '/home/dev/.ssh/id_ed25519':\n",
        )
        .expect("valid token must receive secret");
        assert_eq!(secret, "super-secret-otp");

        let denied = run_ssh_askpass_helper_against(port, "wrong-token", "Enter passphrase:");
        assert!(denied.is_err(), "wrong token must be rejected");
        server.join().unwrap();
    }
}
