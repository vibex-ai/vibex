use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use vibex_core::{
    ProviderSecretBackend, ProviderSecretKind, ProviderSecretReference, ProviderSecretSetupState,
    VibexError, VibexResult,
};

use crate::plugin::{ConfinedFileReadError, open_regular_file_single_open};

#[cfg(all(not(test), feature = "os-keychain"))]
const VIBEX_SECRET_SERVICE: &str = "dev.vibex.provider-secrets";

#[cfg(all(not(test), feature = "os-keychain"))]
const VIBEX_IM_SECRET_SERVICE: &str = "dev.vibex.im-secrets";

#[cfg(all(not(test), feature = "os-keychain"))]
const VIBEX_CLOUD_ASSISTANT_SECRET_SERVICE: &str = "dev.vibex.cloud-assistant-secrets";

const IM_HOST_SECRET_FILE: &str = "im-secrets.json";

#[cfg(not(test))]
const CLOUD_ASSISTANT_HOST_SECRET_FILE: &str = "cloud-assistant-secrets.json";

/// Host-side secret file used when no usable OS keychain exists.
const HOST_SECRET_FILE: &str = "provider-secrets.json";

/// Hard upper bound for host-owned JSON secret files.
const MAX_HOST_SECRET_FILE_BYTES: usize = 4 * 1024 * 1024;

#[cfg(test)]
use std::collections::HashMap;
#[cfg(test)]
use std::sync::OnceLock as TestOnceLock;

#[cfg(test)]
const TEST_PROVIDER_SECRET_STORE_FAILURE_VALUE: &str =
    "__vibex_test_provider_secret_store_failure__";

#[cfg(test)]
pub(crate) fn test_provider_secret_store_failure_value() -> &'static str {
    TEST_PROVIDER_SECRET_STORE_FAILURE_VALUE
}

#[cfg(test)]
fn test_secret_store() -> &'static Mutex<HashMap<String, String>> {
    static STORE: TestOnceLock<Mutex<HashMap<String, String>>> = TestOnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Where a runtime writes newly stored provider secrets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderSecretStore {
    /// The desktop OS keychain.
    OsKeychain,
    /// A host-owned secret file under the configured root.
    HostFile,
}

/// Process-wide provider secret store selection.
///
/// A desktop shell keeps the default (OS keychain).  A headless server has no
/// usable keychain — Docker's default seccomp profile rejects the keyutils
/// syscalls the Linux keychain backend needs — so it stores provider secrets in
/// a host-owned file inside its runtime home instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderSecretStoreConfig {
    store: ProviderSecretStore,
    root: Option<PathBuf>,
}

impl ProviderSecretStoreConfig {
    pub fn os_keychain() -> Self {
        Self {
            store: ProviderSecretStore::OsKeychain,
            root: None,
        }
    }

    pub fn host_file(root: impl Into<PathBuf>) -> Self {
        Self {
            store: ProviderSecretStore::HostFile,
            root: Some(root.into()),
        }
    }

    pub fn store(&self) -> ProviderSecretStore {
        self.store
    }

    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }
}

static PROVIDER_SECRET_STORE: OnceLock<ProviderSecretStoreConfig> = OnceLock::new();

/// Selects the provider secret store for this process.  The first call wins, so
/// a desktop shell that never calls this keeps the OS keychain.
pub fn configure_provider_secret_store(config: ProviderSecretStoreConfig) {
    let _ = PROVIDER_SECRET_STORE.set(config);
}

fn provider_secret_store() -> ProviderSecretStoreConfig {
    PROVIDER_SECRET_STORE
        .get()
        .cloned()
        .unwrap_or_else(ProviderSecretStoreConfig::os_keychain)
}

/// The backend recorded for a secret that is being stored right now.
pub fn provider_secret_write_backend() -> ProviderSecretBackend {
    write_backend_for(&provider_secret_store())
}

fn write_backend_for(config: &ProviderSecretStoreConfig) -> ProviderSecretBackend {
    match config.store() {
        ProviderSecretStore::HostFile => ProviderSecretBackend::HostFile,
        ProviderSecretStore::OsKeychain => ProviderSecretBackend::OsKeychain,
    }
}

/// Whether `backend` names a secret this host stores locally.
pub fn is_local_secret_backend(backend: ProviderSecretBackend) -> bool {
    matches!(
        backend,
        ProviderSecretBackend::OsKeychain | ProviderSecretBackend::HostFile
    )
}

/// Human-readable storage hint recorded next to a secret reference.
pub fn provider_secret_storage_hint(backend: ProviderSecretBackend) -> &'static str {
    match backend {
        ProviderSecretBackend::HostFile => "stored on the runtime host",
        _ => "stored in Vibex OS keychain",
    }
}

pub fn store_provider_secret(lookup_key: &str, secret: &str) -> VibexResult<()> {
    let lookup_key = validate_lookup_key(lookup_key)?;
    if secret.is_empty() {
        return Err(VibexError::validation(
            "provider_secret_empty",
            "provider secret must not be empty",
        ));
    }

    #[cfg(test)]
    {
        if secret == TEST_PROVIDER_SECRET_STORE_FAILURE_VALUE {
            return Err(VibexError::storage(
                "provider_secret_keychain_store_failed",
                "failed to store provider secret in OS keychain",
            )
            .with_diagnostic("backend", "os_keychain")
            .with_diagnostic("error", "forced test keychain failure"));
        }
        test_secret_store()
            .lock()
            .map_err(|_| {
                VibexError::storage(
                    "provider_secret_store_lock_failed",
                    "failed to lock provider secret test store",
                )
            })?
            .insert(lookup_key.to_string(), secret.to_string());
        Ok(())
    }

    #[cfg(not(test))]
    {
        match provider_secret_store().store() {
            ProviderSecretStore::HostFile => {
                let root = host_file_root()?;
                store_host_file_secret(&root, lookup_key, secret)
            }
            ProviderSecretStore::OsKeychain => {
                #[cfg(feature = "os-keychain")]
                {
                    keyring_entry(lookup_key)?
                        .set_password(secret)
                        .map_err(|error| {
                            VibexError::storage(
                                "provider_secret_keychain_store_failed",
                                "failed to store provider secret in OS keychain",
                            )
                            .with_diagnostic("backend", "os_keychain")
                            .with_diagnostic("error", error.to_string())
                        })
                }
                #[cfg(not(feature = "os-keychain"))]
                {
                    Err(os_keychain_unavailable())
                }
            }
        }
    }
}

