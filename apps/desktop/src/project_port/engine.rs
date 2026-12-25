//! Project Port import engine (#46 Phase 2): pulls a project from a paired
//! runtime into this machine's local runtime.
//!
//! The source packs the project (`project_port.v1`); this side downloads the
//! manifest, validates it as hostile input, pulls only the parts it has not
//! verified yet (at most [`PROJECT_PORT_MAX_CHUNKS_IN_FLIGHT`] chunks in
//! flight), restores the snapshot next to the chosen target, registers the
//! workspace and imports the project's sessions with every source root mapped
//! onto its restored root. Every step is recorded in a journal
//! (`<staging>/imports/<importId>/job.json`), so a paused, interrupted or
//! crashed port resumes where it stopped. No GPUI here: the dialog drives it.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use base64::Engine as _;
use futures_util::{StreamExt as _, stream};
use serde::{Deserialize, Serialize};
use vibex_backend::{BackendError, BackendFacade, MutationRequest};
use vibex_core::project_port::{
    PROJECT_PORT_MANIFEST_PART_ID, PROJECT_PORT_MAX_CHUNKS_IN_FLIGHT, ProjectPortChunkRequest,
    ProjectPortExportStartRequest, ProjectPortExportState, ProjectPortPartInfo,
    ProjectPortTransferStatus,
};
use vibex_core::workspace_snapshot::{
    SecretFinding, SnapshotPartRef, SnapshotRootKind, SnapshotSelection, WorkspaceSnapshotManifest,
};
use vibex_core::{
    ImportCloneSessionEntry, MAX_CLONE_SESSIONS_PER_BUNDLE, OpenWorkspaceRequest, PathRewriteMap,
    ProjectId, SessionCloneExportRequest, SessionCloneImportRequest, VibexSessionId, WorkspaceId,
    WorkspaceMode,
};
use vibex_workspace_snapshot::{
    IMPORTS_DIR_NAME, ImportStaging, RestoreOptions, TargetOs, restore_workspace_snapshot,
};

/// Version of `job.json`.
const JOURNAL_VERSION: u32 = 1;
const JOURNAL_FILE: &str = "job.json";
/// Maximum size accepted for a staged `job.json` journal file.
const MAX_PORT_JOURNAL_BYTES: usize = 4 * 1024 * 1024;
/// Maximum number of entries scanned under `<staging>/imports` when listing
/// unfinished port journals.
const MAX_SCANNED_PORT_IMPORT_DIRS: usize = 512;
/// Sessions exported per request from a remote runtime, so a timeline batch
/// stays well below a Relay frame (the Session Clone dialog uses the same).
const REMOTE_EXPORT_SESSIONS_PER_BATCH: usize = 3;
/// How often a packing export is polled.
const EXPORT_POLL_INTERVAL: Duration = Duration::from_millis(500);
/// A chunk that fails its hash is fetched again this many times.
const CHUNK_RETRIES: u32 = 3;
/// A part that fails its manifest hash is fetched again this many times.
const PART_RETRIES: u32 = 1;
/// Free space the receiver needs, as a multiple of what it will write.
const FREE_SPACE_FACTOR: u64 = 2;

/// What the user asked to port.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PortRequest {
    pub source_runtime_id: String,
    pub source_label: String,
    pub project_id: ProjectId,
    pub project_name: String,
    #[serde(default)]
    pub selection: SnapshotSelection,
    pub include_sessions: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PortPhase {
    /// Waiting for the source to pack, or for the user to confirm the preview.
    Preparing,
    Downloading,
    Restoring,
    Sessions,
    Completed,
}

/// The restored layout, kept so the session step can resume after a restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RestoredLayout {
    pub roots: Vec<RestoredRootSummary>,
    pub root_map: PathRewriteMap,
    pub verified: bool,
    #[serde(default)]
    pub verify_failures: Vec<String>,
    #[serde(default)]
    pub skipped_symlinks: Vec<String>,
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RestoredRootSummary {
    pub root_id: String,
    pub kind: SnapshotRootKind,
    pub source_path: String,
    pub target_path: String,
}

/// Everything needed to resume a port, persisted after every step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PortJournal {
    pub version: u32,
    pub import_id: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub request: PortRequest,
    pub phase: PortPhase,
    #[serde(default)]
    pub transfer_id: Option<String>,
    #[serde(default)]
    pub snapshot_id: Option<String>,
    #[serde(default)]
    pub manifest_part: Option<ProjectPortPartInfo>,
    /// Chosen when the user confirms the preview.
    #[serde(default)]
    pub target_primary: Option<String>,
    #[serde(default)]
    pub restored: Option<RestoredLayout>,
    #[serde(default)]
    pub sessions_imported: BTreeSet<VibexSessionId>,
    #[serde(default)]
    pub sessions_failed: BTreeSet<VibexSessionId>,
}

/// What the dialog shows before anything is downloaded beyond the manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PortPreview {
    pub roots: Vec<(SnapshotRootKind, String, Option<String>)>,
    pub branches: Vec<String>,
    pub tag_count: usize,
    pub stash_count: usize,
    pub file_count: usize,
    pub file_bytes: u64,
    pub deletion_count: usize,
    pub download_bytes: u64,
    pub exclusion_count: usize,
    pub secret_findings: Vec<SecretFinding>,
    pub session_count: usize,
}

impl PortPreview {
    pub(crate) fn from_manifest(
        manifest: &WorkspaceSnapshotManifest,
        session_count: usize,
    ) -> Self {
        let git = manifest.git.as_ref();
        let refs = git.map(|git| git.refs.as_slice()).unwrap_or_default();
        Self {
            roots: manifest
                .source
                .roots
                .iter()
                .map(|root| (root.kind, root.path.clone(), root.branch.clone()))
                .collect(),
            branches: refs
                .iter()
                .filter_map(|reference| reference.name.strip_prefix("refs/heads/"))
                .map(str::to_string)
                .collect(),
            tag_count: refs
                .iter()
                .filter(|reference| reference.name.starts_with("refs/tags/"))
                .count(),
            stash_count: git.map_or(0, |git| git.stashes.len()),
            file_count: manifest.files.iter().map(|root| root.entries.len()).sum(),
            file_bytes: manifest
                .files
                .iter()
                .flat_map(|root| &root.entries)
                .map(|entry| entry.size)
                .sum(),
            deletion_count: manifest.files.iter().map(|root| root.deletions.len()).sum(),
            download_bytes: manifest.parts.iter().map(|part| part.size).sum(),
            exclusion_count: manifest.exclusions.entries.len(),
            secret_findings: manifest.secret_findings.clone(),
            session_count,
        }
    }
}

