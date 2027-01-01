//! Authoritative structured data workbench DTOs (`CSV`, `TSV`, `SQLite`, `Parquet`)
//! shared between `crates/data-viewer`, `DesktopRuntime`, Remote Protocol v2,
//! `vibex-backend`, `vibex-data-ui`, Desktop, and Mobile clients.

use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{FileEncoding, RemoteAuthProof, WorkspaceId};

pub const MAX_DATA_SESSIONS: usize = 16;
pub const DATA_SESSION_IDLE_TIMEOUT_SECS: u64 = 300;
pub const MAX_DATA_VIEWPORT_CELLS: usize = 4_000;
pub const DEFAULT_DATA_VIEWPORT_ROWS: usize = 100;
pub const DEFAULT_DATA_VIEWPORT_COLS: usize = 32;
pub const MAX_DATA_SQL_ROWS: usize = 2_000;
pub const DATA_SQL_TIMEOUT_MS: u64 = 5_000;
pub const MAX_CSV_SOURCE_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_PARQUET_SOURCE_BYTES: usize = 256 * 1024 * 1024;
pub const MAX_SQLITE_SOURCE_BYTES: usize = 512 * 1024 * 1024;
pub const MAX_DATA_CSV_EXPORT_ROWS: usize = 50_000;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DataSessionId(pub String);

