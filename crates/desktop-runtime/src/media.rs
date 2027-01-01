//! Runtime composition for the authoritative native media workbench
//! (metadata probing, Remote v2 bounded range reading, and authenticated HTTP
//! `206 Partial Content` streaming) backing local Desktop and Mobile clients.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use vibex_core::{RemoteMediaAction, VibexError, VibexResult, WorkspaceId};
use vibex_db::{DbConnectionPool, WorkspaceRepository};
use vibex_media_engine::MediaService;
use vibex_media_engine::http_range::ResolvedStreamTarget;

pub struct MediaRuntime {
    service: Arc<MediaService>,
}

impl MediaRuntime {
    pub fn new(db_pool: DbConnectionPool) -> Arc<Self> {
        let resolver = Arc::new(move |workspace_id: &WorkspaceId| {
            let conn = db_pool.open().ok()?;
            let (_, workspace) = WorkspaceRepository::get(&conn, workspace_id).ok()??;
            Some(PathBuf::from(workspace.root_path))
        });
        Arc::new(Self {
            service: Arc::new(MediaService::new(Some(resolver))),
        })
    }

    pub fn service(&self) -> &Arc<MediaService> {
        &self.service
    }
}

/// Authority-backed native media workbench RPC & HTTP 206 stream source for `RemoteGateway`.
pub struct MediaSource {
    media: Arc<std::sync::OnceLock<Arc<MediaRuntime>>>,
}

impl MediaSource {
    pub fn new() -> (Self, Arc<std::sync::OnceLock<Arc<MediaRuntime>>>) {
        let cell = Arc::new(std::sync::OnceLock::new());
        (
            Self {
                media: cell.clone(),
            },
            cell,
        )
    }

    fn runtime(&self) -> VibexResult<Arc<MediaRuntime>> {
        self.media.get().cloned().ok_or_else(|| {
            VibexError::capability(
                "media_unavailable",
                "Native media workbench runtime is not initialized on this service",
            )
        })
    }
}

#[async_trait]
impl vibex_remote::RemoteMediaSource for MediaSource {
    async fn execute(&self, action: RemoteMediaAction) -> VibexResult<serde_json::Value> {
        let runtime = self.runtime()?;
        runtime.service().dispatch_remote_action(action).await
    }

    fn resolve_stream_target(&self, token: &str) -> Option<ResolvedStreamTarget> {
        let runtime = self.media.get()?;
        runtime.service().resolve_stream_target(token)
    }
}
