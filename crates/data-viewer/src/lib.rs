//! Authoritative bounded structured data workbench engine (`vibex-data-viewer`).
//!
//! Serves CSV, TSV, read-only SQLite, and Apache Parquet sessions with strict
//! workspace path confinement, bounded viewports (`<= 4,000` cells per RPC),
//! idle/LRU session eviction (`<= 16` concurrent sessions), and typed Remote v2
//! action dispatch.

mod csv_engine;
mod parquet_engine;
mod sqlite_engine;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vibex_core::{
    DATA_SESSION_IDLE_TIMEOUT_SECS, DataCsvExport, DataDocumentSnapshot, DataSessionId,
    DataSourceFormat, DataSqlQueryResult, DataViewport, ExecuteDataSqlRequest,
    ExportDataCsvRequest, MAX_DATA_SESSIONS, OpenDataSessionRequest, ReadDataViewportRequest,
    RemoteDataAction, SaveDataDocumentRequest, UpdateDataCellsRequest, VibexError, VibexResult,
    WorkspaceId,
};
use vibex_fs::WorkspaceFileService;

use crate::{csv_engine::CsvSession, parquet_engine::ParquetSession, sqlite_engine::SqliteSession};

const DATA_IDLE_TIMEOUT: Duration = Duration::from_secs(DATA_SESSION_IDLE_TIMEOUT_SECS);

/// Resolves a `WorkspaceId` to its canonical root path for path confinement.
pub type WorkspaceRootResolver = Arc<dyn Fn(&WorkspaceId) -> Option<PathBuf> + Send + Sync>;

enum DataSessionEngine {
    Csv(CsvSession),
    Sqlite(SqliteSession),
    Parquet(ParquetSession),
}

struct ActiveDataSession {
    engine: DataSessionEngine,
    last_accessed: Instant,
}

#[derive(Default)]
pub struct DataService {
    workspace_resolver: Option<WorkspaceRootResolver>,
    sessions: Mutex<BTreeMap<DataSessionId, ActiveDataSession>>,
}

impl DataService {
    pub fn new(workspace_resolver: Option<WorkspaceRootResolver>) -> Self {
        Self {
            workspace_resolver,
            sessions: Mutex::new(BTreeMap::new()),
        }
    }

