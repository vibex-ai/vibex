use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant, UNIX_EPOCH};

use base64::Engine as _;
use sha2::{Digest, Sha256};
use tokio::sync::{broadcast, oneshot};
use vibex_core::{
    ApplyOfficeEditsRequest, CreateOfficeDocumentRequest, DecideOfficeProposalRequest,
    DiffOfficeGitFileRequest, ExportOfficeArtifactRequest, OFFICE_MAX_ACTIVE_SESSIONS,
    OFFICE_MAX_OOXML_SOURCE_BYTES, OFFICE_SESSION_IDLE_TTL_SECS, OfficeDocumentSnapshot,
    OfficeEditOperation, OfficeEditOutcome, OfficeExportFormat, OfficeExportReceipt,
    OfficeGitDiffSummary, OfficeMetafilePayload, OfficeOutlinePage, OfficeProposalDiffRender,
    OfficeProposalId, OfficeProposalSummary, OfficeReadContentRequest, OfficeReadContentResponse,
    OfficeRenderedImage, OfficeSaveReceipt, OfficeSearchPage, OfficeSessionId, OfficeSheetViewport,
    OfficeVerifyReport, OpenOfficeSessionRequest, ProposeOfficeEditsRequest,
    ReadOfficeMetafileRequest, ReadOfficeOutlineRequest, ReadXlsxViewportRequest,
    RemoteOfficeAction, RenderOfficePageRequest, RenderOfficeProposalDiffRequest,
    SaveOfficeDocumentRequest, SearchOfficeDocumentRequest, StepOfficeHistoryRequest,
    UnlockOfficeTemplateRequest, VibexError, VibexResult, WorkspaceId, office_codes,
};

use crate::diff::diff_office_revisions;
use crate::fonts::OfficeFontConfig;
use crate::limits::read_office_source_file;
use crate::session::OfficeDocumentSession;

static ATOMIC_SAVE_SEQ: AtomicU64 = AtomicU64::new(1);
const OFFICE_ACTOR_STACK_BYTES: usize = 16 * 1024 * 1024;

pub type WorkspaceRootResolver = Arc<dyn Fn(&WorkspaceId) -> Option<PathBuf> + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum OfficeLeaseOwner {
    WorkbenchClient,
    AgentSession(String),
}

struct ManagedOfficeSession {
    session: OfficeDocumentSession,
    canonical_path: Option<PathBuf>,
    leases: HashSet<OfficeLeaseOwner>,
    created_in_memory: bool,
    last_touched: Instant,
}

pub(crate) struct ServiceActorState {
    sessions: HashMap<OfficeSessionId, ManagedOfficeSession>,
    by_canonical_path: HashMap<PathBuf, OfficeSessionId>,
    font_config: OfficeFontConfig,
    workspace_resolver: Option<WorkspaceRootResolver>,
    updates_tx: broadcast::Sender<OfficeDocumentSnapshot>,
}

type ActorTask = Box<dyn FnOnce(&mut ServiceActorState) + Send + 'static>;

/// Thread-safe (`Send + Sync`) authoritative multi-session Office coordinator
/// shared between interactive workbench clients (`OfficeBackend`), remote peers
/// (`RemoteGateway`), and Project Agent / Bot MCP turns.
///
/// Live OOXML engines (including `!Send` Presentation Yrs state) reside on a
/// dedicated 16 MiB-stack actor thread so parsing, layout, recalculation, and
/// rasterization never block Tokio async reactor threads.
#[derive(Clone)]
pub struct OfficeService {
    task_tx: mpsc::Sender<ActorTask>,
    updates_tx: broadcast::Sender<OfficeDocumentSnapshot>,
}

impl Default for OfficeService {
    fn default() -> Self {
        Self::new(OfficeFontConfig::default(), None)
    }
}

impl OfficeService {
    pub fn new(
        font_config: OfficeFontConfig,
        workspace_resolver: Option<WorkspaceRootResolver>,
    ) -> Self {
        let (updates_tx, _) = broadcast::channel(128);
        let (task_tx, task_rx) = mpsc::channel::<ActorTask>();
        let actor_updates_tx = updates_tx.clone();

        let _ = std::thread::Builder::new()
            .name("vibex-office-service".to_owned())
            .stack_size(OFFICE_ACTOR_STACK_BYTES)
            .spawn(move || {
                let mut state = ServiceActorState {
                    sessions: HashMap::new(),
                    by_canonical_path: HashMap::new(),
                    font_config,
                    workspace_resolver,
                    updates_tx: actor_updates_tx,
                };
                while let Ok(task) = task_rx.recv() {
                    task(&mut state);
                }
            });

        Self {
            task_tx,
            updates_tx,
        }
    }

    pub fn subscribe_updates(&self) -> broadcast::Receiver<OfficeDocumentSnapshot> {
        self.updates_tx.subscribe()
    }

    fn call_sync<R, F>(&self, op: F) -> VibexResult<R>
    where
        R: Send + 'static,
        F: FnOnce(&mut ServiceActorState) -> VibexResult<R> + Send + 'static,
    {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.task_tx
            .send(Box::new(move |state| {
                let _ = reply_tx.send(op(state));
            }))
            .map_err(|_| {
                VibexError::process(
                    "office_service_stopped",
                    "Office runtime actor thread is no longer running",
                )
            })?;
        reply_rx.recv().map_err(|_| {
            VibexError::process(
                "office_service_stopped",
                "Office runtime actor thread dropped the request without replying",
            )
        })?
    }

    pub(crate) async fn call_async<R, F>(&self, op: F) -> VibexResult<R>
    where
        R: Send + 'static,
        F: FnOnce(&mut ServiceActorState) -> VibexResult<R> + Send + 'static,
    {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.task_tx
            .send(Box::new(move |state| {
                let _ = reply_tx.send(op(state));
            }))
            .map_err(|_| {
                VibexError::process(
                    "office_service_stopped",
                    "Office runtime actor thread is no longer running",
                )
            })?;
        reply_rx.await.map_err(|_| {
            VibexError::process(
                "office_service_stopped",
                "Office runtime actor thread dropped the async request without replying",
            )
        })?
    }

    pub fn open_session(
        &self,
        req: OpenOfficeSessionRequest,
    ) -> VibexResult<OfficeDocumentSnapshot> {
        self.open_session_for_owner(req, OfficeLeaseOwner::WorkbenchClient, None)
    }

