//! Authoritative runtime service for plugin validation, safe archive staging,
//! local directory attachment, Layer 1 resource projection (MCP/Skills/Prompts),
//! OS keychain secret references, theme plugin collection, and zero-server
//! signed marketplace catalog/advisory governance.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use flate2::read::GzDecoder;
use semver::{Version, VersionReq};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tar::Archive;
use vibex_core::{
    CURRENT_NSH_RUNTIME_VERSION, InstalledPlugin, McpServer, McpServerAgentMatrix,
    McpServerEnvEntry, McpServerHeaderEntry, McpServerId, McpServerScopeKind, McpServerStatus,
    McpServerTransportKind, PLUGIN_API_VERSION, PLUGIN_GATEWAY_WASM_DEFAULT_FUEL,
    PLUGIN_GATEWAY_WASM_MAX_BYTES, PLUGIN_GATEWAY_WASM_MAX_FUEL,
    PLUGIN_GATEWAY_WASM_MAX_MEMORY_PAGES, PLUGIN_IDLE_SUGGESTION_MS, PLUGIN_MAX_EXTRACTED_BYTES,
    PLUGIN_MAX_FILES, PLUGIN_MAX_SINGLE_FILE_BYTES, PLUGIN_MAX_THEME_EXTRACTED_BYTES,
    PLUGIN_THEME_ALLOWED_ICON_SLOTS, PLUGIN_THEME_MAX_DECORATIONS, PluginActionKind,
    PluginActionStatus, PluginAdvisory, PluginAutoUpdatePolicy, PluginAutoUpdateRequest,
    PluginBatchIdsRequest, PluginBatchResult, PluginCallOwnMcpToolRequest, PluginCategory,
    PluginCheckFinding, PluginCheckReport, PluginCheckSeverity, PluginCompatibilityReconcileReport,
    PluginCompatibilityTransition, PluginDetailResponse, PluginEnabledThemePayload,
    PluginGatewayFilterContribution, PluginGatewayFilterFailureMode, PluginGatewayFilterPhase,
    PluginId, PluginInstalledListResponse, PluginKvDeleteRequest, PluginKvGetRequest,
    PluginKvListRequest, PluginKvListResponse, PluginKvSetRequest, PluginLifecycleState,
    PluginLocalAttachRequest, PluginManifest, PluginOAuthCodeExchangeRequest,
    PluginOAuthConnectParams, PluginOAuthContribution, PluginOAuthDeviceAuthStart,
    PluginOAuthGrantFlow, PluginOAuthRedirectMode, PluginOAuthStatus,
    PluginPermissionsUpdateRequest, PluginPinVersionRequest, PluginProxyHttpRequest,
    PluginProxyHttpResponse, PluginPublisherDeviceAuthState, PluginPublisherDeviceAuthStatus,
    PluginResolvedScreenshot, PluginSecretSetRequest, PluginSecretStatus, PluginSetEnabledRequest,
    PluginSettingsUpdateRequest, PluginSourceKind, PluginStdioSandboxMode, PluginThemeContribution,
    PluginThemePreviewPayload, PluginThemePreviewRequest, PluginToolsExposedRequest,
    PluginTrustTier, PluginUiBundleBytes, PluginUiBundleRequest, PluginUninstallRequest,
    PluginVersionRecord, Prompt, PromptId, PromptKind, PromptScopeKind, PromptStatus,
    ProviderSecretBackend, ProviderSecretSetupState, PublishedPluginsResponse,
    ResourceAgentMatrixSourceKind, SUPPORTED_PLUGIN_MANIFEST_SCHEMAS, Skill, SkillId,
    SkillScopeKind, SkillSourceKind, SkillStatus, VibexError, VibexResult, is_cloud_metadata_host,
    is_nsh_runtime_version_compatible, is_plugin_api_version_compatible, is_plugin_segment,
    is_safe_plugin_relative_path, is_safe_plugin_svg_bytes, is_valid_plugin_private_url,
    is_valid_plugin_public_https_url, is_valid_plugin_semver, parse_plugin_manifest_compat,
    plugin_http_host_matches_pattern, plugin_private_host_matches_pattern, unix_timestamp_ms,
};
use vibex_db::{
    AgentConfigRepository, DbConnection, DbConnectionPool, McpServerRepository, PluginActionClaim,
    PluginRepository, PooledDbConnection, PromptRepository, SkillRepository,
};

use crate::mcp_delivery::{AgentMcpDelivery, agent_mcp_delivery};
use crate::plugin_mcp_pool::PluginMcpSessionPool;
use crate::secrets::{
    delete_provider_secret, provider_secret_write_backend, resolve_provider_secret_reference,
    store_provider_secret,
};

fn shared_plugin_oauth_https_client() -> VibexResult<&'static reqwest::blocking::Client> {
    static CLIENT: OnceLock<Result<reqwest::blocking::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::blocking::Client::builder()
                .https_only(true)
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(30))
                .pool_idle_timeout(Duration::from_secs(90))
                .user_agent("Vibex-Plugin-OAuth/0.2")
                .build()
                .map_err(|err| format!("failed to initialize OAuth HTTP client: {err}"))
        })
        .as_ref()
        .map_err(|msg| VibexError::provider("plugin_oauth_http_client_failed", msg.clone()))
}

fn parse_plugin_public_https_endpoint(raw: &str, message: &str) -> VibexResult<reqwest::Url> {
    if !is_valid_plugin_public_https_url(raw) {
        return Err(VibexError::validation("plugin_oauth_url_invalid", message));
    }
    reqwest::Url::parse(raw.trim())
        .map_err(|_| VibexError::validation("plugin_oauth_url_invalid", message))
}

/// Active Ed25519 public key (raw 32 bytes, standard Base64) for verifying
/// `catalog.v1.json.sig` and `advisories.v1.json.sig` from `vibex-ai/vibex-plugins`.
pub const OFFICIAL_PLUGIN_CATALOG_PUBLIC_KEY_B64: &str =
    "dR7/K/FpJ1bx8R4yNQ+N9al4CiceN4oBWbsjgwVuycc=";

/// Current Vibex runtime version used for `minVibexVersion` compatibility checks.
pub const CURRENT_VIBEX_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Default ordered static endpoints for the zero-server catalog & advisory feeds.
/// GitHub Raw (`max-age=300`) leads for freshness; jsDelivr acts as global CDN fallback.
pub const DEFAULT_PLUGIN_CATALOG_ENDPOINTS: &[&str] = &[
    "https://raw.githubusercontent.com/vibex-ai/vibex-plugins/dist",
    "https://cdn.jsdelivr.net/gh/vibex-ai/vibex-plugins@dist",
];

const THEME_FILE_SCHEMA_VERSION: &str = "vibex-theme-file.v1";
const MAX_README_BYTES: usize = 256 * 1024;
const MAX_PLUGIN_MANIFEST_BYTES: usize = 1024 * 1024;
const MAX_PLUGIN_THEME_BYTES: usize = 2 * 1024 * 1024;
const MAX_PLUGIN_SVG_BYTES: usize = 2 * 1024 * 1024;
const MAX_PLUGIN_LAYER1_TEXT_BYTES: usize = 1024 * 1024;
const MAX_PLUGIN_TARGZ_DECOMPRESSED_BYTES: u64 =
    PLUGIN_MAX_THEME_EXTRACTED_BYTES * 2 + 4 * 1024 * 1024;
const MAX_PLUGIN_ARCHIVE_SCAN_ENTRIES: usize = PLUGIN_MAX_FILES * 4;
const PLUGIN_LAST_USED_THROTTLE: Duration = Duration::from_secs(30 * 60);
const PLUGIN_LAST_USED_CACHE_PRUNE_THRESHOLD: usize = 64;
const PLUGIN_LAST_USED_CACHE_MAX_ENTRIES: usize = 512;

#[cfg(unix)]
pub(crate) const fn unix_o_nofollow_flag() -> i32 {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0100
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        )
    ))]
    {
        0x8000
    }
    #[cfg(all(target_os = "android", target_arch = "riscv64"))]
    {
        0x0040_0000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        )),
        not(all(target_os = "android", target_arch = "riscv64"))
    ))]
    {
        0x20000
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        0
    }
}

#[cfg(unix)]
pub(crate) const fn unix_o_nonblock_flag() -> i32 {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0004
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "x86",
            target_arch = "x86_64",
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "riscv64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "s390x",
            target_arch = "loongarch64"
        )
    ))]
    {
        0x0800
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        all(
            any(target_os = "linux", target_os = "android"),
            any(
                target_arch = "x86",
                target_arch = "x86_64",
                target_arch = "arm",
                target_arch = "aarch64",
                target_arch = "riscv64",
                target_arch = "powerpc",
                target_arch = "powerpc64",
                target_arch = "s390x",
                target_arch = "loongarch64"
            )
        )
    )))]
    {
        0
    }
}

#[cfg(unix)]
pub(crate) fn is_unix_nofollow_io_error(err: &std::io::Error) -> bool {
    let Some(code) = err.raw_os_error() else {
        return false;
    };
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        // ELOOP (40) on Linux/Android when O_NOFOLLOW hits a symlink.
        code == 40
    }
    #[cfg(target_os = "freebsd")]
    {
        // EMLINK (31) / ELOOP (62) on FreeBSD.
        matches!(code, 31 | 62)
    }
    #[cfg(target_os = "netbsd")]
    {
        // EFTYPE (79) / ELOOP (62) on NetBSD.
        matches!(code, 79 | 62)
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "openbsd",
        target_os = "dragonfly"
    ))]
    {
        // ELOOP (62) on Darwin / OpenBSD / DragonFly.
        code == 62
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "macos",
        target_os = "ios",
        target_os = "openbsd",
        target_os = "dragonfly"
    )))]
    {
        let _ = code;
        false
    }
}

#[cfg(not(unix))]
pub(crate) fn is_unix_nofollow_io_error(_err: &std::io::Error) -> bool {
    false
}

#[derive(Debug)]
pub(crate) enum ConfinedFileReadError {
    NotFound,
    UnsafePath(String),
    SymlinkOrSpecial(String),
    TooLarge { max_bytes: usize },
    InvalidUtf8(std::string::FromUtf8Error),
    Io(std::io::Error),
}

impl std::fmt::Display for ConfinedFileReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(f, "file not found"),
            Self::UnsafePath(msg) => write!(f, "{msg}"),
            Self::SymlinkOrSpecial(msg) => write!(f, "{msg}"),
            Self::TooLarge { max_bytes } => {
                write!(f, "file exceeded {max_bytes}-byte safety ceiling")
            }
            Self::InvalidUtf8(err) => write!(f, "invalid UTF-8: {err}"),
            Self::Io(err) => write!(f, "{err}"),
        }
    }
}

/// Opens a regular file in a single non-blocking symlink-rejecting `open()` call
/// on Unix (`O_NOFOLLOW | O_NONBLOCK`) and verifies `fstat` reports a regular file.
pub(crate) fn open_regular_file_single_open(
    path: &Path,
) -> Result<(fs::File, fs::Metadata), ConfinedFileReadError> {
    #[cfg(not(unix))]
    {
        let lstat = fs::symlink_metadata(path).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                ConfinedFileReadError::NotFound
            } else {
                ConfinedFileReadError::Io(err)
            }
        })?;
        if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
            return Err(ConfinedFileReadError::SymlinkOrSpecial(format!(
                "path `{}` is not a regular file",
                path.display()
            )));
        }
    }
    #[cfg(unix)]
    let pre_lstat = if unix_o_nofollow_flag() == 0 || unix_o_nonblock_flag() == 0 {
        let lstat = fs::symlink_metadata(path).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                ConfinedFileReadError::NotFound
            } else {
                ConfinedFileReadError::Io(err)
            }
        })?;
        if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
            return Err(ConfinedFileReadError::SymlinkOrSpecial(format!(
                "path `{}` is not a regular file",
                path.display()
            )));
        }
        Some(lstat)
    } else {
        None
    };

    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        let flags = unix_o_nofollow_flag() | unix_o_nonblock_flag();
        if flags != 0 {
            options.custom_flags(flags);
        }
    }
    let file = options.open(path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            ConfinedFileReadError::NotFound
        } else if is_unix_nofollow_io_error(&err) {
            ConfinedFileReadError::SymlinkOrSpecial(format!(
                "path `{}` must not be a symbolic link",
                path.display()
            ))
        } else {
            ConfinedFileReadError::Io(err)
        }
    })?;
    let fstat = file.metadata().map_err(ConfinedFileReadError::Io)?;
    if !fstat.file_type().is_file() {
        return Err(ConfinedFileReadError::SymlinkOrSpecial(format!(
            "path `{}` is not a regular file",
            path.display()
        )));
    }
    #[cfg(unix)]
    if let Some(lstat) = pre_lstat {
        use std::os::unix::fs::MetadataExt as _;
        if (lstat.dev(), lstat.ino()) != (fstat.dev(), fstat.ino()) {
            return Err(ConfinedFileReadError::SymlinkOrSpecial(format!(
                "path `{}` changed concurrently while opening",
                path.display()
            )));
        }
    }
    Ok((file, fstat))
}

fn read_opened_file_bounded(
    file: fs::File,
    fstat: &fs::Metadata,
    max_bytes: usize,
) -> Result<Vec<u8>, ConfinedFileReadError> {
    if fstat.len() > max_bytes as u64 {
        return Err(ConfinedFileReadError::TooLarge { max_bytes });
    }
    let initial_cap =
        usize::try_from(fstat.len().min(max_bytes as u64).min(64 * 1024)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(ConfinedFileReadError::Io)?;
    if bytes.len() > max_bytes {
        return Err(ConfinedFileReadError::TooLarge { max_bytes });
    }
    Ok(bytes)
}

pub(crate) fn read_regular_file_bytes_nofollow_nonblock_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<Vec<u8>, ConfinedFileReadError> {
    let (file, fstat) = open_regular_file_single_open(path)?;
    read_opened_file_bounded(file, &fstat, max_bytes)
}

pub(crate) fn read_regular_file_utf8_nofollow_nonblock_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<String, ConfinedFileReadError> {
    let bytes = read_regular_file_bytes_nofollow_nonblock_bounded(path, max_bytes)?;
    String::from_utf8(bytes).map_err(ConfinedFileReadError::InvalidUtf8)
}

fn verify_confined_regular_file_components(
    root: &Path,
    rel: &str,
) -> Result<(PathBuf, fs::Metadata), ConfinedFileReadError> {
    if rel.is_empty()
        || rel.starts_with('/')
        || rel.starts_with('\\')
        || rel.contains('\\')
        || rel.chars().any(char::is_control)
    {
        return Err(ConfinedFileReadError::UnsafePath(format!(
            "unsafe plugin relative path `{rel}`"
        )));
    }
    let segments: Vec<&str> = rel.split('/').collect();
    if segments.is_empty() {
        return Err(ConfinedFileReadError::UnsafePath(
            "empty plugin relative path".to_owned(),
        ));
    }
    let mut cursor = root.to_path_buf();
    let mut leaf_meta = None;
    for (idx, segment) in segments.iter().enumerate() {
        if segment.is_empty() || *segment == "." || *segment == ".." {
            return Err(ConfinedFileReadError::UnsafePath(format!(
                "unsafe path segment `{segment}` in `{rel}`"
            )));
        }
        let comps: Vec<Component<'_>> = Path::new(segment).components().collect();
        if !matches!(comps.as_slice(), [Component::Normal(_)]) {
            return Err(ConfinedFileReadError::UnsafePath(format!(
                "unsafe path segment `{segment}` in `{rel}`"
            )));
        }
        cursor.push(segment);
        let meta = fs::symlink_metadata(&cursor).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                ConfinedFileReadError::NotFound
            } else {
                ConfinedFileReadError::Io(err)
            }
        })?;
        if meta.file_type().is_symlink() {
            return Err(ConfinedFileReadError::SymlinkOrSpecial(format!(
                "path `{rel}` traverses forbidden symbolic link `{segment}`"
            )));
        }
        let is_last = idx + 1 == segments.len();
        if is_last {
            if !meta.file_type().is_file() {
                return Err(ConfinedFileReadError::SymlinkOrSpecial(format!(
                    "path `{rel}` is not a regular file"
                )));
            }
            leaf_meta = Some(meta);
        } else if !meta.file_type().is_dir() {
            return Err(ConfinedFileReadError::SymlinkOrSpecial(format!(
                "path component `{segment}` in `{rel}` is not a directory"
            )));
        }
    }
    let leaf_meta = leaf_meta.ok_or_else(|| {
        ConfinedFileReadError::UnsafePath(format!("empty plugin relative path `{rel}`"))
    })?;
    Ok((cursor, leaf_meta))
}

