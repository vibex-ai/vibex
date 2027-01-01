//! Streaming RFC 4180 CSV/TSV engine with automatic encoding & delimiter detection,
//! type inference, bounded viewport slicing, sorting, filtering, and lossless save.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

use vibex_core::{
    DataCellEdit, DataCellValue, DataColumnMeta, DataColumnType, DataCsvExport,
    DataDocumentSnapshot, DataRelationKind, DataRelationSummary, DataSessionId, DataSortDirection,
    DataSortSpec, DataSourceFormat, DataViewport, FileEncoding, MAX_CSV_SOURCE_BYTES,
    MAX_DATA_CSV_EXPORT_ROWS, VibexError, VibexResult, WorkspaceId, clamp_data_viewport_dimensions,
};

pub(crate) struct CsvSession {
    pub(crate) path: PathBuf,
    pub(crate) display_path: String,
    pub(crate) title: String,
    pub(crate) workspace_id: Option<WorkspaceId>,
    pub(crate) format: DataSourceFormat,
    pub(crate) file_size_bytes: u64,
    pub(crate) editable: bool,
    pub(crate) dirty: bool,
    pub(crate) encoding: FileEncoding,
    pub(crate) line_ending_crlf: bool,
    pub(crate) delimiter: char,
    pub(crate) has_header: bool,
    pub(crate) columns: Vec<DataColumnMeta>,
    pub(crate) rows: Vec<Vec<String>>,
}

