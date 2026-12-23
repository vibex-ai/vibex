//! Project Port: engine round trips over fake backends (pause/resume, chunk
//! retries, sessions, hostile sources), move mode (busy refusal, archive
//! outcomes, idempotent finalisation), the target conflict matrix, and the
//! dialog's preview, progress and move summary views.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use gpui::TestAppContext;
use gpui_component::Root;
use vibex_backend::{
    BackendCapabilitySnapshot, BackendError, BackendEventSubscription, BackendFuture,
    BackendResult, DisconnectedBackend, MutationRequest, WorkspaceBackend, WorkspaceSummary,
};
use vibex_core::project_port::{
    PROJECT_PORT_MANIFEST_PART_ID, ProjectPortArchiveOutcome, ProjectPortArchiveSessionRequest,
    ProjectPortChunk, ProjectPortChunkRequest, ProjectPortExportStartRequest,
    ProjectPortExportState, ProjectPortPartInfo, ProjectPortSetMovedRequest,
    ProjectPortTransferStatus,
};
use vibex_core::workspace_snapshot::{SnapshotRootKind, WORKSPACE_SNAPSHOT_CHUNK_BYTES};
use vibex_core::*;
use vibex_workspace_snapshot::{PackOptions, SnapshotExports, TransferOwner};

use super::engine::*;
use super::*;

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
    assert!(output.status.success(), "git {args:?}");
}

/// A repo with two branches, a stash, a modified file and 16 KiB of
/// incompressible untracked bytes, so parts span many 1 KiB chunks.
fn source_repo(base: &Path) -> PathBuf {
    let repo = base.join("src-machine").join("app");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("src/lib.rs"), b"pub fn one() -> u32 { 1 }\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "initial"]);
    git(&repo, &["branch", "feature"]);
    std::fs::write(repo.join("src/lib.rs"), b"pub fn one() -> u32 { 9 }\n").unwrap();
    git(&repo, &["stash", "push", "-q", "-m", "kept"]);
    std::fs::write(repo.join("src/lib.rs"), b"pub fn one() -> u32 { 2 }\n").unwrap();
    let mut state = 0x2545_f491_u32;
    let noise: Vec<u8> = (0..16 * 1024)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state.to_le_bytes()[0]
        })
        .collect();
    std::fs::write(repo.join("noise.bin"), noise).unwrap();
    repo
}

fn session(id: &str, project_id: &ProjectId, terminal: bool) -> AgentSession {
    AgentSession {
        id: VibexSessionId::parse(id).unwrap(),
        title: id.to_string(),
        project_id: project_id.clone(),
        workspace_id: WorkspaceId::new(),
        workspace_root: "/src/app".into(),
        workspace_mode: WorkspaceMode::CurrentCheckout,
        agent_id: AgentId::parse("codex").unwrap(),
        state: AgentSessionState::Idle,
        safety: AgentSessionSafety::workspace_write_ask_on_risk(),
        created_at_ms: 1,
        updated_at_ms: 1,
        last_message_at_ms: 1,
        archived_at_ms: None,
        deleted_at_ms: None,
        tools: Default::default(),
        transport: if terminal {
            SessionTransport::Terminal
        } else {
            SessionTransport::Acp
        },
        terminal: None,
    }
}

fn exported(session: &AgentSession) -> ExportedCloneSession {
    ExportedCloneSession {
        source_session_id: session.id.clone(),
        title: session.title.clone(),
        agent_id: session.agent_id.clone(),
        safety: session.safety.clone(),
        tools: Default::default(),
        created_at_ms: 1,
        updated_at_ms: 1,
        last_message_at_ms: 1,
        archived_at_ms: None,
        runtime_selection: None,
        provider_hint: None,
        timeline_items: Vec::new(),
        native_artifact: None,
        native_artifact_omitted: false,
        source_workspace_root: Some(session.workspace_root.clone()),
        timeline_end_sequence: None,
    }
}

macro_rules! offline_methods {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $result:ty;)*) => {$ (
        fn $name(&self, $($arg: $ty),*) -> BackendFuture<'_, $result> {
            Box::pin(async { Err(BackendError::offline("test_offline", "Not used by this fixture")) })
        }
    )*};
}

macro_rules! offline_agent {
    () => {
        fn subscribe(&self) -> BackendResult<Box<dyn BackendEventSubscription>> {
            Err(BackendError::offline("test_offline", "No event stream"))
        }
        offline_methods! {
            open_session(_id: VibexSessionId) -> AgentSession;
            fetch_timeline(_request: FetchTimelineRequest) -> TimelinePage;
            runtime_selection(_id: VibexSessionId) -> AgentSessionRuntimeSelectionState;
            create_session(_request: MutationRequest<CreateAgentSessionRequest>) -> AgentSession;
            send_message(_request: MutationRequest<SendAgentMessageRequest>) -> Vec<TimelineItem>;
            continue_turn(_request: MutationRequest<ContinueAgentTurnRequest>) -> Vec<TimelineItem>;
            interrupt(_request: MutationRequest<VibexSessionId>) -> bool;
            resolve_permission(_request: MutationRequest<ResolvePermissionRequest>) -> TimelineItem;
            resolve_elicitation(_request: MutationRequest<ResolveElicitationRequest>) -> TimelineItem;
            replace_user_message(_request: MutationRequest<ReplaceUserMessagePayload>) -> Vec<TimelineItem>;
            rename_session(_request: MutationRequest<RenameAgentSessionRequest>) -> AgentSession;
            archive_session(_request: MutationRequest<VibexSessionId>) -> ();
            unarchive_session(_request: MutationRequest<VibexSessionId>) -> AgentSession;
            delete_session(_request: MutationRequest<VibexSessionId>) -> ();
            list_runtime_options() -> SessionRuntimeOptionCatalog;
            probe_agent_runtime_options(_request: MutationRequest<AgentRuntimeOptionProbeRequest>) -> AgentRuntimeOptionProbeResult;
            ensure_default_agent_auth_context(_request: MutationRequest<AgentId>) -> AgentAuthContext;
            refresh_agent_auth_methods(_request: MutationRequest<AgentId>) -> AgentAuthCatalog;
            set_desired_runtime(_request: MutationRequest<SetDesiredAgentSessionRuntimeRequest>) -> AgentSessionRuntimeSelectionState;
            cancel_runtime_switch(_request: MutationRequest<CancelAgentSessionRuntimeSwitchRequest>) -> AgentSessionRuntimeSelectionState;
        }
    };
}

macro_rules! offline_workspace {
    () => {
        offline_methods! {
            list_workspaces() -> Vec<WorkspaceSummary>;
            get_workspace(_id: WorkspaceId) -> WorkspaceSummary;
            delete_workspace(_request: MutationRequest<WorkspaceId>) -> ();
            delete_project(_request: MutationRequest<ProjectId>) -> ();
        }
    };
}