pub fn resolve_provider_secret(reference: &ProviderSecretReference) -> VibexResult<Option<String>> {
    resolve_provider_secret_reference(
        reference.backend,
        reference.setup_state,
        &reference.lookup_key,
    )
    .map_err(|error| error.with_diagnostic("secretKind", format!("{:?}", reference.secret_kind)))
}

pub fn resolve_provider_secret_reference(
    backend: ProviderSecretBackend,
    setup_state: ProviderSecretSetupState,
    lookup_key: &str,
) -> VibexResult<Option<String>> {
    if setup_state == ProviderSecretSetupState::Missing
        || backend == ProviderSecretBackend::Placeholder
    {
        return Ok(None);
    }

    match backend {
        ProviderSecretBackend::OsKeychain => load_os_secret(lookup_key),
        ProviderSecretBackend::HostFile => load_host_secret(lookup_key),
        ProviderSecretBackend::Environment => {
            let lookup_key = validate_lookup_key(lookup_key)?;
            Ok(std::env::var(lookup_key)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()))
        }
        ProviderSecretBackend::External => Err(VibexError::capability(
            "provider_secret_external_unsupported",
            "external provider secret backends are not supported by the local runtime yet",
        )),
        ProviderSecretBackend::Placeholder => Ok(None),
    }
}

pub fn delete_provider_secret(lookup_key: &str) -> VibexResult<()> {
    let lookup_key = validate_lookup_key(lookup_key)?;

    #[cfg(test)]
    {
        test_secret_store()
            .lock()
            .map_err(|_| {
                VibexError::storage(
                    "provider_secret_store_lock_failed",
                    "failed to lock provider secret test store",
                )
            })?
            .remove(lookup_key);
        Ok(())
    }

    #[cfg(not(test))]
    {
        match provider_secret_store().store() {
            ProviderSecretStore::HostFile => {
                let root = host_file_root()?;
                delete_host_file_secret(&root, lookup_key)?;
                // A desktop home reused as a server home can still hold an
                // earlier copy in the OS keychain; that cleanup is best effort.
                #[cfg(feature = "os-keychain")]
                {
                    let _ = delete_keychain_secret(lookup_key);
                }
                Ok(())
            }
            ProviderSecretStore::OsKeychain => {
                #[cfg(feature = "os-keychain")]
                {
                    delete_keychain_secret(lookup_key)
                }
                #[cfg(not(feature = "os-keychain"))]
                {
                    Err(os_keychain_unavailable())
                }
            }
        }
    }
}

pub fn preferred_api_key_reference<'a>(
    secrets: &'a [ProviderSecretReference],
    env_key: &str,
) -> Option<&'a ProviderSecretReference> {
    secrets
        .iter()
        .find(|secret| {
            secret.secret_kind == ProviderSecretKind::ApiKey
                && secret.lookup_key == env_key
                && secret.backend != ProviderSecretBackend::Placeholder
        })
        .or_else(|| {
            secrets.iter().find(|secret| {
                secret.secret_kind == ProviderSecretKind::ApiKey
                    && secret.backend != ProviderSecretBackend::Placeholder
            })
        })
        .or_else(|| {
            secrets
                .iter()
                .find(|secret| secret.secret_kind == ProviderSecretKind::ApiKey)
        })
}

#[cfg(not(test))]
fn host_file_root() -> VibexResult<PathBuf> {
    provider_secret_store()
        .root()
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            VibexError::process(
                "provider_secret_host_file_root_missing",
                "the host provider secret store has no runtime home configured",
            )
        })
}

/// Reads a secret recorded as [`ProviderSecretBackend::HostFile`].
fn load_host_secret(lookup_key: &str) -> VibexResult<Option<String>> {
    let lookup_key = validate_lookup_key(lookup_key)?;

    #[cfg(test)]
    {
        return Ok(test_secret_store()
            .lock()
            .map_err(|_| {
                VibexError::storage(
                    "provider_secret_store_lock_failed",
                    "failed to lock provider secret test store",
                )
            })?
            .get(lookup_key)
            .cloned());
    }

    #[cfg(not(test))]
    {
        let root = host_file_root()?;
        load_host_file_secret(&root, lookup_key)
    }
}

fn load_os_secret(lookup_key: &str) -> VibexResult<Option<String>> {
    let lookup_key = validate_lookup_key(lookup_key)?;

    #[cfg(test)]
    {
        return Ok(test_secret_store()
            .lock()
            .map_err(|_| {
                VibexError::storage(
                    "provider_secret_store_lock_failed",
                    "failed to lock provider secret test store",
                )
            })?
            .get(lookup_key)
            .cloned());
    }

    #[cfg(not(test))]
    {
        match provider_secret_store().store() {
            ProviderSecretStore::HostFile => {
                let root = host_file_root()?;
                if let Some(secret) = load_host_file_secret(&root, lookup_key)? {
                    return Ok(Some(secret));
                }
                // Best-effort fallback for a home that a desktop shell used
                // before it became a server home.
                #[cfg(feature = "os-keychain")]
                {
                    Ok(load_keychain_secret(lookup_key).ok().flatten())
                }
                #[cfg(not(feature = "os-keychain"))]
                {
                    Ok(None)
                }
            }
            ProviderSecretStore::OsKeychain => {
                #[cfg(feature = "os-keychain")]
                {
                    load_keychain_secret(lookup_key)
                }
                #[cfg(not(feature = "os-keychain"))]
                {
                    Err(os_keychain_unavailable())
                }
            }
        }
    }
}

