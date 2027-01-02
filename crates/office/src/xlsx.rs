use std::collections::{HashMap, HashSet};

use betteroffice_xlsx::{
    CalculationOptions, CellPosition, CellRange, CellRef, CellState, CellValue,
    DefinedNamesRequest, DifferentialFormat, EditRequest as XlsxBatchEditRequest, GridGeometry,
    Hyperlink, NumberFormatKind, NumberFormatMutation, Op, OpenOptions, PngTarget, RangeAddress,
    RangeTarget, ReadRequest, RenderOptions, RunUnderline, SheetId, Workbook, XlsxExportOptions,
    translate_formula,
};
use serde_json::json;
use vibex_core::{
    OFFICE_MAX_EDIT_BATCH_STEPS, OFFICE_MAX_SHEET_VIEWPORT_CELLS, OfficeCellValueKind,
    OfficeColumnFilterSummary, OfficeColumnFilterValue, OfficeEditOperation, OfficeEditOutcome,
    OfficeEditRefusal, OfficeEditRequest, OfficeFontSubstitution, OfficeOutlineNode,
    OfficeOutlineNodeKind, OfficeOutlinePage, OfficeRenderTarget, OfficeRenderedImage,
    OfficeSearchHit, OfficeSearchPage, OfficeSelectionStats, OfficeSheetChartMeta,
    OfficeSheetViewport, OfficeViewportCell, OfficeXlsxSheetSummary, OfficeXlsxSortKey,
    OfficeXlsxSummary, VibexError, VibexResult, office_codes,
};

use crate::error::map_xlsx_error;
use crate::fonts::map_font_substitutions;
use crate::limits::validate_render_scale;
use crate::ods_fallback::format_a1;
use crate::xlsx_ooxml::{
    ChartDataSnapshot, ChartSeriesData, DataValidationSource, SheetOoxmlAnnotations,
    insert_sheet_chart, parse_workbook_annotations, patch_sheet_cell_comment,
    patch_sheet_data_validation, patch_sheet_tab_color,
};

const MAX_XLSX_DUPLICATE_OPERATIONS: usize = 100_000;
const MAX_XLSX_PACKAGE_UNDO_DEPTH: usize = 24;

pub struct XlsxEngineSession {
    workbook: Workbook,
    open_options: OpenOptions,
    dirty: bool,
    last_substitutions: Vec<OfficeFontSubstitution>,
    active_column_filters: HashMap<(usize, u32), HashSet<String>>,
    annotations: HashMap<usize, SheetOoxmlAnnotations>,
    package_undo_stack: Vec<Vec<u8>>,
    package_redo_stack: Vec<Vec<u8>>,
}

