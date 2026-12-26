//! Same-machine home-owner inspection, cooperative takeover, and local client
//! attachment for `vibex-desktop`.
//!
//! When another Vibex process (such as `vibex-server` started over SSH or a
//! `vibex` TUI authority) already holds `<home>/.vibex-runtime.lock`, the
//! desktop workbench can either:
//!
//! 1. **Attach as a local client** to that running owner over loopback without
//!    interrupting active Agent turns, using a private credential stored under
//!    `<home>/local-clients/desktop-local-attach.json` (keeping
//!    `DesktopRuntimeRegistry` free of synthetic remote entries).
//! 2. **Take over ownership** by requesting a cooperative `yield_home` over
//!    the owner's loopback control channel (or `SIGTERM` for a verified legacy
//!    `vibex-server`) and waiting for `.vibex-runtime.lock` to clear before
//!    booting the embedded `DesktopRuntime`.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use vibex_backend::{BackendError, BackendFacade};
use vibex_core::{
    DeviceId, RemoteAuthProof, RemoteClientType, RemoteServerKind, VibexError, VibexResult,
};
use vibex_desktop_runtime::{
    DESKTOP_RUNTIME_LOCK_FILE, HomeLocalGatewayRecord, HomeOwnerKind, HomeSupervisorInfo,
    HomeYieldOutcome, home_lock_is_free, inspect_home_owner, prepare_local_attach_bootstrap,
    read_live_home_owner, read_verified_legacy_server, request_ensure_local_gateway,
    request_home_yield, terminate_verified_legacy_server, wait_for_home_lock_free,
};
use vibex_remote_client::{
    AutoRemoteTransport, AutoRemoteTransportConfig, ClientDeviceIdentity, DirectCandidate,
    RemoteClientConfig, WebRemoteBackend, claim_pairing_code_with_identity_and_certificate,
};

const LOCAL_ATTACH_CREDENTIAL_DIR: &str = "local-clients";
const LOCAL_ATTACH_CREDENTIAL_FILE: &str = "desktop-local-attach.json";
const MAX_LOCAL_HOME_ATTACH_FILE_BYTES: usize = 64 * 1024;
const MAX_LOCAL_ATTACH_TEMP_ATTEMPTS: usize = 64;
static LOCAL_ATTACH_CREDENTIAL_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn read_regular_file_nofollow_bounded(path: &Path, max_bytes: usize) -> io::Result<Vec<u8>> {
    let lstat = fs::symlink_metadata(path)?;
    if lstat.file_type().is_symlink() || !lstat.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "local home attach file must be a regular file",
        ));
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // macOS `<sys/fcntl.h>`: `#define O_NOFOLLOW 0x0100`, `#define O_NONBLOCK 0x0004` (stable Darwin ABI).
        options.custom_flags(0x0100 | 0x0004);
    }

    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "local home attach file must be a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (meta.dev(), meta.ino()) != (lstat.dev(), lstat.ino()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "local home attach file changed during open",
            ));
        }
    }
    if meta.len() > max_bytes as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "local home attach file exceeds size limit",
        ));
    }

    let initial_cap = meta.len().min(max_bytes as u64) as usize;
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "local home attach file exceeds size limit",
        ));
    }
    Ok(bytes)
}

fn create_unique_private_temp(
    dir: &Path,
    file_name: &str,
    seq_counter: &AtomicU64,
) -> io::Result<(PathBuf, File)> {
    let pid = std::process::id();
    for _ in 0..MAX_LOCAL_ATTACH_TEMP_ATTEMPTS {
        let seq = seq_counter.fetch_add(1, Ordering::Relaxed);
        let candidate = dir.join(format!(".{file_name}.tmp.{pid}.{seq}"));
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
                    if let Err(error) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
                        drop(file);
                        let _ = fs::remove_file(&candidate);
                        return Err(error);
                    }
                }
                return Ok((candidate, file));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to allocate unique temporary local attach credential file",
    ))
}

fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::AlreadyExists | io::ErrorKind::PermissionDenied
            ) && fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            fs::remove_file(to)?;
            fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

