//! Read-only SQLite browser & bounded SQL runner (`SQLITE_OPEN_READ_ONLY` +
//! `PRAGMA query_only = ON` + `5 s` progress handler timeout + `2,000`-row cap).

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags, types::ValueRef};
use vibex_core::{
    DATA_SQL_TIMEOUT_MS, DataCellValue, DataColumnMeta, DataColumnType, DataCsvExport,
    DataDocumentSnapshot, DataRelationKind, DataRelationSummary, DataSessionId, DataSortDirection,
    DataSortSpec, DataSourceFormat, DataSqlQueryResult, DataViewport, MAX_DATA_CSV_EXPORT_ROWS,
    MAX_DATA_SQL_ROWS, MAX_SQLITE_SOURCE_BYTES, VibexError, VibexResult, WorkspaceId,
    clamp_data_viewport_dimensions,
};

const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";

pub(crate) struct SqliteSession {
    pub(crate) path: PathBuf,
    pub(crate) display_path: String,
    pub(crate) title: String,
    pub(crate) workspace_id: Option<WorkspaceId>,
    pub(crate) file_size_bytes: u64,
    pub(crate) relations: Vec<DataRelationSummary>,
    pub(crate) active_relation: String,
    pub(crate) columns_by_relation: std::collections::BTreeMap<String, Vec<DataColumnMeta>>,
}

impl SqliteSession {
    pub(crate) fn open(
        resolved_path: PathBuf,
        display_path: String,
        title: String,
        workspace_id: Option<WorkspaceId>,
    ) -> VibexResult<Self> {
        let meta = fs::metadata(&resolved_path).map_err(|err| {
            VibexError::storage(
                "data_source_metadata_failed",
                format!("failed to inspect SQLite file: {err}"),
            )
        })?;
        if !meta.is_file() {
            return Err(VibexError::validation(
                "data_source_not_regular_file",
                "target path is not a regular file",
            ));
        }
        let file_size_bytes = meta.len();
        if file_size_bytes == 0 || file_size_bytes as usize > MAX_SQLITE_SOURCE_BYTES {
            return Err(VibexError::validation(
                "data_source_size_exceeded",
                "SQLite file is empty or exceeds the 512 MiB limit",
            ));
        }

        // Verify SQLite magic header before handing the path to rusqlite.
        let mut magic = [0u8; 16];
        let mut f = fs::File::open(&resolved_path).map_err(|err| {
            VibexError::storage(
                "data_source_read_failed",
                format!("failed to open file: {err}"),
            )
        })?;
        f.read_exact(&mut magic).map_err(|_| {
            VibexError::validation(
                "data_sqlite_invalid_header",
                "file is too short to be a valid SQLite 3 database",
            )
        })?;
        if &magic != SQLITE_MAGIC {
            return Err(VibexError::validation(
                "data_sqlite_invalid_header",
                "file does not have a valid SQLite 3 header",
            ));
        }

        let conn = open_readonly_connection(&resolved_path)?;
        let mut relations = Vec::new();
        let mut columns_by_relation = std::collections::BTreeMap::new();

        {
            let mut stmt = conn
                .prepare(
                    "SELECT name, type, sql FROM sqlite_master \
                     WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' \
                     ORDER BY CASE type WHEN 'table' THEN 0 ELSE 1 END, name ASC",
                )
                .map_err(|err| VibexError::storage("data_sqlite_schema_failed", err.to_string()))?;

            let rows = stmt
                .query_map([], |row| {
                    let name: String = row.get(0)?;
                    let kind_str: String = row.get(1)?;
                    let sql_def: Option<String> = row.get(2)?;
                    Ok((name, kind_str, sql_def))
                })
                .map_err(|err| VibexError::storage("data_sqlite_schema_failed", err.to_string()))?;

            for item in rows {
                let (name, kind_str, sql_def) = item.map_err(|err| {
                    VibexError::storage("data_sqlite_schema_failed", err.to_string())
                })?;
                let kind = if kind_str == "view" {
                    DataRelationKind::View
                } else {
                    DataRelationKind::Table
                };
                let cols = load_relation_columns(&conn, &name)?;
                let row_count =
                    count_relation_rows_bounded(&conn, &name, Duration::from_millis(350));
                relations.push(DataRelationSummary {
                    name: name.clone(),
                    kind,
                    row_count,
                    column_count: cols.len(),
                    sql_definition: sql_def,
                });
                columns_by_relation.insert(name, cols);
            }
        }

        let active_relation = relations
            .first()
            .map(|r| r.name.clone())
            .unwrap_or_default();

        Ok(Self {
            path: resolved_path,
            display_path,
            title,
            workspace_id,
            file_size_bytes,
            relations,
            active_relation,
            columns_by_relation,
        })
    }