impl XlsxEngineSession {
    pub fn open(bytes: &[u8], options: &OpenOptions) -> VibexResult<Self> {
        let mut workbook =
            Workbook::open_with_options(bytes, options).map_err(|e| map_xlsx_error(&e))?;
        let _ = workbook.recalculate_all(CalculationOptions::default());
        let annotations = parse_workbook_annotations(bytes);
        Ok(Self {
            workbook,
            open_options: options.clone(),
            dirty: false,
            last_substitutions: Vec::new(),
            active_column_filters: HashMap::new(),
            annotations,
            package_undo_stack: Vec::new(),
            package_redo_stack: Vec::new(),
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
        self.workbook.can_undo() || !self.package_undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        self.workbook.can_redo() || !self.package_redo_stack.is_empty()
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
                tab_color: self.annotations.get(&idx).and_then(|a| a.tab_color.clone()),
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
            docx_notes: Vec::new(),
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

        let mut hidden_rows: Vec<u32> = sheet
            .row_heights
            .iter()
            .filter_map(|(&r, &h)| (h == 0.0).then_some(r))
            .collect();
        hidden_rows.sort_unstable();
        let mut hidden_cols: Vec<u32> = sheet
            .col_widths
            .iter()
            .filter_map(|(&c, &w)| (w == 0.0).then_some(c))
            .collect();
        hidden_cols.sort_unstable();
        let auto_filter_range = sheet.auto_filter.as_ref().map(|af| af.range.to_a1());

        let mut cells = Vec::new();
        if row_count > 0 && col_count > 0 {
            let end_col = col_start.saturating_add(col_count - 1);
            let row_bands: Vec<(u32, u32)> = if hidden_rows.is_empty() {
                let end_row = row_start.saturating_add(row_count - 1);
                let pinned_prefix_end = if info.frozen_rows > 0 && row_start > 0 {
                    Some(info.frozen_rows.min(row_start).min(20) - 1)
                } else {
                    None
                };
                let mut bands = Vec::with_capacity(2);
                if let Some(p_end) = pinned_prefix_end {
                    bands.push((0_u32, p_end));
                }
                bands.push((row_start, end_row));
                bands
            } else {
                let hidden_set: HashSet<u32> = hidden_rows.iter().copied().collect();
                let mut visible_rows = Vec::with_capacity(row_count as usize + 20);
                if info.frozen_rows > 0 && row_start > 0 {
                    for r in 0..info.frozen_rows.min(row_start).min(20) {
                        if !hidden_set.contains(&r) {
                            visible_rows.push(r);
                        }
                    }
                }
                let max_hidden_end = hidden_rows
                    .last()
                    .copied()
                    .map_or(0, |h| h.saturating_add(1));
                let max_scan = total_rows
                    .max(row_start.saturating_add(row_count))
                    .max(max_hidden_end);
                let mut r = row_start;
                let mut collected = 0_u32;
                while collected < row_count && r < max_scan.saturating_add(row_count) {
                    if !hidden_set.contains(&r) {
                        visible_rows.push(r);
                        collected += 1;
                    }
                    r = r.saturating_add(1);
                    if r >= betteroffice_xlsx::MAX_ROWS {
                        break;
                    }
                }
                coalesce_sorted_row_bands(&visible_rows)
            };
            let cf_overrides = if sheet.conditional_formats.is_empty() {
                HashMap::new()
            } else {
                evaluate_viewport_conditional_formats(
                    &self.workbook,
                    sheet_id,
                    sheet,
                    &row_bands,
                    col_start,
                    end_col,
                )
            };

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

                let sheet_ann = self.annotations.get(&sheet_index);
                for r in band_r1..=band_r2 {
                    for c in col_start..=end_col {
                        let cell_ref = CellRef::new(r, c);
                        let model_cell = sheet.cell(cell_ref);
                        let shown = self.workbook.cell(sheet_id, cell_ref).ok();
                        let comment_entry = sheet_ann.and_then(|a| a.comments.get(&(r, c)));
                        let validation_options = sheet_ann.and_then(|a| {
                            resolve_cell_validation_options(&self.workbook, sheet_id, a, r, c)
                        });
                        let formatted_text = formatted_grid
                            .as_ref()
                            .and_then(|rows| rows.get((r - band_r1) as usize))
                            .and_then(|cols| cols.get((c - col_start) as usize))
                            .map(|cr| cr.display_text.as_str())
                            .filter(|s| !s.is_empty());

                        let (value_kind, display_value) = match model_cell.map(|mc| &mc.value) {
                            None | Some(CellValue::Empty) => {
                                if shown.as_ref().is_none_or(|s| s.input.is_empty())
                                    && comment_entry.is_none()
                                    && validation_options.is_none()
                                {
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
                        let mut bold = fmt.as_ref().and_then(|f| f.bold).unwrap_or(false);
                        let mut italic = fmt.as_ref().and_then(|f| f.italic).unwrap_or(false);
                        let mut text_color = fmt.as_ref().and_then(|f| f.text_color.clone());
                        let mut fill_color = fmt.as_ref().and_then(|f| f.fill_color.clone());
                        if let Some(cf) = cf_overrides.get(&(r, c)) {
                            if let Some(b) = cf.bold {
                                bold = b;
                            }
                            if let Some(it) = cf.italic {
                                italic = it;
                            }
                            if let Some(fc) = &cf.font_color {
                                text_color = Some(fc.clone());
                            }
                            if let Some(bg) = &cf.fill {
                                fill_color = Some(bg.clone());
                            }
                        }
                        let horizontal_align = fmt
                            .as_ref()
                            .and_then(|f| f.horizontal_alignment)
                            .map(|align| format!("{align:?}").to_ascii_lowercase());
                        let vertical_align = fmt
                            .as_ref()
                            .and_then(|f| f.vertical_alignment)
                            .map(|align| format!("{align:?}").to_ascii_lowercase());
                        let wrap_text = fmt
                            .as_ref()
                            .and_then(|f| f.text_wrapping)
                            .is_some_and(|w| matches!(w, betteroffice_xlsx::TextWrapping::Wrap));
                        let has_border = fmt
                            .as_ref()
                            .and_then(|f| f.border_preset)
                            .is_some_and(|b| !matches!(b, betteroffice_xlsx::BorderPreset::None));
                        let strikethrough =
                            fmt.as_ref().and_then(|f| f.strikethrough).unwrap_or(false);
                        let font_size_pt = fmt
                            .as_ref()
                            .and_then(|f| f.font_size)
                            .filter(|&sz| sz.is_finite() && sz >= 6.0)
                            .map(|sz| sz.round().clamp(6.0, 96.0) as u16);
                        let underline =
                            model_cell.and_then(|mc| mc.style).is_some_and(|style_idx| {
                                !matches!(
                                    self.workbook
                                        .model()
                                        .styles
                                        .cell_format(Some(style_idx))
                                        .font
                                        .underline,
                                    RunUnderline::None
                                )
                            });
                        let hyperlink = sheet
                            .hyperlinks
                            .iter()
                            .find_map(|hl| {
                                let in_range = r >= hl.range.start.row.min(hl.range.end.row)
                                    && r <= hl.range.start.row.max(hl.range.end.row)
                                    && c >= hl.range.start.col.min(hl.range.end.col)
                                    && c <= hl.range.start.col.max(hl.range.end.col);
                                in_range.then(|| {
                                    hl.external_target.clone().or_else(|| hl.location.clone())
                                })
                            })
                            .flatten();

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
                            underline,
                            strikethrough,
                            font_size_pt,
                            vertical_align,
                            hyperlink,
                            comment: comment_entry.map(|(_, body)| body.clone()),
                            comment_author: comment_entry.and_then(|(auth, _)| auth.clone()),
                            validation_options,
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

        let filter_col = selection_range_a1
            .map(strip_sheet_prefix)
            .and_then(|raw| CellRange::parse_a1(raw).ok())
            .map(|r| r.start.col.min(r.end.col))
            .unwrap_or(0);
        let active_column_filter =
            build_column_filter_summary(&self.workbook, sheet_index, sheet_id, sheet, filter_col);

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
            hidden_rows,
            hidden_cols,
            auto_filter_range,
            active_column_filter,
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
        let has_pkg_patch = request.operations.iter().any(|op| {
            matches!(
                op,
                OfficeEditOperation::XlsxSetCellComment { .. }
                    | OfficeEditOperation::XlsxSetDataValidation { .. }
                    | OfficeEditOperation::XlsxSetSheetTabColor { .. }
                    | OfficeEditOperation::XlsxInsertChart { .. }
            )
        });
        let sheet_topology_op = request.operations.iter().any(|op| {
            matches!(
                op,
                OfficeEditOperation::XlsxAddSheet { .. }
                    | OfficeEditOperation::XlsxDeleteSheet { .. }
                    | OfficeEditOperation::XlsxMoveSheet { .. }
                    | OfficeEditOperation::XlsxDuplicateSheet { .. }
            )
        });
        let pre_batch_pkg_bytes = if has_pkg_patch {
            self.workbook.save().ok()
        } else {
            None
        };
        let pre_batch_undo_len = self.package_undo_stack.len();
        let mut did_pkg_patch = false;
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
                OfficeEditOperation::XlsxSetRangeValues {
                    sheet_index,
                    range_a1,
                    values,
                } => {
                    let clean_range = strip_sheet_prefix(range_a1);
                    let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
                    let cell_total: usize = values.iter().map(Vec::len).sum();
                    if cell_total == 0 || cell_total > 10_000 {
                        Err(Box::new((
                            anchor,
                            VibexError::validation(
                                office_codes::VIEWPORT_EXCEEDS_BUDGET,
                                "Range value paste exceeds the 10,000-cell interactive budget",
                            ),
                        )))
                    } else {
                        let typed_values: Vec<Vec<CellValue>> = values
                            .iter()
                            .map(|row| row.iter().map(|s| parse_literal_cell_value(s)).collect())
                            .collect();
                        match self.resolve_sheet_batch_id(*sheet_index, &anchor) {
                            Ok(sheet_id_str) => self.run_xlsx_batch_step(
                                anchor,
                                json!({
                                    "op": "setCellValues",
                                    "target": {
                                        "sheetId": sheet_id_str,
                                        "range": { "kind": "a1", "a1": clean_range },
                                    },
                                    "values": typed_values,
                                }),
                            ),
                            Err(e) => Err(e),
                        }
                    }
                }
                OfficeEditOperation::XlsxApplyFormat {
                    sheet_index,
                    source_range_a1,
                    target_range_a1,
                } => {
                    let clean_src = strip_sheet_prefix(source_range_a1);
                    let clean_dst = strip_sheet_prefix(target_range_a1);
                    let anchor = format!("sheet-{}:{clean_dst}", sheet_index + 1);
                    match self.resolve_sheet_batch_id(*sheet_index, &anchor) {
                        Ok(sheet_id_str) => self.run_xlsx_batch_step(
                            anchor,
                            json!({
                                "op": "applyFormat",
                                "source": {
                                    "sheetId": sheet_id_str,
                                    "range": { "kind": "a1", "a1": clean_src },
                                },
                                "target": {
                                    "sheetId": sheet_id_str,
                                    "range": { "kind": "a1", "a1": clean_dst },
                                },
                            }),
                        ),
                        Err(e) => Err(e),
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
                    self.active_column_filters.clear();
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
                OfficeEditOperation::XlsxMoveSheet {
                    from_index,
                    to_index,
                } => {
                    self.active_column_filters.clear();
                    let anchor = format!("sheet-{}", from_index + 1);
                    let count = self.workbook.sheet_count();
                    if *from_index >= count || *to_index >= count {
                        Err(Box::new((
                            anchor,
                            VibexError::validation(
                                office_codes::TARGET_OUT_OF_BOUNDS,
                                "Worksheet move index is out of bounds",
                            ),
                        )))
                    } else if from_index == to_index {
                        Ok((0, 0))
                    } else {
                        match self.resolve_sheet_batch_id(*from_index, &anchor) {
                            Ok(sheet_id_str) => self.run_xlsx_batch_step(
                                anchor,
                                json!({
                                    "op": "moveSheet",
                                    "sheetId": sheet_id_str,
                                    "index": *to_index as u64,
                                }),
                            ),
                            Err(e) => Err(e),
                        }
                    }
                }
                OfficeEditOperation::XlsxDuplicateSheet {
                    sheet_index,
                    new_name,
                } => {
                    self.active_column_filters.clear();
                    self.duplicate_xlsx_sheet(*sheet_index, new_name.as_deref())
                }
                OfficeEditOperation::XlsxAddConditionalFormat {
                    sheet_index,
                    range_a1,
                    rule_type,
                    operator,
                    formulas,
                    fill_color,
                    text_color,
                    bold,
                    italic,
                } => self.add_xlsx_conditional_format(
                    *sheet_index,
                    range_a1,
                    rule_type,
                    operator.as_deref(),
                    formulas,
                    DifferentialFormat {
                        font_color: text_color.as_deref().and_then(normalize_cf_hex_color),
                        bold: *bold,
                        italic: *italic,
                        fill: fill_color.as_deref().and_then(normalize_cf_hex_color),
                    },
                ),
                OfficeEditOperation::XlsxClearConditionalFormats {
                    sheet_index,
                    range_a1,
                } => self.clear_xlsx_conditional_formats(*sheet_index, range_a1.as_deref()),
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
                    underline,
                    strikethrough,
                    font_size_pt,
                    text_color,
                    fill_color,
                    border_preset,
                    horizontal_align,
                    vertical_align,
                    wrap_text,
                    clear_formatting,
                } => {
                    let clean_range = strip_sheet_prefix(range_a1);
                    let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
                    match self.resolve_sheet_batch_id(*sheet_index, &anchor) {
                        Ok(sheet_id_str) => {
                            let mut patch = serde_json::Map::new();
                            let mut clear = Vec::<&str>::new();
                            if *clear_formatting {
                                clear.extend([
                                    "bold",
                                    "italic",
                                    "underline",
                                    "strikethrough",
                                    "fontFamily",
                                    "fontSize",
                                    "textColor",
                                    "fillColor",
                                    "borders",
                                    "horizontalAlignment",
                                    "verticalAlignment",
                                    "textWrapping",
                                ]);
                            } else {
                                if let Some(b) = bold {
                                    patch.insert("bold".to_owned(), json!(b));
                                }
                                if let Some(it) = italic {
                                    patch.insert("italic".to_owned(), json!(it));
                                }
                                if let Some(u) = underline {
                                    patch.insert("underline".to_owned(), json!(u));
                                }
                                if let Some(st) = strikethrough {
                                    patch.insert("strikethrough".to_owned(), json!(st));
                                }
                                if let Some(fs) = font_size_pt {
                                    patch.insert(
                                        "fontSize".to_owned(),
                                        json!(f64::from((*fs).clamp(6, 96))),
                                    );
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
                                    let (preset, style) = match bp.trim() {
                                        "double_bottom" => ("bottom", "double"),
                                        "dashed_all" => ("all", "dashed"),
                                        "dotted_all" => ("all", "dotted"),
                                        other => (other, "solid"),
                                    };
                                    patch.insert(
                                        "border".to_owned(),
                                        json!({
                                            "preset": preset,
                                            "style": style,
                                        }),
                                    );
                                }
                                if let Some(ha) = horizontal_align {
                                    patch.insert("horizontalAlignment".to_owned(), json!(ha));
                                }
                                if let Some(va) = vertical_align {
                                    patch.insert("verticalAlignment".to_owned(), json!(va));
                                }
                                if let Some(wrap) = wrap_text {
                                    patch.insert(
                                        "textWrapping".to_owned(),
                                        json!(if *wrap { "wrap" } else { "overflow" }),
                                    );
                                }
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
                    if !*enabled {
                        self.active_column_filters
                            .retain(|&(s_idx, _), _| s_idx != *sheet_index);
                    }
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
                OfficeEditOperation::XlsxSetRowHeight {
                    sheet_index,
                    range_a1,
                    height_pt,
                } => self.set_xlsx_row_height(*sheet_index, range_a1, *height_pt),
                OfficeEditOperation::XlsxAutoFitRows {
                    sheet_index,
                    range_a1,
                } => self.autofit_xlsx_rows(*sheet_index, range_a1),
                OfficeEditOperation::XlsxSetHyperlink {
                    sheet_index,
                    cell_a1,
                    url,
                    display_text,
                } => self.set_xlsx_hyperlink(
                    *sheet_index,
                    cell_a1,
                    url.as_deref(),
                    display_text.as_deref(),
                ),
                OfficeEditOperation::XlsxRemoveDuplicates {
                    sheet_index,
                    range_a1,
                    has_header,
                } => self.remove_xlsx_duplicates(*sheet_index, range_a1, *has_header),
                OfficeEditOperation::XlsxSetRowsHidden {
                    sheet_index,
                    range_a1,
                    hidden,
                } => self.set_xlsx_rows_hidden(*sheet_index, range_a1.as_deref(), *hidden),
                OfficeEditOperation::XlsxSetColumnsHidden {
                    sheet_index,
                    range_a1,
                    hidden,
                } => self.set_xlsx_columns_hidden(*sheet_index, range_a1.as_deref(), *hidden),
                OfficeEditOperation::XlsxFilterColumnValues {
                    sheet_index,
                    col,
                    range_a1,
                    allowed_values,
                } => self.filter_xlsx_column_values(
                    *sheet_index,
                    *col,
                    range_a1.as_deref(),
                    allowed_values.as_deref(),
                ),
                OfficeEditOperation::XlsxSortRange {
                    sheet_index,
                    range_a1,
                    ascending,
                } => {
                    let clean_range = strip_sheet_prefix(range_a1);
                    let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
                    self.sort_xlsx_range(*sheet_index, clean_range, *ascending, anchor)
                }
                OfficeEditOperation::XlsxSortRangeMulti {
                    sheet_index,
                    range_a1,
                    has_header,
                    keys,
                } => {
                    let clean_range = strip_sheet_prefix(range_a1);
                    let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
                    self.sort_xlsx_range_multi(*sheet_index, clean_range, *has_header, keys, anchor)
                }
                OfficeEditOperation::XlsxSplitTextToColumns {
                    sheet_index,
                    range_a1,
                    delimiter,
                    merge_consecutive,
                    trim_whitespace,
                } => self.split_xlsx_text_to_columns(
                    *sheet_index,
                    range_a1,
                    delimiter,
                    *merge_consecutive,
                    *trim_whitespace,
                ),
                OfficeEditOperation::XlsxSetCellComment {
                    sheet_index,
                    cell_a1,
                    text,
                    author,
                } => {
                    did_pkg_patch = true;
                    let clean_cell = strip_sheet_prefix(cell_a1)
                        .split(':')
                        .next()
                        .unwrap_or("A1")
                        .to_owned();
                    let anchor = format!("sheet-{}:{clean_cell}", sheet_index + 1);
                    self.apply_ooxml_package_patch(anchor, |bytes| {
                        patch_sheet_cell_comment(
                            bytes,
                            *sheet_index,
                            &clean_cell,
                            text.as_deref(),
                            author.as_deref(),
                        )
                    })
                }
                OfficeEditOperation::XlsxSetDataValidation {
                    sheet_index,
                    range_a1,
                    options,
                    allow_blank,
                } => {
                    did_pkg_patch = true;
                    let clean_range = strip_sheet_prefix(range_a1).to_owned();
                    let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
                    self.apply_ooxml_package_patch(anchor, |bytes| {
                        patch_sheet_data_validation(
                            bytes,
                            *sheet_index,
                            &clean_range,
                            options.as_deref(),
                            *allow_blank,
                        )
                    })
                }
                OfficeEditOperation::XlsxSetSheetTabColor { sheet_index, color } => {
                    did_pkg_patch = true;
                    let anchor = format!("sheet-{}", sheet_index + 1);
                    self.apply_ooxml_package_patch(anchor, |bytes| {
                        patch_sheet_tab_color(bytes, *sheet_index, color.as_deref())
                    })
                }
                OfficeEditOperation::XlsxInsertChart {
                    sheet_index,
                    data_range_a1,
                    chart_kind,
                    title,
                    anchor_cell_a1,
                } => {
                    did_pkg_patch = true;
                    self.insert_xlsx_chart(
                        *sheet_index,
                        data_range_a1,
                        chart_kind,
                        title.as_deref(),
                        anchor_cell_a1.as_deref(),
                    )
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
                    if did_pkg_patch {
                        self.package_undo_stack.truncate(pre_batch_undo_len);
                        if let Some(ref orig_bytes) = pre_batch_pkg_bytes
                            && let Ok(mut restored) =
                                Workbook::open_with_options(orig_bytes, &self.open_options)
                        {
                            let _ = restored.recalculate_all(CalculationOptions::default());
                            self.annotations = parse_workbook_annotations(orig_bytes);
                            self.workbook = restored;
                        }
                    } else {
                        let _ = self.workbook.replace_state(&checkpoint);
                    }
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

        if sheet_topology_op
            && !did_pkg_patch
            && let Ok(saved_now) = self.workbook.save()
        {
            self.annotations = parse_workbook_annotations(&saved_now);
        }
        self.package_redo_stack.clear();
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

    fn duplicate_xlsx_sheet(
        &mut self,
        sheet_index: usize,
        new_name: Option<&str>,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        let anchor = format!("sheet-{}", sheet_index + 1);
        let sheet_count = self.workbook.sheet_count();
        if sheet_index >= sheet_count {
            return Err(Box::new((
                anchor,
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Source worksheet index is out of bounds",
                ),
            )));
        }
        let source_id = SheetId(sheet_index as u32);
        let source = &self.workbook.model().sheets[sheet_index];
        let conditional_operation_count = source
            .conditional_formats
            .iter()
            .map(|group| {
                group
                    .sqref
                    .split_whitespace()
                    .count()
                    .saturating_mul(group.rules.len())
            })
            .fold(0_usize, usize::saturating_add);
        let copy_operation_count = source
            .iter_cells()
            .count()
            .saturating_add(source.col_widths.len())
            .saturating_add(source.hidden_col_widths.len().saturating_mul(2))
            .saturating_add(source.row_heights.len())
            .saturating_add(source.hidden_row_heights.len().saturating_mul(2))
            .saturating_add(source.merges.len())
            .saturating_add(source.hyperlinks.len())
            .saturating_add(conditional_operation_count)
            .saturating_add(1);
        if copy_operation_count > MAX_XLSX_DUPLICATE_OPERATIONS {
            return Err(Box::new((
                anchor,
                VibexError::capability(
                    office_codes::EDIT_REFUSED,
                    "This sheet exceeds the safe single-transaction copy limit",
                ),
            )));
        }
        let has_unsupported_parts = source.array_formulas().next().is_some()
            || !source.charts.is_empty()
            || !source.col_styles.is_empty()
            || !source.row_styles.is_empty()
            || source
                .iter_cells()
                .any(|(cell, _)| self.workbook.cell_text_runs(source_id, cell).is_some())
            || !self.workbook.sheet_pictures(source_id).is_empty()
            || self
                .workbook
                .model()
                .tables
                .iter()
                .any(|table| table.sheet == source_id)
            || self
                .workbook
                .model()
                .defined_names
                .iter()
                .any(|name| name.local_sheet == Some(source_id))
            || source.auto_filter.as_ref().is_some_and(|filter| {
                filter.source_count > 1
                    || !filter.filter_columns.is_empty()
                    || filter.has_sort_state
            })
            || source
                .conditional_formats
                .iter()
                .flat_map(|group| &group.rules)
                .any(|rule| {
                    !matches!(rule.rule_type.as_str(), "cellIs" | "expression")
                        || rule.formulas.is_empty()
                        || rule.raw_xml.as_deref().is_some_and(|xml| {
                            [
                                " stopIfTrue=",
                                " text=",
                                " timePeriod=",
                                " rank=",
                                " aboveAverage=",
                                " equalAverage=",
                                " stdDev=",
                                " bottom=",
                                " percent=",
                                " pivot=",
                            ]
                            .iter()
                            .any(|attribute| xml.contains(attribute))
                        })
                });
        if has_unsupported_parts {
            return Err(Box::new((
                anchor,
                VibexError::capability(
                    office_codes::EDIT_REFUSED,
                    "This sheet contains rich text, charts, pictures, tables, local names, array formulas, advanced filters, row/column styles, or conditional rules that cannot be copied losslessly",
                ),
            )));
        }
        let existing_names: Vec<String> = self
            .workbook
            .model()
            .sheets
            .iter()
            .map(|s| s.name.clone())
            .collect();
        let src_sheet = self.workbook.model().sheets[sheet_index].clone();
        let target_name = make_unique_excel_sheet_name(&src_sheet.name, new_name, &existing_names);
        let dst_index = sheet_index + 1;
        let dst_sheet = SheetId(dst_index as u32);

        let mut ops = Vec::with_capacity(src_sheet.iter_cells().count() + 16);
        ops.push(Op::AddSheet {
            index: dst_index,
            name: target_name,
        });
        for (at, cell) in src_sheet.iter_cells() {
            ops.push(Op::SetCell {
                sheet: dst_sheet,
                at,
                cell: CellState::from(cell),
            });
        }
        for (&col, &w) in &src_sheet.col_widths {
            ops.push(Op::SetColWidth {
                sheet: dst_sheet,
                col,
                width: Some(w),
            });
        }
        for (&col, &hw) in &src_sheet.hidden_col_widths {
            ops.push(Op::SetColWidth {
                sheet: dst_sheet,
                col,
                width: Some(hw),
            });
            ops.push(Op::SetColVisibility {
                sheet: dst_sheet,
                col,
                hidden: true,
            });
        }
        for (&row, &h) in &src_sheet.row_heights {
            ops.push(Op::SetRowHeight {
                sheet: dst_sheet,
                row,
                height: Some(h),
            });
        }
        for (&row, &hh) in &src_sheet.hidden_row_heights {
            ops.push(Op::SetRowHeight {
                sheet: dst_sheet,
                row,
                height: Some(hh),
            });
            ops.push(Op::SetRowVisibility {
                sheet: dst_sheet,
                row,
                hidden: true,
            });
        }
        for &range in &src_sheet.merges {
            ops.push(Op::MergeCells {
                sheet: dst_sheet,
                range,
            });
        }
        if src_sheet.freeze_pane.is_some() {
            ops.push(Op::SetFreezePane {
                sheet: dst_sheet,
                pane: src_sheet.freeze_pane,
            });
        }
        if let Some(af) = &src_sheet.auto_filter {
            ops.push(Op::SetAutoFilter {
                sheet: dst_sheet,
                range: Some(af.range),
            });
        }
        if !src_sheet.hyperlinks.is_empty() {
            ops.push(Op::SetHyperlinks {
                sheet: dst_sheet,
                hyperlinks: src_sheet.hyperlinks.clone(),
            });
        }
        let mut conditional_rules = Vec::new();
        for group in &src_sheet.conditional_formats {
            for range in group
                .sqref
                .split_whitespace()
                .filter_map(|value| CellRange::parse_a1(value).ok())
            {
                for rule in &group.rules {
                    conditional_rules.push((
                        rule.priority,
                        range,
                        rule.rule_type.clone(),
                        rule.operator.clone(),
                        rule.formulas.clone(),
                        rule.format.clone(),
                    ));
                }
            }
        }
        conditional_rules.sort_by_key(|(priority, ..)| *priority);
        for (_, range, kind, operator, formulas, format) in conditional_rules {
            ops.push(Op::AddConditionalFormat {
                sheet: dst_sheet,
                range,
                kind,
                operator,
                formulas,
                format,
            });
        }

        self.workbook
            .apply_ops(ops, CalculationOptions::default())
            .map(|m| (m.changed.len(), m.cycle_cells.len()))
            .map_err(|e| Box::new((anchor, map_xlsx_error(&e))))
    }

    fn add_xlsx_conditional_format(
        &mut self,
        sheet_index: usize,
        range_a1: &str,
        rule_type: &str,
        operator: Option<&str>,
        formulas: &[String],
        format: DifferentialFormat,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        let clean_range = strip_sheet_prefix(range_a1);
        let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
        if sheet_index >= self.workbook.sheet_count() {
            return Err(Box::new((
                anchor,
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Worksheet index is out of bounds",
                ),
            )));
        }
        let range = CellRange::parse_a1(clean_range).map_err(|_| {
            Box::new((
                anchor.clone(),
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Invalid A1 range for conditional formatting",
                ),
            ))
        })?;
        let norm_range = CellRange::new(
            CellRef::new(
                range.start.row.min(range.end.row),
                range.start.col.min(range.end.col),
            ),
            CellRef::new(
                range.start.row.max(range.end.row),
                range.start.col.max(range.end.col),
            ),
        );
        let (kind, op_opt, compiled_formulas) = compile_xlsx_conditional_rule(
            norm_range, rule_type, operator, formulas,
        )
        .map_err(|msg| {
            Box::new((
                anchor.clone(),
                VibexError::validation(office_codes::EDIT_REFUSED, msg),
            ))
        })?;

        self.workbook
            .apply_ops(
                vec![Op::AddConditionalFormat {
                    sheet: SheetId(sheet_index as u32),
                    range: norm_range,
                    kind,
                    operator: op_opt,
                    formulas: compiled_formulas,
                    format,
                }],
                CalculationOptions::default(),
            )
            .map(|m| (m.changed.len(), m.cycle_cells.len()))
            .map_err(|e| Box::new((anchor, map_xlsx_error(&e))))
    }

    fn clear_xlsx_conditional_formats(
        &mut self,
        sheet_index: usize,
        range_a1: Option<&str>,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        let anchor = match range_a1 {
            Some(r) => format!("sheet-{}:{}", sheet_index + 1, strip_sheet_prefix(r)),
            None => format!("sheet-{}", sheet_index + 1),
        };
        if sheet_index >= self.workbook.sheet_count() {
            return Err(Box::new((
                anchor,
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Worksheet index is out of bounds",
                ),
            )));
        }
        let target_filter = match range_a1 {
            Some(raw) if !raw.trim().is_empty() => {
                let parsed = CellRange::parse_a1(strip_sheet_prefix(raw)).map_err(|_| {
                    Box::new((
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Invalid A1 range for clearing conditional formats",
                        ),
                    ))
                })?;
                Some(CellRange::new(
                    CellRef::new(
                        parsed.start.row.min(parsed.end.row),
                        parsed.start.col.min(parsed.end.col),
                    ),
                    CellRef::new(
                        parsed.start.row.max(parsed.end.row),
                        parsed.start.col.max(parsed.end.col),
                    ),
                ))
            }
            _ => None,
        };
        let sheet_id = SheetId(sheet_index as u32);
        let rules = self
            .workbook
            .conditional_formats(sheet_id)
            .map_err(|e| Box::new((anchor.clone(), map_xlsx_error(&e))))?;
        let mut remove_ids = Vec::new();
        for rule in rules {
            let matches_range = match target_filter {
                None => true,
                Some(target) => rule
                    .range
                    .split_whitespace()
                    .filter_map(|s| CellRange::parse_a1(s).ok())
                    .any(|r| cell_ranges_overlap(r, target)),
            };
            if matches_range && !remove_ids.contains(&rule.id) {
                remove_ids.push(rule.id);
            }
        }
        if remove_ids.is_empty() {
            return Ok((0, 0));
        }
        let ops: Vec<Op> = remove_ids
            .into_iter()
            .map(|id| Op::RemoveConditionalFormat {
                sheet: sheet_id,
                id,
            })
            .collect();
        self.workbook
            .apply_ops(ops, CalculationOptions::default())
            .map(|m| (m.changed.len(), m.cycle_cells.len()))
            .map_err(|e| Box::new((anchor, map_xlsx_error(&e))))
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

    fn sort_xlsx_range_multi(
        &mut self,
        sheet_index: usize,
        range_a1: &str,
        has_header: bool,
        keys: &[OfficeXlsxSortKey],
        anchor: String,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        if keys.is_empty() {
            return Err(Box::new((
                anchor,
                VibexError::validation(
                    office_codes::EDIT_REFUSED,
                    "Multi-key sort requires at least one sort key",
                ),
            )));
        }
        let sheet_id_str = self.resolve_sheet_batch_id(sheet_index, &anchor)?;
        let sheet_id = SheetId(sheet_index as u32);
        let parsed = CellRange::parse_a1(range_a1).map_err(|_| {
            Box::new((
                anchor.clone(),
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Invalid A1 range for multi-key sort",
                ),
            ))
        })?;
        let (r_start_raw, c_start, r_end, c_end) = {
            let sheet = self
                .workbook
                .sheet(sheet_id)
                .map_err(|e| Box::new((anchor.clone(), map_xlsx_error(&e))))?;
            let (used_r, used_c) = compute_used_bounds(sheet);
            let sr1 = parsed.start.row.min(parsed.end.row);
            let sr2 = parsed.start.row.max(parsed.end.row);
            let sc1 = parsed.start.col.min(parsed.end.col);
            let sc2 = parsed.start.col.max(parsed.end.col);
            if sr1 == sr2 && sc1 == sc2 && used_r > 1 && used_c > 0 {
                (0, 0, used_r.saturating_sub(1), used_c.saturating_sub(1))
            } else {
                (sr1, sc1, sr2, sc2)
            }
        };
        let r_start = if has_header {
            r_start_raw.saturating_add(1)
        } else {
            r_start_raw
        };
        if r_end <= r_start {
            return Ok((0, 0));
        }
        let width = c_end - c_start + 1;
        let total_cells = ((r_end - r_start + 1) as usize).saturating_mul(width as usize);
        if total_cells > 10_000 {
            return Err(Box::new((
                anchor,
                VibexError::validation(
                    office_codes::VIEWPORT_EXCEEDS_BUDGET,
                    "Sort range exceeds the 10,000-cell interactive budget",
                ),
            )));
        }

        let effective_keys: Vec<(usize, bool)> = keys
            .iter()
            .take(4)
            .filter_map(|k| {
                ((k.col_offset) < width).then_some((k.col_offset as usize, k.ascending))
            })
            .collect();
        if effective_keys.is_empty() {
            return Err(Box::new((
                anchor,
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Sort key column offset is outside the selected range",
                ),
            )));
        }

        #[derive(Clone)]
        enum SortAtom {
            Number(f64),
            Text(String),
            Empty,
        }

        let sheet = self
            .workbook
            .sheet(sheet_id)
            .map_err(|e| Box::new((anchor.clone(), map_xlsx_error(&e))))?;
        let mut rows_data: Vec<(Vec<SortAtom>, Vec<String>)> =
            Vec::with_capacity((r_end - r_start + 1) as usize);

        for r in r_start..=r_end {
            let mut row_inputs = Vec::with_capacity(width as usize);
            let mut atoms = Vec::with_capacity(width as usize);
            for c in c_start..=c_end {
                let cref = CellRef::new(r, c);
                let raw = self
                    .workbook
                    .cell(sheet_id, cref)
                    .map(|e| e.input)
                    .unwrap_or_default();
                let atom = match sheet.cell(cref).map(|mc| &mc.value) {
                    Some(CellValue::Number { value }) if value.is_finite() => {
                        SortAtom::Number(*value)
                    }
                    Some(CellValue::Text { value }) if !value.is_empty() => {
                        SortAtom::Text(value.to_lowercase())
                    }
                    Some(CellValue::Bool { value }) => {
                        SortAtom::Text(if *value { "true" } else { "false" }.to_owned())
                    }
                    Some(CellValue::Empty) | None => {
                        let t = raw.trim();
                        if t.is_empty() {
                            SortAtom::Empty
                        } else if let Ok(n) = t.parse::<f64>()
                            && n.is_finite()
                        {
                            SortAtom::Number(n)
                        } else {
                            SortAtom::Text(t.to_lowercase())
                        }
                    }
                    _ => SortAtom::Text(raw.to_lowercase()),
                };
                row_inputs.push(raw);
                atoms.push(atom);
            }
            rows_data.push((atoms, row_inputs));
        }

        rows_data.sort_by(|a, b| {
            for &(col_off, asc) in &effective_keys {
                let ord = match (&a.0[col_off], &b.0[col_off]) {
                    (SortAtom::Empty, SortAtom::Empty) => std::cmp::Ordering::Equal,
                    (SortAtom::Empty, _) => std::cmp::Ordering::Greater,
                    (_, SortAtom::Empty) => std::cmp::Ordering::Less,
                    (SortAtom::Number(na), SortAtom::Number(nb)) => {
                        let base = na.partial_cmp(nb).unwrap_or(std::cmp::Ordering::Equal);
                        if asc { base } else { base.reverse() }
                    }
                    (SortAtom::Number(_), SortAtom::Text(_)) => {
                        if asc {
                            std::cmp::Ordering::Less
                        } else {
                            std::cmp::Ordering::Greater
                        }
                    }
                    (SortAtom::Text(_), SortAtom::Number(_)) => {
                        if asc {
                            std::cmp::Ordering::Greater
                        } else {
                            std::cmp::Ordering::Less
                        }
                    }
                    (SortAtom::Text(ta), SortAtom::Text(tb)) => {
                        let base = ta.cmp(tb);
                        if asc { base } else { base.reverse() }
                    }
                };
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
            std::cmp::Ordering::Equal
        });

        let sorted_matrix: Vec<Vec<String>> = rows_data.into_iter().map(|(_, row)| row).collect();
        let target_a1 = format_range_a1(r_start, c_start, r_end, c_end);
        self.run_xlsx_batch_step(
            anchor,
            json!({
                "op": "setCellInputs",
                "target": {
                    "sheetId": sheet_id_str,
                    "range": { "kind": "a1", "a1": target_a1 },
                },
                "inputs": sorted_matrix,
            }),
        )
    }

    fn split_xlsx_text_to_columns(
        &mut self,
        sheet_index: usize,
        range_a1: &str,
        delimiter: &str,
        merge_consecutive: bool,
        trim_whitespace: bool,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        let clean = strip_sheet_prefix(range_a1);
        let anchor = format!("sheet-{}:{clean}", sheet_index + 1);
        if delimiter.is_empty() {
            return Err(Box::new((
                anchor,
                VibexError::validation(
                    office_codes::EDIT_REFUSED,
                    "Delimiter cannot be empty for Text to Columns",
                ),
            )));
        }
        let sheet_id_str = self.resolve_sheet_batch_id(sheet_index, &anchor)?;
        let sheet_id = SheetId(sheet_index as u32);
        let parsed = CellRange::parse_a1(clean).map_err(|_| {
            Box::new((
                anchor.clone(),
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Invalid A1 range for Text to Columns",
                ),
            ))
        })?;
        let r1 = parsed.start.row.min(parsed.end.row);
        let r2 = parsed.start.row.max(parsed.end.row);
        let c1 = parsed.start.col.min(parsed.end.col);
        let row_cnt = (r2 - r1 + 1) as usize;
        if row_cnt > 2_000 {
            return Err(Box::new((
                anchor,
                VibexError::validation(
                    office_codes::VIEWPORT_EXCEEDS_BUDGET,
                    "Text to Columns exceeds 2,000-row interactive budget",
                ),
            )));
        }

        let mut split_rows: Vec<Vec<String>> = Vec::with_capacity(row_cnt);
        let mut max_parts = 1usize;
        for r in r1..=r2 {
            let cref = CellRef::new(r, c1);
            let text_val = self
                .workbook
                .sheet(sheet_id)
                .ok()
                .and_then(|s| s.cell(cref))
                .map(|mc| match &mc.value {
                    CellValue::Text { value } => value.clone(),
                    CellValue::Number { value } => format_number(*value),
                    CellValue::Bool { value } => if *value { "TRUE" } else { "FALSE" }.to_owned(),
                    CellValue::Empty => String::new(),
                    CellValue::Error { value } => format!("{value:?}"),
                })
                .unwrap_or_default();

            let mut parts: Vec<String> = if text_val.is_empty() {
                vec![String::new()]
            } else if merge_consecutive {
                text_val
                    .split(delimiter)
                    .filter(|seg| !seg.is_empty())
                    .map(|seg| {
                        if trim_whitespace {
                            seg.trim().to_owned()
                        } else {
                            seg.to_owned()
                        }
                    })
                    .collect()
            } else {
                text_val
                    .split(delimiter)
                    .map(|seg| {
                        if trim_whitespace {
                            seg.trim().to_owned()
                        } else {
                            seg.to_owned()
                        }
                    })
                    .collect()
            };
            if parts.is_empty() {
                parts.push(String::new());
            }
            if parts.len() > 64 {
                parts.truncate(64);
            }
            max_parts = max_parts.max(parts.len());
            split_rows.push(parts);
        }

        for row in &mut split_rows {
            row.resize(max_parts, String::new());
        }
        let dest_c2 = c1
            .saturating_add(max_parts.saturating_sub(1) as u32)
            .min(betteroffice_xlsx::MAX_COLS - 1);
        let dest_a1 = format_range_a1(r1, c1, r2, dest_c2);
        self.run_xlsx_batch_step(
            anchor,
            json!({
                "op": "setCellInputs",
                "target": {
                    "sheetId": sheet_id_str,
                    "range": { "kind": "a1", "a1": dest_a1 },
                },
                "inputs": split_rows,
            }),
        )
    }

    fn apply_ooxml_package_patch(
        &mut self,
        anchor: String,
        patch_fn: impl FnOnce(&[u8]) -> VibexResult<Vec<u8>>,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        let before_bytes = self
            .workbook
            .save()
            .map_err(|e| Box::new((anchor.clone(), map_xlsx_error(&e))))?;
        let active_sheet = self.workbook.active_sheet();
        let patched_bytes = patch_fn(&before_bytes).map_err(|e| Box::new((anchor.clone(), e)))?;
        let mut reopened = Workbook::open_with_options(&patched_bytes, &self.open_options)
            .map_err(|e| Box::new((anchor.clone(), map_xlsx_error(&e))))?;
        let _ = reopened.recalculate_all(CalculationOptions::default());
        if (active_sheet.0 as usize) < reopened.sheet_count() {
            let _ = reopened.set_active_sheet(active_sheet);
        }
        if self.package_undo_stack.len() >= MAX_XLSX_PACKAGE_UNDO_DEPTH {
            self.package_undo_stack.remove(0);
        }
        self.package_undo_stack.push(before_bytes);
        self.annotations = parse_workbook_annotations(&patched_bytes);
        self.workbook = reopened;
        Ok((0, 0))
    }

    fn insert_xlsx_chart(
        &mut self,
        sheet_index: usize,
        data_range_a1: &str,
        chart_kind: &str,
        title: Option<&str>,
        anchor_cell_a1: Option<&str>,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        let clean_range = strip_sheet_prefix(data_range_a1);
        let anchor = format!("sheet-{}:{clean_range}", sheet_index + 1);
        let sheet_id = SheetId(sheet_index as u32);
        let parsed = CellRange::parse_a1(clean_range).map_err(|_| {
            Box::new((
                anchor.clone(),
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Invalid A1 data range for chart",
                ),
            ))
        })?;

        let (r1, c1, r2, c2, sheet_name) = {
            let sheet = self
                .workbook
                .sheet(sheet_id)
                .map_err(|e| Box::new((anchor.clone(), map_xlsx_error(&e))))?;
            let (used_r, used_c) = compute_used_bounds(sheet);
            let sr1 = parsed.start.row.min(parsed.end.row);
            let sr2 = parsed.start.row.max(parsed.end.row);
            let sc1 = parsed.start.col.min(parsed.end.col);
            let sc2 = parsed.start.col.max(parsed.end.col);
            let (rr1, cc1, rr2, cc2) = if sr1 == sr2 && sc1 == sc2 && used_r > 1 && used_c > 0 {
                (0, 0, used_r.saturating_sub(1), used_c.saturating_sub(1))
            } else {
                (sr1, sc1, sr2, sc2)
            };
            (rr1, cc1, rr2, cc2, sheet.name.clone())
        };

        let sheet_ref_prefix = format_sheet_formula_prefix(&sheet_name);
        let sheet = self
            .workbook
            .sheet(sheet_id)
            .map_err(|e| Box::new((anchor.clone(), map_xlsx_error(&e))))?;

        // Detect header row: if row `r1` has at least one text label above numeric data.
        let has_header_row = r2 > r1
            && (c1..=c2).any(|c| {
                matches!(
                    sheet.cell(CellRef::new(r1, c)).map(|mc| &mc.value),
                    Some(CellValue::Text { value }) if !value.trim().is_empty()
                )
            });
        let data_r1 = if has_header_row { r1 + 1 } else { r1 };
        let has_category_col = c2 > c1
            && (data_r1..=r2).any(|r| {
                matches!(
                    sheet.cell(CellRef::new(r, c1)).map(|mc| &mc.value),
                    Some(CellValue::Text { value }) if !value.trim().is_empty()
                )
            });
        let series_c1 = if has_category_col { c1 + 1 } else { c1 };

        let (categories_ref, category_labels) = if has_category_col {
            let cat_ref = format!(
                "{sheet_ref_prefix}!{}",
                format_abs_range_a1(data_r1, c1, r2, c1)
            );
            let mut labels = Vec::new();
            for r in data_r1..=r2 {
                let lbl = sheet
                    .cell(CellRef::new(r, c1))
                    .map(|mc| match &mc.value {
                        CellValue::Text { value } => value.clone(),
                        CellValue::Number { value } => format_number(*value),
                        CellValue::Bool { value } => {
                            if *value { "TRUE" } else { "FALSE" }.to_owned()
                        }
                        _ => String::new(),
                    })
                    .unwrap_or_default();
                labels.push(lbl);
            }
            (Some(cat_ref), labels)
        } else {
            (None, Vec::new())
        };

        let mut series = Vec::new();
        for c in series_c1..=c2 {
            let mut numeric_values = Vec::new();
            let mut any_num = false;
            for r in data_r1..=r2 {
                let v = match sheet.cell(CellRef::new(r, c)).map(|mc| &mc.value) {
                    Some(CellValue::Number { value }) if value.is_finite() => {
                        any_num = true;
                        *value
                    }
                    _ => 0.0,
                };
                numeric_values.push(v);
            }
            if !any_num && series_c1 < c2 {
                continue;
            }
            let (name, name_ref) = if has_header_row {
                let hdr = sheet
                    .cell(CellRef::new(r1, c))
                    .map(|mc| match &mc.value {
                        CellValue::Text { value } => value.clone(),
                        CellValue::Number { value } => format_number(*value),
                        _ => format!("Series {}", series.len() + 1),
                    })
                    .unwrap_or_else(|| format!("Series {}", series.len() + 1));
                let nref = format!("{sheet_ref_prefix}!{}", format_abs_cell_a1(r1, c));
                (hdr, Some(nref))
            } else {
                (format!("Series {}", series.len() + 1), None)
            };
            let values_ref = format!(
                "{sheet_ref_prefix}!{}",
                format_abs_range_a1(data_r1, c, r2, c)
            );
            series.push(ChartSeriesData {
                name,
                name_ref,
                values_ref,
                numeric_values,
            });
        }

        let snapshot = ChartDataSnapshot {
            categories_ref,
            category_labels,
            series,
        };
        let anchor_top_left = anchor_cell_a1
            .map(strip_sheet_prefix)
            .and_then(|s| CellRef::parse_a1(s).ok())
            .map(|c| (c.row, c.col))
            .unwrap_or((r1, c2.saturating_add(2)));

        let kind_owned = chart_kind.to_owned();
        let title_owned = title.map(str::to_owned);
        self.apply_ooxml_package_patch(anchor, move |bytes| {
            insert_sheet_chart(
                bytes,
                sheet_index,
                &kind_owned,
                title_owned.as_deref(),
                anchor_top_left,
                &snapshot,
            )
        })
    }

    pub fn step_history(&mut self, redo: bool) -> VibexResult<bool> {
        if redo {
            if self.workbook.can_redo() {
                let res = self
                    .workbook
                    .redo(CalculationOptions::default())
                    .map_err(|e| map_xlsx_error(&e))?;
                if res.applied {
                    self.dirty = true;
                    self.active_column_filters.clear();
                }
                return Ok(res.applied);
            }
            if let Some(next_bytes) = self.package_redo_stack.pop() {
                let cur_bytes = self.workbook.save().map_err(|e| map_xlsx_error(&e))?;
                let active_sheet = self.workbook.active_sheet();
                let mut reopened = Workbook::open_with_options(&next_bytes, &self.open_options)
                    .map_err(|e| map_xlsx_error(&e))?;
                let _ = reopened.recalculate_all(CalculationOptions::default());
                if (active_sheet.0 as usize) < reopened.sheet_count() {
                    let _ = reopened.set_active_sheet(active_sheet);
                }
                self.package_undo_stack.push(cur_bytes);
                self.annotations = parse_workbook_annotations(&next_bytes);
                self.workbook = reopened;
                self.dirty = true;
                self.active_column_filters.clear();
                return Ok(true);
            }
            return Ok(false);
        }

        if self.workbook.can_undo() {
            let res = self
                .workbook
                .undo(CalculationOptions::default())
                .map_err(|e| map_xlsx_error(&e))?;
            if res.applied {
                self.dirty = self.can_undo();
                self.active_column_filters.clear();
            }
            return Ok(res.applied);
        }
        if let Some(prev_bytes) = self.package_undo_stack.pop() {
            let cur_bytes = self.workbook.save().map_err(|e| map_xlsx_error(&e))?;
            let active_sheet = self.workbook.active_sheet();
            let mut reopened = Workbook::open_with_options(&prev_bytes, &self.open_options)
                .map_err(|e| map_xlsx_error(&e))?;
            let _ = reopened.recalculate_all(CalculationOptions::default());
            if (active_sheet.0 as usize) < reopened.sheet_count() {
                let _ = reopened.set_active_sheet(active_sheet);
            }
            self.package_redo_stack.push(cur_bytes);
            self.annotations = parse_workbook_annotations(&prev_bytes);
            self.workbook = reopened;
            self.dirty = self.can_undo();
            self.active_column_filters.clear();
            return Ok(true);
        }
        Ok(false)
    }

    fn set_xlsx_rows_hidden(
        &mut self,
        sheet_index: usize,
        range_a1: Option<&str>,
        hidden: bool,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        let anchor = match range_a1 {
            Some(r) => format!("sheet-{}:{}", sheet_index + 1, strip_sheet_prefix(r)),
            None => format!("sheet-{}", sheet_index + 1),
        };
        if sheet_index >= self.workbook.sheet_count() {
            return Err(Box::new((
                anchor,
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Worksheet index is out of bounds",
                ),
            )));
        }
        let sheet_id = SheetId(sheet_index as u32);
        let ops: Vec<Op> = match range_a1.map(strip_sheet_prefix).filter(|s| !s.is_empty()) {
            Some(clean_range) => {
                let parsed = CellRange::parse_a1(clean_range).map_err(|_| {
                    Box::new((
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Invalid A1 range for row visibility",
                        ),
                    ))
                })?;
                let mut r1 = parsed.start.row.min(parsed.end.row);
                let mut r2 = parsed.start.row.max(parsed.end.row);
                if !hidden {
                    let sheet = self
                        .workbook
                        .sheet(sheet_id)
                        .map_err(|e| Box::new((anchor.clone(), map_xlsx_error(&e))))?;
                    let has_hidden_inside = (r1..=r2).any(|r| sheet.row_hidden(r));
                    if !has_hidden_inside {
                        while r1 > 0 && sheet.row_hidden(r1 - 1) {
                            r1 -= 1;
                        }
                        while r2 + 1 < betteroffice_xlsx::MAX_ROWS && sheet.row_hidden(r2 + 1) {
                            r2 += 1;
                        }
                    }
                }
                if r2 - r1 + 1 > 20_000 {
                    return Err(Box::new((
                        anchor,
                        VibexError::validation(
                            office_codes::VIEWPORT_EXCEEDS_BUDGET,
                            "Row visibility operation exceeds the 20,000-row interactive budget",
                        ),
                    )));
                }
                (r1..=r2)
                    .map(|row| Op::SetRowVisibility {
                        sheet: sheet_id,
                        row,
                        hidden,
                    })
                    .collect()
            }
            None => {
                if hidden {
                    return Err(Box::new((
                        anchor,
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Hiding rows requires an explicit A1 range",
                        ),
                    )));
                }
                self.active_column_filters
                    .retain(|&(s_idx, _), _| s_idx != sheet_index);
                let sheet = self
                    .workbook
                    .sheet(sheet_id)
                    .map_err(|e| Box::new((anchor.clone(), map_xlsx_error(&e))))?;
                let mut hidden_rows: Vec<u32> = sheet
                    .row_heights
                    .iter()
                    .filter_map(|(&r, &h)| (h == 0.0).then_some(r))
                    .collect();
                hidden_rows.sort_unstable();
                hidden_rows
                    .into_iter()
                    .map(|row| Op::SetRowVisibility {
                        sheet: sheet_id,
                        row,
                        hidden: false,
                    })
                    .collect()
            }
        };
        if ops.is_empty() {
            return Ok((0, 0));
        }
        self.workbook
            .apply_ops(ops, CalculationOptions::default())
            .map(|m| (m.changed.len(), m.cycle_cells.len()))
            .map_err(|e| Box::new((anchor, map_xlsx_error(&e))))
    }

    fn set_xlsx_columns_hidden(
        &mut self,
        sheet_index: usize,
        range_a1: Option<&str>,
        hidden: bool,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        let anchor = match range_a1 {
            Some(r) => format!("sheet-{}:{}", sheet_index + 1, strip_sheet_prefix(r)),
            None => format!("sheet-{}", sheet_index + 1),
        };
        if sheet_index >= self.workbook.sheet_count() {
            return Err(Box::new((
                anchor,
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Worksheet index is out of bounds",
                ),
            )));
        }
        let sheet_id = SheetId(sheet_index as u32);
        let ops: Vec<Op> = match range_a1.map(strip_sheet_prefix).filter(|s| !s.is_empty()) {
            Some(clean_range) => {
                let parsed = CellRange::parse_a1(clean_range).map_err(|_| {
                    Box::new((
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Invalid A1 range for column visibility",
                        ),
                    ))
                })?;
                let mut c1 = parsed.start.col.min(parsed.end.col);
                let mut c2 = parsed.start.col.max(parsed.end.col);
                if !hidden {
                    let sheet = self
                        .workbook
                        .sheet(sheet_id)
                        .map_err(|e| Box::new((anchor.clone(), map_xlsx_error(&e))))?;
                    let has_hidden_inside = (c1..=c2).any(|c| sheet.col_hidden(c));
                    if !has_hidden_inside {
                        while c1 > 0 && sheet.col_hidden(c1 - 1) {
                            c1 -= 1;
                        }
                        while c2 + 1 < betteroffice_xlsx::MAX_COLS && sheet.col_hidden(c2 + 1) {
                            c2 += 1;
                        }
                    }
                }
                if c2 - c1 + 1 > 1_024 {
                    return Err(Box::new((
                        anchor,
                        VibexError::validation(
                            office_codes::VIEWPORT_EXCEEDS_BUDGET,
                            "Column visibility operation exceeds the 1,024-column interactive budget",
                        ),
                    )));
                }
                (c1..=c2)
                    .map(|col| Op::SetColVisibility {
                        sheet: sheet_id,
                        col,
                        hidden,
                    })
                    .collect()
            }
            None => {
                if hidden {
                    return Err(Box::new((
                        anchor,
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Hiding columns requires an explicit A1 range",
                        ),
                    )));
                }
                let sheet = self
                    .workbook
                    .sheet(sheet_id)
                    .map_err(|e| Box::new((anchor.clone(), map_xlsx_error(&e))))?;
                let mut hidden_cols: Vec<u32> = sheet
                    .col_widths
                    .iter()
                    .filter_map(|(&c, &w)| (w == 0.0).then_some(c))
                    .collect();
                hidden_cols.sort_unstable();
                hidden_cols
                    .into_iter()
                    .map(|col| Op::SetColVisibility {
                        sheet: sheet_id,
                        col,
                        hidden: false,
                    })
                    .collect()
            }
        };
        if ops.is_empty() {
            return Ok((0, 0));
        }
        self.workbook
            .apply_ops(ops, CalculationOptions::default())
            .map(|m| (m.changed.len(), m.cycle_cells.len()))
            .map_err(|e| Box::new((anchor, map_xlsx_error(&e))))
    }

    fn filter_xlsx_column_values(
        &mut self,
        sheet_index: usize,
        col: u32,
        range_a1: Option<&str>,
        allowed_values: Option<&[String]>,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        let col_ltr = format_col_letters(col);
        let anchor = format!("sheet-{}:{col_ltr}1", sheet_index + 1);
        if sheet_index >= self.workbook.sheet_count() || col >= betteroffice_xlsx::MAX_COLS {
            return Err(Box::new((
                anchor,
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Column filter target is out of bounds",
                ),
            )));
        }
        let sheet_id = SheetId(sheet_index as u32);
        let (filter_range, data_start, data_end, needs_autofilter) = {
            let sheet = self
                .workbook
                .sheet(sheet_id)
                .map_err(|e| Box::new((anchor.clone(), map_xlsx_error(&e))))?;
            let (used_rows, used_cols) = compute_used_bounds(sheet);
            let explicit_range = range_a1
                .map(strip_sheet_prefix)
                .filter(|s| !s.is_empty())
                .map(CellRange::parse_a1)
                .transpose()
                .map_err(|_| {
                    Box::new((
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Invalid A1 range for column filter",
                        ),
                    ))
                })?;
            let resolved = explicit_range
                .or_else(|| sheet.auto_filter.as_ref().map(|af| af.range))
                .unwrap_or_else(|| {
                    CellRange::new(
                        CellRef::new(0, 0),
                        CellRef::new(
                            used_rows.saturating_sub(1).max(1),
                            used_cols.saturating_sub(1).max(col),
                        ),
                    )
                });
            let r1 = resolved.start.row.min(resolved.end.row);
            let r2 = resolved.start.row.max(resolved.end.row);
            let c1 = resolved.start.col.min(resolved.end.col).min(col);
            let c2 = resolved.start.col.max(resolved.end.col).max(col);
            let norm = CellRange::new(CellRef::new(r1, c1), CellRef::new(r2, c2));
            let d_start = r1.saturating_add(1);
            let d_end = r2.min(d_start.saturating_add(19_999));
            let need_af = sheet.auto_filter.is_none() && allowed_values.is_some();
            (norm, d_start, d_end, need_af)
        };
        if data_start > data_end {
            return Ok((0, 0));
        }

        match allowed_values {
            Some(list) => {
                let set: HashSet<String> = list.iter().cloned().collect();
                self.active_column_filters.insert((sheet_index, col), set);
            }
            None => {
                self.active_column_filters.remove(&(sheet_index, col));
            }
        }

        let active_cols: Vec<(u32, HashSet<String>)> = self
            .active_column_filters
            .iter()
            .filter(|&(&(s_idx, _), _)| s_idx == sheet_index)
            .map(|(&(_, f_col), allowed)| (f_col, allowed.clone()))
            .collect();

        let mut ops = Vec::new();
        if needs_autofilter {
            ops.push(Op::SetAutoFilter {
                sheet: sheet_id,
                range: Some(filter_range),
            });
        }

        // Read display values for each active filtered column across `data_start..=data_end`.
        let sid_str = self.resolve_sheet_batch_id(sheet_index, &anchor)?;
        let mut col_texts: Vec<(Vec<String>, HashSet<String>)> =
            Vec::with_capacity(active_cols.len());
        for (f_col, allowed) in active_cols {
            let texts = read_column_display_texts(
                &self.workbook,
                &sid_str,
                sheet_id,
                f_col,
                data_start,
                data_end,
            );
            col_texts.push((texts, allowed));
        }

        let sheet = self
            .workbook
            .sheet(sheet_id)
            .map_err(|e| Box::new((anchor.clone(), map_xlsx_error(&e))))?;
        let mut rows_to_hide = Vec::new();
        let mut rows_to_show = Vec::new();
        for (offset, r) in (data_start..=data_end).enumerate() {
            let visible = col_texts.iter().all(|(texts, allowed)| {
                let val = texts.get(offset).map(String::as_str).unwrap_or("");
                allowed.contains(val)
            });
            let currently_hidden = sheet.row_hidden(r);
            if !visible && !currently_hidden {
                rows_to_hide.push(r);
            } else if visible && currently_hidden {
                rows_to_show.push(r);
            }
        }
        for row in rows_to_show {
            ops.push(Op::SetRowVisibility {
                sheet: sheet_id,
                row,
                hidden: false,
            });
        }
        for row in rows_to_hide {
            ops.push(Op::SetRowVisibility {
                sheet: sheet_id,
                row,
                hidden: true,
            });
        }
        if ops.is_empty() {
            return Ok((0, 0));
        }
        self.workbook
            .apply_ops(ops, CalculationOptions::default())
            .map(|m| (m.changed.len(), m.cycle_cells.len()))
            .map_err(|e| Box::new((anchor, map_xlsx_error(&e))))
    }

