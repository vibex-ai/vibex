//! Browser process ownership: launch, health, and teardown.
//!
//! The browser is a multi-process application — Chrome forks renderer, GPU,
//! network and utility helpers. An orphaned tree is expensive, so the runtime
//! owns the whole group explicitly and reaps it on shutdown. `kill_on_drop` is
//! a safety net, not the plan: the runtime's shutdown chain calls
//! [`BrowserProcess::shutdown`] directly.
//!
//! Launch flags are security-relevant and are not configurable:
//!
//! * `--user-data-dir` always points at an isolated directory. Chrome 136 and
//!   later refuse remote debugging against the default profile, and reusing the
//!   user's real profile would hand the agent their live cookies.
//! * `--remote-debugging-pipe` is used wherever it is available, so no TCP port
//!   is opened at all. The loopback port fallback exists only for platforms
//!   where the pipe transport is not implemented, and it reads its endpoint out
//!   of `DevToolsActivePort` in the profile directory — a file the previous run
//!   leaves behind, so the launch clears it and refuses anything older than
//!   itself.
//! * `--no-sandbox` is never passed. In a container, user namespaces or seccomp
//!   are the right answer.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use command_group::{AsyncCommandGroup, AsyncGroupChild};
use tokio::process::Command;
use vibex_core::BrowserInstallation;

use crate::cdp::{CdpConnection, CdpTransportKind};
use crate::error::{BrowserError, BrowserResult};

/// How long to wait for the browser to answer on the debugging channel.
pub const BROWSER_START_TIMEOUT: Duration = Duration::from_secs(20);
/// How long to wait for a graceful exit before the process group is killed.
pub const BROWSER_TERMINATE_GRACE: Duration = Duration::from_secs(3);
/// Extra flags the runtime always passes.
pub const BROWSER_BASE_FLAGS: &[&str] = &[
    "--no-first-run",
    "--no-default-browser-check",
    // Screencast needs the renderer to keep painting while the panel is not
    // focused or the window is occluded.
    "--disable-background-timer-throttling",
    "--disable-backgrounding-occluded-windows",
    "--disable-renderer-backgrounding",
    // A deterministic viewport: the runtime drives the device metrics itself.
    "--disable-features=CalculateNativeWinOcclusion,Translate",
    "--disable-dev-shm-usage",
    "--headless=new",
    "about:blank",
];

/// The user agent a normal, windowed Chrome sends.
///
/// `--headless=new` stamps `HeadlessChrome/<major>` into the UA string, and bot
/// checks key on exactly that marker: Cloudflare's Turnstile served the forum a
/// challenge page that never completed instead of the page itself. The browser
/// still runs headless — this changes only the string the page reads — and the
/// major version stays the installation's own, so the UA and Chromium's client
/// hints agree.
///
/// `None` when discovery could not report a numeric version; launching with no
/// override keeps the old behaviour rather than inventing a version.
fn normal_user_agent(version: Option<&str>) -> Option<String> {
    let major = version?.split('.').next()?;
    if major.is_empty() || !major.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let platform = if cfg!(target_os = "windows") {
        "Windows NT 10.0; Win64; x64"
    } else if cfg!(target_os = "macos") {
        "Macintosh; Intel Mac OS X 10_15_7"
    } else if cfg!(target_arch = "aarch64") {
        "X11; Linux aarch64"
    } else {
        "X11; Linux x86_64"
    };
    Some(format!(
        "Mozilla/5.0 ({platform}) AppleWebKit/537.36 (KHTML, like Gecko) \
         Chrome/{major}.0.0.0 Safari/537.36"
    ))
}

/// Configuration for one browser process launch.
#[derive(Debug, Clone)]
pub struct BrowserLaunchConfig {
    pub installation: BrowserInstallation,
    pub user_data_dir: PathBuf,
    pub transport: CdpTransportKind,
    /// The UA the page sees, replacing Chrome's headless marker.
    ///
    /// Derived from the installation's version rather than configured: a page
    /// that reads `HeadlessChrome` treats the panel as a bot, and there is no
    /// legitimate reason for the embedded browser to announce itself as one.
    pub user_agent: Option<String>,
    /// Extra flags appended after the base flags.
    pub extra_flags: Vec<String>,
}

