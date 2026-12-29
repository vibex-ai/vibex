//! Durable remote publication and route lifecycle owned by `DesktopRuntime`.
//!
//! The controller deliberately keeps network publication adapters behind small
//! traits.  Startup reconciliation can therefore inspect the outside world
//! without making a mutation. Product actions are serialised per connectivity
//! method, while aggregate lifecycle and Gateway publication stay exclusive.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
#[cfg(test)]
use std::net::SocketAddr;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::{Mutex, MutexGuard, RwLock};
use tokio::time::timeout;
use url::{Host, Url};
#[cfg(test)]
use vibex_core::RelayTrafficQuotaStatus;
use vibex_core::{
    ErrorCategory, RelayErrorCode, RelayPeerId, RelayProtocolVersion, RelayRoomId,
    RemoteCancelPairingOfferRequest, RemoteCreatePairingOfferRequest,
    RemoteCreatePairingOfferResponse, RemoteDevicePermissionLevel, RemoteLanPairingWindowSnapshot,
    RemotePairingCandidate, RemotePairingOfferSummary, RemotePairingTransport,
    RemoteProtocolVersionRange, RemoteZeroConfigLanPairingAdvertisement, RequestId, VibexError,
    VibexResult, unix_timestamp_ms,
};
use vibex_remote::{
    RemoteGateway, RemoteGatewayConfig, RemoteGatewayDeploymentMode, RemoteGatewayPairingRoutes,
    RemoteGatewayTlsPolicy,
};

use crate::home_owner::{HomeLocalGatewayRecord, HomeOwnerGatewayPublisher};
use crate::relay::{RelayClientRuntime, RelayClientSettingsUpdate};
use crate::{
    LanPairingAdvertiser, MdnsLanPairingAdvertiser, MdnsZeroConfigLanPairingAdvertiser,
    ZeroConfigLanPairingAdvertiser,
};

pub use vibex_core::{
    LocalClientsSnapshot, REMOTE_CONNECTIVITY_SCHEMA_VERSION, RelayPublicationFeatures,
    RelayPublicationInfo, RemoteConnectivityMethod, RemoteConnectivitySnapshot,
    RemoteMethodSnapshot, RemoteMethodState, RemoteRecoveryAction, RemoteRouteOwnership,
};