    fn set_xlsx_row_height(
        &mut self,
        sheet_index: usize,
        range_a1: &str,
        height_pt: Option<u16>,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        let clean = strip_sheet_prefix(range_a1);
        let anchor = format!("sheet-{}:{clean}", sheet_index + 1);
        if sheet_index >= self.workbook.sheet_count() {
            return Err(Box::new((
                anchor,
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Worksheet index is out of bounds",
                ),
            )));
        }
        let range = CellRange::parse_a1(clean).map_err(|_| {
            Box::new((
                anchor.clone(),
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Invalid A1 range for row height",
                ),
            ))
        })?;
        let r1 = range.start.row.min(range.end.row);
        let r2 = range.start.row.max(range.end.row);
        if r2 - r1 + 1 > 4_000 {
            return Err(Box::new((
                anchor,
                VibexError::validation(
                    office_codes::VIEWPORT_EXCEEDS_BUDGET,
                    "Row height update exceeds the 4,000-row interactive budget",
                ),
            )));
        }
        let sheet_id = SheetId(sheet_index as u32);
        let height = height_pt.map(|h| f64::from(h.clamp(12, 409)));
        let ops: Vec<Op> = (r1..=r2)
            .map(|row| Op::SetRowHeight {
                sheet: sheet_id,
                row,
                height,
            })
            .collect();
        self.workbook
            .apply_ops(ops, CalculationOptions::default())
            .map(|m| (m.changed.len(), m.cycle_cells.len()))
            .map_err(|e| Box::new((anchor, map_xlsx_error(&e))))
    }

    fn autofit_xlsx_rows(
        &mut self,
        sheet_index: usize,
        range_a1: &str,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        let clean = strip_sheet_prefix(range_a1);
        let anchor = format!("sheet-{}:{clean}", sheet_index + 1);
        if sheet_index >= self.workbook.sheet_count() {
            return Err(Box::new((
                anchor,
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Worksheet index is out of bounds",
                ),
            )));
        }
        let range = CellRange::parse_a1(clean).map_err(|_| {
            Box::new((
                anchor.clone(),
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Invalid A1 range for row AutoFit",
                ),
            ))
        })?;
        let r1 = range.start.row.min(range.end.row);
        let r2 = range.start.row.max(range.end.row);
        if r2 - r1 + 1 > 4_000 {
            return Err(Box::new((
                anchor,
                VibexError::validation(
                    office_codes::VIEWPORT_EXCEEDS_BUDGET,
                    "Row AutoFit exceeds the 4,000-row interactive budget",
                ),
            )));
        }
        let sheet_id = SheetId(sheet_index as u32);
        let ops: Vec<Op> = {
            let sheet = self
                .workbook
                .sheet(sheet_id)
                .map_err(|e| Box::new((anchor.clone(), map_xlsx_error(&e))))?;
            let styles = &self.workbook.model().styles;
            let geometry = GridGeometry::new(sheet, styles);
            let (_, used_cols) = compute_used_bounds(sheet);
            let max_col = used_cols.min(256);
            let mut ops = Vec::with_capacity((r2 - r1 + 1) as usize);
            for r in r1..=r2 {
                let mut best_pt = 18.0_f64;
                for c in 0..max_col {
                    let cref = CellRef::new(r, c);
                    let Some(mc) = sheet.cell(cref) else {
                        continue;
                    };
                    let text_owned = match &mc.value {
                        CellValue::Empty => continue,
                        CellValue::Text { value } => value.clone(),
                        CellValue::Number { value } => format_number(*value),
                        CellValue::Bool { value } => {
                            if *value {
                                "TRUE".to_owned()
                            } else {
                                "FALSE".to_owned()
                            }
                        }
                        CellValue::Error { value } => format!("{value:?}"),
                    };
                    let cf = styles.cell_format(mc.style);
                    let font_pt = cf.font.size_pt.unwrap_or(11.0).clamp(8.0, 72.0);
                    let wrap = cf.alignment.wrap_text;
                    let col_pt = ((geometry.col_x(c.saturating_add(1)) - geometry.col_x(c)) * 72.0
                        / 96.0)
                        .max(32.0);
                    let mut lines = 0usize;
                    for raw_line in text_owned.split('\n') {
                        if wrap && !raw_line.is_empty() {
                            let est_w = estimate_display_text_width_pt(
                                raw_line,
                                font_pt as f32,
                                cf.font.bold,
                            );
                            let wrapped =
                                (est_w / (col_pt - 8.0).max(20.0)).ceil().max(1.0) as usize;
                            lines += wrapped;
                        } else {
                            lines += 1;
                        }
                    }
                    let row_pt = (lines.max(1) as f64 * (font_pt * 1.38) + 6.0).clamp(18.0, 320.0);
                    if row_pt > best_pt {
                        best_pt = row_pt;
                    }
                }
                ops.push(Op::SetRowHeight {
                    sheet: sheet_id,
                    row: r,
                    height: Some(best_pt.ceil()),
                });
            }
            ops
        };
        self.workbook
            .apply_ops(ops, CalculationOptions::default())
            .map(|m| (m.changed.len(), m.cycle_cells.len()))
            .map_err(|e| Box::new((anchor, map_xlsx_error(&e))))
    }

    fn set_xlsx_hyperlink(
        &mut self,
        sheet_index: usize,
        cell_a1: &str,
        url: Option<&str>,
        display_text: Option<&str>,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        let clean = strip_sheet_prefix(cell_a1)
            .split(':')
            .next()
            .unwrap_or("A1");
        let anchor = format!("sheet-{}:{clean}", sheet_index + 1);
        if sheet_index >= self.workbook.sheet_count() {
            return Err(Box::new((
                anchor,
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Worksheet index is out of bounds",
                ),
            )));
        }
        let cell_ref = CellRef::parse_a1(clean).map_err(|_| {
            Box::new((
                anchor.clone(),
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Invalid A1 cell coordinate for hyperlink",
                ),
            ))
        })?;
        let sheet_id = SheetId(sheet_index as u32);
        let range = CellRange::new(cell_ref, cell_ref);
        let mut ops = Vec::new();

        let trimmed_url = url.map(str::trim).filter(|s| !s.is_empty());
        if let Some(target_url) = trimmed_url {
            let trimmed_disp = display_text.map(str::trim).filter(|s| !s.is_empty());
            let current_empty = self
                .workbook
                .sheet(sheet_id)
                .ok()
                .and_then(|s| s.cell(cell_ref))
                .is_none_or(|c| matches!(c.value, CellValue::Empty));
            if let Some(label) = trimmed_disp {
                let existing_style = self
                    .workbook
                    .sheet(sheet_id)
                    .ok()
                    .and_then(|s| s.cell(cell_ref))
                    .and_then(|c| c.style);
                ops.push(Op::SetCell {
                    sheet: sheet_id,
                    at: cell_ref,
                    cell: CellState {
                        value: CellValue::Text {
                            value: label.to_owned(),
                        },
                        formula: None,
                        style: existing_style,
                    },
                });
            } else if current_empty {
                ops.push(Op::SetCell {
                    sheet: sheet_id,
                    at: cell_ref,
                    cell: CellState {
                        value: CellValue::Text {
                            value: target_url.to_owned(),
                        },
                        formula: None,
                        style: None,
                    },
                });
            }
            let (external_target, location) = if let Some(loc) = target_url.strip_prefix('#') {
                (None, Some(loc.to_owned()))
            } else {
                (Some(target_url.to_owned()), None)
            };
            ops.push(Op::SetHyperlink {
                sheet: sheet_id,
                hyperlink: Hyperlink {
                    range,
                    external_target,
                    location,
                    tooltip: None,
                    display: trimmed_disp.map(str::to_owned),
                },
            });
        } else {
            ops.push(Op::RemoveHyperlink {
                sheet: sheet_id,
                range,
            });
        }

        self.workbook
            .apply_ops(ops, CalculationOptions::default())
            .map(|m| (m.changed.len(), m.cycle_cells.len()))
            .map_err(|e| Box::new((anchor, map_xlsx_error(&e))))
    }

    fn remove_xlsx_duplicates(
        &mut self,
        sheet_index: usize,
        range_a1: &str,
        has_header: bool,
    ) -> Result<(usize, usize), Box<(String, VibexError)>> {
        let clean = strip_sheet_prefix(range_a1);
        let anchor = format!("sheet-{}:{clean}", sheet_index + 1);
        let sheet_id_str = self.resolve_sheet_batch_id(sheet_index, &anchor)?;
        let sheet_id = SheetId(sheet_index as u32);

        let parsed = CellRange::parse_a1(clean).map_err(|_| {
            Box::new((
                anchor.clone(),
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Invalid A1 range for deduplication",
                ),
            ))
        })?;
        let (r1, c1, r2, c2) = {
            let sheet = self
                .workbook
                .sheet(sheet_id)
                .map_err(|e| Box::new((anchor.clone(), map_xlsx_error(&e))))?;
            let (used_r, used_c) = compute_used_bounds(sheet);
            let sr1 = parsed.start.row.min(parsed.end.row);
            let sr2 = parsed.start.row.max(parsed.end.row);
            let sc1 = parsed.start.col.min(parsed.end.col);
            let sc2 = parsed.start.col.max(parsed.end.col);
            if sr1 == sr2 && sc1 == sc2 && used_r > 1 && used_c > 0 {
                (0, 0, used_r.saturating_sub(1), used_c.saturating_sub(1))
            } else {
                (sr1, sc1, sr2, sc2)
            }
        };
        let row_cnt = (r2 - r1 + 1) as usize;
        let col_cnt = (c2 - c1 + 1) as usize;
        if row_cnt <= 1 {
            return Ok((0, 0));
        }
        if row_cnt.saturating_mul(col_cnt) > 10_000 {
            return Err(Box::new((
                anchor,
                VibexError::validation(
                    office_codes::VIEWPORT_EXCEEDS_BUDGET,
                    "Deduplicate range exceeds the 10,000-cell interactive budget",
                ),
            )));
        }

        let mut kept_rows: Vec<Vec<String>> = Vec::with_capacity(row_cnt);
        let mut seen: HashSet<Vec<String>> = HashSet::with_capacity(row_cnt);
        for r in r1..=r2 {
            let mut row_inputs = Vec::with_capacity(col_cnt);
            let mut key = Vec::with_capacity(col_cnt);
            for c in c1..=c2 {
                let cref = CellRef::new(r, c);
                let raw = self
                    .workbook
                    .cell(sheet_id, cref)
                    .map(|e| e.input)
                    .unwrap_or_default();
                let norm = self
                    .workbook
                    .sheet(sheet_id)
                    .ok()
                    .and_then(|s| s.cell(cref))
                    .map(|mc| match &mc.value {
                        CellValue::Empty => String::new(),
                        CellValue::Text { value } => value.trim().to_owned(),
                        CellValue::Number { value } => format_number(*value),
                        CellValue::Bool { value } => {
                            if *value {
                                "TRUE".to_owned()
                            } else {
                                "FALSE".to_owned()
                            }
                        }
                        CellValue::Error { value } => format!("{value:?}"),
                    })
                    .unwrap_or_else(|| raw.trim().to_owned());
                row_inputs.push(raw);
                key.push(norm);
            }
            if has_header && r == r1 {
                kept_rows.push(row_inputs);
                continue;
            }
            let is_blank_row = key.iter().all(String::is_empty);
            if is_blank_row || seen.insert(key) {
                kept_rows.push(row_inputs);
            }
        }
        if kept_rows.len() == row_cnt {
            return Ok((0, 0));
        }
        while kept_rows.len() < row_cnt {
            kept_rows.push(vec![String::new(); col_cnt]);
        }
        let target_a1 = format_range_a1(r1, c1, r2, c2);
        self.run_xlsx_batch_step(
            anchor,
            json!({
                "op": "setCellInputs",
                "target": {
                    "sheetId": sheet_id_str,
                    "range": { "kind": "a1", "a1": target_a1 },
                },
                "inputs": kept_rows,
            }),
        )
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

