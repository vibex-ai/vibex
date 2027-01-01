//! Runtime composition for the authoritative structured data workbench
//! (`CSV`, `TSV`, read-only `SQLite`, and `Parquet`) backing both local Desktop
//! and Remote v2 Mobile clients.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use vibex_core::{RemoteDataAction, VibexError, VibexResult, WorkspaceId};
use vibex_data_viewer::DataService;
use vibex_db::{DbConnectionPool, WorkspaceRepository};

pub struct DataRuntime {
    service: Arc<DataService>,
}

impl DataRuntime {
    pub fn new(db_pool: DbConnectionPool) -> Arc<Self> {
        let resolver = Arc::new(move |workspace_id: &WorkspaceId| {
            let conn = db_pool.open().ok()?;
            let (_, workspace) = WorkspaceRepository::get(&conn, workspace_id).ok()??;
            Some(PathBuf::from(workspace.root_path))
        });
        Arc::new(Self {
            service: Arc::new(DataService::new(Some(resolver))),
        })
    }

    pub fn service(&self) -> &Arc<DataService> {
        &self.service
    }
}

/// Authority-backed structured data workbench RPC source for `RemoteGateway`.
pub struct DataSource {
    data: Arc<std::sync::OnceLock<Arc<DataRuntime>>>,
}

impl DataSource {
    pub fn new() -> (Self, Arc<std::sync::OnceLock<Arc<DataRuntime>>>) {
        let cell = Arc::new(std::sync::OnceLock::new());
        (Self { data: cell.clone() }, cell)
    }

    fn runtime(&self) -> VibexResult<Arc<DataRuntime>> {
        self.data.get().cloned().ok_or_else(|| {
            VibexError::capability(
                "data_unavailable",
                "Structured data workbench runtime is not initialized on this service",
            )
        })
    }
}

#[async_trait]
impl vibex_remote::RemoteDataSource for DataSource {
    async fn execute(&self, action: RemoteDataAction) -> VibexResult<serde_json::Value> {
        let runtime = self.runtime()?;
        runtime.service().execute_remote_action_async(action).await
    }
}