/// A paired runtime that packs a real repository with the real exporter,
/// or serves a crafted manifest.
struct FakeSource {
    exports: SnapshotExports,
    root: PathBuf,
    /// The path the source runtime registered the project under. It names
    /// the same directory as `root` but is spelled differently where the
    /// platform allows (a symlink), as `/var` vs `/private/var` on macOS or
    /// an 8.3 short name on Windows do.
    registered_root: PathBuf,
    project_id: ProjectId,
    sessions: Vec<AgentSession>,
    crafted_manifest: Option<Vec<u8>>,
    chunk_reads: AtomicUsize,
    /// Pause the given control once this many part chunks were served.
    pause_after: Mutex<Option<(usize, Arc<PortControl>)>>,
    /// Lie about the next part chunk's hash once.
    corrupt_once: AtomicBool,
    /// Packing exports started.
    export_starts: AtomicUsize,
    /// The source advertises `project_port.move.v1`.
    move_supported: AtomicBool,
    /// Sessions running a turn on the source.
    busy: Mutex<BTreeSet<VibexSessionId>>,
    /// Each session's current timeline end on the source (default 5).
    ends: Mutex<BTreeMap<VibexSessionId, i64>>,
    /// Sessions that gain a timeline item right after they are exported.
    append_after_export: Mutex<BTreeSet<VibexSessionId>>,
    /// Sessions archived on the source.
    archived: Mutex<BTreeSet<VibexSessionId>>,
    archive_calls: Mutex<Vec<ProjectPortArchiveSessionRequest>>,
    /// Archive the next session, then lose the answer (the receiver crashes
    /// before it journals the outcome).
    lose_archive_answer_once: AtomicBool,
    moved_requests: Mutex<Vec<ProjectPortSetMovedRequest>>,
}

impl FakeSource {
    fn end_of(&self, id: &VibexSessionId) -> i64 {
        self.ends.lock().unwrap().get(id).copied().unwrap_or(5)
    }
}

fn owner() -> TransferOwner {
    TransferOwner {
        device_id: "desktop".to_string(),
        grant_revision: 1,
    }
}

fn crafted_status(bytes: &[u8]) -> ProjectPortTransferStatus {
    ProjectPortTransferStatus {
        transfer_id: "6f1c1f5e-2b0a-4c3e-9a7d-0f6f1f0b8e21".to_string(),
        state: ProjectPortExportState::Ready,
        snapshot_id: None,
        manifest_part: Some(ProjectPortPartInfo {
            part_id: PROJECT_PORT_MANIFEST_PART_ID.to_string(),
            sha256: sha256_hex(bytes),
            size: bytes.len() as u64,
            chunk_bytes: WORKSPACE_SNAPSHOT_CHUNK_BYTES,
            chunk_count: (bytes.len() as u64).div_ceil(WORKSPACE_SNAPSHOT_CHUNK_BYTES),
        }),
        error: None,
        expires_at_ms: i64::MAX,
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn to_backend(error: VibexError) -> BackendError {
    BackendError::failed(error.code, error.message)
}

impl WorkspaceBackend for FakeSource {
    offline_workspace!();

    fn open_workspace(
        &self,
        _request: MutationRequest<OpenWorkspaceRequest>,
    ) -> BackendFuture<'_, WorkspaceSummary> {
        Box::pin(async { Err(BackendError::offline("test_offline", "source")) })
    }

    fn supports_project_port(&self) -> bool {
        true
    }

    fn project_port_export_start(
        &self,
        request: MutationRequest<ProjectPortExportStartRequest>,
    ) -> BackendFuture<'_, ProjectPortTransferStatus> {
        assert!(request.idempotency_key.is_some());
        assert_eq!(request.payload.project_id, self.project_id);
        self.export_starts.fetch_add(1, Ordering::SeqCst);
        let result = match &self.crafted_manifest {
            Some(bytes) => Ok(crafted_status(bytes)),
            None => {
                let mut options = PackOptions::new(self.exports.staging_root());
                options.limits.chunk_bytes = 1024;
                // What the remote runtime passes: its registered roots.
                options.root_aliases = vec![self.registered_root.clone(), self.root.clone()];
                self.exports
                    .start(owner(), self.root.clone(), options)
                    .map_err(to_backend)
            }
        };
        Box::pin(async move { result })
    }

    fn project_port_export_status(
        &self,
        transfer_id: String,
    ) -> BackendFuture<'_, ProjectPortTransferStatus> {
        let result = match &self.crafted_manifest {
            Some(bytes) => Ok(crafted_status(bytes)),
            None => self
                .exports
                .status(&owner(), &transfer_id)
                .map_err(to_backend),
        };
        Box::pin(async move { result })
    }

    fn project_port_download_chunk(
        &self,
        request: ProjectPortChunkRequest,
    ) -> BackendFuture<'_, ProjectPortChunk> {
        let result = match &self.crafted_manifest {
            Some(bytes) => Ok(ProjectPortChunk {
                transfer_id: request.transfer_id,
                part_id: request.part_id,
                chunk_index: request.chunk_index,
                chunk_count: 1,
                sha256: sha256_hex(bytes),
                data_base64: base64::Engine::encode(
                    &base64::engine::general_purpose::STANDARD,
                    bytes,
                ),
            }),
            None => self
                .exports
                .read_chunk(
                    &owner(),
                    &request.transfer_id,
                    &request.part_id,
                    request.chunk_index,
                )
                .map(|mut chunk| {
                    if request.part_id != PROJECT_PORT_MANIFEST_PART_ID {
                        let served = self.chunk_reads.fetch_add(1, Ordering::SeqCst) + 1;
                        if let Some((after, control)) = self.pause_after.lock().unwrap().as_ref()
                            && served >= *after
                        {
                            control.pause();
                        }
                        if self.corrupt_once.swap(false, Ordering::SeqCst) {
                            chunk.sha256 = "0".repeat(64);
                        }
                    }
                    chunk
                })
                .map_err(to_backend),
        };
        Box::pin(async move { result })
    }

    fn project_port_release(&self, request: MutationRequest<String>) -> BackendFuture<'_, bool> {
        let result = self
            .exports
            .release(&owner(), &request.payload)
            .map_err(to_backend);
        Box::pin(async move { result })
    }

    fn supports_project_port_move(&self) -> bool {
        self.move_supported.load(Ordering::SeqCst)
    }

    fn project_port_set_moved(
        &self,
        request: MutationRequest<ProjectPortSetMovedRequest>,
    ) -> BackendFuture<'_, ProjectRecord> {
        assert!(request.idempotency_key.is_some());
        assert_eq!(request.payload.project_id, self.project_id);
        let moved = request
            .payload
            .moved_to
            .clone()
            .map(|target_label| ProjectMovedMarker {
                target_label,
                moved_at_ms: 1,
            });
        self.moved_requests.lock().unwrap().push(request.payload);
        let project = ProjectRecord {
            id: self.project_id.clone(),
            name: "app".to_string(),
            root_path: self.registered_root.to_string_lossy().into_owned(),
            created_at_ms: 1,
            updated_at_ms: 1,
            moved,
        };
        Box::pin(async move { Ok(project) })
    }
}