/// Structured description of whoever currently holds `<home>/.vibex-runtime.lock`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalHomeLockOwner {
    pub owner_kind: Option<HomeOwnerKind>,
    pub version: Option<String>,
    pub process_id: Option<u32>,
    pub active_agent_turns: usize,
    pub active_terminals: usize,
    pub connected_clients: usize,
    pub can_attach: bool,
    pub can_yield: bool,
    pub controllable: bool,
    pub local_gateway: Option<HomeLocalGatewayRecord>,
    pub supervisor: Option<HomeSupervisorInfo>,
}

impl LocalHomeLockOwner {
    pub fn has_active_work(&self) -> bool {
        self.active_agent_turns > 0 || self.connected_clients > 0 || self.active_terminals > 0
    }
}

/// Live same-machine remote attachment backing the local workbench seat while
/// another Vibex host owns `VIBEX_HOME`.
pub struct LocalAttachedRuntime {
    pub owner_kind: HomeOwnerKind,
    pub endpoint: String,
    pub server_id: String,
    pub server_kind: RemoteServerKind,
    pub backend: Arc<WebRemoteBackend>,
    pub facade: BackendFacade,
}

impl fmt::Debug for LocalAttachedRuntime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocalAttachedRuntime")
            .field("owner_kind", &self.owner_kind)
            .field("endpoint", &self.endpoint)
            .field("server_id", &self.server_id)
            .field("server_kind", &self.server_kind)
            .finish()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LockFileSummary {
    application_id: String,
    process_id: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredLocalAttachCredential {
    server_url: String,
    server_id: Option<String>,
    server_identity_public_key: Option<String>,
    pinned_tls_certificate_der: Option<String>,
    allow_insecure_local_dev: bool,
    #[serde(default)]
    server_kind: RemoteServerKind,
    device_id: DeviceId,
    private_key: String,
    auth: RemoteAuthProof,
}

impl fmt::Debug for StoredLocalAttachCredential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoredLocalAttachCredential")
            .field("server_url", &self.server_url)
            .field("server_id", &self.server_id)
            .field("server_kind", &self.server_kind)
            .field("device_id", &self.device_id)
            .field("private_key", &"<redacted>")
            .field("auth", &"<redacted>")
            .finish()
    }
}

/// Inspects the current holder of `home` without mutating it.
pub fn probe_local_home_owner(home: &Path) -> LocalHomeLockOwner {
    if let Ok(inspection) = inspect_home_owner(home) {
        let can_attach = inspection.can_attach || inspection.local_gateway.is_some();
        return LocalHomeLockOwner {
            owner_kind: Some(inspection.owner_kind),
            version: Some(inspection.version),
            process_id: Some(inspection.process_id),
            active_agent_turns: inspection.active_agent_turns,
            active_terminals: inspection.active_terminals,
            connected_clients: inspection.connected_clients,
            can_attach,
            can_yield: inspection.can_yield,
            controllable: true,
            local_gateway: inspection.local_gateway,
            supervisor: inspection.supervisor,
        };
    }

    if let Some(record) = read_live_home_owner(home) {
        return LocalHomeLockOwner {
            owner_kind: Some(record.owner_kind),
            version: Some(record.version),
            process_id: Some(record.process_id),
            active_agent_turns: 0,
            active_terminals: 0,
            connected_clients: 0,
            can_attach: record.local_gateway.is_some(),
            can_yield: false,
            controllable: false,
            local_gateway: record.local_gateway,
            supervisor: record.supervisor,
        };
    }

    if let Some(legacy) = read_verified_legacy_server(home) {
        let reachable = legacy.port > 0
            && TcpStream::connect_timeout(
                &SocketAddr::from((Ipv4Addr::LOCALHOST, legacy.port)),
                Duration::from_millis(300),
            )
            .is_ok();
        let local_gateway = reachable.then(|| HomeLocalGatewayRecord {
            endpoint: format!("https://127.0.0.1:{}", legacy.port),
            port: legacy.port,
            tls_mode: "pinned_certificate".to_string(),
            pinned_certificate: true,
        });
        return LocalHomeLockOwner {
            owner_kind: Some(HomeOwnerKind::Server),
            version: Some(legacy.version),
            process_id: Some(legacy.pid),
            active_agent_turns: 0,
            active_terminals: 0,
            connected_clients: 0,
            can_attach: reachable,
            can_yield: true,
            controllable: false,
            local_gateway,
            supervisor: None,
        };
    }

    let lock_summary = read_regular_file_nofollow_bounded(
        &home.join(DESKTOP_RUNTIME_LOCK_FILE),
        MAX_LOCAL_HOME_ATTACH_FILE_BYTES,
    )
    .ok()
    .and_then(|raw| serde_json::from_slice::<LockFileSummary>(&raw).ok());
    let owner_kind = lock_summary
        .as_ref()
        .and_then(|summary| infer_owner_kind(&summary.application_id));
    LocalHomeLockOwner {
        owner_kind,
        version: None,
        process_id: lock_summary.map(|summary| summary.process_id),
        active_agent_turns: 0,
        active_terminals: 0,
        connected_clients: 0,
        can_attach: false,
        can_yield: false,
        controllable: false,
        local_gateway: None,
        supervisor: None,
    }
}