fn open_confined_regular_file(
    root: &Path,
    rel: &str,
) -> Result<(fs::File, fs::Metadata), ConfinedFileReadError> {
    let (target_path, lstat) = verify_confined_regular_file_components(root, rel)?;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        let flags = unix_o_nofollow_flag() | unix_o_nonblock_flag();
        if flags != 0 {
            options.custom_flags(flags);
        }
    }
    let file = options.open(&target_path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            ConfinedFileReadError::NotFound
        } else if is_unix_nofollow_io_error(&err) {
            ConfinedFileReadError::SymlinkOrSpecial(format!(
                "path `{rel}` must not be a symbolic link"
            ))
        } else {
            ConfinedFileReadError::Io(err)
        }
    })?;
    let fstat = file.metadata().map_err(ConfinedFileReadError::Io)?;
    if !fstat.file_type().is_file() {
        return Err(ConfinedFileReadError::SymlinkOrSpecial(format!(
            "opened file `{rel}` is not a regular file"
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (lstat.dev(), lstat.ino()) != (fstat.dev(), fstat.ino()) {
            return Err(ConfinedFileReadError::SymlinkOrSpecial(format!(
                "file `{rel}` changed concurrently while opening"
            )));
        }
    }
    #[cfg(not(unix))]
    let _ = lstat;
    Ok((file, fstat))
}

fn read_confined_file_bytes(
    root: &Path,
    rel: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, ConfinedFileReadError> {
    let (file, fstat) = open_confined_regular_file(root, rel)?;
    read_opened_file_bounded(file, &fstat, max_bytes)
}

fn read_confined_file_utf8(
    root: &Path,
    rel: &str,
    max_bytes: usize,
) -> Result<String, ConfinedFileReadError> {
    let bytes = read_confined_file_bytes(root, rel, max_bytes)?;
    String::from_utf8(bytes).map_err(ConfinedFileReadError::InvalidUtf8)
}

fn truncate_incomplete_trailing_utf8(buf: &mut Vec<u8>) {
    let len = buf.len();
    if len == 0 {
        return;
    }
    let mut start = len - 1;
    let min_start = len.saturating_sub(4);
    while start > min_start && (buf[start] & 0b1100_0000) == 0b1000_0000 {
        start -= 1;
    }
    let first = buf[start];
    let expected_len = if first < 0x80 {
        1
    } else if (0xC2..=0xDF).contains(&first) {
        2
    } else if (0xE0..=0xEF).contains(&first) {
        3
    } else if (0xF0..=0xF4).contains(&first) {
        4
    } else {
        return;
    };
    if len - start < expected_len {
        buf.truncate(start);
    }
}

fn last_used_throttle_cache() -> &'static Mutex<HashMap<(PathBuf, String), Instant>> {
    static CACHE: OnceLock<Mutex<HashMap<(PathBuf, String), Instant>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn insert_last_used_throttle_entry(
    cache: &mut HashMap<(PathBuf, String), Instant>,
    key: (PathBuf, String),
    now: Instant,
) {
    if cache.len() >= PLUGIN_LAST_USED_CACHE_PRUNE_THRESHOLD {
        cache.retain(|_, at| now.saturating_duration_since(*at) < PLUGIN_LAST_USED_THROTTLE);
    }
    if !cache.contains_key(&key) {
        while cache.len() >= PLUGIN_LAST_USED_CACHE_MAX_ENTRIES {
            let Some(oldest_key) = cache
                .iter()
                .min_by_key(|(_, at)| *at)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            cache.remove(&oldest_key);
        }
    }
    cache.insert(key, now);
}

/// A compiled-ready theme file contributed by an enabled plugin, together with
/// its Theme Pack v2 visual metadata (wallpaper, icon overrides, decorations,
/// and effects) and active install directory.
#[derive(Debug, Clone, PartialEq)]
pub struct EnabledPluginThemeSource {
    pub plugin_id: PluginId,
    pub plugin_slug: String,
    pub version: String,
    pub install_dir: PathBuf,
    pub theme_json: String,
    pub contribution: PluginThemeContribution,
}

/// An enabled, user-approved WebAssembly filter (`vibex:gateway/filter@1.0.0`)
/// loaded from an installed plugin for execution inside `ModelGatewayService`.
#[derive(Debug, Clone, PartialEq)]
pub struct ActivePluginGatewayWasmFilter {
    pub plugin_id: PluginId,
    pub plugin_version: String,
    pub filter_id: String,
    pub route_groups: Vec<String>,
    pub phases: Vec<PluginGatewayFilterPhase>,
    pub failure_mode: PluginGatewayFilterFailureMode,
    pub max_fuel: u64,
    pub priority: i32,
    pub wasm_sha256: String,
    pub wasm_bytes: Vec<u8>,
    pub settings: Value,
}

#[derive(Debug, Clone)]
pub struct PluginConfigService {
    pub(crate) home_dir: PathBuf,
    pub(crate) db_path: PathBuf,
    pub(crate) db_pool: DbConnectionPool,
    pub(crate) catalog_endpoints: Vec<String>,
    pub(crate) catalog_public_key_b64: String,
    #[cfg(test)]
    pub(crate) github_web_base_override: Option<String>,
    #[cfg(test)]
    pub(crate) github_api_base_override: Option<String>,
    #[cfg(test)]
    pub(crate) allow_insecure_local_test_urls: bool,
}

impl PluginConfigService {
    pub fn new(home_dir: impl Into<PathBuf>, db_path: impl Into<PathBuf>) -> Self {
        let db_path = db_path.into();
        let db_pool = DbConnectionPool::new(&db_path);
        Self::with_pool(home_dir, db_pool)
    }

    pub fn with_pool(home_dir: impl Into<PathBuf>, db_pool: DbConnectionPool) -> Self {
        let db_path = db_pool.db_path().to_path_buf();
        Self {
            home_dir: home_dir.into(),
            db_path,
            db_pool,
            catalog_endpoints: DEFAULT_PLUGIN_CATALOG_ENDPOINTS
                .iter()
                .map(|url| (*url).to_owned())
                .collect(),
            catalog_public_key_b64: OFFICIAL_PLUGIN_CATALOG_PUBLIC_KEY_B64.to_owned(),
            #[cfg(test)]
            github_web_base_override: None,
            #[cfg(test)]
            github_api_base_override: None,
            #[cfg(test)]
            allow_insecure_local_test_urls: false,
        }
    }

    pub fn plugins_root(&self) -> PathBuf {
        self.home_dir.join("plugins")
    }

    pub fn store_root(&self) -> PathBuf {
        self.plugins_root().join("store")
    }

    pub fn staging_root(&self) -> PathBuf {
        self.plugins_root().join("tmp")
    }

    pub fn cache_root(&self) -> PathBuf {
        self.plugins_root().join("cache")
    }

    pub fn preview_cache_root(&self) -> PathBuf {
        self.plugins_root().join("preview-cache")
    }

    #[cfg(test)]
    pub(crate) fn with_test_catalog_endpoints(
        mut self,
        endpoints: Vec<String>,
        public_key_b64: String,
    ) -> Self {
        self.catalog_endpoints = endpoints;
        self.catalog_public_key_b64 = public_key_b64;
        self.allow_insecure_local_test_urls = true;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_test_github_bases(mut self, web_base: &str, api_base: &str) -> Self {
        self.github_web_base_override = Some(web_base.to_owned());
        self.github_api_base_override = Some(api_base.to_owned());
        self
    }

    pub(crate) fn open_migrated_db(&self) -> VibexResult<PooledDbConnection> {
        self.db_pool.open_migrated()
    }

    // -----------------------------------------------------------------------
    // Deterministic `plugin_check`
    // -----------------------------------------------------------------------

    /// Runs the authoritative metadata, filesystem safety, declared asset, and
    /// theme-file validation suite against a local plugin directory.
    pub fn check_local_plugin(&self, directory: &Path) -> VibexResult<PluginCheckReport> {
        if !directory.exists() || !directory.is_dir() {
            return Err(VibexError::validation(
                "plugin_directory_not_found",
                format!("plugin directory `{}` does not exist", directory.display()),
            ));
        }
        let manifest_raw = match read_confined_file_utf8(
            directory,
            "vibex-plugin.json",
            MAX_PLUGIN_MANIFEST_BYTES,
        ) {
            Ok(raw) => raw,
            Err(ConfinedFileReadError::NotFound) => {
                return Ok(PluginCheckReport {
                    valid: false,
                    manifest: None,
                    file_count: 0,
                    total_bytes: 0,
                    findings: vec![PluginCheckFinding::error(
                        "plugin_manifest_missing",
                        Some("vibex-plugin.json"),
                        "directory does not contain a vibex-plugin.json manifest",
                    )],
                });
            }
            Err(ConfinedFileReadError::SymlinkOrSpecial(msg))
            | Err(ConfinedFileReadError::UnsafePath(msg)) => {
                return Ok(PluginCheckReport {
                    valid: false,
                    manifest: None,
                    file_count: 0,
                    total_bytes: 0,
                    findings: vec![PluginCheckFinding::error(
                        "plugin_archive_unsafe",
                        Some("vibex-plugin.json"),
                        msg,
                    )],
                });
            }
            Err(ConfinedFileReadError::TooLarge { max_bytes }) => {
                return Ok(PluginCheckReport {
                    valid: false,
                    manifest: None,
                    file_count: 0,
                    total_bytes: 0,
                    findings: vec![PluginCheckFinding::error(
                        "plugin_archive_unsafe",
                        Some("vibex-plugin.json"),
                        format!("vibex-plugin.json exceeds maximum size ({max_bytes} bytes)"),
                    )],
                });
            }
            Err(err) => {
                return Err(VibexError::validation(
                    "plugin_manifest_unreadable",
                    format!("failed to read vibex-plugin.json: {err}"),
                ));
            }
        };
        let manifest: PluginManifest = match parse_plugin_manifest_compat(&manifest_raw) {
            Ok(parsed) => parsed,
            Err(err) => {
                return Ok(PluginCheckReport {
                    valid: false,
                    manifest: None,
                    file_count: 1,
                    total_bytes: manifest_raw.len() as u64,
                    findings: vec![PluginCheckFinding::error(
                        err.code,
                        Some("vibex-plugin.json"),
                        err.message,
                    )],
                });
            }
        };

        let mut findings = manifest.validate();
        let max_total_bytes = if manifest.category == PluginCategory::Theme {
            PLUGIN_MAX_THEME_EXTRACTED_BYTES
        } else {
            PLUGIN_MAX_EXTRACTED_BYTES
        };

        let mut file_count = 0usize;
        let mut total_bytes = 0u64;
        walk_and_validate_directory(
            directory,
            directory,
            max_total_bytes,
            &mut file_count,
            &mut total_bytes,
            &mut findings,
        )?;

        // Verify declared asset paths exist inside the directory.
        let mut required_paths: Vec<(&str, &str)> = Vec::new();
        if let Some(icon) = manifest.icon.as_deref() {
            required_paths.push(("icon", icon));
        }
        if let Some(icon_light) = manifest.icon_light.as_deref() {
            required_paths.push(("iconLight", icon_light));
        }
        if let Some(icon_dark) = manifest.icon_dark.as_deref() {
            required_paths.push(("iconDark", icon_dark));
        }
        for view in &manifest.contributes.views {
            if let Some(icon) = view.icon.as_deref() {
                required_paths.push(("contributes.views.icon", icon));
            }
            if let Some(icon_light) = view.icon_light.as_deref() {
                required_paths.push(("contributes.views.iconLight", icon_light));
            }
            if let Some(icon_dark) = view.icon_dark.as_deref() {
                required_paths.push(("contributes.views.iconDark", icon_dark));
            }
        }
        for theme in &manifest.contributes.themes {
            required_paths.push(("contributes.themes", theme.path.as_str()));
            if let Some(wallpaper) = &theme.wallpaper {
                if let Some(light) = wallpaper.light.as_deref() {
                    required_paths.push(("contributes.themes.wallpaper.light", light));
                }
                if let Some(dark) = wallpaper.dark.as_deref() {
                    required_paths.push(("contributes.themes.wallpaper.dark", dark));
                }
            }
            for (slot, rel) in &theme.icon_overrides {
                if !PLUGIN_THEME_ALLOWED_ICON_SLOTS.contains(&slot.as_str()) {
                    findings.push(PluginCheckFinding::error(
                        "plugin_theme_invalid",
                        Some(format!("contributes.themes.iconOverrides.{slot}")),
                        format!("unknown icon override slot `{slot}`"),
                    ));
                } else if !is_safe_plugin_relative_path(rel)
                    || !rel.to_ascii_lowercase().ends_with(".svg")
                {
                    findings.push(PluginCheckFinding::error(
                        "plugin_theme_invalid",
                        Some(format!("contributes.themes.iconOverrides.{slot}")),
                        format!("icon override `{rel}` must be a safe relative .svg path"),
                    ));
                } else {
                    required_paths.push(("contributes.themes.iconOverrides", rel.as_str()));
                }
            }
            if theme.decorations.len() > PLUGIN_THEME_MAX_DECORATIONS {
                findings.push(PluginCheckFinding::error(
                    "plugin_theme_invalid",
                    Some("contributes.themes.decorations"),
                    format!(
                        "theme declares {} decorations (maximum is {PLUGIN_THEME_MAX_DECORATIONS})",
                        theme.decorations.len()
                    ),
                ));
            }
            for deco in &theme.decorations {
                let lower = deco.asset.to_ascii_lowercase();
                let allowed_ext = [".png", ".webp", ".gif", ".jpg", ".jpeg", ".svg"]
                    .iter()
                    .any(|ext| lower.ends_with(ext));
                if !is_safe_plugin_relative_path(&deco.asset) || !allowed_ext {
                    findings.push(PluginCheckFinding::error(
                        "plugin_theme_invalid",
                        Some("contributes.themes.decorations"),
                        format!(
                            "decoration asset `{}` must be a safe relative image/SVG path",
                            deco.asset
                        ),
                    ));
                } else {
                    required_paths.push(("contributes.themes.decorations", deco.asset.as_str()));
                }
            }
            if let Some(effects) = &theme.effects {
                if let Some(border) = &effects.composer_border {
                    if !matches!(border.kind.as_str(), "glow" | "festive_shimmer" | "frost") {
                        findings.push(PluginCheckFinding::error(
                            "plugin_theme_invalid",
                            Some("contributes.themes.effects.composerBorder.kind"),
                            format!("unsupported composerBorder effect kind `{}`", border.kind),
                        ));
                    }
                    for color in &border.colors {
                        if parse_hex_rgb(color).is_none() {
                            findings.push(PluginCheckFinding::error(
                                "plugin_theme_invalid",
                                Some("contributes.themes.effects.composerBorder.colors"),
                                format!("invalid hex color `{color}`"),
                            ));
                        }
                    }
                }
                if let Some(ambient) = &effects.ambient {
                    if !matches!(ambient.kind.as_str(), "snowfall" | "stardust" | "aurora") {
                        findings.push(PluginCheckFinding::error(
                            "plugin_theme_invalid",
                            Some("contributes.themes.effects.ambient.kind"),
                            format!("unsupported ambient effect kind `{}`", ambient.kind),
                        ));
                    }
                    for color in &ambient.colors {
                        if parse_hex_rgb(color).is_none() {
                            findings.push(PluginCheckFinding::error(
                                "plugin_theme_invalid",
                                Some("contributes.themes.effects.ambient.colors"),
                                format!("invalid hex color `{color}`"),
                            ));
                        }
                    }
                }
            }
        }
        for view in &manifest.contributes.views {
            required_paths.push(("contributes.views", view.entry.as_str()));
        }
        if let Some(bg_entry) = manifest.contributes.background_entry.as_deref() {
            required_paths.push(("contributes.backgroundEntry", bg_entry));
        }
        for editor in &manifest.contributes.custom_editors {
            required_paths.push(("contributes.customEditors", editor.entry.as_str()));
        }
        for filter in &manifest.contributes.gateway_filters {
            required_paths.push(("contributes.gatewayFilters", filter.wasm.as_str()));
        }
        for skill in &manifest.contributes.skills {
            required_paths.push(("contributes.skills", skill.as_str()));
        }
        for prompt in &manifest.contributes.prompts {
            required_paths.push(("contributes.prompts", prompt.as_str()));
        }
        for hook in &manifest.contributes.hooks {
            required_paths.push(("contributes.hooks", hook.as_str()));
        }

        for (field, rel) in required_paths {
            if !is_safe_plugin_relative_path(rel) {
                continue;
            }
            match verify_confined_regular_file_components(directory, rel) {
                Ok(_) => {}
                Err(ConfinedFileReadError::SymlinkOrSpecial(msg))
                | Err(ConfinedFileReadError::UnsafePath(msg)) => {
                    findings.push(PluginCheckFinding::error(
                        "plugin_archive_unsafe",
                        Some(rel),
                        msg,
                    ));
                }
                Err(_) => {
                    findings.push(PluginCheckFinding::error(
                        "plugin_asset_missing",
                        Some(field),
                        format!("declared package file `{rel}` was not found"),
                    ));
                }
            }
        }

        // Static JS bundle validation (forbids unsigned `.nshc`, verifies basic
        // syntax balance, and warns on undeclared `host.call(...)` capabilities).
        let mut checked_js_entries = BTreeSet::new();
        for entry in manifest
            .contributes
            .views
            .iter()
            .map(|v| v.entry.as_str())
            .chain(manifest.contributes.background_entry.as_deref())
            .chain(
                manifest
                    .contributes
                    .custom_editors
                    .iter()
                    .map(|e| e.entry.as_str()),
            )
        {
            if !checked_js_entries.insert(entry.to_owned()) || !is_safe_plugin_relative_path(entry)
            {
                continue;
            }
            if entry.to_ascii_lowercase().ends_with(".nshc") {
                findings.push(PluginCheckFinding::error(
                    "plugin_bytecode_forbidden",
                    Some(entry),
                    "unsigned raw QuickJS bytecode (.nshc) is forbidden; ship a UTF-8 JS source bundle (.js)",
                ));
                continue;
            }
            if let Ok(source) =
                read_confined_file_utf8(directory, entry, PLUGIN_MAX_SINGLE_FILE_BYTES as usize)
            {
                validate_plugin_js_bundle_static(&manifest, entry, &source, &mut findings);
            }
        }

        // Static validation for declared Model Gateway Wasm filters (`contributes.gatewayFilters`).
        for filter in &manifest.contributes.gateway_filters {
            if !is_safe_plugin_relative_path(&filter.wasm) {
                continue;
            }
            match read_confined_file_bytes(directory, &filter.wasm, PLUGIN_GATEWAY_WASM_MAX_BYTES) {
                Ok(bytes) => {
                    validate_plugin_gateway_wasm_static(filter, &bytes, &mut findings);
                }
                Err(ConfinedFileReadError::NotFound) => {}
                Err(ConfinedFileReadError::TooLarge { max_bytes }) => {
                    findings.push(PluginCheckFinding::error(
                        "plugin_gateway_wasm_too_large",
                        Some(filter.wasm.clone()),
                        format!(
                            "gateway Wasm module `{}` exceeds maximum size ({max_bytes} bytes)",
                            filter.wasm
                        ),
                    ));
                }
                Err(ConfinedFileReadError::SymlinkOrSpecial(msg))
                | Err(ConfinedFileReadError::UnsafePath(msg)) => {
                    findings.push(PluginCheckFinding::error(
                        "plugin_archive_unsafe",
                        Some(filter.wasm.clone()),
                        msg,
                    ));
                }
                Err(ConfinedFileReadError::InvalidUtf8(_)) | Err(ConfinedFileReadError::Io(_)) => {
                    findings.push(PluginCheckFinding::error(
                        "plugin_gateway_wasm_invalid",
                        Some(filter.wasm.clone()),
                        format!(
                            "gateway Wasm module `{}` could not be read safely",
                            filter.wasm
                        ),
                    ));
                }
            }
        }

        // Validate every declared theme JSON file (schema, mode, colors, contrast)
        // and sanitize SVG assets referenced by Theme Pack v2 iconOverrides / decorations.
        for theme in &manifest.contributes.themes {
            if is_safe_plugin_relative_path(&theme.path) {
                match read_confined_file_utf8(directory, &theme.path, MAX_PLUGIN_THEME_BYTES) {
                    Ok(raw) => validate_plugin_theme_json(&raw, &theme.path, &mut findings),
                    Err(ConfinedFileReadError::NotFound) => {}
                    Err(ConfinedFileReadError::TooLarge { max_bytes }) => {
                        findings.push(PluginCheckFinding::error(
                            "plugin_archive_unsafe",
                            Some(theme.path.clone()),
                            format!(
                                "theme file `{}` exceeds maximum size ({max_bytes} bytes)",
                                theme.path
                            ),
                        ));
                    }
                    Err(ConfinedFileReadError::SymlinkOrSpecial(msg))
                    | Err(ConfinedFileReadError::UnsafePath(msg)) => {
                        findings.push(PluginCheckFinding::error(
                            "plugin_archive_unsafe",
                            Some(theme.path.clone()),
                            msg,
                        ));
                    }
                    Err(ConfinedFileReadError::InvalidUtf8(err)) => {
                        findings.push(PluginCheckFinding::error(
                            "plugin_theme_invalid",
                            Some(theme.path.clone()),
                            format!("theme file `{}` is not valid UTF-8: {err}", theme.path),
                        ));
                    }
                    Err(ConfinedFileReadError::Io(err)) => {
                        findings.push(PluginCheckFinding::error(
                            "plugin_theme_invalid",
                            Some(theme.path.clone()),
                            format!("failed to read theme file `{}`: {err}", theme.path),
                        ));
                    }
                }
            }
            for (slot, rel) in &theme.icon_overrides {
                if is_safe_plugin_relative_path(rel) {
                    match read_confined_file_bytes(directory, rel, MAX_PLUGIN_SVG_BYTES) {
                        Ok(bytes) => {
                            if !is_safe_plugin_svg_bytes(&bytes) {
                                findings.push(PluginCheckFinding::error(
                                    "plugin_theme_invalid",
                                    Some(format!("contributes.themes.iconOverrides.{slot}")),
                                    format!("SVG icon `{rel}` failed static safety validation"),
                                ));
                            }
                        }
                        Err(ConfinedFileReadError::NotFound) => {}
                        Err(ConfinedFileReadError::TooLarge { max_bytes }) => {
                            findings.push(PluginCheckFinding::error(
                                "plugin_archive_unsafe",
                                Some(format!("contributes.themes.iconOverrides.{slot}")),
                                format!(
                                    "SVG icon `{rel}` exceeds maximum size ({max_bytes} bytes)"
                                ),
                            ));
                        }
                        Err(ConfinedFileReadError::SymlinkOrSpecial(msg))
                        | Err(ConfinedFileReadError::UnsafePath(msg)) => {
                            findings.push(PluginCheckFinding::error(
                                "plugin_archive_unsafe",
                                Some(format!("contributes.themes.iconOverrides.{slot}")),
                                msg,
                            ));
                        }
                        Err(ConfinedFileReadError::InvalidUtf8(_))
                        | Err(ConfinedFileReadError::Io(_)) => {
                            findings.push(PluginCheckFinding::error(
                                "plugin_theme_invalid",
                                Some(format!("contributes.themes.iconOverrides.{slot}")),
                                format!("SVG icon `{rel}` could not be read safely"),
                            ));
                        }
                    }
                }
            }
            for deco in &theme.decorations {
                if is_safe_plugin_relative_path(&deco.asset)
                    && deco.asset.to_ascii_lowercase().ends_with(".svg")
                {
                    match read_confined_file_bytes(directory, &deco.asset, MAX_PLUGIN_SVG_BYTES) {
                        Ok(bytes) => {
                            if !is_safe_plugin_svg_bytes(&bytes) {
                                findings.push(PluginCheckFinding::error(
                                    "plugin_theme_invalid",
                                    Some("contributes.themes.decorations"),
                                    format!(
                                        "SVG decoration `{}` failed static safety validation",
                                        deco.asset
                                    ),
                                ));
                            }
                        }
                        Err(ConfinedFileReadError::NotFound) => {}
                        Err(ConfinedFileReadError::TooLarge { max_bytes }) => {
                            findings.push(PluginCheckFinding::error(
                                "plugin_archive_unsafe",
                                Some("contributes.themes.decorations"),
                                format!(
                                    "SVG decoration `{}` exceeds maximum size ({max_bytes} bytes)",
                                    deco.asset
                                ),
                            ));
                        }
                        Err(ConfinedFileReadError::SymlinkOrSpecial(msg))
                        | Err(ConfinedFileReadError::UnsafePath(msg)) => {
                            findings.push(PluginCheckFinding::error(
                                "plugin_archive_unsafe",
                                Some("contributes.themes.decorations"),
                                msg,
                            ));
                        }
                        Err(ConfinedFileReadError::InvalidUtf8(_))
                        | Err(ConfinedFileReadError::Io(_)) => {
                            findings.push(PluginCheckFinding::error(
                                "plugin_theme_invalid",
                                Some("contributes.themes.decorations"),
                                format!("SVG decoration `{}` could not be read safely", deco.asset),
                            ));
                        }
                    }
                }
            }
        }

        let valid = !findings
            .iter()
            .any(|finding| finding.severity == PluginCheckSeverity::Error);

        Ok(PluginCheckReport {
            valid,
            manifest: Some(manifest),
            file_count,
            total_bytes,
            findings,
        })
    }

    // -----------------------------------------------------------------------
    // Installed Listing, Details & Local Attachment
    // -----------------------------------------------------------------------

    pub fn list_installed_plugins(&self) -> VibexResult<PluginInstalledListResponse> {
        self.reconcile_installed_compatibility_once();
        let conn = self.open_migrated_db()?;
        let now_ms = unix_timestamp_ms();
        let plugins = PluginRepository::list_plugins(&conn)?;
        let advisories = PluginRepository::list_advisories(&conn)?;
        let idle_plugin_ids = plugins
            .iter()
            .filter(|plugin| {
                plugin.lifecycle_state == PluginLifecycleState::Enabled
                    && !plugin.idle_keep_forever
                    && now_ms
                        .saturating_sub(plugin.last_used_at_ms.unwrap_or(plugin.installed_at_ms))
                        >= PLUGIN_IDLE_SUGGESTION_MS
            })
            .map(|plugin| plugin.plugin_id.clone())
            .collect();
        Ok(PluginInstalledListResponse {
            plugins,
            advisories,
            idle_plugin_ids,
        })
    }

    fn reconcile_installed_compatibility_once(&self) {
        type ReconcileCache = Mutex<BTreeSet<(PathBuf, &'static str, &'static str)>>;
        static RECONCILED: OnceLock<ReconcileCache> = OnceLock::new();
        let key = (
            self.db_path.clone(),
            CURRENT_VIBEX_VERSION,
            CURRENT_NSH_RUNTIME_VERSION,
        );
        let cache = RECONCILED.get_or_init(|| Mutex::new(BTreeSet::new()));
        {
            let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
            if !guard.insert(key) {
                return;
            }
        }
        let _ = self.reconcile_installed_compatibility();
    }

    /// Re-evaluates every installed plugin against the current Vibex host and
    /// embedded `nsh` runtime versions (P0-3).
    ///
    /// - Incompatible `Enabled` plugins transition cleanly to
    ///   [`PluginLifecycleState::Incompatible`], disable their Layer 1
    ///   projections, and evict pooled MCP workers while preserving all
    ///   persisted settings, permissions, and Keychain secrets.
    /// - Previously `Incompatible` plugins whose compatibility is restored
    ///   (e.g. after upgrading or rolling back Vibex) recover to `Enabled`.
    pub fn reconcile_installed_compatibility(
        &self,
    ) -> VibexResult<PluginCompatibilityReconcileReport> {
        self.reconcile_installed_compatibility_for(
            CURRENT_VIBEX_VERSION,
            CURRENT_NSH_RUNTIME_VERSION,
        )
    }

    pub fn reconcile_installed_compatibility_for(
        &self,
        current_vibex_version: &str,
        current_nsh_version: &str,
    ) -> VibexResult<PluginCompatibilityReconcileReport> {
        let conn = self.open_migrated_db()?;
        let plugins = PluginRepository::list_plugins(&conn)?;
        let now_ms = unix_timestamp_ms();
        let mut report = PluginCompatibilityReconcileReport {
            checked_count: plugins.len(),
            ..Default::default()
        };

        for plugin in &plugins {
            scrub_legacy_plugin_mcp_secrets_on_conn(&conn, plugin)?;
        }

        for plugin in plugins {
            let compat_err = check_manifest_compatibility_against(
                &plugin.manifest,
                current_vibex_version,
                current_nsh_version,
            )
            .err();

            match (plugin.lifecycle_state, compat_err) {
                (PluginLifecycleState::Enabled, Some((code, msg))) => {
                    PluginRepository::set_lifecycle_state(
                        &conn,
                        &plugin.plugin_id,
                        PluginLifecycleState::Incompatible,
                        Some(&code),
                        Some(&msg),
                        now_ms,
                    )?;
                    PluginMcpSessionPool::global().evict_plugin(&plugin.plugin_id);
                    if let Some(updated) = PluginRepository::get_plugin(&conn, &plugin.plugin_id)? {
                        let _ = sync_plugin_layer1_resources(&conn, &updated, None);
                    }
                    report
                        .marked_incompatible
                        .push(PluginCompatibilityTransition {
                            plugin_id: plugin.plugin_id,
                            installed_version: plugin.installed_version,
                            previous_state: PluginLifecycleState::Enabled,
                            next_state: PluginLifecycleState::Incompatible,
                            error_code: Some(code),
                            message: Some(msg),
                        });
                }
                (PluginLifecycleState::Incompatible, None)
                    if assert_not_blocked_by_advisory(
                        &conn,
                        &plugin.plugin_id,
                        &plugin.installed_version,
                    )
                    .is_ok() =>
                {
                    PluginRepository::set_lifecycle_state(
                        &conn,
                        &plugin.plugin_id,
                        PluginLifecycleState::Enabled,
                        None,
                        None,
                        now_ms,
                    )?;
                    if let Some(updated) = PluginRepository::get_plugin(&conn, &plugin.plugin_id)? {
                        let versions = PluginRepository::list_versions(&conn, &plugin.plugin_id)?;
                        let active_dir = active_install_dir_for_plugin(&updated, &versions);
                        let _ =
                            sync_plugin_layer1_resources(&conn, &updated, active_dir.as_deref());
                    }
                    report
                        .recovered_compatible
                        .push(PluginCompatibilityTransition {
                            plugin_id: plugin.plugin_id,
                            installed_version: plugin.installed_version,
                            previous_state: PluginLifecycleState::Incompatible,
                            next_state: PluginLifecycleState::Enabled,
                            error_code: None,
                            message: None,
                        });
                }
                _ => {}
            }
        }
        Ok(report)
    }

    pub fn get_plugin_detail(&self, plugin_id: &PluginId) -> VibexResult<PluginDetailResponse> {
        let conn = self.open_migrated_db()?;
        let plugin = PluginRepository::get_plugin(&conn, plugin_id)?.ok_or_else(|| {
            VibexError::validation(
                "plugin_not_found",
                format!("plugin `{plugin_id}` is not installed"),
            )
        })?;
        let versions = PluginRepository::list_versions(&conn, plugin_id)?;
        let permissions = PluginRepository::list_permissions(&conn, plugin_id)?;
        let settings = PluginRepository::list_settings(&conn, plugin_id)?;
        let secrets = PluginRepository::list_secret_refs(&conn, plugin_id)?;
        let advisories = PluginRepository::list_advisories_for_plugin(&conn, plugin_id)?;

        let active_dir = active_install_dir_for_plugin(&plugin, &versions);
        let (readme_markdown, readme_locales, screenshots) = match active_dir.as_deref() {
            Some(dir) => (
                read_bounded_readme_with_images(dir),
                read_bounded_localized_readmes(dir, &plugin.manifest),
                resolve_local_screenshots(dir, &plugin.manifest),
            ),
            None => (None, BTreeMap::new(), Vec::new()),
        };

        let oauth_status = if plugin.manifest.contributes.oauth.is_some() {
            Some(self.plugin_oauth_status(plugin_id)?)
        } else {
            None
        };

        Ok(PluginDetailResponse {
            plugin,
            versions,
            permissions,
            settings,
            secrets,
            advisories,
            readme_markdown,
            readme_locales,
            screenshots,
            oauth_status,
        })
    }

    pub fn attach_local_plugin(
        &self,
        req: PluginLocalAttachRequest,
    ) -> VibexResult<InstalledPlugin> {
        let dir = PathBuf::from(&req.directory);
        let canonical_dir = fs::canonicalize(&dir).map_err(|err| {
            VibexError::validation(
                "plugin_directory_not_found",
                format!("failed to resolve local plugin directory: {err}"),
            )
        })?;
        let report = self.check_local_plugin(&canonical_dir)?;
        if !report.valid {
            let first = report
                .findings
                .iter()
                .find(|f| f.severity == PluginCheckSeverity::Error);
            let (code, msg) = first.map_or_else(
                || {
                    (
                        "plugin_manifest_invalid".to_owned(),
                        "plugin failed validation".to_owned(),
                    )
                },
                |f| (f.code.clone(), f.message.clone()),
            );
            return Err(VibexError::validation(code, msg));
        }
        let manifest = report.manifest.ok_or_else(|| {
            VibexError::validation("plugin_manifest_missing", "plugin manifest missing")
        })?;
        ensure_vibex_compatible(&manifest)?;
        self.assert_not_blocked_by_market_blocklist(&manifest, &[], true, false)?;

        let mut conn = self.open_migrated_db()?;
        assert_not_blocked_by_advisory(&conn, &manifest.id, &manifest.version)?;
        if let Some(existing) = PluginRepository::get_plugin(&conn, &manifest.id)?
            && !matches!(
                existing.source_kind,
                PluginSourceKind::LocalDirectory | PluginSourceKind::AiAuthored
            )
        {
            return Err(VibexError::permission(
                "plugin_id_conflict",
                format!(
                    "plugin `{}` is already installed from {:?}; uninstall it before attaching a local folder with the same ID",
                    manifest.id, existing.source_kind
                ),
            ));
        }

        let content_sha256 = hash_directory_deterministic(&canonical_dir)?;
        let now_ms = unix_timestamp_ms();
        let source_kind = if req.created_by_session_id.is_some() {
            PluginSourceKind::AiAuthored
        } else {
            PluginSourceKind::LocalDirectory
        };
        let expose_by_default = default_expose_tools(&manifest);

        let installed = InstalledPlugin {
            plugin_id: manifest.id.clone(),
            slug: manifest.slug.clone(),
            display_name: manifest.name.clone(),
            source_kind,
            trust_tier: PluginTrustTier::LocalDev,
            category: manifest.category,
            lifecycle_state: PluginLifecycleState::Enabled,
            installed_version: manifest.version.clone(),
            pinned_version: None,
            auto_update_policy: PluginAutoUpdatePolicy::Manual,
            expose_tools_to_agents: expose_by_default,
            idle_keep_forever: false,
            source_uri: Some(canonical_dir.to_string_lossy().into_owned()),
            created_by_session_id: req.created_by_session_id,
            active_content_sha256: content_sha256.clone(),
            manifest: manifest.clone(),
            last_used_at_ms: Some(now_ms),
            last_error_code: None,
            last_error_message: None,
            installed_at_ms: now_ms,
            updated_at_ms: now_ms,
        };
        let version_rec = PluginVersionRecord {
            plugin_id: manifest.id.clone(),
            version: manifest.version.clone(),
            content_sha256,
            install_dir: canonical_dir.to_string_lossy().into_owned(),
            signature_verified: false,
            manifest: manifest.clone(),
            installed_at_ms: now_ms,
        };

        PluginRepository::upsert_plugin(&conn, &installed)?;
        PluginRepository::upsert_version(&conn, &version_rec)?;
        let grants = build_permission_grants(&manifest, &req.approved_permissions);
        if !grants.is_empty() {
            PluginRepository::set_permissions(
                &mut conn,
                &manifest.id,
                &grants,
                &manifest.version,
                now_ms,
            )?;
        }
        sync_plugin_layer1_resources(&conn, &installed, Some(&canonical_dir))?;
        Ok(installed)
    }

    // -----------------------------------------------------------------------
    // Lifecycle Mutations & OS Keychain Secret Persistence
    // -----------------------------------------------------------------------

    pub fn set_plugin_enabled(&self, req: PluginSetEnabledRequest) -> VibexResult<InstalledPlugin> {
        let conn = self.open_migrated_db()?;
        let current = PluginRepository::get_plugin(&conn, &req.plugin_id)?.ok_or_else(|| {
            VibexError::validation(
                "plugin_not_found",
                format!("plugin `{}` is not installed", req.plugin_id),
            )
        })?;
        if req.enabled && current.lifecycle_state == PluginLifecycleState::DisabledByAdvisory {
            return Err(VibexError::permission(
                "plugin_blocked_by_advisory",
                format!(
                    "plugin `{}` is disabled by an active security advisory and cannot be enabled",
                    req.plugin_id
                ),
            ));
        }
        if req.enabled {
            ensure_vibex_compatible(&current.manifest)?;
            assert_not_blocked_by_advisory(&conn, &current.plugin_id, &current.installed_version)?;
        } else {
            PluginMcpSessionPool::global().evict_plugin(&req.plugin_id);
        }
        let next_state = if req.enabled {
            PluginLifecycleState::Enabled
        } else {
            PluginLifecycleState::Disabled
        };
        let now_ms = unix_timestamp_ms();
        PluginRepository::set_lifecycle_state(
            &conn,
            &req.plugin_id,
            next_state,
            None,
            None,
            now_ms,
        )?;
        if req.enabled {
            let _ = self.record_last_used_on_conn(&conn, &req.plugin_id, true);
        }
        let updated = PluginRepository::get_plugin(&conn, &req.plugin_id)?.ok_or_else(|| {
            VibexError::storage(
                "plugin_reload_failed",
                "updated plugin could not be reloaded",
            )
        })?;
        let versions = PluginRepository::list_versions(&conn, &req.plugin_id)?;
        let active_dir = active_install_dir_for_plugin(&updated, &versions);
        sync_plugin_layer1_resources(&conn, &updated, active_dir.as_deref())?;
        Ok(updated)
    }

    pub fn set_plugin_settings(
        &self,
        req: PluginSettingsUpdateRequest,
    ) -> VibexResult<InstalledPlugin> {
        let mut conn = self.open_migrated_db()?;
        if PluginRepository::get_plugin(&conn, &req.plugin_id)?.is_none() {
            return Err(VibexError::validation(
                "plugin_not_found",
                format!("plugin `{}` is not installed", req.plugin_id),
            ));
        }
        PluginRepository::upsert_settings(
            &mut conn,
            &req.plugin_id,
            &req.values,
            unix_timestamp_ms(),
        )?;
        let plugin = PluginRepository::get_plugin(&conn, &req.plugin_id)?.ok_or_else(|| {
            VibexError::storage(
                "plugin_reload_failed",
                "plugin could not be reloaded after settings update",
            )
        })?;
        let versions = PluginRepository::list_versions(&conn, &req.plugin_id)?;
        let install_dir = active_install_dir_for_plugin(&plugin, &versions);
        PluginMcpSessionPool::global().evict_plugin(&req.plugin_id);
        let _ = sync_plugin_layer1_resources(&conn, &plugin, install_dir.as_deref());
        Ok(plugin)
    }

    pub fn set_plugin_secret(
        &self,
        req: PluginSecretSetRequest,
    ) -> VibexResult<PluginSecretStatus> {
        let conn = self.open_migrated_db()?;
        let Some(plugin) = PluginRepository::get_plugin(&conn, &req.plugin_id)? else {
            return Err(VibexError::validation(
                "plugin_not_found",
                format!("plugin `{}` is not installed", req.plugin_id),
            ));
        };
        let key = req.setting_key.trim();
        if key.is_empty()
            || key.len() > 64
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
        {
            return Err(VibexError::validation(
                "plugin_secret_key_invalid",
                format!("plugin secret setting key `{}` is invalid", req.setting_key),
            ));
        }
        let lookup_key = format!("vibex.plugin.{}.{}", req.plugin_id.as_str(), key);
        let secret_ref_id = format!("psec:{}:{}", req.plugin_id.as_str(), key);
        let now_ms = unix_timestamp_ms();
        let backend_label = match provider_secret_write_backend() {
            vibex_core::ProviderSecretBackend::HostFile => "host_file",
            _ => "os_keychain",
        };

        let status = match req.plaintext_value.as_deref().map(str::trim) {
            Some(plaintext) if !plaintext.is_empty() => {
                store_provider_secret(&lookup_key, plaintext)?;
                PluginSecretStatus {
                    secret_ref_id,
                    plugin_id: req.plugin_id.clone(),
                    setting_key: key.to_owned(),
                    backend: backend_label.to_owned(),
                    setup_state: "configured".to_owned(),
                    lookup_key,
                    redacted_hint: redact_secret_hint(plaintext),
                    updated_at_ms: now_ms,
                }
            }
            _ => {
                let _ = delete_provider_secret(&lookup_key);
                PluginRepository::delete_secret_ref(&conn, &req.plugin_id, key)?;
                let versions = PluginRepository::list_versions(&conn, &req.plugin_id)?;
                let install_dir = active_install_dir_for_plugin(&plugin, &versions);
                PluginMcpSessionPool::global().evict_plugin(&req.plugin_id);
                let _ = sync_plugin_layer1_resources(&conn, &plugin, install_dir.as_deref());
                return Ok(PluginSecretStatus {
                    secret_ref_id,
                    plugin_id: req.plugin_id,
                    setting_key: key.to_owned(),
                    backend: backend_label.to_owned(),
                    setup_state: "missing".to_owned(),
                    lookup_key,
                    redacted_hint: String::new(),
                    updated_at_ms: now_ms,
                });
            }
        };

        PluginRepository::upsert_secret_ref(&conn, &status)?;
        let versions = PluginRepository::list_versions(&conn, &req.plugin_id)?;
        let install_dir = active_install_dir_for_plugin(&plugin, &versions);
        PluginMcpSessionPool::global().evict_plugin(&req.plugin_id);
        let _ = sync_plugin_layer1_resources(&conn, &plugin, install_dir.as_deref());
        Ok(status)
    }

    /// Resolves a plugin's Keychain/host-file secret value exclusively on the
    /// host (for secret-injected HTTP requests and MCP env/header projection).
    /// Plaintext secrets must never be handed directly to plugin JS code.
    pub fn resolve_plugin_secret_plaintext(
        &self,
        plugin_id: &PluginId,
        setting_key: &str,
    ) -> VibexResult<Option<String>> {
        let conn = self.open_migrated_db()?;
        resolve_plugin_secret_on_conn(&conn, plugin_id, setting_key)
    }

    /// Resolves `${secret:<key>}`, `${setting:<key>}`, and
    /// `${oauth:access_token}` templates strictly on the host.
    pub fn resolve_plugin_template_string(
        &self,
        plugin_id: &PluginId,
        template: &str,
    ) -> VibexResult<String> {
        let conn = self.open_migrated_db()?;
        Ok(resolve_plugin_template_on_conn(&conn, plugin_id, template))
    }

    /// Returns the non-secret OAuth connection summary for `plugin_id`.
    pub fn plugin_oauth_status(&self, plugin_id: &PluginId) -> VibexResult<PluginOAuthStatus> {
        let conn = self.open_migrated_db()?;
        plugin_oauth_status_on_conn(&conn, plugin_id)
    }

    /// Resolves the host-held OAuth access token for `plugin_id` from Keychain.
    pub fn resolve_plugin_oauth_access_token(
        &self,
        plugin_id: &PluginId,
    ) -> VibexResult<Option<String>> {
        let conn = self.open_migrated_db()?;
        resolve_plugin_secret_on_conn(&conn, plugin_id, PLUGIN_OAUTH_ACCESS_TOKEN_KEY)
    }

    /// Resolves the host-held OAuth refresh token for `plugin_id` from Keychain.
    pub fn resolve_plugin_oauth_refresh_token(
        &self,
        plugin_id: &PluginId,
    ) -> VibexResult<Option<String>> {
        let conn = self.open_migrated_db()?;
        resolve_plugin_secret_on_conn(&conn, plugin_id, PLUGIN_OAUTH_REFRESH_TOKEN_KEY)
    }

    /// Persists OAuth tokens inside the host Keychain and non-secret connection
    /// metadata in SQLite, then re-syncs contributed MCP servers immediately.
    pub fn store_plugin_oauth_tokens(
        &self,
        plugin_id: &PluginId,
        access_token: &str,
        refresh_token: Option<&str>,
        expires_at_ms: Option<i64>,
        account_label: Option<&str>,
        scopes: Vec<String>,
    ) -> VibexResult<PluginOAuthStatus> {
        let mut conn = self.open_migrated_db()?;
        let Some(plugin) = PluginRepository::get_plugin(&conn, plugin_id)? else {
            return Err(VibexError::validation(
                "plugin_not_found",
                format!("plugin `{plugin_id}` is not installed"),
            ));
        };
        let now_ms = unix_timestamp_ms();
        let backend_label = match provider_secret_write_backend() {
            ProviderSecretBackend::HostFile => "host_file",
            _ => "os_keychain",
        };

        let store_key = |conn: &DbConnection, key: &str, val: &str| -> VibexResult<()> {
            let lookup_key = format!("vibex.plugin.{}.{}", plugin_id.as_str(), key);
            store_provider_secret(&lookup_key, val)?;
            let status = PluginSecretStatus {
                secret_ref_id: format!("psec:{}:{}", plugin_id.as_str(), key),
                plugin_id: plugin_id.clone(),
                setting_key: key.to_owned(),
                backend: backend_label.to_owned(),
                setup_state: "configured".to_owned(),
                lookup_key,
                redacted_hint: redact_secret_hint(val),
                updated_at_ms: now_ms,
            };
            PluginRepository::upsert_secret_ref(conn, &status)
        };

        store_key(&conn, PLUGIN_OAUTH_ACCESS_TOKEN_KEY, access_token.trim())?;
        if let Some(rt) = refresh_token.map(str::trim).filter(|s| !s.is_empty()) {
            store_key(&conn, PLUGIN_OAUTH_REFRESH_TOKEN_KEY, rt)?;
        }

        let provider_name = plugin
            .manifest
            .contributes
            .oauth
            .as_ref()
            .map(|o| o.provider_name.clone())
            .unwrap_or_else(|| plugin.display_name.clone());
        let meta = PluginOAuthStatus {
            connected: true,
            provider_name,
            account_label: account_label
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            expires_at_ms,
            scopes,
        };
        let mut settings_map = BTreeMap::new();
        settings_map.insert(
            PLUGIN_OAUTH_META_SETTING_KEY.to_owned(),
            serde_json::to_value(&meta).unwrap_or(Value::Null),
        );
        PluginRepository::upsert_settings(&mut conn, plugin_id, &settings_map, now_ms)?;

        let versions = PluginRepository::list_versions(&conn, plugin_id)?;
        let install_dir = active_install_dir_for_plugin(&plugin, &versions);
        PluginMcpSessionPool::global().evict_plugin(plugin_id);
        let _ = sync_plugin_layer1_resources(&conn, &plugin, install_dir.as_deref());
        Ok(meta)
    }

    /// Disconnects a plugin's OAuth session, deleting stored tokens from
    /// Keychain and clearing injected MCP headers/env.
    pub fn clear_plugin_oauth_tokens(
        &self,
        plugin_id: &PluginId,
    ) -> VibexResult<PluginOAuthStatus> {
        let mut conn = self.open_migrated_db()?;
        let Some(plugin) = PluginRepository::get_plugin(&conn, plugin_id)? else {
            return Err(VibexError::validation(
                "plugin_not_found",
                format!("plugin `{plugin_id}` is not installed"),
            ));
        };
        for key in [
            PLUGIN_OAUTH_ACCESS_TOKEN_KEY,
            PLUGIN_OAUTH_REFRESH_TOKEN_KEY,
        ] {
            let lookup_key = format!("vibex.plugin.{}.{}", plugin_id.as_str(), key);
            let _ = delete_provider_secret(&lookup_key);
            let _ = PluginRepository::delete_secret_ref(&conn, plugin_id, key);
        }
        let provider_name = plugin
            .manifest
            .contributes
            .oauth
            .as_ref()
            .map(|o| o.provider_name.clone())
            .unwrap_or_else(|| plugin.display_name.clone());
        let cleared = PluginOAuthStatus {
            connected: false,
            provider_name,
            account_label: None,
            expires_at_ms: None,
            scopes: Vec::new(),
        };
        let mut settings_map = BTreeMap::new();
        settings_map.insert(
            PLUGIN_OAUTH_META_SETTING_KEY.to_owned(),
            serde_json::to_value(&cleared).unwrap_or(Value::Null),
        );
        PluginRepository::upsert_settings(
            &mut conn,
            plugin_id,
            &settings_map,
            unix_timestamp_ms(),
        )?;

        let versions = PluginRepository::list_versions(&conn, plugin_id)?;
        let install_dir = active_install_dir_for_plugin(&plugin, &versions);
        PluginMcpSessionPool::global().evict_plugin(plugin_id);
        let _ = sync_plugin_layer1_resources(&conn, &plugin, install_dir.as_deref());
        Ok(cleared)
    }

    /// Resolves non-secret OAuth connect parameters for `plugin_id` so a local
    /// or remote desktop client can open the browser and listen for the
    /// loopback callback without ever receiving `client_secret`.
    pub fn prepare_plugin_oauth_connect(
        &self,
        plugin_id: &PluginId,
    ) -> VibexResult<PluginOAuthConnectParams> {
        let conn = self.open_migrated_db()?;
        let Some(plugin) = PluginRepository::get_plugin(&conn, plugin_id)? else {
            return Err(VibexError::validation(
                "plugin_not_found",
                format!("plugin `{plugin_id}` is not installed"),
            ));
        };
        let Some(oauth) = plugin.manifest.contributes.oauth.clone() else {
            return Err(VibexError::validation(
                "plugin_oauth_not_configured",
                format!("plugin `{plugin_id}` does not declare an OAuth contribution"),
            ));
        };
        if !is_valid_plugin_public_https_url(&oauth.token_url) {
            return Err(VibexError::validation(
                "plugin_oauth_url_invalid",
                "OAuth tokenUrl must be a public https:// URL",
            ));
        }
        match oauth.grant_flow {
            PluginOAuthGrantFlow::AuthorizationCode => {
                if !is_valid_plugin_public_https_url(&oauth.authorize_url) {
                    return Err(VibexError::validation(
                        "plugin_oauth_url_invalid",
                        "OAuth authorizeUrl must be a public https:// URL",
                    ));
                }
            }
            PluginOAuthGrantFlow::DeviceCode => {
                if oauth
                    .device_authorize_url
                    .as_deref()
                    .is_none_or(|url| !is_valid_plugin_public_https_url(url))
                {
                    return Err(VibexError::validation(
                        "plugin_oauth_url_invalid",
                        "OAuth deviceAuthorizeUrl must be a public https:// URL",
                    ));
                }
            }
            PluginOAuthGrantFlow::ClientCredentials => {}
        }
        let client_id = self.resolve_plugin_oauth_client_id(plugin_id, &oauth)?;
        Ok(PluginOAuthConnectParams {
            plugin_id: plugin_id.clone(),
            client_id,
            oauth,
        })
    }

    /// Exchanges an authorization code on the authority host using the host's
    /// Keychain-stored `client_secret` (when declared) and persists the
    /// resulting OAuth tokens exclusively on the authority.
    pub fn exchange_plugin_oauth_code(
        &self,
        req: PluginOAuthCodeExchangeRequest,
    ) -> VibexResult<PluginOAuthStatus> {
        let code = req.code.trim();
        if code.is_empty() {
            return Err(VibexError::validation(
                "plugin_oauth_code_missing",
                "OAuth authorization code is required",
            ));
        }
        let params = self.prepare_plugin_oauth_connect(&req.plugin_id)?;
        let contribution = &params.oauth;
        let redirect_uri = req.redirect_uri.trim();
        let parsed_redirect = url::Url::parse(redirect_uri).map_err(|_| {
            VibexError::validation(
                "plugin_oauth_redirect_invalid",
                "OAuth redirect_uri must be a valid callback URL",
            )
        })?;
        let expected_path = contribution
            .redirect_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("/oauth/callback");
        let redirect_valid = match contribution.redirect_mode {
            PluginOAuthRedirectMode::LoopbackEphemeral => {
                parsed_redirect.scheme() == "http"
                    && matches!(
                        parsed_redirect.host_str(),
                        Some("127.0.0.1" | "localhost" | "[::1]")
                    )
                    && parsed_redirect.path() == expected_path
            }
            PluginOAuthRedirectMode::LoopbackFixed => {
                parsed_redirect.scheme() == "http"
                    && matches!(
                        parsed_redirect.host_str(),
                        Some("127.0.0.1" | "localhost" | "[::1]")
                    )
                    && parsed_redirect.path() == expected_path
                    && parsed_redirect
                        .port()
                        .is_some_and(|p| contribution.redirect_ports.contains(&p))
            }
            PluginOAuthRedirectMode::CustomScheme => {
                parsed_redirect.scheme() == "vibex"
                    && parsed_redirect.host_str() == Some("oauth")
                    && (parsed_redirect.path() == "/callback"
                        || parsed_redirect.path() == format!("/callback/{}", req.plugin_id.slug()))
            }
        };
        if !redirect_valid {
            return Err(VibexError::validation(
                "plugin_oauth_redirect_invalid",
                format!(
                    "OAuth redirect_uri `{redirect_uri}` does not match plugin's declared redirectMode"
                ),
            ));
        }
        let client_secret = match contribution.client_secret_setting.as_deref() {
            Some(key) if !key.trim().is_empty() => {
                self.resolve_plugin_secret_plaintext(&req.plugin_id, key.trim())?
            }
            _ => None,
        };

        let endpoint = parse_plugin_public_https_endpoint(
            &contribution.token_url,
            "OAuth tokenUrl must be a public https:// URL",
        )?;
        let http = shared_plugin_oauth_https_client()?;

        let use_basic = contribution
            .token_auth_method
            .as_deref()
            .is_some_and(|m| m.eq_ignore_ascii_case("basic"));

        let mut request = http
            .post(endpoint)
            .timeout(Duration::from_secs(30))
            .header(reqwest::header::ACCEPT, "application/json");

        if use_basic {
            let secret = client_secret.as_deref().ok_or_else(|| {
                VibexError::validation(
                    "plugin_oauth_missing_client_secret",
                    "configure OAuth Client Secret in plugin settings before connecting",
                )
            })?;
            let basic = BASE64_STANDARD.encode(format!("{}:{secret}", params.client_id));
            request = request.header(reqwest::header::AUTHORIZATION, format!("Basic {basic}"));
            let mut body = serde_json::Map::new();
            body.insert(
                "grant_type".to_owned(),
                Value::String("authorization_code".to_owned()),
            );
            body.insert("code".to_owned(), Value::String(code.to_owned()));
            body.insert(
                "redirect_uri".to_owned(),
                Value::String(redirect_uri.to_owned()),
            );
            if let Some(verifier) = req
                .pkce_verifier
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                body.insert(
                    "code_verifier".to_owned(),
                    Value::String(verifier.to_owned()),
                );
            }
            request = request.json(&Value::Object(body));
        } else {
            let mut form: Vec<(&str, String)> = vec![
                ("grant_type", "authorization_code".to_owned()),
                ("code", code.to_owned()),
                ("redirect_uri", redirect_uri.to_owned()),
                ("client_id", params.client_id.clone()),
            ];
            if let Some(secret) = &client_secret {
                form.push(("client_secret", secret.clone()));
            }
            if let Some(verifier) = req
                .pkce_verifier
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                form.push(("code_verifier", verifier.to_owned()));
            }
            let encoded_body = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(form.iter().map(|(k, v)| (*k, v.as_str())))
                .finish();
            request = request
                .header(
                    reqwest::header::CONTENT_TYPE,
                    "application/x-www-form-urlencoded",
                )
                .body(encoded_body);
        }

        let response = request.send().map_err(|err| {
            VibexError::provider(
                "plugin_oauth_token_exchange_failed",
                format!("OAuth token exchange failed: {err}"),
            )
        })?;
        let status = response.status();
        if !status.is_success() {
            return Err(VibexError::provider(
                "plugin_oauth_token_exchange_rejected",
                format!(
                    "OAuth provider rejected token exchange with HTTP {}",
                    status.as_u16()
                ),
            ));
        }

        const MAX_OAUTH_TOKEN_RESPONSE_BYTES: usize = 256 * 1024;
        let mut raw_body = Vec::new();
        response
            .take((MAX_OAUTH_TOKEN_RESPONSE_BYTES + 1) as u64)
            .read_to_end(&mut raw_body)
            .map_err(|err| {
                VibexError::provider(
                    "plugin_oauth_token_read_failed",
                    format!("failed to read OAuth token response: {err}"),
                )
            })?;
        if raw_body.len() > MAX_OAUTH_TOKEN_RESPONSE_BYTES {
            return Err(VibexError::provider(
                "plugin_oauth_token_response_too_large",
                "OAuth token response exceeded maximum allowed size",
            ));
        }

        let token_json: Value = serde_json::from_slice(&raw_body).map_err(|err| {
            VibexError::provider(
                "plugin_oauth_token_parse_failed",
                format!("failed to parse OAuth token response JSON: {err}"),
            )
        })?;
        let access_token = token_json
            .get("access_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                VibexError::provider(
                    "plugin_oauth_token_missing",
                    "OAuth provider response lacked `access_token`",
                )
            })?;
        let refresh_token = token_json
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let expires_at_ms = token_json
            .get("expires_in")
            .and_then(Value::as_i64)
            .filter(|secs| *secs > 0)
            .map(|secs| unix_timestamp_ms() + secs.saturating_mul(1_000));
        let account_label = extract_oauth_account_label_from_token(&token_json);
        let scopes = token_json
            .get("scope")
            .and_then(Value::as_str)
            .map(|s| {
                s.split_whitespace()
                    .map(str::to_owned)
                    .collect::<Vec<String>>()
            })
            .filter(|list| !list.is_empty())
            .unwrap_or_else(|| contribution.scopes.clone());

        self.store_plugin_oauth_tokens(
            &req.plugin_id,
            access_token,
            refresh_token,
            expires_at_ms,
            account_label.as_deref(),
            scopes,
        )
    }

    fn resolve_plugin_oauth_client_id(
        &self,
        plugin_id: &PluginId,
        oauth: &PluginOAuthContribution,
    ) -> VibexResult<String> {
        if let Some(key) = oauth
            .client_id_setting
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && let Ok(val) =
                self.resolve_plugin_template_string(plugin_id, &format!("${{setting:{key}}}"))
            && !val.trim().is_empty()
        {
            return Ok(val.trim().to_owned());
        }
        if let Some(default_id) = oauth
            .default_client_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Ok(default_id.to_owned());
        }
        Err(VibexError::validation(
            "plugin_oauth_missing_client_id",
            format!(
                "configure {} OAuth Client ID in plugin settings first",
                oauth.provider_name
            ),
        ))
    }

    /// Ensures the stored OAuth access token for `plugin_id` is still fresh,
    /// exchanging the Keychain-held `refresh_token` synchronously when near or
    /// past expiry (`<= 60 s`).
    pub fn ensure_fresh_plugin_oauth_access_token_sync(
        &self,
        plugin_id: &PluginId,
        contribution: &PluginOAuthContribution,
    ) -> VibexResult<bool> {
        const OAUTH_REFRESH_SKEW_MS: i64 = 60_000;
        let status = self.plugin_oauth_status(plugin_id)?;
        if !status.connected {
            return Ok(false);
        }
        let needs_refresh = status
            .expires_at_ms
            .is_some_and(|exp| exp <= unix_timestamp_ms().saturating_add(OAUTH_REFRESH_SKEW_MS));
        if !needs_refresh {
            return Ok(false);
        }
        let Some(refresh_token) = self
            .resolve_plugin_oauth_refresh_token(plugin_id)?
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
        else {
            if contribution.grant_flow == PluginOAuthGrantFlow::ClientCredentials {
                self.connect_plugin_oauth_client_credentials(plugin_id)?;
                return Ok(true);
            }
            return Err(VibexError::permission(
                "auth_token_expired",
                "OAuth access token expired and no refresh token is available; reconnect the account in plugin settings",
            ));
        };
        let endpoint = parse_plugin_public_https_endpoint(
            &contribution.token_url,
            "OAuth token endpoint must be a public https:// URL",
        )?;
        let client_id = self.resolve_plugin_oauth_client_id(plugin_id, contribution)?;
        let client_secret = match contribution.client_secret_setting.as_deref() {
            Some(key) if !key.trim().is_empty() => {
                self.resolve_plugin_secret_plaintext(plugin_id, key.trim())?
            }
            _ => None,
        };
        let http = shared_plugin_oauth_https_client()?;
        let use_basic = contribution
            .token_auth_method
            .as_deref()
            .is_some_and(|m| m.eq_ignore_ascii_case("basic"));
        let mut request = http
            .post(endpoint)
            .timeout(Duration::from_secs(20))
            .header(reqwest::header::ACCEPT, "application/json");
        if use_basic {
            let secret = client_secret.as_deref().ok_or_else(|| {
                VibexError::validation(
                    "plugin_oauth_missing_client_secret",
                    "configure OAuth Client Secret in plugin settings before refreshing",
                )
            })?;
            let basic = BASE64_STANDARD.encode(format!("{client_id}:{secret}"));
            request = request.header(reqwest::header::AUTHORIZATION, format!("Basic {basic}"));
            let mut body = serde_json::Map::new();
            body.insert(
                "grant_type".to_owned(),
                Value::String("refresh_token".to_owned()),
            );
            body.insert(
                "refresh_token".to_owned(),
                Value::String(refresh_token.clone()),
            );
            request = request.json(&Value::Object(body));
        } else {
            let mut form: Vec<(&str, String)> = vec![
                ("grant_type", "refresh_token".to_owned()),
                ("refresh_token", refresh_token.clone()),
                ("client_id", client_id),
            ];
            if let Some(secret) = &client_secret {
                form.push(("client_secret", secret.clone()));
            }
            let encoded_body = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(form.iter().map(|(k, v)| (*k, v.as_str())))
                .finish();
            request = request
                .header(
                    reqwest::header::CONTENT_TYPE,
                    "application/x-www-form-urlencoded",
                )
                .body(encoded_body);
        }

        let response = request.send().map_err(|err| {
            VibexError::provider(
                "plugin_oauth_token_refresh_failed",
                format!("OAuth token refresh failed: {err}"),
            )
        })?;
        let status_code = response.status();
        if !status_code.is_success() {
            return Err(VibexError::provider(
                "plugin_oauth_token_refresh_rejected",
                format!(
                    "OAuth provider rejected token refresh with HTTP {}",
                    status_code.as_u16()
                ),
            ));
        }
        const MAX_OAUTH_TOKEN_RESPONSE_BYTES: usize = 256 * 1024;
        let mut raw_body = Vec::new();
        response
            .take((MAX_OAUTH_TOKEN_RESPONSE_BYTES + 1) as u64)
            .read_to_end(&mut raw_body)
            .map_err(|err| {
                VibexError::provider(
                    "plugin_oauth_token_read_failed",
                    format!("failed to read OAuth refresh response: {err}"),
                )
            })?;
        if raw_body.len() > MAX_OAUTH_TOKEN_RESPONSE_BYTES {
            return Err(VibexError::provider(
                "plugin_oauth_token_response_too_large",
                "OAuth refresh response exceeded maximum allowed size",
            ));
        }
        let token_json: Value = serde_json::from_slice(&raw_body).map_err(|err| {
            VibexError::provider(
                "plugin_oauth_token_parse_failed",
                format!("failed to parse OAuth refresh response JSON: {err}"),
            )
        })?;
        let new_access_token = token_json
            .get("access_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                VibexError::provider(
                    "plugin_oauth_token_missing",
                    "OAuth refresh response lacked `access_token`",
                )
            })?;
        let next_refresh_token = token_json
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&refresh_token);
        let expires_at_ms = token_json
            .get("expires_in")
            .and_then(Value::as_i64)
            .filter(|secs| *secs > 0)
            .map(|secs| unix_timestamp_ms() + secs.saturating_mul(1_000));
        let account_label =
            extract_oauth_account_label_from_token(&token_json).or(status.account_label);
        let scopes = token_json
            .get("scope")
            .and_then(Value::as_str)
            .map(|s| {
                s.split_whitespace()
                    .map(str::to_owned)
                    .collect::<Vec<String>>()
            })
            .filter(|list| !list.is_empty())
            .unwrap_or_else(|| {
                if status.scopes.is_empty() {
                    contribution.scopes.clone()
                } else {
                    status.scopes
                }
            });
        self.store_plugin_oauth_tokens(
            plugin_id,
            new_access_token,
            Some(next_refresh_token),
            expires_at_ms,
            account_label.as_deref(),
            scopes,
        )?;
        PluginMcpSessionPool::global().evict_plugin(plugin_id);
        Ok(true)
    }

    /// Acquires or refreshes an OAuth 2.0 access token using the
    /// `client_credentials` grant flow strictly on the authority host (P0-4).
    pub fn connect_plugin_oauth_client_credentials(
        &self,
        plugin_id: &PluginId,
    ) -> VibexResult<PluginOAuthStatus> {
        let params = self.prepare_plugin_oauth_connect(plugin_id)?;
        let contribution = &params.oauth;
        if contribution.grant_flow != PluginOAuthGrantFlow::ClientCredentials {
            return Err(VibexError::validation(
                "plugin_oauth_grant_mismatch",
                "plugin OAuth does not declare `client_credentials` grantFlow",
            ));
        }
        let client_secret = match contribution.client_secret_setting.as_deref() {
            Some(key) if !key.trim().is_empty() => {
                self.resolve_plugin_secret_plaintext(plugin_id, key.trim())?
            }
            _ => None,
        }
        .ok_or_else(|| {
            VibexError::validation(
                "plugin_oauth_missing_client_secret",
                "configure OAuth Client Secret in plugin settings before connecting",
            )
        })?;

        let endpoint = parse_plugin_public_https_endpoint(
            &contribution.token_url,
            "OAuth tokenUrl must be a public https:// URL",
        )?;
        let http = shared_plugin_oauth_https_client()?;

        let use_basic = contribution
            .token_auth_method
            .as_deref()
            .is_some_and(|m| m.eq_ignore_ascii_case("basic"));
        let mut request = http
            .post(endpoint)
            .timeout(Duration::from_secs(20))
            .header(reqwest::header::ACCEPT, "application/json");
        if use_basic {
            let basic = BASE64_STANDARD.encode(format!("{}:{client_secret}", params.client_id));
            request = request.header(reqwest::header::AUTHORIZATION, format!("Basic {basic}"));
            let mut body = serde_json::Map::new();
            body.insert(
                "grant_type".to_owned(),
                Value::String("client_credentials".to_owned()),
            );
            if !contribution.scopes.is_empty() {
                body.insert(
                    "scope".to_owned(),
                    Value::String(contribution.scopes.join(" ")),
                );
            }
            request = request.json(&Value::Object(body));
        } else {
            let mut form: Vec<(&str, String)> = vec![
                ("grant_type", "client_credentials".to_owned()),
                ("client_id", params.client_id.clone()),
                ("client_secret", client_secret),
            ];
            if !contribution.scopes.is_empty() {
                form.push(("scope", contribution.scopes.join(" ")));
            }
            let encoded = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(form.iter().map(|(k, v)| (*k, v.as_str())))
                .finish();
            request = request
                .header(
                    reqwest::header::CONTENT_TYPE,
                    "application/x-www-form-urlencoded",
                )
                .body(encoded);
        }

        let response = request.send().map_err(|err| {
            VibexError::provider(
                "plugin_oauth_token_exchange_failed",
                format!("OAuth client_credentials exchange failed: {err}"),
            )
        })?;
        if !response.status().is_success() {
            return Err(VibexError::provider(
                "plugin_oauth_token_exchange_rejected",
                format!(
                    "OAuth provider rejected client_credentials grant with HTTP {}",
                    response.status().as_u16()
                ),
            ));
        }
        const MAX_OAUTH_TOKEN_RESPONSE_BYTES: usize = 256 * 1024;
        let mut raw_body = Vec::new();
        response
            .take((MAX_OAUTH_TOKEN_RESPONSE_BYTES + 1) as u64)
            .read_to_end(&mut raw_body)
            .map_err(|err| {
                VibexError::provider(
                    "plugin_oauth_token_read_failed",
                    format!("failed reading OAuth token response: {err}"),
                )
            })?;
        if raw_body.len() > MAX_OAUTH_TOKEN_RESPONSE_BYTES {
            return Err(VibexError::provider(
                "plugin_oauth_token_response_too_large",
                "OAuth token response exceeded maximum allowed size",
            ));
        }
        let token_json: Value = serde_json::from_slice(&raw_body).map_err(|err| {
            VibexError::provider(
                "plugin_oauth_token_parse_failed",
                format!("failed parsing OAuth token response: {err}"),
            )
        })?;
        let access_token = token_json
            .get("access_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                VibexError::provider(
                    "plugin_oauth_token_missing",
                    "OAuth client_credentials response lacked `access_token`",
                )
            })?;
        let expires_at_ms = token_json
            .get("expires_in")
            .and_then(Value::as_i64)
            .filter(|secs| *secs > 0)
            .map(|secs| unix_timestamp_ms() + secs.saturating_mul(1_000));
        let account_label = extract_oauth_account_label_from_token(&token_json)
            .or_else(|| Some(format!("{} (app)", contribution.provider_name)));
        let scopes = token_json
            .get("scope")
            .and_then(Value::as_str)
            .map(|s| s.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
            .filter(|list| !list.is_empty())
            .unwrap_or_else(|| contribution.scopes.clone());
        let status = self.store_plugin_oauth_tokens(
            plugin_id,
            access_token,
            None,
            expires_at_ms,
            account_label.as_deref(),
            scopes,
        )?;
        PluginMcpSessionPool::global().evict_plugin(plugin_id);
        Ok(status)
    }

    /// Starts an RFC 8628 OAuth 2.0 Device Authorization Grant for a plugin
    /// declaring `grantFlow: "device_code"` (P0-4).
    pub fn start_plugin_oauth_device_flow(
        &self,
        plugin_id: &PluginId,
    ) -> VibexResult<PluginOAuthDeviceAuthStart> {
        let params = self.prepare_plugin_oauth_connect(plugin_id)?;
        let contribution = &params.oauth;
        if contribution.grant_flow != PluginOAuthGrantFlow::DeviceCode {
            return Err(VibexError::validation(
                "plugin_oauth_grant_mismatch",
                "plugin OAuth does not declare `device_code` grantFlow",
            ));
        }
        let device_url = contribution
            .device_authorize_url
            .as_deref()
            .ok_or_else(|| {
                VibexError::validation(
                    "plugin_oauth_url_invalid",
                    "OAuth deviceAuthorizeUrl is required for device_code grantFlow",
                )
            })?;
        let device_endpoint = parse_plugin_public_https_endpoint(
            device_url,
            "OAuth deviceAuthorizeUrl must be a public https:// URL",
        )?;
        let http = shared_plugin_oauth_https_client()?;
        let mut form: Vec<(&str, String)> = vec![("client_id", params.client_id.clone())];
        if !contribution.scopes.is_empty() {
            form.push(("scope", contribution.scopes.join(" ")));
        }
        let encoded = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form.iter().map(|(k, v)| (*k, v.as_str())))
            .finish();
        let response = http
            .post(device_endpoint)
            .timeout(Duration::from_secs(20))
            .header(reqwest::header::ACCEPT, "application/json")
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(encoded)
            .send()
            .map_err(|err| {
                VibexError::provider(
                    "plugin_oauth_device_start_failed",
                    format!("device authorization request failed: {err}"),
                )
            })?;
        if !response.status().is_success() {
            return Err(VibexError::provider(
                "plugin_oauth_device_start_rejected",
                format!(
                    "device authorization endpoint returned HTTP {}",
                    response.status().as_u16()
                ),
            ));
        }
        let body: Value = response.json().map_err(|err| {
            VibexError::provider(
                "plugin_oauth_device_parse_failed",
                format!("failed parsing device authorization response: {err}"),
            )
        })?;
        let device_code = body
            .get("device_code")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                VibexError::provider(
                    "plugin_oauth_device_missing_code",
                    "device authorization response lacked `device_code`",
                )
            })?
            .to_owned();
        let user_code = body
            .get("user_code")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let verification_uri = body
            .get("verification_uri")
            .or_else(|| body.get("verification_url"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let verification_uri_complete = body
            .get("verification_uri_complete")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let interval_secs = body
            .get("interval")
            .and_then(Value::as_u64)
            .unwrap_or(5)
            .max(1);
        let expires_in = body
            .get("expires_in")
            .and_then(Value::as_i64)
            .unwrap_or(900)
            .clamp(60, 3600);
        let expires_at_ms = unix_timestamp_ms() + expires_in * 1_000;
        static DEVICE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let seq = DEVICE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let device_code_id = format!(
            "pdev_{}",
            &sha256_hex(format!("{}:{}:{seq}", plugin_id.as_str(), unix_timestamp_ms()).as_bytes())
                [..24]
        );
        plugin_oauth_device_sessions()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                device_code_id.clone(),
                PendingPluginOAuthDevice {
                    plugin_id: plugin_id.clone(),
                    device_code,
                    expires_at_ms,
                },
            );
        Ok(PluginOAuthDeviceAuthStart {
            plugin_id: plugin_id.clone(),
            device_code_id,
            user_code,
            verification_uri,
            verification_uri_complete,
            interval_secs,
            expires_at_ms,
        })
    }

    /// Polls an in-progress RFC 8628 device authorization challenge and persists
    /// exchanged tokens strictly in the host Keychain upon approval.
    pub fn poll_plugin_oauth_device_flow(
        &self,
        device_code_id: &str,
    ) -> VibexResult<PluginPublisherDeviceAuthStatus> {
        let entry = {
            let guard = plugin_oauth_device_sessions()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.get(device_code_id).cloned()
        }
        .ok_or_else(|| {
            VibexError::validation(
                "plugin_oauth_device_not_found",
                "device authorization session was not found or expired",
            )
        })?;
        if unix_timestamp_ms() >= entry.expires_at_ms {
            plugin_oauth_device_sessions()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(device_code_id);
            return Ok(PluginPublisherDeviceAuthStatus {
                state: PluginPublisherDeviceAuthState::Expired,
                account: None,
                message: Some("device authorization expired".to_owned()),
            });
        }
        let params = self.prepare_plugin_oauth_connect(&entry.plugin_id)?;
        let contribution = &params.oauth;
        let client_secret = match contribution.client_secret_setting.as_deref() {
            Some(key) if !key.trim().is_empty() => {
                self.resolve_plugin_secret_plaintext(&entry.plugin_id, key.trim())?
            }
            _ => None,
        };
        let endpoint = parse_plugin_public_https_endpoint(
            &contribution.token_url,
            "OAuth tokenUrl must be a public https:// URL",
        )?;
        let http = shared_plugin_oauth_https_client()?;
        let mut form: Vec<(&str, String)> = vec![
            (
                "grant_type",
                "urn:ietf:params:oauth:grant-type:device_code".to_owned(),
            ),
            ("device_code", entry.device_code.clone()),
            ("client_id", params.client_id.clone()),
        ];
        if let Some(secret) = client_secret {
            form.push(("client_secret", secret));
        }
        let encoded = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form.iter().map(|(k, v)| (*k, v.as_str())))
            .finish();
        let response = http
            .post(endpoint)
            .timeout(Duration::from_secs(20))
            .header(reqwest::header::ACCEPT, "application/json")
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(encoded)
            .send()
            .map_err(|err| {
                VibexError::provider(
                    "plugin_oauth_device_poll_failed",
                    format!("device token poll failed: {err}"),
                )
            })?;
        let payload: Value = response.json().map_err(|err| {
            VibexError::provider(
                "plugin_oauth_token_parse_failed",
                format!("failed parsing device token poll response: {err}"),
            )
        })?;
        if let Some(err_code) = payload.get("error").and_then(Value::as_str) {
            let state = match err_code {
                "authorization_pending" => PluginPublisherDeviceAuthState::Pending,
                "slow_down" => PluginPublisherDeviceAuthState::SlowDown,
                "expired_token" => {
                    plugin_oauth_device_sessions()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(device_code_id);
                    PluginPublisherDeviceAuthState::Expired
                }
                _ => {
                    plugin_oauth_device_sessions()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(device_code_id);
                    PluginPublisherDeviceAuthState::Denied
                }
            };
            return Ok(PluginPublisherDeviceAuthStatus {
                state,
                account: None,
                message: payload
                    .get("error_description")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            });
        }
        let access_token = payload
            .get("access_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                VibexError::provider(
                    "plugin_oauth_token_missing",
                    "device token response lacked `access_token`",
                )
            })?;
        let refresh_token = payload
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let expires_at_ms = payload
            .get("expires_in")
            .and_then(Value::as_i64)
            .filter(|secs| *secs > 0)
            .map(|secs| unix_timestamp_ms() + secs.saturating_mul(1_000));
        let account_label = extract_oauth_account_label_from_token(&payload);
        let scopes = payload
            .get("scope")
            .and_then(Value::as_str)
            .map(|s| s.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
            .filter(|list| !list.is_empty())
            .unwrap_or_else(|| contribution.scopes.clone());
        self.store_plugin_oauth_tokens(
            &entry.plugin_id,
            access_token,
            refresh_token,
            expires_at_ms,
            account_label.as_deref(),
            scopes,
        )?;
        plugin_oauth_device_sessions()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(device_code_id);
        PluginMcpSessionPool::global().evict_plugin(&entry.plugin_id);
        Ok(PluginPublisherDeviceAuthStatus {
            state: PluginPublisherDeviceAuthState::Authorized,
            account: None,
            message: account_label,
        })
    }

    /// Executes a capability-gated, secret-injected HTTP request on behalf of an
    /// enabled plugin on the authority host (used by remote desktop plugin views
    /// and headless server tools).
    pub fn proxy_plugin_http_request(
        &self,
        req: PluginProxyHttpRequest,
    ) -> VibexResult<PluginProxyHttpResponse> {
        const MAX_PROXY_BODY_BYTES: usize = 1024 * 1024;
        const MAX_PROXY_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
        const DEFAULT_TIMEOUT_MS: u64 = 15_000;
        const MAX_TIMEOUT_MS: u64 = 30_000;

        let conn = self.open_migrated_db()?;
        let plugin = PluginRepository::get_plugin(&conn, &req.plugin_id)?.ok_or_else(|| {
            VibexError::storage(
                "plugin_not_found",
                format!("plugin `{}` is not installed", req.plugin_id),
            )
        })?;
        if plugin.lifecycle_state != PluginLifecycleState::Enabled {
            return Err(VibexError::permission(
                "plugin_not_enabled",
                format!("plugin `{}` is not enabled", req.plugin_id),
            ));
        }

        let raw_url = req.url.trim();
        if raw_url.is_empty() {
            return Err(VibexError::permission(
                "plugin_network_denied",
                "`url` must be a non-empty URL",
            ));
        }
        let parsed = url::Url::parse(raw_url).map_err(|err| {
            VibexError::validation("plugin_url_invalid", format!("failed to parse url: {err}"))
        })?;
        let host = parsed
            .host_str()
            .ok_or_else(|| VibexError::validation("plugin_url_invalid", "URL has no host"))?;
        if is_cloud_metadata_host(host) {
            return Err(VibexError::permission(
                "plugin_network_denied",
                "cloud instance metadata endpoints are strictly forbidden",
            ));
        }
        let method_str = req
            .method
            .as_deref()
            .unwrap_or("GET")
            .trim()
            .to_ascii_uppercase();
        let method = reqwest::Method::from_bytes(method_str.as_bytes()).map_err(|_| {
            VibexError::validation(
                "plugin_http_method_invalid",
                format!("unsupported HTTP method `{method_str}`"),
            )
        })?;

        let grants: BTreeMap<String, bool> =
            PluginRepository::list_permissions(&conn, &req.plugin_id)?
                .into_iter()
                .map(|g| (g.capability_key, g.granted))
                .collect();
        let is_public_https = is_valid_plugin_public_https_url(raw_url);
        let allowed_public = is_public_https
            && is_plugin_http_request_granted(&plugin, &grants, host, &method_str, parsed.path());
        let allowed_private = !allowed_public
            && is_plugin_private_http_request_granted(
                &conn,
                &plugin,
                &grants,
                raw_url,
                host,
                parsed.port_or_known_default(),
                parsed.path(),
            );
        if !allowed_public && !allowed_private {
            return Err(VibexError::permission(
                "plugin_network_denied",
                format!(
                    "`{method_str} {host}{}` is not allowed by approved public or private network capabilities",
                    parsed.path()
                ),
            ));
        }

        let uses_oauth = req.headers.values().any(|v| v.contains("${oauth:"));
        if uses_oauth && let Some(oauth_cfg) = plugin.manifest.contributes.oauth.as_ref() {
            self.ensure_fresh_plugin_oauth_access_token_sync(&req.plugin_id, oauth_cfg)?;
        }

        let mut resolved_secrets: Vec<String> = Vec::new();
        let mut header_map = reqwest::header::HeaderMap::new();
        for (raw_name, val_tmpl) in &req.headers {
            let resolved = if val_tmpl.contains("${") {
                let expanded = resolve_plugin_template_on_conn(&conn, &req.plugin_id, val_tmpl);
                if val_tmpl.contains("${secret:") || val_tmpl.contains("${oauth:") {
                    let trimmed = expanded.trim();
                    if trimmed.is_empty() || trimmed == "Bearer" || trimmed.ends_with("Bearer") {
                        return Err(VibexError::permission(
                            "auth_missing_credential",
                            format!(
                                "required credential for header `{raw_name}` is not configured"
                            ),
                        ));
                    }
                    collect_template_secret_values_on_conn(
                        &conn,
                        &req.plugin_id,
                        val_tmpl,
                        &mut resolved_secrets,
                    );
                    if expanded.len() >= 6 {
                        resolved_secrets.push(expanded.clone());
                    }
                }
                expanded
            } else {
                val_tmpl.clone()
            };
            if resolved.chars().any(char::is_control) {
                return Err(VibexError::validation(
                    "plugin_invalid_header",
                    format!("header `{raw_name}` contains control characters"),
                ));
            }
            let name = reqwest::header::HeaderName::from_bytes(raw_name.trim().as_bytes())
                .map_err(|_| {
                    VibexError::validation(
                        "plugin_invalid_header",
                        format!("invalid header name `{raw_name}`"),
                    )
                })?;
            let value = reqwest::header::HeaderValue::from_str(&resolved).map_err(|_| {
                VibexError::validation(
                    "plugin_invalid_header",
                    format!("invalid header value for `{raw_name}`"),
                )
            })?;
            header_map.insert(name, value);
        }

        let body_bytes: Option<Vec<u8>> = match req.body {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => {
                if s.len() > MAX_PROXY_BODY_BYTES {
                    return Err(VibexError::validation(
                        "plugin_body_too_large",
                        format!("request body exceeds {MAX_PROXY_BODY_BYTES} bytes"),
                    ));
                }
                Some(s.into_bytes())
            }
            Some(other) => {
                let bytes = serde_json::to_vec(&other).map_err(|err| {
                    VibexError::validation("plugin_invalid_body", err.to_string())
                })?;
                if bytes.len() > MAX_PROXY_BODY_BYTES {
                    return Err(VibexError::validation(
                        "plugin_body_too_large",
                        format!("request body exceeds {MAX_PROXY_BODY_BYTES} bytes"),
                    ));
                }
                if !header_map.contains_key(reqwest::header::CONTENT_TYPE) {
                    header_map.insert(
                        reqwest::header::CONTENT_TYPE,
                        reqwest::header::HeaderValue::from_static("application/json"),
                    );
                }
                Some(bytes)
            }
        };

        let timeout_ms = req
            .timeout_ms
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .clamp(1_000, MAX_TIMEOUT_MS);
        let client = reqwest::blocking::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_millis(timeout_ms))
            .user_agent("Vibex-Plugin-Proxy/0.2")
            .build()
            .map_err(|err| {
                VibexError::provider(
                    "plugin_http_client_failed",
                    format!("failed to initialize HTTP client: {err}"),
                )
            })?;

        let mut builder = client.request(method, parsed).headers(header_map);
        if let Some(body) = body_bytes {
            builder = builder.body(body);
        }
        let resp = builder.send().map_err(|err| {
            let mut msg = format!("network request failed: {err}");
            let mut ordered: Vec<&str> = resolved_secrets
                .iter()
                .map(String::as_str)
                .filter(|s| s.len() >= 6)
                .collect();
            ordered.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
            ordered.dedup();
            for secret in ordered {
                msg = msg.replace(secret, "[REDACTED]");
            }
            VibexError::provider("plugin_http_request_failed", msg)
        })?;

        let status = resp.status().as_u16();
        let ok = resp.status().is_success();
        let mut resp_headers = BTreeMap::new();
        for (k, v) in resp.headers() {
            let name = k.as_str().to_ascii_lowercase();
            if matches!(name.as_str(), "set-cookie" | "authorization") {
                continue;
            }
            if let Ok(s) = v.to_str() {
                resp_headers.insert(name, s.to_owned());
            }
        }

        let mut bytes = Vec::new();
        resp.take((MAX_PROXY_RESPONSE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|err| {
                VibexError::provider(
                    "plugin_http_read_failed",
                    format!("failed reading HTTP response body: {err}"),
                )
            })?;
        if bytes.len() > MAX_PROXY_RESPONSE_BYTES {
            return Err(VibexError::provider(
                "plugin_http_response_too_large",
                format!("response exceeded {MAX_PROXY_RESPONSE_BYTES} bytes"),
            ));
        }
        let body = String::from_utf8_lossy(&bytes).into_owned();
        let json = serde_json::from_str::<Value>(&body).ok();
        Ok(PluginProxyHttpResponse {
            status,
            ok,
            headers: resp_headers,
            body,
            json,
        })
    }

    /// Reads one key from the plugin's authority-side persistent KV store
    /// (`<home_dir>/plugins/kv/<plugin_id>.json`) after checking `storage` grant.
    pub fn plugin_kv_get(&self, req: PluginKvGetRequest) -> VibexResult<Value> {
        self.assert_plugin_storage_granted(&req.plugin_id)?;
        let _guard = plugin_kv_io_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let map = self.read_plugin_kv_map(&req.plugin_id)?;
        Ok(map.get(&req.key).cloned().unwrap_or(Value::Null))
    }

    /// Persists one JSON key/value pair into the plugin's authority-side KV store.
    pub fn plugin_kv_set(&self, req: PluginKvSetRequest) -> VibexResult<()> {
        const MAX_KV_KEYS_PER_PLUGIN: usize = 500;
        const MAX_KV_BYTES_PER_PLUGIN: usize = 1024 * 1024;
        if req.key.is_empty() || req.key.len() > 128 {
            return Err(VibexError::validation(
                "plugin_kv_key_invalid",
                "storage key must be 1..=128 bytes",
            ));
        }
        self.assert_plugin_storage_granted(&req.plugin_id)?;
        let _guard = plugin_kv_io_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut map = self.read_plugin_kv_map(&req.plugin_id)?;
        if !map.contains_key(&req.key) && map.len() >= MAX_KV_KEYS_PER_PLUGIN {
            return Err(VibexError::validation(
                "plugin_kv_limit_exceeded",
                format!("plugin KV store reached limit of {MAX_KV_KEYS_PER_PLUGIN} keys"),
            ));
        }
        map.insert(req.key, req.value);
        let serialized = serde_json::to_vec(&map)
            .map_err(|err| VibexError::storage("plugin_kv_serialize_failed", err.to_string()))?;
        if serialized.len() > MAX_KV_BYTES_PER_PLUGIN {
            return Err(VibexError::validation(
                "plugin_kv_limit_exceeded",
                format!("plugin KV store exceeded {MAX_KV_BYTES_PER_PLUGIN} byte ceiling"),
            ));
        }
        self.write_plugin_kv_bytes(&req.plugin_id, &serialized)
    }

    /// Deletes one key from the plugin's authority-side KV store.
    pub fn plugin_kv_delete(&self, req: PluginKvDeleteRequest) -> VibexResult<bool> {
        self.assert_plugin_storage_granted(&req.plugin_id)?;
        let _guard = plugin_kv_io_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut map = self.read_plugin_kv_map(&req.plugin_id)?;
        let removed = map.remove(&req.key).is_some();
        if removed {
            let serialized = serde_json::to_vec(&map).map_err(|err| {
                VibexError::storage("plugin_kv_serialize_failed", err.to_string())
            })?;
            self.write_plugin_kv_bytes(&req.plugin_id, &serialized)?;
        }
        Ok(removed)
    }

    /// Lists persisted keys (optionally filtered by prefix) in the plugin's KV store.
    pub fn plugin_kv_list(&self, req: PluginKvListRequest) -> VibexResult<PluginKvListResponse> {
        self.assert_plugin_storage_granted(&req.plugin_id)?;
        let _guard = plugin_kv_io_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let map = self.read_plugin_kv_map(&req.plugin_id)?;
        let prefix = req.prefix.as_deref();
        let keys = map
            .keys()
            .filter(|k| prefix.is_none_or(|p| k.starts_with(p)))
            .cloned()
            .collect();
        Ok(PluginKvListResponse { keys })
    }

    /// Invokes a tool on one of the plugin's own declared `contributes.mcpServers`
    /// strictly on the authority host, resolving `${secret:...}`, `${setting:...}`,
    /// and `${oauth:access_token}` placeholders without ever leaking secrets to JS.
    pub fn call_plugin_own_mcp_tool(&self, req: PluginCallOwnMcpToolRequest) -> VibexResult<Value> {
        const MCP_CALL_TIMEOUT: Duration = Duration::from_secs(20);
        const MAX_MCP_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

        let tool_name = req.tool_name.trim();
        if tool_name.is_empty() {
            return Err(VibexError::validation(
                "plugin_mcp_tool_name_missing",
                "`toolName` must be a non-empty string",
            ));
        }
        let arguments = match req.arguments {
            Value::Null => serde_json::json!({}),
            Value::Object(map) => Value::Object(map),
            _ => {
                return Err(VibexError::validation(
                    "plugin_mcp_tool_args_invalid",
                    "`arguments` must be a JSON object",
                ));
            }
        };

        let conn = self.open_migrated_db()?;
        let plugin = PluginRepository::get_plugin(&conn, &req.plugin_id)?.ok_or_else(|| {
            VibexError::storage(
                "plugin_not_found",
                format!("plugin `{}` is not installed", req.plugin_id),
            )
        })?;
        if plugin.lifecycle_state != PluginLifecycleState::Enabled {
            return Err(VibexError::permission(
                "plugin_not_enabled",
                format!("plugin `{}` is not enabled", req.plugin_id),
            ));
        }
        let servers = &plugin.manifest.contributes.mcp_servers;
        if servers.is_empty() {
            return Err(VibexError::permission(
                "plugin_capability_denied",
                format!("plugin `{}` declares no MCP servers", req.plugin_id),
            ));
        }

        let server = match req
            .server_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(target_id) => servers.iter().find(|s| s.id == target_id).ok_or_else(|| {
                VibexError::permission(
                    "plugin_mcp_server_not_found",
                    format!(
                        "MCP server `{target_id}` is not declared by plugin `{}`",
                        req.plugin_id
                    ),
                )
            })?,
            None if servers.len() == 1 => &servers[0],
            None => {
                return Err(VibexError::validation(
                    "plugin_mcp_server_id_required",
                    "plugin declares multiple MCP servers; specify `serverId`",
                ));
            }
        };

        let uses_oauth = server.env.values().any(|v| v.contains("${oauth:"))
            || server.headers.values().any(|v| v.contains("${oauth:"));
        if uses_oauth && let Some(oauth_cfg) = plugin.manifest.contributes.oauth.as_ref() {
            self.ensure_fresh_plugin_oauth_access_token_sync(&req.plugin_id, oauth_cfg)?;
        }

        let mut resolved_secrets: Vec<String> = Vec::new();
        let mut resolve_checked = |label: &str, tmpl: &str| -> VibexResult<String> {
            if !tmpl.contains("${") {
                return Ok(tmpl.to_owned());
            }
            let expanded = resolve_plugin_template_on_conn(&conn, &req.plugin_id, tmpl);
            if tmpl.contains("${secret:") || tmpl.contains("${oauth:") {
                let trimmed = expanded.trim();
                if trimmed.is_empty() || trimmed == "Bearer" || trimmed.ends_with("Bearer") {
                    return Err(VibexError::permission(
                        "auth_missing_credential",
                        format!("required credential for `{label}` is not configured"),
                    ));
                }
                collect_template_secret_values_on_conn(
                    &conn,
                    &req.plugin_id,
                    tmpl,
                    &mut resolved_secrets,
                );
                if expanded.len() >= 6 {
                    resolved_secrets.push(expanded.clone());
                }
            }
            Ok(expanded)
        };

        let scrub = |mut msg: String, secrets: &[String]| -> String {
            let mut ordered: Vec<&str> = secrets
                .iter()
                .map(String::as_str)
                .filter(|s| s.len() >= 6)
                .collect();
            ordered.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
            ordered.dedup();
            for s in ordered {
                msg = msg.replace(s, "[REDACTED]");
            }
            msg
        };

        let result = match server.transport.as_str() {
            "http" | "sse" => {
                let raw_url = server
                    .url
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        VibexError::validation(
                            "plugin_mcp_url_missing",
                            format!("MCP server `{}` is missing a URL", server.id),
                        )
                    })?;
                if !is_valid_plugin_public_https_url(raw_url) {
                    return Err(VibexError::permission(
                        "plugin_network_denied",
                        format!(
                            "MCP server `{}` URL must be a public https:// endpoint",
                            server.id
                        ),
                    ));
                }
                let mut header_map = reqwest::header::HeaderMap::new();
                for (k, tmpl) in &server.headers {
                    let val = resolve_checked(k, tmpl)?;
                    if val.chars().any(char::is_control) {
                        return Err(VibexError::validation(
                            "plugin_invalid_header",
                            format!("header `{k}` contains control characters"),
                        ));
                    }
                    let name = reqwest::header::HeaderName::from_bytes(k.trim().as_bytes())
                        .map_err(|_| {
                            VibexError::validation(
                                "plugin_invalid_header",
                                format!("invalid header name `{k}`"),
                            )
                        })?;
                    let hval = reqwest::header::HeaderValue::from_str(&val).map_err(|_| {
                        VibexError::validation(
                            "plugin_invalid_header",
                            format!("invalid header value for `{k}`"),
                        )
                    })?;
                    header_map.insert(name, hval);
                }
                call_mcp_http_tool(
                    raw_url,
                    header_map,
                    tool_name,
                    arguments,
                    MCP_CALL_TIMEOUT,
                    MAX_MCP_RESPONSE_BYTES,
                )
                .map_err(|err| {
                    VibexError::new(
                        err.category,
                        err.code,
                        scrub(err.message, &resolved_secrets),
                    )
                })
            }
            "stdio" => {
                let command = server
                    .command
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        VibexError::validation(
                            "plugin_mcp_command_missing",
                            format!("stdio MCP server `{}` is missing a command", server.id),
                        )
                    })?;
                let mut env_pairs = Vec::with_capacity(server.env.len());
                for (k, tmpl) in &server.env {
                    let val = resolve_checked(k, tmpl)?;
                    env_pairs.push((k.clone(), val));
                }
                let versions = PluginRepository::list_versions(&conn, &req.plugin_id)?;
                let install_dir = active_install_dir_for_plugin(&plugin, &versions);
                PluginMcpSessionPool::global()
                    .call_tool(
                        &self.home_dir,
                        &req.plugin_id,
                        &server.id,
                        install_dir.as_deref(),
                        command,
                        &server.args,
                        &env_pairs,
                        PluginStdioSandboxMode::Auto,
                        tool_name,
                        arguments,
                        MCP_CALL_TIMEOUT,
                        MAX_MCP_RESPONSE_BYTES,
                    )
                    .map_err(|err| {
                        VibexError::new(
                            err.category,
                            err.code,
                            scrub(err.message, &resolved_secrets),
                        )
                    })
            }
            other => Err(VibexError::validation(
                "plugin_mcp_transport_unsupported",
                format!("unsupported MCP transport `{other}`"),
            )),
        }?;

        let _ = self.record_last_used_on_conn(&conn, &req.plugin_id, false);
        Ok(result)
    }

    /// Resolves a plugin-contributed HTTP/SSE MCP server's live upstream URL
    /// and freshly-authenticated headers (refreshing OAuth tokens and resolving
    /// `${secret:...}` / `${setting:...}` strictly in memory on the authority).
    pub fn resolve_plugin_mcp_http_target(
        &self,
        plugin_id: &PluginId,
        server_id: &str,
    ) -> VibexResult<(String, Vec<(String, String)>)> {
        let conn = self.open_migrated_db()?;
        let plugin = PluginRepository::get_plugin(&conn, plugin_id)?.ok_or_else(|| {
            VibexError::storage(
                "plugin_not_found",
                format!("plugin `{plugin_id}` is not installed"),
            )
        })?;
        if plugin.lifecycle_state != PluginLifecycleState::Enabled {
            return Err(VibexError::permission(
                "plugin_not_enabled",
                format!("plugin `{plugin_id}` is not enabled"),
            ));
        }
        let server = plugin
            .manifest
            .contributes
            .mcp_servers
            .iter()
            .find(|s| s.id == server_id)
            .ok_or_else(|| {
                VibexError::permission(
                    "plugin_mcp_server_not_found",
                    format!("MCP server `{server_id}` is not declared by plugin `{plugin_id}`"),
                )
            })?;
        let url = server
            .url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                VibexError::validation(
                    "plugin_mcp_url_missing",
                    format!("MCP server `{server_id}` lacks a URL"),
                )
            })?
            .to_owned();
        if server.headers.values().any(|v| v.contains("${oauth:"))
            && let Some(oauth_cfg) = plugin.manifest.contributes.oauth.as_ref()
        {
            self.ensure_fresh_plugin_oauth_access_token_sync(plugin_id, oauth_cfg)?;
        }
        let mut headers = Vec::with_capacity(server.headers.len());
        for (k, tmpl) in &server.headers {
            let expanded = resolve_plugin_template_on_conn(&conn, plugin_id, tmpl);
            if tmpl.contains("${") && expanded.trim().is_empty() {
                continue;
            }
            headers.push((k.clone(), expanded));
        }
        Ok((url, headers))
    }

    /// Resolves a plugin-contributed `stdio` MCP server's environment variables
    /// dynamically in memory right before process spawn (refreshing OAuth tokens
    /// when needed), ensuring secrets never rest in plaintext in SQLite.
    pub fn resolve_plugin_mcp_stdio_env(
        &self,
        plugin_id: &PluginId,
        server_id: &str,
    ) -> VibexResult<Vec<(String, String)>> {
        let conn = self.open_migrated_db()?;
        let plugin = PluginRepository::get_plugin(&conn, plugin_id)?.ok_or_else(|| {
            VibexError::storage(
                "plugin_not_found",
                format!("plugin `{plugin_id}` is not installed"),
            )
        })?;
        if plugin.lifecycle_state != PluginLifecycleState::Enabled {
            return Err(VibexError::permission(
                "plugin_not_enabled",
                format!("plugin `{plugin_id}` is not enabled"),
            ));
        }
        let server = plugin
            .manifest
            .contributes
            .mcp_servers
            .iter()
            .find(|s| s.id == server_id)
            .ok_or_else(|| {
                VibexError::permission(
                    "plugin_mcp_server_not_found",
                    format!("MCP server `{server_id}` is not declared by plugin `{plugin_id}`"),
                )
            })?;
        if server.env.values().any(|v| v.contains("${oauth:"))
            && let Some(oauth_cfg) = plugin.manifest.contributes.oauth.as_ref()
        {
            self.ensure_fresh_plugin_oauth_access_token_sync(plugin_id, oauth_cfg)?;
        }
        let mut env_pairs = Vec::with_capacity(server.env.len());
        for (k, tmpl) in &server.env {
            let expanded = resolve_plugin_template_on_conn(&conn, plugin_id, tmpl);
            if tmpl.contains("${") && expanded.trim().is_empty() {
                continue;
            }
            env_pairs.push((k.clone(), expanded));
        }
        Ok(env_pairs)
    }

    fn assert_plugin_storage_granted(&self, plugin_id: &PluginId) -> VibexResult<()> {
        let conn = self.open_migrated_db()?;
        let plugin = PluginRepository::get_plugin(&conn, plugin_id)?.ok_or_else(|| {
            VibexError::storage(
                "plugin_not_found",
                format!("plugin `{plugin_id}` is not installed"),
            )
        })?;
        if plugin.lifecycle_state != PluginLifecycleState::Enabled {
            return Err(VibexError::permission(
                "plugin_not_enabled",
                format!("plugin `{plugin_id}` is not enabled"),
            ));
        }
        if !plugin.manifest.capabilities.storage {
            return Err(VibexError::permission(
                "plugin_capability_denied",
                format!("plugin `{plugin_id}` does not declare `storage` capability"),
            ));
        }
        let granted = PluginRepository::list_permissions(&conn, plugin_id)?
            .into_iter()
            .any(|g| g.capability_key == "storage" && g.granted);
        if !granted {
            return Err(VibexError::permission(
                "plugin_capability_denied",
                format!("plugin `{plugin_id}` is not granted `storage` capability"),
            ));
        }
        Ok(())
    }

    fn plugin_kv_file_path(&self, plugin_id: &PluginId) -> PathBuf {
        self.home_dir
            .join("plugins")
            .join("kv")
            .join(format!("{}.json", plugin_id.as_str()))
    }

    fn read_plugin_kv_map(&self, plugin_id: &PluginId) -> VibexResult<BTreeMap<String, Value>> {
        const MAX_KV_BYTES_PER_PLUGIN: u64 = 1024 * 1024;
        let path = self.plugin_kv_file_path(plugin_id);
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(err) => {
                return Err(VibexError::storage(
                    "plugin_kv_read_failed",
                    format!("failed inspecting plugin KV store: {err}"),
                ));
            }
        };
        if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_KV_BYTES_PER_PLUGIN
        {
            return Err(VibexError::storage(
                "plugin_kv_unsafe",
                "plugin KV file is unsafe or exceeds size ceiling",
            ));
        }
        let bytes = fs::read(&path).map_err(|err| {
            VibexError::storage(
                "plugin_kv_read_failed",
                format!("failed reading plugin KV store: {err}"),
            )
        })?;
        serde_json::from_slice(&bytes).map_err(|err| {
            VibexError::storage(
                "plugin_kv_parse_failed",
                format!("failed parsing plugin KV store: {err}"),
            )
        })
    }

    fn write_plugin_kv_bytes(&self, plugin_id: &PluginId, bytes: &[u8]) -> VibexResult<()> {
        let path = self.plugin_kv_file_path(plugin_id);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| {
                VibexError::storage(
                    "plugin_kv_write_failed",
                    format!("failed creating plugin KV dir: {err}"),
                )
            })?;
        }
        if let Ok(meta) = fs::symlink_metadata(&path)
            && meta.file_type().is_symlink()
        {
            return Err(VibexError::storage(
                "plugin_kv_unsafe",
                "refusing to write through symlinked plugin KV file",
            ));
        }
        fs::write(&path, bytes).map_err(|err| {
            VibexError::storage(
                "plugin_kv_write_failed",
                format!("failed persisting plugin KV store: {err}"),
            )
        })
    }

    pub fn set_plugin_permissions(
        &self,
        req: PluginPermissionsUpdateRequest,
    ) -> VibexResult<InstalledPlugin> {
        let mut conn = self.open_migrated_db()?;
        let plugin = PluginRepository::get_plugin(&conn, &req.plugin_id)?.ok_or_else(|| {
            VibexError::validation(
                "plugin_not_found",
                format!("plugin `{}` is not installed", req.plugin_id),
            )
        })?;
        PluginRepository::set_permissions(
            &mut conn,
            &req.plugin_id,
            &req.grants,
            &plugin.installed_version,
            unix_timestamp_ms(),
        )?;
        PluginRepository::get_plugin(&conn, &req.plugin_id)?.ok_or_else(|| {
            VibexError::storage(
                "plugin_reload_failed",
                "plugin could not be reloaded after permission update",
            )
        })
    }

    pub fn set_plugin_auto_update(
        &self,
        req: PluginAutoUpdateRequest,
    ) -> VibexResult<InstalledPlugin> {
        let conn = self.open_migrated_db()?;
        let updated = PluginRepository::set_auto_update_policy(
            &conn,
            &req.plugin_id,
            req.policy,
            unix_timestamp_ms(),
        )?;
        if !updated {
            return Err(VibexError::validation(
                "plugin_not_found",
                format!("plugin `{}` is not installed", req.plugin_id),
            ));
        }
        PluginRepository::get_plugin(&conn, &req.plugin_id)?.ok_or_else(|| {
            VibexError::storage(
                "plugin_reload_failed",
                "plugin could not be reloaded after auto-update update",
            )
        })
    }

    pub fn set_plugin_tools_exposed(
        &self,
        req: PluginToolsExposedRequest,
    ) -> VibexResult<InstalledPlugin> {
        let conn = self.open_migrated_db()?;
        let updated = PluginRepository::set_expose_tools_to_agents(
            &conn,
            &req.plugin_id,
            req.expose_to_agents,
            unix_timestamp_ms(),
        )?;
        if !updated {
            return Err(VibexError::validation(
                "plugin_not_found",
                format!("plugin `{}` is not installed", req.plugin_id),
            ));
        }
        let reloaded = PluginRepository::get_plugin(&conn, &req.plugin_id)?.ok_or_else(|| {
            VibexError::storage(
                "plugin_reload_failed",
                "plugin could not be reloaded after tool exposure update",
            )
        })?;
        let versions = PluginRepository::list_versions(&conn, &req.plugin_id)?;
        let active_dir = active_install_dir_for_plugin(&reloaded, &versions);
        sync_plugin_layer1_resources(&conn, &reloaded, active_dir.as_deref())?;
        Ok(reloaded)
    }

    pub fn mark_plugins_kept(&self, req: PluginBatchIdsRequest) -> VibexResult<()> {
        let conn = self.open_migrated_db()?;
        PluginRepository::mark_idle_keep_forever(&conn, &req.plugin_ids, unix_timestamp_ms())?;
        Ok(())
    }

    pub fn batch_disable_plugins(
        &self,
        req: PluginBatchIdsRequest,
    ) -> VibexResult<PluginBatchResult> {
        let mut result = PluginBatchResult::default();
        for plugin_id in req.plugin_ids {
            match self.set_plugin_enabled(PluginSetEnabledRequest {
                plugin_id: plugin_id.clone(),
                enabled: false,
            }) {
                Ok(_) => result.succeeded.push(plugin_id),
                Err(err) => {
                    result.failed.insert(plugin_id.to_string(), err.code);
                }
            }
        }
        Ok(result)
    }

    pub fn batch_uninstall_plugins(
        &self,
        req: PluginBatchIdsRequest,
    ) -> VibexResult<PluginBatchResult> {
        let mut result = PluginBatchResult::default();
        for plugin_id in req.plugin_ids {
            match self.uninstall_plugin(PluginUninstallRequest {
                plugin_id: plugin_id.clone(),
                purge_settings: true,
            }) {
                Ok(()) => result.succeeded.push(plugin_id),
                Err(err) => {
                    result.failed.insert(plugin_id.to_string(), err.code);
                }
            }
        }
        Ok(result)
    }

    pub fn pin_plugin_version(&self, req: PluginPinVersionRequest) -> VibexResult<InstalledPlugin> {
        if let Some(version) = req.pinned_version.as_deref()
            && !is_valid_plugin_semver(version)
        {
            return Err(VibexError::validation(
                "plugin_manifest_version_invalid",
                format!("pinned version `{version}` is not valid SemVer"),
            ));
        }
        let conn = self.open_migrated_db()?;
        let updated = PluginRepository::set_pinned_version(
            &conn,
            &req.plugin_id,
            req.pinned_version.as_deref(),
            unix_timestamp_ms(),
        )?;
        if !updated {
            return Err(VibexError::validation(
                "plugin_not_found",
                format!("plugin `{}` is not installed", req.plugin_id),
            ));
        }
        PluginRepository::get_plugin(&conn, &req.plugin_id)?.ok_or_else(|| {
            VibexError::storage(
                "plugin_reload_failed",
                "plugin could not be reloaded after version pin update",
            )
        })
    }

    pub fn uninstall_plugin(&self, req: PluginUninstallRequest) -> VibexResult<()> {
        let conn = self.open_migrated_db()?;
        let existing = PluginRepository::get_plugin(&conn, &req.plugin_id)?.ok_or_else(|| {
            VibexError::validation(
                "plugin_not_found",
                format!("plugin `{}` is not installed", req.plugin_id),
            )
        })?;
        let now_ms = unix_timestamp_ms();
        PluginRepository::soft_delete_plugin(&conn, &req.plugin_id, now_ms)?;
        PluginMcpSessionPool::global().evict_plugin(&req.plugin_id);
        remove_plugin_layer1_resources(&conn, &req.plugin_id)?;
        if req.purge_settings {
            PluginRepository::delete_settings(&conn, &req.plugin_id)?;
            for secret in PluginRepository::list_secret_refs(&conn, &req.plugin_id)? {
                let _ = delete_provider_secret(&secret.lookup_key);
                PluginRepository::delete_secret_ref(&conn, &req.plugin_id, &secret.setting_key)?;
            }
            let kv_file = self
                .plugins_root()
                .join("kv")
                .join(format!("{}.json", req.plugin_id.as_str()));
            if kv_file.is_file() {
                let _ = fs::remove_file(&kv_file);
            }
        }
        // Only remove Vibex-owned store files (never delete user local dev folders).
        if !matches!(
            existing.source_kind,
            PluginSourceKind::LocalDirectory | PluginSourceKind::AiAuthored
        ) {
            let store_dir = self.store_root().join(req.plugin_id.as_str());
            if store_dir.exists() {
                let _ = fs::remove_dir_all(&store_dir);
            }
        }
        let throttle_key = (self.db_path.clone(), req.plugin_id.as_str().to_owned());
        last_used_throttle_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&throttle_key);
        Ok(())
    }

    pub fn list_my_published_plugins(&self) -> VibexResult<PublishedPluginsResponse> {
        self.list_published_plugins_full()
    }

    // -----------------------------------------------------------------------
    // Theme Plugin Collection & Live Try-On Preview
    // -----------------------------------------------------------------------

    /// Collects all validated theme files contributed by currently enabled
    /// plugins so the desktop shell can atomically reload `ThemeCatalogSnapshot`.
    pub fn collect_enabled_plugin_themes(&self) -> VibexResult<Vec<EnabledPluginThemeSource>> {
        let conn = self.open_migrated_db()?;
        let plugins = PluginRepository::list_plugins(&conn)?;
        let mut results = Vec::new();
        for plugin in plugins {
            if plugin.lifecycle_state != PluginLifecycleState::Enabled
                || plugin.manifest.contributes.themes.is_empty()
            {
                continue;
            }
            let versions = PluginRepository::list_versions(&conn, &plugin.plugin_id)?;
            let Some(active_dir) = active_install_dir_for_plugin(&plugin, &versions) else {
                continue;
            };
            for contribution in &plugin.manifest.contributes.themes {
                if !is_safe_plugin_relative_path(&contribution.path) {
                    continue;
                }
                let Ok(theme_json) = read_confined_file_utf8(
                    &active_dir,
                    &contribution.path,
                    MAX_PLUGIN_THEME_BYTES,
                ) else {
                    continue;
                };
                results.push(EnabledPluginThemeSource {
                    plugin_id: plugin.plugin_id.clone(),
                    plugin_slug: plugin.slug.clone(),
                    version: plugin.installed_version.clone(),
                    install_dir: active_dir.clone(),
                    theme_json,
                    contribution: contribution.clone(),
                });
            }
        }
        Ok(results)
    }

    /// Wire-safe projection of enabled plugin themes (without host-local paths)
    /// so remote desktop clients can hydrate and apply remote authority themes.
    pub fn list_enabled_plugin_theme_payloads(
        &self,
    ) -> VibexResult<Vec<PluginEnabledThemePayload>> {
        let sources = self.collect_enabled_plugin_themes()?;
        Ok(sources
            .into_iter()
            .map(|src| PluginEnabledThemePayload {
                plugin_id: src.plugin_id,
                plugin_slug: src.plugin_slug,
                version: src.version,
                theme_json: src.theme_json,
                contribution: src.contribution,
            })
            .collect())
    }

    /// Loads a validated theme JSON payload for transient live try-on without
    /// modifying persisted selection or installing the plugin.
    pub fn preview_plugin_theme(
        &self,
        req: PluginThemePreviewRequest,
    ) -> VibexResult<PluginThemePreviewPayload> {
        let requested_slug = req.theme_slug.trim();
        if !requested_slug.is_empty() && !is_plugin_segment(requested_slug, 48) {
            return Err(VibexError::validation(
                "plugin_theme_invalid",
                format!(
                    "theme slug `{}` must be lowercase kebab-case",
                    req.theme_slug
                ),
            ));
        }

        // First check already-installed local or store versions.
        let conn = self.open_migrated_db()?;
        if let Some(installed) = PluginRepository::get_plugin(&conn, &req.plugin_id)? {
            let versions = PluginRepository::list_versions(&conn, &req.plugin_id)?;
            let target_dir = match req.version.as_deref() {
                Some(v) => versions
                    .iter()
                    .find(|rec| rec.version == v)
                    .map(|rec| PathBuf::from(&rec.install_dir)),
                None => active_install_dir_for_plugin(&installed, &versions),
            };
            if let Some(dir) = target_dir {
                if let Some(payload) = resolve_theme_preview_from_dir(
                    &req.plugin_id,
                    &installed.slug,
                    &installed.manifest.contributes.themes,
                    &dir,
                    requested_slug,
                )? {
                    return Ok(payload);
                }
                return Err(VibexError::validation(
                    "plugin_theme_invalid",
                    format!(
                        "theme `{}` was not found in installed plugin `{}`",
                        req.theme_slug, req.plugin_id
                    ),
                ));
            }
        }

        // Fall back to marketplace archive / raw theme preview fetch.
        self.preview_marketplace_theme(req)
    }

    // -----------------------------------------------------------------------
    // Verified UI Bundle Hydration (Phase 2 `nsh(js)`)
    // -----------------------------------------------------------------------

    /// Returns `true` when `plugin_id` has not had a `last_used_at_ms` update
    /// recorded in this process within the last 30 minutes.
    pub fn is_last_used_touch_due(&self, plugin_id: &PluginId) -> bool {
        let key = (self.db_path.clone(), plugin_id.as_str().to_owned());
        let guard = last_used_throttle_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .get(&key)
            .is_none_or(|at| at.elapsed() >= PLUGIN_LAST_USED_THROTTLE)
    }

    /// Unconditionally updates `last_used_at_ms` for an installed plugin.
    pub fn touch_plugin_last_used(&self, plugin_id: &PluginId) -> VibexResult<bool> {
        let conn = self.open_migrated_db()?;
        self.record_last_used_on_conn(&conn, plugin_id, true)
    }

    /// Updates `last_used_at_ms` for an installed plugin at most once per
    /// 30-minute window per database/plugin pair, avoiding SQLite write churn
    /// on rapid tab switches or theme repaints.
    pub fn touch_plugin_last_used_throttled(&self, plugin_id: &PluginId) -> VibexResult<bool> {
        if !self.is_last_used_touch_due(plugin_id) {
            return Ok(false);
        }
        let conn = self.open_migrated_db()?;
        self.record_last_used_on_conn(&conn, plugin_id, false)
    }

    fn record_last_used_on_conn(
        &self,
        conn: &DbConnection,
        plugin_id: &PluginId,
        force: bool,
    ) -> VibexResult<bool> {
        let key = (self.db_path.clone(), plugin_id.as_str().to_owned());
        if !force {
            let guard = last_used_throttle_cache()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if guard
                .get(&key)
                .is_some_and(|at| at.elapsed() < PLUGIN_LAST_USED_THROTTLE)
            {
                return Ok(false);
            }
        }
        let updated = PluginRepository::touch_last_used(conn, plugin_id, unix_timestamp_ms())?;
        if updated {
            let mut guard = last_used_throttle_cache()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            insert_last_used_throttle_entry(&mut guard, key, Instant::now());
        }
        Ok(updated)
    }

    /// Resolves the active on-disk installation directory for a plugin (either
    /// its versioned store directory or its attached local dev folder).
    pub fn resolve_plugin_install_dir(&self, plugin_id: &PluginId) -> VibexResult<Option<PathBuf>> {
        let conn = self.open_migrated_db()?;
        let Some(plugin) = PluginRepository::get_plugin(&conn, plugin_id)? else {
            return Ok(None);
        };
        let versions = PluginRepository::list_versions(&conn, plugin_id)?;
        Ok(active_install_dir_for_plugin(&plugin, &versions))
    }

    /// Reads and SHA-256-verifies a declared UI bundle entry (`.js` or `.nshc`)
    /// from an installed plugin version, strictly confining reads to the
    /// plugin's active directory with zero symlink escapes.
    pub fn fetch_plugin_ui_bundle(
        &self,
        req: PluginUiBundleRequest,
    ) -> VibexResult<PluginUiBundleBytes> {
        let entry = req.entry.trim();
        if !is_safe_plugin_relative_path(entry) {
            return Err(VibexError::validation(
                "plugin_manifest_entry_path_invalid",
                format!("plugin UI bundle entry `{entry}` must be a safe relative path"),
            ));
        }

        let conn = self.open_migrated_db()?;
        let plugin = PluginRepository::get_plugin(&conn, &req.plugin_id)?.ok_or_else(|| {
            VibexError::storage(
                "plugin_not_found",
                format!("plugin `{}` is not installed", req.plugin_id),
            )
        })?;
        if plugin.lifecycle_state == PluginLifecycleState::DisabledByAdvisory {
            return Err(VibexError::permission(
                "plugin_blocked_by_advisory",
                format!(
                    "plugin `{}` is disabled by a security advisory",
                    req.plugin_id
                ),
            ));
        }

        let versions = PluginRepository::list_versions(&conn, &req.plugin_id)?;
        let requested_version = if req.version.trim().is_empty() {
            plugin.installed_version.as_str()
        } else {
            req.version.trim()
        };

        let (resolved_version, target_manifest, install_dir) =
            if let Some(rec) = versions.iter().find(|rec| rec.version == requested_version) {
                (
                    rec.version.clone(),
                    rec.manifest.clone(),
                    PathBuf::from(&rec.install_dir),
                )
            } else if requested_version == plugin.installed_version {
                let dir = active_install_dir_for_plugin(&plugin, &versions).ok_or_else(|| {
                    VibexError::storage(
                        "plugin_install_dir_missing",
                        format!(
                            "no installation directory found for plugin `{}` v{}",
                            req.plugin_id, requested_version
                        ),
                    )
                })?;
                (
                    plugin.installed_version.clone(),
                    plugin.manifest.clone(),
                    dir,
                )
            } else {
                return Err(VibexError::storage(
                    "plugin_version_not_found",
                    format!(
                        "plugin `{}` version `{requested_version}` is not installed",
                        req.plugin_id
                    ),
                ));
            };

        // Only entries explicitly declared as views, backgroundEntry, or custom
        // editors may be hydrated via `fetch_plugin_ui_bundle`.
        let declared = target_manifest
            .contributes
            .views
            .iter()
            .any(|v| v.entry == entry)
            || target_manifest.contributes.background_entry.as_deref() == Some(entry)
            || target_manifest
                .contributes
                .custom_editors
                .iter()
                .any(|e| e.entry == entry);
        if !declared {
            return Err(VibexError::permission(
                "plugin_capability_denied",
                format!(
                    "bundle entry `{entry}` is not declared in plugin `{}` manifest",
                    req.plugin_id
                ),
            ));
        }

        let canonical_root = fs::canonicalize(&install_dir).map_err(|err| {
            VibexError::storage(
                "plugin_install_dir_missing",
                format!("plugin install directory unavailable: {err}"),
            )
        })?;

        // Walk each path segment and reject symlinks before opening the file.
        let mut cursor = canonical_root.clone();
        for segment in entry.split('/') {
            cursor.push(segment);
            let meta = fs::symlink_metadata(&cursor).map_err(|err| {
                VibexError::storage(
                    "plugin_bundle_not_found",
                    format!("plugin UI bundle `{entry}` not found: {err}"),
                )
            })?;
            if meta.file_type().is_symlink() {
                return Err(VibexError::validation(
                    "plugin_archive_unsafe",
                    format!("plugin UI bundle `{entry}` traverses a symbolic link"),
                ));
            }
        }

        let canonical_entry = fs::canonicalize(&cursor).map_err(|err| {
            VibexError::storage(
                "plugin_bundle_not_found",
                format!("failed to resolve plugin UI bundle `{entry}`: {err}"),
            )
        })?;
        if !canonical_entry.starts_with(&canonical_root) {
            return Err(VibexError::validation(
                "plugin_archive_unsafe",
                format!("plugin UI bundle `{entry}` escapes the plugin installation directory"),
            ));
        }

        let file_meta = fs::symlink_metadata(&canonical_entry).map_err(|err| {
            VibexError::storage(
                "plugin_bundle_read_failed",
                format!("failed to stat plugin UI bundle `{entry}`: {err}"),
            )
        })?;
        if file_meta.file_type().is_symlink() {
            return Err(VibexError::validation(
                "plugin_archive_unsafe",
                format!("plugin UI bundle `{entry}` traverses a symbolic link"),
            ));
        }
        if !file_meta.is_file() {
            return Err(VibexError::validation(
                "plugin_manifest_entry_path_invalid",
                format!("plugin UI bundle `{entry}` is not a regular file"),
            ));
        }
        if file_meta.len() > PLUGIN_MAX_SINGLE_FILE_BYTES {
            return Err(VibexError::validation(
                "plugin_archive_unsafe",
                format!(
                    "plugin UI bundle `{entry}` exceeds maximum file size ({PLUGIN_MAX_SINGLE_FILE_BYTES} bytes)"
                ),
            ));
        }

        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            let flags = unix_o_nofollow_flag() | unix_o_nonblock_flag();
            if flags != 0 {
                options.custom_flags(flags);
            }
        }
        let file = options.open(&canonical_entry).map_err(|err| {
            if is_unix_nofollow_io_error(&err) {
                VibexError::validation(
                    "plugin_archive_unsafe",
                    format!("plugin UI bundle `{entry}` traverses a symbolic link"),
                )
            } else {
                VibexError::storage(
                    "plugin_bundle_read_failed",
                    format!("failed to open plugin UI bundle `{entry}`: {err}"),
                )
            }
        })?;
        let opened_meta = file.metadata().map_err(|err| {
            VibexError::storage(
                "plugin_bundle_read_failed",
                format!("failed to stat opened plugin UI bundle `{entry}`: {err}"),
            )
        })?;
        if !opened_meta.file_type().is_file() {
            return Err(VibexError::validation(
                "plugin_archive_unsafe",
                format!("plugin UI bundle `{entry}` is not a regular file"),
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            if (file_meta.dev(), file_meta.ino()) != (opened_meta.dev(), opened_meta.ino()) {
                return Err(VibexError::validation(
                    "plugin_archive_unsafe",
                    format!("plugin UI bundle `{entry}` changed concurrently while opening"),
                ));
            }
        }
        let bytes = read_opened_file_bounded(
            file,
            &opened_meta,
            PLUGIN_MAX_SINGLE_FILE_BYTES as usize,
        )
        .map_err(|err| match err {
            ConfinedFileReadError::TooLarge { max_bytes } => VibexError::validation(
                "plugin_archive_unsafe",
                format!("plugin UI bundle `{entry}` exceeds maximum file size ({max_bytes} bytes)"),
            ),
            other => VibexError::storage(
                "plugin_bundle_read_failed",
                format!("failed to read plugin UI bundle `{entry}`: {other}"),
            ),
        })?;
        let sha256 = sha256_hex(&bytes);
        let _ = self.record_last_used_on_conn(&conn, &req.plugin_id, false);

        Ok(PluginUiBundleBytes {
            plugin_id: req.plugin_id,
            version: resolved_version,
            sha256,
            bytes,
        })
    }

    /// Collects all active, user-approved Model Gateway Wasm filter modules
    /// (`contributes.gatewayFilters` + granted `"gateway.filter"` capability)
    /// across enabled installed plugins, ordered deterministically by
    /// `(priority, plugin_id, filter_id)`.
    pub fn collect_active_gateway_wasm_filters(
        &self,
    ) -> VibexResult<Vec<ActivePluginGatewayWasmFilter>> {
        self.reconcile_installed_compatibility_once();
        let conn = self.open_migrated_db()?;
        let plugins = PluginRepository::list_plugins(&conn)?;
        let mut active = Vec::new();

        for plugin in plugins {
            if plugin.lifecycle_state != PluginLifecycleState::Enabled
                || plugin.manifest.contributes.gateway_filters.is_empty()
            {
                continue;
            }
            if !plugin
                .manifest
                .capabilities
                .canonical_keys()
                .contains("gateway.filter")
            {
                continue;
            }
            let permissions = PluginRepository::list_permissions(&conn, &plugin.plugin_id)?;
            let gateway_granted = permissions
                .iter()
                .any(|p| p.capability_key == "gateway.filter" && p.granted);
            if !gateway_granted {
                continue;
            }

            let versions = PluginRepository::list_versions(&conn, &plugin.plugin_id)?;
            let Some(install_dir) = active_install_dir_for_plugin(&plugin, &versions) else {
                continue;
            };

            let mut merged_settings = serde_json::Map::new();
            if let Some(props) = plugin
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
                        merged_settings.insert(key.clone(), default_val.clone());
                    }
                }
            }
            for entry in PluginRepository::list_settings(&conn, &plugin.plugin_id)? {
                merged_settings.insert(entry.setting_key, entry.value);
            }
            let settings_json = Value::Object(merged_settings);

            for filter in &plugin.manifest.contributes.gateway_filters {
                if !is_safe_plugin_relative_path(&filter.wasm) {
                    continue;
                }
                let Ok(wasm_bytes) = read_confined_file_bytes(
                    &install_dir,
                    &filter.wasm,
                    PLUGIN_GATEWAY_WASM_MAX_BYTES,
                ) else {
                    continue;
                };
                let wasm_sha256 = sha256_hex(&wasm_bytes);
                let max_fuel = filter
                    .max_fuel
                    .unwrap_or(PLUGIN_GATEWAY_WASM_DEFAULT_FUEL)
                    .clamp(1_000, PLUGIN_GATEWAY_WASM_MAX_FUEL);
                active.push(ActivePluginGatewayWasmFilter {
                    plugin_id: plugin.plugin_id.clone(),
                    plugin_version: plugin.installed_version.clone(),
                    filter_id: filter.id.clone(),
                    route_groups: filter.route_groups.clone(),
                    phases: filter.phases.clone(),
                    failure_mode: filter.failure_mode,
                    max_fuel,
                    priority: filter.priority,
                    wasm_sha256,
                    wasm_bytes,
                    settings: settings_json.clone(),
                });
            }
        }

        active.sort_by(|a, b| {
            a.priority
                .cmp(&b.priority)
                .then_with(|| a.plugin_id.cmp(&b.plugin_id))
                .then_with(|| a.filter_id.cmp(&b.filter_id))
        });
        Ok(active)
    }

    // -----------------------------------------------------------------------
    // Safe `.vbxpkg` Archive Staging (ZIP & tar.gz)
    // -----------------------------------------------------------------------

    pub(crate) fn stage_archive_bytes(
        &self,
        archive_bytes: &[u8],
        expected_sha256: Option<&str>,
    ) -> VibexResult<StagedPluginArchive> {
        let actual_sha256 = sha256_hex(archive_bytes);
        if let Some(expected) = expected_sha256
            && !expected.eq_ignore_ascii_case(&actual_sha256)
        {
            return Err(VibexError::permission(
                "plugin_integrity_failed",
                format!(
                    "plugin archive SHA-256 mismatch: expected {expected}, computed {actual_sha256}"
                ),
            ));
        }

        fs::create_dir_all(self.staging_root()).map_err(|err| {
            VibexError::storage(
                "plugin_staging_dir_failed",
                format!("failed to create plugin staging directory: {err}"),
            )
        })?;
        let stage_dir = self
            .staging_root()
            .join(format!("stage-{}", vibex_core::RequestId::new()));
        fs::create_dir_all(&stage_dir).map_err(|err| {
            VibexError::storage(
                "plugin_staging_dir_failed",
                format!("failed to create temporary stage directory: {err}"),
            )
        })?;

        let extract_result = extract_archive_safely(archive_bytes, &stage_dir);
        if let Err(err) = extract_result {
            let _ = fs::remove_dir_all(&stage_dir);
            return Err(err);
        }

        let package_root = locate_unpacked_package_root(&stage_dir).inspect_err(|_| {
            let _ = fs::remove_dir_all(&stage_dir);
        })?;
        verify_package_checksums_if_present(&package_root).inspect_err(|_| {
            let _ = fs::remove_dir_all(&stage_dir);
        })?;
        let report = self.check_local_plugin(&package_root).inspect_err(|_| {
            let _ = fs::remove_dir_all(&stage_dir);
        })?;
        if !report.valid {
            let _ = fs::remove_dir_all(&stage_dir);
            let first = report
                .findings
                .iter()
                .find(|f| f.severity == PluginCheckSeverity::Error);
            let (code, message) = first.map_or_else(
                || {
                    (
                        "plugin_manifest_invalid".to_owned(),
                        "staged plugin archive failed validation".to_owned(),
                    )
                },
                |f| (f.code.clone(), f.message.clone()),
            );
            return Err(VibexError::validation(code, message));
        }
        let manifest = report.manifest.ok_or_else(|| {
            let _ = fs::remove_dir_all(&stage_dir);
            VibexError::validation("plugin_manifest_missing", "plugin manifest missing")
        })?;

        Ok(StagedPluginArchive {
            stage_root: stage_dir,
            package_root,
            manifest,
            archive_sha256: actual_sha256,
        })
    }

    pub(crate) fn commit_staged_to_store(
        &self,
        staged: StagedPluginArchive,
    ) -> VibexResult<(PluginManifest, String, PathBuf)> {
        let dest_dir = self
            .store_root()
            .join(staged.manifest.id.as_str())
            .join(&staged.manifest.version);
        if let Some(parent) = dest_dir.parent() {
            fs::create_dir_all(parent).map_err(|err| {
                VibexError::storage(
                    "plugin_store_dir_failed",
                    format!("failed to prepare plugin store directory: {err}"),
                )
            })?;
        }
        if dest_dir.exists() {
            fs::remove_dir_all(&dest_dir).map_err(|err| {
                VibexError::storage(
                    "plugin_store_replace_failed",
                    format!("failed to replace existing plugin version directory: {err}"),
                )
            })?;
        }
        if fs::rename(&staged.package_root, &dest_dir).is_err() {
            copy_dir_recursive(&staged.package_root, &dest_dir)?;
        }
        let _ = fs::remove_dir_all(&staged.stage_root);
        Ok((
            staged.manifest.clone(),
            staged.archive_sha256.clone(),
            dest_dir,
        ))
    }

    pub(crate) fn claim_ledger_action(
        conn: &mut DbConnection,
        idempotency_key: Option<&str>,
        plugin_id: &PluginId,
        action_kind: PluginActionKind,
    ) -> VibexResult<()> {
        let Some(key) = idempotency_key else {
            return Ok(());
        };
        match PluginRepository::claim_action(
            conn,
            key,
            plugin_id,
            action_kind,
            unix_timestamp_ms(),
        )? {
            PluginActionClaim::Claimed => Ok(()),
            PluginActionClaim::AlreadyInFlight(_) => Err(VibexError::conflict(
                "plugin_action_in_flight",
                format!("plugin action `{key}` is already in progress"),
            )),
            PluginActionClaim::AlreadySettled(_) => Ok(()),
        }
    }

    pub(crate) fn settle_ledger_action(
        conn: &DbConnection,
        idempotency_key: Option<&str>,
        status: PluginActionStatus,
        error_code: Option<&str>,
    ) {
        if let Some(key) = idempotency_key {
            let _ =
                PluginRepository::settle_action(conn, key, status, error_code, unix_timestamp_ms());
        }
    }
}

