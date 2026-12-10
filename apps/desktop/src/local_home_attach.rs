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
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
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
const LOCAL_ATTACH_CREDENTIAL_TMP: &str = ".desktop-local-attach.json.tmp";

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

    let lock_summary = fs::read(home.join(DESKTOP_RUNTIME_LOCK_FILE))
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
    let raw = fs::read_to_string(local_attach_credential_path(home)).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_local_attach_credential(
    home: &Path,
    bundle: &vibex_remote_client::PairingCodeClientBundle,
    pinned: Option<&str>,
    allow_insecure_local_dev: bool,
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
    let encoded = serde_json::to_vec_pretty(&stored).map_err(|_| {
        VibexError::storage(
            "local_attach_credential_encode_failed",
            "failed to encode local attachment credential",
        )
    })?;
    let temp = dir.join(LOCAL_ATTACH_CREDENTIAL_TMP);
    let target = dir.join(LOCAL_ATTACH_CREDENTIAL_FILE);
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp).map_err(|_| {
        VibexError::storage(
            "local_attach_credential_write_failed",
            "failed to write temporary local attachment credential",
        )
    })?;
    file.write_all(&encoded)
        .and_then(|_| file.sync_all())
        .map_err(|_| {
            let _ = fs::remove_file(&temp);
            VibexError::storage(
                "local_attach_credential_write_failed",
                "failed to flush local attachment credential",
            )
        })?;
    drop(file);
    #[cfg(windows)]
    let _ = fs::remove_file(&target);
    fs::rename(&temp, &target).map_err(|_| {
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
}
