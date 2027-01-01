use betteroffice_xlsx::{
    CalculationOptions, CellPosition, CellRange, CellRef, CellValue, DefinedNamesRequest,
    EditRequest as XlsxBatchEditRequest, GridGeometry, NumberFormatKind, NumberFormatMutation,
    OpenOptions, PngTarget, RangeAddress, RangeTarget, ReadRequest, RenderOptions, SheetId,
    Workbook, XlsxExportOptions,
};
use serde_json::json;
use vibex_core::{
    OFFICE_MAX_EDIT_BATCH_STEPS, OFFICE_MAX_SHEET_VIEWPORT_CELLS, OfficeCellValueKind,
    OfficeEditOperation, OfficeEditOutcome, OfficeEditRefusal, OfficeEditRequest,
    OfficeFontSubstitution, OfficeOutlineNode, OfficeOutlineNodeKind, OfficeOutlinePage,
    OfficeRenderTarget, OfficeRenderedImage, OfficeSearchHit, OfficeSearchPage,
    OfficeSelectionStats, OfficeSheetChartMeta, OfficeSheetViewport, OfficeViewportCell,
    OfficeXlsxSheetSummary, OfficeXlsxSummary, VibexError, VibexResult, office_codes,
};

use crate::error::map_xlsx_error;
use crate::fonts::map_font_substitutions;
use crate::limits::validate_render_scale;
use crate::ods_fallback::format_a1;

pub struct XlsxEngineSession {
    workbook: Workbook,
    dirty: bool,
    last_substitutions: Vec<OfficeFontSubstitution>,
}

impl XlsxEngineSession {
    pub fn open(bytes: &[u8], options: &OpenOptions) -> VibexResult<Self> {
        let mut workbook =
            Workbook::open_with_options(bytes, options).map_err(|e| map_xlsx_error(&e))?;
        let _ = workbook.recalculate_all(CalculationOptions::default());
        Ok(Self {
            workbook,
            dirty: false,
            last_substitutions: Vec::new(),
        })
    }

