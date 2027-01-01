//! Platform-neutral paged PDF document backend contract consumed by thin clients
//! (Native Mobile and Remote workbench controllers).

use vibex_core::{
    OpenPdfSessionRequest, PdfDocumentSnapshot, PdfRenderedPage, PdfSessionId, RenderPdfPageRequest,
};

use crate::{BackendBound, BackendError, BackendFuture};

pub trait PdfBackend: BackendBound {
    fn open_pdf_session(
        &self,
        _req: OpenPdfSessionRequest,
    ) -> BackendFuture<'_, PdfDocumentSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "pdf_unavailable",
                "Paged PDF runtime is unavailable on this backend",
            ))
        })
    }

    fn render_pdf_page(&self, _req: RenderPdfPageRequest) -> BackendFuture<'_, PdfRenderedPage> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "pdf_unavailable",
                "Paged PDF runtime is unavailable on this backend",
            ))
        })
    }

    fn close_pdf_session(&self, _session_id: PdfSessionId) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "pdf_unavailable",
                "Paged PDF runtime is unavailable on this backend",
            ))
        })
    }
}
