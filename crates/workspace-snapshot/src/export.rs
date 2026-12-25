//! Source side of a chunked snapshot transfer (#46 Phase 2).
//!
//! [`SnapshotExports`] packs a project on a background thread into
//! `<staging root>/exports/<transferId>/snapshot/` and serves its manifest and
//! parts in chunks of at most [`WORKSPACE_SNAPSHOT_CHUNK_BYTES`], each with its
//! own SHA-256. A transfer belongs to the [`TransferOwner`] that started it.
//! Its lease is activity-based: every read refreshes it, an idle transfer
//! expires after [`PROJECT_PORT_IDLE_TTL_MS`] and any transfer after
//! [`PROJECT_PORT_MAX_TTL_MS`]. A ready transfer is recorded on disk
//! (`transfer.json`), so it survives a restart of the source runtime.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use vibex_core::project_port::{
    PROJECT_PORT_IDLE_TTL_MS, PROJECT_PORT_MANIFEST_PART_ID, PROJECT_PORT_MAX_EXPORTS,
    PROJECT_PORT_MAX_EXPORTS_PER_DEVICE, PROJECT_PORT_MAX_TTL_MS, ProjectPortChunk,
    ProjectPortExportState, ProjectPortPartInfo, ProjectPortTransferError,
    ProjectPortTransferStatus, expected_chunk_len, validate_transfer_id,
};
use vibex_core::workspace_snapshot::WORKSPACE_SNAPSHOT_CHUNK_BYTES;
use vibex_core::{ErrorCategory, VibexError, VibexResult};

use crate::blob_pack::{chunk_count, hash_file, validate_part_id};
use crate::fsutil::{io_error, read_regular_file_nofollow_bounded, remove_tree, sha256_hex};
use crate::{
    MANIFEST_FILE_NAME, PARTS_DIR_NAME, PackOptions, pack_workspace_snapshot, read_manifest,
    sweep_stale_staging_repos,
};

/// Directory under the staging root holding source-side transfers.
pub const EXPORTS_DIR_NAME: &str = "exports";
/// Directory under the staging root holding the packer's git staging repos.
pub const GIT_STAGING_DIR_NAME: &str = "git";
/// Directory under the staging root where swept transfers are deleted from.
const EXPORTS_TRASH_DIR_NAME: &str = "exports-trash";
const TRANSFER_RECORD: &str = "transfer.json";
const MAX_TRANSFER_RECORD_BYTES: u64 = 64 * 1024;
const SNAPSHOT_DIR_NAME: &str = "snapshot";
/// A ready transfer's lease is written to disk at most this often.
const PERSIST_ACTIVITY_EVERY_MS: i64 = 30_000;

/// The device and grant a transfer is bound to. A device that was re-paired
/// (new grant revision) cannot read a transfer its old grant started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferOwner {
    pub device_id: String,
    pub grant_revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferRecord {
    transfer_id: String,
    owner: TransferOwner,
    created_at_ms: i64,
    last_activity_ms: i64,
    snapshot_id: String,
    manifest_part: ProjectPortPartInfo,
}

impl TransferRecord {
    fn expires_at_ms(&self) -> i64 {
        (self
            .last_activity_ms
            .saturating_add(PROJECT_PORT_IDLE_TTL_MS))
        .min(self.created_at_ms.saturating_add(PROJECT_PORT_MAX_TTL_MS))
    }
}

#[derive(Debug, Clone)]
struct PartGeometry {
    size: u64,
    chunk_bytes: u64,
    chunk_count: u64,
}

#[derive(Debug, Clone)]
enum ExportState {
    Packing,
    Ready {
        snapshot_id: String,
        manifest_part: ProjectPortPartInfo,
        parts: HashMap<String, PartGeometry>,
    },
    Failed(ProjectPortTransferError),
}

#[derive(Debug)]
struct ExportEntry {
    owner: TransferOwner,
    created_at_ms: i64,
    last_activity_ms: i64,
    persisted_activity_ms: i64,
    state: ExportState,
}

impl ExportEntry {
    fn expires_at_ms(&self) -> i64 {
        (self
            .last_activity_ms
            .saturating_add(PROJECT_PORT_IDLE_TTL_MS))
        .min(self.created_at_ms.saturating_add(PROJECT_PORT_MAX_TTL_MS))
    }

    fn status(&self, transfer_id: &str) -> ProjectPortTransferStatus {
        let (state, snapshot_id, manifest_part, error) = match &self.state {
            ExportState::Packing => (ProjectPortExportState::Packing, None, None, None),
            ExportState::Ready {
                snapshot_id,
                manifest_part,
                ..
            } => (
                ProjectPortExportState::Ready,
                Some(snapshot_id.clone()),
                Some(manifest_part.clone()),
                None,
            ),
            ExportState::Failed(error) => (
                ProjectPortExportState::Failed,
                None,
                None,
                Some(error.clone()),
            ),
        };
        ProjectPortTransferStatus {
            transfer_id: transfer_id.to_string(),
            state,
            snapshot_id,
            manifest_part,
            error,
            expires_at_ms: self.expires_at_ms(),
        }
    }
}