pub(crate) struct StagedPluginArchive {
    pub(crate) stage_root: PathBuf,
    pub(crate) package_root: PathBuf,
    pub(crate) manifest: PluginManifest,
    pub(crate) archive_sha256: String,
}

impl Drop for StagedPluginArchive {
    fn drop(&mut self) {
        if self.stage_root.exists() {
            let _ = fs::remove_dir_all(&self.stage_root);
        }
    }
}

// ---------------------------------------------------------------------------
// Helpers: Compatibility, Advisories, Layer 1 Projection, Theme & Archive Safety
// ---------------------------------------------------------------------------

const PLUGIN_OAUTH_ACCESS_TOKEN_KEY: &str = "__oauth_access_token";
const PLUGIN_OAUTH_REFRESH_TOKEN_KEY: &str = "__oauth_refresh_token";
const PLUGIN_OAUTH_META_SETTING_KEY: &str = "__oauth_meta";

pub(crate) fn check_manifest_compatibility_against(
    manifest: &PluginManifest,
    current_vibex_version: &str,
    current_nsh_version: &str,
) -> Result<(), (String, String)> {
    if !SUPPORTED_PLUGIN_MANIFEST_SCHEMAS.contains(&manifest.schema_version.as_str()) {
        return Err((
            "plugin_manifest_schema_unsupported".to_owned(),
            format!(
                "plugin `{}` uses unsupported manifest schema `{}`",
                manifest.id, manifest.schema_version
            ),
        ));
    }
    let vibex_ok = Version::parse(&manifest.min_vibex_version)
        .ok()
        .is_some_and(|required| {
            Version::parse(current_vibex_version)
                .ok()
                .is_none_or(|current| current >= required)
        });
    if !vibex_ok {
        return Err((
            "plugin_incompatible".to_owned(),
            format!(
                "plugin `{}` requires Vibex >= {} (current host is {})",
                manifest.id, manifest.min_vibex_version, current_vibex_version
            ),
        ));
    }
    if !is_plugin_api_version_compatible(manifest.api_version.as_deref(), PLUGIN_API_VERSION) {
        return Err((
            "plugin_api_incompatible".to_owned(),
            format!(
                "plugin `{}` requires @vibex/api {} (current host provides {})",
                manifest.id,
                manifest.api_version.as_deref().unwrap_or("unknown"),
                PLUGIN_API_VERSION
            ),
        ));
    }
    if !is_nsh_runtime_version_compatible(
        manifest.nsh_runtime_version.as_deref(),
        current_nsh_version,
    ) {
        return Err((
            "plugin_nsh_incompatible".to_owned(),
            format!(
                "plugin `{}` requires nsh runtime {} (current host embeds {})",
                manifest.id,
                manifest.nsh_runtime_version.as_deref().unwrap_or("unknown"),
                current_nsh_version
            ),
        ));
    }
    Ok(())
}