pub const REMOTE_ACCESS_SETTINGS_FILE: &str = "remote-access.json";
pub const DIRECT_LOOPBACK_BIND_ADDR: &str = "127.0.0.1:1428";
pub const DIRECT_LOOPBACK_TARGET: &str = "http://127.0.0.1:1428";
pub const LOCAL_LAN_GATEWAY_PORT: u16 = 1429;
pub const MAX_DIRECT_CANDIDATES: usize = 8;
pub const TAILSCALE_DEFAULT_PORT: u16 = 443;
pub const TAILSCALE_FALLBACK_PORTS: RangeInclusive<u16> = 8443..=8450;
const STORE_TEMP_PREFIX: &str = ".remote-access-";
const MAX_REMOTE_CONNECTIVITY_SETTINGS_BYTES: usize = 1024 * 1024;
const MAX_QUARANTINED_INVALID_BACKUPS: usize = 5;
const INVALID_BACKUP_PREFIX: &str = "remote-access.invalid-";
const INVALID_BACKUP_SUFFIX: &str = ".json";
const MAX_PROCESS_OUTPUT_BYTES: usize = 256 * 1024;
const PROCESS_TIMEOUT: Duration = Duration::from_secs(10);
const DIRECT_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const DIRECT_PROBE_MAX_BYTES: usize = 128 * 1024;
const RELAY_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const LOCAL_CLIENT_ORIGINS: [&str; 1] = ["https://localhost"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteTransitionKind {
    Enabling,
    Disabling,
    Repairing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTransitionRecord {
    pub kind: RemoteTransitionKind,
    pub generation: u64,
    pub started_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TailscaleSettings {
    pub desired_enabled: bool,
    pub origin: Option<String>,
    pub https_port: Option<u16>,
    pub loopback_target: String,
    pub ownership: RemoteRouteOwnership,
    pub transition: Option<RemoteTransitionRecord>,
}

impl Default for TailscaleSettings {
    fn default() -> Self {
        Self {
            desired_enabled: false,
            origin: None,
            https_port: None,
            loopback_target: DIRECT_LOOPBACK_TARGET.to_string(),
            ownership: RemoteRouteOwnership::None,
            transition: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DirectSettings {
    pub desired_enabled: bool,
    pub origin: Option<String>,
    pub transition: Option<RemoteTransitionRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelaySettings {
    pub desired_enabled: bool,
    pub origin: Option<String>,
    pub room_id: RelayRoomId,
    pub pc_peer_id: RelayPeerId,
    pub transition: Option<RemoteTransitionRecord>,
}

impl Default for RelaySettings {
    fn default() -> Self {
        Self {
            desired_enabled: false,
            origin: None,
            room_id: RelayRoomId::new(),
            pc_peer_id: RelayPeerId::new(),
            transition: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteConnectivitySettingsV1 {
    pub schema_version: u16,
    pub desired_enabled: bool,
    #[serde(default)]
    pub local_network_enabled: bool,
    /// Whether clients running on this machine may attach to this runtime.
    ///
    /// Deliberately neither a [`RemoteConnectivityMethod`] nor part of
    /// `desired_enabled`: it opens the pinned-certificate Gateway on the
    /// loopback address only, so it publishes no route and grants nothing that
    /// is not already on this machine. Folding it into the master switch would
    /// report a desktop as remotely reachable while nothing outside the machine
    /// can reach it.
    #[serde(default = "default_local_clients_enabled")]
    pub local_clients_enabled: bool,
    pub generation: u64,
    pub tailscale: TailscaleSettings,
    pub direct: DirectSettings,
    pub relay: RelaySettings,
    pub last_successful_pairing_entry: Option<RemoteConnectivityMethod>,
    pub updated_at_ms: i64,
}

impl Default for RemoteConnectivitySettingsV1 {
    fn default() -> Self {
        Self {
            schema_version: REMOTE_CONNECTIVITY_SCHEMA_VERSION,
            desired_enabled: false,
            local_network_enabled: false,
            local_clients_enabled: default_local_clients_enabled(),
            generation: 0,
            tailscale: TailscaleSettings::default(),
            direct: DirectSettings::default(),
            relay: RelaySettings::default(),
            last_successful_pairing_entry: None,
            updated_at_ms: 0,
        }
    }
}

impl RemoteConnectivitySettingsV1 {
    pub fn validate(&self) -> VibexResult<()> {
        if self.schema_version != REMOTE_CONNECTIVITY_SCHEMA_VERSION {
            return Err(VibexError::storage(
                "remote_connectivity_settings_version_unsupported",
                "remote connectivity settings version is unsupported",
            ));
        }
        if self.tailscale.loopback_target != DIRECT_LOOPBACK_TARGET {
            return Err(VibexError::validation(
                "remote_connectivity_loopback_target_invalid",
                "remote connectivity routes must target the fixed loopback Gateway",
            ));
        }
        let any_desired = self.local_network_enabled
            || self.tailscale.desired_enabled
            || self.direct.desired_enabled
            || self.relay.desired_enabled;
        if self.desired_enabled != any_desired {
            return Err(VibexError::validation(
                "remote_connectivity_desired_state_invalid",
                "remote connectivity global and method intent is inconsistent",
            ));
        }
        if self.tailscale.ownership == RemoteRouteOwnership::DesktopCreated
            && (self.tailscale.origin.is_none() || self.tailscale.https_port.is_none())
        {
            return Err(VibexError::validation(
                "remote_connectivity_route_ownership_invalid",
                "an owned Tailscale route requires exact persisted metadata",
            ));
        }
        for transition in [
            self.tailscale.transition.as_ref(),
            self.direct.transition.as_ref(),
            self.relay.transition.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            if transition.generation == 0 || transition.generation > self.generation {
                return Err(VibexError::validation(
                    "remote_connectivity_transition_invalid",
                    "remote connectivity transition generation is invalid",
                ));
            }
        }
        if let Some(origin) = &self.tailscale.origin {
            normalize_https_origin(origin)?;
        }
        if let Some(origin) = &self.direct.origin {
            normalize_https_origin(origin)?;
        }
        if let Some(origin) = &self.relay.origin {
            normalize_https_origin(origin)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteConnectivityLoad {
    pub settings: RemoteConnectivitySettingsV1,
    pub recovered_corrupt_state: bool,
    pub corrupt_backup_path: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct RemoteConnectivityStore {
    path: PathBuf,
}

impl RemoteConnectivityStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn for_home(home: impl AsRef<Path>) -> Self {
        Self::new(home.as_ref().join(REMOTE_ACCESS_SETTINGS_FILE))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> VibexResult<Option<RemoteConnectivitySettingsV1>> {
        self.load_inner(false)
    }

    /// Reads persisted connectivity settings without modifying file permissions,
    /// quarantining unsupported schemas, or rewriting legacy origins on disk.
    fn load_read_only(&self) -> Option<RemoteConnectivitySettingsV1> {
        self.load_inner(true).ok().flatten()
    }

    fn load_inner(&self, read_only: bool) -> VibexResult<Option<RemoteConnectivitySettingsV1>> {
        #[cfg(not(unix))]
        {
            let metadata = match fs::symlink_metadata(&self.path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => {
                    return Err(store_io_error(
                        "remote_connectivity_settings_stat_failed",
                        error,
                    ));
                }
            };
            if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
                return Err(VibexError::storage(
                    "remote_connectivity_settings_invalid",
                    "remote connectivity settings must be a regular file",
                ));
            }
        }

        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let file = match options.open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            #[cfg(unix)]
            Err(error)
                if matches!(
                    error.raw_os_error(),
                    Some(libc::ELOOP | libc::EISDIR | libc::ENXIO)
                ) =>
            {
                return Err(VibexError::storage(
                    "remote_connectivity_settings_invalid",
                    "remote connectivity settings must be a regular file",
                ));
            }
            #[cfg(any(target_os = "freebsd", target_os = "dragonfly"))]
            Err(error) if error.raw_os_error() == Some(libc::EMLINK) => {
                return Err(VibexError::storage(
                    "remote_connectivity_settings_invalid",
                    "remote connectivity settings must be a regular file",
                ));
            }
            Err(error) => {
                return Err(store_io_error(
                    "remote_connectivity_settings_read_failed",
                    error,
                ));
            }
        };

        let metadata = file
            .metadata()
            .map_err(|error| store_io_error("remote_connectivity_settings_stat_failed", error))?;
        if !metadata.file_type().is_file() {
            return Err(VibexError::storage(
                "remote_connectivity_settings_invalid",
                "remote connectivity settings must be a regular file",
            ));
        }
        if metadata.len() > MAX_REMOTE_CONNECTIVITY_SETTINGS_BYTES as u64 {
            return Err(VibexError::storage(
                "remote_connectivity_settings_invalid",
                "remote connectivity settings file exceeds the maximum allowed size",
            ));
        }
        if !read_only {
            enforce_private_file_handle_permissions(&file, &metadata)?;
        }

        let initial_cap = usize::try_from(
            metadata
                .len()
                .min(MAX_REMOTE_CONNECTIVITY_SETTINGS_BYTES as u64)
                .min(64 * 1024),
        )
        .unwrap_or(0);
        let mut raw = Vec::with_capacity(initial_cap);
        file.take(MAX_REMOTE_CONNECTIVITY_SETTINGS_BYTES as u64 + 1)
            .read_to_end(&mut raw)
            .map_err(|error| store_io_error("remote_connectivity_settings_read_failed", error))?;
        if raw.len() > MAX_REMOTE_CONNECTIVITY_SETTINGS_BYTES {
            return Err(VibexError::storage(
                "remote_connectivity_settings_invalid",
                "remote connectivity settings file exceeds the maximum allowed size",
            ));
        }
        let encoded = String::from_utf8(raw).map_err(|_| {
            VibexError::storage(
                "remote_connectivity_settings_invalid",
                "remote connectivity settings file is invalid",
            )
        })?;
        let mut settings: RemoteConnectivitySettingsV1 =
            serde_json::from_str(&encoded).map_err(|_| {
                VibexError::storage(
                    "remote_connectivity_settings_invalid",
                    "remote connectivity settings file is invalid",
                )
            })?;
        settings.validate().map_err(|error| {
            if error.code == "remote_connectivity_settings_version_unsupported" {
                error
            } else {
                VibexError::storage(
                    "remote_connectivity_settings_invalid",
                    "remote connectivity settings file is invalid",
                )
            }
        })?;
        if let Some(origin) = settings.relay.origin.as_mut()
            && vibex_core::migrate_official_relay_origin(origin)
            && !read_only
        {
            // Persist the migrated origin on a best-effort basis; even when
            // the file cannot be rewritten right now, callers immediately see
            // the current official relay origin.
            let _ = self.save(&settings);
        }
        Ok(Some(settings))
    }

    pub fn load_or_default(&self, now_ms: i64) -> VibexResult<RemoteConnectivityLoad> {
        match self.load() {
            Ok(Some(settings)) => Ok(RemoteConnectivityLoad {
                settings,
                recovered_corrupt_state: false,
                corrupt_backup_path: None,
            }),
            Ok(None) => Ok(RemoteConnectivityLoad {
                settings: RemoteConnectivitySettingsV1 {
                    updated_at_ms: now_ms,
                    ..RemoteConnectivitySettingsV1::default()
                },
                recovered_corrupt_state: false,
                corrupt_backup_path: None,
            }),
            Err(error)
                if matches!(
                    error.code.as_str(),
                    "remote_connectivity_settings_invalid"
                        | "remote_connectivity_settings_version_unsupported"
                ) =>
            {
                let backup = self.quarantine_invalid(now_ms)?;
                Ok(RemoteConnectivityLoad {
                    settings: RemoteConnectivitySettingsV1 {
                        updated_at_ms: now_ms,
                        ..RemoteConnectivitySettingsV1::default()
                    },
                    recovered_corrupt_state: true,
                    corrupt_backup_path: backup,
                })
            }
            Err(error) => Err(error),
        }
    }

    pub fn save(&self, settings: &RemoteConnectivitySettingsV1) -> VibexResult<()> {
        settings.validate()?;
        let bytes = serde_json::to_vec_pretty(settings).map_err(|_| {
            VibexError::storage(
                "remote_connectivity_settings_encode_failed",
                "remote connectivity settings could not be encoded",
            )
        })?;
        let parent = self.path.parent().ok_or_else(|| {
            VibexError::storage(
                "remote_connectivity_settings_parent_missing",
                "remote connectivity settings path has no parent",
            )
        })?;
        fs::create_dir_all(parent).map_err(|error| {
            store_io_error("remote_connectivity_settings_directory_failed", error)
        })?;
        enforce_private_directory_permissions(parent)?;
        let temp = parent.join(format!(
            "{STORE_TEMP_PREFIX}{}.tmp",
            RequestId::new().into_string()
        ));
        let result = (|| {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temp).map_err(|error| {
                store_io_error("remote_connectivity_settings_create_failed", error)
            })?;
            file.write_all(&bytes)
                .and_then(|_| file.write_all(b"\n"))
                .and_then(|_| file.sync_all())
                .map_err(|error| {
                    store_io_error("remote_connectivity_settings_write_failed", error)
                })?;
            replace_file(&temp, &self.path).map_err(|error| {
                store_io_error("remote_connectivity_settings_commit_failed", error)
            })?;
            sync_parent(&self.path).map_err(|error| {
                store_io_error("remote_connectivity_settings_sync_failed", error)
            })?;
            enforce_private_permissions(&self.path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }

    fn quarantine_invalid(&self, now_ms: i64) -> VibexResult<Option<PathBuf>> {
        match fs::symlink_metadata(&self.path) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(store_io_error(
                    "remote_connectivity_settings_quarantine_stat_failed",
                    error,
                ));
            }
        }
        let backup = self.next_quarantine_backup_path(now_ms)?;
        fs::rename(&self.path, &backup).map_err(|error| {
            store_io_error("remote_connectivity_settings_quarantine_failed", error)
        })?;
        let metadata = fs::symlink_metadata(&backup).map_err(|error| {
            store_io_error("remote_connectivity_settings_quarantine_stat_failed", error)
        })?;
        if metadata.file_type().is_file() {
            enforce_private_permissions(&backup)?;
        } else if metadata.file_type().is_dir() {
            enforce_private_directory_permissions(&backup)?;
        }
        if let Some(parent) = backup.parent() {
            prune_old_invalid_backups(parent, &backup);
        }
        Ok(Some(backup))
    }

    fn next_quarantine_backup_path(&self, now_ms: i64) -> VibexResult<PathBuf> {
        let first = self.path.with_file_name(format!(
            "{INVALID_BACKUP_PREFIX}{now_ms}{INVALID_BACKUP_SUFFIX}"
        ));
        match fs::symlink_metadata(&first) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(first),
            Ok(_) => {}
            Err(error) => {
                return Err(store_io_error(
                    "remote_connectivity_settings_quarantine_stat_failed",
                    error,
                ));
            }
        }
        for suffix in 1..=1_000_u32 {
            let candidate = self.path.with_file_name(format!(
                "{INVALID_BACKUP_PREFIX}{now_ms}-{suffix}{INVALID_BACKUP_SUFFIX}"
            ));
            match fs::symlink_metadata(&candidate) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(candidate),
                Ok(_) => continue,
                Err(error) => {
                    return Err(store_io_error(
                        "remote_connectivity_settings_quarantine_stat_failed",
                        error,
                    ));
                }
            }
        }
        for _ in 0..16 {
            let candidate = self.path.with_file_name(format!(
                "{INVALID_BACKUP_PREFIX}{now_ms}-{}{INVALID_BACKUP_SUFFIX}",
                RequestId::new().into_string()
            ));
            match fs::symlink_metadata(&candidate) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(candidate),
                Ok(_) => continue,
                Err(error) => {
                    return Err(store_io_error(
                        "remote_connectivity_settings_quarantine_stat_failed",
                        error,
                    ));
                }
            }
        }
        Err(VibexError::storage(
            "remote_connectivity_settings_quarantine_failed",
            "remote connectivity settings quarantine backup name collided",
        ))
    }
}

pub fn normalize_https_origin(value: &str) -> VibexResult<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > 2_048 {
        return Err(VibexError::validation(
            "remote_origin_invalid",
            "remote publication origin is invalid",
        ));
    }
    let parsed = Url::parse(trimmed).map_err(|_| {
        VibexError::validation(
            "remote_origin_invalid",
            "remote publication origin is invalid",
        )
    })?;
    if parsed.scheme() != "https"
        || parsed.host_str().is_none()
        || parsed.username() != ""
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.path() != "/"
    {
        return Err(VibexError::validation(
            "remote_origin_invalid",
            "remote publication origin must be an exact HTTPS origin without credentials or paths",
        ));
    }
    let host = match parsed.host() {
        Some(Host::Domain(host)) => host.to_ascii_lowercase(),
        Some(Host::Ipv4(host)) => host.to_string(),
        Some(Host::Ipv6(host)) => format!("[{host}]"),
        None => String::new(),
    };
    let mut output = format!("https://{host}");
    if let Some(port) = parsed.port()
        && port != 443
    {
        output.push(':');
        output.push_str(&port.to_string());
    }
    Ok(output)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectProbeInfo {
    pub server_id: String,
    pub server_identity_public_key: String,
    pub protocol_range: RemoteProtocolVersionRange,
    pub ws_path: String,
    pub pairing_claim_path: String,
    #[serde(default)]
    pub lan_pairing_discovery_path: String,
    #[serde(default)]
    pub lan_pairing_request_path: String,
    #[serde(default)]
    pub lan_pairing_status_path: String,
    pub ws_ticket_path: String,
    #[serde(default)]
    pub deployment_mode: String,
    #[serde(default)]
    pub tls_policy: String,
}

#[async_trait]
pub trait DirectPublicationProbe: Send + Sync {
    async fn probe(
        &self,
        origin: &str,
        proxy_policy: DirectProbeProxyPolicy,
    ) -> VibexResult<DirectProbeInfo>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectProbeProxyPolicy {
    System,
    Bypass,
}

#[derive(Debug, Clone)]
pub struct HttpDirectPublicationProbe {
    system_proxy_client: Arc<std::sync::Mutex<(u64, reqwest::Client)>>,
    direct_client: Option<reqwest::Client>,
}

fn build_system_proxy_probe_client() -> Option<reqwest::Client> {
    crate::network_proxy::async_client_builder()
        .ok()
        .and_then(|builder| {
            builder
                .timeout(DIRECT_PROBE_TIMEOUT)
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .ok()
        })
}

fn initial_system_proxy_probe_client() -> (u64, reqwest::Client) {
    let revision = crate::network_proxy::revision();
    let client = build_system_proxy_probe_client().unwrap_or_else(|| {
        reqwest::Client::builder()
            .timeout(DIRECT_PROBE_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    });
    (revision, client)
}

fn cached_system_proxy_probe_client(
    cache: &std::sync::Mutex<(u64, reqwest::Client)>,
) -> reqwest::Client {
    cached_system_proxy_probe_client_with(
        cache,
        crate::network_proxy::revision,
        build_system_proxy_probe_client,
    )
}

fn cached_system_proxy_probe_client_with(
    cache: &std::sync::Mutex<(u64, reqwest::Client)>,
    read_revision: impl Fn() -> u64,
    build_client: impl FnOnce() -> Option<reqwest::Client>,
) -> reqwest::Client {
    let current_rev = read_revision();
    {
        let cached = cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cached.0 == current_rev {
            return cached.1.clone();
        }
    }
    let rebuilt = build_client();
    let mut cached = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let latest_rev = read_revision();
    if cached.0 == latest_rev {
        return cached.1.clone();
    }
    match rebuilt {
        Some(fresh_client) => {
            if latest_rev == current_rev && cached.0 != current_rev {
                *cached = (current_rev, fresh_client.clone());
            }
            fresh_client
        }
        None => cached.1.clone(),
    }
}

#[derive(Debug, Clone)]
pub struct WebPkiDirectPublicationProbe {
    system_proxy_client: Option<reqwest::Client>,
    direct_client: Option<reqwest::Client>,
}

impl Default for WebPkiDirectPublicationProbe {
    fn default() -> Self {
        Self {
            system_proxy_client: webpki_probe_client(false),
            direct_client: webpki_probe_client(true),
        }
    }
}

impl Default for HttpDirectPublicationProbe {
    fn default() -> Self {
        let (revision, system_proxy_client) = initial_system_proxy_probe_client();
        let direct_client = reqwest::Client::builder()
            .no_proxy()
            .timeout(DIRECT_PROBE_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .ok();
        Self {
            system_proxy_client: Arc::new(std::sync::Mutex::new((revision, system_proxy_client))),
            direct_client,
        }
    }
}

impl HttpDirectPublicationProbe {
    fn system_proxy_client(&self) -> reqwest::Client {
        cached_system_proxy_probe_client(&self.system_proxy_client)
    }
}

#[async_trait]
impl DirectPublicationProbe for HttpDirectPublicationProbe {
    async fn probe(
        &self,
        origin: &str,
        proxy_policy: DirectProbeProxyPolicy,
    ) -> VibexResult<DirectProbeInfo> {
        let origin = normalize_https_origin(origin)?;
        let url = format!("{origin}/api/v2/info");
        let client = match proxy_policy {
            DirectProbeProxyPolicy::System => self.system_proxy_client(),
            DirectProbeProxyPolicy::Bypass => self.direct_client.clone().ok_or_else(|| {
                VibexError::process(
                    "remote_direct_probe_client_unavailable",
                    "the proxy-bypassing Direct probe client could not be initialized",
                )
            })?,
        };
        let response = client.get(url).send().await.map_err(|_| match proxy_policy {
            DirectProbeProxyPolicy::System => VibexError::process(
                "remote_direct_probe_failed",
                "the user-managed Direct origin could not be reached through the current network or proxy",
            ),
            DirectProbeProxyPolicy::Bypass => VibexError::process(
                "remote_direct_probe_direct_failed",
                "the private Direct origin could not be reached without a proxy",
            ),
        })?;
        if response.status() != StatusCode::OK {
            return Err(VibexError::process(
                "remote_direct_probe_failed",
                "the user-managed Direct origin returned an unexpected status",
            )
            .with_diagnostic("status", response.status().as_u16().to_string()));
        }
        let bytes = read_bounded_http_body(
            response,
            DIRECT_PROBE_MAX_BYTES,
            "remote_direct_probe_failed",
            "remote_direct_probe_response_too_large",
            "the user-managed Direct origin returned an unreadable response",
            "the user-managed Direct probe response is too large",
        )
        .await?;
        serde_json::from_slice(&bytes).map_err(|_| {
            VibexError::validation(
                "remote_direct_probe_invalid",
                "the user-managed Direct origin returned an invalid info response",
            )
        })
    }
}

#[async_trait]
impl DirectPublicationProbe for WebPkiDirectPublicationProbe {
    async fn probe(
        &self,
        origin: &str,
        proxy_policy: DirectProbeProxyPolicy,
    ) -> VibexResult<DirectProbeInfo> {
        let client = match proxy_policy {
            DirectProbeProxyPolicy::System => self.system_proxy_client.as_ref(),
            DirectProbeProxyPolicy::Bypass => self.direct_client.as_ref(),
        }
        .ok_or_else(|| {
            VibexError::process(
                "remote_lan_tls_incompatible",
                "the mobile-compatible TLS probe client could not be initialized",
            )
        })?;
        let origin = normalize_https_origin(origin)?;
        let response = client
            .get(format!("{origin}/api/v2/info"))
            .send()
            .await
            .map_err(|_| {
                VibexError::process(
                    "remote_lan_tls_incompatible",
                    "the Direct origin is not reachable with the mobile WebPKI trust baseline",
                )
            })?;
        if response.status() != StatusCode::OK {
            return Err(VibexError::process(
                "remote_lan_tls_incompatible",
                "the Direct origin failed the mobile-compatible protocol probe",
            )
            .with_diagnostic("status", response.status().as_u16().to_string()));
        }
        let bytes = read_bounded_http_body(
            response,
            DIRECT_PROBE_MAX_BYTES,
            "remote_lan_tls_incompatible",
            "remote_direct_probe_response_too_large",
            "the mobile-compatible Direct probe returned an unreadable response",
            "the mobile-compatible Direct probe response is too large",
        )
        .await?;
        serde_json::from_slice(&bytes).map_err(|_| {
            VibexError::validation(
                "remote_direct_probe_invalid",
                "the mobile-compatible Direct origin returned an invalid info response",
            )
        })
    }
}

fn webpki_probe_client(no_proxy: bool) -> Option<reqwest::Client> {
    let mut roots = rustls::RootCertStore::empty();
    roots.add_parsable_certificates(webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().cloned());
    let tls = rustls::ClientConfig::builder_with_provider(
        rustls::crypto::aws_lc_rs::default_provider().into(),
    )
    .with_safe_default_protocol_versions()
    .ok()?
    .with_root_certificates(roots)
    .with_no_client_auth();
    let mut builder = reqwest::Client::builder()
        .use_preconfigured_tls(tls)
        .timeout(DIRECT_PROBE_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none());
    if no_proxy {
        builder = builder.no_proxy();
    }
    builder.build().ok()
}

fn direct_probe_proxy_policy(origin: &str) -> DirectProbeProxyPolicy {
    let Ok(url) = Url::parse(origin) else {
        return DirectProbeProxyPolicy::System;
    };
    match url.host() {
        Some(Host::Ipv4(address)) => {
            let octets = address.octets();
            if address.is_private()
                || address.is_loopback()
                || address.is_link_local()
                || (octets[0] == 100 && (64..=127).contains(&octets[1]))
            {
                DirectProbeProxyPolicy::Bypass
            } else {
                DirectProbeProxyPolicy::System
            }
        }
        Some(Host::Ipv6(address)) => {
            if address.is_loopback() || address.is_unique_local() || address.is_unicast_link_local()
            {
                DirectProbeProxyPolicy::Bypass
            } else {
                DirectProbeProxyPolicy::System
            }
        }
        Some(Host::Domain(host)) => {
            let host = host.trim_end_matches('.').to_ascii_lowercase();
            if host == "localhost"
                || host.ends_with(".localhost")
                || host == "ts.net"
                || host.ends_with(".ts.net")
            {
                DirectProbeProxyPolicy::Bypass
            } else {
                DirectProbeProxyPolicy::System
            }
        }
        None => DirectProbeProxyPolicy::System,
    }
}

fn gateway_authority_allowlists(network_origins: Vec<String>) -> (Vec<String>, Vec<String>) {
    let allowed_hosts = network_origins
        .iter()
        .filter_map(|origin| {
            Url::parse(origin)
                .ok()
                .and_then(|url| url.host_str().map(str::to_string))
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let allowed_origins = network_origins
        .into_iter()
        .chain(LOCAL_CLIENT_ORIGINS.map(str::to_string))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    (allowed_hosts, allowed_origins)
}

fn validate_relay_transport_capabilities(info: &RelayPublicationInfo) -> VibexResult<()> {
    if info.protocol_version != RelayProtocolVersion::foundation() {
        return Err(VibexError::capability(
            "relay_protocol_incompatible",
            "the Relay protocol is incompatible",
        ));
    }
    if !info.features.pc_websocket
        || !info.features.device_websocket
        || !info.features.websocket_frames
        || !info.features.http_pair_bridge
    {
        return Err(VibexError::capability(
            "relay_transport_unavailable",
            "the Relay does not expose the required mobile transport surface",
        ));
    }
    if info.traffic_quota.exceeded {
        return Err(VibexError::process(
            RelayErrorCode::TrafficLimitExceeded.as_str(),
            "the Relay traffic limit has been reached",
        ));
    }
    Ok(())
}

#[async_trait]
pub trait RelayPublicationProbe: Send + Sync {
    async fn probe(&self, origin: &str) -> VibexResult<RelayPublicationInfo>;
}

#[derive(Debug, Clone)]
pub struct HttpRelayPublicationProbe {
    client: Arc<std::sync::Mutex<(u64, reqwest::Client)>>,
}

impl Default for HttpRelayPublicationProbe {
    fn default() -> Self {
        let (revision, client) = initial_system_proxy_probe_client();
        Self {
            client: Arc::new(std::sync::Mutex::new((revision, client))),
        }
    }
}

impl HttpRelayPublicationProbe {
    fn system_proxy_client(&self) -> reqwest::Client {
        cached_system_proxy_probe_client(&self.client)
    }
}

#[async_trait]
impl RelayPublicationProbe for HttpRelayPublicationProbe {
    async fn probe(&self, origin: &str) -> VibexResult<RelayPublicationInfo> {
        let origin = normalize_https_origin(origin)?;
        let client = self.system_proxy_client();
        let response = client
            .get(format!("{origin}/api/info"))
            .send()
            .await
            .map_err(|_| {
                VibexError::process(
                    "relay_publication_probe_failed",
                    "the Relay could not be reached",
                )
            })?;
        if response.status() != StatusCode::OK {
            return Err(VibexError::process(
                "relay_publication_probe_failed",
                "the Relay returned an unexpected status",
            ));
        }
        let bytes = read_bounded_http_body(
            response,
            DIRECT_PROBE_MAX_BYTES,
            "relay_publication_probe_failed",
            "relay_publication_probe_response_too_large",
            "the Relay returned an unreadable response",
            "the Relay info response is too large",
        )
        .await?;
        serde_json::from_slice(&bytes).map_err(|_| {
            VibexError::validation(
                "relay_publication_probe_invalid",
                "the Relay returned invalid endpoint information",
            )
        })
    }
}

async fn read_bounded_http_body(
    response: reqwest::Response,
    max_bytes: usize,
    read_error_code: &'static str,
    size_error_code: &'static str,
    read_error_message: &'static str,
    size_error_message: &'static str,
) -> VibexResult<Vec<u8>> {
    if response
        .content_length()
        .is_some_and(|length| length > max_bytes as u64)
    {
        return Err(VibexError::validation(size_error_code, size_error_message));
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| VibexError::process(read_error_code, read_error_message))?;
        if bytes.len().saturating_add(chunk.len()) > max_bytes {
            return Err(VibexError::validation(size_error_code, size_error_message));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[derive(Clone, PartialEq, Eq)]
pub struct ProcessOutput {
    pub status: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl fmt::Display for ProcessOutput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "status={:?} stdout={}B stderr={}B",
            self.status,
            self.stdout.len(),
            self.stderr.len()
        )
    }
}

impl fmt::Debug for ProcessOutput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProcessOutput")
            .field("status", &self.status)
            .field("stdout_bytes", &self.stdout.len())
            .field("stderr_bytes", &self.stderr.len())
            .finish()
    }
}

fn tailscale_command_error(
    output: &ProcessOutput,
    default_code: &'static str,
    default_message: &'static str,
) -> VibexError {
    let stderr = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
    if stderr.contains("permission denied")
        || stderr.contains("access denied")
        || stderr.contains("not permitted")
    {
        VibexError::new(
            ErrorCategory::Permission,
            "tailscale_permission_denied",
            "Tailscale denied the requested operation",
        )
    } else if stderr.contains("tailscaled")
        && (stderr.contains("not running") || stderr.contains("connect"))
    {
        VibexError::process(
            "tailscale_daemon_offline",
            "the Tailscale daemon is unavailable",
        )
    } else if stderr.contains("unknown flag") || stderr.contains("unknown command") {
        VibexError::capability(
            "tailscale_cli_unsupported",
            "the installed Tailscale CLI does not support this operation",
        )
    } else {
        VibexError::process(default_code, default_message)
    }
}

#[async_trait]
pub trait ProcessRunner: Send + Sync {
    async fn run(&self, program: &str, args: &[String]) -> VibexResult<ProcessOutput>;
}

#[derive(Debug, Clone, Default)]
pub struct TokioProcessRunner;

fn build_tailscale_command(program: &str, args: &[String]) -> Command {
    let mut command = Command::new(program);
    vibex_core::process_environment::sanitize_inherited_appimage_environment(command.as_std_mut());
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

#[async_trait]
impl ProcessRunner for TokioProcessRunner {
    async fn run(&self, program: &str, args: &[String]) -> VibexResult<ProcessOutput> {
        if program != "tailscale" || args.iter().any(|arg| arg.contains('\0')) {
            return Err(VibexError::validation(
                "remote_process_command_invalid",
                "remote publication commands must use the fixed Tailscale executable",
            ));
        }
        let mut command = build_tailscale_command(program, args);
        let mut child = command.spawn().map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => VibexError::capability(
                "tailscale_binary_missing",
                "the Tailscale CLI is not installed",
            ),
            std::io::ErrorKind::PermissionDenied => VibexError::new(
                ErrorCategory::Permission,
                "tailscale_permission_denied",
                "the Tailscale CLI could not be executed",
            ),
            _ => VibexError::process("remote_process_failed", "Tailscale command failed to start"),
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            VibexError::process(
                "remote_process_failed",
                "Tailscale stdout pipe is unavailable",
            )
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            VibexError::process(
                "remote_process_failed",
                "Tailscale stderr pipe is unavailable",
            )
        })?;
        let completed = timeout(PROCESS_TIMEOUT, async {
            let (stdout, stderr, status) = tokio::join!(
                read_bounded_process_pipe(stdout),
                read_bounded_process_pipe(stderr),
                child.wait()
            );
            (stdout, stderr, status)
        })
        .await;
        let (stdout, stderr, status) = match completed {
            Ok(completed) => completed,
            Err(_) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(VibexError::process(
                    "remote_process_timeout",
                    "Tailscale command timed out",
                ));
            }
        };
        let (stdout, stdout_truncated) = stdout.map_err(|_| {
            VibexError::process(
                "remote_process_failed",
                "Tailscale stdout could not be read",
            )
        })?;
        let (stderr, stderr_truncated) = stderr.map_err(|_| {
            VibexError::process(
                "remote_process_failed",
                "Tailscale stderr could not be read",
            )
        })?;
        if stdout_truncated || stderr_truncated {
            return Err(VibexError::process(
                "remote_process_output_too_large",
                "Tailscale command output exceeded the safety limit",
            ));
        }
        let status = status
            .map_err(|_| {
                VibexError::process("remote_process_failed", "Tailscale command did not finish")
            })?
            .code();
        Ok(ProcessOutput {
            status,
            stdout,
            stderr,
        })
    }
}

async fn read_bounded_process_pipe<R: AsyncRead + Unpin>(
    mut reader: R,
) -> std::io::Result<(Vec<u8>, bool)> {
    let mut output = Vec::new();
    let mut truncated = false;
    let mut buffer = [0_u8; 8 * 1024];
    loop {
        let read = reader.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        let remaining = MAX_PROCESS_OUTPUT_BYTES.saturating_sub(output.len());
        output.extend_from_slice(&buffer[..read.min(remaining)]);
        truncated |= read > remaining;
    }
    Ok((output, truncated))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailscaleRoute {
    pub origin: String,
    pub https_port: u16,
    pub path: String,
    pub target: String,
    pub ownership: RemoteRouteOwnership,
}

#[derive(Clone, PartialEq, Eq, Default)]
pub struct TailscaleInspection {
    pub dns_name: Option<String>,
    pub routes: Vec<TailscaleRoute>,
}

impl fmt::Debug for TailscaleInspection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TailscaleInspection")
            .field("has_dns_name", &self.dns_name.is_some())
            .field("route_count", &self.routes.len())
            .finish()
    }
}

#[async_trait]
pub trait TailscalePublication: Send + Sync {
    async fn inspect(&self) -> VibexResult<TailscaleInspection>;
    async fn create(&self, port: u16, target: &str) -> VibexResult<TailscaleRoute>;
    async fn remove_owned(&self, route: &TailscaleRoute) -> VibexResult<()>;
}

#[derive(Debug, Clone)]
pub struct TailscaleCli<R = TokioProcessRunner> {
    runner: Arc<R>,
    fallback_ports: RangeInclusive<u16>,
}

impl<R> TailscaleCli<R> {
    pub fn with_runner(runner: R) -> Self {
        Self {
            runner: Arc::new(runner),
            fallback_ports: TAILSCALE_FALLBACK_PORTS,
        }
    }

    pub fn with_fallback_ports(mut self, ports: RangeInclusive<u16>) -> Self {
        self.fallback_ports = ports;
        self
    }
}

impl Default for TailscaleCli<TokioProcessRunner> {
    fn default() -> Self {
        Self::with_runner(TokioProcessRunner)
    }
}

#[async_trait]
impl<R: ProcessRunner + 'static> TailscalePublication for TailscaleCli<R> {
    async fn inspect(&self) -> VibexResult<TailscaleInspection> {
        let status = self
            .runner
            .run("tailscale", &["status".to_string(), "--json".to_string()])
            .await?;
        let serve = self
            .runner
            .run(
                "tailscale",
                &[
                    "serve".to_string(),
                    "status".to_string(),
                    "--json".to_string(),
                ],
            )
            .await?;
        if status.status != Some(0) || serve.status != Some(0) {
            let failed = if status.status != Some(0) {
                &status
            } else {
                &serve
            };
            return Err(tailscale_command_error(
                failed,
                "tailscale_status_failed",
                "Tailscale status inspection failed",
            ));
        }
        parse_tailscale_inspection(&status.stdout, &serve.stdout)
    }

    async fn create(&self, port: u16, target: &str) -> VibexResult<TailscaleRoute> {
        if (port != TAILSCALE_DEFAULT_PORT && !self.fallback_ports.contains(&port))
            || target != DIRECT_LOOPBACK_TARGET
        {
            return Err(VibexError::validation(
                "tailscale_route_invalid",
                "Tailscale route target or port is invalid",
            ));
        }
        if self
            .inspect()
            .await?
            .routes
            .iter()
            .any(|route| route.https_port == port)
        {
            return Err(VibexError::conflict(
                "tailscale_route_conflict",
                "the requested Tailscale HTTPS port is already configured",
            ));
        }
        let args = vec![
            "serve".to_string(),
            "--bg".to_string(),
            format!("--https={port}"),
            target.to_string(),
        ];
        let output = self.runner.run("tailscale", &args).await?;
        if output.status != Some(0) {
            return Err(tailscale_command_error(
                &output,
                "tailscale_route_create_failed",
                "Tailscale Serve route could not be created",
            ));
        }
        let inspection = self.inspect().await?;
        let route = inspection
            .routes
            .into_iter()
            .find(|route| route.https_port == port && route.path == "/" && route.target == target);
        route
            .map(|mut route| {
                route.ownership = RemoteRouteOwnership::DesktopCreated;
                route
            })
            .ok_or_else(|| {
                VibexError::conflict(
                    "tailscale_route_verification_failed",
                    "Tailscale Serve route did not match the requested target after creation",
                )
            })
    }

    async fn remove_owned(&self, route: &TailscaleRoute) -> VibexResult<()> {
        if route.ownership != RemoteRouteOwnership::DesktopCreated
            || route.path != "/"
            || route.target != DIRECT_LOOPBACK_TARGET
        {
            return Err(VibexError::conflict(
                "tailscale_route_not_owned",
                "the Tailscale Serve route is not owned by Vibex",
            ));
        }
        let before = self.inspect().await?;
        let port_routes = before
            .routes
            .iter()
            .filter(|candidate| candidate.https_port == route.https_port)
            .collect::<Vec<_>>();
        if port_routes.is_empty() {
            return Ok(());
        }
        let exact_count = port_routes
            .iter()
            .filter(|candidate| {
                candidate.path == route.path
                    && candidate.target == route.target
                    && candidate.origin == route.origin
            })
            .count();
        if exact_count != 1 || port_routes.len() != 1 {
            return Err(VibexError::conflict(
                "tailscale_route_ownership_mismatch",
                "the owned Tailscale Serve route no longer matches exactly",
            ));
        }
        let args = vec![
            "serve".to_string(),
            format!("--https={}", route.https_port),
            "off".to_string(),
        ];
        let output = self.runner.run("tailscale", &args).await?;
        if output.status != Some(0) {
            return Err(tailscale_command_error(
                &output,
                "tailscale_route_remove_failed",
                "the owned Tailscale Serve route could not be removed",
            ));
        }
        let inspection = self.inspect().await?;
        if inspection
            .routes
            .iter()
            .any(|candidate| candidate.https_port == route.https_port)
        {
            return Err(VibexError::conflict(
                "tailscale_route_verification_failed",
                "the Tailscale Serve route remained after removal",
            ));
        }
        Ok(())
    }
}

pub fn parse_tailscale_inspection(status: &[u8], serve: &[u8]) -> VibexResult<TailscaleInspection> {
    let status: serde_json::Value = serde_json::from_slice(status).map_err(|_| {
        VibexError::process(
            "tailscale_status_invalid",
            "Tailscale status JSON is invalid",
        )
    })?;
    let serve: serde_json::Value = serde_json::from_slice(serve).map_err(|_| {
        VibexError::process(
            "tailscale_serve_status_invalid",
            "Tailscale Serve status JSON is invalid",
        )
    })?;
    let status_object = status.as_object().ok_or_else(|| {
        VibexError::process(
            "tailscale_status_invalid",
            "Tailscale status JSON has an invalid shape",
        )
    })?;
    let backend_state = object_string(
        status_object,
        &["BackendState", "backendState", "backend_state"],
    );
    if backend_state.is_some_and(|state| !state.eq_ignore_ascii_case("running")) {
        return Err(VibexError::process(
            "tailscale_daemon_offline",
            "the Tailscale daemon is not running",
        ));
    }
    let self_status =
        object_value(status_object, &["Self", "self"]).and_then(serde_json::Value::as_object);
    let dns_name = self_status
        .and_then(|self_status| object_string(self_status, &["DNSName", "dnsName", "dns_name"]))
        .map(|value| value.trim_end_matches('.').to_string());
    let dns_name = dns_name.filter(|value| !value.is_empty());
    let mut occupied = BTreeSet::new();
    let mut handlers = Vec::new();
    collect_tailscale_serve(&serve, &mut occupied, &mut handlers);
    handlers.sort();
    handlers.dedup();
    let mut routes = handlers
        .into_iter()
        .map(|(port, path, target)| TailscaleRoute {
            origin: tailscale_origin(dns_name.as_deref(), port),
            https_port: port,
            path,
            target,
            ownership: RemoteRouteOwnership::External,
        })
        .collect::<Vec<_>>();
    for port in occupied {
        if !routes.iter().any(|route| route.https_port == port) {
            routes.push(TailscaleRoute {
                origin: tailscale_origin(dns_name.as_deref(), port),
                https_port: port,
                path: String::new(),
                target: String::new(),
                ownership: RemoteRouteOwnership::External,
            });
        }
    }
    routes.sort_by(|left, right| {
        (left.https_port, &left.path, &left.target).cmp(&(
            right.https_port,
            &right.path,
            &right.target,
        ))
    });
    Ok(TailscaleInspection { dns_name, routes })
}

fn collect_tailscale_serve(
    value: &serde_json::Value,
    occupied: &mut BTreeSet<u16>,
    handlers: &mut Vec<(u16, String, String)>,
) {
    match value {
        serde_json::Value::Object(object) => {
            for (key, child) in object {
                if key.eq_ignore_ascii_case("tcp") {
                    collect_port_keys(child, occupied);
                }
                if key.eq_ignore_ascii_case("web") {
                    collect_web_handlers(child, occupied, handlers);
                }
            }
            for child in object.values() {
                collect_tailscale_serve(child, occupied, handlers);
            }
        }
        serde_json::Value::Array(array) => {
            for child in array {
                collect_tailscale_serve(child, occupied, handlers);
            }
        }
        _ => {}
    }
}

fn collect_port_keys(value: &serde_json::Value, occupied: &mut BTreeSet<u16>) {
    if let serde_json::Value::Object(object) = value {
        for (key, child) in object {
            if let Some(port) = port_from_authority(key) {
                occupied.insert(port);
            }
            if let Some(port) = numeric_port_field(child) {
                occupied.insert(port);
            }
        }
    }
}

fn collect_web_handlers(
    value: &serde_json::Value,
    occupied: &mut BTreeSet<u16>,
    handlers: &mut Vec<(u16, String, String)>,
) {
    let serde_json::Value::Object(object) = value else {
        return;
    };
    if let (Some(port), Some(target)) = (numeric_port_field(value), proxy_target(value)) {
        occupied.insert(port);
        handlers.push((port, "/".to_string(), target));
    }
    for (authority, site) in object {
        let Some(port) = port_from_authority(authority) else {
            continue;
        };
        occupied.insert(port);
        if let Some(handler_map) = site
            .as_object()
            .and_then(|site| site.get("Handlers").or_else(|| site.get("handlers")))
            .and_then(serde_json::Value::as_object)
        {
            for (path, handler) in handler_map {
                if let Some(target) = proxy_target(handler) {
                    handlers.push((port, normalize_handler_path(path), target));
                }
            }
        } else if let Some(target) = proxy_target(site) {
            handlers.push((port, "/".to_string(), target));
        }
    }
}

fn numeric_port_field(value: &serde_json::Value) -> Option<u16> {
    let object = value.as_object()?;
    object.iter().find_map(|(key, value)| {
        if matches!(
            key.as_str(),
            "HTTPS" | "https" | "httpsPort" | "https_port" | "Port" | "port"
        ) {
            value.as_u64().and_then(|port| u16::try_from(port).ok())
        } else {
            None
        }
    })
}

fn proxy_target(value: &serde_json::Value) -> Option<String> {
    let object = value.as_object()?;
    for (key, value) in object {
        if matches!(
            key.as_str(),
            "Proxy" | "proxy" | "Target" | "target" | "backend" | "Backend"
        ) && let Some(value) = value.as_str()
        {
            return Some(normalize_tailscale_target(value));
        }
    }
    object.values().find_map(proxy_target)
}

fn port_from_authority(value: &str) -> Option<u16> {
    let value = value.trim().trim_start_matches("https://");
    value.parse::<u16>().ok().or_else(|| {
        value
            .rsplit_once(':')
            .and_then(|(_, port)| port.parse::<u16>().ok())
    })
}

fn normalize_handler_path(value: &str) -> String {
    if value.is_empty() {
        "/".to_string()
    } else if value.starts_with('/') {
        value.to_string()
    } else {
        format!("/{value}")
    }
}

fn tailscale_origin(dns_name: Option<&str>, port: u16) -> String {
    let Some(dns_name) = dns_name else {
        return String::new();
    };
    if port == TAILSCALE_DEFAULT_PORT {
        format!("https://{dns_name}")
    } else {
        format!("https://{dns_name}:{port}")
    }
}

fn normalize_tailscale_target(value: &str) -> String {
    let trimmed = value.trim().trim_end_matches('/');
    if trimmed == DIRECT_LOOPBACK_BIND_ADDR || trimmed == DIRECT_LOOPBACK_TARGET {
        DIRECT_LOOPBACK_TARGET.to_string()
    } else {
        trimmed.to_string()
    }
}

fn object_value<'a>(
    object: &'a serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> Option<&'a serde_json::Value> {
    keys.iter().find_map(|key| object.get(*key))
}

fn object_string(
    object: &serde_json::Map<String, serde_json::Value>,
    keys: &[&str],
) -> Option<String> {
    object_value(object, keys)
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

#[derive(Debug, Clone)]
struct MethodRuntime {
    state: RemoteMethodState,
    origin: Option<String>,
    https_port: Option<u16>,
    candidate: Option<RemotePairingCandidate>,
    ownership: RemoteRouteOwnership,
    last_validated_at_ms: Option<i64>,
    error_code: Option<String>,
    recovery_action: RemoteRecoveryAction,
}

impl MethodRuntime {
    fn disabled() -> Self {
        Self {
            state: RemoteMethodState::Disabled,
            origin: None,
            https_port: None,
            candidate: None,
            ownership: RemoteRouteOwnership::None,
            last_validated_at_ms: None,
            error_code: None,
            recovery_action: RemoteRecoveryAction::None,
        }
    }
}

#[derive(Clone)]
struct ControllerState {
    settings: RemoteConnectivitySettingsV1,
    methods: BTreeMap<RemoteConnectivityMethod, MethodRuntime>,
    initial_error: Option<String>,
}

struct ControllerInner {
    store: RemoteConnectivityStore,
    gateway: RemoteGateway,
    gateway_bind_addr: String,
    local_lan_port: u16,
    relay: RelayClientRuntime,
    tailscale: Arc<dyn TailscalePublication>,
    direct_probe: Arc<dyn DirectPublicationProbe>,
    relay_probe: Arc<dyn RelayPublicationProbe>,
    lan_probe: Arc<dyn DirectPublicationProbe>,
    lan_advertiser: Arc<dyn LanPairingAdvertiser>,
    zero_config_lan_advertiser: Arc<dyn ZeroConfigLanPairingAdvertiser>,
    lifecycle_operation: RwLock<()>,
    method_operations: BTreeMap<RemoteConnectivityMethod, Mutex<()>>,
    pairing_operation: Mutex<()>,
    gateway_operation: Mutex<()>,
    state: Mutex<ControllerState>,
    home_owner_gateway_publisher: std::sync::Mutex<Option<HomeOwnerGatewayPublisher>>,
}

struct PublicationAdapters {
    tailscale: Arc<dyn TailscalePublication>,
    direct_probe: Arc<dyn DirectPublicationProbe>,
    relay_probe: Arc<dyn RelayPublicationProbe>,
    lan_probe: Arc<dyn DirectPublicationProbe>,
    lan_advertiser: Arc<dyn LanPairingAdvertiser>,
    zero_config_lan_advertiser: Arc<dyn ZeroConfigLanPairingAdvertiser>,
}

#[derive(Clone)]
pub struct RemoteConnectivityController {
    inner: Arc<ControllerInner>,
}

impl fmt::Debug for RemoteConnectivityController {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteConnectivityController")
            .field("store", &self.inner.store.path())
            .field("gateway", &self.inner.gateway.status())
            .finish()
    }
}

impl RemoteConnectivityController {
    pub fn new(
        home: impl AsRef<Path>,
        gateway: RemoteGateway,
        relay: RelayClientRuntime,
    ) -> VibexResult<Self> {
        Self::with_publication_adapters_at(
            home,
            gateway,
            DIRECT_LOOPBACK_BIND_ADDR.to_string(),
            LOCAL_LAN_GATEWAY_PORT,
            relay,
            PublicationAdapters {
                tailscale: Arc::new(TailscaleCli::default()),
                direct_probe: Arc::new(HttpDirectPublicationProbe::default()),
                relay_probe: Arc::new(HttpRelayPublicationProbe::default()),
                lan_probe: Arc::new(WebPkiDirectPublicationProbe::default()),
                lan_advertiser: Arc::new(MdnsLanPairingAdvertiser::default()),
                zero_config_lan_advertiser: Arc::new(MdnsZeroConfigLanPairingAdvertiser::default()),
            },
        )
    }

    pub fn with_adapters(
        home: impl AsRef<Path>,
        gateway: RemoteGateway,
        relay: RelayClientRuntime,
        tailscale: Arc<dyn TailscalePublication>,
        direct_probe: Arc<dyn DirectPublicationProbe>,
    ) -> VibexResult<Self> {
        let lan_probe = direct_probe.clone();
        Self::with_publication_adapters_at(
            home,
            gateway,
            DIRECT_LOOPBACK_BIND_ADDR.to_string(),
            0,
            relay,
            PublicationAdapters {
                tailscale,
                direct_probe,
                relay_probe: Arc::new(HttpRelayPublicationProbe::default()),
                lan_probe,
                lan_advertiser: Arc::new(MdnsLanPairingAdvertiser::default()),
                zero_config_lan_advertiser: Arc::new(MdnsZeroConfigLanPairingAdvertiser::default()),
            },
        )
    }

    pub fn with_publication_adapters(
        home: impl AsRef<Path>,
        gateway: RemoteGateway,
        relay: RelayClientRuntime,
        tailscale: Arc<dyn TailscalePublication>,
        direct_probe: Arc<dyn DirectPublicationProbe>,
        relay_probe: Arc<dyn RelayPublicationProbe>,
    ) -> VibexResult<Self> {
        let gateway_bind_addr = gateway.current_config().service.bind_addr;
        let lan_probe = direct_probe.clone();
        Self::with_publication_adapters_at(
            home,
            gateway,
            gateway_bind_addr,
            0,
            relay,
            PublicationAdapters {
                tailscale,
                direct_probe,
                relay_probe,
                lan_probe,
                lan_advertiser: Arc::new(MdnsLanPairingAdvertiser::default()),
                zero_config_lan_advertiser: Arc::new(MdnsZeroConfigLanPairingAdvertiser::default()),
            },
        )
    }

    fn with_publication_adapters_at(
        home: impl AsRef<Path>,
        gateway: RemoteGateway,
        gateway_bind_addr: String,
        local_lan_port: u16,
        relay: RelayClientRuntime,
        adapters: PublicationAdapters,
    ) -> VibexResult<Self> {
        let store = RemoteConnectivityStore::for_home(home);
        let is_headless =
            gateway.current_config().server_kind == vibex_core::RemoteServerKind::Headless;
        let loaded = if is_headless {
            // A headless server (`vibex-server`) owns its listener and routes
            // through explicit `VIBEX_*` deployment configuration rather than
            // the desktop Remote Access page. When adopting an existing desktop
            // home directory (for example `~/.vibex/desktop-rc` over SSH),
            // leave `remote-access.json` untouched on disk (never write or
            // quarantine), and only adopt its persisted Relay configuration so
            // an operator-enabled Relay room reconnects automatically on boot.
            let mut settings = RemoteConnectivitySettingsV1 {
                local_clients_enabled: false,
                updated_at_ms: vibex_core::unix_timestamp_ms(),
                ..RemoteConnectivitySettingsV1::default()
            };
            if let Some(persisted) = store.load_read_only()
                && persisted.desired_enabled
                && persisted.relay.desired_enabled
                && persisted.relay.origin.is_some()
            {
                settings.desired_enabled = true;
                settings.relay = persisted.relay;
            }
            RemoteConnectivityLoad {
                settings,
                recovered_corrupt_state: false,
                corrupt_backup_path: None,
            }
        } else {
            store.load_or_default(vibex_core::unix_timestamp_ms())?
        };
        let mut methods = BTreeMap::new();
        for method in RemoteConnectivityMethod::ALL {
            methods.insert(method, MethodRuntime::disabled());
        }
        let method_operations = RemoteConnectivityMethod::ALL
            .into_iter()
            .map(|method| (method, Mutex::new(())))
            .collect();
        let initial_error = loaded
            .recovered_corrupt_state
            .then_some("remote_connectivity_settings_invalid".to_string());
        Ok(Self {
            inner: Arc::new(ControllerInner {
                store,
                gateway,
                gateway_bind_addr,
                local_lan_port,
                relay,
                tailscale: adapters.tailscale,
                direct_probe: adapters.direct_probe,
                relay_probe: adapters.relay_probe,
                lan_probe: adapters.lan_probe,
                lan_advertiser: adapters.lan_advertiser,
                zero_config_lan_advertiser: adapters.zero_config_lan_advertiser,
                lifecycle_operation: RwLock::new(()),
                method_operations,
                pairing_operation: Mutex::new(()),
                gateway_operation: Mutex::new(()),
                state: Mutex::new(ControllerState {
                    settings: loaded.settings,
                    methods,
                    initial_error,
                }),
                home_owner_gateway_publisher: std::sync::Mutex::new(None),
            }),
        })
    }

    fn is_headless(&self) -> bool {
        self.inner.gateway.current_config().server_kind == vibex_core::RemoteServerKind::Headless
    }

    pub fn set_home_owner_gateway_publisher(&self, publisher: Option<HomeOwnerGatewayPublisher>) {
        let mut slot = self
            .inner
            .home_owner_gateway_publisher
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = publisher;
        drop(slot);
        self.publish_local_gateway_update();
    }

    pub fn current_local_gateway_record(&self) -> Option<HomeLocalGatewayRecord> {
        gateway_local_record(&self.inner.gateway)
    }

    pub(crate) fn publish_local_gateway_update(&self) {
        let publisher = self
            .inner
            .home_owner_gateway_publisher
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(publisher) = publisher {
            let record = self.current_local_gateway_record();
            publisher.update_local_gateway(record);
        }
    }

    pub fn store(&self) -> RemoteConnectivityStore {
        self.inner.store.clone()
    }

    pub fn gateway(&self) -> RemoteGateway {
        self.inner.gateway.clone()
    }

    pub fn relay(&self) -> RelayClientRuntime {
        self.inner.relay.clone()
    }

    /// The publishing methods behind pairing, on the wire vocabulary.
    ///
    /// One projection, two callers: the gateway source that serves a remote
    /// client and the in-process backend that serves a client in this process.
    /// Keeping it here is what stops the two from disagreeing about what "up"
    /// means for a route.
    pub async fn pairing_publications(&self) -> Vec<vibex_core::RemotePairingPublicationSummary> {
        self.snapshot()
            .await
            .methods
            .into_iter()
            .map(|method| vibex_core::RemotePairingPublicationSummary {
                method: match method.method {
                    RemoteConnectivityMethod::TailscaleServe => {
                        vibex_core::RemotePairingPublicationMethod::TailscaleServe
                    }
                    RemoteConnectivityMethod::Direct => {
                        vibex_core::RemotePairingPublicationMethod::Direct
                    }
                    RemoteConnectivityMethod::SelfHostedRelay => {
                        vibex_core::RemotePairingPublicationMethod::SelfHostedRelay
                    }
                },
                desired_enabled: method.desired_enabled,
                state: match method.state {
                    RemoteMethodState::Disabled => {
                        vibex_core::RemotePairingPublicationState::Disabled
                    }
                    RemoteMethodState::Checking => {
                        vibex_core::RemotePairingPublicationState::Checking
                    }
                    RemoteMethodState::ConfirmationNeeded => {
                        vibex_core::RemotePairingPublicationState::ConfirmationNeeded
                    }
                    RemoteMethodState::Enabling => {
                        vibex_core::RemotePairingPublicationState::Enabling
                    }
                    RemoteMethodState::Online => vibex_core::RemotePairingPublicationState::Online,
                    RemoteMethodState::Degraded => {
                        vibex_core::RemotePairingPublicationState::Degraded
                    }
                    RemoteMethodState::RepairRequired => {
                        vibex_core::RemotePairingPublicationState::RepairRequired
                    }
                    RemoteMethodState::Conflict => {
                        vibex_core::RemotePairingPublicationState::Conflict
                    }
                    RemoteMethodState::Stopping => {
                        vibex_core::RemotePairingPublicationState::Stopping
                    }
                    RemoteMethodState::Error => vibex_core::RemotePairingPublicationState::Error,
                },
                origin: method.origin,
                recovery_action: match method.recovery_action {
                    RemoteRecoveryAction::None => {
                        vibex_core::RemotePairingPublicationRecovery::None
                    }
                    RemoteRecoveryAction::Retry => {
                        vibex_core::RemotePairingPublicationRecovery::Retry
                    }
                    RemoteRecoveryAction::ConfirmPort => {
                        vibex_core::RemotePairingPublicationRecovery::ConfirmPort
                    }
                    RemoteRecoveryAction::RepairRoute => {
                        vibex_core::RemotePairingPublicationRecovery::RepairRoute
                    }
                    RemoteRecoveryAction::Configure => {
                        vibex_core::RemotePairingPublicationRecovery::Configure
                    }
                    RemoteRecoveryAction::ManualCommand => {
                        vibex_core::RemotePairingPublicationRecovery::ManualCommand
                    }
                    RemoteRecoveryAction::RePair => {
                        vibex_core::RemotePairingPublicationRecovery::RePair
                    }
                },
                error_code: method.error_code,
            })
            .collect()
    }

    pub async fn snapshot(&self) -> RemoteConnectivitySnapshot {
        let state = self.inner.state.lock().await.clone();
        let gateway_status = self.inner.gateway.status();
        let local_lan_info = self.inner.gateway.local_lan_gateway_info();
        let relay_status = self.inner.relay.get_status().await;
        let relay_quota_exhausted = relay_status.state == crate::RelayClientConnectionState::Error
            && relay_status.last_error_code.as_deref()
                == Some(RelayErrorCode::TrafficLimitExceeded.as_str());
        // The Relay blocked this network or its daily allowance is used up:
        // the client waits it out, and the method says why it is offline.
        let relay_refusal_code = relay_status_is_refusal(&relay_status)
            .then(|| relay_status.last_error_code.clone())
            .flatten();
        let gateway_config = self.inner.gateway.current_config();
        let is_headless = self.is_headless();
        let methods = RemoteConnectivityMethod::ALL
            .into_iter()
            .map(|method| {
                let runtime = state.methods.get(&method).expect("all methods initialized");
                let desired_enabled = desired_for(&state.settings, method);
                if is_headless && !desired_enabled && runtime.candidate.is_none() {
                    let external_candidate = match method {
                        RemoteConnectivityMethod::Direct => gateway_config
                            .pairing_routes
                            .direct_candidates
                            .iter()
                            .find(|c| c.transport == RemotePairingTransport::Direct),
                        RemoteConnectivityMethod::TailscaleServe => gateway_config
                            .pairing_routes
                            .direct_candidates
                            .iter()
                            .find(|c| c.transport == RemotePairingTransport::Tailnet),
                        RemoteConnectivityMethod::SelfHostedRelay => {
                            gateway_config.pairing_routes.relay_candidate.as_ref()
                        }
                    };
                    if let Some(candidate) = external_candidate {
                        return RemoteMethodSnapshot {
                            method,
                            desired_enabled: true,
                            state: RemoteMethodState::Online,
                            origin: Some(candidate.url.clone()),
                            https_port: None,
                            candidate_available: true,
                            last_validated_at_ms: None,
                            ownership: RemoteRouteOwnership::External,
                            error_code: None,
                            recovery_action: RemoteRecoveryAction::None,
                        };
                    }
                }
                let is_exhausted_relay = method == RemoteConnectivityMethod::SelfHostedRelay
                    && desired_enabled
                    && relay_quota_exhausted;
                RemoteMethodSnapshot {
                    method,
                    desired_enabled,
                    state: if is_exhausted_relay {
                        RemoteMethodState::Error
                    } else if state.initial_error.is_some() && desired_enabled {
                        RemoteMethodState::RepairRequired
                    } else {
                        runtime.state
                    },
                    origin: runtime.origin.clone(),
                    https_port: runtime.https_port,
                    candidate_available: if is_exhausted_relay {
                        false
                    } else {
                        runtime.candidate.is_some()
                    },
                    last_validated_at_ms: runtime.last_validated_at_ms,
                    ownership: runtime.ownership,
                    error_code: if is_exhausted_relay {
                        Some(RelayErrorCode::TrafficLimitExceeded.as_str().to_string())
                    } else if method == RemoteConnectivityMethod::SelfHostedRelay
                        && desired_enabled
                        && relay_refusal_code.is_some()
                    {
                        relay_refusal_code.clone()
                    } else {
                        runtime
                            .error_code
                            .clone()
                            .or_else(|| state.initial_error.clone())
                    },
                    recovery_action: if is_exhausted_relay {
                        RemoteRecoveryAction::None
                    } else {
                        runtime.recovery_action
                    },
                }
            })
            .collect::<Vec<_>>();
        let direct_route_count = methods
            .iter()
            .filter(|item| {
                item.candidate_available
                    && matches!(
                        item.method,
                        RemoteConnectivityMethod::Direct | RemoteConnectivityMethod::TailscaleServe
                    )
            })
            .count();
        let active_route = methods
            .iter()
            .find(|item| item.candidate_available)
            .map(|item| item.method);
        let local_gateway_addr = local_lan_info.as_ref().map(|info| info.bound_addr);
        // The same listener serves both audiences, but only a local-network
        // binding is remote reachability. Counting a loopback binding here would
        // report every desktop as remotely reachable the moment it starts.
        let local_network_listening =
            local_gateway_addr.is_some() && state.settings.local_network_enabled;
        let remote_gateway_addr = local_network_listening
            .then_some(local_gateway_addr)
            .flatten();
        RemoteConnectivitySnapshot {
            schema_version: REMOTE_CONNECTIVITY_SCHEMA_VERSION,
            desired_enabled: state.settings.desired_enabled,
            running: gateway_status.running
                || local_network_listening
                || relay_status.state == crate::RelayClientConnectionState::Connected,
            generation: state.settings.generation,
            methods,
            active_route,
            last_successful_pairing_entry: state.settings.last_successful_pairing_entry,
            direct_route_count,
            relay_connected: relay_status.state == crate::RelayClientConnectionState::Connected,
            gateway_running: gateway_status.running || local_network_listening,
            gateway_bound_addr: gateway_status.bound_addr.or(remote_gateway_addr),
            local_clients: LocalClientsSnapshot {
                enabled: state.settings.local_clients_enabled,
                listening: local_gateway_addr.is_some(),
                bound_addr: local_gateway_addr,
            },
        }
    }

    pub fn create_pairing_offer(
        &self,
        permission_level: RemoteDevicePermissionLevel,
        ttl_ms: u32,
    ) -> VibexResult<RemoteCreatePairingOfferResponse> {
        self.inner
            .gateway
            .create_pairing_offer(RemoteCreatePairingOfferRequest {
                permission_level,
                ttl_ms: Some(ttl_ms),
                direct_candidates: Vec::new(),
                relay_candidate: None,
            })
    }

    pub async fn start_lan_pairing_window(
        &self,
        permission_level: RemoteDevicePermissionLevel,
        ttl_ms: u32,
    ) -> VibexResult<RemoteLanPairingWindowSnapshot> {
        let _lifecycle = self.inner.lifecycle_operation.read().await;
        let _pairing = self.inner.pairing_operation.lock().await;
        let _direct = self
            .method_operation(RemoteConnectivityMethod::Direct)
            .await;
        let direct_origin = {
            let state = self.inner.state.lock().await;
            state
                .methods
                .get(&RemoteConnectivityMethod::Direct)
                .filter(|runtime| runtime.state == RemoteMethodState::Online)
                .and_then(|runtime| runtime.candidate.as_ref())
                .filter(|candidate| candidate.transport == RemotePairingTransport::Direct)
                .map(|candidate| candidate.url.clone())
                .ok_or_else(|| {
                    VibexError::capability(
                        "remote_lan_direct_unavailable",
                        "LAN pairing requires a validated Direct HTTPS route",
                    )
                })?
        };
        let info = self
            .inner
            .lan_probe
            .probe(&direct_origin, direct_probe_proxy_policy(&direct_origin))
            .await
            .map_err(|error| {
                if error.code == "remote_lan_tls_incompatible" {
                    error
                } else {
                    VibexError::process(
                        "remote_lan_tls_incompatible",
                        "the Direct origin failed the mobile-compatible TLS and protocol probe",
                    )
                    .with_diagnostic("causeCode", error.code)
                }
            })?;
        self.validate_direct_info(&info)?;

        let _gateway = self.inner.gateway_operation.lock().await;
        let snapshot = self.inner.gateway.start_lan_pairing_window(
            permission_level,
            ttl_ms,
            &direct_origin,
        )?;
        if let Err(error) = self.inner.lan_advertiser.start(&snapshot.advertisement) {
            let _ = self.inner.gateway.cancel_lan_pairing_window();
            return Err(error);
        }
        Ok(snapshot)
    }

    pub fn lan_pairing_window_status(&self) -> VibexResult<RemoteLanPairingWindowSnapshot> {
        match self.inner.gateway.lan_pairing_window_status() {
            Ok(snapshot) => Ok(snapshot),
            Err(error) => {
                let _ = self.inner.lan_advertiser.stop();
                Err(error)
            }
        }
    }

    pub fn approve_lan_pairing_request(
        &self,
        request_id: &RequestId,
    ) -> VibexResult<RemoteLanPairingWindowSnapshot> {
        self.inner.gateway.approve_lan_pairing_request(request_id)
    }

    pub fn reject_lan_pairing_request(
        &self,
        request_id: &RequestId,
    ) -> VibexResult<RemoteLanPairingWindowSnapshot> {
        self.inner.gateway.reject_lan_pairing_request(request_id)
    }

    pub fn cancel_lan_pairing_window(&self) -> VibexResult<()> {
        let advertiser = self.inner.lan_advertiser.stop();
        let gateway = self.inner.gateway.cancel_lan_pairing_window();
        advertiser.and(gateway)
    }

    pub async fn start_zero_config_lan_pairing(
        &self,
        permission_level: RemoteDevicePermissionLevel,
        ttl_ms: u32,
    ) -> VibexResult<RemoteLanPairingWindowSnapshot> {
        let _lifecycle = self.inner.lifecycle_operation.read().await;
        let _pairing = self.inner.pairing_operation.lock().await;
        let _gateway = self.inner.gateway_operation.lock().await;
        let was_local_network_enabled =
            self.inner.state.lock().await.settings.local_network_enabled;
        self.inner
            .gateway
            .start_local_lan_gateway(self.inner.local_lan_port)
            .await?;
        self.publish_local_gateway_update();
        let snapshot = match self
            .inner
            .gateway
            .start_zero_config_lan_pairing(permission_level, ttl_ms)
            .await
        {
            Ok(snapshot) => snapshot,
            Err(error) => {
                if !was_local_network_enabled {
                    // The bind was just widened for a window that never opened.
                    // Narrowing it back keeps serving the clients on this
                    // machine instead of closing their door as collateral.
                    let _ = self.sync_local_client_listener().await;
                }
                return Err(error);
            }
        };
        let local_port = self
            .inner
            .gateway
            .zero_config_lan_pairing_listener_addr()
            .map(|address| address.port())
            .ok_or_else(|| {
                VibexError::process(
                    "remote_zero_config_pairing_listener_unavailable",
                    "zero-config LAN pairing listener is unavailable",
                )
            })?;
        let advertisement = RemoteZeroConfigLanPairingAdvertisement {
            advertisement_id: snapshot.advertisement.advertisement_id.clone(),
            service_instance: snapshot.advertisement.service_instance.clone(),
            display_name: snapshot.advertisement.display_name.clone(),
            server_id: snapshot.discovery.server_id.clone(),
            server_identity_public_key: snapshot.discovery.server_identity_public_key.clone(),
            local_port,
            protocol_min: snapshot.advertisement.protocol_min,
            protocol_max: snapshot.advertisement.protocol_max,
        };
        if let Err(error) = self.inner.zero_config_lan_advertiser.start(&advertisement) {
            let _ = self.inner.gateway.cancel_zero_config_lan_pairing().await;
            if !was_local_network_enabled {
                let _ = self.sync_local_client_listener().await;
            }
            return Err(error);
        }
        if !was_local_network_enabled {
            let persist_result = {
                let mut state = self.inner.state.lock().await;
                let mut settings = state.settings.clone();
                settings.local_network_enabled = true;
                settings.desired_enabled = true;
                settings.generation = settings.generation.saturating_add(1);
                settings.updated_at_ms = unix_timestamp_ms();
                persist_state(&self.inner.store, &settings).map(|()| {
                    state.settings = settings;
                })
            };
            if let Err(error) = persist_result {
                let _ = self.inner.zero_config_lan_advertiser.stop();
                let _ = self.inner.gateway.cancel_zero_config_lan_pairing().await;
                // The setting was never persisted, so the listener goes back to
                // the audience the stored settings still describe.
                let _ = self.sync_local_client_listener().await;
                return Err(error);
            }
        }
        let controller = self.clone();
        let window_id = snapshot.discovery.window_id.clone();
        let expires_at_ms = snapshot.discovery.expires_at_ms;
        tokio::spawn(async move {
            let delay_ms = expires_at_ms.saturating_sub(unix_timestamp_ms()).max(0) as u64;
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            match controller.zero_config_lan_pairing_window_status() {
                Ok(current) if current.discovery.window_id == window_id => {
                    let _ = controller.cancel_zero_config_lan_pairing().await;
                }
                Ok(_) => {}
                Err(_) => {
                    let _ = controller.cancel_zero_config_lan_pairing().await;
                }
            }
        });
        Ok(snapshot)
    }

    pub fn zero_config_lan_pairing_window_status(
        &self,
    ) -> VibexResult<RemoteLanPairingWindowSnapshot> {
        match self.inner.gateway.zero_config_lan_pairing_window_status() {
            Ok(snapshot) => Ok(snapshot),
            Err(error) => {
                let _ = self.inner.zero_config_lan_advertiser.stop();
                Err(error)
            }
        }
    }

    pub fn approve_zero_config_lan_pairing_request(
        &self,
        request_id: &RequestId,
    ) -> VibexResult<RemoteLanPairingWindowSnapshot> {
        self.inner
            .gateway
            .approve_zero_config_lan_pairing_request(request_id)
    }

    pub fn reject_zero_config_lan_pairing_request(
        &self,
        request_id: &RequestId,
    ) -> VibexResult<RemoteLanPairingWindowSnapshot> {
        self.inner
            .gateway
            .reject_zero_config_lan_pairing_request(request_id)
    }

    pub async fn cancel_zero_config_lan_pairing(&self) -> VibexResult<()> {
        let _lifecycle = self.inner.lifecycle_operation.read().await;
        let _pairing = self.inner.pairing_operation.lock().await;
        let _gateway = self.inner.gateway_operation.lock().await;
        let advertiser = self.inner.zero_config_lan_advertiser.stop();
        let gateway = self.inner.gateway.cancel_zero_config_lan_pairing().await;
        advertiser.and(gateway)
    }

    /// The zero-config window, when one is up.
    ///
    /// A window that has expired, been claimed, or never existed is the same
    /// answer as no window at all, which is what the coordinator's own error
    /// says.
    fn zero_config_window(&self) -> VibexResult<Option<RemoteLanPairingWindowSnapshot>> {
        match self.zero_config_lan_pairing_window_status() {
            Ok(window) => Ok(Some(window)),
            Err(error) if error.code == "remote_lan_pairing_window_unavailable" => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The LAN window this runtime is advertising, whichever bootstrap opened it.
    ///
    /// There are two bootstraps and one window: the legacy one is advertised
    /// over a published Direct route, and the zero-config one brings its own
    /// listener. A client opens one at a time and asks about "the window", so
    /// this is the answer it gets — the zero-config window first, because a
    /// client that opened one could not have used the other path.
    ///
    /// Both the gateway source that serves a paired client and the in-process
    /// backend that serves a client in this process answer through here, so the
    /// two cannot disagree about which window is up.
    pub fn active_lan_pairing_window(&self) -> VibexResult<Option<RemoteLanPairingWindowSnapshot>> {
        if let Some(window) = self.zero_config_window()? {
            return Ok(Some(window));
        }
        match self.lan_pairing_window_status() {
            Ok(window) => Ok(Some(window)),
            // A window that expired or was claimed is the same answer as one
            // that was never opened: this runtime is not looking.
            Err(error) if error.code == "remote_lan_pairing_window_unavailable" => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Settles a request against the window that took it.
    pub fn decide_active_lan_pairing(
        &self,
        request_id: &RequestId,
        approve: bool,
    ) -> VibexResult<RemoteLanPairingWindowSnapshot> {
        // Only one window is open, and the request belongs to it: settling the
        // request against the other one would answer something the reader never
        // saw.
        if self.zero_config_window()?.is_some() {
            return if approve {
                self.approve_zero_config_lan_pairing_request(request_id)
            } else {
                self.reject_zero_config_lan_pairing_request(request_id)
            };
        }
        if approve {
            self.approve_lan_pairing_request(request_id)
        } else {
            self.reject_lan_pairing_request(request_id)
        }
    }

    /// Takes down whichever window is up.
    pub async fn cancel_active_lan_pairing(&self) -> VibexResult<()> {
        if self.zero_config_window()?.is_some() {
            return self.cancel_zero_config_lan_pairing().await;
        }
        self.cancel_lan_pairing_window()
    }

    pub fn pairing_offer_status(
        &self,
        offer_id: &RequestId,
    ) -> VibexResult<RemotePairingOfferSummary> {
        self.inner.gateway.pairing_offer_status(offer_id)
    }

    pub fn cancel_pairing_offer(
        &self,
        offer_id: RequestId,
    ) -> VibexResult<RemotePairingOfferSummary> {
        self.inner
            .gateway
            .cancel_pairing_offer(RemoteCancelPairingOfferRequest { offer_id })
    }

    pub async fn record_claimed_pairing_entry(
        &self,
        offer_id: &RequestId,
        method: RemoteConnectivityMethod,
    ) -> VibexResult<RemoteConnectivitySnapshot> {
        let summary = self.inner.gateway.pairing_offer_status(offer_id)?;
        if summary.claimed_device_id.is_none() {
            return Err(VibexError::conflict(
                "remote_pairing_offer_not_claimed",
                "pairing entry preference requires a claimed offer",
            ));
        }
        let was_offered = match method {
            RemoteConnectivityMethod::TailscaleServe => summary
                .direct_candidates
                .iter()
                .any(|candidate| candidate.transport == RemotePairingTransport::Tailnet),
            RemoteConnectivityMethod::Direct => summary
                .direct_candidates
                .iter()
                .any(|candidate| candidate.transport == RemotePairingTransport::Direct),
            RemoteConnectivityMethod::SelfHostedRelay => summary.relay_candidate.is_some(),
        };
        if !was_offered {
            return Err(VibexError::validation(
                "remote_pairing_entry_not_offered",
                "selected pairing entry was not part of the claimed offer",
            ));
        }

        let _lifecycle = self.inner.lifecycle_operation.read().await;
        let _pairing = self.inner.pairing_operation.lock().await;
        let mut state = self.inner.state.lock().await;
        if state.settings.last_successful_pairing_entry != Some(method) {
            state.settings.last_successful_pairing_entry = Some(method);
            state.settings.generation = state.settings.generation.saturating_add(1);
            state.settings.updated_at_ms = vibex_core::unix_timestamp_ms();
            persist_state(&self.inner.store, &state.settings)?;
        }
        drop(state);
        Ok(self.snapshot().await)
    }

    pub async fn reconcile_on_startup(&self) -> VibexResult<RemoteConnectivitySnapshot> {
        let _lifecycle = self.inner.lifecycle_operation.write().await;
        if self.is_headless() {
            // Headless runtimes (`vibex-server`) own their listener, bind
            // address (`VIBEX_BIND_ADDR`), TLS policy, and pairing routes
            // (`VIBEX_PUBLIC_HOST`) directly through `RemoteGatewayConfig`.
            // Do not bind the desktop local-client/LAN port or let an adopted
            // desktop `remote-access.json` reconfigure or stop the headless
            // gateway. When Relay is explicitly enabled in persisted settings,
            // bring the Relay client online and merge its route without
            // disturbing the headless listener or configured direct routes.
            let mut state = self.inner.state.lock().await;
            for runtime in state.methods.values_mut() {
                *runtime = MethodRuntime::disabled();
            }
            let configured = self.inner.gateway.configured_pairing_routes();
            self.inner.gateway.set_pairing_routes(configured)?;
            let relay_settings = (state.settings.desired_enabled
                && state.settings.relay.desired_enabled
                && state.settings.relay.origin.is_some())
            .then(|| state.settings.relay.clone());
            if relay_settings.is_some() {
                let runtime = state
                    .methods
                    .get_mut(&RemoteConnectivityMethod::SelfHostedRelay)
                    .expect("all methods initialized");
                runtime.state = RemoteMethodState::Checking;
                runtime.error_code = None;
                runtime.recovery_action = RemoteRecoveryAction::Retry;
            }
            drop(state);
            if let Some(relay_settings) = relay_settings {
                self.reconcile_relay(relay_settings).await;
                self.apply_routes().await?;
            }
            return Ok(self.snapshot().await);
        }
        // Reconciled before the master switch is consulted: same-machine client
        // access is not remote reachability, and a desktop with every remote
        // method switched off still has to serve the TUI on this machine. That
        // is the whole point of the setting, so it cannot live behind the
        // `desired_enabled` early return below.
        self.sync_local_client_listener().await?;
        let mut state = self.inner.state.lock().await;
        if !state.settings.desired_enabled {
            for runtime in state.methods.values_mut() {
                *runtime = MethodRuntime::disabled();
            }
            // Restore the routes the gateway was configured with rather than an
            // empty default: a deployment may preconfigure pairing routes on
            // the gateway with no desktop connectivity method switched on.
            let configured = self.inner.gateway.configured_pairing_routes();
            self.inner.gateway.set_pairing_routes(configured)?;
            drop(state);
            return Ok(self.snapshot().await);
        }

        for method in RemoteConnectivityMethod::ALL {
            if !desired_for(&state.settings, method) {
                continue;
            }
            let runtime = state
                .methods
                .get_mut(&method)
                .expect("all methods initialized");
            runtime.state = RemoteMethodState::Checking;
            runtime.error_code = None;
            runtime.recovery_action = RemoteRecoveryAction::Retry;
        }

        let tailscale_settings = state.settings.tailscale.clone();
        let direct_settings = state.settings.direct.clone();
        let relay_settings = state.settings.relay.clone();
        let local_network_enabled = state.settings.local_network_enabled;
        drop(state);

        if local_network_enabled {
            self.inner
                .gateway
                .start_local_lan_gateway(self.inner.local_lan_port)
                .await?;
            self.publish_local_gateway_update();
        }
        if tailscale_settings.desired_enabled {
            self.reconcile_tailscale(tailscale_settings).await;
        }
        if direct_settings.desired_enabled {
            self.reconcile_direct(direct_settings).await;
        }
        if relay_settings.desired_enabled {
            self.reconcile_relay(relay_settings).await;
        }
        self.apply_routes().await?;
        Ok(self.snapshot().await)
    }

    pub async fn enable_direct(
        &self,
        origin: impl AsRef<str>,
    ) -> VibexResult<RemoteConnectivitySnapshot> {
        let origin = origin.as_ref().to_string();
        let _lifecycle = self.inner.lifecycle_operation.read().await;
        let _method = self
            .method_operation(RemoteConnectivityMethod::Direct)
            .await;
        self.enable_direct_inner(&origin).await
    }

    async fn enable_direct_inner(&self, origin: &str) -> VibexResult<RemoteConnectivitySnapshot> {
        let origin = normalize_https_origin(origin)?;
        {
            let mut state = self.inner.state.lock().await;
            state.settings.desired_enabled = true;
            state.settings.direct.desired_enabled = true;
            state.settings.direct.origin = Some(origin.clone());
            bump_transition(
                &mut state.settings,
                RemoteConnectivityMethod::Direct,
                RemoteTransitionKind::Enabling,
            );
            persist_state(&self.inner.store, &state.settings)?;
            state
                .methods
                .get_mut(&RemoteConnectivityMethod::Direct)
                .unwrap()
                .state = RemoteMethodState::Enabling;
        }
        self.prepare_gateway_for_origin(&origin).await?;
        let result = self
            .inner
            .direct_probe
            .probe(&origin, direct_probe_proxy_policy(&origin))
            .await
            .and_then(|info| self.validate_direct_info(&info));
        match result {
            Ok(()) => {
                let persisted = {
                    let mut state = self.inner.state.lock().await;
                    let runtime = state
                        .methods
                        .get_mut(&RemoteConnectivityMethod::Direct)
                        .unwrap();
                    runtime.state = RemoteMethodState::Online;
                    runtime.origin = Some(origin.clone());
                    runtime.candidate = Some(RemotePairingCandidate {
                        transport: RemotePairingTransport::Direct,
                        url: origin,
                        relay_room_id: None,
                        relay_pc_peer_id: None,
                        relay_pc_public_key: None,
                    });
                    runtime.last_validated_at_ms = Some(vibex_core::unix_timestamp_ms());
                    runtime.error_code = None;
                    runtime.recovery_action = RemoteRecoveryAction::None;
                    state.settings.direct.transition = None;
                    state.initial_error = None;
                    persist_reconciled_state(
                        &self.inner.store,
                        &mut state,
                        RemoteConnectivityMethod::Direct,
                    )
                };
                if let Err(error) = persisted {
                    self.apply_routes().await?;
                    return Err(error);
                }
            }
            Err(error) => {
                self.record_method_error(
                    RemoteConnectivityMethod::Direct,
                    &error,
                    RemoteRecoveryAction::RepairRoute,
                )
                .await;
                self.apply_routes().await?;
                return Err(error);
            }
        }
        self.apply_routes().await?;
        Ok(self.snapshot().await)
    }

    pub async fn probe_relay_info(&self, origin: &str) -> VibexResult<RelayPublicationInfo> {
        let normalized = normalize_https_origin(origin)?;
        let info = self.inner.relay_probe.probe(&normalized).await?;
        let matches_active_relay = {
            let state = self.inner.state.lock().await;
            state.settings.relay.desired_enabled
                && (state.settings.relay.origin.as_deref() == Some(normalized.as_str())
                    || state
                        .methods
                        .get(&RemoteConnectivityMethod::SelfHostedRelay)
                        .and_then(|runtime| runtime.origin.as_deref())
                        == Some(normalized.as_str()))
        };
        if matches_active_relay {
            self.inner
                .gateway
                .set_relay_server_live_preview(info.features.phone_live_preview);
        }
        if info.traffic_quota.exceeded && matches_active_relay {
            let error = VibexError::process(
                RelayErrorCode::TrafficLimitExceeded.as_str(),
                "the Relay traffic limit has been reached",
            );
            self.record_method_error(
                RemoteConnectivityMethod::SelfHostedRelay,
                &error,
                RemoteRecoveryAction::None,
            )
            .await;
            let _ = self.inner.relay.stop().await;
            let _ = self.apply_routes().await;
        }
        Ok(info)
    }

    pub async fn enable_relay(
        &self,
        origin: impl AsRef<str>,
    ) -> VibexResult<RemoteConnectivitySnapshot> {
        let origin = origin.as_ref().to_string();
        let _lifecycle = self.inner.lifecycle_operation.read().await;
        let _method = self
            .method_operation(RemoteConnectivityMethod::SelfHostedRelay)
            .await;
        self.enable_relay_inner(&origin).await
    }

    async fn enable_relay_inner(&self, origin: &str) -> VibexResult<RemoteConnectivitySnapshot> {
        let origin = normalize_https_origin(origin)?;
        {
            let mut state = self.inner.state.lock().await;
            state.settings.desired_enabled = true;
            state.settings.relay.desired_enabled = true;
            state.settings.relay.origin = Some(origin.clone());
            bump_transition(
                &mut state.settings,
                RemoteConnectivityMethod::SelfHostedRelay,
                RemoteTransitionKind::Enabling,
            );
            persist_state(&self.inner.store, &state.settings)?;
            state
                .methods
                .get_mut(&RemoteConnectivityMethod::SelfHostedRelay)
                .unwrap()
                .state = RemoteMethodState::Enabling;
        }
        let publication = self.inner.relay_probe.probe(&origin).await;
        let publication_info = match publication.and_then(|info| {
            validate_relay_transport_capabilities(&info)?;
            Ok(info)
        }) {
            Ok(info) => info,
            Err(error) => {
                let recovery = if error.code == RelayErrorCode::TrafficLimitExceeded.as_str() {
                    RemoteRecoveryAction::None
                } else {
                    RemoteRecoveryAction::RepairRoute
                };
                self.record_method_error(
                    RemoteConnectivityMethod::SelfHostedRelay,
                    &error,
                    recovery,
                )
                .await;
                let _ = self.apply_routes().await;
                return Err(error);
            }
        };
        self.inner
            .gateway
            .set_relay_server_live_preview(publication_info.features.phone_live_preview);
        let relay_settings = self.inner.state.lock().await.settings.relay.clone();
        if let Err(error) = self
            .inner
            .relay
            .update_settings(RelayClientSettingsUpdate {
                enabled: Some(true),
                relay_url: Some(Some(origin.clone())),
                room_id: Some(relay_settings.room_id.clone()),
                pc_peer_id: Some(relay_settings.pc_peer_id.clone()),
                ..RelayClientSettingsUpdate::default()
            })
            .await
        {
            self.record_method_error(
                RemoteConnectivityMethod::SelfHostedRelay,
                &error,
                RemoteRecoveryAction::RepairRoute,
            )
            .await;
            return Err(error);
        }
        if let Err(error) = self.inner.relay.reconnect_now().await {
            self.record_method_error(
                RemoteConnectivityMethod::SelfHostedRelay,
                &error,
                RemoteRecoveryAction::Retry,
            )
            .await;
            return Err(error);
        }
        let status = match self.wait_for_relay_connected().await {
            Ok(status) => status,
            Err(error) => {
                let recovery = if error.code == RelayErrorCode::TrafficLimitExceeded.as_str() {
                    RemoteRecoveryAction::None
                } else {
                    RemoteRecoveryAction::Retry
                };
                self.record_method_error(
                    RemoteConnectivityMethod::SelfHostedRelay,
                    &error,
                    recovery,
                )
                .await;
                let _ = self.apply_routes().await;
                return Err(error);
            }
        };
        let persisted = {
            let mut state = self.inner.state.lock().await;
            let settings = state.settings.relay.clone();
            let runtime = state
                .methods
                .get_mut(&RemoteConnectivityMethod::SelfHostedRelay)
                .unwrap();
            runtime.state = RemoteMethodState::Online;
            runtime.origin = Some(origin.clone());
            runtime.candidate = Some(RemotePairingCandidate {
                transport: RemotePairingTransport::SelfHostedRelay,
                url: origin,
                relay_room_id: Some(settings.room_id),
                relay_pc_peer_id: Some(settings.pc_peer_id),
                relay_pc_public_key: Some(status.pc_public_key),
            });
            runtime.error_code = None;
            runtime.recovery_action = RemoteRecoveryAction::None;
            runtime.last_validated_at_ms = Some(vibex_core::unix_timestamp_ms());
            state.settings.relay.transition = None;
            state.initial_error = None;
            persist_reconciled_state(
                &self.inner.store,
                &mut state,
                RemoteConnectivityMethod::SelfHostedRelay,
            )
        };
        if let Err(error) = persisted {
            self.apply_routes().await?;
            return Err(error);
        }
        self.apply_routes().await?;
        Ok(self.snapshot().await)
    }

    pub async fn enable_tailscale(
        &self,
        confirmed_port: Option<u16>,
    ) -> VibexResult<RemoteConnectivitySnapshot> {
        let _lifecycle = self.inner.lifecycle_operation.read().await;
        let _method = self
            .method_operation(RemoteConnectivityMethod::TailscaleServe)
            .await;
        self.enable_tailscale_inner(confirmed_port).await
    }

    async fn enable_tailscale_inner(
        &self,
        confirmed_port: Option<u16>,
    ) -> VibexResult<RemoteConnectivitySnapshot> {
        {
            let mut state = self.inner.state.lock().await;
            state.settings.desired_enabled = true;
            state.settings.tailscale.desired_enabled = true;
            bump_transition(
                &mut state.settings,
                RemoteConnectivityMethod::TailscaleServe,
                RemoteTransitionKind::Enabling,
            );
            persist_state(&self.inner.store, &state.settings)?;
            state
                .methods
                .get_mut(&RemoteConnectivityMethod::TailscaleServe)
                .unwrap()
                .state = RemoteMethodState::Checking;
        }
        let inspection = match self.inner.tailscale.inspect().await {
            Ok(inspection) => inspection,
            Err(error) => {
                self.record_method_error(
                    RemoteConnectivityMethod::TailscaleServe,
                    &error,
                    RemoteRecoveryAction::Retry,
                )
                .await;
                return Err(error);
            }
        };
        let (recorded_origin, recorded_port, recorded_ownership) = {
            let state = self.inner.state.lock().await;
            (
                state.settings.tailscale.origin.clone(),
                state.settings.tailscale.https_port,
                state.settings.tailscale.ownership,
            )
        };
        let exact = recorded_port
            .and_then(|port| {
                inspection
                    .routes
                    .iter()
                    .find(|route| {
                        route.https_port == port
                            && route.path == "/"
                            && route.target == DIRECT_LOOPBACK_TARGET
                    })
                    .cloned()
            })
            .or_else(|| {
                inspection
                    .routes
                    .iter()
                    .find(|route| route.path == "/" && route.target == DIRECT_LOOPBACK_TARGET)
                    .cloned()
            });
        let (origin, port, existing_route) = if let Some(route) = exact {
            let origin = match normalize_https_origin(&route.origin) {
                Ok(origin) => origin,
                Err(error) => {
                    self.record_method_error(
                        RemoteConnectivityMethod::TailscaleServe,
                        &error,
                        RemoteRecoveryAction::RepairRoute,
                    )
                    .await;
                    return Err(error);
                }
            };
            (origin, route.https_port, Some(route))
        } else {
            let port = if !inspection
                .routes
                .iter()
                .any(|route| route.https_port == TAILSCALE_DEFAULT_PORT)
            {
                TAILSCALE_DEFAULT_PORT
            } else {
                let Some(proposal) = first_free_port(&inspection, &TAILSCALE_FALLBACK_PORTS) else {
                    let error = VibexError::conflict(
                        "tailscale_https_port_exhausted",
                        "no supported Tailscale HTTPS port is available",
                    );
                    self.record_method_error(
                        RemoteConnectivityMethod::TailscaleServe,
                        &error,
                        RemoteRecoveryAction::ManualCommand,
                    )
                    .await;
                    return Err(error);
                };
                if confirmed_port != Some(proposal)
                    || recorded_port != Some(proposal)
                    || !TAILSCALE_FALLBACK_PORTS.contains(&proposal)
                {
                    let proposed_origin = normalize_https_origin(&tailscale_origin(
                        inspection.dns_name.as_deref(),
                        proposal,
                    ))
                    .ok();
                    return self.confirmation_needed(proposal, proposed_origin).await;
                }
                proposal
            };
            let origin = match normalize_https_origin(&tailscale_origin(
                inspection.dns_name.as_deref(),
                port,
            )) {
                Ok(origin) => origin,
                Err(_) => {
                    let error = VibexError::process(
                        "tailscale_dns_unavailable",
                        "Tailscale did not report a usable MagicDNS name",
                    );
                    self.record_method_error(
                        RemoteConnectivityMethod::TailscaleServe,
                        &error,
                        RemoteRecoveryAction::Retry,
                    )
                    .await;
                    return Err(error);
                }
            };
            (origin, port, None)
        };
        if let Err(error) = self.prepare_gateway_for_origin(&origin).await {
            self.record_method_error(
                RemoteConnectivityMethod::TailscaleServe,
                &error,
                RemoteRecoveryAction::RepairRoute,
            )
            .await;
            self.apply_routes().await?;
            return Err(error);
        }
        let (route, ownership, created) = if let Some(route) = existing_route {
            let ownership = if recorded_ownership == RemoteRouteOwnership::DesktopCreated
                && recorded_port == Some(route.https_port)
                && recorded_origin.as_deref() == Some(route.origin.as_str())
            {
                RemoteRouteOwnership::DesktopCreated
            } else {
                RemoteRouteOwnership::External
            };
            (route, ownership, false)
        } else {
            let route = match self
                .inner
                .tailscale
                .create(port, DIRECT_LOOPBACK_TARGET)
                .await
            {
                Ok(route) => route,
                Err(error) => {
                    self.record_method_error(
                        RemoteConnectivityMethod::TailscaleServe,
                        &error,
                        RemoteRecoveryAction::Retry,
                    )
                    .await;
                    self.apply_routes().await?;
                    return Err(error);
                }
            };
            (route, RemoteRouteOwnership::DesktopCreated, true)
        };
        let publication = self
            .inner
            .direct_probe
            .probe(&origin, DirectProbeProxyPolicy::Bypass)
            .await
            .and_then(|info| self.validate_direct_info(&info));
        if let Err(error) = publication {
            if created {
                let mut owned = route.clone();
                owned.ownership = RemoteRouteOwnership::DesktopCreated;
                let _ = self.inner.tailscale.remove_owned(&owned).await;
            }
            self.record_method_error(
                RemoteConnectivityMethod::TailscaleServe,
                &error,
                RemoteRecoveryAction::RepairRoute,
            )
            .await;
            self.apply_routes().await?;
            return Err(error);
        }
        let persisted = {
            let mut state = self.inner.state.lock().await;
            state.settings.tailscale.origin = Some(origin.clone());
            state.settings.tailscale.https_port = Some(route.https_port);
            state.settings.tailscale.ownership = ownership;
            state.settings.tailscale.transition = None;
            let ownership = state.settings.tailscale.ownership;
            let runtime = state
                .methods
                .get_mut(&RemoteConnectivityMethod::TailscaleServe)
                .unwrap();
            runtime.state = RemoteMethodState::Online;
            runtime.origin = Some(origin.clone());
            runtime.https_port = Some(route.https_port);
            runtime.ownership = ownership;
            runtime.candidate = Some(RemotePairingCandidate {
                transport: RemotePairingTransport::Tailnet,
                url: origin,
                relay_room_id: None,
                relay_pc_peer_id: None,
                relay_pc_public_key: None,
            });
            runtime.last_validated_at_ms = Some(vibex_core::unix_timestamp_ms());
            runtime.error_code = None;
            runtime.recovery_action = RemoteRecoveryAction::None;
            state.initial_error = None;
            persist_reconciled_state(
                &self.inner.store,
                &mut state,
                RemoteConnectivityMethod::TailscaleServe,
            )
        };
        if let Err(error) = persisted {
            self.apply_routes().await?;
            return Err(error);
        }
        self.apply_routes().await?;
        Ok(self.snapshot().await)
    }

    pub async fn disable_method(
        &self,
        method: RemoteConnectivityMethod,
    ) -> VibexResult<RemoteConnectivitySnapshot> {
        let _lifecycle = self.inner.lifecycle_operation.read().await;
        let _method = self.method_operation(method).await;
        self.disable_method_inner(method).await
    }

    pub async fn repair_method(
        &self,
        method: RemoteConnectivityMethod,
    ) -> VibexResult<RemoteConnectivitySnapshot> {
        let _lifecycle = self.inner.lifecycle_operation.read().await;
        let _method = self.method_operation(method).await;
        let settings = self.inner.state.lock().await.settings.clone();
        if !desired_for(&settings, method) {
            return self.disable_method_inner(method).await;
        }
        match method {
            RemoteConnectivityMethod::TailscaleServe => self.enable_tailscale_inner(None).await,
            RemoteConnectivityMethod::Direct => {
                let origin = settings.direct.origin.ok_or_else(|| {
                    VibexError::validation(
                        "remote_direct_origin_missing",
                        "Direct origin is missing",
                    )
                })?;
                self.enable_direct_inner(&origin).await
            }
            RemoteConnectivityMethod::SelfHostedRelay => {
                let origin = settings.relay.origin.ok_or_else(|| {
                    VibexError::validation("relay_origin_missing", "Relay origin is missing")
                })?;
                self.enable_relay_inner(&origin).await
            }
        }
    }

    async fn disable_method_inner(
        &self,
        method: RemoteConnectivityMethod,
    ) -> VibexResult<RemoteConnectivitySnapshot> {
        let (owned_route, settings) = {
            let mut state = self.inner.state.lock().await;
            let owned_route = if method == RemoteConnectivityMethod::TailscaleServe
                && state.settings.tailscale.ownership == RemoteRouteOwnership::DesktopCreated
            {
                state
                    .settings
                    .tailscale
                    .origin
                    .clone()
                    .zip(state.settings.tailscale.https_port)
            } else {
                None
            };
            set_desired(&mut state.settings, method, false);
            bump_transition(&mut state.settings, method, RemoteTransitionKind::Disabling);
            if let Some(runtime) = state.methods.get_mut(&method) {
                runtime.state = RemoteMethodState::Stopping;
                runtime.candidate = None;
            }
            persist_state(&self.inner.store, &state.settings)?;
            (owned_route, state.settings.clone())
        };
        self.apply_routes().await?;
        if method == RemoteConnectivityMethod::SelfHostedRelay {
            if let Err(error) = self
                .inner
                .relay
                .update_settings(RelayClientSettingsUpdate {
                    enabled: Some(false),
                    ..RelayClientSettingsUpdate::default()
                })
                .await
            {
                self.record_method_error(method, &error, RemoteRecoveryAction::Retry)
                    .await;
                return Err(error);
            }
            if let Err(error) = self.inner.relay.stop().await {
                self.record_method_error(method, &error, RemoteRecoveryAction::Retry)
                    .await;
                return Err(error);
            }
            self.inner.gateway.set_relay_server_live_preview(true);
        }
        if method == RemoteConnectivityMethod::TailscaleServe
            && settings.tailscale.ownership == RemoteRouteOwnership::DesktopCreated
            && let Some((origin, port)) = owned_route.clone()
        {
            let route = TailscaleRoute {
                origin,
                https_port: port,
                path: "/".to_string(),
                target: DIRECT_LOOPBACK_TARGET.to_string(),
                ownership: RemoteRouteOwnership::DesktopCreated,
            };
            if let Err(error) = self.inner.tailscale.remove_owned(&route).await {
                self.record_method_error(method, &error, RemoteRecoveryAction::RepairRoute)
                    .await;
                return Err(error);
            }
        }
        {
            let mut state = self.inner.state.lock().await;
            let runtime = state.methods.get_mut(&method).unwrap();
            *runtime = MethodRuntime::disabled();
            match method {
                RemoteConnectivityMethod::TailscaleServe => {
                    state.settings.tailscale.transition = None;
                    if owned_route.is_some() {
                        state.settings.tailscale.origin = None;
                        state.settings.tailscale.https_port = None;
                        state.settings.tailscale.ownership = RemoteRouteOwnership::None;
                    }
                }
                RemoteConnectivityMethod::Direct => state.settings.direct.transition = None,
                RemoteConnectivityMethod::SelfHostedRelay => state.settings.relay.transition = None,
            }
            persist_state(&self.inner.store, &state.settings)?;
        }
        self.apply_routes().await?;
        Ok(self.snapshot().await)
    }

    pub async fn disable_all(&self) -> VibexResult<RemoteConnectivitySnapshot> {
        let _lifecycle = self.inner.lifecycle_operation.write().await;
        for method in RemoteConnectivityMethod::ALL {
            if desired_for(&self.inner.state.lock().await.settings, method) {
                self.disable_method_inner(method).await?;
            }
        }
        {
            let mut state = self.inner.state.lock().await;
            let mut settings = state.settings.clone();
            settings.local_network_enabled = false;
            settings.desired_enabled = false;
            settings.generation = settings.generation.saturating_add(1);
            settings.updated_at_ms = unix_timestamp_ms();
            persist_state(&self.inner.store, &settings)?;
            state.settings = settings;
        }
        {
            let _gateway = self.inner.gateway_operation.lock().await;
            let _ = self.inner.zero_config_lan_advertiser.stop();
            self.inner.gateway.cancel_zero_config_lan_pairing().await?;
            // "Disable all" is about remote reachability. Same-machine clients
            // are not remote reachability, and closing their door here would
            // silently break `vibex tui` for a user who only meant to stop
            // publishing this runtime.
            self.sync_local_client_listener().await?;
        }
        Ok(self.snapshot().await)
    }

    /// Turn same-machine client access on or off.
    ///
    /// This is not a connectivity method: there is no route to publish and no
    /// probe to run, only a listener whose bind address follows the setting.
    pub async fn set_local_clients_enabled(
        &self,
        enabled: bool,
    ) -> VibexResult<RemoteConnectivitySnapshot> {
        if self.is_headless() {
            return Err(VibexError::capability(
                "remote_local_clients_headless_unsupported",
                "headless servers manage listeners via VIBEX_BIND_ADDR rather than the desktop local-client switch",
            ));
        }
        let _lifecycle = self.inner.lifecycle_operation.write().await;
        {
            let mut state = self.inner.state.lock().await;
            if state.settings.local_clients_enabled != enabled {
                let mut settings = state.settings.clone();
                settings.local_clients_enabled = enabled;
                settings.generation = settings.generation.saturating_add(1);
                settings.updated_at_ms = unix_timestamp_ms();
                persist_state(&self.inner.store, &settings)?;
                state.settings = settings;
            }
        }
        self.sync_local_client_listener().await?;
        Ok(self.snapshot().await)
    }

    /// Keep the pinned-certificate listener pointed at the audience the settings
    /// currently allow.
    ///
    /// One listener serves both audiences: a local-network binding already
    /// covers loopback, so same-machine clients never need a second socket and
    /// the endpoint a client dials does not move when local-network pairing is
    /// switched on. The Gateway restarts the listener when the bind has to
    /// change, in either direction.
    async fn sync_local_client_listener(&self) -> VibexResult<()> {
        let (local_network_enabled, local_clients_enabled) = {
            let state = self.inner.state.lock().await;
            (
                state.settings.local_network_enabled,
                state.settings.local_clients_enabled,
            )
        };
        if local_network_enabled {
            // A local-network binding is a published pairing surface, so
            // failing to get its port is a failure the caller has to see.
            self.inner
                .gateway
                .start_local_lan_gateway(self.inner.local_lan_port)
                .await?;
            self.publish_local_gateway_update();
            return Ok(());
        }
        if local_clients_enabled {
            let primary = self
                .inner
                .gateway
                .start_local_client_gateway(self.inner.local_lan_port)
                .await;
            if let Err(error) = primary {
                // When another Vibex channel already owns port 1429, fall back
                // to an ephemeral loopback port and publish it in
                // `.vibex-runtime-owner.json` so same-machine and SSH clients
                // can still attach to this home without port collisions.
                let fallback = if self.inner.local_lan_port != 0 {
                    self.inner.gateway.start_local_client_gateway(0).await
                } else {
                    Err(error)
                };
                if let Err(fallback_error) = fallback {
                    tracing::warn!(
                        target: "vibex_desktop",
                        error_code = %fallback_error.code,
                        "local client listener could not start"
                    );
                }
            }
            self.publish_local_gateway_update();
            return Ok(());
        }
        self.inner.gateway.stop_local_lan_gateway().await;
        self.publish_local_gateway_update();
        Ok(())
    }

    async fn method_operation(&self, method: RemoteConnectivityMethod) -> MutexGuard<'_, ()> {
        self.inner
            .method_operations
            .get(&method)
            .expect("all method operation locks initialized")
            .lock()
            .await
    }

    async fn prepare_gateway_for_origin(&self, origin: &str) -> VibexResult<()> {
        let origin = normalize_https_origin(origin)?;
        let _gateway = self.inner.gateway_operation.lock().await;
        let routes = self.aggregate_routes().await;
        let mut origins = routes
            .direct_candidates
            .iter()
            .map(|candidate| candidate.url.clone())
            .collect::<BTreeSet<_>>();
        origins.insert(origin);
        self.configure_gateway_locked(routes, origins.into_iter().collect(), true)
            .await
    }

    async fn aggregate_routes(&self) -> RemoteGatewayPairingRoutes {
        let state = self.inner.state.lock().await;
        let mut direct_candidates = Vec::new();
        let mut relay_candidate = None;
        for method in RemoteConnectivityMethod::ALL {
            let Some(candidate) = state
                .methods
                .get(&method)
                .and_then(|runtime| runtime.candidate.clone())
            else {
                continue;
            };
            match candidate.transport {
                RemotePairingTransport::Direct | RemotePairingTransport::Tailnet => {
                    direct_candidates.push(candidate)
                }
                RemotePairingTransport::SelfHostedRelay => relay_candidate = Some(candidate),
                RemotePairingTransport::Unknown => {}
            }
        }
        direct_candidates.truncate(MAX_DIRECT_CANDIDATES);
        RemoteGatewayPairingRoutes {
            direct_candidates,
            relay_candidate,
        }
    }

    #[cfg(test)]
    async fn configure_gateway(
        &self,
        routes: RemoteGatewayPairingRoutes,
        network_origins: Vec<String>,
        listener_enabled: bool,
    ) -> VibexResult<()> {
        let _gateway = self.inner.gateway_operation.lock().await;
        self.configure_gateway_locked(routes, network_origins, listener_enabled)
            .await
    }

    async fn configure_gateway_locked(
        &self,
        routes: RemoteGatewayPairingRoutes,
        network_origins: Vec<String>,
        listener_enabled: bool,
    ) -> VibexResult<()> {
        let previous = self.inner.gateway.current_config();
        if self.is_headless() {
            // Headless servers (`vibex-server`) own their HTTP/WS listener via
            // `VIBEX_BIND_ADDR` and external routes via `VIBEX_PUBLIC_HOST`.
            // Merge controller-managed routes (such as Relay) into pairing
            // routes without stopping or rebinding the headless listener.
            let mut merged = routes;
            for candidate in &previous.pairing_routes.direct_candidates {
                if !merged
                    .direct_candidates
                    .iter()
                    .any(|existing| existing.url == candidate.url)
                {
                    merged.direct_candidates.push(candidate.clone());
                }
            }
            merged.direct_candidates.truncate(MAX_DIRECT_CANDIDATES);
            self.inner.gateway.set_pairing_routes(merged)?;
            self.stop_lan_advertiser_if_inactive();
            return Ok(());
        }
        if previous.pairing_routes != routes {
            let _ = self.inner.zero_config_lan_advertiser.stop();
            self.inner.gateway.cancel_zero_config_lan_pairing().await?;
        }
        let mut config = previous.clone();
        config.pairing_routes = routes;
        config.service.bind_addr = self.inner.gateway_bind_addr.clone();
        config.service.enabled = listener_enabled;
        config.deployment_mode = if listener_enabled {
            RemoteGatewayDeploymentMode::Lan
        } else {
            RemoteGatewayDeploymentMode::Loopback
        };
        config.tls_policy = if listener_enabled {
            RemoteGatewayTlsPolicy::TrustedHttpsProxy
        } else {
            RemoteGatewayTlsPolicy::LoopbackHttp
        };
        (config.allowed_hosts, config.allowed_origins) = if listener_enabled {
            gateway_authority_allowlists(network_origins)
        } else {
            let defaults = RemoteGatewayConfig::default();
            (defaults.allowed_hosts, defaults.allowed_origins)
        };
        if listener_enabled && config.allowed_hosts.is_empty() {
            return Err(VibexError::validation(
                "remote_gateway_origin_allowlist_invalid",
                "the remote Gateway requires at least one validated origin",
            ));
        }
        let was_running = self.inner.gateway.status().running;
        if was_running {
            let mut route_only_update = previous.clone();
            route_only_update.pairing_routes = config.pairing_routes.clone();
            if route_only_update == config {
                self.inner
                    .gateway
                    .set_pairing_routes(config.pairing_routes)?;
                self.stop_lan_advertiser_if_inactive();
                return Ok(());
            }
        }
        if was_running {
            self.inner.gateway.stop().await?;
            let _ = self.inner.lan_advertiser.stop();
        }
        if let Err(error) = self.inner.gateway.apply_config_while_stopped(config).await {
            if was_running {
                let _ = self.inner.gateway.start().await;
            }
            let _ = self.sync_local_client_listener().await;
            return Err(error);
        }
        if listener_enabled && let Err(error) = self.inner.gateway.start().await {
            let rollback = async {
                self.inner.gateway.stop().await?;
                self.inner
                    .gateway
                    .apply_config_while_stopped(previous)
                    .await?;
                if was_running {
                    self.inner.gateway.start().await?;
                }
                // The listener's audience follows the settings, not the rollback
                // path, so it is re-established from the settings either way.
                self.sync_local_client_listener().await?;
                Ok::<(), VibexError>(())
            }
            .await;
            if let Err(rollback_error) = rollback {
                tracing::warn!(
                    target: "vibex_desktop",
                    error_code = %rollback_error.code,
                    "remote Gateway configuration rollback failed"
                );
            }
            return Err(error);
        }
        // `RemoteGateway::stop` above tore the pinned-certificate listener down
        // with the main one, so it is re-established here for whichever audience
        // the settings allow — same-machine clients included.
        self.sync_local_client_listener().await?;
        self.stop_lan_advertiser_if_inactive();
        Ok(())
    }

    fn stop_lan_advertiser_if_inactive(&self) {
        if self.inner.gateway.lan_pairing_window_status().is_err() {
            let _ = self.inner.lan_advertiser.stop();
        }
        if self
            .inner
            .gateway
            .zero_config_lan_pairing_window_status()
            .is_err()
        {
            let _ = self.inner.zero_config_lan_advertiser.stop();
        }
    }

    async fn confirmation_needed(
        &self,
        port: u16,
        proposed_origin: Option<String>,
    ) -> VibexResult<RemoteConnectivitySnapshot> {
        let mut state = self.inner.state.lock().await;
        let runtime = state
            .methods
            .get_mut(&RemoteConnectivityMethod::TailscaleServe)
            .unwrap();
        runtime.state = RemoteMethodState::ConfirmationNeeded;
        runtime.origin = proposed_origin;
        runtime.https_port = Some(port);
        runtime.error_code = Some("tailscale_https_port_confirmation_required".to_string());
        runtime.recovery_action = RemoteRecoveryAction::ConfirmPort;
        state.settings.tailscale.https_port = Some(port);
        state.settings.updated_at_ms = vibex_core::unix_timestamp_ms();
        persist_state(&self.inner.store, &state.settings)?;
        drop(state);
        Ok(self.snapshot().await)
    }

    fn validate_direct_info(&self, info: &DirectProbeInfo) -> VibexResult<()> {
        let identity = self.inner.gateway.identity()?;
        if info.server_id != identity.server_id()
            || info.server_identity_public_key != identity.public_key_base64()
        {
            return Err(VibexError::new(
                ErrorCategory::Permission,
                "remote_direct_identity_mismatch",
                "the Direct origin belongs to a different Desktop identity",
            ));
        }
        if info
            .protocol_range
            .negotiate(RemoteProtocolVersionRange::v2())
            .is_none()
        {
            return Err(VibexError::new(
                ErrorCategory::Capability,
                "remote_direct_protocol_incompatible",
                "the Direct origin does not support Remote Protocol v2",
            ));
        }
        if info.ws_path != "/ws/v2"
            || info.pairing_claim_path != "/api/v2/pairing/claim"
            || info.lan_pairing_discovery_path != "/api/v2/pairing/lan"
            || info.lan_pairing_request_path != "/api/v2/pairing/lan/request"
            || info.lan_pairing_status_path != "/api/v2/pairing/lan/status"
            || info.ws_ticket_path != "/api/v2/ws-ticket"
        {
            return Err(VibexError::validation(
                "remote_direct_paths_invalid",
                "the Direct origin does not expose the expected Remote Protocol paths",
            ));
        }
        if info.deployment_mode != "lan" || info.tls_policy != "trusted_https_proxy" {
            return Err(VibexError::validation(
                "remote_direct_security_policy_invalid",
                "the Direct origin does not expose the trusted HTTPS proxy policy",
            ));
        }
        Ok(())
    }

    async fn reconcile_tailscale(&self, settings: TailscaleSettings) {
        let inspection = match self.inner.tailscale.inspect().await {
            Ok(inspection) => inspection,
            Err(error) => {
                self.record_method_error(
                    RemoteConnectivityMethod::TailscaleServe,
                    &error,
                    RemoteRecoveryAction::Retry,
                )
                .await;
                return;
            }
        };
        let exact = settings.https_port.and_then(|port| {
            inspection.routes.into_iter().find(|route| {
                route.https_port == port
                    && route.path == "/"
                    && route.target == DIRECT_LOOPBACK_TARGET
                    && settings.origin.as_deref() == Some(route.origin.as_str())
            })
        });
        let Some(route) = exact else {
            self.record_method_error(
                RemoteConnectivityMethod::TailscaleServe,
                &VibexError::conflict(
                    "tailscale_route_missing",
                    "the configured Tailscale Serve route is missing or mismatched",
                ),
                RemoteRecoveryAction::RepairRoute,
            )
            .await;
            return;
        };
        let origin = match normalize_https_origin(&route.origin) {
            Ok(origin) => origin,
            Err(error) => {
                self.record_method_error(
                    RemoteConnectivityMethod::TailscaleServe,
                    &error,
                    RemoteRecoveryAction::RepairRoute,
                )
                .await;
                return;
            }
        };
        if let Err(error) = self.prepare_gateway_for_origin(&origin).await {
            self.record_method_error(
                RemoteConnectivityMethod::TailscaleServe,
                &error,
                RemoteRecoveryAction::RepairRoute,
            )
            .await;
            return;
        }
        let validation = self
            .inner
            .direct_probe
            .probe(&origin, DirectProbeProxyPolicy::Bypass)
            .await
            .and_then(|info| self.validate_direct_info(&info));
        if let Err(error) = validation {
            self.record_method_error(
                RemoteConnectivityMethod::TailscaleServe,
                &error,
                RemoteRecoveryAction::Retry,
            )
            .await;
            return;
        }
        let mut state = self.inner.state.lock().await;
        let runtime = state
            .methods
            .get_mut(&RemoteConnectivityMethod::TailscaleServe)
            .unwrap();
        runtime.state = RemoteMethodState::Online;
        runtime.origin = Some(origin.clone());
        runtime.https_port = Some(route.https_port);
        runtime.ownership = settings.ownership;
        runtime.candidate = Some(RemotePairingCandidate {
            transport: RemotePairingTransport::Tailnet,
            url: origin,
            relay_room_id: None,
            relay_pc_peer_id: None,
            relay_pc_public_key: None,
        });
        runtime.last_validated_at_ms = Some(vibex_core::unix_timestamp_ms());
        runtime.error_code = None;
        runtime.recovery_action = RemoteRecoveryAction::None;
        state.settings.tailscale.transition = None;
        let _ = persist_reconciled_state(
            &self.inner.store,
            &mut state,
            RemoteConnectivityMethod::TailscaleServe,
        );
    }

    async fn reconcile_direct(&self, settings: DirectSettings) {
        let Some(origin) = settings.origin else {
            self.record_method_error(
                RemoteConnectivityMethod::Direct,
                &VibexError::validation("remote_direct_origin_missing", "Direct origin is missing"),
                RemoteRecoveryAction::Configure,
            )
            .await;
            return;
        };
        if let Err(error) = self.prepare_gateway_for_origin(&origin).await {
            self.record_method_error(
                RemoteConnectivityMethod::Direct,
                &error,
                RemoteRecoveryAction::RepairRoute,
            )
            .await;
            return;
        }
        let result = self
            .inner
            .direct_probe
            .probe(&origin, direct_probe_proxy_policy(&origin))
            .await
            .and_then(|info| self.validate_direct_info(&info));
        if let Err(error) = result {
            self.record_method_error(
                RemoteConnectivityMethod::Direct,
                &error,
                RemoteRecoveryAction::Retry,
            )
            .await;
            return;
        }
        let mut state = self.inner.state.lock().await;
        let runtime = state
            .methods
            .get_mut(&RemoteConnectivityMethod::Direct)
            .unwrap();
        runtime.state = RemoteMethodState::Online;
        runtime.origin = Some(origin.clone());
        runtime.candidate = Some(RemotePairingCandidate {
            transport: RemotePairingTransport::Direct,
            url: origin,
            relay_room_id: None,
            relay_pc_peer_id: None,
            relay_pc_public_key: None,
        });
        runtime.last_validated_at_ms = Some(vibex_core::unix_timestamp_ms());
        runtime.error_code = None;
        runtime.recovery_action = RemoteRecoveryAction::None;
        state.settings.direct.transition = None;
        let _ = persist_reconciled_state(
            &self.inner.store,
            &mut state,
            RemoteConnectivityMethod::Direct,
        );
    }

    async fn reconcile_relay(&self, settings: RelaySettings) {
        let Some(origin) = settings.origin.clone() else {
            self.record_method_error(
                RemoteConnectivityMethod::SelfHostedRelay,
                &VibexError::validation("relay_origin_missing", "Relay origin is missing"),
                RemoteRecoveryAction::Configure,
            )
            .await;
            return;
        };
        let publication = self.inner.relay_probe.probe(&origin).await;
        let publication_info = match publication.and_then(|info| {
            validate_relay_transport_capabilities(&info)?;
            Ok(info)
        }) {
            Ok(info) => info,
            Err(error) => {
                let recovery = if error.code == RelayErrorCode::TrafficLimitExceeded.as_str() {
                    RemoteRecoveryAction::None
                } else {
                    RemoteRecoveryAction::RepairRoute
                };
                self.record_method_error(
                    RemoteConnectivityMethod::SelfHostedRelay,
                    &error,
                    recovery,
                )
                .await;
                return;
            }
        };
        self.inner
            .gateway
            .set_relay_server_live_preview(publication_info.features.phone_live_preview);
        let update = self
            .inner
            .relay
            .update_settings(RelayClientSettingsUpdate {
                enabled: Some(true),
                relay_url: Some(Some(origin.clone())),
                room_id: Some(settings.room_id.clone()),
                pc_peer_id: Some(settings.pc_peer_id.clone()),
                ..RelayClientSettingsUpdate::default()
            })
            .await;
        if let Err(error) = update {
            self.record_method_error(
                RemoteConnectivityMethod::SelfHostedRelay,
                &error,
                RemoteRecoveryAction::RepairRoute,
            )
            .await;
            return;
        }
        match self.inner.relay.start().await {
            Ok(_) => match self.wait_for_relay_connected().await {
                Ok(status) => {
                    let mut state = self.inner.state.lock().await;
                    let runtime = state
                        .methods
                        .get_mut(&RemoteConnectivityMethod::SelfHostedRelay)
                        .unwrap();
                    runtime.state = RemoteMethodState::Online;
                    runtime.origin = Some(origin.clone());
                    runtime.candidate = Some(RemotePairingCandidate {
                        transport: RemotePairingTransport::SelfHostedRelay,
                        url: origin,
                        relay_room_id: Some(settings.room_id),
                        relay_pc_peer_id: Some(settings.pc_peer_id),
                        relay_pc_public_key: Some(status.pc_public_key),
                    });
                    runtime.last_validated_at_ms = Some(vibex_core::unix_timestamp_ms());
                    runtime.error_code = None;
                    runtime.recovery_action = RemoteRecoveryAction::None;
                    let transition_cleared = state.settings.relay.transition.take().is_some();
                    if !self.is_headless() || transition_cleared {
                        let _ = persist_reconciled_state(
                            &self.inner.store,
                            &mut state,
                            RemoteConnectivityMethod::SelfHostedRelay,
                        );
                    }
                }
                Err(error) => {
                    let recovery = if error.code == RelayErrorCode::TrafficLimitExceeded.as_str() {
                        RemoteRecoveryAction::None
                    } else {
                        RemoteRecoveryAction::Retry
                    };
                    self.record_method_error(
                        RemoteConnectivityMethod::SelfHostedRelay,
                        &error,
                        recovery,
                    )
                    .await
                }
            },
            Err(error) => {
                self.record_method_error(
                    RemoteConnectivityMethod::SelfHostedRelay,
                    &error,
                    RemoteRecoveryAction::Retry,
                )
                .await
            }
        }
    }

    async fn wait_for_relay_connected(&self) -> VibexResult<crate::RelayClientStatus> {
        timeout(RELAY_CONNECT_TIMEOUT, async {
            loop {
                let status = self.inner.relay.get_status().await;
                match status.state {
                    crate::RelayClientConnectionState::Connected => return Ok(status),
                    // A refusal will not clear within this wait; report it
                    // instead of a timeout. The client keeps retrying on its
                    // own schedule.
                    crate::RelayClientConnectionState::Retrying
                        if relay_status_is_refusal(&status) =>
                    {
                        return Err(VibexError::process(
                            status.last_error_code.clone().unwrap_or_default(),
                            status.last_error.clone().unwrap_or_default(),
                        ));
                    }
                    crate::RelayClientConnectionState::Error => {
                        if status.last_error_code.as_deref()
                            == Some(RelayErrorCode::TrafficLimitExceeded.as_str())
                        {
                            return Err(VibexError::process(
                                RelayErrorCode::TrafficLimitExceeded.as_str(),
                                "the Relay traffic limit has been reached",
                            ));
                        }
                        return Err(VibexError::process(
                            "relay_connection_failed",
                            "the Relay connection failed",
                        ));
                    }
                    _ => tokio::time::sleep(Duration::from_millis(25)).await,
                }
            }
        })
        .await
        .map_err(|_| {
            VibexError::process("relay_connection_timeout", "the Relay connection timed out")
        })?
    }

    async fn record_method_error(
        &self,
        method: RemoteConnectivityMethod,
        error: &VibexError,
        recovery: RemoteRecoveryAction,
    ) {
        let mut state = self.inner.state.lock().await;
        if let Some(runtime) = state.methods.get_mut(&method) {
            runtime.state = if error.category == vibex_core::ErrorCategory::Conflict {
                RemoteMethodState::Conflict
            } else if recovery == RemoteRecoveryAction::RepairRoute {
                RemoteMethodState::RepairRequired
            } else {
                RemoteMethodState::Error
            };
            runtime.error_code = Some(error.code.clone());
            runtime.recovery_action = recovery;
            runtime.candidate = None;
        }
        let transition_cleared = match method {
            RemoteConnectivityMethod::TailscaleServe => {
                state.settings.tailscale.transition.take().is_some()
            }
            RemoteConnectivityMethod::Direct => state.settings.direct.transition.take().is_some(),
            RemoteConnectivityMethod::SelfHostedRelay => {
                state.settings.relay.transition.take().is_some()
            }
        };
        if (!self.is_headless() || transition_cleared)
            && let Err(persist_error) = persist_state(&self.inner.store, &state.settings)
        {
            tracing::warn!(
                target: "vibex_desktop",
                error_code = %persist_error.code,
                "remote connectivity error state could not be persisted"
            );
        }
    }

    async fn apply_routes(&self) -> VibexResult<()> {
        let _gateway = self.inner.gateway_operation.lock().await;
        let routes = self.aggregate_routes().await;
        if routes.direct_candidates.is_empty() {
            return self
                .configure_gateway_locked(routes, Vec::new(), false)
                .await;
        }
        let origins = routes
            .direct_candidates
            .iter()
            .map(|candidate| candidate.url.clone())
            .collect();
        self.configure_gateway_locked(routes, origins, true).await
    }
}

pub(crate) fn gateway_local_record(gateway: &RemoteGateway) -> Option<HomeLocalGatewayRecord> {
    if let Some(info) = gateway.local_lan_gateway_info() {
        let port = info.bound_addr.port();
        return Some(HomeLocalGatewayRecord {
            endpoint: format!("https://127.0.0.1:{port}"),
            port,
            tls_mode: RemoteGatewayTlsPolicy::PinnedCertificate
                .wire_name()
                .to_string(),
            pinned_certificate: true,
        });
    }
    let status = gateway.status();
    if !status.running {
        return None;
    }
    let bound_addr = status.bound_addr?;
    let tls_policy = gateway.current_config().tls_policy;
    let scheme = match tls_policy {
        RemoteGatewayTlsPolicy::LoopbackHttp | RemoteGatewayTlsPolicy::TrustedHttpsProxy => "http",
        RemoteGatewayTlsPolicy::PinnedCertificate | RemoteGatewayTlsPolicy::ServerCertificate => {
            "https"
        }
    };
    let host = if bound_addr.is_ipv6() && !bound_addr.ip().is_unspecified() {
        "[::1]"
    } else {
        "127.0.0.1"
    };
    let port = bound_addr.port();
    Some(HomeLocalGatewayRecord {
        endpoint: format!("{scheme}://{host}:{port}"),
        port,
        tls_mode: tls_policy.wire_name().to_string(),
        pinned_certificate: matches!(tls_policy, RemoteGatewayTlsPolicy::PinnedCertificate),
    })
}

/// Same-machine client access is on unless someone turns it off.
///
/// The listener is loopback-only, terminates TLS with a certificate derived
/// from the identity file beside the database, and still requires a device
/// grant the runtime itself issues — so reaching it already means being able to
/// read this home's private files, which is the trust the database itself
/// assumes. Defaulting it off would preserve the state where a desktop and a
/// TUI cannot share one runtime, which is the problem the setting exists to
/// solve. A settings file written before the field exists therefore upgrades to
/// enabled, not disabled.
fn default_local_clients_enabled() -> bool {
    true
}

/// Whether the Relay client is waiting out a refusal it reports by code: an
/// address ban or a used-up daily allowance.
fn relay_status_is_refusal(status: &crate::RelayClientStatus) -> bool {
    status.state == crate::RelayClientConnectionState::Retrying
        && matches!(
            status.last_error_code.as_deref(),
            Some(vibex_core::RELAY_NETWORK_BLOCKED_CODE)
                | Some(vibex_core::RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE)
        )
}

fn desired_for(settings: &RemoteConnectivitySettingsV1, method: RemoteConnectivityMethod) -> bool {
    match method {
        RemoteConnectivityMethod::TailscaleServe => settings.tailscale.desired_enabled,
        RemoteConnectivityMethod::Direct => settings.direct.desired_enabled,
        RemoteConnectivityMethod::SelfHostedRelay => settings.relay.desired_enabled,
    }
}

fn set_desired(
    settings: &mut RemoteConnectivitySettingsV1,
    method: RemoteConnectivityMethod,
    desired: bool,
) {
    match method {
        RemoteConnectivityMethod::TailscaleServe => settings.tailscale.desired_enabled = desired,
        RemoteConnectivityMethod::Direct => settings.direct.desired_enabled = desired,
        RemoteConnectivityMethod::SelfHostedRelay => settings.relay.desired_enabled = desired,
    }
    settings.desired_enabled = settings.local_network_enabled
        || settings.tailscale.desired_enabled
        || settings.direct.desired_enabled
        || settings.relay.desired_enabled;
}

fn bump_transition(
    settings: &mut RemoteConnectivitySettingsV1,
    method: RemoteConnectivityMethod,
    kind: RemoteTransitionKind,
) {
    settings.generation = settings.generation.saturating_add(1);
    settings.updated_at_ms = vibex_core::unix_timestamp_ms();
    let transition = Some(RemoteTransitionRecord {
        kind,
        generation: settings.generation,
        started_at_ms: settings.updated_at_ms,
    });
    match method {
        RemoteConnectivityMethod::TailscaleServe => settings.tailscale.transition = transition,
        RemoteConnectivityMethod::Direct => settings.direct.transition = transition,
        RemoteConnectivityMethod::SelfHostedRelay => settings.relay.transition = transition,
    }
}

fn persist_state(
    store: &RemoteConnectivityStore,
    settings: &RemoteConnectivitySettingsV1,
) -> VibexResult<()> {
    store.save(settings)
}

fn persist_reconciled_state(
    store: &RemoteConnectivityStore,
    state: &mut ControllerState,
    method: RemoteConnectivityMethod,
) -> VibexResult<()> {
    if let Err(error) = persist_state(store, &state.settings) {
        if let Some(runtime) = state.methods.get_mut(&method) {
            runtime.state = RemoteMethodState::Error;
            runtime.candidate = None;
            runtime.error_code = Some(error.code.clone());
            runtime.recovery_action = RemoteRecoveryAction::Retry;
        }
        tracing::warn!(
            target: "vibex_desktop",
            method = method.wire_name(),
            error_code = %error.code,
            "reconciled remote connectivity state could not be persisted"
        );
        return Err(error);
    }
    Ok(())
}

fn first_free_port(inspection: &TailscaleInspection, ports: &RangeInclusive<u16>) -> Option<u16> {
    ports.clone().find(|port| {
        !inspection
            .routes
            .iter()
            .any(|route| route.https_port == *port)
    })
}

fn store_io_error(code: &'static str, error: std::io::Error) -> VibexError {
    VibexError::storage(code, "remote connectivity settings storage failed")
        .with_diagnostic("errorKind", format!("{:?}", error.kind()))
}

#[cfg(unix)]
fn enforce_private_file_handle_permissions(
    file: &File,
    metadata: &fs::Metadata,
) -> VibexResult<()> {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::io::AsRawFd;

    if metadata.mode() & 0o077 != 0 {
        loop {
            // SAFETY: `file.as_raw_fd()` is an open descriptor owned by `file`.
            let rc = unsafe { libc::fchmod(file.as_raw_fd(), 0o600 as libc::mode_t) };
            if rc == 0 {
                break;
            }
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(store_io_error(
                "remote_connectivity_settings_permissions_failed",
                error,
            ));
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn enforce_private_file_handle_permissions(
    _file: &File,
    _metadata: &fs::Metadata,
) -> VibexResult<()> {
    Ok(())
}

#[cfg(unix)]
fn enforce_private_permissions(path: &Path) -> VibexResult<()> {
    use std::os::unix::fs::OpenOptionsExt as _;

    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let file = options
        .open(path)
        .map_err(|error| store_io_error("remote_connectivity_settings_stat_failed", error))?;
    let metadata = file
        .metadata()
        .map_err(|error| store_io_error("remote_connectivity_settings_stat_failed", error))?;
    if !metadata.file_type().is_file() {
        return Err(VibexError::storage(
            "remote_connectivity_settings_invalid",
            "remote connectivity settings must be a regular file",
        ));
    }
    enforce_private_file_handle_permissions(&file, &metadata)
}

#[cfg(not(unix))]
fn enforce_private_permissions(_path: &Path) -> VibexResult<()> {
    Ok(())
}

fn parse_invalid_backup_order(file_name: &str) -> Option<(Option<i64>, u64)> {
    let stem = file_name
        .strip_prefix(INVALID_BACKUP_PREFIX)?
        .strip_suffix(INVALID_BACKUP_SUFFIX)?;
    if stem.is_empty() {
        return None;
    }
    if let Ok(ts) = stem.parse::<i64>() {
        return Some((Some(ts), 0));
    }
    let split_pos = if let Some(rest) = stem.strip_prefix('-') {
        rest.find('-').map(|pos| pos + 1)
    } else {
        stem.find('-')
    };
    if let Some(pos) = split_pos
        && let Ok(ts) = stem[..pos].parse::<i64>()
    {
        let seq = stem[pos + 1..].parse::<u64>().unwrap_or(u64::MAX);
        return Some((Some(ts), seq));
    }
    Some((None, 0))
}

fn prune_old_invalid_backups(parent: &Path, newest_backup: &Path) {
    struct InvalidBackupEntry {
        path: PathBuf,
        is_newest: bool,
        parsed_ts: Option<i64>,
        parsed_seq: u64,
        modified: Option<std::time::SystemTime>,
        file_name: String,
    }

    let Ok(read_dir) = fs::read_dir(parent) else {
        return;
    };
    let mut backups = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        let Some(file_name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let Some((parsed_ts, parsed_seq)) = parse_invalid_backup_order(&file_name) else {
            continue;
        };
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.file_type().is_file() {
            continue;
        }
        backups.push(InvalidBackupEntry {
            is_newest: path == newest_backup,
            path,
            parsed_ts,
            parsed_seq,
            modified: metadata.modified().ok(),
            file_name,
        });
    }
    if backups.len() <= MAX_QUARANTINED_INVALID_BACKUPS {
        return;
    }
    backups.sort_by(|left, right| {
        right
            .is_newest
            .cmp(&left.is_newest)
            .then_with(|| right.parsed_ts.cmp(&left.parsed_ts))
            .then_with(|| right.parsed_seq.cmp(&left.parsed_seq))
            .then_with(|| right.modified.cmp(&left.modified))
            .then_with(|| right.file_name.cmp(&left.file_name))
    });
    for stale in backups.into_iter().skip(MAX_QUARANTINED_INVALID_BACKUPS) {
        let _ = fs::remove_file(stale.path);
    }
}

#[cfg(unix)]
fn enforce_private_directory_permissions(path: &Path) -> VibexResult<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|error| {
        store_io_error(
            "remote_connectivity_settings_directory_permissions_failed",
            error,
        )
    })
}

#[cfg(not(unix))]
fn enforce_private_directory_permissions(_path: &Path) -> VibexResult<()> {
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn replace_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    fs::rename(source, destination)
}

#[cfg(target_os = "windows")]
fn replace_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    if destination.exists() {
        fs::remove_file(destination)?;
    }
    fs::rename(source, destination)
}

#[cfg_attr(not(unix), allow(unused_variables))]
fn sync_parent(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        File::open(parent)?.sync_all()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use std::sync::Mutex as StdMutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tempfile::tempdir;
    use vibex_core::{RemoteClaimPairingOfferRequest, RemoteLanPairingAdvertisement};

    static CONTROLLER_TEST_LOCK: Mutex<()> = Mutex::const_new(());

    #[derive(Default)]
    struct FakeRunner {
        calls: StdMutex<Vec<(String, Vec<String>)>>,
        responses: StdMutex<Vec<ProcessOutput>>,
    }

    #[async_trait]
    impl ProcessRunner for FakeRunner {
        async fn run(&self, program: &str, args: &[String]) -> VibexResult<ProcessOutput> {
            self.calls
                .lock()
                .unwrap()
                .push((program.to_string(), args.to_vec()));
            self.responses.lock().unwrap().pop().ok_or_else(|| {
                VibexError::process("fake_runner_empty", "fake runner has no response")
            })
        }
    }

    fn successful_process(stdout: &[u8]) -> ProcessOutput {
        ProcessOutput {
            status: Some(0),
            stdout: stdout.to_vec(),
            stderr: Vec::new(),
        }
    }

    #[test]
    fn direct_probe_bypasses_proxies_only_for_private_origins() {
        for origin in [
            "https://localhost:8443",
            "https://gateway.localhost:8443",
            "https://127.0.0.1:8443",
            "https://192.168.1.10",
            "https://100.64.0.1",
            "https://100.127.255.254",
            "https://[::1]:8443",
            "https://[fd00::1]",
            "https://desktop.tailnet.ts.net:8443",
            "https://ts.net",
        ] {
            assert_eq!(
                direct_probe_proxy_policy(origin),
                DirectProbeProxyPolicy::Bypass,
                "{origin} must not use an environment proxy"
            );
        }

        for origin in [
            "https://direct.example.com",
            "https://8.8.8.8",
            "https://100.63.255.255",
            "https://100.128.0.1",
            "https://example.ts.net.invalid",
        ] {
            assert_eq!(
                direct_probe_proxy_policy(origin),
                DirectProbeProxyPolicy::System,
                "{origin} may use the system proxy"
            );
        }
    }

    #[test]
    fn gateway_allowlists_keep_client_origins_out_of_lan_hosts() {
        let (hosts, origins) = gateway_authority_allowlists(vec![
            "https://desktop.tailnet.ts.net:8443".to_string(),
            "https://direct.example.test".to_string(),
        ]);

        assert_eq!(
            hosts,
            vec![
                "desktop.tailnet.ts.net".to_string(),
                "direct.example.test".to_string(),
            ]
        );
        assert!(origins.contains(&"https://desktop.tailnet.ts.net:8443".to_string()));
        assert!(origins.contains(&"https://localhost".to_string()));
        assert!(!hosts.contains(&"localhost".to_string()));
    }

    #[test]
    fn production_controller_binds_the_tailnet_loopback_target() {
        let directory = tempdir().unwrap();
        let dispatcher = vibex_remote::RemoteDispatcher::new(
            vibex_remote::RemoteServiceConfig::loopback_disabled(),
        );
        let gateway = RemoteGateway::new(
            RemoteGatewayConfig::default(),
            dispatcher.clone(),
            directory.path().join("vibex.db"),
            directory.path().join("relay/desktop-identity.json"),
        );
        let relay = RelayClientRuntime::with_remote_gateway(dispatcher, gateway.clone()).unwrap();

        let controller =
            RemoteConnectivityController::new(directory.path(), gateway, relay).unwrap();

        assert_eq!(
            controller.inner.gateway_bind_addr,
            DIRECT_LOOPBACK_BIND_ADDR
        );
    }

    #[tokio::test]
    async fn direct_probe_fails_closed_when_bypass_client_is_unavailable() {
        let probe = HttpDirectPublicationProbe {
            system_proxy_client: Arc::new(StdMutex::new((
                crate::network_proxy::revision(),
                reqwest::Client::new(),
            ))),
            direct_client: None,
        };

        let error = probe
            .probe(
                "https://desktop.tailnet.ts.net",
                DirectProbeProxyPolicy::Bypass,
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, "remote_direct_probe_client_unavailable");
    }

    #[derive(Default)]
    struct FakeTailscale {
        inspection: Mutex<TailscaleInspection>,
        inspect_calls: AtomicUsize,
        create_calls: StdMutex<Vec<u16>>,
        remove_calls: StdMutex<Vec<u16>>,
    }

    #[async_trait]
    impl TailscalePublication for FakeTailscale {
        async fn inspect(&self) -> VibexResult<TailscaleInspection> {
            self.inspect_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.inspection.lock().await.clone())
        }

        async fn create(&self, port: u16, target: &str) -> VibexResult<TailscaleRoute> {
            self.create_calls.lock().unwrap().push(port);
            let mut inspection = self.inspection.lock().await;
            if inspection
                .routes
                .iter()
                .any(|route| route.https_port == port)
            {
                return Err(VibexError::conflict(
                    "fake_tailscale_conflict",
                    "fake Tailscale port is occupied",
                ));
            }
            let route = TailscaleRoute {
                origin: tailscale_origin(inspection.dns_name.as_deref(), port),
                https_port: port,
                path: "/".to_string(),
                target: target.to_string(),
                ownership: RemoteRouteOwnership::DesktopCreated,
            };
            inspection.routes.push(route.clone());
            Ok(route)
        }

        async fn remove_owned(&self, route: &TailscaleRoute) -> VibexResult<()> {
            self.remove_calls.lock().unwrap().push(route.https_port);
            let mut inspection = self.inspection.lock().await;
            let Some(index) = inspection.routes.iter().position(|candidate| {
                candidate.https_port == route.https_port
                    && candidate.path == route.path
                    && candidate.target == route.target
            }) else {
                return Err(VibexError::conflict(
                    "fake_tailscale_route_missing",
                    "fake Tailscale route is missing",
                ));
            };
            inspection.routes.remove(index);
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakeDirectProbe {
        info: StdMutex<Option<DirectProbeInfo>>,
        gateway: StdMutex<Option<RemoteGateway>>,
        on_probe: StdMutex<Option<Box<dyn FnOnce() + Send>>>,
        policies: StdMutex<Vec<DirectProbeProxyPolicy>>,
        calls: AtomicUsize,
        active: AtomicUsize,
        max_active: AtomicUsize,
    }

    #[async_trait]
    impl DirectPublicationProbe for FakeDirectProbe {
        async fn probe(
            &self,
            _origin: &str,
            proxy_policy: DirectProbeProxyPolicy,
        ) -> VibexResult<DirectProbeInfo> {
            self.policies.lock().unwrap().push(proxy_policy);
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self
                .gateway
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|gateway| !gateway.status().running)
            {
                return Err(VibexError::process(
                    "fake_gateway_not_running",
                    "Gateway was not running before publication validation",
                ));
            }
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_active.fetch_max(active, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(5)).await;
            self.active.fetch_sub(1, Ordering::SeqCst);
            if let Some(action) = self.on_probe.lock().unwrap().take() {
                action();
            }
            self.info.lock().unwrap().clone().ok_or_else(|| {
                VibexError::process(
                    "fake_direct_probe_unconfigured",
                    "fake probe is unconfigured",
                )
            })
        }
    }

    #[derive(Default)]
    struct FakeRelayProbe {
        calls: AtomicUsize,
        info: StdMutex<Option<RelayPublicationInfo>>,
    }

    #[async_trait]
    impl RelayPublicationProbe for FakeRelayProbe {
        async fn probe(&self, _origin: &str) -> VibexResult<RelayPublicationInfo> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.info.lock().unwrap().clone().ok_or_else(|| {
                VibexError::process(
                    "fake_relay_probe_unconfigured",
                    "fake Relay probe is unconfigured",
                )
            })
        }
    }

    #[derive(Default)]
    struct FakeLanAdvertiser {
        advertisements: StdMutex<Vec<RemoteLanPairingAdvertisement>>,
        stop_calls: AtomicUsize,
    }

    #[derive(Default)]
    struct FakeZeroConfigLanAdvertiser {
        advertisements: StdMutex<Vec<RemoteZeroConfigLanPairingAdvertisement>>,
        stop_calls: AtomicUsize,
    }

    impl ZeroConfigLanPairingAdvertiser for FakeZeroConfigLanAdvertiser {
        fn start(
            &self,
            advertisement: &RemoteZeroConfigLanPairingAdvertisement,
        ) -> VibexResult<()> {
            self.advertisements
                .lock()
                .unwrap()
                .push(advertisement.clone());
            Ok(())
        }

        fn stop(&self) -> VibexResult<()> {
            self.stop_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    impl LanPairingAdvertiser for FakeLanAdvertiser {
        fn start(&self, advertisement: &RemoteLanPairingAdvertisement) -> VibexResult<()> {
            self.advertisements
                .lock()
                .unwrap()
                .push(advertisement.clone());
            Ok(())
        }

        fn stop(&self) -> VibexResult<()> {
            self.stop_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    async fn test_controller(
        directory: &Path,
        tailscale: Arc<FakeTailscale>,
        direct_probe: Arc<FakeDirectProbe>,
        relay_probe: Arc<FakeRelayProbe>,
    ) -> (RemoteConnectivityController, RemoteGateway) {
        let dispatcher = vibex_remote::RemoteDispatcher::new(
            vibex_remote::RemoteServiceConfig::loopback_disabled(),
        );
        let gateway = RemoteGateway::new(
            RemoteGatewayConfig::loopback_enabled("127.0.0.1:0"),
            dispatcher.clone(),
            directory.join("vibex.db"),
            directory.join("relay/desktop-identity.json"),
        );
        let relay = RelayClientRuntime::with_remote_gateway(dispatcher, gateway.clone()).unwrap();
        let controller = RemoteConnectivityController::with_publication_adapters(
            directory,
            gateway.clone(),
            relay,
            tailscale,
            direct_probe.clone(),
            relay_probe,
        )
        .unwrap();
        *direct_probe.gateway.lock().unwrap() = Some(gateway.clone());
        (controller, gateway)
    }

    #[tokio::test]
    async fn method_operations_are_isolated_by_connectivity_method() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let (controller, _gateway) = test_controller(
            directory.path(),
            Arc::new(FakeTailscale::default()),
            Arc::new(FakeDirectProbe::default()),
            Arc::new(FakeRelayProbe::default()),
        )
        .await;

        let direct = controller
            .method_operation(RemoteConnectivityMethod::Direct)
            .await;
        let relay = tokio::time::timeout(
            Duration::from_secs(1),
            controller.method_operation(RemoteConnectivityMethod::SelfHostedRelay),
        )
        .await
        .expect("different connectivity methods must not share an operation lock");
        assert!(
            tokio::time::timeout(
                Duration::from_millis(20),
                controller.method_operation(RemoteConnectivityMethod::Direct),
            )
            .await
            .is_err(),
            "the same connectivity method must serialize operations"
        );
        drop((direct, relay));
    }

    async fn test_controller_with_lan_advertiser(
        directory: &Path,
        direct_probe: Arc<FakeDirectProbe>,
        lan_advertiser: Arc<FakeLanAdvertiser>,
        zero_config_lan_advertiser: Arc<FakeZeroConfigLanAdvertiser>,
    ) -> (RemoteConnectivityController, RemoteGateway) {
        let dispatcher = vibex_remote::RemoteDispatcher::new(
            vibex_remote::RemoteServiceConfig::loopback_disabled(),
        );
        let gateway = RemoteGateway::new(
            RemoteGatewayConfig::loopback_enabled("127.0.0.1:0"),
            dispatcher.clone(),
            directory.join("vibex.db"),
            directory.join("relay/desktop-identity.json"),
        );
        let relay = RelayClientRuntime::with_remote_gateway(dispatcher, gateway.clone()).unwrap();
        let controller = RemoteConnectivityController::with_publication_adapters_at(
            directory,
            gateway.clone(),
            gateway.current_config().service.bind_addr,
            0,
            relay,
            PublicationAdapters {
                tailscale: Arc::new(FakeTailscale::default()),
                direct_probe: direct_probe.clone(),
                relay_probe: Arc::new(FakeRelayProbe::default()),
                lan_probe: direct_probe.clone(),
                lan_advertiser,
                zero_config_lan_advertiser,
            },
        )
        .unwrap();
        *direct_probe.gateway.lock().unwrap() = Some(gateway.clone());
        (controller, gateway)
    }

    fn direct_info(gateway: &RemoteGateway) -> DirectProbeInfo {
        let identity = gateway.identity().unwrap();
        DirectProbeInfo {
            server_id: identity.server_id().to_string(),
            server_identity_public_key: identity.public_key_base64(),
            protocol_range: RemoteProtocolVersionRange::v2(),
            ws_path: "/ws/v2".to_string(),
            pairing_claim_path: "/api/v2/pairing/claim".to_string(),
            lan_pairing_discovery_path: "/api/v2/pairing/lan".to_string(),
            lan_pairing_request_path: "/api/v2/pairing/lan/request".to_string(),
            lan_pairing_status_path: "/api/v2/pairing/lan/status".to_string(),
            ws_ticket_path: "/api/v2/ws-ticket".to_string(),
            deployment_mode: "lan".to_string(),
            tls_policy: "trusted_https_proxy".to_string(),
        }
    }

    #[test]
    fn settings_store_is_atomic_private_and_round_trips_without_secrets() {
        let directory = tempdir().unwrap();
        let store = RemoteConnectivityStore::for_home(directory.path());
        let settings = RemoteConnectivitySettingsV1 {
            desired_enabled: true,
            direct: DirectSettings {
                desired_enabled: true,
                origin: Some("https://desktop.example.test:8443".to_string()),
                ..DirectSettings::default()
            },
            updated_at_ms: 42,
            ..RemoteConnectivitySettingsV1::default()
        };
        store.save(&settings).unwrap();
        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded, settings);
        let text = fs::read_to_string(store.path()).unwrap();
        assert!(!text.contains("private_key"));
        assert!(!text.contains("grant"));
        assert!(!text.contains("challenge"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(fs::metadata(store.path()).unwrap().mode() & 0o077, 0);
        }
    }

    #[test]
    fn settings_without_local_network_flag_remain_backward_compatible() {
        let encoded = serde_json::to_value(RemoteConnectivitySettingsV1::default()).unwrap();
        let mut object = encoded.as_object().unwrap().clone();
        object.remove("localNetworkEnabled");
        let decoded: RemoteConnectivitySettingsV1 =
            serde_json::from_value(serde_json::Value::Object(object)).unwrap();
        assert!(!decoded.local_network_enabled);
        decoded.validate().unwrap();
    }

    #[test]
    fn settings_without_the_local_clients_flag_upgrade_to_enabled() {
        // A settings file written before same-machine client access existed has
        // to read back as enabled, otherwise upgrading keeps the desktop and the
        // TUI on one machine unable to share a runtime — the problem the field
        // exists to solve.
        let encoded = serde_json::to_value(RemoteConnectivitySettingsV1::default()).unwrap();
        let mut object = encoded.as_object().unwrap().clone();
        object.remove("localClientsEnabled");
        let decoded: RemoteConnectivitySettingsV1 =
            serde_json::from_value(serde_json::Value::Object(object)).unwrap();
        assert!(decoded.local_clients_enabled);
        // It must not read as remote reachability: the master switch would then
        // claim this desktop is reachable from outside when nothing is.
        assert!(!decoded.desired_enabled);
        decoded.validate().unwrap();
    }

    #[tokio::test]
    async fn same_machine_clients_listen_by_default_without_remote_access() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let direct = Arc::new(FakeDirectProbe::default());
        let (controller, gateway) = test_controller_with_lan_advertiser(
            directory.path(),
            direct,
            Arc::new(FakeLanAdvertiser::default()),
            Arc::new(FakeZeroConfigLanAdvertiser::default()),
        )
        .await;

        let snapshot = controller.reconcile_on_startup().await.unwrap();

        assert!(!snapshot.desired_enabled);
        assert!(
            snapshot
                .methods
                .iter()
                .all(|method| !method.desired_enabled),
            "no remote method may be switched on by the local listener"
        );
        assert!(
            !snapshot.running,
            "a loopback listener is not remote reachability"
        );
        assert!(snapshot.local_clients.enabled);
        assert!(snapshot.local_clients.listening);
        assert_eq!(
            snapshot
                .local_clients
                .bound_addr
                .map(|address| address.ip()),
            Some(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)),
            "the default bind must not be reachable from the network"
        );
        let info = gateway
            .local_lan_gateway_info()
            .expect("the loopback listener is up");
        assert!(info.bound_addr.ip().is_loopback());

        controller.disable_all().await.unwrap();
        drop(gateway);
    }

    #[tokio::test]
    async fn turning_same_machine_clients_off_closes_the_listener() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let direct = Arc::new(FakeDirectProbe::default());
        let (controller, gateway) = test_controller_with_lan_advertiser(
            directory.path(),
            direct,
            Arc::new(FakeLanAdvertiser::default()),
            Arc::new(FakeZeroConfigLanAdvertiser::default()),
        )
        .await;
        controller.reconcile_on_startup().await.unwrap();
        assert!(gateway.local_lan_gateway_info().is_some());

        let snapshot = controller.set_local_clients_enabled(false).await.unwrap();

        assert!(!snapshot.local_clients.enabled);
        assert!(!snapshot.local_clients.listening);
        assert!(snapshot.local_clients.bound_addr.is_none());
        assert!(
            gateway.local_lan_gateway_info().is_none(),
            "the switch has to close the surface, not just record an intent"
        );
        drop(gateway);
    }

    #[tokio::test]
    async fn local_network_pairing_widens_the_bind_and_giving_it_up_narrows_it_back() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let direct = Arc::new(FakeDirectProbe::default());
        let (controller, gateway) = test_controller_with_lan_advertiser(
            directory.path(),
            direct,
            Arc::new(FakeLanAdvertiser::default()),
            Arc::new(FakeZeroConfigLanAdvertiser::default()),
        )
        .await;
        controller.reconcile_on_startup().await.unwrap();
        assert!(gateway.local_lan_gateway_info().is_some());

        controller
            .start_zero_config_lan_pairing(RemoteDevicePermissionLevel::ReadOnly, 60_000)
            .await
            .unwrap();
        let widened = gateway
            .local_lan_gateway_info()
            .expect("the pairing window keeps the listener up");
        assert_eq!(
            widened.bound_addr.ip(),
            std::net::Ipv4Addr::UNSPECIFIED,
            "a pairing window has to be reachable from the network"
        );

        // Giving up the pairing window must narrow the surface again instead of
        // leaving a wildcard bind behind. (The port is ephemeral in this test;
        // production pins it so a same-machine client's endpoint never moves.)
        let snapshot = controller.disable_all().await.unwrap();
        assert!(!snapshot.desired_enabled);
        assert!(
            snapshot.local_clients.listening,
            "same-machine clients survive disabling remote access"
        );
        let narrowed = gateway
            .local_lan_gateway_info()
            .expect("the listener stays up for same-machine clients");
        assert!(narrowed.bound_addr.ip().is_loopback());
        assert!(!snapshot.running, "nothing remote is left running");
        drop(gateway);
    }

    #[test]
    fn corrupt_settings_are_quarantined_and_never_enabled() {
        let directory = tempdir().unwrap();
        let store = RemoteConnectivityStore::for_home(directory.path());
        fs::create_dir_all(directory.path()).unwrap();
        fs::write(
            store.path(),
            b"{\"desiredEnabled\":true,\"grant\":\"secret\"}",
        )
        .unwrap();
        let loaded = store.load_or_default(10).unwrap();
        assert!(loaded.recovered_corrupt_state);
        assert!(!loaded.settings.desired_enabled);
        assert!(loaded.corrupt_backup_path.unwrap().exists());
    }

    #[test]
    fn unknown_settings_version_is_quarantined_and_fails_closed() {
        let directory = tempdir().unwrap();
        let store = RemoteConnectivityStore::for_home(directory.path());
        let settings = RemoteConnectivitySettingsV1 {
            schema_version: REMOTE_CONNECTIVITY_SCHEMA_VERSION + 1,
            ..RemoteConnectivitySettingsV1::default()
        };
        fs::write(store.path(), serde_json::to_vec(&settings).unwrap()).unwrap();

        let loaded = store.load_or_default(11).unwrap();

        assert!(loaded.recovered_corrupt_state);
        assert!(!loaded.settings.desired_enabled);
        assert!(loaded.corrupt_backup_path.unwrap().exists());
    }

    #[test]
    fn settings_load_rejects_symlinks_directories_fifos_and_oversized_files_and_tightens_mode() {
        let directory = tempdir().unwrap();
        let store = RemoteConnectivityStore::for_home(directory.path());

        // Oversized (> 1 MiB) regular file is rejected as invalid and quarantined.
        let oversized = File::create(store.path()).unwrap();
        oversized
            .set_len((MAX_REMOTE_CONNECTIVITY_SETTINGS_BYTES as u64) + 1)
            .unwrap();
        drop(oversized);
        assert_eq!(
            store.load().unwrap_err().code,
            "remote_connectivity_settings_invalid"
        );
        let recovered = store.load_or_default(100).unwrap();
        assert!(recovered.recovered_corrupt_state);
        assert!(recovered.corrupt_backup_path.unwrap().exists());

        // Directory at settings path is rejected as invalid.
        fs::create_dir(store.path()).unwrap();
        assert_eq!(
            store.load().unwrap_err().code,
            "remote_connectivity_settings_invalid"
        );
        fs::remove_dir(store.path()).unwrap();

        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt as _;
            use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};

            // Symlink at settings path is rejected via O_NOFOLLOW without tightening target.
            let target = directory.path().join("external-settings.json");
            let valid = RemoteConnectivitySettingsV1::default();
            fs::write(&target, serde_json::to_vec(&valid).unwrap()).unwrap();
            fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
            symlink(&target, store.path()).unwrap();
            assert_eq!(
                store.load().unwrap_err().code,
                "remote_connectivity_settings_invalid"
            );
            assert_eq!(
                fs::metadata(&target).unwrap().mode() & 0o777,
                0o644,
                "rejected symlink must not chmod its target"
            );
            fs::remove_file(store.path()).unwrap();

            // FIFO at settings path fails immediately via O_NONBLOCK without hanging.
            let c_path = CString::new(store.path().as_os_str().as_bytes()).unwrap();
            let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
            assert_eq!(rc, 0, "mkfifo should succeed");
            assert_eq!(
                store.load().unwrap_err().code,
                "remote_connectivity_settings_invalid"
            );
            fs::remove_file(store.path()).unwrap();

            // Valid regular file with loose 0o644 permissions is loaded and tightened to 0o600 via fchmod.
            fs::write(store.path(), serde_json::to_vec(&valid).unwrap()).unwrap();
            fs::set_permissions(store.path(), fs::Permissions::from_mode(0o644)).unwrap();
            let loaded = store.load().unwrap().expect("regular settings should load");
            assert_eq!(loaded, valid);
            assert_eq!(fs::metadata(store.path()).unwrap().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn quarantine_invalid_avoids_collisions_and_prunes_to_latest_five_backups() {
        let directory = tempdir().unwrap();
        let store = RemoteConnectivityStore::for_home(directory.path());

        // First quarantine at timestamp 500 uses the primary filename.
        fs::write(store.path(), b"corrupt-a").unwrap();
        let first = store
            .load_or_default(500)
            .unwrap()
            .corrupt_backup_path
            .unwrap();
        assert_eq!(
            first.file_name().and_then(|name| name.to_str()),
            Some("remote-access.invalid-500.json")
        );

        // Second quarantine at the SAME timestamp 500 disambiguates instead of overwriting.
        fs::write(store.path(), b"corrupt-b").unwrap();
        let second = store
            .load_or_default(500)
            .unwrap()
            .corrupt_backup_path
            .unwrap();
        assert_eq!(
            second.file_name().and_then(|name| name.to_str()),
            Some("remote-access.invalid-500-1.json")
        );
        assert_eq!(fs::read(&first).unwrap(), b"corrupt-a");
        assert_eq!(fs::read(&second).unwrap(), b"corrupt-b");

        // Pre-existing directory at remote-access.invalid-600.json does not collide or get deleted.
        let blocking_dir = directory.path().join("remote-access.invalid-600.json");
        fs::create_dir(&blocking_dir).unwrap();
        fs::write(store.path(), b"corrupt-c").unwrap();
        let third = store
            .load_or_default(600)
            .unwrap()
            .corrupt_backup_path
            .unwrap();
        assert_eq!(
            third.file_name().and_then(|name| name.to_str()),
            Some("remote-access.invalid-600-1.json")
        );
        assert!(blocking_dir.is_dir());

        // Additional quarantines prune older regular-file invalid backups to at most 5 retained.
        for ts in [700_i64, 800, 900, 1000, 1100] {
            fs::write(store.path(), format!("corrupt-{ts}")).unwrap();
            let backup = store
                .load_or_default(ts)
                .unwrap()
                .corrupt_backup_path
                .unwrap();
            assert!(backup.is_file());
        }

        let mut remaining_files: Vec<String> = fs::read_dir(directory.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                fs::symlink_metadata(entry.path())
                    .map(|meta| meta.file_type().is_file())
                    .unwrap_or(false)
            })
            .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
            .filter(|name| {
                name.starts_with(INVALID_BACKUP_PREFIX) && name.ends_with(INVALID_BACKUP_SUFFIX)
            })
            .collect();
        remaining_files.sort();
        assert_eq!(
            remaining_files,
            vec![
                "remote-access.invalid-1000.json",
                "remote-access.invalid-1100.json",
                "remote-access.invalid-700.json",
                "remote-access.invalid-800.json",
                "remote-access.invalid-900.json",
            ]
        );
        assert!(
            blocking_dir.is_dir(),
            "pruning must only delete regular files, never directories"
        );
    }

    #[test]
    fn origin_normalization_rejects_secret_bearing_or_non_exact_values() {
        assert_eq!(
            normalize_https_origin("HTTPS://Desktop.Example:443/").unwrap(),
            "https://desktop.example"
        );
        assert_eq!(
            normalize_https_origin("https://[2001:db8::1]:8443").unwrap(),
            "https://[2001:db8::1]:8443"
        );
        for value in [
            "http://desktop.example",
            "https://user:pass@desktop.example",
            "https://desktop.example/path",
            "https://desktop.example/?token=secret",
            "https://desktop.example/#fragment",
        ] {
            assert!(normalize_https_origin(value).is_err(), "{value}");
        }
    }

    #[test]
    fn tailscale_parser_finds_dns_and_routes_without_exposing_json() {
        let status = br#"{
          "BackendState":"Running",
          "Peer":{"peer":{"DNSName":"peer.tailnet.ts.net."}},
          "Self":{"DNSName":"desktop.tailnet.ts.net."}
        }"#;
        let serve = br#"{
          "TCP":{"443":{"HTTPS":true},"8443":{"HTTPS":true}},
          "Web":{"desktop.tailnet.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:1428"}}}}
        }"#;
        let inspection = parse_tailscale_inspection(status, serve).unwrap();
        assert_eq!(
            inspection.dns_name.as_deref(),
            Some("desktop.tailnet.ts.net")
        );
        assert_eq!(inspection.routes.len(), 2);
        assert_eq!(inspection.routes[0].https_port, 443);
        assert_eq!(inspection.routes[0].path, "/");
        assert_eq!(inspection.routes[0].target, DIRECT_LOOPBACK_TARGET);
        assert_eq!(inspection.routes[1].https_port, 8443);
        assert!(inspection.routes[1].target.is_empty());
        assert!(!format!("{inspection:?}").contains("127.0.0.1:1428"));
    }

    #[test]
    fn fallback_port_selection_is_bounded_and_deterministic() {
        let inspection = TailscaleInspection {
            dns_name: None,
            routes: vec![TailscaleRoute {
                origin: "https://desktop.invalid:8443".to_string(),
                https_port: 8443,
                path: "/".to_string(),
                target: DIRECT_LOOPBACK_TARGET.to_string(),
                ownership: RemoteRouteOwnership::External,
            }],
        };
        assert_eq!(first_free_port(&inspection, &(8443..=8445)), Some(8444));
    }

    #[test]
    fn debug_output_does_not_include_process_bytes() {
        let output = ProcessOutput {
            status: Some(1),
            stdout: b"private-cli-output".to_vec(),
            stderr: b"private-error".to_vec(),
        };
        assert!(!format!("{output:?}").contains("private-cli-output"));
        assert!(!format!("{output:?}").contains("private-error"));
        let denied = ProcessOutput {
            status: Some(1),
            stdout: Vec::new(),
            stderr: b"permission denied: sensitive detail".to_vec(),
        };
        let error = tailscale_command_error(&denied, "fallback", "fallback");
        assert_eq!(error.code, "tailscale_permission_denied");
        assert!(!format!("{error:?}").contains("sensitive detail"));
    }

    #[tokio::test]
    async fn default_reconcile_has_no_network_or_process_side_effects() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let tailscale = Arc::new(FakeTailscale::default());
        let direct = Arc::new(FakeDirectProbe::default());
        let relay = Arc::new(FakeRelayProbe::default());
        let (controller, gateway) = test_controller(
            directory.path(),
            tailscale.clone(),
            direct.clone(),
            relay.clone(),
        )
        .await;

        let snapshot = controller.reconcile_on_startup().await.unwrap();

        assert!(!snapshot.desired_enabled);
        assert!(!snapshot.running);
        assert!(!gateway.status().running);
        assert_eq!(tailscale.inspect_calls.load(Ordering::SeqCst), 0);
        assert_eq!(direct.calls.load(Ordering::SeqCst), 0);
        assert_eq!(relay.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn startup_reconcile_preserves_deployment_pairing_routes() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let mut config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:0");
        config
            .pairing_routes
            .direct_candidates
            .push(vibex_core::RemotePairingCandidate {
                transport: vibex_core::RemotePairingTransport::Direct,
                url: "https://vibex.example.com".to_string(),
                relay_room_id: None,
                relay_pc_peer_id: None,
                relay_pc_public_key: None,
            });
        let dispatcher = vibex_remote::RemoteDispatcher::new(
            vibex_remote::RemoteServiceConfig::loopback_disabled(),
        );
        let gateway = RemoteGateway::new(
            config,
            dispatcher.clone(),
            directory.path().join("vibex.db"),
            directory.path().join("relay/desktop-identity.json"),
        );
        let relay = RelayClientRuntime::with_remote_gateway(dispatcher, gateway.clone()).unwrap();
        let controller = RemoteConnectivityController::with_publication_adapters(
            directory.path(),
            gateway.clone(),
            relay,
            Arc::new(FakeTailscale::default()),
            Arc::new(FakeDirectProbe::default()),
            Arc::new(FakeRelayProbe::default()),
        )
        .unwrap();

        let snapshot = controller.reconcile_on_startup().await.unwrap();

        assert!(!snapshot.desired_enabled);
        let routes = gateway.current_config().pairing_routes;
        assert_eq!(
            routes.direct_candidates.len(),
            1,
            "the configured public candidate must survive startup reconciliation"
        );
        assert_eq!(
            routes.direct_candidates[0].url,
            "https://vibex.example.com/"
        );
        assert!(gateway.pairing_routes_available());
    }

    #[tokio::test]
    async fn process_pipe_reader_drains_but_bounds_retained_output() {
        use tokio::io::AsyncWriteExt;

        let (mut writer, reader) = tokio::io::duplex(16 * 1024);
        let write = tokio::spawn(async move {
            writer
                .write_all(&vec![b'x'; MAX_PROCESS_OUTPUT_BYTES + 17])
                .await
                .unwrap();
            writer.shutdown().await.unwrap();
        });
        let (output, truncated) = read_bounded_process_pipe(reader).await.unwrap();
        write.await.unwrap();

        assert_eq!(output.len(), MAX_PROCESS_OUTPUT_BYTES);
        assert!(truncated);
    }

    #[tokio::test]
    async fn duplicate_direct_actions_are_serialized_and_publish_one_candidate() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let tailscale = Arc::new(FakeTailscale::default());
        let direct = Arc::new(FakeDirectProbe::default());
        let relay = Arc::new(FakeRelayProbe::default());
        let (controller, gateway) =
            test_controller(directory.path(), tailscale, direct.clone(), relay).await;
        *direct.info.lock().unwrap() = Some(direct_info(&gateway));

        let first = controller.clone();
        let second = controller.clone();
        let (first, second) = tokio::join!(
            first.enable_direct("https://desktop.example.test"),
            second.enable_direct("https://desktop.example.test")
        );
        first.unwrap();
        second.unwrap();

        let snapshot = controller.snapshot().await;
        assert_eq!(snapshot.direct_route_count, 1);
        assert!(snapshot.gateway_running);
        assert_eq!(direct.calls.load(Ordering::SeqCst), 2);
        assert_eq!(direct.max_active.load(Ordering::SeqCst), 1);
        assert_eq!(
            controller
                .gateway()
                .current_config()
                .pairing_routes
                .direct_candidates
                .len(),
            1
        );
        controller
            .disable_method(RemoteConnectivityMethod::Direct)
            .await
            .unwrap();
        assert!(!gateway.status().running);
    }

    #[tokio::test]
    async fn lan_pairing_advertisement_follows_window_lifecycle() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let direct = Arc::new(FakeDirectProbe::default());
        let advertiser = Arc::new(FakeLanAdvertiser::default());
        let (controller, gateway) = test_controller_with_lan_advertiser(
            directory.path(),
            direct.clone(),
            advertiser.clone(),
            Arc::new(FakeZeroConfigLanAdvertiser::default()),
        )
        .await;
        *direct.info.lock().unwrap() = Some(direct_info(&gateway));
        controller
            .enable_direct("https://desktop.example.test")
            .await
            .unwrap();

        let window = controller
            .start_lan_pairing_window(RemoteDevicePermissionLevel::ReadOnly, 60_000)
            .await
            .unwrap();
        let advertisements = advertiser.advertisements.lock().unwrap();
        assert_eq!(
            advertisements.as_slice(),
            std::slice::from_ref(&window.advertisement)
        );
        let encoded = serde_json::to_string(&advertisements[0]).unwrap();
        assert!(!encoded.contains("offer"));
        assert!(!encoded.contains("challenge"));
        assert!(!encoded.contains("requestSecret"));
        drop(advertisements);

        controller.cancel_lan_pairing_window().unwrap();
        assert!(advertiser.stop_calls.load(Ordering::SeqCst) >= 1);
        assert_eq!(
            controller.lan_pairing_window_status().unwrap_err().code,
            "remote_lan_pairing_window_unavailable"
        );
    }

    #[tokio::test]
    async fn zero_config_pairing_advertisement_and_listener_follow_window_lifecycle() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let direct = Arc::new(FakeDirectProbe::default());
        let advertiser = Arc::new(FakeZeroConfigLanAdvertiser::default());
        let (controller, gateway) = test_controller_with_lan_advertiser(
            directory.path(),
            direct.clone(),
            Arc::new(FakeLanAdvertiser::default()),
            advertiser.clone(),
        )
        .await;

        let window = controller
            .start_zero_config_lan_pairing(RemoteDevicePermissionLevel::ReadOnly, 60_000)
            .await
            .unwrap();
        let listener = gateway.zero_config_lan_pairing_listener_addr().unwrap();
        {
            let advertisements = advertiser.advertisements.lock().unwrap();
            assert_eq!(advertisements.len(), 1);
            assert_eq!(advertisements[0].local_port, listener.port());
            assert_eq!(advertisements[0].server_id, window.discovery.server_id);
            assert_eq!(
                advertisements[0].server_identity_public_key,
                window.discovery.server_identity_public_key
            );
            let encoded = serde_json::to_string(&advertisements[0]).unwrap();
            assert!(!encoded.contains("challenge"));
            assert!(!encoded.contains("requestSecret"));
        }
        let persisted = controller.store().load().unwrap().unwrap();
        assert!(persisted.local_network_enabled);
        assert!(persisted.desired_enabled);
        assert!(!persisted.direct.desired_enabled);
        assert!(!persisted.tailscale.desired_enabled);
        assert!(!persisted.relay.desired_enabled);
        assert!(gateway.local_lan_gateway_info().is_some());

        controller.cancel_zero_config_lan_pairing().await.unwrap();
        assert!(advertiser.stop_calls.load(Ordering::SeqCst) >= 1);
        assert!(gateway.zero_config_lan_pairing_listener_addr().is_none());
        assert_eq!(
            controller
                .zero_config_lan_pairing_window_status()
                .unwrap_err()
                .code,
            "remote_lan_pairing_window_unavailable"
        );
        assert!(gateway.local_lan_gateway_info().is_some());
        controller.disable_all().await.unwrap();
        // Disabling remote access narrows the listener back to this machine
        // instead of tearing it down: same-machine clients are not remote
        // access, so the desktop keeps serving `vibex tui` here.
        let narrowed = gateway
            .local_lan_gateway_info()
            .expect("the loopback listener stays up");
        assert!(narrowed.bound_addr.ip().is_loopback());
    }

    #[tokio::test]
    async fn zero_config_pairing_persistence_failure_rolls_back_local_network_state() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let (controller, gateway) = test_controller_with_lan_advertiser(
            directory.path(),
            Arc::new(FakeDirectProbe::default()),
            Arc::new(FakeLanAdvertiser::default()),
            Arc::new(FakeZeroConfigLanAdvertiser::default()),
        )
        .await;
        fs::create_dir(controller.store().path()).unwrap();

        let error = controller
            .start_zero_config_lan_pairing(RemoteDevicePermissionLevel::ReadOnly, 60_000)
            .await
            .unwrap_err();

        assert_eq!(error.code, "remote_connectivity_settings_commit_failed");
        let snapshot = controller.snapshot().await;
        assert!(!snapshot.desired_enabled);
        assert!(!snapshot.running);
        // The window never opened, so the bind goes back to the audience the
        // stored settings describe instead of staying wide or being torn down.
        let narrowed = gateway
            .local_lan_gateway_info()
            .expect("the loopback listener is restored");
        assert!(narrowed.bound_addr.ip().is_loopback());
        assert!(gateway.zero_config_lan_pairing_listener_addr().is_none());
    }

    #[tokio::test]
    async fn disable_all_persistence_failure_preserves_local_network_state() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let (controller, gateway) = test_controller_with_lan_advertiser(
            directory.path(),
            Arc::new(FakeDirectProbe::default()),
            Arc::new(FakeLanAdvertiser::default()),
            Arc::new(FakeZeroConfigLanAdvertiser::default()),
        )
        .await;
        controller
            .start_zero_config_lan_pairing(RemoteDevicePermissionLevel::ReadOnly, 60_000)
            .await
            .unwrap();
        controller.cancel_zero_config_lan_pairing().await.unwrap();
        fs::remove_file(controller.store().path()).unwrap();
        fs::create_dir(controller.store().path()).unwrap();

        let error = controller.disable_all().await.unwrap_err();

        assert_eq!(error.code, "remote_connectivity_settings_commit_failed");
        let snapshot = controller.snapshot().await;
        assert!(snapshot.desired_enabled);
        assert!(snapshot.running);
        assert!(gateway.local_lan_gateway_info().is_some());

        fs::remove_dir(controller.store().path()).unwrap();
        controller.disable_all().await.unwrap();
    }

    #[tokio::test]
    async fn startup_restores_persisted_local_network_without_other_routes() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let first_direct = Arc::new(FakeDirectProbe::default());
        let (first, first_gateway) = test_controller_with_lan_advertiser(
            directory.path(),
            first_direct,
            Arc::new(FakeLanAdvertiser::default()),
            Arc::new(FakeZeroConfigLanAdvertiser::default()),
        )
        .await;
        first
            .start_zero_config_lan_pairing(RemoteDevicePermissionLevel::ReadOnly, 60_000)
            .await
            .unwrap();
        first.cancel_zero_config_lan_pairing().await.unwrap();
        first_gateway.stop_local_lan_gateway().await;
        drop(first);
        drop(first_gateway);

        let second_direct = Arc::new(FakeDirectProbe::default());
        let (second, second_gateway) = test_controller_with_lan_advertiser(
            directory.path(),
            second_direct,
            Arc::new(FakeLanAdvertiser::default()),
            Arc::new(FakeZeroConfigLanAdvertiser::default()),
        )
        .await;
        let snapshot = second.reconcile_on_startup().await.unwrap();

        assert!(snapshot.desired_enabled);
        assert!(snapshot.running);
        assert!(second_gateway.local_lan_gateway_info().is_some());
        assert!(
            snapshot
                .methods
                .iter()
                .all(|method| !method.desired_enabled)
        );
        second.disable_all().await.unwrap();
    }

    #[tokio::test]
    async fn claimed_offer_records_only_the_entry_that_completed_pairing() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let tailscale = Arc::new(FakeTailscale::default());
        let direct = Arc::new(FakeDirectProbe::default());
        let relay = Arc::new(FakeRelayProbe::default());
        let (controller, gateway) =
            test_controller(directory.path(), tailscale, direct.clone(), relay).await;
        *direct.info.lock().unwrap() = Some(direct_info(&gateway));
        controller
            .enable_direct("https://direct.example.test")
            .await
            .unwrap();
        assert_eq!(
            controller.snapshot().await.last_successful_pairing_entry,
            None,
            "enabling a route must not change the pairing preference"
        );

        let response = controller
            .create_pairing_offer(RemoteDevicePermissionLevel::ReadOnly, 90_000)
            .unwrap();
        let offer_id = response.offer.summary.offer_id.clone();
        let debug = format!("{response:?}");
        assert!(!debug.contains(&response.offer.one_time_challenge));
        assert!(!debug.contains(&response.launch_fragment));
        assert!(
            controller
                .pairing_offer_status(&offer_id)
                .unwrap()
                .claimed_device_id
                .is_none()
        );
        assert_eq!(
            controller
                .record_claimed_pairing_entry(&offer_id, RemoteConnectivityMethod::Direct)
                .await
                .unwrap_err()
                .code,
            "remote_pairing_offer_not_claimed"
        );
        assert_eq!(
            controller.snapshot().await.last_successful_pairing_entry,
            None
        );

        let claim = RemoteClaimPairingOfferRequest {
            offer_id: offer_id.clone(),
            one_time_challenge: response.offer.one_time_challenge,
            expected_server_id: response.offer.summary.server_id,
            expected_server_identity_public_key: response.offer.summary.server_identity_public_key,
            display_name: "Pairing integration phone".to_string(),
            device_identity_public_key: URL_SAFE_NO_PAD.encode([7_u8; 32]),
            claim_nonce: "pairing-integration-claim-nonce".to_string(),
        };
        let challenge = claim.one_time_challenge.clone();
        assert!(!format!("{claim:?}").contains(&challenge));
        let claimed = gateway.relay_claim_pairing_offer(claim).unwrap();
        assert_eq!(
            controller
                .pairing_offer_status(&offer_id)
                .unwrap()
                .claimed_device_id,
            Some(claimed.device.device_id)
        );

        let snapshot = controller
            .record_claimed_pairing_entry(&offer_id, RemoteConnectivityMethod::Direct)
            .await
            .unwrap();
        assert_eq!(
            snapshot.last_successful_pairing_entry,
            Some(RemoteConnectivityMethod::Direct)
        );
        assert_eq!(
            RemoteConnectivityStore::for_home(directory.path())
                .load()
                .unwrap()
                .unwrap()
                .last_successful_pairing_entry,
            Some(RemoteConnectivityMethod::Direct)
        );
    }

    #[tokio::test]
    async fn relay_route_only_update_does_not_restart_the_direct_gateway() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let tailscale = Arc::new(FakeTailscale::default());
        let direct = Arc::new(FakeDirectProbe::default());
        let relay = Arc::new(FakeRelayProbe::default());
        let (controller, gateway) =
            test_controller(directory.path(), tailscale, direct.clone(), relay).await;
        *direct.info.lock().unwrap() = Some(direct_info(&gateway));
        controller
            .enable_direct("https://direct.example.test")
            .await
            .unwrap();
        let before = gateway.status();
        let mut routes = controller.aggregate_routes().await;
        routes.relay_candidate = Some(RemotePairingCandidate {
            transport: RemotePairingTransport::SelfHostedRelay,
            url: "https://relay.example.test".to_string(),
            relay_room_id: Some(RelayRoomId::new()),
            relay_pc_peer_id: Some(RelayPeerId::new()),
            relay_pc_public_key: Some("relay-public-key".to_string()),
        });

        controller
            .configure_gateway(
                routes,
                vec!["https://direct.example.test".to_string()],
                true,
            )
            .await
            .unwrap();

        let after = gateway.status();
        assert_eq!(after.bound_addr, before.bound_addr);
        assert_eq!(after.session_epoch, before.session_epoch);
        assert!(
            gateway
                .current_config()
                .pairing_routes
                .relay_candidate
                .is_some()
        );
        let config = gateway.current_config();
        assert!(
            config
                .allowed_origins
                .contains(&"https://localhost".to_string())
        );
        assert!(!config.allowed_hosts.contains(&"localhost".to_string()));
        controller
            .disable_method(RemoteConnectivityMethod::Direct)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn tailscale_conflict_requires_confirmation_and_preserves_direct_route() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let tailscale = Arc::new(FakeTailscale {
            inspection: Mutex::new(TailscaleInspection {
                dns_name: Some("desktop.tailnet.ts.net".to_string()),
                routes: vec![TailscaleRoute {
                    origin: "https://desktop.tailnet.ts.net".to_string(),
                    https_port: 443,
                    path: "/".to_string(),
                    target: "http://127.0.0.1:9000".to_string(),
                    ownership: RemoteRouteOwnership::External,
                }],
            }),
            ..FakeTailscale::default()
        });
        let direct = Arc::new(FakeDirectProbe::default());
        let relay = Arc::new(FakeRelayProbe::default());
        let (controller, gateway) =
            test_controller(directory.path(), tailscale.clone(), direct.clone(), relay).await;
        *direct.info.lock().unwrap() = Some(direct_info(&gateway));
        controller
            .enable_direct("https://direct.example.test")
            .await
            .unwrap();

        let confirmation = controller.enable_tailscale(None).await.unwrap();
        let method = confirmation
            .method(RemoteConnectivityMethod::TailscaleServe)
            .unwrap();
        assert_eq!(method.state, RemoteMethodState::ConfirmationNeeded);
        assert_eq!(method.https_port, Some(8443));
        assert!(
            confirmation
                .method(RemoteConnectivityMethod::Direct)
                .unwrap()
                .candidate_available
        );
        assert!(tailscale.create_calls.lock().unwrap().is_empty());

        let online = controller.enable_tailscale(Some(8443)).await.unwrap();
        assert_eq!(online.direct_route_count, 2);
        assert_eq!(
            online
                .method(RemoteConnectivityMethod::TailscaleServe)
                .unwrap()
                .ownership,
            RemoteRouteOwnership::DesktopCreated
        );
        assert_eq!(*tailscale.create_calls.lock().unwrap(), vec![8443]);

        let direct_only = controller
            .disable_method(RemoteConnectivityMethod::TailscaleServe)
            .await
            .unwrap();
        assert_eq!(direct_only.direct_route_count, 1);
        assert!(direct_only.gateway_running);
        assert_eq!(*tailscale.remove_calls.lock().unwrap(), vec![8443]);
        let inspection = tailscale.inspection.lock().await.clone();
        assert_eq!(inspection.routes.len(), 1);
        assert_eq!(inspection.routes[0].target, "http://127.0.0.1:9000");

        controller
            .disable_method(RemoteConnectivityMethod::Direct)
            .await
            .unwrap();
        assert!(!gateway.status().running);
    }

    #[tokio::test]
    async fn existing_exact_tailscale_handler_is_external_and_never_removed() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let tailscale = Arc::new(FakeTailscale {
            inspection: Mutex::new(TailscaleInspection {
                dns_name: Some("desktop.tailnet.ts.net".to_string()),
                routes: vec![TailscaleRoute {
                    origin: "https://desktop.tailnet.ts.net".to_string(),
                    https_port: 443,
                    path: "/".to_string(),
                    target: DIRECT_LOOPBACK_TARGET.to_string(),
                    ownership: RemoteRouteOwnership::External,
                }],
            }),
            ..FakeTailscale::default()
        });
        let direct = Arc::new(FakeDirectProbe::default());
        let relay = Arc::new(FakeRelayProbe::default());
        let (controller, gateway) =
            test_controller(directory.path(), tailscale.clone(), direct.clone(), relay).await;
        *direct.info.lock().unwrap() = Some(direct_info(&gateway));

        let snapshot = controller.enable_tailscale(None).await.unwrap();
        assert_eq!(
            *direct.policies.lock().unwrap(),
            vec![DirectProbeProxyPolicy::Bypass]
        );
        assert_eq!(
            snapshot
                .method(RemoteConnectivityMethod::TailscaleServe)
                .unwrap()
                .ownership,
            RemoteRouteOwnership::External
        );
        controller
            .disable_method(RemoteConnectivityMethod::TailscaleServe)
            .await
            .unwrap();
        assert!(tailscale.remove_calls.lock().unwrap().is_empty());
        assert_eq!(tailscale.inspection.lock().await.routes.len(), 1);
    }

    #[tokio::test]
    async fn direct_publication_selects_proxy_policy_from_the_origin() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        for (origin, expected_policy) in [
            (
                "https://direct.example.test",
                DirectProbeProxyPolicy::System,
            ),
            ("https://100.78.36.59", DirectProbeProxyPolicy::Bypass),
            (
                "https://desktop.tailnet.ts.net:8443",
                DirectProbeProxyPolicy::Bypass,
            ),
        ] {
            let directory = tempdir().unwrap();
            let tailscale = Arc::new(FakeTailscale::default());
            let direct = Arc::new(FakeDirectProbe::default());
            let relay = Arc::new(FakeRelayProbe::default());
            let (controller, gateway) =
                test_controller(directory.path(), tailscale, direct.clone(), relay).await;
            *direct.info.lock().unwrap() = Some(direct_info(&gateway));

            controller.enable_direct(origin).await.unwrap();

            assert_eq!(
                *direct.policies.lock().unwrap(),
                vec![expected_policy],
                "unexpected proxy policy for {origin}"
            );
            controller
                .disable_method(RemoteConnectivityMethod::Direct)
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn repair_of_interrupted_tailscale_disable_finishes_cleanup_without_reenabling() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let store = RemoteConnectivityStore::for_home(directory.path());
        let origin = "https://desktop.tailnet.ts.net:8443".to_string();
        let settings = RemoteConnectivitySettingsV1 {
            tailscale: TailscaleSettings {
                origin: Some(origin.clone()),
                https_port: Some(8443),
                ownership: RemoteRouteOwnership::DesktopCreated,
                ..TailscaleSettings::default()
            },
            ..RemoteConnectivitySettingsV1::default()
        };
        store.save(&settings).unwrap();
        let tailscale = Arc::new(FakeTailscale {
            inspection: Mutex::new(TailscaleInspection {
                dns_name: Some("desktop.tailnet.ts.net".to_string()),
                routes: vec![TailscaleRoute {
                    origin,
                    https_port: 8443,
                    path: "/".to_string(),
                    target: DIRECT_LOOPBACK_TARGET.to_string(),
                    ownership: RemoteRouteOwnership::External,
                }],
            }),
            ..FakeTailscale::default()
        });
        let direct = Arc::new(FakeDirectProbe::default());
        let relay = Arc::new(FakeRelayProbe::default());
        let (controller, _) =
            test_controller(directory.path(), tailscale.clone(), direct, relay).await;

        let snapshot = controller
            .repair_method(RemoteConnectivityMethod::TailscaleServe)
            .await
            .unwrap();

        assert!(!snapshot.desired_enabled);
        assert_eq!(*tailscale.remove_calls.lock().unwrap(), vec![8443]);
        assert!(tailscale.create_calls.lock().unwrap().is_empty());
        assert!(tailscale.inspection.lock().await.routes.is_empty());
        let persisted = store.load().unwrap().unwrap();
        assert_eq!(persisted.tailscale.ownership, RemoteRouteOwnership::None);
        assert!(persisted.tailscale.origin.is_none());
        assert!(persisted.tailscale.https_port.is_none());
    }

    #[tokio::test]
    async fn startup_reconcile_completes_interrupted_direct_transition() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let store = RemoteConnectivityStore::for_home(directory.path());
        let settings = RemoteConnectivitySettingsV1 {
            desired_enabled: true,
            generation: 7,
            direct: DirectSettings {
                desired_enabled: true,
                origin: Some("https://direct.example.test".to_string()),
                transition: Some(RemoteTransitionRecord {
                    kind: RemoteTransitionKind::Enabling,
                    generation: 7,
                    started_at_ms: 10,
                }),
            },
            ..RemoteConnectivitySettingsV1::default()
        };
        store.save(&settings).unwrap();
        let tailscale = Arc::new(FakeTailscale::default());
        let direct = Arc::new(FakeDirectProbe::default());
        let relay = Arc::new(FakeRelayProbe::default());
        let (controller, gateway) =
            test_controller(directory.path(), tailscale, direct.clone(), relay).await;
        *direct.info.lock().unwrap() = Some(direct_info(&gateway));

        let snapshot = controller.reconcile_on_startup().await.unwrap();
        assert_eq!(
            snapshot
                .method(RemoteConnectivityMethod::Direct)
                .unwrap()
                .state,
            RemoteMethodState::Online
        );
        assert!(store.load().unwrap().unwrap().direct.transition.is_none());
        controller
            .disable_method(RemoteConnectivityMethod::Direct)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn startup_reconcile_withholds_candidate_when_reconciled_state_cannot_persist() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let store = RemoteConnectivityStore::for_home(directory.path());
        let settings = RemoteConnectivitySettingsV1 {
            desired_enabled: true,
            generation: 1,
            direct: DirectSettings {
                desired_enabled: true,
                origin: Some("https://direct.example.test".to_string()),
                transition: Some(RemoteTransitionRecord {
                    kind: RemoteTransitionKind::Enabling,
                    generation: 1,
                    started_at_ms: 10,
                }),
            },
            ..RemoteConnectivitySettingsV1::default()
        };
        store.save(&settings).unwrap();
        let tailscale = Arc::new(FakeTailscale::default());
        let direct = Arc::new(FakeDirectProbe::default());
        let relay = Arc::new(FakeRelayProbe::default());
        let (controller, gateway) =
            test_controller(directory.path(), tailscale, direct.clone(), relay).await;
        *direct.info.lock().unwrap() = Some(direct_info(&gateway));
        fs::remove_file(store.path()).unwrap();
        fs::create_dir(store.path()).unwrap();

        let snapshot = controller.reconcile_on_startup().await.unwrap();
        let method = snapshot.method(RemoteConnectivityMethod::Direct).unwrap();

        assert_eq!(method.state, RemoteMethodState::Error);
        assert_eq!(
            method.error_code.as_deref(),
            Some("remote_connectivity_settings_commit_failed")
        );
        assert_eq!(method.recovery_action, RemoteRecoveryAction::Retry);
        assert!(!method.candidate_available);
        assert!(!snapshot.gateway_running);
    }

    #[tokio::test]
    async fn explicit_enable_withholds_candidate_when_validated_state_cannot_persist() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let store = RemoteConnectivityStore::for_home(directory.path());
        let tailscale = Arc::new(FakeTailscale::default());
        let direct = Arc::new(FakeDirectProbe::default());
        let relay = Arc::new(FakeRelayProbe::default());
        let (controller, gateway) =
            test_controller(directory.path(), tailscale, direct.clone(), relay).await;
        *direct.info.lock().unwrap() = Some(direct_info(&gateway));

        let store_path = store.path().to_path_buf();
        *direct.on_probe.lock().unwrap() = Some(Box::new(move || {
            fs::remove_file(&store_path).unwrap();
            fs::create_dir(&store_path).unwrap();
        }));
        let error = controller
            .enable_direct("https://direct.example.test")
            .await
            .unwrap_err();

        assert_eq!(error.code, "remote_connectivity_settings_commit_failed");
        let snapshot = controller.snapshot().await;
        let method = snapshot.method(RemoteConnectivityMethod::Direct).unwrap();
        assert_eq!(method.state, RemoteMethodState::Error);
        assert!(!method.candidate_available);
        assert!(!snapshot.gateway_running);
    }

    #[test]
    fn relay_publication_requires_transport_capabilities() {
        let mut info = RelayPublicationInfo {
            protocol_version: RelayProtocolVersion::foundation(),
            features: RelayPublicationFeatures {
                pc_websocket: true,
                device_websocket: true,
                websocket_frames: true,
                http_pair_bridge: true,
                phone_live_preview: true,
            },
            traffic_quota: RelayTrafficQuotaStatus::default(),
        };
        validate_relay_transport_capabilities(&info).unwrap();
        info.traffic_quota.exceeded = true;
        assert_eq!(
            validate_relay_transport_capabilities(&info)
                .unwrap_err()
                .code,
            RelayErrorCode::TrafficLimitExceeded.as_str()
        );
        info.traffic_quota.exceeded = false;
        info.features.websocket_frames = false;
        assert_eq!(
            validate_relay_transport_capabilities(&info)
                .unwrap_err()
                .code,
            "relay_transport_unavailable"
        );
    }

    #[test]
    fn relay_publication_defaults_phone_live_preview_true_for_older_servers() {
        let parsed: RelayPublicationInfo = serde_json::from_value(serde_json::json!({
            "protocolVersion": { "major": 0, "minor": 5 },
            "features": {
                "pcWebsocket": true,
                "deviceWebsocket": true,
                "websocketFrames": true,
                "httpPairBridge": true
            }
        }))
        .unwrap();
        assert!(parsed.features.phone_live_preview);

        let restricted: RelayPublicationInfo = serde_json::from_value(serde_json::json!({
            "protocolVersion": { "major": 0, "minor": 5 },
            "features": {
                "pcWebsocket": true,
                "deviceWebsocket": true,
                "websocketFrames": true,
                "httpPairBridge": true,
                "phoneLivePreview": false
            }
        }))
        .unwrap();
        assert!(!restricted.features.phone_live_preview);
    }

    #[tokio::test]
    async fn enable_relay_rejects_exhausted_traffic_quota_and_probe_reports_it() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let tailscale = Arc::new(FakeTailscale::default());
        let direct = Arc::new(FakeDirectProbe::default());
        let relay = Arc::new(FakeRelayProbe::default());
        *relay.info.lock().unwrap() = Some(RelayPublicationInfo {
            protocol_version: RelayProtocolVersion::foundation(),
            features: RelayPublicationFeatures {
                pc_websocket: true,
                device_websocket: true,
                websocket_frames: true,
                http_pair_bridge: true,
                phone_live_preview: true,
            },
            traffic_quota: RelayTrafficQuotaStatus {
                enabled: true,
                mode: Some(vibex_core::RelayTrafficLimitMode::Monthly),
                limit_bytes: Some(1_000),
                used_bytes: 1_000,
                exceeded: true,
                period: Some("2026-11".to_string()),
                ..RelayTrafficQuotaStatus::default()
            },
        });
        let (controller, _gateway) =
            test_controller(directory.path(), tailscale, direct, relay).await;

        let probed = controller
            .probe_relay_info(vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN)
            .await
            .unwrap();
        assert!(probed.traffic_quota.exceeded);

        let err = controller
            .enable_relay(vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN)
            .await
            .unwrap_err();
        assert_eq!(err.code, RelayErrorCode::TrafficLimitExceeded.as_str());

        let snapshot = controller.snapshot().await;
        let method = snapshot
            .method(RemoteConnectivityMethod::SelfHostedRelay)
            .unwrap();
        assert_eq!(method.state, RemoteMethodState::Error);
        assert_eq!(
            method.error_code.as_deref(),
            Some(RelayErrorCode::TrafficLimitExceeded.as_str())
        );
        assert!(!method.candidate_available);
    }

    #[tokio::test]
    async fn tailscale_cli_uses_read_only_inspection_and_fixed_arguments() {
        let runner = FakeRunner {
            calls: StdMutex::new(Vec::new()),
            responses: StdMutex::new(vec![
                ProcessOutput {
                    status: Some(0),
                    stdout: br#"{"Web":{"HTTPS":443,"Proxy":"http://127.0.0.1:1428"}}"#.to_vec(),
                    stderr: Vec::new(),
                },
                ProcessOutput {
                    status: Some(0),
                    stdout: br#"{"DNSName":"desktop.tailnet.ts.net"}"#.to_vec(),
                    stderr: Vec::new(),
                },
            ]),
        };
        let cli = TailscaleCli::with_runner(runner);
        let inspection = cli.inspect().await.unwrap();
        assert_eq!(inspection.routes.len(), 1);
        let calls = cli.runner.calls.lock().unwrap().clone();
        assert_eq!(
            calls[0],
            (
                "tailscale".to_string(),
                vec!["status".to_string(), "--json".to_string()]
            )
        );
        assert_eq!(
            calls[1],
            (
                "tailscale".to_string(),
                vec![
                    "serve".to_string(),
                    "status".to_string(),
                    "--json".to_string()
                ]
            )
        );
        assert!(
            calls
                .iter()
                .all(|(_, args)| !args.iter().any(|arg| arg == "reset" || arg == "clear"))
        );
    }

    #[tokio::test]
    async fn tailscale_cli_create_and_remove_use_exact_mutation_arguments() {
        let status = br#"{"BackendState":"Running","Self":{"DNSName":"desktop.tailnet.ts.net."}}"#;
        let empty_serve = br#"{"TCP":{},"Web":{}}"#;
        let configured_serve = br#"{
          "TCP":{"8443":{"HTTPS":true}},
          "Web":{"desktop.tailnet.ts.net:8443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:1428"}}}}
        }"#;
        let create_runner = FakeRunner {
            calls: StdMutex::new(Vec::new()),
            responses: StdMutex::new(vec![
                successful_process(configured_serve),
                successful_process(status),
                successful_process(b""),
                successful_process(empty_serve),
                successful_process(status),
            ]),
        };
        let create_cli = TailscaleCli::with_runner(create_runner);

        let route = create_cli
            .create(8443, DIRECT_LOOPBACK_TARGET)
            .await
            .unwrap();

        assert_eq!(route.ownership, RemoteRouteOwnership::DesktopCreated);
        assert_eq!(route.https_port, 8443);
        let create_calls = create_cli.runner.calls.lock().unwrap().clone();
        assert_eq!(
            create_calls[2],
            (
                "tailscale".to_string(),
                vec![
                    "serve".to_string(),
                    "--bg".to_string(),
                    "--https=8443".to_string(),
                    DIRECT_LOOPBACK_TARGET.to_string()
                ]
            )
        );
        assert_eq!(create_calls.len(), 5);

        let remove_runner = FakeRunner {
            calls: StdMutex::new(Vec::new()),
            responses: StdMutex::new(vec![
                successful_process(empty_serve),
                successful_process(status),
                successful_process(b""),
                successful_process(configured_serve),
                successful_process(status),
            ]),
        };
        let remove_cli = TailscaleCli::with_runner(remove_runner);

        remove_cli.remove_owned(&route).await.unwrap();

        let remove_calls = remove_cli.runner.calls.lock().unwrap().clone();
        assert_eq!(
            remove_calls[2],
            (
                "tailscale".to_string(),
                vec![
                    "serve".to_string(),
                    "--https=8443".to_string(),
                    "off".to_string()
                ]
            )
        );
        assert_eq!(remove_calls.len(), 5);
    }

    #[tokio::test]
    async fn tailscale_cli_refuses_to_remove_a_port_with_sibling_handlers() {
        let status = br#"{"BackendState":"Running","Self":{"DNSName":"desktop.tailnet.ts.net."}}"#;
        let sibling_serve = br#"{
          "TCP":{"8443":{"HTTPS":true}},
          "Web":{"desktop.tailnet.ts.net:8443":{"Handlers":{
            "/":{"Proxy":"http://127.0.0.1:1428"},
            "/admin":{"Proxy":"http://127.0.0.1:9000"}
          }}}
        }"#;
        let runner = FakeRunner {
            calls: StdMutex::new(Vec::new()),
            responses: StdMutex::new(vec![
                successful_process(sibling_serve),
                successful_process(status),
            ]),
        };
        let cli = TailscaleCli::with_runner(runner);
        let route = TailscaleRoute {
            origin: "https://desktop.tailnet.ts.net:8443".to_string(),
            https_port: 8443,
            path: "/".to_string(),
            target: DIRECT_LOOPBACK_TARGET.to_string(),
            ownership: RemoteRouteOwnership::DesktopCreated,
        };

        let error = cli.remove_owned(&route).await.unwrap_err();

        assert_eq!(error.code, "tailscale_route_ownership_mismatch");
        let calls = cli.runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert!(
            calls
                .iter()
                .all(|(_, args)| !args.iter().any(|arg| arg == "off"))
        );
    }

    #[tokio::test]
    async fn tailscale_cli_treats_an_already_absent_owned_route_as_removed() {
        let status = br#"{"BackendState":"Running","Self":{"DNSName":"desktop.tailnet.ts.net."}}"#;
        let runner = FakeRunner {
            calls: StdMutex::new(Vec::new()),
            responses: StdMutex::new(vec![
                successful_process(br#"{"TCP":{},"Web":{}}"#),
                successful_process(status),
            ]),
        };
        let cli = TailscaleCli::with_runner(runner);
        let route = TailscaleRoute {
            origin: "https://desktop.tailnet.ts.net:8443".to_string(),
            https_port: 8443,
            path: "/".to_string(),
            target: DIRECT_LOOPBACK_TARGET.to_string(),
            ownership: RemoteRouteOwnership::DesktopCreated,
        };

        cli.remove_owned(&route).await.unwrap();

        let calls = cli.runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert!(
            calls
                .iter()
                .all(|(_, args)| !args.iter().any(|arg| arg == "off"))
        );
    }

    #[tokio::test]
    async fn headless_reconcile_on_startup_preserves_gateway_when_adopting_desktop_remote_access() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();

        // Persist a desktop `remote-access.json` with Tailscale desired and
        // local clients enabled — the exact shape a headless SSH server sees
        // when adopting an existing desktop home such as `~/.vibex/desktop-rc`.
        let desktop_settings = RemoteConnectivitySettingsV1 {
            desired_enabled: true,
            local_network_enabled: false,
            local_clients_enabled: true,
            generation: 5,
            tailscale: TailscaleSettings {
                desired_enabled: true,
                origin: None,
                https_port: None,
                loopback_target: DIRECT_LOOPBACK_TARGET.to_string(),
                ownership: RemoteRouteOwnership::None,
                transition: None,
            },
            ..RemoteConnectivitySettingsV1::default()
        };
        let store = RemoteConnectivityStore::for_home(directory.path());
        store.save(&desktop_settings).unwrap();
        let raw_before = fs::read_to_string(store.path()).unwrap();

        let dispatcher = vibex_remote::RemoteDispatcher::new(
            vibex_remote::RemoteServiceConfig::loopback_disabled(),
        );
        let mut gateway_config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:0");
        gateway_config.server_kind = vibex_core::RemoteServerKind::Headless;
        gateway_config.tls_policy = RemoteGatewayTlsPolicy::PinnedCertificate;
        gateway_config
            .pairing_routes
            .direct_candidates
            .push(RemotePairingCandidate {
                transport: RemotePairingTransport::Direct,
                url: "https://headless.example:8765".to_string(),
                relay_room_id: None,
                relay_pc_peer_id: None,
                relay_pc_public_key: None,
            });
        let gateway = RemoteGateway::new(
            gateway_config,
            dispatcher.clone(),
            directory.path().join("vibex.db"),
            directory.path().join("relay/desktop-identity.json"),
        );
        let bound_before = gateway
            .start()
            .await
            .unwrap()
            .expect("headless gateway must bind");
        let relay = RelayClientRuntime::with_remote_gateway(dispatcher, gateway.clone()).unwrap();
        let controller = RemoteConnectivityController::with_publication_adapters(
            directory.path(),
            gateway.clone(),
            relay,
            Arc::new(FakeTailscale::default()),
            Arc::new(FakeDirectProbe::default()),
            Arc::new(FakeRelayProbe::default()),
        )
        .unwrap();

        let snapshot = controller.reconcile_on_startup().await.unwrap();

        let status = gateway.status();
        assert!(
            status.running,
            "headless gateway must stay running after reconcile_on_startup"
        );
        assert_eq!(
            status.bound_addr,
            Some(bound_before),
            "headless gateway bind address must not be stopped or rebound to desktop port 1428"
        );
        assert_eq!(
            gateway.current_config().tls_policy,
            RemoteGatewayTlsPolicy::PinnedCertificate,
            "headless TLS policy must remain intact"
        );
        assert!(
            gateway.local_lan_gateway_info().is_none(),
            "headless runtime must not bind the desktop port 1429 local-client listener"
        );
        assert_eq!(
            gateway
                .current_config()
                .pairing_routes
                .direct_candidates
                .len(),
            1,
            "configured headless pairing routes must survive reconcile_on_startup"
        );
        assert!(snapshot.gateway_running);
        assert_eq!(snapshot.gateway_bound_addr, Some(bound_before));
        assert!(!snapshot.local_clients.enabled);
        assert!(!snapshot.local_clients.listening);
        assert_eq!(
            fs::read_to_string(store.path()).unwrap(),
            raw_before,
            "headless startup must leave the desktop remote-access.json file untouched"
        );

        gateway.stop().await.unwrap();
    }

    #[tokio::test]
    async fn headless_startup_leaves_future_desktop_remote_access_file_untouched() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();
        let settings_path = directory.path().join(REMOTE_ACCESS_SETTINGS_FILE);
        let future_json = r#"{"schemaVersion":99,"desiredEnabled":true}"#;
        fs::write(&settings_path, future_json).unwrap();

        let dispatcher = vibex_remote::RemoteDispatcher::new(
            vibex_remote::RemoteServiceConfig::loopback_disabled(),
        );
        let mut gateway_config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:0");
        gateway_config.server_kind = vibex_core::RemoteServerKind::Headless;
        let gateway = RemoteGateway::new(
            gateway_config,
            dispatcher.clone(),
            directory.path().join("vibex.db"),
            directory.path().join("relay/desktop-identity.json"),
        );
        let relay = RelayClientRuntime::with_remote_gateway(dispatcher, gateway.clone()).unwrap();
        let controller = RemoteConnectivityController::with_publication_adapters(
            directory.path(),
            gateway.clone(),
            relay,
            Arc::new(FakeTailscale::default()),
            Arc::new(FakeDirectProbe::default()),
            Arc::new(FakeRelayProbe::default()),
        )
        .unwrap();

        controller.reconcile_on_startup().await.unwrap();

        assert_eq!(
            fs::read_to_string(&settings_path).unwrap(),
            future_json,
            "headless startup must not quarantine or modify desktop remote-access.json"
        );
    }

    #[tokio::test]
    async fn headless_reconcile_on_startup_reconciles_enabled_relay_while_preserving_gateway() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let directory = tempdir().unwrap();

        let mut settings = RemoteConnectivitySettingsV1 {
            desired_enabled: true,
            local_network_enabled: false,
            local_clients_enabled: true,
            generation: 3,
            ..RemoteConnectivitySettingsV1::default()
        };
        settings.relay.desired_enabled = true;
        settings.relay.origin = Some(vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN.to_string());
        let store = RemoteConnectivityStore::for_home(directory.path());
        store.save(&settings).unwrap();
        let raw_before = fs::read_to_string(store.path()).unwrap();

        let dispatcher = vibex_remote::RemoteDispatcher::new(
            vibex_remote::RemoteServiceConfig::loopback_disabled(),
        );
        let mut gateway_config = RemoteGatewayConfig::loopback_enabled("127.0.0.1:0");
        gateway_config.server_kind = vibex_core::RemoteServerKind::Headless;
        gateway_config.tls_policy = RemoteGatewayTlsPolicy::PinnedCertificate;
        gateway_config
            .pairing_routes
            .direct_candidates
            .push(RemotePairingCandidate {
                transport: RemotePairingTransport::Direct,
                url: "https://headless.example:8765".to_string(),
                relay_room_id: None,
                relay_pc_peer_id: None,
                relay_pc_public_key: None,
            });
        let gateway = RemoteGateway::new(
            gateway_config,
            dispatcher.clone(),
            directory.path().join("vibex.db"),
            directory.path().join("relay/desktop-identity.json"),
        );
        let bound_before = gateway
            .start()
            .await
            .unwrap()
            .expect("headless gateway must bind");
        let relay = RelayClientRuntime::with_remote_gateway(dispatcher, gateway.clone()).unwrap();
        let relay_probe = Arc::new(FakeRelayProbe::default());
        let controller = RemoteConnectivityController::with_publication_adapters(
            directory.path(),
            gateway.clone(),
            relay,
            Arc::new(FakeTailscale::default()),
            Arc::new(FakeDirectProbe::default()),
            relay_probe.clone(),
        )
        .unwrap();

        let snapshot = controller.reconcile_on_startup().await.unwrap();

        assert_eq!(
            relay_probe.calls.load(Ordering::SeqCst),
            1,
            "headless startup must reconcile Relay when desired_enabled and origin are configured"
        );
        let relay_method = snapshot
            .method(RemoteConnectivityMethod::SelfHostedRelay)
            .expect("relay method snapshot");
        assert_eq!(
            relay_method.state,
            RemoteMethodState::RepairRequired,
            "unconfigured fake relay probe should transition relay out of Disabled via reconcile_relay"
        );
        assert_eq!(
            relay_method.error_code.as_deref(),
            Some("fake_relay_probe_unconfigured")
        );

        let status = gateway.status();
        assert!(status.running);
        assert_eq!(status.bound_addr, Some(bound_before));
        assert_eq!(
            gateway.current_config().tls_policy,
            RemoteGatewayTlsPolicy::PinnedCertificate
        );
        assert!(gateway.local_lan_gateway_info().is_none());
        assert_eq!(
            gateway
                .current_config()
                .pairing_routes
                .direct_candidates
                .len(),
            1,
            "configured headless direct routes must survive relay reconciliation"
        );
        assert_eq!(
            fs::read_to_string(store.path()).unwrap(),
            raw_before,
            "headless relay startup without a transition must leave remote-access.json untouched"
        );

        gateway.stop().await.unwrap();
    }

    #[test]
    fn remote_connectivity_store_migrates_legacy_official_relay_origin() {
        let directory = tempdir().unwrap();
        let store = RemoteConnectivityStore::for_home(directory.path());
        let mut settings = RemoteConnectivitySettingsV1 {
            desired_enabled: true,
            ..Default::default()
        };
        settings.relay.desired_enabled = true;
        settings.relay.origin = Some("https://relay.peatboy.com".to_string());
        store.save(&settings).unwrap();

        let loaded = store.load().unwrap().expect("settings should load");
        assert_eq!(
            loaded.relay.origin.as_deref(),
            Some(vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN)
        );

        let persisted = fs::read_to_string(store.path()).unwrap();
        assert!(persisted.contains(vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN));
        assert!(!persisted.contains("https://relay.peatboy.com"));

        let mut custom = RemoteConnectivitySettingsV1 {
            desired_enabled: true,
            ..Default::default()
        };
        custom.relay.desired_enabled = true;
        custom.relay.origin = Some("https://relay.example.com".to_string());
        store.save(&custom).unwrap();
        let loaded_custom = store.load().unwrap().expect("custom settings should load");
        assert_eq!(
            loaded_custom.relay.origin.as_deref(),
            Some("https://relay.example.com")
        );
    }

    struct NetworkProxyRestoreGuard {
        original: vibex_desktop_model::NetworkProxyUiState,
    }

    impl NetworkProxyRestoreGuard {
        fn capture() -> Self {
            Self {
                original: crate::network_proxy::current_settings(),
            }
        }
    }

    impl Drop for NetworkProxyRestoreGuard {
        fn drop(&mut self) {
            let _ = crate::network_proxy::configure(&self.original);
        }
    }

    async fn spawn_keep_alive_test_server() -> (
        SocketAddr,
        Arc<AtomicUsize>,
        Arc<AtomicUsize>,
        tokio::task::JoinHandle<()>,
    ) {
        use tokio::io::AsyncWriteExt as _;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accepted = Arc::new(AtomicUsize::new(0));
        let requests = Arc::new(AtomicUsize::new(0));
        let accepted_task = Arc::clone(&accepted);
        let requests_task = Arc::clone(&requests);

        let handle = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                accepted_task.fetch_add(1, Ordering::SeqCst);
                let requests_conn = Arc::clone(&requests_task);
                tokio::spawn(async move {
                    let mut buf = Vec::with_capacity(1024);
                    let mut chunk = [0u8; 512];
                    loop {
                        match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                buf.extend_from_slice(&chunk[..n]);
                                while let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                                {
                                    buf.drain(..end + 4);
                                    requests_conn.fetch_add(1, Ordering::SeqCst);
                                    let response = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\nok";
                                    if stream.write_all(response).await.is_err() {
                                        return;
                                    }
                                }
                            }
                        }
                    }
                });
            }
        });

        (addr, accepted, requests, handle)
    }

    #[tokio::test]
    async fn http_publication_probes_reuse_pooled_client_and_rebuild_on_proxy_revision_change() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let _proxy_lock = crate::network_proxy::test_lock().lock().await;
        let _restore = NetworkProxyRestoreGuard::capture();

        crate::network_proxy::configure(&vibex_desktop_model::NetworkProxyUiState {
            mode: vibex_desktop_model::NetworkProxyMode::Direct,
            proxy_url: None,
            bypass: "localhost,127.0.0.1".to_string(),
        })
        .unwrap();

        let (direct_addr, direct_accepts, direct_requests, direct_server) =
            spawn_keep_alive_test_server().await;
        let direct_url = format!("http://{direct_addr}/api/v2/info");
        let direct_probe = HttpDirectPublicationProbe::default();
        let rev1 = crate::network_proxy::revision();
        assert_eq!(direct_probe.system_proxy_client.lock().unwrap().0, rev1);

        for _ in 0..2 {
            let body = direct_probe
                .system_proxy_client()
                .get(&direct_url)
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap();
            assert_eq!(body, "ok");
        }
        assert_eq!(
            direct_accepts.load(Ordering::SeqCst),
            1,
            "consecutive Direct probes at the same proxy revision must reuse the pooled client connection"
        );
        assert_eq!(direct_requests.load(Ordering::SeqCst), 2);
        assert_eq!(direct_probe.system_proxy_client.lock().unwrap().0, rev1);

        crate::network_proxy::configure(&vibex_desktop_model::NetworkProxyUiState {
            mode: vibex_desktop_model::NetworkProxyMode::Direct,
            proxy_url: None,
            bypass: "localhost,127.0.0.1,::1".to_string(),
        })
        .unwrap();
        let rev2 = crate::network_proxy::revision();
        assert_ne!(rev2, rev1);

        for _ in 0..2 {
            let body = direct_probe
                .system_proxy_client()
                .get(&direct_url)
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap();
            assert_eq!(body, "ok");
        }
        assert_eq!(
            direct_accepts.load(Ordering::SeqCst),
            2,
            "advancing proxy revision must rebuild the Direct probe client and reuse the new pool"
        );
        assert_eq!(direct_requests.load(Ordering::SeqCst), 4);
        assert_eq!(direct_probe.system_proxy_client.lock().unwrap().0, rev2);
        direct_server.abort();

        let (relay_addr, relay_accepts, relay_requests, relay_server) =
            spawn_keep_alive_test_server().await;
        let relay_url = format!("http://{relay_addr}/api/info");
        let relay_probe = HttpRelayPublicationProbe::default();
        assert_eq!(relay_probe.client.lock().unwrap().0, rev2);

        for _ in 0..2 {
            let body = relay_probe
                .system_proxy_client()
                .get(&relay_url)
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap();
            assert_eq!(body, "ok");
        }
        assert_eq!(
            relay_accepts.load(Ordering::SeqCst),
            1,
            "consecutive Relay probes at the same proxy revision must reuse the pooled client connection"
        );
        assert_eq!(relay_requests.load(Ordering::SeqCst), 2);
        assert_eq!(relay_probe.client.lock().unwrap().0, rev2);

        crate::network_proxy::configure(&vibex_desktop_model::NetworkProxyUiState {
            mode: vibex_desktop_model::NetworkProxyMode::Direct,
            proxy_url: None,
            bypass: "localhost,127.0.0.1,::1,10.0.0.0/8".to_string(),
        })
        .unwrap();
        let rev3 = crate::network_proxy::revision();
        assert_ne!(rev3, rev2);

        for _ in 0..2 {
            let body = relay_probe
                .system_proxy_client()
                .get(&relay_url)
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap();
            assert_eq!(body, "ok");
        }
        assert_eq!(
            relay_accepts.load(Ordering::SeqCst),
            2,
            "advancing proxy revision must rebuild the Relay probe client and reuse the new pool"
        );
        assert_eq!(relay_requests.load(Ordering::SeqCst), 4);
        assert_eq!(relay_probe.client.lock().unwrap().0, rev3);
        relay_server.abort();
    }

    #[tokio::test]
    async fn http_publication_probes_recover_poisoned_cache_and_refresh_on_probe() {
        let _guard = CONTROLLER_TEST_LOCK.lock().await;
        let _proxy_lock = crate::network_proxy::test_lock().lock().await;
        let _restore = NetworkProxyRestoreGuard::capture();

        crate::network_proxy::configure(&vibex_desktop_model::NetworkProxyUiState {
            mode: vibex_desktop_model::NetworkProxyMode::Direct,
            proxy_url: None,
            bypass: "localhost,127.0.0.1".to_string(),
        })
        .unwrap();

        let current_rev = crate::network_proxy::revision();
        let cache = Arc::new(StdMutex::new((current_rev, reqwest::Client::new())));
        let build_calls = AtomicUsize::new(0);
        let _ = cached_system_proxy_probe_client_with(
            &cache,
            || current_rev,
            || {
                build_calls.fetch_add(1, Ordering::SeqCst);
                Some(reqwest::Client::new())
            },
        );
        assert_eq!(
            build_calls.load(Ordering::SeqCst),
            0,
            "matching revision must not invoke client builder"
        );

        let next_rev = current_rev.wrapping_add(1);
        let _ = cached_system_proxy_probe_client_with(
            &cache,
            || next_rev,
            || {
                build_calls.fetch_add(1, Ordering::SeqCst);
                None
            },
        );
        assert_eq!(build_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            cache.lock().unwrap().0,
            current_rev,
            "builder failure must fall back to existing client without advancing cached revision"
        );

        // Poison the mutexes on both probes and confirm probe() recovers and refreshes stale revisions.
        let closed_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_port = closed_listener.local_addr().unwrap().port();
        drop(closed_listener);
        let closed_origin = format!("https://127.0.0.1:{closed_port}");

        let direct_probe = HttpDirectPublicationProbe::default();
        {
            let mut guard = direct_probe.system_proxy_client.lock().unwrap();
            guard.0 = current_rev.wrapping_sub(1);
        }
        let poison_direct = Arc::clone(&direct_probe.system_proxy_client);
        let _ = std::thread::spawn(move || {
            let _guard = poison_direct.lock().unwrap();
            panic!("poison direct probe client cache");
        })
        .join();
        assert!(direct_probe.system_proxy_client.is_poisoned());
        let _ = direct_probe
            .probe(&closed_origin, DirectProbeProxyPolicy::System)
            .await;
        assert_eq!(
            direct_probe
                .system_proxy_client
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0,
            current_rev
        );

        let relay_probe = HttpRelayPublicationProbe::default();
        {
            let mut guard = relay_probe.client.lock().unwrap();
            guard.0 = current_rev.wrapping_sub(1);
        }
        let poison_relay = Arc::clone(&relay_probe.client);
        let _ = std::thread::spawn(move || {
            let _guard = poison_relay.lock().unwrap();
            panic!("poison relay probe client cache");
        })
        .join();
        assert!(relay_probe.client.is_poisoned());
        let _ = relay_probe.probe(&closed_origin).await;
        assert_eq!(
            relay_probe
                .client
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0,
            current_rev
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn tokio_process_runner_sanitizes_inherited_appimage_environment() {
        use std::os::unix::fs::PermissionsExt as _;

        if std::env::var_os("VIBEX_REMOTE_TEST_TAILSCALE_APPIMAGE_SANITIZE").is_some() {
            let output = TokioProcessRunner
                .run("tailscale", &["status".to_string()])
                .await
                .expect("run stub tailscale");
            assert_eq!(output.status, Some(0));
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                stdout.contains("APPDIR=\n"),
                "APPDIR must be stripped before spawning tailscale: {stdout}"
            );
            assert!(
                stdout.contains("APPIMAGE=\n"),
                "APPIMAGE must be stripped before spawning tailscale: {stdout}"
            );
            assert!(
                stdout.contains("LD_LIBRARY_PATH=/opt/host/lib\n"),
                "mount-local LD_LIBRARY_PATH must be stripped while retaining host paths: {stdout}"
            );
            assert!(
                !stdout.contains("/tmp/.mount_vibex-test"),
                "no AppImage mount entries may leak into tailscale env: {stdout}"
            );
            return;
        }

        let rejected = TokioProcessRunner
            .run("not-tailscale", &[])
            .await
            .expect_err("non-tailscale executable must be rejected");
        assert_eq!(rejected.code, "remote_process_command_invalid");

        let temp_dir = tempfile::tempdir().expect("tempdir");
        let bin_dir = temp_dir.path().join("bin");
        fs::create_dir(&bin_dir).expect("mkdir bin");
        let stub_tailscale = bin_dir.join("tailscale");
        fs::write(
            &stub_tailscale,
            "#!/bin/sh\nprintf 'APPDIR=%s\\nAPPIMAGE=%s\\nLD_LIBRARY_PATH=%s\\nPATH=%s\\n' \"${APPDIR-}\" \"${APPIMAGE-}\" \"${LD_LIBRARY_PATH-}\" \"${PATH-}\"\n",
        )
        .expect("write stub tailscale");
        fs::set_permissions(&stub_tailscale, fs::Permissions::from_mode(0o755))
            .expect("chmod stub tailscale");

        let test_path = format!(
            "/tmp/.mount_vibex-test/usr/bin:{}:/usr/bin:/bin",
            bin_dir.display()
        );
        let output = std::process::Command::new(std::env::current_exe().expect("current_exe"))
            .args([
                "--exact",
                "remote_connectivity::tests::tokio_process_runner_sanitizes_inherited_appimage_environment",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_REMOTE_TEST_TAILSCALE_APPIMAGE_SANITIZE", "1")
            .env("APPDIR", "/tmp/.mount_vibex-test")
            .env("APPIMAGE", "/home/test/Vibex.AppImage")
            .env(
                "LD_LIBRARY_PATH",
                "/tmp/.mount_vibex-test/usr/lib:/opt/host/lib",
            )
            .env("PATH", test_path)
            .output()
            .expect("run tailscale appimage sanitize subprocess");
        assert!(
            output.status.success(),
            "tailscale sanitize subprocess failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