    pub fn open_session_for_owner(
        &self,
        req: OpenOfficeSessionRequest,
        owner: OfficeLeaseOwner,
        allowed_roots_override: Option<&[PathBuf]>,
    ) -> VibexResult<OfficeDocumentSnapshot> {
        let roots_owned = allowed_roots_override.map(<[PathBuf]>::to_vec);
        self.call_sync(move |state| {
            state.open_session_for_owner(req, owner, roots_owned.as_deref())
        })
    }

    pub fn get_session_snapshot(
        &self,
        session_id: &OfficeSessionId,
    ) -> VibexResult<OfficeDocumentSnapshot> {
        let id = session_id.clone();
        self.call_sync(move |state| state.get_session_snapshot(&id))
    }

    pub fn create_document(
        &self,
        req: CreateOfficeDocumentRequest,
    ) -> VibexResult<OfficeDocumentSnapshot> {
        self.create_document_for_owner(req, OfficeLeaseOwner::WorkbenchClient, None)
    }

    pub fn create_document_for_owner(
        &self,
        req: CreateOfficeDocumentRequest,
        owner: OfficeLeaseOwner,
        allowed_roots_override: Option<&[PathBuf]>,
    ) -> VibexResult<OfficeDocumentSnapshot> {
        let roots_owned = allowed_roots_override.map(<[PathBuf]>::to_vec);
        self.call_sync(move |state| {
            state.create_document_for_owner(req, owner, roots_owned.as_deref())
        })
    }

    pub fn unlock_template(
        &self,
        req: UnlockOfficeTemplateRequest,
    ) -> VibexResult<OfficeDocumentSnapshot> {
        self.call_sync(move |state| state.unlock_template(req))
    }

    pub fn close_session(&self, session_id: OfficeSessionId) -> VibexResult<()> {
        self.close_session_for_owner(&session_id, &OfficeLeaseOwner::WorkbenchClient)
    }

    pub fn close_session_for_owner(
        &self,
        session_id: &OfficeSessionId,
        owner: &OfficeLeaseOwner,
    ) -> VibexResult<()> {
        let id = session_id.clone();
        let owner = owner.clone();
        self.call_sync(move |state| state.close_session_for_owner(&id, &owner))
    }

    pub fn read_outline(&self, req: ReadOfficeOutlineRequest) -> VibexResult<OfficeOutlinePage> {
        self.call_sync(move |state| state.read_outline(req))
    }

    pub fn read_content(
        &self,
        req: OfficeReadContentRequest,
    ) -> VibexResult<OfficeReadContentResponse> {
        self.call_sync(move |state| state.read_content(req))
    }

    pub fn read_xlsx_viewport(
        &self,
        req: ReadXlsxViewportRequest,
    ) -> VibexResult<OfficeSheetViewport> {
        self.call_sync(move |state| state.read_xlsx_viewport(req))
    }

    pub fn render_page(&self, req: RenderOfficePageRequest) -> VibexResult<OfficeRenderedImage> {
        self.call_sync(move |state| state.render_page(req))
    }

    pub fn read_metafile(
        &self,
        req: ReadOfficeMetafileRequest,
    ) -> VibexResult<OfficeMetafilePayload> {
        self.call_sync(move |state| state.read_metafile(req))
    }

    pub fn render_proposal_diff(
        &self,
        req: RenderOfficeProposalDiffRequest,
    ) -> VibexResult<OfficeProposalDiffRender> {
        self.call_sync(move |state| state.render_proposal_diff(req))
    }

    pub fn diff_git_file(
        &self,
        req: DiffOfficeGitFileRequest,
    ) -> VibexResult<OfficeGitDiffSummary> {
        self.call_sync(move |state| state.diff_git_file(req))
    }

    pub fn search_document(
        &self,
        req: SearchOfficeDocumentRequest,
    ) -> VibexResult<OfficeSearchPage> {
        self.call_sync(move |state| state.search_document(req))
    }

    pub fn verify_session(
        &self,
        session_id: &OfficeSessionId,
        proposal_id: Option<&OfficeProposalId>,
    ) -> VibexResult<OfficeVerifyReport> {
        let id = session_id.clone();
        let pid = proposal_id.cloned();
        self.call_sync(move |state| state.verify_session(&id, pid.as_ref()))
    }

    pub fn apply_edits(&self, req: ApplyOfficeEditsRequest) -> VibexResult<OfficeEditOutcome> {
        self.call_sync(move |state| state.apply_edits(req))
    }

    pub fn propose_edits(
        &self,
        req: ProposeOfficeEditsRequest,
    ) -> VibexResult<OfficeProposalSummary> {
        self.call_sync(move |state| state.propose_edits(req))
    }

    pub fn decide_proposal(
        &self,
        req: DecideOfficeProposalRequest,
    ) -> VibexResult<OfficeDocumentSnapshot> {
        self.call_sync(move |state| state.decide_proposal(req))
    }

    pub fn step_history(
        &self,
        req: StepOfficeHistoryRequest,
    ) -> VibexResult<OfficeDocumentSnapshot> {
        self.call_sync(move |state| state.step_history(req))
    }

    pub fn inspect_mcp_save_policy(
        &self,
        session_id: &OfficeSessionId,
        target_path: Option<&str>,
        allowed_roots: &[PathBuf],
    ) -> VibexResult<(PathBuf, bool)> {
        let id = session_id.clone();
        let target = target_path.map(str::to_owned);
        let roots = allowed_roots.to_vec();
        self.call_sync(move |state| state.inspect_mcp_save_policy(&id, target.as_deref(), &roots))
    }

    pub fn save_document(&self, req: SaveOfficeDocumentRequest) -> VibexResult<OfficeSaveReceipt> {
        self.save_document_confined(req, None)
    }

    pub fn save_document_confined(
        &self,
        req: SaveOfficeDocumentRequest,
        allowed_roots_override: Option<&[PathBuf]>,
    ) -> VibexResult<OfficeSaveReceipt> {
        let roots = allowed_roots_override.map(<[PathBuf]>::to_vec);
        self.call_sync(move |state| state.save_document_confined(req, roots.as_deref()))
    }

    pub fn export_artifact(
        &self,
        req: ExportOfficeArtifactRequest,
    ) -> VibexResult<OfficeExportReceipt> {
        self.export_artifact_confined(req, None)
    }

