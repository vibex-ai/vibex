//! Runtime paths, env file and detached start for an installed server.
//!
//! The scripts are fixed POSIX `sh`; paths, ports and env values arrive as
//! positional arguments. `setsid` is used on Linux so the runtime survives the
//! SSH session that started it.

use std::fmt;
use std::time::Duration;

use vibex_desktop_model::NetworkProxyUiState;

use super::command::{SshCommand, SshOutput};
use super::error::SshFailure;

const MAX_PATH_CHARS: usize = 1024;
const MAX_WORKSPACE_ROOTS: usize = 64;
const ENV_TIMEOUT: Duration = Duration::from_secs(30);
const START_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchConfig {
    pub remote_install_root: String,
    pub remote_home: String,
    pub runtime_home: String,
    pub env_file: String,
    pub log_file: String,
    pub pid_file: String,
    pub binary: String,
    pub workspace_roots: Vec<String>,
    pub remote_port: u16,
    /// The outbound proxy the remote runtime should route its own network work
    /// through. The reader configures it here, on the machine they are sitting
    /// at; SSH forwards no environment, so it only reaches the remote host
    /// through the env file this config writes.
    pub network_proxy: NetworkProxyUiState,
    /// macOS-only: use a user LaunchAgent instead of `nohup`.
    pub launch_agent_label: Option<String>,
}

impl LaunchConfig {
    pub fn new(
        remote_home: &str,
        remote_install_root: &str,
        workspace_roots: &[String],
        remote_port: u16,
    ) -> Result<Self, LaunchError> {
        validate_remote_path("remoteHome", remote_home)?;
        validate_remote_path("remoteInstallRoot", remote_install_root)?;
        if workspace_roots.is_empty() || workspace_roots.len() > MAX_WORKSPACE_ROOTS {
            return Err(LaunchError::new(
                "ssh_launch_workspace_invalid",
                "at least one workspace root is required",
            ));
        }
        for root in workspace_roots {
            validate_remote_path("workspaceRoot", root)?;
            if root.contains(':') {
                return Err(LaunchError::new(
                    "ssh_launch_workspace_invalid",
                    "workspace roots must not contain ':'",
                ));
            }
        }
        if remote_port == 0 {
            return Err(LaunchError::new(
                "ssh_launch_port_invalid",
                "the remote runtime port must not be zero",
            ));
        }
        let runtime_home = format!("{remote_install_root}/home");
        let state_root = format!("{remote_home}/.local/state/vibex/server");
        Ok(Self {
            remote_install_root: remote_install_root.to_string(),
            remote_home: remote_home.to_string(),
            runtime_home,
            env_file: format!("{state_root}/runtime.env"),
            log_file: format!("{state_root}/server.log"),
            pid_file: format!("{state_root}/runtime.pid"),
            binary: format!("{remote_install_root}/current/vibex-server"),
            workspace_roots: workspace_roots.to_vec(),
            remote_port,
            // The proxy is a preference of the desktop process, not of this
            // launch, so the config starts from whatever that process has
            // applied. Callers that know better override it explicitly.
            network_proxy: vibex_desktop_runtime::network_proxy::current_settings(),
            launch_agent_label: None,
        })
    }

    pub fn with_launch_agent(mut self, label: impl Into<String>) -> Self {
        self.launch_agent_label = Some(label.into());
        self
    }

    /// Points the runtime at an existing home instead of the managed one.
    ///
    /// The constructor derives `{install_root}/home` because provisioning owns
    /// that directory. Adopting another one — the host's own desktop data, say
    /// — is a per-connection choice, and the profile has already rejected
    /// relative and `..` paths before a launch sees them.
    pub fn with_runtime_home(mut self, runtime_home: impl Into<String>) -> Self {
        let runtime_home = runtime_home.into();
        let trimmed = runtime_home.trim();
        if !trimmed.is_empty() {
            self.runtime_home = expand_remote_home(trimmed, &self.remote_home);
        }
        self
    }

