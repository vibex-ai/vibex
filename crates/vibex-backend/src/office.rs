//! Platform-neutral Office document engine seam consumed by desktop, mobile,
//! and remote workbench controllers.
//!
//! Covers DOCX/XLSX/PPTX/ODS/EMF/WMF session opening, template instantiation,
//! virtualized sheet viewports, rendered page/slide/chart previews, structured
//! user edits, Agent/Bot staged proposals, semantic Git diffs, and live
//! shared-session snapshot updates.

use vibex_core::{
    ApplyOfficeEditsRequest, CreateOfficeDocumentRequest, DecideOfficeProposalRequest,
    DiffOfficeGitFileRequest, ExportOfficeArtifactRequest, OfficeDocumentSnapshot,
    OfficeEditOutcome, OfficeExportReceipt, OfficeGitDiffSummary, OfficeMetafilePayload,
    OfficeOutlinePage, OfficeProposalDiffRender, OfficeProposalSummary, OfficeReadContentRequest,
    OfficeReadContentResponse, OfficeRenderedImage, OfficeSaveReceipt, OfficeSearchPage,
    OfficeSessionId, OfficeSheetViewport, OfficeVerifyReport, OpenOfficeSessionRequest,
    ProposeOfficeEditsRequest, ReadOfficeMetafileRequest, ReadOfficeOutlineRequest,
    ReadXlsxViewportRequest, RenderOfficePageRequest, RenderOfficeProposalDiffRequest,
    SaveOfficeDocumentRequest, SearchOfficeDocumentRequest, StepOfficeHistoryRequest,
    UnlockOfficeTemplateRequest,
};

use crate::{BackendBound, BackendError, BackendFuture, BackendResult, MutationRequest};

pub trait OfficeUpdateSubscription: BackendBound {
    fn next(&mut self) -> BackendFuture<'_, Option<OfficeDocumentSnapshot>>;
}

pub trait OfficeBackend: BackendBound {
    fn open_office_session(
        &self,
        _req: OpenOfficeSessionRequest,
    ) -> BackendFuture<'_, OfficeDocumentSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "office_unavailable",
                "Office document runtime is unavailable on this backend",
            ))
        })
    }

    fn get_office_session(
        &self,
        _session_id: OfficeSessionId,
    ) -> BackendFuture<'_, OfficeDocumentSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "office_unavailable",
                "Office document runtime is unavailable on this backend",
            ))
        })
    }

    fn create_office_document(
        &self,
        _req: CreateOfficeDocumentRequest,
    ) -> BackendFuture<'_, OfficeDocumentSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "office_unavailable",
                "Office document runtime is unavailable on this backend",
            ))
        })
    }

    fn unlock_office_template(
        &self,
        _req: MutationRequest<UnlockOfficeTemplateRequest>,
    ) -> BackendFuture<'_, OfficeDocumentSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "office_unavailable",
                "Office document runtime is unavailable on this backend",
            ))
        })
    }

    fn close_office_session(&self, _session_id: OfficeSessionId) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "office_unavailable",
                "Office document runtime is unavailable on this backend",
            ))
        })
    }

    fn read_office_outline(
        &self,
        _req: ReadOfficeOutlineRequest,
    ) -> BackendFuture<'_, OfficeOutlinePage> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "office_unavailable",
                "Office document runtime is unavailable on this backend",
            ))
        })
    }

    fn read_office_content(
        &self,
        _req: OfficeReadContentRequest,
    ) -> BackendFuture<'_, OfficeReadContentResponse> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "office_unavailable",
                "Office document runtime is unavailable on this backend",
            ))
        })
    }

    fn read_xlsx_viewport(
        &self,
        _req: ReadXlsxViewportRequest,
    ) -> BackendFuture<'_, OfficeSheetViewport> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "office_unavailable",
                "Office document runtime is unavailable on this backend",
            ))
        })
    }

    fn render_office_page(
        &self,
        _req: RenderOfficePageRequest,
    ) -> BackendFuture<'_, OfficeRenderedImage> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "office_unavailable",
                "Office document runtime is unavailable on this backend",
            ))
        })
    }

    fn read_office_metafile(
        &self,
        _req: ReadOfficeMetafileRequest,
    ) -> BackendFuture<'_, OfficeMetafilePayload> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "office_unavailable",
                "Office document runtime is unavailable on this backend",
            ))
        })
    }

    fn render_office_proposal_diff(
        &self,
        _req: RenderOfficeProposalDiffRequest,
    ) -> BackendFuture<'_, OfficeProposalDiffRender> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "office_unavailable",
                "Office document runtime is unavailable on this backend",
            ))
        })
    }

    fn diff_office_git_file(
        &self,
        _req: DiffOfficeGitFileRequest,
    ) -> BackendFuture<'_, OfficeGitDiffSummary> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "office_unavailable",
                "Office document runtime is unavailable on this backend",
            ))
        })
    }

    fn search_office_document(
        &self,
        _req: SearchOfficeDocumentRequest,
    ) -> BackendFuture<'_, OfficeSearchPage> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "office_unavailable",
                "Office document runtime is unavailable on this backend",
            ))
        })
    }

    fn verify_office_session(
        &self,
        _session_id: OfficeSessionId,
    ) -> BackendFuture<'_, OfficeVerifyReport> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "office_unavailable",
                "Office document runtime is unavailable on this backend",
            ))
        })
    }

    fn apply_office_edits(
        &self,
        _req: MutationRequest<ApplyOfficeEditsRequest>,
    ) -> BackendFuture<'_, OfficeEditOutcome> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "office_unavailable",
                "Office document runtime is unavailable on this backend",
            ))
        })
    }

    fn propose_office_edits(
        &self,
        _req: MutationRequest<ProposeOfficeEditsRequest>,
    ) -> BackendFuture<'_, OfficeProposalSummary> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "office_unavailable",
                "Office document runtime is unavailable on this backend",
            ))
        })
    }

    fn decide_office_proposal(
        &self,
        _req: MutationRequest<DecideOfficeProposalRequest>,
    ) -> BackendFuture<'_, OfficeDocumentSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "office_unavailable",
                "Office document runtime is unavailable on this backend",
            ))
        })
    }

    fn step_office_history(
        &self,
        _req: MutationRequest<StepOfficeHistoryRequest>,
    ) -> BackendFuture<'_, OfficeDocumentSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "office_unavailable",
                "Office document runtime is unavailable on this backend",
            ))
        })
    }

    fn save_office_document(
        &self,
        _req: MutationRequest<SaveOfficeDocumentRequest>,
    ) -> BackendFuture<'_, OfficeSaveReceipt> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "office_unavailable",
                "Office document runtime is unavailable on this backend",
            ))
        })
    }

    fn export_office_artifact(
        &self,
        _req: ExportOfficeArtifactRequest,
    ) -> BackendFuture<'_, OfficeExportReceipt> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "office_unavailable",
                "Office document runtime is unavailable on this backend",
            ))
        })
    }

    fn subscribe_office_updates(&self) -> BackendResult<Box<dyn OfficeUpdateSubscription>> {
        Err(BackendError::unsupported(
            "office_unavailable",
            "Live Office session updates are unavailable on this backend",
        ))
    }
}