    pub fn export_artifact_confined(
        &self,
        req: ExportOfficeArtifactRequest,
        allowed_roots_override: Option<&[PathBuf]>,
    ) -> VibexResult<OfficeExportReceipt> {
        let roots = allowed_roots_override.map(<[PathBuf]>::to_vec);
        self.call_sync(move |state| state.export_artifact_confined(req, roots.as_deref()))
    }

    pub async fn open_session_async(
        &self,
        req: OpenOfficeSessionRequest,
    ) -> VibexResult<OfficeDocumentSnapshot> {
        self.call_async(move |state| {
            state.open_session_for_owner(req, OfficeLeaseOwner::WorkbenchClient, None)
        })
        .await
    }

    pub async fn get_session_snapshot_async(
        &self,
        session_id: OfficeSessionId,
    ) -> VibexResult<OfficeDocumentSnapshot> {
        self.call_async(move |state| state.get_session_snapshot(&session_id))
            .await
    }

    pub async fn create_document_async(
        &self,
        req: CreateOfficeDocumentRequest,
    ) -> VibexResult<OfficeDocumentSnapshot> {
        self.call_async(move |state| {
            state.create_document_for_owner(req, OfficeLeaseOwner::WorkbenchClient, None)
        })
        .await
    }

    pub async fn unlock_template_async(
        &self,
        req: UnlockOfficeTemplateRequest,
    ) -> VibexResult<OfficeDocumentSnapshot> {
        self.call_async(move |state| state.unlock_template(req))
            .await
    }

    pub async fn close_session_async(&self, session_id: OfficeSessionId) -> VibexResult<()> {
        self.call_async(move |state| {
            state.close_session_for_owner(&session_id, &OfficeLeaseOwner::WorkbenchClient)
        })
        .await
    }

    pub async fn read_outline_async(
        &self,
        req: ReadOfficeOutlineRequest,
    ) -> VibexResult<OfficeOutlinePage> {
        self.call_async(move |state| state.read_outline(req)).await
    }

    pub async fn read_content_async(
        &self,
        req: OfficeReadContentRequest,
    ) -> VibexResult<OfficeReadContentResponse> {
        self.call_async(move |state| state.read_content(req)).await
    }

    pub async fn read_xlsx_viewport_async(
        &self,
        req: ReadXlsxViewportRequest,
    ) -> VibexResult<OfficeSheetViewport> {
        self.call_async(move |state| state.read_xlsx_viewport(req))
            .await
    }

    pub async fn render_page_async(
        &self,
        req: RenderOfficePageRequest,
    ) -> VibexResult<OfficeRenderedImage> {
        self.call_async(move |state| state.render_page(req)).await
    }

    pub async fn read_metafile_async(
        &self,
        req: ReadOfficeMetafileRequest,
    ) -> VibexResult<OfficeMetafilePayload> {
        self.call_async(move |state| state.read_metafile(req)).await
    }

    pub async fn render_proposal_diff_async(
        &self,
        req: RenderOfficeProposalDiffRequest,
    ) -> VibexResult<OfficeProposalDiffRender> {
        self.call_async(move |state| state.render_proposal_diff(req))
            .await
    }

    pub async fn diff_git_file_async(
        &self,
        req: DiffOfficeGitFileRequest,
    ) -> VibexResult<OfficeGitDiffSummary> {
        self.call_async(move |state| state.diff_git_file(req)).await
    }

    pub async fn search_document_async(
        &self,
        req: SearchOfficeDocumentRequest,
    ) -> VibexResult<OfficeSearchPage> {
        self.call_async(move |state| state.search_document(req))
            .await
    }

    pub async fn verify_session_async(
        &self,
        session_id: OfficeSessionId,
    ) -> VibexResult<OfficeVerifyReport> {
        self.call_async(move |state| state.verify_session(&session_id, None))
            .await
    }

    pub async fn apply_edits_async(
        &self,
        req: ApplyOfficeEditsRequest,
    ) -> VibexResult<OfficeEditOutcome> {
        self.call_async(move |state| state.apply_edits(req)).await
    }

    pub async fn propose_edits_async(
        &self,
        req: ProposeOfficeEditsRequest,
    ) -> VibexResult<OfficeProposalSummary> {
        self.call_async(move |state| state.propose_edits(req)).await
    }

    pub async fn decide_proposal_async(
        &self,
        req: DecideOfficeProposalRequest,
    ) -> VibexResult<OfficeDocumentSnapshot> {
        self.call_async(move |state| state.decide_proposal(req))
            .await
    }

    pub async fn step_history_async(
        &self,
        req: StepOfficeHistoryRequest,
    ) -> VibexResult<OfficeDocumentSnapshot> {
        self.call_async(move |state| state.step_history(req)).await
    }

    pub async fn save_document_async(
        &self,
        req: SaveOfficeDocumentRequest,
    ) -> VibexResult<OfficeSaveReceipt> {
        self.call_async(move |state| state.save_document_confined(req, None))
            .await
    }

    pub async fn export_artifact_async(
        &self,
        req: ExportOfficeArtifactRequest,
    ) -> VibexResult<OfficeExportReceipt> {
        self.call_async(move |state| state.export_artifact_confined(req, None))
            .await
    }

    pub async fn execute_remote_action_async(
        &self,
        action: RemoteOfficeAction,
    ) -> VibexResult<serde_json::Value> {
        self.call_async(move |state| state.execute_remote_action(action))
            .await
    }
}

impl ServiceActorState {
    fn open_session_for_owner(
        &mut self,
        req: OpenOfficeSessionRequest,
        owner: OfficeLeaseOwner,
        allowed_roots_override: Option<&[PathBuf]>,
    ) -> VibexResult<OfficeDocumentSnapshot> {
        let allowed_roots =
            self.effective_roots(req.workspace_id.as_ref(), allowed_roots_override)?;
        let resolved_path = resolve_confined_office_path(&allowed_roots, &req.path, false)?;

        if !req.instantiate_from_template
            && let Some(existing_id) = self.by_canonical_path.get(&resolved_path).cloned()
            && let Some(managed) = self.sessions.get_mut(&existing_id)
        {
            managed.leases.insert(owner);
            managed.last_touched = Instant::now();
            return managed.session.snapshot();
        }

        evict_idle_if_at_capacity(self)?;

        let bytes = read_office_source_file(&resolved_path, OFFICE_MAX_OOXML_SOURCE_BYTES)?;
        let fs_rev = compute_fs_revision(&resolved_path, &bytes);
        let display_path = if req.instantiate_from_template {
            None
        } else {
            Some(resolved_path.to_string_lossy().into_owned())
        };

        let session = OfficeDocumentSession::open_bytes(
            req.workspace_id,
            display_path,
            if req.instantiate_from_template {
                None
            } else {
                Some(fs_rev)
            },
            bytes,
            req.instantiate_from_template,
            Some(&self.font_config),
        )?;
        let session_id = session.session_id().clone();
        let snapshot = session.snapshot()?;

        let mut leases = HashSet::new();
        leases.insert(owner);
        let canonical_for_index = (!req.instantiate_from_template).then_some(resolved_path);
        if let Some(canon) = &canonical_for_index {
            self.by_canonical_path
                .insert(canon.clone(), session_id.clone());
        }
        self.sessions.insert(
            session_id,
            ManagedOfficeSession {
                session,
                canonical_path: canonical_for_index,
                leases,
                created_in_memory: req.instantiate_from_template,
                last_touched: Instant::now(),
            },
        );
        let _ = self.updates_tx.send(snapshot.clone());
        Ok(snapshot)
    }