    pub fn doc_version(&self) -> String {
        self.workbook.version().as_str().to_owned()
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn mark_clean(&mut self) {
        self.dirty = false;
    }

    pub fn can_undo(&self) -> bool {
        self.workbook.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.workbook.can_redo()
    }

    pub const fn can_export_pdf(&self) -> bool {
        false
    }

    pub fn font_substitutions(&self) -> &[OfficeFontSubstitution] {
        &self.last_substitutions
    }

    pub fn summary(&self) -> VibexResult<OfficeXlsxSummary> {
        let active_sheet_index = self.workbook.active_sheet().0 as usize;
        let sheet_count = self.workbook.sheet_count();
        let mut sheets = Vec::with_capacity(sheet_count);

        for idx in 0..sheet_count {
            let sheet_id = SheetId(idx as u32);
            let sheet = self
                .workbook
                .sheet(sheet_id)
                .map_err(|e| map_xlsx_error(&e))?;
            let info = self
                .workbook
                .sheet_info_for(sheet_id)
                .map_err(|e| map_xlsx_error(&e))?;
            let (total_rows, total_cols) = compute_used_bounds(sheet);
            let chart_count = self.workbook.charts(sheet_id).map(|c| c.len()).unwrap_or(0);
            let stable_id = info
                .sheet_ids
                .get(idx)
                .cloned()
                .unwrap_or_else(|| format!("sheet_{idx}"));

            sheets.push(OfficeXlsxSheetSummary {
                index: idx,
                sheet_id: stable_id,
                name: sheet.name.clone(),
                total_rows,
                total_cols,
                frozen_rows: info.frozen_rows,
                frozen_cols: info.frozen_cols,
                chart_count,
            });
        }

        let defined_name_count = self
            .workbook
            .list_defined_names(&DefinedNamesRequest::default())
            .map(|res| res.total)
            .unwrap_or(0);
        let unevaluated_formula_count = self.workbook.last_calculation().unevaluated_cells.len();

        Ok(OfficeXlsxSummary {
            active_sheet_index,
            sheets,
            defined_name_count,
            unevaluated_formula_count,
        })
    }

    pub fn read_outline(&self, cursor: usize, limit: usize) -> VibexResult<OfficeOutlinePage> {
        let capped_limit = limit.clamp(1, 200);
        let mut all_items = Vec::new();

        for idx in 0..self.workbook.sheet_count() {
            let sheet_id = SheetId(idx as u32);
            let sheet = self
                .workbook
                .sheet(sheet_id)
                .map_err(|e| map_xlsx_error(&e))?;
            let (rows, cols) = compute_used_bounds(sheet);
            all_items.push(OfficeOutlineNode {
                anchor: format!("{}!A1", sheet.name),
                kind: OfficeOutlineNodeKind::Sheet,
                label: sheet.name.clone(),
                excerpt: Some(format!("{rows} rows × {cols} cols")),
                level: Some(1),
                page_or_slide: None,
            });

            if let Ok(charts) = self.workbook.charts(sheet_id) {
                for chart in charts {
                    let anchor_suffix = chart.anchor_range.as_deref().unwrap_or("A1");
                    all_items.push(OfficeOutlineNode {
                        anchor: format!("{}!{anchor_suffix}", sheet.name),
                        kind: OfficeOutlineNodeKind::Chart,
                        label: chart
                            .title
                            .clone()
                            .unwrap_or_else(|| format!("Chart {}", chart.index + 1)),
                        excerpt: chart.anchor_range.clone(),
                        level: Some(2),
                        page_or_slide: None,
                    });
                }
            }
        }

        if let Ok(names) = self
            .workbook
            .list_defined_names(&DefinedNamesRequest::default())
        {
            for name in names.items {
                all_items.push(OfficeOutlineNode {
                    anchor: format!("name:{}", name.name),
                    kind: OfficeOutlineNodeKind::DefinedName,
                    label: name.name,
                    excerpt: Some(name.refers_to),
                    level: Some(1),
                    page_or_slide: None,
                });
            }
        }

        let total = all_items.len();
        let items: Vec<OfficeOutlineNode> = all_items
            .into_iter()
            .skip(cursor)
            .take(capped_limit)
            .collect();
        let next_cursor = (cursor + items.len() < total).then_some(cursor + items.len());

        Ok(OfficeOutlinePage {
            doc_version: self.doc_version(),
            items,
            next_cursor,
            total_items: total,
            docx_blocks: Vec::new(),
        })
    }

    pub fn read_viewport(
        &self,
        sheet_index: usize,
        row_start: u32,
        col_start: u32,
        row_count: u32,
        col_count: u32,
        selection_range_a1: Option<&str>,
    ) -> VibexResult<OfficeSheetViewport> {
        let requested_cells = (row_count as usize).saturating_mul(col_count as usize);
        if requested_cells > OFFICE_MAX_SHEET_VIEWPORT_CELLS {
            return Err(VibexError::capability(
                office_codes::VIEWPORT_EXCEEDS_BUDGET,
                "Requested XLSX viewport exceeds the 4,000-cell wire budget",
            ));
        }

        let sheet_id = SheetId(u32::try_from(sheet_index).map_err(|_| {
            VibexError::validation(
                office_codes::TARGET_OUT_OF_BOUNDS,
                "Sheet index is out of bounds",
            )
        })?);
        let sheet = self
            .workbook
            .sheet(sheet_id)
            .map_err(|e| map_xlsx_error(&e))?;
        let info = self
            .workbook
            .sheet_info_for(sheet_id)
            .map_err(|e| map_xlsx_error(&e))?;
        let (total_rows, total_cols) = compute_used_bounds(sheet);

        let geometry = GridGeometry::new(sheet, &self.workbook.model().styles);
        let mut column_widths_pt = Vec::with_capacity(col_count as usize);
        for c_off in 0..col_count {
            let c = col_start.saturating_add(c_off);
            let width_px = (geometry.col_x(c.saturating_add(1)) - geometry.col_x(c)).max(1.0);
            column_widths_pt.push(width_px * 72.0 / 96.0);
        }

        let mut row_heights_pt = Vec::with_capacity(row_count as usize);
        for r_off in 0..row_count {
            let r = row_start.saturating_add(r_off);
            let height_px = (geometry.row_y(r.saturating_add(1)) - geometry.row_y(r)).max(1.0);
            row_heights_pt.push(height_px * 72.0 / 96.0);
        }

        let mut cells = Vec::new();
        if row_count > 0 && col_count > 0 {
            let end_row = row_start.saturating_add(row_count - 1);
            let end_col = col_start.saturating_add(col_count - 1);
            let pinned_prefix_end = if info.frozen_rows > 0 && row_start > 0 {
                Some(info.frozen_rows.min(row_start).min(20) - 1)
            } else {
                None
            };
            let mut row_bands = Vec::with_capacity(2);
            if let Some(p_end) = pinned_prefix_end {
                row_bands.push((0_u32, p_end));
            }
            row_bands.push((row_start, end_row));

            for (band_r1, band_r2) in row_bands {
                let window_range = CellRange::new(
                    CellRef::new(band_r1, col_start),
                    CellRef::new(band_r2, end_col),
                );
                let merges = self
                    .workbook
                    .merged_ranges(sheet_id, window_range)
                    .unwrap_or_default();
                let formatted_grid = self
                    .workbook
                    .sheet_ids()
                    .get(sheet_index)
                    .cloned()
                    .and_then(|sid| {
                        self.workbook
                            .read_cells(&ReadRequest {
                                ranges: vec![RangeTarget {
                                    sheet_id: sid,
                                    range: RangeAddress::RowCol {
                                        start: CellPosition {
                                            row: band_r1,
                                            col: col_start,
                                        },
                                        end: CellPosition {
                                            row: band_r2,
                                            col: end_col,
                                        },
                                    },
                                }],
                                include: Vec::new(),
                            })
                            .ok()
                            .and_then(|res| res.ok())
                            .and_then(|mut read| read.ranges.pop().map(|r| r.cells))
                    });

                for r in band_r1..=band_r2 {
                    for c in col_start..=end_col {
                        let cell_ref = CellRef::new(r, c);
                        let model_cell = sheet.cell(cell_ref);
                        let shown = self.workbook.cell(sheet_id, cell_ref).ok();
                        let formatted_text = formatted_grid
                            .as_ref()
                            .and_then(|rows| rows.get((r - band_r1) as usize))
                            .and_then(|cols| cols.get((c - col_start) as usize))
                            .map(|cr| cr.display_text.as_str())
                            .filter(|s| !s.is_empty());

                        let (value_kind, display_value) = match model_cell.map(|mc| &mc.value) {
                            None | Some(CellValue::Empty) => {
                                if shown.as_ref().is_none_or(|s| s.input.is_empty()) {
                                    continue;
                                }
                                (OfficeCellValueKind::Empty, String::new())
                            }
                            Some(CellValue::Text { value }) => {
                                (OfficeCellValueKind::Text, value.clone())
                            }
                            Some(CellValue::Number { value }) => (
                                OfficeCellValueKind::Number,
                                formatted_text.map_or_else(|| format_number(*value), str::to_owned),
                            ),
                            Some(CellValue::Bool { value }) => (
                                OfficeCellValueKind::Boolean,
                                if *value { "TRUE" } else { "FALSE" }.to_owned(),
                            ),
                            Some(CellValue::Error { value }) => {
                                (OfficeCellValueKind::Error, format!("{value:?}"))
                            }
                        };

                        let (mut raw_input, formula) = match shown {
                            Some(edit) if edit.is_formula => (edit.input.clone(), Some(edit.input)),
                            Some(edit) => (edit.input, None),
                            None => (display_value.clone(), None),
                        };

                        let single_range = CellRange::new(cell_ref, cell_ref);
                        let fmt = self
                            .workbook
                            .selection_formatting(sheet_id, single_range)
                            .ok();
                        if formula.is_none()
                            && !display_value.is_empty()
                            && fmt.as_ref().and_then(|f| f.number_format)
                                == Some(NumberFormatKind::Date)
                        {
                            raw_input = display_value.clone();
                        }
                        let bold = fmt.as_ref().and_then(|f| f.bold).unwrap_or(false);
                        let italic = fmt.as_ref().and_then(|f| f.italic).unwrap_or(false);
                        let text_color = fmt.as_ref().and_then(|f| f.text_color.clone());
                        let fill_color = fmt.as_ref().and_then(|f| f.fill_color.clone());
                        let horizontal_align = fmt
                            .as_ref()
                            .and_then(|f| f.horizontal_alignment)
                            .map(|align| format!("{align:?}").to_ascii_lowercase());
                        let wrap_text = fmt
                            .as_ref()
                            .and_then(|f| f.text_wrapping)
                            .is_some_and(|w| matches!(w, betteroffice_xlsx::TextWrapping::Wrap));
                        let has_border = fmt
                            .as_ref()
                            .and_then(|f| f.border_preset)
                            .is_some_and(|b| !matches!(b, betteroffice_xlsx::BorderPreset::None));

                        let merge_span = merges.iter().find_map(|m| {
                            (m.start == cell_ref).then(|| {
                                (
                                    m.end.row.saturating_sub(m.start.row) + 1,
                                    m.end.col.saturating_sub(m.start.col) + 1,
                                )
                            })
                        });

                        cells.push(OfficeViewportCell {
                            row: r,
                            col: c,
                            a1: format_a1(r, c),
                            display_value,
                            raw_input,
                            formula,
                            value_kind,
                            bold,
                            italic,
                            text_color,
                            fill_color,
                            horizontal_align,
                            merge_span,
                            wrap_text,
                            has_border,
                        });
                    }
                }
            }
        }

        let selection_stats = selection_range_a1
            .map(strip_sheet_prefix)
            .and_then(|raw| CellRange::parse_a1(raw).ok())
            .map(|range| compute_selection_stats(sheet, range));

        let charts = self
            .workbook
            .charts(sheet_id)
            .unwrap_or_default()
            .into_iter()
            .map(|chart| {
                let (from_a1, to_a1) = chart
                    .anchor_range
                    .as_deref()
                    .and_then(|r| r.split_once(':'))
                    .map_or_else(
                        || ("A1".to_owned(), "A1".to_owned()),
                        |(a, b)| (a.to_owned(), b.to_owned()),
                    );
                OfficeSheetChartMeta {
                    chart_index: chart.index,
                    title: chart.title.clone(),
                    chart_kind: format!("{:?}", chart.chart_type),
                    anchor_from_a1: from_a1,
                    anchor_to_a1: to_a1,
                }
            })
            .collect();

        Ok(OfficeSheetViewport {
            doc_version: self.doc_version(),
            sheet_index,
            sheet_name: sheet.name.clone(),
            total_rows,
            total_cols,
            frozen_rows: info.frozen_rows,
            frozen_cols: info.frozen_cols,
            row_start,
            col_start,
            row_count,
            col_count,
            column_widths_pt,
            row_heights_pt,
            cells,
            selection_stats,
            charts,
        })
    }

    pub fn search(&self, query: &str, case_sensitive: bool, limit: usize) -> OfficeSearchPage {
        let capped_limit = limit.clamp(1, 200);
        let matches =
            self.workbook
                .search_text(query, case_sensitive, Some(capped_limit.saturating_add(1)));
        let truncated = matches.len() > capped_limit;
        let hits = matches
            .into_iter()
            .take(capped_limit)
            .map(|m| {
                let addr = self.workbook.format_address(m.address);
                OfficeSearchHit {
                    anchor: addr.clone(),
                    location_label: addr,
                    excerpt: m.text,
                }
            })
            .collect();

        OfficeSearchPage {
            doc_version: self.doc_version(),
            hits,
            truncated,
        }
    }

    pub fn apply_edits(&mut self, request: &OfficeEditRequest) -> VibexResult<OfficeEditOutcome> {
        if request.operations.is_empty() || request.operations.len() > OFFICE_MAX_EDIT_BATCH_STEPS {
            return Err(VibexError::validation(
                office_codes::EDIT_BATCH_TOO_LARGE,
                "Office edit batch must contain between 1 and 128 operations",
            ));
        }

        let current_version = self.doc_version();
        if request.expect_version != current_version {
            return Ok(OfficeEditOutcome {
                applied: false,
                doc_version: current_version,
                recalculated_cells: 0,
                cycle_cells: 0,
                unevaluated_cells: 0,
                refusal: Some(OfficeEditRefusal {
                    code: office_codes::STALE_VERSION.to_owned(),
                    message: "Workbook version changed since the edit target was read".to_owned(),
                    step_index: None,
                    anchor: None,
                }),
            });
        }

        let checkpoint = self.workbook.state().map_err(|e| map_xlsx_error(&e))?;
        let mut total_recalc = 0usize;
        let mut total_cycles = 0usize;

        for (step_idx, op) in request.operations.iter().enumerate() {
            let step_result = match op {
                OfficeEditOperation::XlsxSetCellInput {
                    sheet_index,
                    cell_a1,
                    input,
                } => {
                    let clean_cell = strip_sheet_prefix(cell_a1);
                    let anchor = format!("sheet-{}:{clean_cell}", sheet_index + 1);
                    let sheet_id = SheetId(*sheet_index as u32);
                    match CellRef::parse_a1(clean_cell) {
                        Ok(cell_ref) => self
                            .workbook
                            .edit_cell(sheet_id, cell_ref, input, CalculationOptions::default())
                            .map(|m| (m.changed.len(), m.cycle_cells.len()))
                            .map_err(|e| Box::new((anchor, map_xlsx_error(&e)))),
                        Err(_) => Err(Box::new((
                            anchor,
                            VibexError::validation(
                                office_codes::TARGET_OUT_OF_BOUNDS,
                                "Invalid A1 cell coordinate",
                            ),
                        ))),
                    }
                }
                OfficeEditOperation::XlsxSetRangeInputs {
                    sheet_index,
                    range_a1,
                    inputs,
                } => {
                    let clean_range = strip_sheet_prefix(range_a1);
                    let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
                    let total_cells = inputs
                        .iter()
                        .fold(0usize, |acc, row| acc.saturating_add(row.len()));
                    if inputs.is_empty() || inputs[0].is_empty() {
                        Err(Box::new((
                            anchor,
                            VibexError::validation(
                                office_codes::EDIT_REFUSED,
                                "Range input matrix must contain at least one cell",
                            ),
                        )))
                    } else if total_cells > 10_000 {
                        Err(Box::new((
                            anchor,
                            VibexError::validation(
                                office_codes::VIEWPORT_EXCEEDS_BUDGET,
                                "Range input paste exceeds the 10,000-cell interactive budget",
                            ),
                        )))
                    } else {
                        match self.resolve_sheet_batch_id(*sheet_index, &anchor) {
                            Ok(sheet_id_str) => self.run_xlsx_batch_step(
                                anchor,
                                json!({
                                    "op": "setCellInputs",
                                    "target": {
                                        "sheetId": sheet_id_str,
                                        "range": { "kind": "a1", "a1": clean_range },
                                    },
                                    "inputs": inputs,
                                }),
                            ),
                            Err(e) => Err(e),
                        }
                    }
                }
                OfficeEditOperation::XlsxMoveRange {
                    source_sheet_index,
                    source_range_a1,
                    target_sheet_index,
                    target_cell_a1,
                } => self.move_xlsx_range(
                    *source_sheet_index,
                    source_range_a1,
                    *target_sheet_index,
                    target_cell_a1,
                ),
                OfficeEditOperation::XlsxFillRange {
                    sheet_index,
                    source_range_a1,
                    target_range_a1,
                } => self.fill_xlsx_range(*sheet_index, source_range_a1, target_range_a1),
                OfficeEditOperation::XlsxClearRange {
                    sheet_index,
                    range_a1,
                } => {
                    let clean_range = strip_sheet_prefix(range_a1);
                    let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
                    let sheet_id = SheetId(*sheet_index as u32);
                    match CellRange::parse_a1(clean_range) {
                        Ok(range) => {
                            let r_start = range.start.row.min(range.end.row);
                            let r_end = range.start.row.max(range.end.row);
                            let c_start = range.start.col.min(range.end.col);
                            let c_end = range.start.col.max(range.end.col);
                            let total_cells = (r_end.saturating_sub(r_start) as usize + 1)
                                .saturating_mul(c_end.saturating_sub(c_start) as usize + 1);
                            if total_cells > 4_000 {
                                Err(Box::new((
                                    anchor,
                                    VibexError::validation(
                                        office_codes::VIEWPORT_EXCEEDS_BUDGET,
                                        "Clear range exceeds the 4,000-cell interactive budget",
                                    ),
                                )))
                            } else {
                                let mut changed_acc = 0usize;
                                let mut cycle_acc = 0usize;
                                let mut clear_err = None;
                                'clear_loop: for r in r_start..=r_end {
                                    for c in c_start..=c_end {
                                        let cref = CellRef::new(r, c);
                                        let has_content = self
                                            .workbook
                                            .sheet(sheet_id)
                                            .ok()
                                            .and_then(|s| s.cell(cref))
                                            .is_some_and(|mc| {
                                                !matches!(mc.value, CellValue::Empty)
                                            })
                                            || self
                                                .workbook
                                                .cell(sheet_id, cref)
                                                .ok()
                                                .is_some_and(|s| !s.input.is_empty());
                                        if has_content {
                                            match self.workbook.edit_cell(
                                                sheet_id,
                                                cref,
                                                "",
                                                CalculationOptions::default(),
                                            ) {
                                                Ok(m) => {
                                                    changed_acc =
                                                        changed_acc.saturating_add(m.changed.len());
                                                    cycle_acc = cycle_acc
                                                        .saturating_add(m.cycle_cells.len());
                                                }
                                                Err(e) => {
                                                    clear_err = Some(Box::new((
                                                        anchor.clone(),
                                                        map_xlsx_error(&e),
                                                    )));
                                                    break 'clear_loop;
                                                }
                                            }
                                        }
                                    }
                                }
                                match clear_err {
                                    Some(err) => Err(err),
                                    None => Ok((changed_acc, cycle_acc)),
                                }
                            }
                        }
                        Err(_) => Err(Box::new((
                            anchor,
                            VibexError::validation(
                                office_codes::TARGET_OUT_OF_BOUNDS,
                                "Invalid A1 cell range",
                            ),
                        ))),
                    }
                }
                OfficeEditOperation::XlsxSetRangeNumberFormat {
                    sheet_index,
                    range_a1,
                    format_pattern,
                } => {
                    let clean_range = strip_sheet_prefix(range_a1);
                    let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
                    let sheet_id = SheetId(*sheet_index as u32);
                    let mutation = parse_number_format_mutation(format_pattern);
                    match CellRange::parse_a1(clean_range) {
                        Ok(range) => self
                            .workbook
                            .set_range_number_format(
                                sheet_id,
                                range,
                                mutation,
                                CalculationOptions::default(),
                            )
                            .map(|m| (m.changed.len(), m.cycle_cells.len()))
                            .map_err(|e| Box::new((anchor, map_xlsx_error(&e)))),
                        Err(_) => Err(Box::new((
                            anchor,
                            VibexError::validation(
                                office_codes::TARGET_OUT_OF_BOUNDS,
                                "Invalid A1 cell range",
                            ),
                        ))),
                    }
                }
                OfficeEditOperation::XlsxSetFreezePanes {
                    sheet_index,
                    frozen_rows,
                    frozen_cols,
                } => {
                    let anchor = format!("sheet-{}:A1", sheet_index + 1);
                    match self.resolve_sheet_batch_id(*sheet_index, &anchor) {
                        Ok(sheet_id_str) => self.run_xlsx_batch_step(
                            anchor,
                            json!({
                                "op": "setFreezePanes",
                                "target": {
                                    "sheetId": sheet_id_str,
                                    "range": { "kind": "a1", "a1": "A1" },
                                },
                                "rows": *frozen_rows as f64,
                                "columns": *frozen_cols as f64,
                            }),
                        ),
                        Err(e) => Err(e),
                    }
                }
                OfficeEditOperation::XlsxAddSheet { name } => {
                    let mut step = json!({ "op": "addSheet" });
                    if let Some(sheet_name) = name.as_deref().filter(|s| !s.trim().is_empty()) {
                        step["name"] = json!(sheet_name);
                    }
                    self.run_xlsx_batch_step("workbook".to_owned(), step)
                }
                OfficeEditOperation::XlsxRenameSheet { sheet_index, name } => {
                    let anchor = format!("sheet-{}", sheet_index + 1);
                    match self.resolve_sheet_batch_id(*sheet_index, &anchor) {
                        Ok(sheet_id_str) => self.run_xlsx_batch_step(
                            anchor,
                            json!({
                                "op": "renameSheet",
                                "sheetId": sheet_id_str,
                                "name": name,
                            }),
                        ),
                        Err(e) => Err(e),
                    }
                }
                OfficeEditOperation::XlsxDeleteSheet { sheet_index } => {
                    let anchor = format!("sheet-{}", sheet_index + 1);
                    match self.resolve_sheet_batch_id(*sheet_index, &anchor) {
                        Ok(sheet_id_str) => self.run_xlsx_batch_step(
                            anchor,
                            json!({
                                "op": "removeSheet",
                                "sheetId": sheet_id_str,
                            }),
                        ),
                        Err(e) => Err(e),
                    }
                }
                OfficeEditOperation::XlsxMergeCells {
                    sheet_index,
                    range_a1,
                } => {
                    let clean_range = strip_sheet_prefix(range_a1);
                    let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
                    match self.resolve_sheet_batch_id(*sheet_index, &anchor) {
                        Ok(sheet_id_str) => self.run_xlsx_batch_step(
                            anchor,
                            json!({
                                "op": "mergeCells",
                                "target": {
                                    "sheetId": sheet_id_str,
                                    "range": { "kind": "a1", "a1": clean_range },
                                },
                            }),
                        ),
                        Err(e) => Err(e),
                    }
                }
                OfficeEditOperation::XlsxUnmergeCells {
                    sheet_index,
                    range_a1,
                } => {
                    let clean_range = strip_sheet_prefix(range_a1);
                    let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
                    match self.resolve_sheet_batch_id(*sheet_index, &anchor) {
                        Ok(sheet_id_str) => self.run_xlsx_batch_step(
                            anchor,
                            json!({
                                "op": "unmergeCells",
                                "target": {
                                    "sheetId": sheet_id_str,
                                    "range": { "kind": "a1", "a1": clean_range },
                                },
                            }),
                        ),
                        Err(e) => Err(e),
                    }
                }
                OfficeEditOperation::XlsxPatchRangeStyle {
                    sheet_index,
                    range_a1,
                    bold,
                    italic,
                    text_color,
                    fill_color,
                    border_preset,
                    horizontal_align,
                    wrap_text,
                } => {
                    let clean_range = strip_sheet_prefix(range_a1);
                    let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
                    match self.resolve_sheet_batch_id(*sheet_index, &anchor) {
                        Ok(sheet_id_str) => {
                            let mut patch = serde_json::Map::new();
                            let mut clear = Vec::<&str>::new();
                            if let Some(b) = bold {
                                patch.insert("bold".to_owned(), json!(b));
                            }
                            if let Some(it) = italic {
                                patch.insert("italic".to_owned(), json!(it));
                            }
                            if let Some(tc) = text_color {
                                if tc.trim().is_empty() || tc.eq_ignore_ascii_case("none") {
                                    clear.push("textColor");
                                } else {
                                    patch.insert("textColor".to_owned(), json!(tc));
                                }
                            }
                            if let Some(fc) = fill_color {
                                if fc.trim().is_empty() || fc.eq_ignore_ascii_case("none") {
                                    clear.push("fillColor");
                                } else {
                                    patch.insert("fillColor".to_owned(), json!(fc));
                                }
                            }
                            if let Some(bp) = border_preset {
                                patch.insert(
                                    "border".to_owned(),
                                    json!({
                                        "preset": bp,
                                        "style": "solid",
                                    }),
                                );
                            }
                            if let Some(ha) = horizontal_align {
                                patch.insert("horizontalAlignment".to_owned(), json!(ha));
                            }
                            if let Some(wrap) = wrap_text {
                                patch.insert(
                                    "textWrapping".to_owned(),
                                    json!(if *wrap { "wrap" } else { "overflow" }),
                                );
                            }
                            if !clear.is_empty() {
                                patch.insert("clear".to_owned(), json!(clear));
                            }
                            self.run_xlsx_batch_step(
                                anchor,
                                json!({
                                    "op": "patchStyle",
                                    "target": {
                                        "sheetId": sheet_id_str,
                                        "range": { "kind": "a1", "a1": clean_range },
                                    },
                                    "patch": patch,
                                }),
                            )
                        }
                        Err(e) => Err(e),
                    }
                }
                OfficeEditOperation::XlsxSetAutoFilter {
                    sheet_index,
                    range_a1,
                    enabled,
                } => {
                    let clean_range = strip_sheet_prefix(range_a1);
                    let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
                    match self.resolve_sheet_batch_id(*sheet_index, &anchor) {
                        Ok(sheet_id_str) => self.run_xlsx_batch_step(
                            anchor,
                            json!({
                                "op": "setAutoFilter",
                                "target": {
                                    "sheetId": sheet_id_str,
                                    "range": { "kind": "a1", "a1": clean_range },
                                },
                                "enabled": *enabled,
                            }),
                        ),
                        Err(e) => Err(e),
                    }
                }
                OfficeEditOperation::XlsxInsertRows {
                    sheet_index,
                    range_a1,
                    before,
                } => {
                    let clean_range = strip_sheet_prefix(range_a1);
                    let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
                    match self.resolve_sheet_batch_id(*sheet_index, &anchor) {
                        Ok(sheet_id_str) => self.run_xlsx_batch_step(
                            anchor,
                            json!({
                                "op": "insertRows",
                                "target": {
                                    "sheetId": sheet_id_str,
                                    "range": { "kind": "a1", "a1": clean_range },
                                },
                                "position": if *before { "before" } else { "after" },
                            }),
                        ),
                        Err(e) => Err(e),
                    }
                }
                OfficeEditOperation::XlsxInsertColumns {
                    sheet_index,
                    range_a1,
                    before,
                } => {
                    let clean_range = strip_sheet_prefix(range_a1);
                    let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
                    match self.resolve_sheet_batch_id(*sheet_index, &anchor) {
                        Ok(sheet_id_str) => self.run_xlsx_batch_step(
                            anchor,
                            json!({
                                "op": "insertColumns",
                                "target": {
                                    "sheetId": sheet_id_str,
                                    "range": { "kind": "a1", "a1": clean_range },
                                },
                                "position": if *before { "before" } else { "after" },
                            }),
                        ),
                        Err(e) => Err(e),
                    }
                }
                OfficeEditOperation::XlsxDeleteRows {
                    sheet_index,
                    range_a1,
                } => {
                    let clean_range = strip_sheet_prefix(range_a1);
                    let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
                    match self.resolve_sheet_batch_id(*sheet_index, &anchor) {
                        Ok(sheet_id_str) => self.run_xlsx_batch_step(
                            anchor,
                            json!({
                                "op": "deleteRows",
                                "target": {
                                    "sheetId": sheet_id_str,
                                    "range": { "kind": "a1", "a1": clean_range },
                                },
                            }),
                        ),
                        Err(e) => Err(e),
                    }
                }
                OfficeEditOperation::XlsxDeleteColumns {
                    sheet_index,
                    range_a1,
                } => {
                    let clean_range = strip_sheet_prefix(range_a1);
                    let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
                    match self.resolve_sheet_batch_id(*sheet_index, &anchor) {
                        Ok(sheet_id_str) => self.run_xlsx_batch_step(
                            anchor,
                            json!({
                                "op": "deleteColumns",
                                "target": {
                                    "sheetId": sheet_id_str,
                                    "range": { "kind": "a1", "a1": clean_range },
                                },
                            }),
                        ),
                        Err(e) => Err(e),
                    }
                }
                OfficeEditOperation::XlsxSetColumnWidth {
                    sheet_index,
                    range_a1,
                    width_pt,
                } => {
                    let clean_range = strip_sheet_prefix(range_a1);
                    let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
                    if CellRange::parse_a1(clean_range).is_err() {
                        Err(Box::new((
                            anchor,
                            VibexError::validation(
                                office_codes::TARGET_OUT_OF_BOUNDS,
                                "Invalid A1 cell range for column width",
                            ),
                        )))
                    } else {
                        match self.resolve_sheet_batch_id(*sheet_index, &anchor) {
                            Ok(sheet_id_str) => {
                                let excel_w = width_pt.map(|pt| {
                                    pt_to_excel_col_width(
                                        f32::from(pt),
                                        &self.workbook.model().styles,
                                    )
                                });
                                self.run_xlsx_batch_step(
                                    anchor,
                                    json!({
                                        "op": "setColumnWidth",
                                        "target": {
                                            "sheetId": sheet_id_str,
                                            "range": { "kind": "a1", "a1": clean_range },
                                        },
                                        "width": excel_w,
                                    }),
                                )
                            }
                            Err(e) => Err(e),
                        }
                    }
                }
                OfficeEditOperation::XlsxAutoFitColumns {
                    sheet_index,
                    range_a1,
                } => self.auto_fit_xlsx_columns(*sheet_index, range_a1),
                OfficeEditOperation::XlsxSortRange {
                    sheet_index,
                    range_a1,
                    ascending,
                } => {
                    let clean_range = strip_sheet_prefix(range_a1);
                    let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
                    self.sort_xlsx_range(*sheet_index, clean_range, *ascending, anchor)
                }
                OfficeEditOperation::ReplaceDocumentText {
                    query,
                    replacement,
                    replace_all,
                    match_case,
                } => self.replace_xlsx_text(query, replacement, *replace_all, *match_case),
                _ => Err(Box::new((
                    String::new(),
                    VibexError::validation(
                        office_codes::EDIT_REFUSED,
                        "Edit operation does not apply to an XLSX workbook",
                    ),
                ))),
            };

            match step_result {
                Ok((recalc_count, cycle_count)) => {
                    total_recalc = total_recalc.saturating_add(recalc_count);
                    total_cycles = total_cycles.saturating_add(cycle_count);
                }
                Err(boxed) => {
                    let (anchor, err) = *boxed;
                    let _ = self.workbook.replace_state(&checkpoint);
                    return Ok(OfficeEditOutcome {
                        applied: false,
                        doc_version: self.doc_version(),
                        recalculated_cells: 0,
                        cycle_cells: 0,
                        unevaluated_cells: 0,
                        refusal: Some(OfficeEditRefusal {
                            code: err.code,
                            message: err.message,
                            step_index: Some(step_idx),
                            anchor: (!anchor.is_empty()).then_some(anchor),
                        }),
                    });
                }
            }
        }

        self.dirty = true;
        let unevaluated_cells = self.workbook.last_calculation().unevaluated_cells.len();

        Ok(OfficeEditOutcome {
            applied: true,
            doc_version: self.doc_version(),
            recalculated_cells: total_recalc,
            cycle_cells: total_cycles,
            unevaluated_cells,
            refusal: None,
        })
    }