/// The server was built without the keychain backend. Selecting it explicitly
/// must fail loudly rather than silently falling back to a plaintext file.
#[cfg(not(feature = "os-keychain"))]
fn os_keychain_unavailable() -> VibexError {
    VibexError::capability(
        "provider_secret_keychain_unavailable",
        "this build has no OS keychain support; set VIBEX_PROVIDER_SECRET_STORE=file",
    )
    .with_diagnostic("backend", "os_keychain")
}

#[cfg(all(not(test), feature = "os-keychain"))]
fn load_keychain_secret(lookup_key: &str) -> VibexResult<Option<String>> {
    match keyring_entry(lookup_key)?.get_password() {
        Ok(secret) => Ok(Some(secret)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(VibexError::storage(
            "provider_secret_keychain_read_failed",
            "failed to read provider secret from OS keychain",
        )
        .with_diagnostic("backend", "os_keychain")
        .with_diagnostic("error", error.to_string())),
    }
}

#[cfg(all(not(test), feature = "os-keychain"))]
fn delete_keychain_secret(lookup_key: &str) -> VibexResult<()> {
    match keyring_entry(lookup_key)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(VibexError::storage(
            "provider_secret_keychain_delete_failed",
            "failed to delete provider secret from OS keychain",
        )
        .with_diagnostic("backend", "os_keychain")
        .with_diagnostic("error", error.to_string())),
    }
}

static HOST_SECRET_FILE_LOCK: Mutex<()> = Mutex::new(());
static HOST_SECRET_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn lock_host_secret_file() -> MutexGuard<'static, ()> {
    HOST_SECRET_FILE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn unique_host_secret_temp_path(path: &Path) -> PathBuf {
    let seq = HOST_SECRET_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("secrets.json");
    path.with_file_name(format!("{file_name}.{}.{seq}.tmp", std::process::id()))
}

fn host_secret_path(root: &Path) -> PathBuf {
    root.join(HOST_SECRET_FILE)
}

fn store_host_file_secret(root: &Path, lookup_key: &str, secret: &str) -> VibexResult<()> {
    let _guard = lock_host_secret_file();
    let mut secrets = read_host_secret_file(root)?;
    secrets.insert(lookup_key.to_string(), secret.to_string());
    write_host_secret_file(root, &secrets)
}

fn load_host_file_secret(root: &Path, lookup_key: &str) -> VibexResult<Option<String>> {
    let _guard = lock_host_secret_file();
    Ok(read_host_secret_file(root)?
        .get(lookup_key)
        .cloned()
        .filter(|secret| !secret.is_empty()))
}

fn delete_host_file_secret(root: &Path, lookup_key: &str) -> VibexResult<()> {
    let _guard = lock_host_secret_file();
    let mut secrets = read_host_secret_file(root)?;
    if secrets.remove(lookup_key).is_none() {
        return Ok(());
    }
    write_host_secret_file(root, &secrets)
}

fn read_private_secret_file_bytes(
    path: &Path,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, std::io::Error> {
    let (file, fstat) = match open_regular_file_single_open(path) {
        Ok(opened) => opened,
        Err(ConfinedFileReadError::NotFound) => return Ok(None),
        Err(ConfinedFileReadError::Io(err)) => return Err(err),
        Err(other) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                other.to_string(),
            ));
        }
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if (fstat.permissions().mode() & 0o777) != 0o600 {
            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
    }
    if fstat.len() > max_bytes as u64 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("secret file exceeds {max_bytes}-byte limit"),
        ));
    }
    let initial_cap =
        usize::try_from(fstat.len().min(max_bytes as u64).min(64 * 1024)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_cap);
    std::io::Read::take(file, (max_bytes as u64).saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("secret file exceeds {max_bytes}-byte limit"),
        ));
    }
    Ok(Some(bytes))
}

fn read_host_secret_file(root: &Path) -> VibexResult<BTreeMap<String, String>> {
    let path = host_secret_path(root);
    let Some(bytes) = read_private_secret_file_bytes(&path, MAX_HOST_SECRET_FILE_BYTES)
        .map_err(|error| host_secret_file_error("read", &path, &error))?
    else {
        return Ok(BTreeMap::new());
    };
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(BTreeMap::new());
    }
    serde_json::from_slice(&bytes).map_err(|error| {
        VibexError::storage(
            "provider_secret_host_file_read_failed",
            "provider secret file is not valid JSON",
        )
        .with_diagnostic("backend", "host_file")
        .with_diagnostic("path", path.display().to_string())
        .with_diagnostic("error", error.to_string())
    })
}

const HOST_SECRET_TEMP_RETRIES: usize = 64;

fn create_unique_host_secret_temp(path: &Path) -> std::io::Result<(PathBuf, std::fs::File)> {
    for _ in 0..HOST_SECRET_TEMP_RETRIES {
        let temp_path = unique_host_secret_temp_path(path);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&temp_path) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if let Err(error) = file.set_permissions(std::fs::Permissions::from_mode(0o600))
                    {
                        drop(file);
                        let _ = std::fs::remove_file(&temp_path);
                        return Err(error);
                    }
                }
                return Ok((temp_path, file));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "failed to allocate unique temporary host secret file",
    ))
}

fn write_host_secret_file_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let (temp_path, mut file) = create_unique_host_secret_temp(path)?;
    let result = (|| -> std::io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp_path, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp_path);
    }
    result
}

fn write_host_secret_file(root: &Path, secrets: &BTreeMap<String, String>) -> VibexResult<()> {
    std::fs::create_dir_all(root)
        .map_err(|error| host_secret_file_error("create", root, &error))?;
    let path = host_secret_path(root);
    let bytes = serde_json::to_vec_pretty(secrets).map_err(|error| {
        VibexError::storage(
            "provider_secret_host_file_write_failed",
            "provider secret file could not be encoded",
        )
        .with_diagnostic("backend", "host_file")
        .with_diagnostic("error", error.to_string())
    })?;
    write_host_secret_file_atomic(&path, &bytes)
        .map_err(|error| host_secret_file_error("write", &path, &error))
}