/// Asks the current holder of `home` to release `.vibex-runtime.lock` cleanly
/// and waits until the lock is free.
pub fn take_over_local_home(
    home: &Path,
    requester: &str,
    force: bool,
    timeout: Duration,
) -> VibexResult<()> {
    if home_lock_is_free(home) {
        return Ok(());
    }
    if read_live_home_owner(home)
        .and_then(|record| record.control_endpoint)
        .is_some()
    {
        return match request_home_yield(home, force, requester, timeout)? {
            HomeYieldOutcome::Yielded => {
                if wait_for_home_lock_free(home, timeout) {
                    Ok(())
                } else {
                    Err(VibexError::conflict(
                        "local_home_yield_timeout",
                        "The current owner acknowledged handover but did not release the home lock in time.",
                    ))
                }
            }
            HomeYieldOutcome::Busy { inspection } => Err(VibexError::conflict(
                "local_home_owner_busy",
                format!(
                    "The current owner still has {} active Agent turn(s) and {} connected client(s).",
                    inspection.active_agent_turns, inspection.connected_clients
                ),
            )),
            HomeYieldOutcome::Rejected { reason } => {
                Err(VibexError::conflict("local_home_yield_rejected", reason))
            }
        };
    }

    if terminate_verified_legacy_server(home, timeout)? {
        return Ok(());
    }

    Err(VibexError::conflict(
        "local_home_not_controllable",
        "The process holding this Vibex home does not support cooperative handover; close it and retry.",
    ))
}