pub(crate) fn ensure_vibex_compatible(manifest: &PluginManifest) -> VibexResult<()> {
    if let Err((code, msg)) = check_manifest_compatibility_against(
        manifest,
        CURRENT_VIBEX_VERSION,
        CURRENT_NSH_RUNTIME_VERSION,
    ) {
        return Err(VibexError::capability(code, msg));
    }
    Ok(())
}

pub(crate) fn is_manifest_compatible_with_vibex(manifest: &PluginManifest) -> bool {
    is_plugin_api_version_compatible(manifest.api_version.as_deref(), PLUGIN_API_VERSION)
        && is_version_and_nsh_compatible(
            &manifest.min_vibex_version,
            manifest.nsh_runtime_version.as_deref(),
        )
}

pub(crate) fn is_version_and_nsh_compatible(
    min_vibex_version: &str,
    nsh_runtime_version: Option<&str>,
) -> bool {
    is_version_compatible_with_vibex(min_vibex_version)
        && is_nsh_runtime_version_compatible(nsh_runtime_version, CURRENT_NSH_RUNTIME_VERSION)
}

pub(crate) fn is_version_compatible_with_vibex(min_vibex_version: &str) -> bool {
    let Ok(required) = Version::parse(min_vibex_version) else {
        return false;
    };
    let Ok(current) = Version::parse(CURRENT_VIBEX_VERSION) else {
        return true;
    };
    current >= required
}