fn host_secret_file_error(action: &'static str, path: &Path, error: &std::io::Error) -> VibexError {
    let code = match action {
        "read" => "provider_secret_host_file_read_failed",
        "create" => "provider_secret_host_file_create_failed",
        _ => "provider_secret_host_file_write_failed",
    };
    VibexError::storage(code, "provider secret file could not be accessed")
        .with_diagnostic("backend", "host_file")
        .with_diagnostic("path", path.display().to_string())
        .with_diagnostic("error", error.to_string())
}

fn validate_lookup_key(lookup_key: &str) -> VibexResult<&str> {
    let lookup_key = lookup_key.trim();
    if lookup_key.is_empty() || lookup_key.contains('\0') {
        return Err(VibexError::validation(
            "provider_secret_lookup_key_invalid",
            "provider secret lookup key is invalid",
        ));
    }
    Ok(lookup_key)
}

/// Where the runtime writes newly stored IM channel secrets.  This shares the
/// same process-wide selection as Provider secrets: a desktop keeps the OS
/// keychain, a headless server keeps a host-owned file.
pub fn im_secret_write_backend() -> ProviderSecretBackend {
    provider_secret_write_backend()
}

pub fn store_im_secret(lookup_key: &str, secret: &str) -> VibexResult<()> {
    let lookup_key = validate_lookup_key(lookup_key)?;
    if secret.is_empty() {
        return Err(VibexError::validation(
            "im_secret_empty",
            "IM channel secret must not be empty",
        ));
    }

    #[cfg(test)]
    {
        test_secret_store()
            .lock()
            .map_err(|_| {
                VibexError::storage(
                    "im_secret_store_lock_failed",
                    "failed to lock IM secret test store",
                )
            })?
            .insert(lookup_key.to_string(), secret.to_string());
        Ok(())
    }

    #[cfg(not(test))]
    {
        match provider_secret_store().store() {
            ProviderSecretStore::HostFile => {
                let root = host_file_root()?;
                store_im_host_file_secret(&root, lookup_key, secret)
            }
            ProviderSecretStore::OsKeychain => {
                #[cfg(feature = "os-keychain")]
                {
                    im_keyring_entry(lookup_key)?
                        .set_password(secret)
                        .map_err(|error| {
                            VibexError::storage(
                                "im_secret_keychain_store_failed",
                                "failed to store IM channel secret in OS keychain",
                            )
                            .with_diagnostic("backend", "os_keychain")
                            .with_diagnostic("error", error.to_string())
                        })
                }
                #[cfg(not(feature = "os-keychain"))]
                {
                    Err(os_keychain_unavailable())
                }
            }
        }
    }
}

pub fn resolve_im_secret(lookup_key: &str) -> VibexResult<Option<String>> {
    let lookup_key = validate_lookup_key(lookup_key)?;

    #[cfg(test)]
    {
        return Ok(test_secret_store()
            .lock()
            .map_err(|_| {
                VibexError::storage(
                    "im_secret_store_lock_failed",
                    "failed to lock IM secret test store",
                )
            })?
            .get(lookup_key)
            .cloned());
    }

    #[cfg(not(test))]
    {
        match provider_secret_store().store() {
            ProviderSecretStore::HostFile => {
                let root = host_file_root()?;
                load_im_host_file_secret(&root, lookup_key)
            }
            ProviderSecretStore::OsKeychain => {
                #[cfg(feature = "os-keychain")]
                {
                    match im_keyring_entry(lookup_key)?.get_password() {
                        Ok(secret) => Ok(Some(secret)),
                        Err(keyring::Error::NoEntry) => Ok(None),
                        Err(error) => Err(VibexError::storage(
                            "im_secret_keychain_read_failed",
                            "failed to read IM channel secret from OS keychain",
                        )
                        .with_diagnostic("backend", "os_keychain")
                        .with_diagnostic("error", error.to_string())),
                    }
                }
                #[cfg(not(feature = "os-keychain"))]
                {
                    Err(os_keychain_unavailable())
                }
            }
        }
    }
}

pub fn delete_im_secret(lookup_key: &str) -> VibexResult<()> {
    let lookup_key = validate_lookup_key(lookup_key)?;

    #[cfg(test)]
    {
        test_secret_store()
            .lock()
            .map_err(|_| {
                VibexError::storage(
                    "im_secret_store_lock_failed",
                    "failed to lock IM secret test store",
                )
            })?
            .remove(lookup_key);
        Ok(())
    }

    #[cfg(not(test))]
    {
        match provider_secret_store().store() {
            ProviderSecretStore::HostFile => {
                let root = host_file_root()?;
                delete_im_host_file_secret(&root, lookup_key)
            }
            ProviderSecretStore::OsKeychain => {
                #[cfg(feature = "os-keychain")]
                {
                    match im_keyring_entry(lookup_key)?.delete_credential() {
                        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                        Err(error) => Err(VibexError::storage(
                            "im_secret_keychain_delete_failed",
                            "failed to delete IM channel secret from OS keychain",
                        )
                        .with_diagnostic("backend", "os_keychain")
                        .with_diagnostic("error", error.to_string())),
                    }
                }
                #[cfg(not(feature = "os-keychain"))]
                {
                    Err(os_keychain_unavailable())
                }
            }
        }
    }
}

#[cfg(all(not(test), feature = "os-keychain"))]
fn im_keyring_entry(lookup_key: &str) -> VibexResult<keyring::Entry> {
    keyring::Entry::new(VIBEX_IM_SECRET_SERVICE, lookup_key).map_err(|error| {
        VibexError::storage(
            "im_secret_keychain_entry_failed",
            "failed to open IM channel secret keychain entry",
        )
        .with_diagnostic("backend", "os_keychain")
        .with_diagnostic("error", error.to_string())
    })
}

