//! The file the phone keeps its paired runtimes in.
//!
//! One JSON document in the app's data directory. A credential is a bearer
//! grant, so the file is written with owner-only permissions where the
//! platform has them, and atomically: a crash leaves the previous file intact
//! rather than a half-written one.
//!
//! The schema is versioned and `deny_unknown_fields` at both levels, so a
//! store written by a newer build is refused rather than silently misread.

use std::{
    borrow::Cow,
    fs,
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use serde::{Deserialize, Serialize};
use vibex_backend::{BackendError, BackendResult};

use crate::pairing::MobileCredentialBundle;

static NEXT_TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

const MAX_PAIRING_STORE_BYTES: u64 = 4 * 1024 * 1024;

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

fn read_pairing_store_bytes(path: &Path, max_bytes: u64) -> BackendResult<Option<Vec<u8>>> {
    let lstat = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(read_error(&error)),
    };
    if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
        return Err(read_error(&std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "pairing store path is a symlink or not a regular file",
        )));
    }

    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(unix_o_nofollow_flag());
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(read_error(&error)),
    };
    let fstat = file.metadata().map_err(|error| read_error(&error))?;
    if !fstat.is_file() {
        return Err(read_error(&std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "pairing store path is not a regular file",
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (lstat.dev(), lstat.ino()) != (fstat.dev(), fstat.ino()) {
            return Err(read_error(&std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "pairing store path changed while opening",
            )));
        }
    }
    if fstat.len() > max_bytes {
        return Err(BackendError::failed(
            "mobile_pairing_store_invalid",
            format!("the pairing store exceeds the maximum allowed size of {max_bytes} bytes"),
        ));
    }

    let initial_cap = usize::try_from(fstat.len().min(max_bytes).min(64 * 1024)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| read_error(&error))?;
    if (bytes.len() as u64) > max_bytes {
        return Err(BackendError::failed(
            "mobile_pairing_store_invalid",
            format!("the pairing store exceeds the maximum allowed size of {max_bytes} bytes"),
        ));
    }
    Ok(Some(bytes))
}

/// The version of the store file this build writes and reads.
pub const PAIRING_STORE_SCHEMA_VERSION: &str = "vibex-mobile-pairing-store.v1";

/// The document on disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PairingStoreFile {
    /// The schema this file was written with.
    pub schema_version: String,
    /// The runtimes, most recent first.
    #[serde(default)]
    pub runtimes: Vec<MobileCredentialBundle>,
}

/// The phone's saved runtimes, in one file.
#[derive(Clone, Debug)]
pub struct PairingStore {
    path: PathBuf,
}

impl PairingStore {
    /// A store at `path`; the file need not exist yet.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The file the store reads and writes.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The saved runtimes, most recent first.
    ///
    /// A missing file is an empty store: a fresh install is not an error.
    pub fn load(&self) -> BackendResult<Vec<MobileCredentialBundle>> {
        let Some(bytes) = read_pairing_store_bytes(&self.path, MAX_PAIRING_STORE_BYTES)? else {
            return Ok(Vec::new());
        };
        let file: PairingStoreFile = serde_json::from_slice(&bytes).map_err(|error| {
            BackendError::failed(
                "mobile_pairing_store_invalid",
                format!("the pairing store cannot be read: {error}"),
            )
        })?;
        if file.schema_version != PAIRING_STORE_SCHEMA_VERSION {
            return Err(BackendError::unsupported(
                "mobile_pairing_store_incompatible",
                "the pairing store was written by an incompatible build",
            ));
        }
        let mut runtimes = file.runtimes;
        let mut migrated = false;
        for runtime in &mut runtimes {
            migrated |= runtime.migrate_official_relay_origin();
        }
        if migrated {
            // Persist migrated official relay origins on a best-effort basis;
            // callers still receive the canonicalized origins immediately.
            let _ = self.save(&runtimes);
        }
        Ok(runtimes)
    }