impl CsvSession {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn open(
        resolved_path: PathBuf,
        display_path: String,
        title: String,
        workspace_id: Option<WorkspaceId>,
        format: DataSourceFormat,
        editable: bool,
        delimiter_override: Option<char>,
        has_header: Option<bool>,
        encoding_override: Option<FileEncoding>,
    ) -> VibexResult<Self> {
        let meta = fs::metadata(&resolved_path).map_err(|err| {
            VibexError::storage(
                "data_source_metadata_failed",
                format!("failed to inspect CSV/TSV file: {err}"),
            )
        })?;
        if !meta.is_file() {
            return Err(VibexError::validation(
                "data_source_not_regular_file",
                "target path is not a regular file",
            ));
        }
        let file_size_bytes = meta.len();
        if file_size_bytes as usize > MAX_CSV_SOURCE_BYTES {
            return Err(VibexError::validation(
                "data_source_size_exceeded",
                format!(
                    "CSV/TSV file ({file_size_bytes} bytes) exceeds the {} MiB interactive limit",
                    MAX_CSV_SOURCE_BYTES / (1024 * 1024)
                ),
            ));
        }
        let bytes = fs::read(&resolved_path).map_err(|err| {
            VibexError::storage(
                "data_source_read_failed",
                format!("failed to read file: {err}"),
            )
        })?;

        let (text, encoding) = vibex_fs::decode_text_bytes(&bytes, false, encoding_override)
            .ok_or_else(|| {
                VibexError::validation(
                    "data_csv_binary_rejected",
                    "file contains binary bytes and cannot be decoded as CSV/TSV",
                )
            })?;
        let line_ending_crlf = text.contains("\r\n");

        let default_delim = if format == DataSourceFormat::Tsv {
            '\t'
        } else {
            ','
        };
        let delimiter = delimiter_override
            .filter(|ch| ch.is_ascii())
            .unwrap_or_else(|| detect_delimiter(&text, default_delim));

        let mut reader = csv::ReaderBuilder::new()
            .delimiter(delimiter as u8)
            .has_headers(false)
            .flexible(true)
            .from_reader(text.as_bytes());

        let mut raw_rows: Vec<Vec<String>> = Vec::new();
        let mut max_cols: usize = 0;
        for record in reader.records() {
            let record = record.map_err(|err| {
                VibexError::validation("data_csv_parse_failed", format!("invalid CSV row: {err}"))
            })?;
            let row: Vec<String> = record.iter().map(str::to_string).collect();
            max_cols = max_cols.max(row.len());
            raw_rows.push(row);
        }

        let has_header_flag = has_header.unwrap_or(true);
        let (header_names, mut data_rows) = if has_header_flag && !raw_rows.is_empty() {
            let header = raw_rows.remove(0);
            (header, raw_rows)
        } else {
            (Vec::new(), raw_rows)
        };

        let col_count = max_cols.max(header_names.len()).max(1);
        for row in &mut data_rows {
            if row.len() < col_count {
                row.resize(col_count, String::new());
            }
        }

        let columns = infer_columns(&header_names, &data_rows, col_count);

        Ok(Self {
            path: resolved_path,
            display_path,
            title,
            workspace_id,
            format,
            file_size_bytes,
            editable,
            dirty: false,
            encoding,
            line_ending_crlf,
            delimiter,
            has_header: has_header_flag,
            columns,
            rows: data_rows,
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
            format: self.format,
            file_size_bytes: self.file_size_bytes,
            editable: self.editable,
            dirty: self.dirty,
            encoding: Some(self.encoding),
            delimiter: Some(self.delimiter),
            has_header: self.has_header,
            relations: vec![DataRelationSummary {
                name: relation_name.clone(),
                kind: DataRelationKind::File,
                row_count: Some(self.rows.len() as u64),
                column_count: self.columns.len(),
                sql_definition: None,
            }],
            active_relation: relation_name,
            columns: self.columns.clone(),
            total_rows: self.rows.len() as u64,
            row_group_count: None,
            compression: None,
            schema_ddl: None,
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
    ) -> DataViewport {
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

        let mut indices: Vec<usize> = match filter_norm.as_deref() {
            Some(needle) => self
                .rows
                .iter()
                .enumerate()
                .filter(|(_, row)| row.iter().any(|cell| cell.to_lowercase().contains(needle)))
                .map(|(i, _)| i)
                .collect(),
            None => (0..self.rows.len()).collect(),
        };

        if let Some(sort_spec) = sort
            && sort_spec.column_index < total_cols
        {
            let col = sort_spec.column_index;
            let numeric_col = self.columns[col].data_type.is_numeric();
            indices.sort_by(|&a, &b| {
                let va = self.rows[a].get(col).map(String::as_str).unwrap_or("");
                let vb = self.rows[b].get(col).map(String::as_str).unwrap_or("");
                let ord = compare_cell_strings(va, vb, numeric_col);
                match sort_spec.direction {
                    DataSortDirection::Asc => ord,
                    DataSortDirection::Desc => ord.reverse(),
                }
            });
        }

        let filtered_total_rows = indices.len() as u64;
        let start = (row_start as usize).min(indices.len());
        let end = (start + clamped_rows).min(indices.len());

        let mut out_rows = Vec::with_capacity(end.saturating_sub(start));
        for &row_idx in &indices[start..end] {
            let src = &self.rows[row_idx];
            let mut cells = Vec::with_capacity(col_end.saturating_sub(col_start));
            for c in col_start..col_end {
                let raw = src.get(c).map(String::as_str).unwrap_or("");
                cells.push(DataCellValue::text(raw));
            }
            out_rows.push(cells);
        }

        let relation_name = Path::new(&self.title)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.title)
            .to_string();

        DataViewport {
            session_id,
            relation: relation_name,
            row_start: start as u64,
            row_count: out_rows.len(),
            col_start,
            col_count: visible_cols.len(),
            total_rows: self.rows.len() as u64,
            total_cols,
            columns: visible_cols,
            rows: out_rows,
            sort,
            filter: filter_norm,
            filtered_total_rows,
        }
    }

    pub(crate) fn update_cells(&mut self, edits: Vec<DataCellEdit>) -> VibexResult<()> {
        if !self.editable {
            return Err(VibexError::permission(
                "data_document_read_only",
                "this data file is read-only",
            ));
        }
        if edits.len() > 2_000 {
            return Err(VibexError::validation(
                "data_edit_batch_too_large",
                "cell edit batch exceeds the 2,000-cell per-request cap",
            ));
        }
        for edit in edits {
            let row_idx = usize::try_from(edit.row).map_err(|_| {
                VibexError::validation("data_cell_out_of_range", "row index overflow")
            })?;
            let total_rows = self.rows.len();
            let row = self.rows.get_mut(row_idx).ok_or_else(|| {
                VibexError::validation(
                    "data_cell_out_of_range",
                    format!("row {row_idx} out of range ({total_rows})"),
                )
            })?;
            if edit.col >= self.columns.len() {
                return Err(VibexError::validation(
                    "data_cell_out_of_range",
                    format!("column {} out of range ({})", edit.col, self.columns.len()),
                ));
            }
            if row.len() <= edit.col {
                row.resize(self.columns.len(), String::new());
            }
            if row[edit.col] != edit.value {
                row[edit.col] = edit.value;
                self.dirty = true;
            }
        }
        Ok(())
    }

    pub(crate) fn save(&mut self) -> VibexResult<()> {
        if !self.editable {
            return Err(VibexError::permission(
                "data_document_read_only",
                "this data file is read-only",
            ));
        }
        let serialized = self.serialize_delimited(self.delimiter, self.rows.len())?;
        let text = if self.line_ending_crlf {
            serialized.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            serialized
        };
        let encoded = encode_text_for_save(&text, self.encoding)?;
        write_file_atomically(&self.path, &encoded)?;
        self.file_size_bytes = encoded.len() as u64;
        self.dirty = false;
        Ok(())
    }

    pub(crate) fn export_csv(&self, max_rows: Option<usize>) -> VibexResult<DataCsvExport> {
        let cap = max_rows
            .unwrap_or(MAX_DATA_CSV_EXPORT_ROWS)
            .clamp(1, MAX_DATA_CSV_EXPORT_ROWS);
        let row_count = self.rows.len().min(cap);
        let truncated = self.rows.len() > cap;
        let csv_text = self.serialize_delimited(',', row_count)?;
        let stem = Path::new(&self.title)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("export");
        Ok(DataCsvExport {
            suggested_name: format!("{stem}.csv"),
            csv_text,
            row_count,
            truncated,
        })
    }

    fn serialize_delimited(&self, delimiter: char, limit_rows: usize) -> VibexResult<String> {
        let mut out = Vec::new();
        {
            let mut writer = csv::WriterBuilder::new()
                .delimiter(delimiter as u8)
                .from_writer(&mut out);
            if self.has_header {
                let header: Vec<&str> = self.columns.iter().map(|c| c.name.as_str()).collect();
                writer.write_record(&header).map_err(|err| {
                    VibexError::storage("data_csv_serialize_failed", err.to_string())
                })?;
            }
            for row in self.rows.iter().take(limit_rows) {
                writer.write_record(row).map_err(|err| {
                    VibexError::storage("data_csv_serialize_failed", err.to_string())
                })?;
            }
            writer
                .flush()
                .map_err(|err| VibexError::storage("data_csv_serialize_failed", err.to_string()))?;
        }
        String::from_utf8(out)
            .map_err(|err| VibexError::storage("data_csv_serialize_failed", err.to_string()))
    }
}

fn detect_delimiter(text: &str, fallback: char) -> char {
    let sample_lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(10)
        .collect();
    if sample_lines.is_empty() {
        return fallback;
    }
    let candidates = [',', '\t', ';', '|'];
    let mut best_delim = fallback;
    let mut best_score = 0usize;

    for delim in candidates {
        let counts: Vec<usize> = sample_lines
            .iter()
            .map(|line| count_unquoted_delimiter(line, delim))
            .collect();
        let first = counts[0];
        if first == 0 {
            continue;
        }
        let consistent = counts.iter().filter(|&&c| c == first).count();
        let score = consistent * 100 + first.min(40) + usize::from(delim == fallback) * 15;
        if score > best_score {
            best_score = score;
            best_delim = delim;
        }
    }
    best_delim
}

fn count_unquoted_delimiter(line: &str, delim: char) -> usize {
    let mut in_quotes = false;
    let mut count = 0usize;
    for ch in line.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if !in_quotes && ch == delim {
            count += 1;
        }
    }
    count
}

