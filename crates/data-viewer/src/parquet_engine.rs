//! Bounded Apache Parquet reader with O(1) footer metadata inspection,
//! row-group-skipping pagination, bounded filter/sort, and CSV export.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

use parquet::basic::{ConvertedType, LogicalType, Repetition, Type as PhysicalType};
use parquet::file::reader::{FileReader, SerializedFileReader};
use parquet::record::{Field, Row};
use parquet::schema::printer::print_schema;
use parquet::schema::types::Type as SchemaType;
use vibex_core::{
    DataCellValue, DataColumnMeta, DataColumnType, DataCsvExport, DataDocumentSnapshot,
    DataRelationKind, DataRelationSummary, DataSessionId, DataSortDirection, DataSortSpec,
    DataSourceFormat, DataViewport, MAX_DATA_CSV_EXPORT_ROWS, MAX_PARQUET_SOURCE_BYTES, VibexError,
    VibexResult, WorkspaceId, clamp_data_viewport_dimensions,
};

use crate::csv_engine::compare_cell_strings;

const PARQUET_MAGIC: &[u8; 4] = b"PAR1";
const MAX_PARQUET_FILTER_SORT_SCAN_ROWS: usize = 50_000;

pub(crate) struct ParquetSession {
    pub(crate) path: PathBuf,
    pub(crate) display_path: String,
    pub(crate) title: String,
    pub(crate) workspace_id: Option<WorkspaceId>,
    pub(crate) file_size_bytes: u64,
    pub(crate) columns: Vec<DataColumnMeta>,
    pub(crate) total_rows: u64,
    pub(crate) row_group_count: usize,
    pub(crate) row_group_rows: Vec<u64>,
    pub(crate) compression: Option<String>,
    pub(crate) schema_ddl: String,
}

impl ParquetSession {
    pub(crate) fn open(
        resolved_path: PathBuf,
        display_path: String,
        title: String,
        workspace_id: Option<WorkspaceId>,
    ) -> VibexResult<Self> {
        let meta = fs::metadata(&resolved_path).map_err(|err| {
            VibexError::storage(
                "data_source_metadata_failed",
                format!("failed to inspect Parquet file: {err}"),
            )
        })?;
        if !meta.is_file() {
            return Err(VibexError::validation(
                "data_source_not_regular_file",
                "target path is not a regular file",
            ));
        }
        let file_size_bytes = meta.len();
        if file_size_bytes < 12 || file_size_bytes as usize > MAX_PARQUET_SOURCE_BYTES {
            return Err(VibexError::validation(
                "data_source_size_exceeded",
                "Parquet file is too small or exceeds the 256 MiB limit",
            ));
        }

        // Verify PAR1 magic at both start and end of file before invoking Parquet reader.
        let mut f = File::open(&resolved_path).map_err(|err| {
            VibexError::storage(
                "data_source_read_failed",
                format!("failed to open file: {err}"),
            )
        })?;
        let mut head = [0u8; 4];
        let mut tail = [0u8; 4];
        f.read_exact(&mut head).map_err(|_| {
            VibexError::validation(
                "data_parquet_invalid_magic",
                "file is not a valid Parquet file",
            )
        })?;
        f.seek(SeekFrom::End(-4)).map_err(|_| {
            VibexError::validation(
                "data_parquet_invalid_magic",
                "file is not a valid Parquet file",
            )
        })?;
        f.read_exact(&mut tail).map_err(|_| {
            VibexError::validation(
                "data_parquet_invalid_magic",
                "file is not a valid Parquet file",
            )
        })?;
        if &head != PARQUET_MAGIC || &tail != PARQUET_MAGIC {
            return Err(VibexError::validation(
                "data_parquet_invalid_magic",
                "file does not have valid PAR1 Parquet magic bytes",
            ));
        }
        f.seek(SeekFrom::Start(0)).map_err(|err| {
            VibexError::storage(
                "data_source_read_failed",
                format!("failed to rewind file: {err}"),
            )
        })?;

        let reader = SerializedFileReader::new(f).map_err(|err| {
            VibexError::validation(
                "data_parquet_open_failed",
                format!("failed to parse Parquet metadata: {err}"),
            )
        })?;
        let metadata = reader.metadata();
        let file_meta = metadata.file_metadata();
        let total_rows = file_meta.num_rows().max(0) as u64;
        let row_group_count = metadata.num_row_groups();

        let mut row_group_rows = Vec::with_capacity(row_group_count);
        let mut codecs = BTreeSet::new();
        for rg_idx in 0..row_group_count {
            let rg = metadata.row_group(rg_idx);
            row_group_rows.push(rg.num_rows().max(0) as u64);
            for col_idx in 0..rg.num_columns() {
                codecs.insert(format!("{:?}", rg.column(col_idx).compression()));
            }
        }
        let compression =
            (!codecs.is_empty()).then(|| codecs.into_iter().collect::<Vec<_>>().join(", "));

        let schema = file_meta.schema();
        let mut schema_buf = Vec::new();
        print_schema(&mut schema_buf, schema);
        let schema_ddl = String::from_utf8_lossy(&schema_buf).into_owned();

        let columns: Vec<DataColumnMeta> = schema
            .get_fields()
            .iter()
            .enumerate()
            .map(|(index, field)| parquet_field_to_column_meta(index, field))
            .collect();

        Ok(Self {
            path: resolved_path,
            display_path,
            title,
            workspace_id,
            file_size_bytes,
            columns,
            total_rows,
            row_group_count,
            row_group_rows,
            compression,
            schema_ddl,
        })
    }