/// Live progress the dialog renders.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PortProgress {
    pub phase: Option<PortPhase>,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub sessions_done: usize,
    pub sessions_total: usize,
}

/// Pause and cancel requests from the dialog, checked between chunks.
#[derive(Debug, Default)]
pub(crate) struct PortControl {
    pause: AtomicBool,
    cancel: AtomicBool,
}

impl PortControl {
    pub(crate) fn pause(&self) {
        self.pause.store(true, Ordering::SeqCst);
    }

    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    fn check(&self) -> Result<(), PortStop> {
        if self.cancel.load(Ordering::SeqCst) {
            Err(PortStop::Cancelled)
        } else if self.pause.load(Ordering::SeqCst) {
            Err(PortStop::Paused)
        } else {
            Ok(())
        }
    }
}

/// Why a run stopped before completing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PortStop {
    Paused,
    Cancelled,
    Failed { code: String, message: String },
}

impl PortStop {
    fn failed(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Failed {
            code: code.into(),
            message: message.into(),
        }
    }

    pub(crate) fn code(&self) -> &str {
        match self {
            Self::Paused => "project_port_paused",
            Self::Cancelled => "project_port_cancelled",
            Self::Failed { code, .. } => code,
        }
    }
}

impl From<BackendError> for PortStop {
    fn from(error: BackendError) -> Self {
        Self::failed(error.code, error.message)
    }
}

impl From<vibex_core::VibexError> for PortStop {
    fn from(error: vibex_core::VibexError) -> Self {
        Self::failed(error.code, error.message)
    }
}

/// Imports whose staging a step is using that may outlive the dialog's task:
/// a restore (a blocking thread nothing can cancel) or a discard.
static BUSY_IMPORTS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

/// Exclusive use of one import's staging and journal, released on drop.
pub(crate) struct ImportClaim(String);

impl ImportClaim {
    /// `None` while another restore or discard of `import_id` is in flight.
    pub(crate) fn try_claim(import_id: &str) -> Option<Self> {
        let mut busy = BUSY_IMPORTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        busy.insert(import_id.to_string())
            .then(|| Self(import_id.to_string()))
    }
}

impl Drop for ImportClaim {
    fn drop(&mut self) {
        BUSY_IMPORTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.0);
    }
}

/// Whether a restore or discard of `import_id` is still running, possibly
/// for a dialog that was closed meanwhile.
pub(crate) fn import_busy(import_id: &str) -> bool {
    BUSY_IMPORTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains(import_id)
}

pub(crate) const IMPORT_BUSY_CODE: &str = "project_port_import_busy";

fn import_busy_stop() -> PortStop {
    PortStop::failed(
        IMPORT_BUSY_CODE,
        "this import is still restoring files in the background; try again in a moment",
    )
}

/// The result summary of a completed port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PortOutcome {
    pub layout: RestoredLayout,
    pub sessions_imported: usize,
    pub sessions_failed: usize,
}

/// Where the local runtime keeps this machine's port staging.
pub(crate) fn staging_root(home: &Path) -> PathBuf {
    home.join("snapshot-staging")
}

fn journal_path(staging: &ImportStaging) -> PathBuf {
    staging.dir().join(JOURNAL_FILE)
}

fn save_journal(staging: &ImportStaging, journal: &mut PortJournal) -> Result<(), PortStop> {
    write_journal(&journal_path(staging), journal)
}

static PORT_JOURNAL_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn rename_journal_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
            ) && std::fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            std::fs::remove_file(to)?;
            std::fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

