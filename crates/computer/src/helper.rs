//! The computer-use helper process and its client.
//!
//! The engine does **not** run inside the Vibex runtime process. It runs in a
//! separate, supervised helper child that the runtime spawns, and the two speak
//! newline-delimited JSON over the child's stdin/stdout. The boundary buys four
//! things that matter:
//!
//! 1. **Capability isolation.** On macOS the OS grants accessibility and screen
//!    recording to the process chain; keeping the engine one process deep means
//!    the runtime itself never holds a screen-reading grant.
//! 2. **A lifecycle we own.** The helper has a single owner, authenticates
//!    before it does anything, releases held input and exits when its parent
//!    goes away, and can be terminated outright by the emergency stop.
//! 3. **A crash boundary.** A native driver that segfaults on a wedged window
//!    takes the helper with it, not the user's session.
//! 4. **A queue we can clear.** Input requests are processed one at a time from
//!    an explicit queue, so "stop" means the clicks that have not landed yet
//!    never will. A queue that only stops accepting new work still lets a
//!    queued click land after the user pressed stop.
//!
//! The helper is spawned by the runtime **only**. A headless gateway must never
//! start it: the process that spawns the engine is the process its OS grants
//! attach to, and a gateway's identity is not the user's desktop identity.

use std::fs::{File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Mutex;

use vibex_core::{ComputerApplication, ComputerScreenshot, ComputerUnavailableReason};

use crate::engine::{
    ComputerEngine, EngineActionResult, EngineAgentCursorCommand, EngineAppState,
    EngineCapabilities, EngineClick, EngineCursorHit, EngineDelivery, EngineDiffObservation,
    EngineDiffRequest, EngineDrag, EngineElement, EnginePressKey, EngineProbe, EngineScroll,
    EngineSetValue, EngineStateRequest, EngineTypeText, EngineVerifyRequest, EngineVerifyResult,
    EngineZoomRequest,
};
use crate::error::{ComputerError, ComputerResult, codes};

/// Environment variable carrying the helper token.
pub const HELPER_TOKEN_ENV: &str = "VIBEX_COMPUTER_HELPER_TOKEN";
/// Environment variable carrying the driver path the helper should use.
pub const HELPER_DRIVER_ENV: &str = "VIBEX_COMPUTER_HELPER_DRIVER";
/// Environment variable carrying the single-owner lock file path.
pub const HELPER_OWNER_FILE_ENV: &str = "VIBEX_COMPUTER_HELPER_OWNER_FILE";
/// Environment variable carrying the runtime's pid, for the parent watchdog.
pub const HELPER_PARENT_PID_ENV: &str = "VIBEX_COMPUTER_HELPER_PARENT_PID";
/// How long the helper waits for an authenticated `hello` before exiting.
pub const HELPER_AUTH_DEADLINE: Duration = Duration::from_secs(30);
/// How often the parental-death watchdog checks.
const HELPER_WATCHDOG_INTERVAL: Duration = Duration::from_millis(500);
/// Deadline for one helper request on the client side.
pub const HELPER_REQUEST_TIMEOUT: Duration = Duration::from_secs(25);
/// How long the helper goes without work before the engine gives back what it
/// can rebuild — the driver daemon above all, which holds a few hundred
/// megabytes for as long as it runs. Long enough that a model thinking between
/// an observation and the action on it does not lose the observation.
pub const HELPER_IDLE_RELEASE_AFTER: Duration = Duration::from_secs(5 * 60);
/// How many times the client restarts a helper that died mid-session.
const HELPER_RESTART_ATTEMPTS: usize = 1;
/// Maximum size of one newline-delimited JSON-RPC reply line read from the
/// helper child stdout (32 MiB, matching `driver_mcp`).
const MAX_HELPER_REPLY_LINE_BYTES: usize = 32 * 1024 * 1024;
/// Maximum size of one NDJSON request frame accepted before the client
/// completes the `hello` handshake (64 KiB).
const MAX_PREAUTH_HELPER_FRAME_BYTES: usize = 64 * 1024;
/// Maximum size of one NDJSON request frame accepted after `hello`
/// authentication (4 MiB).
const MAX_HELPER_FRAME_BYTES: usize = 4 * 1024 * 1024;
/// Bounded wait while reaping a killed helper child process.
const HELPER_TEARDOWN_WAIT_TIMEOUT: Duration = Duration::from_secs(2);

/// One helper request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperRequest {
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

/// One helper reply.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperReply {
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<HelperErrorPayload>,
}

/// The error half of a helper reply.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperErrorPayload {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<(String, String)>,
}

impl HelperReply {
    pub fn ok(id: u64, result: Value) -> Self {
        Self {
            id,
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    pub fn error(id: u64, error: &ComputerError) -> Self {
        Self {
            id,
            ok: false,
            result: None,
            error: Some(HelperErrorPayload {
                code: error.code.clone(),
                message: error.message.clone(),
                hint: error.recovery_hint.as_ref().map(|hint| hint.to_string()),
                diagnostics: error.diagnostics.clone(),
            }),
        }
    }

    pub fn into_result(self) -> ComputerResult<Value> {
        if self.ok {
            return Ok(self.result.unwrap_or(Value::Null));
        }
        let payload = self.error.unwrap_or(HelperErrorPayload {
            code: codes::HELPER_FAILED.to_string(),
            message: "the computer-use helper failed without a reason".to_string(),
            hint: None,
            diagnostics: Vec::new(),
        });
        let mut error = ComputerError::process(payload.code, payload.message);
        error.recovery_hint = payload.hint.map(Into::into);
        error.diagnostics = payload.diagnostics;
        Err(error)
    }
}

/// Helper methods that do not touch a target.
pub mod methods {
    pub const HELLO: &str = "hello";
    pub const PROBE: &str = "probe";
    pub const LIST_APPS: &str = "list_apps";
    pub const GET_APP_STATE: &str = "get_app_state";
    pub const CLICK: &str = "click";
    pub const TYPE_TEXT: &str = "type_text";
    pub const SET_VALUE: &str = "set_value";
    pub const PRESS_KEY: &str = "press_key";
    pub const SCROLL: &str = "scroll";
    pub const SCREENSHOT: &str = "screenshot";
    pub const RELEASE_ALL_KEYS: &str = "release_all_keys";
    pub const USER_ACTIVITY: &str = "user_activity";
    pub const LAUNCH_APP: &str = "launch_app";
    pub const KILL_APP: &str = "kill_app";
    pub const CAPABILITIES: &str = "capabilities";
    pub const DRAG: &str = "drag";
    pub const ZOOM_REGION: &str = "zoom_region";
    pub const OBSERVE_DIFF: &str = "observe_diff";
    pub const CURSOR_POSITION: &str = "cursor_position";
    pub const AX_HIT_TEST: &str = "ax_hit_test";
    pub const SET_AGENT_CURSOR: &str = "set_agent_cursor";
    pub const VERIFY_STATE: &str = "verify_state";
    pub const STOP: &str = "stop";
    pub const RESUME: &str = "resume";
    pub const SHUTDOWN: &str = "shutdown";
}

/// How the helper is doing, for the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HelperState {
    /// Spawned, waiting for `hello`.
    Unauthenticated,
    Ready,
    /// The emergency stop fired; the helper releases input and refuses more
    /// until a human re-enables it.
    Stopped,
    Exited,
}

/// Parameters for `get_app_state`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperStateParams {
    pub app_id: String,
    #[serde(default)]
    pub window_id: Option<String>,
    #[serde(default)]
    pub max_elements: Option<usize>,
    #[serde(default)]
    pub extended: bool,
    #[serde(default)]
    pub screenshot: bool,
}

/// Parameters for a click.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperClickParams {
    pub app_id: String,
    #[serde(default)]
    pub window_id: Option<String>,
    #[serde(default)]
    pub element_index: Option<usize>,
    #[serde(default)]
    pub point: Option<(f64, f64)>,
    #[serde(default = "default_button")]
    pub button: String,
    #[serde(default = "default_click_count")]
    pub click_count: u32,
    #[serde(default = "default_delivery")]
    pub delivery: String,
}

fn default_button() -> String {
    "left".to_string()
}

fn default_click_count() -> u32 {
    1
}

fn default_delivery() -> String {
    "background".to_string()
}

/// Parameters for typing text.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperTextParams {
    pub app_id: String,
    #[serde(default)]
    pub window_id: Option<String>,
    #[serde(default)]
    pub text: String,
    #[serde(default = "default_delivery")]
    pub delivery: String,
}

/// Parameters for a semantic value write.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperSetValueParams {
    pub app_id: String,
    #[serde(default)]
    pub window_id: Option<String>,
    pub element_index: usize,
    #[serde(default)]
    pub value: String,
    #[serde(default = "default_delivery")]
    pub delivery: String,
}

/// Parameters for a key press.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperKeyParams {
    pub app_id: String,
    #[serde(default)]
    pub window_id: Option<String>,
    pub key: String,
    #[serde(default)]
    pub modifiers: Vec<String>,
    #[serde(default = "default_delivery")]
    pub delivery: String,
}

/// Parameters for a scroll.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperScrollParams {
    pub app_id: String,
    #[serde(default)]
    pub window_id: Option<String>,
    #[serde(default)]
    pub element_index: Option<usize>,
    #[serde(default)]
    pub point: Option<(f64, f64)>,
    #[serde(default)]
    pub delta_x: f64,
    #[serde(default)]
    pub delta_y: f64,
    #[serde(default = "default_delivery")]
    pub delivery: String,
}

/// One element on the wire. The engine type is not serializable on purpose —
/// this is the boundary's own shape.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperElement {
    pub index: usize,
    pub role: String,
    pub name: String,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub editable: bool,
    #[serde(default)]
    pub secure: bool,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub bounds: Option<vibex_core::ComputerRect>,
}

impl From<EngineElement> for HelperElement {
    fn from(element: EngineElement) -> Self {
        Self {
            index: element.index,
            role: element.role,
            name: element.name,
            value: element.value,
            editable: element.editable,
            secure: element.secure,
            disabled: element.disabled,
            bounds: element.bounds,
        }
    }
}

impl From<HelperElement> for EngineElement {
    fn from(element: HelperElement) -> Self {
        Self {
            index: element.index,
            role: element.role,
            name: element.name,
            value: element.value,
            editable: element.editable,
            secure: element.secure,
            disabled: element.disabled,
            bounds: element.bounds,
        }
    }
}

/// One application state on the wire.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperAppState {
    pub app: ComputerApplication,
    #[serde(default)]
    pub window_id: Option<String>,
    #[serde(default)]
    pub window_title: Option<String>,
    pub tree_digest: String,
    pub elements: Vec<HelperElement>,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub degraded: bool,
    #[serde(default)]
    pub degraded_reason: Option<String>,
    #[serde(default)]
    pub screenshot: Option<ComputerScreenshot>,
    #[serde(default)]
    pub window_bounds: Option<vibex_core::ComputerRect>,
}

/// One action result on the wire.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperActionResult {
    pub asserted: bool,
    #[serde(default)]
    pub unverified_reason: Option<vibex_core::ComputerUnverifiedReason>,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub cursor: Option<(f64, f64)>,
    #[serde(default)]
    pub tree_digest_after: Option<String>,
}

impl From<EngineActionResult> for HelperActionResult {
    fn from(result: EngineActionResult) -> Self {
        Self {
            asserted: result.asserted,
            unverified_reason: result.unverified_reason,
            detail: result.detail,
            cursor: result.cursor,
            tree_digest_after: result.tree_digest_after,
        }
    }
}

impl From<HelperActionResult> for EngineActionResult {
    fn from(result: HelperActionResult) -> Self {
        Self {
            asserted: result.asserted,
            unverified_reason: result.unverified_reason,
            detail: result.detail,
            cursor: result.cursor,
            tree_digest_after: result.tree_digest_after,
        }
    }
}

/// Wire payload for [`EngineDiffObservation`].
#[derive(Debug, Clone, Serialize, Deserialize)]
struct HelperDiffObservation {
    pub state: HelperAppState,
    #[serde(default)]
    pub snapshot_id: Option<String>,
    #[serde(default)]
    pub ui_tree_revision: Option<u64>,
    #[serde(default)]
    pub since_status: Option<String>,
    #[serde(default)]
    pub changed: bool,
    #[serde(default)]
    pub diff_markdown: Option<String>,
}

/// The helper's own readiness payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperProbe {
    #[serde(default)]
    pub engine: Option<String>,
    pub platform: vibex_core::ComputerPlatform,
    pub permissions: vibex_core::ComputerPermissionReport,
    #[serde(default)]
    pub tool_surface: Option<String>,
    #[serde(default)]
    pub degraded: Vec<String>,
    #[serde(default)]
    pub unavailable_reason: Option<ComputerUnavailableReason>,
    #[serde(default)]
    pub detail: Option<String>,
}

impl From<EngineProbe> for HelperProbe {
    fn from(probe: EngineProbe) -> Self {
        Self {
            engine: probe.engine,
            platform: probe.platform,
            permissions: probe.permissions,
            tool_surface: probe.tool_surface,
            degraded: probe.degraded,
            unavailable_reason: probe.unavailable_reason,
            detail: probe.detail,
        }
    }
}

/// The single-owner lock file.
///
/// A second helper started against the same runtime home must not attach: two
/// processes injecting input into one desktop is exactly the runaway the
/// lifecycle contract exists to prevent. A lock whose pid is gone is stale and
/// is replaced, because a killed helper must not brick the feature.
#[derive(Debug, Clone)]
pub struct HelperOwnerLock {
    path: PathBuf,
}