fn infer_columns(
    header_names: &[String],
    rows: &[Vec<String>],
    col_count: usize,
) -> Vec<DataColumnMeta> {
    let sample_len = rows.len().min(256);
    (0..col_count)
        .map(|idx| {
            let name = header_names
                .get(idx)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("Column {}", idx + 1));

            let mut non_empty = 0usize;
            let mut nullable = false;
            let mut all_int = true;
            let mut all_float = true;
            let mut all_bool = true;

            for row in rows.iter().take(sample_len) {
                let val = row.get(idx).map(|s| s.trim()).unwrap_or("");
                if val.is_empty() {
                    nullable = true;
                    continue;
                }
                non_empty += 1;
                if val.parse::<i64>().is_err() {
                    all_int = false;
                }
                if val.parse::<f64>().ok().filter(|v| v.is_finite()).is_none() {
                    all_float = false;
                }
                if !matches!(
                    val.to_ascii_lowercase().as_str(),
                    "true" | "false" | "0" | "1"
                ) {
                    all_bool = false;
                }
            }

            let data_type = if non_empty == 0 {
                DataColumnType::Text
            } else if all_int {
                DataColumnType::Integer
            } else if all_float {
                DataColumnType::Float
            } else if all_bool {
                DataColumnType::Boolean
            } else {
                DataColumnType::Text
            };

            DataColumnMeta {
                index: idx,
                name,
                data_type,
                raw_type: data_type.short_label().to_string(),
                nullable,
                primary_key: false,
            }
        })
        .collect()
}

