//! Desktop Native Shell (`nsh`) Office Surface host (`apps/desktop/src/office_surface.rs`).
//!
//! Mounts [`vibex_office_ui::OfficeWorkbenchRoot`] inside `apps/desktop` via
//! `nsh_platform_gpui::AppView`, projecting O(1)-clonable [`OfficeUiSnapshot`]
//! updates over [`OfficeBridge`] and executing [`OfficeUiCommand`] operations
//! off-thread against [`BackendFacade::office`] (or a standalone local
//! [`vibex_office::OfficeService`] for external files and isolated harnesses).

use std::{
    collections::VecDeque,
    io::{self},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, OnceLock},
    time::Duration,
};

use futures_channel::mpsc::unbounded;
use futures_util::StreamExt as _;
use gpui::{
    Bounds, Context, DispatchPhase, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, ScrollDelta, ScrollEvent, StyleRefinement, Styled as _,
    Task, WeakEntity, Window, canvas, div,
};
use vibex_backend::{BackendError, BackendFacade, MutationRequest};
use vibex_core::{
    ApplyOfficeEditsRequest, CreateOfficeDocumentRequest, DecideOfficeProposalRequest,
    DiffOfficeGitFileRequest, ExportOfficeArtifactRequest, OfficeContextAnchor, OfficeCreateKind,
    OfficeDocumentSnapshot, OfficeEditOperation, OfficeEditOutcome, OfficeEditRefusal,
    OfficeEditRequest, OfficeEngineFamily, OfficeExportFormat, OfficeExportReceipt,
    OfficeFormatSummary, OfficeGitDiffSummary, OfficeMetafilePayload, OfficeOutlinePage,
    OfficeProposalDecision, OfficeProposalDiffRender, OfficeProposalId, OfficeProposalStatus,
    OfficeReadContentRequest, OfficeReadContentResponse, OfficeRenderTarget, OfficeRenderedImage,
    OfficeSaveReceipt, OfficeSearchPage, OfficeSelectionStats, OfficeSessionId,
    OfficeSheetViewport, OfficeVerifyReport, OpenOfficeSessionRequest, ReadOfficeMetafileRequest,
    ReadOfficeOutlineRequest, ReadXlsxViewportRequest, RenderOfficePageRequest,
    RenderOfficeProposalDiffRequest, SaveOfficeDocumentRequest, SearchOfficeDocumentRequest,
    StepOfficeHistoryRequest, UnlockOfficeTemplateRequest, WorkspaceId,
    clamp_xlsx_viewport_dimensions,
};
use vibex_desktop_model::{
    DEFAULT_EDITOR_AUTOSAVE_DELAY_MS, EditorAutosaveMode, clamp_editor_autosave_delay_ms,
};
use vibex_office_ui::{
    OfficeActiveSelection, OfficeBridge, OfficeContentPhase, OfficeDocxViewLayout,
    OfficeGitDiffTab, OfficeInteractionMode, OfficeMetafileBackdrop, OfficePptxViewLayout,
    OfficePreparedMetafile, OfficePreparedProposalDiff, OfficeRenderedPageEntry,
    OfficeReviewFilter, OfficeReviewNote, OfficeSurfaceMode, OfficeUiCommand, OfficeUiSnapshot,
    OfficeWorkbenchRoot, PtrEqArc, compute_viewport_selection_stats, parse_a1_cell_zero_based,
};

use crate::locale;
use crate::nsh_host::{
    NshHostEnv, build_nsh_theme_palette, current_nsh_appearance, current_nsh_locale, mount_nsh_view,
};

const DEFAULT_RENDER_SCALE: f32 = 1.5;
const PRESENTATION_RENDER_SCALE: f32 = 2.0;
const INITIAL_OUTLINE_LIMIT: usize = 250;
const INITIAL_XLSX_ROW_WINDOW: u32 = 120;
const INITIAL_XLSX_COL_WINDOW: u32 = 32;

/// Events emitted from [`OfficeSurface`] up to `CodeWorkbench` for chat
/// context grounding (`@path#anchor`), targeted Agent/Bot edit prompts,
/// dirty tab indicator synchronization, and Settings-driven autosave lifecycle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfficeSurfaceEvent {
    QuoteToChat {
        text: String,
    },
    AskAgentToEdit {
        workspace_id: Option<WorkspaceId>,
        prompt: String,
    },
    DirtyChanged {
        dirty: bool,
    },
    Saved {
        workspace_id: Option<WorkspaceId>,
        saved_path: String,
        still_dirty: bool,
    },
}

impl EventEmitter<OfficeSurfaceEvent> for OfficeSurface {}

/// Diagnostic observation contract preserved for physical interaction & leak
/// verification harnesses (`document_interaction.rs` & `native_content.rs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficePhysicalObservation {
    pub ready: bool,
    pub closed: bool,
    pub kind: &'static str,
    pub visible_items: usize,
    pub resident_items: usize,
    pub resident_bytes: usize,
    pub system_open_available: bool,
}

#[derive(Clone)]
enum OfficeDriver {
    Backend(Arc<BackendFacade>),
    Standalone(Arc<vibex_office::OfficeService>),
}

fn shared_standalone_office_service() -> Arc<vibex_office::OfficeService> {
    static INSTANCE: OnceLock<Arc<vibex_office::OfficeService>> = OnceLock::new();
    Arc::clone(INSTANCE.get_or_init(|| Arc::new(vibex_office::OfficeService::default())))
}

fn vibex_err_to_backend(err: vibex_core::VibexError) -> BackendError {
    BackendError::from(err)
}

impl OfficeDriver {
    async fn open_session(
        &self,
        req: OpenOfficeSessionRequest,
    ) -> Result<OfficeDocumentSnapshot, BackendError> {
        match self {
            Self::Backend(facade) => facade.office().open_office_session(req).await,
            Self::Standalone(svc) => svc
                .open_session_async(req)
                .await
                .map_err(vibex_err_to_backend),
        }
    }

    async fn get_session(
        &self,
        session_id: OfficeSessionId,
    ) -> Result<OfficeDocumentSnapshot, BackendError> {
        match self {
            Self::Backend(facade) => facade.office().get_office_session(session_id).await,
            Self::Standalone(svc) => svc
                .get_session_snapshot_async(session_id)
                .await
                .map_err(vibex_err_to_backend),
        }
    }

    async fn create_document(
        &self,
        req: CreateOfficeDocumentRequest,
    ) -> Result<OfficeDocumentSnapshot, BackendError> {
        match self {
            Self::Backend(facade) => facade.office().create_office_document(req).await,
            Self::Standalone(svc) => svc
                .create_document_async(req)
                .await
                .map_err(vibex_err_to_backend),
        }
    }

    async fn read_content(
        &self,
        req: OfficeReadContentRequest,
    ) -> Result<OfficeReadContentResponse, BackendError> {
        match self {
            Self::Backend(facade) => facade.office().read_office_content(req).await,
            Self::Standalone(svc) => svc
                .read_content_async(req)
                .await
                .map_err(vibex_err_to_backend),
        }
    }

    async fn apply_edits(
        &self,
        req: ApplyOfficeEditsRequest,
    ) -> Result<OfficeEditOutcome, BackendError> {
        match self {
            Self::Backend(facade) => {
                facade
                    .office()
                    .apply_office_edits(MutationRequest::new(req))
                    .await
            }
            Self::Standalone(svc) => svc
                .apply_edits_async(req)
                .await
                .map_err(vibex_err_to_backend),
        }
    }

    async fn close_session(&self, session_id: OfficeSessionId) -> Result<(), BackendError> {
        match self {
            Self::Backend(facade) => facade.office().close_office_session(session_id).await,
            Self::Standalone(svc) => svc
                .close_session_async(session_id)
                .await
                .map_err(vibex_err_to_backend),
        }
    }

    async fn unlock_template(
        &self,
        req: UnlockOfficeTemplateRequest,
    ) -> Result<OfficeDocumentSnapshot, BackendError> {
        match self {
            Self::Backend(facade) => {
                facade
                    .office()
                    .unlock_office_template(MutationRequest::new(req))
                    .await
            }
            Self::Standalone(svc) => svc
                .unlock_template_async(req)
                .await
                .map_err(vibex_err_to_backend),
        }
    }

    async fn read_outline(
        &self,
        req: ReadOfficeOutlineRequest,
    ) -> Result<OfficeOutlinePage, BackendError> {
        match self {
            Self::Backend(facade) => facade.office().read_office_outline(req).await,
            Self::Standalone(svc) => svc
                .read_outline_async(req)
                .await
                .map_err(vibex_err_to_backend),
        }
    }

    async fn read_xlsx_viewport(
        &self,
        req: ReadXlsxViewportRequest,
    ) -> Result<OfficeSheetViewport, BackendError> {
        match self {
            Self::Backend(facade) => facade.office().read_xlsx_viewport(req).await,
            Self::Standalone(svc) => svc
                .read_xlsx_viewport_async(req)
                .await
                .map_err(vibex_err_to_backend),
        }
    }

    async fn render_page(
        &self,
        req: RenderOfficePageRequest,
    ) -> Result<OfficeRenderedImage, BackendError> {
        match self {
            Self::Backend(facade) => facade.office().render_office_page(req).await,
            Self::Standalone(svc) => svc
                .render_page_async(req)
                .await
                .map_err(vibex_err_to_backend),
        }
    }

    async fn read_metafile(
        &self,
        req: ReadOfficeMetafileRequest,
    ) -> Result<OfficeMetafilePayload, BackendError> {
        match self {
            Self::Backend(facade) => facade.office().read_office_metafile(req).await,
            Self::Standalone(svc) => svc
                .read_metafile_async(req)
                .await
                .map_err(vibex_err_to_backend),
        }
    }

    async fn render_proposal_diff(
        &self,
        req: RenderOfficeProposalDiffRequest,
    ) -> Result<OfficeProposalDiffRender, BackendError> {
        match self {
            Self::Backend(facade) => facade.office().render_office_proposal_diff(req).await,
            Self::Standalone(svc) => svc
                .render_proposal_diff_async(req)
                .await
                .map_err(vibex_err_to_backend),
        }
    }

    async fn diff_git_file(
        &self,
        req: DiffOfficeGitFileRequest,
    ) -> Result<OfficeGitDiffSummary, BackendError> {
        match self {
            Self::Backend(facade) => facade.office().diff_office_git_file(req).await,
            Self::Standalone(svc) => svc
                .diff_git_file_async(req)
                .await
                .map_err(vibex_err_to_backend),
        }
    }

    async fn search_document(
        &self,
        req: SearchOfficeDocumentRequest,
    ) -> Result<OfficeSearchPage, BackendError> {
        match self {
            Self::Backend(facade) => facade.office().search_office_document(req).await,
            Self::Standalone(svc) => svc
                .search_document_async(req)
                .await
                .map_err(vibex_err_to_backend),
        }
    }

    async fn verify_session(
        &self,
        session_id: OfficeSessionId,
    ) -> Result<OfficeVerifyReport, BackendError> {
        match self {
            Self::Backend(facade) => facade.office().verify_office_session(session_id).await,
            Self::Standalone(svc) => svc
                .verify_session_async(session_id)
                .await
                .map_err(vibex_err_to_backend),
        }
    }

    async fn decide_proposal(
        &self,
        req: DecideOfficeProposalRequest,
    ) -> Result<OfficeDocumentSnapshot, BackendError> {
        match self {
            Self::Backend(facade) => {
                facade
                    .office()
                    .decide_office_proposal(MutationRequest::new(req))
                    .await
            }
            Self::Standalone(svc) => svc
                .decide_proposal_async(req)
                .await
                .map_err(vibex_err_to_backend),
        }
    }

    async fn step_history(
        &self,
        req: StepOfficeHistoryRequest,
    ) -> Result<OfficeDocumentSnapshot, BackendError> {
        match self {
            Self::Backend(facade) => {
                facade
                    .office()
                    .step_office_history(MutationRequest::new(req))
                    .await
            }
            Self::Standalone(svc) => svc
                .step_history_async(req)
                .await
                .map_err(vibex_err_to_backend),
        }
    }

    async fn save_document(
        &self,
        req: SaveOfficeDocumentRequest,
    ) -> Result<OfficeSaveReceipt, BackendError> {
        match self {
            Self::Backend(facade) => {
                facade
                    .office()
                    .save_office_document(MutationRequest::new(req))
                    .await
            }
            Self::Standalone(svc) => svc
                .save_document_async(req)
                .await
                .map_err(vibex_err_to_backend),
        }
    }

    async fn export_artifact(
        &self,
        req: ExportOfficeArtifactRequest,
    ) -> Result<OfficeExportReceipt, BackendError> {
        match self {
            Self::Backend(facade) => facade.office().export_office_artifact(req).await,
            Self::Standalone(svc) => svc
                .export_artifact_async(req)
                .await
                .map_err(vibex_err_to_backend),
        }
    }
}

struct HydratedStageBundle {
    document: OfficeDocumentSnapshot,
    outline: Option<OfficeOutlinePage>,
    rendered_pages: Vec<OfficeRenderedPageEntry>,
    xlsx_viewport: Option<OfficeSheetViewport>,
    metafile: Option<OfficePreparedMetafile>,
    selected_proposal_id: Option<OfficeProposalId>,
    proposal_diff: Option<OfficePreparedProposalDiff>,
}

async fn hydrate_stage_for_snapshot(
    driver: &OfficeDriver,
    document: OfficeDocumentSnapshot,
    active_page_or_slide: usize,
    active_sheet_index: usize,
    preferred_proposal_id: Option<OfficeProposalId>,
) -> Result<HydratedStageBundle, BackendError> {
    let session_id = document.session_id.clone();

    let outline = if !matches!(
        document.engine,
        OfficeEngineFamily::Metafile
            | OfficeEngineFamily::VsdxReserved
            | OfficeEngineFamily::LegacyUnsupported
    ) {
        driver
            .read_outline(ReadOfficeOutlineRequest {
                session_id: session_id.clone(),
                cursor: 0,
                limit: INITIAL_OUTLINE_LIMIT,
            })
            .await
            .ok()
    } else {
        None
    };

    let mut rendered_pages = Vec::new();
    let mut xlsx_viewport = None;
    let mut metafile = None;

    match document.engine {
        OfficeEngineFamily::Docx => {
            let mut indices = vec![0usize];
            if active_page_or_slide > 0 {
                indices.push(active_page_or_slide);
            } else {
                indices.push(1);
            }
            for idx in indices {
                if let Ok(img) = driver
                    .render_page(RenderOfficePageRequest {
                        session_id: session_id.clone(),
                        target: OfficeRenderTarget::DocxPage { page_index: idx },
                        scale: DEFAULT_RENDER_SCALE,
                    })
                    .await
                {
                    rendered_pages.push(OfficeRenderedPageEntry::from_rendered(idx, &img));
                } else if idx > 0 {
                    break;
                }
            }
        }
        OfficeEngineFamily::Pptx => {
            let slide_total = match &document.summary {
                OfficeFormatSummary::Pptx(p) => p.slide_count,
                _ => 1,
            };
            let initial_cap = slide_total.min(12);
            for idx in 0..initial_cap {
                if let Ok(img) = driver
                    .render_page(RenderOfficePageRequest {
                        session_id: session_id.clone(),
                        target: OfficeRenderTarget::PptxSlide { slide_index: idx },
                        scale: DEFAULT_RENDER_SCALE,
                    })
                    .await
                {
                    rendered_pages.push(OfficeRenderedPageEntry::from_rendered(idx, &img));
                }
            }
            if active_page_or_slide >= initial_cap
                && active_page_or_slide < slide_total
                && let Ok(img) = driver
                    .render_page(RenderOfficePageRequest {
                        session_id: session_id.clone(),
                        target: OfficeRenderTarget::PptxSlide {
                            slide_index: active_page_or_slide,
                        },
                        scale: DEFAULT_RENDER_SCALE,
                    })
                    .await
            {
                rendered_pages.push(OfficeRenderedPageEntry::from_rendered(
                    active_page_or_slide,
                    &img,
                ));
            }
        }
        OfficeEngineFamily::Xlsx | OfficeEngineFamily::OdsReadOnly => {
            let (row_count, col_count) =
                clamp_xlsx_viewport_dimensions(INITIAL_XLSX_ROW_WINDOW, INITIAL_XLSX_COL_WINDOW);
            xlsx_viewport = Some(
                driver
                    .read_xlsx_viewport(ReadXlsxViewportRequest {
                        session_id: session_id.clone(),
                        sheet_index: active_sheet_index,
                        row_start: 0,
                        col_start: 0,
                        row_count,
                        col_count,
                        selection_range_a1: None,
                    })
                    .await?,
            );
        }
        OfficeEngineFamily::Metafile => {
            metafile = driver
                .read_metafile(ReadOfficeMetafileRequest {
                    session_id: session_id.clone(),
                })
                .await
                .ok()
                .map(|p| OfficePreparedMetafile::from_payload(&p));
        }
        OfficeEngineFamily::VsdxReserved | OfficeEngineFamily::LegacyUnsupported => {}
    }

    let selected_proposal_id = preferred_proposal_id
        .filter(|id| document.proposals.iter().any(|p| &p.proposal_id == id))
        .or_else(|| {
            document
                .proposals
                .iter()
                .find(|p| p.status == OfficeProposalStatus::Pending)
                .map(|p| p.proposal_id.clone())
        });

    let proposal_diff = if let Some(ref pid) = selected_proposal_id {
        let target = default_render_target_for_proposal(
            &document,
            pid,
            active_page_or_slide,
            active_sheet_index,
        );
        if let Some(target) = target {
            driver
                .render_proposal_diff(RenderOfficeProposalDiffRequest {
                    session_id,
                    proposal_id: pid.clone(),
                    target,
                    scale: DEFAULT_RENDER_SCALE,
                })
                .await
                .ok()
                .map(|d| OfficePreparedProposalDiff::from_render(&d))
        } else {
            None
        }
    } else {
        None
    };

    Ok(HydratedStageBundle {
        document,
        outline,
        rendered_pages,
        xlsx_viewport,
        metafile,
        selected_proposal_id,
        proposal_diff,
    })
}