fn write_journal(path: &Path, journal: &mut PortJournal) -> Result<(), PortStop> {
    use std::ffi::OsString;
    use std::io::Write as _;

    journal.updated_at_ms = vibex_core::unix_timestamp_ms();
    let bytes = serde_json::to_vec_pretty(journal)
        .map_err(|error| PortStop::failed("project_port_journal_failed", error.to_string()))?;
    let Some(file_name) = path.file_name().filter(|name| !name.is_empty()) else {
        return Err(PortStop::failed(
            "project_port_journal_failed",
            "journal path must include a file name",
        ));
    };
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)
            .map_err(|error| PortStop::failed("project_port_journal_failed", error.to_string()))?;
    }

    let pid = std::process::id();
    let mut opened = None;
    for _ in 0..64 {
        let seq = PORT_JOURNAL_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut tmp_name = OsString::from(".");
        tmp_name.push(file_name);
        tmp_name.push(format!(".tmp.{pid}.{seq}"));
        let tmp_path = path.with_file_name(tmp_name);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&tmp_path) {
            Ok(file) => {
                opened = Some((tmp_path, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(PortStop::failed(
                    "project_port_journal_failed",
                    error.to_string(),
                ));
            }
        }
    }

    let Some((tmp_path, mut file)) = opened else {
        return Err(PortStop::failed(
            "project_port_journal_failed",
            "could not allocate unique temp file for journal",
        ));
    };

    let write_result = (|| -> std::io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(&bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if let Err(error) = write_result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(PortStop::failed(
            "project_port_journal_failed",
            error.to_string(),
        ));
    }

    if let Err(error) = rename_journal_replacing(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(PortStop::failed(
            "project_port_journal_failed",
            error.to_string(),
        ));
    }

    Ok(())
}

enum ReadJournalFileError {
    MissingOrUnreadable(String),
    TooLarge,
}

/// Opens a staged `job.json` file once without following symlinks or blocking
/// on FIFOs, verifies it is a regular file, and reads at most
/// [`MAX_PORT_JOURNAL_BYTES`] bytes.
fn read_journal_bytes(path: &Path) -> Result<Vec<u8>, ReadJournalFileError> {
    use std::io::Read as _;

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let lstat = std::fs::symlink_metadata(path)
            .map_err(|error| ReadJournalFileError::MissingOrUnreadable(error.to_string()))?;
        if lstat.file_type().is_symlink() {
            return Err(ReadJournalFileError::MissingOrUnreadable(
                "journal path must not be a symbolic link".to_string(),
            ));
        }
    }

    let mut options = std::fs::OpenOptions::new();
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

    let file = options
        .open(path)
        .map_err(|error| ReadJournalFileError::MissingOrUnreadable(error.to_string()))?;
    let meta = file
        .metadata()
        .map_err(|error| ReadJournalFileError::MissingOrUnreadable(error.to_string()))?;
    if !meta.is_file() {
        return Err(ReadJournalFileError::MissingOrUnreadable(
            "journal path is not a regular file".to_string(),
        ));
    }
    if meta.len() > MAX_PORT_JOURNAL_BYTES as u64 {
        return Err(ReadJournalFileError::TooLarge);
    }

    let initial_cap = (meta.len() as usize)
        .min(MAX_PORT_JOURNAL_BYTES)
        .min(64 * 1024);
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take((MAX_PORT_JOURNAL_BYTES as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| ReadJournalFileError::MissingOrUnreadable(error.to_string()))?;
    if bytes.len() > MAX_PORT_JOURNAL_BYTES {
        return Err(ReadJournalFileError::TooLarge);
    }
    Ok(bytes)
}

fn read_journal(staging: &ImportStaging) -> Result<PortJournal, PortStop> {
    let bytes = read_journal_bytes(&journal_path(staging)).map_err(|error| match error {
        ReadJournalFileError::MissingOrUnreadable(message) => {
            PortStop::failed("project_port_journal_missing", message)
        }
        ReadJournalFileError::TooLarge => PortStop::failed(
            "project_port_journal_invalid",
            format!("journal file exceeds maximum size of {MAX_PORT_JOURNAL_BYTES} bytes"),
        ),
    })?;
    serde_json::from_slice(&bytes)
        .map_err(|error| PortStop::failed("project_port_journal_invalid", error.to_string()))
}

/// The journal as `job.json` has it now. A run rewrites it as it goes (a
/// renewed source export changes `transfer_id`), so a copy taken before the
/// run may be stale.
pub(crate) fn load_journal(target: &PortTarget, import_id: &str) -> Option<PortJournal> {
    let staging = ImportStaging::open(&target.staging_root, import_id).ok()?;
    read_journal(&staging).ok()
}

/// Unfinished ports under `staging_root`, newest first.
pub(crate) fn list_journals(staging_root: &Path) -> Vec<PortJournal> {
    let Ok(read_dir) = std::fs::read_dir(staging_root.join(IMPORTS_DIR_NAME)) else {
        return Vec::new();
    };
    let mut journals: Vec<PortJournal> = read_dir
        .flatten()
        .take(MAX_SCANNED_PORT_IMPORT_DIRS)
        .filter_map(|item| {
            if !item.file_type().ok().is_some_and(|ft| ft.is_dir()) {
                return None;
            }
            let bytes = read_journal_bytes(&item.path().join(JOURNAL_FILE)).ok()?;
            let journal: PortJournal = serde_json::from_slice(&bytes).ok()?;
            (journal.version == JOURNAL_VERSION
                && journal.phase != PortPhase::Completed
                && item.file_name().to_string_lossy() == journal.import_id)
                .then_some(journal)
        })
        .collect();
    journals.sort_by_key(|journal| std::cmp::Reverse(journal.updated_at_ms));
    journals
}

/// The receiving side: the local runtime's backend and where it stages.
#[derive(Clone)]
pub(crate) struct PortTarget {
    pub backend: BackendFacade,
    pub staging_root: PathBuf,
}

/// The source project's root sessions (terminal sessions never port).
async fn source_sessions(
    source: &BackendFacade,
    project_id: &ProjectId,
) -> Result<Vec<VibexSessionId>, PortStop> {
    let sessions = source.agent().list_sessions(false).await?;
    Ok(sessions
        .into_iter()
        .filter(|session| {
            &session.project_id == project_id
                && session.deleted_at_ms.is_none()
                && !session.is_terminal()
        })
        .map(|session| session.id)
        .collect())
}

async fn start_export(
    source: &BackendFacade,
    journal: &PortJournal,
) -> Result<ProjectPortTransferStatus, PortStop> {
    // One idempotency key per export attempt: a retried start is answered
    // from the gateway's record instead of packing twice.
    let key = format!(
        "project-port:{}:{}",
        journal.import_id,
        uuid::Uuid::new_v4()
    );
    Ok(source
        .workspace()
        .project_port_export_start(
            MutationRequest::new(ProjectPortExportStartRequest {
                project_id: journal.request.project_id.clone(),
                selection: journal.request.selection.clone(),
            })
            .with_idempotency_key(key),
        )
        .await?)
}

async fn wait_ready(
    source: &BackendFacade,
    mut status: ProjectPortTransferStatus,
    control: &PortControl,
) -> Result<ProjectPortTransferStatus, PortStop> {
    loop {
        match status.state {
            ProjectPortExportState::Ready => return Ok(status),
            ProjectPortExportState::Failed => {
                let error =
                    status
                        .error
                        .unwrap_or(vibex_core::project_port::ProjectPortTransferError {
                            code: "snapshot_pack_failed".to_string(),
                            message: "the source could not pack the project".to_string(),
                        });
                return Err(PortStop::failed(error.code, error.message));
            }
            ProjectPortExportState::Unknown => {
                return Err(PortStop::failed(
                    "project_port_state_unknown",
                    "the source reported a transfer state this version does not know",
                ));
            }
            ProjectPortExportState::Packing => {}
        }
        control.check()?;
        tokio::time::sleep(EXPORT_POLL_INTERVAL).await;
        status = source
            .workspace()
            .project_port_export_status(status.transfer_id.clone())
            .await?;
    }
}

async fn download_manifest(
    source: &BackendFacade,
    transfer_id: &str,
    info: &ProjectPortPartInfo,
    control: &PortControl,
) -> Result<Vec<u8>, PortStop> {
    info.validate_manifest_part()?;
    let mut bytes = Vec::with_capacity(usize::try_from(info.size).unwrap_or(0));
    for index in 0..info.chunk_count {
        control.check()?;
        let chunk = fetch_chunk(source, transfer_id, PROJECT_PORT_MANIFEST_PART_ID, index).await?;
        bytes.extend(chunk.0);
        if bytes.len() as u64 > info.size {
            return Err(PortStop::failed(
                "snapshot_part_corrupt",
                "the manifest is longer than the source declared",
            ));
        }
    }
    Ok(bytes)
}

/// One chunk, decoded. A payload longer than any chunk is refused before it
/// is decoded.
async fn fetch_chunk(
    source: &BackendFacade,
    transfer_id: &str,
    part_id: &str,
    chunk_index: u64,
) -> Result<(Vec<u8>, String), PortStop> {
    let chunk = source
        .workspace()
        .project_port_download_chunk(ProjectPortChunkRequest {
            transfer_id: transfer_id.to_string(),
            part_id: part_id.to_string(),
            chunk_index,
        })
        .await?;
    let max_encoded =
        (vibex_core::workspace_snapshot::WORKSPACE_SNAPSHOT_CHUNK_BYTES as usize).div_ceil(3) * 4;
    if chunk.part_id != part_id
        || chunk.chunk_index != chunk_index
        || chunk.data_base64.len() > max_encoded
    {
        return Err(PortStop::failed(
            "snapshot_chunk_corrupt",
            "the source answered with another or an oversized chunk",
        ));
    }
    let data = base64::engine::general_purpose::STANDARD
        .decode(chunk.data_base64.as_bytes())
        .map_err(|_| PortStop::failed("snapshot_chunk_corrupt", "the chunk is not valid base64"))?;
    Ok((data, chunk.sha256))
}

/// Starts the export and stops at the preview: the manifest is downloaded,
/// validated and stored, nothing else is fetched. The journal is written, so
/// even an unconfirmed preview can be resumed or discarded later.
pub(crate) async fn prepare(
    source: &BackendFacade,
    target: &PortTarget,
    request: PortRequest,
    control: &PortControl,
) -> Result<(PortJournal, PortPreview), PortStop> {
    let import_id = uuid::Uuid::new_v4().hyphenated().to_string();
    let staging = ImportStaging::open(&target.staging_root, &import_id)?;
    let now = vibex_core::unix_timestamp_ms();
    let mut journal = PortJournal {
        version: JOURNAL_VERSION,
        import_id,
        created_at_ms: now,
        updated_at_ms: now,
        request,
        phase: PortPhase::Preparing,
        transfer_id: None,
        snapshot_id: None,
        manifest_part: None,
        target_primary: None,
        restored: None,
        sessions_imported: BTreeSet::new(),
        sessions_failed: BTreeSet::new(),
    };
    save_journal(&staging, &mut journal)?;
    let result = async {
        let manifest = ensure_manifest(source, &staging, &mut journal, control).await?;
        let sessions = if journal.request.include_sessions {
            source_sessions(source, &journal.request.project_id)
                .await?
                .len()
        } else {
            0
        };
        Ok::<_, PortStop>(PortPreview::from_manifest(&manifest, sessions))
    }
    .await;
    match result {
        Ok(preview) => Ok((journal, preview)),
        Err(stop) => {
            // A preview that never got as far as a manifest leaves nothing
            // worth resuming.
            if journal.manifest_part.is_none() {
                let _ = discard(source, target, &journal).await;
            }
            Err(stop)
        }
    }
}

/// Makes sure a ready export and its validated manifest are on hand,
/// starting a new export when the source's one expired. Parts already
/// verified survive when the new manifest names identical bytes.
async fn ensure_manifest(
    source: &BackendFacade,
    staging: &ImportStaging,
    journal: &mut PortJournal,
    control: &PortControl,
) -> Result<WorkspaceSnapshotManifest, PortStop> {
    let os = TargetOs::current();
    let status = match journal.transfer_id.clone() {
        Some(transfer_id) => match source
            .workspace()
            .project_port_export_status(transfer_id)
            .await
        {
            Ok(status) => Some(status),
            Err(error)
                if matches!(
                    error.code.as_str(),
                    "snapshot_transfer_expired" | "snapshot_transfer_scope_denied"
                ) =>
            {
                None
            }
            Err(error) => return Err(error.into()),
        },
        None => None,
    };
    let status = match status {
        Some(status) => status,
        None => {
            let status = start_export(source, journal).await?;
            journal.transfer_id = Some(status.transfer_id.clone());
            save_journal(staging, journal)?;
            status
        }
    };
    let ready = wait_ready(source, status, control).await?;
    let info = ready.manifest_part.clone().ok_or_else(|| {
        PortStop::failed(
            "snapshot_manifest_invalid",
            "the source reported a ready transfer without a manifest",
        )
    })?;
    if journal.manifest_part.as_ref() == Some(&info)
        && let Some(manifest) = staging.stored_manifest(os)?
    {
        return Ok(manifest);
    }
    let bytes = download_manifest(source, &ready.transfer_id, &info, control).await?;
    let manifest = staging.accept_manifest(&bytes, &info, os)?;
    journal.snapshot_id = Some(manifest.snapshot_id.clone());
    journal.manifest_part = Some(info);
    save_journal(staging, journal)?;
    Ok(manifest)
}

/// Why the chosen target cannot take the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TargetConflict {
    /// The path exists and is a non-empty directory.
    NotEmpty(PathBuf),
    /// The path exists and is not a directory.
    NotADirectory(PathBuf),
    /// The path is relative or a filesystem root.
    Invalid(PathBuf),
}

