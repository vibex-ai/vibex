//! SSH local-forward tunnel for a remote runtime.
//!
//! The tunnel is a child `ssh -N -L ...` process. Closing it never sends a stop
//! command to the remote runtime; only the SSH child is killed.

use std::ffi::OsString;
use std::fmt;
use std::io::Read as _;
use std::net::{Ipv4Addr, TcpListener};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::command::{SshCommand, SshDestination};
use super::console::hidden_command;

const MAX_LOCAL_PORT_ATTEMPTS: u16 = 20;
const MAX_BACKOFF_EXPONENT: u32 = 5;
const MAX_STDERR_TAIL_BYTES: usize = 4096;
const DEFAULT_STABILITY_WINDOW: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunnelSpec {
    pub program: PathBuf,
    pub destination: SshDestination,
    pub config_path: Option<PathBuf>,
    pub local_port: u16,
    pub remote_port: u16,
}

impl TunnelSpec {
    pub fn new(
        program: impl Into<PathBuf>,
        destination: SshDestination,
        config_path: Option<PathBuf>,
        local_port: u16,
        remote_port: u16,
    ) -> Result<Self, TunnelError> {
        if local_port == 0 || remote_port == 0 {
            return Err(TunnelError::new(
                "ssh_tunnel_port_invalid",
                "tunnel ports must not be zero",
            ));
        }
        Ok(Self {
            program: program.into(),
            destination,
            config_path,
            local_port,
            remote_port,
        })
    }

    pub fn forward(&self) -> String {
        format!(
            "127.0.0.1:{}:127.0.0.1:{}",
            self.local_port, self.remote_port
        )
    }

    pub fn command(&self) -> Result<SshCommand, TunnelError> {
        // Long-lived `-N -L` tunnels must keep `ControlMaster=no` (never opt
        // into `with_managed_control_master()`): `ControlPersist` daemonizes
        // the mux master so the foreground tunnel child exits early, causing
        // the watchdog to loop, leak port forwards onto the master, and
        // exhaust the server's `max_connections` limit. Short-lived probe /
        // launch / pairing commands still use `with_managed_control_master()`.
        let mut command = SshCommand::for_destination(
            &self.program,
            &self.destination,
            self.config_path.as_deref(),
        )
        .map_err(|error| TunnelError::new("ssh_tunnel_command_invalid", error.to_string()))?;
        // `for_destination` disables config forwardings for non-tunnel SSH
        // commands and uses a 45s keepalive budget (15s x 3). A live tunnel
        // needs `-L` enabled and fast dead-peer detection (5s x 2 = 10s) so
        // sleep/wake and Wi-Fi handoffs recover promptly instead of stalling.
        for arg in &mut command.args {
            if arg == "ClearAllForwardings=yes" {
                *arg = OsString::from("ClearAllForwardings=no");
            } else if arg == "ServerAliveInterval=15" {
                *arg = OsString::from("ServerAliveInterval=5");
            } else if arg == "ServerAliveCountMax=3" {
                *arg = OsString::from("ServerAliveCountMax=2");
            }
        }
        let target_index = command
            .args
            .iter()
            .position(|argument| argument == "--")
            .ok_or_else(|| {
                TunnelError::new(
                    "ssh_tunnel_command_invalid",
                    "the SSH command has no destination separator",
                )
            })?;
        let options = vec![
            OsString::from("-N"),
            OsString::from("-o"),
            OsString::from("ExitOnForwardFailure=yes"),
            OsString::from("-L"),
            OsString::from(self.forward()),
        ];
        command.args.splice(target_index..target_index, options);
        Ok(command)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunnelError {
    pub code: &'static str,
    pub message: String,
    pub retryable: bool,
}

impl TunnelError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            retryable: false,
        }
    }

    fn retryable(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            retryable: true,
        }
    }
}

impl fmt::Display for TunnelError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for TunnelError {}

#[derive(Debug)]
pub struct TunnelProcess {
    child: command_group::GroupChild,
    local_port: u16,
    stderr_tail: Arc<Mutex<Vec<u8>>>,
}

fn append_stderr_tail(tail: &mut Vec<u8>, chunk: &[u8], max_bytes: usize) {
    tail.extend_from_slice(chunk);
    if tail.len() > max_bytes {
        let mut drain_end = tail.len() - max_bytes;
        let max_skip = (drain_end + 3).min(tail.len());
        while drain_end < max_skip && (tail[drain_end] & 0b1100_0000) == 0b1000_0000 {
            drain_end += 1;
        }
        tail.drain(..drain_end);
    }
}