    fn get_session_snapshot(
        &mut self,
        session_id: &OfficeSessionId,
    ) -> VibexResult<OfficeDocumentSnapshot> {
        let managed = get_managed_mut(self, session_id)?;
        managed.session.snapshot()
    }

    fn create_document_for_owner(
        &mut self,
        req: CreateOfficeDocumentRequest,
        owner: OfficeLeaseOwner,
        allowed_roots_override: Option<&[PathBuf]>,
    ) -> VibexResult<OfficeDocumentSnapshot> {
        evict_idle_if_at_capacity(self)?;

        let template_bytes = match req.template_path.as_deref() {
            Some(tpl_raw) => {
                let roots =
                    self.effective_roots(req.workspace_id.as_ref(), allowed_roots_override)?;
                let tpl_path = resolve_confined_office_path(&roots, tpl_raw, false)?;
                Some(read_office_source_file(
                    &tpl_path,
                    OFFICE_MAX_OOXML_SOURCE_BYTES,
                )?)
            }
            None => None,
        };

        let session = OfficeDocumentSession::create_new(
            req.workspace_id,
            req.kind,
            template_bytes.as_deref(),
            Some(&self.font_config),
        )?;
        let session_id = session.session_id().clone();
        let snapshot = session.snapshot()?;

        let mut leases = HashSet::new();
        leases.insert(owner);
        self.sessions.insert(
            session_id,
            ManagedOfficeSession {
                session,
                canonical_path: None,
                leases,
                created_in_memory: true,
                last_touched: Instant::now(),
            },
        );
        let _ = self.updates_tx.send(snapshot.clone());
        Ok(snapshot)
    }

    fn unlock_template(
        &mut self,
        req: UnlockOfficeTemplateRequest,
    ) -> VibexResult<OfficeDocumentSnapshot> {
        let managed = get_managed_mut(self, &req.session_id)?;
        let snapshot = managed.session.unlock_template_in_place()?;
        let _ = self.updates_tx.send(snapshot.clone());
        Ok(snapshot)
    }

    fn close_session_for_owner(
        &mut self,
        session_id: &OfficeSessionId,
        owner: &OfficeLeaseOwner,
    ) -> VibexResult<()> {
        let should_remove = match self.sessions.get_mut(session_id) {
            Some(managed) => {
                managed.leases.remove(owner);
                managed.leases.is_empty()
                    && !managed.session.is_dirty()
                    && managed.session.pending_proposal_count() == 0
            }
            None => return Ok(()),
        };
        if should_remove
            && let Some(removed) = self.sessions.remove(session_id)
            && let Some(canon) = removed.canonical_path
        {
            self.by_canonical_path.remove(&canon);
        }
        Ok(())
    }

    fn read_outline(&mut self, req: ReadOfficeOutlineRequest) -> VibexResult<OfficeOutlinePage> {
        let managed = get_managed_mut(self, &req.session_id)?;
        managed.session.read_outline(req.cursor, req.limit)
    }

    fn read_content(
        &mut self,
        req: OfficeReadContentRequest,
    ) -> VibexResult<OfficeReadContentResponse> {
        let managed = get_managed_mut(self, &req.session_id)?;
        managed
            .session
            .read_content(req.anchor.as_deref(), req.max_chars.unwrap_or(16_384))
    }

    fn read_xlsx_viewport(
        &mut self,
        req: ReadXlsxViewportRequest,
    ) -> VibexResult<OfficeSheetViewport> {
        let managed = get_managed_mut(self, &req.session_id)?;
        managed.session.read_xlsx_viewport(
            req.sheet_index,
            req.row_start,
            req.col_start,
            req.row_count,
            req.col_count,
            req.selection_range_a1.as_deref(),
        )
    }

    fn render_page(&mut self, req: RenderOfficePageRequest) -> VibexResult<OfficeRenderedImage> {
        let managed = get_managed_mut(self, &req.session_id)?;
        managed.session.render_target(&req.target, req.scale)
    }

    fn read_metafile(
        &mut self,
        req: ReadOfficeMetafileRequest,
    ) -> VibexResult<OfficeMetafilePayload> {
        let managed = get_managed_mut(self, &req.session_id)?;
        managed.session.read_metafile()
    }

    fn render_proposal_diff(
        &mut self,
        req: RenderOfficeProposalDiffRequest,
    ) -> VibexResult<OfficeProposalDiffRender> {
        let managed = get_managed_mut(self, &req.session_id)?;
        managed
            .session
            .render_proposal_diff(&req.proposal_id, &req.target, req.scale)
    }