    pub(crate) fn snapshot(&self, session_id: DataSessionId) -> DataDocumentSnapshot {
        let active_summary = self
            .relations
            .iter()
            .find(|r| r.name == self.active_relation);
        let columns = self
            .columns_by_relation
            .get(&self.active_relation)
            .cloned()
            .unwrap_or_default();
        let total_rows = active_summary.and_then(|r| r.row_count).unwrap_or(0);
        let schema_ddl = active_summary.and_then(|r| r.sql_definition.clone());

        DataDocumentSnapshot {
            session_id,
            workspace_id: self.workspace_id.clone(),
            path: self.display_path.clone(),
            title: self.title.clone(),
            format: DataSourceFormat::Sqlite,
            file_size_bytes: self.file_size_bytes,
            editable: false,
            dirty: false,
            encoding: None,
            delimiter: None,
            has_header: true,
            relations: self.relations.clone(),
            active_relation: self.active_relation.clone(),
            columns,
            total_rows,
            row_group_count: None,
            compression: None,
            schema_ddl,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn read_viewport(
        &mut self,
        session_id: DataSessionId,
        relation: Option<String>,
        row_start: u64,
        row_count: usize,
        col_start: usize,
        col_count: usize,
        sort: Option<DataSortSpec>,
        filter: Option<String>,
    ) -> VibexResult<DataViewport> {
        let target_relation = relation
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| self.active_relation.clone());

        if target_relation.is_empty() {
            return Ok(DataViewport {
                session_id,
                relation: String::new(),
                row_start: 0,
                row_count: 0,
                col_start: 0,
                col_count: 0,
                total_rows: 0,
                total_cols: 0,
                columns: Vec::new(),
                rows: Vec::new(),
                sort: None,
                filter: None,
                filtered_total_rows: 0,
            });
        }

        let all_cols = self
            .columns_by_relation
            .get(&target_relation)
            .cloned()
            .ok_or_else(|| {
                VibexError::validation(
                    "data_relation_not_found",
                    format!("table or view '{target_relation}' does not exist"),
                )
            })?;
        self.active_relation = target_relation.clone();

        let total_cols = all_cols.len();
        let (clamped_rows, clamped_cols) = clamp_data_viewport_dimensions(row_count, col_count);
        let col_start = col_start.min(total_cols);
        let col_end = (col_start + clamped_cols).min(total_cols);
        let visible_cols = all_cols[col_start..col_end].to_vec();

        if visible_cols.is_empty() {
            return Ok(DataViewport {
                session_id,
                relation: target_relation,
                row_start: 0,
                row_count: 0,
                col_start,
                col_count: 0,
                total_rows: 0,
                total_cols,
                columns: Vec::new(),
                rows: Vec::new(),
                sort,
                filter,
                filtered_total_rows: 0,
            });
        }

        let conn = open_readonly_connection(&self.path)?;
        let _guard = install_query_timeout(&conn, Duration::from_millis(DATA_SQL_TIMEOUT_MS));

        let quoted_table = quote_sqlite_ident(&target_relation);
        let select_cols = visible_cols
            .iter()
            .map(|c| quote_sqlite_ident(&c.name))
            .collect::<Vec<_>>()
            .join(", ");

        let filter_trimmed = filter
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(str::to_string);

        let where_clause = if filter_trimmed.is_some() {
            let predicates = all_cols
                .iter()
                .map(|c| {
                    format!(
                        "CAST({} AS TEXT) LIKE ?1 ESCAPE '\\'",
                        quote_sqlite_ident(&c.name)
                    )
                })
                .collect::<Vec<_>>()
                .join(" OR ");
            format!(" WHERE ({predicates})")
        } else {
            String::new()
        };

        let order_clause = sort
            .and_then(|spec| all_cols.get(spec.column_index).map(|c| (c, spec.direction)))
            .map(|(col, dir)| {
                let dir_kw = match dir {
                    DataSortDirection::Asc => "ASC",
                    DataSortDirection::Desc => "DESC",
                };
                format!(" ORDER BY {} {dir_kw}", quote_sqlite_ident(&col.name))
            })
            .unwrap_or_default();

        let like_pattern = filter_trimmed
            .as_deref()
            .map(|q| format!("%{}%", escape_sqlite_like(q)));

        let total_rows = self
            .relations
            .iter()
            .find(|r| r.name == target_relation)
            .and_then(|r| r.row_count)
            .unwrap_or(0);

        let filtered_total_rows = if let Some(ref pat) = like_pattern {
            let count_sql = format!("SELECT COUNT(*) FROM {quoted_table}{where_clause}");
            conn.query_row(&count_sql, [pat.as_str()], |row| row.get::<_, i64>(0))
                .map(|n| n.max(0) as u64)
                .unwrap_or(total_rows)
        } else {
            total_rows
        };

        let query_sql = format!(
            "SELECT {select_cols} FROM {quoted_table}{where_clause}{order_clause} LIMIT {clamped_rows} OFFSET {row_start}"
        );
        let mut stmt = conn
            .prepare(&query_sql)
            .map_err(|err| VibexError::storage("data_sqlite_query_failed", err.to_string()))?;

        let col_n = visible_cols.len();
        let rows_iter = if let Some(ref pat) = like_pattern {
            stmt.query([pat.as_str()])
        } else {
            stmt.query([])
        }
        .map_err(|err| map_sqlite_error(err, &_guard))?;

        let rows = collect_rusqlite_rows(rows_iter, col_n, clamped_rows, &_guard)?;
        let fetched_len = rows.len();

        Ok(DataViewport {
            session_id,
            relation: target_relation,
            row_start,
            row_count: fetched_len,
            col_start,
            col_count: visible_cols.len(),
            total_rows: total_rows.max(row_start + fetched_len as u64),
            total_cols,
            columns: visible_cols,
            rows,
            sort,
            filter: filter_trimmed,
            filtered_total_rows: filtered_total_rows.max(row_start + fetched_len as u64),
        })
    }

    pub(crate) fn execute_sql(
        &self,
        sql: &str,
        limit: Option<usize>,
    ) -> VibexResult<DataSqlQueryResult> {
        let trimmed = sql.trim().trim_end_matches(';').trim();
        if trimmed.is_empty() {
            return Err(VibexError::validation(
                "data_sql_empty",
                "SQL query must not be empty",
            ));
        }

        let cap = limit
            .unwrap_or(MAX_DATA_SQL_ROWS)
            .clamp(1, MAX_DATA_SQL_ROWS);
        let conn = open_readonly_connection(&self.path)?;
        let timeout_guard =
            install_query_timeout(&conn, Duration::from_millis(DATA_SQL_TIMEOUT_MS));
        let started = Instant::now();

        let mut stmt = conn.prepare(trimmed).map_err(|err| {
            VibexError::validation("data_sql_syntax_error", format!("SQL error: {err}"))
        })?;
        if !stmt.readonly() {
            return Err(VibexError::permission(
                "data_sql_write_rejected",
                "SQLite browser is strictly read-only; write statements are not permitted",
            ));
        }

        let col_count = stmt.column_count();
        let columns: Vec<DataColumnMeta> = (0..col_count)
            .map(|idx| {
                let name = stmt
                    .column_name(idx)
                    .map(str::to_string)
                    .unwrap_or_else(|_| format!("col_{idx}"));
                DataColumnMeta {
                    index: idx,
                    name,
                    data_type: DataColumnType::Unknown,
                    raw_type: "ANY".to_string(),
                    nullable: true,
                    primary_key: false,
                }
            })
            .collect();

        let rows_iter = stmt
            .query([])
            .map_err(|err| map_sqlite_error(err, &timeout_guard))?;
        let mut rows = collect_rusqlite_rows(rows_iter, col_count, cap + 1, &timeout_guard)?;
        let truncated = rows.len() > cap;
        if truncated {
            rows.truncate(cap);
        }
        let elapsed_ms = started.elapsed().as_millis() as u64;

        Ok(DataSqlQueryResult {
            columns,
            row_count: rows.len(),
            rows,
            truncated,
            elapsed_ms,
        })
    }

    pub(crate) fn export_csv(
        &self,
        relation: Option<String>,
        sql: Option<String>,
        max_rows: Option<usize>,
    ) -> VibexResult<DataCsvExport> {
        let cap = max_rows
            .unwrap_or(MAX_DATA_CSV_EXPORT_ROWS)
            .clamp(1, MAX_DATA_CSV_EXPORT_ROWS);
        let (name_stem, columns, rows, truncated) =
            if let Some(query) = sql.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
                let res = self.execute_sql(query, Some(cap.min(MAX_DATA_SQL_ROWS)))?;
                (
                    "query_result".to_string(),
                    res.columns,
                    res.rows,
                    res.truncated,
                )
            } else {
                let target = relation
                    .filter(|r| !r.is_empty())
                    .unwrap_or_else(|| self.active_relation.clone());
                if target.is_empty() {
                    return Err(VibexError::validation(
                        "data_relation_not_found",
                        "database has no tables to export",
                    ));
                }
                let cols = self
                    .columns_by_relation
                    .get(&target)
                    .cloned()
                    .ok_or_else(|| {
                        VibexError::validation(
                            "data_relation_not_found",
                            format!("table or view '{target}' does not exist"),
                        )
                    })?;
                let conn = open_readonly_connection(&self.path)?;
                let timeout_guard =
                    install_query_timeout(&conn, Duration::from_millis(DATA_SQL_TIMEOUT_MS));
                let select_cols = cols
                    .iter()
                    .map(|c| quote_sqlite_ident(&c.name))
                    .collect::<Vec<_>>()
                    .join(", ");
                let q = format!(
                    "SELECT {select_cols} FROM {} LIMIT {}",
                    quote_sqlite_ident(&target),
                    cap + 1
                );
                let mut stmt = conn.prepare(&q).map_err(|err| {
                    VibexError::storage("data_sqlite_query_failed", err.to_string())
                })?;
                let iter = stmt
                    .query([])
                    .map_err(|err| map_sqlite_error(err, &timeout_guard))?;
                let mut rows = collect_rusqlite_rows(iter, cols.len(), cap + 1, &timeout_guard)?;
                let truncated = rows.len() > cap;
                if truncated {
                    rows.truncate(cap);
                }
                (target, cols, rows, truncated)
            };

        let mut buf = Vec::new();
        {
            let mut writer = csv::WriterBuilder::new().from_writer(&mut buf);
            let header: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
            writer
                .write_record(&header)
                .map_err(|err| VibexError::storage("data_csv_serialize_failed", err.to_string()))?;
            for row in &rows {
                let fields: Vec<&str> = row
                    .iter()
                    .map(|c| if c.is_null { "" } else { c.display.as_str() })
                    .collect();
                writer.write_record(&fields).map_err(|err| {
                    VibexError::storage("data_csv_serialize_failed", err.to_string())
                })?;
            }
            writer
                .flush()
                .map_err(|err| VibexError::storage("data_csv_serialize_failed", err.to_string()))?;
        }
        let csv_text = String::from_utf8(buf)
            .map_err(|err| VibexError::storage("data_csv_serialize_failed", err.to_string()))?;
        Ok(DataCsvExport {
            suggested_name: format!("{name_stem}.csv"),
            csv_text,
            row_count: rows.len(),
            truncated,
        })
    }
}