/// Where restore will put each non-primary root by default:
/// `<target parent>/<source basename>`.
fn default_worktree_target(primary: &Path, source_path: &str) -> Option<PathBuf> {
    let name = source_path
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty() && *name != "." && *name != ".." && !name.contains(':'))?;
    Some(primary.parent()?.join(name))
}

/// The conflict matrix of spec §C.3 for the primary target and every
/// worktree's default target: missing or empty is fine, anything else is a
/// conflict. Restore re-checks all of this; the dialog shows it up front.
pub(crate) fn target_conflicts(
    primary: &Path,
    manifest: &WorkspaceSnapshotManifest,
) -> Vec<TargetConflict> {
    if !primary.is_absolute() || primary.parent().is_none() {
        return vec![TargetConflict::Invalid(primary.to_path_buf())];
    }
    let mut targets = vec![primary.to_path_buf()];
    targets.extend(
        manifest
            .source
            .roots
            .iter()
            .filter(|root| root.kind != SnapshotRootKind::Primary)
            .filter_map(|root| default_worktree_target(primary, &root.path)),
    );
    targets
        .into_iter()
        .filter_map(|target| match std::fs::symlink_metadata(&target) {
            Err(_) => None,
            Ok(metadata) if metadata.is_dir() => std::fs::read_dir(&target)
                .ok()
                .and_then(|mut entries| entries.next())
                .map(|_| TargetConflict::NotEmpty(target)),
            Ok(_) => Some(TargetConflict::NotADirectory(target)),
        })
        .collect()
}

/// Free bytes on the volume holding `path` (its nearest existing ancestor).
fn free_space(path: &Path) -> Option<(PathBuf, u64)> {
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        probe = probe.parent()?.to_path_buf();
    }
    let probe = probe.canonicalize().unwrap_or(probe);
    let disks = sysinfo::Disks::new_with_refreshed_list();
    disks
        .list()
        .iter()
        .filter(|disk| probe.starts_with(disk.mount_point()))
        .max_by_key(|disk| disk.mount_point().as_os_str().len())
        .map(|disk| (disk.mount_point().to_path_buf(), disk.available_space()))
}