fn transfer_expired() -> VibexError {
    VibexError::conflict(
        "snapshot_transfer_expired",
        "the project transfer expired or no longer exists; start it again",
    )
}

fn scope_denied() -> VibexError {
    VibexError::new(
        ErrorCategory::Permission,
        "snapshot_transfer_scope_denied",
        "this project transfer was started by another device or grant",
    )
}

fn export_busy() -> VibexError {
    VibexError::conflict(
        "project_port_export_busy",
        "too many project transfers are open on this runtime; finish or cancel one first",
    )
}

/// Creates a directory readable by the runtime's user only.
pub(crate) fn create_private_dir_all(path: &Path) -> VibexResult<()> {
    fs::create_dir_all(path).map_err(|error| io_error("snapshot_staging_failed", path, &error))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|error| io_error("snapshot_staging_failed", path, &error))?;
    }
    Ok(())
}

/// Writes `bytes` to `path` through a unique sibling temporary file and a rename.
pub(crate) fn write_file_atomic(path: &Path, bytes: &[u8]) -> VibexResult<()> {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("atomic");
    let temp = path.with_file_name(format!(
        ".{file_name}.{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|error| io_error("snapshot_write_failed", &temp, &error))?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&temp);
        return Err(io_error("snapshot_write_failed", &temp, &error));
    }
    drop(file);
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(io_error("snapshot_write_failed", path, &error));
    }
    Ok(())
}

/// Source-side transfers of one runtime.
#[derive(Clone)]
pub struct SnapshotExports {
    staging_root: PathBuf,
    entries: Arc<Mutex<HashMap<String, ExportEntry>>>,
}