pub(crate) fn compare_cell_strings(a: &str, b: &str, numeric_hint: bool) -> Ordering {
    let at = a.trim();
    let bt = b.trim();
    if at.is_empty() && bt.is_empty() {
        return Ordering::Equal;
    }
    if at.is_empty() {
        return Ordering::Greater;
    }
    if bt.is_empty() {
        return Ordering::Less;
    }
    if numeric_hint
        && let (Ok(na), Ok(nb)) = (at.parse::<f64>(), bt.parse::<f64>())
        && na.is_finite()
        && nb.is_finite()
    {
        return na.partial_cmp(&nb).unwrap_or(Ordering::Equal);
    }
    at.to_lowercase().cmp(&bt.to_lowercase())
}

fn encode_text_for_save(text: &str, encoding: FileEncoding) -> VibexResult<Vec<u8>> {
    match encoding {
        FileEncoding::Utf8 => Ok(text.as_bytes().to_vec()),
        FileEncoding::Utf8Bom => {
            let mut out = Vec::with_capacity(3 + text.len());
            out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            out.extend_from_slice(text.as_bytes());
            Ok(out)
        }
        FileEncoding::Utf16Le => {
            let mut out = vec![0xFF, 0xFE];
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            Ok(out)
        }
        FileEncoding::Utf16Be => {
            let mut out = vec![0xFE, 0xFF];
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_be_bytes());
            }
            Ok(out)
        }
        FileEncoding::Gb18030
        | FileEncoding::Big5
        | FileEncoding::ShiftJis
        | FileEncoding::EucKr
        | FileEncoding::Windows1252 => {
            let codec = match encoding {
                FileEncoding::Gb18030 => encoding_rs::GB18030,
                FileEncoding::Big5 => encoding_rs::BIG5,
                FileEncoding::ShiftJis => encoding_rs::SHIFT_JIS,
                FileEncoding::EucKr => encoding_rs::EUC_KR,
                FileEncoding::Windows1252 => encoding_rs::WINDOWS_1252,
                _ => unreachable!(),
            };
            let (encoded, _, had_unmappable) = codec.encode(text);
            if had_unmappable {
                return Err(VibexError::validation(
                    "file_write_encoding_unmappable",
                    format!("content contains characters not representable in {encoding:?}"),
                ));
            }
            Ok(encoded.into_owned())
        }
        FileEncoding::Latin1 => {
            let mut out = Vec::with_capacity(text.len());
            for ch in text.chars() {
                let code = ch as u32;
                if code > 0xFF {
                    return Err(VibexError::validation(
                        "file_write_encoding_unmappable",
                        "content contains characters not representable in Latin-1",
                    ));
                }
                out.push(code as u8);
            }
            Ok(out)
        }
        FileEncoding::Binary => Err(VibexError::validation(
            "data_csv_encoding_invalid",
            "cannot save CSV with Binary encoding",
        )),
    }
}

fn write_file_atomically(path: &Path, bytes: &[u8]) -> VibexResult<()> {
    let parent = path.parent().ok_or_else(|| {
        VibexError::storage(
            "data_save_parent_missing",
            "target file has no parent directory",
        )
    })?;
    let existing_perms = fs::metadata(path).ok().map(|m| m.permissions());
    let stamp = vibex_core::unix_timestamp_ms();
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("data.csv");
    let tmp_path = parent.join(format!(".{file_name}.vibex-tmp-{stamp}"));
    fs::write(&tmp_path, bytes).map_err(|err| {
        VibexError::storage(
            "data_save_write_failed",
            format!("failed to write temp file: {err}"),
        )
    })?;
    if let Some(perms) = existing_perms {
        let _ = fs::set_permissions(&tmp_path, perms);
    }
    fs::rename(&tmp_path, path).map_err(|err| {
        let _ = fs::remove_file(&tmp_path);
        VibexError::storage(
            "data_save_rename_failed",
            format!("failed to replace file atomically: {err}"),
        )
    })?;
    Ok(())
}
