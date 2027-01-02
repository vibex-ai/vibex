//! Streaming RFC 4180 CSV/TSV engine with automatic encoding & delimiter detection,
//! contiguous flat string-arena storage, sparse edit overlay, cached filter/sort view
//! indices, type inference, bounded viewport slicing, and lossless save.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use vibex_core::{
    DataCellEdit, DataCellValue, DataColumnMeta, DataColumnType, DataCsvExport,
    DataDocumentSnapshot, DataRelationKind, DataRelationSummary, DataSessionId, DataSortDirection,
    DataSortSpec, DataSourceFormat, DataViewport, FileEncoding, MAX_CSV_SOURCE_BYTES,
    MAX_DATA_CSV_EXPORT_ROWS, VibexError, VibexResult, WorkspaceId, clamp_data_viewport_dimensions,
};

/// Compact contiguous storage for parsed CSV/TSV cells.
///
/// Packs all parsed cell bytes into one contiguous `String` arena and stores
/// fixed-size `(offset, len)` byte spans in a flat `row_count * col_count`
/// `Vec<(u32, u32)>` (only 2 heap allocations for the entire table), while
/// applying in-place edits through a sparse `overrides` map.
pub(crate) struct CsvTableStore {
    arena: String,
    cells: Vec<(u32, u32)>,
    row_count: usize,
    col_count: usize,
    overrides: HashMap<(usize, usize), String>,
    edit_revision: u64,
}

impl CsvTableStore {
    fn from_parts(
        arena: String,
        cells: Vec<(u32, u32)>,
        row_count: usize,
        col_count: usize,
    ) -> Self {
        debug_assert_eq!(cells.len(), row_count * col_count);
        Self {
            arena,
            cells,
            row_count,
            col_count,
            overrides: HashMap::new(),
            edit_revision: 0,
        }
    }

    #[inline]
    pub(crate) fn row_count(&self) -> usize {
        self.row_count
    }

    #[inline]
    pub(crate) fn col_count(&self) -> usize {
        self.col_count
    }

    #[inline]
    pub(crate) fn edit_revision(&self) -> u64 {
        self.edit_revision
    }

    #[inline]
    fn arena_cell_str(&self, row: usize, col: usize) -> &str {
        if row >= self.row_count || col >= self.col_count {
            return "";
        }
        let (offset, len) = self.cells[row * self.col_count + col];
        let start = offset as usize;
        let end = start + len as usize;
        &self.arena[start..end]
    }

    #[inline]
    pub(crate) fn cell_str(&self, row: usize, col: usize) -> &str {
        if !self.overrides.is_empty()
            && let Some(val) = self.overrides.get(&(row, col))
        {
            return val.as_str();
        }
        self.arena_cell_str(row, col)
    }

    fn set_cell(&mut self, row: usize, col: usize, value: String) -> bool {
        if self.cell_str(row, col) == value {
            return false;
        }
        if self.arena_cell_str(row, col) == value {
            self.overrides.remove(&(row, col));
        } else {
            self.overrides.insert((row, col), value);
        }
        self.edit_revision = self.edit_revision.wrapping_add(1);
        true
    }
}