impl vibex_backend::AgentBackend for FakeSource {
    offline_agent!();

    /// Like the runtime: archived sessions are left out, a running turn
    /// shows in the state.
    fn list_sessions(&self, _include_archived: bool) -> BackendFuture<'_, Vec<AgentSession>> {
        let busy = self.busy.lock().unwrap().clone();
        let archived = self.archived.lock().unwrap().clone();
        let sessions = self
            .sessions
            .iter()
            .filter(|session| !archived.contains(&session.id))
            .cloned()
            .map(|mut session| {
                if busy.contains(&session.id) {
                    session.state = AgentSessionState::Running;
                }
                session
            })
            .collect();
        Box::pin(async move { Ok(sessions) })
    }

    /// The runtime's compare-and-set archive (`archive_for_port`).
    fn archive_session_if_timeline_unchanged(
        &self,
        request: MutationRequest<ProjectPortArchiveSessionRequest>,
    ) -> BackendFuture<'_, ProjectPortArchiveOutcome> {
        assert!(request.idempotency_key.is_some());
        let payload = request.payload;
        self.archive_calls.lock().unwrap().push(payload.clone());
        let id = payload.session_id.clone();
        let outcome = if !self.sessions.iter().any(|session| session.id == id) {
            ProjectPortArchiveOutcome::NotFound
        } else if self.archived.lock().unwrap().contains(&id) {
            ProjectPortArchiveOutcome::AlreadyArchived
        } else if self.end_of(&id) != payload.expected_end_sequence {
            ProjectPortArchiveOutcome::SourceChanged
        } else if self.busy.lock().unwrap().contains(&id) {
            ProjectPortArchiveOutcome::Busy
        } else {
            self.archived.lock().unwrap().insert(id);
            ProjectPortArchiveOutcome::Archived
        };
        let lost = outcome == ProjectPortArchiveOutcome::Archived
            && self.lose_archive_answer_once.swap(false, Ordering::SeqCst);
        Box::pin(async move {
            if lost {
                Err(BackendError::offline("test_offline", "the answer was lost"))
            } else {
                Ok(outcome)
            }
        })
    }

    fn export_session_clone_bundle(
        &self,
        request: SessionCloneExportRequest,
    ) -> BackendFuture<'_, SessionCloneBundle> {
        assert!(request.session_ids.len() <= 3, "remote batches stay small");
        // Where each timeline ends is read before its items, as the runtime
        // does; a session in `append_after_export` gains an item afterwards.
        let sessions = self
            .sessions
            .iter()
            .filter(|session| request.session_ids.contains(&session.id))
            .map(|session| ExportedCloneSession {
                timeline_end_sequence: Some(self.end_of(&session.id)),
                ..exported(session)
            })
            .collect();
        for id in &request.session_ids {
            if self.append_after_export.lock().unwrap().contains(id) {
                let end = self.end_of(id);
                self.ends.lock().unwrap().insert(id.clone(), end + 1);
            }
        }
        let project_id = self.project_id.clone();
        Box::pin(async move {
            Ok(SessionCloneBundle {
                source_project_id: project_id,
                source_workspace_root: "/src/app".to_string(),
                sessions,
            })
        })
    }
}

/// The local runtime: registers the workspace and records session imports.
#[derive(Default)]
struct FakeTarget {
    opened: Mutex<Vec<OpenWorkspaceRequest>>,
    imports: Mutex<Vec<SessionCloneImportRequest>>,
    /// Refuse the next workspace registration.
    fail_open_once: AtomicBool,
}

fn summary(root: &str) -> WorkspaceSummary {
    let project_id = ProjectId::new();
    WorkspaceSummary {
        project: ProjectRecord {
            id: project_id.clone(),
            name: "app".to_string(),
            root_path: root.to_string(),
            created_at_ms: 1,
            updated_at_ms: 1,
            moved: None,
        },
        workspace: WorkspaceRecord {
            id: WorkspaceId::new(),
            project_id,
            root_path: root.to_string(),
            mode: WorkspaceMode::CurrentCheckout,
            created_at_ms: 1,
            updated_at_ms: 1,
        },
        git_branch: None,
    }
}

impl WorkspaceBackend for FakeTarget {
    offline_workspace!();

    fn open_workspace(
        &self,
        request: MutationRequest<OpenWorkspaceRequest>,
    ) -> BackendFuture<'_, WorkspaceSummary> {
        if self.fail_open_once.swap(false, Ordering::SeqCst) {
            return Box::pin(async { Err(BackendError::offline("test_offline", "target")) });
        }
        let root = request.payload.root_path.clone();
        self.opened.lock().unwrap().push(request.payload);
        Box::pin(async move { Ok(summary(&root)) })
    }
}

impl vibex_backend::AgentBackend for FakeTarget {
    offline_agent!();

    offline_methods! {
        list_sessions(_archived: bool) -> Vec<AgentSession>;
    }

    fn import_session_clone_bundle(
        &self,
        request: MutationRequest<SessionCloneImportRequest>,
    ) -> BackendFuture<'_, SessionCloneImportResult> {
        let payload = request.payload;
        let result = SessionCloneImportResult {
            target_project_id: ProjectId::new(),
            target_workspace_id: WorkspaceId::new(),
            target_workspace_root: payload.target_workspace_root.clone(),
            imported_sessions: Vec::new(),
        };
        self.imports.lock().unwrap().push(payload);
        Box::pin(async move { Ok(result) })
    }
}

fn facade<T>(backend: Arc<T>) -> BackendFacade
where
    T: WorkspaceBackend + vibex_backend::AgentBackend + 'static,
{
    let offline = Arc::new(DisconnectedBackend);
    BackendFacade::new(
        BackendCapabilitySnapshot::desktop_native_v1(),
        backend.clone(),
        backend,
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline,
    )
}

struct Fixture {
    temp: tempfile::TempDir,
    source: Arc<FakeSource>,
    target_backend: Arc<FakeTarget>,
    target: PortTarget,
    request: PortRequest,
}

/// A second spelling of `root`: through a directory symlink when the
/// platform lets this process create one, else `root` itself (whose temp
/// directory is already a symlinked or short-name path on macOS and Windows
/// CI).
fn registered_alias(base: &Path, root: &Path) -> PathBuf {
    let link = base.join("linked-machine");
    let target = root.parent().expect("the repo has a parent");
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(target, &link).is_ok();
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_dir(target, &link).is_ok();
    if linked {
        link.join(root.file_name().expect("the repo has a name"))
    } else {
        root.to_path_buf()
    }
}