    fn resolve_sheet_batch_id(
        &self,
        sheet_index: usize,
        anchor: &str,
    ) -> Result<String, Box<(String, VibexError)>> {
        self.workbook
            .sheet_ids()
            .get(sheet_index)
            .cloned()
            .ok_or_else(|| {
                Box::new((
                    anchor.to_owned(),
                    VibexError::validation(
                        office_codes::TARGET_OUT_OF_BOUNDS,
                        "Worksheet index is out of bounds",
                    ),
                ))
            })
    }

    fn run_xlsx_batch_step(
        &mut self,
        anchor: String,
        step_value: serde_json::Value,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        self.run_xlsx_batch_steps(anchor, vec![step_value])
    }

    fn run_xlsx_batch_steps(
        &mut self,
        anchor: String,
        steps: Vec<serde_json::Value>,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        let req_val = json!({
            "expectVersion": self.doc_version(),
            "steps": steps,
        });
        let req: XlsxBatchEditRequest = serde_json::from_value(req_val).map_err(|e| {
            Box::new((
                anchor.clone(),
                VibexError::validation(office_codes::EDIT_REFUSED, e.to_string()),
            ))
        })?;
        match self
            .workbook
            .apply_edits(&req)
            .map_err(|e| Box::new((anchor.clone(), map_xlsx_error(&e))))?
        {
            Ok(app) => Ok((
                app.calculation.changed.len(),
                app.calculation.cycle_cells.len(),
            )),
            Err(refusal) => Err(Box::new((
                anchor,
                VibexError::capability(office_codes::EDIT_REFUSED, refusal.failure.message),
            ))),
        }
    }