    pub fn env_pairs(&self) -> Vec<(&'static str, String)> {
        let mut pairs = vec![
            ("VIBEX_HOME", self.runtime_home.clone()),
            ("VIBEX_DB_PATH", format!("{}/vibex.db", self.runtime_home)),
            ("VIBEX_BIND_ADDR", format!("127.0.0.1:{}", self.remote_port)),
            ("VIBEX_DEPLOYMENT_MODE", "lan".to_string()),
            ("VIBEX_TLS_MODE", "pinned_certificate".to_string()),
            (
                "VIBEX_PUBLIC_HOST",
                format!("127.0.0.1:{}", self.remote_port),
            ),
            ("VIBEX_WORKSPACE_ROOTS", self.workspace_roots.join(":")),
            ("VIBEX_PROVIDER_SECRET_STORE", "file".to_string()),
            ("VIBEX_ACQUIRE_HOME_LOCK", "true".to_string()),
        ];
        // The reader's proxy is a desktop preference, so it does not reach the
        // remote host on its own: SSH forwards no environment, and the
        // launcher's own process variables die with the session. Publishing a
        // routable proxy in the env file lets the remote runtime — and managed
        // Agent installs — take the same route. Loopback custom proxies
        // (127.0.0.1 / localhost / ::1) point at a proxy running on the desktop
        // machine itself and are unreachable on the remote host, so skip them.
        if !is_loopback_custom_proxy(&self.network_proxy) {
            pairs.extend(vibex_desktop_runtime::network_proxy::environment_pairs(
                &self.network_proxy,
            ));
        }
        pairs
    }