static HELPER_OWNER_LOCK_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn create_unique_lock_temp(path: &Path, file_name: &str) -> std::io::Result<(PathBuf, File)> {
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = HELPER_OWNER_LOCK_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = path.with_file_name(format!(".{file_name}.tmp.{pid}.{seq}"));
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
                    if let Err(error) = file.set_permissions(std::fs::Permissions::from_mode(0o600))
                    {
                        drop(file);
                        let _ = std::fs::remove_file(&candidate);
                        return Err(error);
                    }
                }
                return Ok((candidate, file));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!(
            "failed to allocate unique temporary lock file for {}",
            path.display()
        ),
    ))
}

fn rename_lock_file_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
            ) && std::fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            std::fs::remove_file(to)?;
            std::fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

/// Maximum size of a computer-use helper owner lock file (4 KiB).
const MAX_HELPER_OWNER_LOCK_BYTES: usize = 4096;

fn read_regular_lock_file_bounded(path: &Path) -> std::io::Result<(String, std::fs::Metadata)> {
    let lstat = std::fs::symlink_metadata(path)?;
    if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "lock path is not a regular file",
        ));
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let fstat = file.metadata()?;
    if !fstat.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "opened lock handle is not a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (lstat.dev(), lstat.ino()) != (fstat.dev(), fstat.ino()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "lock file changed concurrently while opening",
            ));
        }
    }
    if fstat.len() > MAX_HELPER_OWNER_LOCK_BYTES as u64 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "lock file exceeded maximum size",
        ));
    }

    let initial_cap = usize::try_from(fstat.len())
        .unwrap_or(0)
        .min(MAX_HELPER_OWNER_LOCK_BYTES);
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take((MAX_HELPER_OWNER_LOCK_BYTES as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_HELPER_OWNER_LOCK_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "lock file exceeded maximum size",
        ));
    }
    let text = String::from_utf8(bytes)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    Ok((text, fstat))
}

#[cfg(unix)]
fn tighten_owned_lock_permissions(
    path: &Path,
    expected_meta: &std::fs::Metadata,
) -> std::io::Result<()> {
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};

    if (expected_meta.permissions().mode() & 0o777) == 0o600 {
        return Ok(());
    }
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let file = options.open(path)?;
    let fstat = file.metadata()?;
    if !fstat.file_type().is_file()
        || (fstat.dev(), fstat.ino()) != (expected_meta.dev(), expected_meta.ino())
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "lock file changed concurrently while tightening permissions",
        ));
    }
    file.set_permissions(std::fs::Permissions::from_mode(0o600))
}

fn lock_storage_error(message: &str, error: std::io::Error) -> ComputerError {
    ComputerError::storage("computer_helper_lock_failed", message)
        .with_diagnostic("error", error.to_string())
}

impl HelperOwnerLock {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Claims the lock, returning an error when a live helper owns it.
    pub fn claim(&self) -> ComputerResult<()> {
        if let Some(parent) = self
            .path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent).map_err(|error| {
                lock_storage_error(
                    "the computer-use helper could not create its lock directory",
                    error,
                )
            })?;
        }

        let my_pid = std::process::id() as i32;
        let payload = format!("{my_pid}\n");

        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }

        match options.open(&self.path) {
            Ok(mut file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if let Err(error) = file.set_permissions(std::fs::Permissions::from_mode(0o600))
                    {
                        drop(file);
                        let _ = std::fs::remove_file(&self.path);
                        return Err(lock_storage_error(
                            "the computer-use helper could not secure its lock file",
                            error,
                        ));
                    }
                }
                let write_result = file
                    .write_all(payload.as_bytes())
                    .and_then(|()| file.sync_all());
                drop(file);
                if let Err(error) = write_result {
                    let _ = std::fs::remove_file(&self.path);
                    return Err(lock_storage_error(
                        "the computer-use helper could not claim its lock file",
                        error,
                    ));
                }
                return Ok(());
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(lock_storage_error(
                    "the computer-use helper could not claim its lock file",
                    error,
                ));
            }
        }

        if let Ok((text, fstat)) = read_regular_lock_file_bounded(&self.path)
            && let Some(existing) = text.trim().parse::<i32>().ok()
        {
            if existing == my_pid {
                #[cfg(unix)]
                {
                    if let Err(error) = tighten_owned_lock_permissions(&self.path, &fstat) {
                        return Err(lock_storage_error(
                            "the computer-use helper could not secure its lock file",
                            error,
                        ));
                    }
                }
                #[cfg(not(unix))]
                let _ = fstat;
                return Ok(());
            }
            if process_is_alive(existing) {
                return Err(ComputerError::conflict(
                    "computer_helper_already_owned",
                    "another computer-use helper already owns this runtime",
                )
                .with_diagnostic("owner_pid", existing.to_string()));
            }
        }

        let file_name = self
            .path
            .file_name()
            .map(|name| name.to_string_lossy())
            .filter(|name| !name.is_empty())
            .ok_or_else(|| {
                ComputerError::storage(
                    "computer_helper_lock_failed",
                    "the computer-use helper lock path must include a file name",
                )
            })?;

        let (tmp, mut file) = create_unique_lock_temp(&self.path, &file_name).map_err(|error| {
            lock_storage_error(
                "the computer-use helper could not create a temporary lock file",
                error,
            )
        })?;
        let write_result = file
            .write_all(payload.as_bytes())
            .and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = write_result {
            let _ = std::fs::remove_file(&tmp);
            return Err(lock_storage_error(
                "the computer-use helper could not write its temporary lock file",
                error,
            ));
        }
        if let Err(error) = rename_lock_file_replacing(&tmp, &self.path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(lock_storage_error(
                "the computer-use helper could not replace its stale lock file",
                error,
            ));
        }

        let observed = read_regular_lock_file_bounded(&self.path)
            .ok()
            .and_then(|(text, _)| text.trim().parse::<i32>().ok());
        match observed {
            Some(pid) if pid == my_pid => Ok(()),
            Some(other) if process_is_alive(other) => Err(ComputerError::conflict(
                "computer_helper_already_owned",
                "another computer-use helper already owns this runtime",
            )
            .with_diagnostic("owner_pid", other.to_string())),
            _ => Err(ComputerError::storage(
                "computer_helper_lock_failed",
                "the computer-use helper could not verify ownership of its lock file",
            )),
        }
    }

    /// Releases the lock when this process owns it.
    pub fn release(&self) {
        let Ok((text, fstat)) = read_regular_lock_file_bounded(&self.path) else {
            return;
        };
        let Some(owner) = text.trim().parse::<i32>().ok() else {
            return;
        };
        if owner != std::process::id() as i32 {
            return;
        }
        let Ok(current) = std::fs::symlink_metadata(&self.path) else {
            return;
        };
        if current.file_type().is_symlink() || !current.file_type().is_file() {
            return;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            if (current.dev(), current.ino()) != (fstat.dev(), fstat.ino()) {
                return;
            }
        }
        #[cfg(not(unix))]
        let _ = fstat;
        let _ = std::fs::remove_file(&self.path);
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(any(target_os = "linux", test))]
fn linux_proc_stat_is_alive(stat: &str) -> bool {
    !stat
        .rsplit_once(')')
        .and_then(|(_, rest)| rest.trim_start().chars().next())
        .is_some_and(|state| matches!(state, 'Z' | 'X'))
}

fn process_is_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        if Path::new("/proc").is_dir() {
            match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                Ok(stat) => return linux_proc_stat_is_alive(&stat),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
                Err(_) => {}
            }
        }
        // SAFETY: `kill` with signal 0 only probes for the process's existence
        // and changes nothing.
        if unsafe { libc::kill(pid, 0) } == 0 {
            true
        } else {
            std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
        }
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        // SAFETY: `kill` with signal 0 only probes for the process's existence
        // and changes nothing.
        if unsafe { libc::kill(pid, 0) } == 0 {
            true
        } else {
            std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
        }
    }
    #[cfg(windows)]
    {
        windows_process_is_alive(pid as u32)
    }
    #[cfg(all(not(unix), not(windows)))]
    {
        let _ = pid;
        // Without a portable probe the safe answer is "assume alive": refusing
        // to double-own is recoverable, two helpers are not.
        true
    }
}

#[cfg(windows)]
fn windows_process_is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;
    const ERROR_ACCESS_DENIED: u32 = 5;

    type Handle = *mut std::ffi::c_void;

    unsafe extern "system" {
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> Handle;
        fn GetExitCodeProcess(process: Handle, exit_code: *mut u32) -> i32;
        fn CloseHandle(object: Handle) -> i32;
        fn GetLastError() -> u32;
    }

    // SAFETY: `OpenProcess` with `PROCESS_QUERY_LIMITED_INFORMATION` only reads
    // process liveness; the returned handle is closed before returning.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        let mut exit_code: u32 = 0;
        let ok = GetExitCodeProcess(handle, &mut exit_code);
        CloseHandle(handle);
        ok != 0 && exit_code == STILL_ACTIVE
    }
}

#[derive(Debug, PartialEq, Eq)]
enum HelperFrameRead {
    Line(String),
    Oversized { max_bytes: usize },
    Eof,
}

/// Cancellation-safe bounded NDJSON frame reader for the helper request stream.
///
/// Retains partially buffered line bytes and oversized-drain state across
/// `tokio::select!` polls so winning watchdog or reply branches never drop
/// partial frames.
struct BoundedHelperFrameReader<R> {
    reader: BufReader<R>,
    accumulated: Vec<u8>,
    discarding_oversized: bool,
    oversized_cap: usize,
}