    fn move_xlsx_range(
        &mut self,
        source_sheet_index: usize,
        source_range_a1: &str,
        target_sheet_index: usize,
        target_cell_a1: &str,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        let clean_src = strip_sheet_prefix(source_range_a1);
        let clean_dst_cell = strip_sheet_prefix(target_cell_a1)
            .split(':')
            .next()
            .unwrap_or("A1");
        let src_anchor = format!("sheet-{}:{clean_src}", source_sheet_index + 1);
        let dst_anchor = format!("sheet-{}:{clean_dst_cell}", target_sheet_index + 1);

        let src_range = CellRange::parse_a1(clean_src).map_err(|_| {
            Box::new((
                src_anchor.clone(),
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Invalid source A1 range for move",
                ),
            ))
        })?;
        let dst_start = CellRef::parse_a1(clean_dst_cell).map_err(|_| {
            Box::new((
                dst_anchor.clone(),
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Invalid target A1 cell coordinate for move",
                ),
            ))
        })?;

        let r1 = src_range.start.row.min(src_range.end.row);
        let r2 = src_range.start.row.max(src_range.end.row);
        let c1 = src_range.start.col.min(src_range.end.col);
        let c2 = src_range.start.col.max(src_range.end.col);
        let rows = r2 - r1 + 1;
        let cols = c2 - c1 + 1;
        let total_cells = (rows as usize).saturating_mul(cols as usize);
        if total_cells > 10_000 {
            return Err(Box::new((
                src_anchor,
                VibexError::validation(
                    office_codes::VIEWPORT_EXCEEDS_BUDGET,
                    "Move range exceeds the 10,000-cell interactive budget",
                ),
            )));
        }

        let Some(dst_r2) = dst_start
            .row
            .checked_add(rows - 1)
            .filter(|&r| r <= 1_048_575)
        else {
            return Err(Box::new((
                dst_anchor,
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Target move range exceeds worksheet row bounds",
                ),
            )));
        };
        let Some(dst_c2) = dst_start.col.checked_add(cols - 1).filter(|&c| c <= 16_383) else {
            return Err(Box::new((
                dst_anchor,
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Target move range exceeds worksheet column bounds",
                ),
            )));
        };

        if source_sheet_index == target_sheet_index {
            if dst_start.row == r1 && dst_start.col == c1 {
                return Ok((0, 0));
            }
            let sheet_id_str = self.resolve_sheet_batch_id(source_sheet_index, &src_anchor)?;
            return self.run_xlsx_batch_step(
                dst_anchor,
                json!({
                    "op": "moveRange",
                    "source": {
                        "sheetId": sheet_id_str,
                        "range": { "kind": "a1", "a1": clean_src },
                    },
                    "target": {
                        "sheetId": sheet_id_str,
                        "range": { "kind": "a1", "a1": clean_dst_cell },
                    },
                }),
            );
        }

        // Cross-sheet cut & paste: read raw cell inputs from `source_sheet_index` and
        // execute target write + source clear together inside a single atomic 2-step batch.
        let src_sheet_str = self.resolve_sheet_batch_id(source_sheet_index, &src_anchor)?;
        let dst_sheet_str = self.resolve_sheet_batch_id(target_sheet_index, &dst_anchor)?;
        let src_sheet_id = SheetId(source_sheet_index as u32);
        let mut moved_inputs = Vec::with_capacity(rows as usize);
        let mut clear_inputs = Vec::with_capacity(rows as usize);
        for r in r1..=r2 {
            let mut moved_row = Vec::with_capacity(cols as usize);
            let mut clear_row = Vec::with_capacity(cols as usize);
            for c in c1..=c2 {
                let val = self
                    .workbook
                    .cell(src_sheet_id, CellRef::new(r, c))
                    .map(|edit| edit.input)
                    .unwrap_or_default();
                moved_row.push(val);
                clear_row.push(String::new());
            }
            moved_inputs.push(moved_row);
            clear_inputs.push(clear_row);
        }

        let dst_start_a1 = format_a1(dst_start.row, dst_start.col);
        let dst_range_a1 = if dst_start.row == dst_r2 && dst_start.col == dst_c2 {
            dst_start_a1
        } else {
            format!("{dst_start_a1}:{}", format_a1(dst_r2, dst_c2))
        };

        self.run_xlsx_batch_steps(
            dst_anchor,
            vec![
                json!({
                    "op": "setCellInputs",
                    "target": {
                        "sheetId": dst_sheet_str,
                        "range": { "kind": "a1", "a1": dst_range_a1 },
                    },
                    "inputs": moved_inputs,
                }),
                json!({
                    "op": "setCellInputs",
                    "target": {
                        "sheetId": src_sheet_str,
                        "range": { "kind": "a1", "a1": clean_src },
                    },
                    "inputs": clear_inputs,
                }),
            ],
        )
    }

    fn fill_xlsx_range(
        &mut self,
        sheet_index: usize,
        source_range_a1: &str,
        target_range_a1: &str,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        let clean_src = strip_sheet_prefix(source_range_a1);
        let clean_dst = strip_sheet_prefix(target_range_a1);
        let anchor = format!("sheet-{}:{clean_dst}", sheet_index + 1);
        let sheet_id_str = self.resolve_sheet_batch_id(sheet_index, &anchor)?;
        let sheet_id = SheetId(sheet_index as u32);

        let src_raw = CellRange::parse_a1(clean_src).map_err(|_| {
            Box::new((
                anchor.clone(),
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Invalid source A1 range for auto-fill",
                ),
            ))
        })?;
        let dst_raw = CellRange::parse_a1(clean_dst).map_err(|_| {
            Box::new((
                anchor.clone(),
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Invalid target A1 range for auto-fill",
                ),
            ))
        })?;

        let sr1 = src_raw.start.row.min(src_raw.end.row);
        let sr2 = src_raw.start.row.max(src_raw.end.row);
        let sc1 = src_raw.start.col.min(src_raw.end.col);
        let sc2 = src_raw.start.col.max(src_raw.end.col);

        let dr1 = dst_raw.start.row.min(dst_raw.end.row);
        let dr2 = dst_raw.start.row.max(dst_raw.end.row);
        let dc1 = dst_raw.start.col.min(dst_raw.end.col);
        let dc2 = dst_raw.start.col.max(dst_raw.end.col);

        if dr1 != sr1 || dc1 != sc1 || dr2 < sr2 || dc2 < sc2 {
            return Err(Box::new((
                anchor,
                VibexError::validation(
                    office_codes::EDIT_REFUSED,
                    "Auto-fill target range must start at source top-left and enclose source",
                ),
            )));
        }
        if dr2 == sr2 && dc2 == sc2 {
            return Ok((0, 0));
        }
        let total_cells = ((dr2 - dr1 + 1) as usize).saturating_mul((dc2 - dc1 + 1) as usize);
        if total_cells > 10_000 {
            return Err(Box::new((
                anchor,
                VibexError::validation(
                    office_codes::VIEWPORT_EXCEEDS_BUDGET,
                    "Auto-fill range exceeds the 10,000-cell interactive budget",
                ),
            )));
        }

        // Partition lanes into disjoint non-overlapping batch steps so formula/copy lanes
        // use native `fillRange` (relative reference translation + style tiling) while
        // smart-series lanes (arithmetic numbers, numbered labels like `Q1` / `Item 01` /
        // `第1周`, dates, and Chinese/English weekdays & months) combine `setCellInputs` +
        // `applyFormat` with zero overlapping content claims inside one single-Undo batch.
        let mut steps = Vec::new();
        if dr2 > sr2 && dc2 == sc2 {
            let fill_len = (dr2 - sr2) as usize;
            let mut lane_tails: Vec<(u32, Option<Vec<String>>)> =
                Vec::with_capacity((sc2 - sc1 + 1) as usize);
            for c in sc1..=sc2 {
                let mut seed = Vec::with_capacity((sr2 - sr1 + 1) as usize);
                let mut has_formula = false;
                for r in sr1..=sr2 {
                    if let Ok(cell_edit) = self.workbook.cell(sheet_id, CellRef::new(r, c)) {
                        if cell_edit.is_formula || cell_edit.input.trim_start().starts_with('=') {
                            has_formula = true;
                            break;
                        }
                        seed.push(cell_edit.input);
                    } else {
                        seed.push(String::new());
                    }
                }
                let tail = if has_formula {
                    None
                } else if seed.len() == 1
                    && self
                        .workbook
                        .selection_formatting(
                            sheet_id,
                            CellRange::new(CellRef::new(sr1, c), CellRef::new(sr1, c)),
                        )
                        .ok()
                        .and_then(|f| f.number_format)
                        == Some(NumberFormatKind::Date)
                    && let Ok(serial) = seed[0].trim().parse::<f64>()
                    && serial.is_finite()
                {
                    Some(
                        (1..=fill_len)
                            .map(|i| format_number(serial + i as f64))
                            .collect(),
                    )
                } else {
                    compute_smart_series_tail(&seed, fill_len)
                };
                lane_tails.push((c, tail));
            }

            let mut idx = 0;
            while idx < lane_tails.len() {
                let c_start = lane_tails[idx].0;
                if lane_tails[idx].1.is_some() {
                    let mut end = idx;
                    while end + 1 < lane_tails.len() && lane_tails[end + 1].1.is_some() {
                        end += 1;
                    }
                    let c_end = lane_tails[end].0;
                    let run_cols = end - idx + 1;
                    let mut matrix = vec![Vec::with_capacity(run_cols); fill_len];
                    for (_, tail_opt) in &lane_tails[idx..=end] {
                        if let Some(tail) = tail_opt {
                            for (row_i, val) in tail.iter().enumerate() {
                                matrix[row_i].push(val.clone());
                            }
                        }
                    }
                    let src_run_a1 = format_range_a1(sr1, c_start, sr2, c_end);
                    let tail_run_a1 = format_range_a1(sr2 + 1, c_start, dr2, c_end);
                    steps.push(json!({
                        "op": "setCellInputs",
                        "target": {
                            "sheetId": sheet_id_str,
                            "range": { "kind": "a1", "a1": tail_run_a1 },
                        },
                        "inputs": matrix,
                    }));
                    steps.push(json!({
                        "op": "applyFormat",
                        "source": {
                            "sheetId": sheet_id_str,
                            "range": { "kind": "a1", "a1": src_run_a1 },
                        },
                        "target": {
                            "sheetId": sheet_id_str,
                            "range": { "kind": "a1", "a1": tail_run_a1 },
                        },
                    }));
                    idx = end + 1;
                } else {
                    let mut end = idx;
                    while end + 1 < lane_tails.len() && lane_tails[end + 1].1.is_none() {
                        end += 1;
                    }
                    let c_end = lane_tails[end].0;
                    steps.push(json!({
                        "op": "fillRange",
                        "source": {
                            "sheetId": sheet_id_str,
                            "range": { "kind": "a1", "a1": format_range_a1(sr1, c_start, sr2, c_end) },
                        },
                        "target": {
                            "sheetId": sheet_id_str,
                            "range": { "kind": "a1", "a1": format_range_a1(sr1, c_start, dr2, c_end) },
                        },
                    }));
                    idx = end + 1;
                }
            }
        } else if dc2 > sc2 && dr2 == sr2 {
            let fill_len = (dc2 - sc2) as usize;
            let mut lane_tails: Vec<(u32, Option<Vec<String>>)> =
                Vec::with_capacity((sr2 - sr1 + 1) as usize);
            for r in sr1..=sr2 {
                let mut seed = Vec::with_capacity((sc2 - sc1 + 1) as usize);
                let mut has_formula = false;
                for c in sc1..=sc2 {
                    if let Ok(cell_edit) = self.workbook.cell(sheet_id, CellRef::new(r, c)) {
                        if cell_edit.is_formula || cell_edit.input.trim_start().starts_with('=') {
                            has_formula = true;
                            break;
                        }
                        seed.push(cell_edit.input);
                    } else {
                        seed.push(String::new());
                    }
                }
                let tail = if has_formula {
                    None
                } else if seed.len() == 1
                    && self
                        .workbook
                        .selection_formatting(
                            sheet_id,
                            CellRange::new(CellRef::new(r, sc1), CellRef::new(r, sc1)),
                        )
                        .ok()
                        .and_then(|f| f.number_format)
                        == Some(NumberFormatKind::Date)
                    && let Ok(serial) = seed[0].trim().parse::<f64>()
                    && serial.is_finite()
                {
                    Some(
                        (1..=fill_len)
                            .map(|i| format_number(serial + i as f64))
                            .collect(),
                    )
                } else {
                    compute_smart_series_tail(&seed, fill_len)
                };
                lane_tails.push((r, tail));
            }

            let mut idx = 0;
            while idx < lane_tails.len() {
                let r_start = lane_tails[idx].0;
                if lane_tails[idx].1.is_some() {
                    let mut end = idx;
                    while end + 1 < lane_tails.len() && lane_tails[end + 1].1.is_some() {
                        end += 1;
                    }
                    let r_end = lane_tails[end].0;
                    let matrix: Vec<Vec<String>> = lane_tails[idx..=end]
                        .iter()
                        .filter_map(|(_, tail_opt)| tail_opt.clone())
                        .collect();
                    let src_run_a1 = format_range_a1(r_start, sc1, r_end, sc2);
                    let tail_run_a1 = format_range_a1(r_start, sc2 + 1, r_end, dc2);
                    steps.push(json!({
                        "op": "setCellInputs",
                        "target": {
                            "sheetId": sheet_id_str,
                            "range": { "kind": "a1", "a1": tail_run_a1 },
                        },
                        "inputs": matrix,
                    }));
                    steps.push(json!({
                        "op": "applyFormat",
                        "source": {
                            "sheetId": sheet_id_str,
                            "range": { "kind": "a1", "a1": src_run_a1 },
                        },
                        "target": {
                            "sheetId": sheet_id_str,
                            "range": { "kind": "a1", "a1": tail_run_a1 },
                        },
                    }));
                    idx = end + 1;
                } else {
                    let mut end = idx;
                    while end + 1 < lane_tails.len() && lane_tails[end + 1].1.is_none() {
                        end += 1;
                    }
                    let r_end = lane_tails[end].0;
                    steps.push(json!({
                        "op": "fillRange",
                        "source": {
                            "sheetId": sheet_id_str,
                            "range": { "kind": "a1", "a1": format_range_a1(r_start, sc1, r_end, sc2) },
                        },
                        "target": {
                            "sheetId": sheet_id_str,
                            "range": { "kind": "a1", "a1": format_range_a1(r_start, sc1, r_end, dc2) },
                        },
                    }));
                    idx = end + 1;
                }
            }
        } else {
            steps.push(json!({
                "op": "fillRange",
                "source": {
                    "sheetId": sheet_id_str,
                    "range": { "kind": "a1", "a1": format_range_a1(sr1, sc1, sr2, sc2) },
                },
                "target": {
                    "sheetId": sheet_id_str,
                    "range": { "kind": "a1", "a1": format_range_a1(dr1, dc1, dr2, dc2) },
                },
            }));
        }

        self.run_xlsx_batch_steps(anchor, steps)
    }

    fn replace_xlsx_text(
        &mut self,
        query: &str,
        replacement: &str,
        replace_all: bool,
        match_case: bool,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        if query.is_empty() {
            return Ok((0, 0));
        }
        if replace_all {
            let sheet_count = self.workbook.sheet_count();
            let mut steps = Vec::new();
            for idx in 0..sheet_count {
                let sheet_id = SheetId(idx as u32);
                let Ok(sheet) = self.workbook.sheet(sheet_id) else {
                    continue;
                };
                let (total_rows, total_cols) = compute_used_bounds(sheet);
                if total_rows == 0 || total_cols == 0 {
                    continue;
                }
                let Ok(sheet_id_str) = self.resolve_sheet_batch_id(idx, "workbook") else {
                    continue;
                };
                let range_a1 = format_range_a1(
                    0,
                    0,
                    total_rows.saturating_sub(1),
                    total_cols.saturating_sub(1),
                );
                steps.push(json!({
                    "op": "replaceText",
                    "target": {
                        "sheetId": sheet_id_str,
                        "range": { "kind": "a1", "a1": range_a1 },
                    },
                    "query": query,
                    "replacement": replacement,
                    "matchCase": match_case,
                }));
            }
            if steps.is_empty() {
                return Ok((0, 0));
            }
            return self.run_xlsx_batch_steps("workbook".to_owned(), steps);
        }

        let matches = self.workbook.search_text(query, match_case, Some(1));
        let Some(first) = matches.first() else {
            return Ok((0, 0));
        };
        let addr = self.workbook.format_address(first.address);
        let sheet_id = first.address.sheet;
        let cell_ref = first.address.cell;
        let cur_input = self
            .workbook
            .cell(sheet_id, cell_ref)
            .map(|e| e.input)
            .unwrap_or_else(|_| first.text.clone());
        let Some(updated) =
            replace_substring_with_case(&cur_input, query, replacement, match_case, false)
        else {
            return Ok((0, 0));
        };
        self.workbook
            .edit_cell(sheet_id, cell_ref, &updated, CalculationOptions::default())
            .map(|m| (m.changed.len(), m.cycle_cells.len()))
            .map_err(|e| Box::new((addr, map_xlsx_error(&e))))
    }

    fn auto_fit_xlsx_columns(
        &mut self,
        sheet_index: usize,
        range_a1: &str,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        let clean_range = strip_sheet_prefix(range_a1);
        let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
        let parsed = CellRange::parse_a1(clean_range).map_err(|_| {
            Box::new((
                anchor.clone(),
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Invalid A1 range for column auto-fit",
                ),
            ))
        })?;
        let c1 = parsed.start.col.min(parsed.end.col);
        let c2 = parsed.start.col.max(parsed.end.col);
        if (c2 - c1 + 1) as usize > OFFICE_MAX_EDIT_BATCH_STEPS {
            return Err(Box::new((
                anchor,
                VibexError::validation(
                    office_codes::EDIT_BATCH_TOO_LARGE,
                    "Column auto-fit range exceeds maximum batch step limit",
                ),
            )));
        }
        let sheet_id_str = self.resolve_sheet_batch_id(sheet_index, &anchor)?;
        let sheet_id = SheetId(sheet_index as u32);
        let steps = {
            let sheet = self
                .workbook
                .sheet(sheet_id)
                .map_err(|e| Box::new((anchor.clone(), map_xlsx_error(&e))))?;
            let (total_rows, _) = compute_used_bounds(sheet);
            let scan_rows = total_rows.min(10_000);
            let auto_filter_band = sheet
                .auto_filter
                .as_ref()
                .map(|af| (af.range.start.row, af.range.start.col, af.range.end.col));

            let (merges, formatted_grid) = if scan_rows > 0 {
                let merge_window = CellRange::new(
                    CellRef::new(0, 0),
                    CellRef::new(
                        scan_rows - 1,
                        betteroffice_xlsx::MAX_COLS.saturating_sub(1).min(c2 + 32),
                    ),
                );
                let m = self
                    .workbook
                    .merged_ranges(sheet_id, merge_window)
                    .unwrap_or_default();
                let fg = self
                    .workbook
                    .read_cells(&ReadRequest {
                        ranges: vec![RangeTarget {
                            sheet_id: sheet_id_str.clone(),
                            range: RangeAddress::RowCol {
                                start: CellPosition { row: 0, col: c1 },
                                end: CellPosition {
                                    row: scan_rows - 1,
                                    col: c2,
                                },
                            },
                        }],
                        include: Vec::new(),
                    })
                    .ok()
                    .and_then(|res| res.ok())
                    .and_then(|mut read| read.ranges.pop().map(|r| r.cells));
                (m, fg)
            } else {
                (Vec::new(), None)
            };

            let styles = &self.workbook.model().styles;
            let mut batch_steps = Vec::with_capacity((c2 - c1 + 1) as usize);
            for c in c1..=c2 {
                let header_label = format_col_letters(c);
                let mut max_pt =
                    (estimate_display_text_width_pt(&header_label, 12.0, true) + 22.0).max(44.0);
                for r in 0..scan_rows {
                    let spanned_multi_col = merges.iter().any(|m| {
                        m.end.col > m.start.col
                            && r >= m.start.row
                            && r <= m.end.row
                            && c >= m.start.col
                            && c <= m.end.col
                    });
                    if spanned_multi_col {
                        continue;
                    }
                    let cell_text = formatted_grid
                        .as_ref()
                        .and_then(|rows| rows.get(r as usize))
                        .and_then(|cols| cols.get((c - c1) as usize))
                        .map(|cr| cr.display_text.as_str())
                        .unwrap_or("");
                    if cell_text.is_empty() {
                        continue;
                    }
                    let cref = CellRef::new(r, c);
                    let (font_pt, is_bold) = sheet
                        .cell(cref)
                        .and_then(|mc| mc.style)
                        .or_else(|| sheet.inherited_style(cref))
                        .and_then(|xf| styles.font_for(xf))
                        .map_or((12.0_f32, false), |f| {
                            (
                                (f.size_pt.unwrap_or(11.0) as f32 * 12.0 / 11.0).clamp(10.5, 42.0),
                                f.bold,
                            )
                        });
                    let filter_pad = if auto_filter_band
                        .is_some_and(|(fr, fc1, fc2)| r == fr && c >= fc1 && c <= fc2)
                    {
                        16.0
                    } else {
                        0.0
                    };
                    let needed_pt = estimate_display_text_width_pt(cell_text, font_pt, is_bold)
                        + 22.0
                        + filter_pad;
                    if needed_pt > max_pt {
                        max_pt = needed_pt;
                    }
                }
                let fitted_pt = max_pt.clamp(44.0, 480.0);
                let col_a1 = format_a1(0, c);
                let excel_w = pt_to_excel_col_width(fitted_pt, styles);
                batch_steps.push(json!({
                    "op": "setColumnWidth",
                    "target": {
                        "sheetId": sheet_id_str,
                        "range": { "kind": "a1", "a1": col_a1 },
                    },
                    "width": excel_w,
                }));
            }
            batch_steps
        };
        self.run_xlsx_batch_steps(anchor, steps)
    }

    fn sort_xlsx_range(
        &mut self,
        sheet_index: usize,
        range_a1: &str,
        ascending: bool,
        anchor: String,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        let sheet_id_str = self.resolve_sheet_batch_id(sheet_index, &anchor)?;
        let sheet_id = SheetId(sheet_index as u32);
        let range = CellRange::parse_a1(range_a1).map_err(|_| {
            Box::new((
                anchor.clone(),
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Invalid A1 range for sorting",
                ),
            ))
        })?;
        let r_start = range.start.row;
        let r_end = range.end.row;
        let c_start = range.start.col;
        let c_end = range.end.col;
        if r_end <= r_start {
            return Ok((0, 0));
        }

        let mut rows_with_keys: Vec<(Option<f64>, String, Vec<String>)> =
            Vec::with_capacity((r_end - r_start + 1) as usize);
        let sheet = self
            .workbook
            .sheet(sheet_id)
            .map_err(|e| Box::new((anchor.clone(), map_xlsx_error(&e))))?;

        for r in r_start..=r_end {
            let mut row_inputs = Vec::with_capacity((c_end - c_start + 1) as usize);
            let mut key_num = None;
            let mut key_txt = String::new();
            for c in c_start..=c_end {
                let cell_ref = CellRef::new(r, c);
                let input_str = self
                    .workbook
                    .cell(sheet_id, cell_ref)
                    .map(|edit| edit.input)
                    .unwrap_or_default();
                if c == c_start {
                    if let Some(mc) = sheet.cell(cell_ref) {
                        match &mc.value {
                            CellValue::Number { value } => key_num = Some(*value),
                            CellValue::Text { value } => key_txt = value.to_lowercase(),
                            _ => key_txt = input_str.to_lowercase(),
                        }
                    } else {
                        key_txt = input_str.to_lowercase();
                    }
                }
                row_inputs.push(input_str);
            }
            rows_with_keys.push((key_num, key_txt, row_inputs));
        }

        rows_with_keys.sort_by(|a, b| {
            let ord = match (a.0, b.0) {
                (Some(na), Some(nb)) => na.partial_cmp(&nb).unwrap_or(std::cmp::Ordering::Equal),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => a.1.cmp(&b.1),
            };
            if ascending { ord } else { ord.reverse() }
        });

        let sorted_matrix: Vec<Vec<String>> =
            rows_with_keys.into_iter().map(|(_, _, row)| row).collect();
        self.run_xlsx_batch_step(
            anchor,
            json!({
                "op": "setCellInputs",
                "target": {
                    "sheetId": sheet_id_str,
                    "range": { "kind": "a1", "a1": range_a1 },
                },
                "inputs": sorted_matrix,
            }),
        )
    }

    pub fn step_history(&mut self, redo: bool) -> VibexResult<bool> {
        let res = if redo {
            self.workbook.redo(CalculationOptions::default())
        } else {
            self.workbook.undo(CalculationOptions::default())
        }
        .map_err(|e| map_xlsx_error(&e))?;
        if res.applied {
            self.dirty = self.workbook.can_undo();
        }
        Ok(res.applied)
    }

    pub fn render_target(
        &mut self,
        target: &OfficeRenderTarget,
        scale: f32,
    ) -> VibexResult<OfficeRenderedImage> {
        let scale = validate_render_scale(scale)?;
        let png_target = match target {
            OfficeRenderTarget::XlsxSheetUsedRange { sheet_index } => PngTarget::UsedRange {
                sheet: SheetId(*sheet_index as u32),
            },
            OfficeRenderTarget::XlsxRange {
                sheet_index,
                range_a1,
            } => {
                let range = CellRange::parse_a1(range_a1).map_err(|_| {
                    VibexError::validation(
                        office_codes::TARGET_OUT_OF_BOUNDS,
                        "Invalid XLSX A1 range for rasterization",
                    )
                })?;
                PngTarget::Range {
                    sheet: SheetId(*sheet_index as u32),
                    range,
                }
            }
            _ => {
                return Err(VibexError::validation(
                    office_codes::FORMAT_UNRECOGNIZED,
                    "Render target is not an XLSX range or sheet",
                ));
            }
        };

        let rendered = self
            .workbook
            .render_png(
                png_target,
                &RenderOptions {
                    scale,
                    ..RenderOptions::default()
                },
            )
            .map_err(|e| map_xlsx_error(&e))?;

        let substitutions = map_font_substitutions(&rendered.substitutions);
        self.last_substitutions.clone_from(&substitutions);

        let page_width_pt = (rendered.width as f32 / scale) * 72.0 / 96.0;
        let page_height_pt = (rendered.height as f32 / scale) * 72.0 / 96.0;

        Ok(OfficeRenderedImage {
            target_key: target.target_key(),
            width_px: rendered.width,
            height_px: rendered.height,
            page_width_pt,
            page_height_pt,
            png_bytes: rendered.bytes,
            interactive_boxes: Vec::new(),
            font_substitutions: substitutions,
        })
    }

    pub fn export_markdown(&self) -> VibexResult<String> {
        let exported = self
            .workbook
            .export_markdown(
                &XlsxExportOptions::default(),
                &betteroffice_xlsx::XlsxMarkdownOptions::default(),
            )
            .map_err(|e| map_xlsx_error(&e))?;
        match exported {
            Ok(md) => Ok(md.content.markdown),
            Err(_) => Err(VibexError::capability(
                office_codes::EXPORT_UNSUPPORTED,
                "Workbook could not be exported to Markdown within safety budgets",
            )),
        }
    }

    pub fn save_bytes(&self) -> VibexResult<(Vec<u8>, Vec<String>)> {
        let (bytes, warnings) = self
            .workbook
            .save_with_warnings()
            .map_err(|e| map_xlsx_error(&e))?;
        let warning_codes = warnings
            .into_iter()
            .map(|w| format!("{:?}", w.code))
            .collect();
        Ok((bytes, warning_codes))
    }
}

