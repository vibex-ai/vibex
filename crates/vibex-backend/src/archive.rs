//! Platform-neutral archive workbench backend contract (`.zip`, `.tar`,
//! `.tar.gz`/`.tgz`, `.tar.bz2`, `.tar.zst`, `.gz`, `.bz2`, `.zst`, `.jar`,
//! `.apk`, `.whl`, `.vbxpkg`) consumed by desktop, mobile, and remote clients.

use vibex_core::{
    ArchiveDocumentSnapshot, ArchiveEntryPreview, ArchiveSessionId, ExtractArchiveRequest,
    ExtractArchiveResult, OpenArchiveSessionRequest, ReadArchiveEntryRequest,
};

use crate::{BackendBound, BackendError, BackendFuture};

pub trait ArchiveBackend: BackendBound {
    fn open_archive_session(
        &self,
        _req: OpenArchiveSessionRequest,
    ) -> BackendFuture<'_, ArchiveDocumentSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "archive_unavailable",
                "Archive workbench runtime is unavailable on this backend",
            ))
        })
    }

    fn read_archive_entry(
        &self,
        _req: ReadArchiveEntryRequest,
    ) -> BackendFuture<'_, ArchiveEntryPreview> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "archive_unavailable",
                "Archive workbench runtime is unavailable on this backend",
            ))
        })
    }

    fn extract_archive(
        &self,
        _req: ExtractArchiveRequest,
    ) -> BackendFuture<'_, ExtractArchiveResult> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "archive_unavailable",
                "Archive workbench runtime is unavailable on this backend",
            ))
        })
    }

    fn close_archive_session(&self, _session_id: ArchiveSessionId) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "archive_unavailable",
                "Archive workbench runtime is unavailable on this backend",
            ))
        })
    }
}