impl BrowserLaunchConfig {
    /// Builds the launch configuration for an installation.
    ///
    /// The profile directory must live under the runtime's data directory, never
    /// inside the user's workspace: a browser profile is not a project artifact.
    pub fn new(
        installation: BrowserInstallation,
        user_data_dir: impl Into<PathBuf>,
        transport: CdpTransportKind,
    ) -> Self {
        let user_agent = normal_user_agent(installation.version.as_deref());
        Self {
            installation,
            user_data_dir: user_data_dir.into(),
            transport,
            user_agent,
            extra_flags: Vec::new(),
        }
    }

    pub fn with_extra_flag(mut self, flag: impl Into<String>) -> Self {
        self.extra_flags.push(flag.into());
        self
    }
}

/// A running browser process together with its debugging connection.
pub struct BrowserProcess {
    child: AsyncGroupChild,
    connection: Arc<CdpConnection>,
    user_data_dir: PathBuf,
    pid: Option<u32>,
}

impl std::fmt::Debug for BrowserProcess {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BrowserProcess")
            .field("pid", &self.pid)
            .field("transport", &self.connection.transport())
            .field("alive", &self.is_alive())
            .finish()
    }
}

impl BrowserProcess {
    /// Shared handle to the debugging channel. Tab sessions keep this alive
    /// independently of the process record.
    pub fn connection(&self) -> Arc<CdpConnection> {
        Arc::clone(&self.connection)
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    pub fn user_data_dir(&self) -> &Path {
        &self.user_data_dir
    }

    /// Cheap liveness probe. The authoritative signal is the CDP channel, but
    /// the UI and the idle reaper ask this first.
    pub fn is_alive(&self) -> bool {
        !self.connection.is_closed()
    }

    /// Terminates the browser and its whole process tree.
    pub async fn shutdown(mut self) {
        self.terminate().await;
    }

    /// Waits for the browser to exit on its own before forcing the process group down.
    ///
    /// Used after `Browser.close` when the caller needs the browser to finish
    /// flushing its on-disk profile stores instead of being killed mid-flush.
    pub async fn wait_for_exit_or_shutdown(mut self, timeout: Duration) {
        match tokio::time::timeout(timeout, self.child.wait()).await {
            Ok(_) => {
                self.connection.mark_closed("browser_process_stopped");
            }
            Err(_) => {
                self.terminate().await;
            }
        }
    }

    async fn terminate(&mut self) {
        self.connection.mark_closed("browser_process_stopped");
        let _ = &self.connection;
        // `kill()` on an `AsyncGroupChild` signals the process group, so the
        // renderer/GPU helpers go with the browser.
        let _ = self.child.start_kill();
        match tokio::time::timeout(BROWSER_TERMINATE_GRACE, self.child.wait()).await {
            Ok(_) => {}
            Err(_) => {
                tracing::warn!(
                    target: "vibex_browser",
                    "the browser process group did not exit within the grace period"
                );
                let _ = self.child.kill().await;
            }
        }
    }
}

/// Launches a browser and connects to its debugging channel.
pub async fn launch(config: &BrowserLaunchConfig) -> BrowserResult<BrowserProcess> {
    std::fs::create_dir_all(&config.user_data_dir).map_err(|error| {
        BrowserError::process(
            "browser_profile_dir_failed",
            "the runtime could not create the isolated browser profile directory",
        )
        .with_diagnostic("error", error.to_string())
    })?;

    match config.transport {
        CdpTransportKind::Pipe => launch_with_pipe(config).await,
        CdpTransportKind::WebSocket => launch_with_port(config).await,
    }
}

#[cfg(unix)]
async fn launch_with_pipe(config: &BrowserLaunchConfig) -> BrowserResult<BrowserProcess> {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;

    // Chrome reads commands from fd 3 and writes responses to fd 4. Two socket
    // pairs give the parent the opposite ends.
    let (parent_write, child_read) = std::os::unix::net::UnixStream::pair().map_err(|error| {
        BrowserError::process("browser_pipe_failed", "failed to create the CDP pipe pair")
            .with_diagnostic("error", error.to_string())
    })?;
    let (child_write, parent_read) = std::os::unix::net::UnixStream::pair().map_err(|error| {
        BrowserError::process("browser_pipe_failed", "failed to create the CDP pipe pair")
            .with_diagnostic("error", error.to_string())
    })?;

    let read_fd = child_read.as_raw_fd();
    let write_fd = child_write.as_raw_fd();

    let mut command = Command::new(&config.installation.executable);
    command
        .arg(format!(
            "--user-data-dir={}",
            config.user_data_dir.to_string_lossy()
        ))
        .arg("--remote-debugging-pipe")
        .args(BROWSER_BASE_FLAGS)
        .args(
            config
                .user_agent
                .iter()
                .map(|user_agent| format!("--user-agent={user_agent}")),
        )
        .args(&config.extra_flags)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    apply_proxy_environment(&mut command);
    detach_from_controlling_terminal(command.as_std_mut());
    // SAFETY: between fork and exec the hook only performs async-signal-safe
    // syscalls. `dup2` clears FD_CLOEXEC on the destination, so the browser
    // inherits exactly fd 3 and fd 4 and nothing else.
    unsafe {
        command.as_std_mut().pre_exec(move || {
            if libc::dup2(read_fd, 3) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::dup2(write_fd, 4) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    let child = spawn_grouped(command, &config.installation.label).await?;
    // The parent must drop the child's ends, otherwise EOF never arrives.
    drop(child_read);
    drop(child_write);

    let pid = child.id();
    parent_write.set_nonblocking(true).map_err(|error| {
        BrowserError::process("browser_pipe_failed", "failed to configure the CDP pipe")
            .with_diagnostic("error", error.to_string())
    })?;
    parent_read.set_nonblocking(true).map_err(|error| {
        BrowserError::process("browser_pipe_failed", "failed to configure the CDP pipe")
            .with_diagnostic("error", error.to_string())
    })?;
    let writer = tokio::net::UnixStream::from_std(parent_write).map_err(|error| {
        BrowserError::process("browser_pipe_failed", "failed to adopt the CDP pipe")
            .with_diagnostic("error", error.to_string())
    })?;
    let reader = tokio::net::UnixStream::from_std(parent_read).map_err(|error| {
        BrowserError::process("browser_pipe_failed", "failed to adopt the CDP pipe")
            .with_diagnostic("error", error.to_string())
    })?;

    let connection = Arc::new(CdpConnection::from_pipe(writer, reader));

    Ok(BrowserProcess {
        child,
        connection,
        user_data_dir: config.user_data_dir.clone(),
        pid,
    })
}

#[cfg(not(unix))]
async fn launch_with_pipe(_config: &BrowserLaunchConfig) -> BrowserResult<BrowserProcess> {
    Err(BrowserError::capability(
        "browser_pipe_unsupported",
        "the pipe debugging transport is not implemented on this platform",
    )
    .with_recovery_hint("The runtime falls back to the loopback debugging port."))
}

async fn launch_with_port(config: &BrowserLaunchConfig) -> BrowserResult<BrowserProcess> {
    // The endpoint is not in the command line — port 0 lets the OS pick one —
    // so it is read back from the profile directory. A browser that was killed
    // rather than closed leaves the previous run's file there, and a read of
    // that leftover points the connection at a port nobody listens on and a
    // `/devtools/browser/<uuid>` only the dead browser knew. The file is
    // therefore removed before the launch, and a file written before it is
    // refused even if the removal failed.
    let active_port = config.user_data_dir.join("DevToolsActivePort");
    let launched_at = SystemTime::now();
    let _ = tokio::fs::remove_file(&active_port).await;

    let mut command = Command::new(&config.installation.executable);
    command
        .arg(format!(
            "--user-data-dir={}",
            config.user_data_dir.to_string_lossy()
        ))
        .arg("--remote-debugging-port=0")
        .arg("--remote-allow-origins=http://127.0.0.1")
        .args(BROWSER_BASE_FLAGS)
        .args(
            config
                .user_agent
                .iter()
                .map(|user_agent| format!("--user-agent={user_agent}")),
        )
        .args(&config.extra_flags)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    apply_proxy_environment(&mut command);
    detach_from_controlling_terminal(command.as_std_mut());

    let child = spawn_grouped(command, &config.installation.label).await?;
    let pid = child.id();

    let deadline = tokio::time::Instant::now() + BROWSER_START_TIMEOUT;
    let endpoint = loop {
        if tokio::time::Instant::now() >= deadline {
            let mut child = child;
            let _ = child.start_kill();
            return Err(BrowserError::timeout(
                "browser_start_timeout",
                "the browser did not publish its debugging endpoint in time",
            ));
        }
        if let Ok(metadata) = tokio::fs::metadata(&active_port).await
            && written_since(&metadata, launched_at)
            && let Ok(contents) = tokio::fs::read_to_string(&active_port).await
            && let Some((port, Some(path))) = crate::cdp::parse_devtools_active_port(&contents)
        {
            break (port, path);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };

    let url = format!("ws://127.0.0.1:{}{}", endpoint.0, endpoint.1);
    let (sink, read) = crate::cdp::connect_websocket(&url).await?;

    Ok(BrowserProcess {
        child,
        connection: Arc::new(CdpConnection::from_websocket(sink, read)),
        user_data_dir: config.user_data_dir.clone(),
        pid,
    })
}

/// True when a file was written at or after `since`.
///
/// The endpoint file has to belong to the launch that is waiting for it, and a
/// filesystem that cannot report a modification time cannot prove that; such a
/// file is treated as stale rather than trusted.
fn written_since(metadata: &std::fs::Metadata, since: SystemTime) -> bool {
    metadata
        .modified()
        .map(|modified| modified >= since)
        .unwrap_or(false)
}

async fn spawn_grouped(mut command: Command, label: &str) -> BrowserResult<AsyncGroupChild> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let tokio_handle = tokio::runtime::Handle::try_current().ok();

    vibex_core::process_environment::spawn_on_parent_death_signal_thread(move || {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let _enter = tokio_handle.as_ref().map(tokio::runtime::Handle::enter);
        vibex_core::process_environment::attach_parent_death_signal(command.as_std_mut());
        // `command-group` starts with `creation_flags = 0` and overwrites any flags
        // previously set on the underlying `Command` when spawning on Windows, so
        // `CREATE_NO_WINDOW` must be set on the group builder itself.
        let mut process_group = command.group();
        #[cfg(windows)]
        process_group.creation_flags(WINDOWS_CREATE_NO_WINDOW);
        process_group.kill_on_drop(true).spawn()
    })
    .map_err(|error| {
        BrowserError::process("browser_spawn_failed", format!("failed to start {label}"))
            .with_diagnostic("error", error.to_string())
            .with_recovery_hint(
                "Check that the browser executable still exists and is runnable by this user.",
            )
    })
}

/// The proxy configuration a launch imposes on the browser child.
#[derive(Debug, Default, PartialEq, Eq)]
struct BrowserProxy {
    /// Variables removed from the child's environment.
    remove: Vec<&'static str>,
    /// Value standing in for `all_proxy` as a `--proxy-server` flag.
    proxy_server: Option<String>,
}

/// Reads the launching environment's proxy configuration.
fn browser_proxy() -> BrowserProxy {
    browser_proxy_for(|name| std::env::var(name).ok())
}

/// The proxy decision itself, so it is testable without touching the process
/// environment that parallel tests share.
///
/// Chromium exports `all_proxy` as *the* proxy for every scheme, but it parses
/// the value as an HTTP proxy even when it names a SOCKS server. A shell that
/// exports `all_proxy=socks5://127.0.0.1:7891` — the Clash-style setup — then
/// makes the browser speak HTTP to a SOCKS port, which closes the connection
/// without answering: every navigation fails with `ERR_EMPTY_RESPONSE`, the
/// exact symptom the panel showed. The scheme-specific variables are parsed
/// correctly, and `all_proxy` only applies where those are unset, so:
///
/// * with both `http_proxy` and `https_proxy` set, dropping `all_proxy`
///   matches what the command-line tools in the same shell do;
/// * otherwise the same URL reaches Chrome as `--proxy-server`, where a
///   `socks5://` value is honored.
///
/// `no_proxy` is left alone: Chrome applies it to the variables it parses
/// itself, and a `--proxy-server` value still gets Chrome's built-in loopback
/// bypass. The loss is a custom bypass list on a SOCKS-only environment, which
/// is not worth a second lossy translation here.
fn browser_proxy_for(read: impl Fn(&str) -> Option<String>) -> BrowserProxy {
    let read = |names: [&str; 2]| {
        names
            .into_iter()
            .find_map(|name| read(name).filter(|value| !value.trim().is_empty()))
    };
    let http = read(["http_proxy", "HTTP_PROXY"]);
    let https = read(["https_proxy", "HTTPS_PROXY"]);
    let mut proxy = BrowserProxy::default();
    let Some(all) = read(["all_proxy", "ALL_PROXY"]) else {
        return proxy;
    };
    proxy.remove.extend(["all_proxy", "ALL_PROXY"]);
    if http.is_none() || https.is_none() {
        proxy.proxy_server = Some(all);
    }
    proxy
}

/// Applies [`browser_proxy`] to a command that is about to be spawned.
fn apply_proxy_environment(command: &mut Command) {
    let proxy = browser_proxy();
    if let Some(value) = proxy.proxy_server {
        command.arg(format!("--proxy-server={value}"));
    }
    for name in proxy.remove {
        command.as_std_mut().env_remove(name);
    }
}

/// Removes the child from the desktop's controlling terminal.
///
/// A browser launched from a terminal app can be stopped by `SIGTTIN` when it
/// touches `/dev/tty`, which looks exactly like a hung page.
///
/// `setsid()` would detach the child too, but it cannot be used here: the child
/// is spawned into its own process group, a session leader may not call
/// `setpgid`, and the group spawn registers that call immediately after this
/// hook. A `setsid()` in this hook would therefore fail every launch.
#[cfg(unix)]
pub fn detach_from_controlling_terminal(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;

    // SAFETY: the hook only performs async-signal-safe syscalls between fork
    // and exec. It does not allocate, lock, or touch shared Rust state.
    unsafe {
        command.pre_exec(|| {
            const DEV_TTY: &[u8] = b"/dev/tty\0";
            let fd = libc::open(DEV_TTY.as_ptr().cast(), libc::O_RDWR | libc::O_CLOEXEC);
            if fd >= 0 {
                // `libc` names `TIOCNOTTY` for Linux and the BSDs but not for
                // Android, although the Android kernel implements the same
                // request, so Android names Linux's `<asm-generic/ioctls.h>`
                // value for itself instead of shipping without a detach.
                #[cfg(target_os = "android")]
                let request = 0x5422;
                #[cfg(not(target_os = "android"))]
                let request = libc::TIOCNOTTY;

                libc::ioctl(fd, request);
                libc::close(fd);
            }
            Ok(())
        });
    }
}

#[cfg(not(unix))]
pub fn detach_from_controlling_terminal(_command: &mut std::process::Command) {}

#[cfg(windows)]
pub const WINDOWS_CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// True when the process group still has members.
///
/// `SIGCONT` is harmless to a live process and fails with `ESRCH` once the
/// group is empty, which makes it a cheap liveness probe for a whole tree.
#[cfg(unix)]
pub fn process_group_has_members(pid: u32) -> bool {
    // SAFETY: `kill` with a negative pid targets the process group. `SIGCONT`
    // cannot terminate anything.
    unsafe { libc::kill(-(pid as i32), libc::SIGCONT) == 0 }
}

#[cfg(not(unix))]
pub fn process_group_has_members(_pid: u32) -> bool {
    false
}

/// Sends `SIGKILL` to a whole process group.
#[cfg(unix)]
pub fn kill_process_group(pid: u32) {
    // SAFETY: `kill` with a negative pid targets the process group.
    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
    }
}

#[cfg(not(unix))]
pub fn kill_process_group(_pid: u32) {}

/// Best-effort reaping of a killed process group.
#[cfg(unix)]
pub fn reap_killed_process_group(pid: u32) {
    // SAFETY: `waitpid` with `WNOHANG` only reaps an already-dead child; a live
    // group member leaves the call returning immediately.
    unsafe {
        let mut status = 0;
        libc::waitpid(-(pid as i32), &mut status, libc::WNOHANG);
    }
}

#[cfg(not(unix))]
pub fn reap_killed_process_group(_pid: u32) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_flags_never_disable_the_sandbox() {
        for flag in BROWSER_BASE_FLAGS {
            assert_ne!(*flag, "--no-sandbox");
            assert!(!flag.contains("no-sandbox"));
        }
    }

    #[test]
    fn base_flags_keep_the_renderer_painting() {
        assert!(BROWSER_BASE_FLAGS.contains(&"--disable-renderer-backgrounding"));
        assert!(BROWSER_BASE_FLAGS.contains(&"--disable-backgrounding-occluded-windows"));
        assert!(BROWSER_BASE_FLAGS.contains(&"--disable-background-timer-throttling"));
    }

    #[test]
    fn the_user_agent_drops_the_headless_marker() {
        let user_agent = normal_user_agent(Some("156.0.8078.79")).expect("a user agent");
        assert!(user_agent.contains("Chrome/156.0.0.0"), "{user_agent}");
        assert!(
            !user_agent.to_ascii_lowercase().contains("headless"),
            "{user_agent}"
        );
        assert!(user_agent.contains("AppleWebKit/537.36"), "{user_agent}");
    }

    #[test]
    fn a_version_that_is_not_numeric_leaves_the_user_agent_alone() {
        assert_eq!(normal_user_agent(None), None);
        assert_eq!(normal_user_agent(Some("")), None);
        assert_eq!(normal_user_agent(Some("dev")), None);
    }

    #[test]
    fn the_launch_config_carries_the_derived_user_agent() {
        let config = BrowserLaunchConfig::new(
            BrowserInstallation {
                id: "chrome".to_string(),
                label: "Google Chrome".to_string(),
                executable: "/usr/bin/google-chrome".to_string(),
                version: Some("156.0.8078.79".to_string()),
            },
            "/tmp/vibex-browser-test",
            CdpTransportKind::Pipe,
        );
        assert!(
            config
                .user_agent
                .as_deref()
                .is_some_and(|user_agent| user_agent.contains("Chrome/156.0.0.0"))
        );
    }

    #[test]
    fn launch_config_appends_extra_flags_after_the_base_set() {
        let config = BrowserLaunchConfig::new(
            BrowserInstallation {
                id: "chrome".to_string(),
                label: "Google Chrome".to_string(),
                executable: "/usr/bin/google-chrome".to_string(),
                version: None,
            },
            "/tmp/vibex-browser-test",
            CdpTransportKind::Pipe,
        )
        .with_extra_flag("--lang=en-US");
        assert_eq!(config.extra_flags, vec!["--lang=en-US".to_string()]);
    }

    #[cfg(unix)]
    #[test]
    fn process_group_probe_is_false_for_an_unused_pid() {
        // PID 0x7fff_fffe is above any realistic pid_max.
        assert!(!process_group_has_members(0x7fff_fffe));
    }

    #[test]
    fn an_endpoint_file_written_before_the_launch_is_not_this_launchs() {
        let directory = tempfile::tempdir().expect("temp dir");
        let file = directory.path().join("DevToolsActivePort");
        std::fs::write(&file, "65095\n/devtools/browser/old-run\n").expect("write");
        let metadata = std::fs::metadata(&file).expect("metadata");
        let modified = metadata.modified().expect("a modification time");
        assert!(
            written_since(&metadata, modified - Duration::from_secs(1)),
            "a file written after the launch belongs to it"
        );
        assert!(
            !written_since(&metadata, modified + Duration::from_secs(1)),
            "the previous run's leftover must never be read as this launch's endpoint"
        );
    }

    fn environment(entries: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let entries = entries
            .iter()
            .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
            .collect::<Vec<_>>();
        move |name: &str| {
            entries
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
        }
    }

    #[test]
    fn a_socks_all_proxy_is_translated_instead_of_being_forwarded() {
        // `all_proxy` alone: Chrome must get the URL as a flag, because it reads
        // the variable as an HTTP proxy and answers every page with
        // ERR_EMPTY_RESPONSE.
        let proxy = browser_proxy_for(environment(&[("all_proxy", "socks5://127.0.0.1:7891")]));
        assert_eq!(
            proxy.proxy_server.as_deref(),
            Some("socks5://127.0.0.1:7891")
        );
        assert_eq!(proxy.remove, vec!["all_proxy", "ALL_PROXY"]);
    }

    #[test]
    fn scheme_specific_variables_keep_all_proxy_out_of_the_picture() {
        // The shell that reported the bug: an HTTP proxy for both schemes plus a
        // SOCKS `all_proxy`. `all_proxy` only fills in for unset schemes, so it
        // is dropped and the working variables stay untouched.
        let proxy = browser_proxy_for(environment(&[
            ("http_proxy", "http://127.0.0.1:7890"),
            ("https_proxy", "http://127.0.0.1:7890"),
            ("all_proxy", "socks5://127.0.0.1:7891"),
        ]));
        assert_eq!(proxy.proxy_server, None);
        assert_eq!(proxy.remove, vec!["all_proxy", "ALL_PROXY"]);
    }

    #[test]
    fn an_http_only_environment_is_left_to_chrome() {
        let proxy = browser_proxy_for(environment(&[("https_proxy", "http://127.0.0.1:7890")]));
        assert_eq!(proxy, BrowserProxy::default());
    }

    #[test]
    fn an_all_proxy_that_only_fills_one_scheme_is_still_translated() {
        // http is covered by its own variable, https is not: the SOCKS proxy has
        // to keep serving https, which only the flag expresses.
        let proxy = browser_proxy_for(environment(&[
            ("http_proxy", "http://127.0.0.1:7890"),
            ("all_proxy", "socks5://127.0.0.1:7891"),
        ]));
        assert_eq!(
            proxy.proxy_server.as_deref(),
            Some("socks5://127.0.0.1:7891")
        );
    }

    #[test]
    fn the_uppercase_spellings_are_read_too() {
        let proxy = browser_proxy_for(environment(&[("ALL_PROXY", "socks5://127.0.0.1:7891")]));
        assert_eq!(
            proxy.proxy_server.as_deref(),
            Some("socks5://127.0.0.1:7891")
        );
        assert_eq!(proxy.remove, vec!["all_proxy", "ALL_PROXY"]);
    }

    #[test]
    fn an_empty_proxy_variable_is_not_a_proxy() {
        let proxy = browser_proxy_for(environment(&[("http_proxy", "  "), ("all_proxy", "")]));
        assert_eq!(proxy, BrowserProxy::default());
    }

    #[test]
    fn spawn_grouped_applies_windows_create_no_window_on_group_builder() {
        let source = include_str!("process.rs");
        let body = source
            .split("async fn spawn_grouped(")
            .nth(1)
            .and_then(|rest| rest.split("\n/// The proxy configuration").next())
            .expect("spawn_grouped function body");
        assert!(
            body.contains("process_group.creation_flags(WINDOWS_CREATE_NO_WINDOW)"),
            "command-group overwrites inner Command creation_flags on Windows; spawn_grouped must set WINDOWS_CREATE_NO_WINDOW on process_group"
        );
        assert!(
            body.contains("spawn_on_parent_death_signal_thread")
                && body.contains("attach_parent_death_signal"),
            "spawn_grouped must attach Linux PR_SET_PDEATHSIG on the shared spawner thread"
        );
    }
}
