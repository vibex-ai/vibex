//! Runtime composition for the authoritative bounded archive inspector &
//! safe workspace extractor backing both local Desktop and Remote v2 clients.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use vibex_archive_viewer::ArchiveService;
use vibex_core::{RemoteArchiveAction, VibexError, VibexResult, WorkspaceId};
use vibex_db::{DbConnectionPool, WorkspaceRepository};

pub struct ArchiveRuntime {
    service: Arc<ArchiveService>,
}

impl ArchiveRuntime {
    pub fn new(db_pool: DbConnectionPool) -> Arc<Self> {
        let resolver = Arc::new(move |workspace_id: &WorkspaceId| {
            let conn = db_pool.open().ok()?;
            let (_, workspace) = WorkspaceRepository::get(&conn, workspace_id).ok()??;
            Some(PathBuf::from(workspace.root_path))
        });
        Arc::new(Self {
            service: Arc::new(ArchiveService::new(Some(resolver))),
        })
    }

    pub fn service(&self) -> &Arc<ArchiveService> {
        &self.service
    }
}

/// Authority-backed archive workbench RPC source for `RemoteGateway`.
pub struct ArchiveSource {
    archive: Arc<std::sync::OnceLock<Arc<ArchiveRuntime>>>,
}

impl ArchiveSource {
    pub fn new() -> (Self, Arc<std::sync::OnceLock<Arc<ArchiveRuntime>>>) {
        let cell = Arc::new(std::sync::OnceLock::new());
        (
            Self {
                archive: cell.clone(),
            },
            cell,
        )
    }

    fn runtime(&self) -> VibexResult<Arc<ArchiveRuntime>> {
        self.archive.get().cloned().ok_or_else(|| {
            VibexError::capability(
                "archive_unavailable",
                "Archive workbench runtime is not initialized on this service",
            )
        })
    }
}

#[async_trait]
impl vibex_remote::RemoteArchiveSource for ArchiveSource {
    async fn execute(&self, action: RemoteArchiveAction) -> VibexResult<serde_json::Value> {
        let runtime = self.runtime()?;
        runtime.service().dispatch_remote_action(action).await
    }
}