fn spawn_tunnel_command(
    mut command: std::process::Command,
) -> std::io::Result<command_group::GroupChild> {
    use command_group::CommandGroup as _;

    vibex_core::process_environment::spawn_on_parent_death_signal_thread(move || {
        vibex_core::process_environment::attach_parent_death_signal(&mut command);
        let mut group = command.group();
        // `command-group` starts with `creation_flags = 0` and overwrites any
        // flags set on the inner `Command` when adding `CREATE_SUSPENDED`, so
        // `CREATE_NO_WINDOW` must be re-applied directly on the group builder.
        #[cfg(windows)]
        group.creation_flags(vibex_core::process_environment::WINDOWS_CREATE_NO_WINDOW);
        // On Windows this sets `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` on the
        // Job Object so the kernel terminates `ssh.exe` (and any ProxyCommand
        // child) even if the desktop crashes or is force-killed.
        group.kill_on_drop(true);
        group.spawn()
    })
}

impl TunnelProcess {
    pub fn spawn(spec: &TunnelSpec) -> Result<Self, TunnelError> {
        #[cfg(test)]
        let _process_guard = crate::ssh_connection::test_support::process_guard();
        let command = spec.command()?;
        let mut process_command = hidden_command(&command.program);
        process_command
            .args(&command.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = spawn_tunnel_command(process_command).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                TunnelError::new(
                    "ssh_tunnel_client_missing",
                    "the SSH client is not available",
                )
            } else {
                TunnelError::retryable(
                    "ssh_tunnel_spawn_failed",
                    format!("the SSH tunnel could not be started: {error}"),
                )
            }
        })?;
        let stderr_tail = Arc::new(Mutex::new(Vec::new()));
        if let Some(mut stderr) = child.inner().stderr.take() {
            let buffer = stderr_tail.clone();
            std::thread::spawn(move || {
                let mut chunk = [0u8; 512];
                while let Ok(read) = stderr.read(&mut chunk) {
                    if read == 0 {
                        break;
                    }
                    if let Ok(mut tail) = buffer.lock() {
                        append_stderr_tail(&mut tail, &chunk[..read], MAX_STDERR_TAIL_BYTES);
                    }
                }
            });
        }
        Ok(Self {
            child,
            local_port: spec.local_port,
            stderr_tail,
        })
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    pub fn stderr_tail(&self) -> String {
        self.stderr_tail
            .lock()
            .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_string())
            .unwrap_or_default()
    }

    pub fn try_wait(&mut self) -> Result<Option<std::process::ExitStatus>, TunnelError> {
        self.child.try_wait().map_err(|error| {
            TunnelError::new(
                "ssh_tunnel_wait_failed",
                format!("the SSH tunnel status could not be read: {error}"),
            )
        })
    }

    /// Closes only the SSH child. The remote runtime is intentionally untouched.
    pub fn stop(&mut self) -> Result<(), TunnelError> {
        if self.try_wait()?.is_some() {
            return Ok(());
        }
        self.child.kill().map_err(|error| {
            TunnelError::new(
                "ssh_tunnel_stop_failed",
                format!("the SSH tunnel could not be stopped: {error}"),
            )
        })?;
        let _ = self.child.wait();
        Ok(())
    }
}

impl Drop for TunnelProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Debug, Clone)]
pub struct TunnelBackoff {
    attempts: u32,
    base: Duration,
    maximum: Duration,
}

impl TunnelBackoff {
    pub fn new(base: Duration, maximum: Duration) -> Result<Self, TunnelError> {
        if base.is_zero() || maximum < base {
            return Err(TunnelError::new(
                "ssh_tunnel_backoff_invalid",
                "the tunnel backoff bounds are invalid",
            ));
        }
        Ok(Self {
            attempts: 0,
            base,
            maximum,
        })
    }

    pub fn attempts(&self) -> u32 {
        self.attempts
    }

    pub fn next_delay(&mut self) -> Duration {
        self.attempts = self.attempts.saturating_add(1);
        let exponent = (self.attempts - 1).min(MAX_BACKOFF_EXPONENT);
        self.base.saturating_mul(1u32 << exponent).min(self.maximum)
    }

