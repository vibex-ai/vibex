//! Zero-server signed marketplace catalog fetcher, Ed25519 signature verifier,
//! security advisory kill-switch, icon proxy, permission-delta upgrade planner,
//! and version-switching engine for [`PluginConfigService`].

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use ed25519_dalek::{Signature, VerifyingKey};
use reqwest::blocking::Client;
use reqwest::redirect::Policy;
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;
use vibex_core::{
    InstalledPlugin, MarketIcon, PLUGIN_ADVISORIES_SCHEMA_VERSION, PLUGIN_ARCHIVE_UPLOAD_MAX_BYTES,
    PLUGIN_BLOCKLIST_SCHEMA_VERSION, PLUGIN_CATALOG_MAX_AGE_MS, PLUGIN_CATALOG_SCHEMA_VERSION,
    PLUGIN_MAX_ARCHIVE_BYTES, PLUGIN_MAX_ICON_BYTES, PLUGIN_MAX_THEME_ARCHIVE_BYTES,
    PluginActionKind, PluginActionStatus, PluginAdvisory, PluginAdvisorySeverity,
    PluginAutoUpdatePolicy, PluginBlockAction, PluginBlockMatch, PluginBlockTarget,
    PluginBlocklist, PluginBlocklistDocument, PluginCategory, PluginId,
    PluginInstallArchiveBytesRequest, PluginInstallInspectRequest, PluginInstallPlan,
    PluginInstallRequest, PluginLifecycleState, PluginLocalAttachRequest, PluginManifest,
    PluginMarketDetail, PluginMarketDetailRequest, PluginMarketEntry, PluginMarketSearchRequest,
    PluginMarketSearchResponse, PluginMarketSortOrder, PluginMarketVersionInfo,
    PluginResolvedScreenshot, PluginSourceKind, PluginSwitchVersionRequest,
    PluginThemePreviewPayload, PluginThemePreviewRequest, PluginThemeSwatch, PluginTrustTier,
    PluginUpdateCandidate, PluginUpdateCheckResponse, PluginUpdateRequest, PluginVersionRecord,
    VibexError, VibexResult, compute_plugin_update_delta, extract_plugin_theme_swatch,
    is_safe_plugin_relative_path, is_safe_plugin_svg_bytes, is_valid_plugin_public_https_url,
    unix_timestamp_ms,
};
use vibex_db::PluginRepository;

use crate::plugin::{
    PluginConfigService, advisory_matches_version, assert_not_blocked_by_advisory,
    build_permission_grants, copy_dir_recursive, default_expose_tools, ensure_vibex_compatible,
    first_theme_slug_in_json, is_manifest_compatible_with_vibex, is_version_and_nsh_compatible,
    merge_permission_grants_for_upgrade, resolve_theme_preview_from_dir,
    rewrite_markdown_relative_images, sha256_hex, sync_plugin_layer1_resources,
    theme_json_contains_slug, validate_plugin_theme_json,
};
use crate::plugin_mcp_pool::PluginMcpSessionPool;

const MAX_CATALOG_BYTES: usize = 16 * 1024 * 1024;
const MAX_ADVISORIES_BYTES: usize = 2 * 1024 * 1024;
const MAX_BLOCKLIST_BYTES: usize = 2 * 1024 * 1024;
const MAX_SIGNATURE_BYTES: usize = 1024;
const SIGNED_FEED_ENVELOPE_SCHEMA_VERSION: u32 = 1;
const MAX_README_FETCH_BYTES: usize = 256 * 1024;
const MAX_README_CACHE_BYTES: usize = 16 * 1024 * 1024;
const MAX_THEME_SWATCH_BYTES: usize = 2 * 1024 * 1024;
const MAX_PREVIEW_MARKER_BYTES: usize = 64 * 1024;
const MAX_PREVIEW_MANIFEST_BYTES: usize = 1024 * 1024;
const MAX_VERIFIED_CACHE_JSON_BYTES: usize = 16 * 1024 * 1024;
const MAX_VERIFIED_CACHE_SIG_BYTES: usize = 16 * 1024;
const MAX_REDIRECT_HOPS: usize = 5;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const TRANSIENT_RETRY_BACKOFF: Duration = Duration::from_millis(150);
const ARCHIVE_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_SEARCH_LIMIT: usize = 50;
const CATALOG_MEMORY_CACHE_TTL: Duration = Duration::from_secs(300);
const STALE_FALLBACK_RETRY_BACKOFF: Duration = Duration::from_secs(15);
const ADVISORY_MEMORY_CACHE_TTL: Duration = Duration::from_secs(300);
const BLOCKLIST_MEMORY_CACHE_TTL: Duration = Duration::from_secs(300);

const PROXY_ENV_KEYS: [&str; 8] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
];

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProxyEnvFingerprint {
    values: [Option<String>; 8],
}

impl ProxyEnvFingerprint {
    fn from_lookup(mut lookup: impl FnMut(&str) -> Option<String>) -> Self {
        let values = std::array::from_fn(|idx| lookup(PROXY_ENV_KEYS[idx]));
        Self { values }
    }

    fn current() -> Self {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    /// Returns `true` when Vibex Direct proxy mode has cleared all proxy
    /// variables and set `NO_PROXY=*` / `no_proxy=*`, so OS-level system
    /// proxies on macOS/Windows should also be disabled explicitly.
    fn is_explicit_direct(&self) -> bool {
        let has_proxy = [
            &self.values[0],
            &self.values[1],
            &self.values[2],
            &self.values[4],
            &self.values[5],
            &self.values[6],
        ]
        .into_iter()
        .any(|val| val.as_deref().is_some_and(|v| !v.trim().is_empty()));
        let bypass_all = [&self.values[3], &self.values[7]]
            .into_iter()
            .any(|val| val.as_deref().is_some_and(|v| v.trim() == "*"));
        !has_proxy && bypass_all
    }
}

fn build_marketplace_http_client(fingerprint: &ProxyEnvFingerprint) -> VibexResult<Client> {
    let mut builder = Client::builder()
        .redirect(Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .pool_idle_timeout(Duration::from_secs(90))
        .pool_max_idle_per_host(8)
        .user_agent("vibex-plugin-client/1.0");
    if fingerprint.is_explicit_direct() {
        builder = builder.no_proxy();
    }
    builder.build().map_err(|err| {
        remote_err(
            "plugin_http_client_failed",
            format!("failed to initialize HTTP client: {err}"),
        )
    })
}

fn marketplace_client_cache() -> &'static Mutex<Option<(ProxyEnvFingerprint, Client)>> {
    static CLIENT: OnceLock<Mutex<Option<(ProxyEnvFingerprint, Client)>>> = OnceLock::new();
    CLIENT.get_or_init(|| Mutex::new(None))
}

/// Returns a pooled HTTP client synchronized with the current process proxy
/// environment (rebuilding automatically when Vibex proxy settings change).
fn shared_marketplace_http_client() -> VibexResult<Client> {
    let fingerprint = ProxyEnvFingerprint::current();
    let cache = marketplace_client_cache();
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((cached_fp, client)) = guard.as_ref()
            && *cached_fp == fingerprint
        {
            return Ok(client.clone());
        }
    }
    let client = build_marketplace_http_client(&fingerprint)?;
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some((fingerprint, client.clone()));
    Ok(client)
}

/// Rebuilds the cached marketplace HTTP client so a retry after a transient
/// proxy/connection reset does not reuse a dead pooled socket.
fn rebuild_marketplace_http_client() -> VibexResult<Client> {
    let fingerprint = ProxyEnvFingerprint::current();
    let client = build_marketplace_http_client(&fingerprint)?;
    let mut guard = marketplace_client_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *guard = Some((fingerprint, client.clone()));
    Ok(client)
}

fn format_error_chain(err: &dyn std::error::Error) -> String {
    let mut parts = vec![err.to_string()];
    let mut current = err.source();
    while let Some(source) = current {
        let text = source.to_string();
        if !text.is_empty() && parts.last().map(String::as_str) != Some(text.as_str()) {
            parts.push(text);
        }
        current = source.source();
    }
    parts.join(": ")
}

fn is_retryable_transport_error(err: &reqwest::Error) -> bool {
    err.is_connect() || err.is_timeout() || err.is_request()
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct MarketCacheKey {
    cache_root: PathBuf,
    endpoints: Vec<String>,
    public_key_b64: String,
}

#[derive(Clone)]
struct CachedCatalogEntry {
    doc: SignedCatalogDocument,
    stale: bool,
    fetched_at: Instant,
}

#[derive(Clone)]
struct CachedAdvisoriesEntry {
    advisories: Vec<PluginAdvisory>,
    fetched_at: Instant,
}

#[derive(Clone)]
struct CachedBlocklistEntry {
    blocklist: PluginBlocklist,
    stale: bool,
    fetched_at: Instant,
}

struct MarketCacheSlot {
    catalog: Mutex<Option<CachedCatalogEntry>>,
    advisories: Mutex<Option<CachedAdvisoriesEntry>>,
    blocklist: Mutex<Option<CachedBlocklistEntry>>,
}

impl MarketCacheSlot {
    fn is_expired_or_empty(&self) -> bool {
        let catalog_expired = match self.catalog.try_lock() {
            Ok(guard) => match &*guard {
                None => true,
                Some(cached) => {
                    let ttl = if cached.stale {
                        STALE_FALLBACK_RETRY_BACKOFF
                    } else {
                        CATALOG_MEMORY_CACHE_TTL
                    };
                    cached.fetched_at.elapsed() >= ttl
                }
            },
            Err(_) => false,
        };
        if !catalog_expired {
            return false;
        }
        let advisories_expired = match self.advisories.try_lock() {
            Ok(guard) => match &*guard {
                None => true,
                Some(cached) => cached.fetched_at.elapsed() >= ADVISORY_MEMORY_CACHE_TTL,
            },
            Err(_) => false,
        };
        if !advisories_expired {
            return false;
        }
        match self.blocklist.try_lock() {
            Ok(guard) => match &*guard {
                None => true,
                Some(cached) => {
                    let ttl = if cached.stale {
                        STALE_FALLBACK_RETRY_BACKOFF
                    } else {
                        BLOCKLIST_MEMORY_CACHE_TTL
                    };
                    cached.fetched_at.elapsed() >= ttl
                }
            },
            Err(_) => false,
        }
    }
}

const MARKET_CACHE_SLOT_SOFT_LIMIT: usize = 32;
const MARKET_CACHE_SLOT_HARD_LIMIT: usize = 64;

fn market_cache_slots() -> &'static Mutex<HashMap<MarketCacheKey, Arc<MarketCacheSlot>>> {
    static SLOTS: OnceLock<Mutex<HashMap<MarketCacheKey, Arc<MarketCacheSlot>>>> = OnceLock::new();
    SLOTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn market_cache_slot(key: &MarketCacheKey) -> Arc<MarketCacheSlot> {
    let map = market_cache_slots();
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = guard.get(key) {
        return existing.clone();
    }
    if guard.len() >= MARKET_CACHE_SLOT_SOFT_LIMIT {
        guard.retain(|_, slot| Arc::strong_count(slot) > 1 || !slot.is_expired_or_empty());
    }
    if guard.len() >= MARKET_CACHE_SLOT_HARD_LIMIT {
        guard.retain(|_, slot| Arc::strong_count(slot) > 1);
    }
    let slot = Arc::new(MarketCacheSlot {
        catalog: Mutex::new(None),
        advisories: Mutex::new(None),
        blocklist: Mutex::new(None),
    });
    guard.insert(key.clone(), slot.clone());
    slot
}

static CACHE_WRITE_SEQ: AtomicU64 = AtomicU64::new(0);

fn create_unique_cache_temp(path: &Path, file_name: &str) -> std::io::Result<(PathBuf, File)> {
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = CACHE_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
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
                    if let Err(err) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
                        drop(file);
                        let _ = fs::remove_file(&candidate);
                        return Err(err);
                    }
                }
                return Ok((candidate, file));
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!(
            "failed to allocate unique temporary cache file for {}",
            path.display()
        ),
    ))
}

#[cfg(not(windows))]
fn rename_cache_file_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::rename(from, to)
}

#[cfg(windows)]
fn rename_cache_file_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut attempt = 0u64;
    loop {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(err) => {
                if fs::symlink_metadata(to).is_ok_and(|meta| meta.is_dir()) {
                    return Err(err);
                }
                let retryable = matches!(
                    err.kind(),
                    std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
                ) || err.raw_os_error() == Some(32);
                if !retryable || attempt >= 32 {
                    return Err(err);
                }
                if err.kind() == std::io::ErrorKind::AlreadyExists {
                    let _ = fs::remove_file(to);
                }
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(attempt.min(10)));
            }
        }
    }
}

fn write_cache_file_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "cache path has no file name",
            )
        })?;
    if let Some(parent) = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty() && *p != Path::new("."))
    {
        fs::create_dir_all(parent)?;
    }
    let (tmp, mut file) = create_unique_cache_temp(path, &file_name)?;
    let write_result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = rename_cache_file_replacing(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

#[cfg(unix)]
const fn unix_o_nofollow_flag() -> i32 {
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

#[derive(Debug)]
enum BoundedFileReadError {
    Io(std::io::Error),
    TooLarge { max_bytes: usize },
}

impl std::fmt::Display for BoundedFileReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(err) => write!(f, "{err}"),
            Self::TooLarge { max_bytes } => {
                write!(f, "file exceeded {max_bytes}-byte safety ceiling")
            }
        }
    }
}

fn read_opened_regular_file_bounded(
    file: File,
    fstat: &fs::Metadata,
    max_bytes: usize,
) -> Result<Vec<u8>, BoundedFileReadError> {
    if fstat.len() > max_bytes as u64 {
        return Err(BoundedFileReadError::TooLarge { max_bytes });
    }
    let capacity = usize::try_from(fstat.len().min(max_bytes as u64).min(64 * 1024)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(capacity);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(BoundedFileReadError::Io)?;
    if bytes.len() > max_bytes {
        return Err(BoundedFileReadError::TooLarge { max_bytes });
    }
    Ok(bytes)
}

/// Reads an internal cache or plugin file without following symlinks, verifying
/// `O_NOFOLLOW` and Unix `(dev, ino)` identity against `symlink_metadata`.
fn read_regular_file_nofollow_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<Vec<u8>, BoundedFileReadError> {
    let lstat = fs::symlink_metadata(path).map_err(BoundedFileReadError::Io)?;
    if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
        return Err(BoundedFileReadError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "path is not a regular file",
        )));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(unix_o_nofollow_flag());
    }
    let file = options.open(path).map_err(BoundedFileReadError::Io)?;
    let fstat = file.metadata().map_err(BoundedFileReadError::Io)?;
    if !fstat.is_file() {
        return Err(BoundedFileReadError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "opened handle is not a regular file",
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (lstat.dev(), lstat.ino()) != (fstat.dev(), fstat.ino()) {
            return Err(BoundedFileReadError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "file changed concurrently while opening",
            )));
        }
    }
    read_opened_regular_file_bounded(file, &fstat, max_bytes)
}

/// Reads a user-supplied regular file (allowing symlinks chosen by the user)
/// while enforcing a strict byte ceiling and Unix `(dev, ino)` match.
fn read_user_regular_file_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<Vec<u8>, BoundedFileReadError> {
    let meta = fs::metadata(path).map_err(BoundedFileReadError::Io)?;
    if !meta.is_file() {
        return Err(BoundedFileReadError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "path is not a regular file",
        )));
    }
    let file = File::open(path).map_err(BoundedFileReadError::Io)?;
    let fstat = file.metadata().map_err(BoundedFileReadError::Io)?;
    if !fstat.is_file() {
        return Err(BoundedFileReadError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "opened handle is not a regular file",
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (meta.dev(), meta.ino()) != (fstat.dev(), fstat.ino()) {
            return Err(BoundedFileReadError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "file changed concurrently while opening",
            )));
        }
    }
    read_opened_regular_file_bounded(file, &fstat, max_bytes)
}

/// Reads an installed plugin resource confined inside `install_dir` without
/// symlink traversal or `canonicalize` -> `open` TOCTOU.
fn read_confined_installed_file_nofollow_bounded(
    install_dir: &Path,
    rel_path: &str,
    max_bytes: usize,
) -> Option<Vec<u8>> {
    if !is_safe_plugin_relative_path(rel_path) {
        return None;
    }
    let candidate = install_dir.join(rel_path);
    let lstat = fs::symlink_metadata(&candidate).ok()?;
    if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
        return None;
    }
    let canonical_root = fs::canonicalize(install_dir).ok()?;
    let canonical_file = fs::canonicalize(&candidate).ok()?;
    if !canonical_file.starts_with(&canonical_root) {
        return None;
    }
    let canonical_meta = fs::symlink_metadata(&canonical_file).ok()?;
    if canonical_meta.file_type().is_symlink() || !canonical_meta.file_type().is_file() {
        return None;
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(unix_o_nofollow_flag());
    }
    let file = options.open(&candidate).ok()?;
    let file_meta = file.metadata().ok()?;
    if !file_meta.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let opened_id = (file_meta.dev(), file_meta.ino());
        if opened_id != (lstat.dev(), lstat.ino())
            || opened_id != (canonical_meta.dev(), canonical_meta.ino())
        {
            return None;
        }
    }
    read_opened_regular_file_bounded(file, &file_meta, max_bytes).ok()
}