    pub(crate) fn snapshot(&self, session_id: DataSessionId) -> DataDocumentSnapshot {
        let relation_name = Path::new(&self.title)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.title)
            .to_string();
        DataDocumentSnapshot {
            session_id,
            workspace_id: self.workspace_id.clone(),
            path: self.display_path.clone(),
            title: self.title.clone(),
            format: DataSourceFormat::Parquet,
            file_size_bytes: self.file_size_bytes,
            editable: false,
            dirty: false,
            encoding: None,
            delimiter: None,
            has_header: true,
            relations: vec![DataRelationSummary {
                name: relation_name.clone(),
                kind: DataRelationKind::File,
                row_count: Some(self.total_rows),
                column_count: self.columns.len(),
                sql_definition: Some(self.schema_ddl.clone()),
            }],
            active_relation: relation_name,
            columns: self.columns.clone(),
            total_rows: self.total_rows,
            row_group_count: Some(self.row_group_count),
            compression: self.compression.clone(),
            schema_ddl: Some(self.schema_ddl.clone()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn read_viewport(
        &self,
        session_id: DataSessionId,
        row_start: u64,
        row_count: usize,
        col_start: usize,
        col_count: usize,
        sort: Option<DataSortSpec>,
        filter: Option<String>,
    ) -> VibexResult<DataViewport> {
        let total_cols = self.columns.len();
        let (clamped_rows, clamped_cols) = clamp_data_viewport_dimensions(row_count, col_count);
        let col_start = col_start.min(total_cols);
        let col_end = (col_start + clamped_cols).min(total_cols);
        let visible_cols = self.columns[col_start..col_end].to_vec();

        let filter_norm = filter
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(str::to_lowercase);

        let relation_name = Path::new(&self.title)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.title)
            .to_string();

        let f = File::open(&self.path).map_err(|err| {
            VibexError::storage(
                "data_source_read_failed",
                format!("failed to open file: {err}"),
            )
        })?;
        let reader = SerializedFileReader::new(f)
            .map_err(|err| VibexError::validation("data_parquet_open_failed", err.to_string()))?;

        // Fast O(row-group) direct seek when no filter and no sort is active.
        if filter_norm.is_none() && sort.is_none() {
            let mut out_rows = Vec::with_capacity(clamped_rows);
            let mut cumulative: u64 = 0;
            let wanted_end = row_start.saturating_add(clamped_rows as u64);

            for (rg_idx, &rg_len) in self.row_group_rows.iter().enumerate() {
                let rg_end = cumulative.saturating_add(rg_len);
                if rg_end <= row_start {
                    cumulative = rg_end;
                    continue;
                }
                if cumulative >= wanted_end {
                    break;
                }
                let rg_reader = reader.get_row_group(rg_idx).map_err(|err| {
                    VibexError::storage("data_parquet_read_failed", err.to_string())
                })?;
                let iter = rg_reader.get_row_iter(None).map_err(|err| {
                    VibexError::storage("data_parquet_read_failed", err.to_string())
                })?;
                let skip_in_rg = row_start.saturating_sub(cumulative) as usize;
                for row_res in iter.skip(skip_in_rg) {
                    if out_rows.len() >= clamped_rows {
                        break;
                    }
                    let row = row_res.map_err(|err| {
                        VibexError::storage("data_parquet_read_failed", err.to_string())
                    })?;
                    out_rows.push(project_parquet_row(&row, col_start, col_end));
                }
                cumulative = rg_end;
            }

            return Ok(DataViewport {
                session_id,
                relation: relation_name,
                row_start,
                row_count: out_rows.len(),
                col_start,
                col_count: visible_cols.len(),
                total_rows: self.total_rows,
                total_cols,
                columns: visible_cols,
                rows: out_rows,
                sort: None,
                filter: None,
                filtered_total_rows: self.total_rows,
            });
        }

        // Bounded scan path when filtering or sorting across rows.
        let mut scanned: Vec<Vec<DataCellValue>> = Vec::new();
        let iter = reader
            .get_row_iter(None)
            .map_err(|err| VibexError::storage("data_parquet_read_failed", err.to_string()))?;
        for row_res in iter.take(MAX_PARQUET_FILTER_SORT_SCAN_ROWS) {
            let row = row_res
                .map_err(|err| VibexError::storage("data_parquet_read_failed", err.to_string()))?;
            let full_cells = project_parquet_row(&row, 0, total_cols);
            if let Some(ref needle) = filter_norm
                && !full_cells
                    .iter()
                    .any(|c| c.display.to_lowercase().contains(needle))
            {
                continue;
            }
            scanned.push(full_cells);
        }

        if let Some(sort_spec) = sort
            && sort_spec.column_index < total_cols
        {
            let col = sort_spec.column_index;
            let numeric = self.columns[col].data_type.is_numeric();
            scanned.sort_by(|a, b| {
                let va = a.get(col).map(|c| c.display.as_str()).unwrap_or("");
                let vb = b.get(col).map(|c| c.display.as_str()).unwrap_or("");
                let ord = compare_cell_strings(va, vb, numeric);
                match sort_spec.direction {
                    DataSortDirection::Asc => ord,
                    DataSortDirection::Desc => ord.reverse(),
                }
            });
        }

        let filtered_total_rows = scanned.len() as u64;
        let start = (row_start as usize).min(scanned.len());
        let end = (start + clamped_rows).min(scanned.len());
        let out_rows = scanned[start..end]
            .iter()
            .map(|r| r[col_start..col_end.min(r.len())].to_vec())
            .collect::<Vec<_>>();

        Ok(DataViewport {
            session_id,
            relation: relation_name,
            row_start: start as u64,
            row_count: out_rows.len(),
            col_start,
            col_count: visible_cols.len(),
            total_rows: self.total_rows,
            total_cols,
            columns: visible_cols,
            rows: out_rows,
            sort,
            filter: filter_norm,
            filtered_total_rows,
        })
    }

    pub(crate) fn export_csv(&self, max_rows: Option<usize>) -> VibexResult<DataCsvExport> {
        let cap = max_rows
            .unwrap_or(MAX_DATA_CSV_EXPORT_ROWS)
            .clamp(1, MAX_DATA_CSV_EXPORT_ROWS);
        let f = File::open(&self.path).map_err(|err| {
            VibexError::storage(
                "data_source_read_failed",
                format!("failed to open file: {err}"),
            )
        })?;
        let reader = SerializedFileReader::new(f)
            .map_err(|err| VibexError::validation("data_parquet_open_failed", err.to_string()))?;

        let mut buf = Vec::new();
        let mut exported = 0usize;
        let total_cols = self.columns.len();
        {
            let mut writer = csv::WriterBuilder::new().from_writer(&mut buf);
            let header: Vec<&str> = self.columns.iter().map(|c| c.name.as_str()).collect();
            writer
                .write_record(&header)
                .map_err(|err| VibexError::storage("data_csv_serialize_failed", err.to_string()))?;

            let iter = reader
                .get_row_iter(None)
                .map_err(|err| VibexError::storage("data_parquet_read_failed", err.to_string()))?;
            for row_res in iter.take(cap) {
                let row = row_res.map_err(|err| {
                    VibexError::storage("data_parquet_read_failed", err.to_string())
                })?;
                let cells = project_parquet_row(&row, 0, total_cols);
                let fields: Vec<&str> = cells
                    .iter()
                    .map(|c| if c.is_null { "" } else { c.display.as_str() })
                    .collect();
                writer.write_record(&fields).map_err(|err| {
                    VibexError::storage("data_csv_serialize_failed", err.to_string())
                })?;
                exported += 1;
            }
            writer
                .flush()
                .map_err(|err| VibexError::storage("data_csv_serialize_failed", err.to_string()))?;
        }
        let csv_text = String::from_utf8(buf)
            .map_err(|err| VibexError::storage("data_csv_serialize_failed", err.to_string()))?;
        let stem = Path::new(&self.title)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("export");
        Ok(DataCsvExport {
            suggested_name: format!("{stem}.csv"),
            csv_text,
            row_count: exported,
            truncated: self.total_rows > exported as u64,
        })
    }
}

fn project_parquet_row(row: &Row, col_start: usize, col_end: usize) -> Vec<DataCellValue> {
    let mut cells = Vec::with_capacity(col_end.saturating_sub(col_start));
    for idx in col_start..col_end {
        let cell = row
            .get_column_iter()
            .nth(idx)
            .map(|(_, field)| parquet_field_to_cell(field))
            .unwrap_or_else(DataCellValue::null);
        cells.push(cell);
    }
    cells
}

fn parquet_field_to_cell(field: &Field) -> DataCellValue {
    match field {
        Field::Null => DataCellValue::null(),
        Field::Bool(v) => DataCellValue {
            display: v.to_string(),
            is_null: false,
            is_numeric: false,
            numeric_value: None,
        },
        Field::Byte(v) => DataCellValue::integer(i64::from(*v)),
        Field::Short(v) => DataCellValue::integer(i64::from(*v)),
        Field::Int(v) => DataCellValue::integer(i64::from(*v)),
        Field::Long(v) => DataCellValue::integer(*v),
        Field::UByte(v) => DataCellValue::integer(i64::from(*v)),
        Field::UShort(v) => DataCellValue::integer(i64::from(*v)),
        Field::UInt(v) => DataCellValue::integer(i64::from(*v)),
        Field::ULong(v) => DataCellValue {
            display: v.to_string(),
            is_null: false,
            is_numeric: true,
            numeric_value: Some(*v as f64),
        },
        Field::Float16(v) => DataCellValue::float(f64::from(v.to_f32())),
        Field::Float(v) => DataCellValue::float(f64::from(*v)),
        Field::Double(v) => DataCellValue::float(*v),
        Field::Decimal(_) => DataCellValue::text(field.to_string()),
        Field::Str(s) => DataCellValue::text(s.clone()),
        Field::Bytes(b) => {
            let slice = b.data();
            let preview_len = slice.len().min(12);
            let hex = slice[..preview_len]
                .iter()
                .map(|byte| format!("{byte:02X}"))
                .collect::<Vec<_>>()
                .join(" ");
            let suffix = if slice.len() > preview_len { " .." } else { "" };
            DataCellValue {
                display: format!("BYTES({} B) {hex}{suffix}", slice.len()),
                is_null: false,
                is_numeric: false,
                numeric_value: None,
            }
        }
        Field::Date(days) => DataCellValue {
            display: format_days_since_epoch(*days),
            is_null: false,
            is_numeric: false,
            numeric_value: None,
        },
        Field::TimestampMillis(ms) => DataCellValue {
            display: format!("{ms} ms"),
            is_null: false,
            is_numeric: false,
            numeric_value: None,
        },
        Field::TimestampMicros(us) => DataCellValue {
            display: format!("{us} us"),
            is_null: false,
            is_numeric: false,
            numeric_value: None,
        },
        Field::TimeMillis(ms) => DataCellValue {
            display: format!("{ms} ms"),
            is_null: false,
            is_numeric: false,
            numeric_value: None,
        },
        Field::TimeMicros(us) => DataCellValue {
            display: format!("{us} us"),
            is_null: false,
            is_numeric: false,
            numeric_value: None,
        },
        Field::Group(_) | Field::ListInternal(_) | Field::MapInternal(_) => DataCellValue {
            display: field.to_string(),
            is_null: false,
            is_numeric: false,
            numeric_value: None,
        },
    }
}

fn format_days_since_epoch(days: i32) -> String {
    // Civil calendar conversion from Unix epoch days (Howard Hinnant's algorithm).
    let z = i64::from(days) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}")
}