fn resolve_plugin_secret_on_conn(
    conn: &DbConnection,
    plugin_id: &PluginId,
    setting_key: &str,
) -> VibexResult<Option<String>> {
    let refs = PluginRepository::list_secret_refs(conn, plugin_id)?;
    let Some(entry) = refs.into_iter().find(|r| r.setting_key == setting_key) else {
        return Ok(None);
    };
    let backend = match entry.backend.as_str() {
        "host_file" => ProviderSecretBackend::HostFile,
        "environment" => ProviderSecretBackend::Environment,
        _ => ProviderSecretBackend::OsKeychain,
    };
    let setup_state = if entry.setup_state == "configured" {
        ProviderSecretSetupState::Available
    } else {
        ProviderSecretSetupState::Missing
    };
    resolve_provider_secret_reference(backend, setup_state, &entry.lookup_key)
}

fn plugin_oauth_status_on_conn(
    conn: &DbConnection,
    plugin_id: &PluginId,
) -> VibexResult<PluginOAuthStatus> {
    let provider_name = PluginRepository::get_plugin(conn, plugin_id)?
        .and_then(|p| {
            p.manifest
                .contributes
                .oauth
                .map(|o| o.provider_name)
                .or(Some(p.display_name))
        })
        .unwrap_or_default();
    let has_token = resolve_plugin_secret_on_conn(conn, plugin_id, PLUGIN_OAUTH_ACCESS_TOKEN_KEY)
        .ok()
        .flatten()
        .is_some();
    let settings = PluginRepository::list_settings(conn, plugin_id)?;
    if let Some(meta_entry) = settings
        .into_iter()
        .find(|s| s.setting_key == PLUGIN_OAUTH_META_SETTING_KEY)
        && let Ok(mut status) = serde_json::from_value::<PluginOAuthStatus>(meta_entry.value)
    {
        status.connected = status.connected && has_token;
        if status.provider_name.is_empty() {
            status.provider_name = provider_name;
        }
        return Ok(status);
    }
    Ok(PluginOAuthStatus {
        connected: has_token,
        provider_name,
        account_label: None,
        expires_at_ms: None,
        scopes: Vec::new(),
    })
}

fn extract_oauth_account_label_from_token(json: &Value) -> Option<String> {
    for key in [
        "workspace_name",
        "team_name",
        "account_name",
        "email",
        "login",
    ] {
        if let Some(s) = json
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(s.to_owned());
        }
    }
    if let Some(name) = json
        .pointer("/owner/user/name")
        .or_else(|| json.pointer("/owner/user/person/email"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(name.to_owned());
    }
    None
}

/// Expands `${secret:<key>}`, `${setting:<key>}`, and `${oauth:access_token}`
/// placeholders inside a plugin template string strictly on the host.
pub(crate) fn resolve_plugin_template_on_conn(
    conn: &DbConnection,
    plugin_id: &PluginId,
    template: &str,
) -> String {
    if !template.contains("${") {
        return template.to_owned();
    }
    let settings = PluginRepository::list_settings(conn, plugin_id).unwrap_or_default();
    let setting_map: BTreeMap<String, String> = settings
        .into_iter()
        .filter_map(|e| {
            let s = match e.value {
                Value::String(s) => s,
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                _ => return None,
            };
            Some((e.setting_key, s))
        })
        .collect();

    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let token = &after[..end];
        let replacement = if let Some(key) = token.strip_prefix("secret:") {
            resolve_plugin_secret_on_conn(conn, plugin_id, key.trim())
                .ok()
                .flatten()
                .unwrap_or_default()
        } else if let Some(key) = token.strip_prefix("setting:") {
            setting_map.get(key.trim()).cloned().unwrap_or_default()
        } else if token.trim() == "oauth:access_token" {
            resolve_plugin_secret_on_conn(conn, plugin_id, PLUGIN_OAUTH_ACCESS_TOKEN_KEY)
                .ok()
                .flatten()
                .unwrap_or_default()
        } else {
            // Leave unrecognized placeholder syntax intact rather than dropping text.
            format!("${{{token}}}")
        };
        out.push_str(&replacement);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn plugin_kv_io_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn collect_template_secret_values_on_conn(
    conn: &DbConnection,
    plugin_id: &PluginId,
    template: &str,
    out: &mut Vec<String>,
) {
    let mut rest = template;
    while let Some(start) = rest.find("${") {
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            break;
        };
        let token = &after[..end];
        let maybe_val = if let Some(key) = token.strip_prefix("secret:") {
            resolve_plugin_secret_on_conn(conn, plugin_id, key.trim())
                .ok()
                .flatten()
        } else if token.trim() == "oauth:access_token" {
            resolve_plugin_secret_on_conn(conn, plugin_id, PLUGIN_OAUTH_ACCESS_TOKEN_KEY)
                .ok()
                .flatten()
        } else {
            None
        };
        if let Some(val) = maybe_val {
            if val.len() >= 6 {
                out.push(val.clone());
            }
            let trimmed = val.trim();
            if trimmed.len() >= 6 && trimmed != val {
                out.push(trimmed.to_owned());
            }
        }
        rest = &after[end + 1..];
    }
}

fn percent_decode_path_segment(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'%'
            && idx + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                (bytes[idx + 1] as char).to_digit(16),
                (bytes[idx + 2] as char).to_digit(16),
            )
        {
            decoded.push(((hi << 4) | lo) as u8);
            idx += 3;
            continue;
        }
        decoded.push(bytes[idx]);
        idx += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn is_safe_plugin_http_request_path(path: &str) -> bool {
    if !path.starts_with('/') {
        return false;
    }
    for raw_segment in path.split('/') {
        if raw_segment.is_empty() {
            continue;
        }
        let decoded = percent_decode_path_segment(raw_segment);
        if matches!(decoded.as_str(), "." | "..")
            || decoded.contains('/')
            || decoded.contains('\\')
            || decoded.contains('\0')
        {
            return false;
        }
    }
    true
}

fn plugin_http_path_matches_prefix(path: &str, prefix: &str) -> bool {
    if !is_safe_plugin_http_request_path(path) {
        return false;
    }
    let prefix = prefix.trim();
    if prefix.is_empty() || !prefix.starts_with('/') {
        return false;
    }
    if prefix == "/" {
        return path.starts_with('/');
    }
    if prefix.ends_with('/') {
        let bare = prefix.trim_end_matches('/');
        if bare.is_empty() {
            return false;
        }
        path == bare || path.starts_with(prefix)
    } else {
        path == prefix || path.starts_with(&format!("{prefix}/"))
    }
}

fn is_plugin_http_request_granted(
    plugin: &InstalledPlugin,
    grants: &BTreeMap<String, bool>,
    host: &str,
    method: &str,
    path: &str,
) -> bool {
    if !is_safe_plugin_http_request_path(path) {
        return false;
    }
    let host_lc = host.trim().to_ascii_lowercase();
    let method_uc = method.trim().to_ascii_uppercase();

    for allowed_host in &plugin.manifest.capabilities.network.hosts {
        let trimmed = allowed_host.trim().to_ascii_lowercase();
        let key = format!("network.host:{trimmed}");
        if grants.get(&key).copied().unwrap_or(false)
            && plugin_http_host_matches_pattern(&trimmed, &host_lc)
        {
            return true;
        }
    }

    for rule in &plugin.manifest.capabilities.network.http {
        let rule_host = rule.host.trim().to_ascii_lowercase();
        let mut methods: Vec<String> = rule
            .methods
            .iter()
            .map(|m| m.trim().to_ascii_uppercase())
            .collect();
        methods.sort();
        methods.dedup();
        let mut prefixes: Vec<String> = rule
            .path_prefixes
            .iter()
            .map(|p| p.trim().to_owned())
            .collect();
        prefixes.sort();
        prefixes.dedup();
        let key = format!(
            "network.http:{rule_host}:[{}]:[{}]",
            methods.join(","),
            prefixes.join(",")
        );
        if !grants.get(&key).copied().unwrap_or(false) {
            continue;
        }
        if !plugin_http_host_matches_pattern(&rule_host, &host_lc) {
            continue;
        }
        let method_ok = methods.is_empty() || methods.iter().any(|m| m == &method_uc);
        if !method_ok {
            continue;
        }
        let path_ok = prefixes.is_empty()
            || prefixes
                .iter()
                .any(|prefix| plugin_http_path_matches_prefix(path, prefix));
        if path_ok {
            return true;
        }
    }

    false
}

fn is_plugin_private_http_request_granted(
    conn: &DbConnection,
    plugin: &InstalledPlugin,
    grants: &BTreeMap<String, bool>,
    raw_url: &str,
    host: &str,
    port: Option<u16>,
    path: &str,
) -> bool {
    if !is_safe_plugin_http_request_path(path) || is_cloud_metadata_host(host) {
        return false;
    }
    let allow_insecure_http = plugin.manifest.capabilities.network.allow_insecure_http
        && grants
            .get("network.private_http_insecure")
            .copied()
            .unwrap_or(false);
    if !is_valid_plugin_private_url(raw_url, allow_insecure_http) {
        return false;
    }
    for raw_pat in &plugin.manifest.capabilities.network.private_hosts {
        let trimmed = raw_pat.trim().to_ascii_lowercase();
        let grant_key = format!("network.private_host:{trimmed}");
        if !grants.get(&grant_key).copied().unwrap_or(false) {
            continue;
        }
        let resolved_pat = if raw_pat.trim().starts_with("${setting:") {
            let expanded = resolve_plugin_template_on_conn(conn, &plugin.plugin_id, raw_pat.trim());
            // Allow setting value to be either a bare host/host:port or a full URL.
            if let Ok(u) = url::Url::parse(expanded.trim())
                && let Some(h) = u.host_str()
            {
                match u.port() {
                    Some(p) => format!("{h}:{p}"),
                    None => h.to_owned(),
                }
            } else {
                expanded.trim().to_owned()
            }
        } else {
            raw_pat.trim().to_owned()
        };
        if plugin_private_host_matches_pattern(&resolved_pat, host, port) {
            return true;
        }
    }
    false
}

#[derive(Clone)]
struct PendingPluginOAuthDevice {
    plugin_id: PluginId,
    device_code: String,
    expires_at_ms: i64,
}

fn plugin_oauth_device_sessions() -> &'static Mutex<HashMap<String, PendingPluginOAuthDevice>> {
    static SESSIONS: OnceLock<Mutex<HashMap<String, PendingPluginOAuthDevice>>> = OnceLock::new();
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Static JS bundle validator invoked during `plugin_check` (P1-1):
/// - Verifies balanced brackets/braces/parens (ignoring comments & strings);
/// - Warns on dynamic code evaluation (`eval(`, `new Function(`);
/// - Extracts static `host.call("vibex.<method>")` invocations and warns when
///   a required capability is missing from `manifest.capabilities`.
fn validate_plugin_js_bundle_static(
    manifest: &PluginManifest,
    rel_path: &str,
    source: &str,
    findings: &mut Vec<PluginCheckFinding>,
) {
    // 1. Lightweight delimiter & string balance check.
    let mut stack: Vec<char> = Vec::new();
    let bytes = source.as_bytes();
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_template = false;
    let mut in_line_comment = false;
    let mut in_block_comment = false;
    while i < bytes.len() {
        let ch = bytes[i] as char;
        let next = bytes.get(i + 1).copied().map(char::from);
        if in_line_comment {
            if ch == '\n' {
                in_line_comment = false;
            }
            i += 1;
            continue;
        }
        if in_block_comment {
            if ch == '*' && next == Some('/') {
                in_block_comment = false;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if in_single {
            if ch == '\\' {
                i += 2;
                continue;
            }
            if ch == '\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if ch == '\\' {
                i += 2;
                continue;
            }
            if ch == '"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_template {
            if ch == '\\' {
                i += 2;
                continue;
            }
            if ch == '`' {
                in_template = false;
            }
            i += 1;
            continue;
        }
        if ch == '/' && next == Some('/') {
            in_line_comment = true;
            i += 2;
            continue;
        }
        if ch == '/' && next == Some('*') {
            in_block_comment = true;
            i += 2;
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            '`' => in_template = true,
            '(' | '[' | '{' => stack.push(ch),
            ')' | ']' | '}' => {
                let expected = match ch {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                if stack.pop() != Some(expected) {
                    findings.push(PluginCheckFinding::error(
                        "plugin_js_syntax_error",
                        Some(rel_path),
                        format!("JS bundle `{rel_path}` has unmatched closing `{ch}`"),
                    ));
                    break;
                }
            }
            _ => {}
        }
        i += 1;
    }
    if in_single || in_double || in_template || in_block_comment || !stack.is_empty() {
        findings.push(PluginCheckFinding::error(
            "plugin_js_syntax_error",
            Some(rel_path),
            format!("JS bundle `{rel_path}` has unterminated string, comment, or delimiter block"),
        ));
    }

    // 2. Warn on dynamic code evaluation patterns.
    if source.contains("eval(") || source.contains("new Function(") {
        findings.push(PluginCheckFinding::warning(
            "plugin_js_dynamic_eval",
            Some(rel_path),
            format!("JS bundle `{rel_path}` uses `eval()` or `new Function()`, which is discouraged in sandboxed plugins"),
        ));
    }

    // 3. Static `host.call("vibex.*")` / `vibex.call("vibex.*")` capability declaration audit.
    let declared = manifest.capabilities.canonical_keys();
    let has_network = declared.iter().any(|k| {
        k.starts_with("network.host:")
            || k.starts_with("network.http:")
            || k.starts_with("network.private_host:")
    });
    let mut warned_methods = BTreeSet::new();
    for call_prefix in ["host.call(", "vibex.call("] {
        let mut cursor = source;
        while let Some(pos) = cursor.find(call_prefix) {
            let after = cursor[pos + call_prefix.len()..].trim_start();
            cursor = &cursor[pos + call_prefix.len()..];
            let quote = after.as_bytes().first().copied().map(char::from);
            if !matches!(quote, Some('"' | '\'')) {
                continue;
            }
            let q = quote.unwrap();
            let rest = &after[1..];
            let Some(end) = rest.find(q) else {
                continue;
            };
            let method = &rest[..end];
            if !method.starts_with("vibex.") || !warned_methods.insert(method.to_owned()) {
                continue;
            }
            let required: Option<&str> = match method {
                "vibex.workspace.listWorkspaces"
                | "vibex.workspace.activeWorkspace"
                | "vibex.workspace.listFiles"
                | "vibex.workspace.readFile"
                | "vibex.workspace.openFileAt" => Some("workspace.read"),
                "vibex.workspace.writeFile" => Some("workspace.write"),
                "vibex.git.status" | "vibex.git.diff" | "vibex.git.branches" | "vibex.git.log" => {
                    Some("git.read")
                }
                "vibex.git.stage" | "vibex.git.commit" => Some("git.write"),
                "vibex.git.forge.summary" => Some("forge.read"),
                "vibex.agent.activeSession"
                | "vibex.agent.usageSnapshot"
                | "vibex.agent.subscribeTimeline"
                | "vibex.bot.activeSession"
                | "vibex.bot.usageSnapshot"
                | "vibex.bot.subscribeTimeline" => Some("agent.read"),
                "vibex.agent.sendMessage"
                | "vibex.agent.postCard"
                | "vibex.bot.sendMessage"
                | "vibex.bot.postCard" => Some("agent.send"),
                "vibex.agent.helperAi.complete" | "vibex.bot.helperAi.complete" => {
                    Some("agent.helper_ai")
                }
                "vibex.storage.kv.get"
                | "vibex.storage.kv.set"
                | "vibex.storage.kv.delete"
                | "vibex.storage.kv.list" => Some("storage"),
                "vibex.ui.toast" | "vibex.ui.setStatusBadge" => Some("notifications"),
                "vibex.http.request" => {
                    if !has_network {
                        findings.push(PluginCheckFinding::warning(
                            "plugin_js_undeclared_capability",
                            Some(rel_path),
                            "JS calls `vibex.http.request` but manifest declares no network hosts/rules/privateHosts",
                        ));
                    }
                    None
                }
                _ => None,
            };
            if let Some(cap) = required
                && !declared.contains(cap)
            {
                findings.push(PluginCheckFinding::warning(
                    "plugin_js_undeclared_capability",
                    Some(rel_path),
                    format!("JS calls `{method}` but `capabilities` does not declare `{cap}`"),
                ));
            }
        }
    }
}

fn decode_mcp_json_rpc_payload(body: &str, expected_id: u64) -> VibexResult<Value> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Err(VibexError::provider(
            "plugin_mcp_empty_response",
            "MCP server returned an empty response body",
        ));
    }
    let extract = |msg: Value| -> VibexResult<Value> {
        if let Some(err) = msg.get("error") {
            let message = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("MCP server returned an error");
            return Err(VibexError::process("plugin_mcp_rpc_error", message));
        }
        Ok(msg.get("result").cloned().unwrap_or(Value::Null))
    };

    if let Ok(msg) = serde_json::from_str::<Value>(trimmed) {
        return extract(msg);
    }

    // Streamable HTTP SSE fallback (`data:` lines).
    let mut last_msg = None;
    for line in body.lines() {
        let Some(rest) = line.strip_prefix("data:") else {
            continue;
        };
        let payload = rest.trim();
        if payload.is_empty() || payload == "[DONE]" {
            continue;
        }
        if let Ok(msg) = serde_json::from_str::<Value>(payload) {
            if msg.get("id").and_then(Value::as_u64) == Some(expected_id) {
                return extract(msg);
            }
            last_msg = Some(msg);
        }
    }
    if let Some(msg) = last_msg {
        return extract(msg);
    }
    Err(VibexError::provider(
        "plugin_mcp_decode_failed",
        "failed to decode MCP JSON-RPC response",
    ))
}

fn call_mcp_http_tool(
    url: &str,
    base_headers: reqwest::header::HeaderMap,
    tool_name: &str,
    arguments: Value,
    timeout: Duration,
    max_response_bytes: usize,
) -> VibexResult<Value> {
    let client = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(timeout)
        .user_agent("Vibex-Plugin-MCP/0.2")
        .build()
        .map_err(|err| {
            VibexError::provider(
                "plugin_mcp_http_client_failed",
                format!("failed to build MCP HTTP client: {err}"),
            )
        })?;

    let init_payload = serde_json::json!({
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
    });
    let init_resp = client
        .post(url)
        .headers(base_headers.clone())
        .header(
            reqwest::header::ACCEPT,
            "application/json, text/event-stream",
        )
        .json(&init_payload)
        .send()
        .map_err(|err| {
            VibexError::provider(
                "plugin_mcp_http_failed",
                format!("MCP initialize request failed: {err}"),
            )
        })?;
    if !init_resp.status().is_success() {
        return Err(VibexError::provider(
            "plugin_mcp_http_status",
            format!(
                "MCP server returned HTTP {} on initialize",
                init_resp.status().as_u16()
            ),
        ));
    }
    let session_header = init_resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let mut init_bytes = Vec::new();
    init_resp
        .take((max_response_bytes + 1) as u64)
        .read_to_end(&mut init_bytes)
        .map_err(|err| VibexError::provider("plugin_mcp_http_read_failed", err.to_string()))?;
    if init_bytes.len() > max_response_bytes {
        return Err(VibexError::provider(
            "plugin_mcp_response_too_large",
            "MCP initialize response exceeded size ceiling",
        ));
    }
    let _ = decode_mcp_json_rpc_payload(&String::from_utf8_lossy(&init_bytes), 1)?;

    let mut req_headers = base_headers;
    if let Some(session_id) = session_header
        && let Ok(val) = reqwest::header::HeaderValue::from_str(&session_id)
    {
        req_headers.insert(
            reqwest::header::HeaderName::from_static("mcp-session-id"),
            val,
        );
    }

    // Best-effort `notifications/initialized` per MCP spec.
    let _ = client
        .post(url)
        .headers(req_headers.clone())
        .header(
            reqwest::header::ACCEPT,
            "application/json, text/event-stream",
        )
        .json(&serde_json::json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
            "params": {}
        }))
        .send();

    let call_payload = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": tool_name,
            "arguments": arguments,
        }
    });
    let call_resp = client
        .post(url)
        .headers(req_headers)
        .header(
            reqwest::header::ACCEPT,
            "application/json, text/event-stream",
        )
        .json(&call_payload)
        .send()
        .map_err(|err| {
            VibexError::provider(
                "plugin_mcp_http_failed",
                format!("MCP tools/call request failed: {err}"),
            )
        })?;
    if !call_resp.status().is_success() {
        return Err(VibexError::provider(
            "plugin_mcp_http_status",
            format!(
                "MCP server returned HTTP {} on tools/call",
                call_resp.status().as_u16()
            ),
        ));
    }
    let mut call_bytes = Vec::new();
    call_resp
        .take((max_response_bytes + 1) as u64)
        .read_to_end(&mut call_bytes)
        .map_err(|err| VibexError::provider("plugin_mcp_http_read_failed", err.to_string()))?;
    if call_bytes.len() > max_response_bytes {
        return Err(VibexError::provider(
            "plugin_mcp_response_too_large",
            "MCP tools/call response exceeded size ceiling",
        ));
    }
    decode_mcp_json_rpc_payload(&String::from_utf8_lossy(&call_bytes), 2)
}

pub(crate) fn advisory_matches_version(advisory: &PluginAdvisory, version: &str) -> bool {
    let Ok(ver) = Version::parse(version) else {
        return false;
    };
    let range = advisory.affected_version_range.trim();
    if range == "*" {
        return true;
    }
    VersionReq::parse(range).is_ok_and(|req| req.matches(&ver))
}

pub(crate) fn assert_not_blocked_by_advisory(
    conn: &DbConnection,
    plugin_id: &PluginId,
    version: &str,
) -> VibexResult<()> {
    let advisories = PluginRepository::list_advisories_for_plugin(conn, plugin_id)?;
    if let Some(hit) = advisories
        .into_iter()
        .find(|adv| advisory_matches_version(adv, version))
    {
        return Err(VibexError::permission(
            "plugin_blocked_by_advisory",
            format!(
                "plugin `{}` v{} is blocked by security advisory {}: {}",
                plugin_id, version, hit.advisory_id, hit.reason
            ),
        ));
    }
    Ok(())
}

pub(crate) fn default_expose_tools(manifest: &PluginManifest) -> bool {
    if manifest.contributes.mcp_servers.is_empty() {
        return !manifest.contributes.agent_tools.is_empty();
    }
    manifest
        .contributes
        .mcp_servers
        .iter()
        .any(|s| s.expose_to_agents_by_default)
}

/// Builds fail-closed permission grants for a newly installed/attached plugin.
///
/// Only capability keys explicitly present in `approved` are granted (`true`);
/// every other declared capability is persisted as `false` (denied closed).
pub(crate) fn build_permission_grants(
    manifest: &PluginManifest,
    approved: &[String],
) -> BTreeMap<String, bool> {
    let approved_set: BTreeSet<&str> = approved.iter().map(String::as_str).collect();
    let mut grants = BTreeMap::new();
    for key in manifest.capabilities.canonical_keys() {
        let granted = approved_set.contains(key.as_str());
        grants.insert(key, granted);
    }
    grants
}

/// Computes persisted permission grants after an upgrade or version switch,
/// strictly preserving any prior user revocations (`false`) and approvals
/// (`true`), while granting newly added capabilities only when
/// `approved_new_permissions` is `true`.
pub(crate) fn merge_permission_grants_for_upgrade(
    existing: &[vibex_core::PluginPermissionGrant],
    next_manifest: &PluginManifest,
    delta: &vibex_core::PluginUpdateDelta,
    approved_new_permissions: bool,
) -> BTreeMap<String, bool> {
    let existing_map: BTreeMap<&str, bool> = existing
        .iter()
        .map(|grant| (grant.capability_key.as_str(), grant.granted))
        .collect();
    let added_set: BTreeSet<&str> = delta.added_permissions.iter().map(String::as_str).collect();

    let mut grants = BTreeMap::new();
    for key in next_manifest.capabilities.canonical_keys() {
        let granted = if let Some(&prev) = existing_map.get(key.as_str()) {
            prev
        } else if added_set.contains(key.as_str()) {
            approved_new_permissions
        } else {
            false
        };
        grants.insert(key, granted);
    }
    grants
}

pub(crate) fn active_install_dir_for_plugin(
    plugin: &InstalledPlugin,
    versions: &[PluginVersionRecord],
) -> Option<PathBuf> {
    versions
        .iter()
        .find(|rec| rec.version == plugin.installed_version)
        .map(|rec| PathBuf::from(&rec.install_dir))
        .or_else(|| {
            matches!(
                plugin.source_kind,
                PluginSourceKind::LocalDirectory | PluginSourceKind::AiAuthored
            )
            .then(|| plugin.source_uri.as_ref().map(PathBuf::from))
            .flatten()
        })
}

/// Rewrites any pre-upgrade SQLite `mcp_servers` rows owned by `plugin` whose
/// `env` or `headers` previously stored expanded `${secret:...}` / `${oauth:...}`
/// plaintext values back to literal manifest templates, without altering
/// user-customized `agent_matrix` rows (P0-1).
fn scrub_legacy_plugin_mcp_secrets_on_conn(
    conn: &DbConnection,
    plugin: &InstalledPlugin,
) -> VibexResult<()> {
    if plugin.manifest.contributes.mcp_servers.is_empty() {
        return Ok(());
    }
    let owner_tag = format!("plugin:{}", plugin.plugin_id.as_str());
    let existing = McpServerRepository::list(conn)?;
    let now_ms = unix_timestamp_ms();
    for mut server in existing {
        if !server.tags.iter().any(|t| t == &owner_tag) {
            continue;
        }
        let Some(item_tag) = server
            .tags
            .iter()
            .find(|t| t.starts_with("plugin-mcp:"))
            .cloned()
        else {
            continue;
        };
        let Some(contrib) = plugin
            .manifest
            .contributes
            .mcp_servers
            .iter()
            .find(|c| format!("plugin-mcp:{}:{}", plugin.plugin_id.as_str(), c.id) == item_tag)
        else {
            continue;
        };
        let mut changed = false;
        for entry in &mut server.env {
            if let Some(tmpl) = contrib.env.get(&entry.name)
                && (tmpl.contains("${secret:") || tmpl.contains("${oauth:"))
                && entry.value != *tmpl
            {
                entry.value = tmpl.clone();
                changed = true;
            }
        }
        for entry in &mut server.headers {
            if let Some(tmpl) = contrib.headers.get(&entry.name)
                && (tmpl.contains("${secret:") || tmpl.contains("${oauth:"))
                && entry.value != *tmpl
            {
                entry.value = tmpl.clone();
                changed = true;
            }
        }
        if changed {
            server.updated_at_ms = now_ms;
            McpServerRepository::update(conn, &server)?;
        }
    }
    Ok(())
}