fn open_readonly_connection(path: &Path) -> VibexResult<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|err| {
        VibexError::storage(
            "data_sqlite_open_failed",
            format!("failed to open SQLite database read-only: {err}"),
        )
    })?;
    conn.execute_batch("PRAGMA query_only = ON; PRAGMA temp_store = MEMORY;")
        .map_err(|err| {
            VibexError::storage(
                "data_sqlite_pragma_failed",
                format!("failed to configure read-only SQLite guard: {err}"),
            )
        })?;
    Ok(conn)
}

fn load_relation_columns(conn: &Connection, relation: &str) -> VibexResult<Vec<DataColumnMeta>> {
    let sql = format!("PRAGMA table_info({})", quote_sqlite_ident(relation));
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|err| VibexError::storage("data_sqlite_schema_failed", err.to_string()))?;
    let rows = stmt
        .query_map([], |row| {
            let cid: usize = row.get::<_, i64>(0)?.max(0) as usize;
            let name: String = row.get(1)?;
            let raw_type: String = row.get::<_, Option<String>>(2)?.unwrap_or_default();
            let notnull: i64 = row.get(3)?;
            let pk: i64 = row.get(5)?;
            Ok(DataColumnMeta {
                index: cid,
                name,
                data_type: classify_sqlite_type(&raw_type),
                raw_type: if raw_type.is_empty() {
                    "ANY".to_string()
                } else {
                    raw_type
                },
                nullable: notnull == 0,
                primary_key: pk > 0,
            })
        })
        .map_err(|err| VibexError::storage("data_sqlite_schema_failed", err.to_string()))?;

    let mut cols = Vec::new();
    for col in rows {
        cols.push(
            col.map_err(|err| VibexError::storage("data_sqlite_schema_failed", err.to_string()))?,
        );
    }
    Ok(cols)
}

