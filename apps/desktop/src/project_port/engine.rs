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
//!
//! Move mode (#46 Phase 3) refuses a project with a running session before
//! anything is packed, records where each source timeline ended when its
//! session was exported, and after a verified restore and the session import
//! archives every source session that is still unchanged and marks the source
//! project as moved. Sessions that changed meanwhile stay active on the
//! source; their copies here are kept. Finalisation is journaled per session,
//! so running it again after a crash archives only what is left.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use base64::Engine as _;
use futures_util::{StreamExt as _, stream};
use serde::{Deserialize, Serialize};
use vibex_backend::{BackendError, BackendFacade, MutationRequest};
use vibex_core::project_port::{
    PROJECT_PORT_MANIFEST_PART_ID, PROJECT_PORT_MAX_CHUNKS_IN_FLIGHT, ProjectPortArchiveOutcome,
    ProjectPortArchiveSessionRequest, ProjectPortChunkRequest, ProjectPortExportStartRequest,
    ProjectPortExportState, ProjectPortPartInfo, ProjectPortSetMovedRequest,
    ProjectPortTransferStatus,
};
use vibex_core::workspace_snapshot::{
    SecretFinding, SnapshotPartRef, SnapshotRootKind, SnapshotSelection, WorkspaceSnapshotManifest,
};
use vibex_core::{
    AgentSession, AgentSessionState, ImportCloneSessionEntry, MAX_CLONE_SESSIONS_PER_BUNDLE,
    OpenWorkspaceRequest, PathRewriteMap, ProjectId, SessionCloneExportRequest,
    SessionCloneImportRequest, VibexSessionId, WorkspaceId, WorkspaceMode,
};
use vibex_workspace_snapshot::{
    IMPORTS_DIR_NAME, ImportStaging, RestoreOptions, TargetOs, restore_workspace_snapshot,
};

/// Version of `job.json`.
const JOURNAL_VERSION: u32 = 1;
const JOURNAL_FILE: &str = "job.json";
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

/// Whether the source keeps the project afterwards.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PortMode {
    /// The source keeps everything as it was.
    #[default]
    Copy,
    /// Once the files verified and the sessions arrived, the source archives
    /// its unchanged sessions and marks the project as moved here. Its files,
    /// Git data and native transcripts are left untouched.
    Move,
}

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
    /// Journals written before move mode existed are copies.
    #[serde(default)]
    pub mode: PortMode,
    /// This machine as the source should name it in its "moved" marker.
    #[serde(default)]
    pub target_label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PortPhase {
    /// Waiting for the source to pack, or for the user to confirm the preview.
    Preparing,
    Downloading,
    Restoring,
    Sessions,
    /// Move mode only: archiving the unchanged source sessions and marking
    /// the source project as moved.
    Finalizing,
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
    /// Where each imported session's source timeline ended when it was
    /// exported; move mode archives a source session only while it still
    /// ends there.
    #[serde(default)]
    pub session_end_sequences: BTreeMap<VibexSessionId, i64>,
    /// Session titles as exported, for the move summary.
    #[serde(default)]
    pub session_titles: BTreeMap<VibexSessionId, String>,
    /// Move mode: what archiving each source session did, recorded as soon
    /// as the source answered, so a finalisation run again skips it.
    #[serde(default)]
    pub move_outcomes: BTreeMap<VibexSessionId, ProjectPortArchiveOutcome>,
    /// Move mode: active source sessions this port never copied (created
    /// after the session step, or failed to import). They stay active.
    #[serde(default)]
    pub sessions_not_moved: BTreeSet<VibexSessionId>,
    /// Move mode: the source project carries the "moved" marker.
    #[serde(default)]
    pub source_marked_moved: bool,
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

/// What move mode did on the source, for the result summary.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct MoveSummary {
    /// Titles of the source sessions archived now or before.
    pub archived: Vec<String>,
    /// Titles of the source sessions that changed after the export or were
    /// running a turn (`port_source_changed`); they stay active there.
    pub changed: Vec<String>,
    /// Titles of active source sessions this port did not copy.
    pub not_moved: Vec<String>,
    /// The source project is marked as moved and hidden there.
    pub marked: bool,
    /// Why nothing was archived, e.g. `port_verify_failed`.
    pub blocked: Option<String>,
}