fn parquet_field_to_column_meta(index: usize, field: &SchemaType) -> DataColumnMeta {
    let basic = field.get_basic_info();
    let name = basic.name().to_string();
    let nullable = !basic.has_repetition() || basic.repetition() != Repetition::REQUIRED;

    match field {
        SchemaType::PrimitiveType { physical_type, .. } => {
            let logical = basic.logical_type_ref();
            let converted = basic.converted_type();
            let (data_type, raw_type) =
                classify_parquet_primitive(*physical_type, logical, converted);
            DataColumnMeta {
                index,
                name,
                data_type,
                raw_type,
                nullable,
                primary_key: false,
            }
        }
        SchemaType::GroupType { .. } => {
            let raw = match basic.logical_type_ref() {
                Some(LogicalType::List) => "LIST".to_string(),
                Some(LogicalType::Map) => "MAP".to_string(),
                _ => "STRUCT".to_string(),
            };
            DataColumnMeta {
                index,
                name,
                data_type: DataColumnType::Json,
                raw_type: raw,
                nullable,
                primary_key: false,
            }
        }
    }
}

fn classify_parquet_primitive(
    physical: PhysicalType,
    logical: Option<&LogicalType>,
    converted: ConvertedType,
) -> (DataColumnType, String) {
    if let Some(lt) = logical {
        match lt {
            LogicalType::String | LogicalType::Enum | LogicalType::Uuid => {
                return (DataColumnType::Text, format!("{lt:?}"));
            }
            LogicalType::Json | LogicalType::Bson => {
                return (DataColumnType::Json, format!("{lt:?}"));
            }
            LogicalType::Date | LogicalType::Time { .. } | LogicalType::Timestamp { .. } => {
                return (DataColumnType::DateTime, format!("{lt:?}"));
            }
            LogicalType::Integer { .. } => {
                return (DataColumnType::Integer, format!("{lt:?}"));
            }
            LogicalType::Decimal { .. } | LogicalType::Float16 => {
                return (DataColumnType::Float, format!("{lt:?}"));
            }
            _ => {}
        }
    }
    match converted {
        ConvertedType::UTF8 | ConvertedType::ENUM => {
            return (DataColumnType::Text, "UTF8".to_string());
        }
        ConvertedType::JSON => return (DataColumnType::Json, "JSON".to_string()),
        ConvertedType::DATE
        | ConvertedType::TIME_MILLIS
        | ConvertedType::TIME_MICROS
        | ConvertedType::TIMESTAMP_MILLIS
        | ConvertedType::TIMESTAMP_MICROS => {
            return (DataColumnType::DateTime, format!("{converted:?}"));
        }
        ConvertedType::DECIMAL => return (DataColumnType::Float, "DECIMAL".to_string()),
        _ => {}
    }
    match physical {
        PhysicalType::BOOLEAN => (DataColumnType::Boolean, "BOOLEAN".to_string()),
        PhysicalType::INT32 => (DataColumnType::Integer, "INT32".to_string()),
        PhysicalType::INT64 => (DataColumnType::Integer, "INT64".to_string()),
        PhysicalType::INT96 => (DataColumnType::DateTime, "INT96".to_string()),
        PhysicalType::FLOAT => (DataColumnType::Float, "FLOAT".to_string()),
        PhysicalType::DOUBLE => (DataColumnType::Float, "DOUBLE".to_string()),
        PhysicalType::BYTE_ARRAY => (DataColumnType::Binary, "BYTE_ARRAY".to_string()),
        PhysicalType::FIXED_LEN_BYTE_ARRAY => {
            (DataColumnType::Binary, "FIXED_LEN_BYTE_ARRAY".to_string())
        }
    }
}