    pub fn reset(&mut self) {
        self.attempts = 0;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TunnelState {
    Started,
    Running,
    Exited { restart_in: Duration },
}

/// A non-blocking supervisor. Call `ensure_started` on a timer; it restarts a
/// child that exited after the reported backoff.
#[derive(Debug)]
pub struct TunnelSupervisor {
    spec: TunnelSpec,
    process: Option<TunnelProcess>,
    backoff: TunnelBackoff,
    started_at: Option<Instant>,
    stability_window: Duration,
}

impl TunnelSupervisor {
    pub fn new(spec: TunnelSpec, backoff: TunnelBackoff) -> Self {
        Self {
            spec,
            process: None,
            backoff,
            started_at: None,
            stability_window: DEFAULT_STABILITY_WINDOW,
        }
    }

    pub fn ensure_started(&mut self) -> Result<TunnelState, TunnelError> {
        if let Some(process) = self.process.as_mut() {
            if process.try_wait()?.is_some() {
                self.process = None;
                self.started_at = None;
                return Ok(TunnelState::Exited {
                    restart_in: self.backoff.next_delay(),
                });
            }
            if self
                .started_at
                .is_some_and(|started| started.elapsed() >= self.stability_window)
            {
                self.backoff.reset();
            }
            return Ok(TunnelState::Running);
        }
        self.process = Some(TunnelProcess::spawn(&self.spec)?);
        self.started_at = Some(Instant::now());
        Ok(TunnelState::Started)
    }

    pub fn stop(&mut self) -> Result<(), TunnelError> {
        self.started_at = None;
        if let Some(mut process) = self.process.take() {
            process.stop()?;
        }
        Ok(())
    }

    pub fn process_id(&self) -> Option<u32> {
        self.process.as_ref().map(TunnelProcess::id)
    }
}

/// Picks a loopback port for the tunnel. A bound preferred port is skipped;
/// port 0 asks the OS for an ephemeral port.
pub fn select_local_port(preferred: u16, attempts: u16) -> Result<u16, TunnelError> {
    if preferred == 0 {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| {
            TunnelError::new(
                "ssh_tunnel_local_port_unavailable",
                "no loopback port is available for the SSH tunnel",
            )
        })?;
        return listener
            .local_addr()
            .map(|address| address.port())
            .map_err(|_| {
                TunnelError::new(
                    "ssh_tunnel_local_port_unavailable",
                    "the loopback port could not be read",
                )
            });
    }
    let attempts = attempts.clamp(1, MAX_LOCAL_PORT_ATTEMPTS);
    for offset in 0..attempts {
        let Some(port) = preferred.checked_add(offset) else {
            break;
        };
        if TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
            return Ok(port);
        }
    }
    Err(TunnelError::new(
        "ssh_tunnel_local_port_unavailable",
        "no loopback port is available for the SSH tunnel",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn destination() -> SshDestination {
        SshDestination {
            host: "example.com".to_string(),
            user: Some("dev".to_string()),
            port: 22,
        }
    }

    fn spec(program: PathBuf) -> TunnelSpec {
        TunnelSpec::new(program, destination(), None, 18765, 8765).unwrap()
    }

    #[test]
    fn command_is_detached_forwarded_and_strict() {
        let spec = spec(PathBuf::from("ssh"));
        let command = spec.command().unwrap();
        let args = command
            .args
            .iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(args.contains(&"-N".to_string()));
        assert!(args.contains(&"ExitOnForwardFailure=yes".to_string()));
        assert!(args.contains(&"StrictHostKeyChecking=yes".to_string()));
        assert!(args.contains(&"127.0.0.1:18765:127.0.0.1:8765".to_string()));
        let target = args.iter().position(|arg| arg == "--").unwrap();
        let forward = args
            .iter()
            .position(|arg| arg == "127.0.0.1:18765:127.0.0.1:8765")
            .unwrap();
        assert!(
            forward < target,
            "forward must be an SSH option, not a remote command"
        );
        assert!(!args.iter().any(|arg| arg == "stop"));
    }

    #[test]
    fn backoff_doubles_caps_and_resets() {
        let mut backoff =
            TunnelBackoff::new(Duration::from_secs(1), Duration::from_secs(30)).unwrap();
        assert_eq!(backoff.next_delay(), Duration::from_secs(1));
        assert_eq!(backoff.next_delay(), Duration::from_secs(2));
        assert_eq!(backoff.next_delay(), Duration::from_secs(4));
        assert_eq!(backoff.next_delay(), Duration::from_secs(8));
        assert_eq!(backoff.next_delay(), Duration::from_secs(16));
        assert_eq!(backoff.next_delay(), Duration::from_secs(30));
        backoff.reset();
        assert_eq!(backoff.attempts(), 0);
        assert_eq!(backoff.next_delay(), Duration::from_secs(1));
    }

    #[test]
    fn rejects_invalid_backoff_and_ports() {
        assert!(TunnelBackoff::new(Duration::ZERO, Duration::from_secs(1)).is_err());
        assert!(TunnelBackoff::new(Duration::from_secs(2), Duration::from_secs(1)).is_err());
        assert!(TunnelSpec::new("ssh", destination(), None, 0, 8765).is_err());
        assert!(TunnelSpec::new("ssh", destination(), None, 18765, 0).is_err());
    }

    #[test]
    fn selects_a_free_loopback_port() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let taken = listener.local_addr().unwrap().port();
        assert_eq!(
            select_local_port(taken, 1).unwrap_err().code,
            "ssh_tunnel_local_port_unavailable"
        );
        let free = select_local_port(taken, 20).unwrap();
        assert_ne!(free, taken);
        let ephemeral = select_local_port(0, 1).unwrap();
        assert_ne!(ephemeral, 0);
    }

    #[cfg(unix)]
    #[test]
    fn spawns_and_stops_only_the_ssh_child() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = crate::ssh_connection::test_support::unique_path(dir.path(), "fake-ssh");
        crate::ssh_connection::test_support::write_executable(&ssh, "#!/bin/sh\nexec sleep 30\n");
        let spec = spec(ssh);
        let mut process = TunnelProcess::spawn(&spec).unwrap();
        assert!(process.try_wait().unwrap().is_none());
        process.stop().unwrap();
        assert!(process.try_wait().unwrap().is_some());
        process.stop().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn supervisor_reports_started_then_running() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = crate::ssh_connection::test_support::unique_path(dir.path(), "fake-ssh");
        crate::ssh_connection::test_support::write_executable(&ssh, "#!/bin/sh\nexec sleep 30\n");
        let mut supervisor = TunnelSupervisor::new(
            spec(ssh),
            TunnelBackoff::new(Duration::from_millis(10), Duration::from_millis(100)).unwrap(),
        );
        assert_eq!(supervisor.ensure_started().unwrap(), TunnelState::Started);
        assert_eq!(supervisor.ensure_started().unwrap(), TunnelState::Running);
        assert!(supervisor.process_id().is_some());
        supervisor.stop().unwrap();
        assert!(supervisor.process_id().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn tunnel_captures_stderr_and_supervisor_backs_off_on_rapid_exits() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = crate::ssh_connection::test_support::unique_path(dir.path(), "failing-ssh");
        crate::ssh_connection::test_support::write_executable(
            &ssh,
            "#!/bin/sh\nprintf 'bind: Address already in use\\n' >&2\nexit 255\n",
        );
        let mut proc = TunnelProcess::spawn(&spec(ssh.clone())).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while proc.try_wait().unwrap().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(30));
        assert!(
            proc.stderr_tail().contains("Address already in use"),
            "stderr_tail={:?}",
            proc.stderr_tail()
        );

        let mut supervisor = TunnelSupervisor::new(
            spec(ssh),
            TunnelBackoff::new(Duration::from_millis(10), Duration::from_millis(100)).unwrap(),
        );
        assert_eq!(supervisor.ensure_started().unwrap(), TunnelState::Started);
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(
            supervisor.ensure_started().unwrap(),
            TunnelState::Exited {
                restart_in: Duration::from_millis(10)
            }
        );
        assert_eq!(supervisor.ensure_started().unwrap(), TunnelState::Started);
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(
            supervisor.ensure_started().unwrap(),
            TunnelState::Exited {
                restart_in: Duration::from_millis(20)
            }
        );
    }