fn count_relation_rows_bounded(conn: &Connection, relation: &str, budget: Duration) -> Option<u64> {
    let _guard = install_query_timeout(conn, budget);
    let sql = format!("SELECT COUNT(*) FROM {}", quote_sqlite_ident(relation));
    conn.query_row(&sql, [], |row| row.get::<_, i64>(0))
        .ok()
        .map(|n| n.max(0) as u64)
}

struct QueryTimeoutFlag(Arc<AtomicBool>);

fn install_query_timeout(conn: &Connection, budget: Duration) -> QueryTimeoutFlag {
    let deadline = Instant::now() + budget;
    let timed_out = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&timed_out);
    conn.progress_handler(
        10_000,
        Some(move || {
            if Instant::now() >= deadline {
                flag.store(true, Ordering::Release);
                true
            } else {
                false
            }
        }),
    );
    QueryTimeoutFlag(timed_out)
}

fn map_sqlite_error(err: rusqlite::Error, flag: &QueryTimeoutFlag) -> VibexError {
    if flag.0.load(Ordering::Acquire) {
        return VibexError::process(
            "data_sql_timeout",
            format!(
                "SQLite query exceeded the {} ms execution timeout",
                DATA_SQL_TIMEOUT_MS
            ),
        );
    }
    VibexError::storage("data_sqlite_query_failed", format!("SQLite error: {err}"))
}