    fn resolve_target_path(
        &self,
        workspace_id: Option<&WorkspaceId>,
        raw_path: &str,
    ) -> VibexResult<(PathBuf, String, String, bool)> {
        if let Some(ws_id) = workspace_id {
            let resolver = self.workspace_resolver.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "data_workspace_resolver_missing",
                    "workspace resolution is unavailable on this service",
                )
            })?;
            let root = resolver(ws_id).ok_or_else(|| {
                VibexError::storage(
                    "workspace_not_found",
                    format!("workspace {} does not exist", ws_id.as_str()),
                )
            })?;
            let fs_service = WorkspaceFileService::new(&root, ws_id.clone())?;
            let resolved = fs_service.resolve_existing_path(ws_id, raw_path)?;
            let normalized = raw_path.replace('\\', "/");
            let title = Path::new(&normalized)
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| !n.is_empty())
                .unwrap_or(&normalized)
                .to_string();
            Ok((resolved, normalized, title, true))
        } else {
            let path = PathBuf::from(raw_path);
            let canonical = std::fs::canonicalize(&path).map_err(|err| {
                VibexError::storage(
                    "data_source_not_found",
                    format!("failed to resolve local data file: {err}"),
                )
            })?;
            let normalized = raw_path.replace('\\', "/");
            let title = canonical
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| !n.is_empty())
                .unwrap_or(&normalized)
                .to_string();
            // External local files open read-only to preserve Vibex workspace boundaries.
            Ok((canonical, normalized, title, false))
        }
    }

    pub fn open_session(&self, req: OpenDataSessionRequest) -> VibexResult<DataDocumentSnapshot> {
        let (resolved, display_path, title, editable_workspace) =
            self.resolve_target_path(req.workspace_id.as_ref(), &req.path)?;
        let format = detect_format_for_path(&resolved)?;
        let engine = match format {
            DataSourceFormat::Csv | DataSourceFormat::Tsv => {
                DataSessionEngine::Csv(CsvSession::open(
                    resolved,
                    display_path,
                    title,
                    req.workspace_id,
                    format,
                    editable_workspace,
                    req.delimiter_override,
                    req.has_header,
                    req.encoding_override,
                )?)
            }
            DataSourceFormat::Sqlite => DataSessionEngine::Sqlite(SqliteSession::open(
                resolved,
                display_path,
                title,
                req.workspace_id,
            )?),
            DataSourceFormat::Parquet => DataSessionEngine::Parquet(ParquetSession::open(
                resolved,
                display_path,
                title,
                req.workspace_id,
            )?),
        };

        let session_id = DataSessionId::new();
        let snapshot = snapshot_for_engine(&engine, session_id.clone());

        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        evict_idle_and_excess(&mut sessions);
        sessions.insert(
            session_id,
            ActiveDataSession {
                engine,
                last_accessed: Instant::now(),
            },
        );
        Ok(snapshot)
    }

    pub fn read_viewport(&self, req: ReadDataViewportRequest) -> VibexResult<DataViewport> {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        evict_idle(&mut sessions);
        let session = sessions.get_mut(&req.session_id).ok_or_else(|| {
            VibexError::conflict(
                "data_session_not_found",
                "data session expired or does not exist; reopen the file",
            )
        })?;
        session.last_accessed = Instant::now();
        match &mut session.engine {
            DataSessionEngine::Csv(csv) => Ok(csv.read_viewport(
                req.session_id,
                req.row_start,
                req.row_count,
                req.col_start,
                req.col_count,
                req.sort,
                req.filter,
            )),
            DataSessionEngine::Sqlite(sqlite) => sqlite.read_viewport(
                req.session_id,
                req.relation,
                req.row_start,
                req.row_count,
                req.col_start,
                req.col_count,
                req.sort,
                req.filter,
            ),
            DataSessionEngine::Parquet(parquet) => parquet.read_viewport(
                req.session_id,
                req.row_start,
                req.row_count,
                req.col_start,
                req.col_count,
                req.sort,
                req.filter,
            ),
        }
    }

    pub fn execute_sql(&self, req: ExecuteDataSqlRequest) -> VibexResult<DataSqlQueryResult> {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        evict_idle(&mut sessions);
        let session = sessions.get_mut(&req.session_id).ok_or_else(|| {
            VibexError::conflict(
                "data_session_not_found",
                "data session expired or does not exist; reopen the file",
            )
        })?;
        session.last_accessed = Instant::now();
        match &session.engine {
            DataSessionEngine::Sqlite(sqlite) => sqlite.execute_sql(&req.sql, req.limit),
            _ => Err(VibexError::capability(
                "data_sql_unsupported",
                "SQL queries are supported for SQLite databases",
            )),
        }
    }

    pub fn update_cells(&self, req: UpdateDataCellsRequest) -> VibexResult<DataDocumentSnapshot> {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        evict_idle(&mut sessions);
        let session = sessions.get_mut(&req.session_id).ok_or_else(|| {
            VibexError::conflict(
                "data_session_not_found",
                "data session expired or does not exist; reopen the file",
            )
        })?;
        session.last_accessed = Instant::now();
        match &mut session.engine {
            DataSessionEngine::Csv(csv) => {
                csv.update_cells(req.edits)?;
                Ok(csv.snapshot(req.session_id))
            }
            _ => Err(VibexError::permission(
                "data_document_read_only",
                "only workspace CSV/TSV files support in-place cell editing",
            )),
        }
    }

    pub fn save_document(&self, req: SaveDataDocumentRequest) -> VibexResult<DataDocumentSnapshot> {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        evict_idle(&mut sessions);
        let session = sessions.get_mut(&req.session_id).ok_or_else(|| {
            VibexError::conflict(
                "data_session_not_found",
                "data session expired or does not exist; reopen the file",
            )
        })?;
        session.last_accessed = Instant::now();
        match &mut session.engine {
            DataSessionEngine::Csv(csv) => {
                csv.save()?;
                Ok(csv.snapshot(req.session_id))
            }
            _ => Err(VibexError::permission(
                "data_document_read_only",
                "only workspace CSV/TSV files can be saved in place",
            )),
        }
    }

    pub fn export_csv(&self, req: ExportDataCsvRequest) -> VibexResult<DataCsvExport> {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        evict_idle(&mut sessions);
        let session = sessions.get_mut(&req.session_id).ok_or_else(|| {
            VibexError::conflict(
                "data_session_not_found",
                "data session expired or does not exist; reopen the file",
            )
        })?;
        session.last_accessed = Instant::now();
        match &session.engine {
            DataSessionEngine::Csv(csv) => csv.export_csv(req.max_rows),
            DataSessionEngine::Sqlite(sqlite) => {
                sqlite.export_csv(req.relation, req.sql, req.max_rows)
            }
            DataSessionEngine::Parquet(parquet) => parquet.export_csv(req.max_rows),
        }
    }

    pub fn close_session(&self, session_id: DataSessionId) {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        sessions.remove(&session_id);
    }

    pub async fn open_session_async(
        self: &Arc<Self>,
        req: OpenDataSessionRequest,
    ) -> VibexResult<DataDocumentSnapshot> {
        let svc = Arc::clone(self);
        tokio::task::spawn_blocking(move || svc.open_session(req))
            .await
            .map_err(|err| VibexError::process("data_task_join_failed", err.to_string()))?
    }

    pub async fn read_viewport_async(
        self: &Arc<Self>,
        req: ReadDataViewportRequest,
    ) -> VibexResult<DataViewport> {
        let svc = Arc::clone(self);
        tokio::task::spawn_blocking(move || svc.read_viewport(req))
            .await
            .map_err(|err| VibexError::process("data_task_join_failed", err.to_string()))?
    }

    pub async fn execute_sql_async(
        self: &Arc<Self>,
        req: ExecuteDataSqlRequest,
    ) -> VibexResult<DataSqlQueryResult> {
        let svc = Arc::clone(self);
        tokio::task::spawn_blocking(move || svc.execute_sql(req))
            .await
            .map_err(|err| VibexError::process("data_task_join_failed", err.to_string()))?
    }

    pub async fn update_cells_async(
        self: &Arc<Self>,
        req: UpdateDataCellsRequest,
    ) -> VibexResult<DataDocumentSnapshot> {
        let svc = Arc::clone(self);
        tokio::task::spawn_blocking(move || svc.update_cells(req))
            .await
            .map_err(|err| VibexError::process("data_task_join_failed", err.to_string()))?
    }

    pub async fn save_document_async(
        self: &Arc<Self>,
        req: SaveDataDocumentRequest,
    ) -> VibexResult<DataDocumentSnapshot> {
        let svc = Arc::clone(self);
        tokio::task::spawn_blocking(move || svc.save_document(req))
            .await
            .map_err(|err| VibexError::process("data_task_join_failed", err.to_string()))?
    }

    pub async fn export_csv_async(
        self: &Arc<Self>,
        req: ExportDataCsvRequest,
    ) -> VibexResult<DataCsvExport> {
        let svc = Arc::clone(self);
        tokio::task::spawn_blocking(move || svc.export_csv(req))
            .await
            .map_err(|err| VibexError::process("data_task_join_failed", err.to_string()))?
    }

    pub async fn close_session_async(self: &Arc<Self>, session_id: DataSessionId) {
        let svc = Arc::clone(self);
        let _ = tokio::task::spawn_blocking(move || svc.close_session(session_id)).await;
    }

    pub async fn execute_remote_action_async(
        self: &Arc<Self>,
        action: RemoteDataAction,
    ) -> VibexResult<serde_json::Value> {
        match action {
            RemoteDataAction::OpenSession(req) => to_json(self.open_session_async(req).await?),
            RemoteDataAction::ReadViewport(req) => to_json(self.read_viewport_async(req).await?),
            RemoteDataAction::ExecuteSql(req) => to_json(self.execute_sql_async(req).await?),
            RemoteDataAction::UpdateCells(req) => to_json(self.update_cells_async(req).await?),
            RemoteDataAction::SaveDocument(req) => to_json(self.save_document_async(req).await?),
            RemoteDataAction::ExportCsv(req) => to_json(self.export_csv_async(req).await?),
            RemoteDataAction::CloseSession { session_id } => {
                self.close_session_async(session_id).await;
                Ok(serde_json::json!({ "closed": true }))
            }
        }
    }
}