fn read_local_archive_bytes(local_path: &Path) -> VibexResult<Vec<u8>> {
    read_user_regular_file_bounded(local_path, PLUGIN_MAX_THEME_ARCHIVE_BYTES as usize).map_err(
        |err| match err {
            BoundedFileReadError::TooLarge { max_bytes } => VibexError::validation(
                "plugin_archive_unsafe",
                format!(
                    "local archive `{}` exceeded {max_bytes}-byte safety ceiling",
                    local_path.display()
                ),
            ),
            BoundedFileReadError::Io(err) => VibexError::validation(
                "plugin_archive_unreadable",
                format!("failed to read archive `{}`: {err}", local_path.display()),
            ),
        },
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SignedCatalogDocument {
    schema_version: String,
    #[serde(default)]
    generated_at: Option<String>,
    #[serde(default)]
    generated_at_ms: i64,
    #[serde(default, deserialize_with = "deserialize_lenient_catalog_entries")]
    entries: Vec<SignedCatalogItem>,
    /// Optional inline official marketplace blocklist rules shipped directly
    /// inside `catalog.v1.json` and unioned with standalone signed
    /// `blocklist.v1.json`.
    #[serde(default)]
    blocklist: PluginBlocklist,
}

fn match_catalog_item_blocklist(
    blocklist: &PluginBlocklist,
    item: &SignedCatalogItem,
) -> Option<PluginBlockMatch> {
    if blocklist.is_empty() {
        return None;
    }
    let mut urls: Vec<&str> = Vec::new();
    if let Some(repo) = item.entry.repository_url.as_deref() {
        urls.push(repo);
    }
    if let Some(repo) = item.manifest.repository.as_deref() {
        urls.push(repo);
    }
    if let Some(readme) = item.readme_url.as_deref() {
        urls.push(readme);
    }
    for v in &item.versions {
        if !v.download_url.trim().is_empty() {
            urls.push(v.download_url.as_str());
        }
    }
    blocklist.match_target(&PluginBlockTarget {
        plugin_id: item.entry.plugin_id.as_str(),
        publisher: Some(item.entry.publisher.as_str()),
        manifest_publisher: Some(item.manifest.publisher.as_str()),
        repository_urls: &urls,
    })
}

fn match_manifest_blocklist(
    blocklist: &PluginBlocklist,
    manifest: &PluginManifest,
    extra_urls: &[&str],
) -> Option<PluginBlockMatch> {
    if blocklist.is_empty() {
        return None;
    }
    let mut urls: Vec<&str> = Vec::with_capacity(extra_urls.len() + 1);
    if let Some(repo) = manifest.repository.as_deref() {
        urls.push(repo);
    }
    urls.extend_from_slice(extra_urls);
    blocklist.match_target(&PluginBlockTarget {
        plugin_id: manifest.id.as_str(),
        publisher: Some(manifest.publisher.as_str()),
        manifest_publisher: Some(manifest.publisher.as_str()),
        repository_urls: &urls,
    })
}

/// Deserializes catalog plugin entries one by one so a single malformed or
/// future-schema community plugin in `catalog.v1.json` can never invalidate
/// the entire signed marketplace catalog.
fn deserialize_lenient_catalog_entries<'de, D>(
    deserializer: D,
) -> Result<Vec<SignedCatalogItem>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw_items = Vec::<Value>::deserialize(deserializer)?;
    let mut parsed = Vec::with_capacity(raw_items.len());
    for raw in raw_items {
        match serde_json::from_value::<SignedCatalogItem>(raw.clone()) {
            Ok(item) => parsed.push(item),
            Err(err) => {
                let id_hint = raw
                    .get("entry")
                    .and_then(|e| e.get("pluginId"))
                    .and_then(Value::as_str)
                    .unwrap_or("<unknown>");
                eprintln!(
                    "[vibex-plugin-market] skipping incompatible catalog entry `{id_hint}`: {err}"
                );
            }
        }
    }
    Ok(parsed)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SignedCatalogItem {
    entry: PluginMarketEntry,
    manifest: PluginManifest,
    #[serde(default)]
    icon_url: Option<String>,
    #[serde(default)]
    icon_light_url: Option<String>,
    #[serde(default)]
    icon_dark_url: Option<String>,
    #[serde(default)]
    readme_url: Option<String>,
    #[serde(default)]
    readme_locales: BTreeMap<String, String>,
    #[serde(default)]
    screenshots: Vec<PluginResolvedScreenshot>,
    #[serde(default)]
    versions: Vec<PluginMarketVersionInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SignedAdvisoriesDocument {
    schema_version: String,
    #[serde(default)]
    generated_at_ms: i64,
    #[serde(default)]
    advisories: Vec<PluginAdvisory>,
}

fn remote_err(code: impl Into<String>, message: impl Into<String>) -> VibexError {
    VibexError::new(vibex_core::ErrorCategory::Remote, code, message)
}

struct LoadedCatalog {
    doc: SignedCatalogDocument,
    stale: bool,
}

/// Outcome of a background security advisory poll and quarantine pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginAdvisoryPollResult {
    /// `true` when at least one plugin is installed and remote/cached
    /// advisories were evaluated; `false` when zero plugins are installed and
    /// all network I/O was skipped.
    pub checked_remote: bool,
    /// All advisories currently matching installed plugins.
    pub matched_advisories: Vec<PluginAdvisory>,
    /// Advisories that newly transitioned an installed plugin into
    /// [`PluginLifecycleState::DisabledByAdvisory`] during this pass.
    pub newly_quarantined: Vec<PluginAdvisory>,
}

/// Outcome of one unified background plugin governance pass (security advisory
/// quarantine + silent safe auto-updates for eligible plugins).
#[derive(Debug, Clone, Default)]
pub struct PluginAutoUpdatePollResult {
    /// `true` when at least one plugin is installed and remote/cached feeds
    /// were evaluated; `false` when zero plugins are installed and all network
    /// I/O was skipped.
    pub checked_remote: bool,
    /// Advisories that newly quarantined an installed plugin during this pass.
    pub newly_quarantined: Vec<PluginAdvisory>,
    /// Plugins silently upgraded because `auto_eligible == true` (unpinned,
    /// zero escalated permissions, and permitted by policy/trust tier).
    pub applied_updates: Vec<InstalledPlugin>,
    /// Remaining update candidates that need explicit user action (permission
    /// escalation, manual/community policy, pinned version, or transient error).
    pub pending_candidates: Vec<PluginUpdateCandidate>,
    /// Non-fatal per-plugin error codes for auto-eligible updates that failed.
    pub failed_updates: BTreeMap<String, String>,
}

fn market_entry_matches_category(entry: &PluginMarketEntry, category: PluginCategory) -> bool {
    match category {
        PluginCategory::All => true,
        PluginCategory::NativeUi => {
            entry.category == PluginCategory::NativeUi || entry.has_native_ui
        }
        PluginCategory::Theme => entry.category == PluginCategory::Theme || entry.has_themes,
        PluginCategory::McpBundle => {
            entry.category == PluginCategory::McpBundle || entry.has_mcp_servers
        }
        other => entry.category == other,
    }
}

fn market_item_matches_category(item: &SignedCatalogItem, category: PluginCategory) -> bool {
    if category == PluginCategory::BotExtension
        && !item.manifest.contributes.cloud_assistants.is_empty()
    {
        return true;
    }
    market_entry_matches_category(&item.entry, category)
}

impl PluginConfigService {
    // -----------------------------------------------------------------------
    // Marketplace Search, Detail & Icon Proxy
    // -----------------------------------------------------------------------

    pub fn search_plugin_market(
        &self,
        req: PluginMarketSearchRequest,
    ) -> VibexResult<PluginMarketSearchResponse> {
        let force_refresh = req.force_refresh;
        let (loaded, standalone_blocklist) = std::thread::scope(|s| {
            let adv_handle = s.spawn(|| {
                let _ = self.refresh_advisories_and_quarantine_cached(force_refresh);
            });
            let bl_handle = s.spawn(|| self.load_verified_blocklist_cached(force_refresh));
            let cat_res = self.load_verified_catalog_cached(force_refresh);
            let _ = adv_handle.join();
            let blocklist = bl_handle.join().unwrap_or_default();
            (cat_res, blocklist)
        });
        let loaded = loaded?;
        let mut effective_blocklist = standalone_blocklist;
        effective_blocklist.merge(&loaded.doc.blocklist);

        let query_lower = req.query.trim().to_ascii_lowercase();
        let publisher_filter = req
            .publisher
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let mut matched: Vec<(i64, PluginMarketEntry)> = loaded
            .doc
            .entries
            .into_iter()
            .filter(|item| {
                if match_catalog_item_blocklist(&effective_blocklist, item).is_some() {
                    return false;
                }
                if let Some(cat) = req.category
                    && !market_item_matches_category(item, cat)
                {
                    return false;
                }
                if !req.trust_tiers.is_empty() {
                    if !req.trust_tiers.contains(&item.entry.trust_tier) {
                        return false;
                    }
                } else if let Some(tier) = req.trust_tier
                    && item.entry.trust_tier != tier
                {
                    return false;
                }
                if let Some(pub_filter) = publisher_filter
                    && !item.entry.publisher.eq_ignore_ascii_case(pub_filter)
                {
                    return false;
                }
                if !query_lower.is_empty() {
                    let localized_names = item
                        .entry
                        .name_locales
                        .values()
                        .map(String::as_str)
                        .collect::<Vec<_>>()
                        .join(" ");
                    let localized_descs = item
                        .entry
                        .description_locales
                        .values()
                        .map(String::as_str)
                        .collect::<Vec<_>>()
                        .join(" ");
                    let hay = format!(
                        "{} {} {} {} {} {} {} {}",
                        item.entry.name,
                        localized_names,
                        item.entry.slug,
                        item.entry.publisher,
                        item.entry.description,
                        localized_descs,
                        item.manifest.tags.join(" "),
                        item.entry.plugin_id.as_str(),
                    )
                    .to_ascii_lowercase();
                    if !hay.contains(&query_lower) {
                        return false;
                    }
                }
                true
            })
            .map(|mut item| {
                let first_published_at_ms = item
                    .versions
                    .iter()
                    .map(|v| v.published_at_ms)
                    .filter(|&ts| ts > 0)
                    .min()
                    .unwrap_or(item.entry.updated_at_ms);
                item.entry.compatible_version = highest_compatible_version(&item.versions);
                (first_published_at_ms, item.entry)
            })
            .collect();

        match req.sort {
            PluginMarketSortOrder::Popular => matched.sort_by(|(_, a), (_, b)| {
                b.downloads
                    .cmp(&a.downloads)
                    .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
                    .then_with(|| a.plugin_id.cmp(&b.plugin_id))
            }),
            PluginMarketSortOrder::RecentlyUpdated => matched.sort_by(|(_, a), (_, b)| {
                b.updated_at_ms
                    .cmp(&a.updated_at_ms)
                    .then_with(|| b.downloads.cmp(&a.downloads))
                    .then_with(|| a.plugin_id.cmp(&b.plugin_id))
            }),
            PluginMarketSortOrder::Newest => matched.sort_by(|(a_first, a), (b_first, b)| {
                b_first
                    .cmp(a_first)
                    .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
                    .then_with(|| a.plugin_id.cmp(&b.plugin_id))
            }),
        }

        let total_matches = matched.len();
        let limit = if req.limit == 0 {
            24
        } else {
            req.limit.min(MAX_SEARCH_LIMIT)
        };
        let offset = req
            .cursor
            .as_deref()
            .and_then(|c| c.parse::<usize>().ok())
            .unwrap_or(req.offset)
            .min(total_matches);

        let mut page: Vec<PluginMarketEntry> = matched
            .drain(offset..)
            .take(limit)
            .map(|(_, entry)| entry)
            .collect();
        self.enrich_missing_theme_swatches_from_installed(&mut page);
        let next_offset = offset + page.len();
        let has_more = next_offset < total_matches;

        Ok(PluginMarketSearchResponse {
            entries: page,
            total_matches,
            has_more,
            next_cursor: has_more.then(|| next_offset.to_string()),
            catalog_generated_at_ms: Some(loaded.doc.generated_at_ms),
            catalog_stale: loaded.stale,
        })
    }

    pub fn get_plugin_market_detail(
        &self,
        req: PluginMarketDetailRequest,
    ) -> VibexResult<PluginMarketDetail> {
        let loaded = self.load_verified_catalog_cached(false)?;
        let _ = self.refresh_advisories_and_quarantine_cached(false);
        let blocklist = self.effective_blocklist_for_catalog(Some(&loaded.doc), false);

        let item = loaded
            .doc
            .entries
            .into_iter()
            .find(|item| item.entry.plugin_id == req.plugin_id)
            .ok_or_else(|| {
                VibexError::validation(
                    "plugin_market_not_found",
                    format!(
                        "plugin `{}` was not found in the marketplace catalog",
                        req.plugin_id
                    ),
                )
            })?;
        if let Some(hit) = match_catalog_item_blocklist(&blocklist, &item) {
            return Err(hit.to_error(req.plugin_id.as_str()));
        }

        let conn = self.open_migrated_db()?;
        let advisories = PluginRepository::list_advisories_for_plugin(&conn, &req.plugin_id)?;

        let mut entry = item.entry;
        entry.compatible_version = highest_compatible_version(&item.versions);
        if entry.has_themes && entry.theme_swatch.is_none() {
            entry.theme_swatch = self.extract_installed_theme_swatch(&entry.plugin_id);
        }

        let versions: Vec<PluginMarketVersionInfo> = item
            .versions
            .into_iter()
            .map(|mut v| {
                v.compatible = is_version_and_nsh_compatible(
                    &v.min_vibex_version,
                    v.nsh_runtime_version
                        .as_deref()
                        .or(item.manifest.nsh_runtime_version.as_deref()),
                );
                v
            })
            .collect();

        let readme_base = item
            .readme_url
            .as_deref()
            .and_then(|u| u.rsplit_once('/').map(|(prefix, _)| prefix.to_owned()));
        let preferred_image_base = readme_base
            .as_deref()
            .map(prefer_cdn_raw_base)
            .or_else(|| readme_base.clone());

        let readme_cache_dir = self.cache_root().join("readmes");
        let fetch_markdown_with_mirrors = |url: &str| -> Option<String> {
            let url_digest = sha256_hex(url.as_bytes());
            let cache_file = readme_cache_dir.join(format!("{}.md", &url_digest[..16]));
            if let Ok(cached_bytes) =
                read_regular_file_nofollow_bounded(&cache_file, MAX_README_CACHE_BYTES)
                && let Ok(cached_raw) = String::from_utf8(cached_bytes)
                && !cached_raw.trim().is_empty()
            {
                return Some(cached_raw);
            }
            let candidates = raw_preview_mirror_bases(url);
            for candidate in candidates {
                if let Ok(bytes) = self.fetch_public_bytes(&candidate, MAX_README_FETCH_BYTES) {
                    let raw = String::from_utf8_lossy(&bytes).into_owned();
                    let rendered = match preferred_image_base.as_deref() {
                        Some(base) => rewrite_markdown_relative_images(&raw, |rel| {
                            Some(format!("{base}/{rel}"))
                        }),
                        None => raw,
                    };
                    let _ = write_cache_file_atomic(&cache_file, rendered.as_bytes());
                    return Some(rendered);
                }
            }
            None
        };

        let mut readme_locales = BTreeMap::new();
        if let Some(pref) = req.preferred_locale.as_deref()
            && let Some((matched_key, localized_url)) = resolve_localized_readme_url(
                &item.readme_locales,
                &item.manifest,
                readme_base.as_deref(),
                pref,
            )
            && let Some(md) = fetch_markdown_with_mirrors(&localized_url)
        {
            readme_locales.insert(matched_key, md);
        }

        // Only fetch the default English README when no localized README was
        // requested or matched, avoiding a redundant network round-trip.
        let readme_markdown = if readme_locales.is_empty() {
            item.readme_url
                .as_deref()
                .and_then(fetch_markdown_with_mirrors)
        } else {
            None
        };

        let screenshots: Vec<PluginResolvedScreenshot> = if !item.screenshots.is_empty() {
            item.screenshots
                .into_iter()
                .map(|mut s| {
                    s.url = prefer_cdn_raw_base(&s.url);
                    s
                })
                .collect()
        } else if let Some(base) = preferred_image_base.as_deref() {
            item.manifest
                .screenshots
                .iter()
                .filter(|s| is_safe_plugin_relative_path(&s.path))
                .map(|s| PluginResolvedScreenshot {
                    url: format!("{base}/{}", s.path.trim_start_matches("./")),
                    caption: s.caption.clone(),
                    caption_locales: s.caption_locales.clone(),
                })
                .collect()
        } else {
            Vec::new()
        };

        Ok(PluginMarketDetail {
            entry,
            manifest: item.manifest,
            versions,
            advisories,
            readme_markdown,
            readme_locales,
            screenshots,
        })
    }

    fn enrich_missing_theme_swatches_from_installed(&self, entries: &mut [PluginMarketEntry]) {
        if !entries
            .iter()
            .any(|e| e.has_themes && e.theme_swatch.is_none())
        {
            return;
        }
        for entry in entries.iter_mut() {
            if entry.has_themes && entry.theme_swatch.is_none() {
                entry.theme_swatch = self.extract_installed_theme_swatch(&entry.plugin_id);
            }
        }
    }

    fn extract_installed_theme_swatch(&self, plugin_id: &PluginId) -> Option<PluginThemeSwatch> {
        let conn = self.open_migrated_db().ok()?;
        let plugin = PluginRepository::get_plugin(&conn, plugin_id).ok()??;
        let theme_rel = plugin.manifest.contributes.themes.first()?.path.as_str();
        if !is_safe_plugin_relative_path(theme_rel) {
            return None;
        }
        let install_dir = self.resolve_plugin_install_dir(plugin_id).ok()??;
        let bytes = read_confined_installed_file_nofollow_bounded(
            &install_dir,
            theme_rel,
            MAX_THEME_SWATCH_BYTES,
        )?;
        let doc: Value = serde_json::from_slice(&bytes).ok()?;
        extract_plugin_theme_swatch(&doc)
    }

    fn load_confined_installed_icon_asset(
        install_dir: &Path,
        rel_path: Option<&str>,
    ) -> Option<(String, Vec<u8>)> {
        let icon_rel = rel_path?.trim();
        if icon_rel.is_empty() || !is_safe_plugin_relative_path(icon_rel) {
            return None;
        }
        let bytes = read_confined_installed_file_nofollow_bounded(
            install_dir,
            icon_rel,
            PLUGIN_MAX_ICON_BYTES as usize,
        )?;
        if bytes.is_empty() {
            return None;
        }
        let mime = sniff_icon_mime(&bytes)?;
        if mime == "image/svg+xml" && !is_safe_plugin_svg_bytes(&bytes) {
            return None;
        }
        Some((mime.to_owned(), bytes))
    }

    pub fn load_installed_plugin_icon(&self, plugin_id: &PluginId) -> Option<MarketIcon> {
        self.load_installed_plugin_icon_with_fallback(plugin_id, None)
    }

    pub fn load_installed_plugin_icon_with_fallback(
        &self,
        plugin_id: &PluginId,
        fallback_icon_rel: Option<&str>,
    ) -> Option<MarketIcon> {
        let conn = self.open_migrated_db().ok()?;
        let plugin = PluginRepository::get_plugin(&conn, plugin_id).ok()??;
        let install_dir = self.resolve_plugin_install_dir(plugin_id).ok()??;
        let default =
            Self::load_confined_installed_icon_asset(&install_dir, plugin.manifest.icon.as_deref())
                .or_else(|| {
                    if plugin.manifest.icon_light.is_none() && plugin.manifest.icon_dark.is_none() {
                        Self::load_confined_installed_icon_asset(&install_dir, fallback_icon_rel)
                    } else {
                        None
                    }
                });
        let light = Self::load_confined_installed_icon_asset(
            &install_dir,
            plugin.manifest.icon_light.as_deref(),
        );
        let dark = Self::load_confined_installed_icon_asset(
            &install_dir,
            plugin.manifest.icon_dark.as_deref(),
        );
        let (mime, bytes) = default
            .or_else(|| dark.clone())
            .or_else(|| light.clone())
            .map(|(m, b)| (Some(m), b))
            .unwrap_or((None, Vec::new()));
        let (light_mime, light_bytes) = light
            .map(|(m, b)| (Some(m), b))
            .unwrap_or((None, Vec::new()));
        let (dark_mime, dark_bytes) = dark
            .map(|(m, b)| (Some(m), b))
            .unwrap_or((None, Vec::new()));
        let icon = MarketIcon {
            mime,
            bytes,
            light_mime,
            light_bytes,
            dark_mime,
            dark_bytes,
        };
        (!icon.is_empty()).then_some(icon)
    }

    fn fetch_cached_catalog_icon_url(
        &self,
        plugin_id: &PluginId,
        icon_url: &str,
    ) -> VibexResult<(String, Vec<u8>)> {
        let url_digest = sha256_hex(icon_url.as_bytes());
        let icon_cache_dir = self.cache_root().join("icons");
        let cache_bin =
            icon_cache_dir.join(format!("{}-{}.bin", plugin_id.as_str(), &url_digest[..12]));
        if let Ok(cached_bytes) =
            read_regular_file_nofollow_bounded(&cache_bin, PLUGIN_MAX_ICON_BYTES as usize)
            && let Some(mime) = sniff_icon_mime(&cached_bytes)
        {
            return Ok((mime.to_owned(), cached_bytes));
        }

        let mut last_err: Option<VibexError> = None;
        let mut fetched_bytes: Option<Vec<u8>> = None;
        for candidate in raw_preview_mirror_bases(icon_url) {
            match self.fetch_public_bytes(&candidate, PLUGIN_MAX_ICON_BYTES as usize) {
                Ok(b) => {
                    fetched_bytes = Some(b);
                    break;
                }
                Err(err) => last_err = Some(err),
            }
        }
        let bytes = fetched_bytes.ok_or_else(|| {
            last_err.unwrap_or_else(|| {
                remote_err("plugin_icon_fetch_failed", "failed fetching plugin icon")
            })
        })?;
        let mime = sniff_icon_mime(&bytes).ok_or_else(|| {
            VibexError::validation(
                "plugin_icon_unsupported",
                "marketplace icon did not match an allowed image format (png/jpeg/webp/gif/svg)",
            )
        })?;
        let _ = write_cache_file_atomic(&cache_bin, &bytes);
        Ok((mime.to_owned(), bytes))
    }

    pub fn get_plugin_market_icon(&self, plugin_id: &PluginId) -> VibexResult<MarketIcon> {
        // Prefer the locally installed package icon when present so Installed
        // cards, Detail headers, offline installs, and LocalDev / AI-authored
        // plugins render their own icon immediately without hitting the network.
        if let Some(local_icon) = self.load_installed_plugin_icon(plugin_id) {
            return Ok(local_icon);
        }

        let loaded = self.load_verified_catalog()?;
        let blocklist = self.effective_blocklist_for_catalog(Some(&loaded.doc), false);
        let item = loaded
            .doc
            .entries
            .into_iter()
            .find(|item| &item.entry.plugin_id == plugin_id)
            .ok_or_else(|| {
                VibexError::validation(
                    "plugin_market_not_found",
                    format!("plugin `{plugin_id}` was not found in the marketplace catalog"),
                )
            })?;
        if let Some(hit) = match_catalog_item_blocklist(&blocklist, &item) {
            return Err(hit.to_error(plugin_id.as_str()));
        }

        let default_res = item
            .icon_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|url| self.fetch_cached_catalog_icon_url(plugin_id, url));
        let light_opt = item
            .icon_light_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|url| self.fetch_cached_catalog_icon_url(plugin_id, url).ok());
        let dark_opt = item
            .icon_dark_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|url| self.fetch_cached_catalog_icon_url(plugin_id, url).ok());

        let default_opt = match default_res {
            Some(Ok(v)) => Some(v),
            Some(Err(err)) if light_opt.is_none() && dark_opt.is_none() => return Err(err),
            _ => None,
        };

        let (mime, bytes) = default_opt
            .or_else(|| dark_opt.clone())
            .or_else(|| light_opt.clone())
            .map(|(m, b)| (Some(m), b))
            .unwrap_or((None, Vec::new()));
        let (light_mime, light_bytes) = light_opt
            .map(|(m, b)| (Some(m), b))
            .unwrap_or((None, Vec::new()));
        let (dark_mime, dark_bytes) = dark_opt
            .map(|(m, b)| (Some(m), b))
            .unwrap_or((None, Vec::new()));

        Ok(MarketIcon {
            mime,
            bytes,
            light_mime,
            light_bytes,
            dark_mime,
            dark_bytes,
        })
    }

    fn cached_marketplace_archive_path(&self, plugin_id: &PluginId, version: &str) -> PathBuf {
        self.preview_cache_root()
            .join("archives")
            .join(format!("{}-{version}.vbxpkg", plugin_id.as_str()))
    }

    fn load_or_fetch_verified_marketplace_archive(
        &self,
        plugin_id: &PluginId,
        version: &str,
        download_url: &str,
        expected_sha256: &str,
        max_bytes: usize,
    ) -> VibexResult<Vec<u8>> {
        let archive_cache = self.cached_marketplace_archive_path(plugin_id, version);
        if let Ok(cached) = read_regular_file_nofollow_bounded(&archive_cache, max_bytes)
            && sha256_hex(&cached).eq_ignore_ascii_case(expected_sha256)
        {
            return Ok(cached);
        }
        let bytes = match self.fetch_public_bytes_with_timeout(
            download_url,
            max_bytes,
            ARCHIVE_REQUEST_TIMEOUT,
        ) {
            Ok(bytes) => bytes,
            Err(first_err) if first_err.category == vibex_core::ErrorCategory::Remote => self
                .fetch_public_bytes_with_timeout(download_url, max_bytes, ARCHIVE_REQUEST_TIMEOUT)
                .map_err(|_| first_err)?,
            Err(err) => return Err(err),
        };
        if sha256_hex(&bytes).eq_ignore_ascii_case(expected_sha256) {
            let _ = write_cache_file_atomic(&archive_cache, &bytes);
        }
        Ok(bytes)
    }

    fn stage_marketplace_preview_dir(
        &self,
        item: &SignedCatalogItem,
        version_info: &PluginMarketVersionInfo,
    ) -> VibexResult<(PathBuf, PluginManifest)> {
        let preview_dir = self
            .preview_cache_root()
            .join(item.entry.plugin_id.as_str())
            .join(&version_info.version);
        let marker_path = preview_dir.join(".vibex-preview-sha256");
        let manifest_path = preview_dir.join("vibex-plugin.json");
        if let Ok(marker_bytes) =
            read_regular_file_nofollow_bounded(&marker_path, MAX_PREVIEW_MARKER_BYTES)
            && let Ok(marker) = std::str::from_utf8(&marker_bytes)
            && marker.trim().eq_ignore_ascii_case(&version_info.sha256)
            && let Ok(manifest_bytes) =
                read_regular_file_nofollow_bounded(&manifest_path, MAX_PREVIEW_MANIFEST_BYTES)
            && let Ok(manifest) = serde_json::from_slice::<PluginManifest>(&manifest_bytes)
        {
            return Ok((preview_dir, manifest));
        }

        let max_bytes = if item.entry.category == PluginCategory::Theme {
            PLUGIN_MAX_THEME_ARCHIVE_BYTES
        } else {
            PLUGIN_MAX_ARCHIVE_BYTES
        } as usize;
        let archive_bytes = self.load_or_fetch_verified_marketplace_archive(
            &item.entry.plugin_id,
            &version_info.version,
            &version_info.download_url,
            &version_info.sha256,
            max_bytes,
        )?;
        let staged = self.stage_archive_bytes(&archive_bytes, Some(&version_info.sha256))?;
        let manifest = staged.manifest.clone();

        if let Some(parent) = preview_dir.parent() {
            fs::create_dir_all(parent).map_err(|err| {
                VibexError::storage(
                    "plugin_preview_cache_failed",
                    format!("failed to prepare preview cache directory: {err}"),
                )
            })?;
        }
        if preview_dir.exists() {
            let _ = fs::remove_dir_all(&preview_dir);
        }
        if fs::rename(&staged.package_root, &preview_dir).is_err() {
            copy_dir_recursive(&staged.package_root, &preview_dir)?;
        }
        let _ = fs::remove_dir_all(&staged.stage_root);
        let _ = write_cache_file_atomic(&marker_path, version_info.sha256.as_bytes());
        Ok((preview_dir, manifest))
    }

    fn fetch_raw_preview_asset(
        &self,
        raw_bases: &[String],
        rel_path: &str,
        max_bytes: usize,
    ) -> Option<Vec<u8>> {
        if !is_safe_plugin_relative_path(rel_path) {
            return None;
        }
        for base in raw_bases {
            let url = format!("{base}/{rel_path}");
            if let Ok(bytes) = self.fetch_public_bytes(&url, max_bytes) {
                return Some(bytes);
            }
        }
        None
    }

    /// Stages Theme Pack v2 visual assets (wallpapers, SVG icon overrides, and
    /// decorations) referenced by `contribution` from raw repository mirrors
    /// into `plugins/preview-cache/<plugin_id>/<version>-raw/` when the full
    /// `.vbxpkg` release archive could not be fetched.
    fn stage_raw_theme_v2_assets(
        &self,
        plugin_id: &PluginId,
        version: &str,
        raw_bases: &[String],
        contribution: &vibex_core::PluginThemeContribution,
    ) -> Option<PathBuf> {
        let mut asset_paths: Vec<(&str, bool)> = Vec::new();
        if let Some(wp) = &contribution.wallpaper {
            if let Some(light) = wp.light.as_deref() {
                asset_paths.push((light, false));
            }
            if let Some(dark) = wp.dark.as_deref() {
                asset_paths.push((dark, false));
            }
        }
        for rel in contribution.icon_overrides.values() {
            asset_paths.push((rel.as_str(), true));
        }
        for deco in &contribution.decorations {
            let is_svg = deco.asset.to_ascii_lowercase().ends_with(".svg");
            asset_paths.push((deco.asset.as_str(), is_svg));
        }
        if asset_paths.is_empty() {
            return None;
        }

        let cache_dir = self
            .preview_cache_root()
            .join(plugin_id.as_str())
            .join(format!("{version}-raw"));
        let mut staged_any = false;
        for (rel, require_safe_svg) in asset_paths {
            if !is_safe_plugin_relative_path(rel) {
                continue;
            }
            let dest = cache_dir.join(rel);
            if dest.is_file() {
                staged_any = true;
                continue;
            }
            let max_bytes = if require_safe_svg {
                vibex_core::PLUGIN_THEME_MAX_SVG_BYTES
            } else {
                vibex_core::PLUGIN_MAX_SINGLE_FILE_BYTES as usize
            };
            let Some(bytes) = self.fetch_raw_preview_asset(raw_bases, rel, max_bytes) else {
                continue;
            };
            if require_safe_svg && !vibex_core::is_safe_plugin_svg_bytes(&bytes) {
                continue;
            }
            if write_cache_file_atomic(&dest, &bytes).is_ok() {
                staged_any = true;
            }
        }
        staged_any.then_some(cache_dir)
    }

    pub(crate) fn preview_marketplace_theme(
        &self,
        req: PluginThemePreviewRequest,
    ) -> VibexResult<PluginThemePreviewPayload> {
        let loaded = self.load_verified_catalog()?;
        let blocklist = self.effective_blocklist_for_catalog(Some(&loaded.doc), false);
        let item = loaded
            .doc
            .entries
            .into_iter()
            .find(|item| item.entry.plugin_id == req.plugin_id)
            .ok_or_else(|| {
                VibexError::validation(
                    "plugin_market_not_found",
                    format!(
                        "plugin `{}` was not found in the marketplace catalog",
                        req.plugin_id
                    ),
                )
            })?;
        if let Some(hit) = match_catalog_item_blocklist(&blocklist, &item) {
            return Err(hit.to_error(req.plugin_id.as_str()));
        }

        let requested_slug = req.theme_slug.trim();

        // Preferred path: download & SHA-256-verify the full `.vbxpkg` archive
        // into `plugins/preview-cache/` so live try-on renders complete Theme
        // Pack v2 wallpapers, decorations, effects, and icon overrides before
        // installation (and warms the verified archive cache for instant
        // "Install & apply").
        let selected_version = select_market_version(&item.versions, req.version.as_deref()).ok();
        if let Some(version_info) = selected_version
            && !version_info.download_url.trim().is_empty()
            && !version_info.sha256.trim().is_empty()
            && let Ok((preview_dir, manifest)) =
                self.stage_marketplace_preview_dir(&item, version_info)
            && let Some(payload) = resolve_theme_preview_from_dir(
                &req.plugin_id,
                &item.entry.slug,
                &manifest.contributes.themes,
                &preview_dir,
                requested_slug,
            )?
        {
            return Ok(payload);
        }

        // Fallback path when the `.vbxpkg` archive is unreachable: fetch the
        // theme JSON and declared Theme Pack v2 visual assets from raw
        // repository mirrors next to `readme_url` so live try-on still renders
        // full wallpapers, decorations, effects, and SVG icon overrides.
        let raw_base = item
            .readme_url
            .as_deref()
            .and_then(|u| u.rsplit_once('/').map(|(prefix, _)| prefix.to_owned()))
            .ok_or_else(|| {
                VibexError::validation(
                    "plugin_theme_preview_unavailable",
                    "marketplace entry does not expose theme preview files",
                )
            })?;
        let raw_bases = raw_preview_mirror_bases(&raw_base);
        let fallback_version = selected_version
            .map(|v| v.version.as_str())
            .unwrap_or(item.entry.latest_version.as_str());

        let allow_default_fallback = requested_slug.is_empty() || requested_slug == item.entry.slug;
        let mut fallback_candidate: Option<(vibex_core::PluginThemeContribution, String, String)> =
            None;

        for contribution in &item.manifest.contributes.themes {
            let Some(bytes) =
                self.fetch_raw_preview_asset(&raw_bases, &contribution.path, 512 * 1024)
            else {
                continue;
            };
            let raw = String::from_utf8_lossy(&bytes).into_owned();
            if !requested_slug.is_empty() && theme_json_contains_slug(&raw, requested_slug) {
                let mut findings = Vec::new();
                validate_plugin_theme_json(&raw, &contribution.path, &mut findings);
                if findings
                    .iter()
                    .any(|f| f.severity == vibex_core::PluginCheckSeverity::Error)
                {
                    return Err(VibexError::validation(
                        "plugin_theme_invalid",
                        "marketplace theme preview failed validation",
                    ));
                }
                let asset_dir = self
                    .stage_raw_theme_v2_assets(
                        &req.plugin_id,
                        fallback_version,
                        &raw_bases,
                        contribution,
                    )
                    .map(|p| p.to_string_lossy().into_owned());
                return Ok(PluginThemePreviewPayload {
                    plugin_id: req.plugin_id,
                    theme_id: format!("{}--{}", item.entry.slug, requested_slug),
                    theme_json: raw,
                    asset_dir,
                    contribution: Some(contribution.clone()),
                });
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
                .any(|f| f.severity == vibex_core::PluginCheckSeverity::Error)
            {
                return Err(VibexError::validation(
                    "plugin_theme_invalid",
                    "marketplace theme preview failed validation",
                ));
            }
            let asset_dir = self
                .stage_raw_theme_v2_assets(
                    &req.plugin_id,
                    fallback_version,
                    &raw_bases,
                    &contribution,
                )
                .map(|p| p.to_string_lossy().into_owned());
            return Ok(PluginThemePreviewPayload {
                plugin_id: req.plugin_id,
                theme_id: format!("{}--{}", item.entry.slug, resolved_slug),
                theme_json: raw,
                asset_dir,
                contribution: Some(contribution),
            });
        }
        Err(VibexError::validation(
            "plugin_theme_invalid",
            format!(
                "theme `{}` was not found in plugin `{}`",
                req.theme_slug, req.plugin_id
            ),
        ))
    }

    // -----------------------------------------------------------------------
    // Install Inspection, Installation, Update Governance & Version Switching
    // -----------------------------------------------------------------------

    pub fn inspect_plugin_install(
        &self,
        req: PluginInstallInspectRequest,
    ) -> VibexResult<PluginInstallPlan> {
        let _ = self.refresh_advisories_and_quarantine_cached(false);
        let conn = self.open_migrated_db()?;

        if let Some(source_uri) = req.source_uri.as_deref() {
            return self.inspect_source_uri_install(&conn, source_uri);
        }

        let plugin_id = req.plugin_id.ok_or_else(|| {
            VibexError::validation(
                "plugin_install_source_missing",
                "either pluginId or sourceUri must be provided",
            )
        })?;
        let loaded = self.load_verified_catalog_cached(false)?;
        let blocklist = self.effective_blocklist_for_catalog(Some(&loaded.doc), false);
        let item = loaded
            .doc
            .entries
            .into_iter()
            .find(|item| item.entry.plugin_id == plugin_id)
            .ok_or_else(|| {
                VibexError::validation(
                    "plugin_market_not_found",
                    format!("plugin `{plugin_id}` was not found in the marketplace catalog"),
                )
            })?;
        if let Some(hit) = match_catalog_item_blocklist(&blocklist, &item) {
            return Err(hit.to_error(plugin_id.as_str()));
        }

        let selected_version = select_market_version(&item.versions, req.version.as_deref())?;
        let mut manifest = item.manifest.clone();
        manifest.version = selected_version.version.clone();
        manifest.min_vibex_version = selected_version.min_vibex_version.clone();

        let existing = PluginRepository::get_plugin(&conn, &plugin_id)?;
        let update_delta = existing
            .as_ref()
            .map(|inst| compute_plugin_update_delta(&inst.manifest, &manifest));
        let advisories = PluginRepository::list_advisories_for_plugin(&conn, &plugin_id)?
            .into_iter()
            .filter(|adv| advisory_matches_version(adv, &selected_version.version))
            .collect();

        Ok(PluginInstallPlan {
            requested_permissions: manifest.capabilities.canonical_keys().into_iter().collect(),
            compatible: is_version_and_nsh_compatible(
                &selected_version.min_vibex_version,
                selected_version
                    .nsh_runtime_version
                    .as_deref()
                    .or(manifest.nsh_runtime_version.as_deref()),
            ),
            source_kind: PluginSourceKind::Marketplace,
            trust_tier: item.entry.trust_tier,
            manifest,
            update_delta,
            advisories,
        })
    }

    fn inspect_source_uri_install(
        &self,
        conn: &vibex_db::DbConnection,
        source_uri: &str,
    ) -> VibexResult<PluginInstallPlan> {
        let trimmed = source_uri.trim();
        let local_path = vibex_core::decode_file_uri_or_path(trimmed);
        let (manifest, source_kind, trust_tier) = if local_path.is_dir() {
            let report = self.check_local_plugin(&local_path)?;
            let manifest = report.manifest.ok_or_else(|| {
                VibexError::validation("plugin_manifest_missing", "plugin manifest missing")
            })?;
            if !report.valid {
                return Err(VibexError::validation(
                    "plugin_manifest_invalid",
                    "local plugin directory failed validation",
                ));
            }
            (
                manifest,
                PluginSourceKind::LocalDirectory,
                PluginTrustTier::LocalDev,
            )
        } else if local_path.is_file() {
            let bytes = read_local_archive_bytes(&local_path)?;
            let staged = self.stage_archive_bytes(&bytes, None)?;
            (
                staged.manifest.clone(),
                PluginSourceKind::LocalDirectory,
                PluginTrustTier::LocalDev,
            )
        } else {
            let bytes =
                self.fetch_public_bytes(trimmed, PLUGIN_MAX_THEME_ARCHIVE_BYTES as usize)?;
            let staged = self.stage_archive_bytes(&bytes, None)?;
            (
                staged.manifest.clone(),
                PluginSourceKind::GitRepository,
                PluginTrustTier::Community,
            )
        };

        let quarantine_only = local_path.is_dir();
        let extra_urls: Vec<&str> = if local_path.is_dir() || local_path.is_file() {
            Vec::new()
        } else {
            vec![trimmed]
        };
        self.assert_not_blocked_by_market_blocklist(
            &manifest,
            &extra_urls,
            quarantine_only,
            false,
        )?;

        let existing = PluginRepository::get_plugin(conn, &manifest.id)?;
        let update_delta = existing
            .as_ref()
            .map(|inst| compute_plugin_update_delta(&inst.manifest, &manifest));
        let advisories = PluginRepository::list_advisories_for_plugin(conn, &manifest.id)?
            .into_iter()
            .filter(|adv| advisory_matches_version(adv, &manifest.version))
            .collect();

        Ok(PluginInstallPlan {
            requested_permissions: manifest.capabilities.canonical_keys().into_iter().collect(),
            compatible: is_manifest_compatible_with_vibex(&manifest),
            source_kind,
            trust_tier,
            manifest,
            update_delta,
            advisories,
        })
    }

    pub fn install_plugin(
        &self,
        req: PluginInstallRequest,
        idempotency_key: Option<&str>,
    ) -> VibexResult<InstalledPlugin> {
        let _ = self.refresh_advisories_and_quarantine_cached(false);

        if let Some(source_uri) = req.source_uri.as_deref() {
            let trimmed = source_uri.trim();
            let local_path = vibex_core::decode_file_uri_or_path(trimmed);
            if local_path.is_dir() {
                return self.attach_local_plugin(PluginLocalAttachRequest {
                    directory: local_path.to_string_lossy().into_owned(),
                    created_by_session_id: None,
                    approved_permissions: req.approved_permissions,
                });
            }
            let (archive_bytes, source_kind, trust_tier) = if local_path.is_file() {
                let bytes = read_local_archive_bytes(&local_path)?;
                (
                    bytes,
                    PluginSourceKind::LocalDirectory,
                    PluginTrustTier::LocalDev,
                )
            } else {
                let bytes =
                    self.fetch_public_bytes(trimmed, PLUGIN_MAX_THEME_ARCHIVE_BYTES as usize)?;
                (
                    bytes,
                    PluginSourceKind::GitRepository,
                    PluginTrustTier::Community,
                )
            };
            return self.install_from_verified_archive(
                &archive_bytes,
                None,
                None,
                None,
                source_kind,
                trust_tier,
                Some(trimmed.to_owned()),
                false,
                &req.approved_permissions,
                idempotency_key,
            );
        }

        let plugin_id = req.plugin_id.ok_or_else(|| {
            VibexError::validation(
                "plugin_install_source_missing",
                "either pluginId or sourceUri must be provided",
            )
        })?;
        let loaded = self.load_verified_catalog_cached(false)?;
        let blocklist = self.effective_blocklist_for_catalog(Some(&loaded.doc), false);
        let item = loaded
            .doc
            .entries
            .into_iter()
            .find(|item| item.entry.plugin_id == plugin_id)
            .ok_or_else(|| {
                VibexError::validation(
                    "plugin_market_not_found",
                    format!("plugin `{plugin_id}` was not found in the marketplace catalog"),
                )
            })?;
        if let Some(hit) = match_catalog_item_blocklist(&blocklist, &item) {
            return Err(hit.to_error(plugin_id.as_str()));
        }
        let version_info = select_market_version(&item.versions, req.version.as_deref())?;
        if version_info.withdrawn {
            return Err(VibexError::validation(
                "plugin_version_withdrawn",
                format!(
                    "plugin `{}` v{} has been withdrawn",
                    plugin_id, version_info.version
                ),
            ));
        }
        if !is_version_and_nsh_compatible(
            &version_info.min_vibex_version,
            version_info
                .nsh_runtime_version
                .as_deref()
                .or(item.manifest.nsh_runtime_version.as_deref()),
        ) {
            return Err(VibexError::capability(
                "plugin_incompatible",
                format!(
                    "plugin `{}` v{} is incompatible with this Vibex or nsh runtime (requires Vibex >= {}, nsh {:?})",
                    plugin_id,
                    version_info.version,
                    version_info.min_vibex_version,
                    version_info
                        .nsh_runtime_version
                        .as_deref()
                        .or(item.manifest.nsh_runtime_version.as_deref())
                ),
            ));
        }
        {
            let conn = self.open_migrated_db()?;
            assert_not_blocked_by_advisory(&conn, &plugin_id, &version_info.version)?;
        }

        let max_bytes = if item.entry.category == PluginCategory::Theme {
            PLUGIN_MAX_THEME_ARCHIVE_BYTES
        } else {
            PLUGIN_MAX_ARCHIVE_BYTES
        } as usize;
        let archive_bytes = self.load_or_fetch_verified_marketplace_archive(
            &plugin_id,
            &version_info.version,
            &version_info.download_url,
            &version_info.sha256,
            max_bytes,
        )?;

        self.install_from_verified_archive(
            &archive_bytes,
            Some(&version_info.sha256),
            Some(&plugin_id),
            Some(&version_info.version),
            PluginSourceKind::Marketplace,
            item.entry.trust_tier,
            item.entry.repository_url.clone(),
            true,
            &req.approved_permissions,
            idempotency_key,
        )
    }

    /// Installs a plugin from raw `.vbxpkg` / `.vbx` / `.zip` / `.tar.gz`
    /// archive bytes uploaded by a local or remote client.
    pub fn install_plugin_archive_bytes(
        &self,
        req: PluginInstallArchiveBytesRequest,
        idempotency_key: Option<&str>,
    ) -> VibexResult<InstalledPlugin> {
        let trimmed_b64 = req.archive_base64.trim();
        if trimmed_b64.is_empty() {
            return Err(VibexError::validation(
                "plugin_archive_empty",
                "plugin archive payload is empty",
            ));
        }
        // Reject oversized base64 payloads before allocating decoded bytes.
        let max_b64_len = PLUGIN_ARCHIVE_UPLOAD_MAX_BYTES
            .div_ceil(3)
            .saturating_mul(4)
            .saturating_add(16);
        if trimmed_b64.len() > max_b64_len {
            return Err(VibexError::validation(
                "plugin_archive_too_large",
                format!(
                    "plugin archive exceeds the maximum upload size of {} bytes",
                    PLUGIN_ARCHIVE_UPLOAD_MAX_BYTES
                ),
            ));
        }
        let archive_bytes = BASE64_STANDARD.decode(trimmed_b64).map_err(|_| {
            VibexError::validation(
                "plugin_archive_invalid_base64",
                "plugin archive payload is not valid base64",
            )
        })?;
        if archive_bytes.is_empty() {
            return Err(VibexError::validation(
                "plugin_archive_empty",
                "plugin archive payload is empty",
            ));
        }
        if archive_bytes.len() > PLUGIN_ARCHIVE_UPLOAD_MAX_BYTES {
            return Err(VibexError::validation(
                "plugin_archive_too_large",
                format!(
                    "plugin archive exceeds the maximum upload size of {} bytes",
                    PLUGIN_ARCHIVE_UPLOAD_MAX_BYTES
                ),
            ));
        }
        let sanitized_name = req
            .file_name
            .trim()
            .rsplit(['/', '\\'])
            .next()
            .filter(|name| !name.is_empty())
            .unwrap_or("uploaded.vbxpkg");
        self.install_from_verified_archive(
            &archive_bytes,
            None,
            None,
            None,
            PluginSourceKind::LocalDirectory,
            PluginTrustTier::LocalDev,
            Some(format!("upload://{sanitized_name}")),
            false,
            &req.approved_permissions,
            idempotency_key,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn install_from_verified_archive(
        &self,
        archive_bytes: &[u8],
        expected_sha256: Option<&str>,
        expected_plugin_id: Option<&PluginId>,
        expected_version: Option<&str>,
        source_kind: PluginSourceKind,
        trust_tier: PluginTrustTier,
        source_uri: Option<String>,
        signature_verified: bool,
        approved_permissions: &[String],
        idempotency_key: Option<&str>,
    ) -> VibexResult<InstalledPlugin> {
        let staged = self.stage_archive_bytes(archive_bytes, expected_sha256)?;
        if let Some(expected_id) = expected_plugin_id
            && staged.manifest.id != *expected_id
        {
            return Err(VibexError::permission(
                "plugin_integrity_failed",
                format!(
                    "archive manifest id `{}` does not match expected plugin `{expected_id}`",
                    staged.manifest.id
                ),
            ));
        }
        if let Some(expected_ver) = expected_version
            && staged.manifest.version != expected_ver
        {
            return Err(VibexError::permission(
                "plugin_integrity_failed",
                format!(
                    "archive manifest version `{}` does not match expected version `{expected_ver}`",
                    staged.manifest.version
                ),
            ));
        }
        ensure_vibex_compatible(&staged.manifest)?;
        let extra_urls: Vec<&str> = source_uri.as_deref().into_iter().collect();
        self.assert_not_blocked_by_market_blocklist(&staged.manifest, &extra_urls, false, false)?;

        let mut conn = self.open_migrated_db()?;
        assert_not_blocked_by_advisory(&conn, &staged.manifest.id, &staged.manifest.version)?;
        if !signature_verified
            && let Some(existing) = PluginRepository::get_plugin(&conn, &staged.manifest.id)?
            && matches!(
                existing.source_kind,
                PluginSourceKind::BuiltIn | PluginSourceKind::Marketplace
            )
        {
            return Err(VibexError::permission(
                "plugin_id_conflict",
                format!(
                    "unsigned archive cannot overwrite existing {:?} plugin `{}`; uninstall it first",
                    existing.source_kind, staged.manifest.id
                ),
            ));
        }
        Self::claim_ledger_action(
            &mut conn,
            idempotency_key,
            &staged.manifest.id,
            PluginActionKind::Install,
        )?;

        let commit_res = (|| -> VibexResult<InstalledPlugin> {
            let (manifest, archive_sha256, dest_dir) = self.commit_staged_to_store(staged)?;
            let now_ms = unix_timestamp_ms();
            let installed = InstalledPlugin {
                plugin_id: manifest.id.clone(),
                slug: manifest.slug.clone(),
                display_name: manifest.name.clone(),
                source_kind,
                trust_tier,
                category: manifest.category,
                lifecycle_state: PluginLifecycleState::Enabled,
                installed_version: manifest.version.clone(),
                pinned_version: None,
                auto_update_policy: PluginAutoUpdatePolicy::Default,
                expose_tools_to_agents: default_expose_tools(&manifest),
                idle_keep_forever: false,
                source_uri,
                created_by_session_id: None,
                active_content_sha256: archive_sha256.clone(),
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
                content_sha256: archive_sha256,
                install_dir: dest_dir.to_string_lossy().into_owned(),
                signature_verified,
                manifest: manifest.clone(),
                installed_at_ms: now_ms,
            };
            PluginRepository::upsert_plugin(&conn, &installed)?;
            PluginRepository::upsert_version(&conn, &version_rec)?;
            let grants = build_permission_grants(&manifest, approved_permissions);
            if !grants.is_empty() {
                PluginRepository::set_permissions(
                    &mut conn,
                    &manifest.id,
                    &grants,
                    &manifest.version,
                    now_ms,
                )?;
            }
            sync_plugin_layer1_resources(&conn, &installed, Some(&dest_dir))?;
            Ok(installed)
        })();

        match commit_res {
            Ok(installed) => {
                Self::settle_ledger_action(
                    &conn,
                    idempotency_key,
                    PluginActionStatus::Succeeded,
                    None,
                );
                Ok(installed)
            }
            Err(err) => {
                Self::settle_ledger_action(
                    &conn,
                    idempotency_key,
                    PluginActionStatus::Failed,
                    Some(&err.code),
                );
                Err(err)
            }
        }
    }

    pub fn check_plugin_updates(&self) -> VibexResult<PluginUpdateCheckResponse> {
        let blocked_by_advisory = self.refresh_advisories_and_quarantine_cached(true)?;
        let loaded = self.load_verified_catalog_cached(true)?;
        let blocklist = self.effective_blocklist_for_catalog(Some(&loaded.doc), false);
        let candidates =
            self.compute_update_candidates_from_catalog(loaded.doc.entries, &blocklist)?;

        Ok(PluginUpdateCheckResponse {
            candidates,
            blocked_by_advisory,
            checked_at_ms: unix_timestamp_ms(),
        })
    }

    /// Runs one background governance pass: refreshes signed advisories and
    /// quarantines affected plugins, then checks for marketplace updates and
    /// silently applies only safe `auto_eligible` updates (unpinned, zero
    /// escalated permissions, permitted by auto-update policy & trust tier).
    ///
    /// Performs zero network I/O when no plugins are installed.
    pub fn poll_and_apply_auto_updates(&self) -> VibexResult<PluginAutoUpdatePollResult> {
        let initial_installed = {
            let conn = self.open_migrated_db()?;
            PluginRepository::list_plugins(&conn)?
        };
        if initial_installed.is_empty() {
            return Ok(PluginAutoUpdatePollResult::default());
        }

        let advisory_outcome = self.refresh_advisories_and_quarantine_inner(true)?;

        // Check whether any non-local, non-advisory-disabled plugins exist
        // before fetching catalog.v1.json for update evaluation.
        let has_updatable = {
            let conn = self.open_migrated_db()?;
            PluginRepository::list_plugins(&conn)?
                .into_iter()
                .any(|plugin| {
                    !matches!(
                        plugin.source_kind,
                        PluginSourceKind::LocalDirectory | PluginSourceKind::AiAuthored
                    ) && plugin.lifecycle_state != PluginLifecycleState::DisabledByAdvisory
                })
        };
        if !has_updatable {
            return Ok(PluginAutoUpdatePollResult {
                checked_remote: true,
                newly_quarantined: advisory_outcome.newly_quarantined,
                ..Default::default()
            });
        }

        let loaded = self.load_verified_catalog_cached(true)?;
        let blocklist = self.effective_blocklist_for_catalog(Some(&loaded.doc), false);
        let candidates =
            self.compute_update_candidates_from_catalog(loaded.doc.entries, &blocklist)?;

        let mut applied_updates = Vec::new();
        let mut pending_candidates = Vec::new();
        let mut failed_updates = BTreeMap::new();

        for candidate in candidates {
            if candidate.auto_eligible {
                match self.update_plugin(
                    PluginUpdateRequest {
                        plugin_id: candidate.plugin_id.clone(),
                        target_version: Some(candidate.target_version.clone()),
                        approved_new_permissions: false,
                    },
                    None,
                ) {
                    Ok(updated) => applied_updates.push(updated),
                    Err(err) => {
                        failed_updates.insert(candidate.plugin_id.as_str().to_owned(), err.code);
                        pending_candidates.push(candidate);
                    }
                }
            } else {
                pending_candidates.push(candidate);
            }
        }

        Ok(PluginAutoUpdatePollResult {
            checked_remote: true,
            newly_quarantined: advisory_outcome.newly_quarantined,
            applied_updates,
            pending_candidates,
            failed_updates,
        })
    }

    fn compute_update_candidates_from_catalog(
        &self,
        catalog_entries: Vec<SignedCatalogItem>,
        blocklist: &PluginBlocklist,
    ) -> VibexResult<Vec<PluginUpdateCandidate>> {
        let conn = self.open_migrated_db()?;
        let installed_list = PluginRepository::list_plugins(&conn)?;
        let advisories = PluginRepository::list_advisories(&conn)?;

        let catalog_by_id: BTreeMap<PluginId, SignedCatalogItem> = catalog_entries
            .into_iter()
            .filter(|item| match_catalog_item_blocklist(blocklist, item).is_none())
            .map(|item| (item.entry.plugin_id.clone(), item))
            .collect();

        let mut candidates = Vec::new();
        for installed in installed_list {
            if matches!(
                installed.source_kind,
                PluginSourceKind::LocalDirectory | PluginSourceKind::AiAuthored
            ) || installed.lifecycle_state == PluginLifecycleState::DisabledByAdvisory
            {
                continue;
            }
            let Some(item) = catalog_by_id.get(&installed.plugin_id) else {
                continue;
            };
            let Ok(current_ver) = Version::parse(&installed.installed_version) else {
                continue;
            };
            let best_compatible = item
                .versions
                .iter()
                .filter(|v| {
                    !v.withdrawn
                        && is_version_and_nsh_compatible(
                            &v.min_vibex_version,
                            v.nsh_runtime_version
                                .as_deref()
                                .or(item.manifest.nsh_runtime_version.as_deref()),
                        )
                        && !advisories.iter().any(|adv| {
                            adv.plugin_id == installed.plugin_id
                                && advisory_matches_version(adv, &v.version)
                        })
                })
                .filter_map(|v| Version::parse(&v.version).ok().map(|parsed| (parsed, v)))
                .filter(|(parsed, _)| parsed > &current_ver)
                .max_by(|(a, _), (b, _)| a.cmp(b));

            let Some((_, target)) = best_compatible else {
                continue;
            };
            let mut candidate_manifest = item.manifest.clone();
            candidate_manifest.version = target.version.clone();
            let delta = compute_plugin_update_delta(&installed.manifest, &candidate_manifest);

            let auto_eligible = installed.pinned_version.is_none()
                && !delta.has_escalated_permissions
                && match installed.auto_update_policy {
                    PluginAutoUpdatePolicy::Manual => false,
                    PluginAutoUpdatePolicy::Auto => true,
                    PluginAutoUpdatePolicy::Default => matches!(
                        installed.trust_tier,
                        PluginTrustTier::Official | PluginTrustTier::Verified
                    ),
                };

            candidates.push(PluginUpdateCandidate {
                plugin_id: installed.plugin_id.clone(),
                current_version: installed.installed_version.clone(),
                target_version: target.version.clone(),
                market_latest_version: item.entry.latest_version.clone(),
                delta,
                auto_eligible,
            });
        }

        Ok(candidates)
    }

    /// Reads already-verified marketplace catalog entries from memory or disk
    /// cache without performing any network request, excluding entries matched
    /// by the cached official marketplace blocklist.
    pub(crate) fn cached_market_entries(&self) -> Option<Vec<PluginMarketEntry>> {
        let blocklist = self.cached_blocklist_offline();
        let slot = market_cache_slot(&self.market_cache_key());
        {
            let guard = slot.catalog.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(cached) = &*guard {
                let mut merged = blocklist;
                merged.merge(&cached.doc.blocklist);
                return Some(
                    cached
                        .doc
                        .entries
                        .iter()
                        .filter(|item| match_catalog_item_blocklist(&merged, item).is_none())
                        .map(|item| item.entry.clone())
                        .collect(),
                );
            }
        }
        self.read_verified_cache::<SignedCatalogDocument>("catalog.v1.json")
            .ok()
            .filter(|doc| doc.schema_version == PLUGIN_CATALOG_SCHEMA_VERSION)
            .map(|doc| {
                let mut merged = blocklist;
                merged.merge(&doc.blocklist);
                doc.entries
                    .into_iter()
                    .filter(|item| match_catalog_item_blocklist(&merged, item).is_none())
                    .map(|item| item.entry)
                    .collect()
            })
    }

    pub fn update_plugin(
        &self,
        req: PluginUpdateRequest,
        idempotency_key: Option<&str>,
    ) -> VibexResult<InstalledPlugin> {
        let _ = self.refresh_advisories_and_quarantine_cached(false);
        let loaded = self.load_verified_catalog_cached(false)?;
        let blocklist = self.effective_blocklist_for_catalog(Some(&loaded.doc), false);
        let mut conn = self.open_migrated_db()?;
        let installed = PluginRepository::get_plugin(&conn, &req.plugin_id)?.ok_or_else(|| {
            VibexError::validation(
                "plugin_not_found",
                format!("plugin `{}` is not installed", req.plugin_id),
            )
        })?;
        let existing_permissions = PluginRepository::list_permissions(&conn, &req.plugin_id)?;
        let item = loaded
            .doc
            .entries
            .into_iter()
            .find(|entry| entry.entry.plugin_id == req.plugin_id)
            .ok_or_else(|| {
                VibexError::validation(
                    "plugin_market_not_found",
                    format!(
                        "plugin `{}` was not found in the marketplace catalog",
                        req.plugin_id
                    ),
                )
            })?;
        if let Some(hit) = match_catalog_item_blocklist(&blocklist, &item) {
            return Err(hit.to_error(req.plugin_id.as_str()));
        }
        let target = select_market_version(&item.versions, req.target_version.as_deref())?;
        if target.withdrawn {
            return Err(VibexError::validation(
                "plugin_version_withdrawn",
                format!("target version `{}` has been withdrawn", target.version),
            ));
        }
        assert_not_blocked_by_advisory(&conn, &req.plugin_id, &target.version)?;

        let max_bytes = if installed.category == PluginCategory::Theme {
            PLUGIN_MAX_THEME_ARCHIVE_BYTES
        } else {
            PLUGIN_MAX_ARCHIVE_BYTES
        } as usize;
        let archive_bytes = self.load_or_fetch_verified_marketplace_archive(
            &req.plugin_id,
            &target.version,
            &target.download_url,
            &target.sha256,
            max_bytes,
        )?;
        let staged = self.stage_archive_bytes(&archive_bytes, Some(&target.sha256))?;
        if staged.manifest.id != req.plugin_id || staged.manifest.version != target.version {
            return Err(VibexError::permission(
                "plugin_integrity_failed",
                format!(
                    "update archive manifest `{}@{}` does not match target `{}@{}`",
                    staged.manifest.id, staged.manifest.version, req.plugin_id, target.version
                ),
            ));
        }
        ensure_vibex_compatible(&staged.manifest)?;

        let delta = compute_plugin_update_delta(&installed.manifest, &staged.manifest);
        if delta.has_escalated_permissions && !req.approved_new_permissions {
            return Err(VibexError::permission(
                "plugin_permission_escalation_required",
                format!(
                    "updating `{}` to v{} adds new permissions ({}) and requires explicit approval",
                    req.plugin_id,
                    staged.manifest.version,
                    delta.added_permissions.join(", ")
                ),
            ));
        }

        Self::claim_ledger_action(
            &mut conn,
            idempotency_key,
            &req.plugin_id,
            PluginActionKind::Update,
        )?;
        let res = (|| -> VibexResult<InstalledPlugin> {
            let (manifest, archive_sha256, dest_dir) = self.commit_staged_to_store(staged)?;
            let now_ms = unix_timestamp_ms();
            let version_rec = PluginVersionRecord {
                plugin_id: manifest.id.clone(),
                version: manifest.version.clone(),
                content_sha256: archive_sha256,
                install_dir: dest_dir.to_string_lossy().into_owned(),
                signature_verified: true,
                manifest: manifest.clone(),
                installed_at_ms: now_ms,
            };
            let updated = PluginRepository::atomic_switch_active_version(
                &mut conn,
                &version_rec,
                installed.pinned_version.as_deref(),
                now_ms,
            )?;
            let grants = merge_permission_grants_for_upgrade(
                &existing_permissions,
                &manifest,
                &delta,
                req.approved_new_permissions,
            );
            if !grants.is_empty() {
                PluginRepository::set_permissions(
                    &mut conn,
                    &manifest.id,
                    &grants,
                    &manifest.version,
                    now_ms,
                )?;
            }
            sync_plugin_layer1_resources(&conn, &updated, Some(&dest_dir))?;
            Ok(updated)
        })();

        match res {
            Ok(updated) => {
                Self::settle_ledger_action(
                    &conn,
                    idempotency_key,
                    PluginActionStatus::Succeeded,
                    None,
                );
                Ok(updated)
            }
            Err(err) => {
                Self::settle_ledger_action(
                    &conn,
                    idempotency_key,
                    PluginActionStatus::Failed,
                    Some(&err.code),
                );
                Err(err)
            }
        }
    }

    pub fn switch_plugin_version(
        &self,
        req: PluginSwitchVersionRequest,
        idempotency_key: Option<&str>,
    ) -> VibexResult<InstalledPlugin> {
        let _ = self.refresh_advisories_and_quarantine_cached(false);
        let mut conn = self.open_migrated_db()?;
        let installed = PluginRepository::get_plugin(&conn, &req.plugin_id)?.ok_or_else(|| {
            VibexError::validation(
                "plugin_not_found",
                format!("plugin `{}` is not installed", req.plugin_id),
            )
        })?;
        assert_not_blocked_by_advisory(&conn, &req.plugin_id, &req.target_version)?;

        let existing_settings = PluginRepository::list_settings(&conn, &req.plugin_id)?;
        let existing_permissions = PluginRepository::list_permissions(&conn, &req.plugin_id)?;
        let local_versions = PluginRepository::list_versions(&conn, &req.plugin_id)?;

        // Prefer already-staged local version record if its install_dir still exists.
        if let Some(existing_ver) = local_versions
            .into_iter()
            .find(|v| v.version == req.target_version && Path::new(&v.install_dir).is_dir())
        {
            ensure_vibex_compatible(&existing_ver.manifest)?;
            validate_settings_compatible_with_manifest(&existing_settings, &existing_ver.manifest)?;
            let delta = compute_plugin_update_delta(&installed.manifest, &existing_ver.manifest);
            if delta.has_escalated_permissions && !req.approved_new_permissions {
                return Err(VibexError::permission(
                    "plugin_permission_escalation_required",
                    "switching to this version adds new permissions and requires explicit approval",
                ));
            }
            Self::claim_ledger_action(
                &mut conn,
                idempotency_key,
                &req.plugin_id,
                PluginActionKind::SwitchVersion,
            )?;
            let now_ms = unix_timestamp_ms();
            let updated = PluginRepository::atomic_switch_active_version(
                &mut conn,
                &existing_ver,
                Some(req.target_version.as_str()),
                now_ms,
            )?;
            let grants = merge_permission_grants_for_upgrade(
                &existing_permissions,
                &existing_ver.manifest,
                &delta,
                req.approved_new_permissions,
            );
            if !grants.is_empty() {
                PluginRepository::set_permissions(
                    &mut conn,
                    &existing_ver.manifest.id,
                    &grants,
                    &existing_ver.manifest.version,
                    now_ms,
                )?;
            }
            sync_plugin_layer1_resources(
                &conn,
                &updated,
                Some(Path::new(&existing_ver.install_dir)),
            )?;
            Self::settle_ledger_action(&conn, idempotency_key, PluginActionStatus::Succeeded, None);
            return Ok(updated);
        }

        // Otherwise download the historical release from the verified marketplace catalog.
        let loaded = self.load_verified_catalog_cached(false)?;
        let blocklist = self.effective_blocklist_for_catalog(Some(&loaded.doc), false);
        let item = loaded
            .doc
            .entries
            .into_iter()
            .find(|entry| entry.entry.plugin_id == req.plugin_id)
            .ok_or_else(|| {
                VibexError::validation(
                    "plugin_market_not_found",
                    format!(
                        "plugin `{}` was not found in the marketplace catalog",
                        req.plugin_id
                    ),
                )
            })?;
        if let Some(hit) = match_catalog_item_blocklist(&blocklist, &item) {
            return Err(hit.to_error(req.plugin_id.as_str()));
        }
        let target = select_market_version(&item.versions, Some(&req.target_version))?;
        if target.withdrawn {
            return Err(VibexError::validation(
                "plugin_version_withdrawn",
                format!("version `{}` has been withdrawn", req.target_version),
            ));
        }
        let max_bytes = if installed.category == PluginCategory::Theme {
            PLUGIN_MAX_THEME_ARCHIVE_BYTES
        } else {
            PLUGIN_MAX_ARCHIVE_BYTES
        } as usize;
        let archive_bytes = self.load_or_fetch_verified_marketplace_archive(
            &req.plugin_id,
            &target.version,
            &target.download_url,
            &target.sha256,
            max_bytes,
        )?;
        let staged = self.stage_archive_bytes(&archive_bytes, Some(&target.sha256))?;
        if staged.manifest.id != req.plugin_id || staged.manifest.version != target.version {
            return Err(VibexError::permission(
                "plugin_integrity_failed",
                format!(
                    "target archive manifest `{}@{}` does not match requested `{}@{}`",
                    staged.manifest.id, staged.manifest.version, req.plugin_id, target.version
                ),
            ));
        }
        ensure_vibex_compatible(&staged.manifest)?;
        validate_settings_compatible_with_manifest(&existing_settings, &staged.manifest)?;

        let delta = compute_plugin_update_delta(&installed.manifest, &staged.manifest);
        if delta.has_escalated_permissions && !req.approved_new_permissions {
            return Err(VibexError::permission(
                "plugin_permission_escalation_required",
                "switching to this version adds new permissions and requires explicit approval",
            ));
        }

        Self::claim_ledger_action(
            &mut conn,
            idempotency_key,
            &req.plugin_id,
            PluginActionKind::SwitchVersion,
        )?;
        let (manifest, archive_sha256, dest_dir) = self.commit_staged_to_store(staged)?;
        let now_ms = unix_timestamp_ms();
        let version_rec = PluginVersionRecord {
            plugin_id: manifest.id.clone(),
            version: manifest.version.clone(),
            content_sha256: archive_sha256,
            install_dir: dest_dir.to_string_lossy().into_owned(),
            signature_verified: true,
            manifest: manifest.clone(),
            installed_at_ms: now_ms,
        };
        let updated = PluginRepository::atomic_switch_active_version(
            &mut conn,
            &version_rec,
            Some(req.target_version.as_str()),
            now_ms,
        )?;
        let grants = merge_permission_grants_for_upgrade(
            &existing_permissions,
            &manifest,
            &delta,
            req.approved_new_permissions,
        );
        if !grants.is_empty() {
            PluginRepository::set_permissions(
                &mut conn,
                &manifest.id,
                &grants,
                &manifest.version,
                now_ms,
            )?;
        }
        sync_plugin_layer1_resources(&conn, &updated, Some(&dest_dir))?;
        Self::settle_ledger_action(&conn, idempotency_key, PluginActionStatus::Succeeded, None);
        Ok(updated)
    }

    // -----------------------------------------------------------------------
    // Signed Static Catalog & Advisory Fetch + Verification + Quarantine
    // -----------------------------------------------------------------------

    fn market_cache_key(&self) -> MarketCacheKey {
        MarketCacheKey {
            cache_root: self.cache_root(),
            endpoints: self.catalog_endpoints.clone(),
            public_key_b64: self.catalog_public_key_b64.clone(),
        }
    }

    fn load_verified_catalog(&self) -> VibexResult<LoadedCatalog> {
        self.load_verified_catalog_cached(false)
    }

    fn load_verified_catalog_cached(&self, force_refresh: bool) -> VibexResult<LoadedCatalog> {
        let slot = market_cache_slot(&self.market_cache_key());
        let mut guard = slot.catalog.lock().unwrap_or_else(|e| e.into_inner());
        if !force_refresh
            && let Some(cached) = &*guard
            && cached.fetched_at.elapsed()
                < if cached.stale {
                    STALE_FALLBACK_RETRY_BACKOFF
                } else {
                    CATALOG_MEMORY_CACHE_TTL
                }
        {
            return Ok(LoadedCatalog {
                doc: cached.doc.clone(),
                stale: cached.stale,
            });
        }

        // On cold process startup, reuse a recently fetched & Ed25519-verified
        // disk catalog (< CATALOG_MEMORY_CACHE_TTL old) immediately instead of
        // blocking the first marketplace open on a network round-trip.
        if !force_refresh
            && guard.is_none()
            && let Some(doc) = self.read_verified_cache_if_fresh::<SignedCatalogDocument>(
                "catalog.v1.json",
                CATALOG_MEMORY_CACHE_TTL,
            )
            && doc.schema_version == PLUGIN_CATALOG_SCHEMA_VERSION
        {
            let stale =
                unix_timestamp_ms().saturating_sub(doc.generated_at_ms) > PLUGIN_CATALOG_MAX_AGE_MS;
            if !stale {
                *guard = Some(CachedCatalogEntry {
                    doc: doc.clone(),
                    stale: false,
                    fetched_at: Instant::now(),
                });
                return Ok(LoadedCatalog { doc, stale: false });
            }
        }

        let mut last_error: Option<VibexError> = None;
        for base in &self.catalog_endpoints {
            let trimmed = base.trim_end_matches('/');
            match self.fetch_signed_feed::<SignedCatalogDocument>(
                trimmed,
                "catalog.v1.json",
                MAX_CATALOG_BYTES,
            ) {
                Ok((raw_json, raw_sig, doc)) => {
                    if doc.schema_version != PLUGIN_CATALOG_SCHEMA_VERSION {
                        last_error = Some(VibexError::permission(
                            "plugin_catalog_untrusted",
                            format!("unexpected catalog schemaVersion `{}`", doc.schema_version),
                        ));
                        continue;
                    }
                    let _ = self.write_verified_cache("catalog.v1.json", &raw_json, &raw_sig);
                    let stale = unix_timestamp_ms().saturating_sub(doc.generated_at_ms)
                        > PLUGIN_CATALOG_MAX_AGE_MS;
                    *guard = Some(CachedCatalogEntry {
                        doc: doc.clone(),
                        stale,
                        fetched_at: Instant::now(),
                    });
                    return Ok(LoadedCatalog { doc, stale });
                }
                Err(err) => {
                    eprintln!(
                        "[vibex-plugin-market] catalog endpoint `{trimmed}/catalog.v1.json` failed ({}): {}",
                        err.code, err.message
                    );
                    last_error = Some(err);
                }
            }
        }

        // Fall back to the last verified in-memory or on-disk cache if mirrors are unreachable.
        if let Some(cached) = &*guard {
            return Ok(LoadedCatalog {
                doc: cached.doc.clone(),
                stale: true,
            });
        }
        if let Ok(doc) = self.read_verified_cache::<SignedCatalogDocument>("catalog.v1.json")
            && doc.schema_version == PLUGIN_CATALOG_SCHEMA_VERSION
        {
            *guard = Some(CachedCatalogEntry {
                doc: doc.clone(),
                stale: true,
                fetched_at: Instant::now(),
            });
            return Ok(LoadedCatalog { doc, stale: true });
        }

        Err(last_error.unwrap_or_else(|| {
            remote_err(
                "plugin_catalog_unreachable",
                "unable to reach any plugin marketplace catalog endpoint",
            )
        }))
    }

    pub fn refresh_advisories_and_quarantine(&self) -> VibexResult<Vec<PluginAdvisory>> {
        self.refresh_advisories_and_quarantine_inner(true)
            .map(|res| res.matched_advisories)
    }

    /// Runs one background security advisory check and quarantines any matching
    /// installed plugins. Performs zero network I/O when no plugins are
    /// installed.
    pub fn poll_advisories_and_quarantine(&self) -> VibexResult<PluginAdvisoryPollResult> {
        let conn = self.open_migrated_db()?;
        let installed = PluginRepository::list_plugins(&conn)?;
        if installed.is_empty() {
            return Ok(PluginAdvisoryPollResult::default());
        }
        drop(conn);
        self.refresh_advisories_and_quarantine_inner(true)
    }

    fn refresh_advisories_and_quarantine_cached(
        &self,
        force_refresh: bool,
    ) -> VibexResult<Vec<PluginAdvisory>> {
        self.refresh_advisories_and_quarantine_inner(force_refresh)
            .map(|res| res.matched_advisories)
    }

    fn refresh_advisories_and_quarantine_inner(
        &self,
        force_refresh: bool,
    ) -> VibexResult<PluginAdvisoryPollResult> {
        let slot = market_cache_slot(&self.market_cache_key());
        let advisories = {
            let mut guard = slot.advisories.lock().unwrap_or_else(|e| e.into_inner());
            if !force_refresh
                && let Some(cached) = &*guard
                && cached.fetched_at.elapsed() < ADVISORY_MEMORY_CACHE_TTL
            {
                cached.advisories.clone()
            } else {
                let mut fetched_doc: Option<SignedAdvisoriesDocument> = None;
                for base in &self.catalog_endpoints {
                    let trimmed = base.trim_end_matches('/');
                    if let Ok((raw_json, raw_sig, doc)) = self
                        .fetch_signed_feed::<SignedAdvisoriesDocument>(
                            trimmed,
                            "advisories.v1.json",
                            MAX_ADVISORIES_BYTES,
                        )
                        && doc.schema_version == PLUGIN_ADVISORIES_SCHEMA_VERSION
                    {
                        let _ =
                            self.write_verified_cache("advisories.v1.json", &raw_json, &raw_sig);
                        fetched_doc = Some(doc);
                        break;
                    }
                }

                if let Some(doc) = fetched_doc {
                    let mut conn = self.open_migrated_db()?;
                    PluginRepository::replace_advisories(&mut conn, &doc.advisories)?;
                    *guard = Some(CachedAdvisoriesEntry {
                        advisories: doc.advisories.clone(),
                        fetched_at: Instant::now(),
                    });
                    doc.advisories
                } else {
                    let conn = self.open_migrated_db()?;
                    PluginRepository::list_advisories(&conn)?
                }
            }
        };

        let blocklist = self.effective_blocklist_for_catalog(None, force_refresh);
        let conn = self.open_migrated_db()?;
        let installed = PluginRepository::list_plugins(&conn)?;
        let mut matched_advisories = Vec::new();
        let mut newly_quarantined = Vec::new();
        let now_ms = unix_timestamp_ms();
        for plugin in installed {
            if let Some(hit) = advisories.iter().find(|adv| {
                adv.plugin_id == plugin.plugin_id
                    && advisory_matches_version(adv, &plugin.installed_version)
            }) {
                matched_advisories.push(hit.clone());
                if plugin.lifecycle_state != PluginLifecycleState::DisabledByAdvisory {
                    PluginRepository::set_lifecycle_state(
                        &conn,
                        &plugin.plugin_id,
                        PluginLifecycleState::DisabledByAdvisory,
                        Some("plugin_blocked_by_advisory"),
                        Some(&format!("{}: {}", hit.advisory_id, hit.reason)),
                        now_ms,
                    )?;
                    PluginMcpSessionPool::global().evict_plugin(&plugin.plugin_id);
                    let mut disabled = plugin.clone();
                    disabled.lifecycle_state = PluginLifecycleState::DisabledByAdvisory;
                    sync_plugin_layer1_resources(&conn, &disabled, None)?;
                    newly_quarantined.push(hit.clone());
                }
                continue;
            }

            let extra_urls: Vec<&str> = plugin.source_uri.as_deref().into_iter().collect();
            if let Some(bl_hit) =
                match_manifest_blocklist(&blocklist, &plugin.manifest, &extra_urls)
                && bl_hit.action == PluginBlockAction::Quarantine
            {
                let synthetic_advisory = PluginAdvisory {
                    advisory_id: format!("BLOCKLIST:{}", bl_hit.matched_value),
                    plugin_id: plugin.plugin_id.clone(),
                    affected_version_range: "*".to_owned(),
                    severity: PluginAdvisorySeverity::Critical,
                    reason: bl_hit.reason.clone(),
                    reference_url: bl_hit.reference_url.clone(),
                    fetched_at_ms: now_ms,
                };
                matched_advisories.push(synthetic_advisory.clone());
                if plugin.lifecycle_state != PluginLifecycleState::DisabledByAdvisory {
                    PluginRepository::set_lifecycle_state(
                        &conn,
                        &plugin.plugin_id,
                        PluginLifecycleState::DisabledByAdvisory,
                        Some("plugin_blocked_by_blocklist"),
                        Some(&format!(
                            "Blocked by official marketplace blocklist ({}): {}",
                            bl_hit.matched_value, bl_hit.reason
                        )),
                        now_ms,
                    )?;
                    PluginMcpSessionPool::global().evict_plugin(&plugin.plugin_id);
                    let mut disabled = plugin.clone();
                    disabled.lifecycle_state = PluginLifecycleState::DisabledByAdvisory;
                    sync_plugin_layer1_resources(&conn, &disabled, None)?;
                    newly_quarantined.push(synthetic_advisory);
                }
            }
        }
        Ok(PluginAdvisoryPollResult {
            checked_remote: true,
            matched_advisories,
            newly_quarantined,
        })
    }

    /// Loads the Ed25519-signed official marketplace blocklist
    /// (`blocklist.v1.json` + `blocklist.v1.json.sig`) with in-memory TTL and
    /// anti-downgrade verified disk fallback.
    pub fn load_verified_blocklist(&self, force_refresh: bool) -> PluginBlocklist {
        self.load_verified_blocklist_cached(force_refresh)
    }

    fn load_verified_blocklist_cached(&self, force_refresh: bool) -> PluginBlocklist {
        let slot = market_cache_slot(&self.market_cache_key());
        let mut guard = slot.blocklist.lock().unwrap_or_else(|e| e.into_inner());
        if !force_refresh
            && let Some(cached) = &*guard
            && cached.fetched_at.elapsed()
                < if cached.stale {
                    STALE_FALLBACK_RETRY_BACKOFF
                } else {
                    BLOCKLIST_MEMORY_CACHE_TTL
                }
        {
            return cached.blocklist.clone();
        }

        if !force_refresh
            && guard.is_none()
            && let Some(doc) = self.read_verified_cache_if_fresh::<PluginBlocklistDocument>(
                "blocklist.v1.json",
                BLOCKLIST_MEMORY_CACHE_TTL,
            )
            && doc.schema_version == PLUGIN_BLOCKLIST_SCHEMA_VERSION
        {
            *guard = Some(CachedBlocklistEntry {
                blocklist: doc.blocklist.clone(),
                stale: false,
                fetched_at: Instant::now(),
            });
            return doc.blocklist;
        }

        for base in &self.catalog_endpoints {
            let trimmed = base.trim_end_matches('/');
            if let Ok((raw_json, raw_sig, doc)) = self.fetch_signed_feed::<PluginBlocklistDocument>(
                trimmed,
                "blocklist.v1.json",
                MAX_BLOCKLIST_BYTES,
            ) && doc.schema_version == PLUGIN_BLOCKLIST_SCHEMA_VERSION
            {
                let _ = self.write_verified_cache("blocklist.v1.json", &raw_json, &raw_sig);
                *guard = Some(CachedBlocklistEntry {
                    blocklist: doc.blocklist.clone(),
                    stale: false,
                    fetched_at: Instant::now(),
                });
                return doc.blocklist;
            }
        }

        // Anti-downgrade fallback: retain the last verified in-memory or
        // on-disk blocklist when mirrors are unreachable or do not host
        // `blocklist.v1.json` yet.
        if let Some(cached) = &*guard {
            return cached.blocklist.clone();
        }
        if let Ok(doc) = self.read_verified_cache::<PluginBlocklistDocument>("blocklist.v1.json")
            && doc.schema_version == PLUGIN_BLOCKLIST_SCHEMA_VERSION
        {
            *guard = Some(CachedBlocklistEntry {
                blocklist: doc.blocklist.clone(),
                stale: true,
                fetched_at: Instant::now(),
            });
            return doc.blocklist;
        }

        let empty = PluginBlocklist::default();
        *guard = Some(CachedBlocklistEntry {
            blocklist: empty.clone(),
            stale: true,
            fetched_at: Instant::now(),
        });
        empty
    }

    fn effective_blocklist_for_catalog(
        &self,
        catalog_doc: Option<&SignedCatalogDocument>,
        force_refresh: bool,
    ) -> PluginBlocklist {
        let mut merged = self.load_verified_blocklist_cached(force_refresh);
        if let Some(doc) = catalog_doc {
            merged.merge(&doc.blocklist);
        } else {
            let inline = self.cached_catalog_inline_blocklist();
            merged.merge(&inline);
        }
        merged
    }

    fn cached_catalog_inline_blocklist(&self) -> PluginBlocklist {
        let slot = market_cache_slot(&self.market_cache_key());
        if let Ok(guard) = slot.catalog.lock()
            && let Some(cached) = &*guard
        {
            return cached.doc.blocklist.clone();
        }
        self.read_verified_cache::<SignedCatalogDocument>("catalog.v1.json")
            .ok()
            .filter(|doc| doc.schema_version == PLUGIN_CATALOG_SCHEMA_VERSION)
            .map(|doc| doc.blocklist)
            .unwrap_or_default()
    }

    pub(crate) fn cached_blocklist_offline(&self) -> PluginBlocklist {
        let mut merged = {
            let slot = market_cache_slot(&self.market_cache_key());
            if let Ok(guard) = slot.blocklist.lock()
                && let Some(cached) = &*guard
            {
                cached.blocklist.clone()
            } else {
                self.read_verified_cache::<PluginBlocklistDocument>("blocklist.v1.json")
                    .ok()
                    .filter(|doc| doc.schema_version == PLUGIN_BLOCKLIST_SCHEMA_VERSION)
                    .map(|doc| doc.blocklist)
                    .unwrap_or_default()
            }
        };
        merged.merge(&self.cached_catalog_inline_blocklist());
        merged
    }

    pub(crate) fn assert_not_blocked_by_market_blocklist(
        &self,
        manifest: &PluginManifest,
        extra_urls: &[&str],
        quarantine_only: bool,
        force_refresh: bool,
    ) -> VibexResult<()> {
        let blocklist = if quarantine_only && !force_refresh {
            self.cached_blocklist_offline()
        } else {
            self.effective_blocklist_for_catalog(None, force_refresh)
        };
        if let Some(hit) = match_manifest_blocklist(&blocklist, manifest, extra_urls)
            && (!quarantine_only || hit.action == PluginBlockAction::Quarantine)
        {
            return Err(hit.to_error(manifest.id.as_str()));
        }
        Ok(())
    }

    pub(crate) fn assert_public_publish_not_blocked(
        &self,
        plugin_id: &PluginId,
        manifest_publisher: Option<&str>,
        github_handle: Option<&str>,
        repo_urls: &[&str],
        is_public: bool,
    ) -> VibexResult<()> {
        let blocklist = self.effective_blocklist_for_catalog(None, false);
        if let Some(hit) = blocklist.match_target(&PluginBlockTarget {
            plugin_id: plugin_id.as_str(),
            publisher: github_handle,
            manifest_publisher,
            repository_urls: repo_urls,
        }) && (is_public || hit.action == PluginBlockAction::Quarantine)
        {
            return Err(hit.to_error(plugin_id.as_str()));
        }
        Ok(())
    }

    /// Fetches a signed static marketplace feed atomically.
    ///
    /// Prefers the single-file signed envelope (`<stem>.signed.json`) so CDNs
    /// cache payload and Ed25519 signature together with zero cache-skew
    /// window, falling back to the legacy dual-file `<name>` + `<name>.sig`
    /// pair ONLY when the envelope returns HTTP 404 (older mirrors/tests).
    /// Tampered or malformed envelopes are rejected outright without downgrade.
    fn fetch_signed_feed<T: serde::de::DeserializeOwned>(
        &self,
        base_url: &str,
        file_name: &str,
        max_bytes: usize,
    ) -> VibexResult<(Vec<u8>, Vec<u8>, T)> {
        let trimmed = base_url.trim_end_matches('/');
        let envelope_name = signed_envelope_file_name(file_name);
        let envelope_url = format!("{trimmed}/{envelope_name}");
        let max_envelope_bytes = max_bytes.saturating_mul(2).saturating_add(4096);

        match self.fetch_public_bytes(&envelope_url, max_envelope_bytes) {
            Ok(envelope_bytes) => {
                let envelope: SignedFeedEnvelope = serde_json::from_slice(&envelope_bytes)
                    .map_err(|err| {
                        VibexError::permission(
                            "plugin_catalog_untrusted",
                            format!("signed marketplace envelope failed JSON parsing: {err}"),
                        )
                    })?;
                if envelope.schema_version != SIGNED_FEED_ENVELOPE_SCHEMA_VERSION {
                    return Err(VibexError::permission(
                        "plugin_catalog_untrusted",
                        format!(
                            "unexpected signed envelope schemaVersion `{}`",
                            envelope.schema_version
                        ),
                    ));
                }
                if !envelope.algorithm.eq_ignore_ascii_case("ed25519") {
                    return Err(VibexError::permission(
                        "plugin_catalog_untrusted",
                        format!(
                            "unsupported signed envelope algorithm `{}`",
                            envelope.algorithm
                        ),
                    ));
                }
                if envelope.payload.len() > max_bytes {
                    return Err(VibexError::validation(
                        "plugin_archive_unsafe",
                        format!("signed envelope payload exceeded {max_bytes}-byte safety ceiling"),
                    ));
                }
                verify_ed25519_signature(
                    envelope.payload.as_bytes(),
                    &envelope.signature,
                    &self.catalog_public_key_b64,
                )?;
                let parsed: T = serde_json::from_str(&envelope.payload).map_err(|err| {
                    VibexError::permission(
                        "plugin_catalog_untrusted",
                        format!("signed marketplace payload failed JSON parsing: {err}"),
                    )
                })?;
                let mut sig_bytes = envelope.signature.trim().as_bytes().to_vec();
                sig_bytes.push(b'\n');
                Ok((envelope.payload.into_bytes(), sig_bytes, parsed))
            }
            Err(err) if is_http_not_found_error(&err) => {
                let json_url = format!("{trimmed}/{file_name}");
                let sig_url = format!("{trimmed}/{file_name}.sig");
                self.fetch_signed_json(&json_url, &sig_url, max_bytes)
            }
            Err(err) => Err(err),
        }
    }

    fn fetch_signed_json<T: serde::de::DeserializeOwned>(
        &self,
        json_url: &str,
        sig_url: &str,
        max_bytes: usize,
    ) -> VibexResult<(Vec<u8>, Vec<u8>, T)> {
        let (json_res, sig_res) = std::thread::scope(|s| {
            let sig_handle = s.spawn(|| self.fetch_public_bytes(sig_url, MAX_SIGNATURE_BYTES));
            let json_res = self.fetch_public_bytes(json_url, max_bytes);
            let sig_res = sig_handle.join().unwrap_or_else(|_| {
                Err(remote_err(
                    "plugin_http_fetch_failed",
                    "signature fetch thread panicked",
                ))
            });
            (json_res, sig_res)
        });
        let json_bytes = json_res?;
        let sig_bytes = sig_res?;
        let sig_text = std::str::from_utf8(&sig_bytes).map_err(|_| {
            VibexError::permission(
                "plugin_catalog_untrusted",
                "catalog signature payload is not valid UTF-8",
            )
        })?;
        verify_ed25519_signature(&json_bytes, sig_text, &self.catalog_public_key_b64)?;
        let parsed: T = serde_json::from_slice(&json_bytes).map_err(|err| {
            VibexError::permission(
                "plugin_catalog_untrusted",
                format!("signed marketplace payload failed JSON parsing: {err}"),
            )
        })?;
        Ok((json_bytes, sig_bytes, parsed))
    }

    fn read_verified_cache_if_fresh<T: serde::de::DeserializeOwned>(
        &self,
        name: &str,
        max_age: Duration,
    ) -> Option<T> {
        let path = self.cache_root().join(name);
        let meta = fs::symlink_metadata(&path).ok()?;
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            return None;
        }
        let modified = meta.modified().ok()?;
        let elapsed = modified.elapsed().ok()?;
        if elapsed >= max_age {
            return None;
        }
        self.read_verified_cache(name).ok()
    }

    fn write_verified_cache(&self, name: &str, json: &[u8], sig: &[u8]) -> VibexResult<()> {
        let dir = self.cache_root();
        fs::create_dir_all(&dir)
            .map_err(|err| VibexError::storage("plugin_cache_write_failed", err.to_string()))?;
        write_cache_file_atomic(&dir.join(name), json)
            .map_err(|err| VibexError::storage("plugin_cache_write_failed", err.to_string()))?;
        write_cache_file_atomic(&dir.join(format!("{name}.sig")), sig)
            .map_err(|err| VibexError::storage("plugin_cache_write_failed", err.to_string()))?;
        Ok(())
    }

    fn read_verified_cache<T: serde::de::DeserializeOwned>(&self, name: &str) -> VibexResult<T> {
        let dir = self.cache_root();
        let json_bytes =
            read_regular_file_nofollow_bounded(&dir.join(name), MAX_VERIFIED_CACHE_JSON_BYTES)
                .map_err(|err| VibexError::storage("plugin_cache_read_failed", err.to_string()))?;
        let sig_bytes = read_regular_file_nofollow_bounded(
            &dir.join(format!("{name}.sig")),
            MAX_VERIFIED_CACHE_SIG_BYTES,
        )
        .map_err(|err| VibexError::storage("plugin_cache_read_failed", err.to_string()))?;
        let sig_text = std::str::from_utf8(&sig_bytes)
            .map_err(|err| VibexError::storage("plugin_cache_read_failed", err.to_string()))?;
        verify_ed25519_signature(&json_bytes, sig_text, &self.catalog_public_key_b64)?;
        serde_json::from_slice(&json_bytes)
            .map_err(|err| VibexError::storage("plugin_cache_read_failed", err.to_string()))
    }

    pub(crate) fn fetch_public_bytes(
        &self,
        raw_url: &str,
        max_bytes: usize,
    ) -> VibexResult<Vec<u8>> {
        self.fetch_public_bytes_with_timeout(raw_url, max_bytes, REQUEST_TIMEOUT)
    }

    fn fetch_public_bytes_with_timeout(
        &self,
        raw_url: &str,
        max_bytes: usize,
        timeout: Duration,
    ) -> VibexResult<Vec<u8>> {
        self.validate_outbound_url(raw_url)?;
        let mut client = shared_marketplace_http_client()?;

        let mut current_url = raw_url.to_owned();
        for _hop in 0..=MAX_REDIRECT_HOPS {
            self.validate_outbound_url(&current_url)?;
            let response = match client.get(&current_url).timeout(timeout).send() {
                Ok(resp) => resp,
                Err(first_err) if is_retryable_transport_error(&first_err) => {
                    std::thread::sleep(TRANSIENT_RETRY_BACKOFF);
                    client = rebuild_marketplace_http_client()?;
                    client
                        .get(&current_url)
                        .timeout(timeout)
                        .send()
                        .map_err(|retry_err| {
                            remote_err(
                                "plugin_http_fetch_failed",
                                format!(
                                    "failed fetching marketplace resource: {}",
                                    format_error_chain(&retry_err)
                                ),
                            )
                        })?
                }
                Err(err) => {
                    return Err(remote_err(
                        "plugin_http_fetch_failed",
                        format!(
                            "failed fetching marketplace resource: {}",
                            format_error_chain(&err)
                        ),
                    ));
                }
            };
            let status = response.status();
            if status.is_redirection() {
                let location = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(|| {
                        remote_err(
                            "plugin_redirect_invalid",
                            "marketplace redirect missing Location header",
                        )
                    })?;
                let base = Url::parse(&current_url).map_err(|err| {
                    VibexError::validation("plugin_url_rejected", err.to_string())
                })?;
                let next = base.join(location).map_err(|err| {
                    VibexError::validation("plugin_url_rejected", err.to_string())
                })?;
                current_url = next.to_string();
                continue;
            }
            if !status.is_success() {
                return Err(remote_err(
                    "plugin_http_status_error",
                    format!("marketplace request returned HTTP {}", status.as_u16()),
                ));
            }
            let mut bytes = Vec::new();
            response
                .take((max_bytes + 1) as u64)
                .read_to_end(&mut bytes)
                .map_err(|err| {
                    remote_err(
                        "plugin_http_read_failed",
                        format!("failed reading marketplace response body: {err}"),
                    )
                })?;
            if bytes.len() > max_bytes {
                return Err(VibexError::validation(
                    "plugin_archive_unsafe",
                    format!("remote payload exceeded {max_bytes}-byte safety ceiling"),
                ));
            }
            return Ok(bytes);
        }
        Err(remote_err(
            "plugin_redirect_limit",
            "marketplace request exceeded maximum redirect hops",
        ))
    }

    fn validate_outbound_url(&self, raw_url: &str) -> VibexResult<()> {
        #[cfg(test)]
        if self.allow_insecure_local_test_urls
            && (raw_url.starts_with("http://127.0.0.1:") || raw_url.starts_with("http://[::1]:"))
        {
            return Ok(());
        }
        if !is_valid_plugin_public_https_url(raw_url) {
            return Err(VibexError::validation(
                "plugin_url_rejected",
                format!("outbound plugin URL `{raw_url}` must be a public https:// URL"),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SignedFeedEnvelope {
    schema_version: u32,
    algorithm: String,
    signature: String,
    payload: String,
}

fn signed_envelope_file_name(file_name: &str) -> String {
    match file_name.strip_suffix(".json") {
        Some(stem) => format!("{stem}.signed.json"),
        None => format!("{file_name}.signed.json"),
    }
}

fn is_http_not_found_error(err: &VibexError) -> bool {
    err.code == "plugin_http_status_error" && err.message.contains("HTTP 404")
}

/// Verifies a standard Base64 64-byte Ed25519 signature over `payload` using a
/// raw 32-byte Base64 public key.
pub fn verify_ed25519_signature(
    payload: &[u8],
    signature_b64: &str,
    public_key_b64: &str,
) -> VibexResult<()> {
    let pub_bytes = BASE64_STANDARD.decode(public_key_b64.trim()).map_err(|_| {
        VibexError::permission(
            "plugin_catalog_untrusted",
            "catalog verifying public key is malformed",
        )
    })?;
    let pub_arr: [u8; 32] = pub_bytes.try_into().map_err(|_| {
        VibexError::permission(
            "plugin_catalog_untrusted",
            "catalog verifying public key must be 32 bytes",
        )
    })?;
    let verifying_key = VerifyingKey::from_bytes(&pub_arr).map_err(|_| {
        VibexError::permission(
            "plugin_catalog_untrusted",
            "catalog verifying public key is invalid",
        )
    })?;
    let sig_bytes = BASE64_STANDARD.decode(signature_b64.trim()).map_err(|_| {
        VibexError::permission(
            "plugin_catalog_untrusted",
            "catalog signature is not valid base64",
        )
    })?;
    let sig_arr: [u8; 64] = sig_bytes.try_into().map_err(|_| {
        VibexError::permission(
            "plugin_catalog_untrusted",
            "catalog signature must be 64 bytes",
        )
    })?;
    let signature = Signature::from_bytes(&sig_arr);
    verifying_key
        .verify_strict(payload, &signature)
        .map_err(|_| {
            VibexError::permission(
                "plugin_catalog_untrusted",
                "catalog Ed25519 signature verification failed",
            )
        })
}

fn prefer_cdn_raw_base(raw_url: &str) -> String {
    let trimmed = raw_url.trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("https://raw.githubusercontent.com/") {
        let mut parts = rest.splitn(4, '/');
        if let (Some(owner), Some(repo), Some(git_ref), tail) =
            (parts.next(), parts.next(), parts.next(), parts.next())
            && !owner.is_empty()
            && !repo.is_empty()
            && !git_ref.is_empty()
        {
            let mut cdn = format!("https://cdn.jsdelivr.net/gh/{owner}/{repo}@{git_ref}");
            if let Some(path_tail) = tail
                && !path_tail.is_empty()
            {
                cdn.push('/');
                cdn.push_str(path_tail);
            }
            return cdn;
        }
    }
    trimmed.to_owned()
}

fn resolve_localized_readme_url(
    catalog_readme_locales: &BTreeMap<String, String>,
    manifest: &PluginManifest,
    readme_base: Option<&str>,
    preferred_locale: &str,
) -> Option<(String, String)> {
    let normalized = preferred_locale.trim();
    if normalized.is_empty()
        || normalized.eq_ignore_ascii_case("en")
        || normalized.eq_ignore_ascii_case("en-US")
    {
        return None;
    }
    let short = normalized.split('-').next().unwrap_or(normalized);
    let mut candidates: Vec<&str> = vec![normalized];
    if normalized.eq_ignore_ascii_case("zh-TW") {
        candidates.push("zh-Hant");
        candidates.push("zh-CN");
    } else if normalized.eq_ignore_ascii_case("zh-CN") {
        candidates.push("zh-Hans");
    }
    if short != normalized {
        candidates.push(short);
    }

    for key in &candidates {
        if let Some((actual_key, url)) = catalog_readme_locales
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
        {
            return Some((actual_key.clone(), url.clone()));
        }
    }
    if let Some(base) = readme_base {
        for key in &candidates {
            if let Some((actual_key, rel)) = manifest
                .readme_locales
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                && is_safe_plugin_relative_path(rel)
            {
                return Some((actual_key.clone(), format!("{base}/{rel}")));
            }
        }
    }
    None
}

fn raw_preview_mirror_bases(raw_base: &str) -> Vec<String> {
    let trimmed = raw_base.trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("https://raw.githubusercontent.com/") {
        let mut parts = rest.splitn(4, '/');
        if let (Some(owner), Some(repo), Some(git_ref), tail) =
            (parts.next(), parts.next(), parts.next(), parts.next())
            && !owner.is_empty()
            && !repo.is_empty()
            && !git_ref.is_empty()
        {
            let mut cdn = format!("https://cdn.jsdelivr.net/gh/{owner}/{repo}@{git_ref}");
            if let Some(subdir) = tail
                && !subdir.is_empty()
            {
                cdn.push('/');
                cdn.push_str(subdir);
            }
            // Prefer jsDelivr CDN first so icons/READMEs reuse the warm pooled
            // HTTP/2 connection established during catalog loading.
            return vec![cdn, trimmed.to_owned()];
        }
    } else if let Some(rest) = trimmed.strip_prefix("https://cdn.jsdelivr.net/gh/") {
        let mut parts = rest.splitn(3, '/');
        if let (Some(owner), Some(repo_at_ref), tail) = (parts.next(), parts.next(), parts.next())
            && let Some((repo, git_ref)) = repo_at_ref.split_once('@')
            && !owner.is_empty()
            && !repo.is_empty()
            && !git_ref.is_empty()
        {
            let mut raw = format!("https://raw.githubusercontent.com/{owner}/{repo}/{git_ref}");
            if let Some(subdir) = tail
                && !subdir.is_empty()
            {
                raw.push('/');
                raw.push_str(subdir);
            }
            return vec![trimmed.to_owned(), raw];
        }
    }
    vec![trimmed.to_owned()]
}

fn highest_compatible_version(versions: &[PluginMarketVersionInfo]) -> Option<String> {
    versions
        .iter()
        .filter(|v| {
            !v.withdrawn
                && is_version_and_nsh_compatible(
                    &v.min_vibex_version,
                    v.nsh_runtime_version.as_deref(),
                )
        })
        .filter_map(|v| {
            Version::parse(&v.version)
                .ok()
                .map(|p| (p, v.version.clone()))
        })
        .max_by(|(a, _), (b, _)| a.cmp(b))
        .map(|(_, s)| s)
}

fn select_market_version<'a>(
    versions: &'a [PluginMarketVersionInfo],
    requested: Option<&str>,
) -> VibexResult<&'a PluginMarketVersionInfo> {
    if let Some(target) = requested {
        return versions
            .iter()
            .find(|v| v.version == target)
            .ok_or_else(|| {
                VibexError::validation(
                    "plugin_version_not_found",
                    format!("version `{target}` is not published in the catalog"),
                )
            });
    }
    versions
        .iter()
        .filter(|v| {
            !v.withdrawn
                && is_version_and_nsh_compatible(
                    &v.min_vibex_version,
                    v.nsh_runtime_version.as_deref(),
                )
        })
        .filter_map(|v| Version::parse(&v.version).ok().map(|p| (p, v)))
        .max_by(|(a, _), (b, _)| a.cmp(b))
        .map(|(_, v)| v)
        .ok_or_else(|| {
            VibexError::capability(
                "plugin_incompatible",
                "no compatible non-withdrawn plugin release is available for this Vibex version",
            )
        })
}

fn validate_settings_compatible_with_manifest(
    settings: &[vibex_core::PluginSettingEntry],
    target_manifest: &PluginManifest,
) -> VibexResult<()> {
    let Some(properties) = target_manifest
        .contributes
        .settings_schema
        .as_ref()
        .and_then(|s| s.get("properties"))
        .and_then(Value::as_object)
    else {
        return Ok(());
    };
    for entry in settings {
        let Some(prop_schema) = properties.get(&entry.setting_key) else {
            continue;
        };
        let Some(expected_type) = prop_schema.get("type").and_then(Value::as_str) else {
            continue;
        };
        let matches = match expected_type {
            "string" => entry.value.is_string(),
            "boolean" => entry.value.is_boolean(),
            "integer" => entry.value.as_i64().is_some() || entry.value.as_u64().is_some(),
            "number" => entry.value.is_number(),
            "array" => entry.value.is_array(),
            "object" => entry.value.is_object(),
            _ => true,
        };
        if !matches {
            return Err(VibexError::validation(
                "plugin_settings_incompatible",
                format!(
                    "saved setting `{}` is incompatible with target version schema type `{expected_type}`",
                    entry.setting_key
                ),
            ));
        }
    }
    Ok(())
}

fn sniff_icon_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    let head = std::str::from_utf8(&bytes[..bytes.len().min(512)]).ok()?;
    let trimmed = head.trim_start();
    if trimmed.starts_with("<svg") || (trimmed.starts_with("<?xml") && trimmed.contains("<svg")) {
        return Some("image/svg+xml");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::json;
    use std::io::{Cursor, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::thread;
    use vibex_core::{
        PLUGIN_MANIFEST_SCHEMA_VERSION, PluginAdvisorySeverity, PluginCapabilities,
        PluginContributes, PluginMcpServerContribution, PluginSecretSetRequest,
        PluginSetEnabledRequest, PluginThemeContribution, PluginToolsExposedRequest,
        PluginUninstallRequest,
    };
    use vibex_db::{McpServerRepository, PromptRepository, SkillRepository};

    fn sample_theme_json(slug: &str, fg: &str, bg: &str) -> String {
        json!({
            "schemaVersion": "vibex-theme-file.v1",
            "name": "Ink Mountain",
            "themes": [
                {
                    "id": slug,
                    "name": "Ink Dark",
                    "mode": "dark",
                    "semanticColors": {
                        "background": bg,
                        "foreground": fg,
                        "primary": "#60a5fa"
                    }
                }
            ]
        })
        .to_string()
    }

    fn write_sample_plugin_dir(
        root: &Path,
        version: &str,
        extra_write_perm: bool,
    ) -> PluginManifest {
        fs::create_dir_all(root.join("themes")).unwrap();
        fs::create_dir_all(root.join("skills/helper")).unwrap();
        fs::create_dir_all(root.join("prompts")).unwrap();
        fs::write(
            root.join("themes/ink.json"),
            sample_theme_json("ink-dark", "#f8fafc", "#0f172a"),
        )
        .unwrap();
        fs::write(
            root.join("skills/helper/SKILL.md"),
            "# Helper Skill\nUse wisely.\n",
        )
        .unwrap();
        fs::write(root.join("prompts/review.md"), "Review the diff carefully.").unwrap();
        fs::write(
            root.join("README.md"),
            "# Ink Mountain\nA calm theme & bundle.",
        )
        .unwrap();

        let mut workspace_perms = vec!["read".to_owned()];
        if extra_write_perm {
            workspace_perms.push("write".to_owned());
        }
        let manifest = PluginManifest {
            schema_version: PLUGIN_MANIFEST_SCHEMA_VERSION.to_owned(),
            api_version: None,
            id: PluginId::parse("acme.ink-mountain").unwrap(),
            slug: "ink-mountain".to_owned(),
            name: "Ink Mountain".to_owned(),
            name_locales: BTreeMap::new(),
            version: version.to_owned(),
            min_vibex_version: "0.2.0".to_owned(),
            nsh_runtime_version: None,
            publisher: "acme".to_owned(),
            license: "MIT".to_owned(),
            description: "Theme and Layer 1 bundle".to_owned(),
            description_locales: BTreeMap::new(),
            readme_locales: BTreeMap::new(),
            screenshots: Vec::new(),
            category: PluginCategory::Theme,
            tags: vec!["theme".to_owned(), "dark".to_owned()],
            icon: None,
            icon_light: None,
            icon_dark: None,
            homepage: Some("https://example.org/ink-mountain".to_owned()),
            repository: Some("https://github.com/acme/vibex-plugin-ink-mountain".to_owned()),
            contributes: PluginContributes {
                themes: vec![PluginThemeContribution {
                    path: "themes/ink.json".to_owned(),
                    ..Default::default()
                }],
                mcp_servers: vec![PluginMcpServerContribution {
                    id: "helper-mcp".to_owned(),
                    display_name: "Ink Helper MCP".to_owned(),
                    transport: "stdio".to_owned(),
                    command: Some("npx".to_owned()),
                    args: vec!["-y".to_owned(), "@acme/ink-helper".to_owned()],
                    url: None,
                    env: BTreeMap::new(),
                    headers: BTreeMap::new(),
                    expose_to_agents_by_default: true,
                }],
                skills: vec!["skills/helper/SKILL.md".to_owned()],
                prompts: vec!["prompts/review.md".to_owned()],
                ..Default::default()
            },
            capabilities: PluginCapabilities {
                workspace: workspace_perms,
                storage: true,
                ..Default::default()
            },
        };
        fs::write(
            root.join("vibex-plugin.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
        manifest
    }

    fn build_zip_vbxpkg(dir: &Path) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let options = zip::write::SimpleFileOptions::default();
            for rel in [
                "vibex-plugin.json",
                "themes/ink.json",
                "skills/helper/SKILL.md",
                "prompts/review.md",
                "README.md",
            ] {
                zip.start_file(rel, options).unwrap();
                zip.write_all(&fs::read(dir.join(rel)).unwrap()).unwrap();
            }
            zip.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn check_local_attach_layer1_projection_secrets_and_theme_collection() {
        let home = tempfile::tempdir().unwrap();
        let plugin_dir = home.path().join("dev-ink");
        write_sample_plugin_dir(&plugin_dir, "1.0.0", false);

        let svc = PluginConfigService::new(home.path(), home.path().join("vibex.db"));
        let report = svc.check_local_plugin(&plugin_dir).unwrap();
        assert!(report.valid, "findings: {:?}", report.findings);

        // Low-contrast theme fails plugin_check.
        let bad_dir = home.path().join("dev-bad");
        write_sample_plugin_dir(&bad_dir, "1.0.0", false);
        fs::write(
            bad_dir.join("themes/ink.json"),
            sample_theme_json("bad-contrast", "#222222", "#111111"),
        )
        .unwrap();
        let bad_report = svc.check_local_plugin(&bad_dir).unwrap();
        assert!(!bad_report.valid);
        assert!(
            bad_report
                .findings
                .iter()
                .any(|f| f.code == "plugin_theme_invalid")
        );

        // Attach local plugin & verify Layer 1 projection + theme collection.
        let installed = svc
            .attach_local_plugin(PluginLocalAttachRequest {
                directory: plugin_dir.to_string_lossy().into_owned(),
                created_by_session_id: None,
                approved_permissions: vec!["workspace.read".to_owned(), "storage".to_owned()],
            })
            .unwrap();
        assert_eq!(installed.installed_version, "1.0.0");

        let themes = svc.collect_enabled_plugin_themes().unwrap();
        assert_eq!(themes.len(), 1);
        assert_eq!(themes[0].plugin_slug, "ink-mountain");

        let preview = svc
            .preview_plugin_theme(PluginThemePreviewRequest {
                plugin_id: installed.plugin_id.clone(),
                version: None,
                theme_slug: "ink-dark".to_owned(),
            })
            .unwrap();
        assert_eq!(preview.theme_id, "ink-mountain--ink-dark");

        // Secret persistence stores only redacted hint in SQLite.
        let secret_status = svc
            .set_plugin_secret(PluginSecretSetRequest {
                plugin_id: installed.plugin_id.clone(),
                setting_key: "apiToken".to_owned(),
                plaintext_value: Some("sk-secret-9876".to_owned()),
            })
            .unwrap();
        assert_eq!(secret_status.setup_state, "configured");
        assert_eq!(secret_status.redacted_hint, "••••9876");
        assert!(!secret_status.redacted_hint.contains("sk-secret"));

        // Verify MCP, Skill, and Prompt projected cleanly.
        let conn = svc.open_migrated_db().unwrap();
        let mcps = McpServerRepository::list(&conn).unwrap();
        assert_eq!(mcps.len(), 1);
        assert_eq!(mcps[0].status, vibex_core::McpServerStatus::Enabled);
        assert_eq!(SkillRepository::list(&conn).unwrap().len(), 1);
        assert_eq!(PromptRepository::list(&conn).unwrap().len(), 1);
        drop(conn);

        // Hide tools from agents disables projected MCP without disabling plugin themes.
        svc.set_plugin_tools_exposed(PluginToolsExposedRequest {
            plugin_id: installed.plugin_id.clone(),
            expose_to_agents: false,
        })
        .unwrap();
        let conn = svc.open_migrated_db().unwrap();
        assert_eq!(
            McpServerRepository::list(&conn).unwrap()[0].status,
            vibex_core::McpServerStatus::Disabled
        );
        drop(conn);
        assert_eq!(svc.collect_enabled_plugin_themes().unwrap().len(), 1);

        // Disabling removes active themes; uninstall cleans up projected resources.
        svc.set_plugin_enabled(PluginSetEnabledRequest {
            plugin_id: installed.plugin_id.clone(),
            enabled: false,
        })
        .unwrap();
        assert!(svc.collect_enabled_plugin_themes().unwrap().is_empty());

        svc.uninstall_plugin(PluginUninstallRequest {
            plugin_id: installed.plugin_id,
            purge_settings: true,
        })
        .unwrap();
        let conn = svc.open_migrated_db().unwrap();
        assert!(McpServerRepository::list(&conn).unwrap().is_empty());
        assert!(SkillRepository::list(&conn).unwrap().is_empty());
        assert!(PromptRepository::list(&conn).unwrap().is_empty());
    }

    #[test]
    fn signed_marketplace_install_permission_delta_upgrade_rollback_and_advisory() {
        let home = tempfile::tempdir().unwrap();
        let v1_dir = home.path().join("src-v1");
        let v2_dir = home.path().join("src-v2");
        let m1 = write_sample_plugin_dir(&v1_dir, "1.0.0", false);
        let m2 = write_sample_plugin_dir(&v2_dir, "1.1.0", true);
        let zip_v1 = build_zip_vbxpkg(&v1_dir);
        let zip_v2 = build_zip_vbxpkg(&v2_dir);
        let sha_v1 = sha256_hex(&zip_v1);
        let sha_v2 = sha256_hex(&zip_v2);
        let svg_icon =
            b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\"></svg>".to_vec();

        // Generate ephemeral Ed25519 signing keypair.
        let signing_key = SigningKey::from_bytes(&[7u8; 32]);
        let pub_b64 = BASE64_STANDARD.encode(signing_key.verifying_key().to_bytes());

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");

        let now_ms = unix_timestamp_ms();
        let catalog = SignedCatalogDocument {
            schema_version: PLUGIN_CATALOG_SCHEMA_VERSION.to_owned(),
            generated_at: None,
            generated_at_ms: now_ms,
            blocklist: PluginBlocklist::default(),
            entries: vec![SignedCatalogItem {
                entry: PluginMarketEntry {
                    plugin_id: m2.id.clone(),
                    slug: m2.slug.clone(),
                    name: m2.name.clone(),
                    name_locales: BTreeMap::new(),
                    publisher: m2.publisher.clone(),
                    trust_tier: PluginTrustTier::Verified,
                    category: PluginCategory::Theme,
                    description: m2.description.clone(),
                    description_locales: BTreeMap::new(),
                    latest_version: "1.1.0".to_owned(),
                    compatible_version: Some("1.1.0".to_owned()),
                    min_vibex_version: "0.2.0".to_owned(),
                    repository_url: m2.repository.clone(),
                    homepage_url: m2.homepage.clone(),
                    license: Some("MIT".to_owned()),
                    stars: 42,
                    downloads: 120,
                    has_native_ui: false,
                    has_themes: true,
                    has_mcp_servers: true,
                    theme_swatch: None,
                    updated_at_ms: now_ms,
                },
                manifest: m2.clone(),
                icon_url: Some(format!("{base_url}/icon.svg")),
                icon_light_url: None,
                icon_dark_url: None,
                readme_url: Some(format!("{base_url}/README.md")),
                readme_locales: BTreeMap::new(),
                screenshots: Vec::new(),
                versions: vec![
                    PluginMarketVersionInfo {
                        version: "1.1.0".to_owned(),
                        min_vibex_version: "0.2.0".to_owned(),
                        nsh_runtime_version: None,
                        download_url: format!("{base_url}/ink-1.1.0.vbxpkg"),
                        sha256: sha_v2.clone(),
                        size_bytes: zip_v2.len() as u64,
                        published_at_ms: now_ms,
                        compatible: true,
                        withdrawn: false,
                        release_notes: Some("Adds workspace.write".to_owned()),
                    },
                    PluginMarketVersionInfo {
                        version: "1.0.0".to_owned(),
                        min_vibex_version: "0.2.0".to_owned(),
                        nsh_runtime_version: None,
                        download_url: format!("{base_url}/ink-1.0.0.vbxpkg"),
                        sha256: sha_v1.clone(),
                        size_bytes: zip_v1.len() as u64,
                        published_at_ms: now_ms - 10_000,
                        compatible: true,
                        withdrawn: false,
                        release_notes: Some("Initial".to_owned()),
                    },
                ],
            }],
        };
        let catalog_bytes = serde_json::to_vec(&catalog).unwrap();
        let catalog_sig = BASE64_STANDARD
            .encode(signing_key.sign(&catalog_bytes).to_bytes())
            .into_bytes();

        let advisories_clean = SignedAdvisoriesDocument {
            schema_version: PLUGIN_ADVISORIES_SCHEMA_VERSION.to_owned(),
            generated_at_ms: now_ms,
            advisories: Vec::new(),
        };
        let adv_bytes = serde_json::to_vec(&advisories_clean).unwrap();
        let adv_sig = BASE64_STANDARD
            .encode(signing_key.sign(&adv_bytes).to_bytes())
            .into_bytes();

        let routes: Arc<BTreeMap<String, Vec<u8>>> = Arc::new(BTreeMap::from([
            ("/catalog.v1.json".to_owned(), catalog_bytes),
            ("/catalog.v1.json.sig".to_owned(), catalog_sig),
            ("/advisories.v1.json".to_owned(), adv_bytes),
            ("/advisories.v1.json.sig".to_owned(), adv_sig),
            ("/ink-1.0.0.vbxpkg".to_owned(), zip_v1),
            ("/ink-1.1.0.vbxpkg".to_owned(), zip_v2),
            ("/icon.svg".to_owned(), svg_icon),
            ("/README.md".to_owned(), b"# Market Readme".to_vec()),
        ]));

        let routes_bg = routes.clone();
        let _server = thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut req_buf = [0u8; 2048];
                let n = stream.read(&mut req_buf).unwrap_or(0);
                let req_line = String::from_utf8_lossy(&req_buf[..n]);
                let path = req_line
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                if let Some(body) = routes_bg.get(path) {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(body);
                } else {
                    let _ =
                        stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
                }
            }
        });

        let svc = PluginConfigService::new(home.path(), home.path().join("vibex.db"))
            .with_test_catalog_endpoints(vec![base_url.clone()], pub_b64);

        // 1. Search catalog & proxy icon.
        let search = svc
            .search_plugin_market(PluginMarketSearchRequest {
                query: "ink".to_owned(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(search.entries.len(), 1);
        assert!(!search.catalog_stale);

        let icon = svc.get_plugin_market_icon(&m1.id).unwrap();
        assert_eq!(icon.mime.as_deref(), Some("image/svg+xml"));

        // 2. Install v1.0.0 from signed catalog.
        let installed = svc
            .install_plugin(
                PluginInstallRequest {
                    plugin_id: Some(m1.id.clone()),
                    version: Some("1.0.0".to_owned()),
                    source_uri: None,
                    approved_permissions: vec!["workspace.read".to_owned(), "storage".to_owned()],
                },
                Some("install-v1"),
            )
            .unwrap();
        assert_eq!(installed.installed_version, "1.0.0");

        // 3. Check updates detects permission escalation (`workspace.write`), pausing auto-update.
        let updates = svc.check_plugin_updates().unwrap();
        assert_eq!(updates.candidates.len(), 1);
        assert!(updates.candidates[0].delta.has_escalated_permissions);
        assert!(!updates.candidates[0].auto_eligible);

        // 4. Update without explicit permission approval is rejected.
        let err = svc
            .update_plugin(
                PluginUpdateRequest {
                    plugin_id: m1.id.clone(),
                    target_version: Some("1.1.0".to_owned()),
                    approved_new_permissions: false,
                },
                None,
            )
            .unwrap_err();
        assert_eq!(err.code, "plugin_permission_escalation_required");

        // 5. Update with explicit approval succeeds atomically.
        let upgraded = svc
            .update_plugin(
                PluginUpdateRequest {
                    plugin_id: m1.id.clone(),
                    target_version: Some("1.1.0".to_owned()),
                    approved_new_permissions: true,
                },
                Some("upgrade-v2"),
            )
            .unwrap();
        assert_eq!(upgraded.installed_version, "1.1.0");

        // 6. Rollback to v1.0.0 automatically pins v1.0.0.
        let rolled = svc
            .switch_plugin_version(
                PluginSwitchVersionRequest {
                    plugin_id: m1.id.clone(),
                    target_version: "1.0.0".to_owned(),
                    approved_new_permissions: false,
                },
                Some("rollback-v1"),
            )
            .unwrap();
        assert_eq!(rolled.installed_version, "1.0.0");
        assert_eq!(rolled.pinned_version.as_deref(), Some("1.0.0"));

        // 7. Advisory match blocks re-enable & rejects compromised versions.
        let mut conn = svc.open_migrated_db().unwrap();
        PluginRepository::replace_advisories(
            &mut conn,
            &[PluginAdvisory {
                advisory_id: "VBX-ADV-TEST-1".to_owned(),
                plugin_id: m1.id.clone(),
                affected_version_range: "<=1.0.0".to_owned(),
                severity: PluginAdvisorySeverity::Critical,
                reason: "Compromised test build".to_owned(),
                reference_url: None,
                fetched_at_ms: now_ms,
            }],
        )
        .unwrap();
        drop(conn);
        let enable_err = svc
            .set_plugin_enabled(PluginSetEnabledRequest {
                plugin_id: m1.id,
                enabled: true,
            })
            .unwrap_err();
        assert_eq!(enable_err.code, "plugin_blocked_by_advisory");
    }

    #[test]
    fn ed25519_verification_rejects_tampered_payloads() {
        let signing_key = SigningKey::from_bytes(&[9u8; 32]);
        let pub_b64 = BASE64_STANDARD.encode(signing_key.verifying_key().to_bytes());
        let payload = br#"{"schemaVersion":"vibex-plugin-catalog.v1","entries":[]}"#;
        let sig_b64 = BASE64_STANDARD.encode(signing_key.sign(payload).to_bytes());

        assert!(verify_ed25519_signature(payload, &sig_b64, &pub_b64).is_ok());

        let mut tampered = payload.to_vec();
        tampered[0] ^= 0x01;
        let err = verify_ed25519_signature(&tampered, &sig_b64, &pub_b64).unwrap_err();
        assert_eq!(err.code, "plugin_catalog_untrusted");
    }

    #[test]
    fn preview_plugin_theme_falls_back_to_first_palette_when_given_plugin_slug() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let db = home.join("vibex.db");
        let svc = PluginConfigService::new(&home, &db);

        let plugin_dir = dir.path().join("christmas-theme");
        fs::create_dir_all(plugin_dir.join("themes")).unwrap();
        fs::write(
            plugin_dir.join("vibex-plugin.json"),
            serde_json::json!({
                "schemaVersion": "vibex-plugin.v1",
                "id": "vibex-ai.christmas-theme",
                "slug": "christmas-theme",
                "name": "Christmas Theme",
                "version": "0.1.0",
                "minVibexVersion": "0.2.0",
                "publisher": "vibex-ai",
                "license": "MIT",
                "description": "Paired Light & Dark holiday themes",
                "category": "theme",
                "contributes": {
                    "themes": [{ "path": "themes/christmas.json" }]
                },
                "capabilities": {
                    "theme": ["provide"]
                }
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            plugin_dir.join("themes/christmas.json"),
            serde_json::json!({
                "schemaVersion": "vibex-theme-file.v1",
                "themes": [
                    {
                        "id": "christmas-hearth-dark",
                        "name": "Christmas Hearth Dark",
                        "mode": "dark",
                        "semanticColors": { "background": "#0c1410", "foreground": "#f4efe4" }
                    },
                    {
                        "id": "christmas-snow-light",
                        "name": "Christmas Snow Light",
                        "mode": "light",
                        "semanticColors": { "background": "#fcf9f2", "foreground": "#1a261f" }
                    }
                ]
            })
            .to_string(),
        )
        .unwrap();

        svc.attach_local_plugin(PluginLocalAttachRequest {
            directory: plugin_dir.to_string_lossy().into_owned(),
            created_by_session_id: None,
            approved_permissions: vec!["theme.provide".to_owned()],
        })
        .unwrap();

        // Passing the plugin slug (as Marketplace/Detail "Try theme" buttons do)
        // resolves to the first concrete theme palette in the pack.
        let preview = svc
            .preview_plugin_theme(PluginThemePreviewRequest {
                plugin_id: PluginId::parse("vibex-ai.christmas-theme").unwrap(),
                version: None,
                theme_slug: "christmas-theme".to_owned(),
            })
            .unwrap();
        assert_eq!(preview.theme_id, "christmas-theme--christmas-hearth-dark");

        // Passing an explicit palette slug selects that exact palette.
        let light = svc
            .preview_plugin_theme(PluginThemePreviewRequest {
                plugin_id: PluginId::parse("vibex-ai.christmas-theme").unwrap(),
                version: None,
                theme_slug: "christmas-snow-light".to_owned(),
            })
            .unwrap();
        assert_eq!(light.theme_id, "christmas-theme--christmas-snow-light");

        // An unknown explicit slug is still rejected.
        let err = svc
            .preview_plugin_theme(PluginThemePreviewRequest {
                plugin_id: PluginId::parse("vibex-ai.christmas-theme").unwrap(),
                version: None,
                theme_slug: "nonexistent-palette".to_owned(),
            })
            .unwrap_err();
        assert_eq!(err.code, "plugin_theme_invalid");
    }

    fn write_sample_theme_v2_dir(root: &Path) -> (PluginManifest, Vec<u8>) {
        fs::create_dir_all(root.join("themes")).unwrap();
        fs::create_dir_all(root.join("assets/icons")).unwrap();
        let theme_json = json!({
            "schemaVersion": "vibex-theme-file.v1",
            "name": "Holiday Pack",
            "themes": [
                {
                    "id": "holiday-dark",
                    "name": "Holiday Dark",
                    "mode": "dark",
                    "semanticColors": {
                        "background": "#0c1410",
                        "foreground": "#f4efe4",
                        "primary": "#d64545"
                    }
                },
                {
                    "id": "holiday-light",
                    "name": "Holiday Light",
                    "mode": "light",
                    "semanticColors": {
                        "background": "#fcf9f2",
                        "foreground": "#1a261f",
                        "primary": "#b91c1c"
                    }
                }
            ]
        })
        .to_string();
        let svg_send = b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\"><circle cx=\"8\" cy=\"8\" r=\"6\"/></svg>";
        let fake_png = b"\x89PNG\r\n\x1a\nfake-hat-png";
        let fake_jpg_dark = b"\xff\xd8\xff\xe0fake-dark-jpg";
        let fake_jpg_light = b"\xff\xd8\xff\xe0fake-light-jpg";

        fs::write(root.join("themes/holiday.json"), &theme_json).unwrap();
        fs::write(root.join("assets/wallpaper-dark.jpg"), fake_jpg_dark).unwrap();
        fs::write(root.join("assets/wallpaper-light.jpg"), fake_jpg_light).unwrap();
        fs::write(root.join("assets/hat.png"), fake_png).unwrap();
        fs::write(root.join("assets/icons/send.svg"), svg_send).unwrap();
        fs::write(root.join("README.md"), "# Holiday Pack\n").unwrap();

        let contrib = PluginThemeContribution {
            path: "themes/holiday.json".to_owned(),
            wallpaper: Some(vibex_core::PluginThemeWallpaper {
                light: Some("assets/wallpaper-light.jpg".to_owned()),
                dark: Some("assets/wallpaper-dark.jpg".to_owned()),
                fit: Some("cover".to_owned()),
                default_opacity: None,
                dim_percent: Some(36),
                blur_percent: Some(0),
            }),
            icon_overrides: BTreeMap::from([(
                "composer_send".to_owned(),
                "assets/icons/send.svg".to_owned(),
            )]),
            decorations: vec![vibex_core::PluginThemeDecoration {
                slot: vibex_core::PluginThemeDecorationSlot::ComposerTopLeft,
                asset: "assets/hat.png".to_owned(),
                width: 48.0,
                height: 44.0,
                offset_x: -10.0,
                offset_y: -20.0,
                opacity: Some(0.95),
                mode: None,
            }],
            effects: Some(vibex_core::PluginThemeEffects {
                composer_border: Some(vibex_core::PluginComposerBorderEffect {
                    kind: "festive_shimmer".to_owned(),
                    colors: vec!["#c7343a".to_owned(), "#e6b85c".to_owned()],
                    intensity: Some(0.75),
                    animated: true,
                }),
                ambient: Some(vibex_core::PluginAmbientEffect {
                    kind: "snowfall".to_owned(),
                    colors: vec!["#ffffff".to_owned()],
                    density: Some(0.5),
                    speed: Some(0.8),
                    opacity: Some(0.45),
                }),
            }),
        };

        let manifest = PluginManifest {
            schema_version: PLUGIN_MANIFEST_SCHEMA_VERSION.to_owned(),
            api_version: None,
            id: PluginId::parse("acme.holiday-pack").unwrap(),
            slug: "holiday-pack".to_owned(),
            name: "Holiday Pack".to_owned(),
            name_locales: BTreeMap::new(),
            version: "0.2.0".to_owned(),
            min_vibex_version: "0.2.0".to_owned(),
            nsh_runtime_version: None,
            publisher: "acme".to_owned(),
            license: "MIT".to_owned(),
            description: "Full Theme Pack v2 preview test".to_owned(),
            description_locales: BTreeMap::new(),
            readme_locales: BTreeMap::new(),
            screenshots: Vec::new(),
            category: PluginCategory::Theme,
            tags: vec!["theme".to_owned()],
            icon: None,
            icon_light: None,
            icon_dark: None,
            homepage: Some("https://example.org/holiday-pack".to_owned()),
            repository: Some("https://github.com/acme/vibex-plugin-holiday-pack".to_owned()),
            contributes: PluginContributes {
                themes: vec![contrib],
                ..Default::default()
            },
            capabilities: PluginCapabilities {
                theme: vec!["provide".to_owned()],
                ..Default::default()
            },
        };
        fs::write(
            root.join("vibex-plugin.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();

        let mut buf = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let options = zip::write::SimpleFileOptions::default();
            for rel in [
                "vibex-plugin.json",
                "themes/holiday.json",
                "assets/wallpaper-dark.jpg",
                "assets/wallpaper-light.jpg",
                "assets/hat.png",
                "assets/icons/send.svg",
                "README.md",
            ] {
                zip.start_file(rel, options).unwrap();
                zip.write_all(&fs::read(root.join(rel)).unwrap()).unwrap();
            }
            zip.finish().unwrap();
        }
        (manifest, buf.into_inner())
    }

    #[test]
    fn marketplace_theme_v2_preview_stages_full_assets_and_hits_vibex_plugin_cache() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let home = tempfile::tempdir().unwrap();
        let src_dir = home.path().join("src-holiday");
        let (manifest, zip_bytes) = write_sample_theme_v2_dir(&src_dir);
        let zip_sha = sha256_hex(&zip_bytes);

        let signing_key = SigningKey::from_bytes(&[11u8; 32]);
        let pub_b64 = BASE64_STANDARD.encode(signing_key.verifying_key().to_bytes());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");
        let now_ms = unix_timestamp_ms();

        let catalog = SignedCatalogDocument {
            schema_version: PLUGIN_CATALOG_SCHEMA_VERSION.to_owned(),
            generated_at: None,
            generated_at_ms: now_ms,
            blocklist: PluginBlocklist::default(),
            entries: vec![SignedCatalogItem {
                entry: PluginMarketEntry {
                    plugin_id: manifest.id.clone(),
                    slug: manifest.slug.clone(),
                    name: manifest.name.clone(),
                    name_locales: BTreeMap::new(),
                    publisher: manifest.publisher.clone(),
                    trust_tier: PluginTrustTier::Official,
                    category: PluginCategory::Theme,
                    description: manifest.description.clone(),
                    description_locales: BTreeMap::new(),
                    latest_version: "0.2.0".to_owned(),
                    compatible_version: Some("0.2.0".to_owned()),
                    min_vibex_version: "0.2.0".to_owned(),
                    repository_url: manifest.repository.clone(),
                    homepage_url: manifest.homepage.clone(),
                    license: Some("MIT".to_owned()),
                    stars: 5,
                    downloads: 10,
                    has_native_ui: false,
                    has_themes: true,
                    has_mcp_servers: false,
                    theme_swatch: None,
                    updated_at_ms: now_ms,
                },
                manifest: manifest.clone(),
                icon_url: None,
                icon_light_url: None,
                icon_dark_url: None,
                readme_url: Some(format!("{base_url}/raw/README.md")),
                readme_locales: BTreeMap::new(),
                screenshots: Vec::new(),
                versions: vec![PluginMarketVersionInfo {
                    version: "0.2.0".to_owned(),
                    min_vibex_version: "0.2.0".to_owned(),
                    nsh_runtime_version: None,
                    download_url: format!("{base_url}/releases/holiday-0.2.0.vbxpkg"),
                    sha256: zip_sha,
                    size_bytes: zip_bytes.len() as u64,
                    published_at_ms: now_ms,
                    compatible: true,
                    withdrawn: false,
                    release_notes: None,
                }],
            }],
        };
        let catalog_bytes = serde_json::to_vec(&catalog).unwrap();
        let catalog_sig = BASE64_STANDARD
            .encode(signing_key.sign(&catalog_bytes).to_bytes())
            .into_bytes();

        let archive_hits = Arc::new(AtomicUsize::new(0));
        let archive_hits_bg = archive_hits.clone();
        let routes = Arc::new(BTreeMap::from([
            ("/catalog.v1.json".to_owned(), catalog_bytes),
            ("/catalog.v1.json.sig".to_owned(), catalog_sig),
            ("/releases/holiday-0.2.0.vbxpkg".to_owned(), zip_bytes),
        ]));
        let routes_bg = routes.clone();
        let _server = thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut req_buf = [0u8; 2048];
                let n = stream.read(&mut req_buf).unwrap_or(0);
                let req_line = String::from_utf8_lossy(&req_buf[..n]);
                let path = req_line
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                if path == "/releases/holiday-0.2.0.vbxpkg" {
                    archive_hits_bg.fetch_add(1, Ordering::SeqCst);
                }
                if let Some(body) = routes_bg.get(path) {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(body);
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });

        let svc = PluginConfigService::new(home.path(), home.path().join("vibex.db"))
            .with_test_catalog_endpoints(vec![base_url], pub_b64);

        // First try-on downloads & extracts the `.vbxpkg` archive into preview-cache.
        let first = svc
            .preview_plugin_theme(PluginThemePreviewRequest {
                plugin_id: manifest.id.clone(),
                version: None,
                theme_slug: "holiday-pack".to_owned(),
            })
            .unwrap();
        assert_eq!(first.theme_id, "holiday-pack--holiday-dark");
        let asset_dir = PathBuf::from(
            first
                .asset_dir
                .as_deref()
                .expect("archive preview must expose staged asset_dir"),
        );
        assert!(asset_dir.join("vibex-plugin.json").is_file());
        assert!(asset_dir.join("assets/wallpaper-dark.jpg").is_file());
        assert!(asset_dir.join("assets/hat.png").is_file());
        assert!(asset_dir.join("assets/icons/send.svg").is_file());
        assert!(
            first
                .contribution
                .as_ref()
                .and_then(|c| c.wallpaper.as_ref())
                .is_some()
        );
        assert_eq!(archive_hits.load(Ordering::SeqCst), 1);

        // Second try-on hits the staged `vibex-plugin.json` preview cache without re-downloading.
        let second = svc
            .preview_plugin_theme(PluginThemePreviewRequest {
                plugin_id: manifest.id,
                version: None,
                theme_slug: "holiday-pack".to_owned(),
            })
            .unwrap();
        assert_eq!(second.asset_dir, first.asset_dir);
        assert_eq!(archive_hits.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn marketplace_theme_v2_preview_raw_fallback_stages_assets_when_archive_fails() {
        let home = tempfile::tempdir().unwrap();
        let src_dir = home.path().join("src-holiday-raw");
        let (manifest, zip_bytes) = write_sample_theme_v2_dir(&src_dir);
        let zip_sha = sha256_hex(&zip_bytes);

        let signing_key = SigningKey::from_bytes(&[13u8; 32]);
        let pub_b64 = BASE64_STANDARD.encode(signing_key.verifying_key().to_bytes());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");
        let now_ms = unix_timestamp_ms();

        let catalog = SignedCatalogDocument {
            schema_version: PLUGIN_CATALOG_SCHEMA_VERSION.to_owned(),
            generated_at: None,
            generated_at_ms: now_ms,
            blocklist: PluginBlocklist::default(),
            entries: vec![SignedCatalogItem {
                entry: PluginMarketEntry {
                    plugin_id: manifest.id.clone(),
                    slug: manifest.slug.clone(),
                    name: manifest.name.clone(),
                    name_locales: BTreeMap::new(),
                    publisher: manifest.publisher.clone(),
                    trust_tier: PluginTrustTier::Official,
                    category: PluginCategory::Theme,
                    description: manifest.description.clone(),
                    description_locales: BTreeMap::new(),
                    latest_version: "0.2.0".to_owned(),
                    compatible_version: Some("0.2.0".to_owned()),
                    min_vibex_version: "0.2.0".to_owned(),
                    repository_url: manifest.repository.clone(),
                    homepage_url: manifest.homepage.clone(),
                    license: Some("MIT".to_owned()),
                    stars: 5,
                    downloads: 10,
                    has_native_ui: false,
                    has_themes: true,
                    has_mcp_servers: false,
                    theme_swatch: None,
                    updated_at_ms: now_ms,
                },
                manifest: manifest.clone(),
                icon_url: None,
                icon_light_url: None,
                icon_dark_url: None,
                readme_url: Some(format!("{base_url}/raw/README.md")),
                readme_locales: BTreeMap::new(),
                screenshots: Vec::new(),
                versions: vec![PluginMarketVersionInfo {
                    version: "0.2.0".to_owned(),
                    min_vibex_version: "0.2.0".to_owned(),
                    nsh_runtime_version: None,
                    // Archive endpoint intentionally missing (404) to force raw fallback.
                    download_url: format!("{base_url}/releases/unavailable.vbxpkg"),
                    sha256: zip_sha,
                    size_bytes: zip_bytes.len() as u64,
                    published_at_ms: now_ms,
                    compatible: true,
                    withdrawn: false,
                    release_notes: None,
                }],
            }],
        };
        let catalog_bytes = serde_json::to_vec(&catalog).unwrap();
        let catalog_sig = BASE64_STANDARD
            .encode(signing_key.sign(&catalog_bytes).to_bytes())
            .into_bytes();

        let routes = Arc::new(BTreeMap::from([
            ("/catalog.v1.json".to_owned(), catalog_bytes),
            ("/catalog.v1.json.sig".to_owned(), catalog_sig),
            (
                "/raw/themes/holiday.json".to_owned(),
                fs::read(src_dir.join("themes/holiday.json")).unwrap(),
            ),
            (
                "/raw/assets/wallpaper-dark.jpg".to_owned(),
                fs::read(src_dir.join("assets/wallpaper-dark.jpg")).unwrap(),
            ),
            (
                "/raw/assets/wallpaper-light.jpg".to_owned(),
                fs::read(src_dir.join("assets/wallpaper-light.jpg")).unwrap(),
            ),
            (
                "/raw/assets/hat.png".to_owned(),
                fs::read(src_dir.join("assets/hat.png")).unwrap(),
            ),
            (
                "/raw/assets/icons/send.svg".to_owned(),
                fs::read(src_dir.join("assets/icons/send.svg")).unwrap(),
            ),
        ]));
        let routes_bg = routes.clone();
        let _server = thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut req_buf = [0u8; 2048];
                let n = stream.read(&mut req_buf).unwrap_or(0);
                let req_line = String::from_utf8_lossy(&req_buf[..n]);
                let path = req_line
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                if let Some(body) = routes_bg.get(path) {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(body);
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });

        let svc = PluginConfigService::new(home.path(), home.path().join("vibex.db"))
            .with_test_catalog_endpoints(vec![base_url], pub_b64);

        let payload = svc
            .preview_plugin_theme(PluginThemePreviewRequest {
                plugin_id: manifest.id,
                version: None,
                theme_slug: "holiday-pack".to_owned(),
            })
            .unwrap();
        let asset_dir = PathBuf::from(
            payload
                .asset_dir
                .as_deref()
                .expect("raw fallback must still stage Theme Pack v2 visual assets"),
        );
        assert!(asset_dir.join("assets/wallpaper-dark.jpg").is_file());
        assert!(asset_dir.join("assets/wallpaper-light.jpg").is_file());
        assert!(asset_dir.join("assets/hat.png").is_file());
        assert!(asset_dir.join("assets/icons/send.svg").is_file());
    }

    #[test]
    fn market_catalog_cache_trust_tiers_server_sort_and_fail_closed_permissions() {
        use ed25519_dalek::{Signer, SigningKey};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use vibex_core::PluginPermissionsUpdateRequest;

        let home = tempfile::tempdir().unwrap();
        let dir_official = home.path().join("src-official");
        let dir_verified_v1 = home.path().join("src-verified-v1");
        let dir_verified_v2 = home.path().join("src-verified-v2");
        let dir_community = home.path().join("src-community");

        let mut m_off = write_sample_plugin_dir(&dir_official, "1.0.0", false);
        m_off.id = PluginId::parse("vibex-ai.official-pack").unwrap();
        m_off.slug = "official-pack".to_owned();
        m_off.name = "Official Pack".to_owned();
        m_off.publisher = "vibex-ai".to_owned();
        fs::write(
            dir_official.join("vibex-plugin.json"),
            serde_json::to_string_pretty(&m_off).unwrap(),
        )
        .unwrap();

        let m_ver_v1 = write_sample_plugin_dir(&dir_verified_v1, "1.0.0", false);
        let m_ver_v2 = write_sample_plugin_dir(&dir_verified_v2, "1.1.0", true);

        let mut m_com = write_sample_plugin_dir(&dir_community, "1.0.0", false);
        m_com.id = PluginId::parse("community.fresh-plugin").unwrap();
        m_com.slug = "fresh-plugin".to_owned();
        m_com.name = "Fresh Plugin".to_owned();
        m_com.publisher = "community".to_owned();
        fs::write(
            dir_community.join("vibex-plugin.json"),
            serde_json::to_string_pretty(&m_com).unwrap(),
        )
        .unwrap();

        let zip_off = build_zip_vbxpkg(&dir_official);
        let zip_ver_v1 = build_zip_vbxpkg(&dir_verified_v1);
        let zip_ver_v2 = build_zip_vbxpkg(&dir_verified_v2);
        let zip_com = build_zip_vbxpkg(&dir_community);
        let svg_icon =
            b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\"></svg>".to_vec();

        let signing_key = SigningKey::from_bytes(&[11u8; 32]);
        let pub_b64 = BASE64_STANDARD.encode(signing_key.verifying_key().to_bytes());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");
        let now_ms = unix_timestamp_ms();

        let mk_entry = |m: &PluginManifest,
                        tier: PluginTrustTier,
                        stars: u64,
                        downloads: u64,
                        updated_at_ms: i64| PluginMarketEntry {
            plugin_id: m.id.clone(),
            slug: m.slug.clone(),
            name: m.name.clone(),
            name_locales: BTreeMap::new(),
            publisher: m.publisher.clone(),
            trust_tier: tier,
            category: PluginCategory::Theme,
            description: m.description.clone(),
            description_locales: BTreeMap::new(),
            latest_version: m.version.clone(),
            compatible_version: Some(m.version.clone()),
            min_vibex_version: "0.2.0".to_owned(),
            repository_url: m.repository.clone(),
            homepage_url: m.homepage.clone(),
            license: Some("MIT".to_owned()),
            stars,
            downloads,
            has_native_ui: false,
            has_themes: true,
            has_mcp_servers: true,
            theme_swatch: None,
            updated_at_ms,
        };

        // Intentionally unsorted order in catalog.v1.json:
        // - community: downloads=5 (high stars=999 ignored), updated=now-1000, first_published=now-1000 (NEWEST)
        // - official:  downloads=200, updated=now-500,  first_published=now-50000 (RECENTLY UPDATED)
        // - verified:  downloads=500, updated=now-2000, first_published=now-80000 (MOST POPULAR)
        let catalog = SignedCatalogDocument {
            schema_version: PLUGIN_CATALOG_SCHEMA_VERSION.to_owned(),
            generated_at: None,
            generated_at_ms: now_ms,
            blocklist: PluginBlocklist::default(),
            entries: vec![
                SignedCatalogItem {
                    entry: mk_entry(&m_com, PluginTrustTier::Community, 999, 5, now_ms - 1_000),
                    manifest: m_com.clone(),
                    icon_url: Some(format!("{base_url}/icon.svg")),
                    icon_light_url: None,
                    icon_dark_url: None,
                    readme_url: None,
                    readme_locales: BTreeMap::new(),
                    screenshots: Vec::new(),
                    versions: vec![PluginMarketVersionInfo {
                        version: "1.0.0".to_owned(),
                        min_vibex_version: "0.2.0".to_owned(),
                        nsh_runtime_version: None,
                        download_url: format!("{base_url}/com-1.0.0.vbxpkg"),
                        sha256: sha256_hex(&zip_com),
                        size_bytes: zip_com.len() as u64,
                        published_at_ms: now_ms - 1_000,
                        compatible: true,
                        withdrawn: false,
                        release_notes: None,
                    }],
                },
                SignedCatalogItem {
                    entry: mk_entry(&m_off, PluginTrustTier::Official, 50, 200, now_ms - 500),
                    manifest: m_off.clone(),
                    icon_url: Some(format!("{base_url}/icon.svg")),
                    icon_light_url: None,
                    icon_dark_url: None,
                    readme_url: None,
                    readme_locales: BTreeMap::new(),
                    screenshots: Vec::new(),
                    versions: vec![PluginMarketVersionInfo {
                        version: "1.0.0".to_owned(),
                        min_vibex_version: "0.2.0".to_owned(),
                        nsh_runtime_version: None,
                        download_url: format!("{base_url}/off-1.0.0.vbxpkg"),
                        sha256: sha256_hex(&zip_off),
                        size_bytes: zip_off.len() as u64,
                        published_at_ms: now_ms - 50_000,
                        compatible: true,
                        withdrawn: false,
                        release_notes: None,
                    }],
                },
                SignedCatalogItem {
                    entry: mk_entry(
                        &m_ver_v2,
                        PluginTrustTier::Verified,
                        90,
                        500,
                        now_ms - 2_000,
                    ),
                    manifest: m_ver_v2.clone(),
                    icon_url: Some(format!("{base_url}/icon.svg")),
                    icon_light_url: None,
                    icon_dark_url: None,
                    readme_url: None,
                    readme_locales: BTreeMap::new(),
                    screenshots: Vec::new(),
                    versions: vec![
                        PluginMarketVersionInfo {
                            version: "1.1.0".to_owned(),
                            min_vibex_version: "0.2.0".to_owned(),
                            nsh_runtime_version: None,
                            download_url: format!("{base_url}/ver-1.1.0.vbxpkg"),
                            sha256: sha256_hex(&zip_ver_v2),
                            size_bytes: zip_ver_v2.len() as u64,
                            published_at_ms: now_ms - 2_000,
                            compatible: true,
                            withdrawn: false,
                            release_notes: None,
                        },
                        PluginMarketVersionInfo {
                            version: "1.0.0".to_owned(),
                            min_vibex_version: "0.2.0".to_owned(),
                            nsh_runtime_version: None,
                            download_url: format!("{base_url}/ver-1.0.0.vbxpkg"),
                            sha256: sha256_hex(&zip_ver_v1),
                            size_bytes: zip_ver_v1.len() as u64,
                            published_at_ms: now_ms - 80_000,
                            compatible: true,
                            withdrawn: false,
                            release_notes: None,
                        },
                    ],
                },
            ],
        };
        let catalog_bytes = serde_json::to_vec(&catalog).unwrap();
        let catalog_sig = BASE64_STANDARD
            .encode(signing_key.sign(&catalog_bytes).to_bytes())
            .into_bytes();
        let adv = SignedAdvisoriesDocument {
            schema_version: PLUGIN_ADVISORIES_SCHEMA_VERSION.to_owned(),
            generated_at_ms: now_ms,
            advisories: Vec::new(),
        };
        let adv_bytes = serde_json::to_vec(&adv).unwrap();
        let adv_sig = BASE64_STANDARD
            .encode(signing_key.sign(&adv_bytes).to_bytes())
            .into_bytes();

        let routes: Arc<BTreeMap<String, Vec<u8>>> = Arc::new(BTreeMap::from([
            ("/catalog.v1.json".to_owned(), catalog_bytes),
            ("/catalog.v1.json.sig".to_owned(), catalog_sig),
            ("/advisories.v1.json".to_owned(), adv_bytes),
            ("/advisories.v1.json.sig".to_owned(), adv_sig),
            ("/off-1.0.0.vbxpkg".to_owned(), zip_off),
            ("/ver-1.0.0.vbxpkg".to_owned(), zip_ver_v1),
            ("/ver-1.1.0.vbxpkg".to_owned(), zip_ver_v2),
            ("/com-1.0.0.vbxpkg".to_owned(), zip_com),
            ("/icon.svg".to_owned(), svg_icon),
        ]));
        let catalog_hits = Arc::new(AtomicUsize::new(0));
        let advisory_hits = Arc::new(AtomicUsize::new(0));
        let routes_bg = routes.clone();
        let catalog_hits_bg = catalog_hits.clone();
        let advisory_hits_bg = advisory_hits.clone();
        let _server = thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut req_buf = [0u8; 2048];
                let n = stream.read(&mut req_buf).unwrap_or(0);
                let req_line = String::from_utf8_lossy(&req_buf[..n]);
                let path = req_line
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                if path == "/catalog.v1.json" {
                    catalog_hits_bg.fetch_add(1, Ordering::SeqCst);
                } else if path == "/advisories.v1.json" {
                    advisory_hits_bg.fetch_add(1, Ordering::SeqCst);
                }
                if let Some(body) = routes_bg.get(path) {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(body);
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });

        let svc = PluginConfigService::new(home.path(), home.path().join("vibex.db"))
            .with_test_catalog_endpoints(vec![base_url], pub_b64);

        // 1. Official & Verified multi-tier filter returns BOTH Official and Verified, excluding Community.
        let official_and_verified = svc
            .search_plugin_market(PluginMarketSearchRequest {
                trust_tiers: vec![PluginTrustTier::Official, PluginTrustTier::Verified],
                sort: PluginMarketSortOrder::Popular,
                ..Default::default()
            })
            .unwrap();
        let ids: Vec<&str> = official_and_verified
            .entries
            .iter()
            .map(|e| e.plugin_id.as_str())
            .collect();
        assert_eq!(ids, vec!["acme.ink-mountain", "vibex-ai.official-pack"]);

        // 2. Server-side sort is global across pages and distinguishes RecentlyUpdated vs Newest.
        let pop_page1 = svc
            .search_plugin_market(PluginMarketSearchRequest {
                sort: PluginMarketSortOrder::Popular,
                limit: 2,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(pop_page1.entries[0].plugin_id.as_str(), "acme.ink-mountain");
        assert_eq!(
            pop_page1.entries[1].plugin_id.as_str(),
            "vibex-ai.official-pack"
        );
        let recent = svc
            .search_plugin_market(PluginMarketSearchRequest {
                sort: PluginMarketSortOrder::RecentlyUpdated,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            recent.entries[0].plugin_id.as_str(),
            "vibex-ai.official-pack"
        );
        let newest = svc
            .search_plugin_market(PluginMarketSearchRequest {
                sort: PluginMarketSortOrder::Newest,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            newest.entries[0].plugin_id.as_str(),
            "community.fresh-plugin"
        );

        // 3. Fetching icons for all 3 plugins reuses the in-memory catalog cache (still only 1 network fetch!).
        let _ = svc.get_plugin_market_icon(&m_off.id).unwrap();
        let _ = svc.get_plugin_market_icon(&m_ver_v1.id).unwrap();
        let _ = svc.get_plugin_market_icon(&m_com.id).unwrap();
        assert_eq!(
            catalog_hits.load(Ordering::SeqCst),
            1,
            "catalog must be fetched once and served from TTL cache across searches and icon lookups"
        );
        assert_eq!(advisory_hits.load(Ordering::SeqCst), 1);

        // 3b. Explicit `force_refresh: true` bypasses the in-memory TTL cache and fetches fresh data.
        let forced = svc
            .search_plugin_market(PluginMarketSearchRequest {
                force_refresh: true,
                ..Default::default()
            })
            .unwrap();
        assert!(!forced.catalog_stale);
        assert_eq!(
            catalog_hits.load(Ordering::SeqCst),
            2,
            "force_refresh must bypass the in-memory TTL cache"
        );
        assert_eq!(advisory_hits.load(Ordering::SeqCst), 2);

        // 4. Fail-closed install: empty `approved_permissions` denies all capabilities.
        svc.install_plugin(
            PluginInstallRequest {
                plugin_id: Some(m_off.id.clone()),
                version: Some("1.0.0".to_owned()),
                source_uri: None,
                approved_permissions: Vec::new(),
            },
            None,
        )
        .unwrap();
        let off_detail = svc.get_plugin_detail(&m_off.id).unwrap();
        assert!(!off_detail.permissions.is_empty());
        assert!(
            off_detail.permissions.iter().all(|p| !p.granted),
            "empty approved_permissions must deny all declared capabilities closed"
        );

        // 5. Updating a plugin preserves revoked permissions (`storage = false`) while granting newly approved `workspace.write`.
        svc.install_plugin(
            PluginInstallRequest {
                plugin_id: Some(m_ver_v1.id.clone()),
                version: Some("1.0.0".to_owned()),
                source_uri: None,
                approved_permissions: vec!["workspace.read".to_owned(), "storage".to_owned()],
            },
            None,
        )
        .unwrap();
        svc.set_plugin_permissions(PluginPermissionsUpdateRequest {
            plugin_id: m_ver_v1.id.clone(),
            grants: BTreeMap::from([("storage".to_owned(), false)]),
        })
        .unwrap();
        svc.update_plugin(
            PluginUpdateRequest {
                plugin_id: m_ver_v1.id.clone(),
                target_version: Some("1.1.0".to_owned()),
                approved_new_permissions: true,
            },
            None,
        )
        .unwrap();
        let ver_detail = svc.get_plugin_detail(&m_ver_v1.id).unwrap();
        let perms: BTreeMap<&str, bool> = ver_detail
            .permissions
            .iter()
            .map(|p| (p.capability_key.as_str(), p.granted))
            .collect();
        assert_eq!(perms.get("workspace.read"), Some(&true));
        assert_eq!(
            perms.get("storage"),
            Some(&false),
            "user-revoked permission must NOT be re-granted during plugin update"
        );
        assert_eq!(perms.get("workspace.write"), Some(&true));

        // 6. Unsigned local archive spoofing an existing marketplace plugin ID is rejected.
        let spoof_zip_path = home.path().join("spoof-official.vbxpkg");
        fs::write(&spoof_zip_path, build_zip_vbxpkg(&dir_official)).unwrap();
        let spoof_err = svc
            .install_plugin(
                PluginInstallRequest {
                    plugin_id: None,
                    version: None,
                    source_uri: Some(spoof_zip_path.to_string_lossy().into_owned()),
                    approved_permissions: Vec::new(),
                },
                None,
            )
            .unwrap_err();
        assert_eq!(spoof_err.code, "plugin_id_conflict");

        // 7. Explicit `check_plugin_updates()` forces a fresh catalog & advisory check.
        let _ = svc.check_plugin_updates().unwrap();
        assert_eq!(catalog_hits.load(Ordering::SeqCst), 3);
        assert_eq!(advisory_hits.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn poll_advisories_skips_network_when_empty_and_reports_newly_quarantined_once() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::thread;

        let home = tempfile::tempdir().unwrap();
        let signing = SigningKey::from_bytes(&[73u8; 32]);
        let pub_b64 = BASE64_STANDARD.encode(signing.verifying_key().to_bytes());
        let now_ms = unix_timestamp_ms();

        let dir_target = home.path().join("src-poll-target");
        let target_manifest = write_sample_plugin_dir(&dir_target, "1.0.0", false);

        let advisory_doc = SignedAdvisoriesDocument {
            schema_version: PLUGIN_ADVISORIES_SCHEMA_VERSION.to_owned(),
            generated_at_ms: now_ms,
            advisories: vec![PluginAdvisory {
                advisory_id: "ADV-2026-99".to_owned(),
                plugin_id: target_manifest.id.clone(),
                affected_version_range: "<= 1.0.0".to_owned(),
                severity: PluginAdvisorySeverity::Critical,
                reason: "critical supply-chain recall".to_owned(),
                reference_url: None,
                fetched_at_ms: now_ms,
            }],
        };
        let adv_bytes = serde_json::to_vec(&advisory_doc).unwrap();
        let adv_sig = BASE64_STANDARD
            .encode(signing.sign(&adv_bytes).to_bytes())
            .into_bytes();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let routes: Arc<BTreeMap<String, Vec<u8>>> = Arc::new(BTreeMap::from([
            ("/advisories.v1.json".to_owned(), adv_bytes),
            ("/advisories.v1.json.sig".to_owned(), adv_sig),
        ]));
        let advisory_hits = Arc::new(AtomicUsize::new(0));
        let routes_bg = routes.clone();
        let advisory_hits_bg = advisory_hits.clone();
        let _server = thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut req_buf = [0u8; 2048];
                let n = stream.read(&mut req_buf).unwrap_or(0);
                let req_line = String::from_utf8_lossy(&req_buf[..n]);
                let path = req_line
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                if path == "/advisories.v1.json" {
                    advisory_hits_bg.fetch_add(1, Ordering::SeqCst);
                }
                if let Some(body) = routes_bg.get(path) {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(body);
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });

        let svc = PluginConfigService::new(home.path(), home.path().join("vibex.db"))
            .with_test_catalog_endpoints(vec![base_url], pub_b64);

        // With zero installed plugins, background polling must skip network I/O.
        let empty_poll = svc.poll_advisories_and_quarantine().unwrap();
        assert!(!empty_poll.checked_remote);
        assert!(empty_poll.matched_advisories.is_empty());
        assert!(empty_poll.newly_quarantined.is_empty());
        assert_eq!(advisory_hits.load(Ordering::SeqCst), 0);

        // Attach a matching local plugin, then run background poll.
        svc.attach_local_plugin(PluginLocalAttachRequest {
            directory: dir_target.to_string_lossy().into_owned(),
            created_by_session_id: None,
            approved_permissions: vec!["storage".to_owned()],
        })
        .unwrap();

        let first_poll = svc.poll_advisories_and_quarantine().unwrap();
        assert!(first_poll.checked_remote);
        assert_eq!(first_poll.matched_advisories.len(), 1);
        assert_eq!(first_poll.newly_quarantined.len(), 1);
        assert_eq!(first_poll.newly_quarantined[0].advisory_id, "ADV-2026-99");
        assert_eq!(advisory_hits.load(Ordering::SeqCst), 1);

        let detail = svc.get_plugin_detail(&target_manifest.id).unwrap();
        assert_eq!(
            detail.plugin.lifecycle_state,
            PluginLifecycleState::DisabledByAdvisory
        );

        // Subsequent poll still sees the matched advisory, but does NOT report
        // it as newly quarantined a second time.
        let second_poll = svc.poll_advisories_and_quarantine().unwrap();
        assert!(second_poll.checked_remote);
        assert_eq!(second_poll.matched_advisories.len(), 1);
        assert!(second_poll.newly_quarantined.is_empty());
        assert_eq!(advisory_hits.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn poll_and_apply_auto_updates_upgrades_safe_official_and_holds_escalations() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::thread;

        let home = tempfile::tempdir().unwrap();
        let signing = SigningKey::from_bytes(&[88u8; 32]);
        let pub_b64 = BASE64_STANDARD.encode(signing.verifying_key().to_bytes());
        let now_ms = unix_timestamp_ms();

        // Build three marketplace plugins:
        // 1. Official safe update (1.0.0 -> 1.1.0, identical permissions) => auto-applied
        // 2. Verified escalating update (1.0.0 -> 1.1.0, adds workspace.write) => held pending
        // 3. Community safe update (1.0.0 -> 1.1.0, Default policy) => held pending
        let make_custom_plugin = |root: &Path,
                                  id: &str,
                                  slug: &str,
                                  version: &str,
                                  write_perm: bool|
         -> PluginManifest {
            let mut m = write_sample_plugin_dir(root, version, write_perm);
            m.id = PluginId::parse(id).unwrap();
            m.slug = slug.to_owned();
            m.name = format!("Plugin {slug}");
            fs::write(
                root.join("vibex-plugin.json"),
                serde_json::to_vec_pretty(&m).unwrap(),
            )
            .unwrap();
            m
        };

        let dir_off_v1 = home.path().join("auto-off-v1");
        let dir_off_v2 = home.path().join("auto-off-v2");
        let dir_esc_v1 = home.path().join("auto-esc-v1");
        let dir_esc_v2 = home.path().join("auto-esc-v2");
        let dir_com_v1 = home.path().join("auto-com-v1");
        let dir_com_v2 = home.path().join("auto-com-v2");

        let m_off_v1 = make_custom_plugin(
            &dir_off_v1,
            "vibex-ai.auto-safe",
            "auto-safe",
            "1.0.0",
            false,
        );
        let m_off_v2 = make_custom_plugin(
            &dir_off_v2,
            "vibex-ai.auto-safe",
            "auto-safe",
            "1.1.0",
            false,
        );
        let m_esc_v1 = make_custom_plugin(&dir_esc_v1, "acme.auto-esc", "auto-esc", "1.0.0", false);
        let m_esc_v2 = make_custom_plugin(&dir_esc_v2, "acme.auto-esc", "auto-esc", "1.1.0", true);
        let m_com_v1 =
            make_custom_plugin(&dir_com_v1, "indie.auto-com", "auto-com", "1.0.0", false);
        let m_com_v2 =
            make_custom_plugin(&dir_com_v2, "indie.auto-com", "auto-com", "1.1.0", false);

        let zip_off_v1 = build_zip_vbxpkg(&dir_off_v1);
        let zip_off_v2 = build_zip_vbxpkg(&dir_off_v2);
        let zip_esc_v1 = build_zip_vbxpkg(&dir_esc_v1);
        let zip_esc_v2 = build_zip_vbxpkg(&dir_esc_v2);
        let zip_com_v1 = build_zip_vbxpkg(&dir_com_v1);
        let zip_com_v2 = build_zip_vbxpkg(&dir_com_v2);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());

        let mk_item = |m_latest: &PluginManifest,
                       tier: PluginTrustTier,
                       v1_url: &str,
                       v1_zip: &[u8],
                       v2_url: &str,
                       v2_zip: &[u8]| SignedCatalogItem {
            entry: PluginMarketEntry {
                plugin_id: m_latest.id.clone(),
                slug: m_latest.slug.clone(),
                name: m_latest.name.clone(),
                name_locales: BTreeMap::new(),
                publisher: m_latest.publisher.clone(),
                trust_tier: tier,
                category: m_latest.category,
                description: m_latest.description.clone(),
                description_locales: BTreeMap::new(),
                latest_version: m_latest.version.clone(),
                compatible_version: Some(m_latest.version.clone()),
                min_vibex_version: m_latest.min_vibex_version.clone(),
                repository_url: None,
                homepage_url: None,
                license: Some("MIT".to_owned()),
                stars: 10,
                downloads: 100,
                has_native_ui: false,
                has_themes: true,
                has_mcp_servers: true,
                theme_swatch: None,
                updated_at_ms: now_ms,
            },
            manifest: m_latest.clone(),
            icon_url: None,
            icon_light_url: None,
            icon_dark_url: None,
            readme_url: None,
            readme_locales: BTreeMap::new(),
            screenshots: Vec::new(),
            versions: vec![
                PluginMarketVersionInfo {
                    version: "1.1.0".to_owned(),
                    min_vibex_version: "0.2.0".to_owned(),
                    nsh_runtime_version: None,
                    download_url: format!("{base_url}{v2_url}"),
                    sha256: sha256_hex(v2_zip),
                    size_bytes: v2_zip.len() as u64,
                    published_at_ms: now_ms,
                    compatible: true,
                    withdrawn: false,
                    release_notes: None,
                },
                PluginMarketVersionInfo {
                    version: "1.0.0".to_owned(),
                    min_vibex_version: "0.2.0".to_owned(),
                    nsh_runtime_version: None,
                    download_url: format!("{base_url}{v1_url}"),
                    sha256: sha256_hex(v1_zip),
                    size_bytes: v1_zip.len() as u64,
                    published_at_ms: now_ms - 10_000,
                    compatible: true,
                    withdrawn: false,
                    release_notes: None,
                },
            ],
        };

        let catalog = SignedCatalogDocument {
            schema_version: PLUGIN_CATALOG_SCHEMA_VERSION.to_owned(),
            generated_at: None,
            generated_at_ms: now_ms,
            blocklist: PluginBlocklist::default(),
            entries: vec![
                mk_item(
                    &m_off_v2,
                    PluginTrustTier::Official,
                    "/off-1.0.0.vbxpkg",
                    &zip_off_v1,
                    "/off-1.1.0.vbxpkg",
                    &zip_off_v2,
                ),
                mk_item(
                    &m_esc_v2,
                    PluginTrustTier::Verified,
                    "/esc-1.0.0.vbxpkg",
                    &zip_esc_v1,
                    "/esc-1.1.0.vbxpkg",
                    &zip_esc_v2,
                ),
                mk_item(
                    &m_com_v2,
                    PluginTrustTier::Community,
                    "/com-1.0.0.vbxpkg",
                    &zip_com_v1,
                    "/com-1.1.0.vbxpkg",
                    &zip_com_v2,
                ),
            ],
        };
        let cat_bytes = serde_json::to_vec(&catalog).unwrap();
        let cat_sig = BASE64_STANDARD
            .encode(signing.sign(&cat_bytes).to_bytes())
            .into_bytes();
        let adv = SignedAdvisoriesDocument {
            schema_version: PLUGIN_ADVISORIES_SCHEMA_VERSION.to_owned(),
            generated_at_ms: now_ms,
            advisories: Vec::new(),
        };
        let adv_bytes = serde_json::to_vec(&adv).unwrap();
        let adv_sig = BASE64_STANDARD
            .encode(signing.sign(&adv_bytes).to_bytes())
            .into_bytes();

        let routes: Arc<BTreeMap<String, Vec<u8>>> = Arc::new(BTreeMap::from([
            ("/catalog.v1.json".to_owned(), cat_bytes),
            ("/catalog.v1.json.sig".to_owned(), cat_sig),
            ("/advisories.v1.json".to_owned(), adv_bytes),
            ("/advisories.v1.json.sig".to_owned(), adv_sig),
            ("/off-1.0.0.vbxpkg".to_owned(), zip_off_v1),
            ("/off-1.1.0.vbxpkg".to_owned(), zip_off_v2),
            ("/esc-1.0.0.vbxpkg".to_owned(), zip_esc_v1),
            ("/esc-1.1.0.vbxpkg".to_owned(), zip_esc_v2),
            ("/com-1.0.0.vbxpkg".to_owned(), zip_com_v1),
            ("/com-1.1.0.vbxpkg".to_owned(), zip_com_v2),
        ]));
        let catalog_hits = Arc::new(AtomicUsize::new(0));
        let routes_bg = routes.clone();
        let hits_bg = catalog_hits.clone();
        let _server = thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut req_buf = [0u8; 2048];
                let n = stream.read(&mut req_buf).unwrap_or(0);
                let req_line = String::from_utf8_lossy(&req_buf[..n]);
                let path = req_line
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                if path == "/catalog.v1.json" {
                    hits_bg.fetch_add(1, Ordering::SeqCst);
                }
                if let Some(body) = routes_bg.get(path) {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(body);
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });

        let svc = PluginConfigService::new(home.path(), home.path().join("vibex.db"))
            .with_test_catalog_endpoints(vec![base_url], pub_b64);

        // 0 plugins -> zero network requests.
        let empty = svc.poll_and_apply_auto_updates().unwrap();
        assert!(!empty.checked_remote);
        assert_eq!(catalog_hits.load(Ordering::SeqCst), 0);

        // Install v1.0.0 of all three plugins.
        for id in [&m_off_v1.id, &m_esc_v1.id, &m_com_v1.id] {
            svc.install_plugin(
                PluginInstallRequest {
                    plugin_id: Some(id.clone()),
                    version: Some("1.0.0".to_owned()),
                    source_uri: None,
                    approved_permissions: vec!["workspace.read".to_owned(), "storage".to_owned()],
                },
                None,
            )
            .unwrap();
        }

        // Run background auto-update patrol.
        let outcome = svc.poll_and_apply_auto_updates().unwrap();
        assert!(outcome.checked_remote);
        assert!(outcome.failed_updates.is_empty());
        assert_eq!(outcome.applied_updates.len(), 1);
        assert_eq!(outcome.applied_updates[0].plugin_id, m_off_v1.id);
        assert_eq!(outcome.applied_updates[0].installed_version, "1.1.0");

        // Escalating Verified plugin and Default-policy Community plugin stay pending on 1.0.0.
        let pending_ids: Vec<&str> = outcome
            .pending_candidates
            .iter()
            .map(|c| c.plugin_id.as_str())
            .collect();
        assert!(pending_ids.contains(&"acme.auto-esc"));
        assert!(pending_ids.contains(&"indie.auto-com"));
        assert_eq!(
            svc.get_plugin_detail(&m_esc_v1.id)
                .unwrap()
                .plugin
                .installed_version,
            "1.0.0"
        );
        assert_eq!(
            svc.get_plugin_detail(&m_com_v1.id)
                .unwrap()
                .plugin
                .installed_version,
            "1.0.0"
        );
    }

    #[test]
    fn lenient_catalog_deserialization_skips_malformed_entries_without_failing_catalog() {
        let raw = serde_json::json!({
            "schemaVersion": PLUGIN_CATALOG_SCHEMA_VERSION,
            "generatedAt": "2026-12-25T10:00:00Z",
            "generatedAtMs": 1_798_192_800_000_i64,
            "entries": [
                {
                    "entry": {
                        "pluginId": "vibex-ai.broken-entry",
                        "slug": "broken-entry",
                        "name": "Broken Entry",
                        "publisher": "vibex-ai",
                        "trustTier": "official",
                        "category": "mcp_bundle",
                        "description": "Malformed capabilities object",
                        "latestVersion": "0.1.0",
                        "compatibleVersion": "0.1.0",
                        "minVibexVersion": "0.2.0",
                        "stars": 0,
                        "downloads": 0,
                        "hasNativeUi": false,
                        "hasThemes": false,
                        "hasMcpServers": false,
                        "updatedAtMs": 1_798_192_800_000_i64
                    },
                    "manifest": {
                        "schemaVersion": "vibex-plugin.v1",
                        "id": "vibex-ai.broken-entry",
                        "slug": "broken-entry",
                        "name": "Broken Entry",
                        "version": "0.1.0",
                        "minVibexVersion": "0.2.0",
                        "publisher": "vibex-ai",
                        "license": "MIT",
                        "description": "Malformed capabilities object",
                        "capabilities": {
                            "workspace": { "read": true }
                        }
                    }
                },
                {
                    "entry": {
                        "pluginId": "vibex-ai.valid-entry",
                        "slug": "valid-entry",
                        "name": "Valid Entry",
                        "publisher": "vibex-ai",
                        "trustTier": "official",
                        "category": "mcp_bundle",
                        "description": "Valid manifest with omitted mcpServers displayName",
                        "latestVersion": "0.1.1",
                        "compatibleVersion": "0.1.1",
                        "minVibexVersion": "0.2.0",
                        "stars": 0,
                        "downloads": 0,
                        "hasNativeUi": false,
                        "hasThemes": false,
                        "hasMcpServers": true,
                        "updatedAtMs": 1_798_192_800_000_i64
                    },
                    "manifest": {
                        "schemaVersion": "vibex-plugin.v1",
                        "id": "vibex-ai.valid-entry",
                        "slug": "valid-entry",
                        "name": "Valid Entry",
                        "version": "0.1.1",
                        "minVibexVersion": "0.2.0",
                        "publisher": "vibex-ai",
                        "license": "MIT",
                        "description": "Valid manifest with omitted mcpServers displayName",
                        "contributes": {
                            "mcpServers": [
                                {
                                    "id": "demo-mcp",
                                    "transport": "http",
                                    "url": "https://example.com/mcp"
                                }
                            ]
                        },
                        "capabilities": {
                            "workspace": ["read"],
                            "agent": ["read", "send"]
                        }
                    }
                }
            ]
        });

        let doc: SignedCatalogDocument =
            serde_json::from_value(raw).expect("catalog should tolerate malformed item");
        assert_eq!(doc.entries.len(), 1);
        assert_eq!(
            doc.entries[0].entry.plugin_id.as_str(),
            "vibex-ai.valid-entry"
        );
        assert_eq!(
            doc.entries[0].manifest.contributes.mcp_servers[0].display_name,
            ""
        );
        assert!(doc.entries[0].manifest.validate_strict().is_ok());
    }

    #[test]
    fn write_cache_file_atomic_handles_concurrent_writers_without_corruption_or_tmp_leftovers() {
        let dir = tempfile::tempdir().unwrap();
        let cache_dir = dir.path().join("icons");
        let target = cache_dir.join("acme.demo-123456789abc.bin");
        let png_header: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let payload_len = 8 + 16 * 1024;
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));

        std::thread::scope(|scope| {
            let mut writers = Vec::with_capacity(8);
            for writer_id in 0..8u8 {
                let target_ref = &target;
                writers.push(scope.spawn(move || {
                    let mut payload = Vec::with_capacity(payload_len);
                    payload.extend_from_slice(&png_header);
                    payload.resize(payload_len, b'A' + writer_id);
                    for _ in 0..25 {
                        write_cache_file_atomic(target_ref, &payload)
                            .expect("atomic cache write should succeed");
                    }
                }));
            }

            for _ in 0..4 {
                let target_ref = &target;
                let done_ref = &done;
                scope.spawn(move || {
                    while !done_ref.load(Ordering::Acquire) {
                        if let Ok(bytes) = fs::read(target_ref) {
                            assert_eq!(bytes.len(), payload_len, "must never observe partial file");
                            assert_eq!(sniff_icon_mime(&bytes), Some("image/png"));
                            let tag = bytes[8];
                            assert!(
                                bytes[8..].iter().all(|&b| b == tag),
                                "must never observe torn/interleaved payload"
                            );
                        }
                    }
                });
            }

            for writer in writers {
                writer.join().expect("writer thread should not panic");
            }
            done.store(true, Ordering::Release);
        });

        let final_bytes = fs::read(&target).expect("final cached file exists");
        assert_eq!(final_bytes.len(), payload_len);
        assert_eq!(sniff_icon_mime(&final_bytes), Some("image/png"));
        let tag = final_bytes[8];
        assert!(final_bytes[8..].iter().all(|&b| b == tag));

        let leftovers: Vec<_> = fs::read_dir(&cache_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty(), "leftover tmp files: {leftovers:?}");
    }

    #[test]
    fn market_cache_slot_evicts_idle_entries_to_stay_bounded() {
        let test_tag = format!("bounded-slot-test-{}", std::process::id());
        let make_key = |label: &str| MarketCacheKey {
            cache_root: PathBuf::from(format!("/nonexistent/{test_tag}/{label}")),
            endpoints: vec![format!("https://example.invalid/{label}")],
            public_key_b64: test_tag.clone(),
        };

        let active_key = make_key("active");
        let active_slot = market_cache_slot(&active_key);

        // Phase 1: >64 empty idle keys trigger soft-limit eviction at 32.
        for i in 0..80 {
            let _ = market_cache_slot(&make_key(&format!("empty-{i}")));
        }
        {
            let guard = market_cache_slots()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            assert!(guard.contains_key(&active_key));
            let empty_remaining = guard
                .keys()
                .filter(|k| k.public_key_b64 == test_tag && *k != &active_key)
                .count();
            assert!(
                empty_remaining <= MARKET_CACHE_SLOT_SOFT_LIMIT,
                "expected empty idle slots <= {MARKET_CACHE_SLOT_SOFT_LIMIT}, got {empty_remaining}"
            );
        }

        // Phase 2: >64 fresh (non-expired) idle keys trigger hard-limit eviction at 64.
        for i in 0..80 {
            let slot = market_cache_slot(&make_key(&format!("fresh-{i}")));
            *slot.advisories.lock().unwrap() = Some(CachedAdvisoriesEntry {
                advisories: Vec::new(),
                fetched_at: Instant::now(),
            });
        }
        {
            let guard = market_cache_slots()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            assert!(guard.contains_key(&active_key));
            let total_test_keys = guard
                .keys()
                .filter(|k| k.public_key_b64 == test_tag)
                .count();
            assert!(
                total_test_keys <= MARKET_CACHE_SLOT_HARD_LIMIT,
                "expected bounded slots <= {MARKET_CACHE_SLOT_HARD_LIMIT}, got {total_test_keys}"
            );
        }

        drop(active_slot);
    }

    #[test]
    fn write_cache_file_atomic_enforces_0600_symlink_safety_and_cleanup_on_rename_error() {
        let dir = tempfile::tempdir().unwrap();
        let cache_dir = dir.path().join("market-cache");
        let target = cache_dir.join("catalog.v1.json");

        write_cache_file_atomic(&target, br#"{"schemaVersion":"1"}"#)
            .expect("initial cache file write");
        assert_eq!(fs::read(&target).unwrap(), br#"{"schemaVersion":"1"}"#);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "cache file must have 0600 permissions");
        }

        // Symlink at target path is replaced without overwriting the symlink target.
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt as _, symlink};

            let sentinel = dir.path().join("sentinel-cache.json");
            fs::write(&sentinel, b"sentinel-untouched").unwrap();
            fs::remove_file(&target).unwrap();
            symlink(&sentinel, &target).unwrap();

            write_cache_file_atomic(&target, br#"{"schemaVersion":"2"}"#)
                .expect("atomic replace symlinked cache file");
            assert_eq!(fs::read(&sentinel).unwrap(), b"sentinel-untouched");
            let meta = fs::symlink_metadata(&target).unwrap();
            assert!(meta.file_type().is_file() && !meta.file_type().is_symlink());
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
            assert_eq!(fs::read(&target).unwrap(), br#"{"schemaVersion":"2"}"#);
        }

        // Blocking directory at target cleans up sibling temp file on rename failure.
        let blocking_dir = cache_dir.join("blocked-cache.json");
        fs::create_dir_all(&blocking_dir).unwrap();
        let err = write_cache_file_atomic(&blocking_dir, b"{}")
            .expect_err("renaming cache file over directory must fail");
        assert_ne!(err.kind(), std::io::ErrorKind::InvalidInput);

        let leftovers: Vec<_> = fs::read_dir(&cache_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty(), "leftover tmp files: {leftovers:?}");
    }

    #[test]
    fn verified_cache_writes_atomically_and_reads_bounded_without_symlinks() {
        let home = tempfile::tempdir().unwrap();
        let signing_key = SigningKey::from_bytes(&[41u8; 32]);
        let pub_b64 = BASE64_STANDARD.encode(signing_key.verifying_key().as_bytes());
        let svc = PluginConfigService::new(home.path(), home.path().join("vibex.db"))
            .with_test_catalog_endpoints(Vec::new(), pub_b64);

        let payload = br#"{"schemaVersion":"1","entries":[]}"#;
        let sig_b64 = BASE64_STANDARD.encode(signing_key.sign(payload).to_bytes());
        svc.write_verified_cache("catalog.v1.json", payload, sig_b64.as_bytes())
            .expect("atomic verified cache write");

        let cache_dir = svc.cache_root();
        let json_path = cache_dir.join("catalog.v1.json");
        let sig_path = cache_dir.join("catalog.v1.json.sig");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&json_path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(&sig_path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        let loaded: Value = svc
            .read_verified_cache("catalog.v1.json")
            .expect("read verified cache");
        assert_eq!(loaded["schemaVersion"], "1");

        // Oversized cache JSON and signature files are rejected without slurping.
        File::create(&json_path)
            .and_then(|file| file.set_len(MAX_VERIFIED_CACHE_JSON_BYTES as u64 + 1))
            .unwrap();
        let err = svc
            .read_verified_cache::<Value>("catalog.v1.json")
            .unwrap_err();
        assert_eq!(err.code, "plugin_cache_read_failed");

        svc.write_verified_cache("catalog.v1.json", payload, sig_b64.as_bytes())
            .unwrap();
        File::create(&sig_path)
            .and_then(|file| file.set_len(MAX_VERIFIED_CACHE_SIG_BYTES as u64 + 1))
            .unwrap();
        let err = svc
            .read_verified_cache::<Value>("catalog.v1.json")
            .unwrap_err();
        assert_eq!(err.code, "plugin_cache_read_failed");

        // Symlinked cache entries are rejected on read and replaced safely on write.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let outside_json = home.path().join("outside.json");
            let outside_sig = home.path().join("outside.sig");
            fs::write(&outside_json, payload).unwrap();
            fs::write(&outside_sig, sig_b64.as_bytes()).unwrap();
            fs::remove_file(&json_path).unwrap();
            fs::remove_file(&sig_path).unwrap();
            symlink(&outside_json, &json_path).unwrap();
            symlink(&outside_sig, &sig_path).unwrap();

            let err = svc
                .read_verified_cache::<Value>("catalog.v1.json")
                .unwrap_err();
            assert_eq!(err.code, "plugin_cache_read_failed");
            assert!(
                svc.read_verified_cache_if_fresh::<Value>(
                    "catalog.v1.json",
                    Duration::from_secs(3600)
                )
                .is_none()
            );

            // Atomic write replaces the symlinks without modifying the outside targets.
            let payload_v2 = br#"{"schemaVersion":"2","entries":[]}"#;
            let sig_v2 = BASE64_STANDARD.encode(signing_key.sign(payload_v2).to_bytes());
            svc.write_verified_cache("catalog.v1.json", payload_v2, sig_v2.as_bytes())
                .expect("replace symlinked cache atomically");
            assert_eq!(fs::read(&outside_json).unwrap(), payload);
            assert_eq!(fs::read(&outside_sig).unwrap(), sig_b64.as_bytes());
            let loaded_v2: Value = svc
                .read_verified_cache("catalog.v1.json")
                .expect("read replaced verified cache");
            assert_eq!(loaded_v2["schemaVersion"], "2");
        }
    }

    #[test]
    fn bounded_plugin_readers_enforce_limits_confinement_and_symlink_policy() {
        let dir = tempfile::tempdir().unwrap();

        // Local archive reader enforces PLUGIN_MAX_THEME_ARCHIVE_BYTES without slurping,
        // and allows user-supplied symlinks to regular files.
        let valid_archive = dir.path().join("valid.vbxpkg");
        fs::write(&valid_archive, b"PK\x03\x04demo").unwrap();
        assert_eq!(
            read_local_archive_bytes(&valid_archive).unwrap(),
            b"PK\x03\x04demo"
        );

        let oversized_archive = dir.path().join("oversized.vbxpkg");
        File::create(&oversized_archive)
            .and_then(|file| file.set_len(PLUGIN_MAX_THEME_ARCHIVE_BYTES + 1))
            .unwrap();
        let err = read_local_archive_bytes(&oversized_archive).unwrap_err();
        assert_eq!(err.code, "plugin_archive_unsafe");

        let home = tempfile::tempdir().unwrap();
        let svc = PluginConfigService::new(home.path(), home.path().join("vibex.db"));
        let inspect_err = svc
            .inspect_plugin_install(PluginInstallInspectRequest {
                plugin_id: None,
                version: None,
                source_uri: Some(oversized_archive.to_string_lossy().into_owned()),
            })
            .unwrap_err();
        assert_eq!(inspect_err.code, "plugin_archive_unsafe");
        let install_err = svc
            .install_plugin(
                PluginInstallRequest {
                    plugin_id: None,
                    version: None,
                    source_uri: Some(oversized_archive.to_string_lossy().into_owned()),
                    approved_permissions: Vec::new(),
                },
                None,
            )
            .unwrap_err();
        assert_eq!(install_err.code, "plugin_archive_unsafe");

        // Confined installed resource reader enforces root confinement, size limits, and nofollow.
        let install_dir = dir.path().join("installed-plugin");
        fs::create_dir_all(install_dir.join("themes")).unwrap();
        fs::create_dir_all(install_dir.join("assets")).unwrap();
        let theme_file = install_dir.join("themes/ink.json");
        fs::write(&theme_file, b"{}").unwrap();
        assert_eq!(
            read_confined_installed_file_nofollow_bounded(
                &install_dir,
                "themes/ink.json",
                MAX_THEME_SWATCH_BYTES
            )
            .as_deref(),
            Some(b"{}".as_slice())
        );

        let oversized_theme = install_dir.join("themes/huge.json");
        File::create(&oversized_theme)
            .and_then(|file| file.set_len(MAX_THEME_SWATCH_BYTES as u64 + 1))
            .unwrap();
        assert!(
            read_confined_installed_file_nofollow_bounded(
                &install_dir,
                "themes/huge.json",
                MAX_THEME_SWATCH_BYTES
            )
            .is_none()
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            // User-supplied symlink to a local archive is allowed.
            let user_link = dir.path().join("alias.vbxpkg");
            symlink(&valid_archive, &user_link).unwrap();
            assert_eq!(
                read_local_archive_bytes(&user_link).unwrap(),
                b"PK\x03\x04demo"
            );

            // Internal cache nofollow reader rejects symlinks.
            assert!(
                read_regular_file_nofollow_bounded(&user_link, PLUGIN_MAX_ICON_BYTES as usize)
                    .is_err()
            );

            // Symlinked icon/theme inside installed plugin dir is rejected.
            let outside_secret = dir.path().join("outside-theme.json");
            fs::write(&outside_secret, b"{\"secret\":true}").unwrap();
            symlink(&outside_secret, install_dir.join("themes/escaped.json")).unwrap();
            assert!(
                read_confined_installed_file_nofollow_bounded(
                    &install_dir,
                    "themes/escaped.json",
                    MAX_THEME_SWATCH_BYTES
                )
                .is_none()
            );

            // Symlinked parent directory inside installed plugin dir is also rejected.
            let outside_dir = dir.path().join("outside-dir");
            fs::create_dir_all(&outside_dir).unwrap();
            fs::write(outside_dir.join("icon.png"), b"\x89PNG\r\n\x1a\n").unwrap();
            symlink(&outside_dir, install_dir.join("escaped-assets")).unwrap();
            assert!(
                read_confined_installed_file_nofollow_bounded(
                    &install_dir,
                    "escaped-assets/icon.png",
                    PLUGIN_MAX_ICON_BYTES as usize
                )
                .is_none()
            );
        }
    }

    fn blocklist_test_tempdir(prefix: &str) -> tempfile::TempDir {
        let base = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("tmp"))
            .filter(|p| p.is_dir() || fs::create_dir_all(p).is_ok())
            .unwrap_or_else(std::env::temp_dir);
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(base)
            .expect("blocklist tempdir in ~/tmp")
    }

    #[test]
    fn official_blocklist_hides_plugins_and_publishers_across_market_install_update_and_quarantine()
    {
        use vibex_core::{
            PluginBlockedPluginRule, PluginBlockedPublisherRule, PluginBlockedRepositoryRule,
        };

        let dir = blocklist_test_tempdir("vibex-market-blocklist-");
        let home = dir.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let db_path = home.join("vibex.db");

        let make_plugin_pkg =
            |folder: &str, id: &str, slug: &str, publisher: &str, repo: &str, ver: &str| {
                let root = dir.path().join(folder);
                let mut m = write_sample_plugin_dir(&root, ver, false);
                m.id = PluginId::parse(id).unwrap();
                m.slug = slug.to_owned();
                m.name = format!("Plugin {slug}");
                m.publisher = publisher.to_owned();
                m.repository = Some(repo.to_owned());
                fs::write(
                    root.join("vibex-plugin.json"),
                    serde_json::to_vec_pretty(&m).unwrap(),
                )
                .unwrap();
                let zip = build_zip_vbxpkg(&root);
                let sha = sha256_hex(&zip);
                (m, zip, sha)
            };

        let (m_clean, zip_clean, sha_clean) = make_plugin_pkg(
            "clean",
            "acme.clean-tool",
            "clean-tool",
            "acme",
            "https://github.com/acme/vibex-plugin-clean-tool",
            "1.0.0",
        );
        let (m_evil, zip_evil, sha_evil) = make_plugin_pkg(
            "evil",
            "evil.key-stealer",
            "key-stealer",
            "evil",
            "https://github.com/evil/vibex-plugin-key-stealer",
            "1.0.0",
        );
        let (m_spam, zip_spam, sha_spam) = make_plugin_pkg(
            "spam",
            "baduser.public-spam",
            "public-spam",
            "baduser",
            "https://github.com/baduser/vibex-plugin-public-spam",
            "1.0.0",
        );
        // Spoofed publisher name in manifest, but repository is owned by `baduser`.
        let (m_spoof, zip_spoof, sha_spoof) = make_plugin_pkg(
            "spoof",
            "innocent.spoofed-pub",
            "spoofed-pub",
            "innocent",
            "https://github.com/baduser/vibex-plugin-spoofed",
            "1.0.0",
        );
        let (m_repo, zip_repo, sha_repo) = make_plugin_pkg(
            "repo",
            "shared.hijacked-tool",
            "hijacked-tool",
            "shared",
            "https://github.com/shared-org/hijacked-tool",
            "1.0.0",
        );

        let signing_key = SigningKey::from_bytes(&[73u8; 32]);
        let pubkey_b64 = BASE64_STANDARD.encode(signing_key.verifying_key().to_bytes());
        let now_ms = unix_timestamp_ms();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");

        let mk_item =
            |m: &PluginManifest, dl_path: &str, sha: &str, size: usize| SignedCatalogItem {
                entry: PluginMarketEntry {
                    plugin_id: m.id.clone(),
                    slug: m.slug.clone(),
                    name: m.name.clone(),
                    name_locales: BTreeMap::new(),
                    publisher: m.publisher.clone(),
                    trust_tier: PluginTrustTier::Community,
                    category: PluginCategory::Theme,
                    description: m.description.clone(),
                    description_locales: BTreeMap::new(),
                    latest_version: m.version.clone(),
                    compatible_version: Some(m.version.clone()),
                    min_vibex_version: "0.2.0".to_owned(),
                    repository_url: m.repository.clone(),
                    homepage_url: m.homepage.clone(),
                    license: Some("MIT".to_owned()),
                    stars: 10,
                    downloads: 50,
                    has_native_ui: false,
                    has_themes: true,
                    has_mcp_servers: false,
                    theme_swatch: None,
                    updated_at_ms: now_ms,
                },
                manifest: m.clone(),
                icon_url: Some(format!("{base_url}/icon.svg")),
                icon_light_url: None,
                icon_dark_url: None,
                readme_url: Some(format!("{base_url}/README.md")),
                readme_locales: BTreeMap::new(),
                screenshots: Vec::new(),
                versions: vec![PluginMarketVersionInfo {
                    version: m.version.clone(),
                    min_vibex_version: "0.2.0".to_owned(),
                    nsh_runtime_version: None,
                    download_url: format!("{base_url}/{dl_path}"),
                    sha256: sha.to_owned(),
                    size_bytes: size as u64,
                    published_at_ms: now_ms,
                    compatible: true,
                    withdrawn: false,
                    release_notes: None,
                }],
            };

        let catalog = SignedCatalogDocument {
            schema_version: PLUGIN_CATALOG_SCHEMA_VERSION.to_owned(),
            generated_at: None,
            generated_at_ms: now_ms,
            blocklist: PluginBlocklist::default(),
            entries: vec![
                mk_item(&m_clean, "clean.vbxpkg", &sha_clean, zip_clean.len()),
                mk_item(&m_evil, "evil.vbxpkg", &sha_evil, zip_evil.len()),
                mk_item(&m_spam, "spam.vbxpkg", &sha_spam, zip_spam.len()),
                mk_item(&m_spoof, "spoof.vbxpkg", &sha_spoof, zip_spoof.len()),
                mk_item(&m_repo, "repo.vbxpkg", &sha_repo, zip_repo.len()),
            ],
        };
        let cat_bytes = serde_json::to_vec(&catalog).unwrap();
        let cat_sig = BASE64_STANDARD
            .encode(signing_key.sign(&cat_bytes).to_bytes())
            .into_bytes();

        let adv_doc = SignedAdvisoriesDocument {
            schema_version: PLUGIN_ADVISORIES_SCHEMA_VERSION.to_owned(),
            generated_at_ms: now_ms,
            advisories: Vec::new(),
        };
        let adv_bytes = serde_json::to_vec(&adv_doc).unwrap();
        let adv_sig = BASE64_STANDARD
            .encode(signing_key.sign(&adv_bytes).to_bytes())
            .into_bytes();

        let blocklist_doc = PluginBlocklistDocument {
            schema_version: PLUGIN_BLOCKLIST_SCHEMA_VERSION.to_owned(),
            generated_at: None,
            generated_at_ms: now_ms,
            blocklist: PluginBlocklist {
                blocked_plugins: vec![PluginBlockedPluginRule {
                    plugin_id: "evil.key-stealer".to_owned(),
                    reason: Some("Credential exfiltration malware".to_owned()),
                    action: PluginBlockAction::Quarantine,
                    blocked_at_ms: now_ms,
                    reference_url: Some(
                        "https://github.com/vibex-ai/vibex-plugins/issues/9".to_owned(),
                    ),
                }],
                blocked_publishers: vec![PluginBlockedPublisherRule {
                    publisher: "@BadUser".to_owned(),
                    reason: Some("Malicious publisher banned from marketplace".to_owned()),
                    action: PluginBlockAction::HideFromMarket,
                    blocked_at_ms: now_ms,
                    reference_url: None,
                }],
                blocked_repositories: vec![PluginBlockedRepositoryRule {
                    repository: "shared-org/hijacked-tool".to_owned(),
                    reason: Some("Compromised upstream repository".to_owned()),
                    action: PluginBlockAction::HideFromMarket,
                    blocked_at_ms: now_ms,
                    reference_url: None,
                }],
            },
        };
        let bl_bytes = serde_json::to_vec(&blocklist_doc).unwrap();
        let bl_sig = BASE64_STANDARD
            .encode(signing_key.sign(&bl_bytes).to_bytes())
            .into_bytes();

        let serve_blocklist = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let serve_blocklist_bg = serve_blocklist.clone();

        let routes: Arc<BTreeMap<String, Vec<u8>>> = Arc::new(BTreeMap::from([
            ("/catalog.v1.json".to_owned(), cat_bytes),
            ("/catalog.v1.json.sig".to_owned(), cat_sig),
            ("/advisories.v1.json".to_owned(), adv_bytes),
            ("/advisories.v1.json.sig".to_owned(), adv_sig),
            ("/blocklist.v1.json".to_owned(), bl_bytes),
            ("/blocklist.v1.json.sig".to_owned(), bl_sig),
            ("/clean.vbxpkg".to_owned(), zip_clean),
            ("/evil.vbxpkg".to_owned(), zip_evil),
            ("/spam.vbxpkg".to_owned(), zip_spam.clone()),
            ("/spoof.vbxpkg".to_owned(), zip_spoof),
            ("/repo.vbxpkg".to_owned(), zip_repo),
            (
                "/icon.svg".to_owned(),
                b"<svg xmlns='http://www.w3.org/2000/svg'></svg>".to_vec(),
            ),
            ("/README.md".to_owned(), b"# Readme".to_vec()),
        ]));
        let routes_bg = routes.clone();
        let _server = thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req_str = String::from_utf8_lossy(&buf[..n]);
                let path = req_str
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                let blocklist_enabled =
                    serve_blocklist_bg.load(std::sync::atomic::Ordering::SeqCst);
                let hidden = !blocklist_enabled
                    && (path == "/blocklist.v1.json" || path == "/blocklist.v1.json.sig");
                if !hidden && let Some(body) = routes_bg.get(path) {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(body);
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });

        let svc = PluginConfigService::new(&home, &db_path)
            .with_test_catalog_endpoints(vec![base_url.clone()], pubkey_b64);

        // Pre-blocklist: install both `acme.clean-tool` and `evil.key-stealer`.
        svc.install_plugin(
            PluginInstallRequest {
                plugin_id: Some(m_clean.id.clone()),
                version: Some("1.0.0".to_owned()),
                source_uri: None,
                approved_permissions: vec!["workspace.read".to_owned(), "storage".to_owned()],
            },
            None,
        )
        .expect("install clean plugin before blocklist");
        svc.install_plugin(
            PluginInstallRequest {
                plugin_id: Some(m_evil.id.clone()),
                version: Some("1.0.0".to_owned()),
                source_uri: None,
                approved_permissions: vec!["workspace.read".to_owned(), "storage".to_owned()],
            },
            None,
        )
        .expect("install evil plugin before blocklist");

        // Now official operators publish signed `blocklist.v1.json`!
        serve_blocklist.store(true, std::sync::atomic::Ordering::SeqCst);

        // 1. Discover hides blacklisted plugin, publisher, spoofed-owner plugin, and repo.
        let search = svc
            .search_plugin_market(PluginMarketSearchRequest {
                force_refresh: true,
                ..Default::default()
            })
            .expect("search with blocklist active");
        assert_eq!(search.total_matches, 1);
        assert_eq!(search.entries.len(), 1);
        assert_eq!(search.entries[0].plugin_id, m_clean.id);

        // 2. Detail, Icon proxy, Install Inspection, and Install all refuse blocked items.
        for blocked_id in [&m_evil.id, &m_spam.id, &m_spoof.id, &m_repo.id] {
            let err = svc
                .get_plugin_market_detail(PluginMarketDetailRequest {
                    plugin_id: blocked_id.clone(),
                    preferred_locale: None,
                })
                .expect_err("detail must refuse blocked plugin");
            assert_eq!(err.code, "plugin_blocked_by_blocklist");
        }
        let icon_err = svc
            .get_plugin_market_icon(&m_spam.id)
            .expect_err("icon proxy must refuse blocked publisher");
        assert_eq!(icon_err.code, "plugin_blocked_by_blocklist");

        let inspect_err = svc
            .inspect_plugin_install(PluginInstallInspectRequest {
                plugin_id: Some(m_spoof.id.clone()),
                version: None,
                source_uri: None,
            })
            .expect_err("inspect must refuse spoofed publisher");
        assert_eq!(inspect_err.code, "plugin_blocked_by_blocklist");

        let install_err = svc
            .install_plugin(
                PluginInstallRequest {
                    plugin_id: Some(m_spam.id.clone()),
                    version: None,
                    source_uri: None,
                    approved_permissions: Vec::new(),
                },
                None,
            )
            .expect_err("install must refuse blocked publisher");
        assert_eq!(install_err.code, "plugin_blocked_by_blocklist");

        // 3. Direct archive sideloading of a blacklisted publisher is also refused.
        let upload_err = svc
            .install_plugin_archive_bytes(
                PluginInstallArchiveBytesRequest {
                    file_name: "public-spam.vbxpkg".to_owned(),
                    archive_base64: BASE64_STANDARD.encode(&zip_spam),
                    approved_permissions: Vec::new(),
                },
                None,
            )
            .expect_err("archive upload must refuse blocked publisher");
        assert_eq!(upload_err.code, "plugin_blocked_by_blocklist");

        // 4. Public publishing check rejects blacklisted user while permitting clean publisher.
        let pub_err = svc
            .assert_public_publish_not_blocked(
                &m_spam.id,
                Some("baduser"),
                Some("baduser"),
                &["https://github.com/baduser/vibex-plugin-public-spam"],
                true,
            )
            .expect_err("public publish by blacklisted user must be rejected");
        assert_eq!(pub_err.code, "plugin_blocked_by_blocklist");
        svc.assert_public_publish_not_blocked(
            &m_clean.id,
            Some("acme"),
            Some("acme"),
            &["https://github.com/acme/vibex-plugin-clean-tool"],
            true,
        )
        .expect("clean publisher public publish remains allowed");

        // 5. Quarantine action disables already-installed `evil.key-stealer`
        //    while leaving `acme.clean-tool` enabled.
        let poll = svc
            .poll_advisories_and_quarantine()
            .expect("poll advisories and blocklist quarantine");
        assert!(poll.checked_remote);
        assert!(
            poll.matched_advisories
                .iter()
                .any(|a| a.plugin_id == m_evil.id && a.advisory_id.starts_with("BLOCKLIST:"))
        );
        let evil_detail = svc.get_plugin_detail(&m_evil.id).expect("evil detail");
        assert_eq!(
            evil_detail.plugin.lifecycle_state,
            PluginLifecycleState::DisabledByAdvisory
        );
        assert_eq!(
            evil_detail.plugin.last_error_code.as_deref(),
            Some("plugin_blocked_by_blocklist")
        );
        let clean_detail = svc.get_plugin_detail(&m_clean.id).expect("clean detail");
        assert_eq!(
            clean_detail.plugin.lifecycle_state,
            PluginLifecycleState::Enabled
        );

        // 6. Anti-downgrade: even if `blocklist.v1.json` later becomes 404/unreachable,
        //    verified disk cache keeps enforcing the blocklist.
        serve_blocklist.store(false, std::sync::atomic::Ordering::SeqCst);
        let search_offline_fallback = svc
            .search_plugin_market(PluginMarketSearchRequest {
                force_refresh: true,
                ..Default::default()
            })
            .expect("search retains verified cached blocklist");
        assert_eq!(search_offline_fallback.total_matches, 1);
        assert_eq!(search_offline_fallback.entries[0].plugin_id, m_clean.id);
    }

    #[test]
    fn official_blocklist_rejects_bad_signature_and_supports_inline_catalog_blocklist() {
        use vibex_core::PluginBlockedPublisherRule;

        let dir = blocklist_test_tempdir("vibex-market-blocklist-sig-");
        let home = dir.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let db_path = home.join("vibex.db");

        let root = dir.path().join("p1");
        let mut m1 = write_sample_plugin_dir(&root, "1.0.0", false);
        m1.id = PluginId::parse("good.ok-plugin").unwrap();
        m1.slug = "ok-plugin".to_owned();
        m1.publisher = "good".to_owned();
        m1.repository = Some("https://github.com/good/vibex-plugin-ok".to_owned());

        let root2 = dir.path().join("p2");
        let mut m2 = write_sample_plugin_dir(&root2, "1.0.0", false);
        m2.id = PluginId::parse("troll.hidden-plugin").unwrap();
        m2.slug = "hidden-plugin".to_owned();
        m2.publisher = "troll".to_owned();
        m2.repository = Some("https://github.com/troll/vibex-plugin-hidden".to_owned());

        let signing_key = SigningKey::from_bytes(&[91u8; 32]);
        let wrong_key = SigningKey::from_bytes(&[12u8; 32]);
        let pubkey_b64 = BASE64_STANDARD.encode(signing_key.verifying_key().to_bytes());
        let now_ms = unix_timestamp_ms();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");

        let mk_entry_item = |m: &PluginManifest| SignedCatalogItem {
            entry: PluginMarketEntry {
                plugin_id: m.id.clone(),
                slug: m.slug.clone(),
                name: m.name.clone(),
                name_locales: BTreeMap::new(),
                publisher: m.publisher.clone(),
                trust_tier: PluginTrustTier::Community,
                category: PluginCategory::Theme,
                description: m.description.clone(),
                description_locales: BTreeMap::new(),
                latest_version: "1.0.0".to_owned(),
                compatible_version: Some("1.0.0".to_owned()),
                min_vibex_version: "0.2.0".to_owned(),
                repository_url: m.repository.clone(),
                homepage_url: m.homepage.clone(),
                license: Some("MIT".to_owned()),
                stars: 1,
                downloads: 1,
                has_native_ui: false,
                has_themes: true,
                has_mcp_servers: false,
                theme_swatch: None,
                updated_at_ms: now_ms,
            },
            manifest: m.clone(),
            icon_url: None,
            icon_light_url: None,
            icon_dark_url: None,
            readme_url: None,
            readme_locales: BTreeMap::new(),
            screenshots: Vec::new(),
            versions: Vec::new(),
        };

        // Catalog itself embeds an inline official blocklist blocking `troll`.
        let catalog = SignedCatalogDocument {
            schema_version: PLUGIN_CATALOG_SCHEMA_VERSION.to_owned(),
            generated_at: None,
            generated_at_ms: now_ms,
            blocklist: PluginBlocklist {
                blocked_publishers: vec![PluginBlockedPublisherRule {
                    publisher: "troll".to_owned(),
                    reason: Some("Hidden inline in catalog".to_owned()),
                    action: PluginBlockAction::HideFromMarket,
                    blocked_at_ms: now_ms,
                    reference_url: None,
                }],
                ..Default::default()
            },
            entries: vec![mk_entry_item(&m1), mk_entry_item(&m2)],
        };
        let cat_bytes = serde_json::to_vec(&catalog).unwrap();
        let cat_sig = BASE64_STANDARD
            .encode(signing_key.sign(&cat_bytes).to_bytes())
            .into_bytes();

        // Forged standalone blocklist signed by `wrong_key` trying to hide `good`!
        let forged_bl = PluginBlocklistDocument {
            schema_version: PLUGIN_BLOCKLIST_SCHEMA_VERSION.to_owned(),
            generated_at: None,
            generated_at_ms: now_ms,
            blocklist: PluginBlocklist {
                blocked_publishers: vec![PluginBlockedPublisherRule {
                    publisher: "good".to_owned(),
                    reason: Some("Forged attack".to_owned()),
                    action: PluginBlockAction::HideFromMarket,
                    blocked_at_ms: now_ms,
                    reference_url: None,
                }],
                ..Default::default()
            },
        };
        let forged_bytes = serde_json::to_vec(&forged_bl).unwrap();
        let forged_sig = BASE64_STANDARD
            .encode(wrong_key.sign(&forged_bytes).to_bytes())
            .into_bytes();

        let routes: Arc<BTreeMap<String, Vec<u8>>> = Arc::new(BTreeMap::from([
            ("/catalog.v1.json".to_owned(), cat_bytes),
            ("/catalog.v1.json.sig".to_owned(), cat_sig),
            ("/blocklist.v1.json".to_owned(), forged_bytes),
            ("/blocklist.v1.json.sig".to_owned(), forged_sig),
        ]));
        let routes_bg = routes.clone();
        let _server = thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req_str = String::from_utf8_lossy(&buf[..n]);
                let path = req_str
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                if let Some(body) = routes_bg.get(path) {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(body);
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });

        let svc = PluginConfigService::new(&home, &db_path)
            .with_test_catalog_endpoints(vec![base_url], pubkey_b64);

        let search = svc
            .search_plugin_market(PluginMarketSearchRequest {
                force_refresh: true,
                ..Default::default()
            })
            .expect("search succeeds");
        // Forged blocklist hiding `good` was rejected; inline signed blocklist hiding `troll` applied!
        assert_eq!(search.total_matches, 1);
        assert_eq!(search.entries[0].plugin_id, m1.id);
    }

    #[test]
    fn market_entry_matches_category_supports_hybrid_connector_plugins() {
        let notion = PluginMarketEntry {
            plugin_id: PluginId::parse("vibex-ai.notion-connector").unwrap(),
            slug: "notion-connector".to_owned(),
            name: "Notion Connector".to_owned(),
            name_locales: BTreeMap::new(),
            publisher: "vibex-ai".to_owned(),
            trust_tier: PluginTrustTier::Official,
            category: PluginCategory::Connector,
            description: "Notion connector".to_owned(),
            description_locales: BTreeMap::new(),
            latest_version: "0.1.3".to_owned(),
            compatible_version: Some("0.1.3".to_owned()),
            min_vibex_version: "0.2.0".to_owned(),
            repository_url: None,
            homepage_url: None,
            license: Some("MIT".to_owned()),
            stars: 0,
            downloads: 5,
            has_native_ui: true,
            has_themes: false,
            has_mcp_servers: true,
            theme_swatch: None,
            updated_at_ms: 0,
        };

        assert!(market_entry_matches_category(&notion, PluginCategory::All));
        assert!(market_entry_matches_category(
            &notion,
            PluginCategory::Connector
        ));
        assert!(market_entry_matches_category(
            &notion,
            PluginCategory::NativeUi
        ));
        assert!(market_entry_matches_category(
            &notion,
            PluginCategory::McpBundle
        ));
        assert!(!market_entry_matches_category(
            &notion,
            PluginCategory::Theme
        ));
        assert!(!market_entry_matches_category(
            &notion,
            PluginCategory::Other
        ));
    }

    #[test]
    fn default_catalog_endpoints_omit_unowned_vibex_ai_domain() {
        assert_eq!(
            crate::plugin::DEFAULT_PLUGIN_CATALOG_ENDPOINTS,
            &[
                "https://raw.githubusercontent.com/vibex-ai/vibex-plugins/dist",
                "https://cdn.jsdelivr.net/gh/vibex-ai/vibex-plugins@dist",
            ]
        );
        for endpoint in crate::plugin::DEFAULT_PLUGIN_CATALOG_ENDPOINTS {
            assert!(
                !endpoint.contains("vibex.ai"),
                "unowned domain must not appear in default endpoints: {endpoint}"
            );
        }
    }

    #[test]
    fn fetch_signed_feed_prefers_atomic_envelope_and_blocks_downgrade_on_tamper() {
        let spawn_routes = |routes: Vec<(String, Vec<u8>)>, expected_reqs: usize| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let map: BTreeMap<String, Vec<u8>> = routes.into_iter().collect();
            let handle = thread::spawn(move || {
                for stream in listener.incoming().flatten().take(expected_reqs) {
                    let mut stream = stream;
                    let mut req_buf = [0u8; 2048];
                    let n = stream.read(&mut req_buf).unwrap_or(0);
                    let req_line = String::from_utf8_lossy(&req_buf[..n]);
                    let path = req_line
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    if let Some(body) = map.get(path) {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(body);
                    } else {
                        let _ = stream.write_all(
                            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                    }
                }
            });
            (format!("http://{addr}"), handle)
        };

        let signing_key = SigningKey::from_bytes(&[77u8; 32]);
        let pub_b64 = BASE64_STANDARD.encode(signing_key.verifying_key().to_bytes());
        let doc = SignedCatalogDocument {
            schema_version: PLUGIN_CATALOG_SCHEMA_VERSION.to_owned(),
            generated_at: Some("2026-12-29T00:00:00Z".to_owned()),
            generated_at_ms: unix_timestamp_ms(),
            entries: Vec::new(),
            blocklist: PluginBlocklist::default(),
        };
        let payload_str = serde_json::to_string_pretty(&doc).unwrap();
        let sig_b64 = BASE64_STANDARD.encode(signing_key.sign(payload_str.as_bytes()).to_bytes());
        let valid_envelope = json!({
            "schemaVersion": 1,
            "algorithm": "ed25519",
            "signature": sig_b64,
            "payload": payload_str,
        })
        .to_string()
        .into_bytes();

        // 1. Atomic single-file envelope succeeds in 1 request without legacy files.
        let (base_ok, server_ok) = spawn_routes(
            vec![("/catalog.v1.signed.json".to_owned(), valid_envelope)],
            1,
        );
        let temp1 = tempfile::tempdir().unwrap();
        let svc1 = PluginConfigService::new(temp1.path(), temp1.path().join("vibex.db"))
            .with_test_catalog_endpoints(vec![base_ok.clone()], pub_b64.clone());
        let (raw_json, raw_sig, parsed) = svc1
            .fetch_signed_feed::<SignedCatalogDocument>(
                &base_ok,
                "catalog.v1.json",
                MAX_CATALOG_BYTES,
            )
            .expect("atomic signed envelope should verify");
        assert_eq!(raw_json, payload_str.as_bytes());
        assert_eq!(std::str::from_utf8(&raw_sig).unwrap().trim(), sig_b64);
        assert_eq!(parsed.schema_version, PLUGIN_CATALOG_SCHEMA_VERSION);
        let _ = server_ok.join();

        // 2. Tampered envelope is rejected outright and does NOT downgrade to legacy files.
        let tampered_envelope = json!({
            "schemaVersion": 1,
            "algorithm": "ed25519",
            "signature": sig_b64,
            "payload": format!("{payload_str} "),
        })
        .to_string()
        .into_bytes();
        let (base_bad, server_bad) = spawn_routes(
            vec![
                ("/catalog.v1.signed.json".to_owned(), tampered_envelope),
                (
                    "/catalog.v1.json".to_owned(),
                    payload_str.as_bytes().to_vec(),
                ),
                (
                    "/catalog.v1.json.sig".to_owned(),
                    sig_b64.as_bytes().to_vec(),
                ),
            ],
            1,
        );
        let temp2 = tempfile::tempdir().unwrap();
        let svc2 = PluginConfigService::new(temp2.path(), temp2.path().join("vibex.db"))
            .with_test_catalog_endpoints(vec![base_bad.clone()], pub_b64.clone());
        let err = svc2
            .fetch_signed_feed::<SignedCatalogDocument>(
                &base_bad,
                "catalog.v1.json",
                MAX_CATALOG_BYTES,
            )
            .expect_err("tampered envelope must fail without falling back");
        assert_eq!(err.code, "plugin_catalog_untrusted");
        let _ = server_bad.join();

        // 3. HTTP 404 on .signed.json seamlessly falls back to legacy .json + .sig.
        let (base_legacy, server_legacy) = spawn_routes(
            vec![
                (
                    "/catalog.v1.json".to_owned(),
                    payload_str.as_bytes().to_vec(),
                ),
                (
                    "/catalog.v1.json.sig".to_owned(),
                    sig_b64.as_bytes().to_vec(),
                ),
            ],
            3,
        );
        let temp3 = tempfile::tempdir().unwrap();
        let svc3 = PluginConfigService::new(temp3.path(), temp3.path().join("vibex.db"))
            .with_test_catalog_endpoints(vec![base_legacy.clone()], pub_b64);
        let (legacy_json, _, legacy_doc) = svc3
            .fetch_signed_feed::<SignedCatalogDocument>(
                &base_legacy,
                "catalog.v1.json",
                MAX_CATALOG_BYTES,
            )
            .expect("404 envelope should fall back cleanly to legacy dual-file feed");
        assert_eq!(legacy_json, payload_str.as_bytes());
        assert_eq!(legacy_doc.schema_version, PLUGIN_CATALOG_SCHEMA_VERSION);
        let _ = server_legacy.join();
    }

    #[test]
    fn proxy_env_fingerprint_tracks_changes_and_direct_mode() {
        let sys_default = ProxyEnvFingerprint::from_lookup(|_| None);
        assert!(!sys_default.is_explicit_direct());

        let direct = ProxyEnvFingerprint::from_lookup(|key| match key {
            "NO_PROXY" | "no_proxy" => Some("*".to_owned()),
            _ => None,
        });
        assert!(direct.is_explicit_direct());
        assert_ne!(sys_default, direct);

        let custom = ProxyEnvFingerprint::from_lookup(|key| match key {
            "HTTPS_PROXY" => Some("http://127.0.0.1:7890".to_owned()),
            "NO_PROXY" => Some("*".to_owned()),
            _ => None,
        });
        assert!(!custom.is_explicit_direct());
        assert_ne!(direct, custom);
    }

    #[test]
    fn format_error_chain_includes_nested_root_causes() {
        #[derive(Debug)]
        struct InnerError(&'static str);
        impl std::fmt::Display for InnerError {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.0)
            }
        }
        impl std::error::Error for InnerError {}

        #[derive(Debug)]
        struct OuterError {
            msg: &'static str,
            source: InnerError,
        }
        impl std::fmt::Display for OuterError {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.msg)
            }
        }
        impl std::error::Error for OuterError {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.source)
            }
        }

        let err = OuterError {
            msg: "error sending request",
            source: InnerError("connection reset by peer"),
        };
        assert_eq!(
            format_error_chain(&err),
            "error sending request: connection reset by peer"
        );
    }

    #[test]
    fn fetch_public_bytes_retries_once_after_transient_connection_drop() {
        use std::io::Write as _;
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let attempts = Arc::new(AtomicUsize::new(0));
        let attempts_bg = Arc::clone(&attempts);
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let n = attempts_bg.fetch_add(1, AtomicOrdering::SeqCst);
                if n == 0 {
                    // Drop the first TCP connection immediately to simulate a
                    // stale pooled socket or proxy hiccup.
                    drop(stream);
                    continue;
                }
                let mut req_buf = [0u8; 1024];
                let _ = stream.read(&mut req_buf);
                let body = b"ok-after-retry";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(body);
                let _ = stream.flush();
            }
        });

        let temp = tempfile::tempdir().expect("tempdir");
        let svc = PluginConfigService::new(temp.path(), temp.path().join("vibex.db"))
            .with_test_catalog_endpoints(vec![format!("http://{addr}")], String::new());
        let bytes = svc
            .fetch_public_bytes(&format!("http://{addr}/catalog.v1.json"), 1024)
            .expect("retry should recover from dropped first connection");
        assert_eq!(bytes, b"ok-after-retry");
        assert_eq!(attempts.load(AtomicOrdering::SeqCst), 2);
        let _ = server.join();
    }
}