fn im_host_secret_path(root: &Path) -> PathBuf {
    root.join(IM_HOST_SECRET_FILE)
}

/// The IM host-file write/store/delete helpers are reached only from the
/// `not(test)` branches of [`resolve_im_secret`], [`store_im_secret`], and
/// [`delete_im_secret`]: the tests answer from the in-memory store instead, so
/// without this gate they read as dead code in a test build.
#[cfg(not(test))]
fn store_im_host_file_secret(root: &Path, lookup_key: &str, secret: &str) -> VibexResult<()> {
    let _guard = lock_host_secret_file();
    let mut secrets = read_im_host_secret_file(root)?;
    secrets.insert(lookup_key.to_string(), secret.to_string());
    write_im_host_secret_file(root, &secrets)
}

#[cfg(not(test))]
fn load_im_host_file_secret(root: &Path, lookup_key: &str) -> VibexResult<Option<String>> {
    let _guard = lock_host_secret_file();
    Ok(read_im_host_secret_file(root)?
        .get(lookup_key)
        .cloned()
        .filter(|secret| !secret.is_empty()))
}

#[cfg(not(test))]
fn delete_im_host_file_secret(root: &Path, lookup_key: &str) -> VibexResult<()> {
    let _guard = lock_host_secret_file();
    let mut secrets = read_im_host_secret_file(root)?;
    if secrets.remove(lookup_key).is_none() {
        return Ok(());
    }
    write_im_host_secret_file(root, &secrets)
}

fn read_im_host_secret_file(root: &Path) -> VibexResult<BTreeMap<String, String>> {
    let path = im_host_secret_path(root);
    let Some(bytes) = read_private_secret_file_bytes(&path, MAX_HOST_SECRET_FILE_BYTES)
        .map_err(|error| im_host_secret_file_error("read", &path, &error))?
    else {
        return Ok(BTreeMap::new());
    };
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(BTreeMap::new());
    }
    serde_json::from_slice(&bytes).map_err(|error| {
        VibexError::storage(
            "im_secret_host_file_read_failed",
            "IM secret file is not valid JSON",
        )
        .with_diagnostic("backend", "host_file")
        .with_diagnostic("path", path.display().to_string())
        .with_diagnostic("error", error.to_string())
    })
}

#[cfg(not(test))]
fn write_im_host_secret_file(root: &Path, secrets: &BTreeMap<String, String>) -> VibexResult<()> {
    std::fs::create_dir_all(root)
        .map_err(|error| im_host_secret_file_error("create", root, &error))?;
    let path = im_host_secret_path(root);
    let bytes = serde_json::to_vec_pretty(secrets).map_err(|error| {
        VibexError::storage(
            "im_secret_host_file_write_failed",
            "IM secret file could not be encoded",
        )
        .with_diagnostic("backend", "host_file")
        .with_diagnostic("error", error.to_string())
    })?;
    write_host_secret_file_atomic(&path, &bytes)
        .map_err(|error| im_host_secret_file_error("write", &path, &error))
}

fn im_host_secret_file_error(
    action: &'static str,
    path: &Path,
    error: &std::io::Error,
) -> VibexError {
    let code = match action {
        "read" => "im_secret_host_file_read_failed",
        "create" => "im_secret_host_file_create_failed",
        _ => "im_secret_host_file_write_failed",
    };
    VibexError::storage(code, "IM secret file could not be accessed")
        .with_diagnostic("backend", "host_file")
        .with_diagnostic("path", path.display().to_string())
        .with_diagnostic("error", error.to_string())
}

#[cfg(all(not(test), feature = "os-keychain"))]
fn keyring_entry(lookup_key: &str) -> VibexResult<keyring::Entry> {
    keyring::Entry::new(VIBEX_SECRET_SERVICE, lookup_key).map_err(|error| {
        VibexError::storage(
            "provider_secret_keychain_entry_failed",
            "failed to open provider secret keychain entry",
        )
        .with_diagnostic("backend", "os_keychain")
        .with_diagnostic("error", error.to_string())
    })
}

/// Stores a Cloud Assistant credential in the OS keychain (desktop) or host-owned
/// secret file (headless server). Raw credentials never enter SQLite.
pub fn store_cloud_assistant_secret(lookup_key: &str, secret: &str) -> VibexResult<()> {
    let lookup_key = validate_lookup_key(lookup_key)?;
    if secret.is_empty() {
        return Err(VibexError::validation(
            "cloud_assistant_secret_empty",
            "cloud assistant secret must not be empty",
        ));
    }

    #[cfg(test)]
    {
        test_secret_store()
            .lock()
            .map_err(|_| {
                VibexError::storage(
                    "cloud_assistant_secret_store_lock_failed",
                    "failed to lock cloud assistant secret test store",
                )
            })?
            .insert(format!("ca:{lookup_key}"), secret.to_string());
        Ok(())
    }

    #[cfg(not(test))]
    {
        match provider_secret_store().store() {
            ProviderSecretStore::HostFile => {
                let root = host_file_root()?;
                store_cloud_assistant_host_file_secret(&root, lookup_key, secret)
            }
            ProviderSecretStore::OsKeychain => {
                #[cfg(feature = "os-keychain")]
                {
                    cloud_assistant_keyring_entry(lookup_key)?
                        .set_password(secret)
                        .map_err(|error| {
                            VibexError::storage(
                                "cloud_assistant_secret_keychain_store_failed",
                                "failed to store cloud assistant secret in OS keychain",
                            )
                            .with_diagnostic("backend", "os_keychain")
                            .with_diagnostic("error", error.to_string())
                        })
                }
                #[cfg(not(feature = "os-keychain"))]
                {
                    Err(os_keychain_unavailable())
                }
            }
        }
    }
}