/// Connects `vibex-desktop` as a same-machine client to the runtime currently
/// owning `home`.
pub async fn bootstrap_local_desktop_attachment(
    home: &Path,
    database_path: &Path,
    owner_kind_hint: Option<HomeOwnerKind>,
    gateway_hint: Option<HomeLocalGatewayRecord>,
) -> VibexResult<LocalAttachedRuntime> {
    let live_owner = read_live_home_owner(home);
    let owner_kind = owner_kind_hint
        .or_else(|| live_owner.as_ref().map(|record| record.owner_kind))
        .unwrap_or(HomeOwnerKind::Server);

    let mut candidates = Vec::<HomeLocalGatewayRecord>::new();
    if let Some(gateway) = gateway_hint {
        candidates.push(gateway);
    }
    if let Some(record) = &live_owner {
        if let Some(gateway) = record.local_gateway.clone()
            && !candidates
                .iter()
                .any(|item| item.endpoint == gateway.endpoint)
        {
            candidates.push(gateway);
        } else if candidates.is_empty()
            && record.control_endpoint.is_some()
            && let Ok(gateway) = request_ensure_local_gateway(home)
        {
            candidates.push(gateway);
        }
    }
    if candidates.is_empty()
        && let Some(legacy) = read_verified_legacy_server(home)
        && legacy.port > 0
    {
        candidates.push(HomeLocalGatewayRecord {
            endpoint: format!("https://127.0.0.1:{}", legacy.port),
            port: legacy.port,
            tls_mode: "pinned_certificate".to_string(),
            pinned_certificate: true,
        });
        candidates.push(HomeLocalGatewayRecord {
            endpoint: format!("http://127.0.0.1:{}", legacy.port),
            port: legacy.port,
            tls_mode: "loopback_http".to_string(),
            pinned_certificate: false,
        });
    }

    if candidates.is_empty() {
        return Err(VibexError::conflict(
            "local_home_attach_gateway_unavailable",
            "The runtime owning this home does not expose an attachable local gateway.",
        ));
    }

    // Try reusing the cached local desktop attachment credential first when it
    // matches one of the live gateway candidates.
    if let Some(stored) = load_local_attach_credential(home)
        && candidates
            .iter()
            .any(|candidate| candidate.endpoint == stored.server_url)
        && let Ok(attached) = connect_from_stored(owner_kind, stored).await
    {
        return Ok(attached);
    }

    let mut last_error: Option<VibexError> = None;
    for candidate in candidates {
        let bootstrap = prepare_local_attach_bootstrap(home, database_path)?;
        let is_tls =
            candidate.endpoint.starts_with("https://") || candidate.endpoint.starts_with("wss://");
        let pin = (is_tls && candidate.pinned_certificate)
            .then_some(bootstrap.pinned_certificate_base64.clone());
        let claim = claim_pairing_code_with_identity_and_certificate(
            candidate.endpoint.clone(),
            bootstrap.pairing_code,
            "Vibex Desktop (Local)",
            !is_tls,
            pin.clone(),
            None,
        )
        .await;
        let bundle = match claim {
            Ok(bundle) => bundle,
            Err(error) => {
                last_error = Some(map_backend_error(error));
                continue;
            }
        };
        let attached = connect_from_bundle(owner_kind, &bundle, pin.clone()).await?;
        let _ = save_local_attach_credential(home, &bundle, pin.as_deref(), !is_tls);
        return Ok(attached);
    }

    Err(last_error.unwrap_or_else(|| {
        VibexError::process(
            "local_home_attach_failed",
            "Failed to attach to the runtime owning this home.",
        )
    }))
}

async fn connect_from_stored(
    owner_kind: HomeOwnerKind,
    stored: StoredLocalAttachCredential,
) -> VibexResult<LocalAttachedRuntime> {
    let identity = ClientDeviceIdentity::from_private_key_base64(
        stored.device_id.clone(),
        &stored.private_key,
    )
    .map_err(map_backend_error)?;
    let mut remote = RemoteClientConfig::new(stored.server_url.clone(), stored.auth.clone())
        .with_device_identity(identity);
    remote.expected_server_id = stored.server_id.clone();
    remote.expected_server_identity_public_key = stored.server_identity_public_key.clone();
    remote.pinned_tls_certificate_der = stored.pinned_tls_certificate_der.clone();
    remote.client_id = "vibex-desktop-local-attach".to_string();
    remote.client_type = RemoteClientType::Native;
    remote.allow_insecure_local_dev = stored.allow_insecure_local_dev;
    connect_remote(
        owner_kind,
        remote,
        stored.pinned_tls_certificate_der,
        stored.server_id.unwrap_or_default(),
        stored.server_kind,
    )
    .await
}

async fn connect_from_bundle(
    owner_kind: HomeOwnerKind,
    bundle: &vibex_remote_client::PairingCodeClientBundle,
    pinned: Option<String>,
) -> VibexResult<LocalAttachedRuntime> {
    let url = bundle.credential.server_url.clone();
    let is_tls = url.starts_with("https://") || url.starts_with("wss://");
    let pin = if is_tls { pinned } else { None };
    let mut remote = RemoteClientConfig::new(url, bundle.credential.auth.clone())
        .with_device_identity(bundle.identity.clone());
    remote.expected_server_id = Some(bundle.server_id.clone());
    remote.expected_server_identity_public_key =
        bundle.credential.server_identity_public_key.clone();
    remote.pinned_tls_certificate_der = pin.clone();
    remote.client_id = "vibex-desktop-local-attach".to_string();
    remote.client_type = RemoteClientType::Native;
    remote.allow_insecure_local_dev = !is_tls;
    connect_remote(
        owner_kind,
        remote,
        pin,
        bundle.server_id.clone(),
        bundle.server_kind,
    )
    .await
}