fn format_sheet_formula_prefix(name: &str) -> String {
    let needs_quotes = name
        .chars()
        .any(|ch| !ch.is_ascii_alphanumeric() && ch != '_')
        || name.is_empty();
    if needs_quotes {
        format!("'{}'", name.replace('\'', "''"))
    } else {
        name.to_owned()
    }
}

fn format_abs_cell_a1(row: u32, col: u32) -> String {
    let a1 = format_a1(row, col);
    let split = a1.find(|c: char| c.is_ascii_digit()).unwrap_or(a1.len());
    format!("${}${}", &a1[..split], &a1[split..])
}

fn format_abs_range_a1(r1: u32, c1: u32, r2: u32, c2: u32) -> String {
    if r1 == r2 && c1 == c2 {
        format_abs_cell_a1(r1, c1)
    } else {
        format!(
            "{}:{}",
            format_abs_cell_a1(r1, c1),
            format_abs_cell_a1(r2, c2)
        )
    }
}

fn resolve_cell_validation_options(
    workbook: &Workbook,
    active_sheet_id: SheetId,
    ann: &SheetOoxmlAnnotations,
    row: u32,
    col: u32,
) -> Option<Vec<String>> {
    let dv = ann.validations.iter().find(|dv| {
        dv.ranges
            .iter()
            .any(|&(r1, c1, r2, c2)| row >= r1 && row <= r2 && col >= c1 && col <= c2)
    })?;
    match &dv.source {
        DataValidationSource::InlineList(opts) if !opts.is_empty() => Some(opts.clone()),
        DataValidationSource::InlineList(_) => None,
        DataValidationSource::FormulaRef(formula) => {
            let (target_sheet_id, range_part) =
                if let Some((s_part, r_part)) = formula.rsplit_once('!') {
                    let clean_name = s_part.trim().trim_matches('\'').replace("''", "'");
                    (
                        workbook.sheet_id(&clean_name).unwrap_or(active_sheet_id),
                        r_part,
                    )
                } else {
                    (active_sheet_id, formula.as_str())
                };
            let clean_a1 = range_part.replace('$', "");
            let range = CellRange::parse_a1(&clean_a1).ok()?;
            let sheet = workbook.sheet(target_sheet_id).ok()?;
            let r1 = range.start.row.min(range.end.row);
            let r2 = range.start.row.max(range.end.row);
            let c1 = range.start.col.min(range.end.col);
            let c2 = range.start.col.max(range.end.col);
            let mut opts = Vec::new();
            for r in r1..=r2.min(r1.saturating_add(199)) {
                for c in c1..=c2.min(c1.saturating_add(31)) {
                    if let Some(mc) = sheet.cell(CellRef::new(r, c)) {
                        let text = match &mc.value {
                            CellValue::Text { value } => value.trim().to_owned(),
                            CellValue::Number { value } => format_number(*value),
                            CellValue::Bool { value } => {
                                if *value { "TRUE" } else { "FALSE" }.to_owned()
                            }
                            _ => String::new(),
                        };
                        if !text.is_empty() && !opts.contains(&text) {
                            opts.push(text);
                        }
                    }
                }
            }
            (!opts.is_empty()).then_some(opts)
        }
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

fn parse_literal_cell_value(raw: &str) -> CellValue {
    if raw.is_empty() {
        return CellValue::Empty;
    }
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("TRUE") {
        return CellValue::Bool { value: true };
    }
    if trimmed.eq_ignore_ascii_case("FALSE") {
        return CellValue::Bool { value: false };
    }
    if !trimmed.starts_with('=')
        && let Ok(num) = trimmed.parse::<f64>()
        && num.is_finite()
    {
        return CellValue::Number { value: num };
    }
    CellValue::Text {
        value: raw.to_owned(),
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

fn coalesce_sorted_row_bands(sorted_rows: &[u32]) -> Vec<(u32, u32)> {
    let mut bands: Vec<(u32, u32)> = Vec::new();
    for &r in sorted_rows {
        if let Some(last) = bands.last_mut()
            && r <= last.1.saturating_add(1)
        {
            if r > last.1 {
                last.1 = r;
            }
        } else {
            bands.push((r, r));
        }
    }
    bands
}

fn read_column_display_texts(
    workbook: &Workbook,
    sheet_id_str: &str,
    sheet_id: SheetId,
    col: u32,
    row_start: u32,
    row_end: u32,
) -> Vec<String> {
    if row_start > row_end {
        return Vec::new();
    }
    let count = (row_end - row_start + 1) as usize;
    if let Ok(Ok(mut read)) = workbook.read_cells(&ReadRequest {
        ranges: vec![RangeTarget {
            sheet_id: sheet_id_str.to_owned(),
            range: RangeAddress::RowCol {
                start: CellPosition {
                    row: row_start,
                    col,
                },
                end: CellPosition { row: row_end, col },
            },
        }],
        include: Vec::new(),
    }) && let Some(range) = read.ranges.pop()
    {
        return range
            .cells
            .into_iter()
            .map(|mut row| row.pop().map(|c| c.display_text).unwrap_or_default())
            .collect();
    }
    let mut fallback = Vec::with_capacity(count);
    for r in row_start..=row_end {
        let txt = workbook
            .cell(sheet_id, CellRef::new(r, col))
            .map(|c| c.input)
            .unwrap_or_default();
        fallback.push(txt);
    }
    fallback
}

fn build_column_filter_summary(
    workbook: &Workbook,
    sheet_index: usize,
    sheet_id: SheetId,
    sheet: &betteroffice_xlsx::Sheet,
    col: u32,
) -> Option<OfficeColumnFilterSummary> {
    let (used_rows, used_cols) = compute_used_bounds(sheet);
    if used_rows <= 1 || used_cols == 0 {
        return None;
    }
    let (header_row, data_row_start, data_row_end) = if let Some(af) = sheet.auto_filter.as_ref() {
        let r1 = af.range.start.row.min(af.range.end.row);
        let r2 = af.range.start.row.max(af.range.end.row);
        (r1, r1.saturating_add(1), r2.min(r1.saturating_add(20_000)))
    } else {
        (0, 1, used_rows.saturating_sub(1).min(20_000))
    };
    if data_row_start > data_row_end {
        return None;
    }
    let sid_str = workbook.sheet_ids().get(sheet_index)?.clone();
    let header_texts =
        read_column_display_texts(workbook, &sid_str, sheet_id, col, header_row, header_row);
    let col_letter = format_col_letters(col);
    let header_label = header_texts
        .into_iter()
        .next()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("Column {col_letter}"));

    let data_texts = read_column_display_texts(
        workbook,
        &sid_str,
        sheet_id,
        col,
        data_row_start,
        data_row_end,
    );
    let mut counts: HashMap<String, (u32, u32)> = HashMap::new();
    for (offset, val) in data_texts.into_iter().enumerate() {
        let r = data_row_start + offset as u32;
        let visible = !sheet.row_hidden(r);
        let entry = counts.entry(val).or_insert((0, 0));
        entry.0 = entry.0.saturating_add(1);
        if visible {
            entry.1 = entry.1.saturating_add(1);
        }
    }
    let mut items: Vec<OfficeColumnFilterValue> = counts
        .into_iter()
        .map(
            |(value, (total_count, visible_count))| OfficeColumnFilterValue {
                value,
                total_count,
                visible_count,
            },
        )
        .collect();
    items.sort_by(|a, b| match (a.value.is_empty(), b.value.is_empty()) {
        (true, false) => std::cmp::Ordering::Greater,
        (false, true) => std::cmp::Ordering::Less,
        _ => match (
            a.value.trim().parse::<f64>().ok(),
            b.value.trim().parse::<f64>().ok(),
        ) {
            (Some(na), Some(nb)) if na.is_finite() && nb.is_finite() => na
                .partial_cmp(&nb)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.value.cmp(&b.value)),
            _ => a
                .value
                .to_lowercase()
                .cmp(&b.value.to_lowercase())
                .then_with(|| a.value.cmp(&b.value)),
        },
    });
    const MAX_FILTER_VALUES: usize = 150;
    let truncated = items.len() > MAX_FILTER_VALUES;
    if truncated {
        items.truncate(MAX_FILTER_VALUES);
    }

    Some(OfficeColumnFilterSummary {
        col,
        col_letter,
        header_label,
        header_row,
        data_row_start,
        data_row_end,
        values: items,
        truncated,
    })
}

fn cell_ranges_overlap(a: CellRange, b: CellRange) -> bool {
    let a_r1 = a.start.row.min(a.end.row);
    let a_r2 = a.start.row.max(a.end.row);
    let a_c1 = a.start.col.min(a.end.col);
    let a_c2 = a.start.col.max(a.end.col);
    let b_r1 = b.start.row.min(b.end.row);
    let b_r2 = b.start.row.max(b.end.row);
    let b_c1 = b.start.col.min(b.end.col);
    let b_c2 = b.start.col.max(b.end.col);
    a_r1 <= b_r2 && b_r1 <= a_r2 && a_c1 <= b_c2 && b_c1 <= a_c2
}

fn normalize_cf_hex_color(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('#');
    let rgb = if trimmed.len() == 8 {
        &trimmed[2..]
    } else if trimmed.len() == 6 {
        trimmed
    } else {
        return None;
    };
    rgb.bytes()
        .all(|b| b.is_ascii_hexdigit())
        .then(|| format!("#{}", rgb.to_ascii_uppercase()))
}

fn sanitize_excel_sheet_stem(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|ch| {
            if matches!(ch, '\\' | '/' | '?' | '*' | '[' | ']' | ':') {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('\'').trim();
    if trimmed.is_empty() {
        "Sheet".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn truncate_sheet_name_utf16(s: &str, max_units: usize) -> String {
    let mut used = 0_usize;
    let mut out = String::new();
    for ch in s.chars() {
        let len16 = ch.len_utf16();
        if used + len16 > max_units {
            break;
        }
        used += len16;
        out.push(ch);
    }
    out
}

fn make_unique_excel_sheet_name(
    source_name: &str,
    preferred: Option<&str>,
    existing: &[String],
) -> String {
    let taken = |candidate: &str| {
        existing.iter().any(|n| {
            n.eq_ignore_ascii_case(candidate) || n.to_lowercase() == candidate.to_lowercase()
        })
    };
    if let Some(pref) = preferred.map(str::trim).filter(|s| !s.is_empty()) {
        let clean = truncate_sheet_name_utf16(&sanitize_excel_sheet_stem(pref), 31);
        if !taken(&clean) {
            return clean;
        }
        for n in 2..1000 {
            let suffix = format!(" ({n})");
            let stem = truncate_sheet_name_utf16(&clean, 31_usize.saturating_sub(suffix.len()));
            let cand = format!("{stem}{suffix}");
            if !taken(&cand) {
                return cand;
            }
        }
    }
    let base_raw = sanitize_excel_sheet_stem(source_name);
    // Strip an existing trailing ` (N)` suffix so duplicating `Sheet1 (2)` yields `Sheet1 (3)`.
    let base = if let Some((stem, rest)) = base_raw.rsplit_once(" (")
        && let Some(num_s) = rest.strip_suffix(')')
        && !stem.trim().is_empty()
        && num_s.parse::<u32>().is_ok()
    {
        stem.to_owned()
    } else {
        base_raw
    };
    for n in 2..1000 {
        let suffix = format!(" ({n})");
        let stem = truncate_sheet_name_utf16(&base, 31_usize.saturating_sub(suffix.len()));
        let cand = format!("{stem}{suffix}");
        if !taken(&cand) {
            return cand;
        }
    }
    truncate_sheet_name_utf16(&format!("{base}_copy"), 31)
}

fn normalize_cell_is_operand(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Conditional format threshold value must not be empty");
    }
    if let Some(expr) = trimmed.strip_prefix('=') {
        let clean = expr.trim();
        if clean.is_empty() {
            return Err("Conditional format formula must not be empty");
        }
        return Ok(clean.to_owned());
    }
    if (trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2)
        || trimmed.parse::<f64>().is_ok()
        || trimmed.eq_ignore_ascii_case("TRUE")
        || trimmed.eq_ignore_ascii_case("FALSE")
        || CellRef::parse_a1(trimmed.replace('$', "").as_str()).is_ok()
    {
        return Ok(trimmed.to_owned());
    }
    Ok(format!("\"{}\"", trimmed.replace('"', "\"\"")))
}

fn compile_xlsx_conditional_rule(
    range: CellRange,
    rule_type: &str,
    operator: Option<&str>,
    formulas: &[String],
) -> Result<(String, Option<String>, Vec<String>), &'static str> {
    let top_left = format_a1(range.start.row, range.start.col);
    let abs_range = format!(
        "${}${}:${}${}",
        format_col_letters(range.start.col),
        range.start.row + 1,
        format_col_letters(range.end.col),
        range.end.row + 1
    );
    match rule_type.trim() {
        "cellIs" => {
            let op = operator
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("cellIs conditional rule requires an operator")?;
            let need = if matches!(op, "between" | "notBetween") {
                2
            } else {
                1
            };
            if formulas.len() != need {
                return Err("Wrong number of threshold values for cellIs conditional rule");
            }
            let mut out = Vec::with_capacity(need);
            for f in formulas {
                out.push(normalize_cell_is_operand(f)?);
            }
            Ok(("cellIs".to_owned(), Some(op.to_owned()), out))
        }
        "duplicateValues" => Ok((
            "expression".to_owned(),
            None,
            vec![format!(
                "AND({top_left}<>\"\",COUNTIF({abs_range},{top_left})>1)"
            )],
        )),
        "uniqueValues" => Ok((
            "expression".to_owned(),
            None,
            vec![format!(
                "AND({top_left}<>\"\",COUNTIF({abs_range},{top_left})=1)"
            )],
        )),
        "aboveAverage" => Ok((
            "expression".to_owned(),
            None,
            vec![format!(
                "AND(ISNUMBER({top_left}),{top_left}>AVERAGE({abs_range}))"
            )],
        )),
        "belowAverage" => Ok((
            "expression".to_owned(),
            None,
            vec![format!(
                "AND(ISNUMBER({top_left}),{top_left}<AVERAGE({abs_range}))"
            )],
        )),
        "containsText" | "notContainsText" => {
            let needle_raw = formulas
                .first()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .ok_or("containsText conditional rule requires non-empty search text")?;
            let unquoted = needle_raw
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(needle_raw);
            if unquoted.is_empty() {
                return Err("containsText conditional rule requires non-empty search text");
            }
            let escaped = unquoted.replace('"', "\"\"");
            let expr = if rule_type.trim() == "containsText" {
                format!("ISNUMBER(SEARCH(\"{escaped}\",{top_left}))")
            } else {
                format!("AND({top_left}<>\"\",ISERROR(SEARCH(\"{escaped}\",{top_left})))")
            };
            Ok(("expression".to_owned(), None, vec![expr]))
        }
        "expression" => {
            let raw = formulas
                .first()
                .map(|s| s.trim().trim_start_matches('=').trim())
                .filter(|s| !s.is_empty())
                .ok_or("expression conditional rule requires a formula")?;
            Ok(("expression".to_owned(), None, vec![raw.to_owned()]))
        }
        _ => Err("Unsupported conditional formatting rule_type"),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum CfNormalizedKey {
    NumberBits(u64),
    TextLower(String),
    Bool(bool),
}

fn cf_cell_value_key(val: &CellValue) -> Option<CfNormalizedKey> {
    match val {
        CellValue::Empty | CellValue::Error { .. } => None,
        CellValue::Number { value } if value.is_finite() => {
            let norm = if *value == 0.0 { 0.0 } else { *value };
            Some(CfNormalizedKey::NumberBits(norm.to_bits()))
        }
        CellValue::Text { value } if !value.is_empty() => {
            Some(CfNormalizedKey::TextLower(value.to_lowercase()))
        }
        CellValue::Bool { value } => Some(CfNormalizedKey::Bool(*value)),
        _ => None,
    }
}

#[derive(Clone, Debug)]
enum CfComparable {
    Number(f64),
    Text(String),
    Bool(bool),
    Empty,
}

fn cell_to_cf_comparable(sheet: &betteroffice_xlsx::Sheet, at: CellRef) -> CfComparable {
    match sheet.cell(at).map(|c| &c.value) {
        None | Some(CellValue::Empty) => CfComparable::Empty,
        Some(CellValue::Number { value }) => CfComparable::Number(*value),
        Some(CellValue::Text { value }) => CfComparable::Text(value.clone()),
        Some(CellValue::Bool { value }) => CfComparable::Bool(*value),
        Some(CellValue::Error { .. }) => CfComparable::Empty,
    }
}

fn resolve_cf_operand(
    raw: &str,
    sheet: &betteroffice_xlsx::Sheet,
    anchor: CellRef,
    target: CellRef,
) -> Option<CfComparable> {
    let trimmed = raw.trim().trim_start_matches('=').trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        let inner = &trimmed[1..trimmed.len() - 1].replace("\"\"", "\"");
        return Some(CfComparable::Text(inner.clone()));
    }
    if let Ok(n) = trimmed.parse::<f64>()
        && n.is_finite()
    {
        return Some(CfComparable::Number(n));
    }
    if trimmed.eq_ignore_ascii_case("TRUE") {
        return Some(CfComparable::Bool(true));
    }
    if trimmed.eq_ignore_ascii_case("FALSE") {
        return Some(CfComparable::Bool(false));
    }
    let shifted = translate_formula(trimmed, anchor, target).ok()?;
    let clean_ref = shifted.trim().replace('$', "");
    if let Ok(cref) = CellRef::parse_a1(&clean_ref) {
        return Some(cell_to_cf_comparable(sheet, cref));
    }
    None
}

fn compare_cf_values(lhs: &CfComparable, rhs: &CfComparable) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    match (lhs, rhs) {
        (CfComparable::Number(a), CfComparable::Number(b)) => a.partial_cmp(b),
        (CfComparable::Text(a), CfComparable::Text(b)) => {
            Some(a.to_lowercase().cmp(&b.to_lowercase()))
        }
        (CfComparable::Bool(a), CfComparable::Bool(b)) => Some(a.cmp(b)),
        (CfComparable::Empty, CfComparable::Text(b)) if b.is_empty() => Some(Ordering::Equal),
        (CfComparable::Text(a), CfComparable::Empty) if a.is_empty() => Some(Ordering::Equal),
        (CfComparable::Empty, CfComparable::Number(b)) if *b == 0.0 => Some(Ordering::Equal),
        _ => None,
    }
}

fn eval_cell_is_operator(
    op: &str,
    cell_val: &CfComparable,
    b0: &CfComparable,
    b1: Option<&CfComparable>,
) -> bool {
    use std::cmp::Ordering;
    if matches!(cell_val, CfComparable::Empty) && !matches!(op, "equal" | "notEqual") {
        return false;
    }
    match op {
        "greaterThan" => compare_cf_values(cell_val, b0) == Some(Ordering::Greater),
        "greaterThanOrEqual" => matches!(
            compare_cf_values(cell_val, b0),
            Some(Ordering::Greater | Ordering::Equal)
        ),
        "lessThan" => compare_cf_values(cell_val, b0) == Some(Ordering::Less),
        "lessThanOrEqual" => matches!(
            compare_cf_values(cell_val, b0),
            Some(Ordering::Less | Ordering::Equal)
        ),
        "equal" => compare_cf_values(cell_val, b0) == Some(Ordering::Equal),
        "notEqual" => compare_cf_values(cell_val, b0) != Some(Ordering::Equal),
        "between" => {
            let Some(high_raw) = b1 else {
                return false;
            };
            let (low, high) = if compare_cf_values(b0, high_raw) == Some(Ordering::Greater) {
                (high_raw, b0)
            } else {
                (b0, high_raw)
            };
            matches!(
                compare_cf_values(cell_val, low),
                Some(Ordering::Greater | Ordering::Equal)
            ) && matches!(
                compare_cf_values(cell_val, high),
                Some(Ordering::Less | Ordering::Equal)
            )
        }
        "notBetween" => {
            let Some(high_raw) = b1 else {
                return false;
            };
            !eval_cell_is_operator("between", cell_val, b0, Some(high_raw))
        }
        _ => false,
    }
}

fn extract_search_needle_from_expr(expr: &str) -> Option<(String, bool)> {
    let upper = expr.to_ascii_uppercase();
    let search_pos = upper.find("SEARCH(\"")?;
    let is_negated = upper.contains("ISERROR(") && !upper.contains("NOT(ISERROR(");
    let after_quote = &expr[search_pos + "SEARCH(\"".len()..];
    let mut needle = String::new();
    let mut chars = after_quote.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '"' {
            if chars.peek() == Some(&'"') {
                let _ = chars.next();
                needle.push('"');
            } else {
                return Some((needle, is_negated));
            }
        } else {
            needle.push(ch);
        }
    }
    None
}

fn eval_simple_binary_expression(
    expr: &str,
    sheet: &betteroffice_xlsx::Sheet,
    anchor: CellRef,
    target: CellRef,
) -> Option<bool> {
    let trimmed = expr.trim().trim_start_matches('=');
    for (token, op_name) in [
        (">=", "greaterThanOrEqual"),
        ("<=", "lessThanOrEqual"),
        ("<>", "notEqual"),
        (">", "greaterThan"),
        ("<", "lessThan"),
        ("=", "equal"),
    ] {
        // Split outside double-quoted string literals.
        let mut in_q = false;
        let bytes = trimmed.as_bytes();
        let tbytes = token.as_bytes();
        let mut idx = 0;
        while idx + tbytes.len() <= bytes.len() {
            if bytes[idx] == b'"' {
                in_q = !in_q;
                idx += 1;
                continue;
            }
            if !in_q && &bytes[idx..idx + tbytes.len()] == tbytes {
                let lhs_s = &trimmed[..idx];
                let rhs_s = &trimmed[idx + tbytes.len()..];
                let lhs = resolve_cf_operand(lhs_s, sheet, anchor, target)?;
                let rhs = resolve_cf_operand(rhs_s, sheet, anchor, target)?;
                return Some(eval_cell_is_operator(op_name, &lhs, &rhs, None));
            }
            idx += 1;
        }
    }
    None
}

fn evaluate_viewport_conditional_formats(
    workbook: &Workbook,
    sheet_id: SheetId,
    sheet: &betteroffice_xlsx::Sheet,
    row_bands: &[(u32, u32)],
    col_start: u32,
    end_col: u32,
) -> HashMap<(u32, u32), DifferentialFormat> {
    let mut out: HashMap<(u32, u32), DifferentialFormat> = HashMap::new();
    let Ok(mut rules) = workbook.conditional_formats(sheet_id) else {
        return out;
    };
    if rules.is_empty() {
        return out;
    }
    rules.sort_by_key(|r| r.priority);
    let (used_rows, used_cols) = compute_used_bounds(sheet);

    for rule in rules {
        let fmt = if rule.format != DifferentialFormat::default() {
            rule.format.clone()
        } else if let Some(dxf_id) = rule.dxf_id
            && let Some(dxf) = workbook.model().styles.dxfs.get(dxf_id as usize)
        {
            dxf.clone()
        } else {
            continue;
        };
        if fmt.fill.is_none()
            && fmt.font_color.is_none()
            && fmt.bold.is_none()
            && fmt.italic.is_none()
        {
            continue;
        }

        let sqref_ranges: Vec<CellRange> = rule
            .range
            .split_whitespace()
            .filter_map(|s| CellRange::parse_a1(s).ok())
            .map(|r| {
                CellRange::new(
                    CellRef::new(r.start.row.min(r.end.row), r.start.col.min(r.end.col)),
                    CellRef::new(r.start.row.max(r.end.row), r.start.col.max(r.end.col)),
                )
            })
            .collect();
        let Some(&first_range) = sqref_ranges.first() else {
            continue;
        };
        let anchor = first_range.start;

        // Classify whether this rule requires whole-range frequency or average statistics.
        let expr0 = rule.formulas.first().map(String::as_str).unwrap_or("");
        let expr0_upper = expr0.to_ascii_uppercase();
        let is_dup_rule = rule.rule_type == "duplicateValues"
            || (rule.rule_type == "expression"
                && expr0_upper.contains("COUNTIF(")
                && expr0_upper.ends_with(">1)"));
        let is_uniq_rule = rule.rule_type == "uniqueValues"
            || (rule.rule_type == "expression"
                && expr0_upper.contains("COUNTIF(")
                && expr0_upper.ends_with("=1)"));
        let is_above_avg = rule.rule_type == "aboveAverage"
            || (rule.rule_type == "expression" && expr0_upper.contains(">AVERAGE("));
        let is_below_avg = rule.rule_type == "expression" && expr0_upper.contains("<AVERAGE(");
        let search_needle = if matches!(
            rule.rule_type.as_str(),
            "containsText" | "notContainsText" | "expression"
        ) {
            extract_search_needle_from_expr(expr0)
        } else {
            None
        };

        let mut freq_map: HashMap<CfNormalizedKey, usize> = HashMap::new();
        let mut avg_val: Option<f64> = None;
        if (is_dup_rule || is_uniq_rule || is_above_avg || is_below_avg)
            && used_rows > 0
            && used_cols > 0
        {
            let mut sum = 0.0_f64;
            let mut num_cnt = 0_usize;
            let mut visited = 0_usize;
            'stat_scan: for sr in &sqref_ranges {
                let r_end = sr.end.row.min(used_rows.saturating_sub(1));
                let c_end = sr.end.col.min(used_cols.saturating_sub(1));
                if sr.start.row > r_end || sr.start.col > c_end {
                    continue;
                }
                for r in sr.start.row..=r_end {
                    for c in sr.start.col..=c_end {
                        visited += 1;
                        if visited > 40_000 {
                            break 'stat_scan;
                        }
                        if let Some(mc) = sheet.cell(CellRef::new(r, c)) {
                            if (is_dup_rule || is_uniq_rule)
                                && let Some(k) = cf_cell_value_key(&mc.value)
                            {
                                *freq_map.entry(k).or_insert(0) += 1;
                            }
                            if (is_above_avg || is_below_avg)
                                && let CellValue::Number { value } = mc.value
                                && value.is_finite()
                            {
                                sum += value;
                                num_cnt += 1;
                            }
                        }
                    }
                }
            }
            if num_cnt > 0 {
                avg_val = Some(sum / num_cnt as f64);
            }
        }

        for &(band_r1, band_r2) in row_bands {
            for r in band_r1..=band_r2 {
                for c in col_start..=end_col {
                    if !sqref_ranges.iter().any(|sr| {
                        r >= sr.start.row && r <= sr.end.row && c >= sr.start.col && c <= sr.end.col
                    }) {
                        continue;
                    }
                    let target = CellRef::new(r, c);
                    let matched = if rule.rule_type == "cellIs" {
                        if let Some(op_str) = rule.operator.as_deref()
                            && let Some(f0) = rule.formulas.first()
                            && let Some(b0) = resolve_cf_operand(f0, sheet, anchor, target)
                        {
                            let b1 = rule
                                .formulas
                                .get(1)
                                .and_then(|f1| resolve_cf_operand(f1, sheet, anchor, target));
                            let cur = cell_to_cf_comparable(sheet, target);
                            eval_cell_is_operator(op_str, &cur, &b0, b1.as_ref())
                        } else {
                            false
                        }
                    } else if is_dup_rule {
                        sheet
                            .cell(target)
                            .and_then(|mc| cf_cell_value_key(&mc.value))
                            .and_then(|k| freq_map.get(&k).copied())
                            .is_some_and(|cnt| cnt > 1)
                    } else if is_uniq_rule {
                        sheet
                            .cell(target)
                            .and_then(|mc| cf_cell_value_key(&mc.value))
                            .and_then(|k| freq_map.get(&k).copied())
                            .is_some_and(|cnt| cnt == 1)
                    } else if is_above_avg {
                        avg_val.is_some_and(|avg| {
                            sheet.cell(target).is_some_and(
                                |mc| matches!(mc.value, CellValue::Number { value } if value > avg),
                            )
                        })
                    } else if is_below_avg {
                        avg_val.is_some_and(|avg| {
                            sheet.cell(target).is_some_and(
                                |mc| matches!(mc.value, CellValue::Number { value } if value < avg),
                            )
                        })
                    } else if let Some((ref needle, is_negated)) = search_needle {
                        let shown = workbook
                            .cell(sheet_id, target)
                            .map(|e| e.input)
                            .unwrap_or_default();
                        let disp = match sheet.cell(target).map(|c| &c.value) {
                            Some(CellValue::Text { value }) => value.as_str(),
                            _ => shown.as_str(),
                        };
                        if disp.is_empty() {
                            false
                        } else {
                            let has = disp.to_lowercase().contains(&needle.to_lowercase());
                            if is_negated { !has } else { has }
                        }
                    } else if rule.rule_type == "containsBlanks" {
                        sheet
                            .cell(target)
                            .is_none_or(|mc| matches!(mc.value, CellValue::Empty))
                    } else if rule.rule_type == "notContainsBlanks" {
                        sheet
                            .cell(target)
                            .is_some_and(|mc| !matches!(mc.value, CellValue::Empty))
                    } else if rule.rule_type == "expression" && !expr0.is_empty() {
                        eval_simple_binary_expression(expr0, sheet, anchor, target).unwrap_or(false)
                    } else {
                        false
                    };

                    if matched {
                        let entry = out.entry((r, c)).or_default();
                        if entry.fill.is_none() {
                            entry.fill.clone_from(&fmt.fill);
                        }
                        if entry.font_color.is_none() {
                            entry.font_color.clone_from(&fmt.font_color);
                        }
                        if entry.bold.is_none() {
                            entry.bold = fmt.bold;
                        }
                        if entry.italic.is_none() {
                            entry.italic = fmt.italic;
                        }
                    }
                }
            }
        }
    }
    out
}