/// Refuses to start when the receiver lacks room (spec: 2x what it writes),
/// before the first chunk. Unknown free space is not a refusal.
fn check_free_space(
    staging_dir: &Path,
    target: &Path,
    remaining_download: u64,
    restored_bytes: u64,
) -> Result<(), PortStop> {
    let staging = free_space(staging_dir);
    let target_space = free_space(target);
    let insufficient = |needed: u64, available: u64| {
        PortStop::failed(
            "snapshot_disk_insufficient",
            format!("needs {needed} free bytes, {available} are available"),
        )
    };
    match (staging, target_space) {
        (Some((staging_mount, staging_free)), Some((target_mount, target_free))) => {
            if staging_mount == target_mount {
                let needed = remaining_download
                    .saturating_add(restored_bytes)
                    .saturating_mul(FREE_SPACE_FACTOR);
                if staging_free < needed {
                    return Err(insufficient(needed, staging_free));
                }
            } else {
                let needed = remaining_download.saturating_mul(FREE_SPACE_FACTOR);
                if staging_free < needed {
                    return Err(insufficient(needed, staging_free));
                }
                let needed = restored_bytes.saturating_mul(FREE_SPACE_FACTOR);
                if target_free < needed {
                    return Err(insufficient(needed, target_free));
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Downloads one part from its first missing chunk. A chunk that fails its
/// hash is fetched again; a part that fails its manifest hash is dropped and
/// fetched again once.
async fn download_part(
    source: &BackendFacade,
    staging: &ImportStaging,
    transfer_id: &str,
    part: &SnapshotPartRef,
    control: &PortControl,
    progress: &Mutex<PortProgress>,
    done_in_other_parts: u64,
) -> Result<(), PortStop> {
    let mut chunk_retries = 0;
    let mut part_retries = 0;
    loop {
        let state = staging.part_progress(part)?;
        if state.complete {
            return Ok(());
        }
        let mut chunks = stream::iter(state.next_chunk..part.chunk_count)
            .map(|index| async move {
                (
                    index,
                    fetch_chunk(source, transfer_id, &part.part_id, index).await,
                )
            })
            .buffered(PROJECT_PORT_MAX_CHUNKS_IN_FLIGHT);
        let mut restart = false;
        while let Some((index, fetched)) = chunks.next().await {
            control.check()?;
            let written = fetched.and_then(|(data, sha256)| {
                staging
                    .write_chunk(part, index, &data, &sha256)
                    .map_err(PortStop::from)
            });
            match written {
                Ok(()) => {
                    let done = staging.part_progress(part)?.bytes_done;
                    lock_progress(progress).bytes_done = done_in_other_parts + done;
                }
                Err(stop)
                    if stop.code() == "snapshot_chunk_corrupt" && chunk_retries < CHUNK_RETRIES =>
                {
                    chunk_retries += 1;
                    restart = true;
                    break;
                }
                Err(stop) => return Err(stop),
            }
        }
        if restart {
            continue;
        }
        match staging.finish_part(part) {
            Ok(()) => return Ok(()),
            Err(error) if error.code == "snapshot_part_corrupt" && part_retries < PART_RETRIES => {
                part_retries += 1;
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn lock_progress(progress: &Mutex<PortProgress>) -> std::sync::MutexGuard<'_, PortProgress> {
    progress
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn set_phase(progress: &Mutex<PortProgress>, phase: PortPhase) {
    lock_progress(progress).phase = Some(phase);
}

/// Runs (or resumes) a confirmed port to completion. Returns
/// [`PortStop::Paused`] / [`PortStop::Cancelled`] when the dialog asked for
/// it; the journal then still describes where to resume.
pub(crate) async fn run(
    source: &BackendFacade,
    target: &PortTarget,
    import_id: &str,
    control: &PortControl,
    progress: &Mutex<PortProgress>,
) -> Result<PortOutcome, PortStop> {
    let staging = ImportStaging::open(&target.staging_root, import_id)?;
    let mut journal = read_journal(&staging)?;
    let primary = journal
        .target_primary
        .clone()
        .map(PathBuf::from)
        .ok_or_else(|| PortStop::failed("project_port_target_missing", "no target was chosen"))?;

    if matches!(journal.phase, PortPhase::Preparing | PortPhase::Downloading) {
        set_phase(progress, PortPhase::Downloading);
        journal.phase = PortPhase::Downloading;
        let manifest = ensure_manifest(source, &staging, &mut journal, control).await?;
        if let Some(conflict) = target_conflicts(&primary, &manifest).into_iter().next() {
            return Err(conflict_stop(&conflict));
        }
        let transfer_id = journal.transfer_id.clone().unwrap_or_default();
        let total: u64 = manifest.parts.iter().map(|part| part.size).sum();
        let mut done = 0;
        for part in &manifest.parts {
            done += staging.part_progress(part)?.bytes_done;
        }
        let restored: u64 = manifest
            .files
            .iter()
            .flat_map(|root| &root.entries)
            .map(|entry| entry.size)
            .sum();
        check_free_space(&staging.snapshot_dir(), &primary, total - done, restored)?;
        {
            let mut progress = lock_progress(progress);
            progress.bytes_total = total;
            progress.bytes_done = done;
        }
        for part in &manifest.parts {
            control.check()?;
            // Parts are not complete in order: a refreshed manifest can keep
            // a later part and need an earlier one again.
            let done_in_other_parts = done.saturating_sub(staging.part_progress(part)?.bytes_done);
            download_part(
                source,
                &staging,
                &transfer_id,
                part,
                control,
                progress,
                done_in_other_parts,
            )
            .await?;
            done = done_in_other_parts + part.size;
        }
        journal.phase = PortPhase::Restoring;
        save_journal(&staging, &mut journal)?;
    }

    if journal.phase == PortPhase::Restoring {
        control.check()?;
        set_phase(progress, PortPhase::Restoring);
        if journal.restored.is_none() {
            journal = restore(&staging, &journal, &primary).await?;
        }
        let layout = journal.restored.as_mut().ok_or_else(|| {
            PortStop::failed(
                "project_port_journal_invalid",
                "the restored layout is missing",
            )
        })?;
        let primary_target = layout
            .roots
            .iter()
            .find(|root| root.kind == SnapshotRootKind::Primary)
            .map(|root| root.target_path.clone())
            .unwrap_or_else(|| primary.to_string_lossy().into_owned());
        let workspace = target
            .backend
            .workspace()
            .open_workspace(MutationRequest::new(OpenWorkspaceRequest {
                root_path: primary_target,
                mode: Some(WorkspaceMode::CurrentCheckout),
            }))
            .await?;
        layout.workspace_id = Some(workspace.workspace.id);
        journal.phase = PortPhase::Sessions;
        save_journal(&staging, &mut journal)?;
    }

    if journal.phase == PortPhase::Sessions {
        set_phase(progress, PortPhase::Sessions);
        if journal.request.include_sessions {
            import_sessions(source, target, &staging, &mut journal, control, progress).await?;
        }
        journal.phase = PortPhase::Completed;
        save_journal(&staging, &mut journal)?;
    }

    set_phase(progress, PortPhase::Completed);
    let layout = journal.restored.clone().ok_or_else(|| {
        PortStop::failed(
            "project_port_journal_invalid",
            "the restored layout is missing",
        )
    })?;
    let outcome = PortOutcome {
        layout,
        sessions_imported: journal.sessions_imported.len(),
        sessions_failed: journal.sessions_failed.len(),
    };
    let _ = discard(source, target, &journal).await;
    Ok(outcome)
}

/// Restores the downloaded snapshot next to `primary` and records the layout
/// in the journal, which stays in the `restoring` phase until the workspace
/// is registered. Both happen on one blocking thread holding the import's
/// claim: a restore cannot be cancelled, so even when the dialog's task is
/// dropped meanwhile it completes and leaves a journal that resumes after
/// it, and nothing else touches the staging until then.
async fn restore(
    staging: &ImportStaging,
    journal: &PortJournal,
    primary: &Path,
) -> Result<PortJournal, PortStop> {
    let claim = ImportClaim::try_claim(&journal.import_id).ok_or_else(import_busy_stop)?;
    let snapshot_dir = staging.snapshot_dir();
    let journal_file = journal_path(staging);
    let options = RestoreOptions {
        import_id: Some(journal.import_id.clone()),
        ..RestoreOptions::new(primary)
    };
    let mut journal = journal.clone();
    tokio::task::spawn_blocking(move || {
        let _claim = claim;
        let report = restore_workspace_snapshot(&snapshot_dir, &options)?;
        journal.restored = Some(RestoredLayout {
            roots: report
                .roots
                .iter()
                .map(|root| RestoredRootSummary {
                    root_id: root.root_id.clone(),
                    kind: root.kind,
                    source_path: root.source_path.clone(),
                    target_path: root.target_path.to_string_lossy().into_owned(),
                })
                .collect(),
            root_map: report.path_rewrite_map(),
            verified: report.verified,
            verify_failures: report.verify_failures.clone(),
            skipped_symlinks: report.skipped_symlinks.clone(),
            workspace_id: None,
        });
        write_journal(&journal_file, &mut journal)?;
        Ok::<_, PortStop>(journal)
    })
    .await
    .map_err(|error| PortStop::failed("project_port_restore_failed", error.to_string()))?
}

fn conflict_stop(conflict: &TargetConflict) -> PortStop {
    match conflict {
        TargetConflict::NotEmpty(path) => PortStop::failed(
            "port_target_conflict",
            format!("{} already exists and is not empty", path.display()),
        ),
        TargetConflict::NotADirectory(path) => PortStop::failed(
            "workspace_root_not_directory",
            format!("{} exists and is not a directory", path.display()),
        ),
        TargetConflict::Invalid(path) => PortStop::failed(
            "port_target_invalid",
            format!("{} is not an absolute folder path", path.display()),
        ),
    }
}

/// Exports the project's sessions in small batches and imports each into
/// the restored workspace with every source root mapped onto its target.
/// A session that fails to export or import is recorded and skipped; the
/// files are already in place, so it never fails the port.
async fn import_sessions(
    source: &BackendFacade,
    target: &PortTarget,
    staging: &ImportStaging,
    journal: &mut PortJournal,
    control: &PortControl,
    progress: &Mutex<PortProgress>,
) -> Result<(), PortStop> {
    let layout = journal.restored.clone().ok_or_else(|| {
        PortStop::failed(
            "project_port_journal_invalid",
            "the restored layout is missing",
        )
    })?;
    let primary = layout
        .roots
        .iter()
        .find(|root| root.kind == SnapshotRootKind::Primary)
        .cloned()
        .ok_or_else(|| PortStop::failed("project_port_journal_invalid", "no primary root"))?;
    let all = source_sessions(source, &journal.request.project_id).await?;
    let pending: Vec<VibexSessionId> = all
        .iter()
        .filter(|id| {
            !journal.sessions_imported.contains(*id) && !journal.sessions_failed.contains(*id)
        })
        .cloned()
        .collect();
    {
        let mut progress = lock_progress(progress);
        progress.sessions_total = all.len();
        progress.sessions_done = all.len() - pending.len();
    }
    for batch in pending.chunks(REMOTE_EXPORT_SESSIONS_PER_BATCH.min(MAX_CLONE_SESSIONS_PER_BUNDLE))
    {
        control.check()?;
        let exported = source
            .agent()
            .export_session_clone_bundle(SessionCloneExportRequest {
                session_ids: batch.to_vec(),
                include_native_artifacts: true,
                max_inline_artifact_bytes: None,
            })
            .await;
        let imported = match exported {
            Ok(bundle) if !bundle.sessions.is_empty() => {
                let ids: BTreeSet<VibexSessionId> = bundle
                    .sessions
                    .iter()
                    .map(|session| session.source_session_id.clone())
                    .collect();
                let request = SessionCloneImportRequest {
                    source_workspace_root: primary.source_path.clone(),
                    target_workspace_root: primary.target_path.clone(),
                    workspace_mode: WorkspaceMode::CurrentCheckout,
                    sessions: bundle
                        .sessions
                        .into_iter()
                        .map(|session| ImportCloneSessionEntry {
                            session,
                            mapped_runtime_selection: None,
                        })
                        .collect(),
                    root_map: Some(layout.root_map.clone()),
                    rewrite_prose: false,
                };
                target
                    .backend
                    .agent()
                    .import_session_clone_bundle(MutationRequest::new(request))
                    .await
                    .map(|_| ids)
            }
            Ok(_) => Ok(BTreeSet::new()),
            Err(error) => Err(error),
        };
        match imported {
            Ok(ids) => {
                for id in batch {
                    if ids.contains(id) {
                        journal.sessions_imported.insert(id.clone());
                    } else {
                        journal.sessions_failed.insert(id.clone());
                    }
                }
            }
            Err(_) => journal.sessions_failed.extend(batch.iter().cloned()),
        }
        save_journal(staging, journal)?;
        lock_progress(progress).sessions_done += batch.len();
    }
    Ok(())
}

/// Releases the source transfer (best effort) and deletes local staging.
/// The transfer is the one `job.json` names now, as well as `journal`'s: a
/// run may have replaced an expired export since `journal` was read. Refused
/// while a restore of this import is still running.
pub(crate) async fn discard(
    source: &BackendFacade,
    target: &PortTarget,
    journal: &PortJournal,
) -> Result<(), PortStop> {
    let _claim = ImportClaim::try_claim(&journal.import_id).ok_or_else(import_busy_stop)?;
    let staging = ImportStaging::open(&target.staging_root, &journal.import_id).ok();
    let latest = staging
        .as_ref()
        .and_then(|staging| read_journal(staging).ok());
    let transfers: BTreeSet<String> = latest
        .iter()
        .chain([journal])
        .filter_map(|journal| journal.transfer_id.clone())
        .collect();
    for transfer_id in transfers {
        let _ = source
            .workspace()
            .project_port_release(
                MutationRequest::new(transfer_id.clone())
                    .with_idempotency_key(format!("project-port-release:{transfer_id}")),
            )
            .await;
    }
    if let Some(staging) = staging {
        let _ = staging.remove();
    }
    Ok(())
}

/// Deletes local staging only, for an import whose source is not connected.
/// Refused while a restore of this import is still running.
pub(crate) fn discard_local(target: &PortTarget, import_id: &str) -> Result<(), PortStop> {
    let _claim = ImportClaim::try_claim(import_id).ok_or_else(import_busy_stop)?;
    if let Ok(staging) = ImportStaging::open(&target.staging_root, import_id) {
        let _ = staging.remove();
    }
    Ok(())
}

/// Records the confirmed target so [`run`] can start (or resume).
pub(crate) fn confirm_target(
    target: &PortTarget,
    journal: &mut PortJournal,
    primary: &Path,
) -> Result<(), PortStop> {
    let staging = ImportStaging::open(&target.staging_root, &journal.import_id)?;
    journal.target_primary = Some(primary.to_string_lossy().into_owned());
    journal.phase = PortPhase::Downloading;
    save_journal(&staging, journal)
}

/// The manifest a prepared port stored, for the preview and conflict check.
pub(crate) fn stored_manifest(
    target: &PortTarget,
    import_id: &str,
) -> Result<Option<WorkspaceSnapshotManifest>, PortStop> {
    let staging = ImportStaging::open(&target.staging_root, import_id)?;
    Ok(staging.stored_manifest(TargetOs::current())?)
}

#[cfg(test)]
mod journal_tests {
    use super::*;

    fn sample_journal(phase: PortPhase) -> PortJournal {
        PortJournal {
            version: JOURNAL_VERSION,
            import_id: "import-atomic-test".to_string(),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            request: PortRequest {
                source_runtime_id: "peer-1".to_string(),
                source_label: "Workstation".to_string(),
                project_id: ProjectId::new(),
                project_name: "demo".to_string(),
                selection: SnapshotSelection::default(),
                include_sessions: true,
            },
            phase,
            transfer_id: Some("transfer-1".to_string()),
            snapshot_id: None,
            manifest_part: None,
            target_primary: None,
            restored: None,
            sessions_imported: BTreeSet::new(),
            sessions_failed: BTreeSet::new(),
        }
    }

    #[test]
    fn write_journal_enforces_0600_overwrites_atomically_and_cleans_up_on_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir
            .path()
            .join("imports")
            .join("import-atomic-test")
            .join(JOURNAL_FILE);

        let mut journal = sample_journal(PortPhase::Preparing);
        write_journal(&path, &mut journal).expect("initial journal write");

        let parsed_v1: PortJournal =
            serde_json::from_slice(&std::fs::read(&path).expect("read journal v1"))
                .expect("parse journal v1");
        assert_eq!(parsed_v1.phase, PortPhase::Preparing);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path)
                .expect("journal metadata v1")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
                .expect("chmod 0644");
        }

        journal.phase = PortPhase::Downloading;
        write_journal(&path, &mut journal).expect("atomic journal overwrite");
        let parsed_v2: PortJournal =
            serde_json::from_slice(&std::fs::read(&path).expect("read journal v2"))
                .expect("parse journal v2");
        assert_eq!(parsed_v2.phase, PortPhase::Downloading);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path)
                .expect("journal metadata v2")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let parent = path.parent().expect("journal parent");
        let entries: Vec<String> = std::fs::read_dir(parent)
            .expect("read journal dir")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec![JOURNAL_FILE.to_string()]);

        // Replace job.json with a non-empty directory so rename fails and verify temp cleanup.
        std::fs::remove_file(&path).expect("remove journal file");
        std::fs::create_dir_all(&path).expect("create blocking dir");
        std::fs::write(path.join("blocker"), b"busy").expect("write blocker");

        journal.phase = PortPhase::Restoring;
        assert!(
            write_journal(&path, &mut journal).is_err(),
            "rename onto non-empty directory must fail"
        );
        let remaining: Vec<String> = std::fs::read_dir(parent)
            .expect("read journal dir after failure")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            remaining,
            vec![JOURNAL_FILE.to_string()],
            "failed journal write must remove its sibling temp file"
        );
    }

    #[test]
    fn progress_mutex_recovers_after_poisoning() {
        let progress = std::sync::Arc::new(Mutex::new(PortProgress::default()));
        let poisoner = progress.clone();
        let panic_result = std::thread::spawn(move || {
            let mut guard = poisoner.lock().expect("lock before panic");
            guard.bytes_done = 42;
            panic!("simulated panic while updating progress");
        })
        .join();
        assert!(panic_result.is_err());
        assert!(progress.is_poisoned(), "mutex must be poisoned");

        set_phase(&progress, PortPhase::Downloading);
        {
            let mut guard = lock_progress(&progress);
            guard.bytes_total = 1024;
            guard.bytes_done = 512;
            guard.sessions_total = 4;
            guard.sessions_done = 2;
        }
        set_phase(&progress, PortPhase::Completed);

        let snapshot = lock_progress(&progress).clone();
        assert_eq!(snapshot.phase, Some(PortPhase::Completed));
        assert_eq!(snapshot.bytes_total, 1024);
        assert_eq!(snapshot.bytes_done, 512);
        assert_eq!(snapshot.sessions_total, 4);
        assert_eq!(snapshot.sessions_done, 2);
    }

    #[test]
    fn read_journal_rejects_symlinks_non_regular_files_and_oversized_journals() {
        let dir = tempfile::tempdir().expect("tempdir");

        // Valid regular journal succeeds.
        let id_ok = "00000000-0000-4000-8000-000000000001";
        let staging_ok = ImportStaging::open(dir.path(), id_ok).expect("open ok staging");
        let mut journal_ok = sample_journal(PortPhase::Downloading);
        journal_ok.import_id = id_ok.to_string();
        write_journal(&journal_path(&staging_ok), &mut journal_ok).expect("write valid journal");
        let loaded = read_journal(&staging_ok).expect("read valid journal");
        assert_eq!(loaded.import_id, id_ok);

        // Oversized journal (> MAX_PORT_JOURNAL_BYTES) maps to project_port_journal_invalid.
        let staging_big = ImportStaging::open(dir.path(), "00000000-0000-4000-8000-000000000002")
            .expect("open big staging");
        let big_file = std::fs::File::create(journal_path(&staging_big)).expect("create big");
        big_file
            .set_len((MAX_PORT_JOURNAL_BYTES as u64) + 1)
            .expect("extend big journal");
        drop(big_file);
        let big_err = read_journal(&staging_big).expect_err("oversized journal must fail");
        assert_eq!(big_err.code(), "project_port_journal_invalid");

        // Invalid JSON maps to project_port_journal_invalid.
        let staging_bad_json =
            ImportStaging::open(dir.path(), "00000000-0000-4000-8000-000000000003")
                .expect("open bad json staging");
        std::fs::write(journal_path(&staging_bad_json), b"{not valid json")
            .expect("write bad json");
        let json_err = read_journal(&staging_bad_json).expect_err("invalid json must fail");
        assert_eq!(json_err.code(), "project_port_journal_invalid");

        // Directory at job.json maps to project_port_journal_missing.
        let staging_dir = ImportStaging::open(dir.path(), "00000000-0000-4000-8000-000000000004")
            .expect("open dir staging");
        std::fs::create_dir(journal_path(&staging_dir)).expect("create dir at job.json");
        let dir_err = read_journal(&staging_dir).expect_err("dir job.json must fail");
        assert_eq!(dir_err.code(), "project_port_journal_missing");

        // Symlinked job.json maps to project_port_journal_missing.
        #[cfg(unix)]
        {
            let staging_link =
                ImportStaging::open(dir.path(), "00000000-0000-4000-8000-000000000005")
                    .expect("open link staging");
            std::os::unix::fs::symlink(journal_path(&staging_ok), journal_path(&staging_link))
                .expect("symlink job.json");
            let link_err = read_journal(&staging_link).expect_err("symlinked job.json must fail");
            assert_eq!(link_err.code(), "project_port_journal_missing");
        }

        // FIFO at job.json never blocks and maps to project_port_journal_missing.
        #[cfg(target_os = "linux")]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt as _;
            let staging_fifo =
                ImportStaging::open(dir.path(), "00000000-0000-4000-8000-000000000006")
                    .expect("open fifo staging");
            let fifo_path = journal_path(&staging_fifo);
            let c_path = CString::new(fifo_path.as_os_str().as_bytes()).expect("cstr fifo");
            assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
            let fifo_err = read_journal(&staging_fifo).expect_err("FIFO job.json must fail");
            assert_eq!(fifo_err.code(), "project_port_journal_missing");
        }
    }

    #[test]
    fn list_journals_skips_symlinks_oversized_and_caps_scanned_entries() {
        let dir = tempfile::tempdir().expect("tempdir");
        let imports_dir = dir.path().join(IMPORTS_DIR_NAME);
        std::fs::create_dir_all(&imports_dir).expect("create imports dir");

        // 1. Valid unfinished journal is returned.
        let valid_dir = imports_dir.join("import-valid");
        std::fs::create_dir_all(&valid_dir).expect("create valid dir");
        let mut valid_journal = sample_journal(PortPhase::Downloading);
        valid_journal.import_id = "import-valid".to_string();
        write_journal(&valid_dir.join(JOURNAL_FILE), &mut valid_journal)
            .expect("write valid journal");

        // 2. Oversized journal is skipped.
        let oversized_dir = imports_dir.join("import-oversized");
        std::fs::create_dir_all(&oversized_dir).expect("create oversized dir");
        let oversized_file =
            std::fs::File::create(oversized_dir.join(JOURNAL_FILE)).expect("create oversized");
        oversized_file
            .set_len((MAX_PORT_JOURNAL_BYTES as u64) + 1)
            .expect("extend oversized");
        drop(oversized_file);

        // 3. Regular file under imports/ is skipped.
        std::fs::write(imports_dir.join("junk-file"), b"junk").expect("write junk file");

        // 4. Symlinked import directory and symlinked job.json are skipped.
        #[cfg(unix)]
        {
            let outside_dir = dir.path().join("outside-import");
            std::fs::create_dir_all(&outside_dir).expect("create outside dir");
            let mut linked_dir_journal = sample_journal(PortPhase::Downloading);
            linked_dir_journal.import_id = "import-linked-dir".to_string();
            write_journal(&outside_dir.join(JOURNAL_FILE), &mut linked_dir_journal)
                .expect("write outside journal");
            std::os::unix::fs::symlink(&outside_dir, imports_dir.join("import-linked-dir"))
                .expect("symlink import dir");

            let linked_file_dir = imports_dir.join("import-linked-file");
            std::fs::create_dir_all(&linked_file_dir).expect("create linked file dir");
            let outside_job = dir.path().join("outside-job.json");
            let mut linked_file_journal = sample_journal(PortPhase::Downloading);
            linked_file_journal.import_id = "import-linked-file".to_string();
            write_journal(&outside_job, &mut linked_file_journal).expect("write outside job");
            std::os::unix::fs::symlink(&outside_job, linked_file_dir.join(JOURNAL_FILE))
                .expect("symlink job.json");
        }

        let listed = list_journals(dir.path());
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].import_id, "import-valid");

        // 5. Scanning stops at MAX_SCANNED_PORT_IMPORT_DIRS entries.
        let cap_dir = tempfile::tempdir().expect("cap tempdir");
        let cap_imports = cap_dir.path().join(IMPORTS_DIR_NAME);
        std::fs::create_dir_all(&cap_imports).expect("create cap imports dir");
        let total_created = MAX_SCANNED_PORT_IMPORT_DIRS + 32;
        for idx in 0..total_created {
            let import_id = format!("import-cap-{idx:04}");
            let entry_dir = cap_imports.join(&import_id);
            std::fs::create_dir(&entry_dir).expect("create cap import dir");
            let mut journal = sample_journal(PortPhase::Downloading);
            journal.import_id = import_id;
            journal.updated_at_ms = 1_000 + idx as i64;
            let bytes = serde_json::to_vec(&journal).expect("serialize cap journal");
            std::fs::write(entry_dir.join(JOURNAL_FILE), bytes).expect("write cap journal");
        }
        let capped = list_journals(cap_dir.path());
        assert_eq!(capped.len(), MAX_SCANNED_PORT_IMPORT_DIRS);
    }
}