pub(crate) fn sync_plugin_layer1_resources(
    conn: &DbConnection,
    plugin: &InstalledPlugin,
    install_dir: Option<&Path>,
) -> VibexResult<()> {
    let owner_tag = format!("plugin:{}", plugin.plugin_id.as_str());
    let now_ms = unix_timestamp_ms();
    let is_enabled = plugin.lifecycle_state == PluginLifecycleState::Enabled;

    // 1. Sync MCP servers contributed by this plugin.
    let existing_mcps = McpServerRepository::list(conn)?;
    let mut owned_mcps: BTreeMap<String, McpServer> = BTreeMap::new();
    for server in existing_mcps {
        if server.tags.iter().any(|t| t == &owner_tag) {
            if let Some(item_tag) = server
                .tags
                .iter()
                .find(|t| t.starts_with("plugin-mcp:"))
                .cloned()
            {
                owned_mcps.insert(item_tag, server);
            } else {
                McpServerRepository::soft_delete(conn, &server.id)?;
            }
        }
    }
    let mcp_status = if is_enabled && plugin.expose_tools_to_agents {
        McpServerStatus::Enabled
    } else {
        McpServerStatus::Disabled
    };
    let mut active_mcp_keys = BTreeSet::new();
    for contrib in &plugin.manifest.contributes.mcp_servers {
        let item_key = format!("plugin-mcp:{}:{}", plugin.plugin_id.as_str(), contrib.id);
        active_mcp_keys.insert(item_key.clone());
        let transport_kind = match contrib.transport.as_str() {
            "http" => McpServerTransportKind::Http,
            "sse" => McpServerTransportKind::Sse,
            _ => McpServerTransportKind::Stdio,
        };
        let tags = vec![owner_tag.clone(), item_key.clone()];
        // P0-1: Never persist resolved `${secret:...}` or `${oauth:...}` values
        // in plaintext inside SQLite `mcp_servers`. Preserve literal templates
        // so `AgentManager` and the loopback MCP auth proxy resolve secrets and
        // refresh OAuth tokens fresh in memory at request/spawn time.
        let stored_env: Vec<McpServerEnvEntry> = contrib
            .env
            .iter()
            .filter_map(|(k, tmpl)| {
                if tmpl.contains("${secret:") || tmpl.contains("${oauth:") {
                    return Some(McpServerEnvEntry {
                        name: k.clone(),
                        value: tmpl.clone(),
                    });
                }
                let value = resolve_plugin_template_on_conn(conn, &plugin.plugin_id, tmpl);
                if tmpl.contains("${") && value.trim().is_empty() {
                    return None;
                }
                Some(McpServerEnvEntry {
                    name: k.clone(),
                    value,
                })
            })
            .collect();
        let stored_headers: Vec<McpServerHeaderEntry> = contrib
            .headers
            .iter()
            .filter_map(|(k, tmpl)| {
                if tmpl.contains("${secret:") || tmpl.contains("${oauth:") {
                    return Some(McpServerHeaderEntry {
                        name: k.clone(),
                        value: tmpl.clone(),
                    });
                }
                let value = resolve_plugin_template_on_conn(conn, &plugin.plugin_id, tmpl);
                if tmpl.contains("${") && value.trim().is_empty() {
                    return None;
                }
                Some(McpServerHeaderEntry {
                    name: k.clone(),
                    value,
                })
            })
            .collect();
        if let Some(mut existing) = owned_mcps.remove(&item_key) {
            existing.display_name = contrib.display_name.clone();
            existing.transport_kind = transport_kind;
            existing.status = mcp_status;
            existing.command = contrib.command.clone();
            existing.args = contrib.args.clone();
            existing.env = stored_env;
            existing.url = contrib.url.clone();
            existing.headers = stored_headers;
            existing.tags = tags;
            existing.updated_at_ms = now_ms;
            McpServerRepository::update(conn, &existing)?;
        } else {
            let default_agent_matrix = if contrib.expose_to_agents_by_default {
                AgentConfigRepository::list(conn)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|cfg| {
                        cfg.enabled
                            && agent_mcp_delivery(cfg.agent_id.as_str())
                                != AgentMcpDelivery::Unsupported
                    })
                    .map(|cfg| McpServerAgentMatrix {
                        agent_id: cfg.agent_id,
                        enabled: true,
                        source_kind: ResourceAgentMatrixSourceKind::Manual,
                        updated_at_ms: now_ms,
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let server_id = McpServerId::new();
            let server = McpServer {
                id: server_id.clone(),
                display_name: contrib.display_name.clone(),
                transport_kind,
                status: mcp_status,
                scope_kind: McpServerScopeKind::User,
                project_id: None,
                workspace_id: None,
                command: contrib.command.clone(),
                args: contrib.args.clone(),
                env: stored_env,
                url: contrib.url.clone(),
                headers: stored_headers,
                description: Some(format!("Provided by plugin {}", plugin.display_name)),
                tags,
                secret_references: Vec::new(),
                provider_matrix: Vec::new(),
                agent_matrix: default_agent_matrix.clone(),
                created_at_ms: now_ms,
                updated_at_ms: now_ms,
                deleted_at_ms: None,
            };
            McpServerRepository::insert(conn, &server)?;
            if !default_agent_matrix.is_empty() {
                McpServerRepository::replace_agent_matrix(conn, &server_id, &default_agent_matrix)?;
            }
        }
    }
    for (_, stale) in owned_mcps {
        McpServerRepository::soft_delete(conn, &stale.id)?;
    }

    // 2. Sync Skills contributed by this plugin.
    let existing_skills = SkillRepository::list(conn)?;
    let mut owned_skills: BTreeMap<String, Skill> = BTreeMap::new();
    for skill in existing_skills {
        if skill.tags.iter().any(|t| t == &owner_tag) {
            if let Some(item_tag) = skill
                .tags
                .iter()
                .find(|t| t.starts_with("plugin-skill:"))
                .cloned()
            {
                owned_skills.insert(item_tag, skill);
            } else {
                SkillRepository::soft_delete(conn, &skill.id)?;
            }
        }
    }
    let skill_status = if is_enabled {
        SkillStatus::Enabled
    } else {
        SkillStatus::Disabled
    };
    for rel_path in &plugin.manifest.contributes.skills {
        if !is_safe_plugin_relative_path(rel_path) {
            continue;
        }
        let item_key = format!("plugin-skill:{}:{}", plugin.plugin_id.as_str(), rel_path);
        let confined_body = install_dir.and_then(|dir| {
            read_confined_file_utf8(dir, rel_path, MAX_PLUGIN_LAYER1_TEXT_BYTES).ok()
        });
        let full_path = if confined_body.is_some() {
            install_dir.map(|dir| dir.join(rel_path))
        } else {
            None
        };
        let body = confined_body.unwrap_or_default();
        let preview = body.chars().take(1_024).collect::<String>();
        let display_name = derive_asset_display_name(rel_path, &plugin.display_name);
        let tags = vec![owner_tag.clone(), item_key.clone()];
        if let Some(mut existing) = owned_skills.remove(&item_key) {
            existing.display_name = display_name;
            existing.status = skill_status;
            existing.source_uri = full_path.map(|p| p.to_string_lossy().into_owned());
            existing.content_preview = Some(preview);
            existing.body = Some(body);
            existing.tags = tags;
            existing.updated_at_ms = now_ms;
            SkillRepository::update(conn, &existing)?;
        } else {
            let skill = Skill {
                id: SkillId::new(),
                display_name,
                source_kind: SkillSourceKind::LocalFolder,
                status: skill_status,
                scope_kind: SkillScopeKind::User,
                project_id: None,
                workspace_id: None,
                source_uri: full_path.map(|p| p.to_string_lossy().into_owned()),
                description: Some(format!("Skill provided by plugin {}", plugin.display_name)),
                tags,
                content_preview: Some(preview),
                body: Some(body),
                provider_matrix: Vec::new(),
                agent_matrix: Vec::new(),
                created_at_ms: now_ms,
                updated_at_ms: now_ms,
                deleted_at_ms: None,
            };
            SkillRepository::insert(conn, &skill)?;
        }
    }
    for (_, stale) in owned_skills {
        SkillRepository::soft_delete(conn, &stale.id)?;
    }

    // 3. Sync Prompts contributed by this plugin.
    let existing_prompts = PromptRepository::list(conn)?;
    let mut owned_prompts: BTreeMap<String, Prompt> = BTreeMap::new();
    for prompt in existing_prompts {
        if prompt.tags.iter().any(|t| t == &owner_tag) {
            if let Some(item_tag) = prompt
                .tags
                .iter()
                .find(|t| t.starts_with("plugin-prompt:"))
                .cloned()
            {
                owned_prompts.insert(item_tag, prompt);
            } else {
                PromptRepository::soft_delete(conn, &prompt.id)?;
            }
        }
    }
    let prompt_status = if is_enabled {
        PromptStatus::Enabled
    } else {
        PromptStatus::Disabled
    };
    for rel_path in &plugin.manifest.contributes.prompts {
        if !is_safe_plugin_relative_path(rel_path) {
            continue;
        }
        let item_key = format!("plugin-prompt:{}:{}", plugin.plugin_id.as_str(), rel_path);
        let body = install_dir
            .and_then(|dir| {
                read_confined_file_utf8(dir, rel_path, MAX_PLUGIN_LAYER1_TEXT_BYTES).ok()
            })
            .unwrap_or_default();
        let display_name = derive_asset_display_name(rel_path, &plugin.display_name);
        let tags = vec![owner_tag.clone(), item_key.clone()];
        if let Some(mut existing) = owned_prompts.remove(&item_key) {
            existing.display_name = display_name;
            existing.status = prompt_status;
            existing.body = body;
            existing.tags = tags;
            existing.updated_at_ms = now_ms;
            PromptRepository::update(conn, &existing)?;
        } else {
            let prompt = Prompt {
                id: PromptId::new(),
                display_name,
                kind: PromptKind::ReusablePrompt,
                status: prompt_status,
                scope_kind: PromptScopeKind::User,
                project_id: None,
                workspace_id: None,
                body,
                description: Some(format!("Prompt provided by plugin {}", plugin.display_name)),
                tags,
                created_at_ms: now_ms,
                updated_at_ms: now_ms,
                deleted_at_ms: None,
            };
            PromptRepository::insert(conn, &prompt)?;
        }
    }
    for (_, stale) in owned_prompts {
        PromptRepository::soft_delete(conn, &stale.id)?;
    }

    Ok(())
}

pub(crate) fn remove_plugin_layer1_resources(
    conn: &DbConnection,
    plugin_id: &PluginId,
) -> VibexResult<()> {
    let owner_tag = format!("plugin:{}", plugin_id.as_str());
    for server in McpServerRepository::list(conn)? {
        if server.tags.iter().any(|t| t == &owner_tag) {
            McpServerRepository::soft_delete(conn, &server.id)?;
        }
    }
    for skill in SkillRepository::list(conn)? {
        if skill.tags.iter().any(|t| t == &owner_tag) {
            SkillRepository::soft_delete(conn, &skill.id)?;
        }
    }
    for prompt in PromptRepository::list(conn)? {
        if prompt.tags.iter().any(|t| t == &owner_tag) {
            PromptRepository::soft_delete(conn, &prompt.id)?;
        }
    }
    Ok(())
}

fn derive_asset_display_name(rel_path: &str, plugin_name: &str) -> String {
    let path = Path::new(rel_path);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.eq_ignore_ascii_case("SKILL"))
        .or_else(|| {
            path.parent()
                .and_then(Path::file_name)
                .and_then(|s| s.to_str())
        })
        .unwrap_or("resource");
    format!("{plugin_name} · {stem}")
}

fn read_bounded_file_string(path: &Path) -> Option<String> {
    let (mut file, _fstat) = open_regular_file_single_open(path).ok()?;
    let mut buf = Vec::new();
    Read::by_ref(&mut file)
        .take((MAX_README_BYTES as u64).saturating_add(1))
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() > MAX_README_BYTES {
        buf.truncate(MAX_README_BYTES);
        truncate_incomplete_trailing_utf8(&mut buf);
    }
    Some(match String::from_utf8(buf) {
        Ok(s) => s,
        Err(err) => String::from_utf8_lossy(err.as_bytes()).into_owned(),
    })
}

fn read_confined_bounded_file_string(root: &Path, rel: &str) -> Option<String> {
    let (mut file, _fstat) = open_confined_regular_file(root, rel).ok()?;
    let mut buf = Vec::new();
    Read::by_ref(&mut file)
        .take((MAX_README_BYTES as u64).saturating_add(1))
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() > MAX_README_BYTES {
        buf.truncate(MAX_README_BYTES);
        truncate_incomplete_trailing_utf8(&mut buf);
    }
    Some(match String::from_utf8(buf) {
        Ok(s) => s,
        Err(err) => String::from_utf8_lossy(err.as_bytes()).into_owned(),
    })
}

pub(crate) fn path_to_file_uri(path: &Path) -> Option<String> {
    let canonical = fs::canonicalize(path).ok()?;
    url::Url::from_file_path(canonical).ok().map(String::from)
}

/// Rewrites relative Markdown image destinations (`![alt](./assets/shot.png)`)
/// using `resolve`, leaving absolute `http(s)://`, `data:`, `file:`, and
/// unsafe traversal paths untouched.
pub(crate) fn rewrite_markdown_relative_images(
    markdown: &str,
    resolve: impl Fn(&str) -> Option<String>,
) -> String {
    let bytes = markdown.as_bytes();
    let mut out = String::with_capacity(markdown.len());
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'!' && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            let mut j = i + 2;
            let mut alt_end = None;
            while j < bytes.len() {
                if bytes[j] == b'\\' && j + 1 < bytes.len() {
                    j += 2;
                    continue;
                }
                if bytes[j] == b'\n' {
                    break;
                }
                if bytes[j] == b']' {
                    alt_end = Some(j);
                    break;
                }
                j += 1;
            }
            if let Some(close_bracket) = alt_end
                && close_bracket + 1 < bytes.len()
                && bytes[close_bracket + 1] == b'('
            {
                let mut k = close_bracket + 2;
                let mut close_paren = None;
                let mut in_quotes = false;
                while k < bytes.len() {
                    let b = bytes[k];
                    if b == b'\\' && k + 1 < bytes.len() {
                        k += 2;
                        continue;
                    }
                    if b == b'\n' {
                        break;
                    }
                    if b == b'"' {
                        in_quotes = !in_quotes;
                    } else if b == b')' && !in_quotes {
                        close_paren = Some(k);
                        break;
                    }
                    k += 1;
                }
                if let Some(end_paren) = close_paren {
                    let raw_inner = markdown[close_bracket + 2..end_paren].trim();
                    let (raw_target, rest) = if let Some(stripped) = raw_inner.strip_prefix('<') {
                        match stripped.find('>') {
                            Some(gt) => (&stripped[..gt], stripped[gt + 1..].trim()),
                            None => (raw_inner, ""),
                        }
                    } else {
                        match raw_inner.find(char::is_whitespace) {
                            Some(ws) => (&raw_inner[..ws], raw_inner[ws..].trim()),
                            None => (raw_inner, ""),
                        }
                    };
                    let lower = raw_target.to_ascii_lowercase();
                    let is_external = lower.starts_with("http://")
                        || lower.starts_with("https://")
                        || lower.starts_with("data:")
                        || lower.starts_with("file:")
                        || lower.starts_with("mailto:")
                        || raw_target.starts_with('#')
                        || raw_target.starts_with('/');
                    if !is_external && !raw_target.is_empty() {
                        let cleaned = raw_target.trim_start_matches("./");
                        if is_safe_plugin_relative_path(cleaned)
                            && let Some(resolved) = resolve(cleaned)
                        {
                            out.push_str(&markdown[i..close_bracket + 2]);
                            out.push_str(&resolved);
                            if !rest.is_empty() {
                                out.push(' ');
                                out.push_str(rest);
                            }
                            out.push(')');
                            i = end_paren + 1;
                            continue;
                        }
                    }
                }
            }
        }
        let ch = markdown[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn resolve_local_markdown_image(dir: &Path, rel: &str) -> Option<String> {
    if !is_safe_plugin_relative_path(rel) {
        return None;
    }
    let (path, _meta) = verify_confined_regular_file_components(dir, rel).ok()?;
    path_to_file_uri(&path)
}

fn read_bounded_readme_with_images(dir: &Path) -> Option<String> {
    for candidate in ["README.md", "readme.md", "Readme.md"] {
        if let Some(raw) = read_bounded_file_string(&dir.join(candidate)) {
            return Some(rewrite_markdown_relative_images(&raw, |rel| {
                resolve_local_markdown_image(dir, rel)
            }));
        }
    }
    None
}

fn read_bounded_localized_readmes(
    dir: &Path,
    manifest: &PluginManifest,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (tag, rel) in &manifest.readme_locales {
        if !is_safe_plugin_relative_path(rel) {
            continue;
        }
        if let Some(raw) = read_confined_bounded_file_string(dir, rel) {
            out.insert(
                tag.clone(),
                rewrite_markdown_relative_images(&raw, |img_rel| {
                    resolve_local_markdown_image(dir, img_rel)
                }),
            );
        }
    }
    for tag in [
        "en", "zh-CN", "zh-TW", "ja", "ko", "de", "fr", "es", "pt-BR", "ru",
    ] {
        if out.contains_key(tag) {
            continue;
        }
        let candidate = dir.join(format!("README.{tag}.md"));
        if let Some(raw) = read_bounded_file_string(&candidate) {
            out.insert(
                tag.to_owned(),
                rewrite_markdown_relative_images(&raw, |img_rel| {
                    resolve_local_markdown_image(dir, img_rel)
                }),
            );
        }
    }
    out
}

fn resolve_local_screenshots(
    dir: &Path,
    manifest: &PluginManifest,
) -> Vec<PluginResolvedScreenshot> {
    manifest
        .screenshots
        .iter()
        .filter_map(|shot| {
            let url = resolve_local_markdown_image(dir, &shot.path)?;
            Some(PluginResolvedScreenshot {
                url,
                caption: shot.caption.clone(),
                caption_locales: shot.caption_locales.clone(),
            })
        })
        .collect()
}

fn redact_secret_hint(plaintext: &str) -> String {
    let chars: Vec<char> = plaintext.chars().collect();
    if chars.len() <= 4 {
        "••••".to_owned()
    } else {
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("••••{tail}")
    }
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn hash_directory_deterministic(root: &Path) -> VibexResult<String> {
    let mut files = Vec::new();
    collect_relative_files(root, root, &mut files)?;
    files.sort();
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 16 * 1024];
    for rel in files {
        hasher.update(rel.as_bytes());
        hasher.update([0u8]);
        let (mut file, fstat) =
            open_confined_regular_file(root, &rel).map_err(|err| match err {
                ConfinedFileReadError::SymlinkOrSpecial(msg)
                | ConfinedFileReadError::UnsafePath(msg) => {
                    VibexError::validation("plugin_archive_unsafe", msg)
                }
                other => VibexError::storage(
                    "plugin_hash_failed",
                    format!("failed to open `{rel}` while hashing plugin: {other}"),
                ),
            })?;
        if fstat.len() > PLUGIN_MAX_SINGLE_FILE_BYTES {
            return Err(VibexError::validation(
                "plugin_archive_unsafe",
                format!(
                    "file `{rel}` exceeds maximum single-file limit ({PLUGIN_MAX_SINGLE_FILE_BYTES} bytes)"
                ),
            ));
        }
        let mut bytes_read = 0u64;
        loop {
            let n = file.read(&mut buf).map_err(|err| {
                VibexError::storage(
                    "plugin_hash_failed",
                    format!("failed to read `{rel}` while hashing plugin: {err}"),
                )
            })?;
            if n == 0 {
                break;
            }
            bytes_read = bytes_read.saturating_add(n as u64);
            if bytes_read > PLUGIN_MAX_SINGLE_FILE_BYTES {
                return Err(VibexError::validation(
                    "plugin_archive_unsafe",
                    format!(
                        "file `{rel}` exceeds maximum single-file limit ({PLUGIN_MAX_SINGLE_FILE_BYTES} bytes)"
                    ),
                ));
            }
            hasher.update(&buf[..n]);
        }
        hasher.update([0u8]);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    Ok(out)
}

fn collect_relative_files(root: &Path, current: &Path, out: &mut Vec<String>) -> VibexResult<()> {
    let entries = fs::read_dir(current).map_err(|err| {
        VibexError::storage(
            "plugin_dir_read_failed",
            format!("failed to scan `{}`: {err}", current.display()),
        )
    })?;
    for entry in entries {
        let entry = entry.map_err(|err| {
            VibexError::storage(
                "plugin_dir_read_failed",
                format!("failed to inspect entry: {err}"),
            )
        })?;
        let name = entry.file_name();
        if name == ".git" || name == ".DS_Store" {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|err| {
            VibexError::storage(
                "plugin_dir_read_failed",
                format!("failed to inspect `{}`: {err}", path.display()),
            )
        })?;
        if meta.file_type().is_symlink() {
            return Err(VibexError::validation(
                "plugin_archive_unsafe",
                format!(
                    "symbolic link `{}` is not permitted inside a plugin",
                    path.display()
                ),
            ));
        }
        if meta.is_dir() {
            collect_relative_files(root, &path, out)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|err| VibexError::storage("plugin_hash_failed", err.to_string()))?;
            out.push(rel.to_string_lossy().replace('\\', "/"));
        } else {
            return Err(VibexError::validation(
                "plugin_archive_unsafe",
                format!(
                    "non-regular file `{}` is not permitted inside a plugin",
                    path.display()
                ),
            ));
        }
    }
    Ok(())
}

fn walk_and_validate_directory(
    root: &Path,
    current: &Path,
    max_total_bytes: u64,
    file_count: &mut usize,
    total_bytes: &mut u64,
    findings: &mut Vec<PluginCheckFinding>,
) -> VibexResult<()> {
    let entries = fs::read_dir(current).map_err(|err| {
        VibexError::validation(
            "plugin_directory_unreadable",
            format!("failed to read `{}`: {err}", current.display()),
        )
    })?;
    for entry in entries {
        let entry = entry.map_err(|err| {
            VibexError::validation("plugin_directory_unreadable", err.to_string())
        })?;
        let name = entry.file_name();
        if name == ".git" || name == ".DS_Store" {
            continue;
        }
        let path = entry.path();
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let meta = fs::symlink_metadata(&path).map_err(|err| {
            VibexError::validation("plugin_directory_unreadable", err.to_string())
        })?;
        if meta.file_type().is_symlink() {
            findings.push(PluginCheckFinding::error(
                "plugin_archive_unsafe",
                Some(rel),
                "symbolic links are forbidden inside plugin packages",
            ));
            continue;
        }
        if meta.is_dir() {
            walk_and_validate_directory(
                root,
                &path,
                max_total_bytes,
                file_count,
                total_bytes,
                findings,
            )?;
        } else if meta.is_file() {
            *file_count += 1;
            let len = meta.len();
            *total_bytes = total_bytes.saturating_add(len);
            if len > PLUGIN_MAX_SINGLE_FILE_BYTES {
                findings.push(PluginCheckFinding::error(
                    "plugin_archive_unsafe",
                    Some(rel.clone()),
                    format!(
                        "file exceeds maximum single-file limit ({len} > {PLUGIN_MAX_SINGLE_FILE_BYTES} bytes)"
                    ),
                ));
            }
            if *file_count == PLUGIN_MAX_FILES + 1 {
                findings.push(PluginCheckFinding::error(
                    "plugin_archive_unsafe",
                    None::<&str>,
                    format!("package exceeds maximum file count ({PLUGIN_MAX_FILES})"),
                ));
            }
            if *total_bytes > max_total_bytes && total_bytes.saturating_sub(len) <= max_total_bytes
            {
                findings.push(PluginCheckFinding::error(
                    "plugin_archive_unsafe",
                    None::<&str>,
                    format!("package exceeds maximum extracted size ({max_total_bytes} bytes)"),
                ));
            }
        } else {
            findings.push(PluginCheckFinding::error(
                "plugin_archive_unsafe",
                Some(rel),
                "non-regular files are forbidden inside plugin packages",
            ));
        }
    }
    Ok(())
}

pub(crate) fn validate_plugin_theme_json(
    raw: &str,
    rel_path: &str,
    findings: &mut Vec<PluginCheckFinding>,
) {
    let parsed: Value = match serde_json::from_str(raw) {
        Ok(val) => val,
        Err(err) => {
            findings.push(PluginCheckFinding::error(
                "plugin_theme_invalid",
                Some(rel_path),
                format!("theme file is not valid JSON: {err}"),
            ));
            return;
        }
    };
    let schema = parsed
        .get("schemaVersion")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if schema != THEME_FILE_SCHEMA_VERSION {
        findings.push(PluginCheckFinding::error(
            "plugin_theme_invalid",
            Some(rel_path),
            format!("theme schemaVersion must be `{THEME_FILE_SCHEMA_VERSION}`, found `{schema}`"),
        ));
    }
    let Some(themes) = parsed.get("themes").and_then(Value::as_array) else {
        findings.push(PluginCheckFinding::error(
            "plugin_theme_invalid",
            Some(rel_path),
            "theme file must contain a `themes` array",
        ));
        return;
    };
    if themes.is_empty() {
        findings.push(PluginCheckFinding::error(
            "plugin_theme_invalid",
            Some(rel_path),
            "theme file must declare at least one theme entry",
        ));
        return;
    }
    let mut seen_ids = BTreeSet::new();
    for (idx, item) in themes.iter().enumerate() {
        let id = item.get("id").and_then(Value::as_str).unwrap_or_default();
        if !is_plugin_segment(id, 48) {
            findings.push(PluginCheckFinding::error(
                "plugin_theme_invalid",
                Some(format!("{rel_path}#themes[{idx}].id")),
                format!("theme id `{id}` must be single-hyphen lowercase kebab-case"),
            ));
        } else if !seen_ids.insert(id.to_owned()) {
            findings.push(PluginCheckFinding::error(
                "plugin_theme_invalid",
                Some(format!("{rel_path}#themes[{idx}].id")),
                format!("duplicate theme id `{id}` inside theme file"),
            ));
        }
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        if name.is_empty() {
            findings.push(PluginCheckFinding::error(
                "plugin_theme_invalid",
                Some(format!("{rel_path}#themes[{idx}].name")),
                "theme name must not be empty",
            ));
        }
        let mode = item.get("mode").and_then(Value::as_str).unwrap_or_default();
        if mode != "light" && mode != "dark" {
            findings.push(PluginCheckFinding::error(
                "plugin_theme_invalid",
                Some(format!("{rel_path}#themes[{idx}].mode")),
                format!("theme mode `{mode}` must be `light` or `dark`"),
            ));
        }
        if let Some(colors) = item.get("semanticColors").and_then(Value::as_object) {
            let mut parsed_hex: BTreeMap<&str, (u8, u8, u8)> = BTreeMap::new();
            for (role, val) in colors {
                let Some(color_str) = val.as_str() else {
                    findings.push(PluginCheckFinding::error(
                        "plugin_theme_invalid",
                        Some(format!("{rel_path}#themes[{idx}].semanticColors.{role}")),
                        "color value must be a string",
                    ));
                    continue;
                };
                if let Some(rgb) = parse_hex_rgb(color_str) {
                    parsed_hex.insert(role.as_str(), rgb);
                } else if !looks_like_oklch_color(color_str) {
                    findings.push(PluginCheckFinding::error(
                        "plugin_theme_invalid",
                        Some(format!("{rel_path}#themes[{idx}].semanticColors.{role}")),
                        format!("unsupported color syntax `{color_str}`"),
                    ));
                }
            }
            if let (Some(&bg), Some(&fg)) =
                (parsed_hex.get("background"), parsed_hex.get("foreground"))
            {
                let ratio = wcag_contrast_ratio(fg, bg);
                if ratio < 4.5 {
                    findings.push(PluginCheckFinding::error(
                        "plugin_theme_invalid",
                        Some(format!("{rel_path}#themes[{idx}]")),
                        format!(
                            "foreground/background WCAG contrast ratio {ratio:.2}:1 is below the 4.5:1 floor"
                        ),
                    ));
                }
            }
        }
    }
}

pub(crate) fn theme_json_contains_slug(raw: &str, slug: &str) -> bool {
    let Ok(parsed) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    parsed
        .get("themes")
        .and_then(Value::as_array)
        .is_some_and(|themes| {
            themes
                .iter()
                .any(|item| item.get("id").and_then(Value::as_str) == Some(slug))
        })
}

pub(crate) fn first_theme_slug_in_json(raw: &str) -> Option<String> {
    let parsed = serde_json::from_str::<Value>(raw).ok()?;
    parsed
        .get("themes")
        .and_then(Value::as_array)?
        .iter()
        .find_map(|item| {
            let id = item.get("id").and_then(Value::as_str)?;
            is_plugin_segment(id, 48).then(|| id.to_owned())
        })
}

fn parse_hex_rgb(raw: &str) -> Option<(u8, u8, u8)> {
    let base = raw.split('/').next()?.trim();
    let hex = base.strip_prefix('#')?;
    if hex.len() != 6 && hex.len() != 8 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some((r, g, b))
}

fn looks_like_oklch_color(raw: &str) -> bool {
    let base = raw.split('/').next().unwrap_or_default().trim();
    let parts: Vec<&str> = base.split_whitespace().collect();
    parts.len() == 3 && parts.iter().all(|p| p.parse::<f32>().is_ok())
}

fn wcag_contrast_ratio(a: (u8, u8, u8), b: (u8, u8, u8)) -> f32 {
    let lum = |(r, g, b): (u8, u8, u8)| -> f32 {
        let lin = |c: u8| {
            let v = f32::from(c) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
    };
    let la = lum(a);
    let lb = lum(b);
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

fn extract_archive_safely(bytes: &[u8], dest_dir: &Path) -> VibexResult<()> {
    if bytes.len() >= 4 && &bytes[0..2] == b"PK" {
        extract_zip_safely(bytes, dest_dir)
    } else if bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b {
        extract_targz_safely(bytes, dest_dir)
    } else {
        Err(VibexError::validation(
            "plugin_archive_unsafe",
            "unsupported plugin archive format; expected ZIP or .tar.gz (.vbxpkg)",
        ))
    }
}

fn create_extracted_file_exclusive(out_path: &Path, entry_name: &str) -> VibexResult<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o644);
        let nofollow = unix_o_nofollow_flag();
        if nofollow != 0 {
            options.custom_flags(nofollow);
        }
    }
    options.open(out_path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::AlreadyExists {
            VibexError::validation(
                "plugin_archive_unsafe",
                format!("archive contains duplicate or pre-existing entry `{entry_name}`"),
            )
        } else {
            VibexError::storage("plugin_extract_failed", err.to_string())
        }
    })
}

fn extract_zip_safely(bytes: &[u8], dest_dir: &Path) -> VibexResult<()> {
    let cursor = Cursor::new(bytes);
    let mut archive = zip::ZipArchive::new(cursor).map_err(|err| {
        VibexError::validation(
            "plugin_archive_unsafe",
            format!("failed to open ZIP plugin archive: {err}"),
        )
    })?;
    if archive.has_duplicate_names() {
        return Err(VibexError::validation(
            "plugin_archive_unsafe",
            "ZIP plugin archive contains duplicate entry names",
        ));
    }
    if archive.len() > MAX_PLUGIN_ARCHIVE_SCAN_ENTRIES {
        return Err(VibexError::validation(
            "plugin_archive_unsafe",
            format!(
                "archive exceeds maximum scanned entry count ({MAX_PLUGIN_ARCHIVE_SCAN_ENTRIES})"
            ),
        ));
    }
    let mut file_count = 0usize;
    let mut total_bytes = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|err| {
            VibexError::validation("plugin_archive_unsafe", format!("corrupt ZIP entry: {err}"))
        })?;
        let name = entry
            .name()
            .map_err(|err| {
                VibexError::validation(
                    "plugin_archive_unsafe",
                    format!("invalid ZIP entry name: {err}"),
                )
            })?
            .into_owned();
        if entry.is_dir() {
            continue;
        }
        // Reject UNIX symlink mode bits (0o120000).
        if let Some(mode) = entry.unix_mode()
            && (mode & 0o170000) == 0o120000
        {
            return Err(VibexError::validation(
                "plugin_archive_unsafe",
                format!("archive entry `{name}` is a symbolic link"),
            ));
        }
        if !is_safe_plugin_relative_path(&name) {
            return Err(VibexError::validation(
                "plugin_archive_unsafe",
                format!("archive entry `{name}` has an unsafe path"),
            ));
        }
        file_count += 1;
        if file_count > PLUGIN_MAX_FILES {
            return Err(VibexError::validation(
                "plugin_archive_unsafe",
                format!("archive exceeds maximum file count ({PLUGIN_MAX_FILES})"),
            ));
        }
        let out_path = dest_dir.join(&name);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| VibexError::storage("plugin_extract_failed", err.to_string()))?;
        }
        let mut out_file = create_extracted_file_exclusive(&out_path, &name)?;
        let written = copy_bounded(
            &mut entry,
            &mut out_file,
            PLUGIN_MAX_SINGLE_FILE_BYTES,
            PLUGIN_MAX_THEME_EXTRACTED_BYTES.saturating_sub(total_bytes),
            &name,
        )?;
        total_bytes = total_bytes.saturating_add(written);
    }
    Ok(())
}

fn extract_targz_safely(bytes: &[u8], dest_dir: &Path) -> VibexResult<()> {
    extract_targz_safely_with_limits(
        bytes,
        dest_dir,
        MAX_PLUGIN_TARGZ_DECOMPRESSED_BYTES,
        MAX_PLUGIN_ARCHIVE_SCAN_ENTRIES,
    )
}

fn extract_targz_safely_with_limits(
    bytes: &[u8],
    dest_dir: &Path,
    max_decompressed_bytes: u64,
    max_scan_entries: usize,
) -> VibexResult<()> {
    let limited_decoder =
        GzDecoder::new(Cursor::new(bytes)).take(max_decompressed_bytes.saturating_add(1));
    let mut archive = Archive::new(limited_decoder);
    let mut scanned_entries = 0usize;
    let mut file_count = 0usize;
    let mut total_bytes = 0u64;
    {
        let entries = archive.entries().map_err(|err| {
            VibexError::validation(
                "plugin_archive_unsafe",
                format!("failed to read tar.gz plugin archive: {err}"),
            )
        })?;
        for entry in entries {
            scanned_entries += 1;
            if scanned_entries > max_scan_entries {
                return Err(VibexError::validation(
                    "plugin_archive_unsafe",
                    format!("archive exceeds maximum scanned entry count ({max_scan_entries})"),
                ));
            }
            let mut entry = entry.map_err(|err| {
                VibexError::validation("plugin_archive_unsafe", format!("corrupt tar entry: {err}"))
            })?;
            let entry_type = entry.header().entry_type();
            let raw_path = entry
                .path()
                .map_err(|err| VibexError::validation("plugin_archive_unsafe", err.to_string()))?
                .to_string_lossy()
                .replace('\\', "/");
            let normalized = raw_path.strip_prefix("./").unwrap_or(&raw_path).to_owned();
            if entry_type.is_symlink() || entry_type.is_hard_link() {
                return Err(VibexError::validation(
                    "plugin_archive_unsafe",
                    format!("archive entry `{normalized}` is a link, which is forbidden"),
                ));
            }
            if entry_type.is_dir() || normalized.is_empty() {
                continue;
            }
            if !entry_type.is_file() {
                return Err(VibexError::validation(
                    "plugin_archive_unsafe",
                    format!("archive entry `{normalized}` uses an unsupported file type"),
                ));
            }
            if !is_safe_plugin_relative_path(&normalized) {
                return Err(VibexError::validation(
                    "plugin_archive_unsafe",
                    format!("archive entry `{normalized}` has an unsafe path"),
                ));
            }
            file_count += 1;
            if file_count > PLUGIN_MAX_FILES {
                return Err(VibexError::validation(
                    "plugin_archive_unsafe",
                    format!("archive exceeds maximum file count ({PLUGIN_MAX_FILES})"),
                ));
            }
            let out_path = dest_dir.join(&normalized);
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|err| VibexError::storage("plugin_extract_failed", err.to_string()))?;
            }
            let mut out_file = create_extracted_file_exclusive(&out_path, &normalized)?;
            let written = copy_bounded(
                &mut entry,
                &mut out_file,
                PLUGIN_MAX_SINGLE_FILE_BYTES,
                PLUGIN_MAX_THEME_EXTRACTED_BYTES.saturating_sub(total_bytes),
                &normalized,
            )?;
            total_bytes = total_bytes.saturating_add(written);
        }
    }
    let mut limited_decoder = archive.into_inner();
    if limited_decoder.limit() == 0 {
        return Err(VibexError::validation(
            "plugin_archive_unsafe",
            format!(
                "tar.gz plugin archive exceeded decompressed size ceiling ({max_decompressed_bytes} bytes)"
            ),
        ));
    }
    std::io::copy(&mut limited_decoder, &mut std::io::sink()).map_err(|err| {
        VibexError::validation(
            "plugin_archive_unsafe",
            format!("failed reading trailing tar.gz stream: {err}"),
        )
    })?;
    if limited_decoder.limit() == 0 {
        return Err(VibexError::validation(
            "plugin_archive_unsafe",
            format!(
                "tar.gz plugin archive exceeded decompressed size ceiling ({max_decompressed_bytes} bytes)"
            ),
        ));
    }
    Ok(())
}