async fn connect_remote(
    owner_kind: HomeOwnerKind,
    remote: RemoteClientConfig,
    pinned: Option<String>,
    server_id: String,
    server_kind: RemoteServerKind,
) -> VibexResult<LocalAttachedRuntime> {
    remote.validate().map_err(map_backend_error)?;
    let endpoint = remote.base_url.clone();
    let transport = AutoRemoteTransport::new(AutoRemoteTransportConfig {
        remote,
        direct_candidates: vec![DirectCandidate {
            url: endpoint.clone(),
            label: "local-home-owner".to_string(),
            priority: 0,
            tls_certificate_der: pinned,
        }],
        relay: None,
    })
    .map_err(map_backend_error)?;
    let backend = Arc::new(WebRemoteBackend::from_auto(transport));
    backend.connect().await.map_err(map_backend_error)?;
    let facade = backend.clone().facade();
    Ok(LocalAttachedRuntime {
        owner_kind,
        endpoint,
        server_id,
        server_kind,
        backend,
        facade,
    })
}

fn map_backend_error(error: BackendError) -> VibexError {
    VibexError::process(error.code, error.message)
}

fn local_attach_credential_path(home: &Path) -> PathBuf {
    home.join(LOCAL_ATTACH_CREDENTIAL_DIR)
        .join(LOCAL_ATTACH_CREDENTIAL_FILE)
}

fn load_local_attach_credential(home: &Path) -> Option<StoredLocalAttachCredential> {
    let raw = read_regular_file_nofollow_bounded(
        &local_attach_credential_path(home),
        MAX_LOCAL_HOME_ATTACH_FILE_BYTES,
    )
    .ok()?;
    serde_json::from_slice(&raw).ok()
}

fn save_local_attach_credential(
    home: &Path,
    bundle: &vibex_remote_client::PairingCodeClientBundle,
    pinned: Option<&str>,
    allow_insecure_local_dev: bool,
) -> VibexResult<()> {
    let stored = StoredLocalAttachCredential {
        server_url: bundle.credential.server_url.clone(),
        server_id: Some(bundle.server_id.clone()),
        server_identity_public_key: bundle.credential.server_identity_public_key.clone(),
        pinned_tls_certificate_der: pinned.map(str::to_string),
        allow_insecure_local_dev,
        server_kind: bundle.server_kind,
        device_id: bundle.identity.device_id().clone(),
        private_key: bundle.identity.private_key_base64(),
        auth: bundle.credential.auth.clone(),
    };
    save_stored_local_attach_credential_with_seq(home, &stored, &LOCAL_ATTACH_CREDENTIAL_TEMP_SEQ)
}