fn to_json<T: serde::Serialize>(value: T) -> VibexResult<serde_json::Value> {
    serde_json::to_value(value)
        .map_err(|err| VibexError::process("data_serialize_failed", err.to_string()))
}

fn detect_format_for_path(path: &Path) -> VibexResult<DataSourceFormat> {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("csv") => Ok(DataSourceFormat::Csv),
        Some("tsv") => Ok(DataSourceFormat::Tsv),
        Some("sqlite" | "sqlite3" | "db") => Ok(DataSourceFormat::Sqlite),
        Some("parquet") => Ok(DataSourceFormat::Parquet),
        _ => Err(VibexError::validation(
            "data_format_unsupported",
            "unsupported structured data file extension",
        )),
    }
}

fn snapshot_for_engine(
    engine: &DataSessionEngine,
    session_id: DataSessionId,
) -> DataDocumentSnapshot {
    match engine {
        DataSessionEngine::Csv(csv) => csv.snapshot(session_id),
        DataSessionEngine::Sqlite(sqlite) => sqlite.snapshot(session_id),
        DataSessionEngine::Parquet(parquet) => parquet.snapshot(session_id),
    }
}

fn evict_idle(sessions: &mut BTreeMap<DataSessionId, ActiveDataSession>) {
    let now = Instant::now();
    sessions.retain(|_, s| now.duration_since(s.last_accessed) <= DATA_IDLE_TIMEOUT);
}