    fn diff_git_file(&self, req: DiffOfficeGitFileRequest) -> VibexResult<OfficeGitDiffSummary> {
        let roots = self.effective_roots(Some(&req.workspace_id), None)?;
        let workspace_root = roots.first().cloned().ok_or_else(|| {
            VibexError::validation(
                office_codes::SOURCE_READ_FAILED,
                "Workspace root is unavailable for Office Git diff",
            )
        })?;

        let worktree_file =
            resolve_confined_office_path(std::slice::from_ref(&workspace_root), &req.path, false)?;
        let canon_root = fs::canonicalize(&workspace_root).map_err(|_| {
            VibexError::storage(
                office_codes::SOURCE_READ_FAILED,
                "Workspace root could not be canonicalized",
            )
        })?;
        let rel_path = worktree_file.strip_prefix(&canon_root).map_err(|_| {
            VibexError::permission(
                "office_path_outside_workspace",
                "Target Office file lies outside the permitted workspace root",
            )
        })?;
        let rel_slash = rel_path.to_string_lossy().replace('\\', "/");

        let rev = req.base_revision.as_deref().unwrap_or("HEAD").trim();
        if rev.is_empty() || rev.starts_with('-') || rev.contains('\0') || rev.contains(':') {
            return Err(VibexError::validation(
                "office_invalid_git_revision",
                "Git base revision token is invalid",
            ));
        }

        let worktree_bytes =
            read_office_source_file(&worktree_file, OFFICE_MAX_OOXML_SOURCE_BYTES)?;
        let git_spec = format!("{rev}:{rel_slash}");
        let output = Command::new("git")
            .arg("-C")
            .arg(&canon_root)
            .arg("show")
            .arg(&git_spec)
            .output()
            .map_err(|_| {
                VibexError::process(
                    "office_git_show_failed",
                    "Git process could not be executed to read base Office revision",
                )
            })?;
        if !output.status.success() {
            return Err(VibexError::validation(
                "office_git_base_missing",
                "Base Office document revision was not found in Git history",
            ));
        }
        if output.stdout.is_empty() || output.stdout.len() > OFFICE_MAX_OOXML_SOURCE_BYTES {
            return Err(VibexError::validation(
                office_codes::SOURCE_SIZE_INVALID,
                "Git base Office revision is empty or exceeds the 128 MiB budget",
            ));
        }

        diff_office_revisions(&output.stdout, &worktree_bytes)
    }

    fn search_document(
        &mut self,
        req: SearchOfficeDocumentRequest,
    ) -> VibexResult<OfficeSearchPage> {
        let managed = get_managed_mut(self, &req.session_id)?;
        managed
            .session
            .search(&req.query, req.case_sensitive, req.limit)
    }

    fn verify_session(
        &mut self,
        session_id: &OfficeSessionId,
        proposal_id: Option<&OfficeProposalId>,
    ) -> VibexResult<OfficeVerifyReport> {
        let managed = get_managed_mut(self, session_id)?;
        managed.session.verify_session_or_proposal(proposal_id)
    }