fn compute_used_bounds(sheet: &betteroffice_xlsx::Sheet) -> (u32, u32) {
    let mut max_row = 0u32;
    let mut max_col = 0u32;
    let mut any = false;
    for (cell_ref, _) in sheet.iter_cells() {
        any = true;
        max_row = max_row.max(cell_ref.row);
        max_col = max_col.max(cell_ref.col);
    }
    if any {
        (max_row.saturating_add(1), max_col.saturating_add(1))
    } else {
        (0, 0)
    }
}

fn compute_selection_stats(
    sheet: &betteroffice_xlsx::Sheet,
    range: CellRange,
) -> OfficeSelectionStats {
    let mut non_empty_count = 0usize;
    let mut numeric_count = 0usize;
    let mut sum = 0.0f64;
    let mut min_val: Option<f64> = None;
    let mut max_val: Option<f64> = None;

    for r in range.start.row..=range.end.row {
        for c in range.start.col..=range.end.col {
            let Some(cell) = sheet.cell(CellRef::new(r, c)) else {
                continue;
            };
            match &cell.value {
                CellValue::Empty => {}
                CellValue::Number { value } if value.is_finite() => {
                    non_empty_count += 1;
                    numeric_count += 1;
                    sum += *value;
                    min_val = Some(min_val.map_or(*value, |m| m.min(*value)));
                    max_val = Some(max_val.map_or(*value, |m| m.max(*value)));
                }
                _ => {
                    non_empty_count += 1;
                }
            }
        }
    }

    OfficeSelectionStats {
        non_empty_count,
        numeric_count,
        sum: (numeric_count > 0).then_some(sum),
        average: (numeric_count > 0).then(|| sum / numeric_count as f64),
        min: min_val,
        max: max_val,
    }
}