/// Resolves a previously stored Cloud Assistant credential from the local secret store.
pub fn resolve_cloud_assistant_secret(lookup_key: &str) -> VibexResult<Option<String>> {
    let lookup_key = validate_lookup_key(lookup_key)?;

    #[cfg(test)]
    {
        return Ok(test_secret_store()
            .lock()
            .map_err(|_| {
                VibexError::storage(
                    "cloud_assistant_secret_store_lock_failed",
                    "failed to lock cloud assistant secret test store",
                )
            })?
            .get(&format!("ca:{lookup_key}"))
            .cloned());
    }

    #[cfg(not(test))]
    {
        match provider_secret_store().store() {
            ProviderSecretStore::HostFile => {
                let root = host_file_root()?;
                load_cloud_assistant_host_file_secret(&root, lookup_key)
            }
            ProviderSecretStore::OsKeychain => {
                #[cfg(feature = "os-keychain")]
                {
                    match cloud_assistant_keyring_entry(lookup_key)?.get_password() {
                        Ok(secret) => Ok(Some(secret)),
                        Err(keyring::Error::NoEntry) => Ok(None),
                        Err(error) => Err(VibexError::storage(
                            "cloud_assistant_secret_keychain_read_failed",
                            "failed to read cloud assistant secret from OS keychain",
                        )
                        .with_diagnostic("backend", "os_keychain")
                        .with_diagnostic("error", error.to_string())),
                    }
                }
                #[cfg(not(feature = "os-keychain"))]
                {
                    Err(os_keychain_unavailable())
                }
            }
        }
    }
}

/// Removes a Cloud Assistant credential from the local secret store.
pub fn delete_cloud_assistant_secret(lookup_key: &str) -> VibexResult<()> {
    let lookup_key = validate_lookup_key(lookup_key)?;

    #[cfg(test)]
    {
        test_secret_store()
            .lock()
            .map_err(|_| {
                VibexError::storage(
                    "cloud_assistant_secret_store_lock_failed",
                    "failed to lock cloud assistant secret test store",
                )
            })?
            .remove(&format!("ca:{lookup_key}"));
        Ok(())
    }

    #[cfg(not(test))]
    {
        match provider_secret_store().store() {
            ProviderSecretStore::HostFile => {
                let root = host_file_root()?;
                delete_cloud_assistant_host_file_secret(&root, lookup_key)
            }
            ProviderSecretStore::OsKeychain => {
                #[cfg(feature = "os-keychain")]
                {
                    match cloud_assistant_keyring_entry(lookup_key)?.delete_credential() {
                        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                        Err(error) => Err(VibexError::storage(
                            "cloud_assistant_secret_keychain_delete_failed",
                            "failed to delete cloud assistant secret from OS keychain",
                        )
                        .with_diagnostic("backend", "os_keychain")
                        .with_diagnostic("error", error.to_string())),
                    }
                }
                #[cfg(not(feature = "os-keychain"))]
                {
                    Err(os_keychain_unavailable())
                }
            }
        }
    }
}

#[cfg(all(not(test), feature = "os-keychain"))]
fn cloud_assistant_keyring_entry(lookup_key: &str) -> VibexResult<keyring::Entry> {
    keyring::Entry::new(VIBEX_CLOUD_ASSISTANT_SECRET_SERVICE, lookup_key).map_err(|error| {
        VibexError::storage(
            "cloud_assistant_secret_keychain_entry_failed",
            "failed to open cloud assistant secret keychain entry",
        )
        .with_diagnostic("backend", "os_keychain")
        .with_diagnostic("error", error.to_string())
    })
}

#[cfg(not(test))]
fn cloud_assistant_host_secret_path(root: &Path) -> PathBuf {
    root.join(CLOUD_ASSISTANT_HOST_SECRET_FILE)
}

#[cfg(not(test))]
fn store_cloud_assistant_host_file_secret(
    root: &Path,
    lookup_key: &str,
    secret: &str,
) -> VibexResult<()> {
    let _guard = lock_host_secret_file();
    let mut secrets = read_cloud_assistant_host_secret_file(root)?;
    secrets.insert(lookup_key.to_string(), secret.to_string());
    write_cloud_assistant_host_secret_file(root, &secrets)
}

#[cfg(not(test))]
fn load_cloud_assistant_host_file_secret(
    root: &Path,
    lookup_key: &str,
) -> VibexResult<Option<String>> {
    let _guard = lock_host_secret_file();
    Ok(read_cloud_assistant_host_secret_file(root)?
        .get(lookup_key)
        .cloned()
        .filter(|secret| !secret.is_empty()))
}

#[cfg(not(test))]
fn delete_cloud_assistant_host_file_secret(root: &Path, lookup_key: &str) -> VibexResult<()> {
    let _guard = lock_host_secret_file();
    let mut secrets = read_cloud_assistant_host_secret_file(root)?;
    if secrets.remove(lookup_key).is_none() {
        return Ok(());
    }
    write_cloud_assistant_host_secret_file(root, &secrets)
}

#[cfg(not(test))]
fn read_cloud_assistant_host_secret_file(root: &Path) -> VibexResult<BTreeMap<String, String>> {
    let path = cloud_assistant_host_secret_path(root);
    let Some(bytes) = read_private_secret_file_bytes(&path, MAX_HOST_SECRET_FILE_BYTES)
        .map_err(|error| cloud_assistant_host_secret_file_error("read", &path, &error))?
    else {
        return Ok(BTreeMap::new());
    };
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(BTreeMap::new());
    }
    serde_json::from_slice(&bytes).map_err(|error| {
        VibexError::storage(
            "cloud_assistant_secret_host_file_read_failed",
            "cloud assistant secret file is not valid JSON",
        )
        .with_diagnostic("backend", "host_file")
        .with_diagnostic("path", path.display().to_string())
        .with_diagnostic("error", error.to_string())
    })
}

