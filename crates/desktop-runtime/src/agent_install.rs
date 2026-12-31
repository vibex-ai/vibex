//! Verified, side-by-side ACP Agent installations owned by the desktop runtime.

use std::collections::{BTreeMap, HashSet};
use std::env;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use base64::Engine as _;
use bzip2::read::BzDecoder;
use flate2::read::GzDecoder;
use futures_util::StreamExt as _;
use reqwest::{Client, redirect::Policy};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt as _;
use tokio::process::Command;
use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio::time::timeout;
use url::Url;
use vibex_agent_acp::{
    WINDOWS_NODE_CHILD_PROCESS_HOOK_NAME as NPM_WINDOWS_CHILD_PROCESS_HOOK_NAME,
    WINDOWS_NODE_CHILD_PROCESS_HOOK_SOURCE as NPM_WINDOWS_CHILD_PROCESS_HOOK_SOURCE,
    sanitize_inherited_appimage_environment,
};
use vibex_config_switch::ProviderConfigService;
use vibex_core::{
    AgentCommandConfig, AgentId, AgentListRequest, AgentManagedDistributionKind,
    AgentManagedInstallActivity, AgentManagedInstallProgress, AgentManagedInstallStage,
    AgentManagedInstallState, AgentManagedInstallStatus, AgentUpdateConfigRequest, TerminalCli,
    VibexError, VibexResult, acp_agent_verified_version, acp_registry_agent_id, unix_timestamp_ms,
};
use vibex_db::{
    AgentManagedInstallationRecord, AgentManagedInstallationRepository, DbConnectionPool,
    PooledDbConnection,
};
#[cfg(test)]
use vibex_db::{apply_migrations, open_database};

mod deepseek_runtime;

const ZCODE_ACP_PACKAGE: &str = "zcode-acp-server";
const ZCODE_ACP_VERSION: &str = "0.120.0";
/// `zcode-acp-server@0.120.0` declares `engines.node >= 24.0.0`, so managed
/// installs require Node 24+.
const ZCODE_MINIMUM_NODE_VERSION: semver::Version = semver::Version::new(24, 0, 0);

const ACP_REGISTRY_URL: &str =
    "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
const NPM_REGISTRY_BASE_URL: &str = "https://registry.npmjs.org";
const PYPI_API_BASE_URL: &str = "https://pypi.org/pypi";
const KIRO_MANIFEST_URL: &str = "https://prod.download.cli.kiro.dev/stable/latest/manifest.json";
const KIRO_DOWNLOAD_BASE_URL: &str = "https://prod.download.cli.kiro.dev/stable/latest";
const TRAE_MANIFEST_URL: &str =
    "https://lf-cdn.trae.com.cn/obj/trae-com-cn/trae-cli/v2/public/stable/latest.json";
const OMP_MANIFEST_BASE_URL: &str = "https://build.stencil.so/api/products/omp/latest";
const DOCKER_AGENT_LATEST_RELEASE_URL: &str =
    "https://github.com/docker/docker-agent/releases/latest";
const JCODE_LATEST_RELEASE_URL: &str = "https://github.com/1jehuang/jcode/releases/latest";
const REGISTRY_CACHE_MAX_AGE_MS: i64 = 60 * 60 * 1_000;
const REGISTRY_MAX_BYTES: usize = 5 * 1024 * 1024;
const DOWNLOAD_MAX_BYTES: u64 = 768 * 1024 * 1024;
const ARCHIVE_MAX_ENTRIES: usize = 100_000;
const ARCHIVE_MAX_UNPACKED_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const HTTP_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const NODE_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const UV_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const MINIMUM_NODE_VERSION: semver::Version = semver::Version::new(22, 0, 0);
const MINIMUM_UV_VERSION: semver::Version = semver::Version::new(0, 5, 0);
const FAST_AGENT_MINIMUM_UV_VERSION: semver::Version = semver::Version::new(0, 12, 0);
const DIRAC_MINIMUM_NODE_VERSION: semver::Version = semver::Version::new(22, 13, 0);
const GLM_MINIMUM_NODE_VERSION: semver::Version = semver::Version::new(22, 13, 0);
const NOVA_MINIMUM_NODE_VERSION: semver::Version = semver::Version::new(22, 13, 0);
const DEEPSEEK_HARNESS_MINIMUM_NODE_VERSION: semver::Version = semver::Version::new(22, 15, 0);
const BOB_MINIMUM_NODE_VERSION: semver::Version = semver::Version::new(22, 15, 0);
const AUGGIE_MINIMUM_NODE_VERSION: semver::Version = semver::Version::new(22, 19, 0);
const PI_MINIMUM_NODE_VERSION: semver::Version = semver::Version::new(22, 19, 0);
const MINIMAX_MINIMUM_NODE_VERSION: semver::Version = semver::Version::new(22, 19, 0);
const OPENCLAW_MINIMUM_NODE_VERSION: semver::Version = semver::Version::new(24, 16, 0);
/// The npm channel of Kimi Code CLI (`2.11.0`) declares `engines.node >= 24.15.0`;
/// a managed Node below that line installs successfully and then refuses to
/// start, so this Agent routes to the Node 24 release channel.
const KIMI_MINIMUM_NODE_VERSION: semver::Version = semver::Version::new(24, 15, 0);
const PI_CODING_AGENT_PACKAGE: &str = "@earendil-works/pi-coding-agent";
/// The managed pi runtime is a verified version, not "whatever npm calls
/// latest". pi-acp 0.0.36 needs pi `>= 0.81.0`, and the 1.x line has already
/// changed provider wire defaults (`kimi-coding` moved to Chat Completions with
/// a `/v1` base URL), so a floating install silently crosses major versions.
const PI_CODING_AGENT_VERSION: &str = "1.12.0";
const PI_COMMAND_NAME: &str = "pi";
const NPM_COMPANION_LAUNCHER_NAME: &str = "vibex-acp-companion-launcher.cjs";
const UVX_LAUNCHER_NAME: &str = "vibex-uvx-launcher.py";
const UVX_WINDOWS_SUBPROCESS_HOOK_MARKER: &str = "vibex_windows_subprocess_hook_v1";
const AMP_CLI_PACKAGE: &str = "@ampcode/cli";
const CODEWHALE_CLI_PACKAGE: &str = "codewhale";
const DEEPAGENTS_ACP_PACKAGE: &str = "deepagents-acp";
const DEEPSEEK_HARNESS_ACP_PACKAGE: &str = "@openma/deepseek-harness-acp";
const GROK_CLI_PACKAGE: &str = "@xai-official/grok";
const QODER_CN_CLI_PACKAGE: &str = "@qodercn-ai/qoderclicn";
const COMMAND_CODE_CLI_PACKAGE: &str = "command-code";
const AUTODEV_CLI_PACKAGE: &str = "@xiuper/cli";
const CRUSH_ACP_PACKAGE: &str = "crush-acp";
const OPENCLAW_CLI_PACKAGE: &str = "openclaw";
const OPENHANDS_PYPI_PACKAGE: &str = "openhands";
const OPENHANDS_AUTHLIB_PACKAGE: &str = "authlib";
const OPENHANDS_AUTHLIB_VERSION: &str = "1.10.0";
const FAST_AGENT_PYPI_PACKAGE: &str = "fast-agent-acp";
const HERMES_CLI_PACKAGE: &str = "hermes-agent";
/// The newest `hermes-agent` release published on PyPI.
///
/// Upstream moved to a GitHub-release/installer channel: 0.22.x exists only as
/// a source tag (`v0.22.0` … `v0.22.2`) and ships no wheel or sdist, while PyPI
/// stops at 0.19.0. Vibex's uvx path installs from PyPI, so asking PyPI for
/// "latest" every launch would silently keep the frozen release while looking
/// like it tracks upstream. The pin is therefore explicit and the upgrade path
/// is a separate, larger change to a VCS/installer distribution.
const HERMES_AGENT_VERSION: &str = "0.19.0";
/// The successor to the archived Python `kimi-cli`. Its own release channel is
/// npm, and the ACP Registry entry called `kimi` still points at the PyPI line
/// whose final release cannot start ACP at all, so this Agent must not resolve
/// through the Registry.
const KIMI_CODE_PACKAGE: &str = "@moonshot-ai/kimi-code";
const MINION_ACP_RUNTIME_PACKAGE: &str = "agent-client-protocol";
const MINION_ACP_RUNTIME_VERSION: &str = "0.8.1";
const NODE_RELEASE_INDEX_URL: &str = "https://nodejs.org/dist/latest-v22.x/SHASUMS256.txt";
const NODE_RELEASE_INDEX_V24_URL: &str = "https://nodejs.org/dist/latest-v24.x/SHASUMS256.txt";
const UV_RELEASE_DOWNLOAD_BASE: &str = "https://github.com/astral-sh/uv/releases/latest/download";
const AGENT_NODE_PATH_ENV: &str = "VIBEX_AGENT_NODE_PATH";
const AGENT_NPM_PATH_ENV: &str = "VIBEX_AGENT_NPM_PATH";
const AGENT_UV_PATH_ENV: &str = "VIBEX_AGENT_UV_PATH";
const UV_MANAGED_PYTHON_REQUEST: &str = "3.12";
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// A native interactive CLI found inside a Vibex-managed installation.
///
/// The launcher starts `program` with `arguments` and then the recorded
/// arguments. `path_entries` are prepended to the child's `PATH`, because an
/// npm-managed CLI may itself spawn `node` or a helper from its own tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedCliLaunch {
    pub program: String,
    pub arguments: Vec<String>,
    pub path_entries: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentNodeRuntimeOptions {
    pub node_path: Option<PathBuf>,
    pub npm_path: Option<PathBuf>,
}

impl AgentNodeRuntimeOptions {
    pub fn from_environment() -> Self {
        Self {
            node_path: nonempty_environment_path(AGENT_NODE_PATH_ENV),
            npm_path: nonempty_environment_path(AGENT_NPM_PATH_ENV),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentUvRuntimeOptions {
    pub uv_path: Option<PathBuf>,
}

impl AgentUvRuntimeOptions {
    pub fn from_environment() -> Self {
        Self {
            uv_path: nonempty_environment_path(AGENT_UV_PATH_ENV),
        }
    }
}

const DOWNLOAD_PROGRESS_EMIT_MIN_BYTES: u64 = 128 * 1024;
const DOWNLOAD_PROGRESS_EMIT_MIN_INTERVAL: Duration = Duration::from_millis(120);

type ExtractProgressCallback = Arc<dyn Fn(u64, u64) + Send + Sync>;

#[derive(Clone, Copy)]
struct LastProgressEmit {
    stage: AgentManagedInstallStage,
    activity: AgentManagedInstallActivity,
    percent: Option<u8>,
    downloaded_bytes: Option<u64>,
    emitted_at: Instant,
}

#[derive(Clone)]
pub(crate) struct InstallProgressReporter {
    config_service: ProviderConfigService,
    agent_id: AgentId,
    started_at_ms: i64,
    last_emit: Arc<std::sync::Mutex<Option<LastProgressEmit>>>,
}

impl InstallProgressReporter {
    fn new(config_service: ProviderConfigService, agent_id: AgentId) -> Self {
        Self {
            config_service,
            agent_id,
            started_at_ms: unix_timestamp_ms(),
            last_emit: Arc::new(std::sync::Mutex::new(None)),
        }
    }

    pub(crate) fn set_stage(
        &self,
        stage: AgentManagedInstallStage,
        activity: AgentManagedInstallActivity,
    ) {
        self.emit(stage, activity, None, None, None, true);
    }

    pub(crate) fn set_percent(
        &self,
        stage: AgentManagedInstallStage,
        activity: AgentManagedInstallActivity,
        percent: u8,
    ) {
        self.emit(stage, activity, Some(percent.min(100)), None, None, false);
    }

    pub(crate) fn set_download(
        &self,
        stage: AgentManagedInstallStage,
        activity: AgentManagedInstallActivity,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        force: bool,
    ) {
        let percent = total_bytes.and_then(|total| {
            downloaded_bytes
                .saturating_mul(100)
                .checked_div(total)
                .map(|value| value.min(100) as u8)
        });
        self.emit(
            stage,
            activity,
            percent,
            Some(downloaded_bytes),
            total_bytes.filter(|&total| total > 0),
            force,
        );
    }

    pub(crate) fn extract_callback(
        &self,
        stage: AgentManagedInstallStage,
        activity: AgentManagedInstallActivity,
    ) -> ExtractProgressCallback {
        let reporter = self.clone();
        Arc::new(move |done, total| {
            if let Some(percent) = done
                .saturating_mul(100)
                .checked_div(total)
                .map(|value| value.min(100) as u8)
            {
                reporter.set_percent(stage, activity, percent);
            }
        })
    }

    fn emit(
        &self,
        stage: AgentManagedInstallStage,
        activity: AgentManagedInstallActivity,
        percent: Option<u8>,
        downloaded_bytes: Option<u64>,
        total_bytes: Option<u64>,
        force: bool,
    ) {
        let now_instant = Instant::now();
        {
            let mut guard = self
                .last_emit
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !force && let Some(prev) = *guard {
                let same_phase = prev.stage == stage && prev.activity == activity;
                let same_pct = prev.percent == percent;
                let bytes_delta = match (downloaded_bytes, prev.downloaded_bytes) {
                    (Some(curr), Some(prev_bytes)) => curr.saturating_sub(prev_bytes),
                    _ => 0,
                };
                if same_phase
                    && same_pct
                    && bytes_delta < DOWNLOAD_PROGRESS_EMIT_MIN_BYTES
                    && now_instant.duration_since(prev.emitted_at)
                        < DOWNLOAD_PROGRESS_EMIT_MIN_INTERVAL
                {
                    return;
                }
            }
            *guard = Some(LastProgressEmit {
                stage,
                activity,
                percent,
                downloaded_bytes,
                emitted_at: now_instant,
            });
        }
        let now_ms = unix_timestamp_ms();
        self.config_service.set_managed_install_progress(
            &self.agent_id,
            AgentManagedInstallProgress {
                stage,
                activity: Some(activity),
                percent,
                downloaded_bytes,
                total_bytes,
                started_at_ms: self.started_at_ms,
                updated_at_ms: now_ms,
            },
        );
    }

    fn clear(&self) {
        self.config_service
            .clear_managed_install_progress(&self.agent_id);
    }
}

pub(crate) struct InstallProgressGuard {
    reporter: InstallProgressReporter,
}

impl InstallProgressGuard {
    pub(crate) fn reporter(&self) -> &InstallProgressReporter {
        &self.reporter
    }
}

impl Drop for InstallProgressGuard {
    fn drop(&mut self) {
        self.reporter.clear();
    }
}

struct ProgressReader<R> {
    inner: R,
    read_bytes: u64,
    total_bytes: u64,
    last_reported_pct: Option<u8>,
    on_progress: Option<ExtractProgressCallback>,
}

impl<R: Read> ProgressReader<R> {
    fn new(inner: R, total_bytes: u64, on_progress: Option<ExtractProgressCallback>) -> Self {
        Self {
            inner,
            read_bytes: 0,
            total_bytes,
            last_reported_pct: None,
            on_progress,
        }
    }
}

impl<R: Read> Read for ProgressReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buf)?;
        if count > 0 {
            self.read_bytes = self.read_bytes.saturating_add(count as u64);
            if let Some(callback) = self.on_progress.as_ref()
                && let Some(pct) = self
                    .read_bytes
                    .min(self.total_bytes)
                    .saturating_mul(100)
                    .checked_div(self.total_bytes)
                    .map(|value| value.min(100) as u8)
            {
                let clamped = self.read_bytes.min(self.total_bytes);
                if self.last_reported_pct != Some(pct) {
                    self.last_reported_pct = Some(pct);
                    callback(clamped, self.total_bytes);
                }
            }
        }
        Ok(count)
    }
}

#[derive(Clone)]
pub struct AgentInstallService {
    db_pool: DbConnectionPool,
    root: PathBuf,
    config_service: ProviderConfigService,
    node_runtime_options: AgentNodeRuntimeOptions,
    uv_runtime_options: AgentUvRuntimeOptions,
    operation_locks: Arc<Mutex<BTreeMap<String, Weak<Mutex<()>>>>>,
}

impl AgentInstallService {
    pub fn new(
        db_path: impl Into<PathBuf>,
        root: impl Into<PathBuf>,
        config_service: ProviderConfigService,
    ) -> VibexResult<Self> {
        Self::new_with_runtime_options(
            db_path,
            root,
            config_service,
            AgentNodeRuntimeOptions::default(),
            AgentUvRuntimeOptions::default(),
        )
    }

    pub fn new_with_node_runtime_options(
        db_path: impl Into<PathBuf>,
        root: impl Into<PathBuf>,
        config_service: ProviderConfigService,
        node_runtime_options: AgentNodeRuntimeOptions,
    ) -> VibexResult<Self> {
        Self::new_with_runtime_options(
            db_path,
            root,
            config_service,
            node_runtime_options,
            AgentUvRuntimeOptions::from_environment(),
        )
    }

    pub fn new_with_runtime_options(
        db_path: impl Into<PathBuf>,
        root: impl Into<PathBuf>,
        config_service: ProviderConfigService,
        node_runtime_options: AgentNodeRuntimeOptions,
        uv_runtime_options: AgentUvRuntimeOptions,
    ) -> VibexResult<Self> {
        let db_path = db_path.into();
        let root = root.into();
        if !root.is_absolute() || root.components().any(|part| part == Component::ParentDir) {
            return Err(VibexError::validation(
                "agent_install_root_invalid",
                "managed Agent root must be an absolute path without parent traversal",
            ));
        }
        Self::build_http_client()?;
        let db_pool = if config_service.database_path() == db_path {
            config_service.database_pool().clone()
        } else {
            DbConnectionPool::new(&db_path)
        };
        let service = Self {
            db_pool,
            root,
            config_service,
            node_runtime_options,
            uv_runtime_options,
            operation_locks: Arc::new(Mutex::new(BTreeMap::new())),
        };
        service.recover_interrupted_operations()?;
        Ok(service)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn agent_program_preference(
        &self,
        agent_id: &AgentId,
    ) -> vibex_core::AgentProgramPreference {
        self.config_service
            .agent_program_preference(agent_id)
            .unwrap_or(vibex_core::AgentProgramPreference::PreferUser)
    }

    pub fn managed_install_root(&self, agent_id: &AgentId) -> Option<PathBuf> {
        self.config_service
            .managed_install_root_for_agent(agent_id)
            .ok()
            .flatten()
    }

    /// The Agent's native interactive CLI inside its managed installation.
    ///
    /// A managed ACP installation is not only the adapter: for most Agents the
    /// adapter is the product's own CLI started with `--acp`, and the same
    /// package tree contains the interactive entry point terminal mode needs.
    /// Resolving it here is what lets a reader who installed the Agent through
    /// Vibex use terminal mode without also installing it globally.
    ///
    /// Returns `None` when the Agent has no managed installation, when the
    /// installation is not usable, or when its layout does not contain a native
    /// entry point. The caller then falls back to the bare command on `PATH`,
    /// which is the same behavior an externally installed Agent gets.
    pub fn native_cli_launch(&self, agent_id: &AgentId) -> Option<ManagedCliLaunch> {
        let cli = TerminalCli::for_agent(agent_id)?;
        let record = self.read_record(agent_id).ok().flatten()?;
        if !record_has_usable_installation(&record) {
            return None;
        }
        let root = Path::new(record.install_root.as_deref()?);
        let manifest = read_install_manifest(root)?;
        // Claude and Codex are the two Agents whose managed package *is* the
        // ACP adapter, not the product CLI with an ACP mode. Their interactive
        // interface lives in a dependency of that adapter, so running the
        // adapter's entry point here would start a stdio ACP server in the
        // reader's terminal.
        if matches!(agent_id.as_str(), "claude" | "codex") {
            return managed_adapter_native_cli(agent_id, root, &manifest);
        }
        // These Agents distribute a standalone ACP bridge package that does not
        // bundle the interactive CLI (`mcode`, `crush`), so terminal mode must
        // fall through to the user's native CLI on PATH rather than launching
        // the stdio ACP adapter inside a PTY.
        if matches!(agent_id.as_str(), "minimax-code" | "crush") {
            return None;
        }
        let mut path_entries = Vec::new();
        let (program, arguments) = match manifest.launch {
            ManifestLaunch::Binary { command, .. } => {
                // Binary distributions for `amp-acp` (`./amp-acp`) and
                // `mistral-vibe` (`./vibe-acp`) ship headless ACP adapters
                // rather than the interactive `amp` / `vibe` TUI binaries.
                if matches!(agent_id.as_str(), "amp-acp" | "mistral-vibe") {
                    return None;
                }
                let program = root.join(safe_relative_path(&command, "binary command").ok()?);
                if !program.is_file() {
                    return None;
                }
                // Legacy Antigravity managed ACP packages (`<= 1.5.2`) shipped
                // `agy_acp_server` (a headless stdio ACP server), not an
                // interactive CLI. Unified `1.5.x` releases ship the full CLI
                // binary named `antigravity` (or `agy`), which supports both
                // interactive terminal sessions and `antigravity acp`.
                if agent_id.as_str() == "antigravity"
                    && !program
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| {
                            name.eq_ignore_ascii_case("agy")
                                || name.eq_ignore_ascii_case("agy.exe")
                                || name.eq_ignore_ascii_case("antigravity")
                                || name.eq_ignore_ascii_case("antigravity.exe")
                        })
                {
                    return None;
                }
                if let Some(parent) = program.parent() {
                    path_entries.push(parent.to_string_lossy().into_owned());
                }
                (program.to_string_lossy().into_owned(), Vec::new())
            }
            ManifestLaunch::Node { node, script, .. } => {
                let node = PathBuf::from(node);
                if !node.is_file() {
                    return None;
                }
                if let Some(parent) = node.parent() {
                    path_entries.push(parent.to_string_lossy().into_owned());
                }
                path_entries.push(
                    root.join("node_modules")
                        .join(".bin")
                        .to_string_lossy()
                        .into_owned(),
                );
                let script = if let Some(command) = npm_companion_command(agent_id) {
                    // The ACP adapter for these Agents is a companion launcher,
                    // so the manifest's script is not the native CLI. The bin
                    // shim beside it is.
                    let shim = npm_command_path(root, command);
                    #[cfg(windows)]
                    if shim.extension().is_some_and(|extension| extension == "cmd") {
                        // A `.cmd` shim needs `cmd.exe`; resolving it here would
                        // replace an interactive TUI with a shell wrapper.
                        return None;
                    }
                    fs::canonicalize(&shim).unwrap_or(shim)
                } else {
                    root.join(safe_relative_path(&script, "npm script").ok()?)
                };
                if !script.is_file() {
                    return None;
                }
                (
                    node.to_string_lossy().into_owned(),
                    vec![script.to_string_lossy().into_owned()],
                )
            }
            ManifestLaunch::Python { .. } => {
                let entry = managed_uvx_entry_point(agent_id).unwrap_or(cli.executable());
                let bin_dir = if cfg!(windows) {
                    root.join("venv").join("Scripts")
                } else {
                    root.join("venv").join("bin")
                };
                let candidate = if cfg!(windows) {
                    bin_dir.join(format!("{entry}.exe"))
                } else {
                    bin_dir.join(entry)
                };
                if !candidate.is_file() {
                    return None;
                }
                path_entries.push(bin_dir.to_string_lossy().into_owned());
                (candidate.to_string_lossy().into_owned(), Vec::new())
            }
        };
        path_entries.retain(|entry| !entry.trim().is_empty());
        path_entries.sort();
        path_entries.dedup();
        Some(ManagedCliLaunch {
            program,
            arguments,
            path_entries,
        })
    }

    /// Returns the launch command for a usable Vibex-managed ACP installation.
    ///
    /// Used by runtime subsystems (such as subscription quota collectors) that
    /// communicate with an Agent's official managed ACP server when a separate
    /// global CLI binary is not installed on `PATH`.
    pub fn managed_acp_command(&self, agent_id: &AgentId) -> Option<AgentCommandConfig> {
        let record = self.read_record(agent_id).ok().flatten()?;
        if !record_has_usable_installation(&record) {
            return None;
        }
        record.command
    }

    fn http_client(&self) -> VibexResult<Client> {
        Self::build_http_client()
    }

    fn build_http_client() -> VibexResult<Client> {
        crate::network_proxy::async_client_builder()
            .unwrap_or_else(|_| Client::builder())
            .connect_timeout(Duration::from_secs(15))
            .timeout(HTTP_TIMEOUT)
            .redirect(Policy::custom(|attempt| {
                let url = attempt.url();
                if attempt.previous().len() >= 5 {
                    attempt.stop()
                } else if url.scheme() == "https"
                    && url.host_str().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .user_agent(concat!("Vibex/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|error| {
                VibexError::process(
                    "agent_install_http_client_failed",
                    "managed Agent HTTP client could not be initialized",
                )
                .with_diagnostic("error", error.to_string())
            })
    }

    pub(crate) fn begin_install_progress(&self, agent_id: AgentId) -> InstallProgressGuard {
        let reporter = InstallProgressReporter::new(self.config_service.clone(), agent_id);
        reporter.set_stage(
            AgentManagedInstallStage::ResolvingRelease,
            AgentManagedInstallActivity::ResolvingRelease,
        );
        InstallProgressGuard { reporter }
    }

    pub async fn install(&self, agent_id: AgentId) -> VibexResult<AgentManagedInstallState> {
        self.install_target(agent_id, ManagedInstallTarget::Latest)
            .await
    }

    pub(crate) async fn install_with_progress(
        &self,
        agent_id: AgentId,
        progress: &InstallProgressReporter,
    ) -> VibexResult<AgentManagedInstallState> {
        self.install_target_with_progress(agent_id, ManagedInstallTarget::Latest, progress)
            .await
    }

    pub(crate) async fn install_target(
        &self,
        agent_id: AgentId,
        target: ManagedInstallTarget,
    ) -> VibexResult<AgentManagedInstallState> {
        let guard = self.begin_install_progress(agent_id.clone());
        self.install_target_with_progress(agent_id, target, guard.reporter())
            .await
    }

    async fn install_target_with_progress(
        &self,
        agent_id: AgentId,
        target: ManagedInstallTarget,
        progress: &InstallProgressReporter,
    ) -> VibexResult<AgentManagedInstallState> {
        let _guard = self.acquire_agent_operation(&agent_id).await;
        self.install_locked(agent_id, target, Some(progress)).await
    }

    /// Installs the Adapter version Vibex verified for this Agent, replacing a
    /// newer one if that is what is installed.
    ///
    /// This is the only install path that may move an installation backwards,
    /// and it is deliberately explicit: nothing calls it on the user's behalf.
    pub async fn rollback(&self, agent_id: AgentId) -> VibexResult<AgentManagedInstallState> {
        self.install_target(agent_id, ManagedInstallTarget::Verified)
            .await
    }

    pub(crate) async fn rollback_with_progress(
        &self,
        agent_id: AgentId,
        progress: &InstallProgressReporter,
    ) -> VibexResult<AgentManagedInstallState> {
        self.install_target_with_progress(agent_id, ManagedInstallTarget::Verified, progress)
            .await
    }

    /// Restores an existing healthy installation during startup without
    /// silently upgrading it. A missing or invalid installation is repaired.
    pub async fn ensure_installed(
        &self,
        agent_id: AgentId,
    ) -> VibexResult<AgentManagedInstallState> {
        let _guard = self.acquire_agent_operation(&agent_id).await;
        if let Some(record) = self.read_record(&agent_id)?
            && record_has_usable_installation(&record)
            && managed_companion_installation_is_usable(&agent_id, &record)
            && managed_uvx_runtime_dependencies_are_current(&agent_id, &record)
            && windows_npm_installation_is_current(&record)
            && windows_uvx_installation_is_current(&record)
        {
            self.config_service.reconcile_agent_acp_runtime(
                agent_id,
                record
                    .command
                    .clone()
                    .expect("usable managed installation has a command"),
            )?;
            return Ok(record.state);
        }
        let progress = self.begin_install_progress(agent_id.clone());
        self.install_locked(
            agent_id,
            ManagedInstallTarget::Latest,
            Some(progress.reporter()),
        )
        .await
    }

    pub async fn check_update(&self, agent_id: AgentId) -> VibexResult<AgentManagedInstallState> {
        self.check_update_with_options(agent_id, true, ManagedInstallTarget::Latest)
            .await
    }

    pub(crate) async fn refresh_registry_cache(&self) -> VibexResult<()> {
        self.load_registry(true).await.map(|_| ())
    }

    pub(crate) fn list_installed_managed_records(
        &self,
    ) -> VibexResult<Vec<AgentManagedInstallationRecord>> {
        let conn = self.open_connection()?;
        let records = AgentManagedInstallationRepository::list(&conn)?;
        Ok(records
            .into_iter()
            .filter(|record| {
                record.state.installed_version.is_some()
                    && record.state.status != AgentManagedInstallStatus::NotInstalled
                    && record_has_usable_installation(record)
            })
            .collect())
    }

    pub(crate) fn read_managed_record(
        &self,
        agent_id: &AgentId,
    ) -> VibexResult<Option<AgentManagedInstallationRecord>> {
        self.read_record(agent_id)
    }

    pub(crate) fn agent_display_label(&self, agent_id: &AgentId) -> String {
        if let Ok(list) = self.config_service.list_agents(AgentListRequest {
            include_disabled: true,
        }) && let Some(agent) = list.agents.into_iter().find(|item| &item.id == agent_id)
            && !agent.label.trim().is_empty()
        {
            return agent.label;
        }
        vibex_core::acp_agent_catalog_entries()
            .iter()
            .find(|entry| entry.id == agent_id.as_str())
            .map(|entry| entry.label.to_string())
            .unwrap_or_else(|| agent_id.as_str().to_string())
    }

    pub(crate) async fn check_update_with_options(
        &self,
        agent_id: AgentId,
        force_registry_refresh: bool,
        target: ManagedInstallTarget,
    ) -> VibexResult<AgentManagedInstallState> {
        let _guard = self.acquire_agent_operation(&agent_id).await;
        let (registry_id, entry) = self
            .load_install_entry(&agent_id, force_registry_refresh, target)
            .await?;
        let distribution = resolve_distribution(&entry)?;
        let now = unix_timestamp_ms();
        let existing = self.read_record(&agent_id)?;
        let distribution_kind = distribution.kind();
        let existing_is_usable = existing.as_ref().is_some_and(|record| {
            record_has_usable_installation(record)
                && record_matches_distribution(record, distribution_kind)
                && managed_companion_installation_is_usable(&agent_id, record)
                && managed_uvx_runtime_dependencies_are_current(&agent_id, record)
                && windows_npm_installation_is_current(record)
                && windows_uvx_installation_is_current(record)
        });
        let has_recorded_installation = existing.as_ref().is_some_and(|record| {
            record_matches_distribution(record, distribution_kind)
                && record.state.installed_version.is_some()
        });
        let installed_version = has_recorded_installation
            .then(|| {
                existing
                    .as_ref()
                    .and_then(|record| record.state.installed_version.clone())
            })
            .flatten();
        let runtime_update = existing_is_usable
            && self
                .managed_runtime_version_is_newer(&agent_id, existing.as_ref())
                .await?;
        let compatibility_update = has_recorded_installation
            && existing.as_ref().is_some_and(|record| {
                !managed_companion_installation_is_usable(&agent_id, record)
                    || !managed_uvx_runtime_dependencies_are_current(&agent_id, record)
                    || !windows_npm_installation_is_current(record)
                    || !windows_uvx_installation_is_current(record)
            });
        let status = match installed_version.as_deref() {
            Some(version) if version_is_newer(version, &entry.version) => {
                AgentManagedInstallStatus::UpdateAvailable
            }
            Some(_) if runtime_update || compatibility_update => {
                AgentManagedInstallStatus::UpdateAvailable
            }
            Some(_) => AgentManagedInstallStatus::Installed,
            None => AgentManagedInstallStatus::NotInstalled,
        };
        let state = AgentManagedInstallState {
            managed: true,
            status,
            distribution_kind: Some(distribution_kind),
            installed_version,
            available_version: Some(entry.version.clone()),
            last_error_code: None,
            last_error_message: None,
            updated_at_ms: Some(now),
            progress: None,
        };
        self.write_record(&AgentManagedInstallationRecord {
            agent_id,
            registry_agent_id: registry_id.to_string(),
            state: state.clone(),
            command: existing.as_ref().and_then(|record| record.command.clone()),
            install_root: existing.and_then(|record| record.install_root),
            updated_at_ms: now,
        })?;
        Ok(state)
    }

    pub async fn uninstall(&self, agent_id: AgentId) -> VibexResult<AgentManagedInstallState> {
        let _guard = self.acquire_agent_operation(&agent_id).await;
        require_registry_id(&agent_id)?;
        let previous = self.read_record(&agent_id)?;
        let previous_agent = self
            .config_service
            .list_agents(AgentListRequest {
                include_disabled: true,
            })?
            .agents
            .into_iter()
            .find(|agent| agent.id == agent_id);
        let previous_added = previous_agent.as_ref().is_some_and(|agent| agent.added);
        let previous_enabled = previous_agent.as_ref().is_some_and(|agent| agent.enabled);
        let previous_preference = previous_agent
            .as_ref()
            .map(|agent| agent.program_preference)
            .unwrap_or(vibex_core::AgentProgramPreference::PreferUser);
        let now = unix_timestamp_ms();
        if let Some(record) = previous.as_ref() {
            let mut state = record.state.clone();
            state.status = AgentManagedInstallStatus::Uninstalling;
            state.updated_at_ms = Some(now);
            self.write_record(&AgentManagedInstallationRecord {
                state,
                updated_at_ms: now,
                ..record.clone()
            })?;
        }

        let result = (|| -> VibexResult<()> {
            let agent_root = self.agent_root(&agent_id)?;
            if fs::symlink_metadata(&agent_root).is_ok() {
                remove_path(&agent_root).map_err(|error| {
                    VibexError::storage(
                        "agent_uninstall_remove_failed",
                        "managed Agent files could not be removed",
                    )
                    .with_diagnostic("causeCode", error.code)
                })?;
            }
            let conn = self.open_connection()?;
            AgentManagedInstallationRepository::delete(&conn, &agent_id)?;
            drop(conn);

            // Preserve the Agent when the user explicitly configured a custom
            // command or still has a usable user-installed CLI/adapter on disk.
            if previous_preference == vibex_core::AgentProgramPreference::CustomCommand {
                return Ok(());
            }
            let resolved_after_uninstall = self
                .config_service
                .resolve_agent_program_for_agent(&agent_id)?;
            if resolved_after_uninstall.origin.is_user_backed() {
                self.config_service
                    .update_agent_config(AgentUpdateConfigRequest {
                        agent_id: agent_id.clone(),
                        added: Some(previous_added),
                        enabled: Some(previous_enabled),
                        label_override: None,
                        description_override: None,
                        order_index: None,
                        command: None,
                        env: None,
                        params: None,
                        program_preference: Some(vibex_core::AgentProgramPreference::PreferUser),
                    })?;
            } else {
                self.config_service
                    .update_agent_config(AgentUpdateConfigRequest {
                        agent_id: agent_id.clone(),
                        added: Some(false),
                        enabled: Some(false),
                        label_override: None,
                        description_override: None,
                        order_index: None,
                        command: None,
                        env: None,
                        params: None,
                        program_preference: None,
                    })?;
            }
            Ok(())
        })();

        if let Err(error) = result {
            if let Some(mut record) = previous {
                let installation_is_usable = record_has_usable_installation(&record);
                if installation_is_usable && let Some(command) = record.command.clone() {
                    let restore = self
                        .config_service
                        .reconcile_agent_acp_runtime(agent_id.clone(), command)
                        .and_then(|_| {
                            self.config_service
                                .update_agent_config(AgentUpdateConfigRequest {
                                    agent_id: agent_id.clone(),
                                    added: Some(previous_added),
                                    enabled: Some(previous_enabled),
                                    label_override: None,
                                    description_override: None,
                                    order_index: None,
                                    command: None,
                                    env: None,
                                    params: None,
                                    program_preference: Some(previous_preference),
                                })
                        });
                    if let Err(restore_error) = restore {
                        tracing::warn!(
                            target: "vibex_desktop",
                            error_code = %restore_error.code,
                            "managed Agent configuration rollback failed after uninstall error"
                        );
                    }
                }
                record.state.status = if installation_is_usable {
                    AgentManagedInstallStatus::Installed
                } else {
                    AgentManagedInstallStatus::Failed
                };
                record.state.last_error_code = Some(error.code.clone());
                record.state.last_error_message = Some(error.message.clone());
                record.state.updated_at_ms = Some(unix_timestamp_ms());
                record.updated_at_ms = record.state.updated_at_ms.unwrap_or(now);
                let _ = self.write_record(&record);
            }
            return Err(error);
        }

        let mut state = AgentManagedInstallState::not_installed();
        state.updated_at_ms = Some(unix_timestamp_ms());
        state.available_version = None;
        Ok(state)
    }

    async fn acquire_agent_operation(&self, agent_id: &AgentId) -> OwnedMutexGuard<()> {
        self.acquire_operation(format!("agent:{}", agent_id.as_str()))
            .await
    }

    async fn acquire_operation(&self, key: String) -> OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.operation_locks.lock().await;
            locks.retain(|_, lock| lock.strong_count() > 0);
            if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
                lock
            } else {
                let lock = Arc::new(Mutex::new(()));
                locks.insert(key, Arc::downgrade(&lock));
                lock
            }
        };
        lock.lock_owned().await
    }

    pub fn bootstrap_agent_ids(&self) -> VibexResult<Vec<AgentId>> {
        Ok(self
            .config_service
            .list_agents(AgentListRequest {
                include_disabled: true,
            })?
            .agents
            .into_iter()
            .filter(|agent| agent.added && agent.managed_install.managed)
            .map(|agent| agent.id)
            .collect())
    }

    async fn install_locked(
        &self,
        agent_id: AgentId,
        target: ManagedInstallTarget,
        progress: Option<&InstallProgressReporter>,
    ) -> VibexResult<AgentManagedInstallState> {
        if let Some(reporter) = progress {
            reporter.set_stage(
                AgentManagedInstallStage::ResolvingRelease,
                AgentManagedInstallActivity::ResolvingRelease,
            );
        }
        let (registry_id, entry) = self.load_install_entry(&agent_id, false, target).await?;
        let distribution = resolve_distribution(&entry)?;
        let distribution_kind = distribution.kind();
        // A binary archive names one release and carries no version to swap,
        // so an Agent distributed that way has nothing to roll back to even
        // when the catalog pins a version for it. This is decided on the
        // resolved distribution, not the entry, because an Agent may publish
        // binaries for other platforms and npm for this one.
        if target == ManagedInstallTarget::Verified
            && !matches!(
                distribution,
                ResolvedDistribution::Npm(_) | ResolvedDistribution::Uvx(_)
            )
        {
            return Err(VibexError::capability(
                "agent_verified_version_unsupported",
                "This Agent's distribution cannot be installed at a specific version",
            )
            .with_diagnostic("agentId", agent_id.as_str().to_string()));
        }
        let (node_runtime, uv_runtime) = match &distribution {
            ResolvedDistribution::Npm(_) => (
                Some(
                    self.select_node_runtime(&minimum_node_version(&agent_id), progress)
                        .await?,
                ),
                None,
            ),
            ResolvedDistribution::Uvx(_) => (
                None,
                Some(
                    self.select_uv_runtime_with_minimum(&minimum_uv_version(&agent_id), progress)
                        .await?,
                ),
            ),
            ResolvedDistribution::Binary(_) if latest_npm_companion(&agent_id).is_some() => (
                Some(
                    self.select_node_runtime(&minimum_node_version(&agent_id), progress)
                        .await?,
                ),
                None,
            ),
            ResolvedDistribution::Binary(_) => (None, None),
            ResolvedDistribution::Kiro(_) => (None, None),
        };
        let previous = self.read_record(&agent_id)?;
        let previous_is_usable = previous
            .as_ref()
            .is_some_and(record_has_usable_installation);
        // Only the channel target refuses to go backwards. A verified-version
        // install exists precisely to return to the version Vibex tested, and
        // the offer is only made when it differs from what is installed.
        if target == ManagedInstallTarget::Latest
            && previous_is_usable
            && let Some(installed_version) = previous
                .as_ref()
                .and_then(|record| record.state.installed_version.as_deref())
        {
            reject_semver_downgrade(installed_version, &entry.version)?;
        }

        if previous.as_ref().is_some_and(|record| {
            record_matches_distribution(record, distribution_kind)
                && record.state.installed_version.as_deref() == Some(entry.version.as_str())
                && record.install_root.as_deref().is_some_and(|root| {
                    Path::new(root).is_dir()
                        && installed_distribution_kind(Path::new(root)) == Some(distribution_kind)
                })
                && record.command.as_ref().is_some_and(command_is_available)
                && managed_uvx_runtime_dependencies_are_current(&agent_id, record)
                && windows_npm_installation_is_current(record)
                && windows_uvx_installation_is_current(record)
                && latest_npm_companion(&agent_id).is_none()
                && node_runtime.as_ref().is_none_or(|runtime| {
                    record.command.as_ref().is_some_and(|command| {
                        Path::new(&command.command) == runtime.node.as_path()
                    })
                })
        }) {
            let mut record = previous.expect("matching managed record exists");
            self.config_service.reconcile_agent_acp_runtime(
                agent_id,
                record
                    .command
                    .clone()
                    .expect("matching managed installation has a command"),
            )?;
            record.state.status = AgentManagedInstallStatus::Installed;
            record.state.available_version = Some(entry.version);
            record.state.last_error_code = None;
            record.state.last_error_message = None;
            record.state.updated_at_ms = Some(unix_timestamp_ms());
            record.updated_at_ms = record.state.updated_at_ms.unwrap_or(record.updated_at_ms);
            self.write_record(&record)?;
            return Ok(record.state);
        }

        let now = unix_timestamp_ms();
        let pending_state = AgentManagedInstallState {
            managed: true,
            status: if previous_is_usable {
                AgentManagedInstallStatus::Upgrading
            } else {
                AgentManagedInstallStatus::Installing
            },
            distribution_kind: Some(distribution_kind),
            installed_version: previous
                .as_ref()
                .and_then(|record| record.state.installed_version.clone()),
            available_version: Some(entry.version.clone()),
            last_error_code: None,
            last_error_message: None,
            updated_at_ms: Some(now),
            progress: None,
        };
        self.write_record(&AgentManagedInstallationRecord {
            agent_id: agent_id.clone(),
            registry_agent_id: registry_id.to_string(),
            state: pending_state,
            command: previous.as_ref().and_then(|record| record.command.clone()),
            install_root: previous
                .as_ref()
                .and_then(|record| record.install_root.clone()),
            updated_at_ms: now,
        })?;

        let installed = self
            .install_distribution(
                &agent_id,
                &entry,
                distribution,
                node_runtime,
                uv_runtime,
                progress,
            )
            .await;

        match installed {
            Ok(installed) => {
                if let Some(reporter) = progress {
                    reporter.set_stage(
                        AgentManagedInstallStage::ProbingRuntime,
                        AgentManagedInstallActivity::ConfiguringRuntime,
                    );
                }
                let now = unix_timestamp_ms();
                let install_root = installed.root.to_string_lossy().into_owned();
                let candidate_state = AgentManagedInstallState {
                    managed: true,
                    status: if previous_is_usable {
                        AgentManagedInstallStatus::Upgrading
                    } else {
                        AgentManagedInstallStatus::Installing
                    },
                    distribution_kind: Some(installed.kind),
                    installed_version: Some(entry.version.clone()),
                    available_version: Some(entry.version.clone()),
                    last_error_code: None,
                    last_error_message: None,
                    updated_at_ms: Some(now),
                    progress: None,
                };
                self.write_record(&AgentManagedInstallationRecord {
                    agent_id: agent_id.clone(),
                    registry_agent_id: registry_id.to_string(),
                    state: candidate_state,
                    command: Some(installed.command.clone()),
                    install_root: Some(install_root.clone()),
                    updated_at_ms: now,
                })?;
                if let Err(error) = self
                    .config_service
                    .reconcile_agent_acp_runtime(agent_id.clone(), installed.command.clone())
                {
                    let now = unix_timestamp_ms();
                    if previous_is_usable {
                        if let Some(previous_command) =
                            previous.as_ref().and_then(|record| record.command.clone())
                        {
                            let _ = self
                                .config_service
                                .reconcile_agent_acp_runtime(agent_id.clone(), previous_command);
                        }
                        if let Some(mut rollback) = previous.clone() {
                            rollback.state.status = AgentManagedInstallStatus::UpdateAvailable;
                            rollback.state.available_version = Some(entry.version.clone());
                            rollback.state.last_error_code = Some(error.code.clone());
                            rollback.state.last_error_message = Some(error.message.clone());
                            rollback.state.updated_at_ms = Some(now);
                            rollback.updated_at_ms = now;
                            let _ = self.write_record(&rollback);
                        }
                    } else {
                        let _ = self
                            .config_service
                            .update_agent_config(AgentUpdateConfigRequest {
                                agent_id: agent_id.clone(),
                                added: Some(false),
                                enabled: Some(false),
                                label_override: None,
                                description_override: None,
                                order_index: None,
                                command: None,
                                env: None,
                                params: None,
                                program_preference: None,
                            });
                        let _ = self.write_record(&AgentManagedInstallationRecord {
                            agent_id: agent_id.clone(),
                            registry_agent_id: registry_id.to_string(),
                            state: AgentManagedInstallState {
                                managed: true,
                                status: AgentManagedInstallStatus::Failed,
                                distribution_kind: Some(installed.kind),
                                installed_version: Some(entry.version.clone()),
                                available_version: Some(entry.version.clone()),
                                last_error_code: Some(error.code.clone()),
                                last_error_message: Some(error.message.clone()),
                                updated_at_ms: Some(now),
                                progress: None,
                            },
                            command: Some(installed.command.clone()),
                            install_root: Some(install_root),
                            updated_at_ms: now,
                        });
                    }
                    return Err(error);
                }
                let state = AgentManagedInstallState {
                    managed: true,
                    status: AgentManagedInstallStatus::Installed,
                    distribution_kind: Some(installed.kind),
                    installed_version: Some(entry.version.clone()),
                    available_version: Some(entry.version),
                    last_error_code: None,
                    last_error_message: None,
                    updated_at_ms: Some(now),
                    progress: None,
                };
                self.write_record(&AgentManagedInstallationRecord {
                    agent_id: agent_id.clone(),
                    registry_agent_id: registry_id.to_string(),
                    state: state.clone(),
                    command: Some(installed.command),
                    install_root: Some(install_root),
                    updated_at_ms: now,
                })?;
                if let Err(error) = self.prune_old_versions(
                    &agent_id,
                    &installed.root,
                    previous
                        .as_ref()
                        .and_then(|record| record.install_root.as_deref()),
                ) {
                    tracing::warn!(
                        target: "vibex_desktop",
                        agent_id = %agent_id,
                        error_code = %error.code,
                        "old managed Agent versions could not be pruned"
                    );
                }
                Ok(state)
            }
            Err(error) => {
                let now = unix_timestamp_ms();
                let state = AgentManagedInstallState {
                    managed: true,
                    status: if previous_is_usable {
                        AgentManagedInstallStatus::UpdateAvailable
                    } else {
                        AgentManagedInstallStatus::Failed
                    },
                    distribution_kind: Some(distribution_kind),
                    installed_version: previous
                        .as_ref()
                        .and_then(|record| record.state.installed_version.clone()),
                    available_version: Some(entry.version),
                    last_error_code: Some(error.code.clone()),
                    last_error_message: Some(error.message.clone()),
                    updated_at_ms: Some(now),
                    progress: None,
                };
                let _ = self.write_record(&AgentManagedInstallationRecord {
                    agent_id,
                    registry_agent_id: registry_id.to_string(),
                    state,
                    command: previous.as_ref().and_then(|record| record.command.clone()),
                    install_root: previous.and_then(|record| record.install_root),
                    updated_at_ms: now,
                });
                Err(error)
            }
        }
    }

    async fn install_distribution(
        &self,
        agent_id: &AgentId,
        entry: &RegistryEntry,
        distribution: ResolvedDistribution,
        node_runtime: Option<NodeRuntime>,
        uv_runtime: Option<UvRuntime>,
        progress: Option<&InstallProgressReporter>,
    ) -> VibexResult<InstalledAgent> {
        match distribution {
            ResolvedDistribution::Binary(target) => {
                self.install_binary(agent_id, entry, target, node_runtime, progress)
                    .await
            }
            ResolvedDistribution::Npm(npx) => {
                let node_runtime = node_runtime.ok_or_else(|| {
                    VibexError::capability(
                        "agent_node_runtime_unselected",
                        "npm Agent installation has no selected Node.js runtime",
                    )
                })?;
                self.install_npm(agent_id, entry, npx, node_runtime, progress)
                    .await
            }
            ResolvedDistribution::Uvx(uvx) => {
                let uv_runtime = uv_runtime.ok_or_else(|| {
                    VibexError::capability(
                        "agent_uv_runtime_unselected",
                        "uvx Agent installation has no selected uv runtime",
                    )
                })?;
                self.install_uvx(agent_id, entry, uvx, uv_runtime, progress)
                    .await
            }
            ResolvedDistribution::Kiro(kiro) => {
                self.install_kiro(agent_id, entry, kiro, progress).await
            }
        }
    }

    async fn load_install_entry(
        &self,
        agent_id: &AgentId,
        force_registry: bool,
        target: ManagedInstallTarget,
    ) -> VibexResult<(String, RegistryEntry)> {
        let (registry_id, entry) = self
            .load_channel_install_entry(agent_id, force_registry)
            .await?;
        Ok((registry_id, pin_entry_to_target(agent_id, entry, target)?))
    }

    /// The entry an Agent's own release channel currently publishes.
    async fn load_channel_install_entry(
        &self,
        agent_id: &AgentId,
        force_registry: bool,
    ) -> VibexResult<(String, RegistryEntry)> {
        if let Some(custom) = ManagedCliAgent::for_agent(agent_id) {
            return self.load_latest_cli_entry(custom).await;
        }
        let registry_id = require_registry_id(agent_id)?;
        let registry = self.load_registry(force_registry).await?;
        match registry.require_agent(registry_id) {
            Ok(entry) => Ok((registry_id.to_string(), entry.clone())),
            Err(_error) if agent_id.as_str() == "amp-acp" => {
                let entry = self
                    .load_latest_npm_entry("amp-acp", "amp-acp", Vec::new())
                    .await?;
                Ok((registry_id.to_string(), entry))
            }
            Err(error) => Err(error),
        }
    }

    async fn load_latest_cli_entry(
        &self,
        agent: ManagedCliAgent,
    ) -> VibexResult<(String, RegistryEntry)> {
        let entry = match agent {
            ManagedCliAgent::Codewhale => {
                self.load_latest_npm_entry(
                    agent.registry_id(),
                    CODEWHALE_CLI_PACKAGE,
                    vec!["serve".to_string(), "--acp".to_string()],
                )
                .await?
            }
            ManagedCliAgent::DeepAgents => {
                self.load_latest_npm_entry(agent.registry_id(), DEEPAGENTS_ACP_PACKAGE, Vec::new())
                    .await?
            }
            ManagedCliAgent::DeepSeekHarness => {
                self.load_latest_npm_entry(
                    agent.registry_id(),
                    DEEPSEEK_HARNESS_ACP_PACKAGE,
                    Vec::new(),
                )
                .await?
            }
            ManagedCliAgent::Zcode => RegistryEntry {
                id: agent.registry_id().to_string(),
                version: ZCODE_ACP_VERSION.to_string(),
                distribution: RegistryDistribution {
                    binary: None,
                    npx: Some(RegistryNpxDistribution {
                        package: format!("{ZCODE_ACP_PACKAGE}@{ZCODE_ACP_VERSION}"),
                        args: Vec::new(),
                    }),
                    uvx: None,
                    kiro: None,
                },
            },
            ManagedCliAgent::Hermes => RegistryEntry {
                id: agent.registry_id().to_string(),
                version: HERMES_AGENT_VERSION.to_string(),
                distribution: RegistryDistribution {
                    binary: None,
                    npx: None,
                    uvx: Some(RegistryUvxDistribution {
                        package: format!("{HERMES_CLI_PACKAGE}[acp]=={HERMES_AGENT_VERSION}"),
                        args: vec!["acp".to_string()],
                    }),
                    kiro: None,
                },
            },
            // The ACP Registry's `kimi` entry is the archived Python CLI, whose
            // final release turns its entry point into a deprecation gate that
            // prints a notice and exits 0 without ever speaking ACP. Resolve the
            // successor's own npm channel instead of that entry.
            ManagedCliAgent::KimiCode => {
                self.load_latest_npm_entry(
                    agent.registry_id(),
                    KIMI_CODE_PACKAGE,
                    vec!["acp".to_string()],
                )
                .await?
            }
            ManagedCliAgent::Kiro => {
                let distribution = self.fetch_latest_kiro_distribution().await?;
                RegistryEntry {
                    id: agent.registry_id().to_string(),
                    version: distribution.version.clone(),
                    distribution: RegistryDistribution {
                        binary: None,
                        npx: None,
                        uvx: None,
                        kiro: Some(distribution),
                    },
                }
            }
            ManagedCliAgent::Trae => self.fetch_latest_trae_entry(agent.registry_id()).await?,
            ManagedCliAgent::Omp => self.fetch_latest_omp_entry(agent.registry_id()).await?,
            ManagedCliAgent::DockerAgent => {
                self.fetch_latest_docker_agent_entry(agent.registry_id())
                    .await?
            }
            ManagedCliAgent::Jcode => self.fetch_latest_jcode_entry(agent.registry_id()).await?,
            ManagedCliAgent::QoderCn => {
                self.load_latest_npm_entry(
                    agent.registry_id(),
                    QODER_CN_CLI_PACKAGE,
                    vec!["--acp".to_string()],
                )
                .await?
            }
            ManagedCliAgent::OpenHands => {
                self.load_latest_uvx_entry(
                    agent.registry_id(),
                    OPENHANDS_PYPI_PACKAGE,
                    vec!["acp".to_string()],
                )
                .await?
            }
            ManagedCliAgent::FastAgent => {
                self.load_latest_uvx_entry(
                    agent.registry_id(),
                    FAST_AGENT_PYPI_PACKAGE,
                    vec!["-x".to_string()],
                )
                .await?
            }
            ManagedCliAgent::CommandCode => {
                self.load_latest_npm_entry(
                    agent.registry_id(),
                    COMMAND_CODE_CLI_PACKAGE,
                    vec!["acp".to_string()],
                )
                .await?
            }
            ManagedCliAgent::AutoDev => {
                self.load_latest_npm_entry(
                    agent.registry_id(),
                    AUTODEV_CLI_PACKAGE,
                    vec!["acp".to_string()],
                )
                .await?
            }
            ManagedCliAgent::Crush => {
                self.load_latest_npm_entry(agent.registry_id(), CRUSH_ACP_PACKAGE, Vec::new())
                    .await?
            }
            ManagedCliAgent::OpenClaw => {
                self.load_latest_npm_entry(
                    agent.registry_id(),
                    OPENCLAW_CLI_PACKAGE,
                    vec!["acp".to_string()],
                )
                .await?
            }
        };
        Ok((agent.registry_id().to_string(), entry))
    }

    async fn load_latest_npm_entry(
        &self,
        id: &str,
        package: &str,
        args: Vec<String>,
    ) -> VibexResult<RegistryEntry> {
        let metadata = self.fetch_latest_npm_metadata(package).await?;
        let version = metadata.version;
        Ok(RegistryEntry {
            id: id.to_string(),
            version: version.clone(),
            distribution: RegistryDistribution {
                binary: None,
                npx: Some(RegistryNpxDistribution {
                    package: format!("{package}@{version}"),
                    args,
                }),
                uvx: None,
                kiro: None,
            },
        })
    }

    async fn managed_runtime_version_is_newer(
        &self,
        agent_id: &AgentId,
        existing: Option<&AgentManagedInstallationRecord>,
    ) -> VibexResult<bool> {
        let Some(record) = existing else {
            return Ok(false);
        };
        let Some(root) = record.install_root.as_deref() else {
            return Ok(false);
        };
        let Some(runtime_package) = latest_npm_companion(agent_id) else {
            return Ok(false);
        };
        let latest = self
            .npm_companion_version(agent_id, runtime_package)
            .await?;
        let installed = read_manifest_runtime_version(Path::new(root));
        Ok(installed.is_none_or(|installed| version_is_newer(&installed, &latest)))
    }

    async fn npm_companion_version(
        &self,
        agent_id: &AgentId,
        package: &str,
    ) -> VibexResult<String> {
        if agent_id.as_str() == "pi" && package == PI_CODING_AGENT_PACKAGE {
            return Ok(PI_CODING_AGENT_VERSION.to_string());
        }
        Ok(self.fetch_latest_npm_metadata(package).await?.version)
    }

    async fn install_binary(
        &self,
        agent_id: &AgentId,
        entry: &RegistryEntry,
        target: RegistryBinaryTarget,
        node: Option<NodeRuntime>,
        progress: Option<&InstallProgressReporter>,
    ) -> VibexResult<InstalledAgent> {
        validate_https_url(&target.archive, "Agent binary")?;
        let sha256 = optional_sha256(target.sha256.as_deref())?;
        let command_rel = safe_relative_path(&target.cmd, "binary command")?;
        let runtime_package = if let Some(package) = latest_npm_companion(agent_id) {
            let version = self.npm_companion_version(agent_id, package).await?;
            Some(self.resolve_verified_npm_package(package, &version).await?)
        } else {
            None
        };
        let node = runtime_package.is_some().then_some(node).flatten();
        if runtime_package.is_some() && node.is_none() {
            return Err(VibexError::capability(
                "agent_node_runtime_unselected",
                "npm Agent installation has no selected Node.js runtime",
            ));
        }
        let companion_launcher = runtime_package
            .as_ref()
            .map(|_| npm_companion_binary_launcher_source(agent_id, &command_rel))
            .transpose()?;
        let args_identity = serde_json::to_string(&target.args).map_err(|error| {
            VibexError::validation(
                "agent_binary_args_invalid",
                "ACP Registry binary arguments could not be verified",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        let node_identity = node.as_ref().map(NodeRuntime::fingerprint_identity);
        let mut fingerprint_parts = vec![
            entry.id.as_str(),
            entry.version.as_str(),
            target.archive.as_str(),
            sha256.as_deref().unwrap_or_default(),
            target.cmd.as_str(),
            args_identity.as_str(),
        ];
        if let (Some(runtime_package), Some(node_identity)) =
            (runtime_package.as_ref(), node_identity.as_deref())
        {
            fingerprint_parts.extend([
                runtime_package.name.as_str(),
                runtime_package.version.as_str(),
                runtime_package.integrity.as_str(),
                runtime_package.tarball.as_str(),
                runtime_package.bin_path.as_str(),
                npm_companion_command(agent_id).unwrap_or_default(),
                node_identity,
            ]);
        }
        if let Some(companion_launcher) = companion_launcher.as_deref() {
            fingerprint_parts.push(companion_launcher);
        }
        let fingerprint = distribution_fingerprint(&fingerprint_parts);
        let target_root = self.version_root(agent_id, &entry.version, &fingerprint)?;
        if let Some(installed) = load_or_remove_cached_installation(&target_root, &fingerprint)? {
            return Ok(installed);
        }

        let archive = self
            .download_verified_with_progress(
                &target.archive,
                sha256.as_deref(),
                progress.map(|reporter| {
                    (
                        reporter,
                        AgentManagedInstallStage::DownloadingPackage,
                        AgentManagedInstallActivity::DownloadingPackage,
                    )
                }),
            )
            .await?;
        if let Some(reporter) = progress {
            reporter.set_stage(
                AgentManagedInstallStage::ExtractingAndVerifying,
                AgentManagedInstallActivity::ExtractingAndVerifying,
            );
        }
        let staging = self.create_staging(agent_id)?;
        let mut staging_guard = StagingGuard::new(staging.clone());
        let archive_url = target.archive.clone();
        let archive_for_extract = archive.clone();
        let staging_for_extract = staging.clone();
        let raw_target_rel = command_rel.clone();
        let extract_progress = progress.map(|reporter| {
            reporter.extract_callback(
                AgentManagedInstallStage::ExtractingAndVerifying,
                AgentManagedInstallActivity::ExtractingAndVerifying,
            )
        });
        tokio::task::spawn_blocking(move || {
            extract_archive_with_raw_target_with_progress(
                &archive_for_extract,
                &archive_url,
                &staging_for_extract,
                Some(&raw_target_rel),
                extract_progress,
            )
        })
        .await
        .map_err(|error| {
            VibexError::process(
                "agent_archive_extract_join_failed",
                "Agent archive extraction task failed",
            )
            .with_diagnostic("error", error.to_string())
        })??;

        let command_path = staging.join(&command_rel);
        ensure_regular_file(&staging, &command_path, "agent_binary_missing")?;
        make_executable(&command_path)?;
        let launch = if let (Some(runtime_package), Some(companion_launcher), Some(node)) = (
            runtime_package.as_ref(),
            companion_launcher.as_deref(),
            node.as_ref(),
        ) {
            self.install_verified_npm_packages(
                agent_id,
                &staging,
                node,
                &[runtime_package],
                progress,
                AgentManagedInstallStage::ExtractingAndVerifying,
            )
            .await?;
            let runtime_script = staging.join(npm_package_bin_relative_path(runtime_package)?);
            ensure_regular_file(&staging, &runtime_script, "agent_npm_runtime_bin_missing")?;
            let runtime_command = npm_command_path(
                &staging,
                npm_companion_command(agent_id).ok_or_else(|| {
                    VibexError::validation(
                        "agent_npm_runtime_command_missing",
                        "managed npm companion command was not configured",
                    )
                })?,
            );
            ensure_regular_file(
                &staging,
                &runtime_command,
                "agent_npm_runtime_command_missing",
            )?;
            let launcher = staging.join(NPM_COMPANION_LAUNCHER_NAME);
            write_private_file(&launcher, companion_launcher.as_bytes())?;
            ManifestLaunch::Node {
                node: node.node.to_string_lossy().into_owned(),
                script: NPM_COMPANION_LAUNCHER_NAME.to_string(),
                args: target.args,
            }
        } else {
            ManifestLaunch::Binary {
                command: command_rel.to_string_lossy().into_owned(),
                args: target.args,
            }
        };
        let manifest = InstallManifest {
            registry_agent_id: entry.id.clone(),
            version: entry.version.clone(),
            fingerprint: fingerprint.clone(),
            runtime_version: runtime_package.map(|package| package.version),
            runtime_dependencies: BTreeMap::new(),
            distribution_kind: AgentManagedDistributionKind::Binary,
            launch,
        };
        write_json_private(&staging.join("vibex-install.json"), &manifest)?;
        publish_staging(&staging, &target_root)?;
        staging_guard.disarm();
        load_installed_agent(&target_root, &fingerprint)
    }

    async fn install_kiro(
        &self,
        agent_id: &AgentId,
        entry: &RegistryEntry,
        kiro: RegistryKiroDistribution,
        progress: Option<&InstallProgressReporter>,
    ) -> VibexResult<InstalledAgent> {
        validate_https_url(&kiro.archive, "Kiro CLI archive")?;
        let fingerprint = distribution_fingerprint(&[
            entry.id.as_str(),
            entry.version.as_str(),
            kiro.archive.as_str(),
            kiro.sha256.as_str(),
            kiro.file_type.as_str(),
            kiro.cli_path.as_deref().unwrap_or_default(),
        ]);
        let target_root = self.version_root(agent_id, &entry.version, &fingerprint)?;
        if let Some(installed) = load_or_remove_cached_installation(&target_root, &fingerprint)? {
            return Ok(installed);
        }

        let archive = self
            .download_verified_with_progress(
                &kiro.archive,
                Some(kiro.sha256.as_str()),
                progress.map(|reporter| {
                    (
                        reporter,
                        AgentManagedInstallStage::DownloadingPackage,
                        AgentManagedInstallActivity::DownloadingPackage,
                    )
                }),
            )
            .await?;
        if let Some(reporter) = progress {
            reporter.set_stage(
                AgentManagedInstallStage::ExtractingAndVerifying,
                AgentManagedInstallActivity::ExtractingAndVerifying,
            );
        }
        let staging = self.create_staging(agent_id)?;
        let mut staging_guard = StagingGuard::new(staging.clone());

        #[cfg(target_os = "linux")]
        let command_path = {
            if kiro.file_type != "tarGz" {
                return Err(VibexError::capability(
                    "agent_kiro_archive_unsupported",
                    "Kiro CLI Linux distribution is not a supported tar.gz archive",
                ));
            }
            let archive_url = kiro.archive.clone();
            let archive_for_extract = archive.clone();
            let staging_for_extract = staging.clone();
            let extract_progress = progress.map(|reporter| {
                reporter.extract_callback(
                    AgentManagedInstallStage::ExtractingAndVerifying,
                    AgentManagedInstallActivity::ExtractingAndVerifying,
                )
            });
            tokio::task::spawn_blocking(move || {
                extract_archive_with_progress(
                    &archive_for_extract,
                    &archive_url,
                    &staging_for_extract,
                    extract_progress,
                )
            })
            .await
            .map_err(|error| {
                VibexError::process(
                    "agent_archive_extract_join_failed",
                    "Kiro CLI archive extraction task failed",
                )
                .with_diagnostic("error", error.to_string())
            })??;
            if let Some(reporter) = progress {
                reporter.set_stage(
                    AgentManagedInstallStage::ExtractingAndVerifying,
                    AgentManagedInstallActivity::ExtractingAndVerifying,
                );
            }

            let package_root = staging.join("kirocli");
            let install_script = package_root.join("install.sh");
            ensure_regular_file(
                &staging,
                &install_script,
                "agent_kiro_install_script_missing",
            )?;
            make_executable(&install_script)?;
            let private_home = staging.join("home");
            fs::create_dir_all(&private_home).map_err(|error| {
                storage_error(
                    "agent_kiro_home_create_failed",
                    "Kiro CLI private home could not be created",
                    error,
                )
            })?;
            let mut command = Command::new(&install_script);
            command
                .current_dir(&package_root)
                .env("HOME", &private_home)
                .env("XDG_CONFIG_HOME", private_home.join(".config"))
                .env("XDG_DATA_HOME", private_home.join(".local/share"))
                .env("XDG_CACHE_HOME", private_home.join(".cache"))
                .env("KIRO_CLI_SKIP_SETUP", "1")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            run_install_command(
                command,
                "agent_kiro_setup_timeout",
                "agent_kiro_setup_spawn_failed",
                "agent_kiro_setup_failed",
                "Kiro CLI private installation failed",
            )
            .await?;
            private_home.join(".local/bin/kiro-cli")
        };

        #[cfg(target_os = "macos")]
        let command_path = install_kiro_macos(&archive, &staging, kiro.cli_path.as_deref()).await?;

        #[cfg(target_os = "windows")]
        let command_path = install_kiro_windows(&archive, &staging).await?;

        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        let command_path = {
            let _ = (&archive, &staging, &kiro);
            return Err(VibexError::capability(
                "agent_kiro_platform_unsupported",
                "Kiro CLI is not supported on this platform",
            ));
        };

        ensure_regular_file(&staging, &command_path, "agent_kiro_binary_missing")?;
        make_executable(&command_path)?;
        let command_rel = command_path.strip_prefix(&staging).map_err(|_| {
            VibexError::validation(
                "agent_kiro_binary_outside_install",
                "Kiro CLI executable escaped the managed installation",
            )
        })?;
        let manifest = InstallManifest {
            registry_agent_id: entry.id.clone(),
            version: entry.version.clone(),
            fingerprint: fingerprint.clone(),
            runtime_version: Some(kiro.version),
            runtime_dependencies: BTreeMap::new(),
            distribution_kind: AgentManagedDistributionKind::Binary,
            launch: ManifestLaunch::Binary {
                command: command_rel.to_string_lossy().into_owned(),
                args: vec!["acp".to_string()],
            },
        };
        write_json_private(&staging.join("vibex-install.json"), &manifest)?;
        publish_staging(&staging, &target_root)?;
        staging_guard.disarm();
        load_installed_agent(&target_root, &fingerprint)
    }

    async fn install_npm(
        &self,
        agent_id: &AgentId,
        entry: &RegistryEntry,
        npx: RegistryNpxDistribution,
        node: NodeRuntime,
        progress: Option<&InstallProgressReporter>,
    ) -> VibexResult<InstalledAgent> {
        let (package, package_version) = parse_exact_npm_spec(&npx.package, &entry.version)?;
        let package = self
            .resolve_verified_npm_package(package, package_version)
            .await?;
        let runtime_package = if let Some(package) = latest_npm_companion(agent_id) {
            let version = self.npm_companion_version(agent_id, package).await?;
            Some(self.resolve_verified_npm_package(package, &version).await?)
        } else {
            None
        };
        let adapter_script_rel = npm_package_bin_relative_path(&package)?;
        let companion_launcher = if runtime_package.is_some() {
            Some(npm_companion_launcher_source(
                agent_id,
                &adapter_script_rel,
            )?)
        } else if cfg!(windows) && agent_id.as_str() == "deepseek-harness" {
            Some(npm_deepseek_harness_launcher_source(
                agent_id,
                &adapter_script_rel,
            )?)
        } else if cfg!(windows) {
            Some(npm_windows_adapter_launcher_source(
                agent_id,
                &adapter_script_rel,
            )?)
        } else {
            None
        };
        let args_identity = serde_json::to_string(&npx.args).map_err(|error| {
            VibexError::validation(
                "agent_npm_args_invalid",
                "ACP Registry npm arguments could not be verified",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        let node_identity = node.fingerprint_identity();
        let mut fingerprint_parts = vec![
            entry.id.as_str(),
            entry.version.as_str(),
            npx.package.as_str(),
            package.integrity.as_str(),
            package.tarball.as_str(),
            package.bin_path.as_str(),
            args_identity.as_str(),
            node_identity.as_str(),
        ];
        if let Some(runtime_package) = runtime_package.as_ref() {
            fingerprint_parts.extend([
                runtime_package.name.as_str(),
                runtime_package.version.as_str(),
                runtime_package.integrity.as_str(),
                runtime_package.tarball.as_str(),
                runtime_package.bin_path.as_str(),
                npm_companion_command(agent_id).unwrap_or_default(),
            ]);
        }
        if let Some(companion_launcher) = companion_launcher.as_deref() {
            fingerprint_parts.push(companion_launcher);
        }
        if cfg!(windows) {
            fingerprint_parts.push(NPM_WINDOWS_CHILD_PROCESS_HOOK_SOURCE);
        }
        let fingerprint = distribution_fingerprint(&fingerprint_parts);
        let target_root = self.version_root(agent_id, &entry.version, &fingerprint)?;
        if let Some(installed) = load_or_remove_cached_installation(&target_root, &fingerprint)? {
            return Ok(installed);
        }

        let staging = self.create_staging(agent_id)?;
        let mut staging_guard = StagingGuard::new(staging.clone());
        let mut packages = vec![&package];
        if let Some(runtime_package) = runtime_package.as_ref() {
            packages.push(runtime_package);
        }
        self.install_verified_npm_packages(
            agent_id,
            &staging,
            &node,
            &packages,
            progress,
            AgentManagedInstallStage::DownloadingPackage,
        )
        .await?;
        let adapter_script = staging.join(&adapter_script_rel);
        ensure_regular_file(&staging, &adapter_script, "agent_npm_bin_missing")?;
        let script = if let Some(companion_launcher) = companion_launcher.as_deref() {
            if let Some(runtime_package) = runtime_package.as_ref() {
                let runtime_script = staging.join(npm_package_bin_relative_path(runtime_package)?);
                ensure_regular_file(&staging, &runtime_script, "agent_npm_runtime_bin_missing")?;
                let runtime_command = npm_command_path(
                    &staging,
                    npm_companion_command(agent_id).ok_or_else(|| {
                        VibexError::validation(
                            "agent_npm_runtime_command_missing",
                            "managed npm companion command was not configured",
                        )
                    })?,
                );
                ensure_regular_file(
                    &staging,
                    &runtime_command,
                    "agent_npm_runtime_command_missing",
                )?;
            }
            if cfg!(windows) {
                write_private_file(
                    &staging.join(NPM_WINDOWS_CHILD_PROCESS_HOOK_NAME),
                    NPM_WINDOWS_CHILD_PROCESS_HOOK_SOURCE.as_bytes(),
                )?;
            }
            let launcher = staging.join(NPM_COMPANION_LAUNCHER_NAME);
            write_private_file(&launcher, companion_launcher.as_bytes())?;
            launcher
        } else {
            adapter_script
        };
        let script_rel = script.strip_prefix(&staging).map_err(|_| {
            VibexError::validation(
                "agent_npm_bin_outside_install",
                "npm executable escaped the managed installation",
            )
        })?;
        let manifest = InstallManifest {
            registry_agent_id: entry.id.clone(),
            version: entry.version.clone(),
            fingerprint: fingerprint.clone(),
            runtime_version: runtime_package
                .as_ref()
                .map(|package| package.version.clone())
                .or_else(|| (agent_id.as_str() == "codewhale").then(|| package.version.clone())),
            runtime_dependencies: BTreeMap::new(),
            distribution_kind: AgentManagedDistributionKind::Npm,
            launch: ManifestLaunch::Node {
                node: node.node.to_string_lossy().into_owned(),
                script: script_rel.to_string_lossy().into_owned(),
                args: npx.args,
            },
        };
        write_json_private(&staging.join("vibex-install.json"), &manifest)?;
        publish_staging(&staging, &target_root)?;
        staging_guard.disarm();
        load_installed_agent(&target_root, &fingerprint)
    }

    async fn install_verified_npm_packages(
        &self,
        agent_id: &AgentId,
        staging: &Path,
        node: &NodeRuntime,
        packages: &[&VerifiedNpmPackage],
        progress: Option<&InstallProgressReporter>,
        install_stage: AgentManagedInstallStage,
    ) -> VibexResult<()> {
        if packages.is_empty() {
            return Err(VibexError::validation(
                "agent_npm_packages_missing",
                "managed npm installation did not specify any packages",
            ));
        }
        if let Some(reporter) = progress {
            reporter.set_stage(
                install_stage,
                AgentManagedInstallActivity::InstallingNpmPackages,
            );
        }
        let dependencies =
            packages
                .iter()
                .fold(serde_json::Map::new(), |mut dependencies, package| {
                    dependencies.insert(
                        package.name.clone(),
                        serde_json::Value::String(format!("={}", package.version)),
                    );
                    dependencies
                });
        let package_json = serde_json::json!({
            "name": "vibex-managed-acp-agent",
            "private": true,
            "version": "0.0.0",
            "dependencies": dependencies,
        });
        write_json_private(&staging.join("package.json"), &package_json)?;
        let npm_config = write_isolated_npm_configs(staging)?;
        fs::create_dir_all(self.root.join("cache/npm")).map_err(|error| {
            storage_error(
                "agent_npm_cache_create_failed",
                "managed npm cache could not be created",
                error,
            )
        })?;

        let mut command = node.npm_command();
        command
            .arg("install")
            .arg("--ignore-scripts")
            .arg("--no-audit")
            .arg("--no-fund")
            .arg("--save-exact")
            .arg("--registry=https://registry.npmjs.org/")
            .arg("--");
        for package in packages {
            command.arg(package.exact_spec());
        }
        command
            .current_dir(staging)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .env("npm_config_cache", self.root.join("cache/npm"))
            .env("npm_config_userconfig", &npm_config.user)
            .env("npm_config_globalconfig", &npm_config.global)
            .env("npm_config_update_notifier", "false")
            .env_remove("NPM_TOKEN")
            .env_remove("NODE_AUTH_TOKEN");
        run_install_command(
            command,
            "agent_npm_install_timeout",
            "agent_npm_install_spawn_failed",
            "agent_npm_install_failed",
            "managed npm installation failed",
        )
        .await?;

        if agent_id.as_str() == "deepseek-harness" {
            self.prepare_deepseek_harness_runtime(staging, progress)
                .await?;
        }
        if let Some(reporter) = progress {
            reporter.set_stage(
                AgentManagedInstallStage::ExtractingAndVerifying,
                AgentManagedInstallActivity::ExtractingAndVerifying,
            );
        }
        run_trusted_npm_setup(agent_id, staging, node, &npm_config).await?;
        for package in packages {
            verify_npm_lock(
                staging,
                &package.name,
                &package.version,
                &package.integrity,
                &package.tarball,
            )?;
        }
        Ok(())
    }

    async fn install_uvx(
        &self,
        agent_id: &AgentId,
        entry: &RegistryEntry,
        uvx: RegistryUvxDistribution,
        uv: UvRuntime,
        progress: Option<&InstallProgressReporter>,
    ) -> VibexResult<InstalledAgent> {
        let package = parse_exact_uvx_spec(&uvx.package, &entry.version)?;
        let runtime_dependencies = managed_uvx_runtime_dependencies(agent_id);
        let allow_prereleases = managed_uvx_allows_prereleases(agent_id);
        let entry_point_identity = managed_uvx_entry_point(agent_id).unwrap_or(&package.name);
        let args_identity = serde_json::to_string(&uvx.args).map_err(|error| {
            VibexError::validation(
                "agent_uvx_args_invalid",
                "ACP Registry uvx arguments could not be verified",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        let uv_identity = uv.fingerprint_identity();
        let mut fingerprint_parts = vec![
            entry.id.clone(),
            entry.version.clone(),
            uvx.package.clone(),
            package.name.clone(),
            package.version.clone(),
            entry_point_identity.to_string(),
            args_identity,
            uv_identity,
            format!("allowPrereleases={allow_prereleases}"),
        ];
        fingerprint_parts.extend(
            runtime_dependencies
                .iter()
                .map(VerifiedUvxPackage::exact_spec),
        );
        if cfg!(windows) {
            fingerprint_parts.push(UVX_WINDOWS_SUBPROCESS_HOOK_MARKER.to_string());
        }
        let fingerprint_refs = fingerprint_parts
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        let fingerprint = distribution_fingerprint(&fingerprint_refs);
        let target_root = self.version_root(agent_id, &entry.version, &fingerprint)?;
        if let Some(installed) = load_or_remove_cached_installation(&target_root, &fingerprint)? {
            return Ok(installed);
        }

        let staging = self.create_staging(agent_id)?;
        let mut staging_guard = StagingGuard::new(staging.clone());
        let cache_dir = self.root.join("cache/uv");
        let python_dir = self.root.join("runtimes/python");
        ensure_uv_cache_directories(&cache_dir, &python_dir)?;

        if let Some(reporter) = progress {
            reporter.set_stage(
                AgentManagedInstallStage::DownloadingPackage,
                AgentManagedInstallActivity::CreatingPythonEnvironment,
            );
        }
        let venv = staging.join("venv");
        let mut venv_command = uv.command();
        configure_isolated_uv_command(&mut venv_command, &cache_dir, &python_dir);
        venv_command
            .arg("venv")
            .arg("--no-config")
            .arg("--managed-python")
            .arg("--python")
            .arg(UV_MANAGED_PYTHON_REQUEST)
            .arg("--relocatable")
            .arg(&venv)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        run_install_command(
            venv_command,
            "agent_uvx_venv_timeout",
            "agent_uvx_venv_spawn_failed",
            "agent_uvx_venv_failed",
            "managed uvx virtual environment could not be created",
        )
        .await?;

        if let Some(reporter) = progress {
            reporter.set_stage(
                AgentManagedInstallStage::DownloadingPackage,
                AgentManagedInstallActivity::InstallingPythonPackages,
            );
        }
        let python = uv_venv_python(&venv);
        ensure_managed_uv_python(&self.root, &staging, &python)?;
        let mut install_command = uv.command();
        configure_isolated_uv_command(&mut install_command, &cache_dir, &python_dir);
        install_command
            .arg("pip")
            .arg("install")
            .arg("--no-config")
            .arg("--python")
            .arg(&python)
            .arg("--default-index")
            .arg("https://pypi.org/simple")
            .arg("--keyring-provider")
            .arg("disabled")
            .arg("--link-mode")
            .arg("copy");
        if allow_prereleases {
            install_command.arg("--prerelease").arg("allow");
        }
        install_command
            .arg(package.exact_spec())
            .args(
                runtime_dependencies
                    .iter()
                    .map(VerifiedUvxPackage::exact_spec),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        run_install_command(
            install_command,
            "agent_uvx_install_timeout",
            "agent_uvx_install_spawn_failed",
            "agent_uvx_install_failed",
            "managed uvx installation failed",
        )
        .await?;

        if let Some(reporter) = progress {
            reporter.set_stage(
                AgentManagedInstallStage::ExtractingAndVerifying,
                AgentManagedInstallActivity::ExtractingAndVerifying,
            );
        }
        let installed_package = inspect_uvx_package(&python, &package.name).await?;
        if installed_package.version != package.version {
            return Err(VibexError::validation(
                "agent_uvx_package_version_mismatch",
                "uvx installed package version did not match the ACP Registry",
            )
            .with_diagnostic("package", package.name)
            .with_diagnostic("expectedVersion", package.version)
            .with_diagnostic("actualVersion", installed_package.version));
        }
        for dependency in &runtime_dependencies {
            let installed_dependency = inspect_uvx_package(&python, &dependency.name).await?;
            if installed_dependency.version != dependency.version {
                return Err(VibexError::validation(
                    "agent_uvx_runtime_dependency_version_mismatch",
                    "uvx installed an incompatible ACP runtime dependency",
                )
                .with_diagnostic("package", dependency.name.clone())
                .with_diagnostic("expectedVersion", dependency.version.clone())
                .with_diagnostic("actualVersion", installed_dependency.version));
            }
        }
        let executable = select_uvx_entry_point(entry_point_identity, &installed_package.scripts)?;
        let launcher = staging.join(UVX_LAUNCHER_NAME);
        let launcher_source = uvx_launcher_source(&package.name, &executable)?;
        write_private_file(&launcher, launcher_source.as_bytes())?;
        ensure_regular_file(&staging, &launcher, "agent_uvx_launcher_missing")?;

        let python_rel = python.strip_prefix(&staging).map_err(|_| {
            VibexError::validation(
                "agent_uvx_python_outside_install",
                "uvx virtual environment escaped the managed installation",
            )
        })?;
        let launcher_rel = launcher.strip_prefix(&staging).map_err(|_| {
            VibexError::validation(
                "agent_uvx_launcher_outside_install",
                "uvx launcher escaped the managed installation",
            )
        })?;
        let manifest = InstallManifest {
            registry_agent_id: entry.id.clone(),
            version: entry.version.clone(),
            fingerprint: fingerprint.clone(),
            runtime_version: Some(package.version.clone()),
            runtime_dependencies: runtime_dependencies
                .into_iter()
                .map(|dependency| (dependency.name, dependency.version))
                .collect(),
            distribution_kind: AgentManagedDistributionKind::Uvx,
            launch: ManifestLaunch::Python {
                python: python_rel.to_string_lossy().into_owned(),
                script: launcher_rel.to_string_lossy().into_owned(),
                args: uvx.args,
            },
        };
        write_json_private(&staging.join("vibex-install.json"), &manifest)?;
        publish_staging(&staging, &target_root)?;
        staging_guard.disarm();
        load_installed_agent(&target_root, &fingerprint)
    }

    async fn load_registry(&self, force: bool) -> VibexResult<RegistryIndex> {
        let requested_at_ms = unix_timestamp_ms();
        let _guard = self.acquire_operation("shared:registry".into()).await;
        let cache_path = self.root.join("registry/registry.json");
        let metadata_path = self.root.join("registry/metadata.json");
        let cached = read_registry_cache_bytes(&cache_path);
        let refreshed_while_waiting = force
            && cached.is_some()
            && registry_cache_fetched_at_ms(&metadata_path)
                .is_some_and(|fetched_at_ms| fetched_at_ms >= requested_at_ms);
        if cached.is_some()
            && ((!force && registry_cache_is_fresh(&metadata_path, unix_timestamp_ms()))
                || refreshed_while_waiting)
        {
            return parse_registry(cached.as_deref().unwrap_or_default());
        }

        let fetched = self
            .fetch_limited(ACP_REGISTRY_URL, REGISTRY_MAX_BYTES)
            .await;
        match fetched {
            Ok(bytes) => {
                let registry = parse_registry(&bytes)?;
                write_private_file_atomic(&cache_path, &bytes)?;
                write_json_private_atomic(
                    &metadata_path,
                    &RegistryCacheMetadata {
                        fetched_at_ms: unix_timestamp_ms(),
                    },
                )?;
                Ok(registry)
            }
            Err(error) if force => Err(error),
            Err(error) => cached
                .as_deref()
                .map(parse_registry)
                .transpose()?
                .ok_or(error),
        }
    }

    async fn fetch_npm_metadata(
        &self,
        package: &str,
        version: &str,
    ) -> VibexResult<NpmPackageMetadata> {
        let encoded = url::form_urlencoded::byte_serialize(package.as_bytes()).collect::<String>();
        let url = format!("https://registry.npmjs.org/{encoded}/{version}");
        let bytes = self.fetch_limited(&url, REGISTRY_MAX_BYTES).await?;
        let metadata: NpmPackageMetadata = serde_json::from_slice(&bytes).map_err(|error| {
            VibexError::validation(
                "agent_npm_metadata_invalid",
                "npm package metadata was invalid",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        if metadata.name != package || metadata.version != version {
            return Err(VibexError::validation(
                "agent_npm_metadata_identity_mismatch",
                "npm package metadata did not match the requested package",
            ));
        }
        validate_canonical_npm_tarball_source(
            metadata.dist.tarball.as_deref().ok_or_else(|| {
                VibexError::validation(
                    "agent_npm_tarball_missing",
                    "npm package metadata has no tarball source",
                )
            })?,
            package,
            version,
        )?;
        Ok(metadata)
    }

    async fn fetch_latest_npm_metadata(&self, package: &str) -> VibexResult<NpmPackageMetadata> {
        let encoded = url::form_urlencoded::byte_serialize(package.as_bytes()).collect::<String>();
        let url = format!("{NPM_REGISTRY_BASE_URL}/{encoded}/latest");
        let bytes = self.fetch_limited(&url, REGISTRY_MAX_BYTES).await?;
        let metadata: NpmPackageMetadata = serde_json::from_slice(&bytes).map_err(|error| {
            VibexError::validation(
                "agent_npm_metadata_invalid",
                "latest npm package metadata was invalid",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        if metadata.name != package {
            return Err(VibexError::validation(
                "agent_npm_metadata_identity_mismatch",
                "latest npm package metadata did not match the requested package",
            ));
        }
        validate_npm_version(&metadata.version, "latest npm package version")?;
        validate_canonical_npm_tarball_source(
            metadata.dist.tarball.as_deref().ok_or_else(|| {
                VibexError::validation(
                    "agent_npm_tarball_missing",
                    "latest npm package metadata has no tarball source",
                )
            })?,
            package,
            &metadata.version,
        )?;
        Ok(metadata)
    }

    async fn fetch_latest_kiro_distribution(&self) -> VibexResult<RegistryKiroDistribution> {
        let bytes = self
            .fetch_limited(KIRO_MANIFEST_URL, REGISTRY_MAX_BYTES)
            .await?;
        let manifest: KiroReleaseManifest = serde_json::from_slice(&bytes).map_err(|error| {
            VibexError::validation(
                "agent_kiro_manifest_invalid",
                "latest Kiro CLI manifest was invalid",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        validate_npm_version(&manifest.version, "latest Kiro CLI version")?;
        let package = select_kiro_package(&manifest.packages)?;
        let archive = kiro_archive_url(&package.download, &manifest.version)?;
        validate_https_url(&archive, "Kiro CLI archive")?;
        Ok(RegistryKiroDistribution {
            archive,
            sha256: validate_sha256(&package.sha256)?,
            cli_path: package.cli_path,
            file_type: package.file_type,
            version: manifest.version,
        })
    }

    async fn load_latest_uvx_entry(
        &self,
        id: &str,
        package: &str,
        args: Vec<String>,
    ) -> VibexResult<RegistryEntry> {
        let encoded = url::form_urlencoded::byte_serialize(package.as_bytes()).collect::<String>();
        let url = format!("{PYPI_API_BASE_URL}/{encoded}/json");
        let bytes = self.fetch_limited(&url, REGISTRY_MAX_BYTES).await?;
        let metadata: PypiPackageMetadata = serde_json::from_slice(&bytes).map_err(|error| {
            VibexError::validation(
                "agent_pypi_metadata_invalid",
                "latest PyPI package metadata was invalid",
            )
            .with_diagnostic("package", package.to_string())
            .with_diagnostic("error", error.to_string())
        })?;
        let version = metadata.info.version;
        validate_npm_version(&version, "latest PyPI package version")?;
        Ok(RegistryEntry {
            id: id.to_string(),
            version: version.clone(),
            distribution: RegistryDistribution {
                binary: None,
                npx: None,
                uvx: Some(RegistryUvxDistribution {
                    package: format!("{package}=={version}"),
                    args,
                }),
                kiro: None,
            },
        })
    }

    async fn fetch_latest_trae_entry(&self, id: &str) -> VibexResult<RegistryEntry> {
        let bytes = self
            .fetch_limited(TRAE_MANIFEST_URL, REGISTRY_MAX_BYTES)
            .await?;
        let manifest: TraeReleaseManifest = serde_json::from_slice(&bytes).map_err(|error| {
            VibexError::validation(
                "agent_trae_manifest_invalid",
                "latest TRAE CLI manifest was invalid",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        validate_npm_version(&manifest.version, "latest TRAE CLI version")?;
        let platform_key = current_platform_key()?;
        let trae_platform = match platform_key {
            "darwin-aarch64" => "macos-aarch64",
            "darwin-x86_64" => "macos-x86_64",
            "linux-aarch64" => "linux-aarch64",
            "linux-x86_64" => "linux-x86_64",
            "windows-aarch64" => "windows-aarch64",
            "windows-x86_64" => "windows-x86_64",
            _ => {
                return Err(VibexError::capability(
                    "agent_trae_platform_unsupported",
                    "TRAE CLI is not available for this platform",
                ));
            }
        };
        let artifact = manifest
            .artifacts
            .into_iter()
            .find(|item| item.platform == trae_platform)
            .ok_or_else(|| {
                VibexError::capability(
                    "agent_trae_platform_unsupported",
                    "TRAE CLI manifest has no artifact for this platform",
                )
            })?;
        validate_https_url(&artifact.url, "TRAE CLI archive")?;
        let sha256 = validate_sha256(&artifact.sha256)?;
        let cmd = if cfg!(windows) {
            "./traex.exe"
        } else {
            "./traex"
        };
        let mut binary = BTreeMap::new();
        binary.insert(
            platform_key.to_string(),
            RegistryBinaryTarget {
                archive: artifact.url,
                cmd: cmd.to_string(),
                args: vec!["acp".to_string(), "serve".to_string()],
                sha256: Some(sha256),
            },
        );
        Ok(RegistryEntry {
            id: id.to_string(),
            version: manifest.version,
            distribution: RegistryDistribution {
                binary: Some(binary),
                npx: None,
                uvx: None,
                kiro: None,
            },
        })
    }

    async fn fetch_latest_omp_entry(&self, id: &str) -> VibexResult<RegistryEntry> {
        let platform_key = current_platform_key()?;
        let omp_target = match platform_key {
            "darwin-aarch64" => "macos-arm64",
            "darwin-x86_64" => "macos-x86_64",
            "linux-aarch64" => "linux-arm64",
            "linux-x86_64" => "linux-x86_64",
            "windows-aarch64" => "windows-arm64",
            "windows-x86_64" => "windows-x86_64",
            _ => {
                return Err(VibexError::capability(
                    "agent_omp_platform_unsupported",
                    "OMP is not available for this platform",
                ));
            }
        };
        let url = format!("{OMP_MANIFEST_BASE_URL}/{omp_target}?channel=stable");
        let bytes = self.fetch_limited(&url, REGISTRY_MAX_BYTES).await?;
        let manifest: OmpReleaseManifest = serde_json::from_slice(&bytes).map_err(|error| {
            VibexError::validation(
                "agent_omp_manifest_invalid",
                "latest OMP release metadata was invalid",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        validate_npm_version(&manifest.build.version, "latest OMP version")?;
        validate_https_url(&manifest.download, "OMP binary")?;
        let sha256 = validate_sha256(&manifest.file.sha256)?;
        let cmd = if cfg!(windows) { "./omp.exe" } else { "./omp" };
        let mut binary = BTreeMap::new();
        binary.insert(
            platform_key.to_string(),
            RegistryBinaryTarget {
                archive: manifest.download,
                cmd: cmd.to_string(),
                args: vec!["acp".to_string()],
                sha256: Some(sha256),
            },
        );
        Ok(RegistryEntry {
            id: id.to_string(),
            version: manifest.build.version,
            distribution: RegistryDistribution {
                binary: Some(binary),
                npx: None,
                uvx: None,
                kiro: None,
            },
        })
    }

    async fn fetch_latest_docker_agent_entry(&self, id: &str) -> VibexResult<RegistryEntry> {
        let platform_key = current_platform_key()?;
        let (asset_name, cmd) = match platform_key {
            "darwin-aarch64" => ("docker-agent-darwin-arm64", "./docker-agent"),
            "darwin-x86_64" => ("docker-agent-darwin-amd64", "./docker-agent"),
            "linux-aarch64" => ("docker-agent-linux-arm64", "./docker-agent"),
            "linux-x86_64" => ("docker-agent-linux-amd64", "./docker-agent"),
            "windows-aarch64" => ("docker-agent-windows-arm64.exe", "./docker-agent.exe"),
            "windows-x86_64" => ("docker-agent-windows-amd64.exe", "./docker-agent.exe"),
            _ => {
                return Err(VibexError::capability(
                    "agent_cagent_platform_unsupported",
                    "Docker Agent is not available for this platform",
                ));
            }
        };
        let response = self
            .http_client()?
            .head(DOCKER_AGENT_LATEST_RELEASE_URL)
            .send()
            .await
            .map_err(|error| {
                VibexError::process(
                    "agent_cagent_release_lookup_failed",
                    "Docker Agent latest release lookup failed",
                )
                .with_diagnostic("error", error.to_string())
            })?;
        let tag = response
            .url()
            .path_segments()
            .and_then(|mut segments| segments.rfind(|part| !part.is_empty()))
            .ok_or_else(|| {
                VibexError::validation(
                    "agent_cagent_release_tag_missing",
                    "Docker Agent release tag could not be parsed",
                )
            })?
            .to_string();
        let version = tag.strip_prefix('v').unwrap_or(&tag).to_string();
        validate_npm_version(&version, "latest Docker Agent version")?;
        let archive =
            format!("https://github.com/docker/docker-agent/releases/download/{tag}/{asset_name}");
        validate_https_url(&archive, "Docker Agent binary")?;
        let mut binary = BTreeMap::new();
        binary.insert(
            platform_key.to_string(),
            RegistryBinaryTarget {
                archive,
                cmd: cmd.to_string(),
                args: vec!["serve".to_string(), "acp".to_string()],
                sha256: None,
            },
        );
        Ok(RegistryEntry {
            id: id.to_string(),
            version,
            distribution: RegistryDistribution {
                binary: Some(binary),
                npx: None,
                uvx: None,
                kiro: None,
            },
        })
    }

    async fn fetch_latest_jcode_entry(&self, id: &str) -> VibexResult<RegistryEntry> {
        let platform_key = current_platform_key()?;
        let (asset_name, cmd) = match platform_key {
            "darwin-aarch64" => ("jcode-macos-aarch64.tar.gz", "./jcode-macos-aarch64"),
            "darwin-x86_64" => ("jcode-macos-x86_64.tar.gz", "./jcode-macos-x86_64"),
            "linux-aarch64" => ("jcode-linux-aarch64.tar.gz", "./jcode-linux-aarch64"),
            "linux-x86_64" => ("jcode-linux-x86_64.tar.gz", "./jcode-linux-x86_64"),
            "windows-aarch64" => ("jcode-windows-aarch64.exe", "./jcode.exe"),
            "windows-x86_64" => ("jcode-windows-x86_64.exe", "./jcode.exe"),
            _ => {
                return Err(VibexError::capability(
                    "agent_jcode_platform_unsupported",
                    "Jcode is not available for this platform",
                ));
            }
        };
        let response = self
            .http_client()?
            .head(JCODE_LATEST_RELEASE_URL)
            .send()
            .await
            .map_err(|error| {
                VibexError::process(
                    "agent_jcode_release_lookup_failed",
                    "Jcode latest release lookup failed",
                )
                .with_diagnostic("error", error.to_string())
            })?;
        let tag = response
            .url()
            .path_segments()
            .and_then(|mut segments| segments.rfind(|part| !part.is_empty()))
            .ok_or_else(|| {
                VibexError::validation(
                    "agent_jcode_release_tag_missing",
                    "Jcode release tag could not be parsed",
                )
            })?
            .to_string();
        let version = tag.strip_prefix('v').unwrap_or(&tag).to_string();
        validate_npm_version(&version, "latest Jcode version")?;
        let archive =
            format!("https://github.com/1jehuang/jcode/releases/download/{tag}/{asset_name}");
        validate_https_url(&archive, "Jcode release archive")?;
        let sums_url =
            format!("https://github.com/1jehuang/jcode/releases/download/{tag}/SHA256SUMS");
        validate_https_url(&sums_url, "Jcode SHA256SUMS")?;
        let sums_bytes = self.fetch_limited(&sums_url, REGISTRY_MAX_BYTES).await?;
        let sums_text = std::str::from_utf8(&sums_bytes).map_err(|error| {
            VibexError::validation(
                "agent_jcode_checksums_invalid",
                "Jcode SHA256SUMS was not valid UTF-8",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        let sha256 = parse_sha256sums_for_asset(sums_text, asset_name)
            .ok_or_else(|| {
                VibexError::validation(
                    "agent_jcode_checksum_missing",
                    "Jcode SHA256SUMS did not list the selected release artifact",
                )
                .with_diagnostic("asset", asset_name)
            })
            .and_then(|digest| validate_sha256(&digest))?;
        let mut binary = BTreeMap::new();
        binary.insert(
            platform_key.to_string(),
            RegistryBinaryTarget {
                archive,
                cmd: cmd.to_string(),
                args: vec![
                    "--no-update".to_string(),
                    "--no-serverless".to_string(),
                    "acp".to_string(),
                ],
                sha256: Some(sha256),
            },
        );
        Ok(RegistryEntry {
            id: id.to_string(),
            version,
            distribution: RegistryDistribution {
                binary: Some(binary),
                npx: None,
                uvx: None,
                kiro: None,
            },
        })
    }

    async fn resolve_verified_npm_package(
        &self,
        package: &str,
        version: &str,
    ) -> VibexResult<VerifiedNpmPackage> {
        let metadata = self.fetch_npm_metadata(package, version).await?;
        let integrity = metadata.dist.integrity.as_deref().ok_or_else(|| {
            VibexError::validation(
                "agent_npm_integrity_missing",
                "npm package metadata has no integrity digest",
            )
            .with_diagnostic("package", package.to_string())
        })?;
        validate_npm_integrity(integrity)?;
        let tarball = validate_canonical_npm_tarball_source(
            metadata.dist.tarball.as_deref().ok_or_else(|| {
                VibexError::validation(
                    "agent_npm_tarball_missing",
                    "npm package metadata has no tarball source",
                )
                .with_diagnostic("package", package.to_string())
            })?,
            package,
            version,
        )?;
        let bin_path = select_npm_bin(&metadata, package)?;
        Ok(VerifiedNpmPackage {
            name: package.to_string(),
            version: version.to_string(),
            integrity: integrity.to_string(),
            tarball,
            bin_path,
        })
    }

    async fn fetch_limited(&self, url: &str, max_bytes: usize) -> VibexResult<Vec<u8>> {
        validate_https_url(url, "download")?;
        let response = self.http_client()?.get(url).send().await.map_err(|error| {
            VibexError::process("agent_download_failed", "Agent download request failed")
                .with_diagnostic("error", error.to_string())
        })?;
        if !response.status().is_success() {
            return Err(VibexError::process(
                "agent_download_status_failed",
                "Agent download server returned an error",
            )
            .with_diagnostic("status", response.status().as_u16().to_string()));
        }
        if response
            .content_length()
            .is_some_and(|length| length > max_bytes as u64)
        {
            return Err(VibexError::validation(
                "agent_download_too_large",
                "Agent download exceeded the allowed size",
            ));
        }
        let mut bytes = Vec::with_capacity(
            response
                .content_length()
                .and_then(|length| usize::try_from(length).ok())
                .unwrap_or_default()
                .min(max_bytes),
        );
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| {
                VibexError::process(
                    "agent_download_body_failed",
                    "Agent download body could not be read",
                )
                .with_diagnostic("error", error.to_string())
            })?;
            if bytes.len().saturating_add(chunk.len()) > max_bytes {
                return Err(VibexError::validation(
                    "agent_download_too_large",
                    "Agent download exceeded the allowed size",
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    async fn download_verified(
        &self,
        url: &str,
        expected_sha256: Option<&str>,
    ) -> VibexResult<PathBuf> {
        self.download_verified_with_progress(url, expected_sha256, None)
            .await
    }

    pub(super) async fn download_verified_with_progress(
        &self,
        url: &str,
        expected_sha256: Option<&str>,
        progress: Option<(
            &InstallProgressReporter,
            AgentManagedInstallStage,
            AgentManagedInstallActivity,
        )>,
    ) -> VibexResult<PathBuf> {
        validate_https_url(url, "Agent archive")?;
        if let Some((reporter, stage, activity)) = progress {
            reporter.set_download(stage, activity, 0, None, true);
        }
        let cache_dir = self.root.join("cache/downloads");
        fs::create_dir_all(&cache_dir).map_err(|error| {
            storage_error(
                "agent_download_cache_create_failed",
                "Agent download cache could not be created",
                error,
            )
        })?;
        let cache_key = expected_sha256
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("url-{}", distribution_fingerprint(&[url])));
        let _guard = self
            .acquire_operation(format!("shared:download:{cache_key}"))
            .await;
        let cached = cache_dir.join(cache_key);
        if cached.is_file()
            && expected_sha256
                .is_none_or(|expected| sha256_file(&cached).is_ok_and(|actual| actual == expected))
        {
            if let Some((reporter, stage, activity)) = progress {
                let len = fs::metadata(&cached).map(|meta| meta.len()).unwrap_or(0);
                reporter.set_download(stage, activity, len, (len > 0).then_some(len), true);
            }
            return Ok(cached);
        }
        if fs::symlink_metadata(&cached).is_ok() {
            remove_path(&cached).map_err(|error| error.with_diagnostic("cacheKind", "download"))?;
        }

        let response = self.http_client()?.get(url).send().await.map_err(|error| {
            VibexError::process("agent_download_failed", "Agent archive download failed")
                .with_diagnostic("error", error.to_string())
        })?;
        if !response.status().is_success() {
            return Err(VibexError::process(
                "agent_download_status_failed",
                "Agent archive server returned an error",
            )
            .with_diagnostic("status", response.status().as_u16().to_string()));
        }
        let total_bytes = response.content_length().filter(|&length| length > 0);
        if total_bytes.is_some_and(|length| length > DOWNLOAD_MAX_BYTES) {
            return Err(VibexError::validation(
                "agent_download_too_large",
                "Agent archive exceeded the allowed size",
            ));
        }
        if let Some((reporter, stage, activity)) = progress {
            reporter.set_download(stage, activity, 0, total_bytes, true);
        }
        let temp = cache_dir.join(format!(
            ".download-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let mut temp_guard = TempFileGuard::new(temp.clone());
        let mut file = tokio::fs::File::create(&temp).await.map_err(|error| {
            storage_error(
                "agent_download_temp_create_failed",
                "Agent download staging file could not be created",
                error,
            )
        })?;
        let mut stream = response.bytes_stream();
        let mut hasher = Sha256::new();
        let mut written = 0_u64;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| {
                VibexError::process(
                    "agent_download_body_failed",
                    "Agent archive body could not be read",
                )
                .with_diagnostic("error", error.to_string())
            })?;
            written = written.saturating_add(chunk.len() as u64);
            if written > DOWNLOAD_MAX_BYTES {
                let _ = tokio::fs::remove_file(&temp).await;
                return Err(VibexError::validation(
                    "agent_download_too_large",
                    "Agent archive exceeded the allowed size",
                ));
            }
            hasher.update(&chunk);
            file.write_all(&chunk).await.map_err(|error| {
                storage_error(
                    "agent_download_write_failed",
                    "Agent archive could not be cached",
                    error,
                )
            })?;
            if let Some((reporter, stage, activity)) = progress {
                reporter.set_download(stage, activity, written, total_bytes, false);
            }
        }
        if let Some((reporter, stage, activity)) = progress {
            reporter.set_download(
                stage,
                activity,
                written,
                total_bytes.or((written > 0).then_some(written)),
                true,
            );
        }
        file.flush().await.map_err(|error| {
            storage_error(
                "agent_download_flush_failed",
                "Agent archive cache could not be flushed",
                error,
            )
        })?;
        drop(file);
        let actual = format!("{:x}", hasher.finalize());
        if expected_sha256.is_some_and(|expected| actual != expected) {
            let _ = tokio::fs::remove_file(&temp).await;
            return Err(VibexError::validation(
                "agent_download_checksum_mismatch",
                "Agent archive SHA-256 did not match the Registry",
            )
            .with_diagnostic(
                "expectedSha256",
                expected_sha256.unwrap_or_default().to_string(),
            )
            .with_diagnostic("actualSha256", actual));
        }
        fs::rename(&temp, &cached).map_err(|error| {
            storage_error(
                "agent_download_publish_failed",
                "verified Agent archive could not be published to cache",
                error,
            )
        })?;
        temp_guard.disarm();
        Ok(cached)
    }

    async fn select_node_runtime(
        &self,
        minimum_version: &semver::Version,
        progress: Option<&InstallProgressReporter>,
    ) -> VibexResult<NodeRuntime> {
        if let Some(runtime) = self.select_external_node_runtime(minimum_version).await {
            return Ok(self.pin_external_node_runtime(runtime));
        }
        let _guard = self.acquire_operation("shared:runtime:node".into()).await;
        let runtime = self
            .ensure_managed_node_runtime(minimum_version, progress)
            .await?;
        validate_minimum_node_version(&runtime.version, minimum_version)?;
        Ok(runtime)
    }

    /// Points the external Node.js runtime at a stable entry inside the Vibex
    /// root and returns a runtime that launches through it.
    ///
    /// The resolved candidate usually lives in a shell-scoped directory (an
    /// `fnm`/`nvm` multishell path). Persisting that path into a Provider
    /// Profile made every restart look like a configuration change: the old
    /// path was gone, the Agent reported `unavailable`, and the repaired
    /// Profile invalidated every Session binding. The link keeps the durable
    /// command stable while the target behind it is refreshed on repair.
    fn pin_external_node_runtime(&self, runtime: NodeRuntime) -> NodeRuntime {
        let Some(link) = stable_external_node_link(&self.root, &runtime.node) else {
            return runtime;
        };
        NodeRuntime {
            node: link,
            ..runtime
        }
    }

    async fn select_external_node_runtime(
        &self,
        minimum_version: &semver::Version,
    ) -> Option<NodeRuntime> {
        select_valid_external_node_runtime(self.node_runtime_candidates(), minimum_version).await
    }

    fn node_runtime_candidates(&self) -> Vec<NodeRuntimeCandidate> {
        node_runtime_candidates(
            &self.node_runtime_options,
            resolve_system_binary("node"),
            resolve_system_binary("npm"),
        )
    }

    async fn ensure_managed_node_runtime(
        &self,
        minimum_version: &semver::Version,
        progress: Option<&InstallProgressReporter>,
    ) -> VibexResult<NodeRuntime> {
        let index_url = if minimum_version.major >= 24 {
            NODE_RELEASE_INDEX_V24_URL
        } else {
            NODE_RELEASE_INDEX_URL
        };
        let sums = self.fetch_limited(index_url, 512 * 1024).await?;
        let sums = std::str::from_utf8(&sums).map_err(|error| {
            VibexError::validation(
                "agent_node_checksums_invalid",
                "Node.js checksum index was not UTF-8",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        let suffix = node_archive_suffix()?;
        let (sha256, filename) = sums
            .lines()
            .filter_map(|line| line.split_once("  "))
            .find(|(_, filename)| filename.ends_with(suffix))
            .ok_or_else(|| {
                VibexError::capability(
                    "agent_node_platform_unsupported",
                    "Node.js does not publish a runtime for this platform",
                )
            })?;
        let sha256 = validate_sha256(sha256)?;
        let version = filename
            .strip_prefix("node-v")
            .and_then(|value| value.split_once('-').map(|(version, _)| version))
            .ok_or_else(|| {
                VibexError::validation(
                    "agent_node_release_invalid",
                    "Node.js release filename was invalid",
                )
            })?;
        validate_safe_segment(version, "Node.js version")?;
        let version = semver::Version::parse(version).map_err(|error| {
            VibexError::validation(
                "agent_node_release_version_invalid",
                "Node.js release version was invalid",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        let platform = current_platform_key()?;
        let target = self
            .root
            .join("runtimes/node")
            .join(version.to_string())
            .join(platform);
        if let Ok(runtime) = node_runtime_at(&target, version.clone()) {
            return Ok(runtime);
        }
        if fs::symlink_metadata(&target).is_ok() {
            remove_path(&target)
                .map_err(|error| error.with_diagnostic("cacheKind", "node-runtime"))?;
        }

        let url = format!("https://nodejs.org/dist/v{version}/{filename}");
        let archive = self
            .download_verified_with_progress(
                &url,
                Some(&sha256),
                progress.map(|reporter| {
                    (
                        reporter,
                        AgentManagedInstallStage::DownloadingPackage,
                        AgentManagedInstallActivity::DownloadingNodeRuntime,
                    )
                }),
            )
            .await?;
        if let Some(reporter) = progress {
            reporter.set_stage(
                AgentManagedInstallStage::DownloadingPackage,
                AgentManagedInstallActivity::ExtractingNodeRuntime,
            );
        }
        let staging_parent = self.root.join("runtimes/node/.staging");
        fs::create_dir_all(&staging_parent).map_err(|error| {
            storage_error(
                "agent_node_staging_create_failed",
                "Node.js staging directory could not be created",
                error,
            )
        })?;
        let staging = staging_parent.join(format!(
            "{}-{}-{}",
            version,
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&staging).map_err(|error| {
            storage_error(
                "agent_node_staging_create_failed",
                "Node.js staging directory could not be created",
                error,
            )
        })?;
        let mut staging_guard = StagingGuard::new(staging.clone());
        let archive_for_extract = archive.clone();
        let url_for_extract = url.clone();
        let staging_for_extract = staging.clone();
        let extract_progress = progress.map(|reporter| {
            reporter.extract_callback(
                AgentManagedInstallStage::DownloadingPackage,
                AgentManagedInstallActivity::ExtractingNodeRuntime,
            )
        });
        tokio::task::spawn_blocking(move || {
            extract_archive_with_progress(
                &archive_for_extract,
                &url_for_extract,
                &staging_for_extract,
                extract_progress,
            )
        })
        .await
        .map_err(|error| {
            VibexError::process(
                "agent_node_extract_join_failed",
                "Node.js extraction task failed",
            )
            .with_diagnostic("error", error.to_string())
        })??;
        let archive_root_name = strip_archive_suffix(filename);
        let archive_root = staging.join(archive_root_name);
        if !archive_root.is_dir() {
            return Err(VibexError::validation(
                "agent_node_archive_layout_invalid",
                "Node.js archive did not contain its expected root directory",
            ));
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                storage_error(
                    "agent_node_runtime_parent_failed",
                    "Node.js runtime directory could not be created",
                    error,
                )
            })?;
        }
        if !target.exists() {
            fs::rename(&archive_root, &target).map_err(|error| {
                storage_error(
                    "agent_node_publish_failed",
                    "verified Node.js runtime could not be published",
                    error,
                )
            })?;
        }
        staging_guard.disarm();
        let _ = fs::remove_dir_all(&staging);
        node_runtime_at(&target, version)
    }

    async fn select_uv_runtime_with_minimum(
        &self,
        minimum_version: &semver::Version,
        progress: Option<&InstallProgressReporter>,
    ) -> VibexResult<UvRuntime> {
        if let Some(runtime) = self.select_external_uv_runtime().await
            && &runtime.version >= minimum_version
        {
            return Ok(runtime);
        }
        let _guard = self.acquire_operation("shared:runtime:uv".into()).await;
        let runtime = self.ensure_managed_uv_runtime(progress).await?;
        if &runtime.version < minimum_version {
            return Err(VibexError::capability(
                "agent_uv_version_unsupported",
                "uv runtime is older than this Agent requires",
            )
            .with_diagnostic("detectedVersion", runtime.version.to_string())
            .with_diagnostic("minimumVersion", minimum_version.to_string()));
        }
        Ok(runtime)
    }

    async fn select_external_uv_runtime(&self) -> Option<UvRuntime> {
        select_valid_external_uv_runtime(self.uv_runtime_candidates()).await
    }

    fn uv_runtime_candidates(&self) -> Vec<UvRuntimeCandidate> {
        uv_runtime_candidates(&self.uv_runtime_options, resolve_system_binary("uv"))
    }

    async fn ensure_managed_uv_runtime(
        &self,
        progress: Option<&InstallProgressReporter>,
    ) -> VibexResult<UvRuntime> {
        let filename = uv_archive_filename()?;
        let checksum_url = format!("{UV_RELEASE_DOWNLOAD_BASE}/{filename}.sha256");
        let checksum = parse_uv_release_checksum(
            &self.fetch_limited(&checksum_url, 16 * 1024).await?,
            filename,
        )?;
        let archive_url = format!("{UV_RELEASE_DOWNLOAD_BASE}/{filename}");
        let archive = self
            .download_verified_with_progress(
                &archive_url,
                Some(&checksum),
                progress.map(|reporter| {
                    (
                        reporter,
                        AgentManagedInstallStage::DownloadingPackage,
                        AgentManagedInstallActivity::DownloadingUvRuntime,
                    )
                }),
            )
            .await?;
        if let Some(reporter) = progress {
            reporter.set_stage(
                AgentManagedInstallStage::DownloadingPackage,
                AgentManagedInstallActivity::ExtractingUvRuntime,
            );
        }
        let staging_parent = self.root.join("runtimes/uv/.staging");
        fs::create_dir_all(&staging_parent).map_err(|error| {
            storage_error(
                "agent_uv_staging_create_failed",
                "uv staging directory could not be created",
                error,
            )
        })?;
        let staging = staging_parent.join(format!(
            "{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&staging).map_err(|error| {
            storage_error(
                "agent_uv_staging_create_failed",
                "uv staging directory could not be created",
                error,
            )
        })?;
        let mut staging_guard = StagingGuard::new(staging.clone());
        let archive_for_extract = archive.clone();
        let archive_url_for_extract = archive_url.clone();
        let staging_for_extract = staging.clone();
        let extract_progress = progress.map(|reporter| {
            reporter.extract_callback(
                AgentManagedInstallStage::DownloadingPackage,
                AgentManagedInstallActivity::ExtractingUvRuntime,
            )
        });
        tokio::task::spawn_blocking(move || {
            extract_archive_with_progress(
                &archive_for_extract,
                &archive_url_for_extract,
                &staging_for_extract,
                extract_progress,
            )
        })
        .await
        .map_err(|error| {
            VibexError::process("agent_uv_extract_join_failed", "uv extraction task failed")
                .with_diagnostic("error", error.to_string())
        })??;

        let archive_root = staging.join(strip_archive_suffix(filename));
        if !archive_root.is_dir() {
            return Err(VibexError::validation(
                "agent_uv_archive_layout_invalid",
                "uv archive did not contain its expected root directory",
            ));
        }
        let staging_runtime = validate_uv_runtime_candidate(UvRuntimeCandidate {
            source: UvRuntimeSource::Managed,
            uv: uv_binary_at(&archive_root),
        })
        .await?;
        let target = self
            .root
            .join("runtimes/uv")
            .join(staging_runtime.version.to_string())
            .join(current_platform_key()?);
        if let Ok(runtime) = validate_uv_runtime_candidate(UvRuntimeCandidate {
            source: UvRuntimeSource::Managed,
            uv: uv_binary_at(&target),
        })
        .await
        {
            return Ok(runtime);
        }
        if fs::symlink_metadata(&target).is_ok() {
            remove_path(&target)
                .map_err(|error| error.with_diagnostic("cacheKind", "uv-runtime"))?;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                storage_error(
                    "agent_uv_runtime_parent_failed",
                    "uv runtime directory could not be created",
                    error,
                )
            })?;
        }
        fs::rename(&archive_root, &target).map_err(|error| {
            storage_error(
                "agent_uv_publish_failed",
                "verified uv runtime could not be published",
                error,
            )
        })?;
        staging_guard.disarm();
        let _ = fs::remove_dir_all(&staging);
        validate_uv_runtime_candidate(UvRuntimeCandidate {
            source: UvRuntimeSource::Managed,
            uv: uv_binary_at(&target),
        })
        .await
    }

    fn open_connection(&self) -> VibexResult<PooledDbConnection> {
        self.db_pool.open_migrated()
    }

    fn read_record(
        &self,
        agent_id: &AgentId,
    ) -> VibexResult<Option<AgentManagedInstallationRecord>> {
        let conn = self.open_connection()?;
        AgentManagedInstallationRepository::get(&conn, agent_id)
    }

    fn write_record(&self, record: &AgentManagedInstallationRecord) -> VibexResult<()> {
        let conn = self.open_connection()?;
        AgentManagedInstallationRepository::upsert(&conn, record)
    }

    fn recover_interrupted_operations(&self) -> VibexResult<()> {
        let conn = self.open_connection()?;
        for mut record in AgentManagedInstallationRepository::list(&conn)? {
            if !matches!(
                record.state.status,
                AgentManagedInstallStatus::Installing
                    | AgentManagedInstallStatus::Upgrading
                    | AgentManagedInstallStatus::Uninstalling
            ) {
                continue;
            }
            record.state.status = if installation_files_are_usable(&record)
                && record.state.installed_version.is_some()
            {
                AgentManagedInstallStatus::Installed
            } else {
                AgentManagedInstallStatus::Failed
            };
            record.state.last_error_code = Some("agent_install_interrupted".to_string());
            record.state.last_error_message =
                Some("The previous managed Agent operation was interrupted".to_string());
            record.state.updated_at_ms = Some(unix_timestamp_ms());
            record.updated_at_ms = record.state.updated_at_ms.unwrap_or(record.updated_at_ms);
            AgentManagedInstallationRepository::upsert(&conn, &record)?;
        }
        Ok(())
    }

    fn agent_root(&self, agent_id: &AgentId) -> VibexResult<PathBuf> {
        validate_safe_segment(agent_id.as_str(), "Agent id")?;
        Ok(self.root.join("agents").join(agent_id.as_str()))
    }

    fn version_root(
        &self,
        agent_id: &AgentId,
        version: &str,
        fingerprint: &str,
    ) -> VibexResult<PathBuf> {
        validate_safe_segment(version, "Agent version")?;
        Ok(self
            .agent_root(agent_id)?
            .join(format!("{version}-{}", &fingerprint[..12])))
    }

    fn create_staging(&self, agent_id: &AgentId) -> VibexResult<PathBuf> {
        let agent_root = self.agent_root(agent_id)?;
        fs::create_dir_all(&agent_root).map_err(|error| {
            storage_error(
                "agent_install_directory_create_failed",
                "managed Agent directory could not be created",
                error,
            )
        })?;
        let staging = agent_root.join(format!(
            ".staging-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&staging).map_err(|error| {
            storage_error(
                "agent_install_staging_create_failed",
                "managed Agent staging directory could not be created",
                error,
            )
        })?;
        Ok(staging)
    }

    fn prune_old_versions(
        &self,
        agent_id: &AgentId,
        current: &Path,
        previous: Option<&str>,
    ) -> VibexResult<()> {
        let root = self.agent_root(agent_id)?;
        let mut keep = HashSet::from([current.to_path_buf()]);
        if let Some(previous) = previous {
            let previous = PathBuf::from(previous);
            if previous.starts_with(&root) {
                keep.insert(previous);
            }
        }
        let entries = match fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(storage_error(
                    "agent_install_cache_list_failed",
                    "managed Agent cache could not be listed",
                    error,
                ));
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if keep.contains(&path)
                || entry.file_name().to_string_lossy().starts_with(".staging-")
                || !entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false)
            {
                continue;
            }
            fs::remove_dir_all(&path).map_err(|error| {
                storage_error(
                    "agent_install_cache_prune_failed",
                    "old managed Agent version could not be removed",
                    error,
                )
            })?;
        }
        Ok(())
    }
}

fn node_runtime_candidates(
    options: &AgentNodeRuntimeOptions,
    system_node: Option<PathBuf>,
    system_npm: Option<PathBuf>,
) -> Vec<NodeRuntimeCandidate> {
    let mut candidates = Vec::new();

    if options.node_path.is_some() || options.npm_path.is_some() {
        let node = options.node_path.clone().or_else(|| system_node.clone());
        let npm = options
            .npm_path
            .clone()
            .or_else(|| node.as_deref().and_then(adjacent_npm_binary))
            .or_else(|| system_npm.clone());
        if let (Some(node), Some(npm)) = (node, npm) {
            candidates.push(NodeRuntimeCandidate {
                source: NodeRuntimeSource::Explicit,
                node,
                npm,
            });
        }
    }

    if let (Some(node), Some(npm)) = (system_node, system_npm) {
        candidates.push(NodeRuntimeCandidate {
            source: NodeRuntimeSource::System,
            node,
            npm,
        });
    }
    candidates
}

fn uv_runtime_candidates(
    options: &AgentUvRuntimeOptions,
    system_uv: Option<PathBuf>,
) -> Vec<UvRuntimeCandidate> {
    let mut candidates = Vec::new();
    if let Some(uv) = options.uv_path.clone() {
        candidates.push(UvRuntimeCandidate {
            source: UvRuntimeSource::Explicit,
            uv,
        });
    }
    if let Some(uv) = system_uv {
        candidates.push(UvRuntimeCandidate {
            source: UvRuntimeSource::System,
            uv,
        });
    }
    candidates
}

fn write_isolated_npm_configs(staging: &Path) -> VibexResult<IsolatedNpmConfigs> {
    // npm rejects loading one file as both its user and global configuration.
    let configs = IsolatedNpmConfigs {
        user: staging.join("npm-user-config"),
        global: staging.join("npm-global-config"),
    };
    write_private_file(&configs.user, b"")?;
    write_private_file(&configs.global, b"")?;
    Ok(configs)
}

async fn select_valid_external_node_runtime(
    candidates: Vec<NodeRuntimeCandidate>,
    minimum_version: &semver::Version,
) -> Option<NodeRuntime> {
    for candidate in candidates {
        match validate_node_runtime_candidate(candidate.clone(), minimum_version).await {
            Ok(runtime) => return Some(runtime),
            Err(error) => tracing::warn!(
                target: "vibex_desktop",
                node_source = candidate.source.as_str(),
                error_code = %error.code,
                "ACP Agent Node.js candidate was rejected"
            ),
        }
    }
    None
}

async fn select_valid_external_uv_runtime(
    candidates: Vec<UvRuntimeCandidate>,
) -> Option<UvRuntime> {
    for candidate in candidates {
        match validate_uv_runtime_candidate(candidate.clone()).await {
            Ok(runtime) => return Some(runtime),
            Err(error) => tracing::warn!(
                target: "vibex_desktop",
                uv_source = candidate.source.as_str(),
                error_code = %error.code,
                "ACP Agent uv candidate was rejected"
            ),
        }
    }
    None
}

#[derive(Debug)]
struct InstalledAgent {
    kind: AgentManagedDistributionKind,
    root: PathBuf,
    command: AgentCommandConfig,
}

#[derive(Debug, Clone, Deserialize)]
struct RegistryIndex {
    agents: Vec<RegistryEntry>,
}

impl RegistryIndex {
    fn require_agent(&self, registry_id: &str) -> VibexResult<&RegistryEntry> {
        self.agents
            .iter()
            .find(|entry| entry.id == registry_id)
            .ok_or_else(|| {
                VibexError::capability(
                    "agent_registry_entry_missing",
                    "Agent is not available in the ACP Registry",
                )
                .with_diagnostic("registryAgentId", registry_id.to_string())
            })
    }
}

#[derive(Debug, Clone, Deserialize)]
struct RegistryEntry {
    id: String,
    version: String,
    distribution: RegistryDistribution,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ManagedCliAgent {
    Codewhale,
    DeepAgents,
    DeepSeekHarness,
    Zcode,
    Hermes,
    Jcode,
    Kiro,
    KimiCode,
    Trae,
    QoderCn,
    Omp,
    OpenHands,
    FastAgent,
    DockerAgent,
    OpenClaw,
    CommandCode,
    AutoDev,
    Crush,
}

impl ManagedCliAgent {
    fn for_agent(agent_id: &AgentId) -> Option<Self> {
        match agent_id.as_str() {
            "codewhale" => Some(Self::Codewhale),
            "deepagents" => Some(Self::DeepAgents),
            "deepseek-harness" => Some(Self::DeepSeekHarness),
            "zcode" => Some(Self::Zcode),
            "hermes" => Some(Self::Hermes),
            "jcode" => Some(Self::Jcode),
            "kiro" => Some(Self::Kiro),
            "kimi" => Some(Self::KimiCode),
            "trae" => Some(Self::Trae),
            "qoder-cn" => Some(Self::QoderCn),
            "omp" => Some(Self::Omp),
            "openhands" => Some(Self::OpenHands),
            "fast-agent" => Some(Self::FastAgent),
            "cagent" => Some(Self::DockerAgent),
            "openclaw" => Some(Self::OpenClaw),
            "command-code" => Some(Self::CommandCode),
            "autodev" => Some(Self::AutoDev),
            "crush" => Some(Self::Crush),
            _ => None,
        }
    }

    fn registry_id(self) -> &'static str {
        match self {
            Self::Codewhale => "codewhale",
            Self::DeepAgents => "deepagents",
            Self::DeepSeekHarness => "deepseek-harness-acp",
            Self::Zcode => "zcode-acp-server",
            Self::Hermes => "hermes",
            Self::Jcode => "jcode",
            Self::Kiro => "kiro",
            Self::KimiCode => "kimi",
            Self::Trae => "trae",
            Self::QoderCn => "qoder-cn",
            Self::Omp => "omp",
            Self::OpenHands => "openhands",
            Self::FastAgent => "fast-agent",
            Self::DockerAgent => "cagent",
            Self::OpenClaw => "openclaw",
            Self::CommandCode => "command-code",
            Self::AutoDev => "autodev",
            Self::Crush => "crush",
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
struct RegistryDistribution {
    binary: Option<BTreeMap<String, RegistryBinaryTarget>>,
    npx: Option<RegistryNpxDistribution>,
    uvx: Option<RegistryUvxDistribution>,
    #[serde(skip)]
    kiro: Option<RegistryKiroDistribution>,
}

#[derive(Debug, Clone, Deserialize)]
struct RegistryBinaryTarget {
    archive: String,
    cmd: String,
    #[serde(default)]
    args: Vec<String>,
    sha256: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct RegistryNpxDistribution {
    package: String,
    #[serde(default)]
    args: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct RegistryUvxDistribution {
    package: String,
    #[serde(default)]
    args: Vec<String>,
}

#[derive(Debug, Clone)]
struct RegistryKiroDistribution {
    archive: String,
    sha256: String,
    cli_path: Option<String>,
    file_type: String,
    version: String,
}

#[derive(Debug, Clone)]
enum ResolvedDistribution {
    Binary(RegistryBinaryTarget),
    Npm(RegistryNpxDistribution),
    Uvx(RegistryUvxDistribution),
    Kiro(RegistryKiroDistribution),
}

impl ResolvedDistribution {
    fn kind(&self) -> AgentManagedDistributionKind {
        match self {
            Self::Binary(_) => AgentManagedDistributionKind::Binary,
            Self::Npm(_) => AgentManagedDistributionKind::Npm,
            Self::Uvx(_) => AgentManagedDistributionKind::Uvx,
            Self::Kiro(_) => AgentManagedDistributionKind::Binary,
        }
    }
}

#[derive(Debug, Deserialize)]
struct NpmPackageMetadata {
    name: String,
    version: String,
    dist: NpmDist,
    bin: Option<NpmBin>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KiroReleaseManifest {
    version: String,
    packages: Vec<KiroReleasePackage>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KiroReleasePackage {
    os: String,
    architecture: String,
    variant: String,
    file_type: String,
    download: String,
    sha256: String,
    #[serde(default)]
    cli_path: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PypiPackageMetadata {
    info: PypiPackageInfo,
}

#[derive(Debug, Deserialize)]
struct PypiPackageInfo {
    version: String,
}

#[derive(Debug, Deserialize)]
struct TraeReleaseManifest {
    version: String,
    artifacts: Vec<TraeReleaseArtifact>,
}

#[derive(Debug, Deserialize)]
struct TraeReleaseArtifact {
    platform: String,
    url: String,
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct OmpReleaseManifest {
    build: OmpReleaseBuild,
    file: OmpReleaseFile,
    download: String,
}

#[derive(Debug, Deserialize)]
struct OmpReleaseBuild {
    version: String,
}

#[derive(Debug, Deserialize)]
struct OmpReleaseFile {
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct NpmDist {
    integrity: Option<String>,
    tarball: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum NpmBin {
    Single(String),
    Multiple(BTreeMap<String, String>),
}

#[derive(Debug)]
struct VerifiedNpmPackage {
    name: String,
    version: String,
    integrity: String,
    tarball: String,
    bin_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct VerifiedUvxPackage {
    name: String,
    extras: Vec<String>,
    version: String,
}

impl VerifiedUvxPackage {
    fn exact_spec(&self) -> String {
        let extras = (!self.extras.is_empty()).then(|| format!("[{}]", self.extras.join(",")));
        format!(
            "{}{}=={}",
            self.name,
            extras.as_deref().unwrap_or_default(),
            self.version
        )
    }
}

#[derive(Debug, Deserialize)]
struct InstalledUvxPackage {
    version: String,
    scripts: Vec<String>,
}

impl VerifiedNpmPackage {
    fn exact_spec(&self) -> String {
        format!("{}@{}", self.name, self.version)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstallManifest {
    registry_agent_id: String,
    version: String,
    fingerprint: String,
    #[serde(default)]
    runtime_version: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    runtime_dependencies: BTreeMap<String, String>,
    distribution_kind: AgentManagedDistributionKind,
    launch: ManifestLaunch,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ManifestLaunch {
    Binary {
        command: String,
        args: Vec<String>,
    },
    Node {
        node: String,
        script: String,
        args: Vec<String>,
    },
    Python {
        python: String,
        script: String,
        args: Vec<String>,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegistryCacheMetadata {
    fetched_at_ms: i64,
}

#[derive(Debug, PartialEq, Eq)]
struct IsolatedNpmConfigs {
    user: PathBuf,
    global: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeRuntimeSource {
    Explicit,
    System,
    Managed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UvRuntimeSource {
    Explicit,
    System,
    Managed,
}

impl UvRuntimeSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Explicit => "explicit",
            Self::System => "system",
            Self::Managed => "managed",
        }
    }
}

impl NodeRuntimeSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Explicit => "explicit",
            Self::System => "system",
            Self::Managed => "managed",
        }
    }
}

#[derive(Debug, Clone)]
enum NpmLauncher {
    NodeScript(PathBuf),
    Executable(PathBuf),
}

#[derive(Debug, Clone)]
struct NodeRuntime {
    node: PathBuf,
    npm: NpmLauncher,
    version: semver::Version,
    source: NodeRuntimeSource,
}

impl NodeRuntime {
    fn npm_command(&self) -> Command {
        let mut command = match &self.npm {
            NpmLauncher::NodeScript(script) => {
                let mut command = Command::new(&self.node);
                command.arg(script);
                command
            }
            NpmLauncher::Executable(executable) => Command::new(executable),
        };
        prepend_node_to_path(&mut command, &self.node);
        command
    }

    fn fingerprint_identity(&self) -> String {
        // The npm launcher is only used while installing and lives wherever
        // the host shell put it, so its path must not decide whether a managed
        // installation is still current. `node` is the stable entry point.
        format!(
            "{}\0{}\0{}",
            self.source.as_str(),
            self.version,
            self.node.to_string_lossy()
        )
    }
}

#[derive(Debug, Clone)]
struct NodeRuntimeCandidate {
    source: NodeRuntimeSource,
    node: PathBuf,
    npm: PathBuf,
}

#[derive(Debug, Clone)]
struct UvRuntime {
    uv: PathBuf,
    version: semver::Version,
    source: UvRuntimeSource,
}

impl UvRuntime {
    fn command(&self) -> Command {
        Command::new(&self.uv)
    }

    fn fingerprint_identity(&self) -> String {
        format!(
            "{}\0{}\0{}",
            self.source.as_str(),
            self.version,
            self.uv.to_string_lossy()
        )
    }
}

#[derive(Debug, Clone)]
struct UvRuntimeCandidate {
    source: UvRuntimeSource,
    uv: PathBuf,
}

struct StagingGuard {
    path: PathBuf,
    active: bool,
}

struct TempFileGuard {
    path: PathBuf,
    active: bool,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, active: true }
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl StagingGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, active: true }
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn require_registry_id(agent_id: &AgentId) -> VibexResult<&'static str> {
    acp_registry_agent_id(agent_id).ok_or_else(|| {
        VibexError::capability(
            "agent_managed_install_unavailable",
            "This Agent uses an externally installed CLI",
        )
        .with_diagnostic("agentId", agent_id.as_str().to_string())
    })
}

pub(crate) fn agent_requires_node_24(agent_id: &AgentId) -> bool {
    minimum_node_version(agent_id).major >= 24
}

fn minimum_node_version(agent_id: &AgentId) -> semver::Version {
    match agent_id.as_str() {
        "dirac" => DIRAC_MINIMUM_NODE_VERSION,
        "glm-acp-agent" => GLM_MINIMUM_NODE_VERSION,
        "nova" => NOVA_MINIMUM_NODE_VERSION,
        "deepseek-harness" => DEEPSEEK_HARNESS_MINIMUM_NODE_VERSION,
        "bob" => BOB_MINIMUM_NODE_VERSION,
        "auggie" => AUGGIE_MINIMUM_NODE_VERSION,
        "pi" => PI_MINIMUM_NODE_VERSION,
        "minimax-code" => MINIMAX_MINIMUM_NODE_VERSION,
        "kimi" => KIMI_MINIMUM_NODE_VERSION,
        "openclaw" => OPENCLAW_MINIMUM_NODE_VERSION,
        "zcode" => ZCODE_MINIMUM_NODE_VERSION,
        _ => MINIMUM_NODE_VERSION,
    }
}

fn minimum_uv_version(agent_id: &AgentId) -> semver::Version {
    match agent_id.as_str() {
        "fast-agent" => FAST_AGENT_MINIMUM_UV_VERSION,
        _ => MINIMUM_UV_VERSION,
    }
}

fn latest_npm_companion(agent_id: &AgentId) -> Option<&'static str> {
    match agent_id.as_str() {
        "amp-acp" => Some(AMP_CLI_PACKAGE),
        "pi" => Some(PI_CODING_AGENT_PACKAGE),
        _ => None,
    }
}

fn managed_uvx_entry_point(agent_id: &AgentId) -> Option<&'static str> {
    match agent_id.as_str() {
        "hermes" => Some("hermes"),
        "openhands" => Some("openhands"),
        _ => None,
    }
}

fn managed_uvx_runtime_dependencies(agent_id: &AgentId) -> Vec<VerifiedUvxPackage> {
    match agent_id.as_str() {
        "minion-code" => vec![VerifiedUvxPackage {
            name: MINION_ACP_RUNTIME_PACKAGE.to_string(),
            extras: Vec::new(),
            version: MINION_ACP_RUNTIME_VERSION.to_string(),
        }],
        "openhands" => vec![VerifiedUvxPackage {
            name: OPENHANDS_AUTHLIB_PACKAGE.to_string(),
            extras: Vec::new(),
            version: OPENHANDS_AUTHLIB_VERSION.to_string(),
        }],
        _ => Vec::new(),
    }
}

fn managed_uvx_allows_prereleases(_agent_id: &AgentId) -> bool {
    false
}

fn npm_companion_command(agent_id: &AgentId) -> Option<&'static str> {
    match agent_id.as_str() {
        "amp-acp" => Some("amp"),
        "deepseek-harness" => Some("dsh"),
        "pi" => Some(PI_COMMAND_NAME),
        _ => None,
    }
}

fn npm_companion_environment(agent_id: &AgentId) -> Option<&'static str> {
    match agent_id.as_str() {
        "amp-acp" => Some("AMP_CLI_PATH"),
        "pi" => Some("PI_ACP_PI_COMMAND"),
        // DeepSeek Harness deliberately has no companion environment entry:
        // 0.4.38 makes an explicit `DSH_PATH` a semver-gated override that is
        // refused instead of falling back to the Adapter's bundled runtime, and
        // 0.4.39 turned that gate into an `engines.dsh` minimum floor, so a
        // managed launch must leave it unset.
        _ => None,
    }
}

fn managed_npm_companion_for_registry_id(registry_agent_id: &str) -> Option<&'static str> {
    match registry_agent_id {
        "amp-acp" => Some("amp"),
        "pi-acp" => Some(PI_COMMAND_NAME),
        _ => None,
    }
}

/// Which Adapter version an install request targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ManagedInstallTarget {
    /// Whatever the Agent's own release channel currently publishes.
    Latest,
    /// The version Vibex verified and pinned in its catalog.
    ///
    /// This is the only target allowed to move an installation backwards. The
    /// pin is Vibex's own compatibility statement, so a user asking for it is
    /// not the stale-candidate case `reject_semver_downgrade` guards against.
    Verified,
}

/// Rewrites a resolved entry to the exact version an install request targets.
///
/// The distribution's exact spec and `entry.version` are read by the parser,
/// the install fingerprint, and the version the record reports, so they move
/// together or not at all. Whether the Agent's distribution can be installed
/// at a specific version at all is decided after resolution, where the
/// platform's distribution is known.
fn pin_entry_to_target(
    agent_id: &AgentId,
    mut entry: RegistryEntry,
    target: ManagedInstallTarget,
) -> VibexResult<RegistryEntry> {
    if target == ManagedInstallTarget::Latest {
        return Ok(entry);
    }
    let verified = acp_agent_verified_version(agent_id.as_str()).ok_or_else(|| {
        VibexError::capability(
            "agent_verified_version_unavailable",
            "Agent has no Vibex-verified Adapter version to roll back to",
        )
        .with_diagnostic("agentId", agent_id.as_str().to_string())
    })?;
    if entry.version != verified {
        // Binary archive URLs hardcode the registry's latest release and
        // cannot be repinned to an older verified version. When the entry also
        // publishes an exact npm/uvx spec (such as `claude-acp`), drop the
        // mismatched binary archive so installation uses the exact verified
        // package instead.
        if entry.distribution.npx.is_none() && entry.distribution.uvx.is_none() {
            return Err(VibexError::capability(
                "agent_verified_version_unavailable",
                "Agent distribution cannot install an exact Vibex-verified Adapter version",
            )
            .with_diagnostic("agentId", agent_id.as_str().to_string())
            .with_diagnostic("verifiedVersion", verified.to_string()));
        }
        entry.distribution.binary = None;
    }
    if let Some(npx) = entry.distribution.npx.as_mut() {
        npx.package = repin_npm_spec(&npx.package, verified);
    }
    if let Some(uvx) = entry.distribution.uvx.as_mut() {
        uvx.package = repin_uvx_spec(&uvx.package, verified);
    }
    entry.version = verified.to_string();
    Ok(entry)
}

/// Replaces the version of an exact npm spec, keeping the package identity.
/// `rsplit_once('@')` leaves a leading scope `@` alone.
fn repin_npm_spec(spec: &str, version: &str) -> String {
    let package = spec.rsplit_once('@').map_or(spec, |(package, _)| package);
    format!("{package}@{version}")
}

/// Replaces the version of an exact uvx spec, keeping both the package
/// identity and whichever separator the Registry used. Hermes carries an
/// extras suffix (`hermes-cli[acp]==0.19.0`) that must survive the rewrite.
fn repin_uvx_spec(spec: &str, version: &str) -> String {
    if let Some((package, _)) = spec.rsplit_once("==") {
        return format!("{package}=={version}");
    }
    if let Some((package, _)) = spec.rsplit_once('@') {
        return format!("{package}@{version}");
    }
    format!("{spec}=={version}")
}

fn resolve_distribution(entry: &RegistryEntry) -> VibexResult<ResolvedDistribution> {
    if let Some(kiro) = entry.distribution.kiro.clone() {
        return Ok(ResolvedDistribution::Kiro(kiro));
    }
    if let Some(targets) = entry.distribution.binary.as_ref()
        && let Some(target) = targets.get(current_platform_key()?)
    {
        return Ok(ResolvedDistribution::Binary(target.clone()));
    }
    if let Some(npx) = entry.distribution.npx.clone() {
        return Ok(ResolvedDistribution::Npm(npx));
    }
    if let Some(uvx) = entry.distribution.uvx.clone() {
        return Ok(ResolvedDistribution::Uvx(uvx));
    }
    Err(VibexError::capability(
        "agent_managed_distribution_unavailable",
        "No verified Agent distribution is available for this platform",
    )
    .with_diagnostic("registryAgentId", entry.id.clone()))
}

fn parse_registry(bytes: &[u8]) -> VibexResult<RegistryIndex> {
    let registry: RegistryIndex = serde_json::from_slice(bytes).map_err(|error| {
        VibexError::validation(
            "agent_registry_invalid",
            "ACP Registry response was invalid",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let mut ids = HashSet::new();
    for entry in &registry.agents {
        validate_safe_segment(&entry.id, "Registry Agent id")?;
        validate_safe_segment(&entry.version, "Registry Agent version")?;
        if !ids.insert(entry.id.as_str()) {
            return Err(VibexError::validation(
                "agent_registry_duplicate_id",
                "ACP Registry contains a duplicate Agent id",
            ));
        }
    }
    Ok(registry)
}

fn effective_host_arch() -> &'static str {
    resolve_host_arch(
        std::env::consts::OS,
        std::env::consts::ARCH,
        is_macos_rosetta_translated(),
    )
}

fn resolve_host_arch(
    os: &str,
    compile_arch: &'static str,
    rosetta_translated: bool,
) -> &'static str {
    if os == "macos" && compile_arch == "x86_64" && rosetta_translated {
        "aarch64"
    } else {
        compile_arch
    }
}

#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
fn is_macos_rosetta_translated() -> bool {
    let mut translated: i32 = 0;
    let mut size = std::mem::size_of::<i32>();
    // SAFETY: `sysctlbyname` writes at most `size` bytes into `translated`
    // and updates `size` with the number of bytes written.
    let status = unsafe {
        libc::sysctlbyname(
            c"sysctl.proc_translated".as_ptr(),
            (&mut translated as *mut i32).cast::<libc::c_void>(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    status == 0 && translated == 1
}

#[cfg(not(all(target_os = "macos", target_arch = "x86_64")))]
fn is_macos_rosetta_translated() -> bool {
    false
}

fn current_platform_key() -> VibexResult<&'static str> {
    platform_key_for(std::env::consts::OS, effective_host_arch())
}

fn platform_key_for(os: &str, arch: &str) -> VibexResult<&'static str> {
    match (os, arch) {
        ("linux", "x86_64") => Ok("linux-x86_64"),
        ("linux", "aarch64") => Ok("linux-aarch64"),
        ("macos", "x86_64") => Ok("darwin-x86_64"),
        ("macos", "aarch64") => Ok("darwin-aarch64"),
        ("windows", "x86_64") => Ok("windows-x86_64"),
        ("windows", "aarch64") => Ok("windows-aarch64"),
        _ => Err(VibexError::capability(
            "agent_managed_platform_unsupported",
            "managed Agent installation is unavailable on this platform",
        )),
    }
}

fn node_archive_suffix() -> VibexResult<&'static str> {
    node_archive_suffix_for(std::env::consts::OS, effective_host_arch())
}

fn node_archive_suffix_for(os: &str, arch: &str) -> VibexResult<&'static str> {
    match (os, arch) {
        ("linux", "x86_64") => Ok("-linux-x64.tar.gz"),
        ("linux", "aarch64") => Ok("-linux-arm64.tar.gz"),
        ("macos", "x86_64") => Ok("-darwin-x64.tar.gz"),
        ("macos", "aarch64") => Ok("-darwin-arm64.tar.gz"),
        ("windows", "x86_64") => Ok("-win-x64.zip"),
        ("windows", "aarch64") => Ok("-win-arm64.zip"),
        _ => Err(VibexError::capability(
            "agent_node_platform_unsupported",
            "managed Node.js is unavailable on this platform",
        )),
    }
}

fn uv_archive_filename() -> VibexResult<&'static str> {
    uv_archive_filename_for(std::env::consts::OS, effective_host_arch())
}

fn uv_archive_filename_for(os: &str, arch: &str) -> VibexResult<&'static str> {
    match (os, arch) {
        ("linux", "x86_64") => Ok("uv-x86_64-unknown-linux-gnu.tar.gz"),
        ("linux", "aarch64") => Ok("uv-aarch64-unknown-linux-gnu.tar.gz"),
        ("macos", "x86_64") => Ok("uv-x86_64-apple-darwin.tar.gz"),
        ("macos", "aarch64") => Ok("uv-aarch64-apple-darwin.tar.gz"),
        ("windows", "x86_64") => Ok("uv-x86_64-pc-windows-msvc.zip"),
        ("windows", "aarch64") => Ok("uv-aarch64-pc-windows-msvc.zip"),
        _ => Err(VibexError::capability(
            "agent_uv_platform_unsupported",
            "managed uv is unavailable on this platform",
        )),
    }
}

fn node_runtime_at(root: &Path, version: semver::Version) -> VibexResult<NodeRuntime> {
    #[cfg(windows)]
    let node = root.join("node.exe");
    #[cfg(not(windows))]
    let node = root.join("bin/node");
    #[cfg(windows)]
    let npm_cli = root.join("node_modules/npm/bin/npm-cli.js");
    #[cfg(not(windows))]
    let npm_cli = root.join("lib/node_modules/npm/bin/npm-cli.js");
    if !node.is_file() || !npm_cli.is_file() {
        return Err(VibexError::validation(
            "agent_node_runtime_invalid",
            "managed Node.js runtime is incomplete",
        ));
    }
    Ok(NodeRuntime {
        node,
        npm: NpmLauncher::NodeScript(npm_cli),
        version,
        source: NodeRuntimeSource::Managed,
    })
}

fn uv_binary_at(root: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        root.join("uv.exe")
    }
    #[cfg(not(windows))]
    {
        root.join("uv")
    }
}

/// Stable entry point for an externally provided Node.js runtime.
///
/// The resolved candidate usually sits in a shell-scoped directory (`fnm`
/// multishells, `nvm` version dirs) that disappears with the shell that
/// created it. Persisting that path into a Provider Profile made every restart
/// look like a configuration change, so the profile command is pinned to this
/// link instead and only the link target is refreshed on repair.
///
/// Returns `None` when the link cannot be created (for example a Windows host
/// without symlink privileges). Callers then keep the resolved path and behave
/// exactly as before.
fn stable_external_node_link(root: &Path, node: &Path) -> Option<PathBuf> {
    if node.as_os_str().is_empty() || !node.is_file() {
        return None;
    }
    let directory = root.join("runtimes/node/external");
    #[cfg(windows)]
    let link = directory.join("node.exe");
    #[cfg(not(windows))]
    let link = directory.join("bin/node");
    if node == link {
        return link.is_file().then_some(link);
    }
    fs::create_dir_all(link.parent()?).ok()?;
    if !fs::read_link(&link).is_ok_and(|target| target == node) {
        let _ = fs::remove_file(&link);
        symlink_file(node, &link).ok()?;
    }
    link.is_file().then_some(link)
}

#[cfg(unix)]
fn symlink_file(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn symlink_file(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_file(target, link)
}

fn uv_venv_python(venv: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        venv.join("Scripts/python.exe")
    }
    #[cfg(not(windows))]
    {
        venv.join("bin/python")
    }
}

fn nonempty_environment_path(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn resolve_system_binary(command: &str) -> Option<PathBuf> {
    vibex_config_switch::resolve_binary_path(command).map(PathBuf::from)
}

fn adjacent_npm_binary(node: &Path) -> Option<PathBuf> {
    let parent = node.parent()?;
    #[cfg(windows)]
    let names = ["npm.cmd", "npm.exe", "npm"];
    #[cfg(not(windows))]
    let names = ["npm"];
    names
        .into_iter()
        .map(|name| parent.join(name))
        .find(|candidate| candidate.is_file())
}

async fn validate_node_runtime_candidate(
    candidate: NodeRuntimeCandidate,
    minimum_version: &semver::Version,
) -> VibexResult<NodeRuntime> {
    if !candidate.node.is_file() {
        return Err(VibexError::validation(
            "agent_node_binary_missing",
            "Node.js candidate does not point to a file",
        ));
    }
    if !candidate.npm.is_file() {
        return Err(VibexError::validation(
            "agent_npm_binary_missing",
            "npm candidate does not point to a file",
        ));
    }

    let mut version_command = Command::new(&candidate.node);
    version_command.arg("--version");
    prepend_node_to_path(&mut version_command, &candidate.node);
    let output = run_node_probe(
        version_command,
        "agent_node_version_probe_timeout",
        "agent_node_version_probe_failed",
        "Node.js version could not be detected",
    )
    .await?;
    let version = parse_node_version_output(&output.stdout)?;
    validate_minimum_node_version(&version, minimum_version)?;

    let npm = external_npm_launcher(&candidate.node, &candidate.npm)?;
    let runtime = NodeRuntime {
        node: candidate.node,
        npm,
        version,
        source: candidate.source,
    };
    let mut npm_command = runtime.npm_command();
    npm_command.arg("--version");
    run_node_probe(
        npm_command,
        "agent_npm_version_probe_timeout",
        "agent_npm_version_probe_failed",
        "npm version could not be detected",
    )
    .await?;
    Ok(runtime)
}

async fn validate_uv_runtime_candidate(candidate: UvRuntimeCandidate) -> VibexResult<UvRuntime> {
    if !candidate.uv.is_file() {
        return Err(VibexError::validation(
            "agent_uv_binary_missing",
            "uv candidate does not point to a file",
        ));
    }
    let mut version_command = Command::new(&candidate.uv);
    version_command.arg("--version");
    let output = run_process_probe(
        version_command,
        UV_PROBE_TIMEOUT,
        "agent_uv_version_probe_timeout",
        "agent_uv_version_probe_failed",
        "uv version could not be detected",
    )
    .await?;
    let version = parse_uv_version_output(&output.stdout)?;
    if version < MINIMUM_UV_VERSION {
        return Err(VibexError::capability(
            "agent_uv_version_unsupported",
            "uv candidate is older than the supported minimum",
        )
        .with_diagnostic("detectedVersion", version.to_string())
        .with_diagnostic("minimumVersion", MINIMUM_UV_VERSION.to_string()));
    }
    Ok(UvRuntime {
        uv: candidate.uv,
        version,
        source: candidate.source,
    })
}

fn validate_minimum_node_version(
    version: &semver::Version,
    minimum_version: &semver::Version,
) -> VibexResult<()> {
    if version < minimum_version {
        return Err(VibexError::capability(
            "agent_node_version_unsupported",
            "Node.js candidate is older than the supported minimum",
        )
        .with_diagnostic("detectedVersion", version.to_string())
        .with_diagnostic("minimumVersion", minimum_version.to_string()));
    }
    Ok(())
}

fn external_npm_launcher(_node: &Path, npm: &Path) -> VibexResult<NpmLauncher> {
    if npm.extension().is_some_and(|extension| extension == "js") {
        return Ok(NpmLauncher::NodeScript(npm.to_path_buf()));
    }
    #[cfg(windows)]
    if npm.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat")
    }) {
        let npm_cli = _node
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .join("node_modules/npm/bin/npm-cli.js");
        if !npm_cli.is_file() {
            return Err(VibexError::validation(
                "agent_npm_cli_missing",
                "npm command script has no adjacent npm CLI",
            ));
        }
        return Ok(NpmLauncher::NodeScript(npm_cli));
    }
    Ok(NpmLauncher::Executable(npm.to_path_buf()))
}

async fn run_node_probe(
    command: Command,
    timeout_code: &str,
    failure_code: &str,
    message: &str,
) -> VibexResult<Output> {
    run_process_probe(
        command,
        NODE_PROBE_TIMEOUT,
        timeout_code,
        failure_code,
        message,
    )
    .await
}

fn spawn_agent_install_command(mut command: Command) -> std::io::Result<tokio::process::Child> {
    let runtime_handle = tokio::runtime::Handle::try_current().ok();
    vibex_core::process_environment::spawn_on_parent_death_signal_thread(move || {
        let _runtime_guard = runtime_handle.as_ref().map(tokio::runtime::Handle::enter);
        vibex_core::process_environment::attach_parent_death_signal(command.as_std_mut());
        command.spawn()
    })
}

async fn run_process_probe(
    mut command: Command,
    probe_timeout: Duration,
    timeout_code: &str,
    failure_code: &str,
    message: &str,
) -> VibexResult<Output> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    sanitize_inherited_appimage_environment(command.as_std_mut());
    vibex_core::process_environment::apply_windows_no_window(command.as_std_mut());
    let child = spawn_agent_install_command(command)
        .map_err(|error| process_error(failure_code, message, error))?;
    let output = timeout(probe_timeout, child.wait_with_output())
        .await
        .map_err(|_| VibexError::process(timeout_code, message))?
        .map_err(|error| process_error(failure_code, message, error))?;
    if !output.status.success() {
        return Err(VibexError::process(failure_code, message)
            .with_diagnostic("status", output.status.to_string()));
    }
    Ok(output)
}

async fn run_install_command(
    mut command: Command,
    timeout_code: &str,
    spawn_code: &str,
    failure_code: &str,
    message: &str,
) -> VibexResult<()> {
    command.kill_on_drop(true);
    sanitize_inherited_appimage_environment(command.as_std_mut());
    vibex_core::process_environment::apply_windows_no_window(command.as_std_mut());
    let mut child = spawn_agent_install_command(command)
        .map_err(|error| process_error(spawn_code, message, error))?;
    let status = timeout(INSTALL_TIMEOUT, child.wait())
        .await
        .map_err(|_| VibexError::process(timeout_code, message))?
        .map_err(|error| process_error(spawn_code, message, error))?;
    if !status.success() {
        return Err(VibexError::process(failure_code, message)
            .with_diagnostic("status", status.to_string()));
    }
    Ok(())
}

fn parse_node_version_output(output: &[u8]) -> VibexResult<semver::Version> {
    let output = std::str::from_utf8(output).map_err(|error| {
        VibexError::validation(
            "agent_node_version_output_invalid",
            "Node.js version output was not UTF-8",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    semver::Version::parse(output.trim().trim_start_matches('v')).map_err(|error| {
        VibexError::validation(
            "agent_node_version_output_invalid",
            "Node.js version output was invalid",
        )
        .with_diagnostic("error", error.to_string())
    })
}

fn parse_uv_version_output(output: &[u8]) -> VibexResult<semver::Version> {
    let output = std::str::from_utf8(output).map_err(|error| {
        VibexError::validation(
            "agent_uv_version_output_invalid",
            "uv version output was not UTF-8",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let version = output
        .split_whitespace()
        .nth(1)
        .filter(|_| output.trim_start().starts_with("uv "))
        .ok_or_else(|| {
            VibexError::validation(
                "agent_uv_version_output_invalid",
                "uv version output was invalid",
            )
        })?;
    semver::Version::parse(version.trim_start_matches('v')).map_err(|error| {
        VibexError::validation(
            "agent_uv_version_output_invalid",
            "uv version output was invalid",
        )
        .with_diagnostic("error", error.to_string())
    })
}

async fn inspect_uvx_package(python: &Path, package: &str) -> VibexResult<InstalledUvxPackage> {
    const SCRIPT: &str = r#"
import importlib.metadata as metadata
import json
import sys

distribution = metadata.distribution(sys.argv[1])
scripts = sorted({entry.name for entry in distribution.entry_points if entry.group == "console_scripts"})
print(json.dumps({"version": distribution.version, "scripts": scripts}))
"#;

    let mut command = Command::new(python);
    // Ignore inherited Python configuration so metadata always comes from this venv.
    command.arg("-I").arg("-c").arg(SCRIPT).arg(package);
    let output = run_process_probe(
        command,
        UV_PROBE_TIMEOUT,
        "agent_uvx_metadata_probe_timeout",
        "agent_uvx_metadata_probe_failed",
        "installed uvx package metadata could not be read",
    )
    .await?;
    serde_json::from_slice(&output.stdout).map_err(|error| {
        VibexError::validation(
            "agent_uvx_metadata_invalid",
            "installed uvx package metadata was invalid",
        )
        .with_diagnostic("error", error.to_string())
    })
}

fn select_uvx_entry_point(package: &str, scripts: &[String]) -> VibexResult<String> {
    let expected = normalize_python_package_name(package);
    let matching = scripts
        .iter()
        .filter(|script| normalize_python_package_name(script) == expected)
        .collect::<Vec<_>>();
    let selected = match matching.as_slice() {
        [script] => (*script).clone(),
        [] if scripts.len() == 1 => scripts[0].clone(),
        _ => {
            return Err(VibexError::validation(
                "agent_uvx_entry_point_ambiguous",
                "uvx package did not expose an unambiguous executable",
            )
            .with_diagnostic("package", package.to_string()));
        }
    };
    if selected.is_empty()
        || !selected
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(VibexError::validation(
            "agent_uvx_entry_point_invalid",
            "uvx package executable name was invalid",
        ));
    }
    Ok(selected)
}

fn normalize_python_package_name(value: &str) -> String {
    let mut normalized = String::with_capacity(value.len());
    let mut previous_separator = false;
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() {
            normalized.push(byte.to_ascii_lowercase() as char);
            previous_separator = false;
        } else if !previous_separator {
            normalized.push('-');
            previous_separator = true;
        }
    }
    normalized.trim_matches('-').to_string()
}

fn uvx_launcher_source(package: &str, executable: &str) -> VibexResult<String> {
    let package = serde_json::to_string(package).map_err(|error| {
        VibexError::validation(
            "agent_uvx_launcher_encode_failed",
            "uvx package identity could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let executable = serde_json::to_string(executable).map_err(|error| {
        VibexError::validation(
            "agent_uvx_launcher_encode_failed",
            "uvx executable identity could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let marker = UVX_WINDOWS_SUBPROCESS_HOOK_MARKER;
    Ok(format!(
        r#"from importlib.metadata import distribution
import sys

if sys.platform == "win32":
    # {marker}
    import subprocess as _vibex_subprocess

    _vibex_create_no_window = getattr(_vibex_subprocess, "CREATE_NO_WINDOW", 0x08000000)
    _vibex_console_flags = (
        _vibex_create_no_window
        | getattr(_vibex_subprocess, "CREATE_NEW_CONSOLE", 0x00000010)
        | getattr(_vibex_subprocess, "DETACHED_PROCESS", 0x00000008)
    )
    _vibex_orig_popen_init = _vibex_subprocess.Popen.__init__

    def _vibex_hidden_popen_init(self, *args, **kwargs):
        if len(args) > 13:
            flags = args[13] or 0
            if not (flags & _vibex_console_flags):
                args = args[:13] + (flags | _vibex_create_no_window,) + args[14:]
        else:
            flags = kwargs.get("creationflags") or 0
            if not (flags & _vibex_console_flags):
                kwargs["creationflags"] = flags | _vibex_create_no_window
        return _vibex_orig_popen_init(self, *args, **kwargs)

    _vibex_subprocess.Popen.__init__ = _vibex_hidden_popen_init

_distribution = distribution({package})
_entry_point = next(
    (
        entry
        for entry in _distribution.entry_points
        if entry.group == "console_scripts" and entry.name == {executable}
    ),
    None,
)
if _entry_point is None:
    raise SystemExit("Managed uvx executable is unavailable")
sys.exit(_entry_point.load()())
"#
    ))
}

fn ensure_uv_cache_directories(cache_dir: &Path, python_dir: &Path) -> VibexResult<()> {
    for (path, code, message) in [
        (
            cache_dir,
            "agent_uv_cache_create_failed",
            "managed uv cache could not be created",
        ),
        (
            python_dir,
            "agent_uv_python_cache_create_failed",
            "managed uv Python cache could not be created",
        ),
    ] {
        fs::create_dir_all(path).map_err(|error| storage_error(code, message, error))?;
    }
    Ok(())
}

fn configure_isolated_uv_command(command: &mut Command, cache_dir: &Path, python_dir: &Path) {
    for key in [
        "UV_CONFIG_FILE",
        "UV_INDEX",
        "UV_INDEX_URL",
        "UV_EXTRA_INDEX",
        "UV_EXTRA_INDEX_URL",
        "UV_FIND_LINKS",
        "UV_INSECURE_HOST",
        "UV_KEYRING_PROVIDER",
        "UV_PYTHON",
        "UV_PYTHON_DOWNLOADS",
        "UV_TOOL_DIR",
        "UV_TOOL_BIN_DIR",
        "UV_PROJECT_ENVIRONMENT",
        "VIRTUAL_ENV",
        "PYTHONHOME",
        "PYTHONPATH",
        "PIP_CONFIG_FILE",
        "PIP_INDEX_URL",
        "PIP_EXTRA_INDEX_URL",
        "PIP_FIND_LINKS",
        "PIP_TRUSTED_HOST",
    ] {
        command.env_remove(key);
    }
    command
        .env("UV_CACHE_DIR", cache_dir)
        .env("UV_PYTHON_INSTALL_DIR", python_dir)
        .env("UV_NO_CONFIG", "1")
        .env("UV_NO_ENV_FILE", "1")
        .env("UV_DEFAULT_INDEX", "https://pypi.org/simple")
        .env("UV_KEYRING_PROVIDER", "disabled")
        .env("UV_LINK_MODE", "copy")
        .env("UV_PYTHON_DOWNLOADS", "automatic");
}

fn ensure_managed_uv_python(
    managed_root: &Path,
    install_root: &Path,
    python: &Path,
) -> VibexResult<()> {
    if !python.starts_with(install_root) || !python.is_file() {
        return Err(VibexError::validation(
            "agent_uvx_python_missing",
            "managed uvx Python runtime was missing",
        ));
    }
    let python_root = managed_root.join("runtimes/python");
    let canonical_python_root = fs::canonicalize(&python_root).map_err(|error| {
        storage_error(
            "agent_uv_python_cache_canonicalize_failed",
            "managed uv Python cache could not be verified",
            error,
        )
    })?;
    let canonical_python = fs::canonicalize(python).map_err(|error| {
        storage_error(
            "agent_uvx_python_canonicalize_failed",
            "managed uvx Python runtime could not be verified",
            error,
        )
    })?;
    if !canonical_python.starts_with(canonical_python_root) {
        return Err(VibexError::validation(
            "agent_uvx_python_escape",
            "managed uvx Python runtime escaped the managed cache",
        ));
    }
    Ok(())
}

fn ensure_managed_uv_python_for_install(install_root: &Path, python: &Path) -> VibexResult<()> {
    let service_root = install_root
        .ancestors()
        .nth(3)
        .filter(|_| {
            install_root
                .ancestors()
                .nth(2)
                .and_then(Path::file_name)
                .is_some_and(|name| name == "agents")
        })
        .ok_or_else(|| {
            VibexError::validation(
                "agent_uvx_install_root_invalid",
                "managed uvx installation root was invalid",
            )
        })?;
    ensure_managed_uv_python(service_root, install_root, python)
}

fn prepend_node_to_path(command: &mut Command, node: &Path) {
    let Some(node_directory) = node.parent() else {
        return;
    };
    let paths = std::iter::once(node_directory.to_path_buf()).chain(
        env::var_os("PATH")
            .into_iter()
            .flat_map(|value| env::split_paths(&value).collect::<Vec<_>>()),
    );
    if let Ok(path) = env::join_paths(paths) {
        command.env("PATH", path);
    }
}

async fn run_trusted_npm_setup(
    agent_id: &AgentId,
    staging: &Path,
    node: &NodeRuntime,
    npm_config: &IsolatedNpmConfigs,
) -> VibexResult<()> {
    let setup = match agent_id.as_str() {
        "amp-acp" => Some((AMP_CLI_PACKAGE, "install.cjs", Vec::new())),
        "codewhale" => Some((CODEWHALE_CLI_PACKAGE, "scripts/install.js", Vec::new())),
        "qoder" => Some(("@qoder-ai/qodercli", "postinstall.cjs", Vec::new())),
        "qoder-cn" => Some((QODER_CN_CLI_PACKAGE, "postinstall.cjs", Vec::new())),
        "openclaw" => Some((
            OPENCLAW_CLI_PACKAGE,
            "scripts/postinstall-bundled-plugins.mjs",
            Vec::new(),
        )),
        // `@xai-official/grok` 1.0.120+ ships its native binary brotli-compressed
        // inside platform `optionalDependencies`. Running `bin/postinstall.js`
        // outside npm (`npm_config_global` / `npm_config_user_agent` unset)
        // extracts `bin/grok-native` strictly inside the managed staging
        // directory without modifying `~/.grok/bin` or replacing the JS
        // `bin/grok` entrypoint, so `ManifestLaunch::Node` always executes the
        // managed version instead of falling through to `~/.grok/bin/grok`.
        "grok" => Some((GROK_CLI_PACKAGE, "bin/postinstall.js", Vec::new())),
        // `@openma/deepseek-harness-acp` 0.4.43+ downloads its standalone
        // `@deepseek-ai/dsh` runtime on first run instead of bundling the
        // tarball inside the npm package. Prefetch it during managed
        // installation so the first ACP probe or session creation never hits
        // the 20s probe timeout mid-download and leaves a stale runtime lock.
        "deepseek-harness" => Some((
            DEEPSEEK_HARNESS_ACP_PACKAGE,
            "dist/bin.js",
            vec!["--prefetch-runtime"],
        )),
        _ => None,
    };
    let Some((package, script, args)) = setup else {
        return Ok(());
    };
    let package_root = package_directory(staging, package)?;
    let script = package_root.join(safe_relative_path(script, "npm setup script")?);
    ensure_regular_file(staging, &script, "agent_npm_setup_script_missing")?;
    let mut command = Command::new(&node.node);
    command
        .arg(&script)
        .args(&args)
        .current_dir(package_root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env("npm_config_cache", staging.join("npm-setup-cache"))
        .env("npm_config_userconfig", &npm_config.user)
        .env("npm_config_globalconfig", &npm_config.global)
        .env("npm_config_update_notifier", "false")
        .env_remove("npm_config_global")
        .env_remove("npm_config_global_prefix")
        .env_remove("npm_config_user_agent")
        .env_remove("NPM_TOKEN")
        .env_remove("NODE_AUTH_TOKEN");
    if deepseek_runtime::has_ambient_proxy_env() {
        command.env("NODE_USE_ENV_PROXY", "1");
    }
    prepend_node_to_path(&mut command, &node.node);
    sanitize_inherited_appimage_environment(command.as_std_mut());
    vibex_core::process_environment::apply_windows_no_window(command.as_std_mut());
    let mut child = spawn_agent_install_command(command).map_err(|error| {
        process_error(
            "agent_npm_setup_spawn_failed",
            "managed npm Agent setup failed",
            error,
        )
    })?;
    let stderr_task = child.stderr.take().map(|mut stderr| {
        tokio::spawn(async move {
            use tokio::io::AsyncReadExt as _;
            const MAX_CAPTURED_STDERR_BYTES: usize = 8 * 1024;
            let mut captured = Vec::new();
            let mut chunk = [0_u8; 2048];
            loop {
                match stderr.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        captured.extend_from_slice(&chunk[..read]);
                        if captured.len() > MAX_CAPTURED_STDERR_BYTES * 2 {
                            let drain = captured.len() - MAX_CAPTURED_STDERR_BYTES;
                            captured.drain(..drain);
                        }
                    }
                }
            }
            captured
        })
    });
    let status = timeout(INSTALL_TIMEOUT, child.wait())
        .await
        .map_err(|_| {
            VibexError::process("agent_npm_setup_timeout", "managed npm Agent setup failed")
        })?
        .map_err(|error| {
            process_error(
                "agent_npm_setup_spawn_failed",
                "managed npm Agent setup failed",
                error,
            )
        })?;
    let stderr = match stderr_task {
        Some(task) => task.await.unwrap_or_default(),
        None => Vec::new(),
    };
    if !status.success() {
        if let Some(summary) = deepseek_runtime::summarize_stderr_tail(&stderr, 1024) {
            tracing::warn!(
                target: "vibex_desktop",
                agent_id = %agent_id,
                status = %status,
                stderr_tail = %summary,
                "managed npm Agent setup command failed"
            );
        }
        return Err(VibexError::process(
            "agent_npm_setup_failed",
            "managed npm Agent setup failed",
        )
        .with_diagnostic("status", status.to_string()));
    }
    Ok(())
}

fn validate_npm_version(version: &str, label: &str) -> VibexResult<()> {
    validate_safe_segment(version, label)?;
    semver::Version::parse(version).map_err(|error| {
        VibexError::validation(
            "agent_managed_version_invalid",
            format!("{label} was not exact SemVer"),
        )
        .with_diagnostic("error", error.to_string())
    })?;
    Ok(())
}

fn parse_exact_npm_spec<'a>(spec: &'a str, expected: &str) -> VibexResult<(&'a str, &'a str)> {
    let (package, version) = spec.rsplit_once('@').ok_or_else(|| {
        VibexError::validation(
            "agent_npm_spec_not_exact",
            "ACP Registry npm package must include an exact version",
        )
    })?;
    if package.is_empty()
        || version.is_empty()
        || version != expected
        || package.contains("..")
        || !package.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '@' | '/' | '-' | '_' | '.')
        })
    {
        return Err(VibexError::validation(
            "agent_npm_spec_invalid",
            "ACP Registry npm package identity was invalid",
        ));
    }
    semver::Version::parse(version).map_err(|error| {
        VibexError::validation(
            "agent_npm_version_invalid",
            "ACP Registry npm version was not exact semver",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    Ok((package, version))
}

fn parse_exact_uvx_spec(spec: &str, expected: &str) -> VibexResult<VerifiedUvxPackage> {
    let (package, version) = if let Some((package, version)) = spec.rsplit_once("==") {
        (package, version)
    } else if let Some((package, version)) = spec.rsplit_once('@') {
        (package, version)
    } else {
        return Err(VibexError::validation(
            "agent_uvx_spec_not_exact",
            "ACP Registry uvx package must include an exact version",
        ));
    };
    let (package, extras) = if let Some((package, extras)) = package.split_once('[') {
        let extras = extras.strip_suffix(']').ok_or_else(|| {
            VibexError::validation(
                "agent_uvx_spec_invalid",
                "ACP Registry uvx package extras were invalid",
            )
        })?;
        let extras = extras.split(',').map(str::to_string).collect::<Vec<_>>();
        if extras.is_empty()
            || extras.iter().any(|extra| {
                extra.is_empty()
                    || !extra.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                    })
            })
        {
            return Err(VibexError::validation(
                "agent_uvx_spec_invalid",
                "ACP Registry uvx package extras were invalid",
            ));
        }
        (package, extras)
    } else {
        (package, Vec::new())
    };
    if package.is_empty()
        || version.is_empty()
        || version != expected
        || package.contains("..")
        || package.contains(['[', ']'])
        || !package
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(VibexError::validation(
            "agent_uvx_spec_invalid",
            "ACP Registry uvx package identity was invalid",
        ));
    }
    semver::Version::parse(version).map_err(|error| {
        VibexError::validation(
            "agent_uvx_version_invalid",
            "ACP Registry uvx package version was not exact semver",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    Ok(VerifiedUvxPackage {
        name: package.to_string(),
        extras,
        version: version.to_string(),
    })
}

fn select_npm_bin(metadata: &NpmPackageMetadata, package: &str) -> VibexResult<String> {
    let bin = metadata.bin.as_ref().ok_or_else(|| {
        VibexError::validation(
            "agent_npm_bin_missing",
            "npm package does not declare an executable",
        )
    })?;
    let selected = match bin {
        NpmBin::Single(path) => path,
        NpmBin::Multiple(bins) => {
            let preferred = package.rsplit('/').next().unwrap_or(package);
            bins.get(preferred)
                .or_else(|| {
                    let mut paths = bins.values();
                    let path = paths.next()?;
                    paths.all(|candidate| candidate == path).then_some(path)
                })
                .ok_or_else(|| {
                    VibexError::validation(
                        "agent_npm_bin_missing",
                        "npm package did not declare an unambiguous executable",
                    )
                })?
        }
    };
    let _ = safe_relative_path(selected, "npm bin")?;
    Ok(selected.clone())
}

fn npm_package_bin_relative_path(package: &VerifiedNpmPackage) -> VibexResult<PathBuf> {
    Ok(package_directory(Path::new(""), &package.name)?
        .join(safe_relative_path(&package.bin_path, "npm bin")?))
}

fn npm_command_path(root: &Path, command: &str) -> PathBuf {
    #[cfg(windows)]
    let command = format!("{command}.cmd");
    root.join("node_modules").join(".bin").join(command)
}

fn select_kiro_package(packages: &[KiroReleasePackage]) -> VibexResult<KiroReleasePackage> {
    let os = env::consts::OS;
    let architecture = effective_host_arch();
    let selected = packages
        .iter()
        .filter(|package| package.os == os)
        .find(|package| match os {
            "linux" => {
                package.architecture == architecture
                    && package.variant == "headless"
                    && package.file_type == "tarGz"
                    && package.download.ends_with(".tar.gz")
                    && (cfg!(target_env = "musl") == package.download.contains("-musl"))
            }
            "macos" => {
                package.architecture == "universal"
                    && package.variant == "full"
                    && package.file_type == "dmg"
            }
            "windows" => {
                package.architecture == architecture
                    && package.variant == "full"
                    && package.file_type == "msi"
            }
            _ => false,
        })
        .cloned()
        .ok_or_else(|| {
            VibexError::capability(
                "agent_kiro_platform_unsupported",
                "Kiro CLI did not publish a supported package for this platform",
            )
            .with_diagnostic("os", os.to_string())
            .with_diagnostic("architecture", architecture.to_string())
        })?;
    validate_safe_segment(&selected.file_type, "Kiro CLI archive format")?;
    validate_sha256(&selected.sha256)?;
    Ok(selected)
}

fn kiro_archive_url(download: &str, version: &str) -> VibexResult<String> {
    let download_path = safe_relative_path(download, "Kiro CLI download")?;
    if download_path.parent() != Some(Path::new(version)) {
        return Err(VibexError::validation(
            "agent_kiro_download_version_mismatch",
            "Kiro CLI download path did not match the latest manifest version",
        ));
    }
    let filename = download_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            VibexError::validation(
                "agent_kiro_download_invalid",
                "Kiro CLI download did not have a valid filename",
            )
        })?;
    Url::parse(&format!("{KIRO_DOWNLOAD_BASE_URL}/"))
        .and_then(|base| base.join(filename))
        .map(|url| url.to_string())
        .map_err(|error| {
            VibexError::validation(
                "agent_kiro_download_invalid",
                "Kiro CLI download URL could not be constructed",
            )
            .with_diagnostic("error", error.to_string())
        })
}

fn npm_windows_adapter_launcher_source(
    agent_id: &AgentId,
    adapter_script: &Path,
) -> VibexResult<String> {
    let adapter_script = adapter_script.to_str().ok_or_else(|| {
        VibexError::validation(
            "agent_npm_launcher_path_invalid",
            "ACP adapter path was not valid UTF-8",
        )
    })?;
    let adapter_script = serde_json::to_string(adapter_script).map_err(|error| {
        VibexError::validation(
            "agent_npm_launcher_path_invalid",
            "ACP adapter path could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let windows_hook = serde_json::to_string(NPM_WINDOWS_CHILD_PROCESS_HOOK_NAME)
        .expect("static Windows child process hook name is valid JSON");
    let label = serde_json::to_string(agent_id.as_str()).map_err(|error| {
        VibexError::validation(
            "agent_npm_launcher_agent_invalid",
            "managed npm Agent id could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    Ok(format!(
        r#""use strict";
const path = require("node:path");

require(path.join(__dirname, {windows_hook}));
const {{ spawn }} = require("node:child_process");

// Run the adapter as its own main module. Importing it in-process leaves
// `process.argv[1]` pointing at this launcher, which silently disables CLI
// adapters that only start when their own entry file is invoked directly.
const adapter = path.join(__dirname, {adapter_script});
const child = spawn(process.execPath, [adapter, ...process.argv.slice(2)], {{ stdio: "inherit", env: process.env }});
child.on("error", (error) => {{
  console.error("Failed to start", {label}, "ACP adapter:", error);
  process.exitCode = 1;
}});
child.on("close", (code, signal) => {{
  if (signal) {{
    process.kill(process.pid, signal);
  }} else {{
    process.exitCode = code ?? 1;
  }}
}});
"#
    ))
}

/// Launcher for the DeepSeek Harness ACP adapter.
///
/// The adapter unpacks `dsh-runtime.tgz` (either bundled under `vendor/` in
/// <= 0.4.42 or fetched from `@openma/deepseek-harness-acp-runtime` in 0.4.43+)
/// into its cache directory. That archive carries symlinks under
/// `node_modules/.bin`, and Windows refuses to create them without Developer
/// Mode or elevation, so the adapter dies with `EPERM` before ACP `initialize`.
/// Managed installation pre-materializes the runtime without symlinks, and this
/// launcher keeps the same safeguard at launch time in case the cache directory
/// is cleared later.
fn npm_deepseek_harness_launcher_source(
    agent_id: &AgentId,
    adapter_script: &Path,
) -> VibexResult<String> {
    let adapter_script = adapter_script.to_str().ok_or_else(|| {
        VibexError::validation(
            "agent_npm_launcher_path_invalid",
            "ACP adapter path was not valid UTF-8",
        )
    })?;
    let adapter_script = serde_json::to_string(adapter_script).map_err(|error| {
        VibexError::validation(
            "agent_npm_launcher_path_invalid",
            "ACP adapter path could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let label = serde_json::to_string(agent_id.as_str()).map_err(|error| {
        VibexError::validation(
            "agent_npm_launcher_agent_invalid",
            "managed npm Agent id could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let windows_hook = serde_json::to_string(NPM_WINDOWS_CHILD_PROCESS_HOOK_NAME)
        .expect("static Windows child process hook name is valid JSON");
    Ok(format!(
        r#""use strict";
const path = require("node:path");
const fs = require("node:fs");
const os = require("node:os");
const crypto = require("node:crypto");

require(path.join(__dirname, {windows_hook}));
const {{ spawn }} = require("node:child_process");
const {{ createRequire }} = require("node:module");

const adapter = path.join(__dirname, {adapter_script});

function cacheRoot() {{
  const explicit = process.env.DSH_ACP_CACHE_DIR;
  if (explicit) return explicit;
  if (process.platform === "win32" && process.env.LOCALAPPDATA) {{
    return path.join(process.env.LOCALAPPDATA, "dsh-acp");
  }}
  const xdg = process.env.XDG_CACHE_HOME;
  return path.join(xdg || path.join(os.homedir(), ".cache"), "dsh-acp");
}}

function registryBase() {{
  const explicit = process.env.DSH_ACP_REGISTRY || process.env.npm_config_registry;
  return (explicit && explicit.length > 0 ? explicit : "https://registry.npmjs.org").replace(/\/+$/, "");
}}

function verifyIntegrity(bytes, integrity) {{
  const valid = integrity.split(/\s+/).some((entry) => {{
    const separator = entry.indexOf("-");
    if (separator < 0) return false;
    const algorithm = entry.slice(0, separator);
    if (!["sha512", "sha384", "sha256", "sha1"].includes(algorithm)) return false;
    return crypto.createHash(algorithm).update(bytes).digest("base64") === entry.slice(separator + 1);
  }});
  if (!valid) throw new Error("integrity mismatch");
}}

function extractArchiveWithoutSymlinks(archive, metadata, target, marker) {{
  const actual = crypto.createHash("sha256").update(fs.readFileSync(archive)).digest("hex");
  if (actual !== metadata.sha256) return;
  fs.mkdirSync(path.dirname(target), {{ recursive: true }});
  fs.rmSync(target, {{ recursive: true, force: true }});
  const temporary = fs.mkdtempSync(path.join(path.dirname(target), ".extract-"));
  try {{
    const tar = createRequire(adapter)("tar");
    tar.x({{
      cwd: temporary,
      file: archive,
      sync: true,
      strict: true,
      filter: (_path, entry) => entry.type !== "SymbolicLink",
    }});
    fs.writeFileSync(path.join(temporary, ".dsh-acp-runtime"), metadata.dsh + "\n");
    try {{
      fs.renameSync(temporary, target);
    }} catch (error) {{
      if (!fs.existsSync(marker)) throw error;
    }}
  }} finally {{
    fs.rmSync(temporary, {{ recursive: true, force: true }});
  }}
}}

async function fetchStandaloneRuntimeWithoutSymlinks(packageRoot, metadata, target, marker) {{
  const pkgName = (metadata.runtimePackage && metadata.runtimePackage.name) || "@openma/deepseek-harness-acp-runtime";
  let pkgVersion = metadata.runtimePackage && metadata.runtimePackage.version;
  if (!pkgVersion) {{
    try {{
      pkgVersion = JSON.parse(fs.readFileSync(path.join(packageRoot, "package.json"), "utf8")).version;
    }} catch {{}}
  }}
  if (!pkgVersion) return;
  const encoded = encodeURIComponent(pkgName).replace(/%40/g, "@").replace(/%2F/g, "%2f");
  const response = await fetch(`${{registryBase()}}/${{encoded}}/${{pkgVersion}}`, {{ signal: AbortSignal.timeout(60000) }});
  if (!response.ok) return;
  const packument = await response.json();
  const tarball = packument && packument.dist && packument.dist.tarball;
  if (typeof tarball !== "string") return;
  const archiveResponse = await fetch(tarball, {{ signal: AbortSignal.timeout(300000) }});
  if (!archiveResponse.ok) return;
  const bytes = Buffer.from(await archiveResponse.arrayBuffer());
  if (typeof packument.dist.integrity === "string") {{
    verifyIntegrity(bytes, packument.dist.integrity);
  }}
  const staging = fs.mkdtempSync(path.join(os.tmpdir(), "dsh-acp-runtime-fetch-"));
  try {{
    const packageArchive = path.join(staging, "package.tgz");
    fs.writeFileSync(packageArchive, bytes);
    const tar = createRequire(adapter)("tar");
    tar.x({{
      cwd: staging,
      file: packageArchive,
      sync: true,
      strict: true,
      filter: (entryPath) => entryPath === `package/${{metadata.archive}}` || entryPath === "package/runtime.json",
    }});
    const manifestPath = path.join(staging, "package", "runtime.json");
    if (fs.existsSync(manifestPath)) {{
      const parsed = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
      if (parsed.dsh !== metadata.dsh || parsed.sha256 !== metadata.sha256) return;
    }}
    const archive = path.join(staging, "package", metadata.archive);
    if (!fs.existsSync(archive)) return;
    extractArchiveWithoutSymlinks(archive, metadata, target, marker);
  }} finally {{
    fs.rmSync(staging, {{ recursive: true, force: true }});
  }}
}}

function ensureVendoredRuntime() {{
  try {{
    const packageRoot = path.dirname(path.dirname(adapter));
    const metadataPath = path.join(packageRoot, "vendor", "runtime.json");
    if (!fs.existsSync(metadataPath)) return null;
    const metadata = JSON.parse(fs.readFileSync(metadataPath, "utf8"));
    if (!metadata || !metadata.archive || !metadata.dsh || !metadata.sha256) return null;
    const target = path.join(cacheRoot(), metadata.dsh + "-" + metadata.sha256.slice(0, 12));
    const marker = path.join(target, ".dsh-acp-runtime");
    if (fs.existsSync(marker)) return null;
    const archive = path.join(packageRoot, "vendor", metadata.archive);
    if (fs.existsSync(archive)) {{
      extractArchiveWithoutSymlinks(archive, metadata, target, marker);
      return null;
    }}
    return fetchStandaloneRuntimeWithoutSymlinks(packageRoot, metadata, target, marker).catch((error) => {{
      console.error("vibex: DeepSeek Harness runtime pre-extraction failed:", error);
    }});
  }} catch (error) {{
    console.error("vibex: DeepSeek Harness runtime pre-extraction failed:", error);
    return null;
  }}
}}

function reapStaleRuntimeLocks() {{
  try {{
    const root = cacheRoot();
    if (!fs.existsSync(root)) return;
    for (const name of fs.readdirSync(root)) {{
      if (!name.startsWith(".") || !name.endsWith(".lock")) continue;
      const lockPath = path.join(root, name);
      let raw;
      try {{
        raw = fs.readFileSync(lockPath, "utf8").trim();
      }} catch {{
        continue;
      }}
      const pid = Number.parseInt(raw, 10);
      if (!Number.isInteger(pid) || pid <= 0) continue;
      let dead = false;
      try {{
        process.kill(pid, 0);
      }} catch (error) {{
        if (error && error.code === "ESRCH") dead = true;
      }}
      if (dead) {{
        fs.rmSync(lockPath, {{ force: true }});
      }}
    }}
  }} catch {{}}
}}

function launchAdapter() {{
  const child = spawn(process.execPath, [adapter, ...process.argv.slice(2)], {{ stdio: "inherit", env: process.env }});
  child.on("error", (error) => {{
    console.error("Failed to start", {label}, "ACP adapter:", error);
    process.exitCode = 1;
  }});
  child.on("close", (code, signal) => {{
    if (signal) {{
      process.kill(process.pid, signal);
    }} else {{
      process.exitCode = code ?? 1;
    }}
  }});
}}

reapStaleRuntimeLocks();
const pending = ensureVendoredRuntime();
if (pending && typeof pending.then === "function") {{
  pending.finally(launchAdapter);
}} else {{
  launchAdapter();
}}
"#
    ))
}

fn npm_companion_launcher_source(agent_id: &AgentId, adapter_script: &Path) -> VibexResult<String> {
    let command = npm_companion_command(agent_id).ok_or_else(|| {
        VibexError::validation(
            "agent_npm_launcher_agent_invalid",
            "managed npm companion launcher did not have a command",
        )
    })?;
    let environment = npm_companion_environment(agent_id).ok_or_else(|| {
        VibexError::validation(
            "agent_npm_launcher_agent_invalid",
            "managed npm companion launcher did not have an environment key",
        )
    })?;
    let adapter_script = adapter_script.to_str().ok_or_else(|| {
        VibexError::validation(
            "agent_npm_launcher_path_invalid",
            "ACP adapter path was not valid UTF-8",
        )
    })?;
    let adapter_script = serde_json::to_string(adapter_script).map_err(|error| {
        VibexError::validation(
            "agent_npm_launcher_path_invalid",
            "ACP adapter path could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let windows_command = serde_json::to_string(&format!("{command}.cmd")).map_err(|error| {
        VibexError::validation(
            "agent_npm_launcher_command_invalid",
            "managed npm companion command could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let command = serde_json::to_string(command).map_err(|error| {
        VibexError::validation(
            "agent_npm_launcher_command_invalid",
            "managed npm companion command could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let environment = serde_json::to_string(environment).map_err(|error| {
        VibexError::validation(
            "agent_npm_launcher_environment_invalid",
            "managed npm companion environment key could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let label = serde_json::to_string(agent_id.as_str()).map_err(|error| {
        VibexError::validation(
            "agent_npm_launcher_agent_invalid",
            "managed npm Agent id could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let windows_hook = serde_json::to_string(NPM_WINDOWS_CHILD_PROCESS_HOOK_NAME)
        .expect("static Windows child process hook name is valid JSON");
    Ok(format!(
        r#""use strict";
const path = require("node:path");

if (process.platform === "win32") require(path.join(__dirname, {windows_hook}));
const {{ spawn }} = require("node:child_process");

const companionCommand = process.platform === "win32" ? {windows_command} : {command};
process.env[{environment}] = path.join(__dirname, "node_modules", ".bin", companionCommand);
// Run the adapter as its own main module; see npm_windows_adapter_launcher_source.
const adapter = path.join(__dirname, {adapter_script});
const child = spawn(process.execPath, [adapter, ...process.argv.slice(2)], {{ stdio: "inherit", env: process.env }});
child.on("error", (error) => {{
  console.error("Failed to start", {label}, "ACP adapter:", error);
  process.exitCode = 1;
}});
child.on("close", (code, signal) => {{
  if (signal) {{
    process.kill(process.pid, signal);
  }} else {{
    process.exitCode = code ?? 1;
  }}
}});
"#
    ))
}

fn npm_companion_binary_launcher_source(
    agent_id: &AgentId,
    adapter_binary: &Path,
) -> VibexResult<String> {
    let command = npm_companion_command(agent_id).ok_or_else(|| {
        VibexError::validation(
            "agent_npm_launcher_agent_invalid",
            "managed npm companion launcher did not have a command",
        )
    })?;
    let environment = npm_companion_environment(agent_id).ok_or_else(|| {
        VibexError::validation(
            "agent_npm_launcher_agent_invalid",
            "managed npm companion launcher did not have an environment key",
        )
    })?;
    let adapter_binary = adapter_binary.to_str().ok_or_else(|| {
        VibexError::validation(
            "agent_npm_launcher_path_invalid",
            "ACP adapter path was not valid UTF-8",
        )
    })?;
    let adapter_binary = serde_json::to_string(adapter_binary).map_err(|error| {
        VibexError::validation(
            "agent_npm_launcher_path_invalid",
            "ACP adapter path could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let windows_command = serde_json::to_string(&format!("{command}.cmd")).map_err(|error| {
        VibexError::validation(
            "agent_npm_launcher_command_invalid",
            "managed npm companion command could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let command = serde_json::to_string(command).map_err(|error| {
        VibexError::validation(
            "agent_npm_launcher_command_invalid",
            "managed npm companion command could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let environment = serde_json::to_string(environment).map_err(|error| {
        VibexError::validation(
            "agent_npm_launcher_environment_invalid",
            "managed npm companion environment key could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let label = serde_json::to_string(agent_id.as_str()).map_err(|error| {
        VibexError::validation(
            "agent_npm_launcher_agent_invalid",
            "managed npm Agent id could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let windows_hook = serde_json::to_string(NPM_WINDOWS_CHILD_PROCESS_HOOK_NAME)
        .expect("static Windows child process hook name is valid JSON");
    Ok(format!(
        r#""use strict";
const path = require("node:path");
if (process.platform === "win32") require(path.join(__dirname, {windows_hook}));
const {{ spawn }} = require("node:child_process");

const companionCommand = process.platform === "win32" ? {windows_command} : {command};
process.env[{environment}] = path.join(__dirname, "node_modules", ".bin", companionCommand);
const adapter = path.join(__dirname, {adapter_binary});
const child = spawn(adapter, process.argv.slice(2), {{ stdio: "inherit", env: process.env }});
child.on("error", (error) => {{
  console.error("Failed to start", {label}, "ACP adapter:", error);
  process.exitCode = 1;
}});
child.on("close", (code, signal) => {{
  if (signal) {{
    process.kill(process.pid, signal);
  }} else {{
    process.exitCode = code ?? 1;
  }}
}});
"#
    ))
}

#[cfg(test)]
fn pi_acp_launcher_source(adapter_script: &Path) -> VibexResult<String> {
    npm_companion_launcher_source(
        &AgentId::parse("pi").expect("static Agent id"),
        adapter_script,
    )
}

fn canonical_npm_tarball_url(package: &str, version: &str) -> VibexResult<String> {
    let unscoped_name = if let Some(scoped) = package.strip_prefix('@') {
        let (scope, name) = scoped.split_once('/').ok_or_else(|| {
            VibexError::validation(
                "agent_npm_package_name_invalid",
                "scoped npm package identity was invalid",
            )
        })?;
        if scope.is_empty() || name.is_empty() || name.contains('/') {
            return Err(VibexError::validation(
                "agent_npm_package_name_invalid",
                "scoped npm package identity was invalid",
            ));
        }
        name
    } else {
        if package.is_empty() || package.contains('/') || package.contains('@') {
            return Err(VibexError::validation(
                "agent_npm_package_name_invalid",
                "npm package identity was invalid",
            ));
        }
        package
    };
    semver::Version::parse(version).map_err(|error| {
        VibexError::validation(
            "agent_npm_version_invalid",
            "npm package version was not exact semver",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    Ok(format!(
        "https://registry.npmjs.org/{package}/-/{unscoped_name}-{version}.tgz"
    ))
}

fn validate_canonical_npm_tarball_source(
    source: &str,
    package: &str,
    version: &str,
) -> VibexResult<String> {
    let expected = canonical_npm_tarball_url(package, version)?;
    let parsed = Url::parse(source).map_err(|error| {
        VibexError::validation(
            "agent_npm_tarball_source_invalid",
            "npm tarball source URL was invalid",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    if source != expected
        || parsed.scheme() != "https"
        || parsed.host_str() != Some("registry.npmjs.org")
        || parsed.port().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(VibexError::validation(
            "agent_npm_tarball_source_mismatch",
            "npm tarball source did not match the canonical public registry URL",
        )
        .with_diagnostic("expected", expected)
        .with_diagnostic("actual", source.to_string()));
    }
    Ok(expected)
}

const MAX_NPM_PACKAGE_LOCK_FILE_BYTES: usize = 32 * 1024 * 1024;

fn verify_npm_lock(
    root: &Path,
    package: &str,
    version: &str,
    integrity: &str,
    resolved: &str,
) -> VibexResult<()> {
    let lock_bytes = crate::bounded_fs::read_regular_file_nofollow_bounded(
        &root.join("package-lock.json"),
        MAX_NPM_PACKAGE_LOCK_FILE_BYTES,
    )
    .map_err(|error| {
        storage_error(
            "agent_npm_lock_missing",
            "npm did not produce a package lock",
            error,
        )
    })?;
    let lock: serde_json::Value = serde_json::from_slice(&lock_bytes).map_err(|error| {
        VibexError::validation("agent_npm_lock_invalid", "npm package lock was invalid")
            .with_diagnostic("error", error.to_string())
    })?;
    let key = format!("node_modules/{package}");
    let locked = lock
        .get("packages")
        .and_then(|packages| packages.get(&key))
        .ok_or_else(|| {
            VibexError::validation(
                "agent_npm_lock_package_missing",
                "npm package lock omitted the requested Agent package",
            )
        })?;
    if locked.get("version").and_then(|value| value.as_str()) != Some(version)
        || locked.get("integrity").and_then(|value| value.as_str()) != Some(integrity)
        || locked.get("resolved").and_then(|value| value.as_str()) != Some(resolved)
    {
        return Err(VibexError::validation(
            "agent_npm_lock_identity_mismatch",
            "npm package lock did not match the trusted package identity",
        ));
    }
    Ok(())
}

fn package_directory(root: &Path, package: &str) -> VibexResult<PathBuf> {
    let mut path = root.join("node_modules");
    let parts = package.split('/').collect::<Vec<_>>();
    if parts.is_empty()
        || parts.len() > 2
        || parts
            .iter()
            .any(|part| part.is_empty() || *part == "." || *part == "..")
    {
        return Err(VibexError::validation(
            "agent_npm_package_path_invalid",
            "npm package path was invalid",
        ));
    }
    for part in parts {
        path.push(part);
    }
    Ok(path)
}

fn validate_npm_integrity(integrity: &str) -> VibexResult<()> {
    let digest = integrity
        .strip_prefix("sha512-")
        .and_then(|encoded| {
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .ok()
        })
        .filter(|digest| digest.len() == 64);
    if digest.is_none() {
        return Err(VibexError::validation(
            "agent_npm_integrity_invalid",
            "npm package integrity digest was invalid",
        ));
    }
    Ok(())
}

/// The native interface inside an Agent whose managed package is the adapter.
///
/// `claude-agent-acp` and `codex-acp` are standalone Adapters; the product CLI
/// they drive is a dependency in the same tree. Returning `None` when that
/// dependency is absent is deliberate: the caller then falls back to the bare
/// command on `PATH`, which is the behavior these two Agents had before
/// managed resolution existed.
fn managed_adapter_native_cli(
    agent_id: &AgentId,
    root: &Path,
    manifest: &InstallManifest,
) -> Option<ManagedCliLaunch> {
    match &manifest.launch {
        ManifestLaunch::Binary { command, .. } => {
            let binary_name = match agent_id.as_str() {
                "claude" => {
                    if cfg!(windows) {
                        "claude.exe"
                    } else {
                        "claude"
                    }
                }
                "codex" => {
                    if cfg!(windows) {
                        "codex.exe"
                    } else {
                        "codex"
                    }
                }
                _ => return None,
            };
            let adapter = root.join(safe_relative_path(command, "binary command").ok()?);
            let candidate = adapter
                .parent()
                .map(|parent| parent.join(binary_name))
                .filter(|path| path.is_file())
                .or_else(|| {
                    let at_root = root.join(binary_name);
                    at_root.is_file().then_some(at_root)
                })?;
            let mut path_entries = Vec::new();
            if let Some(parent) = candidate.parent() {
                path_entries.push(parent.to_string_lossy().into_owned());
            }
            path_entries.retain(|entry| !entry.trim().is_empty());
            path_entries.sort();
            path_entries.dedup();
            Some(ManagedCliLaunch {
                program: candidate.to_string_lossy().into_owned(),
                arguments: Vec::new(),
                path_entries,
            })
        }
        ManifestLaunch::Node { node, .. } => {
            let node = PathBuf::from(node);
            if !node.is_file() {
                return None;
            }
            let mut path_entries = Vec::new();
            if let Some(parent) = node.parent() {
                path_entries.push(parent.to_string_lossy().into_owned());
            }
            path_entries.push(
                root.join("node_modules")
                    .join(".bin")
                    .to_string_lossy()
                    .into_owned(),
            );
            let (program, arguments) = match agent_id.as_str() {
                "claude" => (managed_claude_sdk_binary(root)?, Vec::new()),
                "codex" => {
                    let script = root.join("node_modules/@openai/codex/bin/codex.js");
                    if !script.is_file() {
                        return None;
                    }
                    (
                        node.to_string_lossy().into_owned(),
                        vec![script.to_string_lossy().into_owned()],
                    )
                }
                _ => return None,
            };
            path_entries.sort();
            path_entries.dedup();
            Some(ManagedCliLaunch {
                program,
                arguments,
                path_entries,
            })
        }
        ManifestLaunch::Python { .. } => None,
    }
}

/// The Claude Code binary bundled with the Claude Agent SDK.
///
/// The SDK ships the CLI as a platform package
/// (`@anthropic-ai/claude-agent-sdk-<platform>/claude`), which is the same
/// interactive interface a globally installed `claude` starts.
fn managed_claude_sdk_binary(root: &Path) -> Option<String> {
    let binary = if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    };
    let scope = root.join("node_modules").join("@anthropic-ai");
    let entries = fs::read_dir(scope).ok()?;
    let mut candidates = entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("claude-agent-sdk")
        })
        .map(|entry| entry.path().join(binary))
        .filter(|candidate| candidate.is_file())
        .collect::<Vec<_>>();
    candidates.sort();
    candidates
        .into_iter()
        .next()
        .map(|candidate| candidate.to_string_lossy().into_owned())
}

const MAX_INSTALL_MANIFEST_FILE_BYTES: usize = 1024 * 1024;

fn read_install_manifest(root: &Path) -> Option<InstallManifest> {
    let bytes = crate::bounded_fs::read_regular_file_nofollow_bounded(
        &root.join("vibex-install.json"),
        MAX_INSTALL_MANIFEST_FILE_BYTES,
    )
    .ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn load_installed_agent(root: &Path, expected_fingerprint: &str) -> VibexResult<InstalledAgent> {
    let bytes = crate::bounded_fs::read_regular_file_nofollow_bounded(
        &root.join("vibex-install.json"),
        MAX_INSTALL_MANIFEST_FILE_BYTES,
    )
    .map_err(|error| {
        storage_error(
            "agent_install_manifest_missing",
            "managed Agent manifest could not be read",
            error,
        )
    })?;
    let manifest: InstallManifest = serde_json::from_slice(&bytes).map_err(|error| {
        VibexError::validation(
            "agent_install_manifest_invalid",
            "managed Agent manifest was invalid",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    if manifest.fingerprint != expected_fingerprint {
        return Err(VibexError::validation(
            "agent_install_fingerprint_mismatch",
            "managed Agent cache did not match the requested distribution",
        ));
    }
    if let Some(companion) = managed_npm_companion_for_registry_id(&manifest.registry_agent_id) {
        if manifest.runtime_version.is_none() {
            return Err(VibexError::validation(
                "agent_npm_runtime_version_missing",
                "managed npm companion version was missing from the installation",
            ));
        }
        ensure_regular_file(
            root,
            &npm_command_path(root, companion),
            "agent_npm_runtime_command_missing",
        )?;
    }
    let command = match manifest.launch {
        ManifestLaunch::Binary { command, args } => {
            let path = root.join(safe_relative_path(&command, "binary command")?);
            ensure_regular_file(root, &path, "agent_binary_missing")?;
            AgentCommandConfig {
                command: path.to_string_lossy().into_owned(),
                args,
            }
        }
        ManifestLaunch::Node { node, script, args } => {
            let node = PathBuf::from(node);
            let script = root.join(safe_relative_path(&script, "npm script")?);
            ensure_regular_file(root, &script, "agent_npm_bin_missing")?;
            if !node.is_file() {
                return Err(VibexError::validation(
                    "agent_node_runtime_missing",
                    "managed Node.js runtime is missing",
                ));
            }
            let mut launch_args = vec![script.to_string_lossy().into_owned()];
            launch_args.extend(args);
            AgentCommandConfig {
                command: node.to_string_lossy().into_owned(),
                args: launch_args,
            }
        }
        ManifestLaunch::Python {
            python,
            script,
            args,
        } => {
            let python = root.join(safe_relative_path(&python, "uvx Python runtime")?);
            ensure_managed_uv_python_for_install(root, &python)?;
            let script = root.join(safe_relative_path(&script, "uvx launcher")?);
            ensure_regular_file(root, &script, "agent_uvx_launcher_missing")?;
            let mut launch_args = vec![script.to_string_lossy().into_owned()];
            launch_args.extend(args);
            AgentCommandConfig {
                command: python.to_string_lossy().into_owned(),
                args: launch_args,
            }
        }
    };
    Ok(InstalledAgent {
        kind: manifest.distribution_kind,
        root: root.to_path_buf(),
        command,
    })
}

fn load_or_remove_cached_installation(
    root: &Path,
    expected_fingerprint: &str,
) -> VibexResult<Option<InstalledAgent>> {
    let metadata = match fs::symlink_metadata(root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(storage_error(
                "agent_install_cache_metadata_failed",
                "managed Agent installation cache could not be inspected",
                error,
            ));
        }
    };
    if metadata.file_type().is_dir()
        && let Ok(installed) = load_installed_agent(root, expected_fingerprint)
    {
        return Ok(Some(installed));
    }
    remove_path(root).map_err(|error| error.with_diagnostic("cacheKind", "agent-installation"))?;
    Ok(None)
}

fn remove_path(path: &Path) -> VibexResult<()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(storage_error(
                "agent_install_cache_metadata_failed",
                "managed Agent cache entry could not be inspected",
                error,
            ));
        }
    };
    let result = if metadata.file_type().is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    if let Err(error) = result {
        return Err(storage_error(
            "agent_install_cache_repair_failed",
            "invalid managed Agent cache entry could not be replaced",
            error,
        ));
    }
    Ok(())
}

fn record_has_usable_installation(record: &AgentManagedInstallationRecord) -> bool {
    record.state.has_usable_installation() && installation_files_are_usable(record)
}

fn managed_companion_installation_is_usable(
    agent_id: &AgentId,
    record: &AgentManagedInstallationRecord,
) -> bool {
    if latest_npm_companion(agent_id).is_none() {
        return true;
    }
    let Some(root) = record.install_root.as_deref().map(Path::new) else {
        return false;
    };
    let runtime_version_is_valid = read_manifest_runtime_version(root)
        .is_some_and(|version| semver::Version::parse(&version).is_ok());
    let runtime_command_is_valid = npm_companion_command(agent_id).is_some_and(|command| {
        ensure_regular_file(
            root,
            &npm_command_path(root, command),
            "agent_npm_runtime_command_missing",
        )
        .is_ok()
    });
    runtime_version_is_valid && runtime_command_is_valid
}

fn managed_uvx_runtime_dependencies_are_current(
    agent_id: &AgentId,
    record: &AgentManagedInstallationRecord,
) -> bool {
    let expected = managed_uvx_runtime_dependencies(agent_id)
        .into_iter()
        .map(|dependency| (dependency.name, dependency.version))
        .collect::<BTreeMap<_, _>>();
    if expected.is_empty() {
        return true;
    }
    let Some(root) = record.install_root.as_deref().map(Path::new) else {
        return false;
    };
    crate::bounded_fs::read_regular_file_nofollow_bounded(
        &root.join("vibex-install.json"),
        MAX_INSTALL_MANIFEST_FILE_BYTES,
    )
    .ok()
    .and_then(|bytes| serde_json::from_slice::<InstallManifest>(&bytes).ok())
    .is_some_and(|manifest| manifest.runtime_dependencies == expected)
}

fn windows_npm_installation_is_current(record: &AgentManagedInstallationRecord) -> bool {
    if !cfg!(windows) || record.state.distribution_kind != Some(AgentManagedDistributionKind::Npm) {
        return true;
    }
    let (Some(root), Some(command)) = (
        record.install_root.as_deref().map(Path::new),
        record.command.as_ref(),
    ) else {
        return false;
    };
    let launcher = root.join(NPM_COMPANION_LAUNCHER_NAME);
    let launcher_is_active = command
        .args
        .first()
        .is_some_and(|script| Path::new(script) == launcher.as_path());
    let launcher_is_current = crate::bounded_fs::read_regular_file_to_string_nofollow_bounded(
        &launcher,
        MAX_INSTALL_MANIFEST_FILE_BYTES,
    )
    .ok()
    .is_some_and(|source| source.contains(NPM_WINDOWS_CHILD_PROCESS_HOOK_NAME));
    let hook_is_current = crate::bounded_fs::read_regular_file_nofollow_bounded(
        &root.join(NPM_WINDOWS_CHILD_PROCESS_HOOK_NAME),
        MAX_INSTALL_MANIFEST_FILE_BYTES,
    )
    .ok()
    .is_some_and(|source| source == NPM_WINDOWS_CHILD_PROCESS_HOOK_SOURCE.as_bytes());
    launcher_is_active && launcher_is_current && hook_is_current
}

fn windows_uvx_installation_is_current(record: &AgentManagedInstallationRecord) -> bool {
    if !cfg!(windows) || record.state.distribution_kind != Some(AgentManagedDistributionKind::Uvx) {
        return true;
    }
    let (Some(root), Some(command)) = (
        record.install_root.as_deref().map(Path::new),
        record.command.as_ref(),
    ) else {
        return false;
    };
    let launcher = root.join(UVX_LAUNCHER_NAME);
    let launcher_is_active = command
        .args
        .first()
        .is_some_and(|script| Path::new(script) == launcher.as_path());
    let launcher_is_current = crate::bounded_fs::read_regular_file_to_string_nofollow_bounded(
        &launcher,
        MAX_INSTALL_MANIFEST_FILE_BYTES,
    )
    .ok()
    .is_some_and(|source| source.contains(UVX_WINDOWS_SUBPROCESS_HOOK_MARKER));
    launcher_is_active && launcher_is_current
}

fn installation_files_are_usable(record: &AgentManagedInstallationRecord) -> bool {
    record
        .install_root
        .as_deref()
        .is_some_and(|root| Path::new(root).is_dir())
        && record.command.as_ref().is_some_and(command_is_available)
}

fn installed_distribution_kind(root: &Path) -> Option<AgentManagedDistributionKind> {
    crate::bounded_fs::read_regular_file_nofollow_bounded(
        &root.join("vibex-install.json"),
        MAX_INSTALL_MANIFEST_FILE_BYTES,
    )
    .ok()
    .and_then(|bytes| serde_json::from_slice::<InstallManifest>(&bytes).ok())
    .map(|manifest| manifest.distribution_kind)
}

fn record_matches_distribution(
    record: &AgentManagedInstallationRecord,
    expected: AgentManagedDistributionKind,
) -> bool {
    record.state.distribution_kind == Some(expected)
        && record
            .install_root
            .as_deref()
            .is_some_and(|root| installed_distribution_kind(Path::new(root)) == Some(expected))
}

fn reject_semver_downgrade(installed: &str, available: &str) -> VibexResult<()> {
    let Some((installed_version, available_version)) = release_versions(installed, available)
    else {
        return Ok(());
    };
    if available_version < installed_version {
        return Err(VibexError::conflict(
            "agent_install_downgrade_rejected",
            "ACP Registry candidate is older than the installed Agent",
        )
        .with_diagnostic("installedVersion", installed.to_string())
        .with_diagnostic("availableVersion", available.to_string()));
    }
    Ok(())
}

pub(crate) fn version_is_newer(installed: &str, available: &str) -> bool {
    match release_versions(installed, available) {
        Some((installed, available)) => available > installed,
        None => installed != available,
    }
}

/// The comparable release pair for two version strings.
///
/// Cursor publishes `2026.10.14` in the Registry while the artifact it points
/// at is `2026.10.14-941492e`. `semver` parses the build suffix as a
/// **prerelease**, which sorts below the bare release, so comparing the raw
/// strings makes a real build look older than its own base — a spurious
/// downgrade rejection, or a missed update. A trailing short hex commit id is
/// therefore read as build metadata rather than as a pre-release stage.
fn release_versions(
    installed: &str,
    available: &str,
) -> Option<(semver::Version, semver::Version)> {
    Some((release_version(installed)?, release_version(available)?))
}

fn release_version(value: &str) -> Option<semver::Version> {
    let mut version = semver::Version::parse(value.trim()).ok()?;
    if !version.pre.is_empty()
        && version.pre.as_str().len() >= 7
        && version
            .pre
            .as_str()
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        version.pre = semver::Prerelease::EMPTY;
    }
    Some(version)
}

fn read_manifest_runtime_version(root: &Path) -> Option<String> {
    let bytes = crate::bounded_fs::read_regular_file_nofollow_bounded(
        &root.join("vibex-install.json"),
        MAX_INSTALL_MANIFEST_FILE_BYTES,
    )
    .ok()?;
    let manifest = serde_json::from_slice::<InstallManifest>(&bytes).ok()?;
    manifest.runtime_version
}

fn command_is_available(command: &AgentCommandConfig) -> bool {
    let program = Path::new(&command.command);
    let script_runtime = program.file_stem().is_some_and(|name| {
        matches!(
            name.to_string_lossy().as_ref(),
            "node" | "python" | "python3"
        )
    });
    program.is_file()
        && (!script_runtime
            || command
                .args
                .first()
                .is_some_and(|script| Path::new(script).is_file()))
}

fn distribution_fingerprint(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    format!("{:x}", hasher.finalize())
}

fn validate_https_url(value: &str, label: &str) -> VibexResult<Url> {
    let url = Url::parse(value).map_err(|error| {
        VibexError::validation(
            "agent_download_url_invalid",
            format!("{label} URL was invalid"),
        )
        .with_diagnostic("error", error.to_string())
    })?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(VibexError::validation(
            "agent_download_url_untrusted",
            format!("{label} URL must use HTTPS without embedded credentials"),
        ));
    }
    Ok(url)
}

fn validate_sha256(value: &str) -> VibexResult<String> {
    if is_sha256(value) {
        Ok(value.to_ascii_lowercase())
    } else {
        Err(VibexError::validation(
            "agent_binary_checksum_invalid",
            "Agent binary SHA-256 was invalid",
        ))
    }
}

fn optional_sha256(value: Option<&str>) -> VibexResult<Option<String>> {
    value
        .filter(|value| !value.is_empty())
        .map(validate_sha256)
        .transpose()
}

fn parse_sha256sums_for_asset(sums_text: &str, asset_name: &str) -> Option<String> {
    sums_text.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let digest = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        (name == asset_name).then(|| digest.to_string())
    })
}

fn parse_uv_release_checksum(bytes: &[u8], filename: &str) -> VibexResult<String> {
    let text = std::str::from_utf8(bytes).map_err(|error| {
        VibexError::validation(
            "agent_uv_checksum_invalid",
            "uv checksum response was not UTF-8",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let checksum = text
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let checksum = fields.next()?;
            let artifact = fields.next()?.trim_start_matches('*');
            (artifact == filename && fields.next().is_none()).then_some(checksum)
        })
        .next()
        .ok_or_else(|| {
            VibexError::validation(
                "agent_uv_checksum_missing",
                "uv checksum response did not include the requested archive",
            )
        })?;
    validate_sha256(checksum)
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn validate_safe_segment(value: &str, label: &str) -> VibexResult<()> {
    if value.is_empty()
        || value == "."
        || value == ".."
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'+'))
    {
        return Err(VibexError::validation(
            "agent_install_path_segment_invalid",
            format!("{label} was not a safe path segment"),
        ));
    }
    Ok(())
}

fn safe_relative_path(value: &str, label: &str) -> VibexResult<PathBuf> {
    let path = Path::new(value);
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(VibexError::validation(
                    "agent_install_relative_path_invalid",
                    format!("{label} escaped the managed installation"),
                ));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(VibexError::validation(
            "agent_install_relative_path_empty",
            format!("{label} was empty"),
        ));
    }
    Ok(clean)
}

fn ensure_regular_file(root: &Path, path: &Path, code: &str) -> VibexResult<()> {
    if !path.starts_with(root) || !path.is_file() {
        return Err(VibexError::validation(
            code,
            "managed Agent executable was missing",
        ));
    }
    let canonical_root = fs::canonicalize(root).map_err(|error| {
        storage_error(
            "agent_install_root_canonicalize_failed",
            "managed Agent root could not be verified",
            error,
        )
    })?;
    let canonical_path = fs::canonicalize(path).map_err(|error| {
        storage_error(
            "agent_install_file_canonicalize_failed",
            "managed Agent executable could not be verified",
            error,
        )
    })?;
    if !canonical_path.starts_with(canonical_root) {
        return Err(VibexError::validation(
            "agent_install_symlink_escape",
            "managed Agent executable escaped its installation",
        ));
    }
    Ok(())
}

fn publish_staging(staging: &Path, target: &Path) -> VibexResult<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            storage_error(
                "agent_install_parent_create_failed",
                "managed Agent version directory could not be created",
                error,
            )
        })?;
    }
    if target.exists() {
        fs::remove_dir_all(staging).map_err(|error| {
            storage_error(
                "agent_install_staging_cleanup_failed",
                "redundant managed Agent staging directory could not be removed",
                error,
            )
        })?;
        return Ok(());
    }
    fs::rename(staging, target).map_err(|error| {
        storage_error(
            "agent_install_publish_failed",
            "verified Agent installation could not be published",
            error,
        )
    })
}

#[cfg(test)]
fn extract_archive(archive: &Path, source_url: &str, destination: &Path) -> VibexResult<()> {
    extract_archive_with_raw_target_with_progress(archive, source_url, destination, None, None)
}

fn extract_archive_with_progress(
    archive: &Path,
    source_url: &str,
    destination: &Path,
    on_progress: Option<ExtractProgressCallback>,
) -> VibexResult<()> {
    extract_archive_with_raw_target_with_progress(
        archive,
        source_url,
        destination,
        None,
        on_progress,
    )
}

fn extract_archive_with_raw_target_with_progress(
    archive: &Path,
    source_url: &str,
    destination: &Path,
    raw_target_rel: Option<&Path>,
    on_progress: Option<ExtractProgressCallback>,
) -> VibexResult<()> {
    let url = Url::parse(source_url).map_err(|error| {
        VibexError::validation("agent_archive_url_invalid", "Agent archive URL was invalid")
            .with_diagnostic("error", error.to_string())
    })?;
    let path = url.path().to_ascii_lowercase();
    if path.ends_with(".tar.gz") || path.ends_with(".tgz") {
        extract_tar_gz_with_progress(archive, destination, on_progress)
    } else if path.ends_with(".tar.bz2") || path.ends_with(".tbz2") {
        extract_tar_bz2_with_progress(archive, destination, on_progress)
    } else if path.ends_with(".zip") {
        extract_zip_with_progress(archive, destination, on_progress)
    } else if [
        ".dmg",
        ".pkg",
        ".deb",
        ".rpm",
        ".msi",
        ".appimage",
        ".tar.xz",
        ".txz",
        ".tar",
        ".gz",
        ".bz2",
        ".xz",
        ".7z",
    ]
    .iter()
    .any(|suffix| path.ends_with(suffix))
    {
        Err(VibexError::capability(
            "agent_archive_format_unsupported",
            "Agent archive format is not supported",
        ))
    } else {
        let target = if let Some(rel) = raw_target_rel {
            let path = destination.join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|error| {
                    storage_error(
                        "agent_raw_binary_parent_failed",
                        "raw Agent binary parent directory could not be created",
                        error,
                    )
                })?;
            }
            path
        } else {
            let name = url
                .path_segments()
                .and_then(|mut segments| segments.rfind(|part| !part.is_empty()))
                .ok_or_else(|| {
                    VibexError::validation(
                        "agent_archive_filename_missing",
                        "raw Agent binary URL had no filename",
                    )
                })?;
            validate_safe_segment(name, "raw Agent binary filename")?;
            destination.join(name)
        };
        fs::copy(archive, target).map_err(|error| {
            storage_error(
                "agent_raw_binary_copy_failed",
                "raw Agent binary could not be staged",
                error,
            )
        })?;
        Ok(())
    }
}

pub(super) fn extract_tar_gz_with_progress(
    archive: &Path,
    destination: &Path,
    on_progress: Option<ExtractProgressCallback>,
) -> VibexResult<()> {
    let file = open_archive(archive)?;
    let total_bytes = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    let reader = ProgressReader::new(file, total_bytes, on_progress);
    extract_tar(GzDecoder::new(reader), destination)
}

fn extract_tar_gz_strip(
    archive: &Path,
    destination: &Path,
    strip_components: usize,
) -> VibexResult<()> {
    let file = open_archive(archive)?;
    extract_tar_with_strip(GzDecoder::new(file), destination, strip_components)
}

fn extract_tar_bz2_with_progress(
    archive: &Path,
    destination: &Path,
    on_progress: Option<ExtractProgressCallback>,
) -> VibexResult<()> {
    let file = open_archive(archive)?;
    let total_bytes = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    let reader = ProgressReader::new(file, total_bytes, on_progress);
    extract_tar(BzDecoder::new(reader), destination)
}

fn open_archive(archive: &Path) -> VibexResult<File> {
    File::open(archive).map_err(|error| {
        storage_error(
            "agent_archive_open_failed",
            "Agent archive could not be opened",
            error,
        )
    })
}

fn extract_tar(reader: impl Read, destination: &Path) -> VibexResult<()> {
    extract_tar_with_strip(reader, destination, 0)
}

fn extract_tar_with_strip(
    reader: impl Read,
    destination: &Path,
    strip_components: usize,
) -> VibexResult<()> {
    extract_tar_with_strip_and_limit(
        reader,
        destination,
        strip_components,
        ARCHIVE_MAX_UNPACKED_BYTES,
    )
}

fn create_archive_output_file(path: &Path) -> io::Result<File> {
    #[cfg(not(unix))]
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing to overwrite symlink at archive output path",
        ));
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

fn extract_tar_with_strip_and_limit(
    reader: impl Read,
    destination: &Path,
    strip_components: usize,
    max_unpacked_bytes: u64,
) -> VibexResult<()> {
    // On Windows, archives such as DeepSeek Harness's standalone runtime carry
    // nested paths that exceed the legacy 260-character MAX_PATH ceiling.
    // Canonicalizing the destination directory yields an extended-length
    // verbatim path (`\\?\...`), allowing all child directories and files to
    // unpack without requiring a longPathAware manifest or registry toggle.
    #[cfg(windows)]
    let destination = {
        fs::create_dir_all(destination).map_err(|error| {
            storage_error(
                "agent_archive_directory_failed",
                "Agent archive directory could not be created",
                error,
            )
        })?;
        fs::canonicalize(destination).unwrap_or_else(|_| destination.to_path_buf())
    };
    #[cfg(not(windows))]
    let destination = destination.to_path_buf();

    let max_stream_bytes = max_unpacked_bytes
        .saturating_mul(2)
        .saturating_add(16 * 1024 * 1024);
    let limited = reader.take(max_stream_bytes.saturating_add(1));
    let mut archive = tar::Archive::new(limited);
    let mut loop_error: Option<VibexError> = None;
    {
        let entries = archive.entries().map_err(|error| {
            storage_error(
                "agent_archive_read_failed",
                "Agent tar archive could not be read",
                error,
            )
        })?;
        let mut entry_count = 0_usize;
        let mut unpacked_bytes = 0_u64;
        for entry in entries {
            let mut entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    loop_error = Some(storage_error(
                        "agent_archive_entry_invalid",
                        "Agent tar entry was invalid",
                        error,
                    ));
                    break;
                }
            };
            entry_count = entry_count.saturating_add(1);
            check_archive_budget_with_limit(entry_count, unpacked_bytes, max_unpacked_bytes)?;
            let relative = match entry.path() {
                Ok(path) => path,
                Err(error) => {
                    loop_error = Some(storage_error(
                        "agent_archive_path_invalid",
                        "Agent tar entry path was invalid",
                        error,
                    ));
                    break;
                }
            };
            let kind = entry.header().entry_type();
            let relative = match safe_relative_path(&relative.to_string_lossy(), "archive entry") {
                Ok(relative) => relative,
                // Release tarballs commonly begin with a `./` directory record. It has no
                // destination-relative name, but is safe to ignore as a directory only.
                Err(_error)
                    if kind.is_dir()
                        && relative
                            .components()
                            .all(|component| matches!(component, Component::CurDir)) =>
                {
                    continue;
                }
                Err(error) => return Err(error),
            };
            let relative = if strip_components > 0 {
                let stripped: PathBuf = relative.components().skip(strip_components).collect();
                if stripped.as_os_str().is_empty() {
                    continue;
                }
                stripped
            } else {
                relative
            };
            let output = destination.join(relative);
            if kind.is_dir() {
                fs::create_dir_all(&output).map_err(|error| {
                    storage_error(
                        "agent_archive_directory_failed",
                        "Agent archive directory could not be created",
                        error,
                    )
                })?;
            } else if kind.is_file() {
                let declared_size = entry.size();
                let prospective_bytes =
                    unpacked_bytes.checked_add(declared_size).ok_or_else(|| {
                        VibexError::validation(
                            "agent_archive_unpacked_too_large",
                            "Agent archive expanded beyond the allowed size",
                        )
                    })?;
                check_archive_budget_with_limit(
                    entry_count,
                    prospective_bytes,
                    max_unpacked_bytes,
                )?;
                let remaining_budget = max_unpacked_bytes.saturating_sub(unpacked_bytes);
                if let Some(parent) = output.parent() {
                    fs::create_dir_all(parent).map_err(|error| {
                        storage_error(
                            "agent_archive_directory_failed",
                            "Agent archive directory could not be created",
                            error,
                        )
                    })?;
                }
                let mut output_file = create_archive_output_file(&output).map_err(|error| {
                    storage_error(
                        "agent_archive_extract_failed",
                        "Agent tar entry could not be extracted",
                        error,
                    )
                })?;
                let actual_bytes = match copy_bounded_to_budget(
                    &mut entry,
                    &mut output_file,
                    remaining_budget,
                    "agent_archive_extract_failed",
                    "Agent tar entry could not be extracted",
                ) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        drop(output_file);
                        let _ = fs::remove_file(&output);
                        loop_error = Some(error);
                        break;
                    }
                };
                #[cfg(unix)]
                if let Ok(mode) = entry.header().mode() {
                    use std::os::unix::fs::PermissionsExt as _;
                    let sanitized_mode = mode & 0o777;
                    if sanitized_mode != 0
                        && let Err(error) =
                            output_file.set_permissions(fs::Permissions::from_mode(sanitized_mode))
                    {
                        drop(output_file);
                        let _ = fs::remove_file(&output);
                        return Err(storage_error(
                            "agent_archive_extract_failed",
                            "Agent tar entry permissions could not be applied",
                            error,
                        ));
                    }
                }
                drop(output_file);
                let charged_bytes = actual_bytes.max(declared_size);
                unpacked_bytes = unpacked_bytes.checked_add(charged_bytes).ok_or_else(|| {
                    VibexError::validation(
                        "agent_archive_unpacked_too_large",
                        "Agent archive expanded beyond the allowed size",
                    )
                })?;
                check_archive_budget_with_limit(entry_count, unpacked_bytes, max_unpacked_bytes)?;
            } else if entry.size() > max_unpacked_bytes.saturating_sub(unpacked_bytes) {
                return Err(VibexError::validation(
                    "agent_archive_unpacked_too_large",
                    "Agent archive expanded beyond the allowed size",
                ));
            }
        }
    }

    let mut limited = archive.into_inner();
    if limited.limit() == 0 {
        return Err(VibexError::validation(
            "agent_archive_unpacked_too_large",
            "Agent archive expanded beyond the allowed size",
        ));
    }
    if let Some(error) = loop_error {
        return Err(error);
    }

    let drain_result = io::copy(&mut limited, &mut io::sink());
    if limited.limit() == 0 {
        return Err(VibexError::validation(
            "agent_archive_unpacked_too_large",
            "Agent archive expanded beyond the allowed size",
        ));
    }
    drain_result.map_err(|error| {
        storage_error(
            "agent_archive_read_failed",
            "Agent tar archive could not be read",
            error,
        )
    })?;
    Ok(())
}

fn extract_zip_with_progress(
    archive: &Path,
    destination: &Path,
    on_progress: Option<ExtractProgressCallback>,
) -> VibexResult<()> {
    extract_zip_with_progress_and_limit(
        archive,
        destination,
        on_progress,
        ARCHIVE_MAX_UNPACKED_BYTES,
    )
}

fn extract_zip_with_progress_and_limit(
    archive: &Path,
    destination: &Path,
    on_progress: Option<ExtractProgressCallback>,
    max_unpacked_bytes: u64,
) -> VibexResult<()> {
    let file = open_archive(archive)?;
    let mut archive = zip::ZipArchive::new(file).map_err(|error| {
        VibexError::validation("agent_zip_invalid", "Agent zip archive was invalid")
            .with_diagnostic("error", error.to_string())
    })?;
    let total_entries = archive.len() as u64;
    let mut unpacked_bytes = 0_u64;
    for index in 0..archive.len() {
        let entry_count = index.saturating_add(1);
        check_archive_budget_with_limit(entry_count, unpacked_bytes, max_unpacked_bytes)?;
        let mut entry = archive.by_index(index).map_err(|error| {
            VibexError::validation("agent_zip_entry_invalid", "Agent zip entry was invalid")
                .with_diagnostic("error", error.to_string())
        })?;
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            if let Some(callback) = on_progress.as_ref() {
                callback((index + 1) as u64, total_entries);
            }
            continue;
        }
        let relative = entry.enclosed_name().ok_or_else(|| {
            VibexError::validation(
                "agent_zip_path_escape",
                "Agent zip entry escaped the installation",
            )
        })?;
        let output = destination.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(&output).map_err(|error| {
                storage_error(
                    "agent_archive_directory_failed",
                    "Agent archive directory could not be created",
                    error,
                )
            })?;
            if let Some(callback) = on_progress.as_ref() {
                callback((index + 1) as u64, total_entries);
            }
            continue;
        }
        let declared_size = entry.size();
        let prospective_bytes = unpacked_bytes.checked_add(declared_size).ok_or_else(|| {
            VibexError::validation(
                "agent_archive_unpacked_too_large",
                "Agent archive expanded beyond the allowed size",
            )
        })?;
        check_archive_budget_with_limit(entry_count, prospective_bytes, max_unpacked_bytes)?;
        let remaining_budget = max_unpacked_bytes.saturating_sub(unpacked_bytes);
        if let Some(parent) = output.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                storage_error(
                    "agent_archive_directory_failed",
                    "Agent archive directory could not be created",
                    error,
                )
            })?;
        }
        let mut output_file = create_archive_output_file(&output).map_err(|error| {
            storage_error(
                "agent_zip_output_failed",
                "Agent zip output file could not be created",
                error,
            )
        })?;
        let actual_bytes = match copy_bounded_to_budget(
            &mut entry,
            &mut output_file,
            remaining_budget,
            "agent_zip_extract_failed",
            "Agent zip entry could not be extracted",
        ) {
            Ok(bytes) => bytes,
            Err(error) => {
                drop(output_file);
                let _ = fs::remove_file(&output);
                return Err(error);
            }
        };
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode()
            && let Err(error) = {
                use std::os::unix::fs::PermissionsExt as _;
                output_file.set_permissions(fs::Permissions::from_mode(mode & 0o777))
            }
        {
            drop(output_file);
            let _ = fs::remove_file(&output);
            return Err(storage_error(
                "agent_zip_permissions_failed",
                "Agent zip permissions could not be applied",
                error,
            ));
        }
        drop(output_file);
        let charged_bytes = actual_bytes.max(declared_size);
        unpacked_bytes = unpacked_bytes.checked_add(charged_bytes).ok_or_else(|| {
            VibexError::validation(
                "agent_archive_unpacked_too_large",
                "Agent archive expanded beyond the allowed size",
            )
        })?;
        check_archive_budget_with_limit(entry_count, unpacked_bytes, max_unpacked_bytes)?;
        if let Some(callback) = on_progress.as_ref() {
            callback((index + 1) as u64, total_entries);
        }
    }
    Ok(())
}

fn copy_bounded_to_budget(
    reader: &mut impl Read,
    writer: &mut impl Write,
    remaining_budget: u64,
    extract_error_code: &'static str,
    extract_error_message: &'static str,
) -> VibexResult<u64> {
    let mut copied = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        // Read at most `remaining_budget - copied + 1` bytes so we detect
        // overflow immediately without writing past `remaining_budget`.
        let max_to_read = remaining_budget
            .saturating_sub(copied)
            .saturating_add(1)
            .min(buffer.len() as u64) as usize;
        let read = match reader.read(&mut buffer[..max_to_read]) {
            Ok(0) => return Ok(copied),
            Ok(n) => n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                return Err(storage_error(
                    extract_error_code,
                    extract_error_message,
                    error,
                ));
            }
        };
        let allowed_to_write = remaining_budget.saturating_sub(copied);
        if read as u64 > allowed_to_write {
            return Err(VibexError::validation(
                "agent_archive_unpacked_too_large",
                "Agent archive expanded beyond the allowed size",
            ));
        }
        writer
            .write_all(&buffer[..read])
            .map_err(|error| storage_error(extract_error_code, extract_error_message, error))?;
        copied = copied.saturating_add(read as u64);
    }
}

#[cfg(test)]
fn check_archive_budget(entry_count: usize, unpacked_bytes: u64) -> VibexResult<()> {
    check_archive_budget_with_limit(entry_count, unpacked_bytes, ARCHIVE_MAX_UNPACKED_BYTES)
}

fn check_archive_budget_with_limit(
    entry_count: usize,
    unpacked_bytes: u64,
    max_unpacked_bytes: u64,
) -> VibexResult<()> {
    if entry_count > ARCHIVE_MAX_ENTRIES {
        return Err(VibexError::validation(
            "agent_archive_too_many_entries",
            "Agent archive contained too many entries",
        ));
    }
    if unpacked_bytes > max_unpacked_bytes {
        return Err(VibexError::validation(
            "agent_archive_unpacked_too_large",
            "Agent archive expanded beyond the allowed size",
        ));
    }
    Ok(())
}

#[cfg_attr(not(unix), allow(unused_variables))]
fn make_executable(path: &Path) -> VibexResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut permissions = fs::metadata(path)
            .map_err(|error| {
                storage_error(
                    "agent_binary_metadata_failed",
                    "Agent binary metadata could not be read",
                    error,
                )
            })?
            .permissions();
        permissions.set_mode(permissions.mode() | 0o700);
        fs::set_permissions(path, permissions).map_err(|error| {
            storage_error(
                "agent_binary_permissions_failed",
                "Agent binary could not be made executable",
                error,
            )
        })?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
async fn install_kiro_macos(
    archive: &Path,
    staging: &Path,
    cli_path: Option<&str>,
) -> VibexResult<PathBuf> {
    let relative_cli = safe_relative_path(
        cli_path.ok_or_else(|| {
            VibexError::validation(
                "agent_kiro_cli_path_missing",
                "Kiro CLI macOS manifest did not provide a CLI path",
            )
        })?,
        "Kiro CLI path",
    )?;
    let mount = staging.join("kiro-mount");
    fs::create_dir_all(&mount).map_err(|error| {
        storage_error(
            "agent_kiro_mount_create_failed",
            "Kiro CLI DMG mount directory could not be created",
            error,
        )
    })?;
    let mut attach = Command::new("hdiutil");
    attach
        .arg("attach")
        .arg("-nobrowse")
        .arg("-readonly")
        .arg("-mountpoint")
        .arg(&mount)
        .arg(archive)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    run_install_command(
        attach,
        "agent_kiro_mount_timeout",
        "agent_kiro_mount_spawn_failed",
        "agent_kiro_mount_failed",
        "Kiro CLI DMG could not be mounted",
    )
    .await?;

    let mut source_app = None;
    if let Ok(entries) = fs::read_dir(&mount) {
        for entry in entries.flatten() {
            let candidate = entry.path();
            if candidate
                .extension()
                .is_some_and(|extension| extension == "app")
            {
                let path = candidate.join(&relative_cli);
                if path.is_file() {
                    source_app = Some(candidate);
                    break;
                }
            }
        }
    }
    let destination_app = staging.join("Kiro CLI.app");
    let destination = destination_app.join(&relative_cli);
    let copy_result = if let Some(source_app) = source_app {
        let mut copy = Command::new("ditto");
        copy.arg(source_app)
            .arg(&destination_app)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        run_install_command(
            copy,
            "agent_kiro_bundle_copy_timeout",
            "agent_kiro_bundle_copy_spawn_failed",
            "agent_kiro_bundle_copy_failed",
            "Kiro CLI app bundle could not be copied from the DMG",
        )
        .await
        .map(|()| destination.clone())
    } else {
        Err(VibexError::validation(
            "agent_kiro_binary_missing",
            "Kiro CLI DMG did not contain the manifest CLI path",
        ))
    };
    let mut detach = Command::new("hdiutil");
    detach
        .arg("detach")
        .arg(&mount)
        .arg("-force")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let detach_result = run_install_command(
        detach,
        "agent_kiro_unmount_timeout",
        "agent_kiro_unmount_spawn_failed",
        "agent_kiro_unmount_failed",
        "Kiro CLI DMG could not be unmounted",
    )
    .await;
    copy_result.and(detach_result.map(|()| destination))
}

#[cfg(target_os = "windows")]
async fn install_kiro_windows(archive: &Path, staging: &Path) -> VibexResult<PathBuf> {
    let extraction = staging.join("kiro-msi");
    fs::create_dir_all(&extraction).map_err(|error| {
        storage_error(
            "agent_kiro_msi_directory_failed",
            "Kiro CLI MSI extraction directory could not be created",
            error,
        )
    })?;
    let target = format!("TARGETDIR={}", extraction.to_string_lossy());
    let mut command = Command::new("msiexec");
    command
        .arg("/a")
        .arg(archive)
        .arg("/qn")
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    run_install_command(
        command,
        "agent_kiro_msi_timeout",
        "agent_kiro_msi_spawn_failed",
        "agent_kiro_msi_failed",
        "Kiro CLI MSI extraction failed",
    )
    .await?;
    find_file_named(&extraction, "kiro-cli.exe").ok_or_else(|| {
        VibexError::validation(
            "agent_kiro_binary_missing",
            "Kiro CLI MSI did not contain kiro-cli.exe",
        )
    })
}

// Only the Windows installer unpacks an archive and then hunts for the binary
// inside it; macOS installs from the extracted layout it already knows. Gating
// this on macOS too left it dead code there, which the quality gate rejects.
#[cfg(target_os = "windows")]
fn find_file_named(root: &Path, name: &str) -> Option<PathBuf> {
    let mut pending = vec![root.to_path_buf()];
    let mut inspected = 0_usize;
    while let Some(path) = pending.pop() {
        inspected = inspected.saturating_add(1);
        if inspected > ARCHIVE_MAX_ENTRIES {
            return None;
        }
        let metadata = fs::symlink_metadata(&path).ok()?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_file() {
            if path
                .file_name()
                .is_some_and(|value| value.to_string_lossy().eq_ignore_ascii_case(name))
            {
                return Some(path);
            }
            continue;
        }
        for entry in fs::read_dir(path).ok()?.flatten() {
            pending.push(entry.path());
        }
    }
    None
}

fn sha256_file(path: &Path) -> VibexResult<String> {
    let mut file = File::open(path).map_err(|error| {
        storage_error(
            "agent_cache_read_failed",
            "Agent cache entry could not be read",
            error,
        )
    })?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024].into_boxed_slice();
    loop {
        let read = file.read(&mut buffer).map_err(|error| {
            storage_error(
                "agent_cache_read_failed",
                "Agent cache entry could not be read",
                error,
            )
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

const MAX_REGISTRY_CACHE_FILE_BYTES: usize = 16 * 1024 * 1024;
const MAX_REGISTRY_METADATA_FILE_BYTES: usize = 64 * 1024;

fn read_registry_cache_bytes(path: &Path) -> Option<Vec<u8>> {
    crate::bounded_fs::read_regular_file_nofollow_bounded(path, MAX_REGISTRY_CACHE_FILE_BYTES).ok()
}

fn registry_cache_is_fresh(path: &Path, now: i64) -> bool {
    registry_cache_fetched_at_ms(path)
        .and_then(|fetched_at_ms| now.checked_sub(fetched_at_ms))
        .is_some_and(|age| (0..=REGISTRY_CACHE_MAX_AGE_MS).contains(&age))
}

fn registry_cache_fetched_at_ms(path: &Path) -> Option<i64> {
    crate::bounded_fs::read_regular_file_nofollow_bounded(path, MAX_REGISTRY_METADATA_FILE_BYTES)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<RegistryCacheMetadata>(&bytes).ok())
        .map(|metadata| metadata.fetched_at_ms)
}

fn strip_archive_suffix(filename: &str) -> &str {
    filename
        .strip_suffix(".tar.gz")
        .or_else(|| filename.strip_suffix(".tgz"))
        .or_else(|| filename.strip_suffix(".tar.bz2"))
        .or_else(|| filename.strip_suffix(".tbz2"))
        .or_else(|| filename.strip_suffix(".zip"))
        .unwrap_or(filename)
}

fn write_json_private(path: &Path, value: &impl Serialize) -> VibexResult<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| {
        VibexError::storage(
            "agent_install_manifest_encode_failed",
            "managed Agent metadata could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    write_private_file(path, &bytes)
}

fn write_json_private_atomic(path: &Path, value: &impl Serialize) -> VibexResult<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| {
        VibexError::storage(
            "agent_install_metadata_encode_failed",
            "managed Agent metadata could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    write_private_file_atomic(path, &bytes)
}

fn write_private_file(path: &Path, bytes: &[u8]) -> VibexResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            storage_error(
                "agent_install_directory_create_failed",
                "managed Agent directory could not be created",
                error,
            )
        })?;
    }
    let mut file = File::create(path).map_err(|error| {
        storage_error(
            "agent_install_file_create_failed",
            "managed Agent file could not be created",
            error,
        )
    })?;
    file.write_all(bytes).map_err(|error| {
        storage_error(
            "agent_install_file_write_failed",
            "managed Agent file could not be written",
            error,
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|error| {
            storage_error(
                "agent_install_file_permissions_failed",
                "managed Agent file permissions could not be restricted",
                error,
            )
        })?;
    }
    Ok(())
}

fn write_private_file_atomic(path: &Path, bytes: &[u8]) -> VibexResult<()> {
    let parent = path.parent().ok_or_else(|| {
        VibexError::validation(
            "agent_install_atomic_parent_missing",
            "managed Agent metadata path had no parent",
        )
    })?;
    fs::create_dir_all(parent).map_err(|error| {
        storage_error(
            "agent_install_directory_create_failed",
            "managed Agent directory could not be created",
            error,
        )
    })?;
    let temp = parent.join(format!(
        ".metadata-{}-{}",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let mut temp_guard = TempFileGuard::new(temp.clone());
    write_private_file(&temp, bytes)?;
    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(path).map_err(|error| {
            storage_error(
                "agent_install_metadata_replace_failed",
                "old managed Agent metadata could not be replaced",
                error,
            )
        })?;
    }
    fs::rename(&temp, path).map_err(|error| {
        storage_error(
            "agent_install_metadata_publish_failed",
            "managed Agent metadata could not be published",
            error,
        )
    })?;
    temp_guard.disarm();
    Ok(())
}

fn storage_error(code: &str, message: &str, error: impl ToString) -> VibexError {
    VibexError::storage(code, message).with_diagnostic("error", error.to_string())
}

fn process_error(code: &str, message: &str, error: impl ToString) -> VibexError {
    VibexError::process(code, message).with_diagnostic("error", error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn agent_operation_locks_only_serialize_the_same_agent() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("vibex.db");
        let root = temp.path().join("managed-agents");
        let service =
            AgentInstallService::new(&db_path, &root, ProviderConfigService::new(&db_path))
                .unwrap();
        let codex = AgentId::parse("codex").unwrap();
        let claude = AgentId::parse("claude").unwrap();

        let codex_guard = service.acquire_agent_operation(&codex).await;
        let waiting_service = service.clone();
        let waiting_codex = codex.clone();
        let same_agent = tokio::spawn(async move {
            waiting_service
                .acquire_agent_operation(&waiting_codex)
                .await
        });
        tokio::task::yield_now().await;
        assert!(!same_agent.is_finished());

        let claude_guard = tokio::time::timeout(
            Duration::from_millis(250),
            service.acquire_agent_operation(&claude),
        )
        .await
        .expect("a different Agent operation must not wait for Codex");
        assert!(!same_agent.is_finished());

        drop(claude_guard);
        drop(codex_guard);
        let same_agent_guard = tokio::time::timeout(Duration::from_millis(250), same_agent)
            .await
            .expect("the queued Codex operation should resume")
            .expect("the queued Codex operation task should complete");
        drop(same_agent_guard);
    }

    #[cfg(unix)]
    fn write_version_probe(path: &Path, version: &str) {
        use std::os::unix::fs::PermissionsExt as _;

        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then printf '%s\\n' '{version}'; exit 0; fi\nexit 1\n"
        );
        fs::write(path, script).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[cfg(unix)]
    fn write_uv_version_probe(path: &Path, version: &str) {
        use std::os::unix::fs::PermissionsExt as _;

        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then printf '%s\\n' 'uv {version}'; exit 0; fi\nexit 1\n"
        );
        fs::write(path, script).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn node_runtime_selection_prefers_valid_explicit_candidate() {
        let temp = tempfile::tempdir().unwrap();
        let explicit_node = temp.path().join("explicit-node");
        let explicit_npm = temp.path().join("explicit-npm");
        let system_node = temp.path().join("system-node");
        let system_npm = temp.path().join("system-npm");
        write_version_probe(&explicit_node, "v22.14.0");
        write_version_probe(&explicit_npm, "10.9.2");
        write_version_probe(&system_node, "v22.13.0");
        write_version_probe(&system_npm, "10.9.1");

        let options = AgentNodeRuntimeOptions {
            node_path: Some(explicit_node.clone()),
            npm_path: Some(explicit_npm),
        };
        let candidates = node_runtime_candidates(&options, Some(system_node), Some(system_npm));
        let runtime = select_valid_external_node_runtime(candidates, &MINIMUM_NODE_VERSION)
            .await
            .expect("explicit runtime should be selected");
        assert_eq!(runtime.source, NodeRuntimeSource::Explicit);
        assert_eq!(runtime.node, explicit_node);
        assert_eq!(runtime.version, semver::Version::new(22, 14, 0));
    }

    /// The durable ACP command must survive a restart from a new shell: the
    /// pinned entry keeps its path while the runtime behind it is refreshed.
    #[cfg(unix)]
    #[test]
    fn external_node_is_pinned_to_a_stable_entry_point() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("vibex-root");
        let first = temp.path().join("shell-a/node");
        let second = temp.path().join("shell-b/node");
        fs::create_dir_all(first.parent().unwrap()).unwrap();
        fs::create_dir_all(second.parent().unwrap()).unwrap();
        fs::write(&first, b"node").unwrap();
        fs::write(&second, b"node").unwrap();

        let link = stable_external_node_link(&root, &first).expect("the link is created");
        assert!(link.is_file());
        assert_eq!(fs::read_link(&link).unwrap(), first);

        // Re-resolving the same binary keeps the link untouched ...
        assert_eq!(stable_external_node_link(&root, &first).unwrap(), link);
        // ... while a new shell-scoped path re-points the same stable entry.
        assert_eq!(stable_external_node_link(&root, &second).unwrap(), link);
        assert_eq!(fs::read_link(&link).unwrap(), second);
        assert!(link.starts_with(&root));

        // A runtime that is already gone cannot be pinned.
        assert!(stable_external_node_link(&root, &temp.path().join("gone/node")).is_none());
    }

    #[test]
    fn install_fingerprint_ignores_the_shell_scoped_npm_path() {
        let version = semver::Version::new(22, 14, 0);
        let node = PathBuf::from("/opt/vibex/runtimes/node/external/bin/node");
        let runtime = |npm: &str| NodeRuntime {
            node: node.clone(),
            npm: NpmLauncher::Executable(PathBuf::from(npm)),
            version: version.clone(),
            source: NodeRuntimeSource::System,
        };
        assert_eq!(
            runtime("/run/user/1000/fnm_multishells/1/bin/npm").fingerprint_identity(),
            runtime("/run/user/1000/fnm_multishells/2/bin/npm").fingerprint_identity(),
            "a relocated npm must not force a reinstall of an intact Agent"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn invalid_explicit_node_falls_back_to_valid_system_runtime() {
        let temp = tempfile::tempdir().unwrap();
        let explicit_node = temp.path().join("explicit-node");
        let explicit_npm = temp.path().join("explicit-npm");
        let system_node = temp.path().join("system-node");
        let system_npm = temp.path().join("system-npm");
        write_version_probe(&explicit_node, "v18.20.4");
        write_version_probe(&explicit_npm, "10.9.2");
        write_version_probe(&system_node, "v22.14.0");
        write_version_probe(&system_npm, "10.9.2");

        let options = AgentNodeRuntimeOptions {
            node_path: Some(explicit_node),
            npm_path: Some(explicit_npm),
        };
        let runtime = select_valid_external_node_runtime(
            node_runtime_candidates(&options, Some(system_node.clone()), Some(system_npm)),
            &MINIMUM_NODE_VERSION,
        )
        .await
        .expect("system runtime should be selected");
        assert_eq!(runtime.source, NodeRuntimeSource::System);
        assert_eq!(runtime.node, system_node);
        assert_eq!(runtime.version, semver::Version::new(22, 14, 0));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn invalid_explicit_and_system_runtime_candidates_allow_managed_fallback() {
        let temp = tempfile::tempdir().unwrap();
        let explicit_node = temp.path().join("explicit-node");
        let explicit_npm = temp.path().join("explicit-npm");
        let system_node = temp.path().join("system-node");
        let system_npm = temp.path().join("system-npm");
        write_version_probe(&explicit_node, "v18.20.4");
        write_version_probe(&explicit_npm, "10.9.2");
        write_version_probe(&system_node, "v20.19.0");
        write_version_probe(&system_npm, "10.9.2");

        let options = AgentNodeRuntimeOptions {
            node_path: Some(explicit_node),
            npm_path: Some(explicit_npm),
        };
        assert!(
            select_valid_external_node_runtime(
                node_runtime_candidates(&options, Some(system_node), Some(system_npm)),
                &MINIMUM_NODE_VERSION,
            )
            .await
            .is_none()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn uv_runtime_selection_prefers_valid_explicit_candidate() {
        let temp = tempfile::tempdir().unwrap();
        let explicit_uv = temp.path().join("explicit-uv");
        let system_uv = temp.path().join("system-uv");
        write_uv_version_probe(&explicit_uv, "0.11.4");
        write_uv_version_probe(&system_uv, "0.10.0");

        let runtime = select_valid_external_uv_runtime(uv_runtime_candidates(
            &AgentUvRuntimeOptions {
                uv_path: Some(explicit_uv.clone()),
            },
            Some(system_uv),
        ))
        .await
        .expect("explicit uv runtime should be selected");

        assert_eq!(runtime.source, UvRuntimeSource::Explicit);
        assert_eq!(runtime.uv, explicit_uv);
        assert_eq!(runtime.version, semver::Version::new(0, 11, 4));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn invalid_explicit_uv_falls_back_to_valid_system_runtime() {
        let temp = tempfile::tempdir().unwrap();
        let explicit_uv = temp.path().join("explicit-uv");
        let system_uv = temp.path().join("system-uv");
        write_uv_version_probe(&explicit_uv, "0.4.0");
        write_uv_version_probe(&system_uv, "0.11.4");

        let runtime = select_valid_external_uv_runtime(uv_runtime_candidates(
            &AgentUvRuntimeOptions {
                uv_path: Some(explicit_uv),
            },
            Some(system_uv.clone()),
        ))
        .await
        .expect("system uv runtime should be selected");

        assert_eq!(runtime.source, UvRuntimeSource::System);
        assert_eq!(runtime.uv, system_uv);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pi_rejects_node_older_than_its_runtime_dependency() {
        let temp = tempfile::tempdir().unwrap();
        let old_node = temp.path().join("old-node");
        let old_npm = temp.path().join("old-npm");
        let supported_node = temp.path().join("supported-node");
        let supported_npm = temp.path().join("supported-npm");
        write_version_probe(&old_node, "v22.18.0");
        write_version_probe(&old_npm, "10.9.2");
        write_version_probe(&supported_node, "v22.19.0");
        write_version_probe(&supported_npm, "10.9.2");

        let runtime = select_valid_external_node_runtime(
            vec![
                NodeRuntimeCandidate {
                    source: NodeRuntimeSource::Explicit,
                    node: old_node,
                    npm: old_npm,
                },
                NodeRuntimeCandidate {
                    source: NodeRuntimeSource::System,
                    node: supported_node.clone(),
                    npm: supported_npm,
                },
            ],
            &minimum_node_version(&AgentId::parse("pi").unwrap()),
        )
        .await
        .expect("Pi-compatible runtime should be selected");

        assert_eq!(runtime.source, NodeRuntimeSource::System);
        assert_eq!(runtime.node, supported_node);
        assert_eq!(runtime.version, PI_MINIMUM_NODE_VERSION);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn deepseek_harness_rejects_node_older_than_bridge_engine() {
        let temp = tempfile::tempdir().unwrap();
        let old_node = temp.path().join("old-node");
        let old_npm = temp.path().join("old-npm");
        let supported_node = temp.path().join("supported-node");
        let supported_npm = temp.path().join("supported-npm");
        write_version_probe(&old_node, "v22.14.0");
        write_version_probe(&old_npm, "10.9.2");
        write_version_probe(&supported_node, "v22.15.0");
        write_version_probe(&supported_npm, "10.9.2");

        let runtime = select_valid_external_node_runtime(
            vec![
                NodeRuntimeCandidate {
                    source: NodeRuntimeSource::Explicit,
                    node: old_node,
                    npm: old_npm,
                },
                NodeRuntimeCandidate {
                    source: NodeRuntimeSource::System,
                    node: supported_node.clone(),
                    npm: supported_npm,
                },
            ],
            &minimum_node_version(&AgentId::parse("deepseek-harness").unwrap()),
        )
        .await
        .expect("DeepSeek Harness-compatible runtime should be selected");

        assert_eq!(runtime.source, NodeRuntimeSource::System);
        assert_eq!(runtime.node, supported_node);
        assert_eq!(runtime.version, DEEPSEEK_HARNESS_MINIMUM_NODE_VERSION);
    }

    #[test]
    fn node_version_probe_parses_v_prefix_and_rejects_malformed_output() {
        assert_eq!(
            parse_node_version_output(b"v22.14.0\n").unwrap(),
            semver::Version::new(22, 14, 0)
        );
        assert!(parse_node_version_output(b"node-22\n").is_err());
    }

    #[test]
    fn uv_version_probe_parses_and_rejects_malformed_output() {
        assert_eq!(
            parse_uv_version_output(b"uv 0.11.4 (x86_64-unknown-linux-gnu)\n").unwrap(),
            semver::Version::new(0, 11, 4)
        );
        assert!(parse_uv_version_output(b"0.11.4\n").is_err());
    }

    #[test]
    fn isolated_npm_configs_use_distinct_empty_files() {
        let temp = tempfile::tempdir().unwrap();

        let configs = write_isolated_npm_configs(temp.path()).unwrap();

        assert_ne!(configs.user, configs.global);
        assert_eq!(fs::read(configs.user).unwrap(), b"");
        assert_eq!(fs::read(configs.global).unwrap(), b"");
    }

    #[test]
    fn registry_aliases_and_latest_managed_agents_are_explicit() {
        assert_eq!(
            require_registry_id(&AgentId::parse("antigravity").unwrap()).unwrap(),
            "antigravity-acp"
        );
        assert_eq!(
            require_registry_id(&AgentId::parse("claude").unwrap()).unwrap(),
            "claude-acp"
        );
        assert_eq!(
            require_registry_id(&AgentId::parse("copilot").unwrap()).unwrap(),
            "github-copilot-cli"
        );
        assert_eq!(
            require_registry_id(&AgentId::parse("cursor").unwrap()).unwrap(),
            "cursor"
        );
        assert_eq!(
            require_registry_id(&AgentId::parse("pi").unwrap()).unwrap(),
            "pi-acp"
        );
        assert_eq!(
            require_registry_id(&AgentId::parse("minion-code").unwrap()).unwrap(),
            "minion-code"
        );
        for (agent_id, registry_id) in [
            ("codewhale", "codewhale"),
            ("deepseek-harness", "deepseek-harness-acp"),
            ("zcode", "zcode-acp-server"),
            ("hermes", "hermes"),
            ("jcode", "jcode"),
            ("kiro", "kiro"),
        ] {
            assert_eq!(
                require_registry_id(&AgentId::parse(agent_id).unwrap()).unwrap(),
                registry_id
            );
        }
        // `zcode-acp-server@0.120.0` declares `engines.node >= 24.0.0`.
        assert_eq!(
            minimum_node_version(&AgentId::parse("zcode").unwrap()),
            semver::Version::new(24, 0, 0)
        );
        // `glm-acp-agent@1.21.1` declares `engines.node ^20.19.0 || ^22.13.0 || >=24`.
        assert_eq!(
            minimum_node_version(&AgentId::parse("glm-acp-agent").unwrap()),
            semver::Version::new(22, 13, 0)
        );
        // Kimi Code CLI's own npm channel (`2.11.0`) declares `engines.node >= 24.15.0`.
        assert_eq!(
            minimum_node_version(&AgentId::parse("kimi").unwrap()),
            semver::Version::new(24, 15, 0)
        );
        assert_eq!(ManagedCliAgent::DeepAgents.registry_id(), "deepagents");
        assert_eq!(ManagedCliAgent::Zcode.registry_id(), "zcode-acp-server");
        assert_eq!(ManagedCliAgent::Jcode.registry_id(), "jcode");
        let sums = "\
b8188deb7f65b1297570bfff213e8e891538895ecf7719018e89810132c7372f  jcode-linux-x86_64.tar.gz
1e22ff92826da8984265ff16d21d7a068be12f999f6e30d1ff968f2c2ec5d6b8 *jcode-macos-aarch64.tar.gz
";
        assert_eq!(
            parse_sha256sums_for_asset(sums, "jcode-linux-x86_64.tar.gz").as_deref(),
            Some("b8188deb7f65b1297570bfff213e8e891538895ecf7719018e89810132c7372f")
        );
        assert_eq!(
            parse_sha256sums_for_asset(sums, "jcode-macos-aarch64.tar.gz").as_deref(),
            Some("1e22ff92826da8984265ff16d21d7a068be12f999f6e30d1ff968f2c2ec5d6b8")
        );
        assert_eq!(parse_sha256sums_for_asset(sums, "missing.tar.gz"), None);
    }

    #[test]
    fn pi_latest_runtime_and_launcher_are_managed_locally() {
        let agent_id = AgentId::parse("pi").unwrap();
        let package = latest_npm_companion(&agent_id).unwrap();
        assert_eq!(package, PI_CODING_AGENT_PACKAGE);
        assert_eq!(
            parse_exact_npm_spec(&format!("{package}@1.2.3"), "1.2.3").unwrap(),
            (package, "1.2.3")
        );
        assert!(latest_npm_companion(&AgentId::parse("gemini").unwrap()).is_none());

        let launcher =
            pi_acp_launcher_source(Path::new("node_modules/pi-acp/dist/index.js")).unwrap();
        assert!(launcher.contains("PI_ACP_PI_COMMAND"));
        assert!(launcher.contains("node_modules\", \".bin"));
        assert!(launcher.contains("node_modules/pi-acp/dist/index.js"));
    }

    #[test]
    fn latest_npm_companions_are_bound_to_private_adapter_launchers() {
        for (agent, package, command, environment) in [
            ("amp-acp", AMP_CLI_PACKAGE, "amp", "AMP_CLI_PATH"),
            ("pi", PI_CODING_AGENT_PACKAGE, "pi", "PI_ACP_PI_COMMAND"),
        ] {
            let agent_id = AgentId::parse(agent).unwrap();
            assert_eq!(latest_npm_companion(&agent_id), Some(package));
            assert_eq!(npm_companion_command(&agent_id), Some(command));
            assert_eq!(npm_companion_environment(&agent_id), Some(environment));
            let launcher = npm_companion_launcher_source(
                &agent_id,
                Path::new("node_modules/adapter/dist/index.js"),
            )
            .unwrap();
            assert!(launcher.contains(environment));
            assert!(launcher.contains(&format!("? \"{command}.cmd\" : \"{command}\"")));
            assert!(launcher.contains("node_modules/adapter/dist/index.js"));
        }
    }

    #[test]
    fn deepseek_harness_uses_the_adapters_bundled_runtime() {
        let agent_id = AgentId::parse("deepseek-harness").unwrap();

        assert!(latest_npm_companion(&agent_id).is_none());
        assert_eq!(npm_companion_command(&agent_id), Some("dsh"));
        assert_eq!(npm_companion_environment(&agent_id), None);
        assert!(managed_npm_companion_for_registry_id("deepseek-harness-acp").is_none());
    }

    #[test]
    fn deepseek_install_manifest_does_not_require_an_external_harness() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let node = root.join("node");
        let adapter = root
            .join("node_modules")
            .join("@openma")
            .join("deepseek-harness-acp")
            .join("dist")
            .join("bin.js");
        fs::create_dir_all(adapter.parent().unwrap()).unwrap();
        fs::write(&node, b"fixture").unwrap();
        fs::write(&adapter, b"fixture").unwrap();
        let fingerprint = "deepseek-bundled-runtime";
        write_json_private(
            &root.join("vibex-install.json"),
            &InstallManifest {
                registry_agent_id: "deepseek-harness-acp".to_string(),
                version: "0.4.26".to_string(),
                fingerprint: fingerprint.to_string(),
                runtime_version: None,
                runtime_dependencies: BTreeMap::new(),
                distribution_kind: AgentManagedDistributionKind::Npm,
                launch: ManifestLaunch::Node {
                    node: node.to_string_lossy().into_owned(),
                    script: "node_modules/@openma/deepseek-harness-acp/dist/bin.js".to_string(),
                    args: Vec::new(),
                },
            },
        )
        .unwrap();

        let installed = load_installed_agent(root, fingerprint).unwrap();

        assert_eq!(installed.command.command, node.to_string_lossy());
        assert_eq!(installed.command.args, vec![adapter.to_string_lossy()]);
        assert!(!npm_command_path(root, "dsh").exists());
    }

    #[test]
    fn windows_node_launchers_hide_descendant_processes() {
        let launcher = npm_windows_adapter_launcher_source(
            &AgentId::parse("codex").unwrap(),
            Path::new("node_modules/@agentclientprotocol/codex-acp/dist/index.js"),
        )
        .unwrap();

        assert!(launcher.contains(NPM_WINDOWS_CHILD_PROCESS_HOOK_NAME));
        assert!(launcher.contains("@agentclientprotocol/codex-acp/dist/index.js"));
        for required in [
            "windowsHide: true",
            "childProcess.spawn =",
            "childProcess.execSync =",
            "childProcess.execFile =",
            "process.env.NODE_OPTIONS",
            "syncBuiltinESMExports()",
        ] {
            assert!(NPM_WINDOWS_CHILD_PROCESS_HOOK_SOURCE.contains(required));
        }
    }

    #[test]
    fn windows_adapter_launcher_runs_the_adapter_as_the_main_module() {
        let launcher = npm_windows_adapter_launcher_source(
            &AgentId::parse("zcode").unwrap(),
            Path::new("node_modules/zcode-acp-server/dist/cli.js"),
        )
        .unwrap();

        assert!(launcher.contains("spawn(process.execPath, [adapter, ...process.argv.slice(2)]"));
        assert!(launcher.contains("stdio: \"inherit\""));
        assert!(!launcher.contains("import(pathToFileURL"));
    }

    #[test]
    fn companion_launcher_runs_the_adapter_as_the_main_module() {
        let launcher = npm_companion_launcher_source(
            &AgentId::parse("pi").unwrap(),
            Path::new("node_modules/pi-acp/dist/index.js"),
        )
        .unwrap();

        assert!(launcher.contains("spawn(process.execPath, [adapter, ...process.argv.slice(2)]"));
        assert!(launcher.contains("PI_ACP_PI_COMMAND"));
        assert!(!launcher.contains("import(pathToFileURL"));
    }

    #[test]
    fn deepseek_harness_launcher_pre_extracts_the_runtime_without_symlinks() {
        let launcher = npm_deepseek_harness_launcher_source(
            &AgentId::parse("deepseek-harness").unwrap(),
            Path::new("node_modules/@openma/deepseek-harness-acp/dist/bin.js"),
        )
        .unwrap();

        assert!(launcher.contains("DSH_ACP_CACHE_DIR"));
        assert!(launcher.contains("reapStaleRuntimeLocks"));
        assert!(launcher.contains(".dsh-acp-runtime"));
        assert!(launcher.contains("entry.type !== \"SymbolicLink\""));
        assert!(launcher.contains("createRequire(adapter)(\"tar\")"));
        assert!(launcher.contains("spawn(process.execPath, [adapter, ...process.argv.slice(2)]"));
        assert!(!launcher.contains("import(pathToFileURL"));
    }

    #[test]
    fn amp_binary_launcher_uses_the_private_cli_and_forwards_acp_arguments() {
        let launcher = npm_companion_binary_launcher_source(
            &AgentId::parse("amp-acp").unwrap(),
            Path::new("amp-acp"),
        )
        .unwrap();

        assert!(launcher.contains("AMP_CLI_PATH"));
        assert!(launcher.contains("node_modules\", \".bin"));
        assert!(launcher.contains("const adapter = path.join(__dirname, \"amp-acp\")"));
        assert!(launcher.contains("spawn(adapter, process.argv.slice(2)"));
        let hook_index = launcher.find(NPM_WINDOWS_CHILD_PROCESS_HOOK_NAME).unwrap();
        let spawn_import_index = launcher.find("const { spawn }").unwrap();
        assert!(hook_index < spawn_import_index);
    }

    #[test]
    fn generated_npm_launchers_are_valid_javascript() {
        let sources = [
            npm_windows_adapter_launcher_source(
                &AgentId::parse("codex").unwrap(),
                Path::new("node_modules/adapter/dist/index.js"),
            )
            .unwrap(),
            npm_companion_launcher_source(
                &AgentId::parse("amp-acp").unwrap(),
                Path::new("node_modules/adapter/dist/index.js"),
            )
            .unwrap(),
            npm_companion_binary_launcher_source(
                &AgentId::parse("amp-acp").unwrap(),
                Path::new("amp-acp"),
            )
            .unwrap(),
            npm_deepseek_harness_launcher_source(
                &AgentId::parse("deepseek-harness").unwrap(),
                Path::new("node_modules/adapter/dist/index.js"),
            )
            .unwrap(),
        ];
        let temp = tempfile::tempdir().unwrap();
        for (index, source) in sources.iter().enumerate() {
            let launcher = temp.path().join(format!("launcher-{index}.cjs"));
            fs::write(&launcher, source).unwrap();
            let output = match std::process::Command::new("node")
                .arg("--check")
                .arg(&launcher)
                .output()
            {
                Ok(output) => output,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return,
                Err(error) => panic!("Node.js syntax check failed to start: {error}"),
            };
            assert!(
                output.status.success(),
                "generated launcher was invalid: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(source.contains("console.error(\"Failed to start\","));
        }
    }

    #[test]
    fn exact_npm_specs_reject_ranges_and_identity_drift() {
        assert_eq!(
            parse_exact_npm_spec("@scope/agent@1.2.3", "1.2.3").unwrap(),
            ("@scope/agent", "1.2.3")
        );
        assert!(parse_exact_npm_spec("agent@^1.2.3", "1.2.3").is_err());
        assert!(parse_exact_npm_spec("agent@1.2.4", "1.2.3").is_err());
    }

    #[test]
    fn repinned_specs_keep_the_package_identity_and_reparse() {
        // A leading scope `@` must survive the version swap.
        assert_eq!(
            repin_npm_spec("@openma/deepseek-harness-acp@0.4.33", "0.4.32"),
            "@openma/deepseek-harness-acp@0.4.32"
        );
        assert_eq!(repin_npm_spec("pi-acp@0.0.33", "0.0.32"), "pi-acp@0.0.32");
        assert_eq!(
            parse_exact_npm_spec(
                &repin_npm_spec("@openma/deepseek-harness-acp@0.4.33", "0.4.32"),
                "0.4.32"
            )
            .unwrap(),
            ("@openma/deepseek-harness-acp", "0.4.32")
        );

        // uvx keeps both its separator style and an extras suffix.
        assert_eq!(
            repin_uvx_spec("hermes-agent[acp]==0.19.0", "0.18.0"),
            "hermes-agent[acp]==0.18.0"
        );
        assert_eq!(
            repin_uvx_spec("minion-code@0.1.44", "0.1.43"),
            "minion-code@0.1.43"
        );
        assert_eq!(
            repin_uvx_spec("fast-agent-acp", "1.0.0"),
            "fast-agent-acp==1.0.0"
        );
        assert_eq!(
            parse_exact_uvx_spec(
                &repin_uvx_spec("hermes-agent[acp]==0.19.0", "0.18.0"),
                "0.18.0"
            )
            .unwrap()
            .exact_spec(),
            "hermes-agent[acp]==0.18.0"
        );
    }

    #[test]
    fn pinning_to_the_verified_version_moves_spec_and_version_together() {
        let agent = AgentId::parse("deepseek-harness").unwrap();
        let entry = RegistryEntry {
            id: "deepseek-harness-acp".to_string(),
            version: "0.5.0".to_string(),
            distribution: RegistryDistribution {
                binary: None,
                npx: Some(RegistryNpxDistribution {
                    package: "@openma/deepseek-harness-acp@0.5.0".to_string(),
                    args: Vec::new(),
                }),
                uvx: None,
                kiro: None,
            },
        };

        let pinned = pin_entry_to_target(&agent, entry.clone(), ManagedInstallTarget::Verified)
            .expect("the catalog pins this Agent");
        assert_eq!(pinned.version, "0.4.45");
        assert_eq!(
            pinned
                .distribution
                .npx
                .as_ref()
                .expect("npm distribution survives")
                .package,
            "@openma/deepseek-harness-acp@0.4.45"
        );
        assert_eq!(
            parse_exact_npm_spec(
                &pinned.distribution.npx.as_ref().unwrap().package,
                &pinned.version
            )
            .unwrap(),
            ("@openma/deepseek-harness-acp", "0.4.45")
        );

        let unchanged = pin_entry_to_target(&agent, entry, ManagedInstallTarget::Latest).unwrap();
        assert_eq!(unchanged.version, "0.5.0");

        let unpinned = AgentId::parse("devin").unwrap();
        let error = pin_entry_to_target(&unpinned, unchanged, ManagedInstallTarget::Verified)
            .expect_err("an Agent Vibex does not pin has nothing to roll back to");
        assert_eq!(error.code, "agent_verified_version_unavailable");

        // Dual-distribution entries like `claude-acp` drop the mismatched latest
        // binary archive when pinned to Vibex's verified adapter version.
        let claude = AgentId::parse("claude").unwrap();
        let mut binary_targets = BTreeMap::new();
        binary_targets.insert(
            "linux-x86_64".to_string(),
            RegistryBinaryTarget {
                archive: "https://example.invalid/claude-agent-acp-0.119.2.tar.gz".to_string(),
                cmd: "./claude-agent-acp".to_string(),
                args: Vec::new(),
                sha256: None,
            },
        );
        let claude_entry = RegistryEntry {
            id: "claude-acp".to_string(),
            version: "0.119.2".to_string(),
            distribution: RegistryDistribution {
                binary: Some(binary_targets),
                npx: Some(RegistryNpxDistribution {
                    package: "@agentclientprotocol/claude-agent-acp@0.119.2".to_string(),
                    args: Vec::new(),
                }),
                uvx: None,
                kiro: None,
            },
        };
        let pinned_claude =
            pin_entry_to_target(&claude, claude_entry, ManagedInstallTarget::Verified)
                .expect("claude exposes its verified adapter version");
        assert_eq!(
            pinned_claude.version,
            vibex_core::provider_projection::CLAUDE_ADAPTER_VERSION
        );
        assert!(
            pinned_claude.distribution.binary.is_none(),
            "mismatched latest binary archive must not override the verified npm spec"
        );
        assert_eq!(
            pinned_claude.distribution.npx.as_ref().unwrap().package,
            format!(
                "@agentclientprotocol/claude-agent-acp@{}",
                vibex_core::provider_projection::CLAUDE_ADAPTER_VERSION
            )
        );
    }

    #[test]
    fn exact_uvx_specs_accept_registry_forms_and_reject_ranges() {
        assert_eq!(
            parse_exact_uvx_spec("minion-code@0.1.44", "0.1.44")
                .unwrap()
                .exact_spec(),
            "minion-code==0.1.44"
        );
        assert_eq!(
            parse_exact_uvx_spec("hermes-agent[acp]==0.19.0", "0.19.0")
                .unwrap()
                .exact_spec(),
            "hermes-agent[acp]==0.19.0"
        );
        assert!(parse_exact_uvx_spec("hermes-agent[acp,../bad]==0.19.0", "0.19.0").is_err());
        assert!(parse_exact_uvx_spec("agent>=1.2.3", "1.2.3").is_err());
        assert!(parse_exact_uvx_spec("agent@1.2.4", "1.2.3").is_err());
        assert!(parse_exact_uvx_spec("agent@https://example.com/agent.whl", "1.2.3").is_err());
    }

    #[test]
    fn managed_uvx_compatibility_overrides_are_exact_and_agent_scoped() {
        let minion = AgentId::parse("minion-code").unwrap();
        assert_eq!(
            managed_uvx_runtime_dependencies(&minion),
            vec![VerifiedUvxPackage {
                name: MINION_ACP_RUNTIME_PACKAGE.to_string(),
                extras: Vec::new(),
                version: MINION_ACP_RUNTIME_VERSION.to_string(),
            }]
        );
        assert!(managed_uvx_runtime_dependencies(&AgentId::parse("hermes").unwrap()).is_empty());
        assert!(!managed_uvx_allows_prereleases(
            &AgentId::parse("minion-code").unwrap()
        ));
    }

    #[test]
    fn distribution_accepts_platform_binary_without_checksum() {
        let key = current_platform_key().unwrap().to_string();
        let entry = RegistryEntry {
            id: "test-agent".to_string(),
            version: "1.2.3".to_string(),
            distribution: RegistryDistribution {
                binary: Some(BTreeMap::from([(
                    key.clone(),
                    RegistryBinaryTarget {
                        archive: "https://example.com/agent.tar.gz".to_string(),
                        cmd: "./agent".to_string(),
                        args: Vec::new(),
                        sha256: None,
                    },
                )])),
                npx: None,
                uvx: None,
                kiro: None,
            },
        };
        assert!(matches!(
            resolve_distribution(&entry).unwrap(),
            ResolvedDistribution::Binary(_)
        ));
        assert_eq!(optional_sha256(None).unwrap(), None);
        assert_eq!(optional_sha256(Some("")).unwrap(), None);
        assert_eq!(
            optional_sha256(Some(&"A".repeat(64))).unwrap(),
            Some("a".repeat(64))
        );
        assert!(optional_sha256(Some("not-a-checksum")).is_err());

        let fallback = RegistryEntry {
            distribution: RegistryDistribution {
                binary: None,
                npx: Some(RegistryNpxDistribution {
                    package: "test-agent@1.2.3".to_string(),
                    args: Vec::new(),
                }),
                uvx: None,
                kiro: None,
            },
            ..entry
        };
        assert!(matches!(
            resolve_distribution(&fallback).unwrap(),
            ResolvedDistribution::Npm(_)
        ));

        let uvx = RegistryEntry {
            distribution: RegistryDistribution {
                binary: None,
                npx: None,
                uvx: Some(RegistryUvxDistribution {
                    package: "test-agent==1.2.3".to_string(),
                    args: vec!["acp".to_string()],
                }),
                kiro: None,
            },
            ..fallback
        };
        assert!(matches!(
            resolve_distribution(&uvx).unwrap(),
            ResolvedDistribution::Uvx(_)
        ));
    }

    #[test]
    fn relative_archive_paths_cannot_escape_installation() {
        assert_eq!(
            safe_relative_path("./bin/agent", "command").unwrap(),
            PathBuf::from("bin/agent")
        );
        assert!(safe_relative_path("../agent", "command").is_err());
        assert!(safe_relative_path("/usr/bin/agent", "command").is_err());
    }

    #[test]
    fn checksum_validation_is_fail_closed() {
        assert!(is_sha256(&"a".repeat(64)));
        assert!(!is_sha256(&"g".repeat(64)));
        assert!(!is_sha256("abc"));
        assert_eq!(validate_sha256(&"A".repeat(64)).unwrap(), "a".repeat(64));
        let npm_integrity = format!(
            "sha512-{}",
            base64::engine::general_purpose::STANDARD.encode([0_u8; 64])
        );
        assert!(validate_npm_integrity(&npm_integrity).is_ok());
        assert!(validate_npm_integrity("sha512-not-base64").is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn kiro_package_selection_uses_the_current_linux_runtime() {
        let architecture = env::consts::ARCH.to_string();
        let package = |download: &str| KiroReleasePackage {
            os: "linux".to_string(),
            architecture: architecture.clone(),
            variant: "headless".to_string(),
            file_type: "tarGz".to_string(),
            download: download.to_string(),
            sha256: "a".repeat(64),
            cli_path: None,
        };
        let packages = vec![
            package(&format!("1.2.3/kirocli-{architecture}-linux.tar.gz")),
            package(&format!("1.2.3/kirocli-{architecture}-linux-musl.tar.gz")),
        ];

        let selected = select_kiro_package(&packages).unwrap();
        assert_eq!(
            selected.download.contains("-musl"),
            cfg!(target_env = "musl")
        );
        assert_eq!(
            kiro_archive_url("2.16.2/Kiro CLI.dmg", "2.16.2").unwrap(),
            "https://prod.download.cli.kiro.dev/stable/latest/Kiro%20CLI.dmg"
        );
        assert!(kiro_archive_url("2.16.1/kirocli.zip", "2.16.2").is_err());
    }

    #[test]
    fn uv_release_checksum_requires_the_requested_artifact() {
        let checksum = "a".repeat(64);
        assert_eq!(
            parse_uv_release_checksum(
                format!("{checksum}  uv-x86_64-unknown-linux-gnu.tar.gz\n").as_bytes(),
                "uv-x86_64-unknown-linux-gnu.tar.gz"
            )
            .unwrap(),
            checksum
        );
        assert!(
            parse_uv_release_checksum(
                b"not-a-checksum  uv-x86_64-unknown-linux-gnu.tar.gz\n",
                "uv-x86_64-unknown-linux-gnu.tar.gz"
            )
            .is_err()
        );
        assert!(parse_uv_release_checksum(
            b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  another.tar.gz\n",
            "uv-x86_64-unknown-linux-gnu.tar.gz"
        )
        .is_err());
    }

    #[test]
    fn uvx_entry_point_selection_is_deterministic_and_fail_closed() {
        assert_eq!(
            select_uvx_entry_point("hermes", &["hermes".to_string(), "another".to_string()])
                .unwrap(),
            "hermes"
        );
        assert_eq!(
            select_uvx_entry_point("package", &["run-agent".to_string()]).unwrap(),
            "run-agent"
        );
        assert!(
            select_uvx_entry_point("package", &["first".to_string(), "second".to_string()])
                .is_err()
        );
        let hermes_id = AgentId::parse("hermes").unwrap();
        let hermes_entry_point = managed_uvx_entry_point(&hermes_id).unwrap();
        assert_eq!(
            select_uvx_entry_point(
                hermes_entry_point,
                &[
                    "hermes".to_string(),
                    "hermes-agent".to_string(),
                    "hermes-acp".to_string(),
                ],
            )
            .unwrap(),
            "hermes"
        );
        assert!(select_uvx_entry_point("package", &["../escape".to_string()]).is_err());
    }

    #[test]
    fn uvx_launcher_uses_metadata_entry_point_without_shell_interpolation() {
        let launcher = uvx_launcher_source("minion-code", "minion-code").unwrap();
        assert!(launcher.contains("distribution(\"minion-code\")"));
        assert!(launcher.contains("entry.group == \"console_scripts\""));
        assert!(launcher.contains("sys.exit(_entry_point.load()())"));
        assert!(!launcher.contains("shell=True"));
        assert!(!launcher.contains("os.system"));
        assert!(!launcher.contains("subprocess.run"));
        assert!(launcher.contains(UVX_WINDOWS_SUBPROCESS_HOOK_MARKER));
        assert!(launcher.contains("CREATE_NO_WINDOW"));
        if let Ok(output) = std::process::Command::new("python3")
            .arg("-c")
            .arg("import ast, sys; ast.parse(sys.argv[1])")
            .arg(&launcher)
            .output()
        {
            assert!(
                output.status.success(),
                "uvx launcher failed Python syntax check: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    #[test]
    fn update_checks_do_not_offer_semver_downgrades() {
        assert!(version_is_newer("1.2.3", "1.2.4"));
        assert!(!version_is_newer("1.2.4", "1.2.3"));
        assert!(!version_is_newer("1.2.3", "1.2.3"));
        assert!(version_is_newer("release-a", "release-b"));
        // A build suffix is metadata, not a pre-release stage: a Cursor build
        // must not sort below the base release the Registry names.
        assert!(!version_is_newer("2026.10.14-941492e", "2026.10.14"));
        assert!(version_is_newer("2026.10.08", "2026.10.14-941492e"));
        assert!(reject_semver_downgrade("2026.10.14-941492e", "2026.10.14").is_ok());
        // A real pre-release keeps its prerelease ordering: `1.0.0-beta.1`
        // is older than `1.0.0`, and not a hex build suffix.
        assert!(version_is_newer("1.0.0-beta.1", "1.0.0"));
        assert!(!version_is_newer("1.0.0", "1.0.0-beta.1"));
    }

    #[test]
    fn installer_rejects_registry_semver_downgrades() {
        let error = reject_semver_downgrade("2.4.0", "2.3.9").unwrap_err();
        assert_eq!(error.code, "agent_install_downgrade_rejected");
        assert!(reject_semver_downgrade("2.4.0", "2.4.0").is_ok());
        assert!(reject_semver_downgrade("2.4.0", "2.5.0").is_ok());
    }

    #[test]
    fn canonical_npm_tarball_sources_cover_scoped_packages() {
        let expected = "https://registry.npmjs.org/@agentclientprotocol/claude-agent-acp/-/claude-agent-acp-0.65.0.tgz";
        assert_eq!(
            canonical_npm_tarball_url("@agentclientprotocol/claude-agent-acp", "0.65.0").unwrap(),
            expected
        );
        assert_eq!(
            validate_canonical_npm_tarball_source(
                expected,
                "@agentclientprotocol/claude-agent-acp",
                "0.65.0"
            )
            .unwrap(),
            expected
        );
        assert!(
            validate_canonical_npm_tarball_source(
                "https://packages.example.invalid/claude-agent-acp-0.65.0.tgz",
                "@agentclientprotocol/claude-agent-acp",
                "0.65.0"
            )
            .is_err()
        );
    }

    #[test]
    fn npm_lock_requires_the_canonical_tarball_source() {
        let temp = tempfile::tempdir().unwrap();
        let package = "@scope/agent";
        let version = "1.2.3";
        let integrity = "sha512-fixture";
        let resolved = canonical_npm_tarball_url(package, version).unwrap();
        write_json_private(
            &temp.path().join("package-lock.json"),
            &serde_json::json!({
                "packages": {
                    "node_modules/@scope/agent": {
                        "version": version,
                        "integrity": integrity,
                        "resolved": resolved,
                    }
                }
            }),
        )
        .unwrap();
        assert!(verify_npm_lock(temp.path(), package, version, integrity, &resolved).is_ok());
        write_json_private(
            &temp.path().join("package-lock.json"),
            &serde_json::json!({
                "packages": {
                    "node_modules/@scope/agent": {
                        "version": version,
                        "integrity": integrity,
                        "resolved": "https://packages.example.invalid/agent-1.2.3.tgz",
                    }
                }
            }),
        )
        .unwrap();
        assert!(verify_npm_lock(temp.path(), package, version, integrity, &resolved).is_err());
    }

    #[test]
    fn pi_npm_lock_verifies_the_adapter_and_coding_agent() {
        let temp = tempfile::tempdir().unwrap();
        let adapter = (
            "pi-acp",
            "0.0.33",
            "sha512-vX9kY1tK14E72G4dBAx+RGCk/k7XPjTHls6dLUxA8WSkBav6B6JHuSBv3eusp50LCR/GTRsR2kIKsG0Z5jANzw==",
        );
        let runtime = (
            PI_CODING_AGENT_PACKAGE,
            "1.2.3",
            "sha512-ncAqFrG+iybuPGOhMiZoEHkEzTpJgz3guYD32pD+M7ucc0WeHmauP6wa7qwP8V/KWvsZDVNa5XGsdZ7fkC7w7A==",
        );
        let adapter_resolved = canonical_npm_tarball_url(adapter.0, adapter.1).unwrap();
        let runtime_resolved = canonical_npm_tarball_url(runtime.0, runtime.1).unwrap();
        write_json_private(
            &temp.path().join("package-lock.json"),
            &serde_json::json!({
                "packages": {
                    "node_modules/pi-acp": {
                        "version": adapter.1,
                        "integrity": adapter.2,
                        "resolved": adapter_resolved,
                    },
                    "node_modules/@earendil-works/pi-coding-agent": {
                        "version": runtime.1,
                        "integrity": runtime.2,
                        "resolved": runtime_resolved,
                    },
                }
            }),
        )
        .unwrap();

        assert!(
            verify_npm_lock(
                temp.path(),
                adapter.0,
                adapter.1,
                adapter.2,
                &adapter_resolved
            )
            .is_ok()
        );
        assert!(
            verify_npm_lock(
                temp.path(),
                runtime.0,
                runtime.1,
                runtime.2,
                &runtime_resolved
            )
            .is_ok()
        );
    }

    #[test]
    fn npm_executable_selection_is_unambiguous() {
        let metadata = NpmPackageMetadata {
            name: "@scope/agent".to_string(),
            version: "1.0.0".to_string(),
            dist: NpmDist {
                integrity: None,
                tarball: None,
            },
            bin: Some(NpmBin::Multiple(BTreeMap::from([
                ("agent-a".to_string(), "a.js".to_string()),
                ("agent-b".to_string(), "b.js".to_string()),
            ]))),
        };
        assert!(select_npm_bin(&metadata, "@scope/agent").is_err());
    }

    #[test]
    fn npm_executable_selection_accepts_aliases_for_the_same_path() {
        let metadata = NpmPackageMetadata {
            name: "@tencent-ai/codebuddy-code".to_string(),
            version: "2.106.7".to_string(),
            dist: NpmDist {
                integrity: None,
                tarball: None,
            },
            bin: Some(NpmBin::Multiple(BTreeMap::from([
                ("cbc".to_string(), "bin/codebuddy".to_string()),
                ("codebuddy".to_string(), "bin/codebuddy".to_string()),
            ]))),
        };

        assert_eq!(
            select_npm_bin(&metadata, "@tencent-ai/codebuddy-code").unwrap(),
            "bin/codebuddy"
        );
    }

    #[cfg(unix)]
    #[test]
    fn uvx_cached_installation_recovers_a_relocatable_python_launcher() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let service_root = temp.path().join("managed-agents");
        let python = service_root.join("runtimes/python/cpython/bin/python");
        fs::create_dir_all(python.parent().unwrap()).unwrap();
        write_version_probe(&python, "3.12.13");

        let install_root = service_root.join("agents/hermes/0.19.0-fixture");
        let venv_python = install_root.join("venv/bin/python");
        fs::create_dir_all(venv_python.parent().unwrap()).unwrap();
        symlink(&python, &venv_python).unwrap();
        let launcher = install_root.join("vibex-uvx-launcher.py");
        fs::write(&launcher, b"raise SystemExit(0)\n").unwrap();
        let manifest = InstallManifest {
            registry_agent_id: "hermes".to_string(),
            version: "0.19.0".to_string(),
            fingerprint: "fixture".to_string(),
            runtime_version: None,
            runtime_dependencies: BTreeMap::new(),
            distribution_kind: AgentManagedDistributionKind::Uvx,
            launch: ManifestLaunch::Python {
                python: "venv/bin/python".to_string(),
                script: "vibex-uvx-launcher.py".to_string(),
                args: vec!["acp".to_string()],
            },
        };
        write_json_private(&install_root.join("vibex-install.json"), &manifest).unwrap();

        let installed = load_installed_agent(&install_root, "fixture").unwrap();
        assert_eq!(installed.kind, AgentManagedDistributionKind::Uvx);
        assert_eq!(
            installed.command.command,
            venv_python.to_string_lossy().into_owned()
        );
        assert_eq!(
            installed.command.args,
            vec![launcher.to_string_lossy().into_owned(), "acp".to_string()]
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn uvx_metadata_probe_uses_isolated_python_mode() {
        use std::os::unix::fs::PermissionsExt as _;

        let temp = tempfile::tempdir().unwrap();
        let python = temp.path().join("python");
        fs::write(
            &python,
            r#"#!/bin/sh
[ "$1" = "-I" ] || exit 1
[ "$2" = "-c" ] || exit 1
[ "$4" = "test-package" ] || exit 1
printf '%s\n' '{"version":"1.2.3","scripts":["test-package"]}'
"#,
        )
        .unwrap();
        fs::set_permissions(&python, fs::Permissions::from_mode(0o700)).unwrap();

        let package = inspect_uvx_package(&python, "test-package").await.unwrap();
        assert_eq!(package.version, "1.2.3");
        assert_eq!(package.scripts, vec!["test-package"]);
    }

    #[test]
    fn invalid_cached_installations_are_removed_before_reinstall() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("broken-install");
        fs::create_dir(&root).unwrap();
        assert!(
            load_or_remove_cached_installation(&root, "fingerprint")
                .unwrap()
                .is_none()
        );
        assert!(!root.exists());
    }

    #[test]
    fn interrupted_installation_recovery_requires_usable_files() {
        let temp = tempfile::tempdir().unwrap();
        let command = temp.path().join("agent");
        fs::write(&command, b"fixture").unwrap();
        let record = AgentManagedInstallationRecord {
            agent_id: AgentId::parse("claude").unwrap(),
            registry_agent_id: "claude-acp".to_string(),
            state: AgentManagedInstallState {
                managed: true,
                status: AgentManagedInstallStatus::Installing,
                distribution_kind: Some(AgentManagedDistributionKind::Binary),
                installed_version: Some("1.0.0".to_string()),
                available_version: Some("1.0.0".to_string()),
                last_error_code: None,
                last_error_message: None,
                updated_at_ms: Some(1),
                progress: None,
            },
            command: Some(AgentCommandConfig {
                command: command.to_string_lossy().into_owned(),
                args: Vec::new(),
            }),
            install_root: Some(temp.path().to_string_lossy().into_owned()),
            updated_at_ms: 1,
        };
        assert!(installation_files_are_usable(&record));
        assert!(!record_has_usable_installation(&record));
        fs::remove_file(command).unwrap();
        assert!(!installation_files_are_usable(&record));
    }

    #[test]
    fn legacy_minion_installations_require_acp_runtime_repair() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("minion-code");
        fs::create_dir_all(&root).unwrap();
        let command = root.join("minion-code");
        fs::write(&command, b"fixture").unwrap();
        let manifest_path = root.join("vibex-install.json");
        let mut manifest = InstallManifest {
            registry_agent_id: "minion-code".to_string(),
            version: "0.1.44".to_string(),
            fingerprint: "legacy-fixture".to_string(),
            runtime_version: Some("0.1.44".to_string()),
            runtime_dependencies: BTreeMap::new(),
            distribution_kind: AgentManagedDistributionKind::Uvx,
            launch: ManifestLaunch::Binary {
                command: "minion-code".to_string(),
                args: Vec::new(),
            },
        };
        write_json_private(&manifest_path, &manifest).unwrap();
        assert!(
            !fs::read_to_string(&manifest_path)
                .unwrap()
                .contains("runtimeDependencies")
        );

        let agent_id = AgentId::parse("minion-code").unwrap();
        let record = AgentManagedInstallationRecord {
            agent_id: agent_id.clone(),
            registry_agent_id: "minion-code".to_string(),
            state: AgentManagedInstallState {
                managed: true,
                status: AgentManagedInstallStatus::Installed,
                distribution_kind: Some(AgentManagedDistributionKind::Uvx),
                installed_version: Some("0.1.44".to_string()),
                available_version: Some("0.1.44".to_string()),
                last_error_code: None,
                last_error_message: None,
                updated_at_ms: Some(1),
                progress: None,
            },
            command: Some(AgentCommandConfig {
                command: command.to_string_lossy().into_owned(),
                args: Vec::new(),
            }),
            install_root: Some(root.to_string_lossy().into_owned()),
            updated_at_ms: 1,
        };
        assert!(record_has_usable_installation(&record));
        assert!(!managed_uvx_runtime_dependencies_are_current(
            &agent_id, &record
        ));

        manifest.runtime_dependencies.insert(
            MINION_ACP_RUNTIME_PACKAGE.to_string(),
            MINION_ACP_RUNTIME_VERSION.to_string(),
        );
        write_json_private(&manifest_path, &manifest).unwrap();
        assert!(managed_uvx_runtime_dependencies_are_current(
            &agent_id, &record
        ));
    }

    #[test]
    fn windows_npm_installations_require_the_hidden_process_launcher() {
        if !cfg!(windows) {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let node = root.join("node.exe");
        let adapter = root.join("adapter.cjs");
        fs::write(&node, b"fixture").unwrap();
        fs::write(&adapter, b"fixture").unwrap();
        let mut record = AgentManagedInstallationRecord {
            agent_id: AgentId::parse("codex").unwrap(),
            registry_agent_id: "codex".to_string(),
            state: AgentManagedInstallState {
                managed: true,
                status: AgentManagedInstallStatus::Installed,
                distribution_kind: Some(AgentManagedDistributionKind::Npm),
                installed_version: Some("1.0.0".to_string()),
                available_version: Some("1.0.0".to_string()),
                last_error_code: None,
                last_error_message: None,
                updated_at_ms: Some(1),
                progress: None,
            },
            command: Some(AgentCommandConfig {
                command: node.to_string_lossy().into_owned(),
                args: vec![adapter.to_string_lossy().into_owned()],
            }),
            install_root: Some(root.to_string_lossy().into_owned()),
            updated_at_ms: 1,
        };
        assert!(!windows_npm_installation_is_current(&record));

        let launcher = root.join(NPM_COMPANION_LAUNCHER_NAME);
        fs::write(
            &launcher,
            format!("require({NPM_WINDOWS_CHILD_PROCESS_HOOK_NAME:?});\n"),
        )
        .unwrap();
        fs::write(
            root.join(NPM_WINDOWS_CHILD_PROCESS_HOOK_NAME),
            NPM_WINDOWS_CHILD_PROCESS_HOOK_SOURCE,
        )
        .unwrap();
        record.command.as_mut().unwrap().args[0] = launcher.to_string_lossy().into_owned();
        assert!(windows_npm_installation_is_current(&record));
    }

    #[test]
    fn windows_uvx_installations_require_the_hidden_process_launcher() {
        if !cfg!(windows) {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let python = root.join("venv/Scripts/python.exe");
        fs::create_dir_all(python.parent().unwrap()).unwrap();
        fs::write(&python, b"fixture").unwrap();
        let launcher = root.join(UVX_LAUNCHER_NAME);
        fs::write(&launcher, b"raise SystemExit(0)\n").unwrap();
        let record = AgentManagedInstallationRecord {
            agent_id: AgentId::parse("hermes").unwrap(),
            registry_agent_id: "hermes".to_string(),
            state: AgentManagedInstallState {
                managed: true,
                status: AgentManagedInstallStatus::Installed,
                distribution_kind: Some(AgentManagedDistributionKind::Uvx),
                installed_version: Some("0.19.0".to_string()),
                available_version: Some("0.19.0".to_string()),
                last_error_code: None,
                last_error_message: None,
                updated_at_ms: Some(1),
                progress: None,
            },
            command: Some(AgentCommandConfig {
                command: python.to_string_lossy().into_owned(),
                args: vec![launcher.to_string_lossy().into_owned(), "acp".to_string()],
            }),
            install_root: Some(root.to_string_lossy().into_owned()),
            updated_at_ms: 1,
        };
        assert!(!windows_uvx_installation_is_current(&record));

        let current_source = uvx_launcher_source("hermes-agent", "hermes").unwrap();
        fs::write(&launcher, current_source).unwrap();
        assert!(windows_uvx_installation_is_current(&record));
    }

    #[test]
    fn pi_install_manifest_requires_runtime_version() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("pi");
        fs::create_dir_all(&root).unwrap();
        let node = root.join("node");
        let adapter = root.join("adapter.cjs");
        fs::write(&node, b"fixture").unwrap();
        fs::write(&adapter, b"fixture").unwrap();
        write_private_file(&npm_command_path(&root, PI_COMMAND_NAME), b"fixture").unwrap();
        write_json_private(
            &root.join("vibex-install.json"),
            &InstallManifest {
                registry_agent_id: "pi-acp".to_string(),
                version: "0.0.33".to_string(),
                fingerprint: "fixture".to_string(),
                runtime_version: None,
                runtime_dependencies: BTreeMap::new(),
                distribution_kind: AgentManagedDistributionKind::Npm,
                launch: ManifestLaunch::Node {
                    node: node.to_string_lossy().into_owned(),
                    script: "adapter.cjs".to_string(),
                    args: Vec::new(),
                },
            },
        )
        .unwrap();

        let error = load_installed_agent(&root, "fixture").unwrap_err();
        assert_eq!(error.code, "agent_npm_runtime_version_missing");
    }

    #[test]
    fn amp_binary_install_manifest_requires_and_accepts_private_runtime() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("amp");
        fs::create_dir_all(&root).unwrap();
        let node = root.join("node");
        let launcher = root.join(NPM_COMPANION_LAUNCHER_NAME);
        fs::write(&node, b"fixture").unwrap();
        fs::write(&launcher, b"fixture").unwrap();
        write_private_file(&npm_command_path(&root, "amp"), b"fixture").unwrap();

        let mut manifest = InstallManifest {
            registry_agent_id: "amp-acp".to_string(),
            version: "0.9.0".to_string(),
            fingerprint: "fixture".to_string(),
            runtime_version: None,
            runtime_dependencies: BTreeMap::new(),
            distribution_kind: AgentManagedDistributionKind::Binary,
            launch: ManifestLaunch::Node {
                node: node.to_string_lossy().into_owned(),
                script: NPM_COMPANION_LAUNCHER_NAME.to_string(),
                args: Vec::new(),
            },
        };
        write_json_private(&root.join("vibex-install.json"), &manifest).unwrap();

        let error = load_installed_agent(&root, "fixture").unwrap_err();
        assert_eq!(error.code, "agent_npm_runtime_version_missing");

        manifest.runtime_version = Some("0.0.1".to_string());
        write_json_private(&root.join("vibex-install.json"), &manifest).unwrap();
        assert!(load_installed_agent(&root, "fixture").is_ok());
    }

    #[tokio::test]
    async fn uninstall_removes_files_state_auth_and_bootstrap_membership() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("vibex.db");
        let root = temp.path().join("managed-agents");
        let config_service = ProviderConfigService::new(&db_path);
        let service = AgentInstallService::new(&db_path, &root, config_service.clone()).unwrap();
        let agent_id = AgentId::parse("claude").unwrap();
        let install_root = root.join("agents/claude/0.65.0-fixture");
        fs::create_dir_all(&install_root).unwrap();
        let command_path = install_root.join("claude-agent-acp");
        fs::write(&command_path, b"fixture").unwrap();
        let command = AgentCommandConfig {
            command: command_path.to_string_lossy().into_owned(),
            args: Vec::new(),
        };
        service
            .write_record(&AgentManagedInstallationRecord {
                agent_id: agent_id.clone(),
                registry_agent_id: "claude-acp".to_string(),
                state: AgentManagedInstallState {
                    managed: true,
                    status: AgentManagedInstallStatus::Installed,
                    distribution_kind: Some(AgentManagedDistributionKind::Binary),
                    installed_version: Some("0.65.0".to_string()),
                    available_version: Some("0.65.0".to_string()),
                    last_error_code: None,
                    last_error_message: None,
                    updated_at_ms: Some(1),
                    progress: None,
                },
                command: Some(command.clone()),
                install_root: Some(install_root.to_string_lossy().into_owned()),
                updated_at_ms: 1,
            })
            .unwrap();
        config_service
            .update_agent_config(AgentUpdateConfigRequest {
                agent_id: agent_id.clone(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: Some(command),
                env: None,
                params: None,
                program_preference: None,
            })
            .unwrap();
        let mut conn = open_database(&db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
        vibex_db::AgentAuthCatalogSnapshotRepository::upsert(
            &conn,
            &vibex_db::AgentAuthCatalogSnapshotRecord {
                agent_id: agent_id.clone(),
                provider_profile_id: None,
                catalog: vibex_core::AgentAuthCatalog {
                    agent_id: agent_id.clone(),
                    methods: Vec::new(),
                    supports_logout: false,
                    status: vibex_core::AgentAuthStatus::Unknown,
                    refreshed_at_ms: 1,
                },
                refreshed_at_ms: 1,
            },
        )
        .unwrap();
        drop(conn);

        let state = service.uninstall(agent_id.clone()).await.unwrap();
        assert_eq!(state.status, AgentManagedInstallStatus::NotInstalled);
        assert!(!root.join("agents/claude").exists());
        assert!(service.read_record(&agent_id).unwrap().is_none());
        let agent = config_service
            .list_agents(AgentListRequest {
                include_disabled: true,
            })
            .unwrap()
            .agents
            .into_iter()
            .find(|agent| agent.id == agent_id)
            .unwrap();
        assert!(!agent.added);
        assert!(!agent.enabled);
        let mut conn = open_database(&db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
        assert!(
            vibex_db::AgentAuthCatalogSnapshotRepository::get(&conn, &agent_id, None)
                .unwrap()
                .is_none()
        );
        assert!(!service.bootstrap_agent_ids().unwrap().contains(&agent_id));
    }

    #[test]
    fn tar_bz2_archives_accept_top_level_dot_directory_entries() {
        let temp = tempfile::tempdir().unwrap();
        let archive_path = temp.path().join("agent.tar.bz2");
        let archive_file = File::create(&archive_path).unwrap();
        let encoder = bzip2::write::BzEncoder::new(archive_file, bzip2::Compression::best());
        let mut builder = tar::Builder::new(encoder);
        let archive_root = temp.path().join("archive-root");
        fs::create_dir(&archive_root).unwrap();
        builder.append_dir(".", &archive_root).unwrap();
        let payload = b"agent-binary";
        let mut header = tar::Header::new_gnu();
        header.set_size(payload.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, "agent", &payload[..])
            .unwrap();
        let encoder = builder.into_inner().unwrap();
        encoder.finish().unwrap();

        let destination = temp.path().join("extracted");
        fs::create_dir(&destination).unwrap();
        extract_archive(
            &archive_path,
            "https://example.com/agent.tar.bz2",
            &destination,
        )
        .unwrap();
        assert_eq!(fs::read(destination.join("agent")).unwrap(), payload);

        let error = extract_archive(
            &archive_path,
            "https://example.com/agent.tar.xz",
            &destination,
        )
        .unwrap_err();
        assert_eq!(error.code, "agent_archive_format_unsupported");
    }

    #[test]
    fn archive_budgets_and_credential_urls_are_rejected() {
        assert!(check_archive_budget(ARCHIVE_MAX_ENTRIES + 1, 0).is_err());
        assert!(check_archive_budget(1, ARCHIVE_MAX_UNPACKED_BYTES + 1).is_err());
        assert!(validate_https_url("https://:secret@example.com/agent", "Agent").is_err());
    }

    #[cfg(unix)]
    fn record_managed_install(
        db_path: &Path,
        agent_id: &AgentId,
        registry_agent_id: &str,
        install_root: &Path,
        command: AgentCommandConfig,
        kind: AgentManagedDistributionKind,
    ) {
        let mut conn = open_database(db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
        vibex_db::AgentManagedInstallationRepository::upsert(
            &conn,
            &AgentManagedInstallationRecord {
                agent_id: agent_id.clone(),
                registry_agent_id: registry_agent_id.to_string(),
                state: AgentManagedInstallState {
                    managed: true,
                    status: AgentManagedInstallStatus::Installed,
                    distribution_kind: Some(kind),
                    installed_version: Some("1.0.0".to_string()),
                    available_version: Some("1.0.0".to_string()),
                    last_error_code: None,
                    last_error_message: None,
                    updated_at_ms: Some(unix_timestamp_ms()),
                    progress: None,
                },
                command: Some(command),
                install_root: Some(install_root.to_string_lossy().into_owned()),
                updated_at_ms: unix_timestamp_ms(),
            },
        )
        .unwrap();
    }

    /// Claude's managed package is the ACP adapter. The terminal must start
    /// the Claude Code binary the adapter depends on, not the adapter itself.
    #[cfg(unix)]
    #[test]
    fn a_managed_claude_installation_resolves_the_sdk_binary() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("vibex.db");
        let root = temp.path().join("managed-agents");
        let service =
            AgentInstallService::new(&db_path, &root, ProviderConfigService::new(&db_path))
                .unwrap();
        let node = root.join("runtimes/node/external/bin/node");
        fs::create_dir_all(node.parent().unwrap()).unwrap();
        fs::write(&node, b"fixture").unwrap();
        let install_root = root.join("agents/claude/1.0.0-fixture");
        let adapter =
            install_root.join("node_modules/@agentclientprotocol/claude-agent-acp/dist/index.js");
        fs::create_dir_all(adapter.parent().unwrap()).unwrap();
        fs::write(&adapter, b"// adapter").unwrap();
        let native =
            install_root.join("node_modules/@anthropic-ai/claude-agent-sdk-linux-x64/claude");
        fs::create_dir_all(native.parent().unwrap()).unwrap();
        fs::write(&native, b"// claude").unwrap();
        write_json_private(
            &install_root.join("vibex-install.json"),
            &InstallManifest {
                registry_agent_id: "claude-acp".to_string(),
                version: "1.0.0".to_string(),
                fingerprint: "fixture".to_string(),
                runtime_version: None,
                runtime_dependencies: BTreeMap::new(),
                distribution_kind: AgentManagedDistributionKind::Npm,
                launch: ManifestLaunch::Node {
                    node: node.to_string_lossy().into_owned(),
                    script: "node_modules/@agentclientprotocol/claude-agent-acp/dist/index.js"
                        .to_string(),
                    args: Vec::new(),
                },
            },
        )
        .unwrap();
        let claude = AgentId::parse("claude").unwrap();
        record_managed_install(
            &db_path,
            &claude,
            "claude-acp",
            &install_root,
            AgentCommandConfig {
                command: node.to_string_lossy().into_owned(),
                args: vec![adapter.to_string_lossy().into_owned()],
            },
            AgentManagedDistributionKind::Npm,
        );

        let launch = service.native_cli_launch(&claude).unwrap();
        assert_eq!(launch.program, native.to_string_lossy());
        assert!(launch.arguments.is_empty());
    }

    /// Codex's managed package also ships the adapter; the native CLI is the
    /// `@openai/codex` dependency beside it.
    #[cfg(unix)]
    #[test]
    fn a_managed_codex_installation_resolves_the_native_cli() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("vibex.db");
        let root = temp.path().join("managed-agents");
        let service =
            AgentInstallService::new(&db_path, &root, ProviderConfigService::new(&db_path))
                .unwrap();
        let node = root.join("runtimes/node/external/bin/node");
        fs::create_dir_all(node.parent().unwrap()).unwrap();
        fs::write(&node, b"fixture").unwrap();
        let install_root = root.join("agents/codex/1.0.0-fixture");
        let adapter =
            install_root.join("node_modules/@agentclientprotocol/codex-acp/dist/index.js");
        fs::create_dir_all(adapter.parent().unwrap()).unwrap();
        fs::write(&adapter, b"// adapter").unwrap();
        let native = install_root.join("node_modules/@openai/codex/bin/codex.js");
        fs::create_dir_all(native.parent().unwrap()).unwrap();
        fs::write(&native, b"// codex").unwrap();
        write_json_private(
            &install_root.join("vibex-install.json"),
            &InstallManifest {
                registry_agent_id: "codex-acp".to_string(),
                version: "1.0.0".to_string(),
                fingerprint: "fixture".to_string(),
                runtime_version: None,
                runtime_dependencies: BTreeMap::new(),
                distribution_kind: AgentManagedDistributionKind::Npm,
                launch: ManifestLaunch::Node {
                    node: node.to_string_lossy().into_owned(),
                    script: "node_modules/@agentclientprotocol/codex-acp/dist/index.js".to_string(),
                    args: Vec::new(),
                },
            },
        )
        .unwrap();
        let codex = AgentId::parse("codex").unwrap();
        record_managed_install(
            &db_path,
            &codex,
            "codex-acp",
            &install_root,
            AgentCommandConfig {
                command: node.to_string_lossy().into_owned(),
                args: vec![adapter.to_string_lossy().into_owned()],
            },
            AgentManagedDistributionKind::Npm,
        );

        let launch = service.native_cli_launch(&codex).unwrap();
        assert_eq!(launch.program, node.to_string_lossy());
        assert_eq!(
            launch.arguments,
            vec![native.to_string_lossy().into_owned()]
        );
    }

    /// An adapter-only tree with no native dependency must fall back to the
    /// bare command on `PATH` rather than launch an ACP server as the TUI.
    #[cfg(unix)]
    #[test]
    fn a_managed_adapter_without_a_native_cli_falls_back_to_path() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("vibex.db");
        let root = temp.path().join("managed-agents");
        let service =
            AgentInstallService::new(&db_path, &root, ProviderConfigService::new(&db_path))
                .unwrap();
        let node = root.join("runtimes/node/external/bin/node");
        fs::create_dir_all(node.parent().unwrap()).unwrap();
        fs::write(&node, b"fixture").unwrap();
        let install_root = root.join("agents/claude/1.0.0-fixture");
        let adapter =
            install_root.join("node_modules/@agentclientprotocol/claude-agent-acp/dist/index.js");
        fs::create_dir_all(adapter.parent().unwrap()).unwrap();
        fs::write(&adapter, b"// adapter").unwrap();
        write_json_private(
            &install_root.join("vibex-install.json"),
            &InstallManifest {
                registry_agent_id: "claude-acp".to_string(),
                version: "1.0.0".to_string(),
                fingerprint: "fixture".to_string(),
                runtime_version: None,
                runtime_dependencies: BTreeMap::new(),
                distribution_kind: AgentManagedDistributionKind::Npm,
                launch: ManifestLaunch::Node {
                    node: node.to_string_lossy().into_owned(),
                    script: "node_modules/@agentclientprotocol/claude-agent-acp/dist/index.js"
                        .to_string(),
                    args: Vec::new(),
                },
            },
        )
        .unwrap();
        let claude = AgentId::parse("claude").unwrap();
        record_managed_install(
            &db_path,
            &claude,
            "claude-acp",
            &install_root,
            AgentCommandConfig {
                command: node.to_string_lossy().into_owned(),
                args: vec![adapter.to_string_lossy().into_owned()],
            },
            AgentManagedDistributionKind::Npm,
        );

        assert!(service.native_cli_launch(&claude).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_managed_npm_installation_resolves_its_native_cli() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("vibex.db");
        let root = temp.path().join("managed-agents");
        let service =
            AgentInstallService::new(&db_path, &root, ProviderConfigService::new(&db_path))
                .unwrap();
        let node = root.join("runtimes/node/external/bin/node");
        fs::create_dir_all(node.parent().unwrap()).unwrap();
        fs::write(&node, b"fixture").unwrap();
        let install_root = root.join("agents/gemini/1.0.0-fixture");
        let script_rel = "node_modules/@google/gemini-cli/bundle/gemini.js";
        let script = install_root.join(script_rel);
        fs::create_dir_all(script.parent().unwrap()).unwrap();
        fs::write(&script, b"// gemini").unwrap();
        write_json_private(
            &install_root.join("vibex-install.json"),
            &InstallManifest {
                registry_agent_id: "gemini".to_string(),
                version: "1.0.0".to_string(),
                fingerprint: "fixture".to_string(),
                runtime_version: None,
                runtime_dependencies: BTreeMap::new(),
                distribution_kind: AgentManagedDistributionKind::Npm,
                launch: ManifestLaunch::Node {
                    node: node.to_string_lossy().into_owned(),
                    script: script_rel.to_string(),
                    args: vec!["--acp".to_string()],
                },
            },
        )
        .unwrap();
        let gemini = AgentId::parse("gemini").unwrap();
        record_managed_install(
            &db_path,
            &gemini,
            "gemini",
            &install_root,
            AgentCommandConfig {
                command: node.to_string_lossy().into_owned(),
                args: vec![script.to_string_lossy().into_owned(), "--acp".to_string()],
            },
            AgentManagedDistributionKind::Npm,
        );

        let launch = service.native_cli_launch(&gemini).unwrap();
        assert_eq!(launch.program, node.to_string_lossy());
        assert_eq!(
            launch.arguments,
            vec![script.to_string_lossy().into_owned()],
            "the ACP subcommand must not ride the native launch"
        );
        assert!(
            launch
                .path_entries
                .iter()
                .any(|entry| entry.ends_with("node_modules/.bin"))
        );
    }

    /// A companion Adapter installs the native CLI beside the adapter. The
    /// resolver must pick the companion, not the adapter launcher.
    #[cfg(unix)]
    #[test]
    fn a_managed_companion_installation_resolves_the_companion_binary() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("vibex.db");
        let root = temp.path().join("managed-agents");
        let service =
            AgentInstallService::new(&db_path, &root, ProviderConfigService::new(&db_path))
                .unwrap();
        let node = root.join("runtimes/node/external/bin/node");
        fs::create_dir_all(node.parent().unwrap()).unwrap();
        fs::write(&node, b"fixture").unwrap();
        let install_root = root.join("agents/pi/1.0.0-fixture");
        let adapter = install_root.join("vibex-acp-companion-launcher.cjs");
        fs::create_dir_all(adapter.parent().unwrap()).unwrap();
        fs::write(&adapter, b"// adapter").unwrap();
        let native = install_root.join("node_modules/.bin/pi");
        fs::create_dir_all(native.parent().unwrap()).unwrap();
        fs::write(&native, b"// pi").unwrap();
        write_json_private(
            &install_root.join("vibex-install.json"),
            &InstallManifest {
                registry_agent_id: "pi-acp".to_string(),
                version: "1.0.0".to_string(),
                fingerprint: "fixture".to_string(),
                runtime_version: Some("1.0.0".to_string()),
                runtime_dependencies: BTreeMap::new(),
                distribution_kind: AgentManagedDistributionKind::Npm,
                launch: ManifestLaunch::Node {
                    node: node.to_string_lossy().into_owned(),
                    script: "vibex-acp-companion-launcher.cjs".to_string(),
                    args: Vec::new(),
                },
            },
        )
        .unwrap();
        let pi = AgentId::parse("pi").unwrap();
        record_managed_install(
            &db_path,
            &pi,
            "pi-acp",
            &install_root,
            AgentCommandConfig {
                command: node.to_string_lossy().into_owned(),
                args: vec![adapter.to_string_lossy().into_owned()],
            },
            AgentManagedDistributionKind::Npm,
        );

        let launch = service.native_cli_launch(&pi).unwrap();
        assert_eq!(launch.program, node.to_string_lossy());
        assert_eq!(
            launch.arguments,
            vec![
                native
                    .canonicalize()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            ],
            "the companion CLI is the native interface, not the ACP adapter"
        );
    }

    /// A binary distribution runs the binary inside the managed tree.
    #[cfg(unix)]
    #[test]
    fn a_managed_binary_installation_resolves_the_native_binary() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("vibex.db");
        let root = temp.path().join("managed-agents");
        let service =
            AgentInstallService::new(&db_path, &root, ProviderConfigService::new(&db_path))
                .unwrap();
        let install_root = root.join("agents/cursor/1.0.0-fixture");
        let binary = install_root.join("dist-package/cursor-agent");
        fs::create_dir_all(binary.parent().unwrap()).unwrap();
        fs::write(&binary, b"fixture").unwrap();
        write_json_private(
            &install_root.join("vibex-install.json"),
            &InstallManifest {
                registry_agent_id: "cursor".to_string(),
                version: "1.0.0".to_string(),
                fingerprint: "fixture".to_string(),
                runtime_version: None,
                runtime_dependencies: BTreeMap::new(),
                distribution_kind: AgentManagedDistributionKind::Binary,
                launch: ManifestLaunch::Binary {
                    command: "dist-package/cursor-agent".to_string(),
                    args: vec!["acp".to_string()],
                },
            },
        )
        .unwrap();
        let cursor = AgentId::parse("cursor").unwrap();
        record_managed_install(
            &db_path,
            &cursor,
            "cursor",
            &install_root,
            AgentCommandConfig {
                command: binary.to_string_lossy().into_owned(),
                args: vec!["acp".to_string()],
            },
            AgentManagedDistributionKind::Binary,
        );

        let launch = service.native_cli_launch(&cursor).unwrap();
        assert_eq!(launch.program, binary.to_string_lossy());
        assert!(launch.arguments.is_empty());
    }

    /// Antigravity's managed ACP archive ships `agy_acp_server`, which is a
    /// stdio ACP server rather than the interactive `agy` CLI, so terminal mode
    /// must fall back to `agy` on `PATH` unless the managed binary is `agy`.
    #[cfg(unix)]
    #[test]
    fn a_managed_antigravity_acp_server_falls_back_to_path() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("vibex.db");
        let root = temp.path().join("managed-agents");
        let service =
            AgentInstallService::new(&db_path, &root, ProviderConfigService::new(&db_path))
                .unwrap();
        let install_root = root.join("agents/antigravity/1.5.2-fixture");
        let server_binary = install_root.join("agy_acp_server.par");
        fs::create_dir_all(server_binary.parent().unwrap()).unwrap();
        fs::write(&server_binary, b"fixture").unwrap();
        write_json_private(
            &install_root.join("vibex-install.json"),
            &InstallManifest {
                registry_agent_id: "antigravity-acp".to_string(),
                version: "1.5.2".to_string(),
                fingerprint: "fixture".to_string(),
                runtime_version: None,
                runtime_dependencies: BTreeMap::new(),
                distribution_kind: AgentManagedDistributionKind::Binary,
                launch: ManifestLaunch::Binary {
                    command: "agy_acp_server.par".to_string(),
                    args: vec!["--uid=test".to_string()],
                },
            },
        )
        .unwrap();
        let antigravity = AgentId::parse("antigravity").unwrap();
        record_managed_install(
            &db_path,
            &antigravity,
            "antigravity-acp",
            &install_root,
            AgentCommandConfig {
                command: server_binary.to_string_lossy().into_owned(),
                args: vec!["--uid=test".to_string()],
            },
            AgentManagedDistributionKind::Binary,
        );
        assert!(
            service.native_cli_launch(&antigravity).is_none(),
            "the ACP server binary must never be launched in a terminal session"
        );

        let cli_binary = install_root.join("agy");
        fs::write(&cli_binary, b"fixture").unwrap();
        write_json_private(
            &install_root.join("vibex-install.json"),
            &InstallManifest {
                registry_agent_id: "antigravity-acp".to_string(),
                version: "1.5.17".to_string(),
                fingerprint: "fixture".to_string(),
                runtime_version: None,
                runtime_dependencies: BTreeMap::new(),
                distribution_kind: AgentManagedDistributionKind::Binary,
                launch: ManifestLaunch::Binary {
                    command: "agy".to_string(),
                    args: vec!["acp".to_string()],
                },
            },
        )
        .unwrap();
        let launch = service
            .native_cli_launch(&antigravity)
            .expect("a managed agy binary should launch directly");
        assert_eq!(launch.program, cli_binary.to_string_lossy());
        assert!(launch.arguments.is_empty());

        let unified_binary = install_root.join("antigravity");
        fs::write(&unified_binary, b"fixture").unwrap();
        write_json_private(
            &install_root.join("vibex-install.json"),
            &InstallManifest {
                registry_agent_id: "antigravity-acp".to_string(),
                version: "1.5.32".to_string(),
                fingerprint: "fixture".to_string(),
                runtime_version: None,
                runtime_dependencies: BTreeMap::new(),
                distribution_kind: AgentManagedDistributionKind::Binary,
                launch: ManifestLaunch::Binary {
                    command: "antigravity".to_string(),
                    args: vec!["acp".to_string()],
                },
            },
        )
        .unwrap();
        let launch = service
            .native_cli_launch(&antigravity)
            .expect("a managed antigravity 1.5.32 unified CLI binary should launch directly");
        assert_eq!(launch.program, unified_binary.to_string_lossy());
        assert!(launch.arguments.is_empty());
    }

    #[test]
    fn registry_cache_rejects_future_and_expired_timestamps() {
        let temp = tempfile::tempdir().unwrap();
        let metadata = temp.path().join("metadata.json");
        write_json_private(
            &metadata,
            &RegistryCacheMetadata {
                fetched_at_ms: 1_000,
            },
        )
        .unwrap();
        assert!(registry_cache_is_fresh(&metadata, 1_001));
        assert!(!registry_cache_is_fresh(&metadata, 999));
        assert!(!registry_cache_is_fresh(
            &metadata,
            1_000 + REGISTRY_CACHE_MAX_AGE_MS + 1
        ));
    }

    #[test]
    fn rosetta_host_arch_selects_darwin_arm64_archives() {
        let translated_arch = resolve_host_arch("macos", "x86_64", true);
        assert_eq!(translated_arch, "aarch64");
        assert_eq!(
            platform_key_for("macos", translated_arch).unwrap(),
            "darwin-aarch64"
        );
        assert_eq!(
            node_archive_suffix_for("macos", translated_arch).unwrap(),
            "-darwin-arm64.tar.gz"
        );
        assert_eq!(
            uv_archive_filename_for("macos", translated_arch).unwrap(),
            "uv-aarch64-apple-darwin.tar.gz"
        );

        let native_intel_arch = resolve_host_arch("macos", "x86_64", false);
        assert_eq!(native_intel_arch, "x86_64");
        assert_eq!(
            platform_key_for("macos", native_intel_arch).unwrap(),
            "darwin-x86_64"
        );
        assert_eq!(
            node_archive_suffix_for("macos", native_intel_arch).unwrap(),
            "-darwin-x64.tar.gz"
        );
        assert_eq!(
            uv_archive_filename_for("macos", native_intel_arch).unwrap(),
            "uv-x86_64-apple-darwin.tar.gz"
        );
        assert_eq!(resolve_host_arch("linux", "x86_64", true), "x86_64");
    }

    #[cfg(unix)]
    #[test]
    fn a_managed_binary_claude_adapter_resolves_sibling_native_cli_and_acp_command() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("vibex.db");
        let root = temp.path().join("managed-agents");
        let service =
            AgentInstallService::new(&db_path, &root, ProviderConfigService::new(&db_path))
                .unwrap();
        let install_root = root.join("agents/claude/0.113.0-fixture");
        let adapter = install_root.join("claude-agent-acp");
        let sibling_cli = install_root.join("claude");
        fs::create_dir_all(&install_root).unwrap();
        fs::write(&adapter, b"#!/bin/sh\n").unwrap();
        fs::write(&sibling_cli, b"#!/bin/sh\n").unwrap();
        write_json_private(
            &install_root.join("vibex-install.json"),
            &InstallManifest {
                registry_agent_id: "claude-acp".to_string(),
                version: "0.113.0".to_string(),
                fingerprint: "fixture".to_string(),
                runtime_version: None,
                runtime_dependencies: BTreeMap::new(),
                distribution_kind: AgentManagedDistributionKind::Binary,
                launch: ManifestLaunch::Binary {
                    command: "claude-agent-acp".to_string(),
                    args: Vec::new(),
                },
            },
        )
        .unwrap();
        let claude = AgentId::parse("claude").unwrap();
        let acp_cmd = AgentCommandConfig {
            command: adapter.to_string_lossy().into_owned(),
            args: Vec::new(),
        };
        record_managed_install(
            &db_path,
            &claude,
            "claude-acp",
            &install_root,
            acp_cmd.clone(),
            AgentManagedDistributionKind::Binary,
        );

        let launch = service
            .native_cli_launch(&claude)
            .expect("binary-distributed claude-acp should resolve sibling claude CLI");
        assert_eq!(launch.program, sibling_cli.to_string_lossy());
        assert!(launch.arguments.is_empty());
        assert_eq!(service.managed_acp_command(&claude), Some(acp_cmd));
    }

    #[test]
    fn agent_install_subprocesses_apply_windows_no_window_and_linux_pdeathsig() {
        let source = include_str!("agent_install.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("agent_install.rs test module boundary");
        assert!(production.contains("fn spawn_agent_install_command("));
        assert!(production.contains("apply_windows_no_window"));
        assert!(production.contains("spawn_on_parent_death_signal_thread"));
        assert!(production.contains("attach_parent_death_signal"));
        assert_eq!(
            production.matches("command.spawn()").count(),
            1,
            "every production subprocess in agent_install.rs must spawn through spawn_agent_install_command"
        );
        assert!(
            !production.contains("command.output()"),
            "production probes must not bypass spawn_agent_install_command via command.output()"
        );
        assert!(
            !production.contains("command.status()"),
            "production installers must not bypass spawn_agent_install_command via command.status()"
        );
    }

    #[test]
    fn install_progress_guard_emits_real_stages_download_bytes_and_clears_on_drop() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("vibex.db");
        let root = temp.path().join("managed-agents");
        let config_service = ProviderConfigService::new(&db_path);
        let service = AgentInstallService::new(&db_path, &root, config_service.clone()).unwrap();
        let omp = AgentId::parse("omp").unwrap();

        {
            let guard = service.begin_install_progress(omp.clone());
            let initial = config_service
                .managed_install_progress(&omp)
                .expect("guard should immediately publish resolving stage");
            assert_eq!(initial.stage, AgentManagedInstallStage::ResolvingRelease);
            assert_eq!(initial.percent, None);

            guard.reporter().set_download(
                AgentManagedInstallStage::DownloadingPackage,
                AgentManagedInstallActivity::DownloadingPackage,
                25 * 1024 * 1024,
                Some(100 * 1024 * 1024),
                true,
            );
            let downloading = config_service
                .managed_install_progress(&omp)
                .expect("download progress should be recorded");
            assert_eq!(
                downloading.stage,
                AgentManagedInstallStage::DownloadingPackage
            );
            assert_eq!(downloading.percent, Some(25));
            assert_eq!(downloading.downloaded_bytes, Some(25 * 1024 * 1024));
            assert_eq!(downloading.total_bytes, Some(100 * 1024 * 1024));
            assert_eq!(downloading.started_at_ms, initial.started_at_ms);

            // Real tar.gz extraction reports progress through ProgressReader.
            let archive_path = temp.path().join("fixture.tar.gz");
            let extract_dir = temp.path().join("extracted");
            fs::create_dir_all(&extract_dir).unwrap();
            {
                let file = File::create(&archive_path).unwrap();
                let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
                let mut builder = tar::Builder::new(encoder);
                let payload = vec![b'x'; 64 * 1024];
                let mut header = tar::Header::new_gnu();
                header.set_size(payload.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                builder
                    .append_data(&mut header, "bin/omp", payload.as_slice())
                    .unwrap();
                builder.into_inner().unwrap().finish().unwrap();
            }
            let callback = guard.reporter().extract_callback(
                AgentManagedInstallStage::ExtractingAndVerifying,
                AgentManagedInstallActivity::ExtractingAndVerifying,
            );
            extract_tar_gz_with_progress(&archive_path, &extract_dir, Some(callback)).unwrap();
            let extracted = config_service
                .managed_install_progress(&omp)
                .expect("extraction progress should be recorded");
            assert_eq!(
                extracted.stage,
                AgentManagedInstallStage::ExtractingAndVerifying
            );
            assert_eq!(extracted.percent, Some(100));
            assert!(extract_dir.join("bin/omp").is_file());
        }

        assert!(
            config_service.managed_install_progress(&omp).is_none(),
            "dropping InstallProgressGuard must clear live progress"
        );
    }

    #[test]
    fn copy_bounded_to_budget_stops_deflate_stream_without_writing_past_cap() {
        let payload = vec![b'z'; 128 * 1024];
        let mut compressed = Vec::new();
        {
            let mut encoder =
                flate2::write::DeflateEncoder::new(&mut compressed, flate2::Compression::default());
            encoder.write_all(&payload).unwrap();
            encoder.finish().unwrap();
        }
        assert!(
            compressed.len() < 1024,
            "fixture should represent a high-ratio deflate payload"
        );

        let mut reader = flate2::read::DeflateDecoder::new(io::Cursor::new(&compressed));
        let mut out = Vec::new();
        let err = copy_bounded_to_budget(
            &mut reader,
            &mut out,
            1024,
            "agent_zip_extract_failed",
            "Agent zip entry could not be extracted",
        )
        .expect_err("deflate stream exceeding budget must fail");
        assert_eq!(err.code, "agent_archive_unpacked_too_large");
        assert!(
            out.len() <= 1024,
            "bounded copy must never write past remaining_budget, wrote {}",
            out.len()
        );

        let exact_payload = vec![b'k'; 1024];
        let mut exact_reader = io::Cursor::new(&exact_payload);
        let mut exact_out = Vec::new();
        let copied = copy_bounded_to_budget(
            &mut exact_reader,
            &mut exact_out,
            1024,
            "agent_zip_extract_failed",
            "Agent zip entry could not be extracted",
        )
        .expect("exact-budget payload should succeed");
        assert_eq!(copied, 1024);
        assert_eq!(exact_out, exact_payload);
    }

    #[test]
    fn extract_zip_enforces_actual_decompressed_byte_cap_for_spoofed_and_normal_deflate_bombs() {
        use zip::write::SimpleFileOptions;
        use zip::{CompressionMethod, ZipWriter};

        let temp = tempfile::tempdir().unwrap();

        // 1. Single-entry high-ratio deflated ZIP whose decompressed payload (64 KiB)
        //    exceeds the 1024-byte budget fails cleanly with `agent_archive_unpacked_too_large`.
        let bomb_zip_path = temp.path().join("deflate-bomb.zip");
        {
            let file = File::create(&bomb_zip_path).unwrap();
            let mut writer = ZipWriter::new(file);
            writer
                .start_file(
                    "bin/bomb.bin",
                    SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
                )
                .unwrap();
            writer.write_all(&vec![b'A'; 64 * 1024]).unwrap();
            writer.finish().unwrap();
        }
        let bomb_out = temp.path().join("bomb-out");
        fs::create_dir_all(&bomb_out).unwrap();
        let err = extract_zip_with_progress_and_limit(&bomb_zip_path, &bomb_out, None, 1024)
            .expect_err("deflated ZIP exceeding byte budget must fail");
        assert_eq!(err.code, "agent_archive_unpacked_too_large");
        assert!(
            !bomb_out.join("bin/bomb.bin").exists(),
            "oversized ZIP entry must not leave partial files on disk"
        );

        // 2. Spoofed-header deflated ZIP (claims 16 bytes in LFH + CDH while the
        //    deflate stream expands to 64 KiB) is rejected and removes any partial output.
        let mut zip_bytes = fs::read(&bomb_zip_path).unwrap();
        let spoofed_size = 16_u32.to_le_bytes();
        let lfh_pos = zip_bytes
            .windows(4)
            .position(|w| w == b"PK\x03\x04")
            .expect("local file header");
        zip_bytes[lfh_pos + 22..lfh_pos + 26].copy_from_slice(&spoofed_size);
        let cdh_pos = zip_bytes
            .windows(4)
            .position(|w| w == b"PK\x01\x02")
            .expect("central directory header");
        zip_bytes[cdh_pos + 24..cdh_pos + 28].copy_from_slice(&spoofed_size);

        let spoofed_zip_path = temp.path().join("spoofed-bomb.zip");
        fs::write(&spoofed_zip_path, &zip_bytes).unwrap();
        {
            let mut verify = zip::ZipArchive::new(File::open(&spoofed_zip_path).unwrap()).unwrap();
            assert_eq!(
                verify.by_index(0).unwrap().size(),
                16,
                "spoofed ZIP header should report only 16 uncompressed bytes"
            );
        }

        let spoofed_out = temp.path().join("spoofed-out");
        fs::create_dir_all(&spoofed_out).unwrap();
        let err = extract_zip_with_progress_and_limit(&spoofed_zip_path, &spoofed_out, None, 1024)
            .expect_err("spoofed deflate bomb must be rejected without writing past cap");
        assert!(
            matches!(
                err.code.as_str(),
                "agent_archive_unpacked_too_large" | "agent_zip_extract_failed"
            ),
            "unexpected error code: {}",
            err.code
        );
        assert!(
            !spoofed_out.join("bin/bomb.bin").exists(),
            "partial extracted file must be removed when extraction aborts"
        );

        // 3. Multi-entry deflated ZIP whose cumulative payload exceeds the budget.
        let normal_zip_path = temp.path().join("normal-over-budget.zip");
        {
            let file = File::create(&normal_zip_path).unwrap();
            let mut writer = ZipWriter::new(file);
            let options =
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            writer.start_file("part1.bin", options).unwrap();
            writer.write_all(&vec![b'1'; 600]).unwrap();
            writer.start_file("part2.bin", options).unwrap();
            writer.write_all(&vec![b'2'; 600]).unwrap();
            writer.finish().unwrap();
        }
        let normal_out = temp.path().join("normal-out");
        fs::create_dir_all(&normal_out).unwrap();
        let err = extract_zip_with_progress_and_limit(&normal_zip_path, &normal_out, None, 1024)
            .expect_err("cumulative deflated ZIP payload over cap must fail");
        assert_eq!(err.code, "agent_archive_unpacked_too_large");
        assert!(!normal_out.join("part2.bin").exists());

        // 4. Exact-budget deflated ZIP succeeds.
        let exact_zip_path = temp.path().join("exact-budget.zip");
        let exact_payload = vec![b'E'; 1024];
        {
            let file = File::create(&exact_zip_path).unwrap();
            let mut writer = ZipWriter::new(file);
            writer
                .start_file(
                    "ok.bin",
                    SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
                )
                .unwrap();
            writer.write_all(&exact_payload).unwrap();
            writer.finish().unwrap();
        }
        let exact_out = temp.path().join("exact-out");
        fs::create_dir_all(&exact_out).unwrap();
        extract_zip_with_progress_and_limit(&exact_zip_path, &exact_out, None, 1024)
            .expect("exact-budget deflated ZIP should succeed");
        assert_eq!(fs::read(exact_out.join("ok.bin")).unwrap(), exact_payload);
    }

    #[test]
    fn extract_tar_enforces_unpacked_byte_cap_and_preserves_permissions() {
        let temp = tempfile::tempdir().unwrap();
        let archive_path = temp.path().join("bounded.tar.gz");
        let payload = vec![b'B'; 4096];
        {
            let file = File::create(&archive_path).unwrap();
            let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
            let mut builder = tar::Builder::new(encoder);
            let mut header = tar::Header::new_gnu();
            header.set_size(payload.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, "bin/agent", payload.as_slice())
                .unwrap();
            builder.into_inner().unwrap().finish().unwrap();
        }

        let over_dir = temp.path().join("tar-over");
        fs::create_dir_all(&over_dir).unwrap();
        let err = extract_tar_with_strip_and_limit(
            GzDecoder::new(File::open(&archive_path).unwrap()),
            &over_dir,
            0,
            1024,
        )
        .expect_err("tar payload exceeding cap must fail");
        assert_eq!(err.code, "agent_archive_unpacked_too_large");
        assert!(!over_dir.join("bin/agent").exists());

        let ok_dir = temp.path().join("tar-ok");
        fs::create_dir_all(&ok_dir).unwrap();
        extract_tar_with_strip_and_limit(
            GzDecoder::new(File::open(&archive_path).unwrap()),
            &ok_dir,
            0,
            payload.len() as u64,
        )
        .expect("tar payload within cap should extract");
        assert_eq!(fs::read(ok_dir.join("bin/agent")).unwrap(), payload);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(ok_dir.join("bin/agent"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o755);
        }
    }

    #[test]
    fn install_progress_reporter_recovers_from_poisoned_last_emit_mutex() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("vibex.db");
        let config_service = ProviderConfigService::new(&db_path);
        let agent_id = AgentId::parse("codex").unwrap();
        let reporter = InstallProgressReporter::new(config_service.clone(), agent_id.clone());

        let _ = std::thread::spawn({
            let last_emit = Arc::clone(&reporter.last_emit);
            move || {
                let _guard = last_emit.lock().unwrap();
                panic!("intentional last_emit poison");
            }
        })
        .join();
        assert!(reporter.last_emit.is_poisoned());

        reporter.set_download(
            AgentManagedInstallStage::DownloadingPackage,
            AgentManagedInstallActivity::DownloadingPackage,
            512,
            Some(1024),
            false,
        );
        let stored = config_service
            .managed_install_progress(&agent_id)
            .expect("progress should still be recorded after mutex poison recovery");
        assert_eq!(stored.percent, Some(50));
        assert_eq!(stored.downloaded_bytes, Some(512));
    }

    #[test]
    fn registry_cache_readers_reject_symlinks_directories_and_oversize_files() {
        let temp = tempfile::tempdir().unwrap();
        let cache_path = temp.path().join("registry.json");
        let meta_path = temp.path().join("metadata.json");

        // Regular valid files succeed.
        fs::write(&cache_path, br#"{"agents":[]}"#).unwrap();
        assert_eq!(
            read_registry_cache_bytes(&cache_path).as_deref(),
            Some(br#"{"agents":[]}"#.as_slice())
        );
        fs::write(&meta_path, br#"{"fetchedAtMs":12345}"#).unwrap();
        assert_eq!(registry_cache_fetched_at_ms(&meta_path), Some(12345));
        fs::remove_file(&cache_path).unwrap();
        fs::remove_file(&meta_path).unwrap();

        // Directories rejected.
        fs::create_dir_all(&cache_path).unwrap();
        fs::create_dir_all(&meta_path).unwrap();
        assert!(read_registry_cache_bytes(&cache_path).is_none());
        assert!(registry_cache_fetched_at_ms(&meta_path).is_none());
        fs::remove_dir_all(&cache_path).unwrap();
        fs::remove_dir_all(&meta_path).unwrap();

        // Oversize metadata file (> MAX_REGISTRY_METADATA_FILE_BYTES) rejected, and oversize cache
        // file (> MAX_REGISTRY_CACHE_FILE_BYTES) rejected via metadata length cap without huge allocs.
        let mut huge_meta = String::from(r#"{"fetchedAtMs":12345}"#);
        huge_meta.push_str(&" ".repeat(MAX_REGISTRY_METADATA_FILE_BYTES + 16));
        fs::write(&meta_path, huge_meta).unwrap();
        assert!(registry_cache_fetched_at_ms(&meta_path).is_none());
        fs::remove_file(&meta_path).unwrap();

        let oversize_cache = fs::File::create(&cache_path).unwrap();
        oversize_cache
            .set_len((MAX_REGISTRY_CACHE_FILE_BYTES + 1) as u64)
            .unwrap();
        drop(oversize_cache);
        assert!(read_registry_cache_bytes(&cache_path).is_none());
        fs::remove_file(&cache_path).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let external_cache = temp.path().join("external-registry.json");
            fs::write(&external_cache, br#"{"agents":[]}"#).unwrap();
            symlink(&external_cache, &cache_path).unwrap();
            assert!(
                read_registry_cache_bytes(&cache_path).is_none(),
                "symlinked registry cache must be rejected via O_NOFOLLOW"
            );

            let external_meta = temp.path().join("external-metadata.json");
            fs::write(&external_meta, br#"{"fetchedAtMs":99999}"#).unwrap();
            symlink(&external_meta, &meta_path).unwrap();
            assert!(
                registry_cache_fetched_at_ms(&meta_path).is_none(),
                "symlinked registry metadata must be rejected via O_NOFOLLOW"
            );
        }
    }

    #[test]
    fn extract_tar_rejects_trailing_zero_padding_bomb_and_oversized_skipped_dir_payload() {
        let temp = tempfile::tempdir().unwrap();
        let zero_chunk = [0_u8; 64 * 1024];

        // 1. Trailing zero-padding gzip bomb after valid tar EOF blocks (> 16 MiB + 2*budget).
        let trailing_bomb_path = temp.path().join("trailing-zero-bomb.tar.gz");
        {
            let file = File::create(&trailing_bomb_path).unwrap();
            let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            let mut builder = tar::Builder::new(encoder);
            let mut header = tar::Header::new_gnu();
            let payload = b"ok";
            header.set_size(payload.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, "bin/ok.txt", payload.as_slice())
                .unwrap();
            let mut encoder = builder.into_inner().unwrap();
            // Write 17 MiB of trailing compressed zeros past the tar EOF blocks.
            for _ in 0..(17 * 16) {
                encoder.write_all(&zero_chunk).unwrap();
            }
            encoder.finish().unwrap();
        }
        let trailing_out = temp.path().join("trailing-out");
        fs::create_dir_all(&trailing_out).unwrap();
        let err = extract_tar_with_strip_and_limit(
            GzDecoder::new(File::open(&trailing_bomb_path).unwrap()),
            &trailing_out,
            0,
            1024,
        )
        .expect_err("trailing zero-padding gzip bomb must fail");
        assert_eq!(err.code, "agent_archive_unpacked_too_large");

        // 2. Oversized skipped directory payload (directory header claiming 17 MiB body).
        let dir_bomb_path = temp.path().join("dir-payload-bomb.tar.gz");
        {
            let file = File::create(&dir_bomb_path).unwrap();
            let mut encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            let dir_payload_len: u64 = 17 * 1024 * 1024;
            let mut header = tar::Header::new_gnu();
            header.set_path("spoofed-dir/").unwrap();
            header.set_entry_type(tar::EntryType::Directory);
            header.set_mode(0o755);
            header.set_size(dir_payload_len);
            header.set_cksum();
            encoder.write_all(header.as_bytes()).unwrap();
            for _ in 0..(17 * 16) {
                encoder.write_all(&zero_chunk).unwrap();
            }
            encoder.write_all(&[0_u8; 1024]).unwrap();
            encoder.finish().unwrap();
        }
        let dir_bomb_out = temp.path().join("dir-bomb-out");
        fs::create_dir_all(&dir_bomb_out).unwrap();
        let err = extract_tar_with_strip_and_limit(
            GzDecoder::new(File::open(&dir_bomb_path).unwrap()),
            &dir_bomb_out,
            0,
            1024,
        )
        .expect_err("oversized skipped directory payload must fail");
        assert_eq!(err.code, "agent_archive_unpacked_too_large");

        // 3. Normal tar.gz with modest trailing zero padding and duplicate entry still succeeds.
        let dup_tar_path = temp.path().join("duplicate-entries.tar.gz");
        {
            let file = File::create(&dup_tar_path).unwrap();
            let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            let mut builder = tar::Builder::new(encoder);
            for content in [b"first-license".as_slice(), b"second-license".as_slice()] {
                let mut header = tar::Header::new_gnu();
                header.set_size(content.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                builder
                    .append_data(&mut header, "LICENSE", content)
                    .unwrap();
            }
            let mut encoder = builder.into_inner().unwrap();
            encoder.write_all(&[0_u8; 10 * 1024]).unwrap();
            encoder.finish().unwrap();
        }
        let dup_out = temp.path().join("dup-out");
        fs::create_dir_all(&dup_out).unwrap();
        extract_tar_with_strip_and_limit(
            GzDecoder::new(File::open(&dup_tar_path).unwrap()),
            &dup_out,
            0,
            1024,
        )
        .expect("duplicate entries and modest trailing padding should succeed");
        assert_eq!(
            fs::read(dup_out.join("LICENSE")).unwrap(),
            b"second-license"
        );

        // 4. On Unix, pre-existing symlinks at extraction targets are refused via O_NOFOLLOW
        //    in both tar and zip extractors without modifying the symlink target.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

            let sentinel = temp.path().join("sentinel.txt");
            fs::write(&sentinel, b"untouched").unwrap();

            let tar_symlink_out = temp.path().join("tar-symlink-out");
            fs::create_dir_all(&tar_symlink_out).unwrap();
            symlink(&sentinel, tar_symlink_out.join("LICENSE")).unwrap();
            let tar_err = extract_tar_with_strip_and_limit(
                GzDecoder::new(File::open(&dup_tar_path).unwrap()),
                &tar_symlink_out,
                0,
                1024,
            )
            .expect_err("tar extraction must refuse pre-existing symlink target");
            assert_eq!(tar_err.code, "agent_archive_extract_failed");
            assert_eq!(fs::read(&sentinel).unwrap(), b"untouched");

            let zip_path = temp.path().join("single.zip");
            {
                let file = File::create(&zip_path).unwrap();
                let mut writer = ZipWriter::new(file);
                writer
                    .start_file(
                        "LICENSE",
                        SimpleFileOptions::default()
                            .compression_method(CompressionMethod::Stored)
                            .unix_permissions(0o755),
                    )
                    .unwrap();
                writer.write_all(b"zip-license").unwrap();
                writer.finish().unwrap();
            }
            let zip_symlink_out = temp.path().join("zip-symlink-out");
            fs::create_dir_all(&zip_symlink_out).unwrap();
            symlink(&sentinel, zip_symlink_out.join("LICENSE")).unwrap();
            let zip_err =
                extract_zip_with_progress_and_limit(&zip_path, &zip_symlink_out, None, 1024)
                    .expect_err("zip extraction must refuse pre-existing symlink target");
            assert_eq!(zip_err.code, "agent_zip_output_failed");
            assert_eq!(fs::read(&sentinel).unwrap(), b"untouched");
        }
    }

    #[test]
    fn manifest_readers_reject_symlinks_directories_fifos_and_oversize_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("install-root");
        fs::create_dir_all(&root).unwrap();
        let manifest_path = root.join("vibex-install.json");

        let valid_manifest = InstallManifest {
            registry_agent_id: "codex".to_string(),
            version: "1.0.0".to_string(),
            fingerprint: "fp-test".to_string(),
            runtime_version: Some("2.3.4".to_string()),
            runtime_dependencies: BTreeMap::new(),
            distribution_kind: AgentManagedDistributionKind::Npm,
            launch: ManifestLaunch::Binary {
                command: "bin/codex".to_string(),
                args: Vec::new(),
            },
        };
        let valid_json = serde_json::to_string(&valid_manifest).unwrap();

        // 1. Valid regular manifest succeeds.
        fs::write(&manifest_path, &valid_json).unwrap();
        assert_eq!(
            installed_distribution_kind(&root),
            Some(AgentManagedDistributionKind::Npm)
        );
        assert_eq!(
            read_manifest_runtime_version(&root).as_deref(),
            Some("2.3.4")
        );
        fs::remove_file(&manifest_path).unwrap();

        // 2. Oversized manifest (> 1 MiB) is ignored.
        let mut oversized_json = valid_json.clone();
        oversized_json.push_str(&" ".repeat(MAX_INSTALL_MANIFEST_FILE_BYTES + 16));
        fs::write(&manifest_path, oversized_json).unwrap();
        assert!(installed_distribution_kind(&root).is_none());
        assert!(read_manifest_runtime_version(&root).is_none());
        fs::remove_file(&manifest_path).unwrap();

        // 3. Directory at vibex-install.json is ignored.
        fs::create_dir_all(&manifest_path).unwrap();
        assert!(installed_distribution_kind(&root).is_none());
        assert!(read_manifest_runtime_version(&root).is_none());
        fs::remove_dir_all(&manifest_path).unwrap();

        // 4. On Unix, symlinked vibex-install.json and FIFOs are ignored without blocking.
        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt as _;
            use std::os::unix::fs::symlink;

            let external = temp.path().join("external-manifest.json");
            fs::write(&external, &valid_json).unwrap();
            symlink(&external, &manifest_path).unwrap();
            assert!(
                installed_distribution_kind(&root).is_none(),
                "symlinked vibex-install.json must be rejected via O_NOFOLLOW"
            );
            assert!(
                read_manifest_runtime_version(&root).is_none(),
                "symlinked vibex-install.json must be rejected via O_NOFOLLOW"
            );
            fs::remove_file(&manifest_path).unwrap();

            let c_fifo = CString::new(manifest_path.as_os_str().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
            assert!(
                installed_distribution_kind(&root).is_none(),
                "FIFO vibex-install.json must be rejected without blocking"
            );
            assert!(
                read_manifest_runtime_version(&root).is_none(),
                "FIFO vibex-install.json must be rejected without blocking"
            );
            fs::remove_file(&manifest_path).unwrap();
        }
    }

    #[test]
    fn verify_npm_lock_rejects_missing_oversize_directories_symlinks_and_fifos() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("npm-root");
        fs::create_dir_all(&root).unwrap();
        let lock_path = root.join("package-lock.json");

        let package = "@scope/agent";
        let version = "1.2.3";
        let integrity = "sha512-fixture";
        let resolved = canonical_npm_tarball_url(package, version).unwrap();
        let valid_lock = serde_json::json!({
            "packages": {
                "node_modules/@scope/agent": {
                    "version": version,
                    "integrity": integrity,
                    "resolved": resolved,
                }
            }
        });
        let valid_lock_json = serde_json::to_string(&valid_lock).unwrap();

        // 1. Missing package-lock.json maps to agent_npm_lock_missing.
        assert_eq!(
            verify_npm_lock(&root, package, version, integrity, &resolved)
                .unwrap_err()
                .code,
            "agent_npm_lock_missing"
        );

        // 2. Valid regular package-lock.json succeeds.
        fs::write(&lock_path, &valid_lock_json).unwrap();
        verify_npm_lock(&root, package, version, integrity, &resolved).unwrap();
        fs::remove_file(&lock_path).unwrap();

        // 3. Oversized (> 32 MiB) package-lock.json maps to agent_npm_lock_missing.
        File::create(&lock_path)
            .unwrap()
            .set_len(MAX_NPM_PACKAGE_LOCK_FILE_BYTES as u64 + 1)
            .unwrap();
        assert_eq!(
            verify_npm_lock(&root, package, version, integrity, &resolved)
                .unwrap_err()
                .code,
            "agent_npm_lock_missing"
        );
        fs::remove_file(&lock_path).unwrap();

        // 4. Directory at package-lock.json maps to agent_npm_lock_missing.
        fs::create_dir(&lock_path).unwrap();
        assert_eq!(
            verify_npm_lock(&root, package, version, integrity, &resolved)
                .unwrap_err()
                .code,
            "agent_npm_lock_missing"
        );
        fs::remove_dir(&lock_path).unwrap();

        // 5. On Unix, symlinks and FIFOs are rejected via O_NOFOLLOW | O_NONBLOCK without blocking.
        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt as _;
            use std::os::unix::fs::symlink;

            let external = temp.path().join("external-package-lock.json");
            fs::write(&external, &valid_lock_json).unwrap();
            symlink(&external, &lock_path).unwrap();
            assert_eq!(
                verify_npm_lock(&root, package, version, integrity, &resolved)
                    .unwrap_err()
                    .code,
                "agent_npm_lock_missing"
            );
            fs::remove_file(&lock_path).unwrap();

            let c_fifo = CString::new(lock_path.as_os_str().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
            assert_eq!(
                verify_npm_lock(&root, package, version, integrity, &resolved)
                    .unwrap_err()
                    .code,
                "agent_npm_lock_missing"
            );
            fs::remove_file(&lock_path).unwrap();
        }
    }
}
