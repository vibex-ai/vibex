//! Typed `@vibex/api` `HostChannel` RPC router and per-plugin isolated KV store.
//!
//! Every incoming `host.call(method, params)` is verified against
//! [`EffectivePluginGrants::has_rpc`] on the host side before touching
//! `BackendFacade` or local files (defense-in-depth on top of NSH's VM-level
//! `capabilities.host` enforcement). Long-running RPCs never block the NSH
//! engine thread: they dispatch onto the provided Tokio runtime handle and
//! resolve/reject [`nsh_engine::HostCall`] asynchronously.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use futures_channel::mpsc::UnboundedSender;
use nsh_engine::{HostCall, HostChannel, OpenUrlRequest};
use serde_json::{Map, Value, json};
use vibex_backend::{BackendFacade, MutationRequest};
use vibex_core::{
    AgentUsageStatisticsRequest, CURRENT_NSH_RUNTIME_VERSION, ChangeRequestListQuery,
    FileEntryKind, FileReadRequest, FileTreeRequest, FileWriteRequest, GitChangeKind,
    GitCommitRequest, GitDiffRequest, GitHistoryRequest, GitStageRequest, HelperCompletionRequest,
    HelperTarget, IssueListQuery, PLUGIN_API_VERSION, PluginApiCapabilitiesV1,
    PluginApiFileEntryV1, PluginApiFileReadV1, PluginApiFileWriteV1, PluginApiGitStatusEntryV1,
    PluginApiGitStatusV1, PluginApiHttpResponseV1, PluginApiOAuthStatusV1, PluginApiSessionV1,
    PluginApiThemeV1, PluginApiWorkspaceV1, PluginCallOwnMcpToolRequest, PluginDetailRequest,
    PluginId, PluginKvDeleteRequest, PluginKvGetRequest, PluginKvListRequest, PluginKvSetRequest,
    PluginManifest, PluginOAuthStatus, PluginProxyHttpRequest, PluginSlotKind, WorkspaceId,
    is_cloud_metadata_host, is_valid_plugin_public_https_url,
};

use super::agent_tools::PendingAgentToolCalls;
use super::diagnostics::{PluginDiagnosticLevel, PluginDiagnosticsRegistry};
use super::http_proxy::{
    execute_plugin_http_request, is_http_request_allowed, is_private_http_request_allowed,
};
use super::oauth::{run_plugin_oauth_connect, run_remote_plugin_oauth_connect};
use super::sandbox::{
    ALL_VIBEX_HOST_METHODS, EffectivePluginGrants, PLUGIN_WORKSPACE_FILE_MAX_BYTES,
    inspect_plugin_outbound_url, resolve_confined_workspace_path,
};

const MAX_KV_KEYS_PER_PLUGIN: usize = 500;
const MAX_KV_BYTES_PER_PLUGIN: usize = 1024 * 1024;
const MAX_KV_FILE_READ_BYTES: usize = 4 * 1024 * 1024;
const THEME_PREVIEW_MIN_INTERVAL: Duration = Duration::from_millis(500);
const AGENT_SEND_MIN_INTERVAL: Duration = Duration::from_secs(1);
const AGENT_SEND_MAX_CHARS: usize = 8_000;
const TOAST_BURST_CAPACITY: usize = 3;
const TOAST_REFILL_INTERVAL: Duration = Duration::from_secs(2);
const HTTP_MAX_CONCURRENT_PER_PLUGIN: usize = 4;
const HTTP_MAX_REQUESTS_PER_MINUTE: usize = 60;
const KV_MAX_WRITES_PER_SECOND: usize = 10;
const MAX_IN_FLIGHT_ASYNC_RPCS_PER_PLUGIN: usize = 16;

/// Error returned by [`read_regular_file_bounded`].
#[derive(Debug)]
pub(super) enum BoundedPluginReadError {
    TooLarge,
    NotRegularFile,
    Io(std::io::Error),
}

/// Error returned by [`read_regular_file_utf8_bounded`].
#[derive(Debug)]
pub(crate) enum BoundedPluginUtf8ReadError {
    TooLarge,
    NotRegularFile,
    InvalidUtf8(std::string::FromUtf8Error),
    Io(std::io::Error),
}

/// Opens a regular non-symlink file once (with `O_NOFOLLOW` on Linux/macOS),
/// verifies `lstat`/`fstat` identity and size on the open descriptor, and reads
/// at most `max_bytes` bytes.
pub(super) fn read_regular_file_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<Vec<u8>, BoundedPluginReadError> {
    use std::io::Read as _;

    let lstat = fs::symlink_metadata(path).map_err(BoundedPluginReadError::Io)?;
    if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
        return Err(BoundedPluginReadError::NotRegularFile);
    }

    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // macOS `<sys/fcntl.h>`: `#define O_NOFOLLOW 0x0100` (stable Darwin ABI).
        options.custom_flags(0x0100);
    }

    let file = match options.open(path) {
        Ok(file) => file,
        #[cfg(target_os = "linux")]
        Err(err) if err.raw_os_error() == Some(libc::ELOOP) => {
            return Err(BoundedPluginReadError::NotRegularFile);
        }
        #[cfg(target_os = "macos")]
        Err(err) if err.raw_os_error() == Some(62) => {
            return Err(BoundedPluginReadError::NotRegularFile);
        }
        Err(err) => return Err(BoundedPluginReadError::Io(err)),
    };

    let fstat = file.metadata().map_err(BoundedPluginReadError::Io)?;
    if !fstat.is_file() {
        return Err(BoundedPluginReadError::NotRegularFile);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (lstat.dev(), lstat.ino()) != (fstat.dev(), fstat.ino()) {
            return Err(BoundedPluginReadError::Io(std::io::Error::other(
                "file changed concurrently while opening",
            )));
        }
    }
    if fstat.len() > max_bytes as u64 {
        return Err(BoundedPluginReadError::TooLarge);
    }

    let initial_cap = (fstat.len() as usize).min(max_bytes).min(64 * 1024);
    let mut buf = Vec::with_capacity(initial_cap);
    let limit = (max_bytes as u64).saturating_add(1);
    file.take(limit)
        .read_to_end(&mut buf)
        .map_err(BoundedPluginReadError::Io)?;
    if buf.len() > max_bytes {
        return Err(BoundedPluginReadError::TooLarge);
    }
    Ok(buf)
}

/// Reads a regular non-symlink UTF-8 file once up to `max_bytes` bytes.
pub(crate) fn read_regular_file_utf8_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<String, BoundedPluginUtf8ReadError> {
    let bytes = read_regular_file_bounded(path, max_bytes).map_err(|err| match err {
        BoundedPluginReadError::TooLarge => BoundedPluginUtf8ReadError::TooLarge,
        BoundedPluginReadError::NotRegularFile => BoundedPluginUtf8ReadError::NotRegularFile,
        BoundedPluginReadError::Io(io_err) => BoundedPluginUtf8ReadError::Io(io_err),
    })?;
    String::from_utf8(bytes).map_err(BoundedPluginUtf8ReadError::InvalidUtf8)
}

/// Active desktop workspace metadata projected into plugin RPCs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginWorkspaceSnapshot {
    pub workspace_id: WorkspaceId,
    pub project_name: String,
    pub root_path: PathBuf,
}

/// Active desktop session metadata projected into `vibex.agent.*` / `vibex.bot.*`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginSessionSnapshot {
    pub session_id: String,
    pub mode: String,
    pub title: String,
    pub workspace_id: Option<String>,
}

/// Current desktop theme metadata projected into `vibex.theme.current`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginThemeSnapshot {
    pub theme_id: String,
    pub mode: String,
    pub is_dark: bool,
    pub catalog_generation: u64,
    pub reduced_motion: bool,
}

/// Shared host environment state pushed from `VibexWorkbench` into all active
/// plugin `HostChannel` routers.
#[derive(Default)]
pub struct PluginSharedRuntimeState {
    pub active_workspace: RwLock<Option<PluginWorkspaceSnapshot>>,
    pub active_session: RwLock<Option<PluginSessionSnapshot>>,
    pub current_theme: RwLock<Option<PluginThemeSnapshot>>,
}

impl PluginSharedRuntimeState {
    pub fn set_active_workspace(&self, ws: Option<PluginWorkspaceSnapshot>) {
        *self
            .active_workspace
            .write()
            .unwrap_or_else(|e| e.into_inner()) = ws;
    }

    pub fn set_active_session(&self, session: Option<PluginSessionSnapshot>) {
        *self
            .active_session
            .write()
            .unwrap_or_else(|e| e.into_inner()) = session;
    }

    pub fn set_current_theme(&self, theme: Option<PluginThemeSnapshot>) {
        *self
            .current_theme
            .write()
            .unwrap_or_else(|e| e.into_inner()) = theme;
    }
}

/// UI-thread host actions requested by a plugin over `@vibex/api` (`vibex.ui.*`,
/// `vibex.workspace.openFileAt`, `vibex.theme.*`, `openUrl`).
pub enum PluginUiHostAction {
    Toast {
        plugin_id: PluginId,
        title: String,
        message: String,
        level: String,
    },
    ConfirmDialog {
        plugin_id: PluginId,
        plugin_name: String,
        title: String,
        message: String,
        confirm_label: Option<String>,
        cancel_label: Option<String>,
        destructive: bool,
        responder: tokio::sync::oneshot::Sender<bool>,
    },
    RequestSetSecret {
        plugin_id: PluginId,
        plugin_name: String,
        setting_key: String,
        setting_title: String,
        reason: Option<String>,
        responder: tokio::sync::oneshot::Sender<Result<bool, String>>,
    },
    SetStatusBadge {
        plugin_id: PluginId,
        text: Option<String>,
    },
    OpenSlot {
        plugin_id: PluginId,
        view_id: String,
    },
    CloseSlot {
        plugin_id: PluginId,
        view_id: String,
    },
    OpenFloatingWindow {
        plugin_id: PluginId,
        view_id: String,
        title: String,
        width: Option<f32>,
        height: Option<f32>,
    },
    OpenFileAt {
        plugin_id: PluginId,
        workspace_id: WorkspaceId,
        relative_path: String,
        line: Option<u32>,
        column: Option<u32>,
    },
    ThemeApplyPreview {
        plugin_id: PluginId,
        theme_json: String,
    },
    ThemeRegisterRuntimeVariant {
        plugin_id: PluginId,
        theme_json: String,
    },
    ThemeClearPreview {
        plugin_id: PluginId,
    },
    ConfirmOpenUrl {
        plugin_id: PluginId,
        display_url: String,
        ascii_host: String,
        request: OpenUrlRequest,
    },
    AgentSendMessage {
        plugin_id: PluginId,
        plugin_name: String,
        text: String,
        session_id: Option<String>,
    },
    AgentPostCard {
        plugin_id: PluginId,
        plugin_name: String,
        title: String,
        markdown: String,
        tone: String,
    },
    SubscribeTimeline {
        plugin_id: PluginId,
        view_id: String,
        subscribe: bool,
    },
    RegisterCommand {
        plugin_id: PluginId,
        command_id: String,
        title: String,
    },
    /// Triggers declarative `contributes.hooks` rules on the main window
    /// (allowing hooks to fire cleanly without double-borrowing `VibexWorkbench`).
    TriggerHook {
        event_name: String,
        payload: Value,
    },
}

static KV_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
static WORKSPACE_WRITE_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn rename_workspace_file_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
            ) && fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            fs::remove_file(to)?;
            fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