struct CachedCsvViewIndex {
    revision: u64,
    filter_norm: Option<String>,
    sort: Option<DataSortSpec>,
    indices: Vec<u32>,
}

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
    pub(crate) store: CsvTableStore,
    view_cache: Option<CachedCsvViewIndex>,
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

        let has_header_flag = has_header.unwrap_or(true);
        let mut record = csv::StringRecord::new();
        let mut header_names: Vec<String> = Vec::new();
        let mut max_cols: usize = 0;

        if has_header_flag {
            let has_first = reader.read_record(&mut record).map_err(|err| {
                VibexError::validation("data_csv_parse_failed", format!("invalid CSV row: {err}"))
            })?;
            if has_first {
                header_names = record.iter().map(str::to_string).collect();
                max_cols = header_names.len();
            }
        }

        let mut arena = String::with_capacity(text.len());
        let mut raw_spans: Vec<(u32, u32)> = Vec::new();
        let mut row_lens: Vec<usize> = Vec::new();
        let mut any_jagged = false;

        while reader.read_record(&mut record).map_err(|err| {
            VibexError::validation("data_csv_parse_failed", format!("invalid CSV row: {err}"))
        })? {
            let rlen = record.len();
            if max_cols == 0 {
                max_cols = rlen;
            } else if rlen != max_cols {
                any_jagged = true;
                if rlen > max_cols {
                    max_cols = rlen;
                }
            }
            row_lens.push(rlen);
            for field in record.iter() {
                if field.is_empty() {
                    raw_spans.push((0, 0));
                } else {
                    let start = u32::try_from(arena.len()).map_err(|_| {
                        VibexError::validation(
                            "data_source_size_exceeded",
                            "CSV arena offset exceeds u32 capacity",
                        )
                    })?;
                    let len = u32::try_from(field.len()).map_err(|_| {
                        VibexError::validation(
                            "data_source_size_exceeded",
                            "CSV cell length exceeds u32 capacity",
                        )
                    })?;
                    arena.push_str(field);
                    raw_spans.push((start, len));
                }
            }
        }

        let row_count = row_lens.len();
        u32::try_from(row_count).map_err(|_| {
            VibexError::validation(
                "data_source_size_exceeded",
                "CSV row count exceeds u32 index capacity",
            )
        })?;

        let col_count = max_cols.max(header_names.len()).max(1);
        let total_cells = row_count.checked_mul(col_count).ok_or_else(|| {
            VibexError::validation("data_source_size_exceeded", "CSV cell matrix size overflow")
        })?;

        let cells = if !any_jagged && raw_spans.len() == total_cells {
            raw_spans
        } else {
            let mut padded = vec![(0_u32, 0_u32); total_cells];
            let mut src_offset = 0usize;
            for (row_idx, &rlen) in row_lens.iter().enumerate() {
                let dst_offset = row_idx * col_count;
                padded[dst_offset..dst_offset + rlen]
                    .copy_from_slice(&raw_spans[src_offset..src_offset + rlen]);
                src_offset += rlen;
            }
            padded
        };

        let store = CsvTableStore::from_parts(arena, cells, row_count, col_count);
        let columns = infer_columns(&header_names, &store, col_count);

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
            store,
            view_cache: None,
        })
    }

    pub(crate) fn snapshot(&self, session_id: DataSessionId) -> DataDocumentSnapshot {
        let relation_name = Path::new(&self.title)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.title)
            .to_string();
        let total_rows = self.store.row_count() as u64;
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
                row_count: Some(total_rows),
                column_count: self.columns.len(),
                sql_definition: None,
            }],
            active_relation: relation_name,
            columns: self.columns.clone(),
            total_rows,
            row_group_count: None,
            compression: None,
            schema_ddl: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn read_viewport(
        &mut self,
        session_id: DataSessionId,
        row_start: u64,
        row_count: usize,
        col_start: usize,
        col_count: usize,
        sort: Option<DataSortSpec>,
        filter: Option<String>,
    ) -> DataViewport {
        let total_rows = self.store.row_count();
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
        let effective_sort = sort.filter(|spec| spec.column_index < total_cols);

        let (filtered_total_rows, start, out_rows) =
            if filter_norm.is_none() && effective_sort.is_none() {
                // Fast Path A: unfiltered & unsorted -> O(1) direct slicing, zero index allocation.
                let start = usize::try_from(row_start)
                    .unwrap_or(total_rows)
                    .min(total_rows);
                let end = start.saturating_add(clamped_rows).min(total_rows);
                let mut rows = Vec::with_capacity(end.saturating_sub(start));
                for row_idx in start..end {
                    let mut cells = Vec::with_capacity(col_end.saturating_sub(col_start));
                    for c in col_start..col_end {
                        cells.push(DataCellValue::text(self.store.cell_str(row_idx, c)));
                    }
                    rows.push(cells);
                }
                (total_rows as u64, start, rows)
            } else {
                // Fast Path B: filtered and/or sorted -> reuse cached row index across scrolls.
                let revision = self.store.edit_revision();
                let cache_hit = self.view_cache.as_ref().is_some_and(|cache| {
                    cache.revision == revision
                        && cache.filter_norm == filter_norm
                        && cache.sort == effective_sort
                });
                if !cache_hit {
                    let indices = self.build_view_indices(filter_norm.as_deref(), effective_sort);
                    self.view_cache = Some(CachedCsvViewIndex {
                        revision,
                        filter_norm: filter_norm.clone(),
                        sort: effective_sort,
                        indices,
                    });
                }
                let indices = &self
                    .view_cache
                    .as_ref()
                    .expect("csv view cache must be populated")
                    .indices;
                let filtered_len = indices.len();
                let start = usize::try_from(row_start)
                    .unwrap_or(filtered_len)
                    .min(filtered_len);
                let end = start.saturating_add(clamped_rows).min(filtered_len);
                let mut rows = Vec::with_capacity(end.saturating_sub(start));
                for &row_idx in &indices[start..end] {
                    let row_idx = row_idx as usize;
                    let mut cells = Vec::with_capacity(col_end.saturating_sub(col_start));
                    for c in col_start..col_end {
                        cells.push(DataCellValue::text(self.store.cell_str(row_idx, c)));
                    }
                    rows.push(cells);
                }
                (filtered_len as u64, start, rows)
            };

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
            total_rows: total_rows as u64,
            total_cols,
            columns: visible_cols,
            rows: out_rows,
            sort,
            filter: filter_norm,
            filtered_total_rows,
        }
    }

    fn build_view_indices(
        &self,
        filter_norm: Option<&str>,
        sort: Option<DataSortSpec>,
    ) -> Vec<u32> {
        let row_count = self.store.row_count();
        let col_count = self.store.col_count();

        let mut indices: Vec<u32> = match filter_norm {
            Some(needle) => {
                let mut matched = Vec::new();
                for row_idx in 0..row_count {
                    let mut hit = false;
                    for col_idx in 0..col_count {
                        if contains_case_insensitive_lowercase_needle(
                            self.store.cell_str(row_idx, col_idx),
                            needle,
                        ) {
                            hit = true;
                            break;
                        }
                    }
                    if hit {
                        matched.push(row_idx as u32);
                    }
                }
                matched
            }
            None => (0..row_count as u32).collect(),
        };

        if let Some(sort_spec) = sort {
            let col = sort_spec.column_index;
            let numeric_col = self.columns[col].data_type.is_numeric();
            if numeric_col {
                let mut keyed: Vec<(u32, Option<f64>)> = indices
                    .into_iter()
                    .map(|row_idx| {
                        let trimmed = self.store.cell_str(row_idx as usize, col).trim();
                        let parsed = if trimmed.is_empty() {
                            None
                        } else {
                            trimmed.parse::<f64>().ok().filter(|v| v.is_finite())
                        };
                        (row_idx, parsed)
                    })
                    .collect();
                keyed.sort_by(|&(row_a, num_a), &(row_b, num_b)| {
                    let ord = match (num_a, num_b) {
                        (Some(na), Some(nb)) => na.partial_cmp(&nb).unwrap_or(Ordering::Equal),
                        _ => {
                            let at = self.store.cell_str(row_a as usize, col).trim();
                            let bt = self.store.cell_str(row_b as usize, col).trim();
                            compare_trimmed_strings_non_numeric(at, bt)
                        }
                    };
                    match sort_spec.direction {
                        DataSortDirection::Asc => ord,
                        DataSortDirection::Desc => ord.reverse(),
                    }
                });
                indices = keyed.into_iter().map(|(row_idx, _)| row_idx).collect();
            } else {
                indices.sort_by(|&a, &b| {
                    let va = self.store.cell_str(a as usize, col);
                    let vb = self.store.cell_str(b as usize, col);
                    let ord = compare_cell_strings(va, vb, false);
                    match sort_spec.direction {
                        DataSortDirection::Asc => ord,
                        DataSortDirection::Desc => ord.reverse(),
                    }
                });
            }
        }

        indices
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
        let total_rows = self.store.row_count();
        let total_cols = self.columns.len();
        for edit in edits {
            let row_idx = usize::try_from(edit.row).map_err(|_| {
                VibexError::validation("data_cell_out_of_range", "row index overflow")
            })?;
            if row_idx >= total_rows {
                return Err(VibexError::validation(
                    "data_cell_out_of_range",
                    format!("row {row_idx} out of range ({total_rows})"),
                ));
            }
            if edit.col >= total_cols {
                return Err(VibexError::validation(
                    "data_cell_out_of_range",
                    format!("column {} out of range ({total_cols})", edit.col),
                ));
            }
            if self.store.set_cell(row_idx, edit.col, edit.value) {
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
        let serialized = self.serialize_delimited(self.delimiter, self.store.row_count())?;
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
        let total_rows = self.store.row_count();
        let row_count = total_rows.min(cap);
        let truncated = total_rows > cap;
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
            let col_count = self.columns.len();
            let mut row_buf: Vec<&str> = Vec::with_capacity(col_count);
            for row_idx in 0..limit_rows.min(self.store.row_count()) {
                row_buf.clear();
                for col_idx in 0..col_count {
                    row_buf.push(self.store.cell_str(row_idx, col_idx));
                }
                writer.write_record(&row_buf).map_err(|err| {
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

#[inline]
fn contains_case_insensitive_lowercase_needle(cell: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if cell.is_ascii() && needle_lower.is_ascii() {
        let haystack = cell.as_bytes();
        let needle = needle_lower.as_bytes();
        return needle.len() <= haystack.len()
            && haystack
                .windows(needle.len())
                .any(|window| window.eq_ignore_ascii_case(needle));
    }
    cell.to_lowercase().contains(needle_lower)
}

#[inline]
fn cmp_trimmed_case_insensitive(at: &str, bt: &str) -> Ordering {
    if at.is_ascii() && bt.is_ascii() {
        at.bytes()
            .map(|c| c.to_ascii_lowercase())
            .cmp(bt.bytes().map(|c| c.to_ascii_lowercase()))
    } else {
        at.to_lowercase().cmp(&bt.to_lowercase())
    }
}

#[inline]
fn compare_trimmed_strings_non_numeric(at: &str, bt: &str) -> Ordering {
    if at.is_empty() && bt.is_empty() {
        return Ordering::Equal;
    }
    if at.is_empty() {
        return Ordering::Greater;
    }
    if bt.is_empty() {
        return Ordering::Less;
    }
    cmp_trimmed_case_insensitive(at, bt)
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
    store: &CsvTableStore,
    col_count: usize,
) -> Vec<DataColumnMeta> {
    let sample_len = store.row_count().min(256);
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

            for row_idx in 0..sample_len {
                let val = store.cell_str(row_idx, idx).trim();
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
                if !(val.eq_ignore_ascii_case("true")
                    || val.eq_ignore_ascii_case("false")
                    || val == "0"
                    || val == "1")
                {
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
    cmp_trimmed_case_insensitive(at, bt)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn open_temp_csv(
        dir: &Path,
        name: &str,
        content: &str,
        has_header: Option<bool>,
    ) -> CsvSession {
        let path = dir.join(name);
        fs::write(&path, content.as_bytes()).unwrap();
        CsvSession::open(
            path,
            name.to_owned(),
            name.to_owned(),
            None,
            DataSourceFormat::Csv,
            true,
            None,
            has_header,
            None,
        )
        .unwrap()
    }

    #[test]
    fn arena_packs_jagged_quoted_unicode_rows_and_roundtrips_sparse_edits_save_and_export() {
        let dir = tempfile::tempdir().unwrap();
        let raw = "Name,Notes,Qty\r\n\
                   \"Alice, Jr.\",\"Line 1\r\n\"\"Quoted\"\"\",10\r\n\
                   Bob\r\n\
                   \"Café 東京\",plain,25,ExtraCol\r\n";
        let mut session = open_temp_csv(dir.path(), "jagged.csv", raw, Some(true));

        assert!(session.line_ending_crlf);
        assert_eq!(session.store.row_count(), 3);
        assert_eq!(session.store.col_count(), 4);
        assert_eq!(session.columns.len(), 4);
        assert_eq!(session.columns[3].name, "Column 4");
        assert_eq!(session.store.cell_str(0, 0), "Alice, Jr.");
        assert_eq!(session.store.cell_str(0, 1), "Line 1\r\n\"Quoted\"");
        assert_eq!(session.store.cell_str(0, 3), "");
        assert_eq!(session.store.cell_str(1, 0), "Bob");
        assert_eq!(session.store.cell_str(1, 1), "");
        assert_eq!(session.store.cell_str(1, 2), "");
        assert_eq!(session.store.cell_str(2, 0), "Café 東京");
        assert_eq!(session.store.cell_str(2, 3), "ExtraCol");
        assert!(session.store.overrides.is_empty());

        // No-op edit does not dirty session or bump edit_revision.
        session
            .update_cells(vec![DataCellEdit {
                row: 1,
                col: 0,
                value: "Bob".into(),
            }])
            .unwrap();
        assert!(!session.dirty);
        assert_eq!(session.store.edit_revision(), 0);
        assert!(session.store.overrides.is_empty());

        // Sparse edit records only modified cells.
        session
            .update_cells(vec![
                DataCellEdit {
                    row: 1,
                    col: 2,
                    value: "99".into(),
                },
                DataCellEdit {
                    row: 2,
                    col: 3,
                    value: "Updated,Val".into(),
                },
            ])
            .unwrap();
        assert!(session.dirty);
        assert_eq!(session.store.edit_revision(), 2);
        assert_eq!(session.store.overrides.len(), 2);
        assert_eq!(session.store.cell_str(1, 2), "99");
        assert_eq!(session.store.cell_str(2, 3), "Updated,Val");

        // Reverting an edited cell back to its arena value clears the sparse override.
        session
            .update_cells(vec![DataCellEdit {
                row: 1,
                col: 2,
                value: String::new(),
            }])
            .unwrap();
        assert_eq!(session.store.edit_revision(), 3);
        assert_eq!(session.store.overrides.len(), 1);

        // Export & save preserve edits, quoting, and CRLF line endings.
        let exported = session.export_csv(Some(2)).unwrap();
        assert_eq!(exported.row_count, 2);
        assert!(exported.truncated);
        assert!(exported.csv_text.contains("\"Alice, Jr.\""));

        session.save().unwrap();
        assert!(!session.dirty);
        let saved_bytes = fs::read(dir.path().join("jagged.csv")).unwrap();
        let saved_text = String::from_utf8(saved_bytes).unwrap();
        assert!(saved_text.contains("\r\n"));
        assert!(saved_text.contains("\"Updated,Val\""));
        assert!(saved_text.contains("Café 東京"));

        // Re-opening saved file reproduces exact values.
        let reopened = CsvSession::open(
            dir.path().join("jagged.csv"),
            "jagged.csv".into(),
            "jagged.csv".into(),
            None,
            DataSourceFormat::Csv,
            true,
            None,
            Some(true),
            None,
        )
        .unwrap();
        assert_eq!(reopened.store.cell_str(0, 1), "Line 1\r\n\"Quoted\"");
        assert_eq!(reopened.store.cell_str(2, 3), "Updated,Val");

        // LF-only file preserves embedded `\n` in quoted cells across save roundtrip.
        let mut lf_session = open_temp_csv(
            dir.path(),
            "lf_multiline.csv",
            "k,v\na,\"line1\nline2\"\n",
            Some(true),
        );
        assert!(!lf_session.line_ending_crlf);
        assert_eq!(lf_session.store.cell_str(0, 1), "line1\nline2");
        lf_session.save().unwrap();
        let lf_reopened = CsvSession::open(
            dir.path().join("lf_multiline.csv"),
            "lf_multiline.csv".into(),
            "lf_multiline.csv".into(),
            None,
            DataSourceFormat::Csv,
            true,
            None,
            Some(true),
            None,
        )
        .unwrap();
        assert_eq!(lf_reopened.store.cell_str(0, 1), "line1\nline2");
    }

    #[test]
    fn headerless_and_empty_csv_files_open_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let headerless = open_temp_csv(dir.path(), "no_hdr.csv", "1,a\n2,b,c\n", Some(false));
        assert_eq!(headerless.store.row_count(), 2);
        assert_eq!(headerless.store.col_count(), 3);
        assert_eq!(headerless.columns[0].name, "Column 1");
        assert_eq!(headerless.store.cell_str(0, 2), "");
        assert_eq!(headerless.store.cell_str(1, 2), "c");

        let empty = open_temp_csv(dir.path(), "empty.csv", "", Some(true));
        assert_eq!(empty.store.row_count(), 0);
        assert_eq!(empty.store.col_count(), 1);
        assert_eq!(empty.columns.len(), 1);
    }

    #[test]
    fn unfiltered_unsorted_viewport_slices_directly_and_cached_index_reuses_and_invalidates() {
        let dir = tempfile::tempdir().unwrap();
        let mut csv_text = String::from("item,score,tag\n");
        for i in 0..20 {
            csv_text.push_str(&format!(
                "Item-{i:02},{},{}\n",
                (20 - i) * 10,
                if i % 2 == 0 { "Alpha" } else { "Beta" }
            ));
        }
        let mut session = open_temp_csv(dir.path(), "items.csv", &csv_text, Some(true));
        let sid = DataSessionId::new();

        // Fast Path A: unfiltered & unsorted never allocates a view cache.
        let vp1 = session.read_viewport(sid.clone(), 5, 4, 0, 3, None, None);
        assert!(session.view_cache.is_none());
        assert_eq!(vp1.row_start, 5);
        assert_eq!(vp1.row_count, 4);
        assert_eq!(vp1.filtered_total_rows, 20);
        assert_eq!(vp1.rows[0][0].display, "Item-05");
        assert_eq!(vp1.rows[3][0].display, "Item-08");

        // Out-of-bounds sort column still uses Fast Path A and preserves `vp.sort` verbatim.
        let oob_sort = Some(DataSortSpec {
            column_index: 99,
            direction: DataSortDirection::Desc,
        });
        let vp_oob = session.read_viewport(sid.clone(), 0, 2, 0, 3, oob_sort, Some("   ".into()));
        assert!(session.view_cache.is_none());
        assert_eq!(vp_oob.sort, oob_sort);
        assert_eq!(vp_oob.filter, None);
        assert_eq!(vp_oob.rows[0][0].display, "Item-00");

        // Fast Path B: filtered & sorted populates cache and reuses the exact allocation across scrolls.
        let sort_asc = Some(DataSortSpec {
            column_index: 1,
            direction: DataSortDirection::Asc,
        });
        let page1 = session.read_viewport(sid.clone(), 0, 3, 0, 3, sort_asc, Some("ALPHA".into()));
        assert_eq!(page1.filtered_total_rows, 10);
        assert_eq!(page1.rows[0][0].display, "Item-18");
        assert_eq!(page1.rows[0][1].display, "20");
        let cached_ptr = session
            .view_cache
            .as_ref()
            .expect("cache populated")
            .indices
            .as_ptr();

        let page2 =
            session.read_viewport(sid.clone(), 3, 3, 0, 3, sort_asc, Some(" alpha ".into()));
        assert_eq!(
            session.view_cache.as_ref().unwrap().indices.as_ptr(),
            cached_ptr,
            "scrolling with identical filter/sort/revision must reuse cached index buffer"
        );
        assert_eq!(page2.row_start, 3);
        assert_eq!(page2.rows[0][0].display, "Item-12");

        // Editing a cell bumps edit_revision and automatically invalidates the cached view index.
        session
            .update_cells(vec![DataCellEdit {
                row: 0, // Item-00 (Alpha, score was 200) -> make it lowest score 1
                col: 1,
                value: "1".into(),
            }])
            .unwrap();
        let after_edit = session.read_viewport(sid, 0, 3, 0, 3, sort_asc, Some("alpha".into()));
        assert_eq!(after_edit.rows[0][0].display, "Item-00");
        assert_eq!(after_edit.rows[0][1].display, "1");
        assert_eq!(
            session.view_cache.as_ref().unwrap().revision,
            session.store.edit_revision()
        );
    }

    #[test]
    fn ascii_and_unicode_case_insensitive_filter_and_sort_match_reference_semantics() {
        let samples = [
            "Hello World",
            "café",
            "CAFÉ",
            "İstanbul",
            "Kelvin", // U+212A Kelvin sign -> lowercase is ASCII 'k'
            "Москва",
            "上海",
            "",
            "   ",
        ];
        let needles = [
            "hello",
            "WORLD",
            "café",
            "CAF",
            "k",
            "москва",
            "上海",
            "zzz",
        ];
        for cell in samples {
            for needle in needles {
                let needle_lower = needle.to_lowercase();
                assert_eq!(
                    contains_case_insensitive_lowercase_needle(cell, &needle_lower),
                    cell.to_lowercase().contains(&needle_lower),
                    "filter parity mismatch for cell={cell:?}, needle={needle:?}"
                );
            }
        }

        // Verify compare_cell_strings ASCII fast path matches String::to_lowercase() oracle.
        let text_values = [
            "", "  ", "alpha", "Alpha", "BETA", "beta ", "010", "2", "Äpfel", "äpfel", "zebra",
        ];
        for &a in &text_values {
            for &b in &text_values {
                let expected = {
                    let at = a.trim();
                    let bt = b.trim();
                    if at.is_empty() && bt.is_empty() {
                        Ordering::Equal
                    } else if at.is_empty() {
                        Ordering::Greater
                    } else if bt.is_empty() {
                        Ordering::Less
                    } else {
                        at.to_lowercase().cmp(&bt.to_lowercase())
                    }
                };
                assert_eq!(
                    compare_cell_strings(a, b, false),
                    expected,
                    "text compare mismatch for ({a:?}, {b:?})"
                );
            }
        }

        // Verify O(N) pre-parsed numeric sort matches compare_cell_strings oracle across
        // floats, negatives, blanks, and post-sample non-numeric / NaN / inf rows.
        let dir = tempfile::tempdir().unwrap();
        let mut csv_text = String::from("id,val\n");
        // First 256 rows are numeric so column 1 is inferred as Float.
        for i in 0..256 {
            csv_text.push_str(&format!("n{i},{}.5\n", 100 - (i % 15)));
        }
        // Add tricky edge values past the 256-row inference window.
        let tricky = [
            ("neg", "-12.25"),
            ("zero", "0"),
            ("blank", ""),
            ("spaces", "   "),
            ("nan", "NaN"),
            ("inf", "inf"),
            ("text_lo", "abc"),
            ("text_hi", "XYZ"),
            ("unicode", "Äpfel"),
        ];
        for (id, val) in tricky {
            csv_text.push_str(&format!("{id},{val}\n"));
        }

        let mut session = open_temp_csv(dir.path(), "numeric_mix.csv", &csv_text, Some(true));
        assert!(session.columns[1].data_type.is_numeric());
        let sid = DataSessionId::new();

        for direction in [DataSortDirection::Asc, DataSortDirection::Desc] {
            let mut expected_indices: Vec<usize> = (0..session.store.row_count()).collect();
            expected_indices.sort_by(|&a, &b| {
                let ord = compare_cell_strings(
                    session.store.cell_str(a, 1),
                    session.store.cell_str(b, 1),
                    true,
                );
                match direction {
                    DataSortDirection::Asc => ord,
                    DataSortDirection::Desc => ord.reverse(),
                }
            });

            let vp = session.read_viewport(
                sid.clone(),
                0,
                500,
                0,
                2,
                Some(DataSortSpec {
                    column_index: 1,
                    direction,
                }),
                None,
            );
            let actual_ids: Vec<&str> = vp.rows.iter().map(|r| r[0].display.as_str()).collect();
            let expected_ids: Vec<&str> = expected_indices
                .iter()
                .map(|&idx| session.store.cell_str(idx, 0))
                .collect();
            assert_eq!(
                actual_ids, expected_ids,
                "numeric pre-parsed sort diverged from compare_cell_strings for {direction:?}"
            );
        }
    }
}
