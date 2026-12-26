//! The third-party desktop-driver adapter.
//!
//! The shipped engine is an external, versioned driver binary that already
//! solved the hard part of this feature — driving a window without stealing
//! focus — on all three desktop platforms. This module is the *only* place
//! that knows that binary's command line and result shape, and it is the seam
//! an engine upgrade has to pass through:
//!
//! * The mapping goes one way. Vibex's tool vocabulary is defined in
//!   [`crate::engine`]; nothing upstream is passed through to an Agent.
//! * The binary is located by an explicit path or a `PATH` lookup and invoked
//!   without a shell, so a model-supplied string can never become an argument.
//! * Every invocation carries a deadline. A driver call that never settles is
//!   a known failure mode, and an Agent tool call must not hang forever on it.
//! * Parsing is tolerant about key spelling and strict about absence: a reply
//!   that does not contain what was asked for is an error, never an empty
//!   success.
//!
//! The field mapping is versioned against a pinned driver. Phase 0 of the
//! rollout records `list-tools` output next to the pinned commit and this
//! module's tests pin the mapping, so an upgrade that changes the surface fails
//! a test instead of silently degrading every action.
//!
//! Two facts about the pinned engine (cua-driver 0.31.0) drive the whole
//! mapping, and getting either wrong fails *every* call:
//!
//! * **The driver addresses applications by `pid`, not by name.** Its schemas
//!   are `additionalProperties: false`, so the `app` key this crate's own tool
//!   vocabulary uses is refused outright as an unknown argument. Window ids are
//!   integers, while this crate carries them as strings, and a window whose id
//!   is not passed explicitly is not resolved from the pid alone on Wayland.
//!   The adapter therefore resolves `app` + `window_id` against the driver's
//!   own directory (`list_apps`) before every call.
//! * **An element is addressed by the driver's `element_token`**, an opaque
//!   handle scoped to one `get_window_state` snapshot. The service addresses
//!   elements by index, so this adapter keeps the index→token map of the last
//!   observation and translates at the boundary. The map is engine-internal:
//!   nothing above this module sees the driver's handles.
//!
//! A refusal is also not a broken channel. The driver answers a rejected call
//! with a JSON document on **stdout** and a non-zero exit, so the adapter reads
//! both streams and surfaces the engine's own code and message; treating that
//! as a pipe failure is what turns a precise error into a silent one.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::process::Command;

use vibex_core::{
    ComputerApplication, ComputerPermissionReport, ComputerPermissionState, ComputerPlatform,
    ComputerRect, ComputerScreenshot, ComputerUnavailableReason, ComputerUnverifiedReason,
    ComputerWindow,
};

use crate::driver_mcp::{
    DriverManifestInfo, MCP_HANDSHAKE_TIMEOUT, McpToolOutcome, PersistentMcpClient,
    capabilities_from_tool_names, parse_manifest_info,
};
use crate::engine::{
    ComputerEngine, EngineActionResult, EngineAgentCursorCommand, EngineAppState,
    EngineCapabilities, EngineClick, EngineCursorHit, EngineDiffObservation, EngineDiffRequest,
    EngineDrag, EngineElement, EnginePressKey, EngineProbe, EngineScroll, EngineSetValue,
    EngineStateRequest, EngineTypeText, EngineVerifyOutcome, EngineVerifyRequest,
    EngineVerifyResult, EngineZoomRequest, parse_version_triple,
};
use crate::error::{ComputerError, ComputerResult, codes};

/// Environment variable overriding the driver path.
pub const DRIVER_PATH_ENV: &str = "VIBEX_COMPUTER_DRIVER";
/// Default command name looked up on `PATH`.
pub const DRIVER_COMMAND: &str = "cua-driver";
/// Per-invocation deadline.
pub const DRIVER_TIMEOUT_MS: u64 = 20_000;
/// The same deadline as a `Duration`, for the calls that use `tokio::time`.
const DRIVER_PROBE_TIMEOUT_DURATION: Duration = Duration::from_millis(DRIVER_PROBE_TIMEOUT_MS);
/// Deadline for the readiness probe, which must never hold startup.
pub const DRIVER_PROBE_TIMEOUT_MS: u64 = 5_000;
/// Deadline for `cua-driver check-update --json`, bounded so offline hosts
/// never stall Settings.
const DRIVER_UPDATE_CHECK_TIMEOUT: Duration = Duration::from_secs(8);
/// Best-effort deadline for stopping a running `cua-driver` daemon before
/// swapping binaries during an upgrade.
const DRIVER_STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// Result of querying `cua-driver check-update --json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverUpdateInfo {
    pub current_version: Option<String>,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub release_notes_url: Option<String>,
}

/// Parses the structured JSON emitted by `cua-driver check-update --json`.
///
/// Returns `None` when the output is empty, unparseable, or reports an error
/// without a usable latest version.
pub fn parse_driver_update_json(raw: &str) -> Option<DriverUpdateInfo> {
    let value: Value = serde_json::from_str(raw.trim()).ok()?;
    let obj = value.as_object()?;
    let current_version = obj
        .get("current_version")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let latest_version = obj
        .get("latest_version")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let release_notes_url = obj
        .get("release_notes_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let has_error = obj
        .get("error")
        .is_some_and(|v| !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty()));
    if has_error && latest_version.is_none() {
        return None;
    }
    let update_available = obj
        .get("update_available")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        && latest_version.is_some();
    Some(DriverUpdateInfo {
        current_version,
        latest_version,
        update_available,
        release_notes_url,
    })
}
/// How long the resolved application directory is reused.
///
/// Short on purpose: a window that opened or closed between two calls must not
/// be addressed from a stale id, and the directory is one extra driver call
/// when it does expire.
const DRIVER_DIRECTORY_TTL: Duration = Duration::from_secs(2);
/// How long a daemon asked to stop is given before the child is killed.
const DAEMON_STOP_GRACE: Duration = Duration::from_secs(2);
/// `CREATE_NO_WINDOW`, the creation flag that keeps a console program from
/// being given a console window it would show over the reader's desktop.
#[cfg(windows)]
const WINDOWS_CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// State of the optional persistent MCP stdio session owned by a
/// [`CuaDriverCli`] instance.
#[derive(Debug, Default)]
enum McpTransportSlot {
    /// Not yet attempted.
    #[default]
    Unchecked,
    /// Active persistent JSON-RPC stdio session.
    Connected(Box<PersistentMcpClient>),
    /// Driver binary does not expose `manifest` / MCP stdio; fall back to
    /// one-shot `cua-driver call`.
    Unavailable,
}

/// A driver binary that speaks `cua-driver`'s protocol.
///
/// Prefers a long-lived `cua-driver mcp` stdio session (eliminating per-action
/// process-spawn latency and preserving session-scoped `zoom` and agent cursor
/// state on `cua-driver 0.79.x`), and falls back transparently to one-shot
/// `call <tool> <json>` against minimal or legacy binaries.
#[derive(Debug)]
pub struct CuaDriverCli {
    executable: PathBuf,
    /// Environment the driver needs. The Wayland opt-in is the one that
    /// matters: without it the driver refuses background input rather than
    /// pretending to work, and the runtime passes the user's choice through
    /// instead of deciding for them.
    extra_env: Vec<(String, String)>,
    /// Host environment variables stripped before running the driver (used by
    /// the Linux Xvfb virtual desktop to isolate X11 from host Wayland).
    env_removals: Vec<String>,
    /// Optional Win32 desktop name (`WinSta0\...`) for launching the daemon on
    /// an isolated Windows desktop.
    windows_desktop: Option<String>,
    /// The socket the daemon listens on. `None` uses the driver's own default,
    /// which is what lets it share a daemon the user already started.
    socket: Option<PathBuf>,
    /// The daemon this client started, kept so it dies with the helper.
    daemon: tokio::sync::Mutex<Option<tokio::process::Child>>,
    /// Long-lived MCP stdio transport when supported by the installed binary.
    mcp: tokio::sync::Mutex<McpTransportSlot>,
    /// Cached `cua-driver manifest` probe (read-only, no daemon required).
    manifest: tokio::sync::Mutex<Option<Option<DriverManifestInfo>>>,
    /// Conservative probed capabilities of this driver binary.
    capabilities: tokio::sync::Mutex<Option<EngineCapabilities>>,
    /// Public session label repeated on session-scoped `0.79.x` tools (`zoom`,
    /// `set_agent_cursor_*`, `verify_state`).
    session_label: String,
    /// The driver's own directory: canonical applications with their pid, their
    /// launcher and their integer window ids.
    directory: tokio::sync::Mutex<Option<Directory>>,
    /// The element handles of the last observation of each application+window.
    tokens: tokio::sync::Mutex<Vec<TokenSnapshot>>,
    /// Set once an idle release stopped the daemon: the handles it had issued
    /// died with it, and an action naming one must be told to observe again.
    handles_released: AtomicBool,
    /// Serializes the Wayland measurement, whose two probes bind fixed paths.
    wayland_measure: tokio::sync::Mutex<()>,
}

impl Clone for CuaDriverCli {
    fn clone(&self) -> Self {
        Self {
            executable: self.executable.clone(),
            extra_env: self.extra_env.clone(),
            env_removals: self.env_removals.clone(),
            windows_desktop: self.windows_desktop.clone(),
            socket: self.socket.clone(),
            // A clone is a second handle on the same daemon, not a second
            // daemon: the child stays with the original.
            daemon: tokio::sync::Mutex::new(None),
            mcp: tokio::sync::Mutex::new(McpTransportSlot::Unchecked),
            manifest: tokio::sync::Mutex::new(None),
            capabilities: tokio::sync::Mutex::new(None),
            session_label: self.session_label.clone(),
            // Resolved state is cheap to rebuild and must never be shared by
            // reference: a cloned adapter that answered from the original's
            // observations would hand out handles it does not own.
            directory: tokio::sync::Mutex::new(None),
            tokens: tokio::sync::Mutex::new(Vec::new()),
            handles_released: AtomicBool::new(false),
            wayland_measure: tokio::sync::Mutex::new(()),
        }
    }
}

/// The driver's directory, as this crate needs it.
#[derive(Debug, Default)]
struct Directory {
    at: Option<std::time::Instant>,
    apps: Vec<DirectoryApp>,
}

/// One application the driver reports, in the driver's own vocabulary.
#[derive(Debug, Clone, Default)]
struct DirectoryApp {
    /// The canonical id this crate hands to a model.
    id: String,
    name: String,
    pid: Option<i64>,
    /// The launcher command, round-tripped into `launch_app`.
    launch_path: Option<String>,
    windows: Vec<DirectoryWindow>,
}

/// One top-level window the driver reports.
#[derive(Debug, Clone)]
struct DirectoryWindow {
    id: i64,
    on_screen: bool,
}

/// Where one resolved application lives, in the driver's vocabulary.
#[derive(Debug, Clone)]
struct ResolvedTarget {
    pid: i64,
    /// The integer window id the driver accepts, when the app has a window.
    window_id: Option<i64>,
    /// The same id as this crate spells it, for the token map.
    window_key: Option<String>,
}

/// The element handles of one observation.
#[derive(Debug, Clone)]
struct TokenSnapshot {
    app_id: String,
    window_key: Option<String>,
    /// Driver element index → the driver's own `element_token`.
    tokens: std::collections::HashMap<usize, String>,
}

impl CuaDriverCli {
    /// Uses an explicit driver path.
    pub fn new(executable: impl Into<PathBuf>) -> Self {
        Self {
            executable: executable.into(),
            extra_env: Vec::new(),
            env_removals: Vec::new(),
            windows_desktop: None,
            socket: None,
            daemon: tokio::sync::Mutex::new(None),
            mcp: tokio::sync::Mutex::new(McpTransportSlot::Unchecked),
            manifest: tokio::sync::Mutex::new(None),
            capabilities: tokio::sync::Mutex::new(None),
            session_label: format!("vibex-{}", std::process::id()),
            directory: tokio::sync::Mutex::new(None),
            tokens: tokio::sync::Mutex::new(Vec::new()),
            handles_released: AtomicBool::new(false),
            wayland_measure: tokio::sync::Mutex::new(()),
        }
    }

    /// Uses a specific daemon socket instead of the driver's default.
    pub fn with_socket(mut self, socket: impl Into<PathBuf>) -> Self {
        self.socket = Some(socket.into());
        self
    }

    fn socket_args(&self) -> Vec<String> {
        match &self.socket {
            Some(socket) => vec!["--socket".to_string(), socket.to_string_lossy().to_string()],
            None => Vec::new(),
        }
    }