impl MoveSummary {
    fn from_journal(journal: &PortJournal) -> Self {
        let title = |id: &VibexSessionId| {
            journal
                .session_titles
                .get(id)
                .cloned()
                .unwrap_or_else(|| id.as_str().to_string())
        };
        let mut summary = Self {
            marked: journal.source_marked_moved,
            ..Self::default()
        };
        for (id, outcome) in &journal.move_outcomes {
            match outcome {
                outcome if outcome.is_archived() => summary.archived.push(title(id)),
                ProjectPortArchiveOutcome::SourceChanged | ProjectPortArchiveOutcome::Busy => {
                    summary.changed.push(title(id))
                }
                _ => {}
            }
        }
        summary.not_moved = journal.sessions_not_moved.iter().map(title).collect();
        if journal
            .restored
            .as_ref()
            .is_some_and(|layout| !layout.verified)
        {
            summary.blocked = Some(PORT_VERIFY_FAILED.to_string());
        }
        summary
    }
}

/// Move mode stops before archiving anything when the restored files did not
/// verify.
pub(crate) const PORT_VERIFY_FAILED: &str = "port_verify_failed";
/// Move mode refuses a project with a session that is running a turn.
pub(crate) const PORT_SESSION_BUSY: &str = "port_session_busy";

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
    /// Set for a move.
    pub moved: Option<MoveSummary>,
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

fn write_journal(path: &Path, journal: &mut PortJournal) -> Result<(), PortStop> {
    journal.updated_at_ms = vibex_core::unix_timestamp_ms();
    let bytes = serde_json::to_vec_pretty(journal)
        .map_err(|error| PortStop::failed("project_port_journal_failed", error.to_string()))?;
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, bytes)
        .and_then(|()| std::fs::rename(&temp, path))
        .map_err(|error| PortStop::failed("project_port_journal_failed", error.to_string()))
}