fn save_stored_local_attach_credential_with_seq(
    home: &Path,
    stored: &StoredLocalAttachCredential,
    seq_counter: &AtomicU64,
) -> VibexResult<()> {
    let dir = home.join(LOCAL_ATTACH_CREDENTIAL_DIR);
    fs::create_dir_all(&dir).map_err(|_| {
        VibexError::storage(
            "local_attach_credential_dir_failed",
            "failed to create local client credential directory",
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    let encoded = serde_json::to_vec_pretty(stored).map_err(|_| {
        VibexError::storage(
            "local_attach_credential_encode_failed",
            "failed to encode local attachment credential",
        )
    })?;
    let target = dir.join(LOCAL_ATTACH_CREDENTIAL_FILE);
    let (temp, mut file) =
        create_unique_private_temp(&dir, LOCAL_ATTACH_CREDENTIAL_FILE, seq_counter).map_err(
            |_| {
                VibexError::storage(
                    "local_attach_credential_write_failed",
                    "failed to write temporary local attachment credential",
                )
            },
        )?;
    let write_result = file.write_all(&encoded).and_then(|()| file.sync_all());
    drop(file);
    if write_result.is_err() {
        let _ = fs::remove_file(&temp);
        return Err(VibexError::storage(
            "local_attach_credential_write_failed",
            "failed to flush local attachment credential",
        ));
    }
    replace_file(&temp, &target).map_err(|_| {
        let _ = fs::remove_file(&temp);
        VibexError::storage(
            "local_attach_credential_commit_failed",
            "failed to commit local attachment credential",
        )
    })?;
    Ok(())
}

fn infer_owner_kind(application_id: &str) -> Option<HomeOwnerKind> {
    if application_id.contains("server") {
        Some(HomeOwnerKind::Server)
    } else if application_id.contains("tui") {
        Some(HomeOwnerKind::Tui)
    } else if application_id.contains("desktop") {
        Some(HomeOwnerKind::Desktop)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use vibex_desktop_runtime::{
        DesktopHomeLock, HomeOwnerControlConfig, HomeOwnerControlHandle, HomeOwnerControlHooks,
        HomeOwnerInspection,
    };

    struct TestHooks {
        lock: Mutex<Option<DesktopHomeLock>>,
        gateway: HomeLocalGatewayRecord,
    }

    impl HomeOwnerControlHooks for TestHooks {
        fn inspect(&self) -> HomeOwnerInspection {
            HomeOwnerInspection {
                instance_id: String::new(),
                owner_kind: HomeOwnerKind::Server,
                application_id: "dev.vibex.server".to_string(),
                version: "0.1.14".to_string(),
                process_id: std::process::id(),
                active_agent_turns: 2,
                active_terminals: 1,
                connected_clients: 1,
                is_parked: false,
                can_attach: true,
                can_yield: true,
                local_gateway: Some(self.gateway.clone()),
                supervisor: None,
            }
        }

        fn request_yield(&self, force: bool, _requester: String) -> HomeYieldOutcome {
            if !force {
                return HomeYieldOutcome::Busy {
                    inspection: self.inspect(),
                };
            }
            self.lock.lock().unwrap().take();
            HomeYieldOutcome::Yielded
        }

        fn ensure_local_gateway(&self) -> Result<HomeLocalGatewayRecord, String> {
            Ok(self.gateway.clone())
        }
    }

    #[test]
    fn probe_and_take_over_work_against_cooperative_owner() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-local-home-attach-test-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&dir).unwrap();
        let lock = DesktopHomeLock::acquire(&dir, "dev.vibex.server").unwrap();
        let gateway = HomeLocalGatewayRecord {
            endpoint: "https://127.0.0.1:8765".to_string(),
            port: 8765,
            tls_mode: "pinned_certificate".to_string(),
            pinned_certificate: true,
        };
        let hooks = Arc::new(TestHooks {
            lock: Mutex::new(Some(lock)),
            gateway: gateway.clone(),
        });
        let handle = HomeOwnerControlHandle::install(
            HomeOwnerControlConfig {
                home_dir: dir.clone(),
                owner_kind: HomeOwnerKind::Server,
                application_id: "dev.vibex.server".to_string(),
                version: "0.1.14".to_string(),
                local_gateway: Some(gateway),
                supervisor: None,
            },
            hooks,
        )
        .unwrap();

        let probed = probe_local_home_owner(&dir);
        assert_eq!(probed.owner_kind, Some(HomeOwnerKind::Server));
        assert_eq!(probed.active_agent_turns, 2);
        assert_eq!(probed.active_terminals, 1);
        assert_eq!(probed.connected_clients, 1);
        assert!(probed.can_attach);
        assert!(probed.can_yield);
        assert!(probed.controllable);

        let busy_err =
            take_over_local_home(&dir, "vibex-desktop", false, Duration::from_secs(2)).unwrap_err();
        assert_eq!(busy_err.code, "local_home_owner_busy");

        take_over_local_home(&dir, "vibex-desktop", true, Duration::from_secs(2)).unwrap();
        assert!(home_lock_is_free(&dir));

        drop(handle);
        let _ = fs::remove_dir_all(&dir);
    }

    fn sample_stored_credential() -> StoredLocalAttachCredential {
        let device_id = DeviceId::new();
        StoredLocalAttachCredential {
            server_url: "https://127.0.0.1:8765".to_string(),
            server_id: Some("srv-local-1".to_string()),
            server_identity_public_key: Some("pub-key".to_string()),
            pinned_tls_certificate_der: Some("cert-der".to_string()),
            allow_insecure_local_dev: false,
            server_kind: RemoteServerKind::default(),
            device_id: device_id.clone(),
            private_key: "secret-private-key".to_string(),
            auth: RemoteAuthProof {
                device_id,
                auth_token: "secret-auth-token".to_string(),
            },
        }
    }

    fn credential_tmp_entries(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .expect("read_dir")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp."))
            .collect()
    }

    #[test]
    fn save_local_attach_credential_writes_0600_atomically_and_avoids_symlink_traps() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cred_dir = dir.path().join(LOCAL_ATTACH_CREDENTIAL_DIR);
        let stored = sample_stored_credential();

        let seq = AtomicU64::new(0);
        save_stored_local_attach_credential_with_seq(dir.path(), &stored, &seq)
            .expect("save credential");
        let target = local_attach_credential_path(dir.path());
        assert!(target.is_file());
        assert!(credential_tmp_entries(&cred_dir).is_empty());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&target).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let loaded = load_local_attach_credential(dir.path()).expect("load saved credential");
        assert_eq!(loaded.server_url, stored.server_url);
        assert_eq!(loaded.private_key, stored.private_key);
        assert_eq!(loaded.auth.auth_token, stored.auth.auth_token);

        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt as _, symlink};

            // Pre-existing symlink at temp slot 0 must be skipped without touching its referent.
            let victim_tmp = dir.path().join("victim-tmp.txt");
            let pid = std::process::id();
            let trap_tmp = cred_dir.join(format!(".{LOCAL_ATTACH_CREDENTIAL_FILE}.tmp.{pid}.0"));
            symlink(&victim_tmp, &trap_tmp).expect("create temp symlink trap");
            let seq_collision = AtomicU64::new(0);
            save_stored_local_attach_credential_with_seq(dir.path(), &stored, &seq_collision)
                .expect("should skip colliding symlink temp slot");
            assert!(
                !victim_tmp.exists(),
                "dangling temp symlink referent must never be created"
            );
            let _ = fs::remove_file(&trap_tmp);

            // Pre-existing symlink at target must be atomically replaced without clobbering referent.
            let victim_target = dir.path().join("victim-target.txt");
            fs::write(&victim_target, b"untouched-referent").expect("write referent");
            fs::remove_file(&target).expect("remove regular target");
            symlink(&victim_target, &target).expect("symlink target to victim");

            save_stored_local_attach_credential_with_seq(
                dir.path(),
                &stored,
                &LOCAL_ATTACH_CREDENTIAL_TEMP_SEQ,
            )
            .expect("save replaces symlink target");
            assert_eq!(
                fs::read(&victim_target).expect("read referent"),
                b"untouched-referent",
                "atomic rename must not clobber symlink referent"
            );
            let lstat = fs::symlink_metadata(&target).expect("lstat target");
            assert!(!lstat.file_type().is_symlink() && lstat.is_file());
            assert_eq!(lstat.permissions().mode() & 0o777, 0o600);
            assert!(credential_tmp_entries(&cred_dir).is_empty());
        }

        // Blocking directory at target cleans up temporary file on failure.
        let blocked_home = tempfile::tempdir().expect("blocked tempdir");
        let blocked_dir = blocked_home.path().join(LOCAL_ATTACH_CREDENTIAL_DIR);
        fs::create_dir_all(blocked_dir.join(LOCAL_ATTACH_CREDENTIAL_FILE))
            .expect("create blocking directory at target");
        let err = save_stored_local_attach_credential_with_seq(
            blocked_home.path(),
            &stored,
            &LOCAL_ATTACH_CREDENTIAL_TEMP_SEQ,
        )
        .unwrap_err();
        assert_eq!(err.code, "local_attach_credential_commit_failed");
        assert!(credential_tmp_entries(&blocked_dir).is_empty());
    }

    #[test]
    fn lock_and_credential_readers_bound_size_and_reject_symlinks_dirs_and_fifos() {
        let dir = tempfile::tempdir().expect("tempdir");
        let stored = sample_stored_credential();
        save_stored_local_attach_credential_with_seq(
            dir.path(),
            &stored,
            &LOCAL_ATTACH_CREDENTIAL_TEMP_SEQ,
        )
        .expect("seed credential");
        let cred_path = local_attach_credential_path(dir.path());
        assert!(cred_path.is_file());

        // Oversized (> 64 KiB) credential is rejected.
        let oversized_home = tempfile::tempdir().expect("oversized cred home");
        let oversized_cred = local_attach_credential_path(oversized_home.path());
        fs::create_dir_all(oversized_cred.parent().unwrap()).unwrap();
        let file = File::create(&oversized_cred).unwrap();
        file.set_len((MAX_LOCAL_HOME_ATTACH_FILE_BYTES as u64) + 1)
            .unwrap();
        assert!(load_local_attach_credential(oversized_home.path()).is_none());

        // Valid regular lock file summary is parsed by probe_local_home_owner.
        let lock_home = tempfile::tempdir().expect("lock home");
        fs::write(
            lock_home.path().join(DESKTOP_RUNTIME_LOCK_FILE),
            br#"{"applicationId":"dev.vibex.server","processId":4242}"#,
        )
        .unwrap();
        let probed = probe_local_home_owner(lock_home.path());
        assert_eq!(probed.owner_kind, Some(HomeOwnerKind::Server));
        assert_eq!(probed.process_id, Some(4242));

        // Oversized (> 64 KiB) lock file is rejected cleanly.
        let oversized_lock_home = tempfile::tempdir().expect("oversized lock home");
        let lock_file =
            File::create(oversized_lock_home.path().join(DESKTOP_RUNTIME_LOCK_FILE)).unwrap();
        lock_file
            .set_len((MAX_LOCAL_HOME_ATTACH_FILE_BYTES as u64) + 1)
            .unwrap();
        let probed = probe_local_home_owner(oversized_lock_home.path());
        assert_eq!(probed.owner_kind, None);
        assert_eq!(probed.process_id, None);

        // Directory lock file is rejected.
        let dir_lock_home = tempfile::tempdir().expect("dir lock home");
        fs::create_dir(dir_lock_home.path().join(DESKTOP_RUNTIME_LOCK_FILE)).unwrap();
        let probed = probe_local_home_owner(dir_lock_home.path());
        assert_eq!(probed.owner_kind, None);
        assert_eq!(probed.process_id, None);

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            use std::process::Command;

            // Symlinked credential is rejected.
            let sym_cred_home = tempfile::tempdir().expect("sym cred home");
            let sym_cred = local_attach_credential_path(sym_cred_home.path());
            fs::create_dir_all(sym_cred.parent().unwrap()).unwrap();
            symlink(&cred_path, &sym_cred).unwrap();
            assert!(load_local_attach_credential(sym_cred_home.path()).is_none());

            // FIFO credential is rejected without hanging.
            let fifo_cred_home = tempfile::tempdir().expect("fifo cred home");
            let fifo_cred = local_attach_credential_path(fifo_cred_home.path());
            fs::create_dir_all(fifo_cred.parent().unwrap()).unwrap();
            assert!(
                Command::new("mkfifo")
                    .arg(&fifo_cred)
                    .status()
                    .unwrap()
                    .success()
            );
            assert!(load_local_attach_credential(fifo_cred_home.path()).is_none());

            // Symlinked lock file is rejected.
            let sym_lock_home = tempfile::tempdir().expect("sym lock home");
            symlink(
                lock_home.path().join(DESKTOP_RUNTIME_LOCK_FILE),
                sym_lock_home.path().join(DESKTOP_RUNTIME_LOCK_FILE),
            )
            .unwrap();
            let probed = probe_local_home_owner(sym_lock_home.path());
            assert_eq!(probed.owner_kind, None);
            assert_eq!(probed.process_id, None);

            // FIFO lock file is rejected without hanging.
            let fifo_lock_home = tempfile::tempdir().expect("fifo lock home");
            let fifo_lock = fifo_lock_home.path().join(DESKTOP_RUNTIME_LOCK_FILE);
            assert!(
                Command::new("mkfifo")
                    .arg(&fifo_lock)
                    .status()
                    .unwrap()
                    .success()
            );
            let probed = probe_local_home_owner(fifo_lock_home.path());
            assert_eq!(probed.owner_kind, None);
            assert_eq!(probed.process_id, None);
        }
    }
}