    /// Adds one environment variable for every driver invocation.
    pub fn with_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.extra_env.push((key.into(), value.into()));
        self
    }

    /// Strips one inherited environment variable before every driver invocation.
    pub fn without_env(mut self, key: impl Into<String>) -> Self {
        self.env_removals.push(key.into());
        self
    }

    /// Launches the driver daemon onto a specific Win32 desktop (`WinSta0\...`).
    pub fn with_windows_desktop(mut self, desktop: impl Into<String>) -> Self {
        self.windows_desktop = Some(desktop.into());
        self
    }

    /// One `cua-driver` invocation, carrying the environment this client holds.
    ///
    /// **The driver is a host binary, so it must not inherit an AppImage
    /// mount.** The AppImage launcher exports `APPDIR`, `APPIMAGE` and a
    /// `LD_LIBRARY_PATH` pointing inside `/tmp/.mount_*`; a driver started with
    /// that environment loads the bundle's `libglib`/`libdbus`/`libatspi`
    /// instead of the host's, and the mixed GLib stack fails with a symbol
    /// lookup error before it can reach `org.a11y.Bus`. The settings page then
    /// reports `AccessibilityBridgeMissing` for a driver it can see and run.
    /// The mount is stripped here, once, for every subcommand — probe, daemon
    /// and tool call alike.
    ///
    /// The engine is a console program and Vibex is a GUI one, so a spawn with
    /// no creation flags hands it a console window of its own: a black window
    /// over the reader's desktop for every probe, every `status` and every tool
    /// call, and one that stays up for as long as the daemon runs. The flag is
    /// per spawn and takes only that window — the streams stay exactly the
    /// pipes each caller sets, which is where the driver's answers are read.
    fn command(&self) -> Command {
        let mut command = Command::new(&self.executable);
        // Inherited values first, then this client's own overrides: an explicit
        // `with_env` value stays authoritative even when it looks like a path
        // list.
        vibex_core::process_environment::sanitize_inherited_appimage_environment(
            command.as_std_mut(),
        );
        for key in &self.env_removals {
            command.env_remove(key);
        }
        for (key, value) in &self.extra_env {
            command.env(key, value);
        }
        #[cfg(windows)]
        command.creation_flags(WINDOWS_CREATE_NO_WINDOW);
        command
    }

    /// Locates the driver: explicit override first, then `PATH`, then the
    /// install locations the project documents.
    ///
    /// The lookup is read-only. The runtime never installs the driver on a
    /// user's behalf; a missing engine is reported with the documented install
    /// step instead.
    pub fn discover() -> Option<Self> {
        let mut driver = if let Some(path) = std::env::var_os(DRIVER_PATH_ENV) {
            let path = PathBuf::from(path);
            if is_executable(&path) {
                Self::new(path)
            } else {
                return None;
            }
        } else if let Some(path) = lookup_on_path(DRIVER_COMMAND) {
            Self::new(path)
        } else {
            Self::new(discover_well_known()?)
        };
        if let Some(enabled) = std::env::var_os(ComputerPlatform::wayland_opt_in_variable()) {
            driver = driver.with_env(
                ComputerPlatform::wayland_opt_in_variable(),
                enabled.to_string_lossy().to_string(),
            );
        }
        Some(driver)
    }

    pub fn executable(&self) -> &Path {
        &self.executable
    }

    /// Runs one driver tool and returns its parsed reply.
    ///
    /// Prefers the long-lived MCP stdio session when the installed driver
    /// supports it, falling back cleanly to one-shot `cua-driver call` (and
    /// starting the daemon on demand if none is listening yet).
    async fn invoke(&self, tool: &str, params: &Value) -> ComputerResult<Value> {
        self.invoke_routed(tool, params, DRIVER_TIMEOUT_MS, false)
            .await
    }

    /// Runs one driver tool while accepting a partial document (such as a
    /// capture-only `get_window_state` carrying `screenshot_error`).
    async fn invoke_partial(
        &self,
        tool: &str,
        params: &Value,
        timeout_ms: u64,
    ) -> ComputerResult<Value> {
        self.invoke_routed(tool, params, timeout_ms, true).await
    }

    async fn invoke_routed(
        &self,
        tool: &str,
        params: &Value,
        timeout_ms: u64,
        accept_partial: bool,
    ) -> ComputerResult<Value> {
        if let Some(result) = self
            .try_invoke_persistent(tool, params, timeout_ms, accept_partial)
            .await
        {
            return result;
        }
        match self
            .invoke_inner(tool, params, timeout_ms, accept_partial)
            .await
        {
            Ok(reply) => Ok(reply),
            Err(error) if error.code == "computer_driver_daemon_missing" => {
                self.ensure_daemon().await?;
                self.invoke_inner(tool, params, timeout_ms, accept_partial)
                    .await
            }
            Err(error) => Err(error),
        }
    }

    /// Attempts to execute `tool` over the persistent MCP stdio session.
    ///
    /// Returns `None` when the binary does not expose a usable `manifest` /
    /// MCP stdio transport so the caller falls back cleanly to one-shot CLI.
    async fn try_invoke_persistent(
        &self,
        tool: &str,
        params: &Value,
        timeout_ms: u64,
        accept_partial: bool,
    ) -> Option<ComputerResult<Value>> {
        for attempt in 0..2 {
            // Fast check before doing any external work.
            {
                let slot = self.mcp.lock().await;
                if matches!(*slot, McpTransportSlot::Unavailable) {
                    return None;
                }
            }

            let manifest = match self.probe_manifest().await {
                Some(info) => info,
                None => {
                    *self.mcp.lock().await = McpTransportSlot::Unavailable;
                    return None;
                }
            };

            let needs_connect = {
                let mut slot = self.mcp.lock().await;
                match &mut *slot {
                    McpTransportSlot::Unavailable => return None,
                    McpTransportSlot::Connected(client) => {
                        if client.is_alive() {
                            false
                        } else {
                            *slot = McpTransportSlot::Unchecked;
                            drop(slot);
                            self.tokens.lock().await.clear();
                            self.handles_released.store(true, Ordering::Release);
                            true
                        }
                    }
                    McpTransportSlot::Unchecked => true,
                }
            };

            if needs_connect {
                let use_direct = if self.socket.is_some() {
                    if let Err(error) = self.ensure_daemon().await {
                        return Some(Err(error));
                    }
                    false
                } else {
                    manifest.supports_direct_flag
                        && !cfg!(target_os = "macos")
                        && !self.daemon_is_running().await
                };

                let cmd = self.build_mcp_command(&manifest, use_direct);
                match PersistentMcpClient::spawn(cmd, Some(&manifest), MCP_HANDSHAKE_TIMEOUT).await
                {
                    Ok(client) => {
                        let caps = client.capabilities().clone();
                        *self.capabilities.lock().await = Some(caps);
                        *self.mcp.lock().await = McpTransportSlot::Connected(Box::new(client));
                    }
                    Err(_) if !use_direct && attempt == 0 => {
                        if self.ensure_daemon().await.is_ok() {
                            continue;
                        }
                        *self.mcp.lock().await = McpTransportSlot::Unavailable;
                        return None;
                    }
                    Err(_) => {
                        *self.mcp.lock().await = McpTransportSlot::Unavailable;
                        return None;
                    }
                }
            }

            let call_result = {
                let mut slot = self.mcp.lock().await;
                let McpTransportSlot::Connected(client) = &mut *slot else {
                    return None;
                };
                match client
                    .call_tool(tool, params, Duration::from_millis(timeout_ms))
                    .await
                {
                    Ok(outcome) => Ok(outcome),
                    Err(error) => {
                        *slot = McpTransportSlot::Unchecked;
                        Err(error)
                    }
                }
            };

            match call_result {
                Ok(McpToolOutcome::Ok(value)) => return Some(Ok(value)),
                Ok(McpToolOutcome::Refused { structured, text }) => {
                    if accept_partial
                        && let Some(value) = structured.as_ref().filter(|v| is_partial_answer(v))
                    {
                        return Some(Ok(value.clone()));
                    }
                    let error = classify_refusal(tool, structured.as_ref(), &text, "mcp_error");
                    if error.code == "computer_driver_daemon_missing" && attempt == 0 {
                        self.drop_persistent_mcp().await;
                        if let Err(start_error) = self.ensure_daemon().await {
                            return Some(Err(start_error));
                        }
                        continue;
                    }
                    return Some(Err(error));
                }
                Err(error) => {
                    self.tokens.lock().await.clear();
                    self.handles_released.store(true, Ordering::Release);
                    return Some(Err(error));
                }
            }
        }
        None
    }

    fn build_mcp_command(&self, manifest: &DriverManifestInfo, use_direct: bool) -> Command {
        let mut command = self.command();
        command.arg("mcp");
        if manifest.supports_legacy_mcp_flag {
            command.arg("--legacy-mcp");
        }
        if self.socket.is_some() {
            command.args(self.socket_args());
        } else if use_direct {
            command.arg("--direct");
        }
        command
    }

    async fn drop_persistent_mcp(&self) -> bool {
        let existing = {
            let mut slot = self.mcp.lock().await;
            match std::mem::take(&mut *slot) {
                McpTransportSlot::Connected(client) => Some(client),
                McpTransportSlot::Unavailable => {
                    *slot = McpTransportSlot::Unavailable;
                    None
                }
                McpTransportSlot::Unchecked => None,
            }
        };
        if let Some(client) = existing {
            (*client).shutdown().await;
            true
        } else {
            false
        }
    }

    /// Checks whether a newer `cua-driver` release is available via the
    /// driver's own read-only `check-update --json` subcommand.
    ///
    /// Never fails hard: older drivers lacking `check-update` or offline
    /// environments cleanly return `None`.
    pub async fn check_update(&self, force_refresh: bool) -> Option<DriverUpdateInfo> {
        let mut command = self.command();
        command.arg("check-update").arg("--json");
        if force_refresh {
            command.arg("--no-cache");
        }
        command.stdin(Stdio::null()).kill_on_drop(true);
        let output = output_within(command, DRIVER_UPDATE_CHECK_TIMEOUT)
            .await
            .ok()?
            .ok()?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        parse_driver_update_json(&stdout)
    }

    /// Best-effort stop of any user-level `cua-driver` daemon before upgrading
    /// the binary in place so locked executables (Windows) or stale daemons
    /// (Linux/macOS) do not outlive the upgrade.
    pub async fn stop_daemon_best_effort(&self) {
        let mut command = self.command();
        command.arg("stop").stdin(Stdio::null()).kill_on_drop(true);
        let _ = output_within(command, DRIVER_STOP_TIMEOUT).await;
    }

    /// Reads `cua-driver manifest` once (read-only, no daemon required).
    async fn probe_manifest(&self) -> Option<DriverManifestInfo> {
        {
            let guard = self.manifest.lock().await;
            if let Some(cached) = guard.as_ref() {
                return cached.clone();
            }
        }
        let mut command = self.command();
        command
            .arg("manifest")
            .stdin(Stdio::null())
            .kill_on_drop(true);
        let parsed = match output_within(command, DRIVER_PROBE_TIMEOUT_DURATION).await {
            Ok(Ok(output)) if output.status.success() => {
                let stdout = String::from_utf8_lossy(&output.stdout);
                serde_json::from_str::<Value>(stdout.trim())
                    .ok()
                    .filter(|value| {
                        value.get("binary_version").is_some() || value.get("subcommands").is_some()
                    })
                    .map(|value| parse_manifest_info(&value))
            }
            _ => None,
        };
        *self.manifest.lock().await = Some(parsed.clone());
        parsed
    }

    /// Whether `get_window_state` on this driver expects `tree_format: "elements"`.
    async fn wants_tree_format(&self) -> bool {
        if let Some(caps) = self.capabilities.lock().await.as_ref() {
            return caps.tree_format;
        }
        if let Some(manifest) = self.probe_manifest().await {
            return manifest
                .version
                .as_deref()
                .and_then(parse_version_triple)
                .is_some_and(|version| version >= (0, 35, 0));
        }
        false
    }

    async fn set_tree_format_capability(&self, supported: bool) {
        let mut guard = self.capabilities.lock().await;
        match guard.as_mut() {
            Some(caps) => caps.tree_format = supported,
            None => {
                *guard = Some(EngineCapabilities {
                    tree_format: supported,
                    ..EngineCapabilities::default()
                });
            }
        }
    }

    /// Starts the engine's daemon if nothing is listening yet.
    async fn ensure_daemon(&self) -> ComputerResult<()> {
        let mut guard = self.daemon.lock().await;
        if self.daemon_is_running().await {
            return Ok(());
        }
        #[cfg(windows)]
        if let Some(desktop) = self.windows_desktop.as_deref() {
            let mut cmd_line = format!("\"{}\" serve", self.executable.display());
            if let Some(socket) = &self.socket {
                cmd_line.push_str(&format!(" --socket \"{}\"", socket.display()));
            }
            if crate::virtual_desktop::spawn_windows_daemon_on_desktop(desktop, &cmd_line).is_some()
            {
                for _ in 0..40 {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    if self.daemon_is_running().await {
                        return Ok(());
                    }
                }
            }
        }
        let mut command = self.command();
        command
            .arg("serve")
            .args(self.socket_args())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // The daemon holds the desktop session; it must not outlive the
            // helper that owns it.
            .kill_on_drop(true);
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let tokio_handle = tokio::runtime::Handle::try_current().ok();
        let child =
            vibex_core::process_environment::spawn_on_parent_death_signal_thread(move || {
                #[cfg(any(target_os = "linux", target_os = "android"))]
                let _enter = tokio_handle.as_ref().map(tokio::runtime::Handle::enter);
                vibex_core::process_environment::attach_parent_death_signal(command.as_std_mut());
                command.spawn()
            })
            .map_err(|error| {
                ComputerError::process(
                    codes::HELPER_FAILED,
                    "the desktop driver daemon could not be started",
                )
                .with_diagnostic("error", error.to_string())
            })?;
        *guard = Some(child);
        // Readiness is the daemon answering, not the process existing.
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if self.daemon_is_running().await {
                return Ok(());
            }
        }
        Err(ComputerError::process(
            codes::HELPER_FAILED,
            "the desktop driver daemon did not become ready",
        ))
    }

    /// Stops the daemon this client started, when it started one.
    ///
    /// The daemon is the engine's largest resident cost — a few hundred
    /// megabytes once it has captured the desktop, kept for as long as it runs
    /// — and the next tool call starts it again on its own, so a helper with no
    /// work gives it back. A daemon this client did not start is someone
    /// else's: one already listening on the driver's default socket when the
    /// first call came is reused and never stopped here.
    ///
    /// The handles the daemon issued die with it. They are forgotten here, and
    /// an action that names one is told to observe again rather than handed a
    /// token the next daemon would not know.
    ///
    /// Returns whether a running daemon was stopped.
    pub async fn release_idle_daemon(&self) -> bool {
        let mcp_released = self.drop_persistent_mcp().await;
        let mut guard = self.daemon.lock().await;
        let daemon_released = if let Some(mut child) = guard.take() {
            let running = matches!(child.try_wait(), Ok(None));
            if running {
                // Asked first, so the daemon removes its own socket; the child
                // is killed only when it does not leave on its own.
                if let Err(error) = self.stop_daemon().await {
                    tracing::debug!(
                        target: "vibex_computer",
                        code = %error.code,
                        "the idle desktop driver daemon did not stop when asked"
                    );
                }
                if tokio::time::timeout(DAEMON_STOP_GRACE, child.wait())
                    .await
                    .is_err()
                {
                    let _ = child.kill().await;
                }
            }
            running
        } else {
            false
        };
        drop(guard);
        if mcp_released || daemon_released {
            self.tokens.lock().await.clear();
            *self.directory.lock().await = None;
            self.handles_released.store(true, Ordering::Release);
            true
        } else {
            false
        }
    }

    /// Reads the driver's own permission report (macOS).
    ///
    /// Read-only: the probe never prompts, because a permission dialog belongs
    /// to a click in the settings rather than to a startup path.
    async fn run_permissions_status(&self) -> Option<Value> {
        let mut command = self.command();
        command
            .arg("permissions")
            .arg("status")
            .arg("--json")
            .stdin(Stdio::null())
            .kill_on_drop(true);
        let output = output_within(command, DRIVER_PROBE_TIMEOUT_DURATION)
            .await
            .ok()?
            .ok()?;
        if !output.status.success() {
            return None;
        }
        serde_json::from_slice(&output.stdout).ok()
    }

    /// Whether the driver reports a live daemon.
    pub async fn daemon_is_running(&self) -> bool {
        let mut command = self.command();
        command
            .arg("status")
            .args(self.socket_args())
            .stdin(Stdio::null())
            .kill_on_drop(true);
        let Ok(output) = output_within(command, Duration::from_secs(5)).await else {
            return false;
        };
        let Ok(output) = output else { return false };
        let text = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
        text.contains("daemon is running")
    }

    /// Makes the running daemon's Wayland backend match `enabled`, stopping a
    /// daemon that does not.
    ///
    /// The engine reuses whatever daemon already owns its socket, and a daemon
    /// **outlives the helper that started it** — it is spawned with
    /// `kill_on_drop`, but a helper that is killed never runs its destructors,
    /// so the daemon is reparented and keeps running. Without this, turning the
    /// backend on would be silently ignored: the new helper would reuse the old
    /// daemon and every native Wayland window would stay invisible while the
    /// settings said otherwise. The same applies in reverse, to a daemon left
    /// running with a backend the reader has since turned off.
    ///
    /// Returns whether a daemon was stopped. Only meaningful on Wayland;
    /// elsewhere it answers `false` and touches nothing.
    pub async fn align_daemon_wayland_backend(&self, enabled: bool) -> ComputerResult<bool> {
        self.align_daemon_wayland_backend_on(enabled, detect_platform())
            .await
    }

    async fn align_daemon_wayland_backend_on(
        &self,
        enabled: bool,
        platform: ComputerPlatform,
    ) -> ComputerResult<bool> {
        if platform != ComputerPlatform::LinuxWayland {
            return Ok(false);
        }
        if !self.daemon_is_running().await {
            return Ok(false);
        }
        let running_with_backend = self.wayland_backend_available().await.unwrap_or(false);
        if running_with_backend == enabled {
            return Ok(false);
        }
        self.stop_daemon().await?;
        Ok(true)
    }

    /// Stops the daemon this client would talk to.
    async fn stop_daemon(&self) -> ComputerResult<()> {
        let mut command = self.command();
        command
            .arg("stop")
            .args(self.socket_args())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let output = output_within(command, DRIVER_PROBE_TIMEOUT_DURATION)
            .await
            .map_err(|_| {
                ComputerError::process(
                    "computer_driver_timeout",
                    "the desktop driver did not stop its daemon before the deadline",
                )
            })?
            .map_err(|error| {
                ComputerError::process(
                    codes::ENGINE_MISSING,
                    "the desktop driver could not be started",
                )
                .with_diagnostic("error", error.to_string())
            })?;
        if !output.status.success() {
            return Err(driver_failure("stop", &output));
        }
        Ok(())
    }

    #[cfg(all(test, unix))]
    async fn invoke_with_timeout(
        &self,
        tool: &str,
        params: &Value,
        timeout_ms: u64,
    ) -> ComputerResult<Value> {
        self.invoke_inner(tool, params, timeout_ms, false).await
    }

    /// Like [`Self::invoke_with_timeout`], but a non-zero exit that still
    /// carries a document is an answer rather than a failure.
    ///
    /// The engine exits non-zero for a *partial* answer — a capture-only
    /// `get_window_state` whose pixels could not be attributed to the window
    /// comes back with `screenshot_error` and exit 1 — and turning that into a
    /// hard error would fail an observation the caller can still use.
    #[cfg(all(test, unix))]
    async fn invoke_allowing_partial(
        &self,
        tool: &str,
        params: &Value,
        timeout_ms: u64,
    ) -> ComputerResult<Value> {
        self.invoke_inner(tool, params, timeout_ms, true).await
    }

    async fn invoke_inner(
        &self,
        tool: &str,
        params: &Value,
        timeout_ms: u64,
        accept_partial: bool,
    ) -> ComputerResult<Value> {
        let encoded = serde_json::to_string(params).map_err(|error| {
            ComputerError::validation(
                "computer_driver_request_invalid",
                "the driver request could not be encoded",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        let mut command = self.command();
        command
            .arg("call")
            .arg(tool)
            .arg(&encoded)
            .args(self.socket_args())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let output = output_within(command, Duration::from_millis(timeout_ms))
            .await
            .map_err(|_| {
                ComputerError::process(
                    "computer_driver_timeout",
                    "the desktop driver did not answer before its deadline",
                )
                .with_diagnostic("tool", tool)
            })?
            .map_err(|error| {
                ComputerError::process(
                codes::ENGINE_MISSING,
                "the desktop driver could not be started",
            )
            .with_diagnostic("error", error.to_string())
            .with_recovery_hint(
                "Install the driver the runtime documents, or point VIBEX_COMPUTER_DRIVER at it.",
            )
            })?;
        if !output.status.success() {
            if accept_partial
                && let Some(value) = parse_driver_reply(&String::from_utf8_lossy(&output.stdout))
                && is_partial_answer(&value)
            {
                return Ok(value);
            }
            return Err(driver_failure(tool, &output));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        parse_driver_reply(&stdout).ok_or_else(|| {
            ComputerError::process(
                codes::HELPER_FAILED,
                format!("the desktop driver returned an unreadable reply for `{tool}`"),
            )
            .with_diagnostic("stdout", bounded_text(&stdout, 400))
        })
    }

    /// Reads the driver's own tool list, for the pinned surface fingerprint.
    ///
    /// `list-tools` is a subcommand that answers on its own, so this doubles as
    /// the cheapest proof that the binary really is the engine: it needs no
    /// daemon and touches no desktop.
    pub async fn tool_surface(&self) -> ComputerResult<String> {
        let mut command = self.command();
        command
            .arg("list-tools")
            .stdin(Stdio::null())
            .kill_on_drop(true);
        let output = output_within(command, DRIVER_PROBE_TIMEOUT_DURATION)
            .await
            .map_err(|_| {
                ComputerError::process(
                    codes::HELPER_FAILED,
                    "the desktop driver did not answer before its deadline",
                )
            })?
            .map_err(|error| {
                ComputerError::process(
                    codes::ENGINE_MISSING,
                    "the desktop driver could not be started",
                )
                .with_diagnostic("error", error.to_string())
            })?;
        if !output.status.success() {
            return Err(ComputerError::process(
                codes::HELPER_FAILED,
                "the desktop driver refused to list its tools",
            )
            .with_diagnostic(
                "stderr",
                bounded_text(&String::from_utf8_lossy(&output.stderr), 400),
            ));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let names = collect_tool_names_from_listing(&stdout);
        if names.is_empty() {
            return Err(ComputerError::process(
                codes::HELPER_FAILED,
                "the desktop driver reported no tools",
            ));
        }
        Ok(names.join(","))
    }
}

/// Address resolution: this crate's application ids and element indices become
/// the driver's pids, integer window ids and element tokens.
///
/// The driver refuses any key it does not know (`additionalProperties: false`),
/// so a call that is not addressed in its own vocabulary fails before it
/// touches the desktop — which is exactly what made every action fail as an
/// opaque helper error.
impl CuaDriverCli {
    /// Reads the driver's application list and, when the driver leaves every
    /// running application's `windows` array empty (as `cua-driver 0.31.0` does
    /// on Windows), merges top-level windows from `list_windows` by `pid`.
    async fn fetch_apps_and_directory(
        &self,
    ) -> ComputerResult<(Vec<ComputerApplication>, Vec<DirectoryApp>)> {
        let reply = self.invoke("list_apps", &json!({})).await?;
        let mut apps = parse_applications(&reply);
        let mut directory = parse_directory(&reply);
        if needs_window_enrichment(&directory)
            && let Ok(windows_reply) = self.invoke("list_windows", &json!({})).await
        {
            merge_windows_by_pid(&mut apps, &mut directory, &windows_reply);
        }
        #[cfg(target_os = "linux")]
        if let Some(display) = self.virtual_display() {
            filter_virtual_desktop_apps(&mut apps, &mut directory, display);
        }
        *self.directory.lock().await = Some(Directory {
            at: Some(std::time::Instant::now()),
            apps: directory.clone(),
        });
        Ok((apps, directory))
    }

    /// Refreshes the directory from the driver's own `list_apps` (enriched with
    /// `list_windows` when `list_apps` omits per-app windows).
    async fn refresh_directory(&self) -> ComputerResult<Vec<DirectoryApp>> {
        let (_, directory) = self.fetch_apps_and_directory().await?;
        Ok(directory)
    }

    /// The directory, reused while it is fresh.
    async fn directory(&self) -> ComputerResult<Vec<DirectoryApp>> {
        {
            let guard = self.directory.lock().await;
            if let Some(directory) = guard.as_ref()
                && !directory.apps.is_empty()
                && directory
                    .at
                    .map(|at| at.elapsed() < DRIVER_DIRECTORY_TTL)
                    .unwrap_or(false)
            {
                return Ok(directory.apps.clone());
            }
        }
        self.refresh_directory().await
    }

    /// Resolves one application entry, preferring the instance that owns the
    /// window the caller named.
    async fn resolve_app_entry(
        &self,
        app_id: &str,
        window_id: Option<&str>,
    ) -> ComputerResult<DirectoryApp> {
        let mut apps = self.directory().await?;
        if !apps.iter().any(|app| directory_app_matches(app, app_id)) {
            // A window that opened after the directory was cached, or an entry
            // that went away: one refresh is cheaper than a wrong "not found".
            apps = self.refresh_directory().await?;
        }
        let requested = window_id.and_then(|value| value.trim().parse::<i64>().ok());
        let pick = |entries: &[DirectoryApp]| {
            let candidates: Vec<&DirectoryApp> = entries
                .iter()
                .filter(|app| directory_app_matches(app, app_id))
                .collect();
            select_directory_app(&candidates, requested)
        };
        let mut selected = pick(&apps);
        let missing_window = selected.as_ref().is_some_and(|entry| {
            entry.windows.is_empty()
                || requested.is_some_and(|id| !entry.windows.iter().any(|window| window.id == id))
        });
        if missing_window {
            // A freshly launched application or newly opened window may not
            // have been present when the 2-second directory cache was filled.
            apps = self.refresh_directory().await?;
            selected = pick(&apps);
        }
        selected.ok_or_else(|| {
            ComputerError::validation(
                codes::UNKNOWN_APP,
                format!("`{app_id}` is not an application the desktop driver reports"),
            )
            .with_recovery_hint("Call computer_list_apps and use the app id it reports.")
        })
    }

    /// Resolves the running process an application id names.
    async fn resolve_pid(&self, app_id: &str) -> ComputerResult<i64> {
        let entry = self.resolve_app_entry(app_id, None).await?;
        entry.pid.filter(|pid| *pid > 0).ok_or_else(|| {
            ComputerError::conflict(
                codes::UNKNOWN_APP,
                format!(
                    "`{}` is installed but has no running process to act on",
                    entry.name
                ),
            )
            .with_recovery_hint("Launch the application first, then observe it again.")
        })
    }

    /// Resolves one application (and the window to act on) to driver ids.
    async fn resolve_target(
        &self,
        app_id: &str,
        window_id: Option<&str>,
    ) -> ComputerResult<ResolvedTarget> {
        let selected = self.resolve_app_entry(app_id, window_id).await?;
        let pid = selected.pid.filter(|pid| *pid > 0).ok_or_else(|| {
            ComputerError::conflict(
                codes::UNKNOWN_APP,
                format!(
                    "`{}` is installed but has no running process to act on",
                    selected.name
                ),
            )
            .with_recovery_hint("Launch the application first, then observe it again.")
        })?;
        let requested = window_id.and_then(|value| value.trim().parse::<i64>().ok());
        let window = requested
            .and_then(|id| selected.windows.iter().find(|window| window.id == id))
            .or_else(|| selected.windows.iter().find(|window| window.on_screen))
            .or_else(|| selected.windows.first());
        let Some(window) = window else {
            let mut error = ComputerError::conflict(
                codes::UNKNOWN_APP,
                format!(
                    "the desktop driver reports no window for `{}` (pid {pid})",
                    selected.name
                ),
            );
            if let Some(hint) = self.window_visibility_hint() {
                error = error.with_recovery_hint(hint);
            }
            return Err(error.with_diagnostic("pid", pid.to_string()));
        };
        Ok(ResolvedTarget {
            pid,
            window_id: Some(window.id),
            window_key: Some(window.id.to_string()),
        })
    }

    /// The isolated X11 display (e.g. `:89`) when this driver is bound to a
    /// Linux virtual desktop (`WAYLAND_DISPLAY` stripped and `DISPLAY` overridden).
    fn virtual_display(&self) -> Option<&str> {
        if !self.env_removals.iter().any(|key| key == "WAYLAND_DISPLAY") {
            return None;
        }
        self.extra_env
            .iter()
            .rev()
            .find(|(key, _)| key == "DISPLAY")
            .map(|(_, value)| value.as_str())
            .filter(|value| !value.is_empty())
    }

    /// Why a running application may have no visible window, when this machine
    /// has a known reason.
    fn window_visibility_hint(&self) -> Option<String> {
        if self.virtual_display().is_some() {
            return Some(
                "This process has no window on the isolated virtual desktop (it may belong to \
                 the host desktop). Call computer_launch_app to start an application inside the \
                 virtual desktop."
                    .to_string(),
            );
        }
        if detect_platform() == ComputerPlatform::LinuxWayland
            && std::env::var_os(ComputerPlatform::wayland_opt_in_variable()).is_none()
        {
            return Some(format!(
                "This is a Wayland session and the driver was not started with {}=1, so it only \
                 sees X11 windows. Set it in the environment Vibex starts from, then restart \
                 Vibex and the driver.",
                ComputerPlatform::wayland_opt_in_variable()
            ));
        }
        None
    }

    /// Records the element handles of one observation.
    ///
    /// The handles belong to the snapshot they came from, so an observation
    /// replaces the previous map for that application and window rather than
    /// merging with it.
    async fn remember_tokens(&self, app_id: &str, window_key: Option<&str>, reply: &Value) {
        let window_key =
            string_at(reply, &["window_id"]).or_else(|| window_key.map(str::to_string));
        let tokens = element_tokens(reply);
        let mut guard = self.tokens.lock().await;
        guard.retain(|snapshot| !(snapshot.app_id == app_id && snapshot.window_key == window_key));
        guard.push(TokenSnapshot {
            app_id: app_id.to_string(),
            window_key,
            tokens,
        });
        // One machine, a handful of applications: the bound is here so a long
        // session cannot grow this without limit.
        while guard.len() > COMPUTER_TOKEN_SNAPSHOTS {
            guard.remove(0);
        }
    }

    async fn supports_session_param(&self) -> bool {
        self.capabilities
            .lock()
            .await
            .as_ref()
            .is_some_and(|caps| caps.diff_observation || caps.meets_live_copilot_floor())
    }

    /// The driver's handle for one element of the last observation.
    async fn token_for(
        &self,
        app_id: &str,
        window_key: Option<&str>,
        index: usize,
    ) -> Option<String> {
        let guard = self.tokens.lock().await;
        // An exact window match first; otherwise the application's most recent
        // observation, which is what an action without a window id means.
        guard
            .iter()
            .rev()
            .find(|snapshot| {
                snapshot.app_id == app_id && snapshot.window_key.as_deref() == window_key
            })
            .or_else(|| {
                guard
                    .iter()
                    .rev()
                    .find(|snapshot| snapshot.app_id == app_id)
            })
            .and_then(|snapshot| snapshot.tokens.get(&index).cloned())
    }

    /// The token an element action needs, or the error that says why not.
    ///
    /// The two failures are kept apart because they demand opposite responses.
    /// An index the engine left out of a tree it *did* address is fixed by
    /// observing again with more elements; a window the engine cannot prove —
    /// on Linux, one with no accessibility tree, which leaves the engine with
    /// an X11 property fallback it refuses to act on — has no handle to get,
    /// and telling a model to observe again would be a loop with no exit.
    async fn required_token(
        &self,
        app_id: &str,
        window_key: Option<&str>,
        index: usize,
    ) -> ComputerResult<String> {
        if let Some(token) = self.token_for(app_id, window_key, index).await {
            return Ok(token);
        }
        let observed = self.observed_handles(app_id, window_key).await;
        if observed.is_none() && self.handles_released.load(Ordering::Acquire) {
            // The observation was held by a daemon that has since been stopped
            // while idle. Observing again is exactly the fix here, which is
            // what tells this apart from a window the engine cannot prove.
            return Err(ComputerError::validation(
                codes::STALE_REFERENCE,
                "the desktop driver was restarted after a period without work, and the element \
                 handles of the earlier observation went with it",
            )
            .with_recovery_hint(
                "Observe the window again with computer_get_app_state and use the references it \
                 returns.",
            )
            .with_diagnostic("app", app_id.to_string()));
        }
        let error = if observed == Some(true) {
            ComputerError::validation(
                codes::ELEMENT_NOT_ADDRESSABLE,
                format!(
                    "the engine issued no handle for element {index} in this window; observe it \
                     again if you need an element it did list"
                ),
            )
        } else {
            ComputerError::validation(
                codes::ELEMENT_NOT_ADDRESSABLE,
                "the engine issued no element handles for this window: it could not prove which \
                 window the tree belongs to, and it refuses to act on a tree it cannot prove. \
                 Observing again will not change that.",
            )
        };
        Err(error
            .with_recovery_hint(
                "Element actions need a window whose accessibility tree the engine can prove; \
                 choose another window or application.",
            )
            .with_diagnostic("app", app_id.to_string()))
    }

    /// Whether the last observation of this application carried any element
    /// handles at all, or `None` when no observation of it is held.
    async fn observed_handles(&self, app_id: &str, window_key: Option<&str>) -> Option<bool> {
        let guard = self.tokens.lock().await;
        guard
            .iter()
            .rev()
            .find(|snapshot| {
                snapshot.app_id == app_id && snapshot.window_key.as_deref() == window_key
            })
            .or_else(|| {
                guard
                    .iter()
                    .rev()
                    .find(|snapshot| snapshot.app_id == app_id)
            })
            .map(|snapshot| !snapshot.tokens.is_empty())
    }

    /// Measures what this Wayland session shows with and without the driver's
    /// experimental backend.
    ///
    /// The measurement is a comparison, because that is the only honest answer,
    /// and it is taken with **two short-lived probe daemons** — one as
    /// configured, one with the backend on — rather than against the live
    /// daemon. The live daemon may already be running with the backend enabled,
    /// and a measurement that compared against it would see the same windows on
    /// both sides and conclude the backend was never needed, turning itself off
    /// again. Two private sockets also mean the live helper's daemon is never
    /// disturbed.
    ///
    /// A session whose windows appear either way needs no opt-in; a compositor
    /// that cannot advertise the manager globals measures unavailable and never
    /// will.
    ///
    /// Only meaningful on Wayland: elsewhere it answers a default immediately
    /// and touches nothing.
    pub async fn detect_wayland_windows(&self) -> ComputerResult<WaylandWindowDetection> {
        if detect_platform() != ComputerPlatform::LinuxWayland {
            return Ok(WaylandWindowDetection::default());
        }
        // One measurement at a time: both probes bind a socket path derived from
        // this process, and a second concurrent run would race for it and
        // measure an empty desktop.
        let _serialized = self.wayland_measure.lock().await;
        let configured = self.probe_window_ids(false).await.1;
        let (backend_available, wayland) = self.probe_window_ids(true).await;
        Ok(WaylandWindowDetection {
            configured_windows: configured.len(),
            wayland_windows: wayland.len(),
            backend_available,
        })
    }

    /// Starts one private probe daemon and reads the windows it sees.
    ///
    /// The daemon is this call's only owner and `kill_on_drop` is set, so
    /// dropping the adapter releases the compositor connection; the socket file
    /// is removed as well, because the next measurement has to bind it again.
    async fn probe_window_ids(&self, wayland: bool) -> (bool, Vec<i64>) {
        let socket = wayland_probe_socket(wayland);
        let _ = std::fs::remove_file(&socket);
        let mut probe = self.clone().with_socket(&socket);
        if wayland {
            probe = probe.with_env(ComputerPlatform::wayland_opt_in_variable(), "1");
        }
        let backend_available = if wayland {
            probe.wayland_backend_available().await.unwrap_or(false)
        } else {
            false
        };
        let windows = probe.window_ids().await.unwrap_or_default();
        drop(probe);
        let _ = std::fs::remove_file(&socket);
        (backend_available, windows)
    }

    /// The driver's top-level window ids, with the current configuration.
    async fn window_ids(&self) -> ComputerResult<Vec<i64>> {
        let reply = self.invoke("list_windows", &json!({})).await?;
        Ok(reply
            .get("windows")
            .and_then(Value::as_array)
            .map(|windows| {
                windows
                    .iter()
                    .filter_map(|window| integer_at(window, &["window_id", "id", "handle"]))
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Best-effort resize of a launched application's main top-level window so
    /// it fills the isolated virtual desktop when no window manager maximizes
    /// it automatically.
    #[cfg(target_os = "linux")]
    pub(crate) async fn fit_window_to_desktop(
        &self,
        pid: Option<i32>,
        desktop_width: u32,
        desktop_height: u32,
    ) {
        let Some(target_pid) = pid.filter(|&p| p > 0) else {
            return;
        };
        let mut candidate = None;
        for attempt in 0..4 {
            if attempt > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
            let Ok(reply) = self
                .invoke_routed("list_windows", &json!({}), DRIVER_PROBE_TIMEOUT_MS, false)
                .await
            else {
                return;
            };
            let Some(windows) = reply.get("windows").and_then(Value::as_array) else {
                continue;
            };
            candidate = windows
                .iter()
                .filter_map(|window| {
                    let win_pid = integer_at(window, &["pid"])?;
                    if win_pid != i64::from(target_pid) {
                        return None;
                    }
                    let window_id = integer_at(window, &["window_id", "id", "handle"])?;
                    let bounds = rect_at(window, &["bounds", "frame"])?;
                    // Skip tiny utility/splash windows.
                    if bounds.width < 300.0 || bounds.height < 200.0 {
                        return None;
                    }
                    let area = bounds.width * bounds.height;
                    Some((window_id, bounds, area))
                })
                .max_by(|a, b| a.2.total_cmp(&b.2));
            if candidate.is_some() {
                break;
            }
        }
        let Some((window_id, bounds, _)) = candidate else {
            return;
        };
        let target_w = f64::from(desktop_width);
        let target_h = f64::from(desktop_height);
        if bounds.x.abs() <= 1.0
            && bounds.y.abs() <= 1.0
            && (bounds.width - target_w).abs() <= 4.0
            && (bounds.height - target_h).abs() <= 4.0
        {
            return;
        }
        let _ = self
            .invoke_routed(
                "set_window_frame",
                &json!({
                    "pid": target_pid,
                    "window_id": window_id,
                    "x": 0,
                    "y": 0,
                    "width": desktop_width,
                    "height": desktop_height,
                }),
                DRIVER_PROBE_TIMEOUT_MS,
                false,
            )
            .await;
        let _ = self.refresh_directory().await;
    }

    /// Launches an application inside an isolated virtual desktop, adding
    /// profile isolation, X11/occlusion flags, and full-display sizing arguments
    /// for Chromium/Firefox browsers so they never attach to a host browser's
    /// singleton socket or trip Windows Chromium occlusion refusal (0.84.0).
    #[cfg(any(target_os = "linux", windows))]
    pub(crate) async fn launch_app_in_virtual_desktop(
        &self,
        app_id: &str,
        profile_root: Option<&std::path::Path>,
        desktop_width: u32,
        desktop_height: u32,
    ) -> ComputerResult<ComputerApplication> {
        let apps = self.directory().await?;
        let entry = apps
            .iter()
            .find(|app| directory_app_matches(app, app_id))
            .cloned()
            .ok_or_else(|| {
                ComputerError::validation(
                    codes::UNKNOWN_APP,
                    format!("`{app_id}` is not an application the desktop driver reports"),
                )
                .with_recovery_hint("Call computer_list_apps and use the app id it reports.")
            })?;
        let extra_args = virtual_desktop_browser_launch_args(
            app_id,
            &entry.name,
            entry.launch_path.as_deref(),
            profile_root,
            desktop_width,
            desktop_height,
        );
        self.launch_directory_entry(&entry, &extra_args).await
    }

    async fn launch_directory_entry(
        &self,
        entry: &DirectoryApp,
        additional_arguments: &[String],
    ) -> ComputerResult<ComputerApplication> {
        // The launcher command is what this engine resolves; the display name
        // is the fallback it tries as a command too.
        let mut params = match &entry.launch_path {
            Some(path) if !path.trim().is_empty() => json!({ "launch_path": path }),
            _ => json!({ "name": entry.name }),
        };
        if !additional_arguments.is_empty() {
            params["additional_arguments"] = json!(additional_arguments);
        }
        let reply = self.invoke("launch_app", &params).await?;
        let mut launched = parse_applications(&reply);
        if launched.is_empty() {
            // The engine answered; the launch succeeded as far as it is
            // concerned. Report the identity the caller already addresses, and
            // no pid: the directory entry's pid is the *pre-launch* one, and
            // presenting it as the launched process would turn a dispatch into
            // a verified launch.
            launched.push(ComputerApplication {
                app_id: entry.id.clone(),
                display_name: entry.name.clone(),
                executable_path: None,
                bundle_id: None,
                running: true,
                pid: None,
                windows: Vec::new(),
            });
        }
        self.refresh_directory().await.ok();
        Ok(launched.pop().expect("a launched application was built"))
    }

    /// Whether the compositor advertises what the Wayland backend needs.
    async fn wayland_backend_available(&self) -> ComputerResult<bool> {
        let reply = self.invoke("health_report", &json!({})).await?;
        Ok(reply
            .get("checks")
            .and_then(Value::as_array)
            .map(|checks| {
                checks.iter().any(|check| {
                    string_at(check, &["name"]).as_deref() == Some("wayland_backend")
                        && string_at(check, &["status"]).as_deref() == Some("pass")
                })
            })
            .unwrap_or(false))
    }
}

/// Maximum Unix domain socket path length kept safely below the ~104-108 byte
/// `sockaddr_un.sun_path` ceiling on Linux and macOS.
#[cfg(unix)]
const MAX_WAYLAND_PROBE_SOCKET_BYTES: usize = 96;

/// The socket a Wayland probe daemon binds.
///
/// It must not be the socket the live helper's daemon owns: the two views have
/// to be measured independently, and the backend-on view would otherwise be
/// compared against itself.
fn wayland_probe_socket(wayland: bool) -> PathBuf {
    wayland_probe_socket_from(
        wayland,
        std::process::id(),
        std::env::var_os("XDG_RUNTIME_DIR"),
        std::env::var_os("TMPDIR"),
        std::env::var_os("HOME"),
        std::env::temp_dir(),
    )
}

#[cfg(unix)]
fn is_private_xdg_runtime_dir(dir: &Path, euid: u32) -> bool {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

    if !dir.is_absolute() {
        return false;
    }
    let Ok(meta) = std::fs::symlink_metadata(dir) else {
        return false;
    };
    !meta.file_type().is_symlink()
        && meta.is_dir()
        && meta.uid() == euid
        && (meta.permissions().mode() & 0o077) == 0
}

#[cfg(unix)]
fn ensure_private_unix_dir(dir: &Path, euid: u32) -> bool {
    use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};

    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != euid {
                return false;
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true).mode(0o700);
            if builder.create(dir).is_err() {
                return false;
            }
            let Ok(meta) = std::fs::symlink_metadata(dir) else {
                return false;
            };
            if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != euid {
                return false;
            }
        }
        Err(_) => return false,
    }
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).is_ok()
}

#[cfg(unix)]
fn non_empty_absolute_dir(raw: Option<std::ffi::OsString>) -> Option<PathBuf> {
    raw.filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn wayland_probe_socket_from(
    wayland: bool,
    pid: u32,
    xdg_runtime_dir: Option<std::ffi::OsString>,
    tmpdir: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
    fallback_temp: PathBuf,
) -> PathBuf {
    let suffix = if wayland { "backend" } else { "x11" };
    let file_name = format!("p-{pid}-{suffix}.sock");

    #[cfg(unix)]
    {
        // SAFETY: `geteuid` has no preconditions and returns the effective UID.
        let euid = unsafe { libc::geteuid() };

        if let Some(xdg) = non_empty_absolute_dir(xdg_runtime_dir)
            && is_private_xdg_runtime_dir(&xdg, euid)
        {
            let dir = xdg.join("vibex-wl");
            let socket = dir.join(&file_name);
            if socket.as_os_str().as_encoded_bytes().len() < MAX_WAYLAND_PROBE_SOCKET_BYTES
                && ensure_private_unix_dir(&dir, euid)
            {
                return socket;
            }
        }

        let user_dir_name = format!("vibex-wl-{euid}");
        let mut bases = Vec::with_capacity(3);
        if let Some(dir) = non_empty_absolute_dir(tmpdir) {
            bases.push((dir, false));
        }
        if let Some(home_dir) = non_empty_absolute_dir(home) {
            bases.push((home_dir.join("tmp"), true));
        }
        bases.push((fallback_temp.clone(), false));

        for (base, reject_base_symlink) in bases {
            let dir = base.join(&user_dir_name);
            let socket = dir.join(&file_name);
            if socket.as_os_str().as_encoded_bytes().len() >= MAX_WAYLAND_PROBE_SOCKET_BYTES {
                continue;
            }
            if reject_base_symlink
                && let Ok(meta) = std::fs::symlink_metadata(&base)
                && (meta.file_type().is_symlink() || !meta.is_dir())
            {
                continue;
            }
            if ensure_private_unix_dir(&dir, euid) {
                return socket;
            }
        }

        let pid_dir = fallback_temp.join(format!("vibex-wl-{euid}-{pid}"));
        let pid_socket = pid_dir.join(&file_name);
        if pid_socket.as_os_str().as_encoded_bytes().len() < MAX_WAYLAND_PROBE_SOCKET_BYTES
            && ensure_private_unix_dir(&pid_dir, euid)
        {
            return pid_socket;
        }
        fallback_temp.join(&file_name)
    }

    #[cfg(not(unix))]
    {
        let _ = (xdg_runtime_dir, tmpdir, home);
        let dir = fallback_temp.join("vibex-wl");
        let _ = std::fs::create_dir_all(&dir);
        dir.join(file_name)
    }
}

/// How many observations' element handles are kept.
const COMPUTER_TOKEN_SNAPSHOTS: usize = 8;

/// What a Wayland session shows with and without the driver's experimental
/// backend.
///
/// The opt-in is not something a reader can guess: on Wayland the driver sees
/// X11 windows without it and native Wayland windows only with it, and a
/// compositor that does not advertise the wlroots manager globals cannot offer
/// native windows at all. This is the measurement the settings page and the
/// runtime act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WaylandWindowDetection {
    /// Top-level windows the driver sees with its current configuration.
    pub configured_windows: usize,
    /// Top-level windows it sees with the Wayland backend enabled.
    pub wayland_windows: usize,
    /// Whether the compositor advertises the globals the backend needs.
    pub backend_available: bool,
}

impl WaylandWindowDetection {
    /// Whether enabling the backend reveals windows this session cannot
    /// otherwise address.
    pub fn wants_opt_in(&self) -> bool {
        self.backend_available && self.wayland_windows > self.configured_windows
    }

    /// Whether anything was measured at all.
    pub fn is_measured(&self) -> bool {
        self.backend_available || self.configured_windows > 0 || self.wayland_windows > 0
    }
}

/// Whether one directory entry is the application a caller named.
fn directory_app_matches(app: &DirectoryApp, selector: &str) -> bool {
    app.id == selector || app.name.eq_ignore_ascii_case(selector)
}

/// Picks the instance of an application a caller meant.
///
/// One application can be reported more than once — two kitty processes are
/// two entries with the same id — so the choice is made here, once, and always
/// in this order:
///
/// 1. the entry that owns the window the caller named, whatever its position;
/// 2. the entry with a window that is on screen;
/// 3. any entry with a window;
/// 4. any entry with a live process (an application with no window is still a
///    target for a launch or a kill).
fn select_directory_app(
    candidates: &[&DirectoryApp],
    requested_window: Option<i64>,
) -> Option<DirectoryApp> {
    requested_window
        .and_then(|id| {
            candidates
                .iter()
                .find(|app| app.windows.iter().any(|window| window.id == id))
                .map(|app| (*app).clone())
        })
        .or_else(|| {
            candidates
                .iter()
                .find(|app| app.windows.iter().any(|window| window.on_screen))
                .map(|app| (*app).clone())
        })
        .or_else(|| {
            candidates
                .iter()
                .find(|app| !app.windows.is_empty())
                .map(|app| (*app).clone())
        })
        .or_else(|| {
            candidates
                .iter()
                .find(|app| app.pid.filter(|pid| *pid > 0).is_some())
                .map(|app| (*app).clone())
        })
        .or_else(|| candidates.first().map(|app| (*app).clone()))
}

/// Reads the driver's application directory.
/// Returns `Some(true)` when `/proc/<pid>/environ` shows the process runs on
/// `expected_display` without a host `WAYLAND_DISPLAY`, `Some(false)` when it
/// clearly belongs to another display (e.g. host Wayland or `:0`), and `None`
/// if `/proc/<pid>/environ` cannot be read or carries no display variables.
#[cfg(target_os = "linux")]
fn process_belongs_to_x11_display(pid: i64, expected_display: &str) -> Option<bool> {
    if pid <= 0 {
        return None;
    }
    let raw = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    let mut found_display = None;
    let mut has_wayland = false;
    for entry in raw.split(|&byte| byte == 0) {
        if let Some(value) = entry.strip_prefix(b"DISPLAY=") {
            found_display = Some(String::from_utf8_lossy(value).into_owned());
        } else if entry.starts_with(b"WAYLAND_DISPLAY=") {
            has_wayland = true;
        }
    }
    match found_display.as_deref() {
        Some(actual) => Some(actual == expected_display && !has_wayland),
        None if has_wayland => Some(false),
        None => None,
    }
}

/// Drops or resets host-desktop processes that have no window on the isolated
/// virtual X11 display so `computer_list_apps` does not trick agents into
/// targeting host Wayland apps instead of launching inside the virtual desktop.
#[cfg(target_os = "linux")]
fn filter_virtual_desktop_apps(
    apps: &mut Vec<ComputerApplication>,
    directory: &mut Vec<DirectoryApp>,
    expected_display: &str,
) {
    use std::collections::HashSet;

    let mut foreign_pids: HashSet<i64> = HashSet::new();
    for entry in directory.iter() {
        if entry.windows.is_empty()
            && let Some(pid) = entry.pid
            && process_belongs_to_x11_display(pid, expected_display) == Some(false)
        {
            foreign_pids.insert(pid);
        }
    }
    for app in apps.iter() {
        if app.windows.is_empty()
            && let Some(pid) = app.pid
            && process_belongs_to_x11_display(i64::from(pid), expected_display) == Some(false)
        {
            foreign_pids.insert(i64::from(pid));
        }
    }
    if foreign_pids.is_empty() {
        return;
    }

    let mut launcher_ids: HashSet<String> = HashSet::new();
    directory.retain_mut(|entry| {
        if entry.windows.is_empty() && entry.pid.is_some_and(|pid| foreign_pids.contains(&pid)) {
            if entry
                .launch_path
                .as_deref()
                .is_some_and(|path| !path.trim().is_empty())
            {
                entry.pid = None;
                launcher_ids.insert(entry.id.clone());
                return true;
            }
            return false;
        }
        true
    });

    apps.retain_mut(|app| {
        if app.windows.is_empty()
            && app
                .pid
                .is_some_and(|pid| foreign_pids.contains(&i64::from(pid)))
        {
            if launcher_ids.contains(&app.app_id) {
                app.running = false;
                app.pid = None;
                return true;
            }
            return false;
        }
        true
    });
}

#[cfg(any(target_os = "linux", windows))]
fn virtual_desktop_browser_launch_args(
    app_id: &str,
    name: &str,
    launch_path: Option<&str>,
    profile_root: Option<&std::path::Path>,
    desktop_width: u32,
    desktop_height: u32,
) -> Vec<String> {
    let command_token = launch_path
        .and_then(|raw| {
            raw.split_whitespace()
                .find(|token| *token != "env" && !token.contains('='))
        })
        .and_then(|cmd| std::path::Path::new(cmd).file_name())
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .trim_end_matches(".exe")
        .to_ascii_lowercase();
    let id_lower = app_id.trim().to_ascii_lowercase();
    let name_lower = name.trim().to_ascii_lowercase();

    let is_chromium = matches!(
        command_token.as_str(),
        "chrome"
            | "google-chrome"
            | "google-chrome-stable"
            | "google-chrome-beta"
            | "google-chrome-unstable"
            | "chromium"
            | "chromium-browser"
            | "brave"
            | "brave-browser"
            | "brave-browser-stable"
            | "msedge"
            | "microsoft-edge"
            | "microsoft-edge-stable"
            | "vivaldi"
            | "vivaldi-stable"
            | "opera"
    ) || matches!(
        id_lower.as_str(),
        "chrome"
            | "google-chrome"
            | "google-chrome-stable"
            | "chromium"
            | "chromium-browser"
            | "brave-browser"
            | "msedge"
            | "microsoft-edge"
            | "vivaldi-stable"
    ) || name_lower == "google chrome"
        || name_lower == "chromium"
        || name_lower == "microsoft edge";

    if is_chromium {
        #[cfg(target_os = "linux")]
        let mut args = vec![
            "--ozone-platform=x11".to_string(),
            "--window-position=0,0".to_string(),
            format!("--window-size={desktop_width},{desktop_height}"),
            "--no-first-run".to_string(),
            "--no-default-browser-check".to_string(),
        ];
        #[cfg(windows)]
        let mut args = vec![
            // On cua-driver 0.84.0+, occluded Chromium windows refuse background
            // `set_value` unless native occlusion tracking is disabled.
            "--disable-features=CalculateNativeWinOcclusion".to_string(),
            "--window-position=0,0".to_string(),
            format!("--window-size={desktop_width},{desktop_height}"),
            "--no-first-run".to_string(),
            "--no-default-browser-check".to_string(),
        ];
        if let Some(root) = profile_root {
            let dir = root.join("chromium");
            let _ = std::fs::create_dir_all(&dir);
            args.push(format!("--user-data-dir={}", dir.display()));
        }
        return args;
    }

    let is_firefox = matches!(
        command_token.as_str(),
        "firefox" | "firefox-esr" | "firefox-developer-edition" | "librewolf" | "zen-browser"
    ) || matches!(
        id_lower.as_str(),
        "firefox" | "firefox-esr" | "librewolf" | "zen-browser"
    ) || name_lower == "firefox";

    if is_firefox {
        let mut args = vec![
            "--new-instance".to_string(),
            "--width".to_string(),
            desktop_width.to_string(),
            "--height".to_string(),
            desktop_height.to_string(),
        ];
        if let Some(root) = profile_root {
            let dir = root.join("firefox");
            let _ = std::fs::create_dir_all(&dir);
            args.push("--profile".to_string());
            args.push(dir.display().to_string());
        }
        return args;
    }

    Vec::new()
}

fn parse_directory(reply: &Value) -> Vec<DirectoryApp> {
    let items: Vec<&Value> = match reply.get("apps").and_then(Value::as_array) {
        Some(items) => items.iter().collect(),
        // `list_apps` answers with a list; a single-application reply is
        // accepted too so the same reader serves a launch result.
        None if reply.get("name").is_some() || reply.get("pid").is_some() => vec![reply],
        None => Vec::new(),
    };
    items
        .into_iter()
        .filter_map(|item| {
            let id = string_at(
                item,
                &["app_id", "id", "bundle_id", "aumid", "desktop_file"],
            )
            .or_else(|| string_at(item, &["name", "display_name"]))?;
            let windows =
                item.get("windows")
                    .and_then(Value::as_array)
                    .map(|windows| {
                        windows
                            .iter()
                            .filter_map(|window| {
                                // The driver's window ids are integers and its
                                // schema says so; a decimal string is accepted too
                                // so a platform that spells one differently does
                                // not silently lose every window.
                                let id = integer_at(window, &["window_id", "id", "handle"])
                                    .or_else(|| {
                                        string_at(window, &["window_id", "id", "handle"])?
                                            .trim()
                                            .parse::<i64>()
                                            .ok()
                                    })?;
                                Some(DirectoryWindow {
                                    id,
                                    on_screen: bool_at(
                                        window,
                                        &["is_on_screen", "on_screen", "onScreen"],
                                    )
                                    .unwrap_or(false),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
            Some(DirectoryApp {
                name: string_at(item, &["display_name", "name", "title", "label"])
                    .unwrap_or_else(|| id.clone()),
                pid: integer_at(item, &["pid", "process_id"]),
                launch_path: string_at(item, &["launch_path", "exec", "launch_command"]),
                windows,
                id,
            })
        })
        .collect()
}

/// True when `list_apps` reported running processes but left every
/// application's `windows` array empty (the shape `cua-driver 0.31.0` returns
/// on Windows, where top-level windows are only populated by `list_windows`).
fn needs_window_enrichment(directory: &[DirectoryApp]) -> bool {
    directory
        .iter()
        .any(|app| app.pid.is_some_and(|pid| pid > 0))
        && directory.iter().all(|app| app.windows.is_empty())
}

/// Merges top-level windows returned by `list_windows` into the parsed
/// applications and internal directory by matching `pid`.
fn merge_windows_by_pid(
    apps: &mut [ComputerApplication],
    directory: &mut [DirectoryApp],
    windows_reply: &Value,
) {
    let Some(items) = array_at(windows_reply, &["windows"]) else {
        return;
    };
    let mut by_pid: std::collections::HashMap<i64, Vec<(ComputerWindow, DirectoryWindow)>> =
        std::collections::HashMap::new();
    for item in items {
        let Some(pid) = integer_at(item, &["pid", "process_id"]).filter(|pid| *pid > 0) else {
            continue;
        };
        let Some(id) = integer_at(item, &["window_id", "id", "handle"]).or_else(|| {
            string_at(item, &["window_id", "id", "handle"])?
                .trim()
                .parse::<i64>()
                .ok()
        }) else {
            continue;
        };
        let Some(window) = parse_window(item) else {
            continue;
        };
        let minimized = bool_at(item, &["minimized", "is_minimized"]).unwrap_or(false);
        let on_screen = bool_at(item, &["is_on_screen", "on_screen", "onScreen"])
            .unwrap_or(!minimized)
            && !minimized;
        let entry = by_pid.entry(pid).or_default();
        if !entry.iter().any(|(_, existing)| existing.id == id) {
            entry.push((window, DirectoryWindow { id, on_screen }));
        }
    }
    if by_pid.is_empty() {
        return;
    }
    for app in directory.iter_mut() {
        if app.windows.is_empty()
            && let Some(pid) = app.pid.filter(|pid| *pid > 0)
            && let Some(windows) = by_pid.get(&pid)
        {
            app.windows = windows.iter().map(|(_, dir)| dir.clone()).collect();
        }
    }
    for app in apps.iter_mut() {
        if app.windows.is_empty()
            && let Some(pid) = app.pid.filter(|pid| *pid > 0).map(i64::from)
            && let Some(windows) = by_pid.get(&pid)
        {
            app.windows = windows.iter().map(|(win, _)| win.clone()).collect();
            if !app.windows.is_empty() {
                app.running = true;
            }
        }
    }
}

/// Reads the element handles out of one observation.
fn element_tokens(reply: &Value) -> std::collections::HashMap<usize, String> {
    let mut tokens = std::collections::HashMap::new();
    let Some(items) = reply.get("elements").and_then(Value::as_array) else {
        return tokens;
    };
    for (position, item) in items.iter().enumerate() {
        let index = integer_at(
            item,
            &["index", "node_idx", "element_index", "elementIndex"],
        )
        .map(|index| index.max(0) as usize)
        .unwrap_or(position);
        if let Some(token) = string_at(item, &["element_token", "elementToken"]) {
            tokens.insert(index, token);
        }
    }
    tokens
}

#[async_trait]
impl ComputerEngine for CuaDriverCli {
    async fn probe(&self) -> ComputerResult<EngineProbe> {
        // `doctor` answers without a daemon and reports the whole readiness
        // picture: the binary, the display server, the X connection and the
        // accessibility bus. That is the same question this probe exists to
        // answer, so it is asked once, in the driver's own vocabulary.
        let doctor = self.run_doctor().await.ok();
        let daemon_running = self.daemon_is_running().await;
        let platform = detect_platform();
        // macOS gates screen capture and accessibility through TCC, and the
        // driver is the only process whose answer carries the granted identity.
        // Elsewhere the three are not gated per application, and the readiness
        // that matters is in the doctor probes above.
        let permissions = if platform == ComputerPlatform::Macos {
            match self.run_permissions_status().await {
                Some(reply) => parse_permissions(&reply, platform),
                None => ComputerPermissionReport::unsupported(),
            }
        } else {
            ComputerPermissionReport::unsupported()
        };
        let mut degraded = Vec::new();
        let mut unavailable_reason = None;
        if let Some(doctor) = &doctor {
            degraded.extend(doctor.degraded.iter().cloned());
            if let Some(reason) = doctor.unavailable_reason {
                unavailable_reason = Some(reason);
            }
        }
        if !daemon_running {
            // A driver whose daemon is not up is still a working installation:
            // the first tool call starts it. Saying so beats leaving the reader
            // to guess why nothing has happened yet.
            degraded.push(
                "the driver daemon is not running yet; it starts with the first action".to_string(),
            );
        }
        if platform == ComputerPlatform::LinuxWayland
            && std::env::var_os(ComputerPlatform::wayland_opt_in_variable()).is_none()
        {
            degraded.push(format!(
                "Wayland: the driver was not started with {}=1, so it sees only X11 windows \
                 and refuses background input",
                ComputerPlatform::wayland_opt_in_variable()
            ));
        }
        if unavailable_reason.is_none() && !permissions.structured_usable() {
            unavailable_reason = permissions.blocking_reason();
        }
        let tool_surface = self.tool_surface().await.ok();
        let engine = doctor
            .as_ref()
            .and_then(|doctor| doctor.version.clone())
            .or_else(|| Some(DRIVER_COMMAND.to_string()));
        Ok(EngineProbe {
            engine,
            platform,
            permissions,
            tool_surface,
            degraded,
            unavailable_reason,
            detail: None,
        })
    }

    async fn list_apps(&self) -> ComputerResult<Vec<ComputerApplication>> {
        let (apps, _) = self.fetch_apps_and_directory().await?;
        Ok(apps)
    }

    async fn get_app_state(&self, request: EngineStateRequest) -> ComputerResult<EngineAppState> {
        let target = self
            .resolve_target(&request.app_id, request.window_id.as_deref())
            .await?;
        let mut params = json!({
            "pid": target.pid,
            "include_screenshot": request.screenshot,
            "max_elements": request.max_elements,
        });
        if let Some(window) = target.window_id {
            params["window_id"] = json!(window);
        }
        let reply = self.invoke_window_state_elements(params).await?;
        // Remember the handles this snapshot issued before anything can be
        // asked to act on them.
        self.remember_tokens(&request.app_id, target.window_key.as_deref(), &reply)
            .await;
        parse_app_state(&reply, &request)
    }

    async fn click(&self, request: EngineClick) -> ComputerResult<EngineActionResult> {
        if request.app_id.trim().is_empty() {
            let Some((x, y)) = request.point else {
                return Err(ComputerError::validation(
                    codes::DRIVER_REFUSED,
                    "a desktop click requires desktop coordinates",
                ));
            };
            let button = match request.button.as_str() {
                "right" => "right",
                "middle" => "middle",
                _ => "left",
            };
            let mut params = json!({
                "scope": "desktop",
                "target": {
                    "kind": "desktop",
                    "display_id": "primary",
                },
                "x": x,
                "y": y,
                "button": button,
            });
            if request.click_count > 1 {
                params["count"] = json!(request.click_count.min(3));
            }
            let reply = self.invoke("click", &params).await?;
            return Ok(parse_action_result(&reply));
        }
        let target = self
            .resolve_target(&request.app_id, request.window_id.as_deref())
            .await?;
        let mut params = json!({
            "pid": target.pid,
            "delivery_mode": request.delivery.as_str(),
        });
        if let Some(index) = request.element_index {
            // An element is addressed by the driver's own snapshot handle; the
            // `element_index` this crate uses is not an argument it accepts.
            params["element_token"] = json!(
                self.required_token(&request.app_id, target.window_key.as_deref(), index)
                    .await?
            );
        } else if let Some((x, y)) = request.point {
            // Vibex's coordinates are desktop coordinates, and the driver needs
            // to be told so: its default frame is window-local pixels.
            params["coordinate_frame"] = json!("desktop");
            params["x"] = json!(x);
            params["y"] = json!(y);
            if let Some(window) = target.window_id {
                params["window_id"] = json!(window);
            }
        }
        let tool = if request.button == "right" {
            "right_click"
        } else if request.click_count == 2 {
            "double_click"
        } else {
            "click"
        };
        if tool == "click" && request.click_count > 1 {
            params["count"] = json!(request.click_count.min(3));
        }
        let reply = self.invoke(tool, &params).await?;
        Ok(parse_action_result(&reply))
    }

    async fn type_text(&self, request: EngineTypeText) -> ComputerResult<EngineActionResult> {
        if request.app_id.trim().is_empty() {
            let reply = self
                .invoke(
                    "type_text",
                    &json!({
                        "scope": "desktop",
                        "target": {
                            "kind": "desktop",
                            "display_id": "primary",
                        },
                        "text": request.text,
                    }),
                )
                .await?;
            return Ok(parse_action_result(&reply));
        }
        let target = self
            .resolve_target(&request.app_id, request.window_id.as_deref())
            .await?;
        let mut params = json!({
            "pid": target.pid,
            "text": request.text,
            "delivery_mode": request.delivery.as_str(),
        });
        if let Some(window) = target.window_id {
            params["window_id"] = json!(window);
        }
        let reply = self.invoke("type_text", &params).await?;
        Ok(parse_action_result(&reply))
    }

    async fn set_value(&self, request: EngineSetValue) -> ComputerResult<EngineActionResult> {
        let target = self
            .resolve_target(&request.app_id, request.window_id.as_deref())
            .await?;
        let token = self
            .required_token(
                &request.app_id,
                target.window_key.as_deref(),
                request.element_index,
            )
            .await?;
        // The token carries its own window, so the driver asks for no
        // `window_id` beside it.
        let reply = self
            .invoke(
                "set_value",
                &json!({
                    "pid": target.pid,
                    "element_token": token,
                    "value": request.value,
                    "delivery_mode": request.delivery.as_str(),
                }),
            )
            .await?;
        Ok(parse_action_result(&reply))
    }

    async fn press_key(&self, request: EnginePressKey) -> ComputerResult<EngineActionResult> {
        if request.app_id.trim().is_empty() {
            let (tool, params) = if request.modifiers.is_empty() {
                (
                    "press_key",
                    json!({
                        "scope": "desktop",
                        "target": {
                            "kind": "desktop",
                            "display_id": "primary",
                        },
                        "key": request.key,
                    }),
                )
            } else {
                let mut keys = request.modifiers.clone();
                keys.push(request.key.clone());
                (
                    "hotkey",
                    json!({
                        "scope": "desktop",
                        "target": {
                            "kind": "desktop",
                            "display_id": "primary",
                        },
                        "keys": keys,
                    }),
                )
            };
            let reply = self.invoke(tool, &params).await?;
            return Ok(parse_action_result(&reply));
        }
        let target = self
            .resolve_target(&request.app_id, request.window_id.as_deref())
            .await?;
        // A chord is its own tool in this engine, and it takes one `keys` array
        // rather than a key plus a modifier list.
        let (tool, mut params) = if request.modifiers.is_empty() {
            (
                "press_key",
                json!({ "pid": target.pid, "key": request.key }),
            )
        } else {
            let mut keys = request.modifiers.clone();
            keys.push(request.key.clone());
            ("hotkey", json!({ "pid": target.pid, "keys": keys }))
        };
        params["delivery_mode"] = json!(request.delivery.as_str());
        if let Some(window) = target.window_id {
            params["window_id"] = json!(window);
        }
        let reply = self.invoke(tool, &params).await?;
        Ok(parse_action_result(&reply))
    }

    async fn scroll(&self, request: EngineScroll) -> ComputerResult<EngineActionResult> {
        // This engine scrolls a direction by a number of steps, not by a delta
        // pair. The larger axis is the gesture; the sign picks the direction.
        let (direction, amount) = scroll_direction(request.delta_x, request.delta_y);
        if request.app_id.trim().is_empty() {
            let mut params = json!({
                "scope": "desktop",
                "target": {
                    "kind": "desktop",
                    "display_id": "primary",
                },
                "direction": direction,
                "amount": amount,
            });
            if let Some((x, y)) = request.point {
                params["x"] = json!(x);
                params["y"] = json!(y);
            }
            let reply = self.invoke("scroll", &params).await?;
            return Ok(parse_action_result(&reply));
        }
        let target = self
            .resolve_target(&request.app_id, request.window_id.as_deref())
            .await?;
        let mut params = json!({
            "pid": target.pid,
            "direction": direction,
            "amount": amount,
            "delivery_mode": request.delivery.as_str(),
        });
        if let Some(index) = request.element_index {
            params["element_token"] = json!(
                self.required_token(&request.app_id, target.window_key.as_deref(), index)
                    .await?
            );
        } else if let Some((x, y)) = request.point {
            params["coordinate_frame"] = json!("desktop");
            params["x"] = json!(x);
            params["y"] = json!(y);
            if let Some(window) = target.window_id {
                params["window_id"] = json!(window);
            }
        } else if let Some(window) = target.window_id {
            params["window_id"] = json!(window);
        }
        let reply = self.invoke("scroll", &params).await?;
        Ok(parse_action_result(&reply))
    }

    async fn screenshot(
        &self,
        app_id: Option<&str>,
        window_id: Option<&str>,
    ) -> ComputerResult<Option<ComputerScreenshot>> {
        let reply = match app_id {
            Some(app_id) => {
                let target = self.resolve_target(app_id, window_id).await?;
                let mut params = json!({
                    "pid": target.pid,
                    "include_screenshot": true,
                    // The capture-only path: no accessibility walk, just the
                    // pixels and the window metadata.
                    "include_accessibility_tree": false,
                });
                if let Some(window) = target.window_id {
                    params["window_id"] = json!(window);
                }
                // A capture the compositor cannot attribute comes back with
                // `screenshot_error` and a non-zero exit; it is an answer, and
                // the caller reads the reason rather than a pipe failure.
                self.invoke_partial("get_window_state", &params, DRIVER_TIMEOUT_MS)
                    .await?
            }
            None => {
                // No application named: the whole display. The engine's own
                // configured long-edge cap applies, so the bytes stay bounded.
                self.invoke_partial("get_desktop_state", &json!({}), DRIVER_TIMEOUT_MS)
                    .await?
            }
        };
        Ok(parse_screenshot(&reply))
    }

    async fn release_all_keys(&self) -> ComputerResult<()> {
        // Every input tool exposed to agents is atomic (press-and-release);
        // emergency stop drops queued work and releases held state on shutdown.
        Ok(())
    }

    async fn user_activity_age_ms(&self) -> ComputerResult<Option<i64>> {
        // The pinned engine answers with the pointer position only; there is no
        // idle clock on this transport. The read is kept tolerant rather than
        // removed, so a driver that grows one starts answering here.
        let reply = self
            .invoke_routed(
                "get_cursor_position",
                &json!({}),
                DRIVER_PROBE_TIMEOUT_MS,
                false,
            )
            .await?;
        Ok(integer_at(
            &reply,
            &["idle_ms", "user_idle_ms", "activity_age_ms"],
        ))
    }

    async fn launch_app(&self, app_id: &str) -> ComputerResult<ComputerApplication> {
        let apps = self.directory().await?;
        let entry = apps
            .iter()
            .find(|app| directory_app_matches(app, app_id))
            .cloned()
            .ok_or_else(|| {
                ComputerError::validation(
                    codes::UNKNOWN_APP,
                    format!("`{app_id}` is not an application the desktop driver reports"),
                )
                .with_recovery_hint("Call computer_list_apps and use the app id it reports.")
            })?;
        self.launch_directory_entry(&entry, &[]).await
    }

    async fn kill_app(&self, app_id: &str) -> ComputerResult<()> {
        // This engine terminates a pid, not an application id — and an
        // application worth killing may well have no window left.
        let pid = self.resolve_pid(app_id).await?;
        self.invoke("kill_app", &json!({ "pid": pid }))
            .await
            .map(|_| ())
    }

    async fn release_idle_resources(&self) -> ComputerResult<bool> {
        Ok(self.release_idle_daemon().await)
    }

    async fn capabilities(&self) -> EngineCapabilities {
        if let Some(cached) = self.capabilities.lock().await.clone() {
            return cached;
        }
        let manifest = self.probe_manifest().await;
        let tool_names = self
            .tool_surface()
            .await
            .map(|surface| {
                surface
                    .split(',')
                    .filter(|name| !name.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let caps = capabilities_from_tool_names(&tool_names, manifest.as_ref(), None);
        *self.capabilities.lock().await = Some(caps.clone());
        caps
    }

    async fn drag(&self, request: EngineDrag) -> ComputerResult<EngineActionResult> {
        let button = match request.button.as_str() {
            "right" => "right",
            "middle" => "middle",
            _ => "left",
        };
        let mut params = if request.app_id.trim().is_empty() {
            json!({
                "scope": "desktop",
                "target": {
                    "kind": "desktop",
                    "display_id": "primary",
                },
                "from_x": request.from.0,
                "from_y": request.from.1,
                "to_x": request.to.0,
                "to_y": request.to.1,
                "button": button,
            })
        } else {
            let target = self
                .resolve_target(&request.app_id, request.window_id.as_deref())
                .await?;
            let mut obj = json!({
                "pid": target.pid,
                "coordinate_frame": "desktop",
                "from_x": request.from.0,
                "from_y": request.from.1,
                "to_x": request.to.0,
                "to_y": request.to.1,
                "button": button,
                "delivery_mode": request.delivery.as_str(),
            });
            if let Some(window) = target.window_id {
                obj["window_id"] = json!(window);
            }
            obj
        };
        if let Some(duration_ms) = request.duration_ms {
            params["duration_ms"] = json!(duration_ms.min(10_000));
        }
        if let Some(steps) = request.steps {
            params["steps"] = json!(steps.clamp(1, 200));
        }
        if !request.modifiers.is_empty() {
            params["modifier"] = json!(request.modifiers);
        }
        let reply = self.invoke("drag", &params).await?;
        Ok(parse_action_result(&reply))
    }

    async fn zoom_region(
        &self,
        request: EngineZoomRequest,
    ) -> ComputerResult<Option<ComputerScreenshot>> {
        let target = self
            .resolve_target(&request.app_id, request.window_id.as_deref())
            .await?;
        let Some(window_id) = target.window_id else {
            return Err(ComputerError::conflict(
                codes::UNKNOWN_APP,
                "zoom requires a resolved top-level window",
            ));
        };
        let params = json!({
            "pid": target.pid,
            "window_id": window_id,
            "x1": request.region.x,
            "y1": request.region.y,
            "x2": request.region.x + request.region.width,
            "y2": request.region.y + request.region.height,
            "session": self.session_label,
        });
        let reply = self
            .invoke_partial("zoom", &params, DRIVER_TIMEOUT_MS)
            .await?;
        Ok(parse_screenshot(&reply))
    }

    async fn observe_diff(
        &self,
        request: EngineDiffRequest,
    ) -> ComputerResult<EngineDiffObservation> {
        let target = self
            .resolve_target(&request.app_id, request.window_id.as_deref())
            .await?;
        let mut params = json!({
            "pid": target.pid,
            "include_screenshot": request.screenshot,
            "max_elements": request.max_elements,
        });
        if self.supports_session_param().await {
            params["session"] = json!(self.session_label);
        }
        if let Some(window) = target.window_id {
            params["window_id"] = json!(window);
        }
        if let Some(query) = request
            .query
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
        {
            params["query"] = json!(query);
        }
        let has_since = request
            .since
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(since) = has_since {
            params["since"] = json!(since);
        }

        let reply = match self.invoke_window_state_elements(params.clone()).await {
            Ok(reply) => reply,
            Err(error)
                if error
                    .message
                    .to_ascii_lowercase()
                    .contains("unknown argument")
                    && (error.message.to_ascii_lowercase().contains("since")
                        || error.message.to_ascii_lowercase().contains("session")) =>
            {
                // Older driver without `since` / `session` support: fall back cleanly to a full read.
                if let Some(obj) = params.as_object_mut() {
                    obj.remove("since");
                    obj.remove("session");
                }
                self.invoke_window_state_elements(params).await?
            }
            Err(error) => return Err(error),
        };

        let snapshot_id = string_at(&reply, &["snapshot_id"]);
        let ui_tree_revision = integer_at(&reply, &["ui_tree_revision"]).map(|v| v.max(0) as u64);
        let since_status = string_at(&reply, &["since_status"]);
        let diff_markdown = string_at(&reply, &["diff_markdown", "tree_markdown"]);
        let no_change = bool_at(&reply, &["no_change", "unchanged"]).unwrap_or_else(|| {
            diff_markdown
                .as_deref()
                .is_some_and(|md| md.to_ascii_lowercase().contains("no change"))
        });

        // Keep previously cached element handles when an incremental `since`
        // poll reports no change and intentionally omits elements.
        if !no_change || !element_tokens(&reply).is_empty() {
            self.remember_tokens(&request.app_id, target.window_key.as_deref(), &reply)
                .await;
        }

        let state_req = EngineStateRequest {
            app_id: request.app_id,
            window_id: request.window_id,
            max_elements: request.max_elements,
            extended: false,
            screenshot: request.screenshot,
        };
        let state = match parse_app_state(&reply, &state_req) {
            Ok(state) => state,
            // An incremental `since` read reporting "no change" legitimately
            // omits unchanged elements; represent it cleanly instead of failing.
            Err(_) if no_change => EngineAppState {
                app: ComputerApplication {
                    app_id: state_req.app_id.clone(),
                    display_name: state_req.app_id,
                    executable_path: None,
                    bundle_id: None,
                    running: true,
                    pid: Some(target.pid as i32),
                    windows: Vec::new(),
                },
                window_id: target.window_key,
                window_title: string_at(&reply, &["window_title", "title"]),
                tree_digest: string_at(&reply, &["tree_digest", "digest"])
                    .or_else(|| snapshot_id.clone())
                    .unwrap_or_else(|| "unchanged".to_string()),
                elements: Vec::new(),
                truncated: false,
                degraded: false,
                degraded_reason: None,
                screenshot: parse_screenshot(&reply),
                window_bounds: rect_at(&reply, &["window_bounds", "bounds", "frame"]),
            },
            Err(error) => return Err(error),
        };

        Ok(EngineDiffObservation {
            state,
            snapshot_id,
            ui_tree_revision,
            since_status,
            changed: !no_change,
            diff_markdown,
        })
    }

    async fn cursor_position(&self) -> ComputerResult<Option<(f64, f64)>> {
        let mut params = json!({});
        if self.supports_session_param().await {
            params["session"] = json!(self.session_label);
        }
        let reply = self
            .invoke_routed(
                "get_cursor_position",
                &params,
                DRIVER_PROBE_TIMEOUT_MS,
                false,
            )
            .await?;
        Ok(parse_cursor_point(&reply))
    }

    async fn ax_hit_test(&self, point: (f64, f64)) -> ComputerResult<EngineCursorHit> {
        let apps = self.list_apps().await?;
        let mut list_params = json!({ "on_screen_only": true });
        if self.supports_session_param().await {
            list_params["session"] = json!(self.session_label);
        }
        let windows_reply = self
            .invoke_routed("list_windows", &list_params, DRIVER_PROBE_TIMEOUT_MS, false)
            .await
            .ok();

        let Some(hit_window) = select_window_at_point(&apps, windows_reply.as_ref(), point) else {
            return Ok(EngineCursorHit {
                point,
                app: None,
                window_id: None,
                window_title: None,
                element: None,
                redacted: false,
            });
        };

        let app = apps
            .iter()
            .find(|app| {
                hit_window
                    .pid
                    .is_some_and(|pid| app.pid.map(i64::from) == Some(pid))
                    || app.app_id == hit_window.app_id
            })
            .cloned();

        // Credential apps are strictly redacted before any accessibility tree
        // walk is attempted.
        if let Some(ref resolved_app) = app
            && vibex_core::is_credential_application(&resolved_app.canonical_identity())
        {
            return Ok(EngineCursorHit {
                point,
                app: Some(resolved_app.clone()),
                window_id: Some(hit_window.window_id),
                window_title: None,
                element: None,
                redacted: true,
            });
        }

        let Some(resolved_app) = app else {
            return Ok(EngineCursorHit {
                point,
                app: None,
                window_id: Some(hit_window.window_id),
                window_title: hit_window.title,
                element: None,
                redacted: false,
            });
        };

        let state = match self
            .get_app_state(EngineStateRequest {
                app_id: resolved_app.app_id.clone(),
                window_id: Some(hit_window.window_id.clone()),
                max_elements: vibex_core::COMPUTER_OBSERVE_DEFAULT_MAX_ELEMENTS,
                extended: false,
                screenshot: false,
            })
            .await
        {
            Ok(state) => state,
            Err(_) => {
                return Ok(EngineCursorHit {
                    point,
                    app: Some(resolved_app),
                    window_id: Some(hit_window.window_id),
                    window_title: hit_window.title,
                    element: None,
                    redacted: false,
                });
            }
        };

        let window_bounds = state.window_bounds.or(hit_window.bounds);
        let mut matched = hit_test_element(&state.elements, window_bounds, point);
        let mut redacted = false;
        if let Some(ref mut element) = matched
            && (element.secure || vibex_core::is_secure_field_role(&element.role))
        {
            element.name.clear();
            element.value = None;
            element.secure = true;
            redacted = true;
        }

        Ok(EngineCursorHit {
            point,
            app: Some(resolved_app),
            window_id: state.window_id.or(Some(hit_window.window_id)),
            window_title: state.window_title.or(hit_window.title),
            element: matched,
            redacted,
        })
    }

    async fn set_agent_cursor(&self, command: EngineAgentCursorCommand) -> ComputerResult<()> {
        match command {
            EngineAgentCursorCommand::SetEnabled { enabled } => self
                .invoke(
                    "set_agent_cursor_enabled",
                    &json!({
                        "session": self.session_label,
                        "enabled": enabled,
                    }),
                )
                .await
                .map(|_| ()),
            EngineAgentCursorCommand::SetBadge { show_label } => self
                .invoke(
                    "set_agent_cursor_badge",
                    &json!({
                        "session": self.session_label,
                        "show_session_label": show_label,
                    }),
                )
                .await
                .map(|_| ()),
            EngineAgentCursorCommand::Move {
                app_id,
                window_id,
                point,
            } => {
                let mut params = json!({
                    "session": self.session_label,
                    "x": point.0,
                    "y": point.1,
                });
                if let Some(app_id) = app_id.as_deref().filter(|id| !id.trim().is_empty()) {
                    let target = self.resolve_target(app_id, window_id.as_deref()).await?;
                    if let Some(win_id) = target.window_id {
                        params["target"] = json!({
                            "kind": "window",
                            "pid": target.pid,
                            "window_id": win_id,
                        });
                    }
                    params["scope"] = json!("window");
                } else {
                    params["scope"] = json!("desktop");
                    params["target"] = json!({
                        "kind": "desktop",
                        "display_id": "primary",
                    });
                }
                self.invoke("move_cursor", &params).await.map(|_| ())
            }
            EngineAgentCursorCommand::SetMotion { style, timing } => {
                let mut params = json!({ "session": self.session_label });
                if let Some(style) = style {
                    params["style"] = json!(style);
                }
                if let Some(timing) = timing {
                    params["timing"] = json!(timing);
                }
                self.invoke("set_agent_cursor_motion", &params)
                    .await
                    .map(|_| ())
            }
        }
    }

    async fn verify_state(
        &self,
        request: EngineVerifyRequest,
    ) -> ComputerResult<EngineVerifyResult> {
        let target = self
            .resolve_target(&request.app_id, request.window_id.as_deref())
            .await?;
        let Some(window_id) = target.window_id else {
            return Err(ComputerError::conflict(
                codes::UNKNOWN_APP,
                "verify_state requires a resolved top-level window",
            ));
        };
        let expect: Vec<Value> = request
            .expect
            .iter()
            .take(8)
            .map(|predicate| {
                let mut entry = serde_json::Map::new();
                if let Some(ref elem) = predicate.element {
                    let mut selector = serde_json::Map::new();
                    if let Some(ref role) = elem.selector.role {
                        selector.insert("role".to_string(), json!(role));
                    }
                    if let Some(ref label) = elem.selector.label_contains {
                        selector.insert("label_contains".to_string(), json!(label));
                    }
                    let mut obj = serde_json::Map::new();
                    obj.insert("selector".to_string(), Value::Object(selector));
                    if let Some(exists) = elem.exists {
                        obj.insert("exists".to_string(), json!(exists));
                    }
                    if let Some(enabled) = elem.enabled {
                        obj.insert("enabled".to_string(), json!(enabled));
                    }
                    if let Some(selected) = elem.selected {
                        obj.insert("selected".to_string(), json!(selected));
                    }
                    if let Some(ref value) = elem.value_equals {
                        obj.insert("value_equals".to_string(), json!(value));
                    }
                    entry.insert("element".to_string(), Value::Object(obj));
                }
                if let Some(ref win) = predicate.window {
                    let mut obj = serde_json::Map::new();
                    if let Some(exists) = win.exists {
                        obj.insert("exists".to_string(), json!(exists));
                    }
                    if let Some(ref bounds) = win.bounds {
                        let mut b = json!({
                            "x": bounds.x,
                            "y": bounds.y,
                            "width": bounds.width,
                            "height": bounds.height,
                        });
                        if let Some(tol) = win.tolerance_px {
                            b["tolerance_px"] = json!(tol.clamp(0.0, 100.0));
                        }
                        obj.insert("bounds".to_string(), b);
                    }
                    entry.insert("window".to_string(), Value::Object(obj));
                }
                Value::Object(entry)
            })
            .collect();
        let mut params = json!({
            "pid": target.pid,
            "window_id": window_id,
            "expect": expect,
            "include_screenshot": request.include_screenshot,
            "session": self.session_label,
        });
        if let Some(timeout_ms) = request.timeout_ms {
            params["timeout_ms"] = json!(timeout_ms.min(10_000));
        }
        if let Some(stable_samples) = request.stable_samples {
            params["stable_samples"] = json!(stable_samples.clamp(1, 5));
        }
        let reply = self
            .invoke_partial("verify_state", &params, DRIVER_TIMEOUT_MS)
            .await?;
        Ok(parse_verify_result(&reply))
    }
}

impl CuaDriverCli {
    /// Invokes `get_window_state` while handling the `cua-driver 0.35+`
    /// breaking change where `tree_format` defaults to compact Markdown instead
    /// of structured `elements`.
    async fn invoke_window_state_elements(&self, mut params: Value) -> ComputerResult<Value> {
        let mut sent_tree_format = false;
        if self.wants_tree_format().await {
            params["tree_format"] = json!("elements");
            sent_tree_format = true;
        }
        match self.invoke("get_window_state", &params).await {
            Ok(reply) => {
                // If an unprobed >=0.35 driver returned compact markdown with
                // no `elements` array, switch to explicit `tree_format:"elements"`
                // and retry once.
                let missing_elements =
                    array_at(&reply, &["elements", "nodes", "tree", "accessibility_tree"])
                        .is_none();
                let has_markdown = string_at(&reply, &["tree_markdown"]).is_some();
                if !sent_tree_format && missing_elements && has_markdown {
                    self.set_tree_format_capability(true).await;
                    params["tree_format"] = json!("elements");
                    return self.invoke("get_window_state", &params).await;
                }
                Ok(reply)
            }
            Err(error)
                if sent_tree_format
                    && error
                        .message
                        .to_ascii_lowercase()
                        .contains("unknown argument")
                    && error.message.to_ascii_lowercase().contains("tree_format") =>
            {
                self.set_tree_format_capability(false).await;
                if let Some(obj) = params.as_object_mut() {
                    obj.remove("tree_format");
                }
                self.invoke("get_window_state", &params).await
            }
            Err(error) => Err(error),
        }
    }
}

/// What the driver's own readiness report said.
#[derive(Debug, Clone, Default)]
struct DriverDoctor {
    version: Option<String>,
    degraded: Vec<String>,
    unavailable_reason: Option<ComputerUnavailableReason>,
}

impl CuaDriverCli {
    /// Runs the driver's own doctor and reads it into this crate's vocabulary.
    ///
    /// Read-only, needs no daemon, and it is the only place that knows what
    /// this platform's readiness actually depends on.
    async fn run_doctor(&self) -> ComputerResult<DriverDoctor> {
        let mut command = self.command();
        command
            .arg("doctor")
            .arg("--json")
            .stdin(Stdio::null())
            .kill_on_drop(true);
        let output = output_within(command, DRIVER_PROBE_TIMEOUT_DURATION)
            .await
            .map_err(|_| {
                ComputerError::process(
                    codes::HELPER_FAILED,
                    "the desktop driver did not answer before its deadline",
                )
            })?
            .map_err(|error| {
                ComputerError::process(
                    codes::ENGINE_MISSING,
                    "the desktop driver could not be started",
                )
                .with_diagnostic("error", error.to_string())
            })?;
        if !output.status.success() {
            return Err(ComputerError::process(
                codes::HELPER_FAILED,
                "the desktop driver reported that it is not healthy",
            )
            .with_diagnostic(
                "stderr",
                bounded_text(&String::from_utf8_lossy(&output.stderr), 400),
            ));
        }
        let value: Value = serde_json::from_slice(&output.stdout).map_err(|error| {
            ComputerError::process(
                codes::HELPER_FAILED,
                "the desktop driver returned an unreadable readiness report",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        Ok(parse_doctor(&value))
    }
}

/// Reads the doctor payload.
///
/// The probe labels are the driver's own; the mapping to this crate's
/// `ComputerUnavailableReason` is what the settings page shows, so a failing
/// probe becomes a named reason instead of a log line.
fn parse_doctor(value: &Value) -> DriverDoctor {
    let mut doctor = DriverDoctor::default();
    let Some(probes) = value.get("probes").and_then(Value::as_array) else {
        return doctor;
    };
    for probe in probes {
        let label = string_at(probe, &["label"]).unwrap_or_default();
        let status = string_at(probe, &["status"]).unwrap_or_default();
        let message = string_at(probe, &["message"]).unwrap_or_default();
        let detail = string_at(probe, &["detail"]).unwrap_or_default();
        match label.as_str() {
            "binary" => doctor.version = Some(message.clone()),
            "display server" => {
                if !status.eq_ignore_ascii_case("ok") {
                    doctor.unavailable_reason = Some(ComputerUnavailableReason::NoDesktopSession);
                    doctor.degraded.push(format!("display server: {message}"));
                }
            }
            "AT-SPI" => {
                if !status.eq_ignore_ascii_case("ok") {
                    doctor.unavailable_reason =
                        Some(ComputerUnavailableReason::AccessibilityBridgeMissing);
                    doctor
                        .degraded
                        .push(format!("accessibility bus: {message}"));
                }
            }
            _ => {
                if !status.eq_ignore_ascii_case("ok") {
                    // A warning is a degradation the user should see; a failure
                    // is a capability gap. Both are worth keeping, neither is
                    // turned into "unsupported" on its own.
                    let text = if detail.is_empty() { message } else { detail };
                    doctor.degraded.push(format!("{label}: {text}"));
                }
            }
        }
    }
    doctor
}

/// Reads the tool names out of `list-tools`.
///
/// The command prints one `name: description` line per tool, so the parser
/// accepts that shape and a JSON array, because a driver that grows a `--json`
/// flag should not break the pin.
fn collect_tool_names_from_listing(stdout: &str) -> Vec<String> {
    let trimmed = stdout.trim();
    if (trimmed.starts_with('{') || trimmed.starts_with('['))
        && let Some(value) = parse_driver_reply(trimmed)
    {
        let names = collect_tool_names(&value);
        if !names.is_empty() {
            return names;
        }
    }
    let mut names: Vec<String> = trimmed
        .lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(name, _)| name.trim().to_string())
        .filter(|name| {
            !name.is_empty()
                && name
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || character == '_')
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Parses a driver reply, accepting both a bare document and the `{"result":…}`
/// envelope the driver uses for some tools.
fn parse_driver_reply(stdout: &str) -> Option<Value> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return None;
    }
    let value: Value = serde_json::from_str(trimmed).ok()?;
    Some(match value.get("result") {
        Some(inner) if value.get("error").is_none() => inner.clone(),
        _ => value,
    })
}

/// One refusal the driver reported, in whichever envelope it used.
///
/// The pinned engine answers a rejected call with **stdout** and a non-zero
/// exit in two shapes: a `{"refusal": {"code", "message"}, "status":
/// "refused"}` envelope for argument problems, and a bare
/// `{"code", "detail", "escalation": …}` document for capability problems such
/// as an unavailable background delivery. Both are read here, because the
/// engine's own words are the only useful thing a caller can act on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DriverRefusal {
    code: String,
    message: String,
    hint: Option<String>,
}

/// Reads a refusal out of the driver's streams, whatever shape it used.
fn parse_driver_refusal(stdout: &str, stderr: &str) -> Option<DriverRefusal> {
    let stdout = stdout.trim();
    if let Ok(value) = serde_json::from_str::<Value>(stdout) {
        if let Some(refusal) = value.get("refusal") {
            let code = string_at(refusal, &["code"]).unwrap_or_else(|| "refused".to_string());
            let message = string_at(refusal, &["message", "detail"])
                .unwrap_or_else(|| "the driver refused the call".to_string());
            return Some(DriverRefusal {
                code,
                message,
                hint: None,
            });
        }
        if let Some(code) = string_at(&value, &["code"]) {
            let message = string_at(&value, &["detail", "message"])
                .unwrap_or_else(|| "the driver refused the call".to_string());
            // An escalation is the driver telling the caller what would work
            // instead; it becomes this crate's recovery hint verbatim.
            let hint = value
                .get("escalation")
                .and_then(|escalation| string_at(escalation, &["reason", "suggestion"]))
                .or_else(|| string_at(&value, &["suggestion"]));
            return Some(DriverRefusal {
                code,
                message,
                hint,
            });
        }
    }
    let stderr = stderr.trim();
    if !stderr.is_empty() {
        return Some(DriverRefusal {
            code: "refused".to_string(),
            message: stderr.to_string(),
            hint: None,
        });
    }
    if !stdout.is_empty() {
        return Some(DriverRefusal {
            code: "refused".to_string(),
            message: stdout.to_string(),
            hint: None,
        });
    }
    None
}

/// Turns a non-zero driver exit into the most precise error available.
///
/// The order matters. A daemon that is not up is not a rejected action — the
/// engine is installed and simply has not been started yet, and the caller
/// starts it and retries. An unavailable background delivery is a capability
/// gap the approval flow can offer a foreground escalation for. Everything
/// else is a refusal and keeps the engine's own code and message, so the model
/// reads a reason instead of "the helper failed".
fn driver_failure(tool: &str, output: &std::process::Output) -> ComputerError {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let structured = serde_json::from_str::<Value>(stdout.trim()).ok();
    let combined = format!("{stdout}\n{stderr}");
    classify_refusal(
        tool,
        structured.as_ref(),
        &combined,
        &output.status.to_string(),
    )
}

/// Maps a refused tool call — from either the persistent MCP transport or a
/// non-zero one-shot CLI invocation — into this crate's typed error vocabulary.
fn classify_refusal(
    tool: &str,
    structured: Option<&Value>,
    raw_text: &str,
    status_label: &str,
) -> ComputerError {
    let structured_text = structured
        .and_then(|value| serde_json::to_string(value).ok())
        .unwrap_or_default();
    let lowered = format!("{structured_text}\n{raw_text}").to_ascii_lowercase();
    if lowered.contains("daemon is not running") || lowered.contains("no cua driver daemon") {
        return ComputerError::capability(
            "computer_driver_daemon_missing",
            "the desktop driver is installed but its daemon is not running",
        )
        .with_diagnostic("detail", bounded_text(raw_text, 400));
    }
    let refusal = structured
        .and_then(|value| {
            let encoded = serde_json::to_string(value).ok()?;
            parse_driver_refusal(&encoded, raw_text)
        })
        .or_else(|| parse_driver_refusal("", raw_text));
    let Some(refusal) = refusal else {
        return ComputerError::process(
            codes::HELPER_FAILED,
            format!("the desktop driver rejected `{tool}` ({status_label}) without a reason"),
        );
    };
    let refusal_code = refusal.code.to_ascii_lowercase();
    // cua-driver 0.84.0 (#9976): Linux polkit / keyring / OS credential prompts
    // refuse synthetic input fail-closed so agents cannot type into auth modals.
    let security_prompt = refusal_code.contains("security_prompt")
        || refusal_code.contains("polkit")
        || refusal_code.contains("credential_prompt")
        || lowered.contains("polkit")
        || lowered.contains("credential prompt")
        || lowered.contains("security prompt");
    if security_prompt {
        let mut error = ComputerError::permission(
            codes::CREDENTIAL_TARGET,
            format!(
                "the desktop driver refused `{tool}` while an OS authentication or credential \
                 prompt is active: {}",
                bounded_text(&refusal.message, 300)
            ),
        )
        .with_diagnostic("driver_code", refusal.code.clone())
        .with_diagnostic("driver_message", bounded_text(&refusal.message, 400));
        error = error.with_recovery_hint(refusal.hint.unwrap_or_else(|| {
            "A system authentication or polkit prompt is active on the desktop; ask the user \
             to handle or dismiss it directly in the preview window before continuing."
                .to_string()
        }));
        return error;
    }
    // cua-driver 0.84.0 (#9853) returns `background_occluded` when a covered
    // Chromium window cannot accept background `set_value`; 0.82.0 (#9902)
    // returns `target_occluded` when an Xvfb background drag path is covered.
    let occluded =
        refusal_code.contains("background_occluded") || refusal_code.contains("target_occluded");
    if occluded {
        let mut error = ComputerError::capability(
            codes::BACKGROUND_UNAVAILABLE,
            "the target window or drag path is occluded and cannot accept background input",
        )
        .with_diagnostic("driver_code", refusal.code.clone())
        .with_diagnostic("driver_message", bounded_text(&refusal.message, 400));
        error = error.with_recovery_hint(refusal.hint.unwrap_or_else(|| {
            "The target window is covered or throttled; bring the window to the front or choose \
             an unobstructed region before retrying."
                .to_string()
        }));
        return error;
    }
    let background_unavailable = refusal_code.contains("background_unavailable")
        || refusal_code.contains("wm_chord_unavailable")
        || lowered.contains("background unavailable");
    if background_unavailable {
        let mut error = ComputerError::capability(
            codes::BACKGROUND_UNAVAILABLE,
            "the driver could not deliver this action in the background",
        )
        .with_diagnostic("driver_code", refusal.code.clone())
        .with_diagnostic("driver_message", bounded_text(&refusal.message, 400));
        if let Some(hint) = refusal.hint {
            error = error.with_recovery_hint(hint);
        }
        return error;
    }
    if refusal_code.contains("stale_element_token") {
        return ComputerError::validation(
            codes::ELEMENT_NOT_ADDRESSABLE,
            format!(
                "the desktop driver kept no actionable snapshot for that window: {}",
                bounded_text(&refusal.message, 300)
            ),
        )
        .with_recovery_hint(
            "Element actions need a window whose accessibility tree the engine can prove; choose \
             another window or application.",
        )
        .with_diagnostic("driver_code", refusal.code);
    }
    let mut error = ComputerError::process(
        codes::DRIVER_REFUSED,
        format!(
            "the desktop driver refused `{tool}`: {}",
            bounded_text(&refusal.message, 300)
        ),
    )
    .with_diagnostic("driver_code", refusal.code)
    .with_diagnostic("driver_status", status_label.to_string());
    if let Some(hint) = refusal.hint {
        error = error.with_recovery_hint(hint);
    }
    error
}

fn parse_cursor_point(reply: &Value) -> Option<(f64, f64)> {
    if let (Some(x), Some(y)) = (number_at(reply, &["x"]), number_at(reply, &["y"])) {
        return Some((x, y));
    }
    cursor_at(reply)
}

#[derive(Debug, Clone)]
struct WindowHitCandidate {
    app_id: String,
    pid: Option<i64>,
    window_id: String,
    title: Option<String>,
    bounds: Option<ComputerRect>,
    z_index: Option<i64>,
    frontmost: bool,
}

fn rect_contains(rect: &ComputerRect, x: f64, y: f64) -> bool {
    x >= rect.x && x <= rect.x + rect.width && y >= rect.y && y <= rect.y + rect.height
}

fn select_window_at_point(
    apps: &[ComputerApplication],
    windows_reply: Option<&Value>,
    point: (f64, f64),
) -> Option<WindowHitCandidate> {
    let mut candidates = Vec::new();
    if let Some(reply) = windows_reply
        && let Some(items) = array_at(reply, &["windows"])
    {
        for item in items {
            let Some(bounds) = rect_at(item, &["bounds", "frame", "rect"]) else {
                continue;
            };
            if !rect_contains(&bounds, point.0, point.1) {
                continue;
            }
            let Some(window_id) = string_at(item, &["window_id", "id", "handle"]) else {
                continue;
            };
            let pid = integer_at(item, &["pid", "process_id"]);
            let app_id =
                string_at(item, &["app_id", "bundle_id", "app", "app_name"]).unwrap_or_default();
            candidates.push(WindowHitCandidate {
                app_id,
                pid,
                window_id,
                title: string_at(item, &["title", "name"]),
                bounds: Some(bounds),
                z_index: integer_at(item, &["z_index", "zIndex"]),
                frontmost: bool_at(item, &["frontmost", "is_frontmost", "focused", "active"])
                    .unwrap_or(false),
            });
        }
    }
    if candidates.is_empty() {
        for app in apps {
            for win in &app.windows {
                let Some(bounds) = win.bounds else { continue };
                if rect_contains(&bounds, point.0, point.1) {
                    candidates.push(WindowHitCandidate {
                        app_id: app.app_id.clone(),
                        pid: app.pid.map(i64::from),
                        window_id: win.window_id.clone(),
                        title: (!win.title.is_empty()).then(|| win.title.clone()),
                        bounds: Some(bounds),
                        z_index: None,
                        frontmost: win.frontmost || win.focused,
                    });
                }
            }
        }
    }
    candidates.into_iter().max_by(|a, b| {
        // Per `cua-driver 0.79.x list_windows`, higher integer `z_index` is
        // closer to the front; fall back to frontmost flag then smallest area.
        a.z_index
            .cmp(&b.z_index)
            .then_with(|| a.frontmost.cmp(&b.frontmost))
            .then_with(|| {
                let area_a = a.bounds.map_or(f64::MAX, |r| r.width * r.height);
                let area_b = b.bounds.map_or(f64::MAX, |r| r.width * r.height);
                area_b.total_cmp(&area_a)
            })
    })
}

fn hit_test_element(
    elements: &[EngineElement],
    window_bounds: Option<ComputerRect>,
    desktop_point: (f64, f64),
) -> Option<EngineElement> {
    let local_point =
        window_bounds.map(|bounds| (desktop_point.0 - bounds.x, desktop_point.1 - bounds.y));
    let mut best: Option<(f64, &EngineElement)> = None;
    for element in elements {
        let Some(bounds) = element.bounds else {
            continue;
        };
        let matched = rect_contains(&bounds, desktop_point.0, desktop_point.1)
            || local_point.is_some_and(|(lx, ly)| rect_contains(&bounds, lx, ly));
        if !matched {
            continue;
        }
        let area = bounds.width * bounds.height;
        if best.is_none_or(|(best_area, _)| area < best_area) {
            best = Some((area, element));
        }
    }
    best.map(|(_, element)| element.clone())
}

fn parse_verify_result(reply: &Value) -> EngineVerifyResult {
    let outcome = match string_at(reply, &["status", "outcome", "result"])
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("satisfied" | "passed" | "pass") => EngineVerifyOutcome::Satisfied,
        Some("unsatisfied" | "failed" | "fail") => EngineVerifyOutcome::Unsatisfied,
        Some("unknown" | "inconclusive") => EngineVerifyOutcome::Unknown,
        _ => match bool_at(reply, &["satisfied", "passed"]) {
            Some(true) => EngineVerifyOutcome::Satisfied,
            Some(false) => EngineVerifyOutcome::Unsatisfied,
            None => EngineVerifyOutcome::Unknown,
        },
    };
    EngineVerifyResult {
        outcome,
        detail: string_at(reply, &["detail", "message", "summary"]),
        screenshot: parse_screenshot(reply),
    }
}

/// Maximum stdout bytes captured from a single short-lived driver invocation.
/// Large enough for high-DPI PNG screenshots while preventing unbounded OOM.
const MAX_DRIVER_STDOUT_BYTES: usize = 64 * 1024 * 1024;
/// Maximum stderr bytes retained from a single short-lived driver invocation;
/// excess bytes are drained to EOF so the child never deadlocks on the pipe.
const MAX_DRIVER_STDERR_BYTES: usize = 1024 * 1024;

/// Runs one short-lived driver invocation to completion or its deadline.
///
/// The driver's front binary starts the pinned release as a child of its own
/// for a subcommand, so the process this client spawns is not the one doing
/// the work. Each invocation therefore leads its own process group, and one
/// that misses its deadline has the whole group killed: killing only the front
/// process left the release binary orphaned, still waiting on the daemon, for
/// minutes after every timeout.
///
/// Both streams are captured under explicit memory bounds so a runaway driver
/// cannot exhaust RAM or deadlock on stderr, and timed-out / aborted leaders
/// are always killed and reaped so no zombie is leaked.
async fn output_within(
    command: Command,
    deadline: Duration,
) -> Result<std::io::Result<std::process::Output>, tokio::time::error::Elapsed> {
    output_within_limits(
        command,
        deadline,
        MAX_DRIVER_STDOUT_BYTES,
        MAX_DRIVER_STDERR_BYTES,
    )
    .await
}

async fn read_stdout_bounded<R>(mut stream: R, max_bytes: usize) -> std::io::Result<Vec<u8>>
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;

    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 16 * 1024];
    loop {
        let read = match stream.read(&mut chunk).await {
            Ok(0) => return Ok(bytes),
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if bytes.len().saturating_add(read) > max_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("desktop driver stdout exceeded {max_bytes} byte limit"),
            ));
        }
        bytes.extend_from_slice(&chunk[..read]);
    }
}

async fn read_stderr_capped<R>(mut stream: R, max_bytes: usize) -> std::io::Result<Vec<u8>>
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;

    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 8 * 1024];
    loop {
        let read = match stream.read(&mut chunk).await {
            Ok(0) => return Ok(bytes),
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let remaining = max_bytes.saturating_sub(bytes.len());
        if remaining > 0 {
            bytes.extend_from_slice(&chunk[..read.min(remaining)]);
        }
    }
}

async fn output_within_limits(
    mut command: Command,
    deadline: Duration,
    max_stdout_bytes: usize,
    max_stderr_bytes: usize,
) -> Result<std::io::Result<std::process::Output>, tokio::time::error::Elapsed> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    command.process_group(0);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return Ok(Err(error)),
    };
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let collected = tokio::time::timeout(deadline, async {
        let read_stdout = async {
            match stdout {
                Some(stream) => read_stdout_bounded(stream, max_stdout_bytes).await,
                None => Ok(Vec::new()),
            }
        };
        let read_stderr = async {
            match stderr {
                Some(stream) => read_stderr_capped(stream, max_stderr_bytes).await,
                None => Ok(Vec::new()),
            }
        };
        let (status, stdout, stderr) = tokio::try_join!(child.wait(), read_stdout, read_stderr)?;
        Ok(std::process::Output {
            status,
            stdout,
            stderr,
        })
    })
    .await;
    // Whenever timeout elapsed or `try_join!` aborted before `child.wait()`
    // finished (for example when stdout exceeded its cap), kill the entire
    // process group plus the leader and always await `child.wait()` so no
    // child or zombie is leaked.
    if matches!(collected, Err(_) | Ok(Err(_))) {
        #[cfg(unix)]
        if let Some(leader) = child.id() {
            kill_process_group(leader);
        }
        let _ = child.start_kill();
        let _ = child.wait().await;
    }
    collected
}

/// Kills every process left in a group this client started.
#[cfg(unix)]
fn kill_process_group(leader: u32) {
    let Ok(group) = libc::pid_t::try_from(leader) else {
        return;
    };
    // SAFETY: `killpg` only sends a signal. The id belongs to the unreaped
    // leader of a group this client created with `process_group(0)`, so it
    // cannot have been reused for anything else.
    unsafe {
        libc::killpg(group, libc::SIGKILL);
    }
}

/// Whether a non-zero exit still carried a usable document.
///
/// A refusal and a capability failure are not answers: the first names an
/// argument problem, the second names something the engine cannot do. Anything
/// else the engine printed is a partial answer it wants the caller to read —
/// for example a screenshot request the compositor could not attribute.
fn is_partial_answer(value: &Value) -> bool {
    value.is_object()
        && value.get("refusal").is_none()
        && value.get("code").is_none()
        && value.get("error").is_none()
}

/// Why a requested screenshot is missing, when the engine said.
fn screenshot_error_reason(reply: &Value) -> Option<String> {
    let error = reply.get("screenshot_error")?;
    if error.is_null() {
        return None;
    }
    string_at(error, &["reason", "message", "detail", "code"])
        .map(|reason| format!("screenshot unavailable: {reason}"))
}

fn collect_tool_names(reply: &Value) -> Vec<String> {
    let mut names = Vec::new();
    let candidates = reply
        .get("tools")
        .and_then(Value::as_array)
        .or_else(|| reply.get("result").and_then(Value::as_array));
    if let Some(items) = candidates {
        for item in items {
            let name = item
                .as_str()
                .map(str::to_string)
                .or_else(|| string_at(item, &["name", "tool"]));
            if let Some(name) = name {
                names.push(name);
            }
        }
    }
    names.sort();
    names.dedup();
    names
}

/// Reads the first present key from a JSON object.
fn value_at<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    let object = value.as_object()?;
    for key in keys {
        if let Some(found) = object.get(*key)
            && !found.is_null()
        {
            return Some(found);
        }
    }
    None
}

fn string_at(value: &Value, keys: &[&str]) -> Option<String> {
    value_at(value, keys).and_then(|found| {
        found
            .as_str()
            .map(str::to_string)
            .or_else(|| found.as_i64().map(|number| number.to_string()))
    })
}

fn bool_at(value: &Value, keys: &[&str]) -> Option<bool> {
    value_at(value, keys).and_then(Value::as_bool)
}

fn integer_at(value: &Value, keys: &[&str]) -> Option<i64> {
    value_at(value, keys).and_then(|found| {
        found
            .as_i64()
            .or_else(|| found.as_f64().map(|number| number as i64))
    })
}

fn number_at(value: &Value, keys: &[&str]) -> Option<f64> {
    value_at(value, keys).and_then(|found| {
        found
            .as_f64()
            .or_else(|| found.as_i64().map(|number| number as f64))
    })
}

fn array_at<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Vec<Value>> {
    value_at(value, keys).and_then(Value::as_array)
}

fn rect_at(value: &Value, keys: &[&str]) -> Option<ComputerRect> {
    let node = value_at(value, keys)?;
    let x = number_at(node, &["x", "left"]).unwrap_or(0.0);
    let y = number_at(node, &["y", "top"]).unwrap_or(0.0);
    let width = number_at(node, &["width", "w"]).unwrap_or(0.0);
    let height = number_at(node, &["height", "h"]).unwrap_or(0.0);
    if width <= 0.0 && height <= 0.0 {
        return None;
    }
    Some(ComputerRect {
        x,
        y,
        width,
        height,
    })
}

fn parse_applications(reply: &Value) -> Vec<ComputerApplication> {
    let Some(items) = array_at(reply, &["apps", "applications", "items", "windows"]) else {
        // A single-application reply is accepted too: `launch_app` and
        // `get_window_state` answer with one document rather than a list.
        if reply.get("app").is_some() || reply.get("app_id").is_some() {
            return parse_applications(&json!({ "apps": [reply] }));
        }
        if reply.get("id").is_some() || reply.get("name").is_some() {
            return parse_applications(&json!({ "apps": [reply] }));
        }
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let app_id = string_at(
                item,
                &["app_id", "id", "bundle_id", "aumid", "desktop_file"],
            )
            .or_else(|| string_at(item, &["name", "display_name"]))?;
            let display_name = string_at(item, &["display_name", "name", "title", "label"])
                .unwrap_or_else(|| app_id.clone());
            let windows: Vec<ComputerWindow> = array_at(item, &["windows"])
                .map(|windows| windows.iter().filter_map(parse_window).collect())
                .unwrap_or_default();
            Some(ComputerApplication {
                app_id,
                display_name,
                executable_path: string_at(
                    item,
                    &["executable_path", "executable", "path", "app_path"],
                ),
                bundle_id: string_at(item, &["bundle_id", "bundle"]),
                running: bool_at(item, &["running", "is_running"]).unwrap_or(!windows.is_empty()),
                pid: integer_at(item, &["pid", "process_id"]).map(|pid| pid as i32),
                windows,
            })
        })
        .collect()
}

fn parse_window(item: &Value) -> Option<ComputerWindow> {
    let window_id = string_at(item, &["window_id", "id", "handle"])
        .or_else(|| integer_at(item, &["window_id"]).map(|id| id.to_string()))?;
    Some(ComputerWindow {
        window_id,
        title: string_at(item, &["title", "name"]).unwrap_or_default(),
        bounds: rect_at(item, &["bounds", "frame", "rect"]),
        focused: bool_at(item, &["focused", "is_focused", "key"]).unwrap_or(false),
        frontmost: bool_at(item, &["frontmost", "is_frontmost", "active"]).unwrap_or(false),
    })
}

fn parse_elements(reply: &Value) -> Vec<EngineElement> {
    let items = array_at(reply, &["elements", "nodes", "tree", "accessibility_tree"])
        .cloned()
        .unwrap_or_default();
    let mut elements = Vec::with_capacity(items.len());
    for (position, item) in items.iter().enumerate() {
        let index = integer_at(
            item,
            &["index", "node_idx", "element_index", "elementIndex"],
        )
        .map(|index| index.max(0) as usize)
        .unwrap_or(position);
        let role =
            string_at(item, &["role", "ax_role", "type"]).unwrap_or_else(|| "element".to_string());
        let name = string_at(item, &["name", "title", "label", "description"]).unwrap_or_default();
        let actions: Vec<String> = item
            .get("actions")
            .and_then(Value::as_array)
            .map(|actions| {
                actions
                    .iter()
                    .filter_map(|action| action.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        // Linux AT-SPI spells the credential role `password text`, and its
        // entry roles carry no `editable` flag; both are read here so the
        // engine's own vocabulary still maps onto this crate's contract.
        let secure = bool_at(item, &["secure", "is_secure", "password"]).unwrap_or(false)
            || vibex_core::is_secure_field_role(&role)
            || role.to_ascii_lowercase().contains("password");
        let editable =
            bool_at(item, &["editable", "is_editable", "settable"]).unwrap_or_else(|| {
                let lowered = role.to_ascii_lowercase();
                matches!(
                    lowered.as_str(),
                    "axtextfield" | "axtextarea" | "textfield" | "textbox" | "edit" | "combobox"
                ) || lowered.contains("entry")
                    || lowered.contains("combo box")
                    || lowered.contains("spin button")
                    || actions.iter().any(|action| {
                        let action = action.to_ascii_lowercase();
                        action.contains("set value") || action.contains("editable")
                    })
            });
        elements.push(EngineElement {
            index,
            role,
            name,
            value: if secure {
                // A credential value is never read, not even to redact it.
                None
            } else {
                string_at(item, &["value", "ax_value", "text"])
            },
            editable,
            secure,
            disabled: bool_at(item, &["disabled", "is_disabled", "enabled"])
                .map(|enabled| !enabled)
                .unwrap_or(false),
            bounds: rect_at(item, &["bounds", "frame", "rect", "position"]),
        });
    }
    elements
}

fn parse_app_state(reply: &Value, request: &EngineStateRequest) -> ComputerResult<EngineAppState> {
    let app = {
        let mut apps = parse_applications(reply);
        apps.pop().unwrap_or_else(|| ComputerApplication {
            app_id: request.app_id.clone(),
            display_name: request.app_id.clone(),
            executable_path: None,
            bundle_id: None,
            running: true,
            pid: integer_at(reply, &["pid", "process_id"]).map(|pid| pid as i32),
            windows: Vec::new(),
        })
    };
    let elements = parse_elements(reply);
    let mut degraded = bool_at(reply, &["degraded", "is_degraded"]).unwrap_or(false);
    let mut degraded_reason = string_at(reply, &["degraded_reason", "degradedReason"]);
    // A screenshot that was asked for and could not be attributed to the window
    // is a degradation of the observation, and it is said out loud: a caller
    // that cannot see pixels must not read the tree as a verified picture.
    if request.screenshot
        && let Some(reason) = screenshot_error_reason(reply)
    {
        degraded = true;
        degraded_reason = Some(match degraded_reason {
            Some(existing) => format!("{existing}; {reason}"),
            None => reason,
        });
    }
    if elements.is_empty() && !degraded {
        // An empty list without a degradation flag is a driver that answered
        // nothing useful. Reporting it as an empty window would tell the model
        // there is nothing to click.
        return Err(ComputerError::capability(
            codes::A11Y_MISSING,
            "the desktop driver returned no accessibility elements and no degradation reason",
        )
        .with_diagnostic("app", request.app_id.clone()));
    }
    let tree_digest = string_at(reply, &["tree_digest", "digest", "sha1", "hash"])
        .unwrap_or_else(|| digest_elements(&elements));
    let window = array_at(reply, &["windows"]).and_then(|windows| windows.first().cloned());
    let window_id = string_at(reply, &["window_id", "id"]).or_else(|| {
        window
            .as_ref()
            .and_then(|window| string_at(window, &["window_id", "id"]))
    });
    let window_title = string_at(reply, &["window_title", "title"]).or_else(|| {
        window
            .as_ref()
            .and_then(|window| string_at(window, &["title", "name"]))
    });
    let window_bounds = rect_at(reply, &["window_bounds", "bounds", "frame"]).or_else(|| {
        window
            .as_ref()
            .and_then(|window| rect_at(window, &["bounds", "frame", "rect"]))
    });
    Ok(EngineAppState {
        app,
        window_id,
        window_title,
        tree_digest,
        elements,
        truncated: bool_at(reply, &["truncated", "is_truncated"]).unwrap_or(false),
        degraded,
        degraded_reason,
        screenshot: parse_screenshot(reply),
        window_bounds,
    })
}

fn parse_action_result(reply: &Value) -> EngineActionResult {
    let asserted = bool_at(reply, &["verified", "asserted", "confirmed"]).unwrap_or(false);
    if asserted {
        return EngineActionResult {
            asserted: true,
            unverified_reason: None,
            detail: string_at(reply, &["detail", "message"]),
            cursor: cursor_at(reply),
            tree_digest_after: string_at(reply, &["tree_digest", "digest"]),
        };
    }
    let reason = string_at(reply, &["unverified_reason", "unverified", "reason"]).map(|reason| {
        let reason = reason.to_ascii_lowercase();
        if reason.contains("accessibility") {
            ComputerUnverifiedReason::AccessibilityActionUnasserted
        } else if reason.contains("clipboard") {
            ComputerUnverifiedReason::ClipboardPaste
        } else if reason.contains("foreground") {
            ComputerUnverifiedReason::ForegroundEscalation
        } else if reason.contains("metadata") {
            ComputerUnverifiedReason::MissingMetadata
        } else {
            ComputerUnverifiedReason::SyntheticInput
        }
    });
    EngineActionResult {
        asserted: false,
        // No metadata at all is `MissingMetadata`, never success.
        unverified_reason: Some(reason.unwrap_or(ComputerUnverifiedReason::MissingMetadata)),
        detail: string_at(reply, &["detail", "message"]),
        cursor: cursor_at(reply),
        tree_digest_after: string_at(reply, &["tree_digest", "digest"]),
    }
}

fn cursor_at(reply: &Value) -> Option<(f64, f64)> {
    let cursor = value_at(reply, &["cursor", "cursor_position", "pointer"])?;
    Some((number_at(cursor, &["x"])?, number_at(cursor, &["y"])?))
}

/// Reads a screenshot out of a driver reply.
///
/// The pinned engine delivers pixels as flat fields beside the window metadata
/// (`screenshot_png_b64`, `screenshot_mime_type`, `screenshot_width`,
/// `screenshot_height`, `frame_scale`); the nested `screenshot` / `image`
/// shapes are accepted too, so a driver version that changes either way keeps
/// working.
fn parse_screenshot(reply: &Value) -> Option<ComputerScreenshot> {
    let node = value_at(reply, &["screenshot", "image", "frame"]);
    let base64 = match node {
        Some(node) => node
            .as_str()
            .map(str::to_string)
            .or_else(|| string_at(node, &["data", "base64", "bytes"]))?,
        None => string_at(
            reply,
            &[
                "screenshot_png_b64",
                "png_base64",
                "screenshot_base64",
                "screenshot_data",
            ],
        )?,
    };
    if base64.is_empty() {
        return None;
    }
    let mime_type = node
        .and_then(|node| string_at(node, &["mime_type", "mimeType", "format"]))
        .or_else(|| string_at(reply, &["screenshot_mime_type", "mime_type"]))
        .map(|mime| {
            if mime.contains('/') {
                mime
            } else {
                format!("image/{mime}")
            }
        })
        .unwrap_or_else(|| "image/png".to_string());
    let width = node
        .and_then(|node| integer_at(node, &["width"]))
        .or_else(|| integer_at(reply, &["screenshot_width", "width"]))
        .unwrap_or(0);
    let height = node
        .and_then(|node| integer_at(node, &["height"]))
        .or_else(|| integer_at(reply, &["screenshot_height", "height"]))
        .unwrap_or(0);
    let scale = node
        .and_then(|node| number_at(node, &["scale", "vision_scale"]))
        .or_else(|| number_at(reply, &["frame_scale", "vision_scale"]))
        .unwrap_or(1.0);
    Some(ComputerScreenshot {
        mime_type,
        base64,
        width: width.max(0) as u32,
        height: height.max(0) as u32,
        scale,
    })
}

/// Maps this crate's delta pair onto the driver's direction and step count.
///
/// The driver scrolls one axis by a number of wheel steps; this crate carries a
/// two-axis delta. The dominant axis is the gesture, a positive vertical delta
/// means "show me what is further down", and the step count is bounded to what
/// the engine accepts (1–50).
fn scroll_direction(delta_x: f64, delta_y: f64) -> (&'static str, u32) {
    let steps = |delta: f64| -> u32 { (delta.abs().round() as u32).clamp(1, 50) };
    if delta_y.abs() >= delta_x.abs() && delta_y != 0.0 {
        (if delta_y < 0.0 { "up" } else { "down" }, steps(delta_y))
    } else if delta_x != 0.0 {
        (if delta_x < 0.0 { "left" } else { "right" }, steps(delta_x))
    } else {
        ("down", 1)
    }
}

fn parse_permissions(reply: &Value, platform: ComputerPlatform) -> ComputerPermissionReport {
    let state = |keys: &[&str]| -> ComputerPermissionState {
        match value_at(reply, keys) {
            Some(Value::Bool(true)) => ComputerPermissionState::Granted,
            Some(Value::Bool(false)) => ComputerPermissionState::Denied,
            Some(Value::String(text)) => match text.to_ascii_lowercase().as_str() {
                "granted" | "allowed" | "authorized" | "ok" => ComputerPermissionState::Granted,
                "denied" | "refused" | "blocked" => ComputerPermissionState::Denied,
                "not_determined" | "notdetermined" | "prompt" => {
                    ComputerPermissionState::NotDetermined
                }
                "restart_required" | "restart" => ComputerPermissionState::RestartRequired,
                _ => ComputerPermissionState::Unknown,
            },
            _ => ComputerPermissionState::Unknown,
        }
    };
    let mut report = ComputerPermissionReport {
        accessibility: state(&["accessibility", "ax", "accessibility_granted"]),
        screen_recording: state(&["screen_recording", "screen_capture", "screenRecording"]),
        input_injection: state(&["input_injection", "input", "event_posting"]),
        restart_required_after_grant: bool_at(reply, &["restart_required", "needs_restart"])
            .unwrap_or(false),
    };
    if platform == ComputerPlatform::LinuxX11 || platform == ComputerPlatform::LinuxWayland {
        // Linux has no per-application grant ceremony; the checks that matter
        // are the desktop session and the accessibility bus, which the doctor
        // reports separately.
        report = ComputerPermissionReport {
            accessibility: if report.accessibility == ComputerPermissionState::Unknown {
                ComputerPermissionState::NotRequired
            } else {
                report.accessibility
            },
            screen_recording: ComputerPermissionState::NotRequired,
            input_injection: ComputerPermissionState::NotRequired,
            restart_required_after_grant: false,
        };
    }
    if platform == ComputerPlatform::Windows {
        report = ComputerPermissionReport {
            restart_required_after_grant: false,
            ..report
        };
    }
    report
}

/// The platform this process is running on, from the environment the desktop
/// session actually exports.
pub fn detect_platform() -> ComputerPlatform {
    if cfg!(target_os = "macos") {
        return ComputerPlatform::Macos;
    }
    if cfg!(target_os = "windows") {
        return ComputerPlatform::Windows;
    }
    if cfg!(target_os = "linux") {
        let session = std::env::var("XDG_SESSION_TYPE")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let wayland_display = std::env::var_os("WAYLAND_DISPLAY").is_some();
        if session == "wayland" || wayland_display {
            return ComputerPlatform::LinuxWayland;
        }
        if session == "x11" || std::env::var_os("DISPLAY").is_some() {
            return ComputerPlatform::LinuxX11;
        }
    }
    ComputerPlatform::Unknown
}

/// A stable digest for an element list, used when the driver does not supply
/// one.
fn digest_elements(elements: &[EngineElement]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    for element in elements {
        hasher.update(element.index.to_le_bytes());
        hasher.update(element.role.as_bytes());
        hasher.update([0u8]);
        hasher.update(element.name.as_bytes());
        hasher.update([0u8]);
        if let Some(value) = &element.value {
            hasher.update(value.as_bytes());
        }
        hasher.update([0u8]);
    }
    format!("{:x}", hasher.finalize())
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.is_file()
            && path
                .metadata()
                .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

fn lookup_on_path(command: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path) {
        let candidate = directory.join(command);
        if is_executable(&candidate) {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            let candidate = directory.join(format!("{command}.exe"));
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// The install locations the driver's own installer uses on each platform.
fn discover_well_known() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        candidates.push(home.join(".local/bin").join(DRIVER_COMMAND));
        candidates.push(home.join(".cua").join("bin").join(DRIVER_COMMAND));
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            candidates.push(
                PathBuf::from(home)
                    .join("Applications")
                    .join("CuaDriver.app")
                    .join("Contents")
                    .join("MacOS")
                    .join(DRIVER_COMMAND),
            );
        }
        candidates
            .push(PathBuf::from("/Applications/CuaDriver.app/Contents/MacOS").join(DRIVER_COMMAND));
    }
    #[cfg(target_os = "windows")]
    {
        // The installer publishes the binary through two junctions and puts
        // only the visible one on the user PATH. A process that was already
        // running when the install happened has the old environment, so the
        // PATH entry is invisible to it and these paths are the only reason
        // the driver it just installed can be found without a restart.
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            candidates.push(
                PathBuf::from(&local)
                    .join("Programs")
                    .join("Cua")
                    .join("cua-driver")
                    .join("bin")
                    .join(format!("{DRIVER_COMMAND}.exe")),
            );
            candidates.push(
                PathBuf::from(local)
                    .join("CuaDriver")
                    .join(format!("{DRIVER_COMMAND}.exe")),
            );
        }
        // The package home, which an install keeps even when the reader moved
        // the visible bin directory with CUA_DRIVER_RS_INSTALL_DIR.
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            candidates.push(
                PathBuf::from(profile)
                    .join(".cua-driver")
                    .join("packages")
                    .join("current")
                    .join(format!("{DRIVER_COMMAND}.exe")),
            );
        }
    }
    candidates.into_iter().find(|path| is_executable(path))
}

fn bounded_text(text: &str, limit: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= limit {
        return trimmed.to_string();
    }
    let mut bounded: String = trimmed.chars().take(limit).collect();
    bounded.push('…');
    bounded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_are_read_through_the_result_envelope() {
        assert_eq!(
            parse_driver_reply("{\"result\":{\"apps\":[]}}").unwrap(),
            json!({ "apps": [] })
        );
        assert_eq!(
            parse_driver_reply("{\"apps\":[]}").unwrap(),
            json!({ "apps": [] })
        );
        assert!(parse_driver_reply("   ").is_none());
        assert!(parse_driver_reply("not json").is_none());
    }

    #[test]
    fn tool_names_are_collected_from_both_shapes() {
        assert_eq!(
            collect_tool_names(&json!({ "tools": [{ "name": "click" }, "list_apps"] })),
            vec!["click".to_string(), "list_apps".to_string()]
        );
        assert_eq!(
            collect_tool_names(&json!({ "tools": ["b", "a", "a"] })),
            vec!["a".to_string(), "b".to_string()]
        );
        assert!(collect_tool_names(&json!({})).is_empty());
    }

    #[test]
    fn the_tool_listing_parses_both_shapes() {
        let listing = "bring_to_front: Persistently activate a window\n\
                       list_apps: List Linux apps\n\
                       list_apps: duplicate\n";
        assert_eq!(
            collect_tool_names_from_listing(listing),
            vec!["bring_to_front".to_string(), "list_apps".to_string()]
        );
        let json_listing = r#"{"tools":[{"name":"click"},"list_apps"]}"#;
        assert_eq!(
            collect_tool_names_from_listing(json_listing),
            vec!["click".to_string(), "list_apps".to_string()]
        );
        assert!(collect_tool_names_from_listing("").is_empty());
        // The usage banner is not a tool list.
        assert!(collect_tool_names_from_listing("cua-driver 0.31.0 — cross-platform").is_empty());
    }

    #[test]
    fn the_doctor_payload_becomes_named_reasons() {
        let healthy = parse_doctor(&json!({
            "ok": true,
            "probes": [
                { "label": "binary", "status": "ok", "message": "cua-driver 0.31.0 (x86_64-linux)" },
                { "label": "display server", "status": "ok", "message": "Wayland+XWayland" },
                { "label": "AT-SPI", "status": "ok", "message": "org.a11y.Bus reachable" },
                { "label": "X11 connection", "status": "warn", "message": "no top-level windows" }
            ]
        }));
        assert_eq!(
            healthy.version.as_deref(),
            Some("cua-driver 0.31.0 (x86_64-linux)")
        );
        assert!(healthy.unavailable_reason.is_none());
        assert_eq!(healthy.degraded.len(), 1);
        assert!(healthy.degraded[0].contains("X11 connection"));

        let no_display = parse_doctor(&json!({
            "ok": false,
            "probes": [{ "label": "display server", "status": "fail", "message": "no display" }]
        }));
        assert_eq!(
            no_display.unavailable_reason,
            Some(ComputerUnavailableReason::NoDesktopSession)
        );

        let no_bus = parse_doctor(&json!({
            "ok": true,
            "probes": [{ "label": "AT-SPI", "status": "fail", "message": "not reachable" }]
        }));
        assert_eq!(
            no_bus.unavailable_reason,
            Some(ComputerUnavailableReason::AccessibilityBridgeMissing)
        );
    }

    #[test]
    fn applications_parse_a_list_and_a_single_document() {
        let list = parse_applications(&json!({
            "apps": [
                { "app_id": "com.apple.mail", "display_name": "Mail", "running": true,
                  "windows": [{ "window_id": "w1", "title": "Inbox", "frontmost": true }] },
                { "bundle_id": "com.apple.safari", "name": "Safari" }
            ]
        }));
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].windows.len(), 1);
        assert!(list[0].windows[0].frontmost);
        assert!(list[0].running);
        assert_eq!(list[1].app_id, "com.apple.safari");

        let single = parse_applications(&json!({ "app_id": "notes", "name": "Notes" }));
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].display_name, "Notes");
    }

    #[test]
    fn secure_elements_never_carry_a_value() {
        let elements = parse_elements(&json!({
            "elements": [
                { "index": 0, "role": "AXSecureTextField", "name": "Password", "value": "hunter2" },
                { "index": 1, "role": "AXTextField", "name": "User", "value": "ada" }
            ]
        }));
        assert!(elements[0].secure);
        assert!(elements[0].value.is_none());
        assert!(!elements[1].secure);
        assert_eq!(elements[1].value.as_deref(), Some("ada"));
    }

    #[test]
    fn an_empty_tree_without_a_degradation_reason_is_an_error() {
        let request = EngineStateRequest {
            app_id: "notes".to_string(),
            window_id: None,
            max_elements: 10,
            extended: false,
            screenshot: false,
        };
        let error = parse_app_state(&json!({ "elements": [] }), &request).unwrap_err();
        assert_eq!(error.code, codes::A11Y_MISSING);
        // With a reason it is a degraded observation instead.
        let state = parse_app_state(
            &json!({ "elements": [], "degraded": true, "degraded_reason": "a11y bus down" }),
            &request,
        )
        .unwrap();
        assert!(state.degraded);
        assert_eq!(state.degraded_reason.as_deref(), Some("a11y bus down"));
    }

    #[test]
    fn action_results_default_to_unverified() {
        let result = parse_action_result(&json!({ "message": "sent" }));
        assert!(!result.asserted);
        assert_eq!(
            result.unverified_reason,
            Some(ComputerUnverifiedReason::MissingMetadata)
        );
        let asserted =
            parse_action_result(&json!({ "verified": true, "cursor": { "x": 1, "y": 2 } }));
        assert!(asserted.asserted);
        assert_eq!(asserted.cursor, Some((1.0, 2.0)));
        let accessibility =
            parse_action_result(&json!({ "unverified_reason": "accessibility action" }));
        assert_eq!(
            accessibility.unverified_reason,
            Some(ComputerUnverifiedReason::AccessibilityActionUnasserted)
        );
    }

    #[test]
    fn screenshots_parse_and_keep_their_scale() {
        let screenshot = parse_screenshot(&json!({
            "screenshot": { "data": "QUJD", "format": "jpeg", "width": 1280, "height": 800, "vision_scale": 0.85 }
        }))
        .unwrap();
        assert_eq!(screenshot.mime_type, "image/jpeg");
        assert_eq!(screenshot.width, 1280);
        assert_eq!(screenshot.scale, 0.85);
        assert!(parse_screenshot(&json!({ "screenshot": { "data": "" } })).is_none());
        assert!(parse_screenshot(&json!({})).is_none());
    }

    use vibex_core::ComputerUnavailableReason;

    #[test]
    fn permission_probes_map_onto_the_shared_report() {
        let macos = parse_permissions(
            &json!({ "accessibility": true, "screen_recording": "restart_required" }),
            ComputerPlatform::Macos,
        );
        assert_eq!(macos.accessibility, ComputerPermissionState::Granted);
        assert_eq!(
            macos.screen_recording,
            ComputerPermissionState::RestartRequired
        );
        assert_eq!(
            macos.blocking_reason(),
            Some(ComputerUnavailableReason::PermissionRestartRequired)
        );
        // Linux has no per-application grant ceremony.
        let linux = parse_permissions(&json!({}), ComputerPlatform::LinuxX11);
        assert_eq!(linux.accessibility, ComputerPermissionState::NotRequired);
        assert_eq!(linux.blocking_reason(), None);
    }

    #[test]
    fn platform_detection_reads_the_session_environment() {
        // The unit test cannot control the real environment safely, so it pins
        // the classification rule instead: the compile target decides macOS
        // and Windows, and Linux is decided by XDG_SESSION_TYPE / WAYLAND_DISPLAY
        // before DISPLAY.
        let detected = detect_platform();
        if cfg!(target_os = "macos") {
            assert_eq!(detected, ComputerPlatform::Macos);
        } else if cfg!(target_os = "windows") {
            assert_eq!(detected, ComputerPlatform::Windows);
        }
    }

    #[test]
    fn digests_are_stable_and_content_sensitive() {
        let element = EngineElement {
            index: 0,
            role: "button".to_string(),
            name: "Save".to_string(),
            value: None,
            editable: false,
            secure: false,
            disabled: false,
            bounds: None,
        };
        let first = digest_elements(std::slice::from_ref(&element));
        assert_eq!(first, digest_elements(std::slice::from_ref(&element)));
        let mut changed = element.clone();
        changed.name = "Delete".to_string();
        assert_ne!(first, digest_elements(&[changed]));
    }

    /// The Phase 0 check: does this crate's view of a real driver match?
    ///
    /// Ignored by default because it needs an installed engine and a desktop
    /// session; run it with `--ignored` on a machine that has both.
    #[tokio::test]
    #[ignore = "requires the desktop driver and a desktop session"]
    async fn a_real_driver_answers_this_crates_probe() {
        let driver = CuaDriverCli::discover().expect("the driver is installed on this machine");
        let probe = driver
            .probe()
            .await
            .expect("the driver answers its own probe");
        assert!(
            probe.engine.is_some(),
            "the driver reports which binary answered"
        );
        assert!(
            probe.tool_surface.is_some(),
            "the tool listing parses; a real driver prints `name: description` lines"
        );
        let surface = probe.tool_surface.unwrap();
        assert!(surface.contains("list_apps"), "{surface}");
        // The doctor's own vocabulary is what the settings page shows.
        for entry in &probe.degraded {
            assert!(!entry.is_empty());
        }
    }

    /// The other half of the Phase 0 check: a tool call reaches the desktop.
    ///
    /// Ignored by default; run with `--ignored` where the engine is installed.
    /// The daemon is started by this call and dies with the process.
    #[tokio::test]
    #[ignore = "requires the desktop driver and a desktop session"]
    async fn a_real_driver_lists_applications() {
        let driver = CuaDriverCli::discover().expect("the driver is installed on this machine");
        let apps = driver.list_apps().await.expect("list_apps answers");
        assert!(
            !apps.is_empty(),
            "a running desktop reports at least one application"
        );
        assert!(
            apps.iter().all(|app| !app.display_name.is_empty()),
            "every application carries a name the model can address"
        );
    }

    /// The whole read path against a real engine: the directory resolves a pid
    /// and an integer window id, and the observation comes back with the
    /// element handles the action tools address.
    ///
    /// Read-only on purpose — it observes, and never clicks.
    #[tokio::test]
    #[ignore = "requires the desktop driver and a desktop session"]
    async fn a_real_driver_observes_an_open_window() {
        let driver = CuaDriverCli::discover().expect("the driver is installed on this machine");
        let apps = driver.list_apps().await.expect("list_apps answers");
        let Some(app) = apps
            .iter()
            .find(|app| !app.windows.is_empty() && app.pid.is_some())
        else {
            // Without a visible top-level window there is nothing to observe;
            // on Wayland that is the missing CUA_DRIVER_RS_ENABLE_WAYLAND=1.
            eprintln!("no application with a top-level window is visible on this session");
            return;
        };
        let state = driver
            .get_app_state(EngineStateRequest {
                app_id: app.app_id.clone(),
                window_id: None,
                max_elements: 50,
                extended: false,
                screenshot: false,
            })
            .await
            .expect("the corrected arguments are accepted by the real driver");
        assert!(
            !state.tree_digest.is_empty(),
            "an observation carries a digest"
        );
        assert!(
            state.window_id.is_some(),
            "the driver reports which window it walked"
        );
    }

    #[test]
    fn discovery_is_read_only_and_respects_the_override() {
        let temporary = tempfile::tempdir().unwrap();
        let script = temporary.path().join("cua-driver");
        std::fs::write(&script, "#!/bin/sh\necho '{}'\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // SAFETY: the test process sets and restores one environment variable
        // around a single-threaded section; no other test reads it.
        let previous = std::env::var_os(DRIVER_PATH_ENV);
        unsafe { std::env::set_var(DRIVER_PATH_ENV, &script) };
        let discovered = CuaDriverCli::discover().expect("the override should be found");
        assert_eq!(discovered.executable(), script.as_path());
        match previous {
            Some(value) => unsafe { std::env::set_var(DRIVER_PATH_ENV, value) },
            None => unsafe { std::env::remove_var(DRIVER_PATH_ENV) },
        }
    }

    /// The driver is a host binary: an AppImage mount must not reach it.
    ///
    /// A driver launched with the bundle's `LD_LIBRARY_PATH` loads the mount's
    /// `libglib`/`libdbus` against the host's D-Bus session, and the symbol
    /// mismatch stops it before `org.a11y.Bus` — reported as
    /// `AccessibilityBridgeMissing` for a driver that is installed and runs.
    #[cfg(target_os = "linux")]
    #[test]
    fn driver_invocations_do_not_inherit_the_appimage_mount() {
        let _guard = environment_lock();
        let (_temporary, driver) = fake_driver("{}", "", 0);
        // SAFETY: the test sets and restores these variables around one
        // command build, under the lock that serializes such tests.
        let previous_app_dir = std::env::var_os("APPDIR");
        let previous_library_path = std::env::var_os("LD_LIBRARY_PATH");
        unsafe {
            std::env::set_var("APPDIR", "/tmp/.mount_vibex-test");
            std::env::set_var(
                "LD_LIBRARY_PATH",
                "/tmp/.mount_vibex-test/usr/lib:/opt/host/lib",
            );
        }

        let command = driver.command();

        match previous_app_dir {
            Some(value) => unsafe { std::env::set_var("APPDIR", value) },
            None => unsafe { std::env::remove_var("APPDIR") },
        }
        match previous_library_path {
            Some(value) => unsafe { std::env::set_var("LD_LIBRARY_PATH", value) },
            None => unsafe { std::env::remove_var("LD_LIBRARY_PATH") },
        }

        let overrides = command
            .as_std()
            .get_envs()
            .map(|(key, value)| (key.to_os_string(), value.map(std::ffi::OsStr::to_os_string)))
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(
            overrides.get(std::ffi::OsStr::new("APPDIR")),
            Some(&None),
            "the launcher marker must not reach the driver"
        );
        assert_eq!(
            overrides.get(std::ffi::OsStr::new("LD_LIBRARY_PATH")),
            Some(&Some(std::ffi::OsString::from("/opt/host/lib"))),
            "only host library paths may reach the driver"
        );
    }

    /// An explicit `with_env` value is applied after sanitation, so the
    /// Wayland opt-in the runtime passes through still arrives.
    #[cfg(target_os = "linux")]
    #[test]
    fn explicit_environment_overrides_survive_sanitation() {
        let (_temporary, driver) = fake_driver("{}", "", 0);
        let driver = driver.with_env("VIBEX_DRIVER_TEST_FLAG", "1");

        let command = driver.command();

        assert_eq!(
            command
                .as_std()
                .get_envs()
                .find(|(key, _)| *key == std::ffi::OsStr::new("VIBEX_DRIVER_TEST_FLAG"))
                .map(|(_, value)| value.map(std::ffi::OsStr::to_os_string)),
            Some(Some(std::ffi::OsString::from("1")))
        );
    }

    /// Serializes the tests that set process-wide environment variables.
    #[cfg(target_os = "linux")]
    fn environment_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Runs one fake driver: a script that prints `stdout` and/or `stderr`
    /// and exits with `code`.
    #[cfg(unix)]
    fn fake_driver(stdout: &str, stderr: &str, code: i32) -> (tempfile::TempDir, CuaDriverCli) {
        fake_script_driver(format!(
            "#!/bin/sh\ncat >/dev/null\nprintf '%s' '{}'\nprintf '%s' '{}' >&2\nexit {code}\n",
            stdout.replace('\'', "'\\''"),
            stderr.replace('\'', "'\\''")
        ))
    }

    /// Runs an arbitrary fake driver script, for the fakes that have to answer
    /// more than one subcommand.
    #[cfg(unix)]
    fn fake_script_driver(body: String) -> (tempfile::TempDir, CuaDriverCli) {
        use std::os::unix::fs::PermissionsExt;
        let temporary = tempfile::tempdir().unwrap();
        let script = temporary.path().join("cua-driver");
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A script written while another test thread forks can fail `exec`
        // with ETXTBSY for a moment; wait until the kernel will run it.
        for _ in 0..100 {
            let runnable = std::process::Command::new(&script)
                .arg("--wait-for-exec")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok();
            if runnable {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        (temporary, CuaDriverCli::new(&script))
    }

    #[cfg(unix)]
    async fn call_fake(driver: &CuaDriverCli) -> ComputerError {
        driver
            .invoke_with_timeout("get_window_state", &json!({}), 5_000)
            .await
            .expect_err("the fake driver fails")
    }

    #[test]
    fn refusals_are_read_through_both_of_the_engines_envelopes() {
        // The envelope the engine uses for an argument it does not know.
        let refusal = parse_driver_refusal(
            r#"{"refusal":{"code":"invalid_arguments","message":"unknown argument app"},"status":"refused"}"#,
            "",
        )
        .unwrap();
        assert_eq!(refusal.code, "invalid_arguments");
        assert_eq!(refusal.message, "unknown argument app");
        // The bare document it uses for a capability problem, with the
        // escalation it recommends.
        let capability = parse_driver_refusal(
            r#"{"code":"background_unavailable","detail":"no focus-free backend","escalation":{"reason":"retry with delivery_mode:\"foreground\"."},"suggestion":"Retry."}"#,
            "",
        )
        .unwrap();
        assert_eq!(capability.code, "background_unavailable");
        assert_eq!(capability.message, "no focus-free backend");
        assert!(capability.hint.unwrap().contains("foreground"));
        // A plain-text answer is still a reason.
        let text = parse_driver_refusal("No windows found for pid 42.", "").unwrap();
        assert_eq!(text.message, "No windows found for pid 42.");
        assert!(parse_driver_refusal("", "   ").is_none());
    }

    /// The regression this whole module exists for: a rejected call must reach
    /// the model as the engine's own reason, not as "the helper failed".
    #[cfg(unix)]
    #[tokio::test]
    async fn a_rejected_call_keeps_the_engines_own_reason() {
        let (_temporary, driver) = fake_driver(
            r#"{"refusal":{"code":"invalid_arguments","message":"get_window_state: unknown argument app"},"status":"refused"}"#,
            "",
            1,
        );
        let error = call_fake(&driver).await;
        assert_eq!(error.code, codes::DRIVER_REFUSED);
        assert!(
            error.message.contains("unknown argument app"),
            "the engine's message survives: {}",
            error.message
        );
        assert!(
            error
                .diagnostics
                .iter()
                .any(|(key, value)| key == "driver_code" && value == "invalid_arguments")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_unavailable_background_delivery_is_an_escalation_not_a_defect() {
        let (_temporary, driver) = fake_driver(
            r#"{"code":"background_unavailable","detail":"no focus-free input backend","escalation":{"reason":"retry with delivery_mode:\"foreground\"."}}"#,
            "",
            1,
        );
        let error = call_fake(&driver).await;
        assert_eq!(error.code, codes::BACKGROUND_UNAVAILABLE);
        assert!(error.is_approval_required() || !error.is_unavailable_here());
        assert!(
            error
                .recovery_hint
                .as_deref()
                .is_some_and(|hint| hint.contains("foreground"))
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_daemon_that_is_not_up_is_started_rather_than_reported() {
        let (_temporary, driver) = fake_driver(
            "",
            "Cua Driver daemon is not running on /tmp/cua.sock.\nStart it first with: cua-driver serve",
            1,
        );
        let error = call_fake(&driver).await;
        assert_eq!(error.code, "computer_driver_daemon_missing");
    }

    #[test]
    fn the_directory_carries_pids_windows_and_launchers() {
        let directory = parse_directory(&json!({
            "apps": [
                {
                    "name": "kitty", "bundle_id": "kitty", "pid": 2820229,
                    "launch_path": "kitty",
                    "windows": [
                        { "window_id": 94587431445600u64, "is_on_screen": false },
                        { "window_id": 94587430045600u64, "is_on_screen": true }
                    ]
                },
                { "name": "installed-but-not-running", "bundle_id": "idle", "pid": 0, "windows": [] }
            ]
        }));
        assert_eq!(directory.len(), 2);
        assert_eq!(directory[0].id, "kitty");
        assert_eq!(directory[0].pid, Some(2820229));
        assert_eq!(directory[0].launch_path.as_deref(), Some("kitty"));
        assert_eq!(directory[0].windows.len(), 2);
        // The integer window id survives the round trip; the string form this
        // crate hands a model is derived from it.
        assert_eq!(directory[0].windows[1].id, 94587430045600);
        assert!(directory[1].windows.is_empty());
    }

    #[test]
    fn the_instance_that_owns_the_named_window_wins() {
        let first = DirectoryApp {
            id: "kitty".to_string(),
            name: "kitty".to_string(),
            pid: Some(1),
            launch_path: None,
            windows: vec![DirectoryWindow {
                id: 10,
                on_screen: false,
            }],
        };
        let second = DirectoryApp {
            id: "kitty".to_string(),
            name: "kitty".to_string(),
            pid: Some(2),
            launch_path: None,
            windows: vec![DirectoryWindow {
                id: 20,
                on_screen: true,
            }],
        };
        let candidates = vec![&first, &second];
        // The named window decides between two instances of one application.
        assert_eq!(
            select_directory_app(&candidates, Some(10)).map(|app| app.pid),
            Some(Some(1))
        );
        assert_eq!(
            select_directory_app(&candidates, Some(20)).map(|app| app.pid),
            Some(Some(2))
        );
        // Without one, the window that is on screen is the better target.
        assert_eq!(
            select_directory_app(&candidates, None).map(|app| app.pid),
            Some(Some(2))
        );
        // An application with no window is still a target for a launch or a
        // kill, as long as it has a live process.
        let headless = DirectoryApp {
            id: "headless".to_string(),
            name: "headless".to_string(),
            pid: Some(3),
            launch_path: None,
            windows: Vec::new(),
        };
        assert_eq!(
            select_directory_app(&[&headless], None).map(|app| app.pid),
            Some(Some(3))
        );
        assert!(select_directory_app(&[], None).is_none());
    }

    #[test]
    fn element_handles_are_read_per_index() {
        let tokens = element_tokens(&json!({
            "elements": [
                { "element_index": 0, "role": "window", "element_token": "s00000001:0" },
                { "element_index": 4, "role": "push button", "element_token": "s00000001:4" },
                { "element_index": 5, "role": "label" }
            ]
        }));
        assert_eq!(tokens.get(&0).map(String::as_str), Some("s00000001:0"));
        assert_eq!(tokens.get(&4).map(String::as_str), Some("s00000001:4"));
        assert!(!tokens.contains_key(&5), "no handle means no handle");
        assert!(element_tokens(&json!({})).is_empty());
    }

    #[test]
    fn scroll_deltas_become_a_direction_and_a_step_count() {
        assert_eq!(scroll_direction(0.0, 3.0), ("down", 3));
        assert_eq!(scroll_direction(0.0, -3.0), ("up", 3));
        assert_eq!(scroll_direction(2.0, 0.0), ("right", 2));
        assert_eq!(scroll_direction(-2.0, 0.0), ("left", 2));
        // The dominant axis is the gesture, and the count stays inside the
        // range the engine accepts.
        assert_eq!(scroll_direction(1.0, 5.0), ("down", 5));
        assert_eq!(scroll_direction(0.0, -400.0), ("up", 50));
        assert_eq!(scroll_direction(0.0, 0.2), ("down", 1));
        assert_eq!(scroll_direction(0.0, 0.0), ("down", 1));
    }

    #[test]
    fn screenshots_parse_from_the_drivers_flat_fields() {
        let screenshot = parse_screenshot(&json!({
            "screenshot_png_b64": "QUJD",
            "screenshot_mime_type": "image/png",
            "screenshot_width": 954,
            "screenshot_height": 1040,
            "frame_scale": 4.8
        }))
        .unwrap();
        assert_eq!(screenshot.base64, "QUJD");
        assert_eq!(screenshot.mime_type, "image/png");
        assert_eq!(screenshot.width, 954);
        assert_eq!(screenshot.height, 1040);
        assert_eq!(screenshot.scale, 4.8);
        assert!(parse_screenshot(&json!({ "screenshot_png_b64": "" })).is_none());
        assert!(parse_screenshot(&json!({})).is_none());
    }

    /// The measurement the automatic Wayland opt-in acts on.
    #[test]
    fn the_wayland_measurement_asks_for_the_opt_in_only_when_it_helps() {
        // A session whose windows appear only with the backend.
        assert!(
            WaylandWindowDetection {
                configured_windows: 0,
                wayland_windows: 2,
                backend_available: true,
            }
            .wants_opt_in()
        );
        // The same windows either way: nothing to turn on.
        assert!(
            !WaylandWindowDetection {
                configured_windows: 3,
                wayland_windows: 3,
                backend_available: true,
            }
            .wants_opt_in()
        );
        // A compositor without the protocol will never offer them.
        assert!(
            !WaylandWindowDetection {
                configured_windows: 0,
                wayland_windows: 0,
                backend_available: false,
            }
            .wants_opt_in()
        );
        // Nothing measured at all is not evidence.
        assert!(!WaylandWindowDetection::default().wants_opt_in());
        assert!(!WaylandWindowDetection::default().is_measured());
    }

    /// The launcher command is the thing this engine resolves, so the one the
    /// directory reported is the one that has to be round-tripped.
    #[cfg(unix)]
    #[tokio::test]
    async fn launch_round_trips_the_launcher_command_the_directory_reported() {
        let temporary = tempfile::tempdir().unwrap();
        let calls = temporary.path().join("calls");
        let body = "#!/bin/sh\n\
                    case \"$1\" in\n\
                    call)\n\
                      shift\n\
                      printf '%s\\n' \"$*\" >> \"$CALLS\"\n\
                      case \"$1\" in\n\
                      list_apps) printf '%s' '{\"apps\":[{\"name\":\"WeChat\",\"bundle_id\":\"wechat-universal\",\"pid\":0,\"launch_path\":\"wechat-universal-start\"}]}';;\n\
                      launch_app) printf '%s' '{\"name\":\"WeChat\",\"pid\":7777}';;\n\
                      esac\n\
                      exit 0;;\n\
                    esac\n\
                    exit 0\n"
            .to_string();
        let (_script, driver) = fake_script_driver(body);
        let driver = driver.with_env("CALLS", calls.display().to_string());

        let apps = driver.list_apps().await.unwrap();
        assert_eq!(apps.len(), 1);
        assert!(!apps[0].running, "the directory says it is not running yet");
        let launched = driver.launch_app("wechat-universal").await.unwrap();
        assert_eq!(
            launched.pid,
            Some(7777),
            "the pid the engine reported survives, which is what makes a launch verifiable"
        );

        let recorded = std::fs::read_to_string(&calls).unwrap();
        assert!(
            recorded.contains("launch_app {\"launch_path\":\"wechat-universal-start\"}"),
            "the launch carries the launcher command, not the app id: {recorded}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_wayland_probe_reads_windows_and_the_compositor_check() {
        let (_temporary, driver) = fake_driver(
            r#"{"windows":[{"window_id":94587430045600},{"window_id":7},{"title":"no id"}]}"#,
            "",
            0,
        );
        assert_eq!(driver.window_ids().await.unwrap(), vec![94587430045600, 7]);
        let (_temporary, driver) = fake_driver(
            r#"{"overall":"ok","checks":[{"name":"session_active","status":"pass"},{"name":"wayland_backend","status":"pass"},{"name":"screen_capture_capability","status":"fail"}]}"#,
            "",
            0,
        );
        assert!(driver.wayland_backend_available().await.unwrap());
        let (_temporary, driver) = fake_driver(
            r#"{"overall":"ok","checks":[{"name":"wayland_backend","status":"skip"}]}"#,
            "",
            0,
        );
        assert!(!driver.wayland_backend_available().await.unwrap());
        let (_temporary, driver) = fake_driver(r#"{"windows":[]}"#, "", 0);
        assert!(driver.window_ids().await.unwrap().is_empty());
    }

    /// A daemon outlives the helper that started it, so a stale one has to be
    /// stopped when the backend setting changed — otherwise the setting is
    /// silently ignored at the next start.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_daemon_with_the_wrong_backend_is_stopped_and_a_matching_one_is_kept() {
        let stopped = |temporary: &tempfile::TempDir| temporary.path().join("stopped");
        let script = |temporary: &tempfile::TempDir| {
            format!(
                "#!/bin/sh\n\
                 case \"$1\" in\n\
                 status) echo 'Cua Driver daemon is running'; exit 0;;\n\
                 stop) echo stopped >> '{}'; exit 0;;\n\
                 call) printf '%s' \"$HEALTH\"; exit 0;;\n\
                 esac\n\
                 exit 0\n",
                stopped(temporary).display()
            )
        };

        // A daemon without the backend, while the backend is wanted: stopped.
        let temporary = tempfile::tempdir().unwrap();
        let (_script_dir, driver) = fake_script_driver(script(&temporary));
        let driver = driver.with_env(
            "HEALTH",
            r#"{"checks":[{"name":"wayland_backend","status":"skip"}]}"#,
        );
        assert!(
            driver
                .align_daemon_wayland_backend_on(true, ComputerPlatform::LinuxWayland)
                .await
                .unwrap()
        );
        assert!(stopped(&temporary).exists(), "the stale daemon was stopped");

        // A daemon that already has it: left alone.
        let temporary = tempfile::tempdir().unwrap();
        let (_script_dir, driver) = fake_script_driver(script(&temporary));
        let driver = driver.with_env(
            "HEALTH",
            r#"{"checks":[{"name":"wayland_backend","status":"pass"}]}"#,
        );
        assert!(
            !driver
                .align_daemon_wayland_backend_on(true, ComputerPlatform::LinuxWayland)
                .await
                .unwrap()
        );
        assert!(!stopped(&temporary).exists());

        // A reader who turned it off gets the same treatment in reverse.
        assert!(
            driver
                .align_daemon_wayland_backend_on(false, ComputerPlatform::LinuxWayland)
                .await
                .unwrap()
        );
        assert!(stopped(&temporary).exists());

        // Off Wayland nothing is touched, whatever the daemon reports.
        let temporary = tempfile::tempdir().unwrap();
        let (_script_dir, driver) = fake_script_driver(script(&temporary));
        let driver = driver.with_env(
            "HEALTH",
            r#"{"checks":[{"name":"wayland_backend","status":"pass"}]}"#,
        );
        assert!(
            !driver
                .align_daemon_wayland_backend_on(true, ComputerPlatform::LinuxX11)
                .await
                .unwrap()
        );
        assert!(!stopped(&temporary).exists());
    }

    /// The engine exits non-zero for a partial answer — a capture it could not
    /// attribute to the window — and that is not a broken channel.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_partial_answer_survives_a_non_zero_exit() {
        let payload = r#"{"window_id":94587431445600,"screenshot_error":{"code":"surface_identity_unproven","reason":"Wayland capture cannot prove pixels belong to that window"}}"#;
        let (_temporary, driver) = fake_driver(payload, "", 1);
        // The strict call treats it as the engine's rejection...
        let strict = driver
            .invoke_with_timeout("get_window_state", &json!({}), 5_000)
            .await
            .expect_err("a strict caller sees a failure");
        assert_eq!(strict.code, codes::DRIVER_REFUSED);
        // ...and the tolerant one reads the document the engine printed.
        let partial = driver
            .invoke_allowing_partial("get_window_state", &json!({}), 5_000)
            .await
            .expect("a partial answer is an answer");
        assert!(partial.get("screenshot_error").is_some());
        assert!(is_partial_answer(&partial));
        assert!(!is_partial_answer(&json!({
            "refusal": { "code": "invalid_arguments", "message": "unknown argument app" }
        })));
        assert!(!is_partial_answer(
            &json!({ "code": "background_unavailable" })
        ));
    }

    /// A window the engine keeps no snapshot for is not a stale reference: this
    /// adapter observed immediately before the action, so "observe again" would
    /// be a loop with no exit.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_window_the_engine_keeps_no_snapshot_for_is_not_a_stale_reference() {
        let (_temporary, driver) = fake_driver(
            r#"{"current_snapshots":[],"refusal":{"code":"stale_element_token","message":"element_token is stale; call get_window_state again to refresh; pid 51315 has no current snapshot"},"status":"refused"}"#,
            "",
            1,
        );
        let error = call_fake(&driver).await;
        assert_eq!(error.code, codes::ELEMENT_NOT_ADDRESSABLE);
        assert!(
            !error.is_stale_state(),
            "an element the engine will not address is not something to re-observe"
        );
        assert!(
            error.message.contains("no actionable snapshot"),
            "{}",
            error.message
        );
    }

    #[tokio::test]
    async fn an_element_without_a_handle_says_which_kind_of_missing_it_is() {
        // A window the engine could not prove: no handles at all.
        let driver = CuaDriverCli::new("/nonexistent-cua-driver");
        let error = driver
            .required_token("kitty", Some("94587429338640"), 0)
            .await
            .expect_err("there is no handle to hand out");
        assert_eq!(error.code, codes::ELEMENT_NOT_ADDRESSABLE);
        assert!(!error.is_stale_state());
        assert!(
            error.message.contains("could not prove"),
            "{}",
            error.message
        );

        // A proven window whose tree simply does not contain that index.
        driver
            .remember_tokens(
                "kitty",
                Some("w1"),
                &json!({
                    "window_id": "w1",
                    "elements": [{ "element_index": 0, "element_token": "s00000001:0" }]
                }),
            )
            .await;
        let error = driver
            .required_token("kitty", Some("w1"), 9)
            .await
            .expect_err("element 9 is not in the tree");
        assert!(
            error.message.contains("no handle for element 9"),
            "{}",
            error.message
        );
        assert_eq!(
            driver.required_token("kitty", Some("w1"), 0).await.unwrap(),
            "s00000001:0"
        );
    }

    #[test]
    fn a_missing_screenshot_degrades_the_observation_out_loud() {
        let request = EngineStateRequest {
            app_id: "kitty".to_string(),
            window_id: None,
            max_elements: 10,
            extended: false,
            screenshot: true,
        };
        let state = parse_app_state(
            &json!({
                "window_id": 94587431445600u64,
                "elements": [{ "element_index": 0, "role": "window", "label": "kitty" }],
                "screenshot_error": {
                    "code": "surface_identity_unproven",
                    "reason": "Wayland capture cannot prove pixels belong to that window"
                }
            }),
            &request,
        )
        .unwrap();
        assert!(state.screenshot.is_none());
        assert!(state.degraded, "an unverifiable picture is a degradation");
        assert!(
            state
                .degraded_reason
                .as_deref()
                .is_some_and(|reason| reason.contains("screenshot unavailable")
                    && reason.contains("Wayland capture")),
            "{:?}",
            state.degraded_reason
        );
        // A screenshot that was not asked for is not a degradation.
        let not_asked = parse_app_state(
            &json!({
                "elements": [{ "element_index": 0, "role": "window" }],
                "screenshot_error": { "code": "surface_identity_unproven" }
            }),
            &EngineStateRequest {
                screenshot: false,
                ..request
            },
        )
        .unwrap();
        assert!(!not_asked.degraded);
    }

    /// Whether a pid names a process that is still running. A zombie is not:
    /// it holds no memory and is only waiting to be reaped.
    #[cfg(target_os = "linux")]
    fn process_is_running(pid: u32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|stat| {
                stat.rsplit_once(')')
                    .map(|(_, rest)| rest.trim_start().starts_with('Z'))
            })
            .is_some_and(|zombie| !zombie)
    }

    /// The front binary of the real driver runs the release as a child of its
    /// own. A call that times out must not leave that child behind: before
    /// calls ran in their own process group, every timed-out capture orphaned
    /// one, and a stuck daemon piled them up.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_call_past_its_deadline_takes_the_whole_invocation_with_it() {
        let temporary = tempfile::tempdir().unwrap();
        let pid_file = temporary.path().join("worker.pid");
        let (_script_dir, driver) = fake_script_driver(format!(
            "#!/bin/sh\n\
             if [ \"$1\" = call ]; then\n\
               sleep 30 &\n\
               echo $! > '{}'\n\
               wait\n\
             fi\n\
             exit 0\n",
            pid_file.display()
        ));
        let error = driver
            .invoke_with_timeout("get_desktop_state", &json!({}), 300)
            .await
            .unwrap_err();
        assert_eq!(error.code, "computer_driver_timeout");
        let worker: u32 = std::fs::read_to_string(&pid_file)
            .expect("the fake driver recorded its worker")
            .trim()
            .parse()
            .unwrap();
        let mut running = process_is_running(worker);
        for _ in 0..100 {
            if !running {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            running = process_is_running(worker);
        }
        assert!(
            !running,
            "the timed-out call's worker {worker} was left running"
        );
    }

    /// A fake driver whose daemon is a real child process: `serve` runs until
    /// `stop` removes its marker, and `status` reports whether it is up.
    #[cfg(unix)]
    fn fake_daemon_driver() -> (tempfile::TempDir, tempfile::TempDir, CuaDriverCli) {
        let state = tempfile::tempdir().unwrap();
        let marker = state.path().join("running");
        let (script_dir, driver) = fake_script_driver(format!(
            "#!/bin/sh\n\
             case \"$1\" in\n\
             status) if [ -f '{marker}' ]; then echo 'Cua Driver daemon is running'; \
             else echo 'Cua Driver daemon is not running'; fi; exit 0;;\n\
             serve) touch '{marker}'; while [ -f '{marker}' ]; do sleep 0.05; done; exit 0;;\n\
             stop) rm -f '{marker}'; echo stopped; exit 0;;\n\
             esac\n\
             exit 0\n",
            marker = marker.display()
        ));
        (state, script_dir, driver)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_idle_release_stops_the_daemon_this_client_started_and_forgets_its_handles() {
        let (_state, _script_dir, driver) = fake_daemon_driver();
        driver.tokens.lock().await.push(TokenSnapshot {
            app_id: "notes".to_string(),
            window_key: None,
            tokens: std::collections::HashMap::from([(0, "token-0".to_string())]),
        });
        assert_eq!(
            driver.required_token("notes", None, 0).await.unwrap(),
            "token-0"
        );
        assert!(
            !driver.release_idle_daemon().await,
            "no daemon was started, so there is nothing to stop"
        );

        driver.ensure_daemon().await.unwrap();
        assert!(driver.daemon_is_running().await);
        assert!(driver.release_idle_daemon().await);
        assert!(!driver.daemon_is_running().await);
        assert!(
            driver.daemon.lock().await.is_none(),
            "the stopped child is no longer held"
        );

        // The handles died with the daemon. Observing again is the fix, so the
        // refusal must say so rather than call the window unprovable.
        let error = driver.required_token("notes", None, 0).await.unwrap_err();
        assert_eq!(error.code, codes::STALE_REFERENCE);
        assert!(!driver.release_idle_daemon().await);

        // The next call starts a daemon again, and it is this client's to stop.
        driver.ensure_daemon().await.unwrap();
        assert!(driver.daemon_is_running().await);
        assert!(driver.release_idle_daemon().await);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_idle_release_leaves_a_daemon_someone_else_started() {
        let (state, _script_dir, driver) = fake_daemon_driver();
        // A daemon already listening when the first call came is reused, so
        // `ensure_daemon` starts nothing and the release has nothing of its own.
        std::fs::write(state.path().join("running"), b"").unwrap();
        driver.ensure_daemon().await.unwrap();
        assert!(!driver.release_idle_daemon().await);
        assert!(
            driver.daemon_is_running().await,
            "a daemon this client did not start keeps running"
        );
    }

    #[test]
    fn windows_from_list_windows_merge_by_pid_when_list_apps_leaves_windows_empty() {
        let list_apps_reply = json!({
            "apps": [
                {
                    "name": "微信",
                    "bundle_id": r"C:\Program Files\Tencent\Weixin\Weixin.exe",
                    "launch_path": r"C:\Program Files\Tencent\Weixin\Weixin.exe",
                    "pid": 22576,
                    "running": true,
                    "windows": []
                },
                {
                    "name": "微信",
                    "bundle_id": r"C:\Program Files\Tencent\Weixin\Weixin.exe",
                    "launch_path": r"C:\Program Files\Tencent\Weixin\Weixin.exe",
                    "pid": 5112,
                    "running": true,
                    "windows": []
                },
                {
                    "name": "Notepad",
                    "bundle_id": r"C:\Windows\system32\notepad.exe",
                    "launch_path": r"C:\Windows\system32\notepad.exe",
                    "pid": 0,
                    "running": false,
                    "windows": []
                }
            ]
        });
        let list_windows_reply = json!({
            "windows": [
                {
                    "app_name": "Weixin.exe",
                    "pid": 5112,
                    "window_id": 594124,
                    "title": "微信",
                    "is_on_screen": true,
                    "minimized": false,
                    "bounds": { "x": 437, "y": 478, "width": 282, "height": 381 }
                },
                {
                    "app_name": "Weixin.exe",
                    "pid": 5112,
                    "window_id": 594124,
                    "title": "微信",
                    "is_on_screen": true,
                    "minimized": false
                }
            ]
        });

        let mut apps = parse_applications(&list_apps_reply);
        let mut directory = parse_directory(&list_apps_reply);
        assert!(needs_window_enrichment(&directory));

        merge_windows_by_pid(&mut apps, &mut directory, &list_windows_reply);
        assert!(!needs_window_enrichment(&directory));

        // The windowless helper process stays empty while the UI process gets
        // its window, so directory selection picks pid 5112 automatically.
        assert!(apps[0].windows.is_empty());
        assert_eq!(apps[1].windows.len(), 1);
        assert_eq!(apps[1].windows[0].window_id, "594124");
        assert_eq!(apps[1].windows[0].title, "微信");
        assert!(apps[2].windows.is_empty());

        let candidates: Vec<&DirectoryApp> = directory
            .iter()
            .filter(|app| directory_app_matches(app, r"C:\Program Files\Tencent\Weixin\Weixin.exe"))
            .collect();
        let selected = select_directory_app(&candidates, None).unwrap();
        assert_eq!(selected.pid, Some(5112));
        assert_eq!(selected.windows.len(), 1);
        assert_eq!(selected.windows[0].id, 594124);
        assert!(selected.windows[0].on_screen);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn list_apps_and_get_app_state_enrich_windows_from_list_windows() {
        let (_script_dir, driver) = fake_script_driver(
            r#"#!/bin/sh
if [ "$1" = call ]; then
  case "$2" in
    list_apps)
      printf '%s\n' '{"apps":[{"name":"微信","bundle_id":"C:\\Program Files\\Tencent\\Weixin\\Weixin.exe","launch_path":"C:\\Program Files\\Tencent\\Weixin\\Weixin.exe","pid":22576,"running":true,"windows":[]},{"name":"微信","bundle_id":"C:\\Program Files\\Tencent\\Weixin\\Weixin.exe","launch_path":"C:\\Program Files\\Tencent\\Weixin\\Weixin.exe","pid":5112,"running":true,"windows":[]}]}'
      exit 0
      ;;
    list_windows)
      printf '%s\n' '{"windows":[{"app_name":"Weixin.exe","pid":5112,"window_id":594124,"title":"微信","is_on_screen":true,"minimized":false,"bounds":{"x":437,"y":478,"width":282,"height":381}}]}'
      exit 0
      ;;
    get_window_state)
      case "$3" in
        *'"pid":5112'*'"window_id":594124'*|*'"window_id":594124'*'"pid":5112'*)
          printf '%s\n' '{"pid":5112,"window_id":594124,"window_title":"微信","elements":[{"element_index":0,"role":"Button","label":"登录","enabled":true,"element_token":"s00000001:0"}]}'
          exit 0
          ;;
        *)
          printf '%s\n' "{\"refusal\":{\"code\":\"wrong_target\",\"message\":\"unexpected params: $3\"}}"
          exit 1
          ;;
      esac
      ;;
  esac
fi
exit 1
"#
            .to_string(),
        );

        let apps = driver.list_apps().await.unwrap();
        assert_eq!(apps.len(), 2);
        assert!(apps[0].windows.is_empty());
        assert_eq!(apps[1].windows.len(), 1);
        assert_eq!(apps[1].windows[0].window_id, "594124");

        let state = driver
            .get_app_state(EngineStateRequest {
                app_id: r"C:\Program Files\Tencent\Weixin\Weixin.exe".to_string(),
                window_id: None,
                max_elements: 20,
                extended: false,
                screenshot: false,
            })
            .await
            .unwrap();
        assert_eq!(state.window_id.as_deref(), Some("594124"));
        assert_eq!(state.window_title.as_deref(), Some("微信"));
        assert_eq!(state.elements.len(), 1);
        assert_eq!(state.elements[0].name, "登录");
    }

    #[test]
    fn version_floor_checks_live_copilot_minimum() {
        assert_eq!(parse_version_triple("0.31.0"), Some((0, 31, 0)));
        assert_eq!(parse_version_triple("cua-driver 0.79.3"), Some((0, 79, 3)));
        assert_eq!(parse_version_triple("v0.80.1-beta.2"), Some((0, 80, 1)));
        assert_eq!(parse_version_triple("not-a-version"), None);

        let old = EngineCapabilities {
            driver_version: Some("0.79.2".to_string()),
            ..EngineCapabilities::default()
        };
        assert!(!old.meets_live_copilot_floor());
        let exact = EngineCapabilities {
            driver_version: Some("0.79.3".to_string()),
            ..EngineCapabilities::default()
        };
        assert!(exact.meets_live_copilot_floor());
    }

    #[test]
    fn parse_driver_update_json_detects_available_and_current_releases() {
        let outdated = parse_driver_update_json(
            r#"{
                "current_version": "0.31.0",
                "latest_version": "0.82.1",
                "update_available": true,
                "release_notes_url": "https://github.com/trycua/cua/releases/tag/cua-driver-rs-v0.82.1",
                "error": null
            }"#,
        )
        .expect("valid outdated update JSON");
        assert!(outdated.update_available);
        assert_eq!(outdated.current_version.as_deref(), Some("0.31.0"));
        assert_eq!(outdated.latest_version.as_deref(), Some("0.82.1"));

        let current = parse_driver_update_json(
            r#"{
                "current_version": "0.82.1",
                "latest_version": "0.82.1",
                "update_available": false,
                "error": null
            }"#,
        )
        .expect("valid up-to-date JSON");
        assert!(!current.update_available);
        assert_eq!(current.latest_version.as_deref(), Some("0.82.1"));

        assert!(
            parse_driver_update_json(r#"{"error": "offline", "latest_version": null}"#).is_none()
        );
        assert!(parse_driver_update_json("not json").is_none());
    }

    #[test]
    fn verify_result_is_conservative_and_never_treats_unknown_as_satisfied() {
        assert_eq!(
            parse_verify_result(&json!({ "status": "satisfied", "detail": "ok" })).outcome,
            EngineVerifyOutcome::Satisfied
        );
        assert_eq!(
            parse_verify_result(&json!({ "status": "unsatisfied" })).outcome,
            EngineVerifyOutcome::Unsatisfied
        );
        assert_eq!(
            parse_verify_result(&json!({ "status": "unknown" })).outcome,
            EngineVerifyOutcome::Unknown
        );
        assert_eq!(
            parse_verify_result(&json!({})).outcome,
            EngineVerifyOutcome::Unknown
        );
    }

    #[test]
    fn hit_test_picks_frontmost_z_index_window_and_smallest_containing_element() {
        let apps = vec![
            ComputerApplication {
                app_id: "back-app".to_string(),
                display_name: "Back".to_string(),
                executable_path: None,
                bundle_id: None,
                running: true,
                pid: Some(100),
                windows: Vec::new(),
            },
            ComputerApplication {
                app_id: "front-app".to_string(),
                display_name: "Front".to_string(),
                executable_path: None,
                bundle_id: None,
                running: true,
                pid: Some(200),
                windows: Vec::new(),
            },
        ];
        let windows = json!({
            "windows": [
                {
                    "pid": 100,
                    "window_id": 10,
                    "title": "Behind",
                    "z_index": 2,
                    "bounds": { "x": 0, "y": 0, "width": 800, "height": 600 }
                },
                {
                    "pid": 200,
                    "window_id": 20,
                    "title": "In Front",
                    "z_index": 7,
                    "bounds": { "x": 100, "y": 100, "width": 500, "height": 400 }
                }
            ]
        });
        let hit = select_window_at_point(&apps, Some(&windows), (250.0, 250.0)).unwrap();
        assert_eq!(hit.pid, Some(200));
        assert_eq!(hit.window_id, "20");

        let elements = vec![
            EngineElement {
                index: 0,
                role: "Group".to_string(),
                name: "Form".to_string(),
                value: None,
                editable: false,
                secure: false,
                disabled: false,
                bounds: Some(ComputerRect {
                    x: 10.0,
                    y: 10.0,
                    width: 400.0,
                    height: 300.0,
                }),
            },
            EngineElement {
                index: 1,
                role: "Button".to_string(),
                name: "Send".to_string(),
                value: None,
                editable: false,
                secure: false,
                disabled: false,
                bounds: Some(ComputerRect {
                    x: 120.0,
                    y: 130.0,
                    width: 80.0,
                    height: 32.0,
                }),
            },
        ];
        // Desktop coordinate (250, 250) translates to window-local (150, 150).
        let picked = hit_test_element(&elements, hit.bounds, (250.0, 250.0)).unwrap();
        assert_eq!(picked.index, 1);
        assert_eq!(picked.name, "Send");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn persistent_mcp_session_reuses_one_process_and_exercises_079_capabilities() {
        let state_dir = tempfile::tempdir().unwrap();
        let spawn_log = state_dir.path().join("mcp_spawns");
        let (_script_dir, driver) = fake_script_driver(format!(
            r#"#!/bin/sh
case "$1" in
  manifest)
    printf '%s\n' '{{"binary_version":"0.79.3","features":{{"wayland_native":true}},"mcp_invocation":{{"args":["mcp","--legacy-mcp"]}},"subcommands":[{{"name":"mcp","args":[{{"name":"--legacy-mcp"}},{{"name":"--direct"}},{{"name":"--socket"}}]}}]}}'
    exit 0
    ;;
  status)
    echo 'Cua Driver daemon is not running'
    exit 0
    ;;
  mcp)
    echo spawn >> '{spawn_log}'
    while IFS= read -r line; do
      id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      case "$line" in
        *'"method":"initialize"'*)
          printf '%s\n' "{{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{{\"protocolVersion\":\"2025-06-18\",\"serverInfo\":{{\"name\":\"cua-driver\",\"version\":\"0.79.3\"}}}}}}"
          ;;
        *'"method":"notifications/initialized"'*)
          ;;
        *'"method":"tools/list"'*)
          printf '%s\n' "{{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{{\"tools\":[{{\"name\":\"get_window_state\",\"inputSchema\":{{\"type\":\"object\",\"properties\":{{\"pid\":{{\"type\":\"integer\"}},\"tree_format\":{{\"type\":\"string\"}},\"since\":{{\"type\":\"string\"}}}}}}}},{{\"name\":\"drag\"}},{{\"name\":\"zoom\"}},{{\"name\":\"move_cursor\"}},{{\"name\":\"set_agent_cursor_enabled\"}},{{\"name\":\"set_agent_cursor_badge\"}},{{\"name\":\"verify_state\"}},{{\"name\":\"run_steps\"}}]}}}}"
          ;;
        *'"name":"list_apps"'*)
          printf '%s\n' "{{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{{\"content\":[],\"structuredContent\":{{\"apps\":[{{\"app_id\":\"mail\",\"name\":\"Mail\",\"pid\":42,\"running\":true,\"windows\":[{{\"window_id\":7,\"title\":\"Inbox\",\"is_on_screen\":true,\"bounds\":{{\"x\":100,\"y\":100,\"width\":600,\"height\":400}}}}]}},{{\"app_id\":\"1password\",\"name\":\"1Password\",\"pid\":99,\"running\":true,\"windows\":[{{\"window_id\":9,\"title\":\"Vault\",\"is_on_screen\":true,\"bounds\":{{\"x\":800,\"y\":100,\"width\":400,\"height\":300}}}}]}}]}}}}}}"
          ;;
        *'"name":"list_windows"'*)
          printf '%s\n' "{{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{{\"content\":[],\"structuredContent\":{{\"windows\":[{{\"pid\":42,\"window_id\":7,\"title\":\"Inbox\",\"z_index\":5,\"bounds\":{{\"x\":100,\"y\":100,\"width\":600,\"height\":400}}}},{{\"pid\":99,\"window_id\":9,\"title\":\"Vault\",\"z_index\":6,\"bounds\":{{\"x\":800,\"y\":100,\"width\":400,\"height\":300}}}}]}}}}}}"
          ;;
        *'"name":"get_window_state"'*)
          case "$line" in
            *'"tree_format":"elements"'*)
              printf '%s\n' "{{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{{\"content\":[],\"structuredContent\":{{\"pid\":42,\"window_id\":7,\"window_title\":\"Inbox\",\"snapshot_id\":\"snap-42\",\"ui_tree_revision\":3,\"elements\":[{{\"element_index\":0,\"role\":\"Button\",\"label\":\"Send\",\"enabled\":true,\"element_token\":\"snap-42:0\",\"frame\":{{\"x\":40,\"y\":40,\"width\":80,\"height\":30}}}},{{\"element_index\":1,\"role\":\"AXSecureTextField\",\"label\":\"API Secret\",\"value\":\"supersecret\",\"enabled\":true,\"element_token\":\"snap-42:1\",\"frame\":{{\"x\":200,\"y\":40,\"width\":160,\"height\":30}}}}]}}}}}}"
              ;;
            *)
              printf '%s\n' "{{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{{\"content\":[],\"structuredContent\":{{\"pid\":42,\"window_id\":7,\"tree_markdown\":\"[0] Button Send\"}}}}}}"
              ;;
          esac
          ;;
        *'"name":"get_desktop_state"'*)
          printf '%s\n' "{{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{{\"content\":[{{\"type\":\"image\",\"data\":\"iVBORw0KGgo=\",\"mimeType\":\"image/png\"}}],\"structuredContent\":{{\"screenshot_width\":320,\"screenshot_height\":180,\"frame_scale\":2.0}}}}}}"
          ;;
        *'"name":"drag"'*)
          printf '%s\n' "{{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{{\"content\":[],\"structuredContent\":{{\"verified\":true,\"detail\":\"dragged\"}}}}}}"
          ;;
        *'"name":"zoom"'*)
          printf '%s\n' "{{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{{\"content\":[{{\"type\":\"image\",\"data\":\"/9j/4AAQ\",\"mimeType\":\"image/jpeg\"}}],\"structuredContent\":{{\"screenshot_width\":240,\"screenshot_height\":120}}}}}}"
          ;;
        *'"name":"get_cursor_position"'*)
          printf '%s\n' "{{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{{\"content\":[],\"structuredContent\":{{\"source\":\"x11\",\"x\":160,\"y\":150}}}}}}"
          ;;
        *'"name":"set_agent_cursor_enabled"'*|*'"name":"set_agent_cursor_badge"'*|*'"name":"move_cursor"'*)
          printf '%s\n' "{{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{{\"content\":[],\"structuredContent\":{{\"ok\":true}}}}}}"
          ;;
        *'"name":"verify_state"'*)
          printf '%s\n' "{{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{{\"content\":[],\"structuredContent\":{{\"status\":\"satisfied\",\"detail\":\"matched\"}}}}}}"
          ;;
      esac
    done
    exit 0
    ;;