fn copy_bounded(
    reader: &mut impl Read,
    writer: &mut impl Write,
    single_limit: u64,
    remaining_total: u64,
    entry_name: &str,
) -> VibexResult<u64> {
    let limit = single_limit.min(remaining_total);
    let mut written = 0u64;
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|err| {
            VibexError::validation(
                "plugin_archive_unsafe",
                format!("failed reading archive entry `{entry_name}`: {err}"),
            )
        })?;
        if n == 0 {
            break;
        }
        written = written.saturating_add(n as u64);
        if written > limit {
            return Err(VibexError::validation(
                "plugin_archive_unsafe",
                format!("archive entry `{entry_name}` exceeded extraction size ceiling"),
            ));
        }
        writer
            .write_all(&buf[..n])
            .map_err(|err| VibexError::storage("plugin_extract_failed", err.to_string()))?;
    }
    Ok(written)
}

fn locate_unpacked_package_root(stage_dir: &Path) -> VibexResult<PathBuf> {
    if stage_dir.join("vibex-plugin.json").is_file() {
        return Ok(stage_dir.to_path_buf());
    }
    let mut subdirs = Vec::new();
    for entry in fs::read_dir(stage_dir)
        .map_err(|err| VibexError::storage("plugin_extract_failed", err.to_string()))?
    {
        let entry =
            entry.map_err(|err| VibexError::storage("plugin_extract_failed", err.to_string()))?;
        let path = entry.path();
        if path.is_dir() && path.join("vibex-plugin.json").is_file() {
            subdirs.push(path);
        }
    }
    if subdirs.len() == 1 {
        return Ok(subdirs.remove(0));
    }
    Err(VibexError::validation(
        "plugin_manifest_missing",
        "archive does not contain vibex-plugin.json at root or inside a single package folder",
    ))
}

fn verify_package_checksums_if_present(package_root: &Path) -> VibexResult<()> {
    const MAX_CHECKSUMS_FILE_BYTES: usize = 256 * 1024;
    let checksum_path = package_root.join("CHECKSUMS.sha256");
    let meta = match fs::symlink_metadata(&checksum_path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(VibexError::permission(
                "plugin_integrity_failed",
                format!("failed inspecting CHECKSUMS.sha256: {err}"),
            ));
        }
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(VibexError::permission(
            "plugin_integrity_failed",
            "CHECKSUMS.sha256 must be a regular file",
        ));
    }
    let raw = read_confined_file_utf8(package_root, "CHECKSUMS.sha256", MAX_CHECKSUMS_FILE_BYTES)
        .map_err(|err| {
        VibexError::permission(
            "plugin_integrity_failed",
            format!("failed reading CHECKSUMS.sha256: {err}"),
        )
    })?;

    let mut expected: BTreeMap<String, String> = BTreeMap::new();
    for (idx, raw_line) in raw.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((digest_raw, path_raw)) = line.split_once("  ").or_else(|| line.split_once(' '))
        else {
            return Err(VibexError::permission(
                "plugin_integrity_failed",
                format!("malformed CHECKSUMS.sha256 entry on line {}", idx + 1),
            ));
        };
        let digest = digest_raw.trim().to_ascii_lowercase();
        let rel = path_raw.trim();
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(VibexError::permission(
                "plugin_integrity_failed",
                format!(
                    "invalid SHA-256 digest in CHECKSUMS.sha256 on line {}",
                    idx + 1
                ),
            ));
        }
        if !is_safe_plugin_relative_path(rel) || rel == "CHECKSUMS.sha256" {
            return Err(VibexError::permission(
                "plugin_integrity_failed",
                format!("unsafe path `{rel}` in CHECKSUMS.sha256"),
            ));
        }
        if expected.insert(rel.to_owned(), digest).is_some() {
            return Err(VibexError::permission(
                "plugin_integrity_failed",
                format!("duplicate entry `{rel}` in CHECKSUMS.sha256"),
            ));
        }
    }

    if expected.is_empty() {
        return Err(VibexError::permission(
            "plugin_integrity_failed",
            "CHECKSUMS.sha256 contains no file entries",
        ));
    }

    let mut actual_files: BTreeMap<String, PathBuf> = BTreeMap::new();
    collect_package_files_for_checksums(package_root, package_root, &mut actual_files)?;

    for rel in actual_files.keys() {
        if !expected.contains_key(rel) {
            return Err(VibexError::permission(
                "plugin_integrity_failed",
                format!("unlisted file `{rel}` is not covered by CHECKSUMS.sha256"),
            ));
        }
    }

    for (rel, expected_sha) in &expected {
        let Some(file_path) = actual_files.get(rel) else {
            return Err(VibexError::permission(
                "plugin_integrity_failed",
                format!("file `{rel}` listed in CHECKSUMS.sha256 is missing from archive"),
            ));
        };
        let bytes = fs::read(file_path).map_err(|err| {
            VibexError::permission(
                "plugin_integrity_failed",
                format!("failed reading `{rel}` for checksum verification: {err}"),
            )
        })?;
        let actual_sha = sha256_hex(&bytes);
        if !actual_sha.eq_ignore_ascii_case(expected_sha) {
            return Err(VibexError::permission(
                "plugin_integrity_failed",
                format!(
                    "CHECKSUMS.sha256 mismatch for `{rel}`: expected {expected_sha}, computed {actual_sha}"
                ),
            ));
        }
    }

    Ok(())
}

fn collect_package_files_for_checksums(
    root: &Path,
    dir: &Path,
    out: &mut BTreeMap<String, PathBuf>,
) -> VibexResult<()> {
    for entry in fs::read_dir(dir).map_err(|err| {
        VibexError::permission(
            "plugin_integrity_failed",
            format!("failed scanning staged package for checksums: {err}"),
        )
    })? {
        let entry = entry
            .map_err(|err| VibexError::permission("plugin_integrity_failed", err.to_string()))?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)
            .map_err(|err| VibexError::permission("plugin_integrity_failed", err.to_string()))?;
        if meta.file_type().is_symlink() {
            return Err(VibexError::permission(
                "plugin_integrity_failed",
                "symbolic links are forbidden inside verified plugin packages",
            ));
        }
        if meta.is_dir() {
            collect_package_files_for_checksums(root, &path, out)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|err| VibexError::permission("plugin_integrity_failed", err.to_string()))?
                .to_string_lossy()
                .replace('\\', "/");
            if rel == "CHECKSUMS.sha256" {
                continue;
            }
            out.insert(rel, path);
        }
    }
    Ok(())
}

pub(crate) fn resolve_theme_preview_from_dir(
    plugin_id: &PluginId,
    plugin_slug: &str,
    themes: &[PluginThemeContribution],
    dir: &Path,
    requested_slug: &str,
) -> VibexResult<Option<PluginThemePreviewPayload>> {
    let allow_default_fallback = requested_slug.is_empty() || requested_slug == plugin_slug;
    let mut fallback_candidate: Option<(PluginThemeContribution, String, String)> = None;
    for contribution in themes {
        if !is_safe_plugin_relative_path(&contribution.path) {
            continue;
        }
        let Ok(raw) = read_confined_file_utf8(dir, &contribution.path, MAX_PLUGIN_THEME_BYTES)
        else {
            continue;
        };
        if !requested_slug.is_empty() && theme_json_contains_slug(&raw, requested_slug) {
            let mut findings = Vec::new();
            validate_plugin_theme_json(&raw, &contribution.path, &mut findings);
            if findings
                .iter()
                .any(|f| f.severity == PluginCheckSeverity::Error)
            {
                return Err(VibexError::validation(
                    "plugin_theme_invalid",
                    "theme preview JSON failed validation",
                ));
            }
            return Ok(Some(PluginThemePreviewPayload {
                plugin_id: plugin_id.clone(),
                theme_id: format!("{plugin_slug}--{requested_slug}"),
                theme_json: raw,
                asset_dir: Some(dir.to_string_lossy().into_owned()),
                contribution: Some(contribution.clone()),
            }));
        }
        if allow_default_fallback
            && fallback_candidate.is_none()
            && let Some(first_slug) = first_theme_slug_in_json(&raw)
        {
            fallback_candidate = Some((contribution.clone(), first_slug, raw));
        }
    }
    if let Some((contribution, resolved_slug, raw)) = fallback_candidate {
        let mut findings = Vec::new();
        validate_plugin_theme_json(&raw, &contribution.path, &mut findings);
        if findings
            .iter()
            .any(|f| f.severity == PluginCheckSeverity::Error)
        {
            return Err(VibexError::validation(
                "plugin_theme_invalid",
                "theme preview JSON failed validation",
            ));
        }
        return Ok(Some(PluginThemePreviewPayload {
            plugin_id: plugin_id.clone(),
            theme_id: format!("{plugin_slug}--{resolved_slug}"),
            theme_json: raw,
            asset_dir: Some(dir.to_string_lossy().into_owned()),
            contribution: Some(contribution),
        }));
    }
    Ok(None)
}

fn read_wasm_u32_leb128(bytes: &[u8], cursor: &mut usize) -> Option<u32> {
    let mut result = 0u32;
    let mut shift = 0u32;
    for _ in 0..5 {
        let &byte = bytes.get(*cursor)?;
        *cursor += 1;
        result |= u32::from(byte & 0x7F).checked_shl(shift)?;
        if (byte & 0x80) == 0 {
            return Some(result);
        }
        shift += 7;
    }
    None
}

fn read_wasm_name<'a>(bytes: &'a [u8], cursor: &mut usize) -> Option<&'a str> {
    let len = read_wasm_u32_leb128(bytes, cursor)? as usize;
    let end = cursor.checked_add(len)?;
    let slice = bytes.get(*cursor..end)?;
    *cursor = end;
    std::str::from_utf8(slice).ok()
}

/// Static binary validation for `contributes.gatewayFilters` `.wasm` modules.
///
/// Verifies Wasm 1.0 magic/version, rejects disallowed host imports (preventing
/// WASI/filesystem/network capabilities from leaking into gateway filters),
/// checks linear memory page ceilings, and confirms required ABI exports
/// (`memory`, `vibex_alloc`, and the declared phase entrypoints).
fn validate_plugin_gateway_wasm_static(
    filter: &PluginGatewayFilterContribution,
    bytes: &[u8],
    findings: &mut Vec<PluginCheckFinding>,
) {
    let path = Some(filter.wasm.clone());
    if bytes.len() < 8 || &bytes[0..4] != b"\0asm" || bytes[4..8] != [1, 0, 0, 0] {
        findings.push(PluginCheckFinding::error(
            "plugin_gateway_wasm_invalid",
            path,
            format!(
                "gateway Wasm module `{}` is not a valid WebAssembly 1.0 binary",
                filter.wasm
            ),
        ));
        return;
    }

    let mut cursor = 8usize;
    let mut exports = BTreeSet::new();
    let mut declared_memory_pages: Option<u32> = None;

    while cursor < bytes.len() {
        let section_id = bytes[cursor];
        cursor += 1;
        let Some(section_len) = read_wasm_u32_leb128(bytes, &mut cursor) else {
            findings.push(PluginCheckFinding::error(
                "plugin_gateway_wasm_invalid",
                path,
                format!(
                    "gateway Wasm module `{}` has a truncated section length",
                    filter.wasm
                ),
            ));
            return;
        };
        let Some(section_end) = cursor.checked_add(section_len as usize) else {
            findings.push(PluginCheckFinding::error(
                "plugin_gateway_wasm_invalid",
                path,
                format!(
                    "gateway Wasm module `{}` section size overflows buffer",
                    filter.wasm
                ),
            ));
            return;
        };
        if section_end > bytes.len() {
            findings.push(PluginCheckFinding::error(
                "plugin_gateway_wasm_invalid",
                path,
                format!(
                    "gateway Wasm module `{}` section exceeds file length",
                    filter.wasm
                ),
            ));
            return;
        }
        let sec = &bytes[cursor..section_end];
        cursor = section_end;

        match section_id {
            // Import section: only optional `env.vibex_log` is permitted.
            2 => {
                let mut sc = 0usize;
                if let Some(count) = read_wasm_u32_leb128(sec, &mut sc) {
                    for _ in 0..count {
                        let (Some(module), Some(name)) =
                            (read_wasm_name(sec, &mut sc), read_wasm_name(sec, &mut sc))
                        else {
                            findings.push(PluginCheckFinding::error(
                                "plugin_gateway_wasm_invalid",
                                path.clone(),
                                format!(
                                    "gateway Wasm module `{}` has malformed import section",
                                    filter.wasm
                                ),
                            ));
                            return;
                        };
                        let Some(&kind) = sec.get(sc) else {
                            return;
                        };
                        sc += 1;
                        let allowed_import = kind == 0 && module == "env" && name == "vibex_log";
                        if !allowed_import {
                            findings.push(PluginCheckFinding::error(
                                "plugin_gateway_wasm_import_forbidden",
                                path.clone(),
                                format!(
                                    "gateway Wasm module `{}` imports forbidden host symbol `{module}.{name}` (only optional pure `env.vibex_log` is allowed)",
                                    filter.wasm
                                ),
                            ));
                        }
                        match kind {
                            // func type index
                            0 => {
                                let _ = read_wasm_u32_leb128(sec, &mut sc);
                            }
                            // table: elemtype + limits
                            1 => {
                                sc = sc.saturating_add(1);
                                if let Some(&flags) = sec.get(sc) {
                                    sc += 1;
                                    let _ = read_wasm_u32_leb128(sec, &mut sc);
                                    if (flags & 0x01) != 0 {
                                        let _ = read_wasm_u32_leb128(sec, &mut sc);
                                    }
                                }
                            }
                            // memory limits
                            2 => {
                                if let Some(&flags) = sec.get(sc) {
                                    sc += 1;
                                    let _ = read_wasm_u32_leb128(sec, &mut sc);
                                    if (flags & 0x01) != 0 {
                                        let _ = read_wasm_u32_leb128(sec, &mut sc);
                                    }
                                }
                            }
                            // global: valtype + mutability
                            3 => {
                                sc = sc.saturating_add(2);
                            }
                            _ => break,
                        }
                    }
                }
            }
            // Memory section: check minimum pages against PLUGIN_GATEWAY_WASM_MAX_MEMORY_PAGES.
            5 => {
                let mut sc = 0usize;
                if let Some(count) = read_wasm_u32_leb128(sec, &mut sc) {
                    for _ in 0..count {
                        let Some(&flags) = sec.get(sc) else {
                            break;
                        };
                        sc += 1;
                        let Some(min_pages) = read_wasm_u32_leb128(sec, &mut sc) else {
                            break;
                        };
                        if (flags & 0x01) != 0 {
                            let _ = read_wasm_u32_leb128(sec, &mut sc);
                        }
                        declared_memory_pages = Some(
                            declared_memory_pages.map_or(min_pages, |prev| prev.max(min_pages)),
                        );
                    }
                }
            }
            // Export section: collect exported symbols.
            7 => {
                let mut sc = 0usize;
                if let Some(count) = read_wasm_u32_leb128(sec, &mut sc) {
                    for _ in 0..count {
                        let Some(name) = read_wasm_name(sec, &mut sc) else {
                            break;
                        };
                        let Some(&_kind) = sec.get(sc) else {
                            break;
                        };
                        sc += 1;
                        let _ = read_wasm_u32_leb128(sec, &mut sc);
                        exports.insert(name.to_owned());
                    }
                }
            }
            _ => {}
        }
    }

    if let Some(pages) = declared_memory_pages
        && pages > PLUGIN_GATEWAY_WASM_MAX_MEMORY_PAGES
    {
        findings.push(PluginCheckFinding::error(
            "plugin_gateway_wasm_memory_too_large",
            path.clone(),
            format!(
                "gateway Wasm module `{}` declares {pages} initial memory pages (limit is {PLUGIN_GATEWAY_WASM_MAX_MEMORY_PAGES} pages = 16 MiB)",
                filter.wasm
            ),
        ));
    }

    if !exports.contains("memory") {
        findings.push(PluginCheckFinding::error(
            "plugin_gateway_wasm_export_missing",
            path.clone(),
            format!(
                "gateway Wasm module `{}` must export linear `memory`",
                filter.wasm
            ),
        ));
    }
    if !exports.contains("vibex_alloc") {
        findings.push(PluginCheckFinding::error(
            "plugin_gateway_wasm_export_missing",
            path.clone(),
            format!(
                "gateway Wasm module `{}` must export `vibex_alloc(len: i32) -> i32`",
                filter.wasm
            ),
        ));
    }
    if filter.phases.contains(&PluginGatewayFilterPhase::Request)
        && !exports.contains("vibex_on_request")
    {
        findings.push(PluginCheckFinding::error(
            "plugin_gateway_wasm_export_missing",
            path.clone(),
            format!(
                "gateway Wasm module `{}` declares `request` phase but does not export `vibex_on_request(ptr: i32, len: i32) -> i64`",
                filter.wasm
            ),
        ));
    }
    if filter.phases.contains(&PluginGatewayFilterPhase::Response)
        && !exports.contains("vibex_on_response")
    {
        findings.push(PluginCheckFinding::error(
            "plugin_gateway_wasm_export_missing",
            path,
            format!(
                "gateway Wasm module `{}` declares `response` phase but does not export `vibex_on_response(ptr: i32, len: i32) -> i64`",
                filter.wasm
            ),
        ));
    }
}

