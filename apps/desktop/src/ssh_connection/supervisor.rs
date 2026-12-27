//! Runtime status, stop and port selection for an SSH-provisioned server.
//!
//! The server's own `status --json` and `stop` are the authority; this module
//! only runs them with the managed env file and validates the result. Port
//! selection is a preflight hint; the launcher still handles a race at start.

use std::fmt;
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use vibex_core::DEFAULT_OPERATOR_PORT;

use super::command::SshCommand;
use super::launch::{
    LaunchConfig, LaunchError, LaunchState, run_script, start, stop_pid, write_env,
};

const STATUS_TIMEOUT: Duration = Duration::from_secs(30);
const STOP_TIMEOUT: Duration = Duration::from_secs(30);
const START_DEADLINE: Duration = Duration::from_secs(10);
const LOCK_STARTUP_GRACE: Duration = Duration::from_secs(3);
const STOP_DEADLINE: Duration = Duration::from_secs(10);
const STATUS_POLL: Duration = Duration::from_millis(100);
pub const DEFAULT_REMOTE_PORT: u16 = 8765;
pub const MAX_PORT_ATTEMPTS: u16 = 10;
pub const STATUS_SCHEMA_VERSION: &str = "vibex-server-status.v1";
pub const HOME_INSPECT_SCHEMA_VERSION: &str = "vibex-home-inspect.v1";
pub const HOME_YIELD_SCHEMA_VERSION: &str = "vibex-home-yield.v1";
pub const HOME_GATEWAY_SCHEMA_VERSION: &str = "vibex-home-gateway.v1";