fn fixture(crafted_manifest: Option<Vec<u8>>) -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let root = source_repo(temp.path());
    let registered_root = registered_alias(temp.path(), &root);
    let project_id = ProjectId::new();
    let source = Arc::new(FakeSource {
        exports: SnapshotExports::new(temp.path().join("source-home").join("snapshot-staging")),
        root,
        registered_root,
        project_id: project_id.clone(),
        sessions: vec![
            session("session_port_a", &project_id, false),
            session("session_port_b", &project_id, false),
            // Terminal sessions never port; another project's never belong.
            session("session_port_terminal", &project_id, true),
            session("session_port_other", &ProjectId::new(), false),
        ],
        crafted_manifest,
        chunk_reads: AtomicUsize::new(0),
        pause_after: Mutex::new(None),
        corrupt_once: AtomicBool::new(false),
        export_starts: AtomicUsize::new(0),
        move_supported: AtomicBool::new(true),
        busy: Mutex::default(),
        ends: Mutex::default(),
        append_after_export: Mutex::default(),
        archived: Mutex::default(),
        archive_calls: Mutex::default(),
        lose_archive_answer_once: AtomicBool::new(false),
        moved_requests: Mutex::default(),
    });
    let target_backend = Arc::new(FakeTarget::default());
    let target = PortTarget {
        backend: facade(target_backend.clone()),
        staging_root: staging_root(&temp.path().join("local-home")),
    };
    let request = PortRequest {
        source_runtime_id: "remote-1".to_string(),
        source_label: "Build box".to_string(),
        project_id,
        project_name: "app".to_string(),
        selection: Default::default(),
        include_sessions: true,
        mode: PortMode::Copy,
        target_label: "Laptop".to_string(),
    };
    Fixture {
        temp,
        source,
        target_backend,
        target,
        request,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_is_pulled_paused_resumed_and_its_sessions_imported() {
    let fixture = fixture(None);
    let source = facade(fixture.source.clone());
    let control = PortControl::default();
    let (mut journal, preview) =
        prepare(&source, &fixture.target, fixture.request.clone(), &control)
            .await
            .unwrap();
    assert_eq!(preview.branches.len(), 2, "{:?}", preview.branches);
    assert_eq!(preview.stash_count, 1);
    assert_eq!(preview.session_count, 2);
    assert!(preview.file_count >= 2);
    assert!(preview.download_bytes > 16 * 1024);
    // Only the manifest came over for the preview.
    assert_eq!(fixture.source.chunk_reads.load(Ordering::SeqCst), 0);

    let primary = fixture.temp.path().join("dest").join("app");
    confirm_target(&fixture.target, &mut journal, &primary).unwrap();
    assert_eq!(list_journals(&fixture.target.staging_root).len(), 1);

    // First run: pause after a few chunks, with one corrupt chunk retried.
    let control = Arc::new(PortControl::default());
    *fixture.source.pause_after.lock().unwrap() = Some((5, control.clone()));
    fixture.source.corrupt_once.store(true, Ordering::SeqCst);
    let progress = Mutex::new(PortProgress::default());
    let stopped = run(
        &source,
        &fixture.target,
        &journal.import_id,
        &control,
        &progress,
    )
    .await;
    assert_eq!(stopped.unwrap_err(), PortStop::Paused);
    let served_before_resume = fixture.source.chunk_reads.load(Ordering::SeqCst);
    assert!(progress.lock().unwrap().bytes_done > 0);
    assert!(
        !primary.exists(),
        "nothing is restored before every part is verified"
    );

    // Resume: only the missing chunks are fetched.
    *fixture.source.pause_after.lock().unwrap() = None;
    let control = PortControl::default();
    let progress = Mutex::new(PortProgress::default());
    let outcome = run(
        &source,
        &fixture.target,
        &journal.import_id,
        &control,
        &progress,
    )
    .await
    .unwrap();
    assert!(
        fixture.source.chunk_reads.load(Ordering::SeqCst) > served_before_resume,
        "the resumed run fetched the rest"
    );

    assert!(
        outcome.layout.verified,
        "{:?}",
        outcome.layout.verify_failures
    );
    assert_eq!(outcome.sessions_imported, 2);
    assert_eq!(outcome.sessions_failed, 0);
    assert_eq!(
        std::fs::read(primary.join("src/lib.rs")).unwrap(),
        b"pub fn one() -> u32 { 2 }\n"
    );
    assert_eq!(
        std::fs::read(primary.join("noise.bin")).unwrap(),
        std::fs::read(fixture.source.root.join("noise.bin")).unwrap()
    );

    // The workspace was registered and the sessions imported into it with
    // the source root mapped onto the restored one.
    let opened = fixture.target_backend.opened.lock().unwrap().clone();
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].mode, Some(WorkspaceMode::CurrentCheckout));
    let imports = fixture.target_backend.imports.lock().unwrap().clone();
    let imported: Vec<_> = imports
        .iter()
        .flat_map(|request| &request.sessions)
        .map(|entry| entry.session.source_session_id.as_str().to_string())
        .collect();
    assert_eq!(imported, ["session_port_a", "session_port_b"]);
    // Every spelling of the source root maps onto the target as chosen:
    // the one git reports (canonical) and the ones the source registered
    // (a symlink, `/var` on macOS, an 8.3 name on Windows), because
    // sessions name their root by the registered path.
    let root_map = imports[0].root_map.as_ref().expect("a root map");
    let maps_to_primary = |source: &Path| {
        let source = source.to_string_lossy();
        root_map
            .pairs
            .iter()
            .any(|pair| pair.source == source && Path::new(&pair.target) == primary)
    };
    assert!(
        maps_to_primary(&fixture.source.registered_root),
        "{root_map:?}"
    );
    assert!(maps_to_primary(&fixture.source.root), "{root_map:?}");
    assert!(
        root_map
            .pairs
            .iter()
            .all(|pair| Path::new(&pair.target) == primary),
        "a single-root project maps everything onto its one target: {root_map:?}"
    );

    // The source transfer was released and local staging removed.
    assert!(list_journals(&fixture.target.staging_root).is_empty());
    let exports = fixture.source.exports.staging_root().join("exports");
    assert!(
        std::fs::read_dir(&exports)
            .map(|mut entries| entries.next().is_none())
            .unwrap_or(true)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hostile_manifest_is_refused_before_anything_is_downloaded() {
    let base = fixture(None);
    let mut manifest: vibex_core::workspace_snapshot::WorkspaceSnapshotManifest = {
        let source = facade(base.source.clone());
        let control = PortControl::default();
        let (journal, _) = prepare(&source, &base.target, base.request.clone(), &control)
            .await
            .unwrap();
        let manifest = stored_manifest(&base.target, &journal.import_id)
            .unwrap()
            .unwrap();
        discard(&source, &base.target, &journal).await.unwrap();
        manifest
    };
    // Write into the repository's own .git through an overlay entry.
    manifest.files[0].entries[0].rel_path = ".git/hooks/post-checkout".to_string();
    let crafted = serde_json::to_vec(&manifest).unwrap();

    let fixture = fixture(Some(crafted));
    let source = facade(fixture.source.clone());
    let control = PortControl::default();
    let stop = prepare(&source, &fixture.target, fixture.request.clone(), &control)
        .await
        .unwrap_err();
    assert_eq!(stop.code(), "snapshot_path_invalid");
    assert_eq!(fixture.source.chunk_reads.load(Ordering::SeqCst), 0);
    assert!(list_journals(&fixture.target.staging_root).is_empty());
}

fn export_dirs(fixture: &Fixture) -> Vec<String> {
    std::fs::read_dir(fixture.source.exports.staging_root().join("exports"))
        .map(|entries| {
            entries
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// Prepares a port and confirms its target, ready to run.
async fn confirmed(fixture: &Fixture, source: &BackendFacade) -> (PortJournal, PathBuf) {
    let control = PortControl::default();
    let (mut journal, _) = prepare(source, &fixture.target, fixture.request.clone(), &control)
        .await
        .unwrap();
    let primary = fixture.temp.path().join("dest").join("app");
    confirm_target(&fixture.target, &mut journal, &primary).unwrap();
    (journal, primary)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_renewed_import_releases_the_transfer_the_run_started() {
    let fixture = fixture(None);
    let source = facade(fixture.source.clone());
    let (journal, _) = confirmed(&fixture, &source).await;
    let first = journal.transfer_id.clone().unwrap();

    // The source forgot the export (it expired); the run starts a new one.
    assert!(fixture.source.exports.release(&owner(), &first).unwrap());
    let control = Arc::new(PortControl::default());
    *fixture.source.pause_after.lock().unwrap() = Some((2, control.clone()));
    let progress = Mutex::new(PortProgress::default());
    let stopped = run(
        &source,
        &fixture.target,
        &journal.import_id,
        &control,
        &progress,
    )
    .await;
    assert_eq!(stopped.unwrap_err(), PortStop::Paused);
    let renewed = load_journal(&fixture.target, &journal.import_id)
        .unwrap()
        .transfer_id
        .unwrap();
    assert_ne!(renewed, first);
    assert_eq!(export_dirs(&fixture), std::slice::from_ref(&renewed));

    // Cancelling with the copy taken before the run still releases it.
    discard(&source, &fixture.target, &journal).await.unwrap();
    assert!(
        export_dirs(&fixture).is_empty(),
        "{:?}",
        export_dirs(&fixture)
    );
    assert_eq!(
        fixture
            .source
            .exports
            .status(&owner(), &renewed)
            .unwrap_err()
            .code,
        "snapshot_transfer_expired"
    );
    assert!(list_journals(&fixture.target.staging_root).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_import_restoring_in_the_background_cannot_be_resumed_or_discarded() {
    let fixture = fixture(None);
    let source = facade(fixture.source.clone());
    let (journal, primary) = confirmed(&fixture, &source).await;

    // A restore of this import still runs for a dialog that was closed.
    let in_flight = ImportClaim::try_claim(&journal.import_id).unwrap();
    assert!(import_busy(&journal.import_id));
    assert!(ImportClaim::try_claim(&journal.import_id).is_none());
    let control = PortControl::default();
    let progress = Mutex::new(PortProgress::default());
    let stop = run(
        &source,
        &fixture.target,
        &journal.import_id,
        &control,
        &progress,
    )
    .await
    .unwrap_err();
    assert_eq!(stop.code(), IMPORT_BUSY_CODE);
    assert!(!primary.exists(), "the second restore never started");
    assert_eq!(
        discard(&source, &fixture.target, &journal)
            .await
            .unwrap_err()
            .code(),
        IMPORT_BUSY_CODE
    );
    assert_eq!(
        discard_local(&fixture.target, &journal.import_id)
            .unwrap_err()
            .code(),
        IMPORT_BUSY_CODE
    );
    assert_eq!(list_journals(&fixture.target.staging_root).len(), 1);
    assert_eq!(export_dirs(&fixture).len(), 1);

    // Once it finished, the import resumes.
    drop(in_flight);
    assert!(!import_busy(&journal.import_id));
    let outcome = run(
        &source,
        &fixture.target,
        &journal.import_id,
        &control,
        &progress,
    )
    .await
    .unwrap();
    assert!(outcome.layout.verified);
    assert!(!import_busy(&journal.import_id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_restore_is_journaled_before_the_workspace_is_registered() {
    let fixture = fixture(None);
    let source = facade(fixture.source.clone());
    let (journal, primary) = confirmed(&fixture, &source).await;

    // The restore finishes but its run stops before registering the
    // workspace, as when the dialog's task is dropped mid-restore.
    fixture
        .target_backend
        .fail_open_once
        .store(true, Ordering::SeqCst);
    let control = PortControl::default();
    let progress = Mutex::new(PortProgress::default());
    let stop = run(
        &source,
        &fixture.target,
        &journal.import_id,
        &control,
        &progress,
    )
    .await
    .unwrap_err();
    assert_eq!(stop.code(), "test_offline");
    assert!(primary.join("noise.bin").exists());
    let stored = load_journal(&fixture.target, &journal.import_id).unwrap();
    assert_eq!(stored.phase, PortPhase::Restoring);
    let layout = stored.restored.expect("the restore recorded its layout");
    assert_eq!(layout.workspace_id, None);
    assert!(!import_busy(&journal.import_id));

    // Resuming registers the restored copy instead of restoring again into
    // the now non-empty target.
    let outcome = run(
        &source,
        &fixture.target,
        &journal.import_id,
        &control,
        &progress,
    )
    .await
    .unwrap();
    assert!(outcome.layout.workspace_id.is_some());
    let opened = fixture.target_backend.opened.lock().unwrap().clone();
    assert_eq!(opened.len(), 1);
    assert_eq!(Path::new(&opened[0].root_path), primary);
    assert_eq!(outcome.sessions_imported, 2);
}

#[test]
fn target_conflicts_follow_the_matrix() {
    let temp = tempfile::tempdir().unwrap();
    let manifest = vibex_core::workspace_snapshot::WorkspaceSnapshotManifest {
        schema: vibex_core::workspace_snapshot::WORKSPACE_SNAPSHOT_SCHEMA_V1.to_string(),
        snapshot_id: "6f1c1f5e-2b0a-4c3e-9a7d-0f6f1f0b8e21".to_string(),
        created_at_ms: 1,
        source: vibex_core::workspace_snapshot::SnapshotSource {
            runtime_identity_key: None,
            project_id: None,
            path_style: PathStyle::Windows,
            roots: vec![
                vibex_core::workspace_snapshot::SnapshotRoot {
                    root_id: "primary".to_string(),
                    kind: SnapshotRootKind::Primary,
                    path: "C:\\src\\app".to_string(),
                    branch: None,
                    head: None,
                    managed_worktree_name: None,
                    aliases: Vec::new(),
                },
                vibex_core::workspace_snapshot::SnapshotRoot {
                    root_id: "wt".to_string(),
                    kind: SnapshotRootKind::ExternalWorktree,
                    path: "C:\\src\\app-feature".to_string(),
                    branch: None,
                    head: None,
                    managed_worktree_name: None,
                    aliases: Vec::new(),
                },
            ],
        },
        git: None,
        files: Vec::new(),
        parts: Vec::new(),
        exclusions: Default::default(),
        secret_findings: Vec::new(),
        limits: Default::default(),
    };
    let primary = temp.path().join("app");
    // Missing: fine. Empty: fine.
    assert!(target_conflicts(&primary, &manifest).is_empty());
    std::fs::create_dir_all(&primary).unwrap();
    assert!(target_conflicts(&primary, &manifest).is_empty());
    // Not empty.
    std::fs::write(primary.join("x"), b"x").unwrap();
    assert_eq!(
        target_conflicts(&primary, &manifest),
        [TargetConflict::NotEmpty(primary.clone())]
    );
    // A worktree's default target next to it counts too.
    let empty = temp.path().join("fresh");
    std::fs::write(temp.path().join("app-feature"), b"file").unwrap();
    assert_eq!(
        target_conflicts(&empty, &manifest),
        [TargetConflict::NotADirectory(
            temp.path().join("app-feature")
        )]
    );
    assert_eq!(
        target_conflicts(Path::new("relative/app"), &manifest),
        [TargetConflict::Invalid(PathBuf::from("relative/app"))]
    );
}

#[test]
fn the_suggested_target_keeps_the_source_folder_name() {
    let home = Path::new("/home/me");
    assert_eq!(
        suggested_target(Some(home), "C:\\Users\\me\\app\\", "App"),
        home.join("app").to_string_lossy()
    );
    assert_eq!(
        suggested_target(Some(home), "/", "App"),
        home.join("App").to_string_lossy()
    );
    assert_eq!(suggested_target(None, "/src/app", "App"), "");
}

fn sample_preview() -> PortPreview {
    PortPreview {
        roots: vec![(
            SnapshotRootKind::Primary,
            "/src/app".to_string(),
            Some("main".to_string()),
        )],
        branches: vec!["main".to_string(), "feature".to_string()],
        tag_count: 1,
        stash_count: 2,
        file_count: 42,
        file_bytes: 2048,
        deletion_count: 0,
        download_bytes: 4096,
        exclusion_count: 1,
        secret_findings: vec![vibex_core::workspace_snapshot::SecretFinding {
            root_id: "primary".to_string(),
            rel_path: ".env".to_string(),
            rule_id: "filename.dotenv".to_string(),
            line: None,
        }],
        session_count: 3,
    }
}

fn open_dialog(
    cx: &mut TestAppContext,
) -> (Entity<ProjectPortDialog>, &mut gpui::VisualTestContext) {
    cx.update(gpui_component::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let captured = slot.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let dialog = cx.new(|cx| {
            ProjectPortDialog::new(
                ProjectPortDialogInit {
                    sources: Vec::new(),
                    target: None,
                    active: None,
                    preselect: None,
                    target_label: "Laptop".to_string(),
                },
                window,
                cx,
            )
        });
        *captured.borrow_mut() = Some(dialog.clone());
        Root::new(dialog, window, cx)
    });
    let dialog = slot.borrow().clone().expect("the window built the dialog");
    (dialog, cx)
}

fn sample_journal() -> PortJournal {
    PortJournal {
        version: 1,
        import_id: "6f1c1f5e-2b0a-4c3e-9a7d-0f6f1f0b8e21".to_string(),
        created_at_ms: 1,
        updated_at_ms: 1,
        request: PortRequest {
            source_runtime_id: "remote-1".to_string(),
            source_label: "Build box".to_string(),
            project_id: ProjectId::new(),
            project_name: "app".to_string(),
            selection: Default::default(),
            include_sessions: true,
            mode: PortMode::Copy,
            target_label: "Laptop".to_string(),
        },
        phase: PortPhase::Preparing,
        transfer_id: None,
        snapshot_id: None,
        manifest_part: None,
        target_primary: None,
        restored: None,
        sessions_imported: Default::default(),
        sessions_failed: Default::default(),
        session_end_sequences: Default::default(),
        session_titles: Default::default(),
        move_outcomes: Default::default(),
        sessions_not_moved: Default::default(),
        source_marked_moved: false,
    }
}

#[gpui::test]
fn the_preview_shows_what_arrives_and_blocks_start_on_a_conflict(cx: &mut TestAppContext) {
    let (dialog, cx) = open_dialog(cx);
    cx.update(|window, cx| {
        dialog.update(cx, |dialog, cx| {
            dialog.preview = Some(sample_preview());
            dialog.journal = Some(sample_journal());
            dialog.phase = PortDialogPhase::Preview;
            dialog.conflicts.clear();
            assert!(dialog.can_start());
            cx.notify();
        });
        let _ = window.draw(cx);
    });
    for selector in [
        "project-port-preview",
        "project-port-preview-files",
        "project-port-preview-download",
        "project-port-preview-branches",
        "project-port-preview-stashes",
        "project-port-preview-sessions",
        "project-port-preview-excluded",
    ] {
        assert!(cx.debug_bounds(selector).is_some(), "{selector} is drawn");
    }

    cx.update(|window, cx| {
        dialog.update(cx, |dialog, cx| {
            dialog.conflicts = vec![TargetConflict::NotEmpty(PathBuf::from("/home/me/app"))];
            assert!(!dialog.can_start(), "a conflict blocks the import");
            cx.notify();
        });
        let _ = window.draw(cx);
    });
}

#[gpui::test]
fn the_progress_bar_fills_in_proportion_and_pauses(cx: &mut TestAppContext) {
    let (dialog, cx) = open_dialog(cx);
    cx.update(|window, cx| {
        dialog.update(cx, |dialog, cx| {
            dialog.phase = PortDialogPhase::Transferring;
            dialog.progress_view = PortProgress {
                phase: Some(PortPhase::Downloading),
                bytes_done: 25,
                bytes_total: 100,
                sessions_done: 0,
                sessions_total: 0,
            };
            cx.notify();
        });
        let _ = window.draw(cx);
    });
    let track = cx.debug_bounds("project-port-progress-track").unwrap();
    let fill = cx.debug_bounds("project-port-progress-fill").unwrap();
    let ratio = f32::from(fill.size.width) / f32::from(track.size.width);
    assert!((ratio - 0.25).abs() < 0.02, "{ratio}");
    assert!(cx.debug_bounds("project-port-status").is_some());

    cx.update(|window, cx| {
        dialog.update(cx, |dialog, cx| {
            dialog.phase = PortDialogPhase::Paused;
            dialog.progress_view.phase = Some(PortPhase::Sessions);
            dialog.progress_view.sessions_done = 1;
            dialog.progress_view.sessions_total = 4;
            assert!((dialog.progress_fraction() - 0.25).abs() < f32::EPSILON);
            cx.notify();
        });
        let _ = window.draw(cx);
    });
    assert!(cx.debug_bounds("project-port-progress-fill").is_some());
}

#[gpui::test]
fn an_older_source_hides_the_project_list(cx: &mut TestAppContext) {
    let (dialog, cx) = open_dialog(cx);
    cx.update(|window, cx| {
        dialog.update(cx, |dialog, cx| {
            dialog.connection = Some(SourceConnection {
                runtime_id: "remote-1".to_string(),
                label: "Old box".to_string(),
                backend: facade(Arc::new(FakeTarget::default())),
                _lease: None,
                supports_port: false,
                supports_move: false,
            });
            dialog.projects = vec![SourceProject {
                id: ProjectId::new(),
                name: "app".to_string(),
                root: "/src/app".to_string(),
            }];
            dialog.phase = PortDialogPhase::PickProject;
            cx.notify();
        });
        let _ = window.draw(cx);
    });
    assert!(
        cx.debug_bounds("project-port-projects").is_none(),
        "without project_port.v1 no project is offered"
    );
    cx.update(|window, cx| {
        dialog.update(cx, |dialog, cx| {
            if let Some(connection) = dialog.connection.as_mut() {
                connection.supports_port = true;
            }
            cx.notify();
        });
        let _ = window.draw(cx);
    });
    assert!(cx.debug_bounds("project-port-projects").is_some());
}

#[test]
fn completed_journals_are_not_offered_for_resume() {
    let temp = tempfile::tempdir().unwrap();
    let root = staging_root(temp.path());
    let mut journal = sample_journal();
    let dir = root.join("imports").join(&journal.import_id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("job.json"), serde_json::to_vec(&journal).unwrap()).unwrap();
    assert_eq!(list_journals(&root).len(), 1);
    journal.phase = PortPhase::Completed;
    std::fs::write(dir.join("job.json"), serde_json::to_vec(&journal).unwrap()).unwrap();
    assert!(list_journals(&root).is_empty());
    // A journal filed under another id is ignored rather than trusted.
    journal.phase = PortPhase::Downloading;
    let other = root
        .join("imports")
        .join("7f1c1f5e-2b0a-4c3e-9a7d-0f6f1f0b8e21");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(
        other.join("job.json"),
        serde_json::to_vec(&journal).unwrap(),
    )
    .unwrap();
    assert!(list_journals(&root).is_empty());
}

fn moving(fixture: &Fixture) -> PortRequest {
    PortRequest {
        mode: PortMode::Move,
        // A move always takes the sessions along.
        include_sessions: false,
        ..fixture.request.clone()
    }
}

/// Prepares, confirms a fresh target folder and runs to completion.
async fn port(
    fixture: &Fixture,
    request: PortRequest,
) -> (PortJournal, Result<PortOutcome, PortStop>) {
    let source = facade(fixture.source.clone());
    let control = PortControl::default();
    let (mut journal, _) = prepare(&source, &fixture.target, request, &control)
        .await
        .unwrap();
    let primary = fixture.temp.path().join("dest").join("app");
    confirm_target(&fixture.target, &mut journal, &primary).unwrap();
    let progress = Mutex::new(PortProgress::default());
    let outcome = run(
        &source,
        &fixture.target,
        &journal.import_id,
        &control,
        &progress,
    )
    .await;
    (journal, outcome)
}

fn id(raw: &str) -> VibexSessionId {
    VibexSessionId::parse(raw).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_refuses_a_running_session_before_anything_is_packed() {
    let fixture = fixture(None);
    fixture
        .source
        .busy
        .lock()
        .unwrap()
        .insert(id("session_port_b"));
    let source = facade(fixture.source.clone());
    let refused = prepare(
        &source,
        &fixture.target,
        moving(&fixture),
        &PortControl::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code(), PORT_SESSION_BUSY);
    // The message names the running session, for the dialog.
    assert!(
        matches!(&refused, PortStop::Failed { message, .. } if message.contains("session_port_b"))
    );
    assert_eq!(fixture.source.export_starts.load(Ordering::SeqCst), 0);
    assert!(list_journals(&fixture.target.staging_root).is_empty());

    // A copy of the same project is fine: the source keeps its sessions.
    let (_, copied) = port(&fixture, fixture.request.clone()).await;
    let copied = copied.unwrap();
    assert!(copied.moved.is_none());
    assert!(fixture.source.archive_calls.lock().unwrap().is_empty());
    assert!(fixture.source.moved_requests.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_needs_a_source_that_can_finish_it() {
    let fixture = fixture(None);
    fixture.source.move_supported.store(false, Ordering::SeqCst);
    let source = facade(fixture.source.clone());
    let refused = prepare(
        &source,
        &fixture.target,
        moving(&fixture),
        &PortControl::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code(), "project_port_move_unavailable");
    assert_eq!(fixture.source.export_starts.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_archives_unchanged_sessions_and_marks_the_source_project() {
    let fixture = fixture(None);
    fixture
        .source
        .ends
        .lock()
        .unwrap()
        .extend([(id("session_port_a"), 3), (id("session_port_b"), 9)]);
    let (_, outcome) = port(&fixture, moving(&fixture)).await;
    let outcome = outcome.unwrap();
    assert!(outcome.layout.verified);
    assert_eq!(outcome.sessions_imported, 2);

    // Each source session was archived against the end its export saw.
    let calls = fixture.source.archive_calls.lock().unwrap().clone();
    let expected: Vec<(String, i64)> = calls
        .iter()
        .map(|call| {
            (
                call.session_id.as_str().to_string(),
                call.expected_end_sequence,
            )
        })
        .collect();
    assert_eq!(
        expected,
        [
            ("session_port_a".to_string(), 3),
            ("session_port_b".to_string(), 9)
        ]
    );
    let moved = outcome.moved.expect("a move reports what it did");
    assert_eq!(moved.archived, ["session_port_a", "session_port_b"]);
    assert!(moved.changed.is_empty() && moved.not_moved.is_empty());
    assert!(moved.marked);
    assert_eq!(moved.blocked, None);
    // The source project is marked as moved here, under this machine's name.
    let marks = fixture.source.moved_requests.lock().unwrap().clone();
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[0].moved_to.as_deref(), Some("Laptop"));
    // Terminal sessions never port and are never archived.
    assert!(
        !fixture
            .source
            .archived
            .lock()
            .unwrap()
            .contains(&id("session_port_terminal"))
    );
    assert!(list_journals(&fixture.target.staging_root).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_changed_after_export_stays_active_and_keeps_the_project_visible() {
    let fixture = fixture(None);
    // `session_port_b` gains an item after it was exported: the archive
    // compare-and-set race the spec names.
    fixture
        .source
        .append_after_export
        .lock()
        .unwrap()
        .insert(id("session_port_b"));
    let (_, outcome) = port(&fixture, moving(&fixture)).await;
    let outcome = outcome.unwrap();
    let moved = outcome.moved.unwrap();
    assert_eq!(moved.archived, ["session_port_a"]);
    assert_eq!(moved.changed, ["session_port_b"]);
    assert!(!moved.marked, "an active session keeps the project visible");
    assert!(fixture.source.moved_requests.lock().unwrap().is_empty());
    let archived = fixture.source.archived.lock().unwrap().clone();
    assert!(archived.contains(&id("session_port_a")));
    assert!(!archived.contains(&id("session_port_b")));
    // Its copy here is kept.
    assert_eq!(outcome.sessions_imported, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finalising_again_after_a_crash_archives_only_what_is_left() {
    let fixture = fixture(None);
    // The first archive goes through on the source, but its answer never
    // reaches the journal.
    fixture
        .source
        .lose_archive_answer_once
        .store(true, Ordering::SeqCst);
    let (journal, first) = port(&fixture, moving(&fixture)).await;
    assert_eq!(first.unwrap_err().code(), "test_offline");
    let stored = load_journal(&fixture.target, &journal.import_id).unwrap();
    assert_eq!(stored.phase, PortPhase::Finalizing);
    assert!(stored.move_outcomes.is_empty());
    assert!(
        fixture
            .source
            .archived
            .lock()
            .unwrap()
            .contains(&id("session_port_a"))
    );

    // Resume: the source reports the first session as archived already, the
    // second is archived now, the project is marked once.
    let source = facade(fixture.source.clone());
    let control = PortControl::default();
    let progress = Mutex::new(PortProgress::default());
    let outcome = run(
        &source,
        &fixture.target,
        &journal.import_id,
        &control,
        &progress,
    )
    .await
    .unwrap();
    let moved = outcome.moved.unwrap();
    assert_eq!(moved.archived, ["session_port_a", "session_port_b"]);
    assert!(moved.marked);
    assert_eq!(fixture.source.moved_requests.lock().unwrap().len(), 1);
    let calls: Vec<String> = fixture
        .source
        .archive_calls
        .lock()
        .unwrap()
        .iter()
        .map(|call| call.session_id.as_str().to_string())
        .collect();
    assert_eq!(
        calls,
        ["session_port_a", "session_port_a", "session_port_b"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recorded_outcome_is_never_sent_again_and_unverified_files_archive_nothing() {
    let fixture = fixture(None);
    let source = facade(fixture.source.clone());
    let import_id = "6f1c1f5e-2b0a-4c3e-9a7d-0f6f1f0b8e21";
    let staging =
        vibex_workspace_snapshot::ImportStaging::open(&fixture.target.staging_root, import_id)
            .unwrap();
    let mut journal = sample_journal();
    journal.request = moving(&fixture);
    journal.phase = PortPhase::Finalizing;
    journal.restored = Some(RestoredLayout {
        roots: Vec::new(),
        root_map: Default::default(),
        verified: false,
        verify_failures: vec!["src/lib.rs".to_string()],
        skipped_symlinks: Vec::new(),
        workspace_id: None,
    });
    journal.sessions_imported = [id("session_port_a"), id("session_port_b")].into();
    journal.session_end_sequences = [(id("session_port_a"), 5), (id("session_port_b"), 5)].into();

    // Unverified files: nothing is archived or marked.
    finalize_move(&source, &staging, &mut journal, &PortControl::default())
        .await
        .unwrap();
    assert!(fixture.source.archive_calls.lock().unwrap().is_empty());
    assert!(fixture.source.moved_requests.lock().unwrap().is_empty());
    assert!(journal.move_outcomes.is_empty());

    // Verified, with one outcome recorded by an earlier run: only the other
    // session is sent.
    if let Some(layout) = journal.restored.as_mut() {
        layout.verified = true;
    }
    journal
        .move_outcomes
        .insert(id("session_port_a"), ProjectPortArchiveOutcome::Archived);
    fixture
        .source
        .archived
        .lock()
        .unwrap()
        .insert(id("session_port_a"));
    finalize_move(&source, &staging, &mut journal, &PortControl::default())
        .await
        .unwrap();
    let calls = fixture.source.archive_calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].session_id, id("session_port_b"));
    assert!(journal.source_marked_moved);
}

#[gpui::test]
fn the_dialog_offers_move_only_when_the_source_can_finish_it(cx: &mut TestAppContext) {
    let (dialog, cx) = open_dialog(cx);
    cx.update(|window, cx| {
        dialog.update(cx, |dialog, cx| {
            dialog.connection = Some(SourceConnection {
                runtime_id: "remote-1".to_string(),
                label: "Build box".to_string(),
                backend: facade(Arc::new(FakeTarget::default())),
                _lease: None,
                supports_port: true,
                supports_move: false,
            });
            dialog.projects = vec![SourceProject {
                id: ProjectId::new(),
                name: "app".to_string(),
                root: "/src/app".to_string(),
            }];
            dialog.phase = PortDialogPhase::PickProject;
            cx.notify();
        });
        let _ = window.draw(cx);
    });
    assert!(cx.debug_bounds("project-port-mode").is_some());
    cx.update(|window, cx| {
        dialog.update(cx, |dialog, cx| {
            dialog.mode = PortMode::Move;
            if let Some(connection) = dialog.connection.as_mut() {
                connection.supports_move = true;
            }
            cx.notify();
        });
        let _ = window.draw(cx);
    });
    assert!(cx.debug_bounds("project-port-mode").is_some());
}

#[gpui::test]
fn the_move_summary_lists_archived_and_changed_sessions(cx: &mut TestAppContext) {
    let (dialog, cx) = open_dialog(cx);
    cx.update(|window, cx| {
        dialog.update(cx, |dialog, cx| {
            let mut journal = sample_journal();
            journal.request.mode = PortMode::Move;
            dialog.journal = Some(journal);
            dialog.outcome = Some(PortOutcome {
                layout: RestoredLayout {
                    roots: Vec::new(),
                    root_map: Default::default(),
                    verified: true,
                    verify_failures: Vec::new(),
                    skipped_symlinks: Vec::new(),
                    workspace_id: None,
                },
                sessions_imported: 2,
                sessions_failed: 0,
                moved: Some(MoveSummary {
                    archived: vec!["Refactor".to_string()],
                    changed: vec!["Fix tests".to_string()],
                    not_moved: Vec::new(),
                    marked: false,
                    blocked: None,
                }),
            });
            dialog.phase = PortDialogPhase::Completed;
            cx.notify();
        });
        let _ = window.draw(cx);
    });
    assert!(cx.debug_bounds("project-port-completed").is_some());
    assert!(cx.debug_bounds("project-port-move-summary").is_some());
    assert!(cx.debug_bounds("project-port-move-archived").is_some());
}