pub(crate) fn copy_dir_recursive(src: &Path, dst: &Path) -> VibexResult<()> {
    fs::create_dir_all(dst)
        .map_err(|err| VibexError::storage("plugin_store_copy_failed", err.to_string()))?;
    for entry in fs::read_dir(src)
        .map_err(|err| VibexError::storage("plugin_store_copy_failed", err.to_string()))?
    {
        let entry = entry
            .map_err(|err| VibexError::storage("plugin_store_copy_failed", err.to_string()))?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let meta = fs::symlink_metadata(&from)
            .map_err(|err| VibexError::storage("plugin_store_copy_failed", err.to_string()))?;
        if meta.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else if meta.is_file() {
            fs::copy(&from, &to)
                .map_err(|err| VibexError::storage("plugin_store_copy_failed", err.to_string()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod ui_bundle_tests {
    use super::*;
    use serde_json::json;

    fn make_service_and_plugin() -> (tempfile::TempDir, PluginConfigService, PluginId, PathBuf) {
        let dir = tempfile::Builder::new()
            .prefix("vibex-plugin-bundle-")
            .tempdir_in(
                std::env::var_os("HOME")
                    .map(|h| PathBuf::from(h).join("tmp"))
                    .filter(|p| p.is_dir() || fs::create_dir_all(p).is_ok())
                    .unwrap_or_else(std::env::temp_dir),
            )
            .expect("tempdir");
        let home = dir.path().join("home");
        let db_path = home.join("vibex.db");
        fs::create_dir_all(&home).expect("home");
        let service = PluginConfigService::new(&home, &db_path);

        let plugin_dir = dir.path().join("demo-ui-plugin");
        fs::create_dir_all(plugin_dir.join("ui")).expect("ui dir");
        fs::write(
            plugin_dir.join("ui/bundle.js"),
            "export default function App() { return 'ok'; }\n",
        )
        .expect("bundle.js");
        fs::write(plugin_dir.join("ui/secret.txt"), "not declared\n").expect("secret.txt");
        let manifest = json!({
            "schemaVersion": "vibex-plugin.v1",
            "id": "local.demo-ui",
            "slug": "demo-ui",
            "name": "Demo UI",
            "version": "1.0.0",
            "minVibexVersion": "0.2.0",
            "publisher": "local",
            "license": "MIT",
            "description": "Demo native UI plugin",
            "category": "native_ui",
            "contributes": {
                "views": [{
                    "id": "panel",
                    "title": "Demo Panel",
                    "slot": "right_rail",
                    "entry": "ui/bundle.js"
                }]
            },
            "capabilities": {
                "storage": true
            }
        });
        fs::write(
            plugin_dir.join("vibex-plugin.json"),
            serde_json::to_string_pretty(&manifest).expect("manifest json"),
        )
        .expect("write manifest");

        let installed = service
            .attach_local_plugin(PluginLocalAttachRequest {
                directory: plugin_dir.to_string_lossy().into_owned(),
                created_by_session_id: None,
                approved_permissions: vec!["storage".to_owned()],
            })
            .expect("attach local plugin");
        (dir, service, installed.plugin_id, plugin_dir)
    }

    #[test]
    fn fetch_plugin_ui_bundle_reads_declared_entry_and_hashes_sha256() {
        let (_dir, service, plugin_id, _plugin_dir) = make_service_and_plugin();
        let bundle = service
            .fetch_plugin_ui_bundle(PluginUiBundleRequest {
                plugin_id: plugin_id.clone(),
                version: "1.0.0".to_owned(),
                entry: "ui/bundle.js".to_owned(),
            })
            .expect("fetch bundle");
        assert_eq!(bundle.plugin_id, plugin_id);
        assert_eq!(bundle.version, "1.0.0");
        assert_eq!(
            String::from_utf8(bundle.bytes.clone()).expect("utf8"),
            "export default function App() { return 'ok'; }\n"
        );
        assert_eq!(bundle.sha256, sha256_hex(&bundle.bytes));
    }

    #[test]
    fn fetch_plugin_ui_bundle_rejects_traversal_and_undeclared_entries() {
        let (_dir, service, plugin_id, _plugin_dir) = make_service_and_plugin();

        let err = service
            .fetch_plugin_ui_bundle(PluginUiBundleRequest {
                plugin_id: plugin_id.clone(),
                version: "1.0.0".to_owned(),
                entry: "../escape.js".to_owned(),
            })
            .expect_err("path traversal must fail");
        assert_eq!(err.code, "plugin_manifest_entry_path_invalid");

        let err = service
            .fetch_plugin_ui_bundle(PluginUiBundleRequest {
                plugin_id,
                version: "1.0.0".to_owned(),
                entry: "ui/secret.txt".to_owned(),
            })
            .expect_err("undeclared entry must fail");
        assert_eq!(err.code, "plugin_capability_denied");
    }

    #[test]
    fn touch_plugin_last_used_and_ui_bundle_clear_idle_flag() {
        let (_dir, service, plugin_id, _plugin_dir) = make_service_and_plugin();

        // Simulate a plugin installed 35 days ago with no recent usage.
        let stale_ms = unix_timestamp_ms() - PLUGIN_IDLE_SUGGESTION_MS - 86_400_000;
        {
            let conn = service.open_migrated_db().expect("open db");
            conn.execute(
                "UPDATE plugins SET installed_at_ms = ?1, last_used_at_ms = NULL WHERE plugin_id = ?2",
                rusqlite::params![stale_ms, plugin_id.as_str()],
            )
            .expect("backdate plugin");
        }
        let before = service.list_installed_plugins().expect("list before");
        assert!(
            before.idle_plugin_ids.contains(&plugin_id),
            "backdated unused plugin should appear in idle_plugin_ids"
        );

        // Fetching a UI bundle automatically records usage and clears idle status.
        let _ = service
            .fetch_plugin_ui_bundle(PluginUiBundleRequest {
                plugin_id: plugin_id.clone(),
                version: "1.0.0".to_owned(),
                entry: "ui/bundle.js".to_owned(),
            })
            .expect("fetch bundle");
        let after_bundle = service.list_installed_plugins().expect("list after bundle");
        assert!(
            !after_bundle.idle_plugin_ids.contains(&plugin_id),
            "plugin touched by fetch_plugin_ui_bundle must leave idle_plugin_ids"
        );
        assert!(
            !service.is_last_used_touch_due(&plugin_id),
            "subsequent throttled touch within 30m window should be skipped"
        );
        assert!(
            !service
                .touch_plugin_last_used_throttled(&plugin_id)
                .expect("throttled touch"),
            "throttled touch inside window should be a no-op"
        );

        // Re-enabling a stale disabled plugin also refreshes last_used_at_ms.
        service
            .set_plugin_enabled(PluginSetEnabledRequest {
                plugin_id: plugin_id.clone(),
                enabled: false,
            })
            .expect("disable");
        {
            let conn = service.open_migrated_db().expect("open db");
            conn.execute(
                "UPDATE plugins SET installed_at_ms = ?1, last_used_at_ms = ?1 WHERE plugin_id = ?2",
                rusqlite::params![stale_ms, plugin_id.as_str()],
            )
            .expect("backdate disabled plugin");
        }
        let reenabled = service
            .set_plugin_enabled(PluginSetEnabledRequest {
                plugin_id: plugin_id.clone(),
                enabled: true,
            })
            .expect("re-enable");
        assert!(
            reenabled.last_used_at_ms.unwrap_or(0) > stale_ms,
            "re-enabling a plugin must refresh last_used_at_ms"
        );
        let after_reenable = service
            .list_installed_plugins()
            .expect("list after re-enable");
        assert!(!after_reenable.idle_plugin_ids.contains(&plugin_id));
    }

    #[test]
    fn uninstall_with_purge_settings_removes_plugin_kv_store_file() {
        let (_dir, service, plugin_id, _plugin_dir) = make_service_and_plugin();
        let kv_dir = service.plugins_root().join("kv");
        fs::create_dir_all(&kv_dir).expect("kv dir");
        let kv_path = kv_dir.join(format!("{}.json", plugin_id.as_str()));
        fs::write(&kv_path, r#"{"token":"cached"}"#).expect("write kv");
        assert!(kv_path.is_file());

        service
            .uninstall_plugin(PluginUninstallRequest {
                plugin_id,
                purge_settings: true,
            })
            .expect("uninstall");
        assert!(
            !kv_path.exists(),
            "uninstall with purge_settings must remove plugin KV storage file"
        );
    }

    #[test]
    fn last_used_throttle_cache_prunes_expired_and_bounds_oldest_entries() {
        let mut cache: HashMap<(PathBuf, String), Instant> = HashMap::new();
        let db_path = PathBuf::from("test-throttle.db");
        let base = Instant::now();

        // Populate 63 expired entries and 1 fresh entry (>= prune threshold of 64).
        for idx in 0..63 {
            cache.insert((db_path.clone(), format!("expired-{idx}")), base);
        }
        let fresh_key = (db_path.clone(), "fresh-plugin".to_owned());
        cache.insert(fresh_key.clone(), base + PLUGIN_LAST_USED_THROTTLE);

        let after_expiry = base + PLUGIN_LAST_USED_THROTTLE + Duration::from_secs(1);
        let new_key = (db_path.clone(), "new-plugin".to_owned());
        insert_last_used_throttle_entry(&mut cache, new_key.clone(), after_expiry);

        assert_eq!(
            cache.len(),
            2,
            "expired entries must be pruned once cache reaches 64 entries"
        );
        assert!(cache.contains_key(&fresh_key));
        assert!(cache.contains_key(&new_key));

        // Fill to hard cap (512) with fresh entries having strictly increasing timestamps.
        cache.clear();
        for idx in 0..PLUGIN_LAST_USED_CACHE_MAX_ENTRIES {
            cache.insert(
                (db_path.clone(), format!("active-{idx}")),
                base + Duration::from_millis(idx as u64),
            );
        }
        let overflow_key = (db_path.clone(), "overflow-plugin".to_owned());
        let insert_time = base + Duration::from_secs(10);
        insert_last_used_throttle_entry(&mut cache, overflow_key.clone(), insert_time);

        assert_eq!(
            cache.len(),
            PLUGIN_LAST_USED_CACHE_MAX_ENTRIES,
            "cache must remain bounded at 512 entries"
        );
        assert!(
            !cache.contains_key(&(db_path.clone(), "active-0".to_owned())),
            "oldest entry must be evicted when at 512 cap"
        );
        assert!(cache.contains_key(&(db_path.clone(), "active-1".to_owned())));
        assert!(cache.contains_key(&overflow_key));

        // Updating an existing key at cap should refresh it without evicting another entry.
        insert_last_used_throttle_entry(
            &mut cache,
            (db_path.clone(), "active-1".to_owned()),
            insert_time + Duration::from_secs(1),
        );
        assert_eq!(cache.len(), PLUGIN_LAST_USED_CACHE_MAX_ENTRIES);
        assert!(cache.contains_key(&(db_path.clone(), "active-2".to_owned())));
    }

    #[test]
    fn uninstall_plugin_clears_last_used_throttle_cache_for_reinstall() {
        let (_dir, service, plugin_id, plugin_dir) = make_service_and_plugin();

        assert!(
            service
                .touch_plugin_last_used_throttled(&plugin_id)
                .expect("first throttled touch"),
            "initial touch must record usage"
        );
        assert!(!service.is_last_used_touch_due(&plugin_id));
        assert!(
            !service
                .touch_plugin_last_used_throttled(&plugin_id)
                .expect("second throttled touch"),
            "second touch within throttle window should be skipped"
        );

        service
            .uninstall_plugin(PluginUninstallRequest {
                plugin_id: plugin_id.clone(),
                purge_settings: false,
            })
            .expect("uninstall");
        assert!(
            service.is_last_used_touch_due(&plugin_id),
            "uninstall_plugin must evict the plugin from last_used_throttle_cache"
        );

        // Reinstalling the same plugin ID must immediately allow fresh usage recording.
        let reinstalled = service
            .attach_local_plugin(PluginLocalAttachRequest {
                directory: plugin_dir.to_string_lossy().into_owned(),
                created_by_session_id: None,
                approved_permissions: vec!["storage".to_owned()],
            })
            .expect("re-attach local plugin");
        assert_eq!(reinstalled.plugin_id, plugin_id);
        assert!(
            service
                .touch_plugin_last_used_throttled(&plugin_id)
                .expect("post-reinstall throttled touch"),
            "reinstalled plugin must immediately record fresh last_used usage"
        );
    }

    fn home_tmp_dir(prefix: &str) -> tempfile::TempDir {
        let base = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("tmp"))
            .filter(|p| p.is_dir() || fs::create_dir_all(p).is_ok())
            .unwrap_or_else(std::env::temp_dir);
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(base)
            .expect("tempdir")
    }

    fn build_valid_theme_json(slug: &str) -> String {
        json!({
            "schemaVersion": THEME_FILE_SCHEMA_VERSION,
            "themes": [{
                "slug": slug,
                "name": "Test Theme",
                "mode": "dark",
                "colors": {
                    "background": "#111827",
                    "foreground": "#f9fafb",
                    "primary": "#38bdf8",
                    "primary_foreground": "#0f172a",
                    "secondary": "#1f2937",
                    "secondary_foreground": "#f3f4f6",
                    "muted": "#374151",
                    "muted_foreground": "#d1d5db",
                    "accent": "#2563eb",
                    "accent_foreground": "#ffffff",
                    "border": "#4b5563",
                    "card": "#1f2937",
                    "card_foreground": "#f9fafb",
                    "destructive": "#ef4444",
                    "destructive_foreground": "#ffffff"
                }
            }]
        })
        .to_string()
    }

    #[test]
    fn extract_targz_and_zip_reject_bombs_directory_floods_and_duplicate_entries() {
        use flate2::Compression;
        use flate2::write::GzEncoder;

        // 1. Trailing zero-padding gzip bomb after valid tar EOF blocks is rejected.
        {
            let mut tar_bytes = Vec::new();
            {
                let mut builder = tar::Builder::new(&mut tar_bytes);
                let data = b"hello";
                let mut header = tar::Header::new_gnu();
                header.set_size(data.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                builder
                    .append_data(&mut header, "README.md", &data[..])
                    .expect("append file");
                builder.finish().expect("finish tar");
            }
            let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
            encoder.write_all(&tar_bytes).expect("write tar");
            // Append 128 KiB of trailing zeros beyond tar EOF; test with 32 KiB stream cap.
            encoder
                .write_all(&vec![0u8; 128 * 1024])
                .expect("write trailing zeros");
            let gz_bytes = encoder.finish().expect("finish gz");

            let out = home_tmp_dir("vibex-targz-bomb-");
            let err = extract_targz_safely_with_limits(
                &gz_bytes,
                out.path(),
                32 * 1024,
                MAX_PLUGIN_ARCHIVE_SCAN_ENTRIES,
            )
            .expect_err("trailing zero-padding gzip bomb must fail");
            assert_eq!(err.code, "plugin_archive_unsafe");
        }

        // 2. Directory-flood tar.gz exceeding MAX_PLUGIN_ARCHIVE_SCAN_ENTRIES is rejected.
        {
            let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
            {
                let mut builder = tar::Builder::new(&mut encoder);
                for idx in 0..=MAX_PLUGIN_ARCHIVE_SCAN_ENTRIES {
                    let mut header = tar::Header::new_gnu();
                    header.set_entry_type(tar::EntryType::Directory);
                    header.set_size(0);
                    header.set_mode(0o755);
                    header.set_cksum();
                    builder
                        .append_data(&mut header, format!("d{idx:04}/"), std::io::empty())
                        .expect("append dir");
                }
                builder.finish().expect("finish tar");
            }
            let gz_bytes = encoder.finish().expect("finish gz");
            let out = home_tmp_dir("vibex-targz-dirflood-");
            let err = extract_targz_safely(&gz_bytes, out.path())
                .expect_err("directory-flood tar.gz must fail");
            assert_eq!(err.code, "plugin_archive_unsafe");
        }

        // 3. Duplicate entries in tar.gz are rejected by create_new(true).
        {
            let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
            {
                let mut builder = tar::Builder::new(&mut encoder);
                for payload in [b"first".as_slice(), b"second".as_slice()] {
                    let mut header = tar::Header::new_gnu();
                    header.set_size(payload.len() as u64);
                    header.set_mode(0o644);
                    header.set_cksum();
                    builder
                        .append_data(&mut header, "dup.txt", payload)
                        .expect("append dup");
                }
                builder.finish().expect("finish tar");
            }
            let gz_bytes = encoder.finish().expect("finish gz");
            let out = home_tmp_dir("vibex-targz-dup-");
            let err = extract_targz_safely(&gz_bytes, out.path())
                .expect_err("duplicate tar.gz entry must fail");
            assert_eq!(err.code, "plugin_archive_unsafe");
        }

        // 4. Duplicate entries in ZIP (plus pre-existing symlink) are rejected by create_new(true).
        {
            let mut cursor = Cursor::new(Vec::new());
            {
                let mut zip = zip::ZipWriter::new(&mut cursor);
                let opts = zip::write::SimpleFileOptions::default();
                zip.start_file("a.txt", opts).expect("start 1");
                zip.write_all(b"first").expect("write 1");
                zip.start_file("b.txt", opts).expect("start 2");
                zip.write_all(b"second").expect("write 2");
                zip.finish().expect("finish zip");
            }
            // Rewrite the second entry's filename ("b.txt" -> "a.txt") in both local and central
            // directory headers to construct a valid ZIP with duplicate filenames.
            let mut zip_bytes = cursor.into_inner();
            let mut patched = 0usize;
            for i in 0..zip_bytes.len().saturating_sub(5) {
                if &zip_bytes[i..i + 5] == b"b.txt" {
                    zip_bytes[i..i + 5].copy_from_slice(b"a.txt");
                    patched += 1;
                }
            }
            assert_eq!(patched, 2, "expected local + central headers for b.txt");
            let out = home_tmp_dir("vibex-zip-dup-");
            let err = extract_zip_safely(&zip_bytes, out.path())
                .expect_err("duplicate zip entry must fail");
            assert_eq!(err.code, "plugin_archive_unsafe");

            #[cfg(unix)]
            {
                let mut single_cursor = Cursor::new(Vec::new());
                {
                    let mut zip = zip::ZipWriter::new(&mut single_cursor);
                    let opts = zip::write::SimpleFileOptions::default();
                    zip.start_file("entry.txt", opts).expect("start");
                    zip.write_all(b"overwrite").expect("write");
                    zip.finish().expect("finish");
                }
                let out_sym = home_tmp_dir("vibex-zip-sym-");
                let victim = out_sym.path().join("victim.txt");
                fs::write(&victim, "untouched").expect("victim");
                std::os::unix::fs::symlink(&victim, out_sym.path().join("entry.txt"))
                    .expect("symlink");
                let err = extract_zip_safely(&single_cursor.into_inner(), out_sym.path())
                    .expect_err("pre-existing symlink at extract target must fail");
                assert_eq!(err.code, "plugin_archive_unsafe");
                assert_eq!(
                    fs::read_to_string(&victim).expect("read victim"),
                    "untouched"
                );
            }
        }
    }

    #[test]
    fn confined_readers_reject_symlinks_oversized_files_and_fifos() {
        let dir = home_tmp_dir("vibex-plugin-confined-");
        let home = dir.path().join("home");
        let db_path = home.join("vibex.db");
        fs::create_dir_all(&home).expect("home");
        let service = PluginConfigService::new(&home, &db_path);

        let outside = dir.path().join("outside");
        fs::create_dir_all(&outside).expect("outside");
        fs::write(outside.join("secret.md"), "TOP_SECRET_HOST_CONTENT").expect("secret");
        let outside_theme = build_valid_theme_json("stolen-theme");
        fs::write(outside.join("stolen.json"), &outside_theme).expect("outside theme");
        fs::write(
            outside.join("icon.svg"),
            "<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>",
        )
        .expect("outside svg");

        // 1. sync_plugin_layer1_resources refuses symlinked skill/prompt files, symlinked subdirs,
        //    oversized files (> 1 MiB), and FIFOs without blocking.
        {
            let plugin_dir = dir.path().join("layer1-plugin");
            fs::create_dir_all(plugin_dir.join("skills")).expect("skills");
            fs::create_dir_all(plugin_dir.join("prompts")).expect("prompts");
            fs::write(plugin_dir.join("skills/ok.md"), "safe skill body").expect("ok skill");
            let big = fs::File::create(plugin_dir.join("skills/big.md")).expect("create big skill");
            big.set_len((MAX_PLUGIN_LAYER1_TEXT_BYTES + 1) as u64)
                .expect("set_len big skill");

            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut skill_paths = vec!["skills/ok.md".to_owned(), "skills/big.md".to_owned()];
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut prompt_paths: Vec<String> = Vec::new();

            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(
                    outside.join("secret.md"),
                    plugin_dir.join("skills/link.md"),
                )
                .expect("symlink skill file");
                std::os::unix::fs::symlink(&outside, plugin_dir.join("prompts/escape"))
                    .expect("symlink prompt subdir");
                let fifo = plugin_dir.join("prompts/trap.md");
                let status = std::process::Command::new("mkfifo")
                    .arg(&fifo)
                    .status()
                    .expect("mkfifo");
                assert!(status.success());

                skill_paths.push("skills/link.md".to_owned());
                prompt_paths.push("prompts/escape/secret.md".to_owned());
                prompt_paths.push("prompts/trap.md".to_owned());
            }

            let manifest: PluginManifest = serde_json::from_value(json!({
                "schemaVersion": "vibex-plugin.v1",
                "id": "local.layer1-guard",
                "slug": "layer1-guard",
                "name": "Layer1 Guard",
                "version": "1.0.0",
                "minVibexVersion": "0.2.0",
                "publisher": "local",
                "license": "MIT",
                "description": "Layer1 confinement test",
                "category": "productivity",
                "contributes": {
                    "skills": skill_paths,
                    "prompts": prompt_paths
                },
                "capabilities": {}
            }))
            .expect("manifest");
            let installed = InstalledPlugin {
                plugin_id: manifest.id.clone(),
                slug: manifest.slug.clone(),
                display_name: manifest.name.clone(),
                source_kind: PluginSourceKind::LocalDirectory,
                trust_tier: PluginTrustTier::LocalDev,
                category: manifest.category,
                lifecycle_state: PluginLifecycleState::Enabled,
                installed_version: manifest.version.clone(),
                pinned_version: None,
                auto_update_policy: PluginAutoUpdatePolicy::Manual,
                expose_tools_to_agents: false,
                idle_keep_forever: false,
                source_uri: None,
                created_by_session_id: None,
                active_content_sha256: "0".repeat(64),
                manifest,
                last_used_at_ms: None,
                last_error_code: None,
                last_error_message: None,
                installed_at_ms: 1,
                updated_at_ms: 1,
            };

            let conn = service.open_migrated_db().expect("db");
            sync_plugin_layer1_resources(&conn, &installed, Some(&plugin_dir))
                .expect("sync layer1");

            let skills = SkillRepository::list(&conn).expect("list skills");
            let ok_skill = skills
                .iter()
                .find(|s| s.tags.iter().any(|t| t.ends_with(":skills/ok.md")))
                .expect("ok skill synced");
            assert_eq!(ok_skill.body.as_deref(), Some("safe skill body"));

            let big_skill = skills
                .iter()
                .find(|s| s.tags.iter().any(|t| t.ends_with(":skills/big.md")))
                .expect("big skill entry");
            assert_eq!(
                big_skill.body.as_deref(),
                Some(""),
                "oversized skill must not be ingested"
            );

            for s in &skills {
                assert!(
                    !s.body
                        .as_deref()
                        .unwrap_or_default()
                        .contains("TOP_SECRET_HOST_CONTENT"),
                    "symlinked host file must never be ingested into SQLite skills"
                );
            }
            for p in PromptRepository::list(&conn).expect("list prompts") {
                assert!(
                    !p.body.contains("TOP_SECRET_HOST_CONTENT"),
                    "symlinked subdir file must never be ingested into SQLite prompts"
                );
            }
        }

        // 2. resolve_theme_preview_from_dir refuses symlinked theme files, symlinked subdirs,
        //    oversized files (> 2 MiB), and FIFOs.
        {
            let theme_dir = dir.path().join("theme-preview-guard");
            fs::create_dir_all(theme_dir.join("themes")).expect("themes");
            let big =
                fs::File::create(theme_dir.join("themes/big.json")).expect("create big theme");
            big.set_len((MAX_PLUGIN_THEME_BYTES + 1) as u64)
                .expect("set_len big theme");

            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut contributions = vec![PluginThemeContribution {
                path: "themes/big.json".to_owned(),
                wallpaper: None,
                icon_overrides: BTreeMap::new(),
                decorations: Vec::new(),
                effects: None,
            }];

            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(
                    outside.join("stolen.json"),
                    theme_dir.join("themes/link.json"),
                )
                .expect("symlink theme file");
                std::os::unix::fs::symlink(&outside, theme_dir.join("escape"))
                    .expect("symlink theme subdir");
                let fifo = theme_dir.join("themes/trap.json");
                let status = std::process::Command::new("mkfifo")
                    .arg(&fifo)
                    .status()
                    .expect("mkfifo");
                assert!(status.success());

                for path in ["themes/link.json", "escape/stolen.json", "themes/trap.json"] {
                    contributions.push(PluginThemeContribution {
                        path: path.to_owned(),
                        wallpaper: None,
                        icon_overrides: BTreeMap::new(),
                        decorations: Vec::new(),
                        effects: None,
                    });
                }
            }

            let preview = resolve_theme_preview_from_dir(
                &PluginId::parse("local.theme-guard").expect("plugin id"),
                "theme-guard",
                &contributions,
                &theme_dir,
                "stolen-theme",
            )
            .expect("resolve preview");
            assert!(
                preview.is_none(),
                "symlinked, oversized, and FIFO themes must all be ignored"
            );
        }

        // 3. check_local_plugin refuses oversized/symlinked manifest, oversized/symlinked
        //    theme/SVG subdirs, and FIFOs without blocking.
        {
            let big_manifest_dir = dir.path().join("big-manifest");
            fs::create_dir_all(&big_manifest_dir).expect("dir");
            let big = fs::File::create(big_manifest_dir.join("vibex-plugin.json"))
                .expect("create big manifest");
            big.set_len((MAX_PLUGIN_MANIFEST_BYTES + 1) as u64)
                .expect("set_len big manifest");
            let report = service
                .check_local_plugin(&big_manifest_dir)
                .expect("check oversized manifest");
            assert!(!report.valid);
            assert!(
                report
                    .findings
                    .iter()
                    .any(|f| f.code == "plugin_archive_unsafe"),
                "oversized manifest must produce plugin_archive_unsafe finding"
            );

            // hash_directory_deterministic rejects oversized regular files (> PLUGIN_MAX_SINGLE_FILE_BYTES).
            let oversized_hash_dir = dir.path().join("hash-oversized");
            fs::create_dir_all(&oversized_hash_dir).expect("dir");
            let big_file = fs::File::create(oversized_hash_dir.join("huge.bin")).expect("huge");
            big_file
                .set_len(PLUGIN_MAX_SINGLE_FILE_BYTES + 1)
                .expect("set_len huge");
            let err = hash_directory_deterministic(&oversized_hash_dir)
                .expect_err("hash_directory_deterministic must reject oversized file");
            assert_eq!(err.code, "plugin_archive_unsafe");
        }

        #[cfg(unix)]
        {
            // 3a. Symlinked vibex-plugin.json
            let sym_manifest_dir = dir.path().join("sym-manifest");
            fs::create_dir_all(&sym_manifest_dir).expect("dir");
            fs::write(outside.join("manifest.json"), "{}").expect("outside manifest");
            std::os::unix::fs::symlink(
                outside.join("manifest.json"),
                sym_manifest_dir.join("vibex-plugin.json"),
            )
            .expect("symlink manifest");
            let report = service
                .check_local_plugin(&sym_manifest_dir)
                .expect("check symlink manifest");
            assert!(!report.valid);
            assert!(
                report
                    .findings
                    .iter()
                    .any(|f| f.code == "plugin_archive_unsafe"),
                "symlinked manifest must produce plugin_archive_unsafe finding"
            );

            // 3b. Symlinked theme/SVG directory & FIFO inside plugin directory
            let bad_theme_dir = dir.path().join("bad-theme-plugin");
            fs::create_dir_all(&bad_theme_dir).expect("dir");
            std::os::unix::fs::symlink(&outside, bad_theme_dir.join("linked")).expect("symlink");
            let fifo = bad_theme_dir.join("pipe.svg");
            let status = std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .expect("mkfifo");
            assert!(status.success());
            let manifest = json!({
                "schemaVersion": "vibex-plugin.v1",
                "id": "local.bad-theme",
                "slug": "bad-theme",
                "name": "Bad Theme",
                "version": "1.0.0",
                "minVibexVersion": "0.2.0",
                "publisher": "local",
                "license": "MIT",
                "description": "Bad theme test",
                "category": "theme",
                "contributes": {
                    "themes": [{
                        "path": "linked/stolen.json",
                        "iconOverrides": {
                            "send": "pipe.svg"
                        }
                    }]
                },
                "capabilities": {}
            });
            fs::write(
                bad_theme_dir.join("vibex-plugin.json"),
                serde_json::to_string_pretty(&manifest).unwrap(),
            )
            .expect("write manifest");
            let report = service
                .check_local_plugin(&bad_theme_dir)
                .expect("check bad theme");
            assert!(!report.valid);
            assert!(
                report
                    .findings
                    .iter()
                    .any(|f| f.code == "plugin_archive_unsafe"),
                "symlinked subdir and FIFO must be flagged plugin_archive_unsafe"
            );

            // 3c. hash_directory_deterministic rejects FIFOs directly without blocking.
            let fifo_only_dir = dir.path().join("hash-fifo-only");
            fs::create_dir_all(&fifo_only_dir).expect("dir");
            fs::write(fifo_only_dir.join("ok.txt"), "hello").expect("ok");
            let fifo_only = fifo_only_dir.join("trap.fifo");
            let status = std::process::Command::new("mkfifo")
                .arg(&fifo_only)
                .status()
                .expect("mkfifo");
            assert!(status.success());
            let err = hash_directory_deterministic(&fifo_only_dir)
                .expect_err("hash_directory_deterministic must reject FIFO");
            assert_eq!(err.code, "plugin_archive_unsafe");
        }

        // 4. read_bounded_file_string truncates cleanly on UTF-8 boundary and rejects FIFOs/symlinks.
        {
            let readme_path = dir.path().join("README.md");
            // Fill up to MAX_README_BYTES - 1 ASCII bytes, then append a 3-byte UTF-8 char '中'.
            let mut content = vec![b'a'; MAX_README_BYTES - 1];
            content.extend_from_slice("中end".as_bytes());
            fs::write(&readme_path, &content).expect("write readme");
            let loaded = read_bounded_file_string(&readme_path).expect("read bounded readme");
            assert_eq!(loaded.len(), MAX_README_BYTES - 1);
            assert!(
                !loaded.contains('\u{FFFD}'),
                "UTF-8 boundary truncation must not emit replacement char"
            );

            #[cfg(unix)]
            {
                let sym = dir.path().join("README.link.md");
                std::os::unix::fs::symlink(&readme_path, &sym).expect("symlink readme");
                assert!(read_bounded_file_string(&sym).is_none());

                let fifo = dir.path().join("README.fifo.md");
                let status = std::process::Command::new("mkfifo")
                    .arg(&fifo)
                    .status()
                    .expect("mkfifo");
                assert!(status.success());
                assert!(read_bounded_file_string(&fifo).is_none());
            }
        }
    }

    #[test]
    fn authority_plugin_kv_and_proxy_http_enforce_capabilities() {
        let base = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("tmp"))
            .filter(|p| p.is_dir() || fs::create_dir_all(p).is_ok())
            .unwrap_or_else(std::env::temp_dir);
        let dir = tempfile::Builder::new()
            .prefix("vibex-plugin-kv-")
            .tempdir_in(base)
            .expect("tempdir");
        let home = dir.path().join("home");
        fs::create_dir_all(&home).expect("home");
        let db_path = home.join("vibex.db");
        let svc = PluginConfigService::new(&home, &db_path);

        let scaffold = svc
            .scaffold_plugin(vibex_core::PluginScaffoldRequest {
                template: vibex_core::PluginStarterTemplate::NativeUi,
                slug: "kv-proxy-test".to_owned(),
                name: "KV Proxy Test".to_owned(),
                publisher: Some("local".to_owned()),
                description: None,
                target_parent_dir: Some(dir.path().to_string_lossy().into_owned()),
            })
            .expect("scaffold");
        let attached = svc
            .attach_local_plugin(PluginLocalAttachRequest {
                directory: scaffold.directory,
                created_by_session_id: None,
                approved_permissions: vec!["storage".to_owned()],
            })
            .expect("attach");
        let pid = attached.plugin_id;

        // KV round-trip works when `storage` is granted.
        assert_eq!(
            svc.plugin_kv_get(PluginKvGetRequest {
                plugin_id: pid.clone(),
                key: "missing".to_owned(),
            })
            .unwrap(),
            Value::Null
        );
        svc.plugin_kv_set(PluginKvSetRequest {
            plugin_id: pid.clone(),
            key: "prefs.theme".to_owned(),
            value: serde_json::json!({ "compact": true }),
        })
        .unwrap();
        assert_eq!(
            svc.plugin_kv_get(PluginKvGetRequest {
                plugin_id: pid.clone(),
                key: "prefs.theme".to_owned(),
            })
            .unwrap(),
            serde_json::json!({ "compact": true })
        );
        assert_eq!(
            svc.plugin_kv_list(PluginKvListRequest {
                plugin_id: pid.clone(),
                prefix: Some("prefs.".to_owned()),
            })
            .unwrap()
            .keys,
            vec!["prefs.theme".to_owned()]
        );
        assert!(
            svc.plugin_kv_delete(PluginKvDeleteRequest {
                plugin_id: pid.clone(),
                key: "prefs.theme".to_owned(),
            })
            .unwrap()
        );

        // HTTP proxy denies ungranted hosts cleanly on authority.
        let denied = svc
            .proxy_plugin_http_request(PluginProxyHttpRequest {
                plugin_id: pid.clone(),
                url: "https://api.github.com/user".to_owned(),
                method: Some("GET".to_owned()),
                headers: BTreeMap::new(),
                body: None,
                timeout_ms: None,
            })
            .expect_err("ungranted host must be rejected");
        assert_eq!(denied.code, "plugin_network_denied");

        // Revoking `storage` fails KV closed immediately.
        svc.set_plugin_permissions(PluginPermissionsUpdateRequest {
            plugin_id: pid.clone(),
            grants: BTreeMap::from([("storage".to_owned(), false)]),
        })
        .unwrap();
        let err = svc
            .plugin_kv_get(PluginKvGetRequest {
                plugin_id: pid,
                key: "prefs.theme".to_owned(),
            })
            .expect_err("revoked storage must fail closed");
        assert_eq!(err.code, "plugin_capability_denied");
    }

    #[test]
    fn stage_archive_bytes_verifies_per_file_checksums_and_rejects_tampering() {
        use zip::write::SimpleFileOptions;

        let base = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("tmp"))
            .filter(|p| p.is_dir() || fs::create_dir_all(p).is_ok())
            .unwrap_or_else(std::env::temp_dir);
        let dir = tempfile::Builder::new()
            .prefix("vibex-plugin-checksums-")
            .tempdir_in(base)
            .expect("tempdir");
        let home = dir.path().join("home");
        fs::create_dir_all(&home).expect("home");
        let db_path = home.join("vibex.db");
        let svc = PluginConfigService::new(&home, &db_path);

        let scaffold = svc
            .scaffold_plugin(vibex_core::PluginScaffoldRequest {
                template: vibex_core::PluginStarterTemplate::Theme,
                slug: "checksum-theme".to_owned(),
                name: "Checksum Theme".to_owned(),
                publisher: Some("acme".to_owned()),
                description: None,
                target_parent_dir: Some(dir.path().to_string_lossy().into_owned()),
            })
            .expect("scaffold");

        // 1. Valid archive produced by `build_deterministic_vbxpkg` embeds
        //    CHECKSUMS.sha256 and passes staging cleanly.
        let packed = crate::plugin_publish::build_deterministic_vbxpkg(
            Path::new(&scaffold.directory),
            &scaffold.manifest,
        )
        .expect("pack archive");
        let staged = svc
            .stage_archive_bytes(&packed.bytes, Some(&packed.sha256))
            .expect("valid archive with CHECKSUMS.sha256 must stage");
        assert_eq!(staged.manifest.slug, "checksum-theme");
        drop(staged);

        // Helper to clone a zip archive with one entry mutated or added.
        let repack_with = |override_name: &str, override_bytes: &[u8]| -> Vec<u8> {
            let mut reader = zip::ZipArchive::new(Cursor::new(&packed.bytes)).expect("open zip");
            let mut out = Cursor::new(Vec::new());
            {
                let mut writer = zip::ZipWriter::new(&mut out);
                let opts = SimpleFileOptions::default();
                let mut replaced = false;
                for idx in 0..reader.len() {
                    let mut entry = reader.by_index(idx).expect("entry");
                    let name = entry.name().expect("entry name").into_owned();
                    let mut buf = Vec::new();
                    entry.read_to_end(&mut buf).expect("read entry");
                    writer.start_file(&name, opts).expect("start");
                    if name == override_name {
                        writer.write_all(override_bytes).expect("write override");
                        replaced = true;
                    } else {
                        writer.write_all(&buf).expect("write");
                    }
                }
                if !replaced {
                    writer.start_file(override_name, opts).expect("start extra");
                    writer.write_all(override_bytes).expect("write extra");
                }
                writer.finish().expect("finish");
            }
            out.into_inner()
        };

        // 2. Tampering with README.md after CHECKSUMS.sha256 generation fails.
        let tampered_readme = repack_with("README.md", b"# Tampered\n");
        let err = match svc.stage_archive_bytes(&tampered_readme, None) {
            Ok(_) => panic!("tampered file must be rejected"),
            Err(err) => err,
        };
        assert_eq!(err.code, "plugin_integrity_failed");

        // 3. Smuggling an unlisted file not in CHECKSUMS.sha256 fails.
        let smuggled = repack_with("evil.txt", b"unlisted payload");
        let err = match svc.stage_archive_bytes(&smuggled, None) {
            Ok(_) => panic!("unlisted file must be rejected"),
            Err(err) => err,
        };
        assert_eq!(err.code, "plugin_integrity_failed");
    }

    #[test]
    fn call_plugin_own_mcp_tool_executes_local_http_mcp_and_blocks_undeclared_server() {
        use std::io::BufRead as _;
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock mcp server");
        let addr = listener.local_addr().expect("local addr");
        let server_thread = std::thread::spawn(move || {
            for _ in 0..3 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                let mut content_len = 0usize;
                let mut auth_header = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    let lower = line.to_ascii_lowercase();
                    if let Some(val) = lower.strip_prefix("content-length:") {
                        content_len = val.trim().parse().unwrap_or(0);
                    }
                    if lower.starts_with("authorization:") {
                        auth_header = line
                            .split_once(':')
                            .map(|(_, v)| v.trim().to_owned())
                            .unwrap_or_default();
                    }
                }
                let mut body = vec![0u8; content_len];
                let _ = reader.read_exact(&mut body);
                let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let method = req.get("method").and_then(Value::as_str).unwrap_or("");
                let resp_json = match method {
                    "initialize" => json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "result": { "protocolVersion": "2025-03-26", "capabilities": {} }
                    })
                    .to_string(),
                    "tools/call" => {
                        let name = req
                            .pointer("/params/name")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let msg = req
                            .pointer("/params/arguments/msg")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        json!({
                            "jsonrpc": "2.0",
                            "id": 2,
                            "result": {
                                "content": [{
                                    "type": "text",
                                    "text": format!("{name}:{msg}:{auth_header}")
                                }]
                            }
                        })
                        .to_string()
                    }
                    _ => json!({ "jsonrpc": "2.0", "result": {} }).to_string(),
                };
                let http_resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_json.len(),
                    resp_json
                );
                let _ = stream.write_all(http_resp.as_bytes());
                let _ = stream.flush();
            }
        });

        // 1. Direct HTTP MCP transport verification (initialize -> initialized -> tools/call).
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::AUTHORIZATION,
            reqwest::header::HeaderValue::from_static("Bearer tok-42"),
        );
        let http_result = call_mcp_http_tool(
            &format!("http://{addr}/mcp"),
            headers,
            "ping",
            json!({ "msg": "hello" }),
            Duration::from_secs(5),
            1024 * 1024,
        )
        .expect("call_mcp_http_tool");
        assert_eq!(
            http_result
                .pointer("/content/0/text")
                .and_then(Value::as_str),
            Some("ping:hello:Bearer tok-42")
        );
        let _ = server_thread.join();

        // 2. End-to-end `call_plugin_own_mcp_tool` via declared stdio MCP server + undeclared guard.
        let base = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("tmp"))
            .filter(|p| p.is_dir() || fs::create_dir_all(p).is_ok())
            .unwrap_or_else(std::env::temp_dir);
        let dir = tempfile::Builder::new()
            .prefix("vibex-plugin-mcp-call-")
            .tempdir_in(base)
            .expect("tempdir");
        let home = dir.path().join("home");
        fs::create_dir_all(&home).expect("home");
        let db_path = home.join("vibex.db");
        let svc = PluginConfigService::new(&home, &db_path);

        let plugin_dir = dir.path().join("own-mcp-plugin");
        fs::create_dir_all(&plugin_dir).expect("plugin dir");
        fs::write(plugin_dir.join("README.md"), "# Own MCP\n").expect("readme");

        #[cfg(unix)]
        let (cmd, args) = (
            "sh",
            vec![
                "-c",
                r#"read line1; printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26","capabilities":{}}}\n'; read line2; read line3; printf '{"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"stdio-ok:%s"}]}}\n' "$DEMO_TOKEN""#,
            ],
        );
        #[cfg(not(unix))]
        let (cmd, args) = ("cmd", vec!["/C", "echo ok"]);

        fs::write(
            plugin_dir.join("vibex-plugin.json"),
            serde_json::to_string_pretty(&json!({
                "schemaVersion": "vibex-plugin.v1",
                "id": "local.own-mcp",
                "slug": "own-mcp",
                "name": "Own MCP",
                "version": "1.0.0",
                "minVibexVersion": "0.2.0",
                "publisher": "local",
                "license": "MIT",
                "description": "Plugin with its own MCP server",
                "category": "mcp_bundle",
                "contributes": {
                    "mcpServers": [{
                        "id": "runner",
                        "displayName": "Runner MCP",
                        "transport": "stdio",
                        "command": cmd,
                        "args": args,
                        "env": {
                            "DEMO_TOKEN": "${setting:api_token_demo}"
                        }
                    }],
                    "settingsSchema": {
                        "type": "object",
                        "properties": {
                            "api_token_demo": { "type": "string" }
                        }
                    }
                },
                "capabilities": {}
            }))
            .expect("manifest"),
        )
        .expect("write manifest");

        let attached = svc
            .attach_local_plugin(PluginLocalAttachRequest {
                directory: plugin_dir.to_string_lossy().into_owned(),
                created_by_session_id: None,
                approved_permissions: Vec::new(),
            })
            .expect("attach plugin");
        let pid = attached.plugin_id;
        svc.set_plugin_settings(PluginSettingsUpdateRequest {
            plugin_id: pid.clone(),
            values: BTreeMap::from([("api_token_demo".to_owned(), json!("tok-42"))]),
        })
        .expect("set setting");

        // Undeclared server ID must be refused.
        let denied = svc
            .call_plugin_own_mcp_tool(PluginCallOwnMcpToolRequest {
                plugin_id: pid.clone(),
                server_id: Some("other-server".to_owned()),
                tool_name: "ping".to_owned(),
                arguments: json!({}),
            })
            .expect_err("undeclared MCP server must be denied");
        assert_eq!(denied.code, "plugin_mcp_server_not_found");

        #[cfg(unix)]
        {
            let result = svc
                .call_plugin_own_mcp_tool(PluginCallOwnMcpToolRequest {
                    plugin_id: pid,
                    server_id: None,
                    tool_name: "ping".to_owned(),
                    arguments: json!({ "msg": "hello" }),
                })
                .expect("call own stdio MCP tool");
            assert_eq!(
                result.pointer("/content/0/text").and_then(Value::as_str),
                Some("stdio-ok:tok-42")
            );
        }
    }

    #[test]
    fn layer1_mcp_sync_never_persists_plaintext_secrets_and_compat_reconcile_preserves_settings() {
        let dir = tempfile::tempdir().expect("compat tempdir");
        let home = dir.path().join("home");
        fs::create_dir_all(&home).expect("home");
        let db_path = home.join("vibex.db");
        let svc = PluginConfigService::new(&home, &db_path);

        let plugin_dir = dir.path().join("saas-connector");
        fs::create_dir_all(plugin_dir.join("ui")).expect("ui");
        fs::write(plugin_dir.join("README.md"), "# Connector\n").expect("readme");
        fs::write(
            plugin_dir.join("ui/bundle.js"),
            r#"import { host } from "nsh";
export default function App() {
  host.call("vibex.storage.kv.get", { key: "k" });
}"#,
        )
        .expect("bundle.js");
        fs::write(
            plugin_dir.join("vibex-plugin.json"),
            serde_json::to_string_pretty(&json!({
                "schemaVersion": "vibex-plugin.v1",
                "id": "acme.saas-connector",
                "slug": "saas-connector",
                "name": "SaaS Connector",
                "version": "1.0.0",
                "minVibexVersion": "0.2.0",
                "nshRuntimeVersion": "0.11.0",
                "publisher": "acme",
                "license": "MIT",
                "description": "Connector test",
                "category": "development",
                "contributes": {
                    "views": [{
                        "id": "panel",
                        "title": "Panel",
                        "slot": "right_rail",
                        "entry": "ui/bundle.js"
                    }],
                    "mcpServers": [{
                        "id": "remote",
                        "displayName": "SaaS MCP",
                        "transport": "http",
                        "url": "https://api.example.com/mcp",
                        "headers": {
                            "Authorization": "Bearer ${secret:api_key}",
                            "X-Tenant": "${setting:tenant}"
                        },
                        "exposeToAgentsByDefault": true
                    }],
                    "settingsSchema": {
                        "type": "object",
                        "properties": {
                            "tenant": { "type": "string" },
                            "api_key": { "type": "string", "format": "secret" }
                        }
                    }
                },
                "capabilities": {}
            }))
            .expect("manifest json"),
        )
        .expect("write manifest");

        // P1-1: Static JS checker warns that `vibex.storage.kv.get` lacks `storage` capability.
        let check = svc.check_local_plugin(&plugin_dir).expect("check");
        assert!(check.valid);
        assert!(
            check
                .findings
                .iter()
                .any(|f| f.code == "plugin_js_undeclared_capability"),
            "expected undeclared capability warning, got {:?}",
            check.findings
        );

        let attached = svc
            .attach_local_plugin(PluginLocalAttachRequest {
                directory: plugin_dir.to_string_lossy().into_owned(),
                created_by_session_id: None,
                approved_permissions: Vec::new(),
            })
            .expect("attach");
        let pid = attached.plugin_id;

        svc.set_plugin_settings(PluginSettingsUpdateRequest {
            plugin_id: pid.clone(),
            values: BTreeMap::from([("tenant".to_owned(), json!("acme-corp"))]),
        })
        .expect("set tenant");
        svc.set_plugin_secret(PluginSecretSetRequest {
            plugin_id: pid.clone(),
            setting_key: "api_key".to_owned(),
            plaintext_value: Some("super-secret-token-999".to_owned()),
        })
        .expect("set secret");

        // P0-1: SQLite `mcp_servers` row MUST keep literal `${secret:api_key}` template,
        // NEVER the plaintext secret, while runtime resolution resolves it fresh in memory!
        let conn = svc.open_migrated_db().expect("db");
        let mcps = McpServerRepository::list(&conn).expect("list mcps");
        let synced = mcps
            .iter()
            .find(|m| m.display_name == "SaaS MCP")
            .expect("synced plugin MCP");
        let auth_header = synced
            .headers
            .iter()
            .find(|h| h.name == "Authorization")
            .expect("auth header");
        assert_eq!(auth_header.value, "Bearer ${secret:api_key}");
        assert!(!auth_header.value.contains("super-secret-token-999"));
        let tenant_header = synced
            .headers
            .iter()
            .find(|h| h.name == "X-Tenant")
            .expect("tenant header");
        assert_eq!(tenant_header.value, "acme-corp");
        drop(conn);

        let (live_url, live_headers) = svc
            .resolve_plugin_mcp_http_target(&pid, "remote")
            .expect("resolve live target");
        assert_eq!(live_url, "https://api.example.com/mcp");
        assert!(
            live_headers
                .iter()
                .any(|(k, v)| { k == "Authorization" && v == "Bearer super-secret-token-999" })
        );

        // Simulate a legacy pre-upgrade DB row with expanded plaintext secret
        // and verify startup reconciliation scrubs it back to literal template.
        {
            let conn = svc.open_migrated_db().expect("db for legacy scrub");
            let mut legacy = McpServerRepository::list(&conn)
                .expect("list mcps")
                .into_iter()
                .find(|m| m.display_name == "SaaS MCP")
                .expect("synced plugin MCP");
            for h in &mut legacy.headers {
                if h.name == "Authorization" {
                    h.value = "Bearer super-secret-token-999".to_owned();
                }
            }
            McpServerRepository::update(&conn, &legacy).expect("write legacy plaintext");
        }
        svc.reconcile_installed_compatibility_for("0.2.0", "0.11.0")
            .expect("reconcile scrubs legacy plaintext");
        {
            let conn = svc.open_migrated_db().expect("db after scrub");
            let scrubbed = McpServerRepository::list(&conn)
                .expect("list mcps")
                .into_iter()
                .find(|m| m.display_name == "SaaS MCP")
                .expect("synced plugin MCP");
            let auth_header = scrubbed
                .headers
                .iter()
                .find(|h| h.name == "Authorization")
                .expect("auth header");
            assert_eq!(
                auth_header.value, "Bearer ${secret:api_key}",
                "startup reconciliation must scrub legacy plaintext MCP secrets back to literal templates"
            );
        }

        // Decoupled NSH compatibility: a JS source plugin declaring a bare
        // `"nshRuntimeVersion": "0.11.0"` floor survives routine host upgrades
        // to nsh `0.12.0` and `1.0.0` without false breakage.
        let report_nsh_upgrade = svc
            .reconcile_installed_compatibility_for("0.2.0", "0.12.0")
            .expect("reconcile 0.12");
        assert!(
            report_nsh_upgrade.marked_incompatible.is_empty(),
            "bare nshRuntimeVersion floor must stay compatible across 0.11 -> 0.12 upgrades"
        );

        // Explicit upper-bounded SemVer range (`>=0.11.0, <0.12.0`) still
        // transitions non-destructively to Incompatible while preserving
        // settings and Keychain secrets, and recovers when compatible again.
        {
            let conn = svc.open_migrated_db().expect("db for bounded nsh pin");
            let mut bounded = PluginRepository::get_plugin(&conn, &pid)
                .expect("get plugin")
                .expect("plugin exists");
            bounded.manifest.nsh_runtime_version = Some(">=0.11.0, <0.12.0".to_owned());
            PluginRepository::upsert_plugin(&conn, &bounded).expect("update manifest range");
        }
        let report_incompat = svc
            .reconcile_installed_compatibility_for("0.2.0", "0.12.0")
            .expect("reconcile bounded 0.12");
        assert_eq!(report_incompat.marked_incompatible.len(), 1);
        let detail = svc.get_plugin_detail(&pid).expect("detail after incompat");
        assert_eq!(
            detail.plugin.lifecycle_state,
            PluginLifecycleState::Incompatible
        );
        assert_eq!(
            detail.plugin.last_error_code.as_deref(),
            Some("plugin_nsh_incompatible")
        );
        assert!(
            detail
                .settings
                .iter()
                .any(|s| s.setting_key == "tenant" && s.value == json!("acme-corp")),
            "user settings must be preserved across Incompatible state"
        );
        assert!(
            detail
                .secrets
                .iter()
                .any(|s| s.setting_key == "api_key" && s.setup_state == "configured"),
            "keychain secret refs must be preserved across Incompatible state"
        );

        // Rolling back to nsh 0.11.0 recovers the plugin back to Enabled.
        let report_recover = svc
            .reconcile_installed_compatibility_for("0.2.0", "0.11.0")
            .expect("reconcile 0.11");
        assert_eq!(report_recover.recovered_compatible.len(), 1);
        let recovered = svc.get_plugin_detail(&pid).expect("detail after recover");
        assert_eq!(
            recovered.plugin.lifecycle_state,
            PluginLifecycleState::Enabled
        );
    }

    #[test]
    fn shared_plugin_oauth_https_client_reuses_pool_and_rejects_cleartext_http() {
        let first = shared_plugin_oauth_https_client().expect("build pooled oauth https client");
        let second = shared_plugin_oauth_https_client().expect("reuse pooled oauth https client");
        assert!(std::ptr::eq(first, second));

        let err = first
            .post("http://127.0.0.1:9/oauth/token")
            .send()
            .expect_err("OAuth blocking HTTP client must enforce https_only");
        assert!(
            err.to_string().to_ascii_lowercase().contains("https")
                || err.is_builder()
                || err.is_request(),
            "unexpected error for cleartext http URL: {err}"
        );

        assert!(
            parse_plugin_public_https_endpoint(
                "http://oauth.example.com/token",
                "OAuth tokenUrl must be a public https:// URL",
            )
            .is_err()
        );
        assert!(
            parse_plugin_public_https_endpoint(
                "https://127.0.0.1/token",
                "OAuth tokenUrl must be a public https:// URL",
            )
            .is_err()
        );
        let parsed = parse_plugin_public_https_endpoint(
            "https://oauth.example.com/token",
            "OAuth tokenUrl must be a public https:// URL",
        )
        .expect("public https endpoint should parse");
        assert_eq!(parsed.scheme(), "https");
    }
}