    /// Replaces the stored runtimes.
    pub fn save(&self, runtimes: &[MobileCredentialBundle]) -> BackendResult<()> {
        let file = PairingStoreFile {
            schema_version: PAIRING_STORE_SCHEMA_VERSION.to_owned(),
            runtimes: runtimes.to_vec(),
        };
        let mut json = serde_json::to_vec_pretty(&file).map_err(|error| {
            BackendError::failed(
                "mobile_pairing_store_write_failed",
                format!("the pairing store cannot be serialized: {error}"),
            )
        })?;
        json.push(b'\n');

        if let Some(parent) = self
            .path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).map_err(|error| write_error(&error))?;
        }

        // Write to a unique sibling temp file, fsync it, and atomically rename
        // it into place without pre-deleting `self.path`, so a crash or power
        // loss cannot lose existing credentials.
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            // A bearer grant: the owner reads it, nobody else does.
            options.mode(0o600);
        }

        let (temporary, mut temp_file) =
            create_unique_temp_file(&self.path, &options).map_err(|error| write_error(&error))?;

        let write_result = (|| -> std::io::Result<()> {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                temp_file.set_permissions(fs::Permissions::from_mode(0o600))?;
            }
            temp_file.write_all(&json)?;
            temp_file.sync_all()?;
            Ok(())
        })();

        // Close the file handle before renaming or cleaning up on error.
        drop(temp_file);

        if let Err(error) = write_result {
            let _ = fs::remove_file(&temporary);
            return Err(write_error(&error));
        }

        if let Err(error) = fs::rename(&temporary, &self.path) {
            let _ = fs::remove_file(&temporary);
            return Err(write_error(&error));
        }

        Ok(())
    }

    /// Adds or replaces the runtime with the same host id, at the front.
    ///
    /// Returns the new list. Re-pairing the same desktop updates its entry
    /// instead of growing the picker and retains previously learned routes
    /// (LAN, Tailscale, direct URLs, relay) rather than overwriting them.
    pub fn upsert(
        &self,
        mut bundle: MobileCredentialBundle,
    ) -> BackendResult<Vec<MobileCredentialBundle>> {
        let host_id = bundle.host_id().to_owned();
        let mut runtimes = self.load()?;
        if let Some(existing) = runtimes.iter().find(|runtime| runtime.host_id() == host_id) {
            bundle.merge_from_existing(existing);
        }
        bundle.migrate_official_relay_origin();
        runtimes.retain(|runtime| runtime.host_id() != host_id);
        runtimes.insert(0, bundle);
        self.save(&runtimes)?;
        Ok(runtimes)
    }

    /// Updates an existing runtime in place without reordering the list.
    ///
    /// If the runtime has already been removed, leaves the store unchanged so
    /// an in-flight probe or rename cannot resurrect a deleted host.
    pub fn update_in_place(
        &self,
        bundle: MobileCredentialBundle,
    ) -> BackendResult<Vec<MobileCredentialBundle>> {
        let host_id = bundle.host_id().to_owned();
        let mut runtimes = self.load()?;
        if let Some(slot) = runtimes
            .iter_mut()
            .find(|runtime| runtime.host_id() == host_id)
        {
            *slot = bundle;
            self.save(&runtimes)?;
        }
        Ok(runtimes)
    }

    /// Removes the runtime with `host_id`, if it is there.
    pub fn remove(&self, host_id: &str) -> BackendResult<Vec<MobileCredentialBundle>> {
        let mut runtimes = self.load()?;
        runtimes.retain(|runtime| runtime.host_id() != host_id);
        self.save(&runtimes)?;
        Ok(runtimes)
    }
}

fn unique_sibling_temp_path(path: &Path) -> PathBuf {
    let seq = NEXT_TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .filter(|name| !name.is_empty())
        .unwrap_or(Cow::Borrowed("pairing.json"));
    let temp_name = format!(".{file_name}.{}.{seq}.tmp", std::process::id());
    match path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        Some(parent) => parent.join(temp_name),
        None => PathBuf::from(temp_name),
    }
}