/// How SSH provisioning / restore handles a remote `VIBEX_HOME` currently
/// locked by another Vibex host (such as the host's own desktop app or TUI).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteHomeConflictPolicy {
    /// Fail with `ssh_runtime_home_locked` and attach a [`RemoteHomeInspection`]
    /// so the UI can let the user choose between attaching and taking over.
    #[default]
    Ask,
    /// Leave the existing remote owner running, ensure its loopback gateway is
    /// listening, and point the SSH tunnel directly at that gateway.
    Attach,
    /// Cooperatively ask the existing owner to yield `.vibex-runtime.lock`
    /// (`vibex-server home yield --force`) and start `vibex-server` on the home.
    TakeOver,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHomeGateway {
    pub endpoint: String,
    pub port: u16,
    pub tls_mode: String,
    #[serde(default)]
    pub pinned_certificate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHomeInspection {
    pub schema_version: String,
    pub home: String,
    pub locked: bool,
    #[serde(default)]
    pub owner_kind: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub process_id: Option<u32>,
    #[serde(default)]
    pub active_agent_turns: usize,
    #[serde(default)]
    pub active_terminals: usize,
    #[serde(default)]
    pub connected_clients: usize,
    #[serde(default)]
    pub is_parked: bool,
    #[serde(default)]
    pub can_attach: bool,
    #[serde(default)]
    pub can_yield: bool,
    #[serde(default)]
    pub controllable: bool,
    #[serde(default)]
    pub local_gateway: Option<RemoteHomeGateway>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHomeYieldOutcome {
    pub schema_version: String,
    pub status: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub inspection: Option<RemoteHomeInspection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteHomeGatewayEnvelope {
    schema_version: String,
    local_gateway: RemoteHomeGateway,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerStatus {
    pub schema_version: String,
    pub running: bool,
    pub pid: Option<u32>,
    pub port: u16,
    pub version: String,
    pub home: String,
    pub health: String,
    #[serde(default)]
    pub owner_kind: Option<String>,
    #[serde(default)]
    pub local_gateway_port: Option<u16>,
    #[serde(default)]
    pub attachable: Option<bool>,
    #[serde(default)]
    pub controllable: Option<bool>,
}

impl ServerStatus {
    pub fn is_healthy(&self) -> bool {
        self.running && self.health == "ok" && self.pid.is_some()
    }

    /// Another process (such as a local Vibex desktop app) holds the home lock
    /// without a headless server state file.
    pub fn is_home_locked(&self) -> bool {
        self.health == "locked" || (self.running && self.pid.is_none())
    }

    /// Healthy *and* bound to the port this connection uses.
    ///
    /// A home owns exactly one runtime, but that runtime can outlive the
    /// profile that started it: the SSH probe skips a port it finds busy, so
    /// re-adding a host whose runtime is still up records the next port. The
    /// status of the old process is still healthy, yet the tunnel and the
    /// pairing claim address the new port, where nothing listens. Callers must
    /// therefore treat a healthy runtime on another port as "not started".
    pub fn is_healthy_on(&self, port: u16) -> bool {
        self.is_healthy() && self.port == port
    }

    /// Healthy, bound to `port`, *and* serving `runtime_home`.
    ///
    /// When a profile switches to another data directory, the host's
    /// `runtime.env` still points at the previous home until `write_env` runs.
    /// Checking `home` prevents adopting a live runtime for the old directory
    /// (which has a different server identity and TLS certificate).
    pub fn is_healthy_for(&self, port: u16, runtime_home: &str) -> bool {
        self.is_healthy_on(port) && homes_equal(&self.home, runtime_home)
    }
}

pub(crate) fn homes_equal(left: &str, right: &str) -> bool {
    fn normalize(value: &str) -> &str {
        let trimmed = value.trim();
        if trimmed == "/" {
            "/"
        } else {
            trimmed.trim_end_matches('/')
        }
    }
    normalize(left) == normalize(right)
}

pub(crate) fn home_locked_message(runtime_home: &str) -> String {
    format!(
        "the runtime data directory ({runtime_home}) is currently in use by another Vibex process on the remote host; quit the remote Vibex app or choose another data directory"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopOutcome {
    pub already_stopped: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupervisorError {
    pub code: &'static str,
    pub message: String,
    pub retryable: bool,
}

impl SupervisorError {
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

    /// True when the installed remote `vibex-server` predates the `home`
    /// subcommand (`inspect` / `yield` / `ensure-gateway`) and rejected it with
    /// `server_command_unknown`.
    pub fn is_legacy_home_command_unsupported(&self) -> bool {
        self.code == "ssh_runtime_upgrade_required"
            || (self.code == "ssh_launch_failed" && self.message.contains("server_command_unknown"))
    }
}

fn map_home_command_error(error: LaunchError) -> SupervisorError {
    let error: SupervisorError = error.into();
    if error.is_legacy_home_command_unsupported() {
        SupervisorError::new(
            "ssh_runtime_upgrade_required",
            "the remote vibex-server is too old to inspect, attach to, or take over an active Vibex home; update the SSH runtime first",
        )
    } else {
        error
    }
}

impl fmt::Display for SupervisorError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for SupervisorError {}

impl From<LaunchError> for SupervisorError {
    fn from(error: LaunchError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            retryable: error.retryable,
        }
    }
}

pub fn status(
    command: &SshCommand,
    config: &LaunchConfig,
) -> Result<ServerStatus, SupervisorError> {
    let output = run_script(
        command,
        STATUS_SCRIPT,
        &[config.env_file.clone(), config.binary.clone()],
        STATUS_TIMEOUT,
    )?;
    parse_status(&output.stdout_lossy())
}

pub fn parse_status(stdout: &str) -> Result<ServerStatus, SupervisorError> {
    let status: ServerStatus = serde_json::from_str(stdout).map_err(|_| {
        SupervisorError::new(
            "ssh_runtime_status_invalid",
            "the remote runtime returned invalid status JSON",
        )
    })?;
    if status.schema_version != STATUS_SCHEMA_VERSION {
        return Err(SupervisorError::new(
            "ssh_runtime_status_schema_invalid",
            "the remote runtime returned an unsupported status schema",
        ));
    }
    Ok(status)
}

fn send_stop(command: &SshCommand, config: &LaunchConfig) -> Result<StopOutcome, SupervisorError> {
    let output = run_script(
        command,
        STOP_SCRIPT,
        &[config.env_file.clone(), config.binary.clone()],
        STOP_TIMEOUT,
    )?;
    let stdout = output.stdout_lossy();
    let already_stopped = stdout.contains("already_stopped=true");
    let stopped = stdout.contains("stopped=true") || already_stopped;
    if !stopped {
        return Err(SupervisorError::new(
            "ssh_runtime_stop_unconfirmed",
            "the remote runtime did not confirm the stop",
        ));
    }
    Ok(StopOutcome { already_stopped })
}

/// Runs the server's idempotent stop and waits up to `STOP_DEADLINE` for it to exit.
pub fn stop(command: &SshCommand, config: &LaunchConfig) -> Result<StopOutcome, SupervisorError> {
    let outcome = send_stop(command, config)?;
    let deadline = Instant::now() + STOP_DEADLINE;
    loop {
        let current = status(command, config)?;
        if !current.running {
            return Ok(outcome);
        }
        if Instant::now() >= deadline {
            return Err(SupervisorError::retryable(
                "ssh_runtime_still_running",
                "the remote runtime is still running after stop",
            ));
        }
        thread::sleep(STATUS_POLL);
    }
}

/// Builds up to `attempts` (clamped to `1..=MAX_PORT_ATTEMPTS`) candidate
/// remote runtime ports starting at `preferred`.
///
/// `DEFAULT_OPERATOR_PORT` (8766) is skipped because `vibex-server` shares the
/// desktop runtime and binds Operator Access there before `RemoteGateway`
/// binds `VIBEX_BIND_ADDR`: falling back from a busy 8765 onto 8766 passes
/// preflight while the server is stopped, then self-collides with `AddrInUse`
/// as soon as Operator Access is enabled.
pub fn candidate_remote_ports(preferred: u16, attempts: u16) -> Vec<u16> {
    let limit = usize::from(attempts.clamp(1, MAX_PORT_ATTEMPTS));
    let mut ports = Vec::with_capacity(limit);
    let mut port = preferred.max(1);
    while ports.len() < limit {
        if port != DEFAULT_OPERATOR_PORT {
            ports.push(port);
        }
        let Some(next) = port.checked_add(1) else {
            break;
        };
        port = next;
    }
    ports
}

/// Picks the first port from [`candidate_remote_ports`] that `ss` reports free.
/// `unknown` is an error: the caller can still attempt a start and handle the
/// race through the launcher.
pub fn select_free_port(
    command: &SshCommand,
    preferred: u16,
    attempts: u16,
) -> Result<u16, SupervisorError> {
    for port in candidate_remote_ports(preferred, attempts) {
        let output = run_script(command, PORT_SCRIPT, &[port.to_string()], STATUS_TIMEOUT)?;
        let stdout = output.stdout_lossy();
        if stdout.contains("free") {
            return Ok(port);
        }
        if stdout.contains("unknown") {
            return Err(SupervisorError::new(
                "ssh_runtime_port_unknown",
                "the remote host could not report port availability",
            ));
        }
    }
    Err(SupervisorError::new(
        "ssh_runtime_no_free_port",
        "no free remote runtime port was found",
    ))
}

/// Writes env, starts the runtime, and waits for `running=true, health=ok` on
/// `config.remote_port` for `config.runtime_home`.
///
/// A healthy runtime bound to a different port or serving a different data
/// directory is not usable: the tunnel, the pairing endpoint, the TLS
/// certificate and the env file all follow `config.remote_port` and
/// `config.runtime_home`. It is stopped through the previous env file before
/// `write_env` overwrites it, then restarted on the requested home and port.
/// A home whose lock is held by another process (such as a local Vibex desktop
/// app) fails immediately with `ssh_runtime_home_locked`.
pub fn ensure_started(
    command: &SshCommand,
    config: &LaunchConfig,
) -> Result<ServerStatus, SupervisorError> {
    if let Ok(current) = status(command, config) {
        if current.is_healthy_for(config.remote_port, &config.runtime_home) {
            // Refresh the env so the next start (manual or after a reboot) uses
            // this profile's roots, but leave the running process alone.
            write_env(command, config)?;
            return Ok(current);
        }
        if homes_equal(&current.home, &config.runtime_home) && current.is_home_locked() {
            return Err(SupervisorError::new(
                "ssh_runtime_home_locked",
                home_locked_message(&config.runtime_home),
            ));
        }
        if !homes_equal(&current.home, &config.runtime_home)
            && current.running
            && current.pid.is_some()
            && current.port == config.remote_port
        {
            // The host is still running a managed runtime for the previous data
            // directory on our target port. Stop it while `runtime.env` still
            // names that directory so it releases `config.remote_port` and
            // `runtime.pid` cleanly. Unrelated standalone servers on other
            // ports (e.g. a server this profile previously attached to) are
            // left untouched.
            ensure_stopped(command, config)?;
        }
    }
    let mut outcome = start(command, config)?;
    if outcome.state == LaunchState::HomeLocked {
        return Err(SupervisorError::new(
            "ssh_runtime_home_locked",
            home_locked_message(&config.runtime_home),
        ));
    }
    if outcome.state == LaunchState::PortConflict {
        // The runtime that owns this home predates the profile and still holds
        // the old port. `start` reads its own state file, so the env rewrite
        // alone never moves it. Stop it through the same env file, then start
        // again on the port this connection uses.
        ensure_stopped(command, config)?;
        outcome = start(command, config)?;
        if outcome.state == LaunchState::HomeLocked {
            return Err(SupervisorError::new(
                "ssh_runtime_home_locked",
                home_locked_message(&config.runtime_home),
            ));
        }
        if outcome.state == LaunchState::PortConflict {
            return Err(SupervisorError::retryable(
                "ssh_runtime_port_conflict",
                "the remote runtime is still bound to another port after a restart",
            ));
        }
    }
    if outcome.state == LaunchState::PidAlive {
        let current = status(command, config)?;
        if current.is_home_locked() {
            return Err(SupervisorError::new(
                "ssh_runtime_home_locked",
                home_locked_message(&config.runtime_home),
            ));
        }
        if !current.running {
            // `runtime.pid` still points at a `vibex-server` from an earlier
            // data directory after `runtime.env` already moved. Stop that stale
            // process so the requested home can bind `config.remote_port`.
            stop_pid(command, config)?;
            outcome = start(command, config)?;
            if outcome.state == LaunchState::HomeLocked {
                return Err(SupervisorError::new(
                    "ssh_runtime_home_locked",
                    home_locked_message(&config.runtime_home),
                ));
            }
        }
    }
    let started_at = Instant::now();
    let deadline = started_at + START_DEADLINE;
    let lock_grace_deadline = started_at + LOCK_STARTUP_GRACE;
    loop {
        let current = status(command, config)?;
        if current.is_healthy_for(config.remote_port, &config.runtime_home) {
            return Ok(current);
        }
        if current.is_home_locked()
            && (outcome.state != LaunchState::Started || Instant::now() >= lock_grace_deadline)
        {
            return Err(SupervisorError::new(
                "ssh_runtime_home_locked",
                home_locked_message(&config.runtime_home),
            ));
        }
        if !current.running
            && matches!(
                outcome.state,
                LaunchState::AlreadyRunning | LaunchState::PidAlive
            )
        {
            return Err(SupervisorError::new(
                "ssh_runtime_start_failed",
                "the remote runtime is not running",
            ));
        }
        if Instant::now() >= deadline {
            return Err(SupervisorError::retryable(
                "ssh_runtime_health_timeout",
                "the remote runtime did not become healthy in time",
            ));
        }
        thread::sleep(STATUS_POLL);
    }
}

/// Stops the runtime and waits until status reports it down.
pub fn ensure_stopped(
    command: &SshCommand,
    config: &LaunchConfig,
) -> Result<StopOutcome, SupervisorError> {
    let current = status(command, config)?;
    if !current.running {
        return Ok(StopOutcome {
            already_stopped: true,
        });
    }
    let outcome = send_stop(command, config)?;
    let deadline = Instant::now() + STOP_DEADLINE;
    loop {
        let current = status(command, config)?;
        if !current.running {
            return Ok(outcome);
        }
        if Instant::now() >= deadline {
            return Err(SupervisorError::retryable(
                "ssh_runtime_stop_timeout",
                "the remote runtime did not stop in time",
            ));
        }
        thread::sleep(STATUS_POLL);
    }
}

/// Inspects whoever currently owns `config.runtime_home` on the remote host
/// via `vibex-server home inspect --json`.
pub fn inspect_remote_home(
    command: &SshCommand,
    config: &LaunchConfig,
) -> Result<RemoteHomeInspection, SupervisorError> {
    let output = run_script(
        command,
        HOME_INSPECT_SCRIPT,
        &[config.binary.clone(), config.runtime_home.clone()],
        STATUS_TIMEOUT,
    )
    .map_err(map_home_command_error)?;
    let inspection: RemoteHomeInspection =
        serde_json::from_str(&output.stdout_lossy()).map_err(|_| {
            SupervisorError::new(
                "ssh_runtime_home_inspect_invalid",
                "the remote runtime returned invalid home inspection JSON",
            )
        })?;
    if inspection.schema_version != HOME_INSPECT_SCHEMA_VERSION {
        return Err(SupervisorError::new(
            "ssh_runtime_home_inspect_schema_invalid",
            "the remote runtime returned an unsupported home inspection schema",
        ));
    }
    Ok(inspection)
}

/// Cooperatively asks the current owner of `config.runtime_home` to release
/// `.vibex-runtime.lock` via `vibex-server home yield --json`.
pub fn takeover_remote_home(
    command: &SshCommand,
    config: &LaunchConfig,
    requester: &str,
    force: bool,
    timeout_ms: u64,
) -> Result<RemoteHomeYieldOutcome, SupervisorError> {
    let force_flag = if force { "1" } else { "0" };
    let ssh_timeout = Duration::from_millis(timeout_ms.saturating_add(15_000)).max(STATUS_TIMEOUT);
    let output = run_script(
        command,
        HOME_YIELD_SCRIPT,
        &[
            config.binary.clone(),
            config.runtime_home.clone(),
            requester.to_string(),
            force_flag.to_string(),
            timeout_ms.to_string(),
        ],
        ssh_timeout,
    )
    .map_err(map_home_command_error)?;
    let outcome: RemoteHomeYieldOutcome =
        serde_json::from_str(&output.stdout_lossy()).map_err(|_| {
            SupervisorError::new(
                "ssh_runtime_home_yield_invalid",
                "the remote runtime returned invalid home handover JSON",
            )
        })?;
    if outcome.schema_version != HOME_YIELD_SCHEMA_VERSION {
        return Err(SupervisorError::new(
            "ssh_runtime_home_yield_schema_invalid",
            "the remote runtime returned an unsupported home handover schema",
        ));
    }
    Ok(outcome)
}

/// Ensures the current owner of `config.runtime_home` has an active loopback
/// client gateway via `vibex-server home ensure-gateway --json` and returns
/// the gateway port/endpoint for SSH port forwarding.
pub fn ensure_remote_local_gateway(
    command: &SshCommand,
    config: &LaunchConfig,
) -> Result<RemoteHomeGateway, SupervisorError> {
    let output = run_script(
        command,
        HOME_ENSURE_GATEWAY_SCRIPT,
        &[config.binary.clone(), config.runtime_home.clone()],
        STATUS_TIMEOUT,
    )
    .map_err(map_home_command_error)?;
    let envelope: RemoteHomeGatewayEnvelope = serde_json::from_str(&output.stdout_lossy())
        .map_err(|_| {
            SupervisorError::new(
                "ssh_runtime_home_gateway_invalid",
                "the remote runtime returned invalid local gateway JSON",
            )
        })?;
    if envelope.schema_version != HOME_GATEWAY_SCHEMA_VERSION {
        return Err(SupervisorError::new(
            "ssh_runtime_home_gateway_schema_invalid",
            "the remote runtime returned an unsupported local gateway schema",
        ));
    }
    if envelope.local_gateway.port == 0 {
        return Err(SupervisorError::new(
            "ssh_runtime_home_gateway_port_invalid",
            "the remote home owner reported an invalid local gateway port",
        ));
    }
    Ok(envelope.local_gateway)
}

pub const STATUS_SCRIPT: &str = r#"set -eu
envfile=$1
binary=$2
set -a
. "$envfile"
set +a
"$binary" status --json
"#;

pub const STOP_SCRIPT: &str = r#"set -eu
envfile=$1
binary=$2
set -a
. "$envfile"
set +a
"$binary" stop
"#;

pub const HOME_INSPECT_SCRIPT: &str = r#"set -eu
binary=$1
home=$2
VIBEX_HOME="$home" VIBEX_DB_PATH="$home/vibex.db" VIBEX_ACQUIRE_HOME_LOCK="true" \
  "$binary" home inspect --json
"#;

pub const HOME_YIELD_SCRIPT: &str = r#"set -eu
binary=$1
home=$2
requester=$3
force=$4
timeout_ms=$5
if [ "$force" = "1" ]; then
  VIBEX_HOME="$home" VIBEX_DB_PATH="$home/vibex.db" VIBEX_ACQUIRE_HOME_LOCK="true" \
    "$binary" home yield --json --force --requester "$requester" --timeout-ms "$timeout_ms"
else
  VIBEX_HOME="$home" VIBEX_DB_PATH="$home/vibex.db" VIBEX_ACQUIRE_HOME_LOCK="true" \
    "$binary" home yield --json --requester "$requester" --timeout-ms "$timeout_ms"
fi
"#;

pub const HOME_ENSURE_GATEWAY_SCRIPT: &str = r#"set -eu
binary=$1
home=$2
VIBEX_HOME="$home" VIBEX_DB_PATH="$home/vibex.db" VIBEX_ACQUIRE_HOME_LOCK="true" \
  "$binary" home ensure-gateway --json
"#;

pub const PORT_SCRIPT: &str = r#"set -eu
port=$1
if command -v ss >/dev/null 2>&1; then
  if [ "$(ss -ltn "sport = :$port" 2>/dev/null | wc -l)" -gt 1 ]; then
    echo busy
  else
    echo free
  fi
elif command -v lsof >/dev/null 2>&1; then
  if lsof -nP -iTCP:$port -sTCP:LISTEN >/dev/null 2>&1; then
    echo busy
  else
    echo free
  fi
else
  echo unknown
fi
"#;

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::ssh_connection::command::SshCommand;
    #[cfg(unix)]
    use crate::ssh_connection::launch::LaunchConfig;

    #[cfg(unix)]
    fn config() -> LaunchConfig {
        LaunchConfig::new(
            "/home/dev",
            "/home/dev/.local/share/vibex/server",
            &["/home/dev".to_string()],
            8765,
        )
        .unwrap()
    }

    #[test]
    fn parses_healthy_and_stopped_status() {
        let healthy = parse_status(
            r#"{"schemaVersion":"vibex-server-status.v1","running":true,"pid":42,"port":8765,"version":"0.1.0","home":"/home/dev","health":"ok"}"#,
        )
        .unwrap();
        assert!(healthy.is_healthy());
        assert_eq!(healthy.pid, Some(42));

        let stopped = parse_status(
            r#"{"schemaVersion":"vibex-server-status.v1","running":false,"pid":null,"port":8765,"version":"0.1.0","home":"/home/dev","health":"stopped"}"#,
        )
        .unwrap();
        assert!(!stopped.running);
    }

    #[test]
    fn rejects_invalid_status_schema_and_json() {
        assert_eq!(
            parse_status("{}").unwrap_err().code,
            "ssh_runtime_status_invalid"
        );
        let wrong_schema = r#"{"schemaVersion":"v1","running":false,"pid":null,"port":8765,"version":"0.1.0","home":"/home/dev","health":"stopped"}"#;
        assert_eq!(
            parse_status(wrong_schema).unwrap_err().code,
            "ssh_runtime_status_schema_invalid"
        );
    }

    #[cfg(unix)]
    fn fake_ssh(dir: &std::path::Path, body: &str) -> std::path::PathBuf {
        let path = crate::ssh_connection::test_support::unique_path(dir, "fake-ssh");
        crate::ssh_connection::test_support::write_executable(
            &path,
            &format!("#!/bin/sh\n{body}\n"),
        );
        path
    }

    #[cfg(unix)]
    #[test]
    fn status_and_stop_use_the_server_cli() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = fake_ssh(
            dir.path(),
            "script=$(cat)\n\
             case \"$script\" in\n\
               *'\"$binary\" stop'*) echo 'stopped=true';;\n\
               *'status --json'*) echo '{\"schemaVersion\":\"vibex-server-status.v1\",\"running\":false,\"pid\":null,\"port\":8765,\"version\":\"0.1.0\",\"home\":\"/home/dev\",\"health\":\"stopped\"}';;\n\
               *) echo 'env=ok';;\n\
             esac",
        );
        let command = SshCommand::new(&ssh);
        let config = config();
        let current = status(&command, &config).unwrap();
        assert!(!current.running);
        let outcome = stop(&command, &config).unwrap();
        assert!(!outcome.already_stopped);
    }

    #[test]
    fn candidate_remote_ports_skips_default_operator_port() {
        assert_eq!(
            candidate_remote_ports(DEFAULT_REMOTE_PORT, 3),
            vec![8765, 8767, 8768]
        );
        let full = candidate_remote_ports(DEFAULT_REMOTE_PORT, MAX_PORT_ATTEMPTS);
        assert_eq!(full.len(), usize::from(MAX_PORT_ATTEMPTS));
        assert_eq!(full.first(), Some(&8765));
        assert_eq!(full.last(), Some(&8775));
        assert!(!full.contains(&DEFAULT_OPERATOR_PORT));
        assert_eq!(
            candidate_remote_ports(DEFAULT_OPERATOR_PORT, 2),
            vec![8767, 8768]
        );
        assert_eq!(candidate_remote_ports(u16::MAX, 3), vec![u16::MAX]);
    }

    #[cfg(unix)]
    #[test]
    fn select_free_port_reports_busy_then_free() {
        let dir = tempfile::tempdir().unwrap();
        let probed = dir.path().join("probed");
        let ssh = fake_ssh(
            dir.path(),
            &format!(
                "cat >/dev/null\n\
                 printf '%s\\n' \"$*\" >> {probed}\n\
                 case \"$*\" in\n\
                   *'8765'*) echo busy ;;\n\
                   *) echo free ;;\n\
                 esac",
                probed = probed.display()
            ),
        );
        let command = SshCommand::new(&ssh);
        assert_eq!(
            select_free_port(&command, DEFAULT_REMOTE_PORT, 3).unwrap(),
            8767
        );
        let args_log = std::fs::read_to_string(&probed).unwrap();
        assert!(args_log.contains("8765"));
        assert!(args_log.contains("8767"));
        assert!(!args_log.contains(&DEFAULT_OPERATOR_PORT.to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn ensure_started_waits_for_healthy_status() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = fake_ssh(
            dir.path(),
            "script=$(cat)\n\
             case \"$script\" in\n\
               *'env=ok'*) echo 'env=ok';;\n\
               *'launch=started'*) echo 'launch=started pid=7';;\n\
               *'status --json'*) echo '{\"schemaVersion\":\"vibex-server-status.v1\",\"running\":true,\"pid\":7,\"port\":8765,\"version\":\"0.1.0\",\"home\":\"/home/dev/.local/share/vibex/server/home\",\"health\":\"ok\"}';;\n\
               *) echo 'ok';;\n\
             esac",
        );
        let command = SshCommand::new(&ssh);
        let status = ensure_started(&command, &config()).unwrap();
        assert!(status.is_healthy());
        assert_eq!(status.pid, Some(7));
    }

    #[cfg(unix)]
    #[test]
    fn ensure_stopped_reports_already_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = fake_ssh(
            dir.path(),
            "cat >/dev/null\necho '{\"schemaVersion\":\"vibex-server-status.v1\",\"running\":false,\"pid\":null,\"port\":8765,\"version\":\"0.1.0\",\"home\":\"/home/dev/.local/share/vibex/server/home\",\"health\":\"stopped\"}'",
        );
        let command = SshCommand::new(&ssh);
        let outcome = ensure_stopped(&command, &config()).unwrap();
        assert!(outcome.already_stopped);
    }

    #[test]
    fn scripts_keep_the_managed_env_contract() {
        assert!(STATUS_SCRIPT.contains("status --json"));
        assert!(STOP_SCRIPT.contains(" stop"));
        assert!(PORT_SCRIPT.contains("ss -ltn"));
    }

    #[test]
    fn healthy_status_on_another_port_or_home_is_not_this_connection() {
        let status = parse_status(
            r#"{"schemaVersion":"vibex-server-status.v1","running":true,"pid":42,"port":8766,"version":"0.1.0","home":"/home/dev/.vibex/a","health":"ok"}"#,
        )
        .unwrap();
        assert!(status.is_healthy());
        assert!(!status.is_healthy_on(8767));
        assert!(status.is_healthy_on(8766));
        assert!(status.is_healthy_for(8766, "/home/dev/.vibex/a/"));
        assert!(!status.is_healthy_for(8766, "/home/dev/.vibex/b"));
    }

    #[test]
    fn locked_home_status_is_never_treated_as_healthy() {
        let current_locked = parse_status(
            r#"{"schemaVersion":"vibex-server-status.v1","running":true,"pid":null,"port":0,"version":"0.1.10","home":"/Users/dev/.vibex/desktop-rc","health":"locked"}"#,
        )
        .unwrap();
        assert!(!current_locked.is_healthy());
        assert!(current_locked.is_home_locked());

        // Older servers probed configured_port even when only a desktop lock
        // was held, reporting running=true, pid=null, health="ok".
        let legacy_locked = parse_status(
            r#"{"schemaVersion":"vibex-server-status.v1","running":true,"pid":null,"port":8766,"version":"0.1.10","home":"/Users/dev/.vibex/desktop-rc","health":"ok"}"#,
        )
        .unwrap();
        assert!(!legacy_locked.is_healthy());
        assert!(!legacy_locked.is_healthy_for(8766, "/Users/dev/.vibex/desktop-rc"));
        assert!(legacy_locked.is_home_locked());
    }

    /// The production failure: a runtime left over from an earlier profile keeps
    /// owning the home and serves the old port, while the profile, the env file
    /// and the tunnel all moved to the next free port. Reporting that runtime as
    /// started makes pairing dial a closed loopback port and fail with
    /// `remote_http_unreachable`. `ensure_started` must stop it and restart on
    /// the requested port instead.
    #[cfg(unix)]
    #[test]
    fn ensure_started_restarts_a_runtime_bound_to_another_port() {
        let dir = tempfile::tempdir().unwrap();
        let calls = dir.path().join("calls");
        let running = dir.path().join("running-port");
        std::fs::write(&running, "8766").unwrap();
        let ssh = fake_ssh(
            dir.path(),
            &format!(
                "script=$(cat)\n\
                 wanted=8767\n\
                 case \"$script\" in\n\
                   *launch=already_running*)\n\
                     current=$(cat {running} 2>/dev/null || true)\n\
                     if [ -n \"$current\" ] && [ \"$current\" = \"$wanted\" ]; then\n\
                       echo 'launch=already_running'\n\
                     elif [ -n \"$current\" ]; then\n\
                       echo \"launch=port_conflict port=$current wanted=$wanted\"\n\
                     else\n\
                       echo \"$wanted\" > {running}\n\
                       echo 'launch=started pid=7'\n\
                     fi ;;\n\
                   *'\"$binary\" stop'*)\n\
                     rm -f {running}\n\
                     echo 'stopped=true' >> {calls}\n\
                     echo 'stopped=true' ;;\n\
                   *env=ok*)\n\
                     echo 'env=ok' ;;\n\
                   *'status --json'*)\n\
                     current=$(cat {running} 2>/dev/null || true)\n\
                     if [ -n \"$current\" ]; then\n\
                       echo \"{{\\\"schemaVersion\\\":\\\"vibex-server-status.v1\\\",\\\"running\\\":true,\\\"pid\\\":7,\\\"port\\\":$current,\\\"version\\\":\\\"0.1.0\\\",\\\"home\\\":\\\"/home/dev/.local/share/vibex/server/home\\\",\\\"health\\\":\\\"ok\\\"}}\"\n\
                     else\n\
                       echo '{{\"schemaVersion\":\"vibex-server-status.v1\",\"running\":false,\"pid\":null,\"port\":8767,\"version\":\"0.1.0\",\"home\":\"/home/dev/.local/share/vibex/server/home\",\"health\":\"stopped\"}}'\n\
                     fi ;;\n\
                   *) echo 'ok';;\n\
                 esac",
                running = running.display(),
                calls = calls.display(),
            ),
        );
        let command = SshCommand::new(&ssh);
        let launch = LaunchConfig::new(
            "/home/dev",
            "/home/dev/.local/share/vibex/server",
            &["/home/dev".to_string()],
            8767,
        )
        .unwrap();
        let status = ensure_started(&command, &launch).unwrap();
        assert!(status.is_healthy_for(8767, &launch.runtime_home));
        assert_eq!(status.pid, Some(7));
        // The stale runtime was stopped before the replacement started.
        let log = std::fs::read_to_string(&calls).unwrap();
        assert!(
            log.contains("stopped=true"),
            "the old runtime must be stopped: {log}"
        );
        assert_eq!(std::fs::read_to_string(&running).unwrap().trim(), "8767");
    }

    /// A healthy runtime already bound to the requested port and home is
    /// adopted as-is: connecting to a host twice must not restart it.
    #[cfg(unix)]
    #[test]
    fn ensure_started_keeps_a_runtime_on_the_requested_port() {
        let dir = tempfile::tempdir().unwrap();
        let calls = dir.path().join("calls");
        let ssh = fake_ssh(
            dir.path(),
            &format!(
                "script=$(cat)\n\
                 case \"$script\" in\n\
                   *'\"$binary\" stop'*) echo 'stopped=true' >> {calls} ;;\n\
                   *'launch=started'*) echo 'launch=started pid=9' >> {calls} ;;\n\
                 esac\n\
                 case \"$script\" in\n\
                   *'env=ok'*) echo 'env=ok' ;;\n\
                   *'status --json'*) echo '{{\"schemaVersion\":\"vibex-server-status.v1\",\"running\":true,\"pid\":9,\"port\":8767,\"version\":\"0.1.0\",\"home\":\"/home/dev/.local/share/vibex/server/home\",\"health\":\"ok\"}}' ;;\n\
                   *) echo 'ok' ;;\n\
                 esac",
                calls = calls.display(),
            ),
        );
        let command = SshCommand::new(&ssh);
        let launch = LaunchConfig::new(
            "/home/dev",
            "/home/dev/.local/share/vibex/server",
            &["/home/dev".to_string()],
            8767,
        )
        .unwrap();
        let status = ensure_started(&command, &launch).unwrap();
        assert_eq!(status.pid, Some(9));
        assert!(!calls.exists(), "a healthy runtime must not be restarted");
    }

    /// Switching a profile to a different runtime data directory must stop the
    /// live server serving the previous home before rewriting `runtime.env` and
    /// starting the new home; otherwise pairing mints a certificate for the new
    /// home while the tunnel reaches the old server and fails TLS pinning.
    #[cfg(unix)]
    #[test]
    fn ensure_started_stops_previous_home_before_starting_adopted_home() {
        let dir = tempfile::tempdir().unwrap();
        let active_home = dir.path().join("active-home");
        let events = dir.path().join("events");
        std::fs::write(&active_home, "/home/dev/.local/share/vibex/server/home").unwrap();
        let ssh = fake_ssh(
            dir.path(),
            &format!(
                "script=$(cat)\n\
                 case \"$script\" in\n\
                   *'\"$binary\" stop'*)\n\
                     cur=$(cat {active_home} 2>/dev/null || true)\n\
                     echo \"stop:$cur\" >> {events}\n\
                     rm -f {active_home}\n\
                     echo 'stopped=true' ;;\n\
                   *env=ok*)\n\
                     echo 'env' >> {events}\n\
                     echo 'env=ok' ;;\n\
                   *launch=already_running*)\n\
                     echo '/home/dev/.vibex/desktop-stable' > {active_home}\n\
                     echo 'start:/home/dev/.vibex/desktop-stable' >> {events}\n\
                     echo 'launch=started pid=42' ;;\n\
                   *'status --json'*)\n\
                     cur=$(cat {active_home} 2>/dev/null || true)\n\
                     if [ -n \"$cur\" ]; then\n\
                       echo \"{{\\\"schemaVersion\\\":\\\"vibex-server-status.v1\\\",\\\"running\\\":true,\\\"pid\\\":42,\\\"port\\\":8766,\\\"version\\\":\\\"0.1.10\\\",\\\"home\\\":\\\"$cur\\\",\\\"health\\\":\\\"ok\\\"}}\"\n\
                     else\n\
                       echo '{{\"schemaVersion\":\"vibex-server-status.v1\",\"running\":false,\"pid\":null,\"port\":8766,\"version\":\"0.1.10\",\"home\":\"/home/dev/.vibex/desktop-stable\",\"health\":\"stopped\"}}'\n\
                     fi ;;\n\
                   *) echo 'ok' ;;\n\
                 esac",
                active_home = active_home.display(),
                events = events.display(),
            ),
        );
        let command = SshCommand::new(&ssh);
        let launch = LaunchConfig::new(
            "/home/dev",
            "/home/dev/.local/share/vibex/server",
            &["/home/dev".to_string()],
            8766,
        )
        .unwrap()
        .with_runtime_home("/home/dev/.vibex/desktop-stable");
        let status = ensure_started(&command, &launch).unwrap();
        assert!(status.is_healthy_for(8766, "/home/dev/.vibex/desktop-stable"));
        let log = std::fs::read_to_string(&events).unwrap();
        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(
            lines,
            vec![
                "stop:/home/dev/.local/share/vibex/server/home",
                "env",
                "start:/home/dev/.vibex/desktop-stable",
            ],
            "the previous home must be stopped before env rewrite and new start: {log}"
        );
    }

    /// Switching away from a previously attached standalone server on another
    /// home and port must not stop that unrelated server: `runtime.env` still
    /// names the attached directory until `start` rewrites it, so only a
    /// process occupying `config.remote_port` should be stopped.
    #[cfg(unix)]
    #[test]
    fn ensure_started_does_not_stop_unrelated_server_on_another_home_and_port() {
        let dir = tempfile::tempdir().unwrap();
        let active_home = dir.path().join("active-home");
        let events = dir.path().join("events");
        std::fs::write(&active_home, "/home/dev/.vibex/desktop-preview").unwrap();
        let ssh = fake_ssh(
            dir.path(),
            &format!(
                "script=$(cat)\n\
                 case \"$script\" in\n\
                   *'\"$binary\" stop'*)\n\
                     echo 'stop' >> {events}\n\
                     echo 'stopped=true' ;;\n\
                   *env=ok*)\n\
                     echo 'env' >> {events}\n\
                     echo 'env=ok' ;;\n\
                   *launch=already_running*)\n\
                     echo '/home/dev/.local/share/vibex/server/home' > {active_home}\n\
                     echo 'start' >> {events}\n\
                     echo 'launch=started pid=88' ;;\n\
                   *'status --json'*)\n\
                     cur=$(cat {active_home})\n\
                     if [ \"$cur\" = '/home/dev/.vibex/desktop-preview' ]; then\n\
                       echo '{{\"schemaVersion\":\"vibex-server-status.v1\",\"running\":true,\"pid\":55,\"port\":9001,\"version\":\"0.2.0\",\"home\":\"/home/dev/.vibex/desktop-preview\",\"health\":\"ok\"}}'\n\
                     else\n\
                       echo '{{\"schemaVersion\":\"vibex-server-status.v1\",\"running\":true,\"pid\":88,\"port\":8765,\"version\":\"0.2.0\",\"home\":\"/home/dev/.local/share/vibex/server/home\",\"health\":\"ok\"}}'\n\
                     fi ;;\n\
                   *) echo 'ok' ;;\n\
                 esac",
                active_home = active_home.display(),
                events = events.display(),
            ),
        );
        let command = SshCommand::new(&ssh);
        let launch = LaunchConfig::new(
            "/home/dev",
            "/home/dev/.local/share/vibex/server",
            &["/home/dev".to_string()],
            8765,
        )
        .unwrap();
        let status = ensure_started(&command, &launch).unwrap();
        assert!(status.is_healthy_for(8765, "/home/dev/.local/share/vibex/server/home"));
        let log = std::fs::read_to_string(&events).unwrap();
        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(
            lines,
            vec!["env", "start"],
            "unrelated standalone server on another home/port must not be stopped: {log}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn ensure_started_fails_fast_when_target_home_is_locked_by_another_app() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = fake_ssh(
            dir.path(),
            "script=$(cat)\n\
             case \"$script\" in\n\
               *'status --json'*) echo '{\"schemaVersion\":\"vibex-server-status.v1\",\"running\":true,\"pid\":null,\"port\":8766,\"version\":\"0.1.10\",\"home\":\"/Users/dev/.vibex/desktop-rc\",\"health\":\"ok\"}' ;;\n\
               *) echo 'unexpected' ;;\n\
             esac",
        );
        let command = SshCommand::new(&ssh);
        let launch = LaunchConfig::new(
            "/Users/dev",
            "/Users/dev/.local/share/vibex/server",
            &["/Users/dev".to_string()],
            8766,
        )
        .unwrap()
        .with_runtime_home("/Users/dev/.vibex/desktop-rc");
        let error = ensure_started(&command, &launch).unwrap_err();
        assert_eq!(error.code, "ssh_runtime_home_locked");
        assert!(!error.retryable);
    }

    #[cfg(unix)]
    #[test]
    fn ensure_started_waits_through_starting_and_transient_lock_before_server_state_appears() {
        let dir = tempfile::tempdir().unwrap();
        let polls = dir.path().join("polls");
        std::fs::write(&polls, "0").unwrap();
        let ssh = fake_ssh(
            dir.path(),
            &format!(
                "script=$(cat)\n\
                 case \"$script\" in\n\
                   *'launch=started'*) echo 'launch=started pid=12492' ;;\n\
                   *'status --json'*)\n\
                     n=$(cat {polls})\n\
                     n=$((n + 1))\n\
                     echo \"$n\" > {polls}\n\
                     if [ \"$n\" -eq 1 ]; then\n\
                       echo '{{\"schemaVersion\":\"vibex-server-status.v1\",\"running\":false,\"pid\":null,\"port\":8765,\"version\":\"0.1.10\",\"home\":\"/Users/dev/.local/share/vibex/server/home\",\"health\":\"stopped\"}}'\n\
                     elif [ \"$n\" -eq 2 ]; then\n\
                       echo '{{\"schemaVersion\":\"vibex-server-status.v1\",\"running\":true,\"pid\":null,\"port\":0,\"version\":\"0.1.10\",\"home\":\"/Users/dev/.local/share/vibex/server/home\",\"health\":\"locked\"}}'\n\
                     elif [ \"$n\" -eq 3 ]; then\n\
                       echo '{{\"schemaVersion\":\"vibex-server-status.v1\",\"running\":true,\"pid\":12492,\"port\":8765,\"version\":\"0.1.10\",\"home\":\"/Users/dev/.local/share/vibex/server/home\",\"health\":\"starting\"}}'\n\
                     else\n\
                       echo '{{\"schemaVersion\":\"vibex-server-status.v1\",\"running\":true,\"pid\":12492,\"port\":8765,\"version\":\"0.1.10\",\"home\":\"/Users/dev/.local/share/vibex/server/home\",\"health\":\"ok\"}}'\n\
                     fi ;;\n\
                   *) echo 'ok' ;;\n\
                 esac",
                polls = polls.display()
            ),
        );
        let command = SshCommand::new(&ssh);
        let launch = LaunchConfig::new(
            "/Users/dev",
            "/Users/dev/.local/share/vibex/server",
            &["/Users/dev".to_string()],
            8765,
        )
        .unwrap();
        let status = ensure_started(&command, &launch).unwrap();
        assert!(status.is_healthy_for(8765, "/Users/dev/.local/share/vibex/server/home"));
        assert_eq!(status.pid, Some(12492));
    }

    #[test]
    fn detects_legacy_server_without_home_subcommand() {
        let legacy = SupervisorError::new(
            "ssh_launch_failed",
            "the remote command failed: Error: VibexError { category: Validation, code: \"server_command_unknown\", message: \"unknown vibex-server command; use --help\" }",
        );
        assert!(legacy.is_legacy_home_command_unsupported());

        let mapped = SupervisorError::new("ssh_runtime_upgrade_required", "update required");
        assert!(mapped.is_legacy_home_command_unsupported());

        let other = SupervisorError::new("ssh_launch_failed", "connection reset by peer");
        assert!(!other.is_legacy_home_command_unsupported());
    }

    #[cfg(unix)]
    #[test]
    fn home_commands_map_legacy_server_command_unknown_to_upgrade_required() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = fake_ssh(
            dir.path(),
            "cat >/dev/null\n\
             echo 'Error: VibexError { category: Validation, code: \"server_command_unknown\", message: \"unknown vibex-server command; use --help\", recovery_hint: None, correlation_id: None, diagnostics: [] }' >&2\n\
             exit 1",
        );
        let command = SshCommand::new(&ssh);
        let config = config();

        let inspect_err = inspect_remote_home(&command, &config).unwrap_err();
        assert_eq!(inspect_err.code, "ssh_runtime_upgrade_required");
        assert!(inspect_err.is_legacy_home_command_unsupported());

        let gateway_err = ensure_remote_local_gateway(&command, &config).unwrap_err();
        assert_eq!(gateway_err.code, "ssh_runtime_upgrade_required");
        assert!(gateway_err.is_legacy_home_command_unsupported());

        let yield_err =
            takeover_remote_home(&command, &config, "vibex-ssh-remote", true, 5_000).unwrap_err();
        assert_eq!(yield_err.code, "ssh_runtime_upgrade_required");
        assert!(yield_err.is_legacy_home_command_unsupported());
    }

    #[cfg(unix)]
    #[test]
    fn inspect_remote_home_parses_vibex_server_payload() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = fake_ssh(
            dir.path(),
            "cat >/dev/null\n\
             echo '{\"schemaVersion\":\"vibex-home-inspect.v1\",\"home\":\"/home/dev/.vibex/desktop-preview\",\"locked\":true,\"ownerKind\":\"desktop\",\"version\":\"0.1.15\",\"processId\":4066650,\"activeAgentTurns\":1,\"activeTerminals\":2,\"connectedClients\":1,\"isParked\":false,\"canAttach\":true,\"canYield\":true,\"controllable\":true,\"localGateway\":{\"endpoint\":\"https://127.0.0.1:1429\",\"port\":1429,\"tlsMode\":\"pinned_certificate\",\"pinnedCertificate\":true}}'",
        );
        let command = SshCommand::new(&ssh);
        let inspection = inspect_remote_home(&command, &config()).unwrap();
        assert_eq!(inspection.schema_version, HOME_INSPECT_SCHEMA_VERSION);
        assert_eq!(inspection.home, "/home/dev/.vibex/desktop-preview");
        assert!(inspection.locked);
        assert_eq!(inspection.owner_kind.as_deref(), Some("desktop"));
        assert_eq!(inspection.version.as_deref(), Some("0.1.15"));
        assert_eq!(inspection.process_id, Some(4066650));
        assert_eq!(inspection.active_agent_turns, 1);
        assert_eq!(inspection.active_terminals, 2);
        assert_eq!(inspection.connected_clients, 1);
        assert!(inspection.can_attach);
        assert!(inspection.can_yield);
        assert!(inspection.controllable);
        assert_eq!(
            inspection.local_gateway,
            Some(RemoteHomeGateway {
                endpoint: "https://127.0.0.1:1429".to_string(),
                port: 1429,
                tls_mode: "pinned_certificate".to_string(),
                pinned_certificate: true,
            })
        );

        let wrong_schema_ssh = fake_ssh(
            dir.path(),
            "cat >/dev/null\n\
             echo '{\"schemaVersion\":\"vibex-server-home-inspect.v1\",\"home\":\"/home/dev\",\"locked\":true}'",
        );
        let err = inspect_remote_home(&SshCommand::new(&wrong_schema_ssh), &config()).unwrap_err();
        assert_eq!(err.code, "ssh_runtime_home_inspect_schema_invalid");
    }

    #[cfg(unix)]
    #[test]
    fn ensure_remote_local_gateway_parses_vibex_server_payload() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = fake_ssh(
            dir.path(),
            "cat >/dev/null\n\
             echo '{\"schemaVersion\":\"vibex-home-gateway.v1\",\"ownerKind\":\"desktop\",\"localGateway\":{\"endpoint\":\"https://127.0.0.1:1429\",\"port\":1429,\"tlsMode\":\"pinned_certificate\",\"pinnedCertificate\":true}}'",
        );
        let gateway = ensure_remote_local_gateway(&SshCommand::new(&ssh), &config()).unwrap();
        assert_eq!(
            gateway,
            RemoteHomeGateway {
                endpoint: "https://127.0.0.1:1429".to_string(),
                port: 1429,
                tls_mode: "pinned_certificate".to_string(),
                pinned_certificate: true,
            }
        );

        let zero_port_ssh = fake_ssh(
            dir.path(),
            "cat >/dev/null\n\
             echo '{\"schemaVersion\":\"vibex-home-gateway.v1\",\"ownerKind\":\"desktop\",\"localGateway\":{\"endpoint\":\"https://127.0.0.1:0\",\"port\":0,\"tlsMode\":\"pinned_certificate\",\"pinnedCertificate\":true}}'",
        );
        let err =
            ensure_remote_local_gateway(&SshCommand::new(&zero_port_ssh), &config()).unwrap_err();
        assert_eq!(err.code, "ssh_runtime_home_gateway_port_invalid");
    }

    #[cfg(unix)]
    #[test]
    fn takeover_remote_home_parses_vibex_server_payload() {
        let dir = tempfile::tempdir().unwrap();
        let yielded_ssh = fake_ssh(
            dir.path(),
            "cat >/dev/null\n\
             echo '{\"schemaVersion\":\"vibex-home-yield.v1\",\"status\":\"yielded\"}'",
        );
        let yielded = takeover_remote_home(
            &SshCommand::new(&yielded_ssh),
            &config(),
            "ssh",
            true,
            5_000,
        )
        .unwrap();
        assert_eq!(yielded.schema_version, HOME_YIELD_SCHEMA_VERSION);
        assert_eq!(yielded.status, "yielded");
        assert!(yielded.inspection.is_none());

        let busy_ssh = fake_ssh(
            dir.path(),
            "cat >/dev/null\n\
             echo '{\"schemaVersion\":\"vibex-home-yield.v1\",\"status\":\"busy\",\"reason\":\"active work\",\"inspection\":{\"schemaVersion\":\"vibex-home-inspect.v1\",\"home\":\"/home/dev\",\"locked\":true,\"ownerKind\":\"server\",\"activeAgentTurns\":1,\"activeTerminals\":0,\"connectedClients\":1,\"isParked\":false,\"canAttach\":true,\"canYield\":true,\"controllable\":true}}'",
        );
        let busy =
            takeover_remote_home(&SshCommand::new(&busy_ssh), &config(), "ssh", false, 5_000)
                .unwrap();
        assert_eq!(busy.status, "busy");
        assert_eq!(busy.reason.as_deref(), Some("active work"));
        assert_eq!(
            busy.inspection
                .as_ref()
                .and_then(|item| item.owner_kind.as_deref()),
            Some("server")
        );
    }
}