    pub fn with_port(&self, remote_port: u16) -> Self {
        let mut next = self.clone();
        next.remote_port = remote_port;
        next
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchState {
    Started,
    AlreadyRunning,
    PidAlive,
    /// A runtime owns this home but is bound to another port. Nothing was
    /// started; the caller must restart it on the requested port.
    PortConflict,
    /// Another process (such as a local Vibex desktop app) holds the home lock
    /// without a headless server state file.
    HomeLocked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartOutcome {
    pub state: LaunchState,
    pub pid: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchError {
    pub code: &'static str,
    pub message: String,
    pub retryable: bool,
}

impl LaunchError {
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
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

impl fmt::Display for LaunchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for LaunchError {}

/// Writes the runtime env file with mode 0600.
pub fn write_env(command: &SshCommand, config: &LaunchConfig) -> Result<(), LaunchError> {
    let mut args = vec![config.env_file.clone()];
    args.extend(
        config
            .env_pairs()
            .into_iter()
            .map(|(key, value)| format!("{key}={}", shell_quote(&value))),
    );
    run_script(command, ENV_SCRIPT, &args, ENV_TIMEOUT).map(|_| ())
}

/// Writes env, then starts the runtime if it is not already running.
pub fn start(command: &SshCommand, config: &LaunchConfig) -> Result<StartOutcome, LaunchError> {
    write_env(command, config)?;
    let output = run_script(
        command,
        START_SCRIPT,
        &[
            config.env_file.clone(),
            config.binary.clone(),
            config.log_file.clone(),
            config.pid_file.clone(),
        ],
        START_TIMEOUT,
    )?;
    parse_start_output(&output.stdout_lossy())
}

/// Terminates a stale `vibex-server` recorded in `config.pid_file` and removes
/// the pid file. Used when `runtime.env` moved to a new data directory while an
/// earlier `vibex-server` process from the old home is still alive.
pub(crate) fn stop_pid(command: &SshCommand, config: &LaunchConfig) -> Result<(), LaunchError> {
    run_script(
        command,
        STOP_PID_SCRIPT,
        std::slice::from_ref(&config.pid_file),
        START_TIMEOUT,
    )
    .map(|_| ())
}

pub(crate) fn run_script(
    command: &SshCommand,
    script: &str,
    args: &[String],
    timeout: Duration,
) -> Result<SshOutput, LaunchError> {
    let mut command = command.clone();
    command
        .remote_script(script)
        .map_err(|error| LaunchError::new("ssh_launch_script_invalid", error.to_string()))?;
    for arg in args {
        command.args.push(arg.into());
    }
    command.run_with_timeout(timeout).map_err(map_ssh_failure)
}

pub(crate) fn map_ssh_failure(failure: SshFailure) -> LaunchError {
    let retryable = failure.is_retryable();
    let message = if failure.stderr_tail.is_empty() {
        failure.message
    } else {
        format!("{}: {}", failure.message, failure.stderr_tail)
    };
    if retryable {
        LaunchError::retryable("ssh_launch_failed", message)
    } else {
        LaunchError::new("ssh_launch_failed", message)
    }
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub const ENV_SCRIPT: &str = r#"set -eu
file=$1
shift
umask 077
mkdir -p "$(dirname "$file")"
tmp="$file.tmp.$$"
rm -f "$tmp"
printf '%s\n' "$@" > "$tmp"
chmod 600 "$tmp"
mv -f "$tmp" "$file"
echo env=ok
"#;

pub const START_SCRIPT: &str = r#"set -eu
envfile=$1
binary=$2
log=$3
pidfile=$4
test -x "$binary"
set -a
. "$envfile"
set +a
# The home owns at most one runtime, and that runtime may predate this env
# file: a re-added profile picks the next free port while the old process keeps
# running. Reporting `already_running` then would leave the tunnel and pairing
# dialing a port nothing listens on, so the runtime's own bound port has to
# match the one this env file asks for.
wanted_port=${VIBEX_BIND_ADDR##*:}
status=$("$binary" status --json 2>/dev/null || true)
# Another process (for example the host's own Vibex desktop app) holding this
# home's lock produces `health=locked` on current daemons and
# `running=true, pid=null` on older daemons. Never mistake that for a healthy
# headless runtime on `wanted_port`.
case "$status" in
  *'"health":"locked"'*)
    echo "launch=home_locked"
    exit 0
    ;;
esac
case "$status" in
  *'"running":true'*'"pid":null'*|*'"pid":null'*'"running":true'*)
    echo "launch=home_locked"
    exit 0
    ;;
esac
case "$status" in
  *'"running":true'*) running=true ;;
  *) running=false ;;
esac
running_port=$(printf '%s' "$status" | sed -n 's/.*"port":\([0-9][0-9]*\).*/\1/p')
if [ "$running" = true ] && [ "$running_port" = "$wanted_port" ]; then
  echo "launch=already_running"
  exit 0
fi
if [ "$running" = true ]; then
  echo "launch=port_conflict port=$running_port wanted=$wanted_port"
  exit 0
fi
if [ -f "$pidfile" ]; then
  pid=$(cat "$pidfile" 2>/dev/null || true)
  if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
    cmd=$(ps -p "$pid" -o args= 2>/dev/null || ps -p "$pid" -o comm= 2>/dev/null || true)
    case "$cmd" in
      *vibex-server*)
        echo "launch=pid_alive pid=$pid"
        exit 0
        ;;
    esac
  fi
  rm -f "$pidfile"
fi
mkdir -p "$(dirname "$log")"
# Detach from the transient launch SSH session's transport variables so the
# long-running daemon matches launchd/systemd and ACP agents do not split-brain
# credential storage against remote browser auth unsetting SSH_*.
unset SSH_CONNECTION SSH_CLIENT SSH_TTY
if command -v setsid >/dev/null 2>&1; then
  nohup setsid "$binary" serve --no-pairing >> "$log" 2>&1 < /dev/null &
else
  nohup "$binary" serve --no-pairing >> "$log" 2>&1 < /dev/null &
fi
pid=$!
umask 077
echo "$pid" > "$pidfile"
echo "launch=started pid=$pid"
"#;

pub const STOP_PID_SCRIPT: &str = r#"set -eu
pidfile=$1
if [ ! -f "$pidfile" ]; then
  echo "stopped=already"
  exit 0
fi
pid=$(cat "$pidfile" 2>/dev/null || true)
if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
  cmd=$(ps -p "$pid" -o args= 2>/dev/null || ps -p "$pid" -o comm= 2>/dev/null || true)
  case "$cmd" in
    *vibex-server*)
      kill "$pid" 2>/dev/null || true
      i=0
      while [ "$i" -lt 50 ] && kill -0 "$pid" 2>/dev/null; do
        sleep 0.1
        i=$((i + 1))
      done
      if kill -0 "$pid" 2>/dev/null; then
        kill -9 "$pid" 2>/dev/null || true
      fi
      ;;
  esac
fi
rm -f "$pidfile"
echo "stopped=ok"
"#;

fn parse_start_output(stdout: &str) -> Result<StartOutcome, LaunchError> {
    for line in stdout.lines() {
        let Some((key, value)) = line.trim().split_once('=') else {
            continue;
        };
        if key != "launch" {
            continue;
        }
        let mut parts = value.split_whitespace();
        let state = match parts.next() {
            Some("started") => LaunchState::Started,
            Some("already_running") => LaunchState::AlreadyRunning,
            Some("pid_alive") => LaunchState::PidAlive,
            // The running runtime is bound to another port. The caller stops
            // and starts it instead of reporting success for a port nothing
            // listens on.
            Some("port_conflict") => LaunchState::PortConflict,
            Some("home_locked") => LaunchState::HomeLocked,
            _ => continue,
        };
        let pid = parts
            .find_map(|part| part.strip_prefix("pid="))
            .and_then(|pid| pid.parse::<u32>().ok());
        return Ok(StartOutcome { state, pid });
    }
    Err(LaunchError::new(
        "ssh_launch_unexpected",
        "the remote runtime did not report a start result",
    ))
}

fn expand_remote_home(path: &str, remote_home: &str) -> String {
    let base = remote_home.trim_end_matches('/');
    if path == "~" || path == "$HOME" {
        return remote_home.to_string();
    }
    if let Some(rest) = path.strip_prefix("~/") {
        return format!("{base}/{rest}");
    }
    if let Some(rest) = path.strip_prefix("$HOME/") {
        return format!("{base}/{rest}");
    }
    path.to_string()
}

fn is_loopback_custom_proxy(proxy: &NetworkProxyUiState) -> bool {
    if proxy.mode != vibex_desktop_model::NetworkProxyMode::Custom {
        return false;
    }
    let Some(raw) = proxy.proxy_url.as_deref() else {
        return false;
    };
    let candidate = if raw.contains("://") {
        raw.to_string()
    } else {
        format!("http://{raw}")
    };
    let Ok(url) = url::Url::parse(&candidate) else {
        return false;
    };
    match url.host() {
        Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback() || ip.is_unspecified(),
        None => false,
    }
}

fn validate_remote_path(label: &'static str, value: &str) -> Result<(), LaunchError> {
    if value.is_empty()
        || value.chars().count() > MAX_PATH_CHARS
        || !value.starts_with('/')
        || value.contains('\0')
        || value.contains('\n')
        || value.contains('\r')
        || value.split('/').any(|part| part == "..")
    {
        return Err(LaunchError::new(
            "ssh_launch_path_invalid",
            format!("{label} is not a safe absolute remote path"),
        ));
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt as _;

    fn config(port: u16) -> LaunchConfig {
        LaunchConfig::new(
            "/home/dev",
            "/home/dev/.local/share/vibex/server",
            &["/home/dev".to_string(), "/home/dev/work".to_string()],
            port,
        )
        .unwrap()
    }

    /// An adopted home is what the remote runtime opens; the binary and the
    /// launch state files stay with the managed install, so switching data
    /// directories never mixes two install trees.
    #[test]
    fn an_adopted_home_reaches_the_remote_env_and_keeps_the_install_paths() {
        let config = config(8765).with_runtime_home("/home/dev/.vibex/desktop-stable");
        assert_eq!(config.runtime_home, "/home/dev/.vibex/desktop-stable");
        assert_eq!(
            config.binary,
            "/home/dev/.local/share/vibex/server/current/vibex-server"
        );
        assert_eq!(
            config.env_file,
            "/home/dev/.local/state/vibex/server/runtime.env"
        );
        let env = config.env_pairs();
        assert!(env.contains(&("VIBEX_HOME", "/home/dev/.vibex/desktop-stable".to_string())));
        assert!(env.contains(&(
            "VIBEX_DB_PATH",
            "/home/dev/.vibex/desktop-stable/vibex.db".to_string()
        )));
    }

    #[test]
    fn builds_env_and_paths_from_the_profile_roots() {
        let config = config(8765);
        assert_eq!(
            config.runtime_home,
            "/home/dev/.local/share/vibex/server/home"
        );
        assert_eq!(
            config.env_file,
            "/home/dev/.local/state/vibex/server/runtime.env"
        );
        assert_eq!(
            config.binary,
            "/home/dev/.local/share/vibex/server/current/vibex-server"
        );
        let env = config.env_pairs();
        assert!(env.contains(&("VIBEX_BIND_ADDR", "127.0.0.1:8765".to_string())));
        assert!(env.contains(&(
            "VIBEX_WORKSPACE_ROOTS",
            "/home/dev:/home/dev/work".to_string()
        )));
        assert!(env.contains(&("VIBEX_PROVIDER_SECRET_STORE", "file".to_string())));
        assert!(env.contains(&("VIBEX_ACQUIRE_HOME_LOCK", "true".to_string())));
    }

    /// The proxy has to reach the remote host in the env file.
    ///
    /// The reader configures it on the machine they are sitting at, and SSH
    /// forwards no environment, so an env file without these pairs leaves the
    /// remote runtime — and every managed Agent install it runs — with no route
    /// at all. That is exactly the remote `agent_download_failed`.
    #[test]
    fn the_remote_env_file_carries_the_reader_proxy() {
        let mut config = config(8765);
        config.network_proxy = NetworkProxyUiState {
            mode: vibex_desktop_model::NetworkProxyMode::Custom,
            proxy_url: Some("socks5://proxy.internal:1080".to_string()),
            bypass: "localhost,127.0.0.1".to_string(),
        };
        let env = config.env_pairs();
        assert!(env.contains(&(
            vibex_desktop_runtime::network_proxy::PROXY_MODE_ENV,
            "custom".to_string()
        )));
        assert!(env.contains(&(
            vibex_desktop_runtime::network_proxy::PROXY_URL_ENV,
            "socks5://proxy.internal:1080".to_string()
        )));
        assert!(env.contains(&(
            vibex_desktop_runtime::network_proxy::PROXY_BYPASS_ENV,
            "localhost,127.0.0.1".to_string()
        )));
    }

    #[test]
    fn the_remote_env_file_skips_loopback_custom_proxy_and_expands_runtime_home() {
        let mut config = config(8765).with_runtime_home("~/.vibex/desktop-stable");
        assert_eq!(config.runtime_home, "/home/dev/.vibex/desktop-stable");
        let home_env_config = config.clone().with_runtime_home("$HOME/.vibex/alt");
        assert_eq!(home_env_config.runtime_home, "/home/dev/.vibex/alt");
        for url in [
            "http://127.0.0.1:7890",
            "socks5://localhost:1080",
            "http://[::1]:8080",
        ] {
            config.network_proxy = NetworkProxyUiState {
                mode: vibex_desktop_model::NetworkProxyMode::Custom,
                proxy_url: Some(url.to_string()),
                bypass: String::new(),
            };
            let env = config.env_pairs();
            assert!(
                !env.iter()
                    .any(|(key, _)| *key == vibex_desktop_runtime::network_proxy::PROXY_URL_ENV),
                "loopback proxy {url} must not be forwarded to remote host"
            );
        }
    }

    #[test]
    fn rejects_unsafe_paths_and_workspace_roots() {
        for (home, root, workspaces) in [
            ("/home/dev", "relative", vec!["/home/dev".to_string()]),
            ("/home/dev", "/home/../root", vec!["/home/dev".to_string()]),
            ("/home/dev", "/home/dev", vec![]),
            ("/home/dev", "/home/dev", vec!["relative".to_string()]),
            ("/home/dev", "/home/dev", vec!["/home/a:b".to_string()]),
            ("/home/dev\n", "/home/dev", vec!["/home/dev".to_string()]),
        ] {
            assert!(
                LaunchConfig::new(home, root, &workspaces, 8765).is_err(),
                "{home:?} {root:?} {workspaces:?}"
            );
        }
    }

    #[test]
    fn env_script_writes_mode_0600_and_quotes_values_as_arguments() {
        let _process_guard = crate::ssh_connection::test_support::process_guard();
        let dir = tempfile::tempdir().unwrap();
        let env_file = dir.path().join("runtime.env");
        let home = format!("VIBEX_HOME={}", shell_quote("/home/dev/a b"));
        let bind = format!("VIBEX_BIND_ADDR={}", shell_quote("127.0.0.1:8765"));
        let mut child = std::process::Command::new("sh")
            .arg("-s")
            .args([env_file.to_str().unwrap(), home.as_str(), bind.as_str()])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(ENV_SCRIPT.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let mode = fs::metadata(&env_file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(
            fs::read_to_string(&env_file).unwrap(),
            "VIBEX_HOME='/home/dev/a b'\nVIBEX_BIND_ADDR='127.0.0.1:8765'\n"
        );
        assert_eq!(shell_quote("/home/dev/a'b"), "'/home/dev/a'\\''b'");
    }

    #[test]
    fn start_script_keeps_detach_and_idempotence_markers() {
        assert!(START_SCRIPT.contains("unset SSH_CONNECTION SSH_CLIENT SSH_TTY"));
        assert!(START_SCRIPT.contains("nohup setsid"));
        assert!(START_SCRIPT.contains("command -v setsid"));
        assert!(START_SCRIPT.contains("nohup \"$binary\" serve"));
        assert!(START_SCRIPT.contains("status --json"));
        assert!(START_SCRIPT.contains("launch=already_running"));
        assert!(START_SCRIPT.contains("launch=pid_alive"));
        assert!(START_SCRIPT.contains("launch=started"));
        assert!(START_SCRIPT.contains("umask 077"));
    }

    /// A detached `vibex-server` started over SSH outlives the launcher
    /// connection; keeping `SSH_CONNECTION`/`SSH_CLIENT`/`SSH_TTY` causes ACP
    /// agents such as Antigravity to switch to SSH-only file token storage on
    /// `session/new` while remote browser auth unsets those variables and uses
    /// the host keyring.
    #[test]
    fn start_script_scrubs_transient_ssh_session_vars_from_detached_daemon() {
        let _process_guard = crate::ssh_connection::test_support::process_guard();
        let dir = tempfile::tempdir().unwrap();
        let env_file = dir.path().join("runtime.env");
        let log_file = dir.path().join("server.log");
        let pid_file = dir.path().join("runtime.pid");
        let capture_file = dir.path().join("captured.env");
        let fake_binary = dir.path().join("fake-vibex-server");

        fs::write(&env_file, "VIBEX_BIND_ADDR='127.0.0.1:8767'\n").unwrap();
        fs::write(
            &fake_binary,
            format!(
                "#!/bin/sh\n\
                 if [ \"${{1:-}}\" = \"status\" ]; then\n\
                   echo '{{\"running\":false}}'\n\
                   exit 0\n\
                 fi\n\
                 printf 'SSH_CONNECTION=%s\\nSSH_CLIENT=%s\\nSSH_TTY=%s\\n' \
                   \"${{SSH_CONNECTION:-<unset>}}\" \
                   \"${{SSH_CLIENT:-<unset>}}\" \
                   \"${{SSH_TTY:-<unset>}}\" > \"{}\"\n",
                capture_file.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&fake_binary, fs::Permissions::from_mode(0o755)).unwrap();

        let mut child = std::process::Command::new("/bin/sh")
            .arg("-s")
            .args([
                env_file.to_str().unwrap(),
                fake_binary.to_str().unwrap(),
                log_file.to_str().unwrap(),
                pid_file.to_str().unwrap(),
            ])
            .env("SSH_CONNECTION", "10.0.0.1 54321 10.0.0.2 22")
            .env("SSH_CLIENT", "10.0.0.1 54321 22")
            .env("SSH_TTY", "/dev/pts/0")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(START_SCRIPT.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "START_SCRIPT failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let outcome = parse_start_output(&String::from_utf8_lossy(&output.stdout)).unwrap();
        assert_eq!(outcome.state, LaunchState::Started);

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let captured = loop {
            if let Ok(content) = fs::read_to_string(&capture_file)
                && !content.is_empty()
            {
                break content;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "detached fake-vibex-server did not write captured env in time"
            );
            std::thread::sleep(Duration::from_millis(25));
        };
        assert_eq!(
            captured,
            "SSH_CONNECTION=<unset>\nSSH_CLIENT=<unset>\nSSH_TTY=<unset>\n"
        );
    }

    /// `serve` prints a pairing code unless told not to, and the log it writes
    /// to is what View log shows. Every serve line must carry the flag.
    #[test]
    fn start_script_never_prints_a_pairing_code_into_the_log() {
        let serves = START_SCRIPT
            .lines()
            .filter(|line| line.contains(" serve"))
            .collect::<Vec<_>>();
        assert_eq!(serves.len(), 2, "{serves:?}");
        assert!(
            serves
                .iter()
                .all(|line| line.contains("serve --no-pairing")),
            "{serves:?}"
        );
    }

    #[test]
    fn parses_start_outcomes() {
        assert_eq!(
            parse_start_output("launch=started pid=42\n").unwrap(),
            StartOutcome {
                state: LaunchState::Started,
                pid: Some(42)
            }
        );
        assert_eq!(
            parse_start_output("launch=already_running\n")
                .unwrap()
                .state,
            LaunchState::AlreadyRunning
        );
        assert_eq!(
            parse_start_output("launch=pid_alive pid=7\n")
                .unwrap()
                .state,
            LaunchState::PidAlive
        );
        assert_eq!(
            parse_start_output("launch=port_conflict port=8766 wanted=8767\n")
                .unwrap()
                .state,
            LaunchState::PortConflict
        );
        assert_eq!(
            parse_start_output("launch=home_locked\n").unwrap().state,
            LaunchState::HomeLocked
        );
        assert_eq!(
            parse_start_output("noise\n").unwrap_err().code,
            "ssh_launch_unexpected"
        );
    }

    /// The script must compare the runtime's own bound port with the port its
    /// env file asks for. `already_running` for any healthy runtime is what
    /// produced `remote_http_unreachable` on a re-added host: the old process
    /// kept serving the previous port while the tunnel moved to the new one.
    #[test]
    fn start_script_requires_the_running_port_to_match_the_env_port() {
        assert!(START_SCRIPT.contains("wanted_port=${VIBEX_BIND_ADDR##*:}"));
        assert!(START_SCRIPT.contains("running_port=$(printf '%s' \"$status\""));
        assert!(START_SCRIPT.contains("launch=port_conflict"));
        assert!(START_SCRIPT.contains("launch=home_locked"));
        assert!(START_SCRIPT.contains("\"health\":\"locked\""));
        assert!(START_SCRIPT.contains("\"pid\":null"));
        assert!(!START_SCRIPT.contains("grep -q '\"running\":true'"));
    }

    #[cfg(unix)]
    #[test]
    fn write_env_passes_the_file_path_as_the_first_script_argument() {
        let dir = tempfile::tempdir().unwrap();
        let capture = dir.path().join("args.txt");
        let ssh = dir.path().join("fake-ssh");
        fs::write(
            &ssh,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{}\"\ncat >/dev/null\n",
                capture.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
        let command = SshCommand::new(&ssh);
        let config = config(8765);
        write_env(&command, &config).unwrap();
        let args = fs::read_to_string(&capture).unwrap();
        let lines = args.lines().collect::<Vec<_>>();
        assert!(
            lines
                .windows(2)
                .any(|pair| { pair[0] == "-s" && pair[1].trim_matches('\'') == config.env_file }),
            "env file must follow sh -s: {args}"
        );
        assert!(args.contains("VIBEX_HOME='"));
    }

    #[cfg(unix)]
    #[test]
    fn start_runs_the_fixed_script_through_ssh() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = dir.path().join("fake-ssh");
        fs::write(
            &ssh,
            "#!/bin/sh\ncat >/dev/null\necho 'launch=started pid=99'\n",
        )
        .unwrap();
        fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
        let command = SshCommand::new(&ssh);
        let outcome = start(&command, &config(8765)).unwrap();
        assert_eq!(outcome.state, LaunchState::Started);
        assert_eq!(outcome.pid, Some(99));
    }
}