fn write_confined_workspace_file_atomic(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    use std::ffi::OsString;

    let Some(file_name) = path.file_name().filter(|name| !name.is_empty()) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "workspace file path must include a file name",
        ));
    };
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }

    let existing_permissions = fs::metadata(path).ok().map(|meta| meta.permissions());
    let pid = std::process::id();
    let mut opened = None;
    for _ in 0..64 {
        let seq = WORKSPACE_WRITE_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut tmp_name = OsString::from(".");
        tmp_name.push(file_name);
        tmp_name.push(format!(".tmp.{pid}.{seq}"));
        let tmp_path = path.with_file_name(tmp_name);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if let Some(permissions) = existing_permissions.as_ref() {
            use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
            options.mode(permissions.mode() & 0o777);
        }
        match options.open(&tmp_path) {
            Ok(file) => {
                opened = Some((tmp_path, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    let Some((tmp_path, mut file)) = opened else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "could not allocate unique temp file for workspace write",
        ));
    };

    let write_result = (|| -> std::io::Result<()> {
        file.write_all(contents)?;
        if let Some(permissions) = existing_permissions {
            file.set_permissions(permissions)?;
        }
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if let Err(error) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }

    if let Err(error) = rename_workspace_file_replacing(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }

    Ok(())
}

fn canonicalize_kv_home_dir(home_dir: Option<&Path>) -> Option<PathBuf> {
    home_dir.map(|dir| fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()))
}

fn unique_kv_temp_path(path: &Path) -> PathBuf {
    let seq = KV_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("plugin-kv.json");
    path.with_file_name(format!(".{file_name}.{}.{seq}.tmp", std::process::id()))
}

fn persist_kv_atomic(path: &Path, serialized: &[u8]) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Err("plugin KV storage path has no parent directory".to_owned());
    };
    fs::create_dir_all(parent).map_err(|err| format!("failed to create plugin KV dir: {err}"))?;
    let temp_path = unique_kv_temp_path(path);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let write_result = (|| -> std::io::Result<()> {
        {
            let mut file = options.open(&temp_path)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                file.set_permissions(fs::Permissions::from_mode(0o600))?;
            }
            file.write_all(serialized)?;
            file.sync_all()?;
        }
        fs::rename(&temp_path, path)?;
        Ok(())
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_file(&temp_path);
        return Err(format!("failed to persist plugin KV store: {err}"));
    }
    Ok(())
}

type PluginKvStoreMap = HashMap<(Option<PathBuf>, PluginId), Arc<PluginKvStore>>;

/// Shared registry ensuring all mounted plugin views and headless agent tool
/// workers for the same `(home_dir, plugin_id)` share one authoritative
/// [`Arc<PluginKvStore>`] instead of disconnected copies.
#[derive(Clone, Default)]
pub struct PluginKvStoreRegistry {
    stores: Arc<Mutex<PluginKvStoreMap>>,
}