impl SnapshotExports {
    /// `staging_root` is the runtime's `snapshot-staging` directory.
    pub fn new(staging_root: impl Into<PathBuf>) -> Self {
        Self {
            staging_root: staging_root.into(),
            entries: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn staging_root(&self) -> &Path {
        &self.staging_root
    }

    fn exports_dir(&self) -> PathBuf {
        self.staging_root.join(EXPORTS_DIR_NAME)
    }

    fn transfer_dir(&self, transfer_id: &str) -> PathBuf {
        self.exports_dir().join(transfer_id)
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, ExportEntry>> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Starts packing `workspace_root` for `owner` and returns at once; the
    /// caller polls [`SnapshotExports::status`] until the state is `ready`.
    pub fn start(
        &self,
        owner: TransferOwner,
        workspace_root: PathBuf,
        options: PackOptions,
    ) -> VibexResult<ProjectPortTransferStatus> {
        self.start_at(
            owner,
            workspace_root,
            options,
            vibex_core::unix_timestamp_ms(),
        )
    }

    pub(crate) fn start_at(
        &self,
        owner: TransferOwner,
        workspace_root: PathBuf,
        mut options: PackOptions,
        now_ms: i64,
    ) -> VibexResult<ProjectPortTransferStatus> {
        self.sweep_at(now_ms);
        let transfer_id = uuid::Uuid::new_v4().hyphenated().to_string();
        let dir = self.transfer_dir(&transfer_id);
        let status = {
            let mut entries = self.lock();
            let open = |entry: &&ExportEntry| !matches!(entry.state, ExportState::Failed(_));
            if entries.values().filter(open).count() >= PROJECT_PORT_MAX_EXPORTS
                || entries
                    .values()
                    .filter(open)
                    .filter(|entry| entry.owner.device_id == owner.device_id)
                    .count()
                    >= PROJECT_PORT_MAX_EXPORTS_PER_DEVICE
            {
                return Err(export_busy());
            }
            create_private_dir_all(&dir)?;
            let entry = ExportEntry {
                owner: owner.clone(),
                created_at_ms: now_ms,
                last_activity_ms: now_ms,
                persisted_activity_ms: now_ms,
                state: ExportState::Packing,
            };
            let status = entry.status(&transfer_id);
            entries.insert(transfer_id.clone(), entry);
            status
        };
        options.staging_root = self.staging_root.join(GIT_STAGING_DIR_NAME);
        options.snapshot_id = None;
        let exports = self.clone();
        let id = transfer_id.clone();
        let spawned = std::thread::Builder::new()
            .name("vibex-project-port-pack".to_string())
            .spawn(move || exports.pack(&id, &workspace_root, &options));
        if let Err(error) = spawned {
            self.lock().remove(&transfer_id);
            let _ = remove_tree(&dir);
            return Err(VibexError::process(
                "snapshot_pack_failed",
                "could not start packing the project",
            )
            .with_diagnostic("error", error.to_string()));
        }
        Ok(status)
    }

    fn pack(&self, transfer_id: &str, workspace_root: &Path, options: &PackOptions) {
        let dir = self.transfer_dir(transfer_id);
        let result = pack_workspace_snapshot(workspace_root, &dir.join(SNAPSHOT_DIR_NAME), options)
            .and_then(|packed| {
                let manifest_path = packed.dir.join(MANIFEST_FILE_NAME);
                let (sha256, size) = hash_file(&manifest_path)?;
                let manifest_part = ProjectPortPartInfo {
                    part_id: PROJECT_PORT_MANIFEST_PART_ID.to_string(),
                    sha256,
                    size,
                    chunk_bytes: WORKSPACE_SNAPSHOT_CHUNK_BYTES,
                    chunk_count: chunk_count(size, WORKSPACE_SNAPSHOT_CHUNK_BYTES),
                };
                Ok((packed.manifest, manifest_part))
            });
        match result {
            Ok((manifest, manifest_part)) => {
                let record = {
                    let entries = self.lock();
                    let Some(entry) = entries.get(transfer_id) else {
                        // Released while packing: nothing may stay behind.
                        drop(entries);
                        let _ = remove_tree(&dir);
                        return;
                    };
                    TransferRecord {
                        transfer_id: transfer_id.to_string(),
                        owner: entry.owner.clone(),
                        created_at_ms: entry.created_at_ms,
                        last_activity_ms: entry.last_activity_ms,
                        snapshot_id: manifest.snapshot_id.clone(),
                        manifest_part: manifest_part.clone(),
                    }
                };
                // Persist `transfer.json` before exposing `Ready` so a caller
                // or restart observing `Ready` never races ahead of disk
                // persistence. Without its record the transfer still serves
                // this process; only a restart would lose it.
                let _ = write_record(&dir, &record);

                let mut entries = self.lock();
                let Some(entry) = entries.get_mut(transfer_id) else {
                    // Released while packing or persisting the record: nothing
                    // may stay behind.
                    drop(entries);
                    let _ = remove_tree(&dir);
                    return;
                };
                let parts = manifest
                    .parts
                    .iter()
                    .map(|part| {
                        (
                            part.part_id.clone(),
                            PartGeometry {
                                size: part.size,
                                chunk_bytes: part.chunk_bytes,
                                chunk_count: part.chunk_count,
                            },
                        )
                    })
                    .collect();
                entry.persisted_activity_ms = record.last_activity_ms;
                entry.state = ExportState::Ready {
                    snapshot_id: manifest.snapshot_id,
                    manifest_part,
                    parts,
                };
            }
            Err(error) => {
                let mut entries = self.lock();
                let Some(entry) = entries.get_mut(transfer_id) else {
                    // Released while packing: nothing may stay behind.
                    drop(entries);
                    let _ = remove_tree(&dir);
                    return;
                };
                entry.state = ExportState::Failed(ProjectPortTransferError {
                    code: error.code.clone(),
                    message: error.message.clone(),
                });
                drop(entries);
                let _ = remove_tree(&dir.join(SNAPSHOT_DIR_NAME));
            }
        }
    }

    /// The transfer's state, refreshing its idle lease.
    pub fn status(
        &self,
        owner: &TransferOwner,
        transfer_id: &str,
    ) -> VibexResult<ProjectPortTransferStatus> {
        self.status_at(owner, transfer_id, vibex_core::unix_timestamp_ms())
    }

    pub(crate) fn status_at(
        &self,
        owner: &TransferOwner,
        transfer_id: &str,
        now_ms: i64,
    ) -> VibexResult<ProjectPortTransferStatus> {
        self.with_entry(owner, transfer_id, now_ms, |entry| {
            Ok(entry.status(transfer_id))
        })
    }

    /// Chunk `chunk_index` of `part_id` (or of the manifest pseudo part).
    pub fn read_chunk(
        &self,
        owner: &TransferOwner,
        transfer_id: &str,
        part_id: &str,
        chunk_index: u64,
    ) -> VibexResult<ProjectPortChunk> {
        self.read_chunk_at(
            owner,
            transfer_id,
            part_id,
            chunk_index,
            vibex_core::unix_timestamp_ms(),
        )
    }

    pub(crate) fn read_chunk_at(
        &self,
        owner: &TransferOwner,
        transfer_id: &str,
        part_id: &str,
        chunk_index: u64,
        now_ms: i64,
    ) -> VibexResult<ProjectPortChunk> {
        validate_part_id(part_id)?;
        let (path, geometry) = self.with_entry(owner, transfer_id, now_ms, |entry| {
            let ExportState::Ready {
                manifest_part,
                parts,
                ..
            } = &entry.state
            else {
                return Err(VibexError::conflict(
                    "snapshot_transfer_not_ready",
                    "the project transfer is not ready to download",
                ));
            };
            let snapshot = self.transfer_dir(transfer_id).join(SNAPSHOT_DIR_NAME);
            if part_id == PROJECT_PORT_MANIFEST_PART_ID {
                return Ok((
                    snapshot.join(MANIFEST_FILE_NAME),
                    PartGeometry {
                        size: manifest_part.size,
                        chunk_bytes: manifest_part.chunk_bytes,
                        chunk_count: manifest_part.chunk_count,
                    },
                ));
            }
            let geometry = parts.get(part_id).cloned().ok_or_else(|| {
                VibexError::validation(
                    "snapshot_part_missing",
                    "the project transfer has no such part",
                )
                .with_diagnostic("partId", part_id.to_string())
            })?;
            Ok((snapshot.join(PARTS_DIR_NAME).join(part_id), geometry))
        })?;
        if geometry.chunk_bytes == 0
            || geometry.chunk_bytes > WORKSPACE_SNAPSHOT_CHUNK_BYTES
            || chunk_index >= geometry.chunk_count
        {
            return Err(VibexError::validation(
                "snapshot_chunk_out_of_range",
                "the requested chunk is outside the part",
            )
            .with_diagnostic("partId", part_id.to_string()));
        }
        let len = expected_chunk_len(geometry.size, geometry.chunk_bytes, chunk_index);
        let mut data = vec![0u8; usize::try_from(len).unwrap_or(usize::MAX)];
        let mut file =
            File::open(&path).map_err(|error| io_error("snapshot_part_missing", &path, &error))?;
        file.seek(SeekFrom::Start(chunk_index * geometry.chunk_bytes))
            .map_err(|error| io_error("snapshot_part_missing", &path, &error))?;
        file.read_exact(&mut data)
            .map_err(|error| io_error("snapshot_part_corrupt", &path, &error))?;
        Ok(ProjectPortChunk {
            transfer_id: transfer_id.to_string(),
            part_id: part_id.to_string(),
            chunk_index,
            chunk_count: geometry.chunk_count,
            sha256: sha256_hex(&data),
            data_base64: base64::engine::general_purpose::STANDARD.encode(&data),
        })
    }

    /// Deletes the transfer and everything it staged. `false` when there was
    /// nothing to release.
    pub fn release(&self, owner: &TransferOwner, transfer_id: &str) -> VibexResult<bool> {
        validate_transfer_id(transfer_id)?;
        let dir = self.transfer_dir(transfer_id);
        let mut entries = self.lock();
        if let Some(entry) = entries.get(transfer_id) {
            if &entry.owner != owner {
                return Err(scope_denied());
            }
            entries.remove(transfer_id);
            drop(entries);
            let _ = remove_tree(&dir);
            return Ok(true);
        }
        drop(entries);
        match read_record(&dir) {
            Some(record) if &record.owner != owner => Err(scope_denied()),
            Some(_) => {
                let _ = remove_tree(&dir);
                Ok(true)
            }
            None => Ok(false),
        }
    }

    fn with_entry<T>(
        &self,
        owner: &TransferOwner,
        transfer_id: &str,
        now_ms: i64,
        read: impl FnOnce(&ExportEntry) -> VibexResult<T>,
    ) -> VibexResult<T> {
        validate_transfer_id(transfer_id)?;
        let dir = self.transfer_dir(transfer_id);
        let mut entries = self.lock();
        if !entries.contains_key(transfer_id) {
            // A transfer this process did not start: a restart of the
            // source, or another process on the same home.
            let entry = read_record(&dir)
                .and_then(|record| rehydrate(&dir, record))
                .ok_or_else(transfer_expired)?;
            entries.insert(transfer_id.to_string(), entry);
        }
        let entry = entries
            .get_mut(transfer_id)
            .expect("the entry was just looked up or inserted");
        if &entry.owner != owner {
            return Err(scope_denied());
        }
        if entry.expires_at_ms() <= now_ms {
            entries.remove(transfer_id);
            drop(entries);
            let _ = remove_tree(&dir);
            return Err(transfer_expired());
        }
        entry.last_activity_ms = now_ms;
        let result = read(entry);
        if let ExportState::Ready {
            snapshot_id,
            manifest_part,
            ..
        } = &entry.state
            && now_ms - entry.persisted_activity_ms >= PERSIST_ACTIVITY_EVERY_MS
        {
            entry.persisted_activity_ms = now_ms;
            let record = TransferRecord {
                transfer_id: transfer_id.to_string(),
                owner: entry.owner.clone(),
                created_at_ms: entry.created_at_ms,
                last_activity_ms: now_ms,
                snapshot_id: snapshot_id.clone(),
                manifest_part: manifest_part.clone(),
            };
            drop(entries);
            let _ = write_record(&dir, &record);
        }
        result
    }

    /// Deletes every expired transfer, staged directories nobody owns any
    /// more, and stale git staging repositories. An unexpired transfer this
    /// process does not know yet (a restart of the source) is adopted, so it
    /// counts towards the export quotas at once.
    pub fn sweep(&self) {
        self.sweep_at(vibex_core::unix_timestamp_ms());
    }

    pub(crate) fn sweep_at(&self, now_ms: i64) {
        let mut entries = self.lock();
        let expired: Vec<String> = entries
            .iter()
            .filter(|(_, entry)| {
                !matches!(entry.state, ExportState::Packing) && entry.expires_at_ms() <= now_ms
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in &expired {
            entries.remove(id);
        }
        drop(entries);
        for id in expired {
            let _ = remove_tree(&self.transfer_dir(&id));
        }
        if let Ok(read_dir) = fs::read_dir(self.exports_dir()) {
            for item in read_dir.flatten() {
                self.sweep_unowned(&item.file_name().to_string_lossy(), now_ms);
            }
        }
        let _ = remove_tree(&self.staging_root.join(EXPORTS_TRASH_DIR_NAME));
        sweep_stale_staging_repos(
            &self.staging_root.join(GIT_STAGING_DIR_NAME),
            Duration::from_millis(PROJECT_PORT_MAX_TTL_MS as u64),
        );
    }

    /// Adopts or deletes `<exports>/<name>` unless it belongs to a transfer
    /// already. The decision is made under the entries lock, which `start`
    /// holds while it creates a transfer's directory and registers it, so a
    /// transfer started concurrently is never touched.
    fn sweep_unowned(&self, name: &str, now_ms: i64) {
        let path = self.exports_dir().join(name);
        let mut entries = self.lock();
        if entries.contains_key(name) {
            return;
        }
        let adopted = validate_transfer_id(name)
            .ok()
            .and_then(|()| read_record(&path))
            .filter(|record| record.transfer_id == name && record.expires_at_ms() > now_ms)
            .and_then(|record| rehydrate(&path, record));
        if let Some(entry) = adopted {
            entries.insert(name.to_string(), entry);
            return;
        }
        // Moved aside under the lock and deleted outside it, so a large
        // leftover does not stall every other transfer while it goes.
        let trash = self.staging_root.join(EXPORTS_TRASH_DIR_NAME);
        let doomed = trash.join(uuid::Uuid::new_v4().hyphenated().to_string());
        if fs::create_dir_all(&trash).is_ok() && fs::rename(&path, &doomed).is_ok() {
            drop(entries);
            let _ = remove_tree(&doomed);
        } else {
            let _ = remove_tree(&path);
        }
    }
}

fn write_record(dir: &Path, record: &TransferRecord) -> VibexResult<()> {
    let bytes = serde_json::to_vec(record).map_err(|error| {
        VibexError::storage("snapshot_write_failed", "transfer record encode failed")
            .with_diagnostic("error", error.to_string())
    })?;
    write_file_atomic(&dir.join(TRANSFER_RECORD), &bytes)
}

fn read_record(dir: &Path) -> Option<TransferRecord> {
    let bytes =
        read_regular_file_nofollow_bounded(&dir.join(TRANSFER_RECORD), MAX_TRANSFER_RECORD_BYTES)
            .ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn rehydrate(dir: &Path, record: TransferRecord) -> Option<ExportEntry> {
    let manifest = read_manifest(&dir.join(SNAPSHOT_DIR_NAME)).ok()?;
    if manifest.snapshot_id != record.snapshot_id {
        return None;
    }
    let parts = manifest
        .parts
        .iter()
        .map(|part| {
            (
                part.part_id.clone(),
                PartGeometry {
                    size: part.size,
                    chunk_bytes: part.chunk_bytes,
                    chunk_count: part.chunk_count,
                },
            )
        })
        .collect();
    Some(ExportEntry {
        owner: record.owner,
        created_at_ms: record.created_at_ms,
        last_activity_ms: record.last_activity_ms,
        persisted_activity_ms: record.last_activity_ms,
        state: ExportState::Ready {
            snapshot_id: record.snapshot_id,
            manifest_part: record.manifest_part,
            parts,
        },
    })
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use vibex_core::workspace_snapshot::SnapshotSelection;

    use super::*;
    use crate::{ImportStaging, RestoreOptions, TargetOs, restore_workspace_snapshot};

    fn git(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "core.autocrlf=false", "-c", "commit.gpgsign=false"])
            .args(args)
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .output()
            .expect("spawn git");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// A repo with two branches, a modified tracked file and a 12 KiB
    /// incompressible untracked file, so the blob pack spans many 1 KiB
    /// chunks.
    fn repo(base: &Path) -> PathBuf {
        let repo = base.join("app");
        fs::create_dir_all(repo.join("src")).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        fs::write(repo.join("src/lib.rs"), b"pub fn one() -> u32 { 1 }\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "initial"]);
        git(&repo, &["branch", "feature"]);
        fs::write(repo.join("src/lib.rs"), b"pub fn one() -> u32 { 2 }\n").unwrap();
        let mut state = 0x2545_f491_u32;
        let noise: Vec<u8> = (0..12 * 1024)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state.to_le_bytes()[0]
            })
            .collect();
        fs::write(repo.join("noise.bin"), noise).unwrap();
        repo
    }

    fn owner(device: &str, grant_revision: u64) -> TransferOwner {
        TransferOwner {
            device_id: device.to_string(),
            grant_revision,
        }
    }

    fn options(staging: &Path) -> PackOptions {
        let mut options = PackOptions::new(staging);
        options.selection = SnapshotSelection::default();
        options.limits.chunk_bytes = 1024;
        options
    }

    fn wait_ready(
        exports: &SnapshotExports,
        owner: &TransferOwner,
        id: &str,
    ) -> ProjectPortTransferStatus {
        // Generous: packing spawns git, which is slow on a loaded CI runner.
        let deadline = std::time::Instant::now() + Duration::from_secs(180);
        while std::time::Instant::now() < deadline {
            let status = exports.status(owner, id).unwrap();
            if status.state != ProjectPortExportState::Packing {
                return status;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("export never finished packing");
    }

    fn decode(chunk: &ProjectPortChunk) -> Vec<u8> {
        base64::engine::general_purpose::STANDARD
            .decode(&chunk.data_base64)
            .unwrap()
    }

    #[test]
    fn a_project_round_trips_through_chunks_with_resume() {
        let temp = tempfile::tempdir().unwrap();
        let source = repo(temp.path());
        let exports = SnapshotExports::new(temp.path().join("source-staging"));
        let me = owner("device-a", 3);
        // The runtime registered the project through a symlinked parent, as
        // macOS `/var` or a Windows short name spell the same directory.
        let link = temp.path().join("linked");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(temp.path(), &link).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_dir(temp.path(), &link).is_ok();
        let registered = link.join("app");
        let mut pack_options = options(temp.path());
        pack_options.root_aliases = vec![registered.clone(), PathBuf::from("/not/this/project")];
        let started = exports
            .start(me.clone(), source.clone(), pack_options)
            .unwrap();
        assert_eq!(started.state, ProjectPortExportState::Packing);
        let ready = wait_ready(&exports, &me, &started.transfer_id);
        assert_eq!(ready.state, ProjectPortExportState::Ready, "{ready:?}");
        let info = ready.manifest_part.unwrap();

        let mut manifest_bytes = Vec::new();
        for index in 0..info.chunk_count {
            let chunk = exports
                .read_chunk(
                    &me,
                    &started.transfer_id,
                    PROJECT_PORT_MANIFEST_PART_ID,
                    index,
                )
                .unwrap();
            let data = decode(&chunk);
            assert_eq!(sha256_hex(&data), chunk.sha256);
            manifest_bytes.extend(data);
        }
        let receiver_root = temp.path().join("receiver-staging");
        let import_id = uuid::Uuid::new_v4().hyphenated().to_string();
        let staging = ImportStaging::open(&receiver_root, &import_id).unwrap();
        let manifest = staging
            .accept_manifest(&manifest_bytes, &info, TargetOs::current())
            .unwrap();
        assert!(
            manifest.parts.iter().any(|part| part.chunk_count > 4),
            "the fixture must span several chunks"
        );

        // Fetch half of every part, "restart" the receiver, and resume.
        for part in &manifest.parts {
            for index in 0..part.chunk_count / 2 {
                let chunk = exports
                    .read_chunk(&me, &started.transfer_id, &part.part_id, index)
                    .unwrap();
                staging
                    .write_chunk(part, index, &decode(&chunk), &chunk.sha256)
                    .unwrap();
            }
        }
        let resumed = ImportStaging::open(&receiver_root, &import_id).unwrap();
        let manifest = resumed
            .stored_manifest(TargetOs::current())
            .unwrap()
            .unwrap();
        for part in resumed.missing_parts(&manifest).unwrap() {
            let progress = resumed.part_progress(part).unwrap();
            assert_eq!(progress.next_chunk, part.chunk_count / 2);
            for index in progress.next_chunk..part.chunk_count {
                let chunk = exports
                    .read_chunk(&me, &started.transfer_id, &part.part_id, index)
                    .unwrap();
                resumed
                    .write_chunk(part, index, &decode(&chunk), &chunk.sha256)
                    .unwrap();
            }
            resumed.finish_part(part).unwrap();
        }
        assert!(resumed.missing_parts(&manifest).unwrap().is_empty());

        let target = temp.path().join("dest").join("app");
        let report =
            restore_workspace_snapshot(&resumed.snapshot_dir(), &RestoreOptions::new(&target))
                .unwrap();
        assert!(report.verified, "{:?}", report.verify_failures);
        let map = report.path_rewrite_map();
        let target_text = target.to_string_lossy().into_owned();
        if linked {
            assert_eq!(
                manifest.source.roots[0].aliases,
                [registered.to_string_lossy().into_owned()],
                "only a spelling of this root is recorded"
            );
            assert!(
                map.pairs
                    .iter()
                    .any(|pair| pair.source == registered.to_string_lossy()
                        && pair.target == target_text),
                "{map:?}"
            );
        }
        assert!(map.pairs.iter().all(|pair| pair.target == target_text));
        assert_eq!(
            fs::read(target.join("noise.bin")).unwrap(),
            fs::read(source.join("noise.bin")).unwrap()
        );
        assert_eq!(
            fs::read(target.join("src/lib.rs")).unwrap(),
            b"pub fn one() -> u32 { 2 }\n"
        );

        assert!(exports.release(&me, &started.transfer_id).unwrap());
        assert!(!exports.transfer_dir(&started.transfer_id).exists());
        assert!(!exports.release(&me, &started.transfer_id).unwrap());
    }

    #[test]
    fn transfers_are_bound_to_device_and_grant_and_survive_a_restart() {
        let temp = tempfile::tempdir().unwrap();
        let source = repo(temp.path());
        let root = temp.path().join("source-staging");
        let exports = SnapshotExports::new(&root);
        let me = owner("device-a", 3);
        let id = exports
            .start(me.clone(), source, options(temp.path()))
            .unwrap()
            .transfer_id;
        wait_ready(&exports, &me, &id);

        for stranger in [owner("device-b", 3), owner("device-a", 4)] {
            assert_eq!(
                exports.status(&stranger, &id).unwrap_err().code,
                "snapshot_transfer_scope_denied"
            );
            assert_eq!(
                exports
                    .read_chunk(&stranger, &id, PROJECT_PORT_MANIFEST_PART_ID, 0)
                    .unwrap_err()
                    .code,
                "snapshot_transfer_scope_denied"
            );
            assert_eq!(
                exports.release(&stranger, &id).unwrap_err().code,
                "snapshot_transfer_scope_denied"
            );
        }
        assert_eq!(
            exports
                .read_chunk(&me, &id, "blob-pack-9999", 0)
                .unwrap_err()
                .code,
            "snapshot_part_missing"
        );
        assert_eq!(
            exports
                .read_chunk(&me, &id, PROJECT_PORT_MANIFEST_PART_ID, 1_000_000)
                .unwrap_err()
                .code,
            "snapshot_chunk_out_of_range"
        );
        assert_eq!(
            exports
                .read_chunk(&me, &id, "../transfer.json", 0)
                .unwrap_err()
                .code,
            "snapshot_manifest_invalid"
        );

        // A new process on the same home serves the ready transfer, and the
        // binding came with it.
        let restarted = SnapshotExports::new(&root);
        assert_eq!(
            restarted.status(&me, &id).unwrap().state,
            ProjectPortExportState::Ready
        );
        assert_eq!(
            restarted
                .status(&owner("device-b", 3), &id)
                .unwrap_err()
                .code,
            "snapshot_transfer_scope_denied"
        );
    }

    #[test]
    fn idle_transfers_expire_and_activity_extends_the_lease() {
        let temp = tempfile::tempdir().unwrap();
        let source = repo(temp.path());
        let exports = SnapshotExports::new(temp.path().join("source-staging"));
        let me = owner("device-a", 1);
        let id = exports
            .start(me.clone(), source, options(temp.path()))
            .unwrap()
            .transfer_id;
        wait_ready(&exports, &me, &id);
        let now = vibex_core::unix_timestamp_ms();

        // Reading just before the idle deadline keeps it alive...
        let almost = now + PROJECT_PORT_IDLE_TTL_MS - 1_000;
        exports
            .read_chunk_at(&me, &id, PROJECT_PORT_MANIFEST_PART_ID, 0, almost)
            .unwrap();
        let later = almost + PROJECT_PORT_IDLE_TTL_MS - 1_000;
        let status = exports.status_at(&me, &id, later).unwrap();
        assert_eq!(status.state, ProjectPortExportState::Ready);
        assert!(status.expires_at_ms > later);

        // ...an idle one expires and its staging is deleted.
        let idle = later + PROJECT_PORT_IDLE_TTL_MS + 1;
        assert_eq!(
            exports.status_at(&me, &id, idle).unwrap_err().code,
            "snapshot_transfer_expired"
        );
        assert!(!exports.transfer_dir(&id).exists());
    }

    #[test]
    fn exports_per_device_are_bounded_and_failures_are_reported() {
        let temp = tempfile::tempdir().unwrap();
        let exports = SnapshotExports::new(temp.path().join("source-staging"));
        let me = owner("device-a", 1);
        let not_a_repo = temp.path().join("plain");
        fs::create_dir_all(&not_a_repo).unwrap();
        let failed = exports
            .start(me.clone(), not_a_repo.clone(), options(temp.path()))
            .unwrap();
        let status = wait_ready(&exports, &me, &failed.transfer_id);
        assert_eq!(status.state, ProjectPortExportState::Failed);
        assert!(status.error.is_some());

        let source = repo(temp.path());
        for _ in 0..PROJECT_PORT_MAX_EXPORTS_PER_DEVICE {
            exports
                .start(me.clone(), source.clone(), options(temp.path()))
                .unwrap();
        }
        assert_eq!(
            exports
                .start(me.clone(), source.clone(), options(temp.path()))
                .unwrap_err()
                .code,
            "project_port_export_busy"
        );
        // Another device still has room.
        exports
            .start(owner("device-b", 1), source, options(temp.path()))
            .unwrap();
    }

    #[test]
    fn a_sweep_never_deletes_a_transfer_registered_after_it_listed_the_directory() {
        let temp = tempfile::tempdir().unwrap();
        let source = repo(temp.path());
        let exports = SnapshotExports::new(temp.path().join("source-staging"));
        let me = owner("device-a", 1);
        // A concurrent sweep listed `exports/` after this transfer created
        // its directory but decides about it only now.
        let id = exports
            .start(me.clone(), source, options(temp.path()))
            .unwrap()
            .transfer_id;
        exports.sweep_unowned(&id, vibex_core::unix_timestamp_ms());
        assert!(exports.transfer_dir(&id).exists());
        let ready = wait_ready(&exports, &me, &id);
        assert_eq!(ready.state, ProjectPortExportState::Ready, "{ready:?}");

        // A directory nobody registered, without a record, still goes.
        let orphan = exports.transfer_dir(&uuid::Uuid::new_v4().hyphenated().to_string());
        fs::create_dir_all(orphan.join(SNAPSHOT_DIR_NAME)).unwrap();
        exports.sweep_at(vibex_core::unix_timestamp_ms());
        assert!(!orphan.exists());
        assert!(exports.transfer_dir(&id).exists());
        assert!(!exports.staging_root().join(EXPORTS_TRASH_DIR_NAME).exists());
    }

    #[test]
    fn concurrent_starts_and_sweeps_keep_every_export() {
        let temp = tempfile::tempdir().unwrap();
        let source = repo(temp.path());
        let exports = SnapshotExports::new(temp.path().join("source-staging"));
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let sweeper = {
            let exports = exports.clone();
            let done = done.clone();
            std::thread::spawn(move || {
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    exports.sweep();
                }
            })
        };
        let starters: Vec<_> = (0..PROJECT_PORT_MAX_EXPORTS)
            .map(|device| {
                let exports = exports.clone();
                let source = source.clone();
                let staging = temp.path().to_path_buf();
                std::thread::spawn(move || {
                    let me = owner(&format!("device-{device}"), 1);
                    let id = exports
                        .start(me.clone(), source, options(&staging))
                        .unwrap()
                        .transfer_id;
                    (me, id)
                })
            })
            .collect();
        let started: Vec<_> = starters
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect();
        for (me, id) in &started {
            let ready = wait_ready(&exports, me, id);
            assert_eq!(ready.state, ProjectPortExportState::Ready, "{ready:?}");
            exports
                .read_chunk(me, id, PROJECT_PORT_MANIFEST_PART_ID, 0)
                .unwrap();
        }
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        sweeper.join().unwrap();
        for (me, id) in &started {
            assert_eq!(
                exports.status(me, id).unwrap().state,
                ProjectPortExportState::Ready
            );
        }
    }

    #[test]
    fn a_restarted_source_counts_the_transfers_it_has_on_disk() {
        let temp = tempfile::tempdir().unwrap();
        let source = repo(temp.path());
        let root = temp.path().join("source-staging");
        let exports = SnapshotExports::new(&root);
        let me = owner("device-a", 1);
        for _ in 0..PROJECT_PORT_MAX_EXPORTS_PER_DEVICE {
            let id = exports
                .start(me.clone(), source.clone(), options(temp.path()))
                .unwrap()
                .transfer_id;
            wait_ready(&exports, &me, &id);
        }

        let restarted = SnapshotExports::new(&root);
        assert_eq!(
            restarted
                .start(me.clone(), source.clone(), options(temp.path()))
                .unwrap_err()
                .code,
            "project_port_export_busy"
        );
        // Once they expired they no longer count, and their staging goes.
        let later = vibex_core::unix_timestamp_ms() + PROJECT_PORT_MAX_TTL_MS + 1;
        let id = restarted
            .start_at(me.clone(), source, options(temp.path()), later)
            .unwrap()
            .transfer_id;
        let left: Vec<_> = fs::read_dir(restarted.exports_dir())
            .unwrap()
            .map(|item| item.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, std::slice::from_ref(&id));
        wait_ready(&restarted, &me, &id);
    }

    #[test]
    fn write_file_atomic_replaces_content_and_cleans_up_tmp_on_rename_error() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("manifest.json");

        write_file_atomic(&target, b"{\"v\":1}").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"{\"v\":1}");
        write_file_atomic(&target, b"{\"v\":2}").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"{\"v\":2}");

        // Rename fails when the target path is an existing directory; temp file must be removed.
        let occupied = temp.path().join("occupied-dir");
        fs::create_dir_all(&occupied).unwrap();
        let err = write_file_atomic(&occupied, b"{\"v\":3}")
            .expect_err("rename over existing directory must fail");
        assert_eq!(err.code, "snapshot_write_failed");

        let leftovers: Vec<String> = fs::read_dir(temp.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temp files must not remain on disk: {leftovers:?}"
        );
    }

    #[test]
    fn read_record_rejects_symlinks_non_regular_and_oversized_files() {
        let temp = tempfile::tempdir().unwrap();
        let record = TransferRecord {
            transfer_id: "tx-1".to_string(),
            owner: owner("device-a", 1),
            snapshot_id: uuid::Uuid::new_v4().hyphenated().to_string(),
            created_at_ms: 1_000,
            last_activity_ms: 1_000,
            manifest_part: ProjectPortPartInfo {
                part_id: PROJECT_PORT_MANIFEST_PART_ID.to_string(),
                size: 128,
                chunk_bytes: WORKSPACE_SNAPSHOT_CHUNK_BYTES,
                chunk_count: 1,
                sha256: sha256_hex(b"{}"),
            },
        };

        let valid_dir = temp.path().join("valid");
        fs::create_dir(&valid_dir).unwrap();
        write_record(&valid_dir, &record).unwrap();
        assert_eq!(
            read_record(&valid_dir).map(|loaded| loaded.transfer_id),
            Some("tx-1".to_string())
        );

        let oversize_dir = temp.path().join("oversize");
        fs::create_dir(&oversize_dir).unwrap();
        let mut padded = serde_json::to_vec(&record).unwrap();
        padded.resize(MAX_TRANSFER_RECORD_BYTES as usize + 1, b' ');
        fs::write(oversize_dir.join(TRANSFER_RECORD), &padded).unwrap();
        assert!(read_record(&oversize_dir).is_none());

        let non_regular_dir = temp.path().join("non-regular");
        fs::create_dir_all(non_regular_dir.join(TRANSFER_RECORD)).unwrap();
        assert!(read_record(&non_regular_dir).is_none());

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let symlink_dir = temp.path().join("symlinked");
            fs::create_dir(&symlink_dir).unwrap();
            symlink(
                valid_dir.join(TRANSFER_RECORD),
                symlink_dir.join(TRANSFER_RECORD),
            )
            .unwrap();
            assert!(
                read_record(&symlink_dir).is_none(),
                "symlinked transfer.json must be rejected"
            );
        }
    }
}