esac
exit 1
"#,
            spawn_log = spawn_log.display()
        ));

        // Multiple calls reuse one persistent MCP child process.
        let apps = driver.list_apps().await.unwrap();
        assert_eq!(apps.len(), 2);

        let caps = driver.capabilities().await;
        assert!(caps.meets_live_copilot_floor());
        assert!(caps.persistent_transport);
        assert!(caps.tree_format);
        assert!(caps.diff_observation);
        assert!(caps.drag);
        assert!(caps.zoom_region);
        assert!(caps.agent_cursor);
        assert!(caps.agent_cursor_badge);
        assert!(caps.verify_state);

        // `get_app_state` automatically sends `tree_format: "elements"`.
        let obs = driver
            .observe_diff(EngineDiffRequest {
                app_id: "mail".to_string(),
                window_id: Some("7".to_string()),
                max_elements: 50,
                screenshot: false,
                query: Some("Send".to_string()),
                since: Some("latest".to_string()),
            })
            .await
            .unwrap();
        assert_eq!(obs.snapshot_id.as_deref(), Some("snap-42"));
        assert_eq!(obs.ui_tree_revision, Some(3));
        assert_eq!(obs.state.elements.len(), 2);
        assert_eq!(obs.state.elements[0].name, "Send");
        assert!(obs.state.elements[1].secure);
        assert!(obs.state.elements[1].value.is_none());

        // Screenshot merges MCP `content[type="image"]` bytes cleanly.
        let shot = driver.screenshot(None, None).await.unwrap().unwrap();
        assert_eq!(shot.base64, "iVBORw0KGgo=");
        assert_eq!(shot.width, 320);
        assert_eq!(shot.scale, 2.0);

        // New M0 methods: drag, zoom, cursor_position, agent cursor, verify_state.
        let drag = driver
            .drag(EngineDrag {
                app_id: "mail".to_string(),
                window_id: Some("7".to_string()),
                from: (120.0, 120.0),
                to: (240.0, 240.0),
                button: "left".to_string(),
                duration_ms: Some(300),
                steps: Some(15),
                modifiers: Vec::new(),
                delivery: crate::engine::EngineDelivery::Background,
            })
            .await
            .unwrap();
        assert!(drag.asserted);

        let zoomed = driver
            .zoom_region(EngineZoomRequest {
                app_id: "mail".to_string(),
                window_id: Some("7".to_string()),
                region: ComputerRect {
                    x: 10.0,
                    y: 20.0,
                    width: 200.0,
                    height: 100.0,
                },
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(zoomed.mime_type, "image/jpeg");
        assert_eq!(zoomed.base64, "/9j/4AAQ");

        assert_eq!(
            driver.cursor_position().await.unwrap(),
            Some((160.0, 150.0))
        );

        // Deictic `ax_hit_test`: normal button returns label; secure field &
        // credential app (`1Password`) are redacted.
        let btn_hit = driver.ax_hit_test((160.0, 150.0)).await.unwrap();
        assert!(!btn_hit.redacted);
        assert_eq!(btn_hit.element.unwrap().name, "Send");

        let secure_hit = driver.ax_hit_test((350.0, 150.0)).await.unwrap();
        assert!(secure_hit.redacted);
        let secure_el = secure_hit.element.unwrap();
        assert!(secure_el.name.is_empty());
        assert!(secure_el.value.is_none());

        let cred_hit = driver.ax_hit_test((900.0, 200.0)).await.unwrap();
        assert!(cred_hit.redacted);
        assert!(cred_hit.element.is_none());
        assert!(cred_hit.window_title.is_none());

        driver
            .set_agent_cursor(EngineAgentCursorCommand::SetEnabled { enabled: true })
            .await
            .unwrap();
        driver
            .set_agent_cursor(EngineAgentCursorCommand::SetBadge { show_label: true })
            .await
            .unwrap();
        driver
            .set_agent_cursor(EngineAgentCursorCommand::Move {
                app_id: Some("mail".to_string()),
                window_id: Some("7".to_string()),
                point: (160.0, 150.0),
            })
            .await
            .unwrap();

        let verified = driver
            .verify_state(EngineVerifyRequest {
                app_id: "mail".to_string(),
                window_id: Some("7".to_string()),
                expect: vec![crate::engine::EngineVerifyPredicate {
                    element: Some(crate::engine::EngineVerifyElementExpectation {
                        selector: crate::engine::EngineVerifyElementSelector {
                            role: Some("Button".to_string()),
                            label_contains: Some("Send".to_string()),
                        },
                        exists: Some(true),
                        enabled: Some(true),
                        selected: None,
                        value_equals: None,
                    }),
                    window: None,
                }],
                timeout_ms: Some(1000),
                stable_samples: Some(1),
                include_screenshot: false,
            })
            .await
            .unwrap();
        assert_eq!(verified.outcome, EngineVerifyOutcome::Satisfied);

        // Verify ALL calls ran over exactly ONE spawned persistent MCP process.
        let spawns = std::fs::read_to_string(&spawn_log).unwrap();
        assert_eq!(spawns.lines().count(), 1);

        // Idle release tears down the persistent MCP process and invalidates handles.
        assert!(driver.release_idle_resources().await.unwrap());
        let stale = driver
            .required_token("mail", Some("7"), 0)
            .await
            .unwrap_err();
        assert_eq!(stale.code, codes::STALE_REFERENCE);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn tree_format_retries_gracefully_across_031_and_035_cli_drivers() {
        // Case 1: unprobed 0.35+ CLI driver returns markdown-only unless `tree_format:"elements"` is passed.
        let (_dir_new, driver_new) = fake_script_driver(
            r#"#!/bin/sh
if [ "$1" = call ]; then
  case "$2" in
    list_apps)
      printf '%s\n' '{"apps":[{"app_id":"notes","name":"Notes","pid":12,"running":true,"windows":[{"window_id":1,"title":"Notes","is_on_screen":true}]}]}'
      exit 0
      ;;
    get_window_state)
      case "$3" in
        *'"tree_format":"elements"'*)
          printf '%s\n' '{"pid":12,"window_id":1,"window_title":"Notes","elements":[{"element_index":0,"role":"Button","label":"Save","enabled":true,"element_token":"s1:0"}]}'
          exit 0
          ;;
        *)
          printf '%s\n' '{"pid":12,"window_id":1,"window_title":"Notes","tree_markdown":"[0] Button Save"}'
          exit 0
          ;;
      esac
      ;;
  esac