    fn materialize_edit_operations(
        &self,
        session_id: &OfficeSessionId,
        operations: &mut [OfficeEditOperation],
    ) -> VibexResult<()> {
        let needs_roots = operations.iter().any(|op| {
            matches!(
                op,
                OfficeEditOperation::DocxInsertImage {
                    image_path: Some(_),
                    data_base64: None,
                    ..
                } | OfficeEditOperation::PptxInsertImage {
                    image_path: Some(_),
                    data_base64: None,
                    ..
                }
            )
        });
        if !needs_roots {
            return Ok(());
        }
        let session_ws = self
            .sessions
            .get(session_id)
            .and_then(|m| m.session.workspace_id().cloned());
        let allowed_roots = self.effective_roots(session_ws.as_ref(), None)?;
        const MAX_IMAGE_SOURCE_BYTES: usize = 16 * 1024 * 1024;
        for op in operations {
            match op {
                OfficeEditOperation::DocxInsertImage {
                    image_path: Some(raw_path),
                    data_base64,
                    mime_type,
                    alt_text,
                    ..
                } if data_base64.is_none() => {
                    let resolved = resolve_confined_office_path(&allowed_roots, raw_path, false)?;
                    let bytes = read_office_source_file(&resolved, MAX_IMAGE_SOURCE_BYTES)?;
                    let (detected_mime, _) =
                        crate::docx::sniff_image_bytes(&bytes).ok_or_else(|| {
                            VibexError::validation(
                                office_codes::EDIT_REFUSED,
                                "Selected file is not a supported PNG, JPEG, GIF, WebP, or BMP image",
                            )
                        })?;
                    *data_base64 = Some(base64::engine::general_purpose::STANDARD.encode(&bytes));
                    *mime_type = Some(detected_mime.to_owned());
                    if alt_text.is_none()
                        && let Some(stem) = resolved.file_stem().and_then(|s| s.to_str())
                    {
                        *alt_text = Some(stem.to_owned());
                    }
                }
                OfficeEditOperation::PptxInsertImage {
                    image_path: Some(raw_path),
                    data_base64,
                    mime_type,
                    name,
                    ..
                } if data_base64.is_none() => {
                    let resolved = resolve_confined_office_path(&allowed_roots, raw_path, false)?;
                    let bytes = read_office_source_file(&resolved, MAX_IMAGE_SOURCE_BYTES)?;
                    let (detected_mime, _) =
                        crate::docx::sniff_image_bytes(&bytes).ok_or_else(|| {
                            VibexError::validation(
                                office_codes::EDIT_REFUSED,
                                "Selected file is not a supported PNG, JPEG, GIF, WebP, or BMP image",
                            )
                        })?;
                    *data_base64 = Some(base64::engine::general_purpose::STANDARD.encode(&bytes));
                    *mime_type = Some(detected_mime.to_owned());
                    if name.is_none()
                        && let Some(stem) = resolved.file_stem().and_then(|s| s.to_str())
                    {
                        *name = Some(stem.to_owned());
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn apply_edits(&mut self, mut req: ApplyOfficeEditsRequest) -> VibexResult<OfficeEditOutcome> {
        self.materialize_edit_operations(&req.session_id, &mut req.edit.operations)?;
        let managed = get_managed_mut(self, &req.session_id)?;
        let outcome = managed.session.apply_edits(&req.edit)?;
        if outcome.applied {
            let snap = managed.session.snapshot()?;
            let _ = self.updates_tx.send(snap);
        }
        Ok(outcome)
    }

    fn propose_edits(
        &mut self,
        mut req: ProposeOfficeEditsRequest,
    ) -> VibexResult<OfficeProposalSummary> {
        self.materialize_edit_operations(&req.session_id, &mut req.edit.operations)?;
        let managed = get_managed_mut(self, &req.session_id)?;
        let summary = managed
            .session
            .propose_edits(req.author, req.note, req.edit)?;
        let snap = managed.session.snapshot()?;
        let _ = self.updates_tx.send(snap);
        Ok(summary)
    }

    fn decide_proposal(
        &mut self,
        req: DecideOfficeProposalRequest,
    ) -> VibexResult<OfficeDocumentSnapshot> {
        let managed = get_managed_mut(self, &req.session_id)?;
        let snap = managed
            .session
            .decide_proposal(&req.proposal_id, req.decision)?;
        let _ = self.updates_tx.send(snap.clone());
        Ok(snap)
    }

    fn step_history(
        &mut self,
        req: StepOfficeHistoryRequest,
    ) -> VibexResult<OfficeDocumentSnapshot> {
        let managed = get_managed_mut(self, &req.session_id)?;
        let snap = managed.session.step_history(req.redo)?;
        let _ = self.updates_tx.send(snap.clone());
        Ok(snap)
    }

    fn inspect_mcp_save_policy(
        &mut self,
        session_id: &OfficeSessionId,
        target_path: Option<&str>,
        allowed_roots: &[PathBuf],
    ) -> VibexResult<(PathBuf, bool)> {
        let managed = get_managed_mut(self, session_id)?;
        let resolved_dest = match target_path {
            Some(raw) => resolve_confined_office_path(allowed_roots, raw, true)?,
            None => managed.canonical_path.clone().ok_or_else(|| {
                VibexError::validation(
                    "office_target_path_required",
                    "Untitled Office document requires an explicit target path on save",
                )
            })?,
        };
        let dest_exists = resolved_dest.exists();
        let requires_approval = dest_exists
            && (managed.created_in_memory || managed.session.has_unreviewed_direct_edits());
        Ok((resolved_dest, requires_approval))
    }

    fn save_document_confined(
        &mut self,
        req: SaveOfficeDocumentRequest,
        allowed_roots_override: Option<&[PathBuf]>,
    ) -> VibexResult<OfficeSaveReceipt> {
        let session_ws = self
            .sessions
            .get(&req.session_id)
            .and_then(|m| m.session.workspace_id().cloned());
        let allowed_roots = self.effective_roots(session_ws.as_ref(), allowed_roots_override)?;

        let existing_canon = self
            .sessions
            .get(&req.session_id)
            .and_then(|m| m.canonical_path.clone());
        let dest_path = match req.target_path.as_deref() {
            Some(raw) => resolve_confined_office_path(&allowed_roots, raw, true)?,
            None => existing_canon.clone().ok_or_else(|| {
                VibexError::validation(
                    "office_target_path_required",
                    "Untitled Office document requires an explicit target_path on save",
                )
            })?,
        };

        if dest_path.exists() {
            let current_disk_bytes =
                read_office_source_file(&dest_path, OFFICE_MAX_OOXML_SOURCE_BYTES)?;
            let current_disk_rev = compute_fs_revision(&dest_path, &current_disk_bytes);
            let expected_rev = req.expected_fs_revision.clone().or_else(|| {
                if existing_canon.as_ref() == Some(&dest_path) {
                    self.sessions
                        .get(&req.session_id)
                        .and_then(|m| m.session.fs_revision().map(str::to_owned))
                } else {
                    None
                }
            });
            if let Some(expected) = expected_rev
                && expected != current_disk_rev
            {
                return Err(VibexError::conflict(
                    "office_fs_revision_conflict",
                    "Office document changed on disk since it was opened; reload or save to a new path",
                ));
            }
        }

        let managed = get_managed_mut(self, &req.session_id)?;
        let (saved_bytes, verify_report) = managed.session.save_in_place_bytes()?;
        write_office_file_atomic(&dest_path, &saved_bytes)?;
        let canon_dest = fs::canonicalize(&dest_path).unwrap_or_else(|_| dest_path.clone());
        let new_fs_rev = compute_fs_revision(&canon_dest, &saved_bytes);
        let display_dest = canon_dest.to_string_lossy().into_owned();
        managed
            .session
            .set_bound_path_and_revision(display_dest.clone(), Some(new_fs_rev.clone()));
        let old_canon = managed.canonical_path.replace(canon_dest.clone());
        managed.created_in_memory = false;
        let snapshot = managed.session.snapshot()?;
        let session_id = req.session_id.clone();

        if let Some(old) = old_canon
            && old != canon_dest
        {
            self.by_canonical_path.remove(&old);
        }
        self.by_canonical_path.insert(canon_dest, session_id);

        let _ = self.updates_tx.send(snapshot.clone());
        Ok(OfficeSaveReceipt {
            saved_path: display_dest,
            bytes_written: saved_bytes.len() as u64,
            doc_version: snapshot.doc_version,
            fs_revision: Some(new_fs_rev),
            verify_report,
        })
    }

    fn export_artifact_confined(
        &mut self,
        req: ExportOfficeArtifactRequest,
        allowed_roots_override: Option<&[PathBuf]>,
    ) -> VibexResult<OfficeExportReceipt> {
        let session_ws = self
            .sessions
            .get(&req.session_id)
            .and_then(|m| m.session.workspace_id().cloned());
        let allowed_roots = self.effective_roots(session_ws.as_ref(), allowed_roots_override)?;
        let dest_path = resolve_confined_office_path(&allowed_roots, &req.output_path, true)?;

        let managed = get_managed_mut(self, &req.session_id)?;
        let (bytes, warnings) = match req.format {
            OfficeExportFormat::Pdf => managed.session.export_pdf_bytes()?,
            OfficeExportFormat::Markdown => {
                (managed.session.export_markdown()?.into_bytes(), Vec::new())
            }
            OfficeExportFormat::Svg => {
                let meta = managed.session.read_metafile()?;
                (meta.svg_bytes, Vec::new())
            }
            OfficeExportFormat::Png => {
                let target = req.render_target.ok_or_else(|| {
                    VibexError::validation(
                        office_codes::TARGET_OUT_OF_BOUNDS,
                        "PNG export requires an explicit render_target",
                    )
                })?;
                let rendered = match target {
                    vibex_core::OfficeRenderTarget::PptxSlide { .. } => managed
                        .session
                        .render_target(&target, 2.0)
                        .or_else(|_| managed.session.render_target(&target, 1.5))
                        .or_else(|_| managed.session.render_target(&target, 1.0))?,
                    _ => managed.session.render_target(&target, 1.0)?,
                };
                (rendered.png_bytes, Vec::new())
            }
            OfficeExportFormat::MacroFreeOoxml => {
                let (_, bytes, report) = managed.session.save_macro_free_copy_bytes()?;
                (bytes, report.warnings)
            }
        };

        write_office_file_atomic(&dest_path, &bytes)?;
        Ok(OfficeExportReceipt {
            output_path: dest_path.to_string_lossy().into_owned(),
            format: req.format,
            bytes_written: bytes.len() as u64,
            warnings,
        })
    }

    fn execute_remote_action(
        &mut self,
        action: RemoteOfficeAction,
    ) -> VibexResult<serde_json::Value> {
        match action {
            RemoteOfficeAction::OpenSession(req) => serde_json::to_value(
                self.open_session_for_owner(req, OfficeLeaseOwner::WorkbenchClient, None)?,
            )
            .map_err(serialize_err),
            RemoteOfficeAction::GetSession { session_id } => {
                serde_json::to_value(self.get_session_snapshot(&session_id)?).map_err(serialize_err)
            }
            RemoteOfficeAction::CreateDocument(req) => serde_json::to_value(
                self.create_document_for_owner(req, OfficeLeaseOwner::WorkbenchClient, None)?,
            )
            .map_err(serialize_err),
            RemoteOfficeAction::UnlockTemplate(req) => {
                serde_json::to_value(self.unlock_template(req)?).map_err(serialize_err)
            }
            RemoteOfficeAction::CloseSession { session_id } => {
                self.close_session_for_owner(&session_id, &OfficeLeaseOwner::WorkbenchClient)?;
                Ok(serde_json::Value::Null)
            }
            RemoteOfficeAction::ReadOutline(req) => {
                serde_json::to_value(self.read_outline(req)?).map_err(serialize_err)
            }
            RemoteOfficeAction::ReadContent(req) => {
                serde_json::to_value(self.read_content(req)?).map_err(serialize_err)
            }
            RemoteOfficeAction::ReadXlsxViewport(req) => {
                serde_json::to_value(self.read_xlsx_viewport(req)?).map_err(serialize_err)
            }
            RemoteOfficeAction::RenderPage(req) => {
                serde_json::to_value(self.render_page(req)?).map_err(serialize_err)
            }
            RemoteOfficeAction::ReadMetafile(req) => {
                serde_json::to_value(self.read_metafile(req)?).map_err(serialize_err)
            }
            RemoteOfficeAction::RenderProposalDiff(req) => {
                serde_json::to_value(self.render_proposal_diff(req)?).map_err(serialize_err)
            }
            RemoteOfficeAction::DiffGitFile(req) => {
                serde_json::to_value(self.diff_git_file(req)?).map_err(serialize_err)
            }
            RemoteOfficeAction::SearchDocument(req) => {
                serde_json::to_value(self.search_document(req)?).map_err(serialize_err)
            }
            RemoteOfficeAction::VerifySession { session_id } => {
                serde_json::to_value(self.verify_session(&session_id, None)?).map_err(serialize_err)
            }
            RemoteOfficeAction::ApplyEdits(req) => {
                serde_json::to_value(self.apply_edits(req)?).map_err(serialize_err)
            }
            RemoteOfficeAction::ProposeEdits(req) => {
                serde_json::to_value(self.propose_edits(req)?).map_err(serialize_err)
            }
            RemoteOfficeAction::DecideProposal(req) => {
                serde_json::to_value(self.decide_proposal(req)?).map_err(serialize_err)
            }
            RemoteOfficeAction::StepHistory(req) => {
                serde_json::to_value(self.step_history(req)?).map_err(serialize_err)
            }
            RemoteOfficeAction::SaveDocument(req) => {
                serde_json::to_value(self.save_document_confined(req, None)?).map_err(serialize_err)
            }
            RemoteOfficeAction::ExportArtifact(req) => {
                serde_json::to_value(self.export_artifact_confined(req, None)?)
                    .map_err(serialize_err)
            }
        }
    }

    fn effective_roots(
        &self,
        workspace_id: Option<&WorkspaceId>,
        override_roots: Option<&[PathBuf]>,
    ) -> VibexResult<Vec<PathBuf>> {
        if let Some(roots) = override_roots {
            if roots.is_empty() {
                return Err(VibexError::permission(
                    "office_workspace_root_missing",
                    "Session has no permitted workspace roots for Office file access",
                ));
            }
            return Ok(roots.to_vec());
        }
        if let (Some(ws_id), Some(resolver)) = (workspace_id, &self.workspace_resolver)
            && let Some(root) = resolver(ws_id)
        {
            return Ok(vec![root]);
        }
        Ok(Vec::new())
    }
}

fn get_managed_mut<'a>(
    state: &'a mut ServiceActorState,
    session_id: &OfficeSessionId,
) -> VibexResult<&'a mut ManagedOfficeSession> {
    let managed = state.sessions.get_mut(session_id).ok_or_else(|| {
        VibexError::validation(
            office_codes::SESSION_NOT_FOUND,
            "Office document session is closed or does not exist",
        )
    })?;
    managed.last_touched = Instant::now();
    Ok(managed)
}

fn evict_idle_if_at_capacity(state: &mut ServiceActorState) -> VibexResult<()> {
    if state.sessions.len() < OFFICE_MAX_ACTIVE_SESSIONS {
        return Ok(());
    }
    let idle_ttl = Duration::from_secs(OFFICE_SESSION_IDLE_TTL_SECS);
    let candidate = state
        .sessions
        .iter()
        .filter(|(_, m)| {
            !m.session.is_dirty()
                && m.session.pending_proposal_count() == 0
                && (m.leases.is_empty() || m.last_touched.elapsed() >= idle_ttl)
        })
        .min_by_key(|(_, m)| m.last_touched)
        .map(|(id, _)| id.clone());

    if let Some(evict_id) = candidate {
        if let Some(removed) = state.sessions.remove(&evict_id)
            && let Some(canon) = removed.canonical_path
        {
            state.by_canonical_path.remove(&canon);
        }
        return Ok(());
    }

    Err(VibexError::capability(
        office_codes::SESSION_LIMIT_REACHED,
        "Maximum concurrent active Office sessions (16) reached; close or save an existing document first",
    ))
}

/// Resolves `raw_path` strictly inside `allowed_roots` (when `allowed_roots` is
/// non-empty), rejecting symlink escapes, `..` escapes, and protected sensitive
/// dotfile segments (`.git`, `.env`, `.ssh`, `.gnupg`, `.aws`).
pub fn resolve_confined_office_path(
    allowed_roots: &[PathBuf],
    raw_path: &str,
    allow_nonexistent_leaf: bool,
) -> VibexResult<PathBuf> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err(VibexError::validation(
            office_codes::ARCHIVE_PATH_INVALID,
            "Office file path must be non-empty and free of control characters",
        ));
    }

    let input_path = Path::new(trimmed);
    if path_contains_sensitive_dot_segment(input_path) {
        return Err(VibexError::permission(
            "office_path_protected_dotfile",
            "Office engine refuses access to protected dotfile directories (.git, .env, .ssh)",
        ));
    }

    let canonical_roots: Vec<PathBuf> = allowed_roots
        .iter()
        .filter_map(|r| fs::canonicalize(r).ok())
        .collect();

    if !allowed_roots.is_empty() && canonical_roots.is_empty() {
        return Err(VibexError::permission(
            "office_workspace_root_invalid",
            "Permitted workspace root does not exist on disk",
        ));
    }

    let candidate = if input_path.is_absolute() {
        input_path.to_path_buf()
    } else if let Some(first_root) = canonical_roots.first() {
        first_root.join(input_path)
    } else {
        std::env::current_dir()
            .map_err(|_| {
                VibexError::storage(
                    office_codes::SOURCE_READ_FAILED,
                    "Current directory is unavailable to resolve relative Office path",
                )
            })?
            .join(input_path)
    };

    if let Ok(lstat) = fs::symlink_metadata(&candidate)
        && lstat.file_type().is_symlink()
    {
        return Err(VibexError::permission(
            "office_symlink_rejected",
            "Office file target must not be a symbolic link",
        ));
    }

    let resolved = if candidate.exists() {
        fs::canonicalize(&candidate).map_err(|_| {
            VibexError::storage(
                office_codes::SOURCE_READ_FAILED,
                "Office document path could not be canonicalized",
            )
        })?
    } else if allow_nonexistent_leaf {
        if input_path
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        {
            return Err(VibexError::permission(
                "office_path_outside_workspace",
                "Target Office file path must not contain parent-directory traversal",
            ));
        }
        let file_name = candidate.file_name().ok_or_else(|| {
            VibexError::validation(
                office_codes::ARCHIVE_PATH_INVALID,
                "Target Office file path must include a file name",
            )
        })?;
        let parent = candidate.parent().ok_or_else(|| {
            VibexError::validation(
                office_codes::ARCHIVE_PATH_INVALID,
                "Target Office file path must have a valid parent directory",
            )
        })?;
        let existing_ancestor = find_existing_ancestor(parent).ok_or_else(|| {
            VibexError::storage(
                office_codes::SOURCE_READ_FAILED,
                "Target Office parent directory has no existing ancestor",
            )
        })?;
        let canon_ancestor = fs::canonicalize(&existing_ancestor).map_err(|_| {
            VibexError::storage(
                office_codes::SOURCE_READ_FAILED,
                "Target Office ancestor directory could not be canonicalized",
            )
        })?;
        let tail = parent
            .strip_prefix(&existing_ancestor)
            .unwrap_or(Path::new(""));
        canon_ancestor.join(tail).join(file_name)
    } else {
        return Err(VibexError::storage(
            office_codes::SOURCE_READ_FAILED,
            "Office document does not exist on disk",
        ));
    };

    if path_contains_sensitive_dot_segment(&resolved) {
        return Err(VibexError::permission(
            "office_path_protected_dotfile",
            "Office engine refuses access to protected dotfile directories",
        ));
    }

    if !canonical_roots.is_empty()
        && !canonical_roots
            .iter()
            .any(|root| resolved.starts_with(root))
    {
        return Err(VibexError::permission(
            "office_path_outside_workspace",
            "Office file path escapes the session's permitted workspace roots",
        ));
    }

    Ok(resolved)
}

fn find_existing_ancestor(mut dir: &Path) -> Option<PathBuf> {
    loop {
        if dir.exists() {
            return Some(dir.to_path_buf());
        }
        dir = dir.parent()?;
    }
}

fn path_contains_sensitive_dot_segment(path: &Path) -> bool {
    for comp in path.components() {
        let Component::Normal(os) = comp else {
            continue;
        };
        let Some(name) = os.to_str() else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if matches!(lower.as_str(), ".git" | ".env" | ".ssh" | ".gnupg" | ".aws")
            || lower.starts_with(".env.")
        {
            return true;
        }
    }
    false
}

pub fn compute_fs_revision(path: &Path, bytes: &[u8]) -> String {
    let mtime_ns = fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0u128, |d| d.as_nanos());
    let digest = Sha256::digest(bytes);
    let mut sha_prefix = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut sha_prefix, "{b:02x}");
    }
    format!("fsrev_{}_{mtime_ns}_{sha_prefix}", bytes.len())
}