#[cfg(not(test))]
fn write_cloud_assistant_host_secret_file(
    root: &Path,
    secrets: &BTreeMap<String, String>,
) -> VibexResult<()> {
    std::fs::create_dir_all(root)
        .map_err(|error| cloud_assistant_host_secret_file_error("create", root, &error))?;
    let path = cloud_assistant_host_secret_path(root);
    let bytes = serde_json::to_vec_pretty(secrets).map_err(|error| {
        VibexError::storage(
            "cloud_assistant_secret_host_file_write_failed",
            "cloud assistant secret file could not be encoded",
        )
        .with_diagnostic("backend", "host_file")
        .with_diagnostic("error", error.to_string())
    })?;
    write_host_secret_file_atomic(&path, &bytes)
        .map_err(|error| cloud_assistant_host_secret_file_error("write", &path, &error))
}

#[cfg(not(test))]
fn cloud_assistant_host_secret_file_error(
    action: &'static str,
    path: &Path,
    error: &std::io::Error,
) -> VibexError {
    let code = match action {
        "read" => "cloud_assistant_secret_host_file_read_failed",
        "create" => "cloud_assistant_secret_host_file_create_failed",
        _ => "cloud_assistant_secret_host_file_write_failed",
    };
    VibexError::storage(code, "cloud assistant secret file could not be accessed")
        .with_diagnostic("backend", "host_file")
        .with_diagnostic("path", path.display().to_string())
        .with_diagnostic("error", error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(feature = "os-keychain"))]
    #[test]
    fn selecting_the_os_keychain_without_the_feature_is_an_explicit_error() {
        let error = os_keychain_unavailable();
        assert_eq!(error.code, "provider_secret_keychain_unavailable");
        assert!(error.message.contains("VIBEX_PROVIDER_SECRET_STORE=file"));
    }

    #[test]
    fn host_secret_file_round_trips_and_stays_private() {
        let dir = tempfile::tempdir().unwrap();
        store_host_file_secret(dir.path(), "vibex-provider-secret-1", "sk-one").unwrap();
        store_host_file_secret(dir.path(), "vibex-provider-secret-2", "sk-two").unwrap();
        assert_eq!(
            load_host_file_secret(dir.path(), "vibex-provider-secret-1")
                .unwrap()
                .as_deref(),
            Some("sk-one")
        );
        assert_eq!(
            load_host_file_secret(dir.path(), "vibex-provider-secret-missing").unwrap(),
            None
        );
        delete_host_file_secret(dir.path(), "vibex-provider-secret-1").unwrap();
        assert_eq!(
            load_host_file_secret(dir.path(), "vibex-provider-secret-1").unwrap(),
            None
        );
        assert_eq!(
            load_host_file_secret(dir.path(), "vibex-provider-secret-2")
                .unwrap()
                .as_deref(),
            Some("sk-two")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(host_secret_path(dir.path()))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "the host secret file must stay owner-only");
        }
    }

    #[test]
    fn host_secret_file_tolerates_a_missing_or_empty_file() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_host_file_secret(dir.path(), "any").unwrap(), None);
        std::fs::write(host_secret_path(dir.path()), b"\n").unwrap();
        assert_eq!(load_host_file_secret(dir.path(), "any").unwrap(), None);
    }

    #[test]
    fn write_backend_tracks_the_configured_store() {
        assert_eq!(
            write_backend_for(&ProviderSecretStoreConfig::os_keychain()),
            ProviderSecretBackend::OsKeychain
        );
        assert_eq!(
            write_backend_for(&ProviderSecretStoreConfig::host_file("/data")),
            ProviderSecretBackend::HostFile
        );
        assert!(is_local_secret_backend(ProviderSecretBackend::HostFile));
        assert!(is_local_secret_backend(ProviderSecretBackend::OsKeychain));
        assert!(!is_local_secret_backend(ProviderSecretBackend::Environment));
        assert_eq!(
            provider_secret_storage_hint(ProviderSecretBackend::HostFile),
            "stored on the runtime host"
        );
        assert_eq!(
            provider_secret_storage_hint(ProviderSecretBackend::OsKeychain),
            "stored in Vibex OS keychain"
        );
    }

    #[test]
    fn host_secret_file_handles_concurrent_reads_writes_and_deletes() {
        let dir = tempfile::tempdir().unwrap();
        std::thread::scope(|scope| {
            for worker in 0..8 {
                let root = dir.path();
                scope.spawn(move || {
                    for iter in 0..5 {
                        let key = format!("worker-{worker}-secret-{iter}");
                        let value = format!("val-{worker}-{iter}");
                        store_host_file_secret(root, &key, &value).unwrap();
                        assert_eq!(
                            load_host_file_secret(root, &key).unwrap().as_deref(),
                            Some(value.as_str())
                        );
                        delete_host_file_secret(root, &key).unwrap();
                        assert_eq!(load_host_file_secret(root, &key).unwrap(), None);
                    }
                });
            }
        });
    }

    #[cfg(unix)]
    #[test]
    fn host_secret_file_write_skips_preexisting_symlink_and_enforces_0600() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let _guard = lock_host_secret_file();
        let dir = tempfile::tempdir().unwrap();
        let path = host_secret_path(dir.path());
        let victim = dir.path().join("victim.txt");
        std::fs::write(&victim, "untouched").unwrap();

        let next_seq = HOST_SECRET_TEMP_COUNTER.load(Ordering::Relaxed);
        let trap_tmp = dir.path().join(format!(
            "{HOST_SECRET_FILE}.{}.{next_seq}.tmp",
            std::process::id()
        ));
        symlink(&victim, &trap_tmp).unwrap();

        let mut secrets = BTreeMap::new();
        secrets.insert("k".to_string(), "super-secret".to_string());
        write_host_secret_file(dir.path(), &secrets).expect("retry should skip symlink collision");

        assert_eq!(
            std::fs::read_to_string(&victim).unwrap(),
            "untouched",
            "symlink target must never be overwritten"
        );
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "secret file must have 0600 permissions");
        let parsed: BTreeMap<String, String> =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(parsed.get("k").map(String::as_str), Some("super-secret"));
    }

    #[test]
    fn host_secret_file_write_cleans_up_temp_file_on_failure() {
        let _guard = lock_host_secret_file();
        let dir = tempfile::tempdir().unwrap();
        let target_as_dir = host_secret_path(dir.path());
        std::fs::create_dir_all(&target_as_dir).unwrap();

        let mut secrets = BTreeMap::new();
        secrets.insert("k".to_string(), "secret".to_string());
        let err = write_host_secret_file(dir.path(), &secrets)
            .expect_err("renaming onto a directory must fail");
        assert_eq!(err.code, "provider_secret_host_file_write_failed");

        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "failed write must clean up its temp file, found: {leftovers:?}"
        );
    }

    #[test]
    fn host_secret_file_read_rejects_oversized_and_directory_paths() {
        let dir = tempfile::tempdir().unwrap();

        // Missing IM secret file returns an empty map without error.
        assert!(read_im_host_secret_file(dir.path()).unwrap().is_empty());

        // Oversized provider and IM secret files (> 4 MiB) are rejected.
        let oversized_provider = host_secret_path(dir.path());
        std::fs::File::create(&oversized_provider)
            .unwrap()
            .set_len((MAX_HOST_SECRET_FILE_BYTES + 1) as u64)
            .unwrap();
        let err = load_host_file_secret(dir.path(), "k")
            .expect_err("oversized provider secret file must be rejected");
        assert_eq!(err.code, "provider_secret_host_file_read_failed");

        let oversized_im = im_host_secret_path(dir.path());
        std::fs::File::create(&oversized_im)
            .unwrap()
            .set_len((MAX_HOST_SECRET_FILE_BYTES + 1) as u64)
            .unwrap();
        let err = read_im_host_secret_file(dir.path())
            .expect_err("oversized IM secret file must be rejected");
        assert_eq!(err.code, "im_secret_host_file_read_failed");

        // Directory at either secret file path is rejected.
        let dir_case = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(host_secret_path(dir_case.path())).unwrap();
        std::fs::create_dir_all(im_host_secret_path(dir_case.path())).unwrap();
        let err = read_host_secret_file(dir_case.path())
            .expect_err("directory at provider secret path must be rejected");
        assert_eq!(err.code, "provider_secret_host_file_read_failed");
        let err = read_im_host_secret_file(dir_case.path())
            .expect_err("directory at IM secret path must be rejected");
        assert_eq!(err.code, "im_secret_host_file_read_failed");
    }

    #[cfg(unix)]
    #[test]
    fn host_secret_file_read_rejects_symlinks_and_fifos_without_blocking() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        // Symlinks must be rejected without opening or modifying their targets.
        let sym_dir = tempfile::tempdir().unwrap();
        let target = sym_dir.path().join("outside-secrets.json");
        std::fs::write(&target, r#"{"k":"do-not-read"}"#).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();

        symlink(&target, host_secret_path(sym_dir.path())).unwrap();
        symlink(&target, im_host_secret_path(sym_dir.path())).unwrap();

        let err = load_host_file_secret(sym_dir.path(), "k")
            .expect_err("symlinked provider secret file must be rejected");
        assert_eq!(err.code, "provider_secret_host_file_read_failed");

        let err = read_im_host_secret_file(sym_dir.path())
            .expect_err("symlinked IM secret file must be rejected");
        assert_eq!(err.code, "im_secret_host_file_read_failed");

        let target_mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            target_mode, 0o644,
            "O_NOFOLLOW must reject symlink without touching target permissions"
        );

        // FIFOs must be rejected immediately without blocking on open/read.
        let fifo_dir = tempfile::tempdir().unwrap();
        let provider_fifo = host_secret_path(fifo_dir.path());
        let status = std::process::Command::new("mkfifo")
            .arg(&provider_fifo)
            .status()
            .expect("spawn mkfifo");
        assert!(status.success(), "mkfifo failed for provider secret FIFO");

        let im_fifo = im_host_secret_path(fifo_dir.path());
        let status = std::process::Command::new("mkfifo")
            .arg(&im_fifo)
            .status()
            .expect("spawn mkfifo");
        assert!(status.success(), "mkfifo failed for IM secret FIFO");

        let err = load_host_file_secret(fifo_dir.path(), "k")
            .expect_err("FIFO at provider secret path must be rejected without blocking");
        assert_eq!(err.code, "provider_secret_host_file_read_failed");

        let err = read_im_host_secret_file(fifo_dir.path())
            .expect_err("FIFO at IM secret path must be rejected without blocking");
        assert_eq!(err.code, "im_secret_host_file_read_failed");
    }

    #[cfg(unix)]
    #[test]
    fn host_secret_file_read_tightens_permissive_0644_mode_to_0600() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let provider_path = host_secret_path(dir.path());
        std::fs::write(&provider_path, r#"{"k":"provider-secret"}"#).unwrap();
        std::fs::set_permissions(&provider_path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            std::fs::metadata(&provider_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o644
        );

        assert_eq!(
            load_host_file_secret(dir.path(), "k").unwrap().as_deref(),
            Some("provider-secret")
        );
        assert_eq!(
            std::fs::metadata(&provider_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600,
            "reading an overly permissive provider secret file must tighten mode to 0600"
        );

        let im_path = im_host_secret_path(dir.path());
        std::fs::write(&im_path, r#"{"bot":"im-secret"}"#).unwrap();
        std::fs::set_permissions(&im_path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            read_im_host_secret_file(dir.path())
                .unwrap()
                .get("bot")
                .map(String::as_str),
            Some("im-secret")
        );
        assert_eq!(
            std::fs::metadata(&im_path).unwrap().permissions().mode() & 0o777,
            0o600,
            "reading an overly permissive IM secret file must tighten mode to 0600"
        );
    }
}