impl PluginKvStoreRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the shared [`Arc<PluginKvStore>`] for `(home_dir, plugin_id)`,
    /// opening and caching it on first access.
    pub fn get_or_open(&self, home_dir: Option<&Path>, plugin_id: &PluginId) -> Arc<PluginKvStore> {
        let key = (canonicalize_kv_home_dir(home_dir), plugin_id.clone());
        let mut guard = self.stores.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.get(&key) {
            return Arc::clone(existing);
        }
        let store = Arc::new(PluginKvStore::open(home_dir, plugin_id));
        guard.insert(key, Arc::clone(&store));
        store
    }

    /// Evicts the cached store for a specific `(home_dir, plugin_id)` entry.
    pub fn evict(&self, home_dir: Option<&Path>, plugin_id: &PluginId) {
        let key = (canonicalize_kv_home_dir(home_dir), plugin_id.clone());
        self.stores
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key);
    }

    /// Evicts all cached stores for `plugin_id` (e.g. on disable or uninstall).
    pub fn evict_plugin(&self, plugin_id: &PluginId) {
        self.stores
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(_, pid), _| pid != plugin_id);
    }

    /// Retains only cached stores whose `plugin_id` satisfies `predicate`.
    pub fn retain_plugins<F>(&self, mut predicate: F)
    where
        F: FnMut(&PluginId) -> bool,
    {
        self.stores
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(_, pid), _| predicate(pid));
    }

    /// Clears all cached stores (e.g. when switching runtime authorities).
    pub fn clear(&self) {
        self.stores
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

/// Namespaced, bounded JSON KV storage strictly isolated per `plugin_id`.
pub struct PluginKvStore {
    storage_path: Option<PathBuf>,
    entries: Mutex<BTreeMap<String, Value>>,
}

impl PluginKvStore {
    pub fn open(home_dir: Option<&Path>, plugin_id: &PluginId) -> Self {
        let storage_path = home_dir.map(|dir| {
            dir.join("plugins")
                .join("kv")
                .join(format!("{}.json", plugin_id.as_str()))
        });
        let initial = storage_path
            .as_ref()
            .and_then(|path| read_regular_file_utf8_bounded(path, MAX_KV_FILE_READ_BYTES).ok())
            .and_then(|raw| serde_json::from_str::<BTreeMap<String, Value>>(&raw).ok())
            .unwrap_or_default();
        Self {
            storage_path,
            entries: Mutex::new(initial),
        }
    }

    pub fn in_memory() -> Self {
        Self {
            storage_path: None,
            entries: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn get(&self, key: &str) -> Option<Value> {
        let guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard.get(key).cloned()
    }

    pub fn set(&self, key: String, value: Value) -> Result<(), String> {
        if key.is_empty() || key.len() > 128 {
            return Err("storage key must be 1..=128 bytes".to_owned());
        }
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.contains_key(&key) && guard.len() >= MAX_KV_KEYS_PER_PLUGIN {
            return Err(format!(
                "plugin KV store reached limit of {MAX_KV_KEYS_PER_PLUGIN} keys"
            ));
        }
        let mut candidate = guard.clone();
        candidate.insert(key, value);
        let serialized = serde_json::to_vec(&candidate)
            .map_err(|err| format!("failed to serialize KV store: {err}"))?;
        if serialized.len() > MAX_KV_BYTES_PER_PLUGIN {
            return Err(format!(
                "plugin KV store exceeded {MAX_KV_BYTES_PER_PLUGIN} byte ceiling"
            ));
        }
        if let Some(path) = &self.storage_path {
            persist_kv_atomic(path, &serialized)?;
        }
        *guard = candidate;
        Ok(())
    }

    pub fn delete(&self, key: &str) -> Result<bool, String> {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.contains_key(key) {
            return Ok(false);
        }
        let mut candidate = guard.clone();
        candidate.remove(key);
        if let Some(path) = &self.storage_path {
            let serialized = serde_json::to_vec(&candidate)
                .map_err(|err| format!("failed to serialize KV store: {err}"))?;
            persist_kv_atomic(path, &serialized)?;
        }
        *guard = candidate;
        Ok(true)
    }

    pub fn list_keys(&self, prefix: Option<&str>) -> Vec<String> {
        let guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .keys()
            .filter(|k| prefix.is_none_or(|p| k.starts_with(p)))
            .cloned()
            .collect()
    }
}

/// Global per-plugin HostChannel rate & concurrency limiter (P0-2).
struct PluginRpcRateLimiter {
    toast_tokens: Mutex<(usize, Instant)>,
    http_window: Mutex<VecDeque<Instant>>,
    http_in_flight: Arc<AtomicUsize>,
    kv_write_window: Mutex<VecDeque<Instant>>,
    total_in_flight: Arc<AtomicUsize>,
}

impl Default for PluginRpcRateLimiter {
    fn default() -> Self {
        Self {
            toast_tokens: Mutex::new((TOAST_BURST_CAPACITY, Instant::now())),
            http_window: Mutex::new(VecDeque::new()),
            http_in_flight: Arc::new(AtomicUsize::new(0)),
            kv_write_window: Mutex::new(VecDeque::new()),
            total_in_flight: Arc::new(AtomicUsize::new(0)),
        }
    }
}

struct CounterGuard(Arc<AtomicUsize>);

impl Drop for CounterGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl PluginRpcRateLimiter {
    fn check_toast(&self) -> Result<(), String> {
        let mut guard = self.toast_tokens.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let elapsed_secs = now.duration_since(guard.1).as_secs();
        let refill = (elapsed_secs / TOAST_REFILL_INTERVAL.as_secs()) as usize;
        if refill > 0 {
            guard.0 = (guard.0 + refill).min(TOAST_BURST_CAPACITY);
            guard.1 = now;
        }
        if guard.0 == 0 {
            return Err(
                "permission/plugin_rate_limited: vibex.ui.toast exceeded burst/rate limit"
                    .to_owned(),
            );
        }
        guard.0 -= 1;
        Ok(())
    }

    fn check_kv_write(&self) -> Result<(), String> {
        let mut guard = self
            .kv_write_window
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        while let Some(&front) = guard.front() {
            if now.duration_since(front) >= Duration::from_secs(1) {
                guard.pop_front();
            } else {
                break;
            }
        }
        if guard.len() >= KV_MAX_WRITES_PER_SECOND {
            return Err(format!(
                "permission/plugin_rate_limited: vibex.storage.kv.set is capped at {KV_MAX_WRITES_PER_SECOND}/sec"
            ));
        }
        guard.push_back(now);
        Ok(())
    }

    fn acquire_http_slot(&self) -> Result<CounterGuard, String> {
        {
            let mut guard = self.http_window.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            while let Some(&front) = guard.front() {
                if now.duration_since(front) >= Duration::from_secs(60) {
                    guard.pop_front();
                } else {
                    break;
                }
            }
            if guard.len() >= HTTP_MAX_REQUESTS_PER_MINUTE {
                return Err(format!(
                    "permission/plugin_rate_limited: vibex.http.request is capped at {HTTP_MAX_REQUESTS_PER_MINUTE}/min"
                ));
            }
            guard.push_back(now);
        }
        let prev = self.http_in_flight.fetch_add(1, Ordering::AcqRel);
        if prev >= HTTP_MAX_CONCURRENT_PER_PLUGIN {
            self.http_in_flight.fetch_sub(1, Ordering::AcqRel);
            return Err(format!(
                "permission/plugin_rate_limited: vibex.http.request is capped at {HTTP_MAX_CONCURRENT_PER_PLUGIN} concurrent requests"
            ));
        }
        Ok(CounterGuard(Arc::clone(&self.http_in_flight)))
    }

    fn acquire_async_rpc_slot(&self) -> Result<CounterGuard, String> {
        let prev = self.total_in_flight.fetch_add(1, Ordering::AcqRel);
        if prev >= MAX_IN_FLIGHT_ASYNC_RPCS_PER_PLUGIN {
            self.total_in_flight.fetch_sub(1, Ordering::AcqRel);
            return Err(format!(
                "permission/plugin_rate_limited: max {MAX_IN_FLIGHT_ASYNC_RPCS_PER_PLUGIN} concurrent async RPCs exceeded"
            ));
        }
        Ok(CounterGuard(Arc::clone(&self.total_in_flight)))
    }
}

/// Execution context bound to one mounted plugin `HostChannel`.
pub struct PluginHostContext {
    pub plugin_id: PluginId,
    pub version: String,
    pub slot: PluginSlotKind,
    pub view_id: String,
    pub manifest: PluginManifest,
    pub grants: EffectivePluginGrants,
    pub shared: Arc<PluginSharedRuntimeState>,
    pub backend: Option<Arc<BackendFacade>>,
    pub tokio_handle: Option<tokio::runtime::Handle>,
    pub kv_store: Arc<PluginKvStore>,
    pub diagnostics: PluginDiagnosticsRegistry,
    pub ui_tx: Option<UnboundedSender<PluginUiHostAction>>,
    pub home_dir: Option<PathBuf>,
    pub pending_tool_calls: Option<Arc<PendingAgentToolCalls>>,
    theme_last_preview: Mutex<Option<Instant>>,
    agent_last_send: Mutex<Option<Instant>>,
    rate_limiter: PluginRpcRateLimiter,
}

impl PluginHostContext {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        plugin_id: PluginId,
        version: String,
        slot: PluginSlotKind,
        view_id: String,
        manifest: PluginManifest,
        grants: EffectivePluginGrants,
        shared: Arc<PluginSharedRuntimeState>,
        backend: Option<Arc<BackendFacade>>,
        tokio_handle: Option<tokio::runtime::Handle>,
        kv_store: Arc<PluginKvStore>,
        diagnostics: PluginDiagnosticsRegistry,
        ui_tx: Option<UnboundedSender<PluginUiHostAction>>,
    ) -> Self {
        Self {
            plugin_id,
            version,
            slot,
            view_id,
            manifest,
            grants,
            shared,
            backend,
            tokio_handle,
            kv_store,
            diagnostics,
            ui_tx,
            home_dir: None,
            pending_tool_calls: None,
            theme_last_preview: Mutex::new(None),
            agent_last_send: Mutex::new(None),
            rate_limiter: PluginRpcRateLimiter::default(),
        }
    }

    fn emit_ui_action(&self, action: PluginUiHostAction) {
        if let Some(tx) = &self.ui_tx {
            let _ = tx.unbounded_send(action);
        }
    }

    fn check_theme_rate_limit(&self) -> Result<(), String> {
        let mut guard = self
            .theme_last_preview
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if let Some(prev) = *guard
            && now.duration_since(prev) < THEME_PREVIEW_MIN_INTERVAL
        {
            return Err(
                "permission/plugin_theme_rate_limited: theme preview is capped at 2 updates/sec"
                    .to_owned(),
            );
        }
        *guard = Some(now);
        Ok(())
    }

    fn check_agent_send_rate_limit(&self) -> Result<(), String> {
        let mut guard = self
            .agent_last_send
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if let Some(prev) = *guard
            && now.duration_since(prev) < AGENT_SEND_MIN_INTERVAL
        {
            return Err(
                "permission/plugin_agent_rate_limited: agent session writes are capped at 1/sec"
                    .to_owned(),
            );
        }
        *guard = Some(now);
        Ok(())
    }
}

/// Attaches the full `@vibex/api` capability-gated RPC router, launch params,
/// and outbound URL phishing guard to `channel`.
pub fn attach_vibex_host_channel(channel: &HostChannel, ctx: Arc<PluginHostContext>) {
    let mut params = Map::new();
    params.insert(
        "pluginId".to_owned(),
        Value::String(ctx.plugin_id.as_str().to_owned()),
    );
    params.insert("slug".to_owned(), Value::String(ctx.manifest.slug.clone()));
    params.insert("version".to_owned(), Value::String(ctx.version.clone()));
    params.insert("viewId".to_owned(), Value::String(ctx.view_id.clone()));
    params.insert(
        "slot".to_owned(),
        serde_json::to_value(ctx.slot).unwrap_or(Value::Null),
    );
    params.insert(
        "apiVersion".to_owned(),
        Value::String(PLUGIN_API_VERSION.to_owned()),
    );
    params.insert(
        "nshRuntimeVersion".to_owned(),
        Value::String(CURRENT_NSH_RUNTIME_VERSION.to_owned()),
    );
    params.insert("surface".to_owned(), Value::String("desktop".to_owned()));
    params.insert(
        "grantedCapabilities".to_owned(),
        json!(ctx.grants.granted_keys.iter().collect::<Vec<_>>()),
    );
    channel.set_params(params);

    // Outbound URL phishing guard (§5.5): intercept every `openUrl` before the
    // OS opener sees it, verify scheme/userinfo/punycode host, and hand off to
    // the desktop confirmation prompt.
    {
        let ctx = ctx.clone();
        channel.handle_open_url(move |request| {
            match inspect_plugin_outbound_url(request.url(), &ctx.grants.allowed_open_url_schemes) {
                Ok(verified) => {
                    ctx.diagnostics.record(
                        &ctx.plugin_id,
                        PluginDiagnosticLevel::Info,
                        "openUrl",
                        "plugin_url_confirmation_requested",
                        format!(
                            "Requested external URL host `{}` ({})",
                            verified.ascii_host, verified.scheme
                        ),
                    );
                    if ctx.ui_tx.is_some() {
                        ctx.emit_ui_action(PluginUiHostAction::ConfirmOpenUrl {
                            plugin_id: ctx.plugin_id.clone(),
                            display_url: verified.display_url,
                            ascii_host: verified.ascii_host,
                            request,
                        });
                    } else {
                        // Headless host without UI confirmation refuses silent OS launch.
                        request.handled();
                    }
                }
                Err(err) => {
                    ctx.diagnostics.record(
                        &ctx.plugin_id,
                        PluginDiagnosticLevel::RpcDenied,
                        "openUrl",
                        &err.code,
                        &err.message,
                    );
                    // Mark handled so the OS never opens a rejected URL.
                    request.handled();
                }
            }
        });
    }

    for &method in ALL_VIBEX_HOST_METHODS {
        let ctx = ctx.clone();
        channel.handle(method, move |call| {
            dispatch_host_rpc(&ctx, method, call);
        });
    }
}

fn summarize_rpc_params_for_trace(data: &Value) -> String {
    let Some(obj) = data.as_object() else {
        return String::new();
    };
    let mut parts = Vec::new();
    for (k, v) in obj.iter().take(4) {
        let lower = k.to_ascii_lowercase();
        if lower.contains("secret") || lower.contains("token") || lower.contains("password") {
            parts.push(format!("{k}=[REDACTED]"));
            continue;
        }
        match v {
            Value::String(s) => {
                let preview: String = s.chars().take(48).collect();
                parts.push(format!("{k}={preview:?}"));
            }
            Value::Bool(b) => parts.push(format!("{k}={b}")),
            Value::Number(n) => parts.push(format!("{k}={n}")),
            _ => parts.push(k.clone()),
        }
    }
    parts.join(", ")
}

fn dispatch_host_rpc(ctx: &Arc<PluginHostContext>, method: &'static str, call: HostCall) {
    let trace_summary = summarize_rpc_params_for_trace(call.data());
    if !ctx.grants.has_rpc(method) {
        let msg = format!(
            "permission/plugin_capability_denied: plugin `{}` is not granted `{method}`",
            ctx.plugin_id
        );
        ctx.diagnostics.record(
            &ctx.plugin_id,
            PluginDiagnosticLevel::RpcDenied,
            "host_channel",
            "plugin_capability_denied",
            &msg,
        );
        ctx.diagnostics
            .record_rpc_trace(&ctx.plugin_id, method, "denied", 0, &trace_summary);
        call.reject(msg);
        return;
    }

    ctx.diagnostics.record_rpc_allowed(&ctx.plugin_id);
    ctx.diagnostics
        .record_rpc_trace(&ctx.plugin_id, method, "ok", 0, &trace_summary);

    match method {
        // -------------------------------------------------------------------
        // vibex.workspace.*
        // -------------------------------------------------------------------
        "vibex.workspace.activeWorkspace" => {
            let ws = ctx
                .shared
                .active_workspace
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            match ws {
                Some(ws) => {
                    let v1 = PluginApiWorkspaceV1 {
                        workspace_id: ws.workspace_id.as_str().to_owned(),
                        project_name: ws.project_name,
                        root_path: ws.root_path.to_string_lossy().into_owned(),
                        branch: None,
                    };
                    call.resolve(serde_json::to_value(v1).unwrap_or(Value::Null));
                }
                None => call.resolve(Value::Null),
            }
        }
        "vibex.workspace.listWorkspaces" => {
            spawn_backend_rpc(ctx, call, |backend| async move {
                let items = backend
                    .workspace()
                    .list_workspaces()
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                let v1: Vec<PluginApiWorkspaceV1> = items
                    .into_iter()
                    .map(|item| PluginApiWorkspaceV1 {
                        workspace_id: item.workspace.id.as_str().to_owned(),
                        project_name: item.project.name,
                        root_path: item.workspace.root_path,
                        branch: item.git_branch,
                    })
                    .collect();
                serde_json::to_value(v1).map_err(|e| e.to_string())
            });
        }
        "vibex.workspace.listFiles" => {
            let requested_path = call
                .data()
                .get("path")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if let Some(rel) = requested_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && !vibex_core::is_safe_plugin_relative_path(rel)
            {
                call.reject("permission/plugin_capability_denied: unsafe workspace relative path");
                return;
            }
            let ws_override = parse_workspace_id(call.data());
            let active_ws = active_workspace_snapshot(ctx);
            if let (Some(backend), Some(handle)) = (&ctx.backend, &ctx.tokio_handle) {
                let Some(workspace_id) = ws_override.or_else(|| active_ws.map(|w| w.workspace_id))
                else {
                    call.reject("validation/workspace_missing: no active workspace");
                    return;
                };
                let backend = backend.clone();
                handle.spawn(async move {
                    let res = backend
                        .file()
                        .file_tree(FileTreeRequest {
                            workspace_id,
                            path: requested_path,
                            max_depth: Some(3),
                            include_hidden: false,
                        })
                        .await;
                    match res {
                        Ok(entries) => {
                            let v1: Vec<PluginApiFileEntryV1> = entries
                                .into_iter()
                                .map(|entry| PluginApiFileEntryV1 {
                                    name: entry.name,
                                    path: entry.path,
                                    kind: match entry.kind {
                                        FileEntryKind::Directory => "directory".to_owned(),
                                        _ => "file".to_owned(),
                                    },
                                    size_bytes: entry.size_bytes,
                                })
                                .collect();
                            match serde_json::to_value(v1) {
                                Ok(val) => call.resolve(val),
                                Err(err) => call.reject(err.to_string()),
                            }
                        }
                        Err(err) => call.reject(format!("{}: {}", err.code, err.message)),
                    }
                });
            } else if let Some(ws) = active_ws {
                let target = match requested_path.as_deref() {
                    Some(rel) if !rel.trim().is_empty() => {
                        match resolve_confined_workspace_path(&ws.root_path, rel) {
                            Ok(path) => path,
                            Err(err) => {
                                call.reject(format!("{}: {}", err.code, err.message));
                                return;
                            }
                        }
                    }
                    _ => ws.root_path.clone(),
                };
                match fs::read_dir(&target) {
                    Ok(rd) => {
                        let base_rel = requested_path
                            .as_deref()
                            .map(|s| s.trim().trim_matches('/'))
                            .filter(|s| !s.is_empty());
                        let mut entries: Vec<PluginApiFileEntryV1> = rd
                            .flatten()
                            .take(200)
                            .map(|entry| {
                                let name = entry.file_name().to_string_lossy().into_owned();
                                let path = match base_rel {
                                    Some(prefix) => format!("{prefix}/{name}"),
                                    None => name.clone(),
                                };
                                let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
                                let size_bytes = (!is_dir)
                                    .then(|| entry.metadata().ok().map(|m| m.len()))
                                    .flatten();
                                PluginApiFileEntryV1 {
                                    name,
                                    path,
                                    kind: if is_dir {
                                        "directory".to_owned()
                                    } else {
                                        "file".to_owned()
                                    },
                                    size_bytes,
                                }
                            })
                            .collect();
                        entries.sort_by(|a, b| a.name.cmp(&b.name));
                        call.resolve(serde_json::to_value(entries).unwrap_or(Value::Array(vec![])));
                    }
                    Err(err) => call.reject(format!("storage/list_files_failed: {err}")),
                }
            } else {
                call.reject("validation/workspace_missing: no active workspace");
            }
        }
        "vibex.workspace.readFile" => {
            let Some(rel_path) = call
                .data()
                .get("path")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                call.reject("validation/missing_path: `path` string is required");
                return;
            };
            let ws_override = parse_workspace_id(call.data());
            let active_ws = active_workspace_snapshot(ctx);
            let targets_active = ws_override.is_none()
                || active_ws
                    .as_ref()
                    .is_some_and(|ws| ws_override.as_ref() == Some(&ws.workspace_id));
            let is_local_authority = ctx.home_dir.is_some() || ctx.backend.is_none();
            match validate_workspace_relative_path(
                is_local_authority,
                targets_active,
                active_ws.as_ref(),
                &rel_path,
            ) {
                Ok(Some(confined)) => {
                    if ctx.backend.is_none() || ctx.tokio_handle.is_none() {
                        match read_confined_utf8(&confined) {
                            Ok(content) => {
                                let v1 = PluginApiFileReadV1 {
                                    path: rel_path,
                                    content,
                                    revision: None,
                                    truncated: false,
                                };
                                call.resolve(serde_json::to_value(v1).unwrap_or(Value::Null));
                            }
                            Err(msg) => call.reject(msg),
                        }
                        return;
                    }
                }
                Ok(None) => {}
                Err((code, message)) => {
                    ctx.diagnostics.record(
                        &ctx.plugin_id,
                        PluginDiagnosticLevel::RpcDenied,
                        "workspace.readFile",
                        &code,
                        &message,
                    );
                    call.reject(format!("{code}: {message}"));
                    return;
                }
            }

            let Some(workspace_id) = ws_override.or_else(|| active_ws.map(|w| w.workspace_id))
            else {
                call.reject("validation/workspace_missing: no active workspace");
                return;
            };
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let res = backend
                    .file()
                    .read_file(FileReadRequest {
                        workspace_id,
                        path: rel_path,
                        max_bytes: Some(PLUGIN_WORKSPACE_FILE_MAX_BYTES as u64),
                        encoding_override: None,
                    })
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                let v1 = PluginApiFileReadV1 {
                    path: res.path,
                    content: res.content.unwrap_or_default(),
                    revision: (!res.content_revision.is_empty()).then_some(res.content_revision),
                    truncated: res.truncated,
                };
                serde_json::to_value(v1).map_err(|e| e.to_string())
            });
        }
        "vibex.workspace.writeFile" => {
            let Some(rel_path) = call
                .data()
                .get("path")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                call.reject("validation/missing_path: `path` string is required");
                return;
            };
            let Some(content) = call
                .data()
                .get("content")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                call.reject("validation/missing_content: `content` string is required");
                return;
            };
            if content.len() > PLUGIN_WORKSPACE_FILE_MAX_BYTES {
                call.reject(format!(
                    "validation/file_too_large: writeFile exceeds {PLUGIN_WORKSPACE_FILE_MAX_BYTES} bytes"
                ));
                return;
            }
            let ws_override = parse_workspace_id(call.data());
            let active_ws = active_workspace_snapshot(ctx);
            let targets_active = ws_override.is_none()
                || active_ws
                    .as_ref()
                    .is_some_and(|ws| ws_override.as_ref() == Some(&ws.workspace_id));
            let is_local_authority = ctx.home_dir.is_some() || ctx.backend.is_none();
            match validate_workspace_relative_path(
                is_local_authority,
                targets_active,
                active_ws.as_ref(),
                &rel_path,
            ) {
                Ok(Some(confined)) => {
                    if ctx.backend.is_none() || ctx.tokio_handle.is_none() {
                        match write_confined_workspace_file_atomic(&confined, content.as_bytes()) {
                            Ok(()) => {
                                let v1 = PluginApiFileWriteV1 {
                                    ok: true,
                                    path: rel_path,
                                    revision: None,
                                };
                                call.resolve(serde_json::to_value(v1).unwrap_or(Value::Null));
                            }
                            Err(err) => call.reject(format!("storage/write_failed: {err}")),
                        }
                        return;
                    }
                }
                Ok(None) => {}
                Err((code, message)) => {
                    ctx.diagnostics.record(
                        &ctx.plugin_id,
                        PluginDiagnosticLevel::RpcDenied,
                        "workspace.writeFile",
                        &code,
                        &message,
                    );
                    call.reject(format!("{code}: {message}"));
                    return;
                }
            }

            let Some(workspace_id) = ws_override.or_else(|| active_ws.map(|w| w.workspace_id))
            else {
                call.reject("validation/workspace_missing: no active workspace");
                return;
            };
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let res = backend
                    .file()
                    .write_file(MutationRequest::new(FileWriteRequest {
                        workspace_id,
                        path: rel_path,
                        content,
                        create_if_missing: true,
                        expected_revision: None,
                        encoding: None,
                        line_ending: None,
                    }))
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                let v1 = PluginApiFileWriteV1 {
                    ok: true,
                    path: res.path,
                    revision: (!res.content_revision.is_empty()).then_some(res.content_revision),
                };
                serde_json::to_value(v1).map_err(|e| e.to_string())
            });
        }
        "vibex.workspace.openFileAt" => {
            let Some(rel_path) = call
                .data()
                .get("path")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                call.reject("validation/missing_path: `path` string is required");
                return;
            };
            let line = call
                .data()
                .get("line")
                .and_then(Value::as_u64)
                .map(|v| v as u32);
            let column = call
                .data()
                .get("column")
                .and_then(Value::as_u64)
                .map(|v| v as u32);
            let active_ws = active_workspace_snapshot(ctx);
            let is_local_authority = ctx.home_dir.is_some() || ctx.backend.is_none();
            if let Some(ws) = &active_ws {
                if let Err((code, message)) =
                    validate_workspace_relative_path(is_local_authority, true, Some(ws), &rel_path)
                {
                    call.reject(format!("{code}: {message}"));
                    return;
                }
                ctx.emit_ui_action(PluginUiHostAction::OpenFileAt {
                    plugin_id: ctx.plugin_id.clone(),
                    workspace_id: ws.workspace_id.clone(),
                    relative_path: rel_path,
                    line,
                    column,
                });
                call.resolve(json!({ "ok": true }));
            } else {
                call.reject("validation/workspace_missing: no active workspace");
            }
        }

        // -------------------------------------------------------------------
        // vibex.git.*
        // -------------------------------------------------------------------
        "vibex.git.status" => {
            let Some(workspace_id) =
                parse_workspace_id(call.data()).or_else(|| active_workspace_id(ctx))
            else {
                call.reject("validation/workspace_missing: no active workspace");
                return;
            };
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let res = backend
                    .git()
                    .git_status(workspace_id)
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                let v1 = PluginApiGitStatusV1 {
                    branch: res.branch,
                    clean: !res.dirty,
                    ahead: 0,
                    behind: 0,
                    entries: res
                        .changes
                        .into_iter()
                        .map(|ch| PluginApiGitStatusEntryV1 {
                            path: ch.path,
                            status: match ch.kind {
                                GitChangeKind::Added => "added",
                                GitChangeKind::Modified => "modified",
                                GitChangeKind::Deleted => "deleted",
                                GitChangeKind::Renamed => "renamed",
                                GitChangeKind::Copied => "copied",
                                GitChangeKind::TypeChanged => "type_changed",
                                GitChangeKind::Untracked => "untracked",
                                GitChangeKind::Unmerged => "unmerged",
                                GitChangeKind::Unknown => "unknown",
                            }
                            .to_owned(),
                            staged: ch.staged,
                            unstaged: ch.unstaged,
                        })
                        .collect(),
                };
                serde_json::to_value(v1).map_err(|e| e.to_string())
            });
        }
        "vibex.git.diff" => {
            let Some(workspace_id) =
                parse_workspace_id(call.data()).or_else(|| active_workspace_id(ctx))
            else {
                call.reject("validation/workspace_missing: no active workspace");
                return;
            };
            let path = call
                .data()
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let staged = call
                .data()
                .get("staged")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let res = backend
                    .git()
                    .git_diff(GitDiffRequest {
                        workspace_id,
                        path,
                        staged,
                    })
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            });
        }
        "vibex.git.branches" => {
            let Some(workspace_id) =
                parse_workspace_id(call.data()).or_else(|| active_workspace_id(ctx))
            else {
                call.reject("validation/workspace_missing: no active workspace");
                return;
            };
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let res = backend
                    .git()
                    .git_branch_list(workspace_id)
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            });
        }
        "vibex.git.log" => {
            let Some(workspace_id) =
                parse_workspace_id(call.data()).or_else(|| active_workspace_id(ctx))
            else {
                call.reject("validation/workspace_missing: no active workspace");
                return;
            };
            let limit = call
                .data()
                .get("limit")
                .and_then(Value::as_u64)
                .map(|v| (v as u32).clamp(1, 100))
                .unwrap_or(25);
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let res = backend
                    .git()
                    .git_history(GitHistoryRequest {
                        workspace_id,
                        limit: Some(limit),
                        before_commit: None,
                        ref_name: None,
                        all_branches: false,
                        skip: None,
                        author: None,
                        query: None,
                        authored_after_ms: None,
                        authored_before_ms: None,
                    })
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            });
        }
        "vibex.git.stage" => {
            let Some(workspace_id) =
                parse_workspace_id(call.data()).or_else(|| active_workspace_id(ctx))
            else {
                call.reject("validation/workspace_missing: no active workspace");
                return;
            };
            let paths: Vec<String> = call
                .data()
                .get("paths")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if paths.is_empty()
                || paths
                    .iter()
                    .any(|p| !vibex_core::is_safe_plugin_relative_path(p))
            {
                call.reject("validation/invalid_paths: safe relative `paths` array is required");
                return;
            }
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let res = backend
                    .git()
                    .stage(MutationRequest::new(GitStageRequest {
                        workspace_id,
                        paths,
                    }))
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            });
        }
        "vibex.git.commit" => {
            let Some(workspace_id) =
                parse_workspace_id(call.data()).or_else(|| active_workspace_id(ctx))
            else {
                call.reject("validation/workspace_missing: no active workspace");
                return;
            };
            let Some(message) = call
                .data()
                .get("message")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(str::to_owned)
            else {
                call.reject("validation/missing_message: non-empty commit `message` is required");
                return;
            };
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let res = backend
                    .git()
                    .commit(MutationRequest::new(GitCommitRequest {
                        workspace_id,
                        message,
                        paths: Vec::new(),
                        amend: false,
                        push_after: false,
                    }))
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            });
        }
        "vibex.git.forge.summary" => {
            let Some(workspace_id) =
                parse_workspace_id(call.data()).or_else(|| active_workspace_id(ctx))
            else {
                call.reject("validation/workspace_missing: no active workspace");
                return;
            };
            let branch_override = call
                .data()
                .get("branch")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let limit = call
                .data()
                .get("limit")
                .and_then(Value::as_u64)
                .map(|v| (v as u32).clamp(1, 25))
                .unwrap_or(10);
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let (readiness, capabilities, repo) = backend
                    .forge()
                    .probe_readiness(workspace_id.clone())
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                let branch_status = backend
                    .forge()
                    .get_branch_status(workspace_id.clone(), branch_override)
                    .await
                    .ok();
                let open_change_requests = backend
                    .forge()
                    .list_change_requests(ChangeRequestListQuery {
                        workspace_id: Some(workspace_id.clone()),
                        repo: repo.clone(),
                        state: Some("open".to_owned()),
                        author: None,
                        review_requested: false,
                        search: None,
                        limit,
                        cursor: None,
                    })
                    .await
                    .ok()
                    .map(|p| p.items)
                    .unwrap_or_default();
                let open_issues = backend
                    .forge()
                    .list_issues(IssueListQuery {
                        workspace_id: Some(workspace_id),
                        repo: repo.clone(),
                        state: Some("open".to_owned()),
                        author: None,
                        assignee: None,
                        label: None,
                        search: None,
                        limit,
                        cursor: None,
                    })
                    .await
                    .ok()
                    .map(|p| p.items)
                    .unwrap_or_default();
                Ok(json!({
                    "readiness": readiness,
                    "capabilities": capabilities,
                    "repo": repo,
                    "branchStatus": branch_status,
                    "openChangeRequests": open_change_requests,
                    "openIssues": open_issues,
                }))
            });
        }

        // -------------------------------------------------------------------
        // vibex.agent.* & vibex.bot.*
        // -------------------------------------------------------------------
        "vibex.agent.activeSession" | "vibex.bot.activeSession" => {
            let session = ctx
                .shared
                .active_session
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            match session {
                Some(s) => {
                    let v1 = PluginApiSessionV1 {
                        session_id: s.session_id,
                        mode: s.mode,
                        title: s.title,
                        workspace_id: s.workspace_id,
                    };
                    call.resolve(serde_json::to_value(v1).unwrap_or(Value::Null));
                }
                None => call.resolve(Value::Null),
            }
        }
        "vibex.agent.usageSnapshot" | "vibex.bot.usageSnapshot" => {
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let res = backend
                    .agent()
                    .usage_statistics(AgentUsageStatisticsRequest::default())
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            });
        }
        "vibex.agent.helperAi.complete" | "vibex.bot.helperAi.complete" => {
            let system = call
                .data()
                .get("system")
                .and_then(Value::as_str)
                .unwrap_or("You are a concise helper assistant invoked by a Vibex plugin.")
                .to_owned();
            let Some(prompt) = call
                .data()
                .get("prompt")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
            else {
                call.reject("validation/missing_prompt: non-empty `prompt` string is required");
                return;
            };
            let max_tokens = call
                .data()
                .get("maxTokens")
                .and_then(Value::as_u64)
                .map(|v| (v as u32).clamp(16, 4096))
                .unwrap_or(512);
            let model = call
                .data()
                .get("model")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| "default".to_owned());
            let request = HelperCompletionRequest {
                target: HelperTarget::Gateway { model },
                system,
                user: prompt,
                max_tokens,
                temperature: Some(0.2),
                timeout: Duration::from_secs(15),
            };
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let res = backend
                    .management()
                    .helper_complete(request)
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            });
        }
        "vibex.agent.sendMessage" | "vibex.bot.sendMessage" => {
            if let Err(err) = ctx.check_agent_send_rate_limit() {
                call.reject(err);
                return;
            }
            let Some(text) = call
                .data()
                .get("text")
                .or_else(|| call.data().get("message"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(AGENT_SEND_MAX_CHARS).collect::<String>())
            else {
                call.reject("validation/missing_text: non-empty `text` string is required");
                return;
            };
            let session_id = call
                .data()
                .get("sessionId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            ctx.emit_ui_action(PluginUiHostAction::AgentSendMessage {
                plugin_id: ctx.plugin_id.clone(),
                plugin_name: ctx.manifest.name.clone(),
                text,
                session_id,
            });
            call.resolve(json!({ "ok": true }));
        }
        "vibex.agent.postCard" | "vibex.bot.postCard" => {
            if let Err(err) = ctx.check_agent_send_rate_limit() {
                call.reject(err);
                return;
            }
            let title = call
                .data()
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or(&ctx.manifest.name)
                .chars()
                .take(120)
                .collect::<String>();
            let Some(markdown) = call
                .data()
                .get("markdown")
                .or_else(|| call.data().get("body"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(AGENT_SEND_MAX_CHARS).collect::<String>())
            else {
                call.reject("validation/missing_markdown: non-empty `markdown` string is required");
                return;
            };
            let tone = call
                .data()
                .get("tone")
                .and_then(Value::as_str)
                .unwrap_or("info")
                .to_owned();
            ctx.emit_ui_action(PluginUiHostAction::AgentPostCard {
                plugin_id: ctx.plugin_id.clone(),
                plugin_name: ctx.manifest.name.clone(),
                title,
                markdown,
                tone,
            });
            call.resolve(json!({ "ok": true }));
        }
        "vibex.agent.subscribeTimeline" | "vibex.bot.subscribeTimeline" => {
            let subscribe = call
                .data()
                .get("subscribe")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            ctx.emit_ui_action(PluginUiHostAction::SubscribeTimeline {
                plugin_id: ctx.plugin_id.clone(),
                view_id: ctx.view_id.clone(),
                subscribe,
            });
            call.resolve(json!({ "subscribed": subscribe }));
        }
        "vibex.agent.tools.respond" => {
            let Some(call_id) = call
                .data()
                .get("callId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                call.reject("validation/missing_call_id: `callId` string is required");
                return;
            };
            let ok = call
                .data()
                .get("ok")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let outcome = if ok {
                Ok(call.data().get("result").cloned().unwrap_or(Value::Null))
            } else {
                Err(call
                    .data()
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("plugin agent tool returned an error")
                    .to_owned())
            };
            let matched = ctx
                .pending_tool_calls
                .as_ref()
                .is_some_and(|pending| pending.resolve(call_id, outcome));
            call.resolve(json!({ "matched": matched }));
        }

        // -------------------------------------------------------------------
        // vibex.ui.*
        // -------------------------------------------------------------------
        "vibex.ui.toast" => {
            if let Err(err) = ctx.rate_limiter.check_toast() {
                ctx.diagnostics.record(
                    &ctx.plugin_id,
                    PluginDiagnosticLevel::Warn,
                    "rate_limit",
                    "plugin_rate_limited",
                    &err,
                );
                call.reject(err);
                return;
            }
            let title = call
                .data()
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or(&ctx.manifest.name)
                .chars()
                .take(80)
                .collect();
            let message = call
                .data()
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .chars()
                .take(240)
                .collect();
            let level = call
                .data()
                .get("level")
                .and_then(Value::as_str)
                .unwrap_or("info")
                .to_owned();
            ctx.emit_ui_action(PluginUiHostAction::Toast {
                plugin_id: ctx.plugin_id.clone(),
                title,
                message,
                level,
            });
            call.resolve(json!({ "ok": true }));
        }
        "vibex.ui.confirm" => {
            let Some(message) = call
                .data()
                .get("message")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(1_000).collect::<String>())
            else {
                call.reject("validation/missing_message: non-empty `message` string is required");
                return;
            };
            let title = call
                .data()
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&ctx.manifest.name)
                .chars()
                .take(100)
                .collect();
            let confirm_label = call
                .data()
                .get("confirmLabel")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(48).collect());
            let cancel_label = call
                .data()
                .get("cancelLabel")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(48).collect());
            let destructive = call
                .data()
                .get("destructive")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let (Some(ui_tx), Some(handle)) = (ctx.ui_tx.clone(), ctx.tokio_handle.clone()) else {
                // Fail closed in headless environments without a user dialog.
                call.resolve(json!({ "confirmed": false }));
                return;
            };
            let (tx, rx) = tokio::sync::oneshot::channel();
            if ui_tx
                .unbounded_send(PluginUiHostAction::ConfirmDialog {
                    plugin_id: ctx.plugin_id.clone(),
                    plugin_name: ctx.manifest.name.clone(),
                    title,
                    message,
                    confirm_label,
                    cancel_label,
                    destructive,
                    responder: tx,
                })
                .is_err()
            {
                call.resolve(json!({ "confirmed": false }));
                return;
            }
            handle.spawn(async move {
                let confirmed = rx.await.unwrap_or(false);
                call.resolve(json!({ "confirmed": confirmed }));
            });
        }
        "vibex.ui.setStatusBadge" => {
            let text = call
                .data()
                .get("text")
                .and_then(Value::as_str)
                .map(|s| s.trim().chars().take(24).collect::<String>())
                .filter(|s| !s.is_empty());
            ctx.emit_ui_action(PluginUiHostAction::SetStatusBadge {
                plugin_id: ctx.plugin_id.clone(),
                text,
            });
            call.resolve(json!({ "ok": true }));
        }
        "vibex.ui.openSlot" => {
            let Some(view_id) = call
                .data()
                .get("viewId")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                call.reject("validation/missing_view_id: `viewId` string is required");
                return;
            };
            if !ctx
                .manifest
                .contributes
                .views
                .iter()
                .any(|v| v.id == view_id)
            {
                call.reject(
                    "permission/plugin_capability_denied: viewId is not declared by this plugin",
                );
                return;
            }
            ctx.emit_ui_action(PluginUiHostAction::OpenSlot {
                plugin_id: ctx.plugin_id.clone(),
                view_id,
            });
            call.resolve(json!({ "ok": true }));
        }
        "vibex.ui.closeSlot" => {
            let view_id = call
                .data()
                .get("viewId")
                .and_then(Value::as_str)
                .unwrap_or(&ctx.view_id)
                .to_owned();
            ctx.emit_ui_action(PluginUiHostAction::CloseSlot {
                plugin_id: ctx.plugin_id.clone(),
                view_id,
            });
            call.resolve(json!({ "ok": true }));
        }
        "vibex.ui.openWindow" => {
            let view_id = call
                .data()
                .get("viewId")
                .and_then(Value::as_str)
                .unwrap_or(&ctx.view_id)
                .to_owned();
            if !ctx
                .manifest
                .contributes
                .views
                .iter()
                .any(|v| v.id == view_id)
            {
                call.reject(
                    "permission/plugin_capability_denied: viewId is not declared by this plugin",
                );
                return;
            }
            let title = call
                .data()
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or(&ctx.manifest.name)
                .chars()
                .take(80)
                .collect();
            let width = call
                .data()
                .get("width")
                .and_then(Value::as_f64)
                .map(|w| (w as f32).clamp(320.0, 1440.0));
            let height = call
                .data()
                .get("height")
                .and_then(Value::as_f64)
                .map(|h| (h as f32).clamp(240.0, 1080.0));
            ctx.emit_ui_action(PluginUiHostAction::OpenFloatingWindow {
                plugin_id: ctx.plugin_id.clone(),
                view_id,
                title,
                width,
                height,
            });
            call.resolve(json!({ "ok": true }));
        }
        "vibex.ui.registerCommand" => {
            let Some(command_id) = call
                .data()
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 64)
                .map(str::to_owned)
            else {
                call.reject("validation/missing_command_id: non-empty `id` string is required");
                return;
            };
            let Some(title) = call
                .data()
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(80).collect::<String>())
            else {
                call.reject(
                    "validation/missing_command_title: non-empty `title` string is required",
                );
                return;
            };
            ctx.emit_ui_action(PluginUiHostAction::RegisterCommand {
                plugin_id: ctx.plugin_id.clone(),
                command_id,
                title,
            });
            call.resolve(json!({ "ok": true }));
        }

        // -------------------------------------------------------------------
        // vibex.theme.*
        // -------------------------------------------------------------------
        "vibex.theme.current" => {
            let theme = ctx
                .shared
                .current_theme
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            match theme {
                Some(t) => {
                    let v1 = PluginApiThemeV1 {
                        theme_id: t.theme_id,
                        mode: t.mode,
                        is_dark: t.is_dark,
                        catalog_generation: t.catalog_generation,
                        reduced_motion: t.reduced_motion,
                        ambient_shader_allowed: !t.reduced_motion,
                    };
                    call.resolve(serde_json::to_value(v1).unwrap_or(Value::Null));
                }
                None => call.resolve(Value::Null),
            }
        }
        "vibex.theme.applyPreview" | "vibex.theme.registerRuntimeVariant" => {
            if let Err(err) = ctx.check_theme_rate_limit() {
                call.reject(err);
                return;
            }
            let theme_json = if let Some(raw) = call.data().get("themeJson").and_then(Value::as_str)
            {
                raw.to_owned()
            } else if let Some(obj) = call.data().get("theme") {
                obj.to_string()
            } else {
                call.reject("validation/plugin_theme_invalid: `themeJson` or `theme` is required");
                return;
            };
            if let Err(err) = vibex_ui::load_plugin_themes_str(
                ctx.plugin_id.as_str(),
                &ctx.manifest.slug,
                &ctx.version,
                &theme_json,
            ) {
                call.reject(format!("validation/plugin_theme_invalid: {err}"));
                return;
            }
            if method == "vibex.theme.registerRuntimeVariant" {
                ctx.emit_ui_action(PluginUiHostAction::ThemeRegisterRuntimeVariant {
                    plugin_id: ctx.plugin_id.clone(),
                    theme_json,
                });
            } else {
                ctx.emit_ui_action(PluginUiHostAction::ThemeApplyPreview {
                    plugin_id: ctx.plugin_id.clone(),
                    theme_json,
                });
            }
            call.resolve(json!({ "ok": true }));
        }
        "vibex.theme.clearPreview" => {
            ctx.emit_ui_action(PluginUiHostAction::ThemeClearPreview {
                plugin_id: ctx.plugin_id.clone(),
            });
            call.resolve(json!({ "ok": true }));
        }

        // -------------------------------------------------------------------
        // vibex.storage.kv.* & vibex.secrets.has
        // -------------------------------------------------------------------
        "vibex.storage.kv.get" => {
            let Some(key) = call
                .data()
                .get("key")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                call.reject("validation/missing_key: `key` string is required");
                return;
            };
            if ctx.home_dir.is_none() && ctx.backend.is_some() && ctx.tokio_handle.is_some() {
                let plugin_id = ctx.plugin_id.clone();
                spawn_backend_rpc(ctx, call, move |backend| async move {
                    backend
                        .plugin()
                        .plugin_kv_get(PluginKvGetRequest { plugin_id, key })
                        .await
                        .map_err(|e| format!("{}: {}", e.code, e.message))
                });
                return;
            }
            let val = ctx.kv_store.get(&key).unwrap_or(Value::Null);
            call.resolve(val);
        }
        "vibex.storage.kv.set" => {
            if let Err(err) = ctx.rate_limiter.check_kv_write() {
                ctx.diagnostics.record(
                    &ctx.plugin_id,
                    PluginDiagnosticLevel::Warn,
                    "rate_limit",
                    "plugin_rate_limited",
                    &err,
                );
                call.reject(err);
                return;
            }
            let Some(key) = call
                .data()
                .get("key")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                call.reject("validation/missing_key: `key` string is required");
                return;
            };
            let value = call.data().get("value").cloned().unwrap_or(Value::Null);
            if ctx.home_dir.is_none() && ctx.backend.is_some() && ctx.tokio_handle.is_some() {
                let plugin_id = ctx.plugin_id.clone();
                spawn_backend_rpc(ctx, call, move |backend| async move {
                    backend
                        .plugin()
                        .plugin_kv_set(MutationRequest::new(PluginKvSetRequest {
                            plugin_id,
                            key,
                            value,
                        }))
                        .await
                        .map_err(|e| format!("{}: {}", e.code, e.message))?;
                    Ok(json!({ "ok": true }))
                });
                return;
            }
            match ctx.kv_store.set(key, value) {
                Ok(()) => call.resolve(json!({ "ok": true })),
                Err(err) => call.reject(format!("storage/plugin_kv_failed: {err}")),
            }
        }
        "vibex.storage.kv.delete" => {
            let Some(key) = call
                .data()
                .get("key")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                call.reject("validation/missing_key: `key` string is required");
                return;
            };
            if ctx.home_dir.is_none() && ctx.backend.is_some() && ctx.tokio_handle.is_some() {
                let plugin_id = ctx.plugin_id.clone();
                spawn_backend_rpc(ctx, call, move |backend| async move {
                    let deleted = backend
                        .plugin()
                        .plugin_kv_delete(MutationRequest::new(PluginKvDeleteRequest {
                            plugin_id,
                            key,
                        }))
                        .await
                        .map_err(|e| format!("{}: {}", e.code, e.message))?;
                    Ok(json!({ "deleted": deleted }))
                });
                return;
            }
            match ctx.kv_store.delete(&key) {
                Ok(deleted) => call.resolve(json!({ "deleted": deleted })),
                Err(err) => call.reject(format!("storage/plugin_kv_failed: {err}")),
            }
        }
        "vibex.storage.kv.list" => {
            let prefix = call
                .data()
                .get("prefix")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if ctx.home_dir.is_none() && ctx.backend.is_some() && ctx.tokio_handle.is_some() {
                let plugin_id = ctx.plugin_id.clone();
                spawn_backend_rpc(ctx, call, move |backend| async move {
                    let res = backend
                        .plugin()
                        .plugin_kv_list(PluginKvListRequest { plugin_id, prefix })
                        .await
                        .map_err(|e| format!("{}: {}", e.code, e.message))?;
                    Ok(json!({ "keys": res.keys }))
                });
                return;
            }
            let keys = ctx.kv_store.list_keys(prefix.as_deref());
            call.resolve(json!({ "keys": keys }));
        }
        "vibex.secrets.has" => {
            let Some(setting_key) = call
                .data()
                .get("key")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                call.reject("validation/missing_key: `key` string is required");
                return;
            };
            let plugin_id = ctx.plugin_id.clone();
            if ctx.backend.is_none() || ctx.tokio_handle.is_none() {
                call.resolve(json!({ "configured": false }));
                return;
            }
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let detail = backend
                    .plugin()
                    .get_plugin_detail(PluginDetailRequest { plugin_id })
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                let configured = detail
                    .secrets
                    .iter()
                    .any(|s| s.setting_key == setting_key && s.setup_state == "configured");
                Ok(json!({ "configured": configured }))
            });
        }
        "vibex.secrets.requestSet" => {
            let Some(setting_key) = call
                .data()
                .get("key")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
            else {
                call.reject("validation/missing_key: `key` string is required");
                return;
            };
            let secret_prop = ctx
                .manifest
                .contributes
                .settings_schema
                .as_ref()
                .and_then(|s| s.get("properties"))
                .and_then(Value::as_object)
                .and_then(|props| props.get(&setting_key));
            let is_declared_secret = secret_prop
                .and_then(|p| p.get("format"))
                .and_then(Value::as_str)
                == Some("secret");
            if !is_declared_secret {
                call.reject(format!(
                    "permission/plugin_capability_denied: `{setting_key}` is not declared as a `format: \"secret\"` setting in vibex-plugin.json"
                ));
                return;
            }
            let setting_title = secret_prop
                .and_then(|p| p.get("title"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&setting_key)
                .chars()
                .take(80)
                .collect();
            let reason = call
                .data()
                .get("reason")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(400).collect());
            let (Some(ui_tx), Some(handle)) = (ctx.ui_tx.clone(), ctx.tokio_handle.clone()) else {
                call.resolve(json!({ "configured": false, "cancelled": true }));
                return;
            };
            let (tx, rx) = tokio::sync::oneshot::channel();
            if ui_tx
                .unbounded_send(PluginUiHostAction::RequestSetSecret {
                    plugin_id: ctx.plugin_id.clone(),
                    plugin_name: ctx.manifest.name.clone(),
                    setting_key,
                    setting_title,
                    reason,
                    responder: tx,
                })
                .is_err()
            {
                call.resolve(json!({ "configured": false, "cancelled": true }));
                return;
            }
            handle.spawn(async move {
                match rx.await {
                    Ok(Ok(true)) => call.resolve(json!({ "configured": true, "cancelled": false })),
                    Ok(Ok(false)) | Err(_) => {
                        call.resolve(json!({ "configured": false, "cancelled": true }))
                    }
                    Ok(Err(err)) => call.reject(err),
                }
            });
        }

        // -------------------------------------------------------------------
        // vibex.app.* (capability negotiation, host locale & non-secret settings)
        // -------------------------------------------------------------------
        "vibex.app.capabilities" => {
            let caps = PluginApiCapabilitiesV1::desktop_default(
                env!("CARGO_PKG_VERSION"),
                ctx.grants.allowed_host_rpcs.iter().cloned().collect(),
                ctx.grants.granted_keys.iter().cloned().collect(),
            );
            match serde_json::to_value(caps) {
                Ok(val) => call.resolve(val),
                Err(err) => call.reject(format!("internal/serialize_failed: {err}")),
            }
        }
        "vibex.app.locale" => {
            let nsh_locale = crate::nsh_host::current_nsh_locale();
            call.resolve(json!({
                "locale": nsh_locale.shared().tag(),
                "bcp47": nsh_locale.bcp47(),
            }));
        }
        "vibex.app.settings" => {
            let mut merged = Map::new();
            if let Some(props) = ctx
                .manifest
                .contributes
                .settings_schema
                .as_ref()
                .and_then(|s| s.get("properties"))
                .and_then(Value::as_object)
            {
                for (key, prop) in props {
                    let is_secret = prop.get("format").and_then(Value::as_str) == Some("secret");
                    if !is_secret && let Some(default_val) = prop.get("default") {
                        merged.insert(key.clone(), default_val.clone());
                    }
                }
            }
            if ctx.backend.is_none() || ctx.tokio_handle.is_none() {
                call.resolve(json!({ "values": merged }));
                return;
            }
            let plugin_id = ctx.plugin_id.clone();
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let detail = backend
                    .plugin()
                    .get_plugin_detail(PluginDetailRequest { plugin_id })
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                for entry in detail.settings {
                    merged.insert(entry.setting_key, entry.value);
                }
                Ok(json!({ "values": merged }))
            });
        }

        // -------------------------------------------------------------------
        // vibex.mcp.* (strictly scoped to plugin's own declared servers)
        // -------------------------------------------------------------------
        "vibex.mcp.status" => {
            let servers: Vec<Value> = ctx
                .manifest
                .contributes
                .mcp_servers
                .iter()
                .map(|s| {
                    json!({
                        "id": s.id,
                        "displayName": s.display_name,
                        "transport": s.transport,
                        "exposeToAgentsByDefault": s.expose_to_agents_by_default,
                    })
                })
                .collect();
            call.resolve(json!({ "servers": servers }));
        }
        "vibex.mcp.listOwnTools" => {
            let tools: Vec<Value> = ctx
                .manifest
                .contributes
                .agent_tools
                .iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "description": t.description,
                        "inputSchema": t.input_schema,
                    })
                })
                .collect();
            call.resolve(json!({ "tools": tools }));
        }
        "vibex.mcp.callOwnTool" => {
            let Some(tool_name) = call
                .data()
                .get("name")
                .or_else(|| call.data().get("toolName"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
            else {
                call.reject("validation/missing_tool_name: non-empty `name` string is required");
                return;
            };
            let server_id = call
                .data()
                .get("serverId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let arguments = call
                .data()
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let req = PluginCallOwnMcpToolRequest {
                plugin_id: ctx.plugin_id.clone(),
                server_id,
                tool_name,
                arguments,
            };
            spawn_backend_rpc(ctx, call, move |backend| async move {
                backend
                    .plugin()
                    .call_plugin_own_mcp_tool(req)
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))
            });
        }

        // -------------------------------------------------------------------
        // vibex.http.request (host-signed, secret-injected HTTP proxy)
        // -------------------------------------------------------------------
        "vibex.http.request" => {
            let http_guard = match ctx.rate_limiter.acquire_http_slot() {
                Ok(guard) => guard,
                Err(err) => {
                    ctx.diagnostics.record(
                        &ctx.plugin_id,
                        PluginDiagnosticLevel::Warn,
                        "rate_limit",
                        "plugin_rate_limited",
                        &err,
                    );
                    call.reject(err);
                    return;
                }
            };
            if ctx.home_dir.is_none() && ctx.backend.is_some() && ctx.tokio_handle.is_some() {
                let raw_url = match call
                    .data()
                    .get("url")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(url) => url.to_owned(),
                    None => {
                        call.reject("validation/missing_url: `url` string is required");
                        return;
                    }
                };
                let parsed = match url::Url::parse(&raw_url) {
                    Ok(u) => u,
                    Err(err) => {
                        call.reject(format!(
                            "validation/invalid_url: failed to parse url: {err}"
                        ));
                        return;
                    }
                };
                let Some(host) = parsed.host_str() else {
                    call.reject("validation/invalid_url: URL has no host");
                    return;
                };
                if is_cloud_metadata_host(host) {
                    call.reject(
                        "permission/plugin_network_denied: cloud instance metadata endpoints are strictly forbidden",
                    );
                    return;
                }
                let method_str = call
                    .data()
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or("GET")
                    .trim()
                    .to_ascii_uppercase();
                let public_ok = is_valid_plugin_public_https_url(&raw_url)
                    && is_http_request_allowed(&ctx.grants, host, &method_str, parsed.path());
                let private_ok = !public_ok
                    && (is_private_http_request_allowed(
                        None,
                        &ctx.plugin_id,
                        &ctx.grants,
                        &raw_url,
                        host,
                        parsed.port_or_known_default(),
                        parsed.path(),
                    ) || ctx
                        .grants
                        .allowed_private_hosts
                        .iter()
                        .any(|p| p.trim().starts_with("${setting:")));
                if !public_ok && !private_ok {
                    call.reject(format!(
                        "permission/plugin_network_denied: `{method_str} {host}{}` is not allowed by approved public or private network capabilities",
                        parsed.path()
                    ));
                    return;
                }
                let mut headers = BTreeMap::new();
                if let Some(obj) = call.data().get("headers").and_then(Value::as_object) {
                    for (k, v) in obj {
                        if let Some(s) = v.as_str() {
                            headers.insert(k.clone(), s.to_owned());
                        }
                    }
                }
                let body = call.data().get("body").cloned();
                let timeout_ms = call.data().get("timeoutMs").and_then(Value::as_u64);
                let req = PluginProxyHttpRequest {
                    plugin_id: ctx.plugin_id.clone(),
                    url: raw_url,
                    method: Some(method_str),
                    headers,
                    body,
                    timeout_ms,
                };
                spawn_backend_rpc(ctx, call, move |backend| async move {
                    let _http_guard = http_guard;
                    let res = backend
                        .plugin()
                        .proxy_plugin_http_request(req)
                        .await
                        .map_err(|e| format!("{}: {}", e.code, e.message))?;
                    let v1 = PluginApiHttpResponseV1::from(res);
                    serde_json::to_value(v1).map_err(|e| e.to_string())
                });
                return;
            }
            let Some(handle) = ctx.tokio_handle.clone() else {
                call.reject("capability/runtime_unavailable: async runtime handle is unavailable");
                return;
            };
            let rpc_guard = match ctx.rate_limiter.acquire_async_rpc_slot() {
                Ok(guard) => guard,
                Err(err) => {
                    call.reject(err);
                    return;
                }
            };
            let home_dir = ctx.home_dir.clone();
            let plugin_id = ctx.plugin_id.clone();
            let grants = ctx.grants.clone();
            let oauth = ctx.manifest.contributes.oauth.clone();
            let params = call.data().clone();
            handle.spawn(async move {
                let _http_guard = http_guard;
                let _rpc_guard = rpc_guard;
                match execute_plugin_http_request(
                    home_dir.as_deref(),
                    &plugin_id,
                    &grants,
                    oauth.as_ref(),
                    &params,
                )
                .await
                {
                    Ok(value) => call.resolve(value),
                    Err(err) => call.reject(err),
                }
            });
        }

        // -------------------------------------------------------------------
        // vibex.auth.* (plugin-level OAuth 2.0 / PKCE hosted exclusively in Rust)
        // -------------------------------------------------------------------
        "vibex.auth.status" => {
            if let Some(home) = ctx.home_dir.as_deref() {
                let svc =
                    vibex_config_switch::PluginConfigService::new(home, home.join("vibex.db"));
                match svc.plugin_oauth_status(&ctx.plugin_id) {
                    Ok(status) => {
                        match serde_json::to_value(PluginApiOAuthStatusV1::from(status)) {
                            Ok(val) => call.resolve(val),
                            Err(err) => call.reject(format!("auth/serialize_failed: {err}")),
                        }
                    }
                    Err(err) => call.reject(format!("{}: {}", err.code, err.message)),
                }
                return;
            }
            if ctx.backend.is_some() && ctx.tokio_handle.is_some() {
                let plugin_id = ctx.plugin_id.clone();
                spawn_backend_rpc(ctx, call, move |backend| async move {
                    let status = backend
                        .plugin()
                        .get_plugin_oauth_status(plugin_id)
                        .await
                        .map_err(|e| format!("{}: {}", e.code, e.message))?;
                    serde_json::to_value(PluginApiOAuthStatusV1::from(status))
                        .map_err(|err| format!("auth/serialize_failed: {err}"))
                });
                return;
            }
            let fallback = PluginApiOAuthStatusV1 {
                connected: false,
                provider_name: ctx
                    .manifest
                    .contributes
                    .oauth
                    .as_ref()
                    .map(|o| o.provider_name.clone())
                    .unwrap_or_else(|| ctx.manifest.name.clone()),
                account_label: None,
                expires_at_ms: None,
                scopes: Vec::new(),
            };
            call.resolve(serde_json::to_value(fallback).unwrap_or(Value::Null));
        }
        "vibex.auth.connect" => {
            let Some(oauth) = ctx.manifest.contributes.oauth.clone() else {
                call.reject(
                    "validation/oauth_not_declared: plugin does not declare `contributes.oauth`",
                );
                return;
            };
            if let (Some(home), Some(handle)) = (ctx.home_dir.clone(), ctx.tokio_handle.clone()) {
                let plugin_id = ctx.plugin_id.clone();
                handle.spawn(async move {
                    match run_plugin_oauth_connect(&home, &plugin_id, &oauth).await {
                        Ok(status) => {
                            match serde_json::to_value(PluginApiOAuthStatusV1::from(status)) {
                                Ok(val) => call.resolve(val),
                                Err(err) => call.reject(format!("auth/serialize_failed: {err}")),
                            }
                        }
                        Err(err) => call.reject(err),
                    }
                });
                return;
            }
            if ctx.backend.is_some() && ctx.tokio_handle.is_some() {
                let plugin_id = ctx.plugin_id.clone();
                spawn_backend_rpc(ctx, call, move |backend| async move {
                    let params = backend
                        .plugin()
                        .prepare_plugin_oauth_connect(plugin_id.clone())
                        .await
                        .map_err(|e| format!("{}: {}", e.code, e.message))?;
                    let status = match params.oauth.grant_flow {
                        vibex_core::PluginOAuthGrantFlow::ClientCredentials => backend
                            .plugin()
                            .connect_plugin_oauth_client_credentials(MutationRequest::new(
                                plugin_id,
                            ))
                            .await
                            .map_err(|e| format!("{}: {}", e.code, e.message))?,
                        vibex_core::PluginOAuthGrantFlow::DeviceCode => {
                            return Err(
                                "auth/device_code_requires_settings_ui: connect this plugin from Config Center -> Plugins -> Settings to display the one-time device verification code"
                                    .to_owned(),
                            );
                        }
                        vibex_core::PluginOAuthGrantFlow::AuthorizationCode => {
                            let exchange_req = run_remote_plugin_oauth_connect(params).await?;
                            backend
                                .plugin()
                                .exchange_plugin_oauth_code(MutationRequest::new(exchange_req))
                                .await
                                .map_err(|e| format!("{}: {}", e.code, e.message))?
                        }
                    };
                    serde_json::to_value(PluginApiOAuthStatusV1::from(status))
                        .map_err(|err| format!("auth/serialize_failed: {err}"))
                });
                return;
            }
            call.reject("capability/runtime_unavailable: OAuth host is unavailable");
        }
        "vibex.auth.disconnect" => {
            if let Some(home) = ctx.home_dir.as_deref() {
                let svc =
                    vibex_config_switch::PluginConfigService::new(home, home.join("vibex.db"));
                match svc.clear_plugin_oauth_tokens(&ctx.plugin_id) {
                    Ok(status) => {
                        match serde_json::to_value(PluginApiOAuthStatusV1::from(status)) {
                            Ok(val) => call.resolve(val),
                            Err(err) => call.reject(format!("auth/serialize_failed: {err}")),
                        }
                    }
                    Err(err) => call.reject(format!("{}: {}", err.code, err.message)),
                }
                return;
            }
            if ctx.backend.is_some() && ctx.tokio_handle.is_some() {
                let plugin_id = ctx.plugin_id.clone();
                let provider_name = ctx
                    .manifest
                    .contributes
                    .oauth
                    .as_ref()
                    .map(|o| o.provider_name.clone())
                    .unwrap_or_else(|| ctx.manifest.name.clone());
                spawn_backend_rpc(ctx, call, move |backend| async move {
                    backend
                        .plugin()
                        .clear_plugin_oauth_tokens(MutationRequest::new(plugin_id.clone()))
                        .await
                        .map_err(|e| format!("{}: {}", e.code, e.message))?;
                    let status = backend
                        .plugin()
                        .get_plugin_oauth_status(plugin_id)
                        .await
                        .unwrap_or(PluginOAuthStatus {
                            connected: false,
                            provider_name,
                            account_label: None,
                            expires_at_ms: None,
                            scopes: Vec::new(),
                        });
                    serde_json::to_value(PluginApiOAuthStatusV1::from(status))
                        .map_err(|err| format!("auth/serialize_failed: {err}"))
                });
                return;
            }
            call.reject("capability/runtime_unavailable: OAuth host is unavailable");
        }
        _ => {
            call.reject(format!(
                "validation/unknown_rpc: unsupported host method `{method}`"
            ));
        }
    }
}