fi
exit 1
"#
            .to_string(),
        );
        let state = driver_new
            .get_app_state(EngineStateRequest {
                app_id: "notes".to_string(),
                window_id: None,
                max_elements: 20,
                extended: false,
                screenshot: false,
            })
            .await
            .unwrap();
        assert_eq!(state.elements.len(), 1);
        assert_eq!(state.elements[0].name, "Save");

        // Case 2: legacy 0.31.0 driver refuses `tree_format` with `unknown argument tree_format`.
        let (_dir_old, driver_old) = fake_script_driver(
            r#"#!/bin/sh
if [ "$1" = call ]; then
  case "$2" in
    list_apps)
      printf '%s\n' '{"apps":[{"app_id":"notes","name":"Notes","pid":12,"running":true,"windows":[{"window_id":1,"title":"Notes","is_on_screen":true}]}]}'
      exit 0
      ;;
    get_window_state)
      case "$3" in
        *'"tree_format"'*)
          printf '%s\n' '{"refusal":{"code":"invalid_arguments","message":"get_window_state: unknown argument tree_format"},"status":"refused"}'
          exit 1
          ;;
        *)
          printf '%s\n' '{"pid":12,"window_id":1,"window_title":"Notes","elements":[{"element_index":0,"role":"Button","label":"Legacy","enabled":true,"element_token":"s0:0"}]}'
          exit 0
          ;;
      esac
      ;;
  esac