fn parse_number_format_mutation(pattern: &str) -> NumberFormatMutation {
    match pattern.trim() {
        "" | "auto" | "General" => NumberFormatMutation::Automatic,
        "percent" => NumberFormatMutation::Percent,
        "date" => NumberFormatMutation::Date,
        custom => NumberFormatMutation::Custom {
            pattern: custom.to_owned(),
        },
    }
}

fn format_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

fn strip_sheet_prefix(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed
        .rsplit_once('!')
        .map(|(_, coord)| coord.trim())
        .unwrap_or(trimmed)
}

fn format_range_a1(r1: u32, c1: u32, r2: u32, c2: u32) -> String {
    let start = format_a1(r1, c1);
    if r1 == r2 && c1 == c2 {
        start
    } else {
        format!("{start}:{}", format_a1(r2, c2))
    }
}

pub(crate) fn replace_substring_with_case(
    haystack: &str,
    needle: &str,
    replacement: &str,
    match_case: bool,
    replace_all: bool,
) -> Option<String> {
    if needle.is_empty() {
        return None;
    }
    if match_case {
        if !haystack.contains(needle) {
            return None;
        }
        return Some(if replace_all {
            haystack.replace(needle, replacement)
        } else {
            haystack.replacen(needle, replacement, 1)
        });
    }
    let needle_lower = needle.to_lowercase();
    let mut out = String::with_capacity(haystack.len());
    let mut cursor = 0usize;
    let mut replaced_any = false;
    while cursor <= haystack.len() {
        let rest = &haystack[cursor..];
        let mut matched_span: Option<(usize, usize)> = None;
        for (byte_off, _) in rest.char_indices() {
            let tail = &rest[byte_off..];
            let mut prefix_bytes = 0usize;
            let mut matched = true;
            let mut tail_chars = tail.chars();
            for n_ch in needle_lower.chars() {
                let Some(t_ch) = tail_chars.next() else {
                    matched = false;
                    break;
                };
                prefix_bytes += t_ch.len_utf8();
                let mut lowered = t_ch.to_lowercase();
                if lowered.next() != Some(n_ch) || lowered.next().is_some() {
                    matched = false;
                    break;
                }
            }
            if matched {
                matched_span = Some((byte_off, prefix_bytes));
                break;
            }
        }
        let Some((rel_start, match_len)) = matched_span else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..rel_start]);
        out.push_str(replacement);
        replaced_any = true;
        cursor += rel_start + match_len;
        if !replace_all {
            out.push_str(&haystack[cursor..]);
            break;
        }
    }
    replaced_any.then_some(out)
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + i64::from(m <= 2)) as i32;
    (year, m, d)
}

