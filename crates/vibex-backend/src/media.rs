//! Platform-neutral native media backend contract (`.mp4`, `.mov`, `.m4v`,
//! `.webm`, `.mkv`, `.avi`, `.mp3`, `.wav`, `.flac`, `.m4a`, `.aac`, `.ogg`,
//! `.opus`) consumed by desktop, mobile, and remote media workbenches.

use vibex_core::{
    MediaDocumentSnapshot, MediaRangeChunk, MediaSessionId, OpenMediaSessionRequest,
    ReadMediaRangeRequest,
};

use crate::{BackendBound, BackendError, BackendFuture};

pub trait MediaBackend: BackendBound {
    fn open_media_session(
        &self,
        _req: OpenMediaSessionRequest,
    ) -> BackendFuture<'_, MediaDocumentSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "media_unavailable",
                "Native media runtime is unavailable on this backend",
            ))
        })
    }

    fn read_media_range(&self, _req: ReadMediaRangeRequest) -> BackendFuture<'_, MediaRangeChunk> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "media_unavailable",
                "Native media runtime is unavailable on this backend",
            ))
        })
    }

    fn close_media_session(&self, _session_id: MediaSessionId) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "media_unavailable",
                "Native media runtime is unavailable on this backend",
            ))
        })
    }
}