fn default_render_target_for_proposal(
    doc: &OfficeDocumentSnapshot,
    proposal_id: &OfficeProposalId,
    active_page_or_slide: usize,
    active_sheet_index: usize,
) -> Option<OfficeRenderTarget> {
    let first_anchor = doc
        .proposals
        .iter()
        .find(|p| &p.proposal_id == proposal_id)
        .and_then(|p| p.hunks.first())
        .map(|h| h.anchor.as_str());

    match doc.engine {
        OfficeEngineFamily::Docx => Some(OfficeRenderTarget::DocxPage {
            page_index: active_page_or_slide,
        }),
        OfficeEngineFamily::Pptx => {
            let slide_index = first_anchor
                .and_then(parse_slide_index_from_anchor)
                .unwrap_or(active_page_or_slide);
            Some(OfficeRenderTarget::PptxSlide { slide_index })
        }
        OfficeEngineFamily::Xlsx => Some(OfficeRenderTarget::XlsxSheetUsedRange {
            sheet_index: active_sheet_index,
        }),
        _ => None,
    }
}

fn parse_slide_index_from_anchor(anchor: &str) -> Option<usize> {
    let rest = anchor
        .strip_prefix("slide-")
        .or_else(|| anchor.strip_prefix("slide"))?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let one_based: usize = digits.parse().ok()?;
    Some(one_based.saturating_sub(1))
}

struct OfficeNshHostState {
    nsh_view: Entity<nsh_platform_gpui::AppView>,
    bridge: Arc<OfficeBridge>,
    env: NshHostEnv,
    _command_task: Task<()>,
}

/// Keep Windows helper processes (such as `rundll32.exe`) from briefly
/// flashing a console window when the GUI app opens a document through them.
#[cfg(any(target_os = "windows", test))]
fn suppress_child_console_window(command: &mut Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt as _;

        command.creation_flags(0x0800_0000);
    }

    #[cfg(not(target_os = "windows"))]
    let _ = command;
}

#[cfg(any(target_os = "windows", test))]
fn build_windows_system_open_command(path: &Path) -> Command {
    let mut command = Command::new("rundll32.exe");
    command
        .arg("url.dll,FileProtocolHandler")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    suppress_child_console_window(&mut command);
    command
}

#[cfg(any(all(not(target_os = "macos"), not(target_os = "windows")), test))]
fn build_unix_system_open_command(program: &str, args: &[&str], path: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .args(args)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut command);
    command
}

#[cfg(target_os = "macos")]
fn spawn_system_open(path: &Path) -> io::Result<Child> {
    let mut command = Command::new("open");
    command
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command.spawn()
}

#[cfg(target_os = "windows")]
fn spawn_system_open(path: &Path) -> io::Result<Child> {
    build_windows_system_open_command(path).spawn()
}

#[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
fn spawn_system_open(path: &Path) -> io::Result<Child> {
    match build_unix_system_open_command("xdg-open", &[], path).spawn() {
        Ok(child) => Ok(child),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            build_unix_system_open_command("gio", &["open"], path).spawn()
        }
        Err(error) => Err(error),
    }
}

pub struct OfficeSurface {
    driver: OfficeDriver,
    workspace_id: Option<WorkspaceId>,
    request_path: Option<String>,
    local_path: Option<PathBuf>,
    display_title: String,

    mode: OfficeSurfaceMode,
    interaction_mode: OfficeInteractionMode,
    docx_layout: OfficeDocxViewLayout,
    pptx_layout: OfficePptxViewLayout,
    review_filter: OfficeReviewFilter,
    phase: OfficeContentPhase,
    generation: u64,
    active_session_id: Option<OfficeSessionId>,

    document: Option<PtrEqArc<OfficeDocumentSnapshot>>,
    outline: Option<PtrEqArc<OfficeOutlinePage>>,
    rendered_pages: PtrEqArc<[OfficeRenderedPageEntry]>,
    xlsx_viewport: Option<PtrEqArc<OfficeSheetViewport>>,
    metafile: Option<PtrEqArc<OfficePreparedMetafile>>,
    search_results: Option<PtrEqArc<OfficeSearchPage>>,
    active_proposal_diff: Option<PtrEqArc<OfficePreparedProposalDiff>>,
    git_diff: Option<PtrEqArc<OfficeGitDiffSummary>>,
    git_base_pages: PtrEqArc<[OfficeRenderedPageEntry]>,
    review_notes: Vec<OfficeReviewNote>,
    review_notes_arc: PtrEqArc<[OfficeReviewNote]>,
    next_review_note_id: u32,

    active_page_or_slide: usize,
    active_sheet_index: usize,
    zoom_percent: u16,
    navigator_open: bool,
    navigator_user_toggled: bool,
    review_drawer_open: bool,
    speaker_notes_open: bool,
    form_fill_highlight: bool,
    auto_filter_enabled: bool,
    find_open: bool,
    search_query: String,
    active_search_hit: usize,
    metafile_backdrop: OfficeMetafileBackdrop,
    git_diff_tab: OfficeGitDiffTab,

    selection: Option<OfficeActiveSelection>,
    xlsx_selection_stats: Option<OfficeSelectionStats>,
    reveal_serial: u64,
    reveal_request: Option<(u64, String)>,
    h_scroll_serial: u64,
    h_scroll_request: Option<(u64, f32)>,
    zoom_wheel_accum: f32,
    selected_proposal_id: Option<OfficeProposalId>,
    external_disk_conflict: bool,
    edit_refusal: Option<OfficeEditRefusal>,
    status_notice: Option<String>,
    busy: bool,

    autosave_mode: EditorAutosaveMode,
    autosave_delay_ms: u64,
    autosave_generation: u64,
    _autosave_task: Option<Task<()>>,
    save_in_flight: bool,
    last_emitted_dirty: bool,

    docx_pages_stale: bool,
    edit_in_flight: bool,
    queued_edit_batches: VecDeque<Vec<OfficeEditOperation>>,
    last_local_applied_version: Option<String>,
    known_fs_revisions: VecDeque<String>,

    snapshot_dirty: bool,
    nsh_host: Option<OfficeNshHostState>,
    _active_task: Option<Task<()>>,
    _updates_task: Option<Task<()>>,
}

impl Drop for OfficeSurface {
    fn drop(&mut self) {
        if let Some(session_id) = self.active_session_id.take()
            && let OfficeDriver::Standalone(service) = &self.driver
        {
            let svc = Arc::clone(service);
            let _ = std::thread::Builder::new()
                .name("vibex-office-drop-close".to_owned())
                .spawn(move || {
                    let _ = svc.close_session(session_id);
                });
        }
    }
}

impl OfficeSurface {
    /// Standalone constructor used by external-file previews and physical
    /// interaction / contract harnesses (`document_interaction.rs`, `native_content.rs`).
    pub fn new(document_path: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let driver = OfficeDriver::Standalone(shared_standalone_office_service());
        let display_title = document_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let request_path = document_path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned());