fn days_from_civil(year: i32, month: u32, day: u32) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let is_leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap => 29,
        2 => 28,
        _ => return None,
    };
    if day > max_day {
        return None;
    }
    let y = i64::from(year) - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u32;
    let m = month;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + i64::from(doe) - 719_468)
}

fn parse_iso_date_days(raw: &str) -> Option<(i64, char)> {
    let s = raw.trim();
    let sep = if s.contains('-') {
        '-'
    } else if s.contains('/') {
        '/'
    } else {
        return None;
    };
    let mut parts = s.split(sep);
    let y_s = parts.next()?;
    let m_s = parts.next()?;
    let d_s = parts.next()?;
    if parts.next().is_some() || y_s.len() != 4 || m_s.len() > 2 || d_s.len() > 2 {
        return None;
    }
    let y = y_s.parse::<i32>().ok()?;
    let m = m_s.parse::<u32>().ok()?;
    let d = d_s.parse::<u32>().ok()?;
    days_from_civil(y, m, d).map(|days| (days, sep))
}

fn split_affix_integer(raw: &str) -> Option<(&str, i64, usize, &str)> {
    let s = raw.trim();
    if s.is_empty() || s.parse::<f64>().is_ok() {
        return None;
    }
    let bytes = s.as_bytes();
    let mut last_digit_end = None;
    let mut last_digit_start = None;
    let mut i = bytes.len();
    while i > 0 {
        i -= 1;
        if bytes[i].is_ascii_digit() {
            last_digit_end = Some(i + 1);
            let mut j = i;
            while j > 0 && bytes[j - 1].is_ascii_digit() {
                j -= 1;
            }
            last_digit_start = Some(j);
            break;
        }
    }
    let (start, end) = (last_digit_start?, last_digit_end?);
    let prefix = &s[..start];
    let digits = &s[start..end];
    let suffix = &s[end..];
    if prefix.is_empty() && suffix.is_empty() {
        return None;
    }
    let val = digits.parse::<i64>().ok()?;
    let pad_width = if digits.starts_with('0') && digits.len() > 1 {
        digits.len()
    } else {
        0
    };
    Some((prefix, val, pad_width, suffix))
}