impl<R> BoundedHelperFrameReader<R>
where
    R: tokio::io::AsyncRead + Unpin,
{
    fn new(input: R) -> Self {
        Self {
            reader: BufReader::new(input),
            accumulated: Vec::new(),
            discarding_oversized: false,
            oversized_cap: 0,
        }
    }

    #[cfg(test)]
    fn with_capacity(capacity: usize, input: R) -> Self {
        Self {
            reader: BufReader::with_capacity(capacity, input),
            accumulated: Vec::new(),
            discarding_oversized: false,
            oversized_cap: 0,
        }
    }

    async fn next_frame(&mut self, max_bytes: usize) -> std::io::Result<HelperFrameRead> {
        loop {
            let available = match self.reader.fill_buf().await {
                Ok(available) => available,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            if available.is_empty() {
                if self.discarding_oversized {
                    self.discarding_oversized = false;
                    self.accumulated = Vec::new();
                    let cap = self.oversized_cap;
                    self.oversized_cap = 0;
                    return Ok(HelperFrameRead::Oversized { max_bytes: cap });
                }
                if self.accumulated.is_empty() {
                    return Ok(HelperFrameRead::Eof);
                }
                let bytes = std::mem::take(&mut self.accumulated);
                let line = String::from_utf8(bytes)
                    .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
                return Ok(HelperFrameRead::Line(line));
            }

            let newline_pos = available.iter().position(|&byte| byte == b'\n');
            if self.discarding_oversized {
                match newline_pos {
                    Some(pos) => {
                        self.reader.consume(pos + 1);
                        self.discarding_oversized = false;
                        let cap = self.oversized_cap;
                        self.oversized_cap = 0;
                        return Ok(HelperFrameRead::Oversized { max_bytes: cap });
                    }
                    None => {
                        let len = available.len();
                        self.reader.consume(len);
                        continue;
                    }
                }
            }

            match newline_pos {
                Some(pos) => {
                    let remaining = max_bytes.saturating_sub(self.accumulated.len());
                    if pos > remaining {
                        self.accumulated = Vec::new();
                        self.reader.consume(pos + 1);
                        return Ok(HelperFrameRead::Oversized { max_bytes });
                    }
                    self.accumulated.extend_from_slice(&available[..pos]);
                    self.reader.consume(pos + 1);
                    if self.accumulated.last() == Some(&b'\r') {
                        self.accumulated.pop();
                    }
                    let bytes = std::mem::take(&mut self.accumulated);
                    let line = String::from_utf8(bytes).map_err(|error| {
                        std::io::Error::new(std::io::ErrorKind::InvalidData, error)
                    })?;
                    return Ok(HelperFrameRead::Line(line));
                }
                None => {
                    let remaining = max_bytes.saturating_sub(self.accumulated.len());
                    if available.len() > remaining {
                        self.accumulated = Vec::new();
                        self.discarding_oversized = true;
                        self.oversized_cap = max_bytes;
                    } else {
                        self.accumulated.extend_from_slice(available);
                    }
                    let len = available.len();
                    self.reader.consume(len);
                }
            }
        }
    }
}

/// Runs the helper until `shutdown`, stdin EOF or a fatal error.
///
/// The reader, the action worker and the reply writer are separate tasks on
/// purpose: a long action must not stop the helper from *hearing* a stop. The
/// worker checks the stop flag before every queued item, so an input that has
/// not started when the human presses stop never lands.
pub async fn run_helper_with_engine<R, W>(
    engine: Arc<dyn ComputerEngine>,
    token: String,
    owner: Option<HelperOwnerLock>,
    parent_pid: Option<u32>,
    input: R,
    output: W,
) -> ComputerResult<()>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    run_helper_with_engine_and_frame_limits(
        engine,
        token,
        owner,
        parent_pid,
        input,
        output,
        MAX_PREAUTH_HELPER_FRAME_BYTES,
        MAX_HELPER_FRAME_BYTES,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_helper_with_engine_and_frame_limits<R, W>(
    engine: Arc<dyn ComputerEngine>,
    token: String,
    owner: Option<HelperOwnerLock>,
    parent_pid: Option<u32>,
    input: R,
    mut output: W,
    preauth_max_frame_bytes: usize,
    postauth_max_frame_bytes: usize,
) -> ComputerResult<()>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    if let Some(owner) = &owner {
        owner.claim()?;
    }
    let mut reader = BoundedHelperFrameReader::new(input);
    let mut authenticated = false;
    let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (queue_tx, queue_rx) = tokio::sync::mpsc::channel(vibex_core::COMPUTER_MAX_QUEUED_INPUTS);
    let (reply_tx, mut reply_rx) = tokio::sync::mpsc::channel::<HelperReply>(64);
    let worker = tokio::spawn(action_worker(
        Arc::clone(&engine),
        queue_rx,
        reply_tx.clone(),
        Arc::clone(&stopped),
        HELPER_IDLE_RELEASE_AFTER,
    ));
    let mut watchdog = tokio::time::interval(HELPER_WATCHDOG_INTERVAL);
    watchdog.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let auth_deadline = tokio::time::sleep(HELPER_AUTH_DEADLINE);
    tokio::pin!(auth_deadline);

    let outcome: ComputerResult<()> = loop {
        let max_frame_bytes = if authenticated {
            postauth_max_frame_bytes
        } else {
            preauth_max_frame_bytes
        };
        tokio::select! {
            frame = reader.next_frame(max_frame_bytes) => {
                match frame {
                    // The parent closed the pipe: release held input and go.
                    Ok(HelperFrameRead::Eof) => break Ok(()),
                    Err(error) => {
                        break Err(ComputerError::process(
                            codes::HELPER_FAILED,
                            "the computer-use helper could not read its request stream",
                        )
                        .with_diagnostic("error", error.to_string()));
                    }
                    Ok(HelperFrameRead::Oversized { max_bytes }) => {
                        let reply = HelperReply::error(
                            0,
                            &ComputerError::validation(
                                "computer_helper_frame_invalid",
                                format!("helper request frame exceeded {max_bytes} bytes"),
                            ),
                        );
                        write_reply(&mut output, &reply).await?;
                        if !authenticated {
                            break Ok(());
                        }
                        continue;
                    }
                    Ok(HelperFrameRead::Line(line)) => {
                        let request = match parse_helper_request(&line) {
                            Ok(request) => request,
                            Err(message) => {
                                // A malformed frame is the caller's problem;
                                // answer and keep serving rather than taking the
                                // desktop tools down.
                                let reply = HelperReply::error(
                                    0,
                                    &ComputerError::validation(
                                        "computer_helper_frame_invalid",
                                        message,
                                    ),
                                );
                                write_reply(&mut output, &reply).await?;
                                continue;
                            }
                        };
                        if request.method == methods::HELLO {
                            authenticated = vibex_core::computer_helper_token_matches(
                                &token,
                                request.params["token"].as_str().unwrap_or_default(),
                            );
                            let reply = if authenticated {
                                HelperReply::ok(request.id, json!({ "state": "ready" }))
                            } else {
                                HelperReply::error(request.id, &ComputerError::permission(
                                    "computer_helper_unauthorized",
                                    "the computer-use helper token was refused",
                                ))
                            };
                            write_reply(&mut output, &reply).await?;
                            continue;
                        }
                        if !authenticated {
                            let reply = HelperReply::error(request.id, &ComputerError::permission(
                                "computer_helper_unauthorized",
                                "the computer-use helper requires an authenticated handshake first",
                            ));
                            write_reply(&mut output, &reply).await?;
                            continue;
                        }
                        match request.method.as_str() {
                            methods::STOP => {
                                // Stopping is terminal for queued work and for
                                // any held key.
                                stopped.store(true, std::sync::atomic::Ordering::SeqCst);
                                release_input_before_exit(&engine).await;
                                write_reply(
                                    &mut output,
                                    &HelperReply::ok(request.id, json!({ "state": "stopped" })),
                                )
                                .await?;
                                continue;
                            }
                            methods::RESUME => {
                                stopped.store(false, std::sync::atomic::Ordering::SeqCst);
                                write_reply(
                                    &mut output,
                                    &HelperReply::ok(request.id, json!({ "state": "ready" })),
                                )
                                .await?;
                                continue;
                            }
                            methods::SHUTDOWN => {
                                release_input_before_exit(&engine).await;
                                write_reply(
                                    &mut output,
                                    &HelperReply::ok(request.id, json!({ "state": "exited" })),
                                )
                                .await?;
                                break Ok(());
                            }
                            _ => {}
                        }
                        if stopped.load(std::sync::atomic::Ordering::SeqCst)
                            && request.method != methods::PROBE
                            && request.method != methods::CAPABILITIES
                        {
                            write_reply(
                                &mut output,
                                &HelperReply::error(request.id, &ComputerError::permission(
                                    codes::STOPPED_BY_USER,
                                    "the emergency stop is in force; a human must re-enable computer use",
                                )),
                            )
                            .await?;
                            continue;
                        }
                        if queue_tx.try_send(request).is_err() {
                            // The channel is full: the caller is queueing faster
                            // than the desktop answers. Say so rather than
                            // dropping the request silently.
                            write_reply(
                                &mut output,
                                &HelperReply::error(
                                    0,
                                    &ComputerError::conflict(
                                        "computer_helper_queue_full",
                                        "too many desktop actions are already waiting",
                                    ),
                                ),
                            )
                            .await?;
                        }
                    }
                }
            }
            reply = reply_rx.recv() => {
                if let Some(reply) = reply {
                    write_reply(&mut output, &reply).await?;
                }
            }
            _ = watchdog.tick(), if parent_pid.is_some() => {
                if let Some(expected) = parent_pid
                    && !parent_is_alive(expected)
                {
                    // The runtime died without closing the pipe. Releasing input
                    // is what keeps a crashed agent from leaving the user's
                    // keyboard holding a modifier down.
                    break Ok(());
                }
            }
            _ = &mut auth_deadline, if !authenticated => {
                break Err(ComputerError::permission(
                    "computer_helper_auth_timeout",
                    "the computer-use helper was never authenticated and exited",
                ));
            }
        }
    };
    stopped.store(true, std::sync::atomic::Ordering::SeqCst);
    worker.abort();
    release_input_before_exit(&engine).await;
    if let Some(owner) = &owner {
        owner.release();
    }
    outcome
}

/// Runs queued actions one at a time, stopping the moment the flag is set.
///
/// The worker is also the engine's idle clock. Every engine call goes through
/// it one at a time, so once `idle_after` passes with no request, nothing is in
/// flight and the engine can give back what it would rebuild on the next call.
/// A probe does not count as work: it never needs the daemon, and a settings
/// page that keeps asking must not keep one alive.
async fn action_worker(
    engine: Arc<dyn ComputerEngine>,
    mut queue: tokio::sync::mpsc::Receiver<HelperRequest>,
    replies: tokio::sync::mpsc::Sender<HelperReply>,
    stopped: Arc<std::sync::atomic::AtomicBool>,
    idle_after: Duration,
) {
    let mut release_due: Option<tokio::time::Instant> = None;
    loop {
        let next = match release_due {
            Some(deadline) => tokio::select! {
                request = queue.recv() => request,
                () = tokio::time::sleep_until(deadline) => {
                    release_due = None;
                    if let Err(error) = engine.release_idle_resources().await {
                        tracing::debug!(
                            target: "vibex_computer",
                            code = %error.code,
                            "the engine could not release its idle resources"
                        );
                    }
                    continue;
                }
            },
            None => queue.recv().await,
        };
        let Some(request) = next else {
            return;
        };
        if stopped.load(std::sync::atomic::Ordering::SeqCst) {
            let _ = replies
                .send(HelperReply::error(
                    request.id,
                    &ComputerError::permission(
                        codes::STOPPED_BY_USER,
                        "the emergency stop cleared this action before it ran",
                    ),
                ))
                .await;
            continue;
        }
        let counts_as_work =
            request.method != methods::PROBE && request.method != methods::CAPABILITIES;
        let reply = handle_helper_request(engine.as_ref(), request).await;
        if counts_as_work {
            release_due = Some(tokio::time::Instant::now() + idle_after);
        }
        if replies.send(reply).await.is_err() {
            return;
        }
    }
}

async fn handle_helper_request(engine: &dyn ComputerEngine, request: HelperRequest) -> HelperReply {
    let id = request.id;
    let result: ComputerResult<Value> = match request.method.as_str() {
        methods::PROBE => engine
            .probe()
            .await
            .map(|probe| serde_json::to_value(HelperProbe::from(probe)).unwrap_or(Value::Null)),
        methods::LIST_APPS => engine.list_apps().await.and_then(|apps| encode(&apps)),
        methods::GET_APP_STATE => match decode::<HelperStateParams>(&request.params) {
            Ok(params) => engine
                .get_app_state(EngineStateRequest {
                    app_id: params.app_id,
                    window_id: params.window_id,
                    max_elements: params
                        .max_elements
                        .unwrap_or(vibex_core::COMPUTER_OBSERVE_DEFAULT_MAX_ELEMENTS),
                    extended: params.extended,
                    screenshot: params.screenshot,
                })
                .await
                .and_then(|state| {
                    encode(&HelperAppState {
                        app: state.app,
                        window_id: state.window_id,
                        window_title: state.window_title,
                        tree_digest: state.tree_digest,
                        elements: state.elements.into_iter().map(Into::into).collect(),
                        truncated: state.truncated,
                        degraded: state.degraded,
                        degraded_reason: state.degraded_reason,
                        screenshot: state.screenshot,
                        window_bounds: state.window_bounds,
                    })
                }),
            Err(error) => Err(error),
        },
        methods::CLICK => match decode::<HelperClickParams>(&request.params) {
            Ok(params) => engine
                .click(EngineClick {
                    app_id: params.app_id,
                    window_id: params.window_id,
                    element_index: params.element_index,
                    point: params.point,
                    button: params.button,
                    click_count: params.click_count,
                    delivery: parse_delivery(&params.delivery),
                })
                .await
                .and_then(|result| encode(&HelperActionResult::from(result))),
            Err(error) => Err(error),
        },
        methods::TYPE_TEXT => match decode::<HelperTextParams>(&request.params) {
            Ok(params) => engine
                .type_text(EngineTypeText {
                    app_id: params.app_id,
                    window_id: params.window_id,
                    text: params.text,
                    delivery: parse_delivery(&params.delivery),
                })
                .await
                .and_then(|result| encode(&HelperActionResult::from(result))),
            Err(error) => Err(error),
        },
        methods::SET_VALUE => match decode::<HelperSetValueParams>(&request.params) {
            Ok(params) => engine
                .set_value(EngineSetValue {
                    app_id: params.app_id,
                    window_id: params.window_id,
                    element_index: params.element_index,
                    value: params.value,
                    delivery: parse_delivery(&params.delivery),
                })
                .await
                .and_then(|result| encode(&HelperActionResult::from(result))),
            Err(error) => Err(error),
        },
        methods::PRESS_KEY => match decode::<HelperKeyParams>(&request.params) {
            Ok(params) => engine
                .press_key(EnginePressKey {
                    app_id: params.app_id,
                    window_id: params.window_id,
                    key: params.key,
                    modifiers: params.modifiers,
                    delivery: parse_delivery(&params.delivery),
                })
                .await
                .and_then(|result| encode(&HelperActionResult::from(result))),
            Err(error) => Err(error),
        },
        methods::SCROLL => match decode::<HelperScrollParams>(&request.params) {
            Ok(params) => engine
                .scroll(EngineScroll {
                    app_id: params.app_id,
                    window_id: params.window_id,
                    element_index: params.element_index,
                    point: params.point,
                    delta_x: params.delta_x,
                    delta_y: params.delta_y,
                    delivery: parse_delivery(&params.delivery),
                })
                .await
                .and_then(|result| encode(&HelperActionResult::from(result))),
            Err(error) => Err(error),
        },
        methods::SCREENSHOT => {
            let app_id = request.params["app_id"].as_str();
            let window_id = request.params["window_id"].as_str();
            engine
                .screenshot(app_id, window_id)
                .await
                .and_then(|shot| encode(&shot))
        }
        methods::RELEASE_ALL_KEYS => engine.release_all_keys().await.map(|_| Value::Null),
        methods::USER_ACTIVITY => engine
            .user_activity_age_ms()
            .await
            .and_then(|age| encode(&age)),
        methods::LAUNCH_APP => match request.params["app_id"].as_str() {
            Some(app_id) => engine.launch_app(app_id).await.and_then(|app| encode(&app)),
            None => Err(ComputerError::validation(
                "computer_helper_request_invalid",
                "`app_id` is required",
            )),
        },
        methods::KILL_APP => match request.params["app_id"].as_str() {
            Some(app_id) => engine.kill_app(app_id).await.map(|_| Value::Null),
            None => Err(ComputerError::validation(
                "computer_helper_request_invalid",
                "`app_id` is required",
            )),
        },
        methods::CAPABILITIES => encode(&engine.capabilities().await),
        methods::DRAG => match decode::<EngineDrag>(&request.params) {
            Ok(params) => engine
                .drag(params)
                .await
                .and_then(|result| encode(&HelperActionResult::from(result))),
            Err(error) => Err(error),
        },
        methods::ZOOM_REGION => match decode::<EngineZoomRequest>(&request.params) {
            Ok(params) => engine
                .zoom_region(params)
                .await
                .and_then(|shot| encode(&shot)),
            Err(error) => Err(error),
        },
        methods::OBSERVE_DIFF => match decode::<EngineDiffRequest>(&request.params) {
            Ok(params) => engine.observe_diff(params).await.and_then(|obs| {
                encode(&HelperDiffObservation {
                    state: HelperAppState {
                        app: obs.state.app,
                        window_id: obs.state.window_id,
                        window_title: obs.state.window_title,
                        tree_digest: obs.state.tree_digest,
                        elements: obs.state.elements.into_iter().map(Into::into).collect(),
                        truncated: obs.state.truncated,
                        degraded: obs.state.degraded,
                        degraded_reason: obs.state.degraded_reason,
                        screenshot: obs.state.screenshot,
                        window_bounds: obs.state.window_bounds,
                    },
                    snapshot_id: obs.snapshot_id,
                    ui_tree_revision: obs.ui_tree_revision,
                    since_status: obs.since_status,
                    changed: obs.changed,
                    diff_markdown: obs.diff_markdown,
                })
            }),
            Err(error) => Err(error),
        },
        methods::CURSOR_POSITION => engine
            .cursor_position()
            .await
            .and_then(|point| encode(&point)),
        methods::AX_HIT_TEST => match decode::<(f64, f64)>(&request.params["point"]) {
            Ok(point) => engine.ax_hit_test(point).await.and_then(|hit| encode(&hit)),
            Err(error) => Err(error),
        },
        methods::SET_AGENT_CURSOR => match decode::<EngineAgentCursorCommand>(&request.params) {
            Ok(command) => engine.set_agent_cursor(command).await.map(|_| Value::Null),
            Err(error) => Err(error),
        },
        methods::VERIFY_STATE => match decode::<EngineVerifyRequest>(&request.params) {
            Ok(params) => engine
                .verify_state(params)
                .await
                .and_then(|result| encode(&result)),
            Err(error) => Err(error),
        },
        other => Err(ComputerError::validation(
            "computer_helper_method_unknown",
            format!("`{other}` is not a computer-use helper method"),
        )),
    };
    match result {
        Ok(result) => HelperReply::ok(id, result),
        Err(error) => HelperReply::error(id, &error),
    }
}

fn parse_delivery(value: &str) -> EngineDelivery {
    if value.eq_ignore_ascii_case("foreground") {
        EngineDelivery::Foreground
    } else {
        EngineDelivery::Background
    }
}

fn encode<T: Serialize>(value: &T) -> ComputerResult<Value> {
    serde_json::to_value(value).map_err(|error| {
        ComputerError::process(
            codes::HELPER_FAILED,
            "a computer-use result could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })
}

fn decode<T: for<'de> Deserialize<'de>>(value: &Value) -> ComputerResult<T> {
    serde_json::from_value(value.clone()).map_err(|error| {
        ComputerError::validation(
            "computer_helper_request_invalid",
            "a computer-use helper request was malformed",
        )
        .with_diagnostic("error", error.to_string())
    })
}

fn parse_helper_request(line: &str) -> Result<HelperRequest, String> {
    serde_json::from_str::<HelperRequest>(line).map_err(|error| error.to_string())
}

async fn write_reply<W: tokio::io::AsyncWrite + Unpin>(
    output: &mut W,
    reply: &HelperReply,
) -> ComputerResult<()> {
    let mut encoded = serde_json::to_vec(reply).map_err(|error| {
        ComputerError::process(codes::HELPER_FAILED, "a helper reply could not be encoded")
            .with_diagnostic("error", error.to_string())
    })?;
    encoded.push(b'\n');
    output.write_all(&encoded).await.map_err(|error| {
        ComputerError::process(
            codes::HELPER_FAILED,
            "the computer-use helper could not write its reply stream",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    output.flush().await.map_err(|error| {
        ComputerError::process(
            codes::HELPER_FAILED,
            "the computer-use helper could not flush its reply stream",
        )
        .with_diagnostic("error", error.to_string())
    })
}

async fn release_input_before_exit(engine: &Arc<dyn ComputerEngine>) {
    if let Err(error) = engine.release_all_keys().await {
        tracing::warn!(
            target: "vibex_computer",
            code = %error.code,
            "the computer-use helper could not release held input while exiting"
        );
    }
}

fn parent_is_alive(expected_pid: u32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: `getppid` takes no arguments, touches no memory and cannot
        // fail.
        unsafe { libc::getppid() as u32 == expected_pid }
    }
    #[cfg(windows)]
    {
        windows_process_is_alive(expected_pid)
    }
    #[cfg(all(not(unix), not(windows)))]
    {
        let _ = expected_pid;
        // Without a parent probe, rely on stdin EOF rather than killing the
        // helper immediately on the first watchdog tick.
        true
    }
}

/// The runtime's view of its helper process.
///
/// The helper is spawned by the runtime and killed by the runtime. Nothing else
/// may own it: on macOS the OS attaches the screen and accessibility grants to
/// the spawning process chain, so a gateway that started it would hand the
/// grants to the wrong identity.
pub struct HelperEngine {
    command: PathBuf,
    args: Vec<String>,
    token: String,
    driver: Option<PathBuf>,
    owner_file: Option<PathBuf>,
    env: Vec<(String, String)>,
    /// How long one request may take. Settings own this, because a desktop
    /// action that never settles holds the Agent's whole turn.
    timeout: Duration,
    connection: Mutex<Option<HelperConnection>>,
    next_id: std::sync::atomic::AtomicU64,
    state: Mutex<HelperState>,
    /// The pid the helper must see as its parent, so a helper that outlives the
    /// runtime exits on its own.
    parent_pid: u32,
    /// Set once `shutdown` begins so queued or late callers bail out instead of
    /// spawning a replacement helper process.
    closed: std::sync::atomic::AtomicBool,
}

impl std::fmt::Debug for HelperEngine {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HelperEngine")
            .field("command", &self.command)
            .field("has_driver", &self.driver.is_some())
            .finish()
    }
}

struct HelperConnection {
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    stdout: BufReader<tokio::process::ChildStdout>,
}

impl HelperEngine {
    /// Builds a helper client. Nothing is spawned until the first call.
    pub fn new(command: impl Into<PathBuf>, token: impl Into<String>) -> Self {
        Self {
            command: command.into(),
            args: vec!["--computer-helper".to_string()],
            token: token.into(),
            driver: None,
            owner_file: None,
            env: Vec::new(),
            timeout: HELPER_REQUEST_TIMEOUT,
            connection: Mutex::new(None),
            next_id: std::sync::atomic::AtomicU64::new(1),
            state: Mutex::new(HelperState::Unauthenticated),
            parent_pid: std::process::id(),
            closed: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub fn with_driver(mut self, driver: Option<PathBuf>) -> Self {
        self.driver = driver;
        self
    }

    pub fn with_owner_file(mut self, path: Option<PathBuf>) -> Self {
        self.owner_file = path;
        self
    }

    pub fn with_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    /// Sets how long one request may take.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// How long one request may take.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// The helper's last known state.
    pub async fn state(&self) -> HelperState {
        *self.state.lock().await
    }

    async fn ensure_connection(
        &self,
    ) -> ComputerResult<tokio::sync::MutexGuard<'_, Option<HelperConnection>>> {
        if self.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(ComputerError::process(
                codes::HELPER_FAILED,
                "the computer-use helper has been shut down",
            ));
        }
        let mut guard = self.connection.lock().await;
        if self.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(ComputerError::process(
                codes::HELPER_FAILED,
                "the computer-use helper has been shut down",
            ));
        }
        if guard.is_some() {
            return Ok(guard);
        }
        let mut command = tokio::process::Command::new(&self.command);
        command
            .args(&self.args)
            .env(HELPER_TOKEN_ENV, &self.token)
            .env(HELPER_PARENT_PID_ENV, self.parent_pid.to_string())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            const WINDOWS_CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(WINDOWS_CREATE_NO_WINDOW);
        }
        if let Some(driver) = &self.driver {
            command.env(HELPER_DRIVER_ENV, driver);
        }
        if let Some(owner) = &self.owner_file {
            command.env(HELPER_OWNER_FILE_ENV, owner);
        }
        for (key, value) in &self.env {
            command.env(key, value);
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let tokio_handle = tokio::runtime::Handle::try_current().ok();
        let mut child =
            vibex_core::process_environment::spawn_on_parent_death_signal_thread(move || {
                #[cfg(any(target_os = "linux", target_os = "android"))]
                let _enter = tokio_handle.as_ref().map(tokio::runtime::Handle::enter);
                vibex_core::process_environment::attach_parent_death_signal(command.as_std_mut());
                command.spawn()
            })
            .map_err(|error| {
                ComputerError::process(
                    codes::HELPER_FAILED,
                    "the computer-use helper could not be started",
                )
                .with_diagnostic("error", error.to_string())
            })?;
        let Some(stdin) = child.stdin.take() else {
            reap_helper_child(&mut child).await;
            return Err(ComputerError::process(
                codes::HELPER_FAILED,
                "the computer-use helper has no request pipe",
            ));
        };
        let Some(stdout) = child.stdout.take() else {
            reap_helper_child(&mut child).await;
            return Err(ComputerError::process(
                codes::HELPER_FAILED,
                "the computer-use helper has no reply pipe",
            ));
        };
        let mut connection = HelperConnection {
            child,
            stdin,
            stdout: BufReader::new(stdout),
        };
        // The handshake is what turns a spawned process into an owned one.
        // The runtime holds the capability secret; the helper receives only the
        // derived token, so the secret never crosses the process boundary.
        let hello = HelperRequest {
            id: 0,
            method: methods::HELLO.to_string(),
            params: json!({ "token": self.token }),
        };
        let hello_timeout = self.timeout.min(HELPER_REQUEST_TIMEOUT);
        let reply = match exchange(&mut connection, &hello, hello_timeout).await {
            Ok(reply) => reply,
            Err(error) => {
                teardown_helper_connection(connection).await;
                *self.state.lock().await = HelperState::Exited;
                return Err(error);
            }
        };
        if let Err(error) = reply.into_result() {
            teardown_helper_connection(connection).await;
            *self.state.lock().await = HelperState::Exited;
            return Err(error);
        }
        *self.state.lock().await = HelperState::Ready;
        *guard = Some(connection);
        Ok(guard)
    }

    /// Sends one request, restarting a helper that died once.
    async fn call(&self, method: &str, params: Value) -> ComputerResult<Value> {
        let id = self
            .next_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let request = HelperRequest {
            id,
            method: method.to_string(),
            params,
        };
        let mut attempt = 0;
        loop {
            let mut guard = self.ensure_connection().await?;
            let connection = guard.as_mut().expect("the connection was just ensured");
            match exchange(connection, &request, self.timeout).await {
                Ok(reply) => match reply.into_result() {
                    Ok(result) => return Ok(result),
                    Err(error) => {
                        // The helper answered; if it answered "stopped" the
                        // caller needs that code, not a restart.
                        return Err(error);
                    }
                },
                Err(error) => {
                    if let Some(failed_connection) = guard.take() {
                        teardown_helper_connection(failed_connection).await;
                    }
                    *self.state.lock().await = HelperState::Exited;
                    if self.closed.load(std::sync::atomic::Ordering::SeqCst)
                        || attempt >= HELPER_RESTART_ATTEMPTS
                    {
                        return Err(error);
                    }
                    attempt += 1;
                    tracing::warn!(
                        target: "vibex_computer",
                        code = %error.code,
                        "the computer-use helper died; restarting it once"
                    );
                }
            }
        }
    }

    /// Asks the helper to stop and release input, without killing it.
    ///
    /// The process stays alive deliberately: restarting it would re-run the
    /// platform permission handshake, and the stop contract only needs it to be
    /// input-incapable.
    pub async fn stop(&self) -> ComputerResult<()> {
        let result = self.call(methods::STOP, json!({})).await.map(|_| ());
        if result.is_ok() {
            *self.state.lock().await = HelperState::Stopped;
        }
        result
    }

    /// Re-enables a stopped helper after a human confirmed.
    pub async fn resume(&self) -> ComputerResult<()> {
        let result = self.call(methods::RESUME, json!({})).await.map(|_| ());
        if result.is_ok() {
            *self.state.lock().await = HelperState::Ready;
        }
        result
    }

    /// Releases held input even when the helper cannot answer a normal call.
    pub async fn release_all_keys(&self) -> ComputerResult<()> {
        self.call(methods::RELEASE_ALL_KEYS, json!({}))
            .await
            .map(|_| ())
    }

    /// Terminates the helper. Safe to call twice.
    pub async fn shutdown(&self) {
        self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
        let mut guard = self.connection.lock().await;
        if let Some(mut connection) = guard.take() {
            let request = HelperRequest {
                id: u64::MAX,
                method: methods::SHUTDOWN.to_string(),
                params: Value::Null,
            };
            let _ = exchange(&mut connection, &request, Duration::from_secs(2)).await;
            teardown_helper_connection(connection).await;
        }
        *self.state.lock().await = HelperState::Exited;
    }
}

async fn reap_helper_child(child: &mut tokio::process::Child) {
    let _ = child.start_kill();
    let _ = tokio::time::timeout(HELPER_TEARDOWN_WAIT_TIMEOUT, child.wait()).await;
}

async fn teardown_helper_connection(mut connection: HelperConnection) {
    drop(connection.stdin);
    drop(connection.stdout);
    reap_helper_child(&mut connection.child).await;
}

async fn read_bounded_helper_line<R>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<usize>
where
    R: AsyncBufRead + Unpin,
{
    let mut total_read = 0usize;
    loop {
        let available = match reader.fill_buf().await {
            Ok(available) => available,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            return Ok(total_read);
        }
        let (to_take, found_newline) = match available.iter().position(|&byte| byte == b'\n') {
            Some(pos) => (pos + 1, true),
            None => (available.len(), false),
        };
        let remaining = max_bytes.saturating_sub(total_read);
        if to_take > remaining {
            reader.consume(remaining);
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "the computer-use helper reply exceeded maximum frame size",
            ));
        }
        buf.extend_from_slice(&available[..to_take]);
        reader.consume(to_take);
        total_read += to_take;
        if found_newline {
            return Ok(total_read);
        }
    }
}

async fn exchange(
    connection: &mut HelperConnection,
    request: &HelperRequest,
    timeout: Duration,
) -> ComputerResult<HelperReply> {
    let mut encoded = serde_json::to_vec(request).map_err(|error| {
        ComputerError::validation(
            "computer_helper_request_invalid",
            "a computer-use helper request could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    encoded.push(b'\n');
    let exchange = async {
        connection.stdin.write_all(&encoded).await?;
        connection.stdin.flush().await?;
        let mut buf = Vec::new();
        let read = read_bounded_helper_line(
            &mut connection.stdout,
            &mut buf,
            MAX_HELPER_REPLY_LINE_BYTES,
        )
        .await?;
        if read == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "the helper closed its reply stream",
            ));
        }
        std::str::from_utf8(&buf).map_err(|error| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("the helper returned invalid UTF-8: {error}"),
            )
        })?;
        Ok::<_, std::io::Error>(buf)
    };
    let buf = tokio::time::timeout(timeout, exchange)
        .await
        .map_err(|_| {
            ComputerError::process(
                "computer_helper_timeout",
                "the computer-use helper did not answer before its deadline",
            )
            .with_diagnostic("method", request.method.clone())
        })?
        .map_err(|error| {
            ComputerError::process(
                codes::HELPER_FAILED,
                "the computer-use helper channel broke",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    let line = std::str::from_utf8(&buf).map_err(|error| {
        ComputerError::process(
            codes::HELPER_FAILED,
            "the computer-use helper returned an unreadable reply",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    serde_json::from_str::<HelperReply>(line.trim()).map_err(|error| {
        ComputerError::process(
            codes::HELPER_FAILED,
            "the computer-use helper returned an unreadable reply",
        )
        .with_diagnostic("error", error.to_string())
    })
}

#[async_trait]
impl ComputerEngine for HelperEngine {
    async fn probe(&self) -> ComputerResult<EngineProbe> {
        let value = self.call(methods::PROBE, json!({})).await?;
        let probe: HelperProbe = serde_json::from_value(value).map_err(|error| {
            ComputerError::process(
                codes::HELPER_FAILED,
                "the computer-use helper returned an unreadable readiness report",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        Ok(EngineProbe {
            engine: probe.engine,
            platform: probe.platform,
            permissions: probe.permissions,
            tool_surface: probe.tool_surface,
            degraded: probe.degraded,
            unavailable_reason: probe.unavailable_reason,
            detail: probe.detail,
        })
    }

    async fn list_apps(&self) -> ComputerResult<Vec<ComputerApplication>> {
        let value = self.call(methods::LIST_APPS, json!({})).await?;
        serde_json::from_value(value).map_err(|error| {
            ComputerError::process(
                codes::HELPER_FAILED,
                "the computer-use helper returned an unreadable application list",
            )
            .with_diagnostic("error", error.to_string())
        })
    }

    async fn get_app_state(&self, request: EngineStateRequest) -> ComputerResult<EngineAppState> {
        let value = self
            .call(
                methods::GET_APP_STATE,
                json!({
                    "app_id": request.app_id,
                    "window_id": request.window_id,
                    "max_elements": request.max_elements,
                    "extended": request.extended,
                    "screenshot": request.screenshot,
                }),
            )
            .await?;
        let state: HelperAppState = serde_json::from_value(value).map_err(|error| {
            ComputerError::process(
                codes::HELPER_FAILED,
                "the computer-use helper returned an unreadable application state",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        Ok(EngineAppState {
            app: state.app,
            window_id: state.window_id,
            window_title: state.window_title,
            tree_digest: state.tree_digest,
            elements: state.elements.into_iter().map(Into::into).collect(),
            truncated: state.truncated,
            degraded: state.degraded,
            degraded_reason: state.degraded_reason,
            screenshot: state.screenshot,
            window_bounds: state.window_bounds,
        })
    }

    async fn click(&self, request: EngineClick) -> ComputerResult<EngineActionResult> {
        let value = self
            .call(
                methods::CLICK,
                json!({
                    "app_id": request.app_id,
                    "window_id": request.window_id,
                    "element_index": request.element_index,
                    "point": request.point,
                    "button": request.button,
                    "click_count": request.click_count,
                    "delivery": request.delivery.as_str(),
                }),
            )
            .await?;
        decode_action(value)
    }

    async fn type_text(&self, request: EngineTypeText) -> ComputerResult<EngineActionResult> {
        let value = self
            .call(
                methods::TYPE_TEXT,
                json!({
                    "app_id": request.app_id,
                    "window_id": request.window_id,
                    "text": request.text,
                    "delivery": request.delivery.as_str(),
                }),
            )
            .await?;
        decode_action(value)
    }

    async fn set_value(&self, request: EngineSetValue) -> ComputerResult<EngineActionResult> {
        let value = self
            .call(
                methods::SET_VALUE,
                json!({
                    "app_id": request.app_id,
                    "window_id": request.window_id,
                    "element_index": request.element_index,
                    "value": request.value,
                    "delivery": request.delivery.as_str(),
                }),
            )
            .await?;
        decode_action(value)
    }

    async fn press_key(&self, request: EnginePressKey) -> ComputerResult<EngineActionResult> {
        let value = self
            .call(
                methods::PRESS_KEY,
                json!({
                    "app_id": request.app_id,
                    "window_id": request.window_id,
                    "key": request.key,
                    "modifiers": request.modifiers,
                    "delivery": request.delivery.as_str(),
                }),
            )
            .await?;
        decode_action(value)
    }

    async fn scroll(&self, request: EngineScroll) -> ComputerResult<EngineActionResult> {
        let value = self
            .call(
                methods::SCROLL,
                json!({
                    "app_id": request.app_id,
                    "window_id": request.window_id,
                    "element_index": request.element_index,
                    "point": request.point,
                    "delta_x": request.delta_x,
                    "delta_y": request.delta_y,
                    "delivery": request.delivery.as_str(),
                }),
            )
            .await?;
        decode_action(value)
    }

    async fn screenshot(
        &self,
        app_id: Option<&str>,
        window_id: Option<&str>,
    ) -> ComputerResult<Option<ComputerScreenshot>> {
        let value = self
            .call(
                methods::SCREENSHOT,
                json!({ "app_id": app_id, "window_id": window_id }),
            )
            .await?;
        serde_json::from_value(value).map_err(|error| {
            ComputerError::process(
                codes::HELPER_FAILED,
                "the computer-use helper returned an unreadable screenshot",
            )
            .with_diagnostic("error", error.to_string())
        })
    }

    async fn release_all_keys(&self) -> ComputerResult<()> {
        self.call(methods::RELEASE_ALL_KEYS, json!({}))
            .await
            .map(|_| ())
    }

    async fn user_activity_age_ms(&self) -> ComputerResult<Option<i64>> {
        let value = self.call(methods::USER_ACTIVITY, json!({})).await?;
        serde_json::from_value(value).map_err(|error| {
            ComputerError::process(
                codes::HELPER_FAILED,
                "the computer-use helper returned an unreadable activity age",
            )
            .with_diagnostic("error", error.to_string())
        })
    }

    async fn launch_app(&self, app_id: &str) -> ComputerResult<ComputerApplication> {
        let value = self
            .call(methods::LAUNCH_APP, json!({ "app_id": app_id }))
            .await?;
        serde_json::from_value(value).map_err(|error| {
            ComputerError::process(
                codes::HELPER_FAILED,
                "the computer-use helper returned an unreadable application",
            )
            .with_diagnostic("error", error.to_string())
        })
    }

    async fn kill_app(&self, app_id: &str) -> ComputerResult<()> {
        self.call(methods::KILL_APP, json!({ "app_id": app_id }))
            .await
            .map(|_| ())
    }

    async fn capabilities(&self) -> EngineCapabilities {
        self.call(methods::CAPABILITIES, json!({}))
            .await
            .ok()
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default()
    }

    async fn drag(&self, request: EngineDrag) -> ComputerResult<EngineActionResult> {
        let params = encode(&request)?;
        let value = self.call(methods::DRAG, params).await?;
        decode_action(value)
    }

    async fn zoom_region(
        &self,
        request: EngineZoomRequest,
    ) -> ComputerResult<Option<ComputerScreenshot>> {
        let params = encode(&request)?;
        let value = self.call(methods::ZOOM_REGION, params).await?;
        serde_json::from_value(value).map_err(|error| {
            ComputerError::process(
                codes::HELPER_FAILED,
                "the computer-use helper returned an unreadable zoom screenshot",
            )
            .with_diagnostic("error", error.to_string())
        })
    }

    async fn observe_diff(
        &self,
        request: EngineDiffRequest,
    ) -> ComputerResult<EngineDiffObservation> {
        let params = encode(&request)?;
        let value = self.call(methods::OBSERVE_DIFF, params).await?;
        let obs: HelperDiffObservation = serde_json::from_value(value).map_err(|error| {
            ComputerError::process(
                codes::HELPER_FAILED,
                "the computer-use helper returned an unreadable diff observation",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        Ok(EngineDiffObservation {
            state: EngineAppState {
                app: obs.state.app,
                window_id: obs.state.window_id,
                window_title: obs.state.window_title,
                tree_digest: obs.state.tree_digest,
                elements: obs.state.elements.into_iter().map(Into::into).collect(),
                truncated: obs.state.truncated,
                degraded: obs.state.degraded,
                degraded_reason: obs.state.degraded_reason,
                screenshot: obs.state.screenshot,
                window_bounds: obs.state.window_bounds,
            },
            snapshot_id: obs.snapshot_id,
            ui_tree_revision: obs.ui_tree_revision,
            since_status: obs.since_status,
            changed: obs.changed,
            diff_markdown: obs.diff_markdown,
        })
    }

    async fn cursor_position(&self) -> ComputerResult<Option<(f64, f64)>> {
        let value = self.call(methods::CURSOR_POSITION, json!({})).await?;
        serde_json::from_value(value).map_err(|error| {
            ComputerError::process(
                codes::HELPER_FAILED,
                "the computer-use helper returned an unreadable cursor position",
            )
            .with_diagnostic("error", error.to_string())
        })
    }

    async fn ax_hit_test(&self, point: (f64, f64)) -> ComputerResult<EngineCursorHit> {
        let value = self
            .call(methods::AX_HIT_TEST, json!({ "point": point }))
            .await?;
        serde_json::from_value(value).map_err(|error| {
            ComputerError::process(
                codes::HELPER_FAILED,
                "the computer-use helper returned an unreadable cursor hit test",
            )
            .with_diagnostic("error", error.to_string())
        })
    }

    async fn set_agent_cursor(&self, command: EngineAgentCursorCommand) -> ComputerResult<()> {
        let params = encode(&command)?;
        self.call(methods::SET_AGENT_CURSOR, params)
            .await
            .map(|_| ())
    }

    async fn verify_state(
        &self,
        request: EngineVerifyRequest,
    ) -> ComputerResult<EngineVerifyResult> {
        let params = encode(&request)?;
        let value = self.call(methods::VERIFY_STATE, params).await?;
        serde_json::from_value(value).map_err(|error| {
            ComputerError::process(
                codes::HELPER_FAILED,
                "the computer-use helper returned an unreadable verification result",
            )
            .with_diagnostic("error", error.to_string())
        })
    }
}

fn decode_action(value: Value) -> ComputerResult<EngineActionResult> {
    let result: HelperActionResult = serde_json::from_value(value).map_err(|error| {
        ComputerError::process(
            codes::HELPER_FAILED,
            "the computer-use helper returned an unreadable action result",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    Ok(result.into())
}

/// Maximum Unix domain socket path length kept safely below the ~104-108 byte
/// `sockaddr_un.sun_path` ceiling on Linux and macOS.
#[cfg(unix)]
const MAX_VIRTUAL_DESKTOP_SOCKET_BYTES: usize = 96;

fn non_empty_absolute_dir(raw: Option<std::ffi::OsString>) -> Option<PathBuf> {
    raw.filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn fits_virtual_desktop_socket_limit(dir: &Path, socket_name: &str) -> bool {
    #[cfg(unix)]
    {
        dir.join(socket_name).as_os_str().as_encoded_bytes().len()
            < MAX_VIRTUAL_DESKTOP_SOCKET_BYTES
    }
    #[cfg(not(unix))]
    {
        let _ = (dir, socket_name);
        true
    }
}

fn resolve_default_virtual_desktop_dir_from(
    pid: u32,
    vibex_home: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
    tmpdir: Option<std::ffi::OsString>,
    fallback_temp: PathBuf,
) -> PathBuf {
    let socket_name = format!("cua-vdesk-{pid}.sock");

    if let Some(vibex_home) = non_empty_absolute_dir(vibex_home) {
        let candidate = vibex_home.join("tmp").join("vdesk");
        if fits_virtual_desktop_socket_limit(&candidate, &socket_name) {
            return candidate;
        }
    }

    let home_dir = non_empty_absolute_dir(home);
    if let Some(home_dir) = &home_dir {
        let candidate = home_dir.join(".vibex").join("tmp").join("vdesk");
        if fits_virtual_desktop_socket_limit(&candidate, &socket_name) {
            return candidate;
        }
    }

    #[cfg(unix)]
    let uid_dir = {
        // SAFETY: `geteuid` has no preconditions and returns the effective UID.
        format!("vibex-vdesk-{}", unsafe { libc::geteuid() })
    };
    #[cfg(not(unix))]
    let uid_dir = "vibex-vdesk".to_string();

    if let Some(tmpdir) = non_empty_absolute_dir(tmpdir) {
        let candidate = tmpdir.join(&uid_dir);
        if fits_virtual_desktop_socket_limit(&candidate, &socket_name) {
            return candidate;
        }
    }

    if let Some(home_dir) = &home_dir {
        let candidate = home_dir.join("tmp").join(&uid_dir);
        if fits_virtual_desktop_socket_limit(&candidate, &socket_name) {
            return candidate;
        }
    }

    fallback_temp.join(uid_dir)
}

fn default_virtual_desktop_dir() -> PathBuf {
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    #[cfg(not(windows))]
    let home = std::env::var_os("HOME");
    resolve_default_virtual_desktop_dir_from(
        std::process::id(),
        std::env::var_os("VIBEX_HOME"),
        home,
        std::env::var_os("TMPDIR"),
        std::env::temp_dir(),
    )
}

/// Runs the helper entry point from its environment, until its parent goes
/// away.
///
/// Both binaries that may host the runtime call this, so the helper has exactly
/// one implementation: the process that spawns it is the process the operating
/// system attaches its screen and accessibility grants to, and a second copy of
/// this wiring is a second place to get that wrong.
pub fn run_helper_from_environment() -> Result<(), String> {
    let configuration = helper_config_from_environment().map_err(|error| error.to_string())?;
    let driver = crate::driver::CuaDriverCli::new(
        configuration
            .driver
            .clone()
            .unwrap_or_else(|| PathBuf::from(crate::driver::DRIVER_COMMAND)),
    );
    let wants_virtual_desktop = std::env::var(crate::virtual_desktop::HELPER_VIRTUAL_DESKTOP_ENV)
        .ok()
        .as_deref()
        == Some("1");
    let virtual_desktop = if wants_virtual_desktop {
        let state_dir = std::env::var_os(crate::virtual_desktop::HELPER_VIRTUAL_DESKTOP_DIR_ENV)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(default_virtual_desktop_dir);
        match crate::virtual_desktop::VirtualDesktop::start(&state_dir) {
            Ok(Some(desktop)) => Some(desktop),
            Ok(None) => None,
            Err(error) => {
                tracing::warn!(
                    target: "vibex_computer",
                    error = %error,
                    "virtual desktop could not start; falling back to host desktop"
                );
                None
            }
        }
    } else {
        None
    };
    let engine: Arc<dyn ComputerEngine> = match virtual_desktop {
        Some(desktop) => Arc::new(crate::virtual_desktop::VirtualDesktopEngine::new(
            driver, desktop,
        )),
        None => {
            let mut driver = driver;
            if let Some(enabled) =
                std::env::var_os(vibex_core::ComputerPlatform::wayland_opt_in_variable())
            {
                driver = driver.with_env(
                    vibex_core::ComputerPlatform::wayland_opt_in_variable(),
                    enabled.to_string_lossy().to_string(),
                );
            }
            Arc::new(driver)
        }
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|error| format!("failed to start the helper runtime: {error}"))?;
    runtime.block_on(async move {
        // The protocol is newline-delimited JSON over the helper's own standard
        // streams, so the parent's death is visible as EOF.
        let stdin = tokio::io::BufReader::new(tokio::io::stdin());
        let stdout = tokio::io::stdout();
        run_helper_with_engine(
            engine,
            configuration.token,
            configuration.owner,
            configuration.parent_pid,
            stdin,
            stdout,
        )
        .await
        .map_err(|error| error.to_string())
    })
}

/// Everything the helper needs to start, read from its environment.
pub struct HelperConfiguration {
    /// The token a client must present in its handshake.
    pub token: String,
    /// The driver executable, when the runtime pinned one.
    pub driver: Option<PathBuf>,
    /// The single-owner lock the helper claims.
    pub owner: Option<HelperOwnerLock>,
    /// The pid the helper must see as its parent.
    pub parent_pid: Option<u32>,
}

/// Reads the helper configuration from the environment. Used by the
/// `--computer-helper` entry point.
pub fn helper_config_from_environment() -> ComputerResult<HelperConfiguration> {
    let token = std::env::var(HELPER_TOKEN_ENV).map_err(|_| {
        ComputerError::validation(
            "computer_helper_config_missing",
            format!("{HELPER_TOKEN_ENV} is not set"),
        )
    })?;
    if token.trim().is_empty() {
        return Err(ComputerError::validation(
            "computer_helper_config_missing",
            "the computer-use helper token must not be empty",
        ));
    }
    let driver = std::env::var_os(HELPER_DRIVER_ENV).map(PathBuf::from);
    let owner = std::env::var_os(HELPER_OWNER_FILE_ENV)
        .map(PathBuf::from)
        .map(HelperOwnerLock::new);
    let parent = std::env::var(HELPER_PARENT_PID_ENV)
        .ok()
        .and_then(|value| value.trim().parse::<u32>().ok());
    Ok(HelperConfiguration {
        token,
        driver,
        owner,
        parent_pid: parent,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::FixtureEngine;
    use tokio::io::{AsyncWriteExt, BufReader as TokioBufReader};

    #[test]
    fn owner_locks_refuse_a_live_owner_and_replace_a_dead_one() {
        let directory = tempfile::tempdir().unwrap();
        let lock = HelperOwnerLock::new(directory.path().join("helper.owner"));
        lock.claim().unwrap();
        // The same process may re-claim.
        lock.claim().unwrap();
        lock.release();
        assert!(!lock.path().exists());

        // A pid that cannot be alive is treated as stale.
        std::fs::write(lock.path(), "2147483646").unwrap();
        lock.claim().unwrap();
        lock.release();
    }

    #[tokio::test]
    async fn the_helper_refuses_everything_before_the_handshake() {
        let (client, server) = tokio::io::duplex(4096);
        let (server_read, server_write) = tokio::io::split(server);
        let engine = Arc::new(FixtureEngine::default());
        let task = tokio::spawn(run_helper_with_engine(
            engine,
            vibex_core::computer_helper_token("cap_test"),
            None,
            None,
            server_read,
            server_write,
        ));
        let (client_read, mut client_write) = tokio::io::split(client);
        let mut reader = TokioBufReader::new(client_read).lines();

        client_write
            .write_all(b"{\"id\":1,\"method\":\"list_apps\"}\n")
            .await
            .unwrap();
        let line = reader.next_line().await.unwrap().unwrap();
        let reply: HelperReply = serde_json::from_str(&line).unwrap();
        assert!(!reply.ok);
        assert_eq!(
            reply.error.as_ref().unwrap().code,
            "computer_helper_unauthorized"
        );

        // A bad token is refused too.
        client_write
            .write_all(b"{\"id\":2,\"method\":\"hello\",\"params\":{\"token\":\"htok_nope\"}}\n")
            .await
            .unwrap();
        let line = reader.next_line().await.unwrap().unwrap();
        let reply: HelperReply = serde_json::from_str(&line).unwrap();
        assert!(!reply.ok);

        let good = json!({ "id": 3, "method": "hello", "params": { "token": vibex_core::computer_helper_token("cap_test") } });
        client_write
            .write_all(format!("{good}\n").as_bytes())
            .await
            .unwrap();
        let line = reader.next_line().await.unwrap().unwrap();
        let reply: HelperReply = serde_json::from_str(&line).unwrap();
        assert!(reply.ok);

        client_write
            .write_all(b"{\"id\":4,\"method\":\"list_apps\"}\n")
            .await
            .unwrap();
        let line = reader.next_line().await.unwrap().unwrap();
        let reply: HelperReply = serde_json::from_str(&line).unwrap();
        assert!(reply.ok);
        let apps: Vec<ComputerApplication> = serde_json::from_value(reply.result.unwrap()).unwrap();
        assert!(!apps.is_empty());

        // Both halves must go: `split` keeps the stream open until the last
        // handle drops, and the helper treats EOF as "the runtime is gone".
        drop(reader);
        drop(client_write);
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_stop_releases_input_and_refuses_further_actions_until_resume() {
        let (client, server) = tokio::io::duplex(8192);
        let (server_read, server_write) = tokio::io::split(server);
        let engine = Arc::new(FixtureEngine::default());
        let task = tokio::spawn(run_helper_with_engine(
            engine.clone(),
            vibex_core::computer_helper_token("cap_test"),
            None,
            None,
            server_read,
            server_write,
        ));
        let (client_read, mut client_write) = tokio::io::split(client);
        let mut reader = TokioBufReader::new(client_read).lines();
        let send = |value: Value| {
            let mut bytes = serde_json::to_vec(&value).unwrap();
            bytes.push(b'\n');
            bytes
        };
        client_write
            .write_all(&send(json!({ "id": 1, "method": "hello", "params": { "token": vibex_core::computer_helper_token("cap_test") } })))
            .await
            .unwrap();
        let _ = reader.next_line().await.unwrap().unwrap();

        client_write
            .write_all(&send(json!({ "id": 2, "method": "stop" })))
            .await
            .unwrap();
        let line = reader.next_line().await.unwrap().unwrap();
        let reply: HelperReply = serde_json::from_str(&line).unwrap();
        assert!(reply.ok);
        assert!(
            engine
                .released_keys
                .load(std::sync::atomic::Ordering::SeqCst)
        );

        client_write
            .write_all(&send(json!({ "id": 3, "method": "list_apps" })))
            .await
            .unwrap();
        let line = reader.next_line().await.unwrap().unwrap();
        let reply: HelperReply = serde_json::from_str(&line).unwrap();
        assert!(!reply.ok);
        assert_eq!(reply.error.as_ref().unwrap().code, codes::STOPPED_BY_USER);

        client_write
            .write_all(&send(json!({ "id": 4, "method": "resume" })))
            .await
            .unwrap();
        let line = reader.next_line().await.unwrap().unwrap();
        let reply: HelperReply = serde_json::from_str(&line).unwrap();
        assert!(reply.ok);
        client_write
            .write_all(&send(json!({ "id": 5, "method": "list_apps" })))
            .await
            .unwrap();
        let line = reader.next_line().await.unwrap().unwrap();
        let reply: HelperReply = serde_json::from_str(&line).unwrap();
        assert!(reply.ok);

        drop(reader);
        drop(client_write);
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_closed_request_pipe_releases_input() {
        let (client, server) = tokio::io::duplex(4096);
        let (server_read, server_write) = tokio::io::split(server);
        let engine = Arc::new(FixtureEngine::default());
        let task = tokio::spawn(run_helper_with_engine(
            engine.clone(),
            vibex_core::computer_helper_token("cap_test"),
            None,
            None,
            server_read,
            server_write,
        ));
        drop(client);
        task.await.unwrap().unwrap();
        assert!(
            engine
                .released_keys
                .load(std::sync::atomic::Ordering::SeqCst)
        );
    }

    #[tokio::test]
    async fn requests_round_trip_through_the_client() {
        // A helper without a driver process: the fixture engine is mounted in
        // process, which is exactly what the protocol is for.
        let (runtime_side, helper_side) = tokio::io::duplex(16384);
        let (helper_read, helper_write) = tokio::io::split(helper_side);
        let engine = Arc::new(FixtureEngine::default());
        let helper = tokio::spawn(run_helper_with_engine(
            engine,
            vibex_core::computer_helper_token("cap_test"),
            None,
            None,
            helper_read,
            helper_write,
        ));
        // Drive the client half directly through the protocol.
        let (client_read, mut client_write) = tokio::io::split(runtime_side);
        let mut reader = TokioBufReader::new(client_read).lines();
        let send = |value: Value| {
            let mut bytes = serde_json::to_vec(&value).unwrap();
            bytes.push(b'\n');
            bytes
        };
        client_write
            .write_all(&send(json!({ "id": 1, "method": "hello", "params": { "token": vibex_core::computer_helper_token("cap_test") } })))
            .await
            .unwrap();
        let line = reader.next_line().await.unwrap().unwrap();
        assert!(serde_json::from_str::<HelperReply>(&line).unwrap().ok);
        client_write
            .write_all(&send(json!({
                "id": 2,
                "method": "get_app_state",
                "params": { "app_id": "com.example.notes", "window_id": "w1" }
            })))
            .await
            .unwrap();
        let line = reader.next_line().await.unwrap().unwrap();
        let reply: HelperReply = serde_json::from_str(&line).unwrap();
        assert!(reply.ok);
        let state: HelperAppState = serde_json::from_value(reply.result.unwrap()).unwrap();
        assert!(!state.elements.is_empty());
        assert!(!state.tree_digest.is_empty());
        drop(reader);
        drop(client_write);
        helper.await.unwrap().unwrap();
    }

    /// Waits until the fixture has been asked to release idle resources
    /// `expected` times, or the deadline passes.
    async fn wait_for_idle_releases(engine: &FixtureEngine, expected: u64) -> u64 {
        for _ in 0..100 {
            let seen = engine
                .idle_releases
                .load(std::sync::atomic::Ordering::SeqCst);
            if seen >= expected {
                return seen;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        engine
            .idle_releases
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    #[tokio::test]
    async fn the_worker_releases_idle_engine_resources_once_work_stops() {
        let engine = Arc::new(FixtureEngine::default());
        let (queue, queue_rx) = tokio::sync::mpsc::channel(8);
        let (reply_tx, mut replies) = tokio::sync::mpsc::channel(8);
        let worker = tokio::spawn(action_worker(
            engine.clone(),
            queue_rx,
            reply_tx,
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            Duration::from_millis(60),
        ));
        let request = |id: u64, method: &str| HelperRequest {
            id,
            method: method.to_string(),
            params: Value::Null,
        };

        // A probe never needs the daemon, so it does not keep one alive.
        queue.send(request(1, methods::PROBE)).await.unwrap();
        assert_eq!(replies.recv().await.unwrap().id, 1);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(
            engine
                .idle_releases
                .load(std::sync::atomic::Ordering::SeqCst),
            0,
            "a probe is not work"
        );

        // Work arms the clock, and the clock fires once per quiet period.
        queue.send(request(2, methods::LIST_APPS)).await.unwrap();
        assert_eq!(replies.recv().await.unwrap().id, 2);
        assert_eq!(wait_for_idle_releases(&engine, 1).await, 1);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(
            engine
                .idle_releases
                .load(std::sync::atomic::Ordering::SeqCst),
            1,
            "a release is not repeated while nothing new arrives"
        );

        // Work that keeps arriving inside the window keeps the engine warm.
        for id in 3..8 {
            queue.send(request(id, methods::LIST_APPS)).await.unwrap();
            assert_eq!(replies.recv().await.unwrap().id, id);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(
            engine
                .idle_releases
                .load(std::sync::atomic::Ordering::SeqCst),
            1
        );
        assert_eq!(wait_for_idle_releases(&engine, 2).await, 2);

        drop(queue);
        worker.await.unwrap();
    }

    #[test]
    fn process_liveness_checks_recognize_current_and_invalid_pids() {
        let current_pid = std::process::id();
        assert!(process_is_alive(current_pid as i32));
        assert!(!process_is_alive(0));
        assert!(!process_is_alive(-1));
        assert!(!process_is_alive(2_147_483_646));
        assert!(!parent_is_alive(2_147_483_646));
        #[cfg(windows)]
        assert!(parent_is_alive(current_pid));
    }

    #[test]
    fn linux_proc_stat_parser_treats_zombie_and_dead_states_as_not_alive() {
        assert!(linux_proc_stat_is_alive(
            "1234 (vibex-helper) S 1 1234 1234 0 -1 4194304"
        ));
        assert!(linux_proc_stat_is_alive(
            "1234 (vibex-helper) R 1 1234 1234 0 -1 4194304"
        ));
        assert!(linux_proc_stat_is_alive(
            "1234 (vibex (nested) name) D 1 1234 1234 0 -1 4194304"
        ));
        assert!(!linux_proc_stat_is_alive(
            "1234 (vibex-helper) Z 1 1234 1234 0 -1 4194304"
        ));
        assert!(!linux_proc_stat_is_alive(
            "1234 (vibex (nested) name) Z 1 1234 1234 0 -1 4194304"
        ));
        assert!(!linux_proc_stat_is_alive(
            "1234 (vibex-helper) X 1 1234 1234 0 -1 4194304"
        ));
        assert!(linux_proc_stat_is_alive("malformed-without-paren"));
    }

    fn helper_lock_tmp_entries(dir: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .expect("read lock dir")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.contains(".tmp."))
            })
            .collect()
    }

    #[test]
    fn owner_lock_claim_enforces_0600_replaces_stale_and_refuses_live_pid() {
        let directory = tempfile::tempdir().unwrap();
        let lock = HelperOwnerLock::new(directory.path().join("nested").join("helper.owner"));

        // Fresh exclusive claim writes current pid with 0600 permissions.
        lock.claim().unwrap();
        let recorded = std::fs::read_to_string(lock.path())
            .unwrap()
            .trim()
            .parse::<u32>()
            .unwrap();
        assert_eq!(recorded, std::process::id());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(lock.path()).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "fresh lock file must have 0600 permissions");

            // Re-claiming an owned regular lock file tightens looser permissions back to 0600.
            std::fs::set_permissions(lock.path(), std::fs::Permissions::from_mode(0o644)).unwrap();
            lock.claim().unwrap();
            let tightened = std::fs::metadata(lock.path()).unwrap().permissions().mode() & 0o777;
            assert_eq!(tightened, 0o600, "re-claim must tighten lock file to 0600");
        }

        // Stale PID and corrupt lock files are atomically replaced with 0600 permissions.
        std::fs::write(lock.path(), "2147483646\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(lock.path(), std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        lock.claim().unwrap();
        assert_eq!(
            std::fs::read_to_string(lock.path()).unwrap().trim(),
            std::process::id().to_string()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(lock.path()).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "replaced stale lock file must be 0600");
        }
        assert!(
            helper_lock_tmp_entries(lock.path().parent().unwrap()).is_empty(),
            "stale lock replacement must leave no sibling .tmp. files"
        );

        std::fs::write(lock.path(), "not-a-pid").unwrap();
        lock.claim().unwrap();
        assert_eq!(
            std::fs::read_to_string(lock.path()).unwrap().trim(),
            std::process::id().to_string()
        );

        // Live foreign PID is refused with computer_helper_already_owned and owner_pid diagnostic.
        #[cfg(unix)]
        {
            let mut child = std::process::Command::new("sleep")
                .arg("30")
                .spawn()
                .expect("spawn live foreign process");
            let child_pid = child.id();
            std::fs::write(lock.path(), format!("{child_pid}\n")).unwrap();

            let err = lock
                .claim()
                .expect_err("live foreign owner must be refused");
            assert_eq!(err.code, "computer_helper_already_owned");
            assert_eq!(
                err.diagnostics
                    .iter()
                    .find(|(key, _)| key == "owner_pid")
                    .map(|(_, value)| value.as_str()),
                Some(child_pid.to_string().as_str())
            );
            assert_eq!(
                std::fs::read_to_string(lock.path()).unwrap().trim(),
                child_pid.to_string(),
                "refused claim must not overwrite live owner's lock file"
            );

            let _ = child.kill();
            let _ = child.wait();
        }

        // Blocked parent directory returns computer_helper_lock_failed instead of panicking.
        let blocked_parent = directory.path().join("blocked-parent");
        std::fs::write(&blocked_parent, b"file-not-dir").unwrap();
        let blocked_lock = HelperOwnerLock::new(blocked_parent.join("helper.owner"));
        let err = blocked_lock
            .claim()
            .expect_err("file blocking parent directory must fail");
        assert_eq!(err.code, "computer_helper_lock_failed");

        // Blocking directory at lock path cleans up temp file on rename failure.
        let dir_lock_path = directory.path().join("blocking-dir.owner");
        std::fs::create_dir_all(&dir_lock_path).unwrap();
        let dir_lock = HelperOwnerLock::new(&dir_lock_path);
        let err = dir_lock
            .claim()
            .expect_err("directory at lock path must fail");
        assert_eq!(err.code, "computer_helper_lock_failed");
        assert!(
            helper_lock_tmp_entries(directory.path()).is_empty(),
            "failed lock replacement must clean up sibling .tmp. files"
        );
    }

    #[cfg(unix)]
    #[test]
    fn owner_lock_claim_replaces_symlink_without_overwriting_target() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let directory = tempfile::tempdir().unwrap();
        let victim = directory.path().join("victim.txt");
        let victim_content = format!("{}\n", std::process::id());
        std::fs::write(&victim, &victim_content).unwrap();

        let lock_path = directory.path().join("helper.owner");
        symlink(&victim, &lock_path).unwrap();

        let lock = HelperOwnerLock::new(&lock_path);
        lock.claim().unwrap();

        let meta = std::fs::symlink_metadata(&lock_path).unwrap();
        assert!(
            meta.file_type().is_file() && !meta.file_type().is_symlink(),
            "lock path must be replaced with a regular file"
        );
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert_eq!(
            std::fs::read_to_string(&victim).unwrap(),
            victim_content,
            "symlink target must remain untouched"
        );

        // Also test dangling symlink replacement.
        std::fs::remove_file(&lock_path).unwrap();
        let dangling_target = directory.path().join("does-not-exist.txt");
        symlink(&dangling_target, &lock_path).unwrap();

        lock.claim().unwrap();
        let meta = std::fs::symlink_metadata(&lock_path).unwrap();
        assert!(meta.file_type().is_file() && !meta.file_type().is_symlink());
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert!(
            !dangling_target.exists(),
            "dangling symlink target must not be created"
        );
        assert!(
            helper_lock_tmp_entries(directory.path()).is_empty(),
            "symlink replacement must leave no sibling .tmp. files"
        );
    }

    #[test]
    fn owner_lock_bounded_reader_and_release_reject_directories_and_oversized_files() {
        let directory = tempfile::tempdir().unwrap();

        // Directory is rejected by bounded reader and untouched by release.
        let dir_path = directory.path().join("dir.owner");
        std::fs::create_dir(&dir_path).unwrap();
        assert_eq!(
            read_regular_lock_file_bounded(&dir_path)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::InvalidInput
        );
        HelperOwnerLock::new(&dir_path).release();
        assert!(dir_path.is_dir());

        // Oversized (> 4 KiB) lock file starting with our PID is rejected without slurping:
        // release leaves it alone, while claim atomically replaces it.
        let oversized_path = directory.path().join("oversized.owner");
        let mut oversized = format!("{}\n", std::process::id()).into_bytes();
        oversized.resize(MAX_HELPER_OWNER_LOCK_BYTES + 1, b' ');
        std::fs::write(&oversized_path, &oversized).unwrap();
        assert_eq!(
            read_regular_lock_file_bounded(&oversized_path)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::InvalidData
        );

        let oversized_lock = HelperOwnerLock::new(&oversized_path);
        oversized_lock.release();
        assert!(
            oversized_path.is_file(),
            "release must not delete an oversized lock file"
        );

        oversized_lock.claim().unwrap();
        assert_eq!(
            std::fs::read_to_string(&oversized_path).unwrap().trim(),
            std::process::id().to_string()
        );
        oversized_lock.release();
        assert!(
            !oversized_path.exists(),
            "release must remove an owned regular lock file"
        );
    }

    #[cfg(unix)]
    #[test]
    fn owner_lock_rejects_symlinks_and_fifos_in_claim_and_release() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt as _;
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();

        // Symlink pointing to a file containing our own PID must be rejected by
        // read_regular_lock_file_bounded and left untouched by release().
        let victim = directory.path().join("victim-pid.txt");
        let victim_content = format!("{}\n", std::process::id());
        std::fs::write(&victim, &victim_content).unwrap();
        let link_path = directory.path().join("symlink.owner");
        symlink(&victim, &link_path).unwrap();

        assert_eq!(
            read_regular_lock_file_bounded(&link_path)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::InvalidInput
        );
        HelperOwnerLock::new(&link_path).release();
        assert!(
            std::fs::symlink_metadata(&link_path)
                .unwrap()
                .file_type()
                .is_symlink(),
            "release must never unlink a symlink"
        );
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), victim_content);

        // Named pipe (FIFO) must never hang claim() or release().
        let fifo_path = directory.path().join("fifo.owner");
        let c_path = CString::new(fifo_path.as_os_str().as_bytes()).unwrap();
        // SAFETY: `c_path` is a valid NUL-terminated path for creating a test FIFO.
        let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
        assert_eq!(rc, 0, "mkfifo failed: {}", std::io::Error::last_os_error());

        let start = std::time::Instant::now();
        assert_eq!(
            read_regular_lock_file_bounded(&fifo_path)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::InvalidInput
        );
        let fifo_lock = HelperOwnerLock::new(&fifo_path);
        fifo_lock.release();
        assert!(
            std::fs::symlink_metadata(&fifo_path).is_ok(),
            "release must not unlink a FIFO"
        );
        fifo_lock.claim().unwrap();
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "FIFO claim/release must not block"
        );
        assert!(
            std::fs::symlink_metadata(&fifo_path)
                .unwrap()
                .file_type()
                .is_file(),
            "claim must atomically replace a FIFO with a regular lock file"
        );
        assert_eq!(
            std::fs::read_to_string(&fifo_path).unwrap().trim(),
            std::process::id().to_string()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_unreaped_zombie_pid_is_treated_as_dead_and_lock_is_reclaimed() {
        let mut child = std::process::Command::new("sh")
            .args(["-c", "exit 0"])
            .spawn()
            .expect("spawn short-lived child");
        let zombie_pid = child.id() as i32;

        // Wait briefly for the child to exit and transition to zombie state ('Z').
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let mut became_zombie = false;
        while std::time::Instant::now() < deadline {
            if let Ok(stat) = std::fs::read_to_string(format!("/proc/{zombie_pid}/stat"))
                && !linux_proc_stat_is_alive(&stat)
            {
                became_zombie = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            became_zombie,
            "child {zombie_pid} did not enter zombie state"
        );
        assert!(
            !process_is_alive(zombie_pid),
            "unreaped Linux zombie must not be treated as alive"
        );

        let directory = tempfile::tempdir().unwrap();
        let lock = HelperOwnerLock::new(directory.path().join("helper.owner"));
        std::fs::write(lock.path(), format!("{zombie_pid}\n")).unwrap();
        lock.claim()
            .expect("lock owned by an unreaped zombie must be reclaimed");
        assert_eq!(
            std::fs::read_to_string(lock.path()).unwrap().trim(),
            std::process::id().to_string()
        );

        let _ = child.wait();
    }

    #[tokio::test]
    async fn shut_down_helper_refuses_new_calls_without_spawning() {
        let helper = HelperEngine::new("/nonexistent/vibex-helper-binary", "token");
        helper.shutdown().await;
        let error = helper.probe().await.expect_err("closed helper must fail");
        assert_eq!(error.code, codes::HELPER_FAILED);
        assert!(
            error.message.contains("shut down"),
            "unexpected error: {}",
            error.message
        );
    }

    #[tokio::test]
    async fn read_bounded_helper_line_reads_normal_frames_and_rejects_oversized_lines() {
        assert_eq!(MAX_HELPER_REPLY_LINE_BYTES, 32 * 1024 * 1024);

        let stream = b"{\"id\":0,\"ok\":true}\n{\"id\":1,\"ok\":true}\n";
        let mut reader = BufReader::with_capacity(8, &stream[..]);
        let mut buf = Vec::new();

        let n1 = read_bounded_helper_line(&mut reader, &mut buf, 128)
            .await
            .expect("first line should succeed");
        assert_eq!(n1, 19);
        assert_eq!(buf, b"{\"id\":0,\"ok\":true}\n");

        buf.clear();
        let n2 = read_bounded_helper_line(&mut reader, &mut buf, 128)
            .await
            .expect("second line should succeed");
        assert_eq!(n2, 19);
        assert_eq!(buf, b"{\"id\":1,\"ok\":true}\n");

        buf.clear();
        let n3 = read_bounded_helper_line(&mut reader, &mut buf, 128)
            .await
            .expect("EOF should return Ok(0)");
        assert_eq!(n3, 0);

        // Exact boundary fits; oversized newline-free stream fails with InvalidData without unbounded allocation.
        let exact = b"abcd\n";
        let mut exact_reader = BufReader::new(&exact[..]);
        buf.clear();
        assert_eq!(
            read_bounded_helper_line(&mut exact_reader, &mut buf, 5)
                .await
                .expect("exact limit should succeed"),
            5
        );

        let oversized_no_newline = vec![b'x'; 512];
        let mut oversized_reader = BufReader::with_capacity(16, &oversized_no_newline[..]);
        buf.clear();
        let err = read_bounded_helper_line(&mut oversized_reader, &mut buf, 64)
            .await
            .expect_err("oversized newline-free frame must fail");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(
            buf.len() <= 64,
            "bounded reader allocated past cap: {} bytes",
            buf.len()
        );
    }

    #[cfg(unix)]
    fn write_executable_script(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::write(path, body).expect("write helper test script");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .expect("chmod helper test script");
    }

    #[cfg(unix)]
    fn assert_pid_reaped(pid: i32) {
        assert!(
            !process_is_alive(pid),
            "helper child {pid} must not be alive"
        );
        #[cfg(target_os = "linux")]
        {
            let proc_stat = format!("/proc/{pid}/stat");
            assert!(
                !Path::new(&proc_stat).exists(),
                "helper child {pid} must be reaped (no zombie at {proc_stat})"
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn ensure_connection_kills_and_reaps_timed_out_and_rejected_helpers() {
        let dir = tempfile::tempdir().unwrap();

        // Case 1: Helper stalls during initial HELLO handshake and times out.
        let pid_file = dir.path().join("hello-timeout.pid");
        let stall_script = dir.path().join("stall-hello.sh");
        write_executable_script(
            &stall_script,
            &format!(
                "#!/bin/sh\necho $$ > \"{}\"\nexec sleep 30\n",
                pid_file.display()
            ),
        );

        let helper =
            HelperEngine::new(&stall_script, "token").with_timeout(Duration::from_millis(200));
        let err = helper
            .probe()
            .await
            .expect_err("stalled hello must time out");
        assert_eq!(err.code, "computer_helper_timeout");

        let pid: i32 = std::fs::read_to_string(&pid_file)
            .expect("stalled helper should have recorded its pid")
            .trim()
            .parse()
            .expect("valid pid");
        assert_pid_reaped(pid);

        // Case 2: Helper replies to HELLO with unauthorized error and lingers if not killed/reaped.
        let reject_pid_file = dir.path().join("hello-reject.pid");
        let reject_script = dir.path().join("reject-hello.sh");
        write_executable_script(
            &reject_script,
            &format!(
                "#!/bin/sh\necho $$ > \"{}\"\nIFS= read -r _line\nprintf '%s\\n' '{{\"id\":0,\"ok\":false,\"error\":{{\"code\":\"computer_helper_unauthorized\",\"message\":\"bad token\"}}}}'\nexec sleep 30\n",
                reject_pid_file.display()
            ),
        );

        let rejected =
            HelperEngine::new(&reject_script, "token").with_timeout(Duration::from_millis(500));
        let err = rejected
            .probe()
            .await
            .expect_err("unauthorized hello must fail");
        assert_eq!(err.code, "computer_helper_unauthorized");

        let reject_pid: i32 = std::fs::read_to_string(&reject_pid_file)
            .expect("rejected helper should have recorded its pid")
            .trim()
            .parse()
            .expect("valid pid");
        assert_pid_reaped(reject_pid);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn call_kills_and_reaps_timed_out_helper_children_across_restart() {
        let dir = tempfile::tempdir().unwrap();
        let pids_file = dir.path().join("call-timeout.pids");
        let script = dir.path().join("stall-call.sh");
        write_executable_script(
            &script,
            &format!(
                "#!/bin/sh\necho $$ >> \"{}\"\nIFS= read -r _hello\nprintf '%s\\n' '{{\"id\":0,\"ok\":true,\"result\":{{\"state\":\"ready\"}}}}'\nIFS= read -r _req\nexec sleep 30\n",
                pids_file.display()
            ),
        );

        let helper = HelperEngine::new(&script, "token").with_timeout(Duration::from_millis(200));
        let err = helper
            .probe()
            .await
            .expect_err("stalled call must time out after bounded restart");
        assert_eq!(err.code, "computer_helper_timeout");

        let pids: Vec<i32> = std::fs::read_to_string(&pids_file)
            .expect("helper invocations should have recorded pids")
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| line.trim().parse::<i32>().expect("valid pid"))
            .collect();
        assert_eq!(
            pids.len(),
            HELPER_RESTART_ATTEMPTS + 1,
            "expected initial attempt plus configured restarts"
        );
        for pid in pids {
            assert_pid_reaped(pid);
        }
    }

    #[cfg(unix)]
    #[test]
    fn default_virtual_desktop_dir_prefers_private_user_roots_and_bounds_socket_path() {
        use std::ffi::OsString;

        let euid = unsafe { libc::geteuid() };

        // 1. VIBEX_HOME wins when concise.
        let dir = resolve_default_virtual_desktop_dir_from(
            4242,
            Some(OsString::from("/var/lib/vb")),
            Some(OsString::from("/home/u")),
            Some(OsString::from("/home/u/tmp")),
            PathBuf::from("/tmp"),
        );
        assert_eq!(dir, PathBuf::from("/var/lib/vb/tmp/vdesk"));
        assert!(
            dir.join("cua-vdesk-4242.sock")
                .as_os_str()
                .as_encoded_bytes()
                .len()
                < 100
        );

        // 2. HOME/.vibex/tmp/vdesk is preferred when VIBEX_HOME is unset or relative.
        let dir = resolve_default_virtual_desktop_dir_from(
            4242,
            Some(OsString::from("relative/home")),
            Some(OsString::from("/home/u")),
            Some(OsString::from("/home/u/tmp")),
            PathBuf::from("/tmp"),
        );
        assert_eq!(dir, PathBuf::from("/home/u/.vibex/tmp/vdesk"));
        assert!(
            dir.join("cua-vdesk-4242.sock")
                .as_os_str()
                .as_encoded_bytes()
                .len()
                < 100
        );

        // 3. Falls back to <TMPDIR>/vibex-vdesk-<uid> when VIBEX_HOME & HOME are absent or too long.
        let too_long = format!("/home/{}", "x".repeat(80));
        let dir = resolve_default_virtual_desktop_dir_from(
            4242,
            Some(OsString::from(&too_long)),
            Some(OsString::from(&too_long)),
            Some(OsString::from("/var/tmp")),
            PathBuf::from("/tmp"),
        );
        assert_eq!(dir, PathBuf::from(format!("/var/tmp/vibex-vdesk-{euid}")));
        assert!(
            dir.join("cua-vdesk-4242.sock")
                .as_os_str()
                .as_encoded_bytes()
                .len()
                < 100
        );

        // 4. Falls back to <fallback_temp>/vibex-vdesk-<uid> (never world-shared vibex-virtual-desktop).
        let dir =
            resolve_default_virtual_desktop_dir_from(4242, None, None, None, PathBuf::from("/tmp"));
        assert_eq!(dir, PathBuf::from(format!("/tmp/vibex-vdesk-{euid}")));
        assert!(
            dir.join("cua-vdesk-4242.sock")
                .as_os_str()
                .as_encoded_bytes()
                .len()
                < 100
        );
    }

    #[tokio::test]
    async fn helper_drains_oversized_postauth_frame_and_continues_serving() {
        assert_eq!(MAX_PREAUTH_HELPER_FRAME_BYTES, 64 * 1024);
        assert_eq!(MAX_HELPER_FRAME_BYTES, 4 * 1024 * 1024);

        let (client, server) = tokio::io::duplex(4096);
        let (server_read, server_write) = tokio::io::split(server);
        let engine = Arc::new(FixtureEngine::default());
        let token = vibex_core::computer_helper_token("cap_test");
        let task = tokio::spawn(run_helper_with_engine_and_frame_limits(
            engine,
            token.clone(),
            None,
            None,
            server_read,
            server_write,
            256,
            512,
        ));
        let (client_read, mut client_write) = tokio::io::split(client);
        let mut reader = TokioBufReader::new(client_read).lines();

        let hello = json!({ "id": 1, "method": "hello", "params": { "token": token } });
        client_write
            .write_all(format!("{hello}\n").as_bytes())
            .await
            .unwrap();
        let line = reader.next_line().await.unwrap().unwrap();
        assert!(serde_json::from_str::<HelperReply>(&line).unwrap().ok);

        // Send an oversized post-auth frame (2048 bytes > 512 cap) followed by a valid frame.
        let mut oversized = vec![b'x'; 2048];
        oversized.push(b'\n');
        client_write.write_all(&oversized).await.unwrap();
        client_write
            .write_all(b"{\"id\":2,\"method\":\"list_apps\"}\n")
            .await
            .unwrap();

        let err_line = reader.next_line().await.unwrap().unwrap();
        let err_reply: HelperReply = serde_json::from_str(&err_line).unwrap();
        assert!(!err_reply.ok);
        assert_eq!(err_reply.id, 0);
        let err = err_reply.error.as_ref().unwrap();
        assert_eq!(err.code, "computer_helper_frame_invalid");
        assert!(err.message.contains("512 bytes"));

        let ok_line = reader.next_line().await.unwrap().unwrap();
        let ok_reply: HelperReply = serde_json::from_str(&ok_line).unwrap();
        assert!(ok_reply.ok);
        assert_eq!(ok_reply.id, 2);
        let apps: Vec<ComputerApplication> =
            serde_json::from_value(ok_reply.result.unwrap()).unwrap();
        assert!(!apps.is_empty());

        drop(reader);
        drop(client_write);
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn helper_rejects_oversized_preauth_frames_on_newline_and_eof_without_oom() {
        for terminate_with_newline in [true, false] {
            let (client, server) = tokio::io::duplex(8192);
            let (server_read, server_write) = tokio::io::split(server);
            let engine = Arc::new(FixtureEngine::default());
            let token = vibex_core::computer_helper_token("cap_preauth");
            let task = tokio::spawn(run_helper_with_engine(
                engine,
                token,
                None,
                None,
                server_read,
                server_write,
            ));
            let (client_read, mut client_write) = tokio::io::split(client);
            let mut reader = TokioBufReader::new(client_read).lines();

            // Write 96 KiB (> 64 KiB pre-auth cap) in chunks on a separate task so duplex
            // backpressure drains concurrently with the helper reading and discarding.
            let writer = tokio::spawn(async move {
                let chunk = vec![b'a'; 4096];
                for _ in 0..24 {
                    client_write.write_all(&chunk).await.unwrap();
                }
                if terminate_with_newline {
                    client_write.write_all(b"\n").await.unwrap();
                }
                client_write.shutdown().await.unwrap();
            });

            let reply_line = reader.next_line().await.unwrap().unwrap();
            let reply: HelperReply = serde_json::from_str(&reply_line).unwrap();
            assert!(!reply.ok);
            assert_eq!(reply.id, 0);
            let err = reply.error.as_ref().unwrap();
            assert_eq!(err.code, "computer_helper_frame_invalid");
            assert!(
                err.message
                    .contains(&format!("{MAX_PREAUTH_HELPER_FRAME_BYTES} bytes"))
            );

            writer.await.unwrap();
            assert!(
                reader.next_line().await.unwrap().is_none(),
                "unauthenticated oversized frame must close the helper stream"
            );
            task.await.unwrap().unwrap();
        }
    }

    #[tokio::test]
    async fn bounded_helper_frame_reader_is_cancellation_safe_across_select_ticks() {
        let (mut writer, reader_io) = tokio::io::duplex(256);
        let mut frame_reader = BoundedHelperFrameReader::with_capacity(8, reader_io);

        let feeder = tokio::spawn(async move {
            // Split a valid frame across 3 delayed chunks so select! timer ticks cancel mid-frame.
            writer.write_all(b"{\"id\":1,").await.unwrap();
            tokio::time::sleep(Duration::from_millis(25)).await;
            writer.write_all(b"\"method\":").await.unwrap();
            tokio::time::sleep(Duration::from_millis(25)).await;
            writer.write_all(b"\"probe\"}\n").await.unwrap();

            // Now send an oversized frame (> 32 bytes) in chunks followed immediately by a valid frame.
            writer.write_all(&[b'z'; 20]).await.unwrap();
            tokio::time::sleep(Duration::from_millis(25)).await;
            writer.write_all(&[b'z'; 30]).await.unwrap();
            tokio::time::sleep(Duration::from_millis(25)).await;
            writer.write_all(b"zzz\n{\"id\":2}\n").await.unwrap();
            writer.shutdown().await.unwrap();
        });

        let mut tick = tokio::time::interval(Duration::from_millis(5));
        let mut ticks_seen = 0usize;
        let mut frames = Vec::new();
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    ticks_seen += 1;
                }
                res = frame_reader.next_frame(32) => {
                    let frame = res.expect("frame read should succeed");
                    if frame == HelperFrameRead::Eof {
                        break;
                    }
                    frames.push(frame);
                }
            }
        }

        feeder.await.unwrap();
        assert!(
            ticks_seen > 0,
            "expected select! timer ticks to interrupt frame reads"
        );
        assert_eq!(
            frames,
            vec![
                HelperFrameRead::Line("{\"id\":1,\"method\":\"probe\"}".to_string()),
                HelperFrameRead::Oversized { max_bytes: 32 },
                HelperFrameRead::Line("{\"id\":2}".to_string()),
            ]
        );
    }
}