        let mut surface = Self::empty_with_driver(
            driver,
            None,
            request_path,
            document_path,
            display_title,
            OfficeSurfaceMode::Workbench,
        );
        surface.start_live_updates_listener(cx);
        if surface.request_path.is_some() {
            surface.open_or_reload(false, cx);
        }
        surface
    }

    /// Authoritative workspace-backed constructor driven by [`BackendFacade::office`]
    /// (works transparently over both local `DesktopRuntime` and Remote Protocol v2).
    pub fn new_with_backend(
        facade: BackendFacade,
        workspace_id: Option<WorkspaceId>,
        request_path: String,
        local_path: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let display_title = Path::new(&request_path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| request_path.clone());
        let mut surface = Self::empty_with_driver(
            OfficeDriver::Backend(Arc::new(facade)),
            workspace_id,
            Some(request_path),
            local_path,
            display_title,
            OfficeSurfaceMode::Workbench,
        );
        surface.start_live_updates_listener(cx);
        surface.open_or_reload(false, cx);
        surface
    }

    /// Semantic + Visual Office Git Diff constructor mounted inside `CodeWorkbench`
    /// `PreviewTarget::GitDiff` tabs for `.docx`, `.xlsx`, `.pptx`, and template files.
    pub fn new_git_diff(
        facade: BackendFacade,
        workspace_id: WorkspaceId,
        relative_path: String,
        local_path: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let display_title = Path::new(&relative_path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| relative_path.clone());
        let mut surface = Self::empty_with_driver(
            OfficeDriver::Backend(Arc::new(facade)),
            Some(workspace_id.clone()),
            Some(relative_path.clone()),
            local_path,
            display_title,
            OfficeSurfaceMode::GitDiff,
        );
        surface.load_git_diff(workspace_id, relative_path, cx);
        surface
    }

    fn empty_with_driver(
        driver: OfficeDriver,
        workspace_id: Option<WorkspaceId>,
        request_path: Option<String>,
        local_path: Option<PathBuf>,
        display_title: String,
        mode: OfficeSurfaceMode,
    ) -> Self {
        Self {
            driver,
            workspace_id,
            request_path,
            local_path,
            display_title,
            mode,
            interaction_mode: OfficeInteractionMode::Edit,
            docx_layout: OfficeDocxViewLayout::AdaptiveFlow,
            pptx_layout: OfficePptxViewLayout::SingleSlide,
            review_filter: OfficeReviewFilter::All,
            phase: OfficeContentPhase::Empty,
            generation: 0,
            active_session_id: None,
            document: None,
            outline: None,
            rendered_pages: PtrEqArc::from_arc(Arc::from([])),
            xlsx_viewport: None,
            metafile: None,
            search_results: None,
            active_proposal_diff: None,
            git_diff: None,
            git_base_pages: PtrEqArc::from_arc(Arc::from([])),
            review_notes: Vec::new(),
            review_notes_arc: PtrEqArc::from_arc(Arc::from([])),
            next_review_note_id: 1,
            active_page_or_slide: 0,
            active_sheet_index: 0,
            zoom_percent: 100,
            navigator_open: true,
            navigator_user_toggled: false,
            review_drawer_open: false,
            speaker_notes_open: false,
            form_fill_highlight: false,
            auto_filter_enabled: false,
            find_open: false,
            search_query: String::new(),
            active_search_hit: 0,
            metafile_backdrop: OfficeMetafileBackdrop::Checkerboard,
            git_diff_tab: OfficeGitDiffTab::Semantic,
            selection: None,
            xlsx_selection_stats: None,
            reveal_serial: 0,
            reveal_request: None,
            h_scroll_serial: 0,
            h_scroll_request: None,
            zoom_wheel_accum: 0.0,
            selected_proposal_id: None,
            external_disk_conflict: false,
            edit_refusal: None,
            status_notice: None,
            busy: false,
            autosave_mode: EditorAutosaveMode::Manual,
            autosave_delay_ms: DEFAULT_EDITOR_AUTOSAVE_DELAY_MS,
            autosave_generation: 0,
            _autosave_task: None,
            save_in_flight: false,
            last_emitted_dirty: false,
            docx_pages_stale: false,
            edit_in_flight: false,
            queued_edit_batches: VecDeque::new(),
            last_local_applied_version: None,
            known_fs_revisions: VecDeque::new(),
            snapshot_dirty: true,
            nsh_host: None,
            _active_task: None,
            _updates_task: None,
        }
    }

    fn remember_fs_revision(&mut self, fs_rev: Option<&str>) {
        let Some(rev) = fs_rev.filter(|s| !s.is_empty()) else {
            return;
        };
        if self.known_fs_revisions.iter().any(|r| r == rev) {
            return;
        }
        if self.known_fs_revisions.len() >= 12 {
            self.known_fs_revisions.pop_front();
        }
        self.known_fs_revisions.push_back(rev.to_owned());
    }

    pub fn physical_observation(&self) -> OfficePhysicalObservation {
        let system_open_available = self.local_path.is_some();
        match &self.phase {
            OfficeContentPhase::Closed => OfficePhysicalObservation {
                ready: false,
                closed: true,
                kind: "closed",
                visible_items: 0,
                resident_items: 0,
                resident_bytes: 0,
                system_open_available: false,
            },
            OfficeContentPhase::Ready => {
                let Some(doc) = self.document.as_ref() else {
                    return OfficePhysicalObservation {
                        ready: false,
                        closed: false,
                        kind: "unavailable",
                        visible_items: 0,
                        resident_items: 0,
                        resident_bytes: 0,
                        system_open_available,
                    };
                };
                let (kind, visible_items) = match &doc.summary {
                    OfficeFormatSummary::Docx(d) => ("docx", d.body_paragraphs.max(1)),
                    OfficeFormatSummary::Xlsx(x) => (
                        "xlsx",
                        x.sheets
                            .get(self.active_sheet_index)
                            .map(|s| s.total_rows as usize)
                            .unwrap_or(1)
                            .max(1),
                    ),
                    OfficeFormatSummary::Ods(o) => ("ods", o.active_sheet_rows.max(1)),
                    OfficeFormatSummary::Pptx(p) => ("pptx", p.slide_count.max(1)),
                    OfficeFormatSummary::Metafile(_) => ("metafile", 1),
                    OfficeFormatSummary::Unsupported(_) => ("unsupported", 0),
                };
                let page_bytes: usize = self
                    .rendered_pages
                    .iter()
                    .map(|p| (p.width_px as usize).saturating_mul(p.height_px as usize))
                    .sum();
                let vp_cells = self
                    .xlsx_viewport
                    .as_ref()
                    .map(|v| v.cells.len())
                    .unwrap_or(0);
                let outline_items = self.outline.as_ref().map(|o| o.items.len()).unwrap_or(0);
                let resident_items = self
                    .rendered_pages
                    .len()
                    .saturating_add(vp_cells)
                    .saturating_add(outline_items)
                    .max(usize::from(kind != "unsupported"));
                let resident_bytes = page_bytes
                    .saturating_add(vp_cells.saturating_mul(64))
                    .saturating_add(outline_items.saturating_mul(96))
                    .max(if kind != "unsupported" { 256 } else { 0 });

                OfficePhysicalObservation {
                    ready: true,
                    closed: false,
                    kind,
                    visible_items,
                    resident_items,
                    resident_bytes,
                    system_open_available,
                }
            }
            _ => OfficePhysicalObservation {
                ready: false,
                closed: false,
                kind: "unavailable",
                visible_items: 0,
                resident_items: 0,
                resident_bytes: 0,
                system_open_available,
            },
        }
    }

    pub fn physical_close(&mut self, cx: &mut Context<Self>) {
        self.close_document(cx);
    }

    /// Deterministically stops the embedded NSH `AppView` and releases the
    /// authoritative Office session lease when a tab or diff surface closes.
    pub fn release_resources(&mut self, cx: &mut Context<Self>) {
        self.close_document(cx);
    }

    /// Notifies an open Office tab that the underlying workspace file changed
    /// on disk (`notify` watcher or external Agent write).
    ///
    /// Watcher events caused by our own atomic saves (`fs_revision` matches the
    /// session's current or recently saved `fs_revision`) are ignored completely.
    /// Genuine external disk edits reload seamlessly in place when clean (without
    /// flashing `Loading` or resetting scroll/page/sheet), or surface the
    /// conflict banner when unsaved edits or pending proposals exist.
    pub fn notify_disk_changed(&mut self, cx: &mut Context<Self>) {
        if self.mode == OfficeSurfaceMode::GitDiff {
            if let (Some(ws), Some(path)) = (self.workspace_id.clone(), self.request_path.clone()) {
                self.load_git_diff(ws, path, cx);
            }
            return;
        }

        if let Some(local_path) = self.local_path.clone() {
            let probe = gpui_tokio::Tokio::spawn(cx, async move {
                vibex_office::compute_path_fs_revision(&local_path)
            });
            cx.spawn(async move |entity: WeakEntity<Self>, cx| {
                let Ok(disk_rev) = probe.await else {
                    return;
                };
                let _ = entity.update(cx, |this, cx| {
                    if let Some(ref rev) = disk_rev {
                        let matches_current = this
                            .document
                            .as_ref()
                            .and_then(|d| d.fs_revision.as_deref())
                            == Some(rev.as_str());
                        let matches_known = this.known_fs_revisions.iter().any(|r| r == rev);
                        if matches_current || matches_known {
                            return;
                        }
                    }
                    this.apply_verified_external_disk_change(cx);
                });
            })
            .detach();
        } else {
            self.apply_verified_external_disk_change(cx);
        }
    }

    fn apply_verified_external_disk_change(&mut self, cx: &mut Context<Self>) {
        let has_unsaved_or_pending = self.edit_in_flight
            || !self.queued_edit_batches.is_empty()
            || self.document.as_ref().is_some_and(|doc| {
                doc.dirty
                    || doc
                        .proposals
                        .iter()
                        .any(|p| p.status == OfficeProposalStatus::Pending)
            });
        if has_unsaved_or_pending {
            self.external_disk_conflict = true;
            self.mark_dirty(cx);
        } else {
            self.reload_clean_from_disk_preserving_view(cx);
        }
    }

    fn reload_clean_from_disk_preserving_view(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.request_path.clone() else {
            return;
        };
        self.generation = self.generation.saturating_add(1).max(1);
        let generation = self.generation;
        self.external_disk_conflict = false;

        let previous_session = self.active_session_id.take();
        let driver = self.driver.clone();
        let workspace_id = self.workspace_id.clone();
        let keep_page = self.active_page_or_slide;
        let keep_sheet = self.active_sheet_index;

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            if let Some(old_id) = previous_session {
                let _ = driver.close_session(old_id).await;
            }
            let doc = driver
                .open_session(OpenOfficeSessionRequest {
                    workspace_id,
                    path,
                    instantiate_from_template: false,
                })
                .await?;
            hydrate_stage_for_snapshot(&driver, doc, keep_page, keep_sheet, None).await
        });

        self._active_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let Ok(Ok(bundle)) = runner.await else {
                return;
            };
            let _ = entity.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.active_session_id = Some(bundle.document.session_id.clone());
                this.remember_fs_revision(bundle.document.fs_revision.as_deref());
                this.apply_hydrated_bundle(bundle);
                this.phase = OfficeContentPhase::Ready;
                this.mark_dirty(cx);
            });
        }));
    }

    /// Whether the underlying Office session currently holds unsaved modifications.
    pub fn is_dirty(&self) -> bool {
        self.document.as_ref().is_some_and(|d| d.dirty)
    }

    /// Whether this Office session is eligible for an automatic background save
    /// without prompting for a new file path or overwriting an external conflict.
    pub fn autosave_ready(&self) -> bool {
        self.mode == OfficeSurfaceMode::Workbench
            && !self.save_in_flight
            && !self.external_disk_conflict
            && self.document.as_ref().is_some_and(|doc| {
                doc.dirty
                    && doc.access_mode.allows_in_place_save()
                    && !doc.path.as_deref().unwrap_or("").is_empty()
            })
    }

    /// Synchronize the user's configured `EditorAutosaveMode` and idle delay
    /// from `CodeWorkbench` Settings.
    pub fn set_autosave_config(
        &mut self,
        mode: EditorAutosaveMode,
        delay_ms: u64,
        cx: &mut Context<Self>,
    ) {
        let delay_ms = clamp_editor_autosave_delay_ms(delay_ms);
        if self.autosave_mode == mode && self.autosave_delay_ms == delay_ms {
            return;
        }
        self.autosave_mode = mode;
        self.autosave_delay_ms = delay_ms;
        if mode.idle_delay_ms(delay_ms).is_none() {
            self.autosave_generation = self.autosave_generation.wrapping_add(1);
            self._autosave_task = None;
        } else if self.autosave_ready() {
            self.schedule_autosave_if_needed(cx);
        }
        self.mark_dirty(cx);
    }

    /// Trigger an immediate save from `CodeWorkbench` (`Cmd/Ctrl+S`, window/tab
    /// focus-change autosave, or `autosave_before_close`).
    pub fn save_now(&mut self, quiet_autosave: bool, cx: &mut Context<Self>) -> bool {
        self.autosave_generation = self.autosave_generation.wrapping_add(1);
        self._autosave_task = None;
        if quiet_autosave && !self.autosave_ready() {
            return false;
        }
        if self.save_in_flight || self.active_session_id.is_none() {
            return false;
        }
        self.save_document_internal(None, quiet_autosave, cx);
        true
    }

    fn schedule_autosave_if_needed(&mut self, cx: &mut Context<Self>) {
        let Some(delay_ms) = self.autosave_mode.idle_delay_ms(self.autosave_delay_ms) else {
            return;
        };
        if !self.autosave_ready() {
            return;
        }
        self.autosave_generation = self.autosave_generation.wrapping_add(1);
        let generation = self.autosave_generation;
        let timer = cx
            .background_executor()
            .timer(Duration::from_millis(delay_ms));
        self._autosave_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            timer.await;
            let _ = entity.update(cx, |this, cx| {
                if this.autosave_generation != generation {
                    return;
                }
                this._autosave_task = None;
                if this.edit_in_flight || !this.queued_edit_batches.is_empty() {
                    this.schedule_autosave_if_needed(cx);
                    return;
                }
                if this.autosave_ready() {
                    this.save_document_internal(None, true, cx);
                }
            });
        }));
    }

    fn bump_reveal_request(&mut self, anchor: String) {
        self.reveal_serial = self.reveal_serial.wrapping_add(1).max(1);
        self.reveal_request = Some((self.reveal_serial, anchor));
    }

    fn mark_dirty(&mut self, cx: &mut Context<Self>) {
        let current_dirty = self.is_dirty();
        if current_dirty != self.last_emitted_dirty {
            self.last_emitted_dirty = current_dirty;
            cx.emit(OfficeSurfaceEvent::DirtyChanged {
                dirty: current_dirty,
            });
        }
        self.snapshot_dirty = true;
        cx.notify();
    }

    fn start_live_updates_listener(&mut self, cx: &mut Context<Self>) {
        let driver = self.driver.clone();
        let (tx, mut rx) = unbounded::<OfficeDocumentSnapshot>();

        let pump = gpui_tokio::Tokio::spawn(cx, async move {
            match driver {
                OfficeDriver::Backend(facade) => {
                    let Ok(mut sub) = facade.office().subscribe_office_updates() else {
                        return;
                    };
                    while let Ok(Some(snapshot)) = sub.next().await {
                        if tx.unbounded_send(snapshot).is_err() {
                            break;
                        }
                    }
                }
                OfficeDriver::Standalone(svc) => {
                    let mut bcast = svc.subscribe_updates();
                    while let Ok(snapshot) = bcast.recv().await {
                        if tx.unbounded_send(snapshot).is_err() {
                            break;
                        }
                    }
                }
            }
        });

        self._updates_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let _keep_pump_alive = pump;
            while let Some(incoming) = rx.next().await {
                let alive = entity.update(cx, |this, cx| {
                    this.on_live_session_snapshot(incoming, cx);
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    fn on_live_session_snapshot(
        &mut self,
        incoming: OfficeDocumentSnapshot,
        cx: &mut Context<Self>,
    ) {
        if self.active_session_id.as_ref() != Some(&incoming.session_id) {
            return;
        }
        let prev_version = self.document.as_ref().map(|d| d.doc_version.clone());
        let prev_pending = self
            .document
            .as_ref()
            .map(|d| {
                d.proposals
                    .iter()
                    .filter(|p| p.status == OfficeProposalStatus::Pending)
                    .count()
            })
            .unwrap_or(0);
        let next_pending = incoming
            .proposals
            .iter()
            .filter(|p| p.status == OfficeProposalStatus::Pending)
            .count();

        // Auto-open the Proposal Review Drawer when an Agent or Bot stages a new proposal!
        if next_pending > prev_pending {
            self.review_drawer_open = true;
            if let Some(newest_pending) = incoming
                .proposals
                .iter()
                .rev()
                .find(|p| p.status == OfficeProposalStatus::Pending)
            {
                self.selected_proposal_id = Some(newest_pending.proposal_id.clone());
            }
        }

        let version_changed = prev_version.as_deref() != Some(incoming.doc_version.as_str());
        let proposals_changed = next_pending != prev_pending
            || self.document.as_ref().map(|d| d.proposals.len()) != Some(incoming.proposals.len());
        let already_handled_locally =
            self.last_local_applied_version.as_deref() == Some(incoming.doc_version.as_str());

        self.remember_fs_revision(incoming.fs_revision.as_deref());
        self.document = Some(PtrEqArc::new(incoming.clone()));
        self.mark_dirty(cx);

        if proposals_changed || (version_changed && !already_handled_locally) {
            self.rehydrate_current_session(incoming, cx);
        }
    }

    fn open_or_reload(&mut self, instantiate_from_template: bool, cx: &mut Context<Self>) {
        let Some(path) = self.request_path.clone() else {
            return;
        };
        self.generation = self.generation.saturating_add(1).max(1);
        let generation = self.generation;
        self.phase = OfficeContentPhase::Loading;
        self.external_disk_conflict = false;
        self.edit_refusal = None;
        self.busy = true;
        self.mark_dirty(cx);

        let previous_session = self.active_session_id.take();
        let driver = self.driver.clone();
        let workspace_id = self.workspace_id.clone();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            if let Some(old_id) = previous_session {
                let _ = driver.close_session(old_id).await;
            }
            let doc = driver
                .open_session(OpenOfficeSessionRequest {
                    workspace_id,
                    path,
                    instantiate_from_template,
                })
                .await?;
            hydrate_stage_for_snapshot(&driver, doc, 0, 0, None).await
        });

        self._active_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.busy = false;
                match outcome {
                    Ok(Ok(bundle)) => {
                        this.active_session_id = Some(bundle.document.session_id.clone());
                        this.active_page_or_slide = 0;
                        this.active_sheet_index = 0;
                        this.apply_hydrated_bundle(bundle);
                        this.phase = OfficeContentPhase::Ready;
                        if instantiate_from_template {
                            this.status_notice = Some(
                                locale::text(
                                    "Created untitled document from template",
                                    "已基于模板创建未命名新文档",
                                    "已基於範本建立未命名新文件",
                                )
                                .into(),
                            );
                        }
                    }
                    Ok(Err(err)) => {
                        this.phase = OfficeContentPhase::Error {
                            code: err.code,
                            message: err.message,
                        };
                    }
                    Err(_) => {
                        this.phase = OfficeContentPhase::Error {
                            code: "office_task_cancelled".to_owned(),
                            message: locale::text(
                                "Office background task stopped unexpectedly",
                                "办公文档后台任务意外停止",
                                "辦公文件背景任務意外停止",
                            )
                            .to_owned(),
                        };
                    }
                }
                this.mark_dirty(cx);
            });
        }));
    }

    fn rehydrate_current_session(
        &mut self,
        document: OfficeDocumentSnapshot,
        cx: &mut Context<Self>,
    ) {
        self.generation = self.generation.saturating_add(1).max(1);
        let generation = self.generation;
        let driver = self.driver.clone();
        let active_page = self.active_page_or_slide;
        let active_sheet = self.active_sheet_index;
        let preferred_proposal = self.selected_proposal_id.clone();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            hydrate_stage_for_snapshot(
                &driver,
                document,
                active_page,
                active_sheet,
                preferred_proposal,
            )
            .await
        });

        self._active_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let Ok(outcome) = runner.await else {
                return;
            };
            let _ = entity.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.busy = false;
                match outcome {
                    Ok(bundle) => {
                        this.apply_hydrated_bundle(bundle);
                        this.phase = OfficeContentPhase::Ready;
                    }
                    Err(err) => {
                        this.status_notice = Some(format!("{}: {}", err.code, err.message));
                    }
                }
                this.mark_dirty(cx);
            });
        }));
    }

    fn apply_hydrated_bundle(&mut self, bundle: HydratedStageBundle) {
        let pending_exists = bundle
            .document
            .proposals
            .iter()
            .any(|p| p.status == OfficeProposalStatus::Pending);
        if !self.navigator_user_toggled {
            self.navigator_open = matches!(
                bundle.document.engine,
                OfficeEngineFamily::Docx | OfficeEngineFamily::Pptx
            );
        }
        if !bundle.document.access_mode.allows_in_place_save()
            && self.interaction_mode == OfficeInteractionMode::Edit
        {
            self.interaction_mode = OfficeInteractionMode::Read;
        }
        self.document = Some(PtrEqArc::new(bundle.document));
        self.outline = bundle.outline.map(PtrEqArc::new);
        self.rendered_pages = PtrEqArc::from_arc(Arc::from(bundle.rendered_pages));
        self.auto_filter_enabled = bundle
            .xlsx_viewport
            .as_ref()
            .is_some_and(|vp| vp.auto_filter_range.is_some());
        let mut xlsx_viewport = bundle.xlsx_viewport;
        self.xlsx_selection_stats = xlsx_viewport.as_mut().and_then(|vp| {
            vp.selection_stats.take().or_else(|| {
                self.selection
                    .as_ref()
                    .and_then(|sel| compute_viewport_selection_stats(vp, &sel.anchor))
            })
        });
        self.xlsx_viewport = xlsx_viewport.map(PtrEqArc::new);
        self.metafile = bundle.metafile.map(PtrEqArc::new);
        self.selected_proposal_id = bundle.selected_proposal_id;
        self.active_proposal_diff = bundle.proposal_diff.map(PtrEqArc::new);
        if pending_exists && !self.review_drawer_open {
            self.review_drawer_open = true;
        }
        if let Some(rev) = self.document.as_ref().and_then(|d| d.fs_revision.clone()) {
            self.remember_fs_revision(Some(&rev));
        }
        self.docx_pages_stale = false;
    }

    fn load_git_diff(
        &mut self,
        workspace_id: WorkspaceId,
        relative_path: String,
        cx: &mut Context<Self>,
    ) {
        self.generation = self.generation.saturating_add(1).max(1);
        let generation = self.generation;
        self.phase = OfficeContentPhase::Loading;
        self.busy = true;
        self.mark_dirty(cx);

        let previous_session = self.active_session_id.take();
        let driver = self.driver.clone();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            if let Some(old_id) = previous_session {
                let _ = driver.close_session(old_id).await;
            }
            let diff = driver
                .diff_git_file(DiffOfficeGitFileRequest {
                    workspace_id: workspace_id.clone(),
                    path: relative_path.clone(),
                    base_revision: Some("HEAD".to_owned()),
                })
                .await?;
            // Also hydrate the current working-tree pages/slides when the file exists on disk
            // so the `Visual compare` tab has immediate visual previews.
            let working_bundle = match driver
                .open_session(OpenOfficeSessionRequest {
                    workspace_id: Some(workspace_id),
                    path: relative_path,
                    instantiate_from_template: false,
                })
                .await
            {
                Ok(doc) => hydrate_stage_for_snapshot(&driver, doc, 0, 0, None)
                    .await
                    .ok(),
                Err(_) => None,
            };
            Ok::<(OfficeGitDiffSummary, Option<HydratedStageBundle>), BackendError>((
                diff,
                working_bundle,
            ))
        });

        self._active_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.busy = false;
                match outcome {
                    Ok(Ok((diff, bundle))) => {
                        this.git_diff = Some(PtrEqArc::new(diff));
                        if let Some(bundle) = bundle {
                            this.active_session_id = Some(bundle.document.session_id.clone());
                            this.apply_hydrated_bundle(bundle);
                        }
                        this.phase = OfficeContentPhase::Ready;
                    }
                    Ok(Err(err)) => {
                        this.phase = OfficeContentPhase::Error {
                            code: err.code,
                            message: err.message,
                        };
                    }
                    Err(_) => {
                        this.phase = OfficeContentPhase::Error {
                            code: "office_diff_cancelled".to_owned(),
                            message: locale::text(
                                "Office Git diff task stopped unexpectedly",
                                "办公文档 Git 差异任务意外停止",
                                "辦公文件 Git 差異任務意外停止",
                            )
                            .to_owned(),
                        };
                    }
                }
                this.mark_dirty(cx);
            });
        }));
    }

    fn close_document(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.saturating_add(1).max(1);
        self._active_task = None;
        self._updates_task = None;
        self.edit_in_flight = false;
        self.queued_edit_batches.clear();
        if let Some(old_host) = self.nsh_host.take() {
            old_host.nsh_view.read(cx).stop();
        }
        if let Some(session_id) = self.active_session_id.take() {
            let driver = self.driver.clone();
            gpui_tokio::Tokio::spawn(cx, async move {
                let _ = driver.close_session(session_id).await;
            })
            .detach();
        }
        self.document = None;
        self.outline = None;
        self.rendered_pages = PtrEqArc::from_arc(Arc::from([]));
        self.xlsx_viewport = None;
        self.xlsx_selection_stats = None;
        self.metafile = None;
        self.search_results = None;
        self.active_proposal_diff = None;
        self.git_diff = None;
        self.git_base_pages = PtrEqArc::from_arc(Arc::from([]));
        self.selection = None;
        self.selected_proposal_id = None;
        self.phase = OfficeContentPhase::Closed;
        self.mark_dirty(cx);
    }

    fn open_in_system_app(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.local_path.as_ref() else {
            return;
        };
        match spawn_system_open(path) {
            Ok(mut child) => {
                let _ = std::thread::Builder::new()
                    .name("vibex-office-open-reaper".to_owned())
                    .spawn(move || {
                        let _ = child.wait();
                    });
                self.status_notice = Some(
                    locale::text(
                        "Opened in system office application",
                        "已请求系统办公应用打开",
                        "已請求系統辦公應用開啟",
                    )
                    .into(),
                );
            }
            Err(error) => {
                self.status_notice = Some(locale::text_filled(
                    "System open failed: {error}",
                    "系统打开失败：{error}",
                    "系統開啟失敗：{error}",
                    &[("error", error.to_string())],
                ));
            }
        }
        self.mark_dirty(cx);
    }

    fn handle_nsh_command(&mut self, cmd: OfficeUiCommand, cx: &mut Context<Self>) {
        match cmd {
            OfficeUiCommand::SetInteractionMode(mode) => {
                self.interaction_mode = mode;
                self.review_drawer_open = mode == OfficeInteractionMode::Review;
                self.mark_dirty(cx);
            }
            OfficeUiCommand::SetDocxLayout(layout) => {
                self.docx_layout = layout;
                if layout == OfficeDocxViewLayout::PrintPages {
                    if self.docx_pages_stale {
                        self.rendered_pages = PtrEqArc::from_arc(Arc::from([]));
                        self.docx_pages_stale = false;
                    }
                    for idx in 0..4 {
                        self.ensure_page_or_slide_rendered(idx, cx);
                    }
                }
                self.mark_dirty(cx);
            }
            OfficeUiCommand::SetPptxLayout(layout) => {
                self.pptx_layout = layout;
                if layout == OfficePptxViewLayout::Presentation {
                    self.ensure_presentation_slide_crisp(self.active_page_or_slide, cx);
                    self.prewarm_next_pptx_slide(self.active_page_or_slide, cx);
                }
                self.mark_dirty(cx);
            }
            OfficeUiCommand::SetReviewFilter(filter) => {
                self.review_filter = filter;
                self.mark_dirty(cx);
            }
            OfficeUiCommand::ToggleNavigator => {
                self.navigator_user_toggled = true;
                self.navigator_open = !self.navigator_open;
                self.mark_dirty(cx);
            }
            OfficeUiCommand::AddReviewNote {
                anchor,
                target_label,
                text,
            } => {
                let trimmed = text.trim().to_owned();
                if !trimmed.is_empty() {
                    let id = self.next_review_note_id;
                    self.next_review_note_id = self.next_review_note_id.saturating_add(1);
                    self.review_notes.push(OfficeReviewNote {
                        id,
                        anchor,
                        target_label,
                        text: trimmed,
                        page_or_slide: Some(self.active_page_or_slide),
                        sheet_index: Some(self.active_sheet_index),
                    });
                    self.sync_review_notes_arc();
                    self.review_drawer_open = true;
                    self.mark_dirty(cx);
                }
            }
            OfficeUiCommand::RemoveReviewNote(note_id) => {
                let prev_len = self.review_notes.len();
                self.review_notes.retain(|n| n.id != note_id);
                if self.review_notes.len() != prev_len {
                    self.sync_review_notes_arc();
                }
                self.mark_dirty(cx);
            }
            OfficeUiCommand::DispatchReviewNotesToChat {
                summary_instruction,
            } => {
                if !self.review_notes.is_empty() {
                    let mut lines = Vec::with_capacity(self.review_notes.len() + 2);
                    if let Some(intro) = summary_instruction.filter(|s| !s.trim().is_empty()) {
                        lines.push(intro);
                    } else {
                        lines.push(
                            locale::text(
                                "Please address the following anchored review notes as lossless Office edit proposals:",
                                "请根据以下锚定审阅批注为当前文档生成无损修改提案：",
                                "請根據以下錨定審閱註解為目前文件產生無損修改提案：",
                            )
                            .into(),
                        );
                    }
                    for (idx, note) in self.review_notes.iter().enumerate() {
                        let chip = self
                            .format_context_chip(Some(&note.anchor))
                            .unwrap_or_else(|| format!("#{}", note.anchor));
                        lines.push(format!(
                            "{}. {} ({}) — {}",
                            idx + 1,
                            chip,
                            note.target_label,
                            note.text
                        ));
                    }
                    cx.emit(OfficeSurfaceEvent::AskAgentToEdit {
                        workspace_id: self.workspace_id.clone(),
                        prompt: lines.join("\n"),
                    });
                }
            }
            OfficeUiCommand::ToggleReviewDrawer => {
                self.review_drawer_open = !self.review_drawer_open;
                self.mark_dirty(cx);
            }
            OfficeUiCommand::ToggleSpeakerNotes => {
                self.speaker_notes_open = !self.speaker_notes_open;
                self.mark_dirty(cx);
            }
            OfficeUiCommand::ToggleFormFillHighlight => {
                self.form_fill_highlight = !self.form_fill_highlight;
                self.mark_dirty(cx);
            }
            OfficeUiCommand::SetFindOpen(open) => {
                self.find_open = open;
                if !open {
                    self.search_results = None;
                }
                self.mark_dirty(cx);
            }
            OfficeUiCommand::SearchQueryChanged(query) => {
                self.search_query = query.clone();
                self.active_search_hit = 0;
                self.run_search(query, cx);
                self.mark_dirty(cx);
            }
            OfficeUiCommand::StepSearchHit { forward } => {
                let total = self
                    .search_results
                    .as_ref()
                    .map(|s| s.hits.len())
                    .unwrap_or(0);
                if total > 0 {
                    self.active_search_hit = if forward {
                        (self.active_search_hit + 1) % total
                    } else if self.active_search_hit == 0 {
                        total - 1
                    } else {
                        self.active_search_hit - 1
                    };
                    if let Some(hit) = self
                        .search_results
                        .as_ref()
                        .and_then(|s| s.hits.get(self.active_search_hit))
                        .cloned()
                    {
                        self.focus_anchor(&hit.anchor, Some(hit.excerpt), cx);
                    }
                    self.mark_dirty(cx);
                }
            }
            OfficeUiCommand::SetZoomPercent(zoom) => {
                self.zoom_percent = zoom.clamp(50, 300);
                self.mark_dirty(cx);
            }
            OfficeUiCommand::FitZoomWidth => {
                self.zoom_percent = 100;
                self.mark_dirty(cx);
            }
            OfficeUiCommand::FitZoomPage => {
                self.zoom_percent = 85;
                self.mark_dirty(cx);
            }
            OfficeUiCommand::SelectOutlineAnchor(anchor) => {
                self.focus_anchor(&anchor, None, cx);
                self.mark_dirty(cx);
            }
            OfficeUiCommand::SelectPageOrSlide(index) => {
                self.active_page_or_slide = index;
                self.bump_reveal_request(format!("page:{index}"));
                self.ensure_page_or_slide_rendered(index, cx);
                if self.pptx_layout == OfficePptxViewLayout::Presentation {
                    self.ensure_presentation_slide_crisp(index, cx);
                    self.prewarm_next_pptx_slide(index, cx);
                }
                self.mark_dirty(cx);
            }
            OfficeUiCommand::SelectSheet(sheet_index) => {
                self.active_sheet_index = sheet_index;
                self.xlsx_selection_stats = None;
                self.fetch_xlsx_viewport(
                    sheet_index,
                    0,
                    0,
                    INITIAL_XLSX_ROW_WINDOW,
                    INITIAL_XLSX_COL_WINDOW,
                    None,
                    cx,
                );
                self.mark_dirty(cx);
            }
            OfficeUiCommand::SheetViewportChanged {
                sheet_index,
                row_start,
                col_start,
                row_count,
                col_count,
            } => {
                let (current_row_start, current_col_start) = self
                    .xlsx_viewport
                    .as_ref()
                    .map(|v| (v.row_start, v.col_start))
                    .unwrap_or((0, 0));
                if sheet_index != self.active_sheet_index
                    || row_start.abs_diff(current_row_start) >= 18
                    || col_start.abs_diff(current_col_start) >= 6
                {
                    let sel = self.selection.as_ref().map(|s| s.anchor.clone());
                    self.fetch_xlsx_viewport(
                        sheet_index,
                        row_start,
                        col_start,
                        row_count.max(INITIAL_XLSX_ROW_WINDOW),
                        col_count.max(INITIAL_XLSX_COL_WINDOW),
                        sel,
                        cx,
                    );
                }
            }
            OfficeUiCommand::RequestColumnFilterOptions { sheet_index, col } => {
                let (row_start, col_start, row_count, col_count) = self
                    .xlsx_viewport
                    .as_ref()
                    .map(|v| (v.row_start, v.col_start, v.row_count, v.col_count))
                    .unwrap_or((0, 0, INITIAL_XLSX_ROW_WINDOW, INITIAL_XLSX_COL_WINDOW));
                let col_a1 = format!("{}1", vibex_office_ui::xlsx_grid::col_index_to_letters(col));
                self.fetch_xlsx_viewport(
                    sheet_index,
                    row_start,
                    col_start,
                    row_count.max(INITIAL_XLSX_ROW_WINDOW),
                    col_count.max(INITIAL_XLSX_COL_WINDOW),
                    Some(col_a1),
                    cx,
                );
            }
            OfficeUiCommand::SelectAnchor {
                anchor,
                label,
                formula_or_raw,
                editable,
            } => {
                let engine = self.document.as_ref().map(|d| d.engine);
                let seeded_raw = formula_or_raw.or_else(|| self.lookup_cached_anchor_raw(&anchor));
                self.selection = Some(OfficeActiveSelection {
                    anchor: anchor.clone(),
                    label,
                    formula_or_raw: seeded_raw.clone(),
                    editable,
                });
                if matches!(
                    engine,
                    Some(OfficeEngineFamily::Xlsx | OfficeEngineFamily::OdsReadOnly)
                ) {
                    if let Some(vp_arc) = self.xlsx_viewport.as_ref() {
                        if let Some(stats) = compute_viewport_selection_stats(vp_arc, &anchor) {
                            self.xlsx_selection_stats = Some(stats);
                        } else if anchor.contains(':') {
                            self.xlsx_selection_stats = None;
                            self.fetch_xlsx_viewport(
                                self.active_sheet_index,
                                vp_arc.row_start,
                                vp_arc.col_start,
                                vp_arc.row_count,
                                vp_arc.col_count,
                                Some(anchor),
                                cx,
                            );
                        } else {
                            self.xlsx_selection_stats = None;
                        }
                    } else {
                        self.xlsx_selection_stats = None;
                    }
                } else if seeded_raw.is_none()
                    && editable
                    && matches!(
                        engine,
                        Some(OfficeEngineFamily::Docx | OfficeEngineFamily::Pptx)
                    )
                {
                    self.fetch_anchor_raw_text(anchor, cx);
                }
                self.mark_dirty(cx);
            }
            OfficeUiCommand::ClearSelection => {
                self.selection = None;
                self.xlsx_selection_stats = None;
                self.mark_dirty(cx);
            }
            OfficeUiCommand::QuoteSelectionToChat { anchor } => {
                if let Some(chip) = self.format_context_chip(Some(&anchor)) {
                    cx.emit(OfficeSurfaceEvent::QuoteToChat { text: chip });
                }
            }
            OfficeUiCommand::AskAgentToEdit {
                anchor,
                instruction,
            } => {
                if let Some(chip) = self.format_context_chip(Some(&anchor)) {
                    let prompt = format!("{chip}\n{instruction}");
                    cx.emit(OfficeSurfaceEvent::AskAgentToEdit {
                        workspace_id: self.workspace_id.clone(),
                        prompt,
                    });
                }
            }
            OfficeUiCommand::SelectProposal(proposal_id) => {
                self.selected_proposal_id = Some(proposal_id.clone());
                self.fetch_proposal_diff(proposal_id, cx);
                self.mark_dirty(cx);
            }
            OfficeUiCommand::DecideProposal {
                proposal_id,
                decision,
            } => {
                self.decide_proposal(proposal_id, decision, cx);
            }
            OfficeUiCommand::ApplyEdits(operations) => {
                self.apply_direct_edits(operations, cx);
            }
            OfficeUiCommand::CreateBlankDocument(kind) => {
                self.create_blank_document(kind, cx);
            }
            OfficeUiCommand::JumpToCellOrRange(target) => {
                self.jump_to_cell_or_range(&target, cx);
            }
            OfficeUiCommand::StepFormField { forward } => {
                self.step_form_field(forward, cx);
            }
            OfficeUiCommand::Undo => {
                self.step_history(false, cx);
            }
            OfficeUiCommand::Redo => {
                self.step_history(true, cx);
            }
            OfficeUiCommand::Save => {
                self.save_document(None, cx);
            }
            OfficeUiCommand::SaveAs => {
                self.prompt_save_as(cx);
            }
            OfficeUiCommand::SaveMacroFreeCopy => {
                self.prompt_export_artifact(OfficeExportFormat::MacroFreeOoxml, cx);
            }
            OfficeUiCommand::InstantiateFromTemplate => {
                self.open_or_reload(true, cx);
            }
            OfficeUiCommand::UnlockTemplateInPlace => {
                self.unlock_template_in_place(cx);
            }
            OfficeUiCommand::ExportArtifact(format) => {
                self.prompt_export_artifact(format, cx);
            }
            OfficeUiCommand::VerifyIntegrity => {
                self.verify_session_integrity(cx);
            }
            OfficeUiCommand::OpenInSystemApp => {
                self.open_in_system_app(cx);
            }
            OfficeUiCommand::RetryLoad | OfficeUiCommand::ReloadFromDisk => {
                self.open_or_reload(false, cx);
            }
            OfficeUiCommand::KeepCurrentChanges => {
                self.external_disk_conflict = false;
                self.mark_dirty(cx);
            }
            OfficeUiCommand::SaveRefusalAsComment => {
                if let Some(refusal) = self.edit_refusal.take() {
                    let chip = self
                        .format_context_chip(refusal.anchor.as_deref())
                        .unwrap_or_else(|| self.display_title.clone());
                    let prompt = format!(
                        "{chip}\n{}",
                        locale::text_filled(
                            "Please record the following requested change as an advisory review note without altering protected OOXML structures ({code}): {message}",
                            "请将以下修改建议记录为审阅批注，不要改动受保护的 OOXML 结构（{code}）：{message}",
                            "請將以下修改建議記錄為審閱註解，不要更動受保護的 OOXML 結構（{code}）：{message}",
                            &[
                                ("code", refusal.code.clone()),
                                ("message", refusal.message.clone()),
                            ],
                        )
                    );
                    cx.emit(OfficeSurfaceEvent::AskAgentToEdit {
                        workspace_id: self.workspace_id.clone(),
                        prompt,
                    });
                    self.mark_dirty(cx);
                }
            }
            OfficeUiCommand::DismissEditRefusal => {
                self.edit_refusal = None;
                self.mark_dirty(cx);
            }
            OfficeUiCommand::DismissNotice => {
                self.status_notice = None;
                self.mark_dirty(cx);
            }
            OfficeUiCommand::CloseDocument => {
                self.close_document(cx);
            }
            OfficeUiCommand::SetMetafileBackdrop(backdrop) => {
                self.metafile_backdrop = backdrop;
                self.mark_dirty(cx);
            }
            OfficeUiCommand::SetGitDiffTab(tab) => {
                self.git_diff_tab = tab;
                self.mark_dirty(cx);
            }
        }
    }

    fn format_context_chip(&self, anchor: Option<&str>) -> Option<String> {
        let path = self.request_path.clone().or_else(|| {
            self.local_path
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
        })?;
        let ctx = OfficeContextAnchor {
            path,
            anchor: anchor
                .filter(|a| !a.trim().is_empty())
                .map(ToOwned::to_owned),
        };
        Some(ctx.format_chip())
    }

    fn focus_anchor(
        &mut self,
        anchor: &str,
        excerpt_override: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.document.as_ref().cloned() else {
            return;
        };
        let outline_excerpt = self
            .outline
            .as_ref()
            .and_then(|o| o.items.iter().find(|it| it.anchor == anchor))
            .and_then(|it| it.excerpt.clone());
        let label = excerpt_override
            .or_else(|| {
                self.outline
                    .as_ref()
                    .and_then(|o| o.items.iter().find(|it| it.anchor == anchor))
                    .map(|it| it.label.clone())
            })
            .unwrap_or_else(|| anchor.to_owned());

        let editable = doc.access_mode.allows_in_place_save();
        self.selection = Some(OfficeActiveSelection {
            anchor: anchor.to_owned(),
            label,
            formula_or_raw: outline_excerpt.clone(),
            editable,
        });
        self.bump_reveal_request(anchor.to_owned());
        if outline_excerpt.is_none()
            && editable
            && matches!(
                doc.engine,
                OfficeEngineFamily::Docx | OfficeEngineFamily::Pptx
            )
        {
            self.fetch_anchor_raw_text(anchor.to_owned(), cx);
        }

        match doc.engine {
            OfficeEngineFamily::Pptx => {
                if let Some(slide_idx) = parse_slide_index_from_anchor(anchor) {
                    self.active_page_or_slide = slide_idx;
                    self.ensure_page_or_slide_rendered(slide_idx, cx);
                }
            }
            OfficeEngineFamily::Xlsx | OfficeEngineFamily::OdsReadOnly => {
                if let Some((sheet_name, cell_part)) = anchor.split_once('!')
                    && let OfficeFormatSummary::Xlsx(x) = &doc.summary
                    && let Some(idx) = x.sheets.iter().position(|s| s.name == sheet_name)
                {
                    let (r0, c0) = parse_a1_cell_zero_based(cell_part).unwrap_or((0, 0));
                    self.active_sheet_index = idx;
                    self.fetch_xlsx_viewport(
                        idx,
                        r0.saturating_sub(5),
                        c0.saturating_sub(4),
                        INITIAL_XLSX_ROW_WINDOW,
                        INITIAL_XLSX_COL_WINDOW,
                        Some(anchor.to_owned()),
                        cx,
                    );
                }
            }
            OfficeEngineFamily::Docx => {
                if let Some(page_idx) = self
                    .rendered_pages
                    .iter()
                    .find(|p| p.interactive_boxes.iter().any(|b| b.anchor == anchor))
                    .map(|p| p.index)
                {
                    self.active_page_or_slide = page_idx;
                }
            }
            _ => {}
        }
    }

    fn ensure_page_or_slide_rendered(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.rendered_pages.iter().any(|p| p.index == index) {
            return;
        }
        let (Some(session_id), Some(doc)) =
            (self.active_session_id.clone(), self.document.as_ref())
        else {
            return;
        };
        let target = match doc.engine {
            OfficeEngineFamily::Docx => OfficeRenderTarget::DocxPage { page_index: index },
            OfficeEngineFamily::Pptx => OfficeRenderTarget::PptxSlide { slide_index: index },
            _ => return,
        };
        let driver = self.driver.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            driver
                .render_page(RenderOfficePageRequest {
                    session_id,
                    target,
                    scale: DEFAULT_RENDER_SCALE,
                })
                .await
        });
        cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let Ok(Ok(rendered)) = runner.await else {
                return;
            };
            let entry = OfficeRenderedPageEntry::from_rendered(index, &rendered);
            let _ = entity.update(cx, |this, cx| {
                let mut next = this.rendered_pages.iter().cloned().collect::<Vec<_>>();
                next.retain(|p| p.index != index);
                next.push(entry);
                next.sort_by_key(|p| p.index);
                this.rendered_pages = PtrEqArc::from_arc(Arc::from(next));
                this.mark_dirty(cx);
            });
        })
        .detach();
    }

    fn prewarm_next_pptx_slide(&mut self, current_index: usize, cx: &mut Context<Self>) {
        let Some(doc) = self.document.as_ref() else {
            return;
        };
        if let OfficeFormatSummary::Pptx(p) = &doc.summary {
            let next_idx = current_index + 1;
            if next_idx < p.slide_count {
                self.ensure_page_or_slide_rendered(next_idx, cx);
            }
        }
    }

    fn ensure_presentation_slide_crisp(&mut self, index: usize, cx: &mut Context<Self>) {
        let (Some(session_id), Some(doc)) =
            (self.active_session_id.clone(), self.document.as_ref())
        else {
            return;
        };
        let OfficeFormatSummary::Pptx(p) = &doc.summary else {
            return;
        };
        if index >= p.slide_count {
            return;
        }
        if let Some(existing) = self.rendered_pages.iter().find(|p| p.index == index) {
            let target_min_w = ((existing.page_width_pt * 1.9).round() as u32).min(2400);
            if existing.width_px >= target_min_w {
                return;
            }
        }
        let expected_sid = session_id.clone();
        let driver = self.driver.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            driver
                .render_page(RenderOfficePageRequest {
                    session_id,
                    target: OfficeRenderTarget::PptxSlide { slide_index: index },
                    scale: PRESENTATION_RENDER_SCALE,
                })
                .await
        });
        cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let Ok(Ok(rendered)) = runner.await else {
                return;
            };
            let entry = OfficeRenderedPageEntry::from_rendered(index, &rendered);
            let _ = entity.update(cx, |this, cx| {
                if this.active_session_id.as_ref() != Some(&expected_sid) {
                    return;
                }
                let mut next = this.rendered_pages.iter().cloned().collect::<Vec<_>>();
                next.retain(|p| p.index != index);
                next.push(entry);
                next.sort_by_key(|p| p.index);
                this.rendered_pages = PtrEqArc::from_arc(Arc::from(next));
                this.mark_dirty(cx);
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn fetch_xlsx_viewport(
        &mut self,
        sheet_index: usize,
        row_start: u32,
        col_start: u32,
        row_count: u32,
        col_count: u32,
        selection_range_a1: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self.active_session_id.clone() else {
            return;
        };
        let (clamped_rows, clamped_cols) = clamp_xlsx_viewport_dimensions(row_count, col_count);
        let driver = self.driver.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            driver
                .read_xlsx_viewport(ReadXlsxViewportRequest {
                    session_id,
                    sheet_index,
                    row_start,
                    col_start,
                    row_count: clamped_rows,
                    col_count: clamped_cols,
                    selection_range_a1,
                })
                .await
        });
        cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let Ok(outcome) = runner.await else {
                return;
            };
            let _ = entity.update(cx, |this, cx| match outcome {
                Ok(mut viewport) => {
                    if this.active_sheet_index == viewport.sheet_index {
                        let stats = viewport.selection_stats.take().or_else(|| {
                            this.selection.as_ref().and_then(|sel| {
                                compute_viewport_selection_stats(&viewport, &sel.anchor)
                            })
                        });
                        this.xlsx_selection_stats = stats;
                        if let Some(sel) = this.selection.as_mut()
                            && let Some((r, c)) = parse_a1_cell_zero_based(
                                sel.anchor.split(':').next().unwrap_or(&sel.anchor),
                            )
                            && let Some(found) = viewport
                                .cells
                                .iter()
                                .find(|cell| cell.row == r && cell.col == c)
                        {
                            sel.formula_or_raw = found
                                .formula
                                .clone()
                                .or_else(|| {
                                    (!found.raw_input.is_empty()).then(|| found.raw_input.clone())
                                })
                                .or_else(|| {
                                    (!found.display_value.is_empty())
                                        .then(|| found.display_value.clone())
                                });
                        }
                        this.auto_filter_enabled = viewport.auto_filter_range.is_some();
                        this.xlsx_viewport = Some(PtrEqArc::new(viewport));
                        this.mark_dirty(cx);
                    }
                }
                Err(err) => {
                    this.status_notice = Some(format!("{}: {}", err.code, err.message));
                    this.mark_dirty(cx);
                }
            });
        })
        .detach();
    }

    fn run_search(&mut self, query: String, cx: &mut Context<Self>) {
        let trimmed = query.trim().to_owned();
        if trimmed.is_empty() {
            self.search_results = None;
            return;
        }
        let Some(session_id) = self.active_session_id.clone() else {
            return;
        };
        let driver = self.driver.clone();
        let expected_query = query;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            driver
                .search_document(SearchOfficeDocumentRequest {
                    session_id,
                    query: trimmed,
                    case_sensitive: false,
                    limit: 100,
                })
                .await
        });
        cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let Ok(Ok(results)) = runner.await else {
                return;
            };
            let _ = entity.update(cx, |this, cx| {
                if this.search_query == expected_query {
                    if let Some(first) = results.hits.first().cloned() {
                        this.focus_anchor(&first.anchor, Some(first.excerpt), cx);
                    }
                    this.search_results = Some(PtrEqArc::new(results));
                    this.mark_dirty(cx);
                }
            });
        })
        .detach();
    }

    fn fetch_proposal_diff(&mut self, proposal_id: OfficeProposalId, cx: &mut Context<Self>) {
        let (Some(session_id), Some(doc)) =
            (self.active_session_id.clone(), self.document.as_ref())
        else {
            return;
        };
        let Some(target) = default_render_target_for_proposal(
            doc,
            &proposal_id,
            self.active_page_or_slide,
            self.active_sheet_index,
        ) else {
            self.active_proposal_diff = None;
            return;
        };
        let driver = self.driver.clone();
        let pid = proposal_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            driver
                .render_proposal_diff(RenderOfficeProposalDiffRequest {
                    session_id,
                    proposal_id: pid,
                    target,
                    scale: DEFAULT_RENDER_SCALE,
                })
                .await
        });
        cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let Ok(Ok(diff)) = runner.await else {
                return;
            };
            let prepared = OfficePreparedProposalDiff::from_render(&diff);
            let _ = entity.update(cx, |this, cx| {
                if this.selected_proposal_id.as_ref() == Some(&proposal_id) {
                    this.active_proposal_diff = Some(PtrEqArc::new(prepared));
                    this.mark_dirty(cx);
                }
            });
        })
        .detach();
    }

    fn decide_proposal(
        &mut self,
        proposal_id: OfficeProposalId,
        decision: OfficeProposalDecision,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self.active_session_id.clone() else {
            return;
        };
        self.busy = true;
        self.mark_dirty(cx);
        let driver = self.driver.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            driver
                .decide_proposal(DecideOfficeProposalRequest {
                    session_id,
                    proposal_id,
                    decision,
                })
                .await
        });
        cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.busy = false;
                match outcome {
                    Ok(Ok(next_doc)) => {
                        this.last_local_applied_version = Some(next_doc.doc_version.clone());
                        this.rehydrate_current_session(next_doc, cx);
                        this.schedule_autosave_if_needed(cx);
                    }
                    Ok(Err(err)) => {
                        this.status_notice = Some(format!("{}: {}", err.code, err.message));
                    }
                    Err(_) => {}
                }
                this.mark_dirty(cx);
            });
        })
        .detach();
    }

    fn fetch_anchor_raw_text(&mut self, anchor: String, cx: &mut Context<Self>) {
        let Some(session_id) = self.active_session_id.clone() else {
            return;
        };
        let driver = self.driver.clone();
        let target_anchor = anchor.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            driver
                .read_content(OfficeReadContentRequest {
                    session_id,
                    anchor: Some(target_anchor),
                    max_chars: Some(8192),
                })
                .await
        });
        cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let Ok(Ok(resp)) = runner.await else {
                return;
            };
            let _ = entity.update(cx, |this, cx| {
                if let Some(sel) = this.selection.as_mut()
                    && sel.anchor == anchor
                {
                    sel.formula_or_raw = Some(resp.content);
                    this.mark_dirty(cx);
                }
            });
        })
        .detach();
    }

    fn lookup_cached_anchor_raw(&self, anchor: &str) -> Option<String> {
        if let Some(outline) = self.outline.as_ref() {
            for block in &outline.docx_blocks {
                match block {
                    vibex_core::OfficeDocxFlowBlock::Paragraph {
                        anchor: a, text, ..
                    } if a == anchor => {
                        return Some(text.clone());
                    }
                    vibex_core::OfficeDocxFlowBlock::Table { rows, .. } => {
                        for row in rows {
                            for cell in row {
                                if cell.para_anchor.as_deref() == Some(anchor) {
                                    return Some(cell.text.clone());
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            if let Some(it) = outline.items.iter().find(|it| it.anchor == anchor)
                && it.excerpt.is_some()
            {
                return it.excerpt.clone();
            }
        }
        if let Some(vp) = self.xlsx_viewport.as_ref()
            && let Some((r, c)) =
                parse_a1_cell_zero_based(anchor.split(':').next().unwrap_or(anchor))
            && let Some(cell) = vp.cells.iter().find(|cell| cell.row == r && cell.col == c)
        {
            return cell
                .formula
                .clone()
                .or_else(|| (!cell.raw_input.is_empty()).then(|| cell.raw_input.clone()))
                .or_else(|| (!cell.display_value.is_empty()).then(|| cell.display_value.clone()));
        }
        None
    }

    fn apply_direct_edits(&mut self, operations: Vec<OfficeEditOperation>, cx: &mut Context<Self>) {
        if operations.is_empty() {
            return;
        }
        for op in &operations {
            if let OfficeEditOperation::XlsxSetAutoFilter { enabled, .. } = op {
                self.auto_filter_enabled = *enabled;
            }
        }
        self.edit_refusal = None;
        self.queued_edit_batches.push_back(operations);
        if !self.edit_in_flight {
            self.pump_next_edit_batch(cx);
        }
    }

    fn pump_next_edit_batch(&mut self, cx: &mut Context<Self>) {
        if self.edit_in_flight {
            return;
        }
        let Some(operations) = self.queued_edit_batches.pop_front() else {
            return;
        };
        let (Some(session_id), Some(expect_version), Some(engine)) = (
            self.active_session_id.clone(),
            self.document.as_ref().map(|d| d.doc_version.clone()),
            self.document.as_ref().map(|d| d.engine),
        ) else {
            self.queued_edit_batches.clear();
            return;
        };

        self.edit_in_flight = true;

        let deleting_sheet = operations
            .iter()
            .any(|op| matches!(op, OfficeEditOperation::XlsxDeleteSheet { .. }));
        let adding_sheet = operations
            .iter()
            .any(|op| matches!(op, OfficeEditOperation::XlsxAddSheet { .. }));
        let duplicated_from_sheet = operations.iter().find_map(|op| match op {
            OfficeEditOperation::XlsxDuplicateSheet { sheet_index, .. } => Some(*sheet_index),
            _ => None,
        });
        let moved_sheet = operations.iter().find_map(|op| match op {
            OfficeEditOperation::XlsxMoveSheet {
                from_index,
                to_index,
            } => Some((*from_index, *to_index)),
            _ => None,
        });
        let renaming_sheet = operations
            .iter()
            .any(|op| matches!(op, OfficeEditOperation::XlsxRenameSheet { .. }));
        let slide_topology_changed = operations.iter().any(|op| {
            matches!(
                op,
                OfficeEditOperation::PptxInsertSlide { .. }
                    | OfficeEditOperation::PptxDuplicateSlide { .. }
                    | OfficeEditOperation::PptxDeleteSlide { .. }
                    | OfficeEditOperation::PptxMoveSlide { .. }
                    | OfficeEditOperation::ReplaceDocumentText { .. }
            )
        });
        let moved_to_slide = operations.iter().find_map(|op| match op {
            OfficeEditOperation::PptxMoveSlide { to_index, .. } => Some(*to_index),
            _ => None,
        });
        let affected_slide = operations
            .iter()
            .find_map(|op| match op {
                OfficeEditOperation::PptxSetSlideNotes { slide_index, .. }
                | OfficeEditOperation::PptxSetSlideBackground { slide_index, .. }
                | OfficeEditOperation::PptxReplaceShapeText { slide_index, .. }
                | OfficeEditOperation::PptxAddTextBox { slide_index, .. }
                | OfficeEditOperation::PptxAddComment { slide_index, .. }
                | OfficeEditOperation::PptxPatchShapeStyle { slide_index, .. }
                | OfficeEditOperation::PptxAddPresetShape { slide_index, .. }
                | OfficeEditOperation::PptxInsertImage { slide_index, .. }
                | OfficeEditOperation::PptxInsertTable { slide_index, .. }
                | OfficeEditOperation::PptxEditTableCell { slide_index, .. }
                | OfficeEditOperation::PptxModifyTableStructure { slide_index, .. }
                | OfficeEditOperation::PptxSetSlideLayout { slide_index, .. }
                | OfficeEditOperation::PptxSetSlideHidden { slide_index, .. }
                | OfficeEditOperation::PptxAlignShapes { slide_index, .. }
                | OfficeEditOperation::PptxTransformShape { slide_index, .. }
                | OfficeEditOperation::PptxDeleteShape { slide_index, .. }
                | OfficeEditOperation::PptxDuplicateShape { slide_index, .. }
                | OfficeEditOperation::PptxReorderShape { slide_index, .. } => Some(*slide_index),
                _ => None,
            })
            .unwrap_or(self.active_page_or_slide);

        let docx_in_print_pages = self.docx_layout == OfficeDocxViewLayout::PrintPages;
        let active_page = self.active_page_or_slide;
        let cur_sheet_idx = self.active_sheet_index;
        let (vp_row_start, vp_col_start, mut vp_row_count, mut vp_col_count) = self
            .xlsx_viewport
            .as_ref()
            .map(|v| (v.row_start, v.col_start, v.row_count, v.col_count))
            .unwrap_or((0, 0, INITIAL_XLSX_ROW_WINDOW, INITIAL_XLSX_COL_WINDOW));
        let sel_anchor = self.selection.as_ref().map(|s| s.anchor.clone());
        let filtered_col = operations.iter().find_map(|op| match op {
            OfficeEditOperation::XlsxFilterColumnValues { col, .. } => Some(*col),
            _ => None,
        });
        let row_visibility_changed = filtered_col.is_some()
            || operations.iter().any(|op| {
                matches!(
                    op,
                    OfficeEditOperation::XlsxSetRowsHidden { .. }
                        | OfficeEditOperation::XlsxSetAutoFilter { .. }
                )
            });
        let freeze_has_cols = operations.iter().any(|op| {
            matches!(
                op,
                OfficeEditOperation::XlsxSetFreezePanes { frozen_cols, .. } if *frozen_cols > 0
            )
        });
        let effective_vp_col_start = if freeze_has_cols && vp_col_start > 0 {
            vp_col_count = (vp_col_start + vp_col_count).min(64);
            0
        } else {
            vp_col_start
        };
        let expand_for_range_op = operations.iter().any(|op| {
            matches!(
                op,
                OfficeEditOperation::XlsxSetRangeInputs { .. }
                    | OfficeEditOperation::XlsxSetRangeValues { .. }
                    | OfficeEditOperation::XlsxApplyFormat { .. }
                    | OfficeEditOperation::XlsxMoveRange { .. }
                    | OfficeEditOperation::XlsxFillRange { .. }
                    | OfficeEditOperation::XlsxRemoveDuplicates { .. }
                    | OfficeEditOperation::XlsxSortRangeMulti { .. }
                    | OfficeEditOperation::XlsxSplitTextToColumns { .. }
                    | OfficeEditOperation::XlsxSetDataValidation { .. }
                    | OfficeEditOperation::XlsxInsertChart { .. }
            )
        });
        if expand_for_range_op
            && let Some(anchor) = sel_anchor.as_deref()
            && let Some((_, _, r2, c2)) = vibex_office_ui::parse_a1_range_zero_based(anchor)
        {
            if r2 >= vp_row_start {
                vp_row_count = vp_row_count.max((r2 - vp_row_start + 8).min(160));
            }
            if c2 >= effective_vp_col_start {
                vp_col_count = vp_col_count.max((c2 - effective_vp_col_start + 4).min(64));
            }
        }
        let vp_col_start = effective_vp_col_start;
        let driver = self.driver.clone();

        struct IncrementalEditPatch {
            outcome: OfficeEditOutcome,
            next_doc: Option<OfficeDocumentSnapshot>,
            next_outline: Option<OfficeOutlinePage>,
            replaced_all_pages: Option<Vec<OfficeRenderedPageEntry>>,
            single_page_update: Option<OfficeRenderedPageEntry>,
            next_xlsx_viewport: Option<OfficeSheetViewport>,
            next_sheet_index: usize,
            next_page_or_slide: usize,
        }

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let mut outcome = driver
                .apply_edits(ApplyOfficeEditsRequest {
                    session_id: session_id.clone(),
                    edit: OfficeEditRequest {
                        expect_version,
                        operations: operations.clone(),
                    },
                })
                .await?;

            // Transparent single-shot recovery if an asynchronous live snapshot or prior op
            // advanced `doc_version` by the time this local UI command arrived.
            if !outcome.applied
                && outcome
                    .refusal
                    .as_ref()
                    .is_some_and(|r| r.code == vibex_core::office_codes::STALE_VERSION)
                && let Ok(fresh_doc) = driver.get_session(session_id.clone()).await
            {
                outcome = driver
                    .apply_edits(ApplyOfficeEditsRequest {
                        session_id: session_id.clone(),
                        edit: OfficeEditRequest {
                            expect_version: fresh_doc.doc_version,
                            operations,
                        },
                    })
                    .await?;
            }

            if !outcome.applied {
                return Ok::<IncrementalEditPatch, BackendError>(IncrementalEditPatch {
                    outcome,
                    next_doc: None,
                    next_outline: None,
                    replaced_all_pages: None,
                    single_page_update: None,
                    next_xlsx_viewport: None,
                    next_sheet_index: cur_sheet_idx,
                    next_page_or_slide: active_page,
                });
            }

            let next_doc = driver.get_session(session_id.clone()).await?;
            let mut next_outline = None;
            let mut replaced_all_pages = None;
            let mut single_page_update = None;
            let mut next_xlsx_viewport = None;
            let mut next_sheet_index = cur_sheet_idx;
            let mut next_page_or_slide = active_page;

            match engine {
                OfficeEngineFamily::Docx => {
                    next_outline = driver
                        .read_outline(ReadOfficeOutlineRequest {
                            session_id: session_id.clone(),
                            cursor: 0,
                            limit: INITIAL_OUTLINE_LIMIT,
                        })
                        .await
                        .ok();
                    if docx_in_print_pages
                        && let Ok(img) = driver
                            .render_page(RenderOfficePageRequest {
                                session_id,
                                target: OfficeRenderTarget::DocxPage {
                                    page_index: active_page,
                                },
                                scale: DEFAULT_RENDER_SCALE,
                            })
                            .await
                    {
                        single_page_update =
                            Some(OfficeRenderedPageEntry::from_rendered(active_page, &img));
                    }
                }
                OfficeEngineFamily::Pptx => {
                    if let OfficeFormatSummary::Pptx(p) = &next_doc.summary
                        && p.slide_count > 0
                    {
                        next_page_or_slide =
                            moved_to_slide.unwrap_or(active_page).min(p.slide_count - 1);
                    }
                    next_outline = driver
                        .read_outline(ReadOfficeOutlineRequest {
                            session_id: session_id.clone(),
                            cursor: 0,
                            limit: INITIAL_OUTLINE_LIMIT,
                        })
                        .await
                        .ok();
                    if slide_topology_changed {
                        let slide_total = match &next_doc.summary {
                            OfficeFormatSummary::Pptx(p) => p.slide_count,
                            _ => 1,
                        };
                        let mut pages = Vec::new();
                        for idx in 0..slide_total.min(12) {
                            if let Ok(img) = driver
                                .render_page(RenderOfficePageRequest {
                                    session_id: session_id.clone(),
                                    target: OfficeRenderTarget::PptxSlide { slide_index: idx },
                                    scale: DEFAULT_RENDER_SCALE,
                                })
                                .await
                            {
                                pages.push(OfficeRenderedPageEntry::from_rendered(idx, &img));
                            }
                        }
                        replaced_all_pages = Some(pages);
                    } else {
                        let target_idx = affected_slide.min(next_page_or_slide.max(affected_slide));
                        if let Ok(img) = driver
                            .render_page(RenderOfficePageRequest {
                                session_id,
                                target: OfficeRenderTarget::PptxSlide {
                                    slide_index: target_idx,
                                },
                                scale: DEFAULT_RENDER_SCALE,
                            })
                            .await
                        {
                            single_page_update =
                                Some(OfficeRenderedPageEntry::from_rendered(target_idx, &img));
                        }
                    }
                }
                OfficeEngineFamily::Xlsx | OfficeEngineFamily::OdsReadOnly => {
                    if let OfficeFormatSummary::Xlsx(x) = &next_doc.summary {
                        if let Some(src_idx) = duplicated_from_sheet
                            && !x.sheets.is_empty()
                        {
                            next_sheet_index = (src_idx + 1).min(x.sheets.len() - 1);
                        } else if let Some((from_idx, to_idx)) = moved_sheet
                            && !x.sheets.is_empty()
                        {
                            if cur_sheet_idx == from_idx {
                                next_sheet_index = to_idx.min(x.sheets.len() - 1);
                            } else if from_idx < cur_sheet_idx && to_idx >= cur_sheet_idx {
                                next_sheet_index = cur_sheet_idx.saturating_sub(1);
                            } else if from_idx > cur_sheet_idx && to_idx <= cur_sheet_idx {
                                next_sheet_index = (cur_sheet_idx + 1).min(x.sheets.len() - 1);
                            }
                        } else if adding_sheet && !x.sheets.is_empty() {
                            next_sheet_index = x.sheets.len() - 1;
                        } else if deleting_sheet && !x.sheets.is_empty() {
                            next_sheet_index = cur_sheet_idx.min(x.sheets.len() - 1);
                        }
                    }
                    if adding_sheet
                        || deleting_sheet
                        || renaming_sheet
                        || duplicated_from_sheet.is_some()
                        || moved_sheet.is_some()
                    {
                        next_outline = driver
                            .read_outline(ReadOfficeOutlineRequest {
                                session_id: session_id.clone(),
                                cursor: 0,
                                limit: INITIAL_OUTLINE_LIMIT,
                            })
                            .await
                            .ok();
                    }
                    let (r_start, c_start) = if next_sheet_index != cur_sheet_idx {
                        (0, 0)
                    } else if row_visibility_changed {
                        (0, vp_col_start)
                    } else {
                        (vp_row_start, vp_col_start)
                    };
                    let vp_selection_anchor = filtered_col
                        .map(|c| {
                            format!("{}1", vibex_office_ui::xlsx_grid::col_index_to_letters(c))
                        })
                        .or(sel_anchor);
                    let (clamped_rows, clamped_cols) =
                        clamp_xlsx_viewport_dimensions(vp_row_count, vp_col_count);
                    next_xlsx_viewport = driver
                        .read_xlsx_viewport(ReadXlsxViewportRequest {
                            session_id,
                            sheet_index: next_sheet_index,
                            row_start: r_start,
                            col_start: c_start,
                            row_count: clamped_rows,
                            col_count: clamped_cols,
                            selection_range_a1: vp_selection_anchor,
                        })
                        .await
                        .ok();
                }
                _ => {}
            }

            Ok(IncrementalEditPatch {
                outcome,
                next_doc: Some(next_doc),
                next_outline,
                replaced_all_pages,
                single_page_update,
                next_xlsx_viewport,
                next_sheet_index,
                next_page_or_slide,
            })
        });

        cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let result = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.edit_in_flight = false;
                match result {
                    Ok(Ok(patch)) => {
                        if let Some(refusal) = patch.outcome.refusal {
                            this.edit_refusal = Some(refusal);
                            this.queued_edit_batches.clear();
                        } else if let Some(next_doc) = patch.next_doc {
                            this.last_local_applied_version = Some(next_doc.doc_version.clone());
                            this.remember_fs_revision(next_doc.fs_revision.as_deref());
                            this.active_sheet_index = patch.next_sheet_index;
                            this.active_page_or_slide = patch.next_page_or_slide;

                            if next_doc.engine == OfficeEngineFamily::Docx
                                && this.docx_layout == OfficeDocxViewLayout::AdaptiveFlow
                            {
                                this.docx_pages_stale = true;
                            }

                            this.document = Some(PtrEqArc::new(next_doc));
                            if let Some(outline) = patch.next_outline {
                                this.outline = Some(PtrEqArc::new(outline));
                            }
                            if let Some(all_pages) = patch.replaced_all_pages {
                                this.rendered_pages = PtrEqArc::from_arc(Arc::from(all_pages));
                            } else if let Some(updated_page) = patch.single_page_update {
                                let mut next_pages =
                                    this.rendered_pages.iter().cloned().collect::<Vec<_>>();
                                if let Some(slot) = next_pages
                                    .iter_mut()
                                    .find(|p| p.index == updated_page.index)
                                {
                                    *slot = updated_page;
                                } else {
                                    next_pages.push(updated_page);
                                    next_pages.sort_by_key(|p| p.index);
                                }
                                this.rendered_pages = PtrEqArc::from_arc(Arc::from(next_pages));
                            }
                            if let Some(mut vp) = patch.next_xlsx_viewport {
                                this.auto_filter_enabled = vp.auto_filter_range.is_some();
                                this.xlsx_selection_stats =
                                    vp.selection_stats.take().or_else(|| {
                                        this.selection.as_ref().and_then(|sel| {
                                            compute_viewport_selection_stats(&vp, &sel.anchor)
                                        })
                                    });
                                this.xlsx_viewport = Some(PtrEqArc::new(vp));
                            }

                            // Synchronously refresh active selection raw value from updated cache.
                            let cached_raw = this
                                .selection
                                .as_ref()
                                .and_then(|s| this.lookup_cached_anchor_raw(&s.anchor));
                            if let (Some(sel), Some(raw)) = (this.selection.as_mut(), cached_raw) {
                                sel.formula_or_raw = Some(raw);
                            }
                            if this.find_open && !this.search_query.trim().is_empty() {
                                this.run_search(this.search_query.clone(), cx);
                            }
                        }
                    }
                    Ok(Err(err)) => {
                        this.status_notice = Some(format!("{}: {}", err.code, err.message));
                        this.queued_edit_batches.clear();
                    }
                    Err(_) => {
                        this.queued_edit_batches.clear();
                    }
                }
                this.mark_dirty(cx);
                if !this.queued_edit_batches.is_empty() {
                    this.pump_next_edit_batch(cx);
                } else {
                    this.schedule_autosave_if_needed(cx);
                }
            });
        })
        .detach();
    }

    fn create_blank_document(&mut self, kind: OfficeCreateKind, cx: &mut Context<Self>) {
        self.generation = self.generation.saturating_add(1).max(1);
        let generation = self.generation;
        self.phase = OfficeContentPhase::Loading;
        self.external_disk_conflict = false;
        self.edit_refusal = None;
        self.selection = None;
        self.xlsx_selection_stats = None;
        self.busy = true;
        self.display_title = match kind {
            OfficeCreateKind::Docx => "Untitled.docx".to_owned(),
            OfficeCreateKind::Xlsx => "Untitled.xlsx".to_owned(),
            OfficeCreateKind::Pptx => "Untitled.pptx".to_owned(),
        };
        self.request_path = None;
        self.local_path = None;
        self.navigator_user_toggled = false;
        if !self.review_notes.is_empty() {
            self.review_notes.clear();
            self.sync_review_notes_arc();
        }
        self.mark_dirty(cx);

        let previous_session = self.active_session_id.take();
        let driver = self.driver.clone();
        let workspace_id = self.workspace_id.clone();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            if let Some(old_id) = previous_session {
                let _ = driver.close_session(old_id).await;
            }
            let doc = driver
                .create_document(CreateOfficeDocumentRequest {
                    workspace_id,
                    kind,
                    template_path: None,
                })
                .await?;
            hydrate_stage_for_snapshot(&driver, doc, 0, 0, None).await
        });

        self._active_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.busy = false;
                match outcome {
                    Ok(Ok(bundle)) => {
                        this.active_session_id = Some(bundle.document.session_id.clone());
                        this.active_page_or_slide = 0;
                        this.active_sheet_index = 0;
                        this.apply_hydrated_bundle(bundle);
                        this.phase = OfficeContentPhase::Ready;
                    }
                    Ok(Err(err)) => {
                        this.phase = OfficeContentPhase::Error {
                            code: err.code,
                            message: err.message,
                        };
                    }
                    Err(_) => {}
                }
                this.mark_dirty(cx);
            });
        }));
    }

    fn jump_to_cell_or_range(&mut self, raw_target: &str, cx: &mut Context<Self>) {
        let Some(doc) = self.document.as_ref().cloned() else {
            return;
        };
        let trimmed = raw_target.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut sheet_idx = self.active_sheet_index;
        let cell_part = if let Some((sheet_name, cell)) = trimmed.split_once('!') {
            if let OfficeFormatSummary::Xlsx(x) = &doc.summary
                && let Some(found) = x
                    .sheets
                    .iter()
                    .position(|s| s.name.eq_ignore_ascii_case(sheet_name.trim()))
            {
                sheet_idx = found;
            }
            cell.trim().to_ascii_uppercase()
        } else {
            trimmed.to_ascii_uppercase()
        };
        let sheet_name = match &doc.summary {
            OfficeFormatSummary::Xlsx(x) => x
                .sheets
                .get(sheet_idx)
                .map(|s| s.name.clone())
                .unwrap_or_else(|| "Sheet1".to_owned()),
            OfficeFormatSummary::Ods(o) => o
                .sheet_names
                .get(sheet_idx)
                .cloned()
                .unwrap_or_else(|| "Sheet1".to_owned()),
            _ => return,
        };
        let (row_zero_based, col_zero_based) =
            parse_a1_cell_zero_based(cell_part.split(':').next().unwrap_or(&cell_part))
                .unwrap_or((0, 0));
        let row_start = row_zero_based.saturating_sub(5);
        let col_start = col_zero_based.saturating_sub(4);
        let full_anchor = format!("{sheet_name}!{cell_part}");
        self.active_sheet_index = sheet_idx;
        self.selection = Some(OfficeActiveSelection {
            anchor: full_anchor.clone(),
            label: full_anchor.clone(),
            formula_or_raw: None,
            editable: doc.access_mode.allows_in_place_save(),
        });
        self.fetch_xlsx_viewport(
            sheet_idx,
            row_start,
            col_start,
            INITIAL_XLSX_ROW_WINDOW,
            INITIAL_XLSX_COL_WINDOW,
            Some(full_anchor),
            cx,
        );
        self.mark_dirty(cx);
    }

    fn step_form_field(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(outline) = self.outline.as_ref() else {
            return;
        };
        let controls: Vec<String> = outline
            .items
            .iter()
            .filter(|n| n.anchor.starts_with("sdt:"))
            .map(|n| n.anchor.clone())
            .collect();
        if controls.is_empty() {
            return;
        }
        let cur_pos = self
            .selection
            .as_ref()
            .and_then(|sel| controls.iter().position(|a| a == &sel.anchor));
        let next_idx = match cur_pos {
            Some(i) if forward => (i + 1) % controls.len(),
            Some(0) => controls.len() - 1,
            Some(i) => i - 1,
            None => 0,
        };
        let next_anchor = controls[next_idx].clone();
        self.focus_anchor(&next_anchor, None, cx);
        self.mark_dirty(cx);
    }

    fn step_history(&mut self, redo: bool, cx: &mut Context<Self>) {
        let Some(session_id) = self.active_session_id.clone() else {
            return;
        };
        self.busy = true;
        self.mark_dirty(cx);
        let driver = self.driver.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            driver
                .step_history(StepOfficeHistoryRequest { session_id, redo })
                .await
        });
        cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.busy = false;
                if let Ok(Ok(next_doc)) = outcome {
                    this.last_local_applied_version = Some(next_doc.doc_version.clone());
                    this.rehydrate_current_session(next_doc, cx);
                    this.schedule_autosave_if_needed(cx);
                }
                this.mark_dirty(cx);
            });
        })
        .detach();
    }

    fn unlock_template_in_place(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.active_session_id.clone() else {
            return;
        };
        self.busy = true;
        self.mark_dirty(cx);
        let driver = self.driver.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            driver
                .unlock_template(UnlockOfficeTemplateRequest { session_id })
                .await
        });
        cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.busy = false;
                if let Ok(Ok(next_doc)) = outcome {
                    this.document = Some(PtrEqArc::new(next_doc));
                    this.status_notice = Some(
                        locale::text(
                            "Template source unlocked for in-place editing",
                            "已切换为模板源文件原地编辑模式",
                            "已切換為範本原始檔原地編輯模式",
                        )
                        .into(),
                    );
                }
                this.mark_dirty(cx);
            });
        })
        .detach();
    }

    fn verify_session_integrity(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.active_session_id.clone() else {
            return;
        };
        self.busy = true;
        self.mark_dirty(cx);
        let driver = self.driver.clone();
        let runner =
            gpui_tokio::Tokio::spawn(cx, async move { driver.verify_session(session_id).await });
        cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.busy = false;
                if let Ok(Ok(report)) = outcome {
                    this.status_notice = Some(locale::text_filled(
                        "Lossless check passed ({identical}/{total} untouched ZIP parts identical)",
                        "无损校验通过（{identical}/{total} 个未触碰条目字节一致）",
                        "無損驗證通過（{identical}/{total} 個未觸碰項目位元組一致）",
                        &[
                            ("identical", report.untouched_identical_parts.to_string()),
                            ("total", report.total_source_parts.to_string()),
                        ],
                    ));
                }
                this.mark_dirty(cx);
            });
        })
        .detach();
    }

    fn save_document(&mut self, target_path: Option<String>, cx: &mut Context<Self>) {
        self.save_document_internal(target_path, false, cx);
    }

    fn save_document_internal(
        &mut self,
        target_path: Option<String>,
        quiet_autosave: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self.active_session_id.clone() else {
            return;
        };
        if self.save_in_flight {
            return;
        }
        if target_path.is_none()
            && self
                .document
                .as_ref()
                .is_some_and(|d| d.path.as_deref().unwrap_or("").is_empty())
        {
            if !quiet_autosave {
                self.prompt_save_as(cx);
            }
            return;
        }
        let expected_fs_revision = if target_path.is_none() && !self.external_disk_conflict {
            self.document.as_ref().and_then(|d| d.fs_revision.clone())
        } else {
            None
        };

        self.autosave_generation = self.autosave_generation.wrapping_add(1);
        self._autosave_task = None;
        self.save_in_flight = true;
        if !quiet_autosave {
            self.busy = true;
            self.mark_dirty(cx);
        }
        let driver = self.driver.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            driver
                .save_document(SaveOfficeDocumentRequest {
                    session_id,
                    target_path,
                    expected_fs_revision,
                })
                .await
        });
        cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.save_in_flight = false;
                if !quiet_autosave {
                    this.busy = false;
                }
                match outcome {
                    Ok(Ok(receipt)) => {
                        this.external_disk_conflict = false;
                        this.remember_fs_revision(receipt.fs_revision.as_deref());
                        let saved_version = receipt.doc_version.clone();
                        this.last_local_applied_version = Some(saved_version.clone());
                        if let Some(doc_arc) = this.document.as_ref() {
                            let mut next = (**doc_arc).clone();
                            // Preserve `dirty = true` only if a newer local edit landed while
                            // the background save was in flight.
                            let newer_edit_pending = this.edit_in_flight
                                || !this.queued_edit_batches.is_empty()
                                || next.doc_version != saved_version;
                            if !newer_edit_pending {
                                next.dirty = false;
                                next.doc_version = saved_version;
                            }
                            next.fs_revision = receipt.fs_revision;
                            next.path = Some(receipt.saved_path.clone());
                            this.document = Some(PtrEqArc::new(next));
                        }
                        if !quiet_autosave {
                            this.status_notice = Some(locale::text_filled(
                                "Saved {path} ({identical}/{total} untouched parts byte-identical)",
                                "已保存 {path}（{identical}/{total} 个未修改包条目无损保留）",
                                "已儲存 {path}（{identical}/{total} 個未修改套件項目無損保留）",
                                &[
                                    ("path", receipt.saved_path.clone()),
                                    (
                                        "identical",
                                        receipt.verify_report.untouched_identical_parts.to_string(),
                                    ),
                                    (
                                        "total",
                                        receipt.verify_report.total_source_parts.to_string(),
                                    ),
                                ],
                            ));
                        }
                        let still_dirty = this.is_dirty();
                        cx.emit(OfficeSurfaceEvent::Saved {
                            workspace_id: this.workspace_id.clone(),
                            saved_path: receipt.saved_path,
                            still_dirty,
                        });
                        if still_dirty {
                            this.schedule_autosave_if_needed(cx);
                        }
                    }
                    Ok(Err(err)) => {
                        if err.code.contains("conflict") || err.code.contains("stale") {
                            this.external_disk_conflict = true;
                        }
                        this.status_notice = Some(format!("{}: {}", err.code, err.message));
                    }
                    Err(_) => {}
                }
                this.mark_dirty(cx);
            });
        })
        .detach();
    }

    fn prompt_save_as(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.document.as_ref() else {
            return;
        };
        let ext = match doc.detected_extension.as_str() {
            "dotx" => "docx",
            "xltx" => "xlsx",
            "potx" | "ppsx" => "pptx",
            other => other,
        }
        .to_owned();
        let stem = Path::new(&self.display_title)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Untitled");
        let suggested = format!("{stem}.{ext}");
        let start_dir = self
            .local_path
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf));

        cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let mut dialog = rfd::AsyncFileDialog::new().set_file_name(&suggested);
            if let Some(dir) = start_dir {
                dialog = dialog.set_directory(dir);
            }
            let Some(picked) = dialog.save_file().await else {
                return;
            };
            let target = picked.path().to_string_lossy().into_owned();
            let _ = entity.update(cx, |this, cx| {
                this.save_document(Some(target), cx);
            });
        })
        .detach();
    }

    fn prompt_export_artifact(&mut self, format: OfficeExportFormat, cx: &mut Context<Self>) {
        let (Some(session_id), Some(doc)) =
            (self.active_session_id.clone(), self.document.as_ref())
        else {
            return;
        };
        let ext = match format {
            OfficeExportFormat::Pdf => "pdf",
            OfficeExportFormat::Svg => "svg",
            OfficeExportFormat::Png => "png",
            OfficeExportFormat::Markdown => "md",
            OfficeExportFormat::MacroFreeOoxml => match doc.engine {
                OfficeEngineFamily::Docx => "docx",
                OfficeEngineFamily::Xlsx => "xlsx",
                OfficeEngineFamily::Pptx => "pptx",
                _ => "docx",
            },
        };
        let stem = Path::new(&self.display_title)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Export");
        let suggested = if format == OfficeExportFormat::MacroFreeOoxml {
            format!("{stem}-clean.{ext}")
        } else if format == OfficeExportFormat::Png && doc.engine == OfficeEngineFamily::Pptx {
            format!("{stem}-slide-{:02}.{ext}", self.active_page_or_slide + 1)
        } else {
            format!("{stem}.{ext}")
        };
        let start_dir = self
            .local_path
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let render_target = match (format, doc.engine) {
            (OfficeExportFormat::Png, OfficeEngineFamily::Docx) => {
                Some(OfficeRenderTarget::DocxPage {
                    page_index: self.active_page_or_slide,
                })
            }
            (OfficeExportFormat::Png, OfficeEngineFamily::Pptx) => {
                Some(OfficeRenderTarget::PptxSlide {
                    slide_index: self.active_page_or_slide,
                })
            }
            (OfficeExportFormat::Png, OfficeEngineFamily::Xlsx) => {
                Some(OfficeRenderTarget::XlsxSheetUsedRange {
                    sheet_index: self.active_sheet_index,
                })
            }
            _ => None,
        };
        let driver = self.driver.clone();

        cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let mut dialog = rfd::AsyncFileDialog::new().set_file_name(&suggested);
            if let Some(dir) = start_dir {
                dialog = dialog.set_directory(dir);
            }
            let Some(picked) = dialog.save_file().await else {
                return;
            };
            let output_path = picked.path().to_string_lossy().into_owned();
            let _ = entity.update(cx, |this, cx| {
                this.busy = true;
                this.mark_dirty(cx);
            });
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                driver
                    .export_artifact(ExportOfficeArtifactRequest {
                        session_id,
                        format,
                        output_path,
                        render_target,
                    })
                    .await
            });
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.busy = false;
                match outcome {
                    Ok(Ok(receipt)) => {
                        this.status_notice = Some(locale::text_filled(
                            "Exported to {path}",
                            "已导出至 {path}",
                            "已匯出至 {path}",
                            &[("path", receipt.output_path)],
                        ));
                    }
                    Ok(Err(err)) => {
                        this.status_notice = Some(format!("{}: {}", err.code, err.message));
                    }
                    Err(_) => {}
                }
                this.mark_dirty(cx);
            });
        })
        .detach();
    }

    fn sync_review_notes_arc(&mut self) {
        self.review_notes_arc = PtrEqArc::from_arc(Arc::from(self.review_notes.as_slice()));
    }

    fn build_snapshot(&self, revision: u64, cx: &Context<Self>) -> Arc<OfficeUiSnapshot> {
        let reduced_motion = crate::motion::reduced_motion(cx);
        let appearance = current_nsh_appearance(reduced_motion, cx);
        let palette = build_nsh_theme_palette(cx);
        let nsh_locale = current_nsh_locale();

        Arc::new(OfficeUiSnapshot {
            revision,
            locale: nsh_locale,
            dark_mode: palette.dark,
            theme_palette: Some(palette),
            appearance,
            compact_mode: false,
            mode: self.mode,
            interaction_mode: self.interaction_mode,
            docx_layout: self.docx_layout,
            pptx_layout: self.pptx_layout,
            review_filter: self.review_filter,
            phase: self.phase.clone(),
            display_title: self.display_title.clone(),
            relative_path: self.request_path.clone(),
            system_open_available: self.local_path.is_some(),
            document: self.document.clone(),
            outline: self.outline.clone(),
            rendered_pages: self.rendered_pages.clone(),
            xlsx_viewport: self.xlsx_viewport.clone(),
            metafile: self.metafile.clone(),
            search_results: self.search_results.clone(),
            active_proposal_diff: self.active_proposal_diff.clone(),
            git_diff: self.git_diff.clone(),
            git_base_pages: self.git_base_pages.clone(),
            review_notes: self.review_notes_arc.clone(),
            active_page_or_slide: self.active_page_or_slide,
            active_sheet_index: self.active_sheet_index,
            zoom_percent: self.zoom_percent,
            navigator_open: self.navigator_open,
            review_drawer_open: self.review_drawer_open,
            speaker_notes_open: self.speaker_notes_open,
            form_fill_highlight: self.form_fill_highlight,
            auto_filter_enabled: self.auto_filter_enabled,
            find_open: self.find_open,
            search_query: self.search_query.clone(),
            active_search_hit: self.active_search_hit,
            metafile_backdrop: self.metafile_backdrop,
            git_diff_tab: self.git_diff_tab,
            selection: self.selection.clone(),
            xlsx_selection_stats: self.xlsx_selection_stats.clone(),
            reveal_request: self.reveal_request.clone(),
            h_scroll_request: self.h_scroll_request,
            selected_proposal_id: self.selected_proposal_id.clone(),
            external_disk_conflict: self.external_disk_conflict,
            edit_refusal: self.edit_refusal.clone(),
            status_notice: self.status_notice.clone(),
            autosave_enabled: self.autosave_mode.writes_pending_edits(),
            busy: self.busy,
        })
    }

    fn ensure_nsh_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .nsh_host
            .as_ref()
            .is_some_and(|host| host.env.needs_font_table_reset(cx))
            && let Some(old_host) = self.nsh_host.take()
        {
            old_host.nsh_view.read(cx).stop();
        }

        let reduced_motion = crate::motion::reduced_motion(cx);

        if self.nsh_host.is_none() {
            let initial = self.build_snapshot(1, cx);
            let (bridge, mut command_rx) = OfficeBridge::new(initial);
            bridge.set_reduced_motion(reduced_motion);

            let (nsh_view, env) = mount_nsh_view::<OfficeWorkbenchRoot, _, _>(
                "ai.vibex.office",
                Arc::clone(&bridge),
                reduced_motion,
                false,
                window,
                cx,
            );

            let command_task = cx.spawn(async move |this, cx| {
                while let Some(cmd) = command_rx.next().await {
                    let alive = this.update(cx, |this, cx| {
                        this.handle_nsh_command(cmd, cx);
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            });

            self.snapshot_dirty = false;
            self.nsh_host = Some(OfficeNshHostState {
                nsh_view,
                bridge,
                env,
                _command_task: command_task,
            });
        } else {
            let mut env_changed = false;
            if let Some(host) = self.nsh_host.as_mut() {
                host.bridge.set_reduced_motion(reduced_motion);
                env_changed = host.env.sync(&host.nsh_view, reduced_motion, cx);
            }

            if self.snapshot_dirty || env_changed {
                let next_rev = self
                    .nsh_host
                    .as_mut()
                    .map(|h| h.env.next_revision())
                    .unwrap_or(1);
                let next_snapshot = self.build_snapshot(next_rev, cx);
                if let Some(host) = self.nsh_host.as_mut() {
                    host.bridge.push_snapshot(next_snapshot);
                }
                self.snapshot_dirty = false;
            }
        }
    }
}

impl Render for OfficeSurface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_nsh_host(window, cx);
        let nsh_view = self
            .nsh_host
            .as_ref()
            .map(|host| host.nsh_view.clone())
            .expect("ensure_nsh_host initializes nsh_view");
        let surface_weak = cx.weak_entity();
        let wheel_capture_layer = canvas(
            |bounds, window, _| bounds.intersect(&window.content_mask().bounds),
            move |_, clipped_bounds: Bounds<Pixels>, window, _cx| {
                let entity = surface_weak.clone();
                window.on_mouse_event(move |event: &ScrollEvent, phase, _window, cx| {
                    if phase != DispatchPhase::Capture || !clipped_bounds.contains(&event.position)
                    {
                        return;
                    }
                    let in_pptx_presentation = entity.upgrade().is_some_and(|e| {
                        let this = e.read(cx);
                        this.pptx_layout == OfficePptxViewLayout::Presentation
                            && this
                                .document
                                .as_ref()
                                .is_some_and(|d| d.engine == OfficeEngineFamily::Pptx)
                    });
                    if in_pptx_presentation {
                        return;
                    }
                    let zoom_mod = event.modifiers.control || event.modifiers.platform;
                    if zoom_mod {
                        let pct_delta = match event.delta {
                            ScrollDelta::Lines(l) => l.y * 8.0,
                            ScrollDelta::Pixels(p) => f32::from(p.y) * 0.25,
                            ScrollDelta::Pages(p) => p.y * 25.0,
                        };
                        if pct_delta.abs() > f32::EPSILON {
                            let _ = entity.update(cx, |this, cx| {
                                this.zoom_wheel_accum += pct_delta;
                                let step = this.zoom_wheel_accum.trunc() as i32;
                                if step != 0 {
                                    this.zoom_wheel_accum -= step as f32;
                                    let next =
                                        (this.zoom_percent as i32 + step).clamp(50, 300) as u16;
                                    if next != this.zoom_percent {
                                        this.zoom_percent = next;
                                        this.mark_dirty(cx);
                                    }
                                }
                            });
                        }
                        cx.stop_propagation();
                    } else if event.modifiers.shift
                        && let ScrollDelta::Pixels(p) = event.delta
                        && p.y.abs() > p.x.abs()
                    {
                        let dx = -f32::from(p.y);
                        if dx.abs() > f32::EPSILON {
                            let _ = entity.update(cx, |this, cx| {
                                this.h_scroll_serial = this.h_scroll_serial.wrapping_add(1).max(1);
                                this.h_scroll_request = Some((this.h_scroll_serial, dx));
                                this.mark_dirty(cx);
                            });
                        }
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .size_full();

        div()
            .id("office-nsh-host")
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(nsh_view.cached(StyleRefinement::default().size_full()))
            .child(wheel_capture_layer)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn windows_system_open_uses_rundll32_instead_of_cmd_start() {
        let path = Path::new(r"C:\Docs\Q1 & Q2 ^ (final) %TEMP%.xlsx");
        let command = build_windows_system_open_command(path);
        assert_eq!(command.get_program(), std::ffi::OsStr::new("rundll32.exe"));
        let args = command.get_args().collect::<Vec<_>>();
        assert_eq!(
            args,
            vec![
                std::ffi::OsStr::new("url.dll,FileProtocolHandler"),
                path.as_os_str(),
            ]
        );
    }

    #[test]
    fn unix_system_open_builds_xdg_open_and_gio_commands() {
        let path = Path::new("/docs/Q1 & Q2.docx");
        let xdg = build_unix_system_open_command("xdg-open", &[], path);
        assert_eq!(xdg.get_program(), std::ffi::OsStr::new("xdg-open"));
        assert_eq!(xdg.get_args().collect::<Vec<_>>(), vec![path.as_os_str()]);

        let gio = build_unix_system_open_command("gio", &["open"], path);
        assert_eq!(gio.get_program(), std::ffi::OsStr::new("gio"));
        assert_eq!(
            gio.get_args().collect::<Vec<_>>(),
            vec![std::ffi::OsStr::new("open"), path.as_os_str()]
        );
    }

    #[test]
    fn parse_slide_anchor_extracts_zero_based_slide_index() {
        assert_eq!(parse_slide_index_from_anchor("slide-1/shape-2"), Some(0));
        assert_eq!(parse_slide_index_from_anchor("slide1:shape2"), Some(0));
        assert_eq!(parse_slide_index_from_anchor("slide12"), Some(11));
        assert_eq!(parse_slide_index_from_anchor("p4"), None);
        assert_eq!(parse_a1_cell_zero_based("C15"), Some((14, 2)));
        assert_eq!(parse_a1_cell_zero_based("$AA$1"), Some((0, 26)));
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "invoked as an isolated subprocess by office_surface AppImage tests"]
    fn office_appimage_sanitization_test_helper() {
        use std::collections::BTreeMap;
        use std::ffi::OsStr;
        use std::os::unix::fs::PermissionsExt as _;

        if std::env::var_os("VIBEX_OFFICE_APPIMAGE_TEST").is_none() {
            return;
        }

        let target = Path::new("/docs/report & notes.docx");
        for (label, command) in [
            (
                "xdg-open",
                build_unix_system_open_command("xdg-open", &[], target),
            ),
            (
                "gio open",
                build_unix_system_open_command("gio", &["open"], target),
            ),
        ] {
            let envs = command.get_envs().collect::<BTreeMap<_, _>>();
            assert_eq!(
                envs.get(OsStr::new("APPDIR")),
                Some(&None),
                "{label}: APPDIR must be removed"
            );
            assert_eq!(
                envs.get(OsStr::new("APPIMAGE")),
                Some(&None),
                "{label}: APPIMAGE must be removed"
            );
            assert_eq!(
                envs.get(OsStr::new("LD_LIBRARY_PATH")),
                Some(&Some(OsStr::new("/usr/lib"))),
                "{label}: mount-local LD_LIBRARY_PATH entry must be stripped"
            );
            assert_eq!(
                envs.get(OsStr::new("QT_PLUGIN_PATH")),
                Some(&None),
                "{label}: mount-local QT_PLUGIN_PATH must be removed"
            );
            assert_eq!(
                envs.get(OsStr::new("XDG_DATA_DIRS")),
                Some(&Some(OsStr::new("/usr/share"))),
                "{label}: mount-local XDG_DATA_DIRS entry must be stripped"
            );
        }

        let out_path = PathBuf::from(
            std::env::var_os("VIBEX_OFFICE_GIO_OUT").expect("VIBEX_OFFICE_GIO_OUT env"),
        );
        let bin_dir = PathBuf::from(
            std::env::var_os("VIBEX_OFFICE_FAKE_BIN").expect("VIBEX_OFFICE_FAKE_BIN env"),
        );
        let gio_script = bin_dir.join("gio");
        fs::write(
            &gio_script,
            "#!/bin/sh\n\
             ORIG_PATH=\"$PATH\"\n\
             PATH=/usr/bin:/bin\n\
             printf '%s|%s|%s|%s|%s|%s|%s|%s|%s' \
               \"$1\" \"$2\" \
               \"${APPDIR:-UNSET}\" \
               \"${LD_LIBRARY_PATH:-UNSET}\" \
               \"${QT_PLUGIN_PATH:-UNSET}\" \
               \"$ORIG_PATH\" \
               \"$(readlink /proc/$$/fd/0)\" \
               \"$(readlink /proc/$$/fd/1)\" \
               \"$(readlink /proc/$$/fd/2)\" \
               > \"$VIBEX_OFFICE_GIO_OUT\"\n",
        )
        .expect("write fake gio script");
        fs::set_permissions(&gio_script, fs::Permissions::from_mode(0o755))
            .expect("chmod fake gio script");

        let mut child =
            spawn_system_open(target).expect("spawn_system_open should fall back to gio");
        assert!(
            child.wait().expect("wait fake gio").success(),
            "fake gio script should exit 0"
        );
        let observed = fs::read_to_string(&out_path).expect("read fake gio output");
        let expected = format!(
            "open|{}|UNSET|/usr/lib|UNSET|{}|/dev/null|/dev/null|/dev/null",
            target.display(),
            bin_dir.display()
        );
        assert_eq!(observed, expected);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_system_open_sanitizes_appimage_env_falls_back_to_gio_and_nulls_stdio() {
        let dir = tempfile::tempdir().expect("tempdir");
        let bin_dir = dir.path().join("bin");
        fs::create_dir_all(&bin_dir).expect("create fake bin dir");
        let out_path = dir.path().join("gio-out.txt");
        let appimage_path = format!("/opt/vibex-test-mount/usr/bin:{}", bin_dir.display());

        let output = Command::new(std::env::current_exe().expect("current_exe"))
            .args([
                "--exact",
                "office_surface::tests::office_appimage_sanitization_test_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_OFFICE_APPIMAGE_TEST", "1")
            .env("VIBEX_OFFICE_FAKE_BIN", &bin_dir)
            .env("VIBEX_OFFICE_GIO_OUT", &out_path)
            .env("PATH", &appimage_path)
            .env("APPDIR", "/opt/vibex-test-mount")
            .env("APPIMAGE", "/opt/vibex-test.AppImage")
            .env("LD_LIBRARY_PATH", "/opt/vibex-test-mount/usr/lib:/usr/lib")
            .env("QT_PLUGIN_PATH", "/opt/vibex-test-mount/usr/plugins")
            .env(
                "XDG_DATA_DIRS",
                "/opt/vibex-test-mount/usr/share:/usr/share",
            )
            .output()
            .expect("run office_surface AppImage helper");
        assert!(
            output.status.success(),
            "office_surface AppImage helper failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn standalone_office_service_rejects_oversized_dirs_symlinks_and_fifos() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = vibex_office::OfficeService::default();

        let created = svc
            .create_document(vibex_core::CreateOfficeDocumentRequest {
                workspace_id: None,
                kind: vibex_core::OfficeCreateKind::Docx,
                template_path: None,
            })
            .expect("create blank docx");
        let valid_docx = dir.path().join("notes.docx");
        svc.save_document(SaveOfficeDocumentRequest {
            session_id: created.session_id.clone(),
            target_path: Some(valid_docx.to_string_lossy().into_owned()),
            expected_fs_revision: None,
        })
        .expect("save blank docx");
        let _ = svc.close_session(created.session_id);

        // Regular Office file opens cleanly.
        let opened = svc
            .open_session(OpenOfficeSessionRequest {
                workspace_id: None,
                path: valid_docx.to_string_lossy().into_owned(),
                instantiate_from_template: false,
            })
            .expect("valid regular docx must open");
        let _ = svc.close_session(opened.session_id);

        // Oversized (> OFFICE_MAX_OOXML_SOURCE_BYTES) regular file is rejected before slurping.
        let huge = dir.path().join("huge.xlsx");
        let huge_file = fs::File::create(&huge).expect("create huge");
        huge_file
            .set_len((vibex_core::OFFICE_MAX_OOXML_SOURCE_BYTES + 4096) as u64)
            .expect("set_len huge");
        let huge_err = svc
            .open_session(OpenOfficeSessionRequest {
                workspace_id: None,
                path: huge.to_string_lossy().into_owned(),
                instantiate_from_template: false,
            })
            .expect_err("oversized file should be rejected");
        assert_eq!(huge_err.code, vibex_core::office_codes::SOURCE_SIZE_INVALID);

        // Directory disguised as .docx is rejected.
        let dir_doc = dir.path().join("folder.docx");
        fs::create_dir(&dir_doc).expect("mkdir");
        assert!(
            svc.open_session(OpenOfficeSessionRequest {
                workspace_id: None,
                path: dir_doc.to_string_lossy().into_owned(),
                instantiate_from_template: false,
            })
            .is_err()
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            // Symbolic links fail closed in `OfficeService` path confinement.
            let link_doc = dir.path().join("linked.docx");
            symlink(&valid_docx, &link_doc).expect("symlink regular");
            let link_err = svc
                .open_session(OpenOfficeSessionRequest {
                    workspace_id: None,
                    path: link_doc.to_string_lossy().into_owned(),
                    instantiate_from_template: false,
                })
                .expect_err("symlink to docx must fail closed");
            assert_eq!(link_err.code, "office_symlink_rejected");

            // FIFO and symlink to FIFO are rejected immediately without blocking.
            let fifo_doc = dir.path().join("pipe.xlsx");
            let status = Command::new("mkfifo")
                .arg(&fifo_doc)
                .status()
                .expect("run mkfifo");
            assert!(status.success(), "mkfifo should succeed");
            assert!(
                svc.open_session(OpenOfficeSessionRequest {
                    workspace_id: None,
                    path: fifo_doc.to_string_lossy().into_owned(),
                    instantiate_from_template: false,
                })
                .is_err()
            );
            let fifo_link = dir.path().join("pipe-link.pptx");
            symlink(&fifo_doc, &fifo_link).expect("symlink fifo");
            let fifo_link_err = svc
                .open_session(OpenOfficeSessionRequest {
                    workspace_id: None,
                    path: fifo_link.to_string_lossy().into_owned(),
                    instantiate_from_template: false,
                })
                .expect_err("symlink to fifo must fail closed");
            assert_eq!(fifo_link_err.code, "office_symlink_rejected");
        }
    }
}