const CYCLIC_LISTS: &[&[&str]] = &[
    &["周一", "周二", "周三", "周四", "周五", "周六", "周日"],
    &[
        "星期一",
        "星期二",
        "星期三",
        "星期四",
        "星期五",
        "星期六",
        "星期日",
    ],
    &[
        "一月",
        "二月",
        "三月",
        "四月",
        "五月",
        "六月",
        "七月",
        "八月",
        "九月",
        "十月",
        "十一月",
        "十二月",
    ],
    &["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"],
    &[
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ],
    &[
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ],
    &[
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ],
];

fn compute_smart_series_tail(seed: &[String], count: usize) -> Option<Vec<String>> {
    if seed.is_empty() || count == 0 || seed.iter().any(|s| s.trim().is_empty()) {
        return None;
    }

    // 1. ISO date series (`YYYY-MM-DD` / `YYYY/MM/DD`), single-cell (+1 day) or multi-cell step.
    let parsed_dates: Option<Vec<(i64, char)>> =
        seed.iter().map(|s| parse_iso_date_days(s)).collect();
    if let Some(dates) = parsed_dates {
        let sep = dates[0].1;
        let step = if dates.len() == 1 {
            1_i64
        } else {
            let d = dates[1].0 - dates[0].0;
            if d == 0 || !dates.windows(2).all(|w| w[1].0 - w[0].0 == d) {
                return None;
            }
            d
        };
        let last = dates.last()?.0;
        let mut out = Vec::with_capacity(count);
        for k in 1..=count {
            let (y, m, d) = civil_from_days(last + step * (k as i64));
            out.push(format!("{y:04}{sep}{m:02}{sep}{d:02}"));
        }
        return Some(out);
    }

    // 2. Weekday & month cyclic lists (Chinese & English).
    for cycle in CYCLIC_LISTS {
        let indices: Option<Vec<usize>> = seed
            .iter()
            .map(|s| {
                let t = s.trim();
                cycle.iter().position(|entry| entry.eq_ignore_ascii_case(t))
            })
            .collect();
        if let Some(idxs) = indices {
            let n = cycle.len() as isize;
            let step = if idxs.len() == 1 {
                1_isize
            } else {
                let diff = (idxs[1] as isize - idxs[0] as isize).rem_euclid(n);
                if diff == 0
                    || !idxs
                        .windows(2)
                        .all(|w| (w[1] as isize - w[0] as isize).rem_euclid(n) == diff)
                {
                    continue;
                }
                diff
            };
            let last = *idxs.last()? as isize;
            let mut out = Vec::with_capacity(count);
            for k in 1..=count {
                let next_idx = (last + step * (k as isize)).rem_euclid(n) as usize;
                out.push(cycle[next_idx].to_owned());
            }
            return Some(out);
        }
    }

    // 3. Multi-cell pure numeric arithmetic progression (`[1, 2] -> 3, 4, 5`; `[10, 20] -> 30, 40`).
    if seed.len() >= 2 {
        let nums: Option<Vec<f64>> = seed
            .iter()
            .map(|s| s.trim().parse::<f64>().ok().filter(|v| v.is_finite()))
            .collect();
        if let Some(vals) = nums {
            let step = vals[1] - vals[0];
            if step.abs() > 1e-12
                && vals
                    .windows(2)
                    .all(|w| ((w[1] - w[0]) - step).abs() <= 1e-9)
            {
                let last = *vals.last()?;
                let mut out = Vec::with_capacity(count);
                for k in 1..=count {
                    let raw_v = last + step * (k as f64);
                    let clean_v = (raw_v * 1_000_000_000.0).round() / 1_000_000_000.0;
                    out.push(format_number(clean_v));
                }
                return Some(out);
            }
        }
    }

    // 4. Prefixed/suffixed numbered text label (`Q1`, `Item 01`, `第1周`, `Task 2, Task 4`).
    let affixes: Option<Vec<(&str, i64, usize, &str)>> =
        seed.iter().map(|s| split_affix_integer(s)).collect();
    if let Some(items) = affixes {
        let (prefix, _, pad_w, suffix) = items[0];
        if items
            .iter()
            .all(|&(p, _, _, sx)| p == prefix && sx == suffix)
        {
            let step = if items.len() == 1 {
                1_i64
            } else {
                let d = items[1].1 - items[0].1;
                if d == 0 || !items.windows(2).all(|w| w[1].1 - w[0].1 == d) {
                    return None;
                }
                d
            };
            let last_n = items.last()?.1;
            let mut out = Vec::with_capacity(count);
            for k in 1..=count {
                let next_n = (last_n + step * (k as i64)).max(0);
                if pad_w > 0 {
                    out.push(format!("{prefix}{next_n:0pad_w$}{suffix}"));
                } else {
                    out.push(format!("{prefix}{next_n}{suffix}"));
                }
            }
            return Some(out);
        }
    }

    None
}

fn format_col_letters(mut col: u32) -> String {
    let mut chars = Vec::new();
    loop {
        let rem = (col % 26) as u8;
        chars.push((b'A' + rem) as char);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    chars.into_iter().rev().collect()
}

fn is_east_asian_wide_char(ch: char) -> bool {
    let u = ch as u32;
    matches!(
        u,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3040..=0x33BF
            | 0x3400..=0x4DBF
            | 0x4E00..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF01..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x3FFFD
    )
}

fn estimate_display_text_width_pt(text: &str, font_pt: f32, bold: bool) -> f32 {
    let scale = (font_pt / 12.0).max(0.85) * if bold { 1.08 } else { 1.0 };
    let mut widest_line = 0.0_f32;
    for line in text.lines() {
        let mut w = 0.0_f32;
        for ch in line.chars() {
            let base_adv = if is_east_asian_wide_char(ch) {
                12.6
            } else if matches!(
                ch,
                ' ' | '.'
                    | ','
                    | ':'
                    | ';'
                    | '!'
                    | '|'
                    | '\''
                    | 'i'
                    | 'l'
                    | 'I'
                    | 'j'
                    | 't'
                    | 'f'
                    | 'r'
                    | '-'
                    | '/'
                    | '('
                    | ')'
                    | '['
                    | ']'
            ) {
                4.8
            } else if matches!(ch, 'W' | 'M' | '@' | '%' | '&' | '—' | '…') {
                10.0
            } else if ch.is_ascii_uppercase() {
                8.2
            } else {
                7.3
            };
            w += base_adv;
        }
        if w > widest_line {
            widest_line = w;
        }
    }
    (widest_line * scale).ceil()
}

fn sheet_normal_digit_width_px(styles: &betteroffice_xlsx::Stylesheet) -> f64 {
    const CALIBRI_DIGIT_EM: f64 = 1038.0 / 2048.0;
    let font = styles.font_for(0).or_else(|| styles.fonts.first());
    let size_pt = font
        .and_then(|f| f.size_pt)
        .filter(|pt| pt.is_finite() && *pt > 0.0)
        .unwrap_or(11.0);
    let em = match font
        .and_then(|f| f.name.as_deref())
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("arial" | "helvetica" | "liberation sans" | "arimo") => 0.5562,
        Some("times new roman" | "liberation serif" | "tinos") => 0.5,
        Some("courier new" | "liberation mono" | "cousine") => 0.6001,
        Some("cambria" | "caladea") => 0.554,
        Some("aptos") => 0.534,
        Some("verdana") => 0.6362,
        Some("tahoma") => 0.5464,
        Some("trebuchet ms") => 0.524,
        Some("century gothic") => 0.554,
        Some("arial narrow") => 0.456,
        Some("consolas") => 0.5498,
        _ => CALIBRI_DIGIT_EM,
    };
    (em * size_pt * (96.0 / 72.0)).round().max(1.0)
}

fn pt_to_excel_col_width(width_pt: f32, styles: &betteroffice_xlsx::Stylesheet) -> f64 {
    let clamped_pt = width_pt.clamp(24.0, 900.0);
    let target_px = (f64::from(clamped_pt) * 96.0 / 72.0).round().max(1.0);
    let digit = sheet_normal_digit_width_px(styles);
    (target_px / digit * 256.0).trunc() / 256.0
}