fn spawn_backend_rpc<F, Fut>(ctx: &Arc<PluginHostContext>, call: HostCall, f: F)
where
    F: FnOnce(Arc<BackendFacade>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<Value, String>> + Send + 'static,
{
    let (Some(backend), Some(handle)) = (ctx.backend.clone(), ctx.tokio_handle.clone()) else {
        call.reject("capability/backend_unavailable: host backend is not attached");
        return;
    };
    let rpc_guard = match ctx.rate_limiter.acquire_async_rpc_slot() {
        Ok(guard) => guard,
        Err(err) => {
            ctx.diagnostics.record(
                &ctx.plugin_id,
                PluginDiagnosticLevel::Warn,
                "rate_limit",
                "plugin_rate_limited",
                &err,
            );
            call.reject(err);
            return;
        }
    };
    handle.spawn(async move {
        let _rpc_guard = rpc_guard;
        match f(backend).await {
            Ok(val) => call.resolve(val),
            Err(err) => call.reject(err),
        }
    });
}

fn active_workspace_snapshot(ctx: &PluginHostContext) -> Option<PluginWorkspaceSnapshot> {
    ctx.shared
        .active_workspace
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

fn active_workspace_id(ctx: &PluginHostContext) -> Option<WorkspaceId> {
    active_workspace_snapshot(ctx).map(|w| w.workspace_id)
}

fn parse_workspace_id(data: &Value) -> Option<WorkspaceId> {
    data.get("workspaceId")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| WorkspaceId::parse(s).ok())
}

fn validate_workspace_relative_path(
    is_local_authority: bool,
    targets_active: bool,
    active_ws: Option<&PluginWorkspaceSnapshot>,
    rel_path: &str,
) -> Result<Option<PathBuf>, (String, String)> {
    if is_local_authority
        && targets_active
        && let Some(ws) = active_ws
    {
        resolve_confined_workspace_path(&ws.root_path, rel_path)
            .map(Some)
            .map_err(|err| (err.code, err.message))
    } else if vibex_core::is_safe_plugin_relative_path(rel_path) {
        Ok(None)
    } else {
        Err((
            "permission/plugin_capability_denied".to_owned(),
            "unsafe workspace relative path".to_owned(),
        ))
    }
}

fn read_confined_utf8(path: &std::path::Path) -> Result<String, String> {
    match read_regular_file_utf8_bounded(path, PLUGIN_WORKSPACE_FILE_MAX_BYTES) {
        Ok(text) => Ok(text),
        Err(BoundedPluginUtf8ReadError::NotRegularFile) => {
            Err("validation/not_a_file: requested path is not a regular file".to_owned())
        }
        Err(BoundedPluginUtf8ReadError::TooLarge) => Err(format!(
            "validation/file_too_large: readFile exceeds {PLUGIN_WORKSPACE_FILE_MAX_BYTES} bytes"
        )),
        Err(BoundedPluginUtf8ReadError::InvalidUtf8(err)) => Err(format!(
            "validation/not_utf8: file is not valid UTF-8: {err}"
        )),
        Err(BoundedPluginUtf8ReadError::Io(err)) => Err(format!("storage/read_failed: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_authority_workspace_paths_skip_local_canonicalize_while_rejecting_traversal() {
        let remote_ws = PluginWorkspaceSnapshot {
            workspace_id: WorkspaceId::new(),
            project_name: "remote-linux-repo".to_owned(),
            root_path: PathBuf::from("/nonexistent-remote-host-only/repo"),
        };

        // Remote authority accepts safe relative paths without touching client disk.
        let ok = validate_workspace_relative_path(false, true, Some(&remote_ws), "src/main.rs");
        assert_eq!(ok, Ok(None));

        // Remote authority still rejects path traversal and absolute paths.
        assert!(
            validate_workspace_relative_path(false, true, Some(&remote_ws), "../etc/passwd")
                .is_err()
        );
        assert!(
            validate_workspace_relative_path(false, true, Some(&remote_ws), "/etc/passwd").is_err()
        );

        // Local authority still runs local disk canonicalize and fails if root is absent.
        assert!(
            validate_workspace_relative_path(true, true, Some(&remote_ws), "src/main.rs").is_err()
        );
    }

    #[test]
    fn shared_kv_registry_eliminates_split_brain_across_concurrent_handles() {
        let home_a = tempfile::tempdir().expect("kv home a");
        let home_b = tempfile::tempdir().expect("kv home b");
        let plugin_a = PluginId::parse("acme.shared-kv").expect("valid id");
        let plugin_b = PluginId::parse("acme.other-kv").expect("valid id");

        let registry = PluginKvStoreRegistry::new();
        let view_handle = registry.get_or_open(Some(home_a.path()), &plugin_a);
        // Non-canonical spelling of the same home_dir must return the exact same Arc.
        let tool_handle = registry.get_or_open(Some(&home_a.path().join(".")), &plugin_a);
        assert!(
            Arc::ptr_eq(&view_handle, &tool_handle),
            "mounted views and headless tools for the same (home_dir, plugin_id) must share one Arc<PluginKvStore>"
        );

        let other_plugin_handle = registry.get_or_open(Some(home_a.path()), &plugin_b);
        let other_home_handle = registry.get_or_open(Some(home_b.path()), &plugin_a);
        assert!(!Arc::ptr_eq(&view_handle, &other_plugin_handle));
        assert!(!Arc::ptr_eq(&view_handle, &other_home_handle));

        // Concurrent interleaved writes across the two handles must never clobber each other.
        let h1 = Arc::clone(&view_handle);
        let h2 = Arc::clone(&tool_handle);
        let t1 = std::thread::spawn(move || {
            for idx in 0..25 {
                h1.set(format!("view:{idx}"), json!(idx))
                    .expect("view handle set");
            }
        });
        let t2 = std::thread::spawn(move || {
            for idx in 0..25 {
                h2.set(format!("tool:{idx}"), json!(idx * 10))
                    .expect("tool handle set");
            }
        });
        t1.join().expect("view thread");
        t2.join().expect("tool thread");

        for idx in 0..25 {
            assert_eq!(tool_handle.get(&format!("view:{idx}")), Some(json!(idx)));
            assert_eq!(
                view_handle.get(&format!("tool:{idx}")),
                Some(json!(idx * 10))
            );
        }

        // Delete on one handle is immediately observed on the other and persisted.
        assert_eq!(view_handle.delete("tool:0"), Ok(true));
        assert_eq!(tool_handle.get("tool:0"), None);

        // Fresh reload from disk observes all 49 remaining entries without loss.
        let reloaded = PluginKvStore::open(Some(home_a.path()), &plugin_a);
        assert_eq!(reloaded.list_keys(None).len(), 49);
        assert_eq!(reloaded.get("view:24"), Some(json!(24)));
        assert_eq!(reloaded.get("tool:24"), Some(json!(240)));
        assert_eq!(reloaded.get("tool:0"), None);

        // Eviction drops cached Arc while preserving on-disk state for future opens.
        registry.evict_plugin(&plugin_a);
        let reopened = registry.get_or_open(Some(home_a.path()), &plugin_a);
        assert!(!Arc::ptr_eq(&view_handle, &reopened));
        assert_eq!(reopened.get("view:24"), Some(json!(24)));

        registry.clear();
        let after_clear = registry.get_or_open(Some(home_a.path()), &plugin_a);
        assert!(!Arc::ptr_eq(&reopened, &after_clear));
    }

    #[test]
    fn kv_store_persists_atomically_with_private_mode_and_propagates_errors() {
        let home = tempfile::tempdir().expect("kv atomic home");
        let plugin_id = PluginId::parse("acme.atomic-kv").expect("valid id");
        let kv_dir = home.path().join("plugins").join("kv");
        let target_path = kv_dir.join(format!("{}.json", plugin_id.as_str()));

        let store = PluginKvStore::open(Some(home.path()), &plugin_id);
        store
            .set("alpha".to_owned(), json!({"nested": [1, 2, 3]}))
            .expect("atomic set");
        store
            .set("beta".to_owned(), json!("second"))
            .expect("atomic overwrite");
        assert_eq!(store.delete("beta"), Ok(true));
        assert_eq!(store.delete("nonexistent"), Ok(false));

        // Target file is valid JSON and no sibling temp files remain.
        let dir_entries: Vec<String> = fs::read_dir(&kv_dir)
            .expect("read kv dir")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(dir_entries, vec![format!("{}.json", plugin_id.as_str())]);

        let disk_json: BTreeMap<String, Value> =
            serde_json::from_str(&fs::read_to_string(&target_path).expect("read kv file"))
                .expect("valid json on disk");
        assert_eq!(disk_json.len(), 1);
        assert_eq!(disk_json.get("alpha"), Some(&json!({"nested": [1, 2, 3]})));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&target_path)
                .expect("kv metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "KV store file must have 0o600 permissions");
        }

        // Replace target file with a non-empty directory so atomic rename fails,
        // verifying both set() and delete() propagate errors, keep in-memory state
        // transactionally consistent, and clean up sibling temp files.
        fs::remove_file(&target_path).expect("remove kv file");
        fs::create_dir_all(&target_path).expect("create blocking dir");
        fs::write(target_path.join("blocker"), b"busy").expect("populate blocking dir");

        assert!(
            store.delete("alpha").is_err(),
            "delete must propagate persistence failure instead of swallowing it"
        );
        assert_eq!(
            store.get("alpha"),
            Some(json!({"nested": [1, 2, 3]})),
            "failed delete must not desync in-memory state from disk"
        );
        assert!(
            store.set("gamma".to_owned(), json!(true)).is_err(),
            "set must propagate persistence failure"
        );
        assert_eq!(store.get("gamma"), None);

        let remaining_entries: Vec<String> = fs::read_dir(&kv_dir)
            .expect("read kv dir after failed writes")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            remaining_entries,
            vec![format!("{}.json", plugin_id.as_str())],
            "failed atomic writes must not leave orphan temp files behind"
        );
    }

    #[test]
    fn write_confined_workspace_file_atomic_preserves_permissions_and_cleans_up_on_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();

        // 1. Fresh nested file creates missing parent dirs cleanly.
        let nested = root.join("nested").join("dir").join("notes.txt");
        write_confined_workspace_file_atomic(&nested, b"hello world")
            .expect("write fresh nested workspace file");
        assert_eq!(
            fs::read_to_string(&nested).expect("read nested"),
            "hello world"
        );

        // 2. Existing 0755 executable script and 0600 private file retain their permissions.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;

            let script = root.join("deploy.sh");
            fs::write(&script, b"#!/bin/sh\necho old\n").expect("seed script");
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("chmod 0755");
            write_confined_workspace_file_atomic(&script, b"#!/bin/sh\necho new\n")
                .expect("overwrite script");
            assert_eq!(
                fs::read_to_string(&script).expect("read script"),
                "#!/bin/sh\necho new\n"
            );
            assert_eq!(
                fs::metadata(&script)
                    .expect("script meta")
                    .permissions()
                    .mode()
                    & 0o777,
                0o755,
                "executable script permissions must be preserved"
            );

            let secret = root.join("secret.env");
            fs::write(&secret, b"TOKEN=old\n").expect("seed secret");
            fs::set_permissions(&secret, fs::Permissions::from_mode(0o600)).expect("chmod 0600");
            write_confined_workspace_file_atomic(&secret, b"TOKEN=new\n")
                .expect("overwrite secret");
            assert_eq!(
                fs::read_to_string(&secret).expect("read secret"),
                "TOKEN=new\n"
            );
            assert_eq!(
                fs::metadata(&secret)
                    .expect("secret meta")
                    .permissions()
                    .mode()
                    & 0o777,
                0o600,
                "private file permissions must be preserved"
            );
        }

        // 3. Rename failure onto a non-empty directory returns Err and cleans up sibling temp file.
        let blocker_dir = root.join("blocked-dir");
        fs::create_dir_all(&blocker_dir).expect("create blocking dir");
        fs::write(blocker_dir.join("child"), b"busy").expect("populate blocking dir");
        assert!(
            write_confined_workspace_file_atomic(&blocker_dir, b"cannot overwrite dir").is_err(),
            "rename onto non-empty directory must fail"
        );

        for entry in fs::read_dir(root).expect("read root dir") {
            let name = entry
                .expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned();
            assert!(
                !name.contains(".tmp."),
                "failed workspace write must not leave sibling temp file: {name}"
            );
        }
    }

    #[test]
    fn read_confined_utf8_preserves_error_prefixes_and_rejects_symlinks_and_oversized_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();

        let valid = root.join("hello.txt");
        fs::write(&valid, "hello utf8").expect("write valid file");
        assert_eq!(read_confined_utf8(&valid), Ok("hello utf8".to_owned()));

        let missing = root.join("missing.txt");
        let missing_err = read_confined_utf8(&missing).expect_err("missing must fail");
        assert!(
            missing_err.starts_with("storage/read_failed:"),
            "unexpected missing error: {missing_err}"
        );

        let subdir = root.join("subdir");
        fs::create_dir(&subdir).expect("create subdir");
        let dir_err = read_confined_utf8(&subdir).expect_err("directory must fail");
        assert!(
            dir_err.starts_with("validation/not_a_file:"),
            "unexpected dir error: {dir_err}"
        );

        let invalid_utf8 = root.join("binary.bin");
        fs::write(&invalid_utf8, [0xff, 0xfe, 0xfd]).expect("write invalid utf8");
        let utf8_err = read_confined_utf8(&invalid_utf8).expect_err("invalid utf8 must fail");
        assert!(
            utf8_err.starts_with("validation/not_utf8:"),
            "unexpected utf8 error: {utf8_err}"
        );

        let oversized = root.join("huge.txt");
        let oversized_file = fs::File::create(&oversized).expect("create oversized");
        oversized_file
            .set_len((PLUGIN_WORKSPACE_FILE_MAX_BYTES as u64) + 1)
            .expect("extend oversized");
        drop(oversized_file);
        let too_large_err = read_confined_utf8(&oversized).expect_err("oversized must fail");
        assert!(
            too_large_err.starts_with("validation/file_too_large:"),
            "unexpected oversized error: {too_large_err}"
        );

        // Exact boundary passes bounded reader; cap + 1 rejects.
        let exact = root.join("exact.bin");
        fs::write(&exact, b"0123456789abcdef").expect("write 16 bytes");
        assert_eq!(
            read_regular_file_bounded(&exact, 16).expect("exact cap"),
            b"0123456789abcdef"
        );
        assert!(matches!(
            read_regular_file_bounded(&exact, 15),
            Err(BoundedPluginReadError::TooLarge)
        ));

        #[cfg(unix)]
        {
            let link = root.join("link.txt");
            std::os::unix::fs::symlink(&valid, &link).expect("create symlink");
            let symlink_err = read_confined_utf8(&link).expect_err("symlink must fail");
            assert!(
                symlink_err.starts_with("validation/not_a_file:"),
                "unexpected symlink error: {symlink_err}"
            );
            assert!(matches!(
                read_regular_file_bounded(&link, 1024),
                Err(BoundedPluginReadError::NotRegularFile)
            ));
        }
    }

    #[test]
    fn kv_store_open_rejects_symlinks_and_oversized_files() {
        let home = tempfile::tempdir().expect("kv open home");
        let kv_dir = home.path().join("plugins").join("kv");
        fs::create_dir_all(&kv_dir).expect("create kv dir");

        let oversized_id = PluginId::parse("acme.kv-oversized").expect("valid id");
        let oversized_path = kv_dir.join(format!("{}.json", oversized_id.as_str()));
        let oversized_file = fs::File::create(&oversized_path).expect("create oversized kv");
        oversized_file
            .set_len((MAX_KV_FILE_READ_BYTES as u64) + 1)
            .expect("extend oversized kv");
        drop(oversized_file);
        let store = PluginKvStore::open(Some(home.path()), &oversized_id);
        assert!(
            store.list_keys(None).is_empty(),
            "oversized KV file must be rejected without allocating"
        );

        #[cfg(unix)]
        {
            let target = home.path().join("outside-kv.json");
            fs::write(&target, r#"{"leaked":"secret"}"#).expect("write outside kv");
            let symlink_id = PluginId::parse("acme.kv-symlink").expect("valid id");
            let link_path = kv_dir.join(format!("{}.json", symlink_id.as_str()));
            std::os::unix::fs::symlink(&target, &link_path).expect("symlink kv");
            let linked_store = PluginKvStore::open(Some(home.path()), &symlink_id);
            assert_eq!(
                linked_store.get("leaked"),
                None,
                "symlinked KV store file must be rejected"
            );
        }
    }
}