fn read_journal(staging: &ImportStaging) -> Result<PortJournal, PortStop> {
    let bytes = std::fs::read(journal_path(staging))
        .map_err(|error| PortStop::failed("project_port_journal_missing", error.to_string()))?;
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
        .filter_map(|item| {
            let bytes = std::fs::read(item.path().join(JOURNAL_FILE)).ok()?;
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

/// The source project's active root sessions (terminal sessions never port).
async fn source_project_sessions(
    source: &BackendFacade,
    project_id: &ProjectId,
) -> Result<Vec<AgentSession>, PortStop> {
    let sessions = source.agent().list_sessions(false).await?;
    Ok(sessions
        .into_iter()
        .filter(|session| {
            &session.project_id == project_id
                && session.deleted_at_ms.is_none()
                && session.archived_at_ms.is_none()
                && !session.is_terminal()
        })
        .collect())
}

async fn source_sessions(
    source: &BackendFacade,
    project_id: &ProjectId,
) -> Result<Vec<VibexSessionId>, PortStop> {
    Ok(source_project_sessions(source, project_id)
        .await?
        .into_iter()
        .map(|session| session.id)
        .collect())
}

/// A session whose turn is running or waiting for the user: archiving it
/// would cut that turn off, so move mode refuses the project.
fn session_busy(session: &AgentSession) -> bool {
    matches!(
        session.state,
        AgentSessionState::Running
            | AgentSessionState::NeedsInput
            | AgentSessionState::Initializing
    )
}

/// Move mode needs a source that archives only unchanged sessions, and no
/// session of the project may be running a turn (`port_session_busy`),
/// checked before anything is packed.
async fn check_move_allowed(
    source: &BackendFacade,
    project_id: &ProjectId,
) -> Result<(), PortStop> {
    if !source.workspace().supports_project_port_move() {
        return Err(PortStop::failed(
            "project_port_move_unavailable",
            "the source runtime cannot finish a project move; update it or copy instead",
        ));
    }
    let busy: Vec<String> = source_project_sessions(source, project_id)
        .await?
        .into_iter()
        .filter(session_busy)
        .map(|session| session.title)
        .collect();
    if busy.is_empty() {
        Ok(())
    } else {
        Err(PortStop::failed(PORT_SESSION_BUSY, busy.join(", ")))
    }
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
    mut request: PortRequest,
    control: &PortControl,
) -> Result<(PortJournal, PortPreview), PortStop> {
    if request.mode == PortMode::Move {
        // A move hands every session over, so none is left active behind
        // a hidden project.
        request.include_sessions = true;
        check_move_allowed(source, &request.project_id).await?;
    }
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
        session_end_sequences: BTreeMap::new(),
        session_titles: BTreeMap::new(),
        move_outcomes: BTreeMap::new(),
        sessions_not_moved: BTreeSet::new(),
        source_marked_moved: false,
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
                    if let Ok(mut progress) = progress.lock() {
                        progress.bytes_done = done_in_other_parts + done;
                    }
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

fn set_phase(progress: &Mutex<PortProgress>, phase: PortPhase) {
    if let Ok(mut progress) = progress.lock() {
        progress.phase = Some(phase);
    }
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
        if let Ok(mut progress) = progress.lock() {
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
        journal.phase = match journal.request.mode {
            PortMode::Move => PortPhase::Finalizing,
            PortMode::Copy => PortPhase::Completed,
        };
        save_journal(&staging, &mut journal)?;
    }

    if journal.phase == PortPhase::Finalizing {
        set_phase(progress, PortPhase::Finalizing);
        finalize_move(source, &staging, &mut journal, control).await?;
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
        moved: (journal.request.mode == PortMode::Move)
            .then(|| MoveSummary::from_journal(&journal)),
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
    if let Ok(mut progress) = progress.lock() {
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
                for session in &bundle.sessions {
                    journal
                        .session_titles
                        .insert(session.source_session_id.clone(), session.title.clone());
                    if let Some(end) = session.timeline_end_sequence {
                        journal
                            .session_end_sequences
                            .insert(session.source_session_id.clone(), end);
                    }
                }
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
        if let Ok(mut progress) = progress.lock() {
            progress.sessions_done += batch.len();
        }
    }
    Ok(())
}

/// Move mode's last step. Archives every imported source session whose
/// timeline still ends where its export recorded, one at a time with the
/// outcome journaled as soon as the source answers, then marks the source
/// project as moved, but only when nothing is left active there: no session
/// changed, none failed to import, and none was created after the session
/// step. Nothing is archived when the restored files did not verify. Running
/// this again after a crash only sends what has no recorded outcome yet; the
/// source answers `already_archived` for a session it archived before the
/// crash, and setting the marker again keeps the first move time.
pub(crate) async fn finalize_move(
    source: &BackendFacade,
    staging: &ImportStaging,
    journal: &mut PortJournal,
    control: &PortControl,
) -> Result<(), PortStop> {
    let verified = journal
        .restored
        .as_ref()
        .is_some_and(|layout| layout.verified);
    if !verified {
        return Ok(());
    }
    let pending: Vec<(VibexSessionId, Option<i64>)> = journal
        .sessions_imported
        .iter()
        .filter(|id| !journal.move_outcomes.contains_key(*id))
        .map(|id| (id.clone(), journal.session_end_sequences.get(id).copied()))
        .collect();
    for (session_id, end) in pending {
        control.check()?;
        let Some(expected_end_sequence) = end else {
            // Exported by a runtime that did not report where the timeline
            // ended: there is nothing to compare against, so it stays active.
            journal.sessions_not_moved.insert(session_id);
            continue;
        };
        let outcome = source
            .agent()
            .archive_session_if_timeline_unchanged(
                MutationRequest::new(ProjectPortArchiveSessionRequest {
                    session_id: session_id.clone(),
                    expected_end_sequence,
                })
                .with_idempotency_key(format!(
                    "project-port-archive:{}:{}",
                    journal.import_id,
                    session_id.as_str()
                )),
            )
            .await?;
        if outcome.is_final() {
            journal.move_outcomes.insert(session_id, outcome);
            save_journal(staging, journal)?;
        }
    }
    // Active source sessions this port has no copy of stay where they are.
    let handled: BTreeSet<&VibexSessionId> = journal
        .sessions_imported
        .iter()
        .chain(journal.move_outcomes.keys())
        .collect();
    let left_behind: Vec<VibexSessionId> = source_sessions(source, &journal.request.project_id)
        .await?
        .into_iter()
        .filter(|id| !handled.contains(id))
        .collect();
    journal.sessions_not_moved.extend(left_behind);
    journal
        .sessions_not_moved
        .extend(journal.sessions_failed.iter().cloned());
    save_journal(staging, journal)?;

    let everything_moved = journal.sessions_not_moved.is_empty()
        && journal.move_outcomes.values().all(|outcome| {
            outcome.is_archived() || *outcome == ProjectPortArchiveOutcome::NotFound
        })
        && journal
            .sessions_imported
            .iter()
            .all(|id| journal.move_outcomes.contains_key(id));
    if everything_moved && !journal.source_marked_moved {
        control.check()?;
        let label = if journal.request.target_label.trim().is_empty() {
            "another machine".to_string()
        } else {
            journal.request.target_label.clone()
        };
        source
            .workspace()
            .project_port_set_moved(
                MutationRequest::new(ProjectPortSetMovedRequest {
                    project_id: journal.request.project_id.clone(),
                    moved_to: Some(label),
                })
                .with_idempotency_key(format!("project-port-moved:{}", journal.import_id)),
            )
            .await?;
        journal.source_marked_moved = true;
        save_journal(staging, journal)?;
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