fn create_unique_temp_file(
    path: &Path,
    options: &fs::OpenOptions,
) -> std::io::Result<(PathBuf, fs::File)> {
    const MAX_ATTEMPTS: usize = 16;
    let mut attempt = 0;
    loop {
        let candidate = unique_sibling_temp_path(path);
        match options.open(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(error)
                if error.kind() == std::io::ErrorKind::AlreadyExists
                    && attempt + 1 < MAX_ATTEMPTS =>
            {
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

fn read_error(error: &std::io::Error) -> BackendError {
    BackendError::failed(
        "mobile_pairing_store_unreadable",
        format!("the pairing store cannot be read: {error}"),
    )
}

fn write_error(error: &std::io::Error) -> BackendError {
    BackendError::failed(
        "mobile_pairing_store_write_failed",
        format!("the pairing store cannot be written: {error}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pairing::{
        MobileLocalNetworkCandidate, MobileRelayCandidate, MobileRemoteRouteBundle,
    };
    use vibex_core::{DeviceId, RelayPeerId, RelayRoomId, RemoteAuthProof, RemoteClientType};
    use vibex_remote_client::RemoteCredentialRecord;

    fn bundle(host: &str) -> MobileCredentialBundle {
        MobileCredentialBundle {
            schema_version: crate::pairing::MOBILE_CREDENTIAL_SCHEMA_VERSION.to_owned(),
            record: RemoteCredentialRecord {
                server_url: format!("https://{host}.example"),
                auth: RemoteAuthProof {
                    device_id: DeviceId::new(),
                    auth_token: "grant".to_owned(),
                },
                device_identity_public_key: "public-key".to_owned(),
                server_identity_public_key: Some("server-key".to_owned()),
            },
            identity_private_key: "private-key".to_owned(),
            expected_server_id: host.to_owned(),
            client_type: RemoteClientType::Mobile,
            allow_insecure_local_dev: false,
            display_name: Some(host.to_owned()),
            route: None,
        }
    }

    fn store() -> (PairingStore, PathBuf) {
        let directory = std::env::temp_dir().join(format!(
            "vibex-pairing-store-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&directory);
        (PairingStore::new(directory.join("pairing.json")), directory)
    }

    #[test]
    fn a_missing_file_is_an_empty_store() {
        let (store, directory) = store();
        assert_eq!(store.load().unwrap(), Vec::new());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn runtimes_round_trip_most_recent_first() {
        let (store, directory) = store();
        assert!(store.load().unwrap().is_empty());
        store.upsert(bundle("desktop")).unwrap();
        let runtimes = store.upsert(bundle("laptop")).unwrap();
        assert_eq!(
            runtimes
                .iter()
                .map(|runtime| runtime.expected_server_id.as_str())
                .collect::<Vec<_>>(),
            vec!["laptop", "desktop"]
        );
        // Re-pairing the same host replaces its entry instead of adding one.
        let runtimes = store.upsert(bundle("desktop")).unwrap();
        assert_eq!(
            runtimes
                .iter()
                .map(|runtime| runtime.expected_server_id.as_str())
                .collect::<Vec<_>>(),
            vec!["desktop", "laptop"]
        );
        assert_eq!(store.load().unwrap().len(), 2);

        let runtimes = store.remove("desktop").unwrap();
        assert_eq!(runtimes.len(), 1);
        assert_eq!(runtimes[0].expected_server_id, "laptop");
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn upsert_merges_routes_across_repairings_of_the_same_host() {
        let (store, directory) = store();
        let mut lan = bundle("desktop");
        lan.display_name = Some("Studio Mac".to_owned());
        lan.route = Some(MobileRemoteRouteBundle {
            local_network: Some(MobileLocalNetworkCandidate {
                url: "https://192.168.1.50:8443".to_owned(),
                tls_certificate_der: "cert".to_owned(),
            }),
            direct_candidates: Vec::new(),
            relay: None,
        });
        store.upsert(lan).unwrap();

        let mut tailscale = bundle("desktop");
        tailscale.display_name = None;
        tailscale.route = Some(MobileRemoteRouteBundle {
            local_network: None,
            direct_candidates: vec!["https://studio.tailnet.ts.net".to_owned()],
            relay: None,
        });
        store.upsert(tailscale).unwrap();

        let mut relay = bundle("desktop");
        relay.display_name = None;
        relay.route = Some(MobileRemoteRouteBundle {
            local_network: None,
            direct_candidates: Vec::new(),
            relay: Some(MobileRelayCandidate {
                url: "https://relay.example.com".to_owned(),
                room_id: RelayRoomId::new(),
                local_peer_id: RelayPeerId::new(),
                pc_peer_id: RelayPeerId::new(),
                pc_public_key: "pub".to_owned(),
            }),
        });
        let runtimes = store.upsert(relay).unwrap();
        assert_eq!(runtimes.len(), 1);
        let merged = &runtimes[0];
        assert_eq!(merged.display_name.as_deref(), Some("Studio Mac"));
        let route = merged.route.as_ref().unwrap();
        assert_eq!(
            route.local_network.as_ref().map(|c| c.url.as_str()),
            Some("https://192.168.1.50:8443")
        );
        assert_eq!(
            route.direct_candidates,
            vec!["https://studio.tailnet.ts.net".to_owned()]
        );
        assert_eq!(
            route.relay.as_ref().map(|c| c.url.as_str()),
            Some("https://relay.example.com")
        );
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn update_in_place_preserves_order_and_ignores_removed_hosts() {
        let (store, directory) = store();
        store.upsert(bundle("desktop")).unwrap();
        store.upsert(bundle("laptop")).unwrap();

        let mut updated = bundle("desktop");
        updated.display_name = Some("Studio Mac".to_owned());
        let runtimes = store.update_in_place(updated).unwrap();
        assert_eq!(
            runtimes
                .iter()
                .map(|r| (r.expected_server_id.as_str(), r.display_name.as_deref()))
                .collect::<Vec<_>>(),
            vec![("laptop", Some("laptop")), ("desktop", Some("Studio Mac"))]
        );

        let runtimes = store.update_in_place(bundle("deleted")).unwrap();
        assert_eq!(runtimes.len(), 2);
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn an_incompatible_store_is_refused() {
        let (store, directory) = store();
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            store.path(),
            br#"{"schemaVersion":"vibex-mobile-pairing-store.v99","runtimes":[]}"#,
        )
        .unwrap();
        let error = store.load().unwrap_err();
        assert_eq!(error.code, "mobile_pairing_store_incompatible");
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn a_corrupt_store_is_reported() {
        let (store, directory) = store();
        fs::create_dir_all(&directory).unwrap();
        fs::write(store.path(), b"not json").unwrap();
        let error = store.load().unwrap_err();
        assert_eq!(error.code, "mobile_pairing_store_invalid");
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn load_migrates_legacy_official_relay_origins_and_keeps_self_hosted_intact() {
        let (store, directory) = store();
        let mut legacy = bundle("legacy-official");
        legacy.record.server_url = "https://relay.peatboy.com".to_owned();
        legacy.route = Some(MobileRemoteRouteBundle {
            local_network: None,
            direct_candidates: Vec::new(),
            relay: Some(MobileRelayCandidate {
                url: "https://relay.peatboy.com/".to_owned(),
                room_id: RelayRoomId::new(),
                local_peer_id: RelayPeerId::new(),
                pc_peer_id: RelayPeerId::new(),
                pc_public_key: "pub".to_owned(),
            }),
        });
        let mut self_hosted = bundle("self-hosted");
        self_hosted.record.server_url = "https://relay.example.com".to_owned();
        self_hosted.route = Some(MobileRemoteRouteBundle {
            local_network: None,
            direct_candidates: Vec::new(),
            relay: Some(MobileRelayCandidate {
                url: "https://relay.example.com".to_owned(),
                room_id: RelayRoomId::new(),
                local_peer_id: RelayPeerId::new(),
                pc_peer_id: RelayPeerId::new(),
                pc_public_key: "pub".to_owned(),
            }),
        });
        store.save(&[legacy, self_hosted]).unwrap();

        let loaded = store.load().unwrap();
        assert_eq!(
            loaded[0].record.server_url,
            vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN
        );
        assert_eq!(
            loaded[0]
                .route
                .as_ref()
                .and_then(|route| route.relay.as_ref())
                .map(|relay| relay.url.as_str()),
            Some(vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN)
        );
        assert_eq!(loaded[1].record.server_url, "https://relay.example.com");
        assert_eq!(
            loaded[1]
                .route
                .as_ref()
                .and_then(|route| route.relay.as_ref())
                .map(|relay| relay.url.as_str()),
            Some("https://relay.example.com")
        );

        let persisted = fs::read_to_string(store.path()).unwrap();
        assert!(persisted.contains(vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN));
        assert!(!persisted.contains("https://relay.peatboy.com"));
        let _ = fs::remove_dir_all(directory);
    }

    fn tmp_siblings(directory: &Path) -> Vec<PathBuf> {
        fs::read_dir(directory)
            .unwrap()
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("tmp"))
            .collect()
    }

    #[test]
    fn repeated_overwrites_preserve_credentials_atomically_and_leave_no_temp_files() {
        let (store, directory) = store();
        for generation in 0..5 {
            let mut runtime = bundle("desktop");
            runtime.display_name = Some(format!("Desktop Gen {generation}"));
            store.save(&[runtime]).unwrap();

            let loaded = store.load().unwrap();
            assert_eq!(loaded.len(), 1);
            assert_eq!(
                loaded[0].display_name.as_deref(),
                Some(format!("Desktop Gen {generation}").as_str())
            );
            assert!(
                tmp_siblings(&directory).is_empty(),
                "save must not leave sibling .tmp files behind"
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let mode = fs::metadata(store.path()).unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o600);
            }
        }
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn save_cleans_up_temp_file_when_target_is_blocked_by_a_directory() {
        let (store, directory) = store();
        fs::create_dir_all(store.path()).unwrap();

        let error = store.save(&[bundle("desktop")]).unwrap_err();
        assert_eq!(error.code, "mobile_pairing_store_write_failed");
        assert!(
            store.path().is_dir(),
            "save must not delete the existing path before atomic rename"
        );
        assert!(
            tmp_siblings(&directory).is_empty(),
            "failed save must clean up its sibling .tmp file"
        );
        let _ = fs::remove_dir_all(directory);
    }

    #[cfg(unix)]
    #[test]
    fn the_store_is_owner_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let (store, directory) = store();
        store.upsert(bundle("desktop")).unwrap();
        let mode = fs::metadata(store.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn load_rejects_symlinks_directories_and_oversized_files() {
        // Directory in place of pairing store is rejected.
        let (dir_store, dir_root) = store();
        fs::create_dir_all(dir_store.path()).unwrap();
        assert_eq!(
            dir_store.load().unwrap_err().code,
            "mobile_pairing_store_unreadable"
        );
        let _ = fs::remove_dir_all(dir_root);

        // Oversized (> 4 MiB) regular file is rejected.
        let (big_store, big_root) = store();
        fs::create_dir_all(&big_root).unwrap();
        let big_file = fs::File::create(big_store.path()).unwrap();
        big_file.set_len(MAX_PAIRING_STORE_BYTES + 1).unwrap();
        drop(big_file);
        assert_eq!(
            big_store.load().unwrap_err().code,
            "mobile_pairing_store_invalid"
        );
        let _ = fs::remove_dir_all(big_root);

        #[cfg(unix)]
        {
            let (link_store, link_root) = store();
            fs::create_dir_all(&link_root).unwrap();
            let real_path = link_root.join("real-pairing.json");
            PairingStore::new(&real_path)
                .save(&[bundle("desktop")])
                .unwrap();
            std::os::unix::fs::symlink(&real_path, link_store.path()).unwrap();
            assert_eq!(
                link_store.load().unwrap_err().code,
                "mobile_pairing_store_unreadable"
            );
            let _ = fs::remove_dir_all(link_root);
        }
    }
}