fn evict_idle_and_excess(sessions: &mut BTreeMap<DataSessionId, ActiveDataSession>) {
    evict_idle(sessions);
    while sessions.len() >= MAX_DATA_SESSIONS {
        let Some(oldest) = sessions
            .iter()
            .min_by_key(|(_, s)| s.last_accessed)
            .map(|(id, _)| id.clone())
        else {
            break;
        };
        sessions.remove(&oldest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parquet::basic::Compression;
    use parquet::column::writer::ColumnWriter;
    use parquet::data_type::ByteArray;
    use parquet::file::properties::WriterProperties;
    use parquet::file::writer::SerializedFileWriter;
    use parquet::schema::parser::parse_message_type;
    use vibex_core::{DataCellEdit, DataColumnType, DataSortDirection, DataSortSpec, FileEncoding};

    fn service_for_root(root: &Path, ws_id: WorkspaceId) -> DataService {
        let root_buf = root.to_path_buf();
        let expected_ws = ws_id;
        DataService::new(Some(Arc::new(move |id: &WorkspaceId| {
            (*id == expected_ws).then(|| root_buf.clone())
        })))
    }

    #[test]
    fn csv_supports_gb18030_filter_sort_edit_and_lossless_save() {
        let dir = tempfile::tempdir().unwrap();
        let ws_id = WorkspaceId::new();
        let csv_path = dir.path().join("sales.csv");
        let text = "城市,销量,单价\n上海,120,18.5\n北京,340,21.0\n深圳,85,15.0\n";
        let (gb_bytes, _, had_unmappable) = encoding_rs::GB18030.encode(text);
        assert!(!had_unmappable);
        std::fs::write(&csv_path, &*gb_bytes).unwrap();

        let svc = service_for_root(dir.path(), ws_id.clone());
        let snap = svc
            .open_session(OpenDataSessionRequest {
                workspace_id: Some(ws_id),
                path: "sales.csv".into(),
                delimiter_override: None,
                has_header: Some(true),
                encoding_override: None,
            })
            .unwrap();
        assert_eq!(snap.format, DataSourceFormat::Csv);
        assert_eq!(snap.encoding, Some(FileEncoding::Gb18030));
        assert!(snap.editable);
        assert_eq!(snap.total_rows, 3);
        assert_eq!(snap.columns[0].name, "城市");
        assert_eq!(snap.columns[1].data_type, DataColumnType::Integer);
        assert_eq!(snap.columns[2].data_type, DataColumnType::Float);

        let sorted = svc
            .read_viewport(ReadDataViewportRequest {
                session_id: snap.session_id.clone(),
                relation: None,
                row_start: 0,
                row_count: 10,
                col_start: 0,
                col_count: 10,
                sort: Some(DataSortSpec {
                    column_index: 1,
                    direction: DataSortDirection::Desc,
                }),
                filter: None,
            })
            .unwrap();
        assert_eq!(sorted.rows[0][0].display, "北京");
        assert_eq!(sorted.rows[0][1].display, "340");

        let filtered = svc
            .read_viewport(ReadDataViewportRequest {
                session_id: snap.session_id.clone(),
                relation: None,
                row_start: 0,
                row_count: 10,
                col_start: 0,
                col_count: 10,
                sort: None,
                filter: Some("深".into()),
            })
            .unwrap();
        assert_eq!(filtered.filtered_total_rows, 1);
        assert_eq!(filtered.rows[0][0].display, "深圳");

        let edited = svc
            .update_cells(UpdateDataCellsRequest {
                session_id: snap.session_id.clone(),
                edits: vec![DataCellEdit {
                    row: 0,
                    col: 1,
                    value: "999".into(),
                }],
            })
            .unwrap();
        assert!(edited.dirty);

        let saved = svc
            .save_document(SaveDataDocumentRequest {
                session_id: snap.session_id.clone(),
            })
            .unwrap();
        assert!(!saved.dirty);
        let raw_after = std::fs::read(&csv_path).unwrap();
        let (decoded_after, enc_after) =
            vibex_fs::decode_text_bytes(&raw_after, false, None).unwrap();
        assert_eq!(enc_after, FileEncoding::Gb18030);
        assert!(decoded_after.contains("上海,999,18.5"));
    }

    #[test]
    fn sqlite_is_strictly_read_only_and_supports_schema_filter_sql_and_export() {
        let dir = tempfile::tempdir().unwrap();
        let ws_id = WorkspaceId::new();
        let db_path = dir.path().join("metrics.sqlite");
        {
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE orders (id INTEGER PRIMARY KEY, region TEXT NOT NULL, amount REAL);\
                 INSERT INTO orders VALUES (1, 'APAC', 100.5), (2, 'EMEA', 250.0), (3, 'NA', 42.25);\
                 CREATE VIEW high_orders AS SELECT id, region, amount FROM orders WHERE amount > 80;",
            )
            .unwrap();
        }

        let svc = service_for_root(dir.path(), ws_id.clone());
        let snap = svc
            .open_session(OpenDataSessionRequest {
                workspace_id: Some(ws_id),
                path: "metrics.sqlite".into(),
                delimiter_override: None,
                has_header: None,
                encoding_override: None,
            })
            .unwrap();
        assert_eq!(snap.format, DataSourceFormat::Sqlite);
        assert!(!snap.editable);
        assert_eq!(snap.relations.len(), 2);
        assert_eq!(snap.active_relation, "orders");
        assert_eq!(snap.total_rows, 3);
        assert!(snap.columns[0].primary_key);

        let vp = svc
            .read_viewport(ReadDataViewportRequest {
                session_id: snap.session_id.clone(),
                relation: Some("orders".into()),
                row_start: 0,
                row_count: 10,
                col_start: 0,
                col_count: 10,
                sort: Some(DataSortSpec {
                    column_index: 2,
                    direction: DataSortDirection::Desc,
                }),
                filter: Some("EMEA".into()),
            })
            .unwrap();
        assert_eq!(vp.filtered_total_rows, 1);
        assert_eq!(vp.rows[0][1].display, "EMEA");

        let query = svc
            .execute_sql(ExecuteDataSqlRequest {
                session_id: snap.session_id.clone(),
                sql: "SELECT region, SUM(amount) AS total FROM orders GROUP BY region ORDER BY total DESC".into(),
                limit: Some(10),
            })
            .unwrap();
        assert_eq!(query.row_count, 3);
        assert_eq!(query.rows[0][0].display, "EMEA");

        // Write statement must be refused at the SQLite boundary.
        let write_err = svc
            .execute_sql(ExecuteDataSqlRequest {
                session_id: snap.session_id.clone(),
                sql: "DELETE FROM orders".into(),
                limit: None,
            })
            .unwrap_err();
        assert_eq!(write_err.code, "data_sql_write_rejected");

        let csv_export = svc
            .export_csv(ExportDataCsvRequest {
                session_id: snap.session_id,
                relation: Some("high_orders".into()),
                sql: None,
                max_rows: Some(100),
            })
            .unwrap();
        assert_eq!(csv_export.row_count, 2);
        assert!(csv_export.csv_text.contains("EMEA,250"));
    }

    #[test]
    fn parquet_reads_schema_compression_and_row_group_sliced_viewports() {
        let dir = tempfile::tempdir().unwrap();
        let ws_id = WorkspaceId::new();
        let pq_path = dir.path().join("events.parquet");

        let schema = Arc::new(
            parse_message_type(
                "message events { \
                 REQUIRED INT64 id; \
                 REQUIRED BYTE_ARRAY name (UTF8); \
                 REQUIRED DOUBLE score; \
                 }",
            )
            .unwrap(),
        );
        let props = Arc::new(
            WriterProperties::builder()
                .set_compression(Compression::SNAPPY)
                .build(),
        );
        {
            let file = std::fs::File::create(&pq_path).unwrap();
            let mut writer = SerializedFileWriter::new(file, schema, props).unwrap();
            // Write two distinct row groups (2 rows each) to verify row-group skipping.
            for batch in 0..2 {
                let mut rg = writer.next_row_group().unwrap();
                if let Some(mut col) = rg.next_column().unwrap() {
                    if let ColumnWriter::Int64ColumnWriter(typed) = col.untyped() {
                        let base = batch * 2;
                        typed
                            .write_batch(&[base + 1, base + 2], None, None)
                            .unwrap();
                    }
                    col.close().unwrap();
                }
                if let Some(mut col) = rg.next_column().unwrap() {
                    if let ColumnWriter::ByteArrayColumnWriter(typed) = col.untyped() {
                        let vals = if batch == 0 {
                            vec![ByteArray::from("alpha"), ByteArray::from("beta")]
                        } else {
                            vec![ByteArray::from("gamma"), ByteArray::from("delta")]
                        };
                        typed.write_batch(&vals, None, None).unwrap();
                    }
                    col.close().unwrap();
                }
                if let Some(mut col) = rg.next_column().unwrap() {
                    if let ColumnWriter::DoubleColumnWriter(typed) = col.untyped() {
                        let vals = if batch == 0 {
                            [1.5_f64, 2.5]
                        } else {
                            [3.5_f64, 4.5]
                        };
                        typed.write_batch(&vals, None, None).unwrap();
                    }
                    col.close().unwrap();
                }
                rg.close().unwrap();
            }
            writer.close().unwrap();
        }

        let svc = service_for_root(dir.path(), ws_id.clone());
        let snap = svc
            .open_session(OpenDataSessionRequest {
                workspace_id: Some(ws_id),
                path: "events.parquet".into(),
                delimiter_override: None,
                has_header: None,
                encoding_override: None,
            })
            .unwrap();
        assert_eq!(snap.format, DataSourceFormat::Parquet);
        assert_eq!(snap.total_rows, 4);
        assert_eq!(snap.row_group_count, Some(2));
        assert_eq!(snap.compression.as_deref(), Some("SNAPPY"));
        assert_eq!(snap.columns.len(), 3);
        assert_eq!(snap.columns[1].data_type, DataColumnType::Text);

        // Skip first row group and read rows 2..4 directly from row group 1.
        let vp = svc
            .read_viewport(ReadDataViewportRequest {
                session_id: snap.session_id.clone(),
                relation: None,
                row_start: 2,
                row_count: 2,
                col_start: 0,
                col_count: 3,
                sort: None,
                filter: None,
            })
            .unwrap();
        assert_eq!(vp.row_count, 2);
        assert_eq!(vp.rows[0][0].display, "3");
        assert_eq!(vp.rows[0][1].display, "gamma");
        assert_eq!(vp.rows[1][1].display, "delta");

        // Verify path traversal is rejected before reading.
        let traversal = svc
            .open_session(OpenDataSessionRequest {
                workspace_id: snap.workspace_id,
                path: "../outside.parquet".into(),
                delimiter_override: None,
                has_header: None,
                encoding_override: None,
            })
            .unwrap_err();
        assert_eq!(traversal.code, "path_traversal_rejected");
    }
}