/// Computes the authoritative `fs_revision` token for an on-disk Office file,
/// matching the exact token produced by [`OfficeService::open_session`] and
/// [`OfficeService::save_document`].
pub fn compute_path_fs_revision(path: &Path) -> Option<String> {
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let bytes = read_office_source_file(&canon, OFFICE_MAX_OOXML_SOURCE_BYTES).ok()?;
    Some(compute_fs_revision(&canon, &bytes))
}

fn write_office_file_atomic(dest: &Path, bytes: &[u8]) -> VibexResult<()> {
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|_| {
        VibexError::storage(
            office_codes::SOURCE_READ_FAILED,
            "Could not create parent directory for Office file save",
        )
    })?;
    if let Ok(lstat) = fs::symlink_metadata(dest)
        && lstat.file_type().is_symlink()
    {
        return Err(VibexError::permission(
            "office_symlink_rejected",
            "Refusing to overwrite a symbolic link target",
        ));
    }

    let file_name = dest
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_else(|| "office".into());
    let pid = std::process::id();
    let seq = ATOMIC_SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.vibex-office-tmp.{pid}.{seq}"));

    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp_path).map_err(|_| {
        VibexError::storage(
            office_codes::SOURCE_READ_FAILED,
            "Could not allocate atomic temporary file for Office save",
        )
    })?;
    let write_res = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
        return Err(VibexError::storage(
            office_codes::SOURCE_READ_FAILED,
            "Failed writing atomic temporary file for Office save",
        ));
    }

    if fs::rename(&tmp_path, dest).is_err() {
        let _ = fs::remove_file(&tmp_path);
        return Err(VibexError::storage(
            office_codes::SOURCE_READ_FAILED,
            "Failed committing atomic Office file save",
        ));
    }
    Ok(())
}

fn serialize_err(_: serde_json::Error) -> VibexError {
    VibexError::process(
        office_codes::WORKER_PROTOCOL_FAILED,
        "Office RPC response serialization failed",
    )
}