fi
exit 1
"#
            .to_string(),
        );
        driver_old.set_tree_format_capability(true).await;
        let state_old = driver_old
            .get_app_state(EngineStateRequest {
                app_id: "notes".to_string(),
                window_id: None,
                max_elements: 20,
                extended: false,
                screenshot: false,
            })
            .await
            .unwrap();
        assert_eq!(state_old.elements.len(), 1);
        assert_eq!(state_old.elements[0].name, "Legacy");
    }

    #[cfg(unix)]
    #[test]
    fn wayland_probe_socket_uses_private_0700_dir_rejects_symlinks_and_bounds_path_length() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let root = tempfile::tempdir().unwrap();
        // Keep base test path short so socket path length tests remain well under 96 bytes
        // even when TMPDIR is long; also construct an explicit short fallback dir if needed.
        let xdg = root.path().join("x");
        std::fs::create_dir_all(&xdg).unwrap();
        std::fs::set_permissions(&xdg, std::fs::Permissions::from_mode(0o700)).unwrap();

        let fallback = root.path().join("f");
        std::fs::create_dir_all(&fallback).unwrap();

        // 1. Private 0700 XDG_RUNTIME_DIR is preferred when the resulting socket fits < 96 bytes.
        let expected_xdg_socket = xdg.join("vibex-wl").join("p-4242-backend.sock");
        if expected_xdg_socket.as_os_str().as_encoded_bytes().len() < MAX_WAYLAND_PROBE_SOCKET_BYTES
        {
            let socket = wayland_probe_socket_from(
                true,
                4242,
                Some(xdg.as_os_str().to_os_string()),
                None,
                None,
                fallback.clone(),
            );
            assert_eq!(socket, expected_xdg_socket);
            assert!(socket.as_os_str().as_encoded_bytes().len() < 100);
            let mode = std::fs::symlink_metadata(socket.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700);
        }

        // 2. Non-private (0755) or symlinked XDG_RUNTIME_DIR is rejected in favor of TMPDIR.
        let wide_xdg = root.path().join("w");
        std::fs::create_dir_all(&wide_xdg).unwrap();
        std::fs::set_permissions(&wide_xdg, std::fs::Permissions::from_mode(0o755)).unwrap();
        let sym_xdg = root.path().join("sx");
        symlink(&xdg, &sym_xdg).unwrap();

        let tmp = root.path().join("t");
        std::fs::create_dir_all(&tmp).unwrap();
        let euid = unsafe { libc::geteuid() };
        let expected_tmp_dir = tmp.join(format!("vibex-wl-{euid}"));
        let expected_tmp_socket = expected_tmp_dir.join("p-4242-x11.sock");

        if expected_tmp_socket.as_os_str().as_encoded_bytes().len() < MAX_WAYLAND_PROBE_SOCKET_BYTES
        {
            for bad_xdg in [&wide_xdg, &sym_xdg] {
                let socket = wayland_probe_socket_from(
                    false,
                    4242,
                    Some(bad_xdg.as_os_str().to_os_string()),
                    Some(tmp.as_os_str().to_os_string()),
                    None,
                    fallback.clone(),
                );
                assert_eq!(socket, expected_tmp_socket);
                assert!(socket.as_os_str().as_encoded_bytes().len() < 100);
                let mode = std::fs::symlink_metadata(&expected_tmp_dir)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777;
                assert_eq!(mode, 0o700);
            }
        }

        // 3. Symlinked `<tmpdir>/vibex-wl-<uid>` is rejected and falls through to `$HOME/tmp`.
        let sym_tmp = root.path().join("st");
        std::fs::create_dir_all(&sym_tmp).unwrap();
        let decoy_target = root.path().join("decoy");
        std::fs::create_dir_all(&decoy_target).unwrap();
        symlink(&decoy_target, sym_tmp.join(format!("vibex-wl-{euid}"))).unwrap();

        let fake_home = root.path().join("h");
        std::fs::create_dir_all(&fake_home).unwrap();
        let expected_home_socket = fake_home
            .join("tmp")
            .join(format!("vibex-wl-{euid}"))
            .join("p-4242-backend.sock");
        if expected_home_socket.as_os_str().as_encoded_bytes().len()
            < MAX_WAYLAND_PROBE_SOCKET_BYTES
        {
            let socket = wayland_probe_socket_from(
                true,
                4242,
                None,
                Some(sym_tmp.as_os_str().to_os_string()),
                Some(fake_home.as_os_str().to_os_string()),
                fallback.clone(),
            );
            assert_eq!(socket, expected_home_socket);
            assert!(socket.as_os_str().as_encoded_bytes().len() < 100);
            let mode = std::fs::symlink_metadata(socket.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700);
        }

        // 4. Over-long XDG_RUNTIME_DIR / TMPDIR / HOME paths are skipped to protect sun_path (< 100 bytes).
        let long_dir = root.path().join("a".repeat(80));
        std::fs::create_dir_all(&long_dir).unwrap();
        std::fs::set_permissions(&long_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket = wayland_probe_socket_from(
            true,
            4242,
            Some(long_dir.as_os_str().to_os_string()),
            Some(long_dir.as_os_str().to_os_string()),
            Some(long_dir.as_os_str().to_os_string()),
            fallback.clone(),
        );
        assert!(
            !socket.starts_with(&long_dir),
            "over-long socket base must be skipped: {}",
            socket.display()
        );
        assert!(
            socket.as_os_str().as_encoded_bytes().len() < 100,
            "socket path must remain under 100 bytes: {}",
            socket.display()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn output_within_reaps_timed_out_leader_without_zombie_and_kills_group() {
        let dir = tempfile::tempdir().unwrap();
        let leader_pid_file = dir.path().join("leader.pid");
        let child_pid_file = dir.path().join("child.pid");
        let leader_path = leader_pid_file.to_string_lossy().replace('\'', "'\\''");
        let child_path = child_pid_file.to_string_lossy().replace('\'', "'\\''");

        let script =
            format!("echo $$ > '{leader_path}'; sleep 30 <&- & echo $! > '{child_path}'; wait");
        let mut command = Command::new("/bin/sh");
        command.args(["-c", &script]).stdin(Stdio::null());

        let result = output_within(command, Duration::from_millis(250)).await;
        assert!(result.is_err(), "sleeping command must time out");

        let leader_pid: libc::pid_t = std::fs::read_to_string(&leader_pid_file)
            .expect("leader pid recorded")
            .trim()
            .parse()
            .expect("valid leader pid");
        let grandchild_pid: libc::pid_t = std::fs::read_to_string(&child_pid_file)
            .expect("grandchild pid recorded")
            .trim()
            .parse()
            .expect("valid grandchild pid");

        // Leader was awaited via `child.wait().await`, so it must be completely reaped
        // (neither alive nor lingering as a zombie).
        // SAFETY: signal 0 only checks process existence; pid was our own child.
        let leader_rc = unsafe { libc::kill(leader_pid, 0) };
        assert!(
            leader_rc != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH),
            "timed-out leader {leader_pid} must be reaped with no zombie left behind"
        );

        // Grandchild in the process group must also terminate promptly.
        let mut grandchild_gone = false;
        for _ in 0..50 {
            // SAFETY: signal 0 only checks whether grandchild pid still exists.
            let rc = unsafe { libc::kill(grandchild_pid, 0) };
            if rc != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
                grandchild_gone = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if !grandchild_gone {
            unsafe {
                libc::kill(grandchild_pid, libc::SIGKILL);
            }
        }
        assert!(
            grandchild_gone,
            "grandchild {grandchild_pid} should have been killed with the process group"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn output_within_caps_stderr_without_deadlock_and_rejects_oversized_stdout() {
        assert_eq!(MAX_DRIVER_STDOUT_BYTES, 64 * 1024 * 1024);
        assert_eq!(MAX_DRIVER_STDERR_BYTES, 1024 * 1024);

        // 1. Excess stderr (192 KiB > 32 KiB cap) is drained to EOF without deadlock.
        let chunk_1k = "E".repeat(1024);
        let stderr_script = format!(
            "i=0; while [ $i -lt 192 ]; do printf '%s' '{chunk_1k}' >&2; i=$((i+1)); done; printf 'ok'"
        );
        let mut stderr_cmd = Command::new("/bin/sh");
        stderr_cmd.args(["-c", &stderr_script]).stdin(Stdio::null());
        let output = output_within_limits(stderr_cmd, Duration::from_secs(5), 64 * 1024, 32 * 1024)
            .await
            .expect("stderr drain should finish before deadline")
            .expect("stderr drain should succeed");
        assert!(output.status.success());
        assert_eq!(output.stdout, b"ok");
        assert_eq!(output.stderr.len(), 32 * 1024);
        assert!(output.stderr.iter().all(|&byte| byte == b'E'));

        // 2. Oversized stdout fails immediately with InvalidData and reaps the child.
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("stdout-overflow.pid");
        let pid_path = pid_file.to_string_lossy().replace('\'', "'\\''");
        let stdout_script =
            format!("echo $$ > '{pid_path}'; while :; do printf '%s' '{chunk_1k}'; done");
        let mut stdout_cmd = Command::new("/bin/sh");
        stdout_cmd.args(["-c", &stdout_script]).stdin(Stdio::null());
        let err = output_within_limits(stdout_cmd, Duration::from_secs(5), 16 * 1024, 32 * 1024)
            .await
            .expect("stdout overflow must fail before timeout")
            .expect_err("oversized stdout must fail");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);

        if let Ok(raw_pid) = std::fs::read_to_string(&pid_file)
            && let Ok(pid) = raw_pid.trim().parse::<libc::pid_t>()
        {
            // SAFETY: signal 0 checks that the aborted child was killed and reaped.
            let rc = unsafe { libc::kill(pid, 0) };
            assert!(
                rc != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH),
                "aborted stdout-overflow child {pid} must be killed and reaped"
            );
        }
    }
}