fn collect_rusqlite_rows(
    mut rows: rusqlite::Rows<'_>,
    col_count: usize,
    max_rows: usize,
    flag: &QueryTimeoutFlag,
) -> VibexResult<Vec<Vec<DataCellValue>>> {
    let mut out = Vec::new();
    while out.len() < max_rows {
        match rows.next() {
            Ok(Some(row)) => {
                let mut cells = Vec::with_capacity(col_count);
                for idx in 0..col_count {
                    let cell = match row.get_ref(idx) {
                        Ok(ValueRef::Null) => DataCellValue::null(),
                        Ok(ValueRef::Integer(i)) => DataCellValue::integer(i),
                        Ok(ValueRef::Real(f)) => DataCellValue::float(f),
                        Ok(ValueRef::Text(bytes)) => {
                            DataCellValue::text(String::from_utf8_lossy(bytes).into_owned())
                        }
                        Ok(ValueRef::Blob(bytes)) => {
                            let preview_len = bytes.len().min(12);
                            let hex = bytes[..preview_len]
                                .iter()
                                .map(|b| format!("{b:02X}"))
                                .collect::<Vec<_>>()
                                .join(" ");
                            let suffix = if bytes.len() > preview_len { " .." } else { "" };
                            DataCellValue {
                                display: format!("BLOB({} B) {hex}{suffix}", bytes.len()),
                                is_null: false,
                                is_numeric: false,
                                numeric_value: None,
                            }
                        }
                        Err(_) => DataCellValue::null(),
                    };
                    cells.push(cell);
                }
                out.push(cells);
            }
            Ok(None) => break,
            Err(err) => return Err(map_sqlite_error(err, flag)),
        }
    }
    Ok(out)
}

fn quote_sqlite_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn escape_sqlite_like(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn classify_sqlite_type(raw: &str) -> DataColumnType {
    let upper = raw.trim().to_ascii_uppercase();
    if upper.contains("INT") {
        DataColumnType::Integer
    } else if upper.contains("REAL")
        || upper.contains("FLOA")
        || upper.contains("DOUB")
        || upper.contains("NUM")
        || upper.contains("DEC")
    {
        DataColumnType::Float
    } else if upper.contains("BOOL") {
        DataColumnType::Boolean
    } else if upper.contains("BLOB") {
        DataColumnType::Binary
    } else if upper.contains("DATE") || upper.contains("TIME") {
        DataColumnType::DateTime
    } else if upper.contains("JSON") {
        DataColumnType::Json
    } else if upper.is_empty() {
        DataColumnType::Unknown
    } else {
        DataColumnType::Text
    }
}