    #[test]
    fn tunnel_process_binds_windows_job_object_no_window_and_linux_pdeathsig() {
        let source = include_str!("tunnel.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("tunnel.rs test module boundary");
        let (_, helper_body) = production
            .split_once("fn spawn_tunnel_command(")
            .expect("spawn_tunnel_command must exist");
        let helper_body = helper_body
            .split_once("impl TunnelProcess {")
            .map(|(head, _)| head)
            .unwrap_or(helper_body);
        assert!(helper_body.contains("spawn_on_parent_death_signal_thread"));
        assert!(helper_body.contains("attach_parent_death_signal"));
        assert!(helper_body.contains("command.group()"));
        assert!(helper_body.contains(
            "group.creation_flags(vibex_core::process_environment::WINDOWS_CREATE_NO_WINDOW)"
        ));
        assert!(helper_body.contains("group.kill_on_drop(true)"));

        let (_, tunnel_impl) = production
            .split_once("impl TunnelProcess {")
            .expect("impl TunnelProcess must exist");
        let tunnel_impl = tunnel_impl
            .split_once("impl Drop for TunnelProcess {")
            .map(|(head, _)| head)
            .unwrap_or(tunnel_impl);
        assert!(tunnel_impl.contains("spawn_tunnel_command("));
        assert!(
            !tunnel_impl.contains(".spawn()"),
            "TunnelProcess must not bypass spawn_tunnel_command with raw .spawn()"
        );
    }

    #[test]
    fn stderr_tail_drain_aligns_multibyte_utf8_boundaries() {
        for glyph in ["é", "中", "🚀"] {
            for prefix_len in 0..4usize {
                let mut stream = "x".repeat(prefix_len);
                while stream.len() <= MAX_STDERR_TAIL_BYTES + 1024 {
                    stream.push_str(glyph);
                }
                let mut tail = Vec::new();
                for chunk in stream.as_bytes().chunks(512) {
                    append_stderr_tail(&mut tail, chunk, MAX_STDERR_TAIL_BYTES);
                }
                assert!(tail.len() <= MAX_STDERR_TAIL_BYTES);
                let text = std::str::from_utf8(&tail).expect(
                    "drained stderr_tail must start on a valid UTF-8 boundary without orphan continuation bytes",
                );
                assert!(
                    !text.contains('\u{FFFD}'),
                    "unexpected replacement char in stderr_tail for {glyph:?} prefix={prefix_len}"
                );
                assert!(
                    text.starts_with(glyph) && text.ends_with(glyph),
                    "expected clean repeated glyph tail for {glyph:?} prefix={prefix_len}"
                );
            }
        }

        // Non-UTF-8 continuation flood must only skip at most 3 bytes rather than
        // draining the entire buffer.
        let mut raw_tail = Vec::new();
        append_stderr_tail(&mut raw_tail, &[0x80u8; 100], 32);
        assert_eq!(raw_tail.len(), 29);
    }

    #[cfg(unix)]
    #[test]
    fn tunnel_stderr_tail_handles_multibyte_utf8_overflow() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = crate::ssh_connection::test_support::unique_path(dir.path(), "utf8-stderr-ssh");
        crate::ssh_connection::test_support::write_executable(
            &ssh,
            "#!/bin/sh\nline=\"中🚀中🚀中🚀中🚀中🚀中🚀中🚀中🚀\"\ni=0\nwhile [ \"$i\" -lt 120 ]; do printf '%s' \"$line\" >&2; i=$((i + 1)); done\nexit 1\n",
        );
        let mut proc = TunnelProcess::spawn(&spec(ssh)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while proc.try_wait().unwrap().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let settle_deadline = Instant::now() + Duration::from_secs(2);
        let tail = loop {
            let current = proc.stderr_tail();
            if current.len() >= 3500 || Instant::now() >= settle_deadline {
                break current;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(
            tail.len() <= MAX_STDERR_TAIL_BYTES,
            "stderr_tail exceeded bound: {} bytes",
            tail.len()
        );
        assert!(
            !tail.contains('\u{FFFD}'),
            "stderr_tail contained UTF-8 replacement character: {tail:?}"
        );
        assert!(
            tail.contains("中🚀"),
            "stderr_tail should preserve trailing UTF-8 output"
        );
    }

    #[test]
    fn tunnel_command_uses_tight_keepalive_and_disables_control_master() {
        let spec = spec(PathBuf::from("ssh"));
        let command = spec.command().unwrap();
        let args = command
            .args
            .iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(args.contains(&"ServerAliveInterval=5".to_string()));
        assert!(args.contains(&"ServerAliveCountMax=2".to_string()));
        assert!(!args.contains(&"ServerAliveInterval=15".to_string()));
        assert!(args.contains(&"ClearAllForwardings=no".to_string()));
        assert!(args.contains(&"ControlMaster=no".to_string()));
        assert!(args.contains(&"ControlPath=none".to_string()));
        assert!(!args.contains(&"ControlMaster=auto".to_string()));
        assert!(!args.iter().any(|arg| arg.starts_with("ControlPersist=")));
    }
}