impl DataSessionId {
    pub fn new() -> Self {
        Self(format!("data_{}", Uuid::new_v4().simple()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for DataSessionId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for DataSessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataSourceFormat {
    Csv,
    Tsv,
    Sqlite,
    Parquet,
}

impl DataSourceFormat {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Csv => "CSV",
            Self::Tsv => "TSV",
            Self::Sqlite => "SQLite",
            Self::Parquet => "Parquet",
        }
    }

    pub const fn supports_sql(self) -> bool {
        matches!(self, Self::Sqlite)
    }

    pub const fn supports_source_toggle(self) -> bool {
        matches!(self, Self::Csv | Self::Tsv)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataColumnType {
    Text,
    Integer,
    Float,
    Boolean,
    DateTime,
    Binary,
    Json,
    Null,
    Unknown,
}

impl DataColumnType {
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Text => "TEXT",
            Self::Integer => "INT",
            Self::Float => "REAL",
            Self::Boolean => "BOOL",
            Self::DateTime => "TIME",
            Self::Binary => "BLOB",
            Self::Json => "JSON",
            Self::Null => "NULL",
            Self::Unknown => "ANY",
        }
    }

    pub const fn is_numeric(self) -> bool {
        matches!(self, Self::Integer | Self::Float)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataColumnMeta {
    pub index: usize,
    pub name: String,
    pub data_type: DataColumnType,
    pub raw_type: String,
    pub nullable: bool,
    pub primary_key: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataRelationKind {
    Table,
    View,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataRelationSummary {
    pub name: String,
    pub kind: DataRelationKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_count: Option<u64>,
    pub column_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sql_definition: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataSortDirection {
    Asc,
    Desc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataSortSpec {
    pub column_index: usize,
    pub direction: DataSortDirection,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataDocumentSnapshot {
    pub session_id: DataSessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<WorkspaceId>,
    pub path: String,
    pub title: String,
    pub format: DataSourceFormat,
    pub file_size_bytes: u64,
    pub editable: bool,
    pub dirty: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<FileEncoding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delimiter: Option<char>,
    pub has_header: bool,
    pub relations: Vec<DataRelationSummary>,
    pub active_relation: String,
    pub columns: Vec<DataColumnMeta>,
    pub total_rows: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_group_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compression: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_ddl: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataCellValue {
    pub display: String,
    #[serde(default)]
    pub is_null: bool,
    #[serde(default)]
    pub is_numeric: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub numeric_value: Option<f64>,
}

impl DataCellValue {
    pub fn null() -> Self {
        Self {
            display: "NULL".to_string(),
            is_null: true,
            is_numeric: false,
            numeric_value: None,
        }
    }

    pub fn text(value: impl Into<String>) -> Self {
        let display = value.into();
        let trimmed = display.trim();
        let numeric_value = (!trimmed.is_empty())
            .then(|| trimmed.parse::<f64>().ok())
            .flatten()
            .filter(|v| v.is_finite());
        Self {
            display,
            is_null: false,
            is_numeric: numeric_value.is_some(),
            numeric_value,
        }
    }

    pub fn integer(value: i64) -> Self {
        Self {
            display: value.to_string(),
            is_null: false,
            is_numeric: true,
            numeric_value: Some(value as f64),
        }
    }

    pub fn float(value: f64) -> Self {
        Self {
            display: if value.is_finite() {
                format!("{value}")
            } else {
                "NaN".to_string()
            },
            is_null: false,
            is_numeric: value.is_finite(),
            numeric_value: value.is_finite().then_some(value),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataViewport {
    pub session_id: DataSessionId,
    pub relation: String,
    pub row_start: u64,
    pub row_count: usize,
    pub col_start: usize,
    pub col_count: usize,
    pub total_rows: u64,
    pub total_cols: usize,
    pub columns: Vec<DataColumnMeta>,
    pub rows: Vec<Vec<DataCellValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<DataSortSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    pub filtered_total_rows: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenDataSessionRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<WorkspaceId>,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delimiter_override: Option<char>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_header: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding_override: Option<FileEncoding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadDataViewportRequest {
    pub session_id: DataSessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation: Option<String>,
    pub row_start: u64,
    pub row_count: usize,
    pub col_start: usize,
    pub col_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<DataSortSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecuteDataSqlRequest {
    pub session_id: DataSessionId,
    pub sql: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataSqlQueryResult {
    pub columns: Vec<DataColumnMeta>,
    pub rows: Vec<Vec<DataCellValue>>,
    pub row_count: usize,
    pub truncated: bool,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataCellEdit {
    pub row: u64,
    pub col: usize,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateDataCellsRequest {
    pub session_id: DataSessionId,
    pub edits: Vec<DataCellEdit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveDataDocumentRequest {
    pub session_id: DataSessionId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportDataCsvRequest {
    pub session_id: DataSessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sql: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rows: Option<usize>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataCsvExport {
    pub suggested_name: String,
    pub csv_text: String,
    pub row_count: usize,
    pub truncated: bool,
}

impl fmt::Debug for DataCsvExport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DataCsvExport")
            .field("suggested_name", &self.suggested_name)
            .field("csv_byte_len", &self.csv_text.len())
            .field("row_count", &self.row_count)
            .field("truncated", &self.truncated)
            .finish()
    }
}

/// Typed Remote Protocol v2 structured data operations routed over `RemoteWorkbenchRequest::DataRpc`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum RemoteDataAction {
    OpenSession(OpenDataSessionRequest),
    ReadViewport(ReadDataViewportRequest),
    ExecuteSql(ExecuteDataSqlRequest),
    UpdateCells(UpdateDataCellsRequest),
    SaveDocument(SaveDataDocumentRequest),
    ExportCsv(ExportDataCsvRequest),
    CloseSession { session_id: DataSessionId },
}

impl RemoteDataAction {
    pub const fn is_read_only(&self) -> bool {
        matches!(
            self,
            Self::OpenSession(_) | Self::ReadViewport(_) | Self::ExecuteSql(_) | Self::ExportCsv(_)
        )
    }

    pub const fn requires_file_mutation_grant(&self) -> bool {
        matches!(self, Self::UpdateCells(_) | Self::SaveDocument(_))
    }

    pub const fn action_name(&self) -> &'static str {
        match self {
            Self::OpenSession(_) => "open_session",
            Self::ReadViewport(_) => "read_viewport",
            Self::ExecuteSql(_) => "execute_sql",
            Self::UpdateCells(_) => "update_cells",
            Self::SaveDocument(_) => "save_document",
            Self::ExportCsv(_) => "export_csv",
            Self::CloseSession { .. } => "close_session",
        }
    }
}

impl fmt::Debug for RemoteDataAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteDataAction")
            .field("kind", &self.action_name())
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDataRpcRequest {
    pub auth: RemoteAuthProof,
    pub action: RemoteDataAction,
}

impl fmt::Debug for RemoteDataRpcRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteDataRpcRequest")
            .field("auth", &self.auth)
            .field("action", &self.action.action_name())
            .finish()
    }
}

/// Clamps requested `(row_count, col_count)` so `rows * cols <= MAX_DATA_VIEWPORT_CELLS`.
pub fn clamp_data_viewport_dimensions(row_count: usize, col_count: usize) -> (usize, usize) {
    let cols = col_count.clamp(1, 128);
    let max_rows = (MAX_DATA_VIEWPORT_CELLS / cols).max(1);
    let rows = row_count.clamp(1, max_rows);
    (rows, cols)
}

/// Formats a canonical `@path#...` context anchor for tabular data selections.
pub fn format_data_context_anchor(
    path: &str,
    format: DataSourceFormat,
    relation: &str,
    row_start_zero_based: u64,
    row_end_zero_based: u64,
) -> String {
    let r1 = row_start_zero_based.saturating_add(1);
    let r2 = row_end_zero_based.saturating_add(1);
    match format {
        DataSourceFormat::Sqlite => {
            if r1 == r2 {
                format!("@{path}#table:{relation}(row={r1})")
            } else {
                format!("@{path}#table:{relation}(rows={r1}-{r2})")
            }
        }
        DataSourceFormat::Csv | DataSourceFormat::Tsv | DataSourceFormat::Parquet => {
            if r1 == r2 {
                format!("@{path}#R{r1}")
            } else {
                format!("@{path}#R{r1}-R{r2}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_viewport_clamping_and_anchor_formatting_enforce_contract() {
        let (rows, cols) = clamp_data_viewport_dimensions(500, 100);
        assert_eq!(cols, 100);
        assert_eq!(rows, 40);
        assert!(rows * cols <= MAX_DATA_VIEWPORT_CELLS);

        let (rows2, cols2) = clamp_data_viewport_dimensions(0, 0);
        assert_eq!((rows2, cols2), (1, 1));

        assert_eq!(
            format_data_context_anchor("data/sales.csv", DataSourceFormat::Csv, "sales", 9, 24),
            "@data/sales.csv#R10-R25"
        );
        assert_eq!(
            format_data_context_anchor("db/vibex.db", DataSourceFormat::Sqlite, "sessions", 11, 11),
            "@db/vibex.db#table:sessions(row=12)"
        );

        let rpc = RemoteDataAction::ExecuteSql(ExecuteDataSqlRequest {
            session_id: DataSessionId("data_1".into()),
            sql: "SELECT * FROM items LIMIT 10".into(),
            limit: Some(10),
        });
        let val = serde_json::to_value(&rpc).unwrap();
        assert_eq!(val["action"], "execute_sql");
        assert!(rpc.is_read_only());
        assert!(!rpc.requires_file_mutation_grant());
    }
}
