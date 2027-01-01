//! Platform-neutral structured data backend contract (`CSV`, `TSV`, `SQLite`, `Parquet`)
//! consumed by desktop, mobile, and remote workbench controllers.

use vibex_core::{
    DataCsvExport, DataDocumentSnapshot, DataSessionId, DataSqlQueryResult, DataViewport,
    ExecuteDataSqlRequest, ExportDataCsvRequest, OpenDataSessionRequest, ReadDataViewportRequest,
    SaveDataDocumentRequest, UpdateDataCellsRequest,
};

use crate::{BackendBound, BackendError, BackendFuture};

pub trait DataBackend: BackendBound {
    fn open_data_session(
        &self,
        _req: OpenDataSessionRequest,
    ) -> BackendFuture<'_, DataDocumentSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "data_unavailable",
                "Structured data workbench runtime is unavailable on this backend",
            ))
        })
    }

    fn read_data_viewport(&self, _req: ReadDataViewportRequest) -> BackendFuture<'_, DataViewport> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "data_unavailable",
                "Structured data workbench runtime is unavailable on this backend",
            ))
        })
    }

    fn execute_data_sql(
        &self,
        _req: ExecuteDataSqlRequest,
    ) -> BackendFuture<'_, DataSqlQueryResult> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "data_unavailable",
                "Structured data workbench runtime is unavailable on this backend",
            ))
        })
    }

    fn update_data_cells(
        &self,
        _req: UpdateDataCellsRequest,
    ) -> BackendFuture<'_, DataDocumentSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "data_unavailable",
                "Structured data workbench runtime is unavailable on this backend",
            ))
        })
    }

    fn save_data_document(
        &self,
        _req: SaveDataDocumentRequest,
    ) -> BackendFuture<'_, DataDocumentSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "data_unavailable",
                "Structured data workbench runtime is unavailable on this backend",
            ))
        })
    }

    fn export_data_csv(&self, _req: ExportDataCsvRequest) -> BackendFuture<'_, DataCsvExport> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "data_unavailable",
                "Structured data workbench runtime is unavailable on this backend",
            ))
        })
    }

    fn close_data_session(&self, _session_id: DataSessionId) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "data_unavailable",
                "Structured data workbench runtime is unavailable on this backend",
            ))
        })
    }
}
