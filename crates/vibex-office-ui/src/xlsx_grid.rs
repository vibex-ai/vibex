//! Persistent 2D virtualized XLSX / ODS spreadsheet stage (`xlsx_grid.rs`).
//!
//! Mounts a single persistent `nsh_base::data_table::data_table()` bound
//! reactively to `Memo<Arc<OfficeUiSnapshot>>` so cell selection, scroll
//! offsets, keyboard focus, and column resizes never reset across edits or
//! selection updates. Styles all headless `DataTableStyles` parts (grid
//! hairlines, active `2 px` cell focus ring, multi-cell range fill & outline,
//! and highlighted row/column headers), and supports standard spreadsheet
//! keyboard navigation (`Enter` commits & steps down, `Tab` commits & steps
//! right, direct typing / `F2` / double-click edits in place, `Escape` cancels,
//! and `Delete`/`Backspace` clears range).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use nsh_base::{
    button,
    data_table::{
        ColumnFixed, DataTable, DataTableAlign, DataTableApi, DataTableCell, DataTableCellClass,
        DataTableCellPosition, DataTableCellRange, DataTableColumn, DataTableEvent,
        DataTableHeaderCell, DataTableRange, DataTableRows, DataTableSelection, DataTableStyles,
        DataTableTarget, data_table,
    },
    input,
    text_view::PartStyle,
};
use nsh_core::{
    Cursor,
    element::{Style, StyleRefinement},
    keymap::Modifiers as KeyModifiers,
    prelude::*,
};
use vibex_core::{
    OfficeCellValueKind, OfficeDocumentSnapshot, OfficeEditOperation, OfficeProposalStatus,
    OfficeSheetViewport, clamp_xlsx_viewport_dimensions,
};
use vibex_nsh_ui::{NshThemePalette, empty_state, icon_btn, icons, primary_btn};

use crate::{
    bridge::{
        OfficeBridge, OfficeInteractionMode, OfficeReviewNote, OfficeUiCommand, OfficeUiSnapshot,
        PtrEqArc, anchors_overlap, parse_a1_cell_zero_based, parse_a1_range_zero_based,
    },
    docx_stage::{flow_review_badge, mini_bar_btn},
    status_bar::OfficeDockPopover,
    theme::{
        FLOATING_BOTTOM_CLEARANCE_PX, FORMULA_BAR_HEIGHT_PX, NAVIGATOR_WIDTH_PX, OfficeTheme,
        REVIEW_DRAWER_WIDTH_PX,
    },
};

const HEADER_HEIGHT_PX: f32 = 26.0;
const HANDLE_HALF_HIT_PX: f32 = 6.0;
const MIN_COL_WIDTH_PX: f32 = 32.0;
const MAX_COL_WIDTH_PX: f32 = 1200.0;
const FIT_COL_PADDING_PX: f32 = 20.0;
const LIVE_RESIZE_FRAME_MS: u64 = 16;
const DOUBLE_TAP_MS: u64 = 500;
const RESIZE_MOVE_SLOP_PX: f32 = 4.5;

fn part_style(build: impl FnOnce(StyleRefinement) -> StyleRefinement) -> PartStyle {
    PartStyle(Style::from(build(StyleRefinement::default())))
}

#[derive(Clone)]
struct CellBadgeStyle {
    is_numeric: bool,
    bold: bool,
    italic: bool,
    underline: bool,
    strikethrough: bool,
    has_hyperlink: bool,
    has_comment: bool,
    has_validation: bool,
    fill_color: Option<Hsla>,
    text_color: Option<Hsla>,
    has_pending: bool,
    note_num: Option<usize>,
}

#[derive(Clone, PartialEq)]
struct FrozenRowCellView {
    display_value: SharedString,
    raw_or_formula: Option<String>,
    is_numeric: bool,
    bold: bool,
    italic: bool,
    horizontal_align: Option<String>,
    fill_color: Option<Hsla>,
    text_color: Option<Hsla>,
}

type CellMetaMap = HashMap<(u32, u32), (String, Option<String>)>;

/// Bidirectional O(log H) mapping between dense visual `DataTable` row indices
/// (`0..visible_total_rows`) and authentic Excel 0-based row indices whenever a
/// worksheet has manually hidden or column-filtered rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibleRowMapping {
    hidden_rows: Vec<u32>,
    pub visible_total_rows: u32,
    pub visual_data_start: u32,
    pub window_excel_rows: Vec<u32>,
    pub pinned_excel_rows: Vec<u32>,
}

impl VisibleRowMapping {
    pub fn new(
        total_excel_rows: u32,
        excel_row_start: u32,
        row_count_window: u32,
        frozen_rows: u32,
        mut hidden_rows: Vec<u32>,
    ) -> Self {
        hidden_rows.sort_unstable();
        hidden_rows.dedup();
        let pinned_cap = frozen_rows.min(20);
        if hidden_rows.is_empty() {
            let visible_total_rows = total_excel_rows
                .max(excel_row_start.saturating_add(row_count_window))
                .max(1);
            let window_excel_rows =
                (excel_row_start..excel_row_start.saturating_add(row_count_window)).collect();
            let pinned_excel_rows = (0..pinned_cap).collect();
            return Self {
                hidden_rows,
                visible_total_rows,
                visual_data_start: excel_row_start,
                window_excel_rows,
                pinned_excel_rows,
            };
        }

        let hidden_before_start = hidden_rows.partition_point(|&h| h < excel_row_start) as u32;
        let visual_data_start = excel_row_start.saturating_sub(hidden_before_start);
        let hidden_in_total = hidden_rows.partition_point(|&h| h < total_excel_rows) as u32;
        let visible_total_rows = total_excel_rows
            .saturating_sub(hidden_in_total)
            .max(visual_data_start.saturating_add(row_count_window))
            .max(1);

        let mut mapping = Self {
            hidden_rows,
            visible_total_rows,
            visual_data_start,
            window_excel_rows: Vec::with_capacity(row_count_window as usize),
            pinned_excel_rows: Vec::with_capacity(pinned_cap as usize),
        };
        for offset in 0..row_count_window {
            mapping
                .window_excel_rows
                .push(mapping.visual_to_excel(visual_data_start.saturating_add(offset)));
        }
        for r in 0..pinned_cap {
            if !mapping.is_row_hidden(r) {
                mapping.pinned_excel_rows.push(r);
            }
        }
        mapping
    }

    pub fn has_hidden_rows(&self) -> bool {
        !self.hidden_rows.is_empty()
    }

    pub fn is_row_hidden(&self, excel_r: u32) -> bool {
        !self.hidden_rows.is_empty() && self.hidden_rows.binary_search(&excel_r).is_ok()
    }

    pub fn count_hidden_before(&self, excel_r: u32) -> u32 {
        if self.hidden_rows.is_empty() {
            return 0;
        }
        self.hidden_rows.partition_point(|&h| h < excel_r) as u32
    }

    pub fn excel_to_visual_exact(&self, excel_r: u32) -> Option<u32> {
        if self.hidden_rows.is_empty() {
            return Some(excel_r);
        }
        if self.is_row_hidden(excel_r) {
            return None;
        }
        Some(excel_r.saturating_sub(self.count_hidden_before(excel_r)))
    }

    pub fn excel_to_visual_floor(&self, excel_r: u32) -> u32 {
        if self.hidden_rows.is_empty() {
            return excel_r;
        }
        excel_r
            .saturating_sub(self.count_hidden_before(excel_r))
            .min(self.visible_total_rows.saturating_sub(1))
    }

    /// Maps an inclusive Excel row range `r1..=r2` to the inclusive visual row
    /// range of all visible rows inside it, returning `None` when every row in
    /// `r1..=r2` is hidden.
    pub fn excel_range_to_visual(&self, r1: u32, r2: u32) -> Option<(u32, u32)> {
        if self.hidden_rows.is_empty() {
            return Some((r1, r2));
        }
        let lo = r1.min(r2);
        let hi = r1.max(r2);
        let vis_before_lo = lo.saturating_sub(self.count_hidden_before(lo));
        let vis_upto_hi = hi
            .saturating_add(1)
            .saturating_sub(self.count_hidden_before(hi.saturating_add(1)));
        if vis_upto_hi <= vis_before_lo {
            None
        } else {
            Some((vis_before_lo, vis_upto_hi - 1))
        }
    }

    /// Maps a visual `DataTable` 0-based row index to its authentic Excel 0-based
    /// row index in O(log H) time.
    pub fn visual_to_excel(&self, visual_r: u32) -> u32 {
        if self.hidden_rows.is_empty() {
            return visual_r;
        }
        let mut lo = 0usize;
        let mut hi = self.hidden_rows.len();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let vis_before = self.hidden_rows[mid].saturating_sub(mid as u32);
            if vis_before <= visual_r {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        visual_r.saturating_add(lo as u32)
    }

    pub fn next_visible_excel_row(&self, excel_r: u32) -> u32 {
        let mut next = excel_r.saturating_add(1);
        while next < XLSX_MAX_ROW_INDEX && self.is_row_hidden(next) {
            next = next.saturating_add(1);
        }
        next
    }
}

#[derive(Clone)]
struct PreparedViewportGrid {
    doc_version: String,
    sheet_index: usize,
    sheet_name: String,
    row_start: u32,
    col_start: u32,
    row_count_window: u32,
    col_count: u32,
    total_rows: u32,
    total_cols: u32,
    frozen_rows: u32,
    frozen_cols: u32,
    zoom_scale: f32,
    row_h: f32,
    font_pt: f32,
    editable_doc: bool,
    can_edit: bool,
    columns: Vec<DataTableColumn>,
    badge_cols: Vec<bool>,
    cell_classes: Vec<DataTableCellClass>,
    rows: DataTableRows,
    cell_meta: Arc<CellMetaMap>,
    badge_map: Arc<HashMap<(u32, u32), CellBadgeStyle>>,
    pinned_row_cells: Arc<HashMap<(u32, u32), FrozenRowCellView>>,
    multi_col_merged: Arc<HashSet<(u32, u32)>>,
    row_mapping: Arc<VisibleRowMapping>,
    hidden_cols: Arc<HashSet<u32>>,
    row_heights_pt: Arc<Vec<f32>>,
}

impl PartialEq for PreparedViewportGrid {
    fn eq(&self, other: &Self) -> bool {
        self.doc_version == other.doc_version
            && self.sheet_index == other.sheet_index
            && self.row_start == other.row_start
            && self.col_start == other.col_start
            && self.row_count_window == other.row_count_window
            && self.col_count == other.col_count
            && self.total_rows == other.total_rows
            && self.total_cols == other.total_cols
            && self.frozen_rows == other.frozen_rows
            && self.frozen_cols == other.frozen_cols
            && (self.zoom_scale - other.zoom_scale).abs() < 0.001
            && (self.row_h - other.row_h).abs() < 0.01
            && (self.font_pt - other.font_pt).abs() < 0.01
            && self.editable_doc == other.editable_doc
            && self.can_edit == other.can_edit
            && self.badge_cols == other.badge_cols
            && self.cell_classes == other.cell_classes
            && Arc::ptr_eq(&self.cell_meta, &other.cell_meta)
            && Arc::ptr_eq(&self.badge_map, &other.badge_map)
            && Arc::ptr_eq(&self.pinned_row_cells, &other.pinned_row_cells)
            && Arc::ptr_eq(&self.multi_col_merged, &other.multi_col_merged)
            && self.row_mapping == other.row_mapping
            && self.hidden_cols == other.hidden_cols
            && Arc::ptr_eq(&self.row_heights_pt, &other.row_heights_pt)
    }
}

/// O(1)-comparable projection of [`OfficeUiSnapshot`] containing only the
/// fields read by [`prepare_grid_from_inputs`].
///
/// High-frequency non-structural updates (`selection`, `xlsx_selection_stats`,
/// `navigator_open`, `review_drawer_open`, `status_notice`, `busy`, etc.) keep
/// `PreparedGridInputs` equal via `PtrEqArc` pointer identity, allowing the
/// reactive memo graph to skip full grid rebuilds and downstream `DataTable`
/// invalidations completely.
#[derive(Clone, PartialEq)]
struct PreparedGridInputs {
    document: Option<PtrEqArc<OfficeDocumentSnapshot>>,
    xlsx_viewport: Option<PtrEqArc<OfficeSheetViewport>>,
    review_notes: PtrEqArc<[OfficeReviewNote]>,
    zoom_percent: u16,
    interaction_mode: OfficeInteractionMode,
    dark_mode: bool,
    theme_palette: Option<NshThemePalette>,
}

impl PreparedGridInputs {
    fn from_snapshot(snap: &OfficeUiSnapshot) -> Self {
        Self {
            document: snap.document.clone(),
            xlsx_viewport: snap.xlsx_viewport.clone(),
            review_notes: snap.review_notes.clone(),
            zoom_percent: snap.zoom_percent,
            interaction_mode: snap.interaction_mode,
            dark_mode: snap.dark_mode,
            theme_palette: snap.theme_palette,
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn prepare_grid_from_snapshot(snap: &OfficeUiSnapshot) -> Option<PreparedViewportGrid> {
    prepare_grid_from_inputs(&PreparedGridInputs::from_snapshot(snap))
}

fn prepare_grid_from_inputs(inputs: &PreparedGridInputs) -> Option<PreparedViewportGrid> {
    let doc = inputs.document.as_ref()?;
    let vp: &OfficeSheetViewport = inputs.xlsx_viewport.as_ref()?;
    let theme = OfficeTheme::from_palette_or_mode(inputs.theme_palette, inputs.dark_mode);
    let base = theme.base;
    let zoom_scale = (inputs.zoom_percent.clamp(70, 200) as f32) / 100.0;
    let col_count = vp.col_count.clamp(1, 64);
    let row_count_window = vp.row_count.clamp(1, 250);
    let total_rows = vp.total_rows.max(vp.row_start + row_count_window).max(60);
    let total_cols = vp.total_cols.max(vp.col_start + col_count).max(26);
    let editable_doc = doc.access_mode.allows_in_place_save();
    let can_edit = inputs.interaction_mode == OfficeInteractionMode::Edit && editable_doc;

    let row_mapping = Arc::new(VisibleRowMapping::new(
        total_rows,
        vp.row_start,
        row_count_window,
        vp.frozen_rows,
        vp.hidden_rows.clone(),
    ));
    let hidden_cols: Arc<HashSet<u32>> = Arc::new(vp.hidden_cols.iter().copied().collect());
    let visual_window_start = row_mapping.visual_data_start;
    let visual_window_end = visual_window_start.saturating_add(row_count_window);

    let mut cell_lookup: HashMap<(u32, u32), &vibex_core::OfficeViewportCell> =
        HashMap::with_capacity(vp.cells.len());
    let mut badge_map: HashMap<(u32, u32), CellBadgeStyle> = HashMap::new();
    let mut badge_cols = vec![false; col_count as usize];
    let mut meta_map: HashMap<(u32, u32), (String, Option<String>)> =
        HashMap::with_capacity(vp.cells.len());
    let mut pinned_row_cells: HashMap<(u32, u32), FrozenRowCellView> = HashMap::new();
    let mut multi_col_merged: HashSet<(u32, u32)> = HashSet::new();
    let mut numeric_votes = vec![0usize; col_count as usize];
    let mut non_empty_votes = vec![0usize; col_count as usize];
    let pinned_cap = vp.frozen_rows.min(20);

    for cell in &vp.cells {
        let raw = cell
            .formula
            .as_ref()
            .map(|f| {
                if f.starts_with('=') {
                    f.clone()
                } else {
                    format!("={f}")
                }
            })
            .or_else(|| (!cell.raw_input.is_empty()).then(|| cell.raw_input.clone()))
            .or_else(|| (!cell.display_value.is_empty()).then(|| cell.display_value.clone()));
        meta_map.insert(
            (cell.row, cell.col),
            (cell.display_value.clone(), raw.clone()),
        );

        if let Some((r_span, c_span)) = cell.merge_span
            && c_span > 1
        {
            for mr in cell.row..cell.row.saturating_add(r_span) {
                for mc in cell.col..cell.col.saturating_add(c_span) {
                    multi_col_merged.insert((mr, mc));
                }
            }
        }

        if cell.row < pinned_cap && !row_mapping.is_row_hidden(cell.row) {
            let fill_hsla = cell
                .fill_color
                .as_deref()
                .and_then(|hex| parse_hex_color(hex, base.dark, true));
            let fg_hsla = cell
                .text_color
                .as_deref()
                .and_then(|hex| parse_hex_color(hex, base.dark, false));
            pinned_row_cells.insert(
                (cell.row, cell.col),
                FrozenRowCellView {
                    display_value: SharedString::from(cell.display_value.clone()),
                    raw_or_formula: raw,
                    is_numeric: cell.value_kind == OfficeCellValueKind::Number,
                    bold: cell.bold,
                    italic: cell.italic,
                    horizontal_align: cell.horizontal_align.clone(),
                    fill_color: fill_hsla,
                    text_color: fg_hsla,
                },
            );
        }

        if cell.col >= vp.col_start
            && let Some(vis_r) = row_mapping.excel_to_visual_exact(cell.row)
            && vis_r >= visual_window_start
            && vis_r < visual_window_end
        {
            let lr = vis_r - visual_window_start;
            let lc = cell.col - vp.col_start;
            if lc < col_count {
                cell_lookup.insert((lr, lc), cell);
                if cell.value_kind != OfficeCellValueKind::Empty {
                    non_empty_votes[lc as usize] += 1;
                    if cell.value_kind == OfficeCellValueKind::Number {
                        numeric_votes[lc as usize] += 1;
                    }
                }
            }
        }
    }

    let is_numeric_cols: Vec<bool> = (0..col_count as usize)
        .map(|lc| non_empty_votes[lc] > 0 && numeric_votes[lc] * 2 >= non_empty_votes[lc])
        .collect();

    let has_any_pending_proposals = doc
        .proposals
        .iter()
        .any(|p| p.status == OfficeProposalStatus::Pending);
    let has_any_review_notes = !inputs.review_notes.is_empty();
    let check_anchors = has_any_pending_proposals || has_any_review_notes;

    let mut cell_classes: Vec<DataTableCellClass> = Vec::new();
    for cell in &vp.cells {
        if cell.col < vp.col_start {
            continue;
        }
        let Some(vis_r) = row_mapping.excel_to_visual_exact(cell.row) else {
            continue;
        };
        if vis_r < visual_window_start || vis_r >= visual_window_end {
            continue;
        }
        let lc = cell.col - vp.col_start;
        if lc >= col_count {
            continue;
        }

        let (has_pending, note_num) = if check_anchors {
            let full_anchor = format!(
                "{}!{}{}",
                vp.sheet_name,
                col_index_to_letters(cell.col),
                cell.row + 1
            );
            let has_pending = has_any_pending_proposals
                && doc.proposals.iter().any(|p| {
                    p.status == OfficeProposalStatus::Pending
                        && p.hunks
                            .iter()
                            .any(|h| anchors_overlap(&h.anchor, &full_anchor))
                });
            let note_num = if has_any_review_notes {
                inputs
                    .review_notes
                    .iter()
                    .position(|n| anchors_overlap(&n.anchor, &full_anchor))
                    .map(|idx| idx + 1)
            } else {
                None
            };
            (has_pending, note_num)
        } else {
            (false, None)
        };
        let has_comment = cell.comment.is_some();
        let has_validation = cell.validation_options.is_some();

        if has_pending || note_num.is_some() || has_comment || has_validation {
            badge_cols[lc as usize] = true;
        }

        let fill_hsla = cell
            .fill_color
            .as_deref()
            .and_then(|hex| parse_hex_color(hex, base.dark, true));
        let fg_hsla = cell
            .text_color
            .as_deref()
            .and_then(|hex| parse_hex_color(hex, base.dark, false));

        if has_pending
            || note_num.is_some()
            || has_comment
            || has_validation
            || cell.bold
            || cell.italic
            || cell.underline
            || cell.strikethrough
            || cell.hyperlink.is_some()
            || fill_hsla.is_some()
            || fg_hsla.is_some()
            || cell.value_kind == OfficeCellValueKind::Number
        {
            // Keep rich style metadata available for any cell inside a badge column.
            if has_pending || note_num.is_some() || has_comment || has_validation {
                badge_map.insert(
                    (cell.row, cell.col),
                    CellBadgeStyle {
                        is_numeric: cell.value_kind == OfficeCellValueKind::Number,
                        bold: cell.bold,
                        italic: cell.italic,
                        underline: cell.underline,
                        strikethrough: cell.strikethrough,
                        has_hyperlink: cell.hyperlink.is_some(),
                        has_comment,
                        has_validation,
                        fill_color: fill_hsla,
                        text_color: fg_hsla,
                        has_pending,
                        note_num,
                    },
                );
            }
        }

        // Build zero-custom-renderer native Tailwind classes for cell typography & fill!
        let mut cls_parts: Vec<String> = Vec::new();
        if cell.bold {
            cls_parts.push("font-semibold".to_owned());
        }
        if cell.italic {
            cls_parts.push("italic".to_owned());
        }
        if cell.underline || cell.hyperlink.is_some() {
            cls_parts.push("underline".to_owned());
        }
        if cell.strikethrough {
            cls_parts.push("line-through".to_owned());
        }
        if cell.value_kind == OfficeCellValueKind::Number && !is_numeric_cols[lc as usize] {
            cls_parts.push("tabular-nums".to_owned());
            cls_parts.push("text-right".to_owned());
        }
        if let Some(fill_cls) = cell
            .fill_color
            .as_deref()
            .and_then(|hex| format_tailwind_hex_class(hex, base.dark, true))
        {
            cls_parts.push(fill_cls);
        }
        if let Some(fg_cls) = cell
            .text_color
            .as_deref()
            .and_then(|hex| format_tailwind_hex_class(hex, base.dark, false))
            .or_else(|| {
                cell.hyperlink
                    .is_some()
                    .then(|| format_tailwind_hex_class("#2563EB", base.dark, false))
                    .flatten()
            })
        {
            cls_parts.push(fg_cls);
        }
        if !cls_parts.is_empty() {
            let mut entry = DataTableCellClass::default();
            entry.row = vis_r;
            entry.column = lc;
            entry.class = SharedString::from(cls_parts.join(" "));
            cell_classes.push(entry);
        }
    }
    // Second pass: if a column was promoted to `badge_cols` due to a proposal/note badge on
    // another row, populate `badge_map` for styled sibling cells in that same column too.
    if badge_cols.iter().any(|&b| b) {
        for cell in &vp.cells {
            if cell.col < vp.col_start {
                continue;
            }
            let lc = (cell.col - vp.col_start) as usize;
            if lc >= badge_cols.len() || !badge_cols[lc] {
                continue;
            }
            if badge_map.contains_key(&(cell.row, cell.col)) {
                continue;
            }
            let fill_hsla = cell
                .fill_color
                .as_deref()
                .and_then(|hex| parse_hex_color(hex, base.dark, true));
            let fg_hsla = cell
                .text_color
                .as_deref()
                .and_then(|hex| parse_hex_color(hex, base.dark, false));
            if cell.bold
                || cell.italic
                || cell.underline
                || cell.strikethrough
                || cell.hyperlink.is_some()
                || cell.value_kind == OfficeCellValueKind::Number
                || fill_hsla.is_some()
                || fg_hsla.is_some()
            {
                badge_map.insert(
                    (cell.row, cell.col),
                    CellBadgeStyle {
                        is_numeric: cell.value_kind == OfficeCellValueKind::Number,
                        bold: cell.bold,
                        italic: cell.italic,
                        underline: cell.underline,
                        strikethrough: cell.strikethrough,
                        has_hyperlink: cell.hyperlink.is_some(),
                        has_comment: cell.comment.is_some(),
                        has_validation: cell.validation_options.is_some(),
                        fill_color: fill_hsla,
                        text_color: fg_hsla,
                        has_pending: false,
                        note_num: None,
                    },
                );
            }
        }
    }

    let mut columns = Vec::with_capacity(col_count as usize);
    let mut rows_builder = DataTableRows::new(row_count_window as usize);

    for lc in 0..col_count {
        let abs_col = vp.col_start + lc;
        let col_letter = col_index_to_letters(abs_col);
        let key = format!("c{abs_col}");
        let is_hidden_col = hidden_cols.contains(&abs_col);
        let width_pt = (vp
            .column_widths_pt
            .get(lc as usize)
            .copied()
            .unwrap_or(104.0)
            * zoom_scale)
            .clamp(MIN_COL_WIDTH_PX, MAX_COL_WIDTH_PX);
        let is_numeric_col = is_numeric_cols[lc as usize];
        let has_badge = badge_cols[lc as usize];

        let mut col_def = DataTableColumn::default();
        col_def.key = SharedString::from(key.clone());
        col_def.title = Some(SharedString::from(col_letter));
        col_def.hidden = is_hidden_col;
        col_def.width = Some(Points(width_pt));
        col_def.min_width = Some(Points(MIN_COL_WIDTH_PX));
        col_def.max_width = Some(Points(MAX_COL_WIDTH_PX));
        col_def.fit_padding = Some(Points(FIT_COL_PADDING_PX));
        col_def.align = if is_numeric_col {
            DataTableAlign::End
        } else {
            DataTableAlign::Start
        };
        col_def.movable = Some(false);
        col_def.resizable = Some(false);
        if !has_badge {
            col_def.cell_class = Some(SharedString::from(if is_numeric_col {
                "px-2 tabular-nums"
            } else {
                "px-2"
            }));
        }
        if abs_col < vp.frozen_cols {
            col_def.fixed = ColumnFixed::Left;
        }
        columns.push(col_def);

        let mut col_texts = Vec::with_capacity(row_count_window as usize);
        for lr in 0..row_count_window {
            let val = cell_lookup
                .get(&(lr, lc))
                .map(|c| c.display_value.as_str())
                .unwrap_or("");
            col_texts.push(val);
        }
        rows_builder = rows_builder.texts(&key, col_texts);
    }

    let row_h = (27.0 * zoom_scale).clamp(22.0, 42.0);
    let font_pt = (12.0 * zoom_scale).clamp(10.5, 18.0);

    Some(PreparedViewportGrid {
        doc_version: vp.doc_version.clone(),
        sheet_index: vp.sheet_index,
        sheet_name: vp.sheet_name.clone(),
        row_start: vp.row_start,
        col_start: vp.col_start,
        row_count_window,
        col_count,
        total_rows,
        total_cols,
        frozen_rows: vp.frozen_rows,
        frozen_cols: vp.frozen_cols,
        zoom_scale,
        row_h,
        font_pt,
        editable_doc,
        can_edit,
        columns,
        badge_cols,
        cell_classes,
        rows: rows_builder,
        cell_meta: Arc::new(meta_map),
        badge_map: Arc::new(badge_map),
        pinned_row_cells: Arc::new(pinned_row_cells),
        multi_col_merged: Arc::new(multi_col_merged),
        row_mapping,
        hidden_cols,
        row_heights_pt: Arc::new(vp.row_heights_pt.clone()),
    })
}

fn build_spreadsheet_styles(theme: OfficeTheme) -> DataTableStyles {
    let base = theme.base;
    let active_cell_tint =
        vibex_nsh_ui::with_alpha(base.primary, if base.dark { 0.14 } else { 0.08 });
    let mut styles = DataTableStyles::default();
    styles.root = Some(part_style(|s| s.bg(base.canvas_bg)));
    styles.header = Some(part_style(|s| {
        s.bg(theme.sub_well_bg)
            .border_b_1()
            .border_color(base.card_border)
    }));
    styles.header_cell = Some(part_style(|s| {
        s.px(px(8.0))
            .bg(theme.sub_well_bg)
            .border_r_1()
            .border_color(base.divider_border)
            .text_color(base.fg_secondary)
            .font_weight(FontWeight::SEMIBOLD)
    }));
    styles.header_cell_selected = Some(part_style(|s| {
        s.bg(theme.selection_wash)
            .text_color(base.primary)
            .font_weight(FontWeight::BOLD)
    }));
    styles.row_header = Some(part_style(|s| {
        s.bg(theme.sub_well_bg)
            .border_r_1()
            .border_b_1()
            .border_color(base.divider_border)
            .text_color(base.fg_muted)
    }));
    styles.row_header_highlighted = Some(part_style(|s| {
        s.bg(theme.selection_wash)
            .text_color(base.primary)
            .font_weight(FontWeight::BOLD)
    }));
    styles.row_header_corner = Some(part_style(|s| {
        s.bg(theme.sub_well_bg)
            .border_r_1()
            .border_b_1()
            .border_color(base.card_border)
    }));
    styles.cell = Some(part_style(|s| {
        s.border_r_1()
            .border_b_1()
            .border_color(base.divider_border)
            .text_color(base.fg)
    }));
    styles.cell_selected = Some(part_style(|s| {
        s.bg(active_cell_tint).border_2().border_color(base.primary)
    }));
    styles.cell_column_selected = Some(part_style(|s| s.bg(theme.selection_wash)));
    styles.row_selected = Some(part_style(|s| s.bg(theme.selection_wash)));
    styles.selection_fill = Some(part_style(|s| s.bg(theme.selection_wash)));
    styles.selection_outline = Some(part_style(|s| s.border_2().border_color(base.primary)));
    styles.fixed_edge = Some(part_style(|s| s.bg(base.card_border)));
    styles
}

/// Maps an A1 selection anchor (`Sheet1!B3` or `Sheet1!B3:D8`) into a controlled
/// [`DataTableSelection`] relative to `col_start` so external jumps, `Enter`
/// (step down), and `Tab` (step right) update the active selection ring in place.
pub fn map_anchor_to_table_selection(
    anchor: &str,
    col_start: u32,
    col_count: u32,
) -> Option<DataTableSelection> {
    map_anchor_to_table_selection_with_mapping(anchor, col_start, col_count, None)
}

pub fn map_anchor_to_table_selection_with_mapping(
    anchor: &str,
    col_start: u32,
    col_count: u32,
    row_mapping: Option<&VisibleRowMapping>,
) -> Option<DataTableSelection> {
    let (r1, c1, r2, c2) = parse_a1_range_zero_based(anchor)?;
    let col_end = col_start.saturating_add(col_count);
    if c2 < col_start || c1 >= col_end {
        return None;
    }
    let lc1 = c1.max(col_start) - col_start;
    let lc2 = c2.min(col_end.saturating_sub(1)) - col_start;

    let (vr1, vr2) = match row_mapping {
        Some(m) if m.has_hidden_rows() => m.excel_range_to_visual(r1, r2)?,
        _ => (r1, r2),
    };

    let mut sel = DataTableSelection::default();
    sel.row = Some(vr1);
    sel.column = Some(lc1);
    if vr1 != vr2 || lc1 != lc2 {
        sel.range = Some(DataTableCellRange::new(
            DataTableCellPosition::new(vr1, lc1),
            DataTableCellPosition::new(vr2, lc2),
        ));
    }
    Some(sel)
}

/// Indicates where keyboard focus belongs for an active spreadsheet cell edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XlsxEditFocusOrigin {
    /// Editing directly inside the cell grid overlay (direct typing, double-click, or `F2`).
    InCell,
    /// Editing inside the top `fx` formula bar.
    FormulaBar,
}

/// Controls how opening a cell editor seeds the initial draft and caret offset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CellEditSeedMode {
    /// Double-click / `F2` / formula bar focus: keep existing cell content and
    /// place the caret at the end.
    ExistingContent,
    /// Excel-style direct typing on a selected cell: preserve `initial_value`
    /// for `Escape` rollback and change detection, replace the draft with the
    /// newly typed character(s), and place the caret right after them.
    ReplaceWithTyped(String),
}

/// Computes `(initial_value, initial_draft, seed_caret_utf16)` for a newly
/// activated cell edit.
pub fn compute_cell_edit_seed(
    existing_cell_value: String,
    mode: CellEditSeedMode,
) -> (String, String, u32) {
    match mode {
        CellEditSeedMode::ExistingContent => {
            let caret = existing_cell_value.encode_utf16().count() as u32;
            let draft = existing_cell_value.clone();
            (existing_cell_value, draft, caret)
        }
        CellEditSeedMode::ReplaceWithTyped(typed) => {
            let caret = typed.encode_utf16().count() as u32;
            (existing_cell_value, typed, caret)
        }
    }
}

/// Classifies whether a `KeyDown` event bubbling from the focused spreadsheet
/// grid should immediately begin Excel-style direct cell editing.
///
/// Excludes active IME composition, `Cmd`/`Ctrl`/`Alt` shortcut chords
/// (allowing `AltGr`), multi-character named keys (`"Enter"`, `"ArrowDown"`,
/// `"Backspace"`, `"F2"`, etc.), control characters, bare Space (`" "`), and
/// the reserved `[` / `]` floating-island toggle keys.
pub fn classify_direct_cell_typing_key(
    key: &str,
    modifiers: KeyModifiers,
    is_composing: bool,
) -> Option<String> {
    if is_composing
        || modifiers.cmd
        || (modifiers.ctrl && !modifiers.alt_graph)
        || (modifiers.alt && !modifiers.alt_graph)
    {
        return None;
    }
    let mut chars = key.chars();
    let ch = chars.next()?;
    if chars.next().is_some() || ch.is_control() || matches!(ch, ' ' | '[' | ']') {
        return None;
    }
    Some(ch.to_string())
}

const XLSX_MAX_ROW_INDEX: u32 = 1_048_575;
const XLSX_MAX_COL_INDEX: u32 = 16_383;
const XLSX_INTERACTIVE_PASTE_CELL_BUDGET: usize = 10_000;

fn try_parse_gfm_pipe_table(stripped: &str) -> Option<Vec<Vec<String>>> {
    if stripped.contains('\t') {
        return None;
    }
    let lines: Vec<&str> = stripped.lines().map(str::trim).collect();
    if lines.len() < 2 {
        return None;
    }
    if !lines
        .iter()
        .all(|line| line.starts_with('|') && line.ends_with('|') && line.len() >= 3)
    {
        return None;
    }
    let split_pipe_row = |line: &str| -> Vec<String> {
        let inner = &line[1..line.len() - 1];
        inner
            .split('|')
            .map(|cell| cell.trim().to_owned())
            .collect()
    };
    let sep_cells = split_pipe_row(lines[1]);
    if sep_cells.is_empty()
        || !sep_cells.iter().all(|cell| {
            let core = cell.trim_start_matches(':').trim_end_matches(':');
            core.len() >= 3 && core.chars().all(|c| c == '-')
        })
    {
        return None;
    }
    let mut rows = Vec::with_capacity(lines.len() - 1);
    for (idx, line) in lines.iter().enumerate() {
        if idx == 1 {
            continue;
        }
        rows.push(split_pipe_row(line));
    }
    let max_cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if rows.is_empty() || max_cols == 0 {
        return None;
    }
    for row in &mut rows {
        row.resize(max_cols, String::new());
    }
    Some(rows)
}

/// Parses clipboard plain text / TSV / Excel RFC-4180 quoted tabular cells /
/// strict GFM Markdown pipe tables into a rectangular `rows x cols` cell-input
/// matrix suitable for [`OfficeEditOperation::XlsxSetRangeInputs`].
///
/// Strips at most one trailing line ending (`\r\n`, `\n`, or `\r`) so spreadsheet
/// copies that terminate each row with a newline do not append an extra blank row.
pub fn parse_clipboard_tabular_matrix(raw: &str) -> Option<Vec<Vec<String>>> {
    if raw.is_empty() {
        return None;
    }
    let stripped = raw
        .strip_suffix("\r\n")
        .or_else(|| raw.strip_suffix('\n'))
        .or_else(|| raw.strip_suffix('\r'))
        .unwrap_or(raw);
    if stripped.is_empty() {
        return None;
    }
    if let Some(md_rows) = try_parse_gfm_pipe_table(stripped) {
        return Some(md_rows);
    }

    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut field_started_quoted = false;
    let mut chars = stripped.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    let _ = chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else if ch == '\r' {
                if chars.peek() == Some(&'\n') {
                    let _ = chars.next();
                }
                field.push('\n');
            } else {
                field.push(ch);
            }
        } else if ch == '"' && field.is_empty() && !field_started_quoted {
            in_quotes = true;
            field_started_quoted = true;
        } else if ch == '\t' {
            current_row.push(std::mem::take(&mut field));
            field_started_quoted = false;
        } else if ch == '\r' || ch == '\n' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                let _ = chars.next();
            }
            current_row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut current_row));
            field_started_quoted = false;
        } else {
            field.push(ch);
        }
    }
    current_row.push(field);
    rows.push(current_row);

    let max_cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if rows.is_empty() || max_cols == 0 {
        return None;
    }
    for row in &mut rows {
        row.resize(max_cols, String::new());
    }
    Some(rows)
}

/// Transposes a rectangular `rows x cols` tabular matrix into `cols x rows` for
/// Excel-style Transpose Paste (`转置粘贴`).
pub fn transpose_tabular_matrix(matrix: Vec<Vec<String>>) -> Vec<Vec<String>> {
    let row_count = matrix.len();
    let col_count = matrix.iter().map(Vec::len).max().unwrap_or(0);
    if row_count == 0 || col_count == 0 {
        return Vec::new();
    }
    let mut out = vec![vec![String::new(); row_count]; col_count];
    for (r, row) in matrix.into_iter().enumerate() {
        for (c, cell) in row.into_iter().enumerate() {
            out[c][r] = cell;
        }
    }
    out
}

/// Destination A1 range, expanded/tiled 2D cell-input matrix, and zero-based
/// `(r1, c1, r2, c2)` bounds for an XLSX clipboard paste operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedXlsxPaste {
    pub range_a1: String,
    pub inputs: Vec<Vec<String>>,
    pub bounds: (u32, u32, u32, u32),
}

/// Plans the Excel-style destination A1 range, expanded/tiled matrix, and
/// zero-based `(r1, c1, r2, c2)` bounds when pasting `matrix` onto
/// `selection_anchor`:
/// - Anchors at the top-left cell of `selection_anchor` (or `A1` if absent) and
///   expands to `matrix_rows x matrix_cols`.
/// - When the user explicitly selected a multi-cell range whose dimensions are
///   an exact integer multiple of `matrix_rows x matrix_cols` (for example,
///   copying a single `1x1` cell or `1xN` row and pasting across `B2:D6`),
///   tiles `matrix` across the selected range within the interactive budget.
pub fn plan_xlsx_paste_target(
    selection_anchor: Option<&str>,
    matrix: Vec<Vec<String>>,
) -> Option<PlannedXlsxPaste> {
    let src_rows = matrix.len() as u32;
    let src_cols = matrix.first()?.len() as u32;
    if src_rows == 0 || src_cols == 0 {
        return None;
    }

    let (r1, c1, sel_r2, sel_c2) = selection_anchor
        .and_then(parse_a1_range_zero_based)
        .unwrap_or((0, 0, 0, 0));
    if r1 > XLSX_MAX_ROW_INDEX || c1 > XLSX_MAX_COL_INDEX {
        return None;
    }

    let sel_rows = sel_r2.saturating_sub(r1) + 1;
    let sel_cols = sel_c2.saturating_sub(c1) + 1;
    let should_tile = (sel_rows > src_rows || sel_cols > src_cols)
        && sel_rows >= src_rows
        && sel_cols >= src_cols
        && sel_rows.is_multiple_of(src_rows)
        && sel_cols.is_multiple_of(src_cols)
        && (sel_rows as usize).saturating_mul(sel_cols as usize)
            <= XLSX_INTERACTIVE_PASTE_CELL_BUDGET;

    let (dest_rows, dest_cols) = if should_tile {
        (sel_rows, sel_cols)
    } else {
        (src_rows, src_cols)
    };

    let r2 = r1.saturating_add(dest_rows - 1).min(XLSX_MAX_ROW_INDEX);
    let c2 = c1.saturating_add(dest_cols - 1).min(XLSX_MAX_COL_INDEX);
    let clamped_rows = (r2 - r1 + 1) as usize;
    let clamped_cols = (c2 - c1 + 1) as usize;

    let final_matrix = if should_tile {
        let mut tiled = Vec::with_capacity(clamped_rows);
        for dr in 0..clamped_rows {
            let src_row = &matrix[dr % (src_rows as usize)];
            let mut row_out = Vec::with_capacity(clamped_cols);
            for dc in 0..clamped_cols {
                row_out.push(src_row[dc % (src_cols as usize)].clone());
            }
            tiled.push(row_out);
        }
        tiled
    } else {
        matrix
            .into_iter()
            .take(clamped_rows)
            .map(|mut r| {
                r.truncate(clamped_cols);
                r
            })
            .collect()
    };

    let start_a1 = format!("{}{}", col_index_to_letters(c1), r1 + 1);
    let range_a1 = if r1 == r2 && c1 == c2 {
        start_a1
    } else {
        let end_a1 = format!("{}{}", col_index_to_letters(c2), r2 + 1);
        format!("{start_a1}:{end_a1}")
    };

    Some(PlannedXlsxPaste {
        range_a1,
        inputs: final_matrix,
        bounds: (r1, c1, r2, c2),
    })
}

/// Active deferred Excel-style `Ctrl/Cmd+X` cut range awaiting `Ctrl/Cmd+V` move
/// (or `Escape` cancellation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingXlsxCut {
    pub session_id: Option<vibex_core::OfficeSessionId>,
    pub sheet_index: usize,
    pub sheet_name: String,
    pub range_a1: String,
    pub bounds: (u32, u32, u32, u32),
    pub clipboard_text: String,
}

/// Destination top-left cell A1, full moved destination range A1, and zero-based
/// `(r1, c1, r2, c2)` bounds for an Excel-style cut-and-paste move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedXlsxCutMove {
    pub target_cell_a1: String,
    pub target_range_a1: String,
    pub bounds: (u32, u32, u32, u32),
}

/// Plans the destination top-left cell and full moved A1 range when moving a
/// pending cut block (`source_bounds = (src_r1, src_c1, src_r2, src_c2)`) onto
/// `selection_anchor`.
pub fn plan_xlsx_cut_move_target(
    selection_anchor: Option<&str>,
    source_bounds: (u32, u32, u32, u32),
) -> Option<PlannedXlsxCutMove> {
    let (src_r1, src_c1, src_r2, src_c2) = source_bounds;
    let rows = src_r2.saturating_sub(src_r1) + 1;
    let cols = src_c2.saturating_sub(src_c1) + 1;
    let (dst_r1, dst_c1) = selection_anchor
        .map(parse_primary_cell_from_anchor)
        .unwrap_or((0, 0));
    let dst_r2 = dst_r1
        .checked_add(rows - 1)
        .filter(|&r| r <= XLSX_MAX_ROW_INDEX)?;
    let dst_c2 = dst_c1
        .checked_add(cols - 1)
        .filter(|&c| c <= XLSX_MAX_COL_INDEX)?;
    let target_cell_a1 = format!("{}{}", col_index_to_letters(dst_c1), dst_r1 + 1);
    let target_range_a1 = if dst_r1 == dst_r2 && dst_c1 == dst_c2 {
        target_cell_a1.clone()
    } else {
        format!(
            "{target_cell_a1}:{}{}",
            col_index_to_letters(dst_c2),
            dst_r2 + 1
        )
    };
    Some(PlannedXlsxCutMove {
        target_cell_a1,
        target_range_a1,
        bounds: (dst_r1, dst_c1, dst_r2, dst_c2),
    })
}

/// Computes the body-clipped rectangle of a multi-cell worksheet range
/// `(r1, c1, r2, c2)` (used to render the Excel-style dashed cut border across
/// frozen and scrolling columns).
/// Caps the visual sticky frozen-row band so large `frozen_rows` metadata never
/// consumes more than `55%` of the available viewport body height.
pub fn compute_effective_pinned_rows(frozen_rows: u32, row_h: f32, table_h: f32) -> u32 {
    if frozen_rows == 0 || row_h <= 0.0 {
        return 0;
    }
    let capped = frozen_rows.min(20);
    if table_h <= 0.0 {
        return capped;
    }
    let body_h = (table_h - HEADER_HEIGHT_PX).max(0.0);
    let max_fit = ((body_h * 0.55) / row_h).floor().max(0.0) as u32;
    capped.min(max_fit)
}

/// Plans Excel-style Freeze Panes `(frozen_rows, frozen_cols, reference_cell_a1)`
/// from the current selection anchor:
/// - Selecting `C4` (`r=3, c=2`) freezes 3 rows above (`1..3`) and 2 columns left (`A..B`).
/// - Selecting row `4` (`A4:Z4`, `r=3, c=0`) freezes 3 rows above and 0 columns.
/// - Selecting column `C` (`C1:C60`, `r=0, c=2`) freezes 0 rows and 2 columns left.
/// - Selecting `A1` (`r=0, c=0`) offers `(1, 1, "B2")` (top row + first column).
pub fn plan_xlsx_freeze_panes_for_selection(selection_anchor: Option<&str>) -> (u32, u32, String) {
    let (r1, c1, _r2, _c2) = selection_anchor
        .and_then(parse_a1_range_zero_based)
        .unwrap_or((0, 0, 0, 0));
    if r1 == 0 && c1 == 0 {
        (1, 1, "B2".to_owned())
    } else {
        let cell_a1 = format!("{}{}", col_index_to_letters(c1), r1 + 1);
        (r1, c1, cell_a1)
    }
}

/// Plans Excel-style AutoFit column range `(start_col, end_col, range_a1)` when
/// double-clicking column divider `target_abs_col`: if a multi-column selection
/// covers `target_abs_col`, all selected columns AutoFit together; otherwise only
/// `target_abs_col` AutoFits.
pub fn plan_xlsx_autofit_columns(
    target_abs_col: u32,
    selection_anchor: Option<&str>,
) -> (u32, u32, String) {
    if let Some((_r1, c1, _r2, c2)) = selection_anchor.and_then(parse_a1_range_zero_based)
        && c2 > c1
        && (c1..=c2).contains(&target_abs_col)
    {
        let range_a1 = format!(
            "{}1:{}1",
            col_index_to_letters(c1),
            col_index_to_letters(c2)
        );
        (c1, c2, range_a1)
    } else {
        let range_a1 = format!("{}1", col_index_to_letters(target_abs_col));
        (target_abs_col, target_abs_col, range_a1)
    }
}

/// Plans Excel-style AutoFit or batch resize row range `(start_row, end_row, range_a1)`
/// when dragging or double-clicking the divider below `target_excel_row`: if a
/// multi-row selection covers `target_excel_row`, all selected rows update together.
pub fn plan_xlsx_autofit_rows(
    target_excel_row: u32,
    selection_anchor: Option<&str>,
) -> (u32, u32, String) {
    if let Some((r1, _c1, r2, _c2)) = selection_anchor.and_then(parse_a1_range_zero_based)
        && r2 > r1
        && (r1..=r2).contains(&target_excel_row)
    {
        let range_a1 = format!("A{}:A{}", r1 + 1, r2 + 1);
        (r1, r2, range_a1)
    } else {
        let range_a1 = format!("A{}", target_excel_row + 1);
        (target_excel_row, target_excel_row, range_a1)
    }
}

#[allow(clippy::too_many_arguments)]
pub fn compute_range_overlay_rect(
    bounds: (u32, u32, u32, u32),
    col_start: u32,
    row_h: f32,
    lead_width: f32,
    frozen_local_cols: usize,
    widths: &[f32],
    scroll_x: f32,
    scroll_y: f32,
    table_w: f32,
    table_h: f32,
) -> Option<CellEditorRect> {
    compute_range_overlay_rect_with_frozen_rows(
        bounds,
        col_start,
        row_h,
        lead_width,
        frozen_local_cols,
        0,
        widths,
        scroll_x,
        scroll_y,
        table_w,
        table_h,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn compute_range_overlay_rect_with_frozen_rows(
    bounds: (u32, u32, u32, u32),
    col_start: u32,
    row_h: f32,
    lead_width: f32,
    frozen_local_cols: usize,
    pinned_rows: u32,
    widths: &[f32],
    scroll_x: f32,
    scroll_y: f32,
    table_w: f32,
    table_h: f32,
) -> Option<CellEditorRect> {
    if widths.is_empty() {
        return None;
    }
    let (r1, c1, r2, c2) = bounds;
    let col_end = col_start.saturating_add(widths.len() as u32);
    if c2 < col_start || c1 >= col_end {
        return None;
    }
    let lc1 = (c1.max(col_start) - col_start) as usize;
    let lc2 = (c2.min(col_end - 1) - col_start) as usize;
    let fixed_n = frozen_local_cols.min(widths.len());
    let fixed_w: f32 = widths[..fixed_n].iter().copied().sum();
    let min_scroll_x = lead_width + fixed_w;

    let (raw_x1, raw_x2) = if lc2 < fixed_n {
        let x1 = lead_width + widths[..lc1].iter().copied().sum::<f32>();
        let x2 = lead_width + widths[..=lc2].iter().copied().sum::<f32>();
        (x1, x2)
    } else if lc1 >= fixed_n {
        let x1 = (min_scroll_x + widths[fixed_n..lc1].iter().copied().sum::<f32>() - scroll_x)
            .max(min_scroll_x);
        let x2 = min_scroll_x + widths[fixed_n..=lc2].iter().copied().sum::<f32>() - scroll_x;
        (x1, x2)
    } else {
        let x1 = lead_width + widths[..lc1].iter().copied().sum::<f32>();
        let x2 = (min_scroll_x + widths[fixed_n..=lc2].iter().copied().sum::<f32>() - scroll_x)
            .max(min_scroll_x);
        (x1, x2)
    };

    let x2 = if table_w > 0.0 {
        raw_x2.min(table_w)
    } else {
        raw_x2
    };
    let pinned_active = pinned_rows > 0 && scroll_y > 0.5;
    let min_scroll_y = if pinned_active {
        (pinned_rows as f32) * row_h
    } else {
        0.0
    };
    let (y1, raw_y2) = if pinned_active && r2 < pinned_rows {
        ((r1 as f32) * row_h, ((r2 + 1) as f32) * row_h)
    } else if pinned_active && r1 < pinned_rows {
        (
            (r1 as f32) * row_h,
            (((r2 + 1) as f32) * row_h - scroll_y).max(min_scroll_y),
        )
    } else {
        let ry1 = ((r1 as f32) * row_h - scroll_y).max(min_scroll_y);
        let ry2 = ((r2 + 1) as f32) * row_h - scroll_y;
        (ry1, ry2)
    };
    let y2 = if table_h > HEADER_HEIGHT_PX {
        raw_y2.min(table_h - HEADER_HEIGHT_PX)
    } else {
        raw_y2
    };
    if x2 - raw_x1 <= 2.0 || y2 - y1 <= 2.0 {
        return None;
    }

    Some(CellEditorRect {
        left: raw_x1,
        body_top: y1,
        width: x2 - raw_x1,
        height: y2 - y1,
    })
}

/// Active interactive bottom-right Fill Handle drag state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ActiveFillDrag {
    source_bounds: (u32, u32, u32, u32),
    target_bounds: (u32, u32, u32, u32),
    moved: bool,
}

pub fn format_zero_based_range_a1(r1: u32, c1: u32, r2: u32, c2: u32) -> String {
    let start = format!("{}{}", col_index_to_letters(c1), r1 + 1);
    if r1 == r2 && c1 == c2 {
        start
    } else {
        format!("{start}:{}{}", col_index_to_letters(c2), r2 + 1)
    }
}

/// Computes the exact body-relative `(x, y)` coordinates of the bottom-right
/// Excel Fill Handle corner for `bounds = (r1, c1, r2, c2)`, returning `None`
/// whenever the bottom-right cell `(r2, c2)` is scrolled off-screen or hidden
/// under frozen columns.
#[allow(clippy::too_many_arguments)]
pub fn compute_fill_handle_corner(
    bounds: (u32, u32, u32, u32),
    col_start: u32,
    row_h: f32,
    lead_width: f32,
    frozen_local_cols: usize,
    widths: &[f32],
    scroll_x: f32,
    scroll_y: f32,
    table_w: f32,
    table_h: f32,
) -> Option<(f32, f32)> {
    compute_fill_handle_corner_with_frozen_rows(
        bounds,
        col_start,
        row_h,
        lead_width,
        frozen_local_cols,
        0,
        widths,
        scroll_x,
        scroll_y,
        table_w,
        table_h,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn compute_fill_handle_corner_with_frozen_rows(
    bounds: (u32, u32, u32, u32),
    col_start: u32,
    row_h: f32,
    lead_width: f32,
    frozen_local_cols: usize,
    pinned_rows: u32,
    widths: &[f32],
    scroll_x: f32,
    scroll_y: f32,
    table_w: f32,
    table_h: f32,
) -> Option<(f32, f32)> {
    let (_r1, _c1, r2, c2) = bounds;
    if c2 < col_start {
        return None;
    }
    let lc = (c2 - col_start) as usize;
    if lc >= widths.len() {
        return None;
    }
    let fixed_n = frozen_local_cols.min(widths.len());
    let fixed_w: f32 = widths[..fixed_n].iter().copied().sum();
    let min_x = if lc < fixed_n {
        lead_width
    } else {
        lead_width + fixed_w
    };
    let right_x = if lc < fixed_n {
        lead_width + widths[..=lc].iter().copied().sum::<f32>()
    } else {
        lead_width + fixed_w + widths[fixed_n..=lc].iter().copied().sum::<f32>() - scroll_x
    };
    let pinned_active = pinned_rows > 0 && scroll_y > 0.5;
    let (bottom_y, min_y) = if pinned_active && r2 < pinned_rows {
        (((r2 + 1) as f32) * row_h, 0.0)
    } else if pinned_active {
        (
            ((r2 + 1) as f32) * row_h - scroll_y,
            (pinned_rows as f32) * row_h,
        )
    } else {
        (((r2 + 1) as f32) * row_h - scroll_y, 0.0)
    };
    let body_h = (table_h - HEADER_HEIGHT_PX).max(0.0);
    if right_x <= min_x + 4.0 || (table_w > 0.0 && right_x > table_w - 2.0) {
        return None;
    }
    if bottom_y <= min_y + 4.0 || (table_h > HEADER_HEIGHT_PX && bottom_y > body_h - 2.0) {
        return None;
    }
    Some((right_x, bottom_y))
}

/// Computes the axis-locked Excel Fill Handle target `(r1, c1, target_r2, target_c2)`
/// from pointer `(dx, dy)` drag displacement relative to the source bottom-right corner.
pub fn compute_fill_handle_drag_target(
    source_bounds: (u32, u32, u32, u32),
    delta: (f32, f32),
    col_start: u32,
    row_h: f32,
    widths: &[f32],
) -> (u32, u32, u32, u32) {
    let (r1, c1, r2, c2) = source_bounds;
    let (dx, dy) = delta;
    if dx <= 4.0 && dy <= 4.0 {
        return source_bounds;
    }
    if dy >= dx {
        let step_h = row_h.max(12.0);
        let extra_rows = ((dy + step_h * 0.45) / step_h).floor().max(0.0) as u32;
        (
            r1,
            c1,
            r2.saturating_add(extra_rows).min(XLSX_MAX_ROW_INDEX),
            c2,
        )
    } else {
        let mut target_c2 = c2;
        let mut acc_w = 0.0_f32;
        let start_next = c2.saturating_add(1);
        for next_col in start_next..=start_next.saturating_add(128).min(XLSX_MAX_COL_INDEX) {
            let col_w = if next_col >= col_start {
                widths
                    .get((next_col - col_start) as usize)
                    .copied()
                    .unwrap_or(104.0)
            } else {
                104.0
            }
            .max(MIN_COL_WIDTH_PX);
            if dx > acc_w + col_w * 0.45 {
                target_c2 = next_col;
                acc_w += col_w;
            } else {
                break;
            }
        }
        (r1, c1, r2, target_c2)
    }
}

/// Computes the destination end row when double-clicking the Fill Handle:
/// inspects the left neighbor column (`c1 - 1`) or right neighbor column (`c2 + 1`)
/// for contiguous populated rows below `r2`, matching Excel's double-click auto-fill.
pub fn compute_fill_handle_double_click_row(
    source_bounds: (u32, u32, u32, u32),
    has_neighbor_value: impl Fn(u32, u32) -> bool,
    max_scan_row: u32,
) -> Option<u32> {
    let (_r1, c1, r2, c2) = source_bounds;
    let mut candidates = Vec::with_capacity(2);
    if let Some(left) = c1.checked_sub(1) {
        candidates.push(left);
    }
    if c2 < XLSX_MAX_COL_INDEX {
        candidates.push(c2 + 1);
    }
    for adj_col in candidates {
        if !has_neighbor_value(r2.saturating_add(1), adj_col) {
            continue;
        }
        let mut last_row = r2 + 1;
        for r in (r2 + 2)..=max_scan_row.min(XLSX_MAX_ROW_INDEX) {
            if has_neighbor_value(r, adj_col) {
                last_row = r;
            } else {
                break;
            }
        }
        return Some(last_row);
    }
    None
}

/// Plans `Ctrl/Cmd+D` (Fill Down, `rightward = false`) or `Ctrl/Cmd+R`
/// (Fill Right, `rightward = true`) `(source_range_a1, target_range_a1)`:
/// - Multi-row selection `B2:D6` + `Ctrl+D` -> `("B2:D2", "B2:D6")`
/// - Single-row selection `B3:D3` + `Ctrl+D` -> `("B2:D2", "B2:D3")` (copies from row above)
/// - Multi-col selection `B2:F4` + `Ctrl+R` -> `("B2:B4", "B2:F4")`
/// - Single-col selection `C2:C4` + `Ctrl+R` -> `("B2:B4", "B2:C4")` (copies from col left)
pub fn plan_xlsx_shortcut_fill(
    selection_anchor: Option<&str>,
    rightward: bool,
) -> Option<(String, String)> {
    let (r1, c1, r2, c2) = selection_anchor.and_then(parse_a1_range_zero_based)?;
    if !rightward {
        if r2 > r1 {
            Some((
                format_zero_based_range_a1(r1, c1, r1, c2),
                format_zero_based_range_a1(r1, c1, r2, c2),
            ))
        } else if r1 > 0 {
            Some((
                format_zero_based_range_a1(r1 - 1, c1, r1 - 1, c2),
                format_zero_based_range_a1(r1 - 1, c1, r1, c2),
            ))
        } else {
            None
        }
    } else if c2 > c1 {
        Some((
            format_zero_based_range_a1(r1, c1, r2, c1),
            format_zero_based_range_a1(r1, c1, r2, c2),
        ))
    } else if c1 > 0 {
        Some((
            format_zero_based_range_a1(r1, c1 - 1, r2, c1 - 1),
            format_zero_based_range_a1(r1, c1 - 1, r2, c1),
        ))
    } else {
        None
    }
}

/// Plans Excel `Alt+=` AutoSum `(target_cell_a1, sum_formula)`:
/// - If a multi-row single-column range `B2:B8` is selected, writes `=SUM(B2:B8)` into `B9`.
/// - If a multi-column single-row range `B2:F2` is selected, writes `=SUM(B2:F2)` into `G2`.
/// - If a single cell `B9` is selected, scans contiguous numeric cells directly above
///   (or directly to the left) and writes `=SUM(B2:B8)` into `B9`.
pub fn plan_xlsx_autosum(
    selection_anchor: Option<&str>,
    is_numeric_at: impl Fn(u32, u32) -> bool,
) -> Option<(String, String)> {
    let (r1, c1, r2, c2) = selection_anchor
        .and_then(parse_a1_range_zero_based)
        .unwrap_or((0, 0, 0, 0));
    if r2 > r1 && c1 == c2 && r2 < XLSX_MAX_ROW_INDEX {
        let sum_range = format_zero_based_range_a1(r1, c1, r2, c1);
        let dest = format_zero_based_range_a1(r2 + 1, c1, r2 + 1, c1);
        return Some((dest, format!("=SUM({sum_range})")));
    }
    if c2 > c1 && r1 == r2 && c2 < XLSX_MAX_COL_INDEX {
        let sum_range = format_zero_based_range_a1(r1, c1, r1, c2);
        let dest = format_zero_based_range_a1(r1, c2 + 1, r1, c2 + 1);
        return Some((dest, format!("=SUM({sum_range})")));
    }
    if r1 > 0 && is_numeric_at(r1 - 1, c1) {
        let mut top_r = r1 - 1;
        while top_r > 0 && is_numeric_at(top_r - 1, c1) {
            top_r -= 1;
        }
        let sum_range = format_zero_based_range_a1(top_r, c1, r1 - 1, c1);
        let dest = format_zero_based_range_a1(r1, c1, r1, c1);
        return Some((dest, format!("=SUM({sum_range})")));
    }
    if c1 > 0 && is_numeric_at(r1, c1 - 1) {
        let mut left_c = c1 - 1;
        while left_c > 0 && is_numeric_at(r1, left_c - 1) {
            left_c -= 1;
        }
        let sum_range = format_zero_based_range_a1(r1, left_c, r1, c1 - 1);
        let dest = format_zero_based_range_a1(r1, c1, r1, c1);
        return Some((dest, format!("=SUM({sum_range})")));
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActiveCellEdit {
    edit_serial: u64,
    sheet_index: usize,
    sheet_name: String,
    row: u32,
    abs_col: u32,
    cell_a1: String,
    initial_value: String,
    seed_caret_utf16: u32,
    origin: XlsxEditFocusOrigin,
}

/// Logical body-relative rectangle of the active in-cell editor overlay.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellEditorRect {
    pub left: f32,
    pub body_top: f32,
    pub width: f32,
    pub height: f32,
}

/// Computes the exact body-relative rectangle for the Excel-style in-cell editor
/// over `(row, abs_col)`, expanding rightward when a typed formula/string exceeds
/// the base column width while clipping cleanly against frozen columns and edges.
#[allow(clippy::too_many_arguments)]
pub fn compute_cell_editor_rect(
    row: u32,
    abs_col: u32,
    col_start: u32,
    row_h: f32,
    lead_width: f32,
    frozen_local_cols: usize,
    widths: &[f32],
    scroll_x: f32,
    scroll_y: f32,
    table_w: f32,
    table_h: f32,
    desired_text_w: f32,
) -> Option<CellEditorRect> {
    compute_cell_editor_rect_with_frozen_rows(
        row,
        abs_col,
        col_start,
        row_h,
        lead_width,
        frozen_local_cols,
        0,
        widths,
        scroll_x,
        scroll_y,
        table_w,
        table_h,
        desired_text_w,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn compute_cell_editor_rect_with_frozen_rows(
    row: u32,
    abs_col: u32,
    col_start: u32,
    row_h: f32,
    lead_width: f32,
    frozen_local_cols: usize,
    pinned_rows: u32,
    widths: &[f32],
    scroll_x: f32,
    scroll_y: f32,
    table_w: f32,
    table_h: f32,
    desired_text_w: f32,
) -> Option<CellEditorRect> {
    if abs_col < col_start {
        return None;
    }
    let lc = (abs_col - col_start) as usize;
    let cell_w = *widths.get(lc)?;
    let fixed_n = frozen_local_cols.min(widths.len());
    let fixed_w: f32 = widths[..fixed_n].iter().copied().sum();

    let (raw_x, min_visible_x) = if lc < fixed_n {
        let prefix: f32 = widths[..lc].iter().copied().sum();
        (lead_width + prefix, lead_width)
    } else {
        let prefix: f32 = widths[fixed_n..lc].iter().copied().sum();
        (
            lead_width + fixed_w + prefix - scroll_x,
            lead_width + fixed_w,
        )
    };

    let pinned_active = pinned_rows > 0 && scroll_y > 0.5;
    let (body_top, min_visible_y) = if pinned_active && row < pinned_rows {
        ((row as f32) * row_h, 0.0)
    } else if pinned_active {
        (
            (row as f32) * row_h - scroll_y,
            (pinned_rows as f32) * row_h,
        )
    } else {
        ((row as f32) * row_h - scroll_y, 0.0)
    };
    let body_h = (table_h - HEADER_HEIGHT_PX).max(0.0);
    if body_top + row_h <= min_visible_y + 2.0 || (table_h > HEADER_HEIGHT_PX && body_top >= body_h)
    {
        return None;
    }
    if raw_x + cell_w <= min_visible_x + 2.0 || (table_w > 0.0 && raw_x >= table_w - 2.0) {
        return None;
    }

    let left = if lc >= fixed_n {
        raw_x.max(min_visible_x)
    } else {
        raw_x
    };
    let top = if pinned_active && row >= pinned_rows {
        body_top.max(min_visible_y)
    } else {
        body_top
    };
    let clipped_cell_w = (raw_x + cell_w - left).max(MIN_COL_WIDTH_PX.min(cell_w));
    let max_avail_w = if table_w > left + 4.0 {
        (table_w - left - 4.0).max(clipped_cell_w)
    } else {
        clipped_cell_w
    };
    let width = clipped_cell_w.max(desired_text_w).min(max_avail_w);

    Some(CellEditorRect {
        left,
        body_top: top,
        width,
        height: (body_top + row_h - top).max(row_h * 0.5).min(row_h),
    })
}

fn next_edit_serial(counter: Signal<u64>) -> u64 {
    let next = counter.get_untracked().wrapping_add(1).max(1);
    counter.set(next);
    next
}

fn commit_active_cell_edit(
    active_cell_edit: Signal<Option<ActiveCellEdit>>,
    formula_editing: Signal<bool>,
    fallback: (usize, &str, &str),
    val: String,
    step: (u32, u32),
    row_mapping: Option<&VisibleRowMapping>,
    bridge: &OfficeBridge,
) -> Option<(u32, u32)> {
    let (fallback_sheet_index, fallback_sheet_name, fallback_cell_a1) = fallback;
    let (dr, dc) = step;
    let prev = active_cell_edit.get_untracked();
    active_cell_edit.set(None);
    formula_editing.set(false);

    let (sheet_idx, sheet_name, cell_a1, coords, changed) = if let Some(edit) = prev {
        let is_changed = val != edit.initial_value;
        (
            edit.sheet_index,
            edit.sheet_name,
            edit.cell_a1,
            Some((edit.row, edit.abs_col)),
            is_changed,
        )
    } else {
        (
            fallback_sheet_index,
            fallback_sheet_name.to_owned(),
            fallback_cell_a1.to_owned(),
            parse_a1_cell_zero_based(fallback_cell_a1),
            true,
        )
    };

    let mut stepped_to = None;
    if (dr > 0 || dc > 0)
        && let Some((r, c)) = coords
    {
        let next_r = if dr > 0 {
            match row_mapping {
                Some(m) if m.has_hidden_rows() => m.next_visible_excel_row(r),
                _ => r.saturating_add(dr),
            }
        } else {
            r
        };
        let next_c = c.saturating_add(dc);
        let next_a1 = format!("{}{}", col_index_to_letters(next_c), next_r + 1);
        let next_anchor = format!("{sheet_name}!{next_a1}");
        bridge.send(OfficeUiCommand::SelectAnchor {
            anchor: next_anchor,
            label: next_a1,
            formula_or_raw: None,
            editable: true,
        });
        stepped_to = Some((next_r, next_c));
    }

    if changed {
        bridge.send(OfficeUiCommand::ApplyEdits(vec![
            OfficeEditOperation::XlsxSetCellInput {
                sheet_index: sheet_idx,
                cell_a1,
                input: val,
            },
        ]));
    }

    stepped_to
}

#[allow(clippy::too_many_arguments)]
pub fn render_persistent_xlsx_stage(
    effective_snap: Memo<Arc<OfficeUiSnapshot>>,
    name_box_editing: Signal<bool>,
    name_box_draft: Signal<String>,
    formula_editing: Signal<bool>,
    formula_draft: Signal<String>,
    pending_xlsx_cut: Signal<Option<PendingXlsxCut>>,
    format_painter_source: Signal<Option<(usize, String)>>,
    dock_popover: Signal<OfficeDockPopover>,
    comment_draft: Signal<String>,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let grid_inputs = computed(move || PreparedGridInputs::from_snapshot(&effective_snap.get()));
    let prepared = computed(move || grid_inputs.with(prepare_grid_from_inputs));
    let has_viewport = computed(move || prepared.with(Option::is_some));
    let active_cell_edit = signal(None::<ActiveCellEdit>);
    let edit_serial_counter = signal(0_u64);

    let b_formula = Arc::clone(&bridge);
    let b_charts = Arc::clone(&bridge);
    let b_table = bridge;

    view()
        .w_full()
        .h_full()
        .flex_col()
        .pl(move || {
            let s = effective_snap.get();
            Length::from(px(if s.navigator_open && !s.compact_mode {
                NAVIGATOR_WIDTH_PX + 24.0
            } else {
                0.0
            }))
        })
        .pr(move || {
            let s = effective_snap.get();
            Length::from(px(if s.review_drawer_open && !s.compact_mode {
                REVIEW_DRAWER_WIDTH_PX + 24.0
            } else {
                0.0
            }))
        })
        .bg(move || {
            OfficeTheme::from_snapshot(&effective_snap.get())
                .base
                .canvas_bg
        })
        // 1. Reactive slim 30 px Name Box + `fx` Formula / Active Cell Bar
        .child(dynamic(move || {
            let snap = effective_snap.get();
            render_formula_subheader(
                &snap,
                name_box_editing,
                name_box_draft,
                formula_editing,
                formula_draft,
                active_cell_edit,
                pending_xlsx_cut,
                format_painter_source,
                dock_popover,
                comment_draft,
                edit_serial_counter,
                ai_popover_open,
                note_popover_open,
                Arc::clone(&b_formula),
            )
        }))
        // 2. Optional reactive chart strip
        .child(dynamic(move || {
            let snap = effective_snap.get();
            render_chart_strip(&snap, Arc::clone(&b_charts))
        }))
        // 3. Persistent virtualized 2D DataTable (never torn down across cell edits/clicks!)
        .child(
            view()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .pb(px(FLOATING_BOTTOM_CLEARANCE_PX - 12.0))
                .child(
                    when(
                        move || has_viewport.get(),
                        move || {
                            mount_persistent_data_table(
                                effective_snap,
                                prepared,
                                formula_editing,
                                formula_draft,
                                active_cell_edit,
                                pending_xlsx_cut,
                                format_painter_source,
                                edit_serial_counter,
                                Arc::clone(&b_table),
                            )
                        },
                    )
                    .otherwise(move || {
                        let snap = effective_snap.get();
                        let theme = OfficeTheme::from_snapshot(&snap);
                        view().w_full().h_full().p(px(24.0)).child(empty_state(
                            icons::layers(),
                            snap.locale.tr(
                                "Loading worksheet cells",
                                "正在加载工作表单元格",
                                "正在載入工作表儲存格",
                            ),
                            None,
                            None,
                            theme.base,
                        ))
                    }),
                ),
        )
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_formula_subheader(
    snap: &OfficeUiSnapshot,
    name_box_editing: Signal<bool>,
    name_box_draft: Signal<String>,
    formula_editing: Signal<bool>,
    formula_draft: Signal<String>,
    active_cell_edit: Signal<Option<ActiveCellEdit>>,
    pending_xlsx_cut: Signal<Option<PendingXlsxCut>>,
    format_painter_source: Signal<Option<(usize, String)>>,
    dock_popover: Signal<OfficeDockPopover>,
    comment_draft: Signal<String>,
    edit_serial_counter: Signal<u64>,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let theme = OfficeTheme::from_snapshot(snap);
    let base = theme.base;
    let editable_doc = snap
        .document
        .as_ref()
        .is_some_and(|d| d.access_mode.allows_in_place_save());
    let can_edit = snap.effective_interaction_mode() == OfficeInteractionMode::Edit && editable_doc;

    let sheet_name = snap
        .xlsx_viewport
        .as_ref()
        .map(|v| v.sheet_name.clone())
        .unwrap_or_else(|| "Sheet1".to_owned());
    let active_coord = snap
        .selection
        .as_ref()
        .map(|s| {
            s.anchor
                .rsplit_once('!')
                .map(|(_, cell)| cell.to_owned())
                .unwrap_or_else(|| s.anchor.clone())
        })
        .unwrap_or_else(|| "A1".to_owned());
    let primary_cell_a1 = active_coord
        .split(':')
        .next()
        .unwrap_or(&active_coord)
        .to_owned();
    let formula_display = snap
        .selection
        .as_ref()
        .and_then(|s| s.formula_or_raw.clone())
        .unwrap_or_default();

    let name_box_el: AnyElement = {
        let cur_coord = active_coord;
        let b_jump = Arc::clone(&bridge);
        view()
            .w(px(86.0))
            .h(px(22.0))
            .px(px(7.0))
            .rounded(px(6.0))
            .bg(theme.sub_well_bg)
            .border_1()
            .border_color(base.card_border)
            .flex_row()
            .items_center()
            .child(
                input()
                    .value(move || {
                        if name_box_editing.get() {
                            name_box_draft.get()
                        } else {
                            cur_coord.clone()
                        }
                    })
                    .placeholder("A1")
                    .placeholder_color(base.fg_muted)
                    .caret_color(base.primary)
                    .text_size(px(11.5))
                    .font_family(SharedString::from("monospace"))
                    .text_color(base.fg)
                    .w_full()
                    .on_change(move |v: &str| {
                        name_box_editing.set(true);
                        name_box_draft.set(v.to_owned());
                    })
                    .on_key_press(move |k: &str| {
                        if k == "Escape" {
                            name_box_editing.set(false);
                        }
                    })
                    .on_submit(move |v: &str| {
                        let target = v.trim().to_owned();
                        name_box_editing.set(false);
                        if !target.is_empty() {
                            b_jump.send(OfficeUiCommand::JumpToCellOrRange(target));
                        }
                    }),
            )
            .into_element()
    };

    let formula_bar_el: AnyElement = if can_edit {
        let cur_formula = formula_display;
        let cur_formula_focus = cur_formula.clone();
        let cur_formula_change = cur_formula.clone();
        let sheet_idx = snap.active_sheet_index;
        let focus_cell_a1 = primary_cell_a1.clone();
        let focus_sheet_name = sheet_name.clone();
        let change_cell_a1 = primary_cell_a1.clone();
        let change_sheet_name = sheet_name.clone();

        let commit_and_step = {
            let b = Arc::clone(&bridge);
            let cell_a1 = primary_cell_a1;
            let s_name = sheet_name;
            move |val: String, dr: u32, dc: u32| {
                pending_xlsx_cut.set(None);
                let _ = commit_active_cell_edit(
                    active_cell_edit,
                    formula_editing,
                    (sheet_idx, &s_name, &cell_a1),
                    val,
                    (dr, dc),
                    None,
                    &b,
                );
            }
        };
        let commit_enter = commit_and_step.clone();
        let commit_tab = commit_and_step.clone();
        let commit_btn = commit_and_step;

        view()
            .flex_1()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(
                view()
                    .flex_1()
                    .h(px(22.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .bg(base.field_bg(false))
                    .border_1()
                    .border_color(move || {
                        if formula_editing.get() {
                            base.primary
                        } else {
                            base.input_border
                        }
                    })
                    .flex_row()
                    .items_center()
                    .child(
                        input()
                            .value(move || {
                                if formula_editing.get() {
                                    formula_draft.get()
                                } else {
                                    cur_formula.clone()
                                }
                            })
                            .placeholder(locale.tr(
                                "Select cell and type, double-click to edit, or enter =FORMULA",
                                "选中单元格直接输入、双击原位编辑，或在此输入 =公式（Enter 下移 · Tab 右移）",
                                "選取儲存格直接輸入、連按兩下原位編輯，或在此輸入 =公式（Enter 下移 · Tab 右移）",
                            ))
                            .placeholder_color(base.fg_muted)
                            .caret_color(base.primary)
                            .text_size(px(11.5))
                            .font_family(SharedString::from("monospace"))
                            .text_color(base.fg)
                            // Never steal focus away from the active in-cell editor!
                            .auto_focus(false)
                            .w_full()
                            .on_focus(move || {
                                if let Some(mut existing) = active_cell_edit.get_untracked() {
                                    if existing.origin != XlsxEditFocusOrigin::FormulaBar {
                                        existing.origin = XlsxEditFocusOrigin::FormulaBar;
                                        active_cell_edit.set(Some(existing));
                                    }
                                } else {
                                    let (r, c) = parse_a1_cell_zero_based(&focus_cell_a1)
                                        .unwrap_or((0, 0));
                                    let caret = cur_formula_focus.encode_utf16().count() as u32;
                                    formula_draft.set(cur_formula_focus.clone());
                                    active_cell_edit.set(Some(ActiveCellEdit {
                                        edit_serial: next_edit_serial(edit_serial_counter),
                                        sheet_index: sheet_idx,
                                        sheet_name: focus_sheet_name.clone(),
                                        row: r,
                                        abs_col: c,
                                        cell_a1: focus_cell_a1.clone(),
                                        initial_value: cur_formula_focus.clone(),
                                        seed_caret_utf16: caret,
                                        origin: XlsxEditFocusOrigin::FormulaBar,
                                    }));
                                    formula_editing.set(true);
                                }
                            })
                            .on_change(move |v: &str| {
                                if active_cell_edit.get_untracked().is_none() {
                                    let (r, c) = parse_a1_cell_zero_based(&change_cell_a1)
                                        .unwrap_or((0, 0));
                                    active_cell_edit.set(Some(ActiveCellEdit {
                                        edit_serial: next_edit_serial(edit_serial_counter),
                                        sheet_index: sheet_idx,
                                        sheet_name: change_sheet_name.clone(),
                                        row: r,
                                        abs_col: c,
                                        cell_a1: change_cell_a1.clone(),
                                        initial_value: cur_formula_change.clone(),
                                        seed_caret_utf16: v.encode_utf16().count() as u32,
                                        origin: XlsxEditFocusOrigin::FormulaBar,
                                    }));
                                }
                                formula_editing.set(true);
                                formula_draft.set(v.to_owned());
                            })
                            .on_key_press(move |k: &str| {
                                if k == "Escape" {
                                    active_cell_edit.set(None);
                                    formula_editing.set(false);
                                } else if k == "Tab" && formula_editing.get_untracked() {
                                    let val = formula_draft.get_untracked();
                                    commit_tab(val, 0, 1);
                                }
                            })
                            .on_submit(move |v: &str| {
                                commit_enter(v.to_owned(), 1, 0);
                            }),
                    ),
            )
            .child(when(
                move || formula_editing.get(),
                move || {
                    let commit_apply = commit_btn.clone();
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(primary_btn(
                            locale.tr("Apply", "确定", "確定"),
                            Some(icons::check()),
                            false,
                            22.0,
                            base,
                            move || {
                                let val = formula_draft.get_untracked();
                                commit_apply(val, 0, 0);
                            },
                        ))
                        .child(icon_btn(
                            icons::x_mark(),
                            22.0,
                            12.0,
                            base.fg_muted,
                            false,
                            base,
                            move || {
                                active_cell_edit.set(None);
                                formula_editing.set(false);
                            },
                        ))
                },
            ))
            .into_element()
    } else {
        view()
            .flex_1()
            .h(px(22.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .bg(theme.sub_well_bg)
            .flex_row()
            .items_center()
            .child(
                text(if formula_display.is_empty() {
                    locale
                        .tr(
                            "Select any cell or drag a range to inspect values, formulas, and Quick-Sum",
                            "单击或框选任意单元格区域以查看数值、公式与实时求和统计",
                            "單擊或框選任意儲存格範圍以檢視數值、公式與即時加總統計",
                        )
                        .to_owned()
                } else {
                    formula_display
                })
                .text_size(px(11.5))
                .font_family(SharedString::from("monospace"))
                .text_color(base.fg_secondary)
                .truncate(),
            )
            .into_element()
    };

    let mut trailing_quick = view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .flex_shrink_0();
    if let Some((_fp_sheet, fp_src)) = format_painter_source.get() {
        let pill_label = locale.tr_fmt(
            "Painter {range} · Click target · Esc",
            "格式刷 {range} · 点击目标 · Esc",
            "格式刷 {range} · 點擊目標 · Esc",
            &[("range", fp_src)],
        );
        trailing_quick = trailing_quick.child(mini_bar_btn(
            &pill_label,
            Some(icons::x_mark()),
            true,
            theme,
            move || format_painter_source.set(None),
        ));
    }
    if let Some(vp) = snap.xlsx_viewport.as_ref()
        && let Some((pr, pc)) = snap
            .selection
            .as_ref()
            .and_then(|s| parse_a1_range_zero_based(&s.anchor))
            .map(|(r, c, _, _)| (r, c))
            .or(Some((0, 0)))
        && let Some(active_cell) = vp
            .cells
            .iter()
            .find(|cell| cell.row == pr && cell.col == pc)
    {
        if can_edit && active_cell.validation_options.is_some() {
            let pick_active = dock_popover.get() == OfficeDockPopover::XlsxValidationPick;
            trailing_quick = trailing_quick.child(mini_bar_btn(
                locale.tr("Pick ▾", "选值 ▾", "選值 ▾"),
                None,
                pick_active,
                theme,
                move || {
                    ai_popover_open.set(false);
                    note_popover_open.set(false);
                    if dock_popover.get_untracked() == OfficeDockPopover::XlsxValidationPick {
                        dock_popover.set(OfficeDockPopover::None);
                    } else {
                        dock_popover.set(OfficeDockPopover::XlsxValidationPick);
                    }
                },
            ));
        }
        if let Some(comment_body) = active_cell.comment.as_ref() {
            let preview: String = comment_body.chars().take(14).collect();
            let full_body = comment_body.clone();
            let comment_open = dock_popover.get() == OfficeDockPopover::XlsxComment;
            trailing_quick = trailing_quick.child(mini_bar_btn(
                &preview,
                Some(icons::message_square()),
                comment_open,
                theme,
                move || {
                    if can_edit {
                        ai_popover_open.set(false);
                        note_popover_open.set(false);
                        comment_draft.set(full_body.clone());
                        dock_popover.set(OfficeDockPopover::XlsxComment);
                    }
                },
            ));
        }
    }
    if let Some(cut) = pending_xlsx_cut.get() {
        let cut_target = if cut.sheet_index == snap.active_sheet_index {
            cut.range_a1
        } else {
            format!("{}!{}", cut.sheet_name, cut.range_a1)
        };
        let pill_label = locale.tr_fmt(
            "Cut {range} · Esc",
            "已剪切 {range} · Esc",
            "已剪下 {range} · Esc",
            &[("range", cut_target)],
        );
        trailing_quick = trailing_quick.child(mini_bar_btn(
            &pill_label,
            Some(icons::x_mark()),
            true,
            theme,
            move || pending_xlsx_cut.set(None),
        ));
    }
    if let Some(sel) = snap.selection.as_ref()
        && !snap.compact_mode
    {
        let a_quote = sel.anchor.clone();
        let b_quote = bridge;
        trailing_quick = trailing_quick
            .child(mini_bar_btn(
                locale.tr("Pin note", "批注", "註解"),
                Some(icons::message_square()),
                note_popover_open.get(),
                theme,
                move || {
                    ai_popover_open.set(false);
                    note_popover_open.set(!note_popover_open.get_untracked());
                },
            ))
            .child(mini_bar_btn(
                locale.tr("Quote", "引用", "引用"),
                Some(icons::message_circle()),
                false,
                theme,
                move || {
                    b_quote.send(OfficeUiCommand::QuoteSelectionToChat {
                        anchor: a_quote.clone(),
                    });
                },
            ));
    }

    view()
        .w_full()
        .h(px(FORMULA_BAR_HEIGHT_PX))
        .px(px(12.0))
        .flex_shrink_0()
        .bg(base.canvas_bg)
        .border_b_1()
        .border_color(base.divider_border)
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(name_box_el)
        .child(
            text("fx")
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .font_family(SharedString::from("monospace"))
                .text_color(base.fg_muted)
                .flex_shrink_0(),
        )
        .child(formula_bar_el)
        .child(trailing_quick)
        .into_element()
}

fn render_chart_strip(snap: &OfficeUiSnapshot, bridge: Arc<OfficeBridge>) -> AnyElement {
    let Some(vp) = snap.xlsx_viewport.as_ref() else {
        return view().into_element();
    };
    if vp.charts.is_empty() {
        return view().into_element();
    }
    let theme = OfficeTheme::from_snapshot(snap);
    let base = theme.base;
    let mut chart_strip = view()
        .w_full()
        .px(px(12.0))
        .py(px(4.0))
        .flex_shrink_0()
        .bg(theme.sub_well_bg)
        .border_b_1()
        .border_color(base.divider_border)
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            svg(icons::bar_chart())
                .size(px(12.5))
                .flex_shrink_0()
                .text_color(base.primary),
        );
    for chart in &vp.charts {
        let title = chart
            .title
            .clone()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| chart.chart_kind.clone());
        let anchor = format!(
            "{}!{}:{}",
            vp.sheet_name, chart.anchor_from_a1, chart.anchor_to_a1
        );
        let label = format!("{title} ({}..{})", chart.anchor_from_a1, chart.anchor_to_a1);
        let b_chart = Arc::clone(&bridge);
        chart_strip = chart_strip.child(
            button()
                .on_press(move || {
                    b_chart.send(OfficeUiCommand::SelectAnchor {
                        anchor: anchor.clone(),
                        label: label.clone(),
                        formula_or_raw: None,
                        editable: false,
                    });
                })
                .h(px(21.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .bg(theme.island_bg)
                .border_1()
                .border_color(base.card_border)
                .hover(move |s| s.bg(base.surface_hover))
                .flex_row()
                .items_center()
                .child(
                    text(format!(
                        "{title} · {}..{}",
                        chart.anchor_from_a1, chart.anchor_to_a1
                    ))
                    .text_size(px(11.0))
                    .text_color(base.fg_secondary),
                ),
        );
    }
    chart_strip.into_element()
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ActiveColResize {
    lc: usize,
    abs_col: u32,
    start_w: f32,
    current_w: f32,
    moved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ActiveRowResize {
    excel_row: u32,
    boundary_y: f32,
    start_pt: f32,
    current_pt: f32,
    moved: bool,
}

struct DragResizeSession {
    lc: usize,
    abs_col: u32,
    start_w: f32,
    last_applied_w: f32,
    pending_w: Option<f32>,
    last_apply_at: Option<nsh_core::time::Instant>,
    moved: bool,
}

/// Computes the exact trailing border X coordinate (in `DataTable` local points)
/// for column index `lc` (`0..widths.len()`), matching `DataTable`'s fixed and
/// scrolling header regions pixel-for-pixel.
pub fn compute_column_boundary_x(
    lc: usize,
    lead_width: f32,
    frozen_local_cols: usize,
    widths: &[f32],
    scroll_x: f32,
) -> Option<f32> {
    if lc >= widths.len() {
        return None;
    }
    let fixed_n = frozen_local_cols.min(widths.len());
    if lc < fixed_n {
        let sum: f32 = widths[..=lc].iter().copied().sum();
        Some(lead_width + sum)
    } else {
        let fixed_w: f32 = widths[..fixed_n].iter().copied().sum();
        let scroll_sum: f32 = widths[fixed_n..=lc].iter().copied().sum();
        Some(lead_width + fixed_w + scroll_sum - scroll_x)
    }
}

/// Computes the exact X coordinate of the live 1:1 cursor-tracking column resize
/// guide line from the un-throttled `current_w` of the active column, invariant
/// to intermediate frame-paced `live_col_widths[lc]` flushes.
pub fn compute_resize_guide_x(
    lc: usize,
    current_w: f32,
    lead_width: f32,
    frozen_local_cols: usize,
    widths: &[f32],
    scroll_x: f32,
) -> Option<f32> {
    if lc >= widths.len() {
        return None;
    }
    let fixed_n = frozen_local_cols.min(widths.len());
    if lc < fixed_n {
        let prefix: f32 = widths[..lc].iter().copied().sum();
        Some(lead_width + prefix + current_w)
    } else {
        let fixed_w: f32 = widths[..fixed_n].iter().copied().sum();
        let prefix: f32 = widths[fixed_n..lc].iter().copied().sum();
        Some(lead_width + fixed_w + prefix + current_w - scroll_x)
    }
}

fn compute_lead_width(total_rows: u32, font_pt: f32) -> f32 {
    let digits = (total_rows.max(1).ilog10() as usize) + 1;
    let css = format!("{font_pt}px system-ui");
    let digit = measure_text(&css, "0000000000").0 / 10.0;
    (digit * digits as f32).max(40.0)
}

fn apply_live_column_width(
    dt_ref: &ComponentRef<DataTable>,
    live_col_widths: Signal<Vec<f32>>,
    lc: usize,
    abs_col: u32,
    width: f32,
) {
    let clamped = width.clamp(MIN_COL_WIDTH_PX, MAX_COL_WIDTH_PX);
    if let Some(api) = dt_ref.api::<DataTableApi>() {
        api.set_column_width(format!("c{abs_col}"), Points(clamped));
    }
    live_col_widths.update(|widths| {
        if let Some(slot) = widths.get_mut(lc) {
            *slot = clamped;
        }
    });
}

fn measure_optimistic_autofit_width_px(
    abs_col: u32,
    font_pt: f32,
    zoom_scale: f32,
    cell_meta: &CellMetaMap,
    multi_col_merged: &HashSet<(u32, u32)>,
) -> f32 {
    let css = format!("{font_pt}px system-ui");
    let header_title = col_index_to_letters(abs_col);
    let mut widest_px = (measure_text(&css, &header_title).0 * 1.1).max(22.0 * zoom_scale);
    for (&(r, c), (disp, _)) in cell_meta {
        if c != abs_col || disp.is_empty() || multi_col_merged.contains(&(r, c)) {
            continue;
        }
        for line in disp.lines() {
            let line_w = measure_text(&css, line).0 * 1.04;
            if line_w > widest_px {
                widest_px = line_w;
            }
        }
    }
    let pad = 22.0 * zoom_scale.max(0.7);
    let min_w = (44.0 * zoom_scale).max(MIN_COL_WIDTH_PX);
    let max_w = (480.0 * zoom_scale).min(MAX_COL_WIDTH_PX);
    (widest_px + pad).ceil().clamp(min_w, max_w)
}

fn maybe_request_shifted_columns(
    range: DataTableRange,
    prepared: Memo<Option<PreparedViewportGrid>>,
    bridge: &OfficeBridge,
) {
    let Some((sheet_index, row_start, col_start, row_count_window, col_count, total_cols)) =
        prepared.with_untracked(|g| {
            g.as_ref().map(|p| {
                (
                    p.sheet_index,
                    p.row_start,
                    p.col_start,
                    p.row_count_window,
                    p.col_count,
                    p.total_cols,
                )
            })
        })
    else {
        return;
    };
    if range.end + 3 >= col_count && col_start + col_count < total_cols {
        // Expand `col_count` up to 64 first while keeping `col_start == 0` so frozen left
        // columns stay anchored across wide tables (`A..BL`) without shifting out.
        if col_start == 0 && col_count < 64 {
            let expanded_cols = (col_count + 24).min(64).min(total_cols.max(26));
            if expanded_cols > col_count {
                let (clamped_rows, clamped_cols) =
                    clamp_xlsx_viewport_dimensions(row_count_window, expanded_cols);
                bridge.send(OfficeUiCommand::SheetViewportChanged {
                    sheet_index,
                    row_start,
                    col_start: 0,
                    row_count: clamped_rows,
                    col_count: clamped_cols,
                });
                return;
            }
        }
        let next_col_start = (col_start + range.start).saturating_sub(4);
        if next_col_start != col_start {
            let (clamped_rows, clamped_cols) =
                clamp_xlsx_viewport_dimensions(row_count_window, col_count);
            bridge.send(OfficeUiCommand::SheetViewportChanged {
                sheet_index,
                row_start,
                col_start: next_col_start,
                row_count: clamped_rows,
                col_count: clamped_cols,
            });
        }
    } else if range.start <= 1 && col_start > 0 {
        let next_col_start = col_start.saturating_sub(col_count / 2);
        let (clamped_rows, clamped_cols) =
            clamp_xlsx_viewport_dimensions(row_count_window, col_count);
        bridge.send(OfficeUiCommand::SheetViewportChanged {
            sheet_index,
            row_start,
            col_start: next_col_start,
            row_count: clamped_rows,
            col_count: clamped_cols,
        });
    }
}

fn parse_primary_cell_from_anchor(anchor: &str) -> (u32, u32) {
    let coord = anchor.rsplit_once('!').map_or(anchor, |(_, c)| c);
    let primary_a1 = coord.split(':').next().unwrap_or("A1");
    parse_a1_cell_zero_based(primary_a1).unwrap_or((0, 0))
}

fn resolve_selected_cell_edit(
    snap: &OfficeUiSnapshot,
    prepared: &Memo<Option<PreparedViewportGrid>>,
    optimistic_cell: Option<(usize, u32, u32)>,
    edit_serial_counter: Signal<u64>,
    origin: XlsxEditFocusOrigin,
    mode: CellEditSeedMode,
) -> Option<(ActiveCellEdit, String)> {
    let (sheet_index, sheet_name, can_edit, cell_meta) = prepared.with_untracked(|g| {
        g.as_ref().map(|p| {
            (
                p.sheet_index,
                p.sheet_name.clone(),
                p.can_edit,
                Arc::clone(&p.cell_meta),
            )
        })
    })?;
    if !can_edit {
        return None;
    }
    let (r, abs_col) = if let Some((opt_sheet, opt_r, opt_c)) = optimistic_cell
        && opt_sheet == sheet_index
    {
        (opt_r, opt_c)
    } else {
        snap.selection
            .as_ref()
            .map_or((0, 0), |s| parse_primary_cell_from_anchor(&s.anchor))
    };
    let cell_a1 = format!("{}{}", col_index_to_letters(abs_col), r + 1);
    let existing = cell_meta
        .get(&(r, abs_col))
        .map(|(disp, raw)| raw.clone().unwrap_or_else(|| disp.clone()))
        .or_else(|| {
            snap.selection.as_ref().and_then(|sel| {
                (parse_primary_cell_from_anchor(&sel.anchor) == (r, abs_col))
                    .then(|| sel.formula_or_raw.clone().unwrap_or_default())
            })
        })
        .unwrap_or_default();
    let (initial_value, initial_draft, seed_caret_utf16) = compute_cell_edit_seed(existing, mode);
    Some((
        ActiveCellEdit {
            edit_serial: next_edit_serial(edit_serial_counter),
            sheet_index,
            sheet_name,
            row: r,
            abs_col,
            cell_a1,
            initial_value,
            seed_caret_utf16,
            origin,
        },
        initial_draft,
    ))
}

#[allow(clippy::too_many_arguments)]
fn mount_persistent_data_table(
    effective_snap: Memo<Arc<OfficeUiSnapshot>>,
    prepared: Memo<Option<PreparedViewportGrid>>,
    formula_editing: Signal<bool>,
    formula_draft: Signal<String>,
    active_cell_edit: Signal<Option<ActiveCellEdit>>,
    pending_xlsx_cut: Signal<Option<PendingXlsxCut>>,
    format_painter_source: Signal<Option<(usize, String)>>,
    edit_serial_counter: Signal<u64>,
    bridge: Arc<OfficeBridge>,
) -> impl IntoElement {
    let dt_ref = component_ref::<DataTable>();
    let last_h_scroll_serial = signal(0_u64);
    let user_col_widths_pt = signal(HashMap::<(usize, u32), (String, f32)>::new());
    let live_col_widths = signal(Vec::<f32>::new());
    let scroll_x = signal(0.0_f32);
    let scroll_y = signal(0.0_f32);
    let table_total_w = signal(0.0_f32);
    let table_total_h = signal(0.0_f32);
    let active_resize = signal(None::<ActiveColResize>);
    let hovered_divider = signal(None::<usize>);
    let active_row_resize = signal(None::<ActiveRowResize>);
    let hovered_row_divider = signal(None::<u32>);
    let user_row_heights_pt = signal(HashMap::<(usize, u32), (String, f32)>::new());
    // Tracks the latest selected primary `(sheet_index, row, abs_col)` locally
    // at 0 ms so rapid sequences like `ArrowDown -> 5 -> Enter -> 6` immediately
    // target the newly selected cell even before an async snapshot round-trip.
    let optimistic_primary_cell = signal(None::<(usize, u32, u32)>);

    {
        let last_synced_anchor: Rc<RefCell<Option<(usize, String)>>> = Rc::new(RefCell::new(None));
        effect(move || {
            let snap = effective_snap.get();
            let anchor = snap
                .selection
                .as_ref()
                .map(|s| s.anchor.clone())
                .unwrap_or_default();
            let key = (snap.active_sheet_index, anchor.clone());
            let mut prev = last_synced_anchor.borrow_mut();
            if prev.as_ref() != Some(&key) {
                *prev = Some(key);
                let (r, c) = if anchor.is_empty() {
                    (0, 0)
                } else {
                    parse_primary_cell_from_anchor(&anchor)
                };
                optimistic_primary_cell.set(Some((snap.active_sheet_index, r, c)));
            }
        });
    }

    // While a pending Excel `Ctrl/Cmd+X` cut rectangle is active (and no in-cell
    // editor is open), pressing `Escape` cancels the pending cut first without
    // clearing the user's current cell selection.
    {
        effect(move || {
            if pending_xlsx_cut.get().is_none() || formula_editing.get() {
                return;
            }
            on_key_with(
                "escape",
                KeyOptions {
                    when: nsh_core::keymap::When::NotEditing,
                    over_focused: nsh_core::keymap::OverFocused::Always,
                    ..KeyOptions::default()
                },
                move |_| {
                    pending_xlsx_cut.set(None);
                },
            );
        });
    }

    // Sync keyboard `F2` (which flips `formula_editing` to `true` from `lib.rs`)
    // and global `Escape` (which flips `formula_editing` to `false`) with the
    // floating Excel-style in-cell editor.
    {
        let table_handle = dt_ref;
        effect(move || {
            let editing = formula_editing.get();
            untracked(|| {
                if editing {
                    if active_cell_edit.get_untracked().is_none()
                        && let Some((next_edit, initial_draft)) = resolve_selected_cell_edit(
                            &effective_snap.get_untracked(),
                            &prepared,
                            optimistic_primary_cell.get_untracked(),
                            edit_serial_counter,
                            XlsxEditFocusOrigin::InCell,
                            CellEditSeedMode::ExistingContent,
                        )
                    {
                        if let Some(api) = table_handle.api::<DataTableApi>() {
                            let target_vr = prepared.with_untracked(|g| {
                                g.as_ref().map_or(next_edit.row, |p| {
                                    p.row_mapping.excel_to_visual_floor(next_edit.row)
                                })
                            });
                            api.scroll_to_row(target_vr, Some(false));
                            api.scroll_to_column(format!("c{}", next_edit.abs_col), Some(false));
                        }
                        formula_draft.set(initial_draft);
                        active_cell_edit.set(Some(next_edit));
                    }
                } else if active_cell_edit.get_untracked().is_some() {
                    active_cell_edit.set(None);
                    if let Some(api) = table_handle.api::<DataTableApi>() {
                        api.focus();
                    }
                }
            });
        });
    }

    {
        let table_handle = dt_ref;
        effect(move || {
            if let Some((serial, dx)) = effective_snap.with(|s| s.h_scroll_request)
                && serial > last_h_scroll_serial.get_untracked()
            {
                last_h_scroll_serial.set(serial);
                if let Some(api) = table_handle.api::<DataTableApi>() {
                    let cur = api.scroll_offset();
                    api.scroll_to_offset(
                        Point {
                            x: Points((cur.x.0 + dx).max(0.0)),
                            y: cur.y,
                        },
                        Some(false),
                    );
                }
            }
        });
    }

    // Stable single Renderer instance shared across snapshots ONLY for columns
    // carrying AI Proposal (`P`) or Review Note (`#N`) badges; all standard
    // spreadsheet columns stay on DataTable's zero-relayout native leaf-Text path.
    let badge_cell_renderer = Renderer::new(move |cell: &DataTableCell| {
        let snap = effective_snap.get_untracked();
        let theme = OfficeTheme::from_snapshot(&snap);
        let base = theme.base;
        let (col_start, font_pt, row_h, badge_arc, row_mapping) = prepared.with_untracked(|g| {
            if let Some(p) = g.as_ref() {
                (
                    p.col_start,
                    p.font_pt,
                    p.row_h,
                    Some(Arc::clone(&p.badge_map)),
                    Some(Arc::clone(&p.row_mapping)),
                )
            } else {
                (0, 12.0, 27.0, None, None)
            }
        });
        let abs_col = col_start + cell.column;
        let excel_row = row_mapping
            .as_ref()
            .map_or(cell.row, |m| m.visual_to_excel(cell.row));
        let vis = badge_arc
            .as_ref()
            .and_then(|m| m.get(&(excel_row, abs_col)));

        let mut box_el = view()
            .relative()
            .w_full()
            .h_full()
            .px(px(8.0))
            .flex_row()
            .items_center()
            .gap(px(4.0));

        if vis.is_some_and(|v| v.is_numeric) {
            box_el = box_el.justify_end();
        }
        if let Some(bg) = vis.and_then(|v| {
            if v.has_pending {
                Some(theme.proposal_wash)
            } else {
                v.fill_color
            }
        }) && !cell.selected
        {
            box_el = box_el.bg(bg);
        }

        let resolved_fg = vis
            .and_then(|v| v.text_color)
            .or_else(|| vis.is_some_and(|v| v.has_hyperlink).then_some(base.primary))
            .unwrap_or(base.fg);
        let mut txt = text(cell.text.clone())
            .flex_1()
            .min_w(px(0.0))
            .number_of_lines(1)
            .line_height(nsh_core::LineHeight::from(px(row_h)))
            .text_size(px(font_pt))
            .text_color(resolved_fg)
            .truncate();
        if let Some(v) = vis {
            if v.bold {
                txt = txt.font_weight(FontWeight::SEMIBOLD);
            }
            if v.italic {
                txt = txt.italic();
            }
            if v.underline || v.has_hyperlink {
                txt = txt.underline();
            }
            if v.strikethrough {
                txt = txt.line_through();
            }
            if v.is_numeric {
                txt = txt.tabular_nums().text_right();
            }
        }
        box_el = box_el.child(txt);

        if let Some(v) = vis {
            if v.has_validation {
                box_el = box_el.child(
                    text("▾")
                        .text_size(px(10.0))
                        .text_color(base.fg_muted)
                        .flex_shrink_0(),
                );
            }
            if v.has_pending {
                box_el = box_el.child(flow_review_badge("P", base.primary, base.primary_fg));
            } else if let Some(n) = v.note_num {
                box_el = box_el.child(flow_review_badge(
                    &format!("#{n}"),
                    base.warning,
                    base.canvas_bg,
                ));
            }
            if v.has_comment {
                box_el = box_el.child(
                    view()
                        .absolute()
                        .top(px(1.5))
                        .right(px(1.5))
                        .size(px(5.0))
                        .rounded(px(1.5))
                        .bg(base.warning)
                        .pointer_events(PointerEvents::None),
                );
            }
        }

        box_el
    });

    let columns_memo = computed(move || {
        let overrides = user_col_widths_pt.get();
        let badge_renderer = badge_cell_renderer.clone();
        prepared.with(|g_opt| {
            let Some(p) = g_opt.as_ref() else {
                return Vec::new();
            };
            p.columns
                .iter()
                .enumerate()
                .map(|(lc, col)| {
                    let mut c = col.clone();
                    let abs_col = p.col_start + lc as u32;
                    if let Some((ver, base_pt)) = overrides.get(&(p.sheet_index, abs_col))
                        && (!p.can_edit || ver == &p.doc_version)
                    {
                        c.width = Some(Points(
                            (*base_pt * p.zoom_scale).clamp(MIN_COL_WIDTH_PX, MAX_COL_WIDTH_PX),
                        ));
                    }
                    if p.badge_cols.get(lc).copied().unwrap_or(false) {
                        c.render_cell = Some(badge_renderer.clone());
                    }
                    c
                })
                .collect::<Vec<_>>()
        })
    });

    // Keep `live_col_widths` synchronized whenever `columns_memo` updates
    // (initial mount, sheet switch, viewport scroll shift, or zoom change).
    {
        effect(move || {
            let next_widths: Vec<f32> = columns_memo.with(|cols| {
                cols.iter()
                    .map(|c| {
                        if c.hidden {
                            0.0
                        } else {
                            c.width.map_or(104.0, |w| w.0)
                        }
                    })
                    .collect()
            });
            if active_resize.with_untracked(Option::is_none) {
                live_col_widths.set(next_widths);
            }
        });
    }

    let lead_width_memo = computed(move || {
        prepared.with(|g| {
            g.as_ref()
                .map_or(40.0, |p| compute_lead_width(p.total_rows, p.font_pt))
        })
    });

    let frozen_local_memo = computed(move || {
        prepared.with(|g| {
            g.as_ref().map_or(0usize, |p| {
                p.frozen_cols.saturating_sub(p.col_start) as usize
            })
        })
    });

    let pinned_rows_memo = computed(move || {
        let th = table_total_h.get();
        prepared.with(|g| {
            g.as_ref().map_or(0_u32, |p| {
                compute_effective_pinned_rows(
                    p.row_mapping.pinned_excel_rows.len() as u32,
                    p.row_h,
                    th,
                )
            })
        })
    });

    let has_hidden_rows_memo = computed(move || {
        prepared.with(|g| g.as_ref().is_some_and(|p| p.row_mapping.has_hidden_rows()))
    });

    let handle_slots_memo = computed(move || {
        let count = prepared.with(|g| g.as_ref().map_or(0usize, |p| p.col_count as usize));
        (0..count).collect::<Vec<usize>>()
    });

    let b_sel = Arc::clone(&bridge);
    let b_dbl = Arc::clone(&bridge);
    let b_cell_edit = Arc::clone(&bridge);
    let b_fill = Arc::clone(&bridge);
    let b_frozen_rows = Arc::clone(&bridge);
    let b_gutter = Arc::clone(&bridge);
    let b_row_resize = Arc::clone(&bridge);
    let b_rows = Arc::clone(&bridge);
    let b_cols = Arc::clone(&bridge);
    let b_cols_after_resize = bridge;
    let active_fill_drag = signal(None::<ActiveFillDrag>);

    let controlled_selection = computed(move || {
        let snap = effective_snap.get();
        let sel = snap.selection.as_ref()?;
        prepared.with(|g_opt| {
            let g = g_opt.as_ref()?;
            map_anchor_to_table_selection_with_mapping(
                &sel.anchor,
                g.col_start,
                g.col_count,
                Some(&g.row_mapping),
            )
        })
    });

    let table_el = data_table()
        .component_ref(&dt_ref)
        .columns(move || columns_memo.get())
        .data(move || {
            prepared.with(|g| {
                g.as_ref()
                    .map(|p| p.rows.clone())
                    .unwrap_or_else(|| DataTableRows::new(0))
            })
        })
        .cell_classes(move || {
            prepared.with(|g| {
                g.as_ref()
                    .map(|p| p.cell_classes.clone())
                    .unwrap_or_default()
            })
        })
        .row_count(move || prepared.with(|g| g.as_ref().map(|p| p.row_mapping.visible_total_rows)))
        .data_start(move || {
            prepared.with(|g| g.as_ref().map_or(0, |p| p.row_mapping.visual_data_start))
        })
        .row_height(move || Points(prepared.with(|g| g.as_ref().map_or(27.0, |p| p.row_h))))
        .header_height(Some(Points(HEADER_HEIGHT_PX)))
        .row_header(Some(true))
        .cell_selectable(true)
        .cell_range_selectable(true)
        .selection(move || controlled_selection.get())
        .movable_columns(false)
        .resizable_columns(false)
        .font_size(move || Points(prepared.with(|g| g.as_ref().map_or(12.0, |p| p.font_pt))))
        .render_header_cell(move |head: &DataTableHeaderCell| {
            text(head.title.clone())
                .number_of_lines(1)
                .w_full()
                .text_center()
        })
        .styles(move || {
            let snap = effective_snap.get();
            build_spreadsheet_styles(OfficeTheme::from_snapshot(&snap))
        })
        .on_scroll(move |ev: &DataTableEvent| {
            if let DataTableEvent::Scroll(offset, _, _) = ev {
                if (scroll_x.get_untracked() - offset.x.0).abs() > 0.01 {
                    scroll_x.set(offset.x.0);
                }
                if (scroll_y.get_untracked() - offset.y.0).abs() > 0.01 {
                    scroll_y.set(offset.y.0);
                }
            }
        })
        .on_selection_change(move |sel: &Option<DataTableSelection>| {
            let Some(sel) = sel else {
                return;
            };
            let Some((sheet_index, sheet_name, col_start, editable_doc, cell_meta, row_mapping)) =
                prepared.with_untracked(|g| {
                    g.as_ref().map(|p| {
                        (
                            p.sheet_index,
                            p.sheet_name.clone(),
                            p.col_start,
                            p.editable_doc,
                            Arc::clone(&p.cell_meta),
                            Arc::clone(&p.row_mapping),
                        )
                    })
                })
            else {
                return;
            };
            // Like Excel, clicking away to another cell while editing commits
            // any modified draft on the previous cell before moving selection.
            let pending_commit = active_cell_edit.get_untracked().and_then(|edit| {
                let draft = formula_draft.get_untracked();
                (draft != edit.initial_value).then_some((edit.sheet_index, edit.cell_a1, draft))
            });
            active_cell_edit.set(None);
            formula_editing.set(false);
            let mut selected_target_a1: Option<String> = None;
            if let Some(range) = sel.range {
                let vr1 = range.start.row.min(range.end.row);
                let vr2 = range.start.row.max(range.end.row);
                let r1 = row_mapping.visual_to_excel(vr1);
                let r2 = row_mapping.visual_to_excel(vr2);
                let c1 = col_start + range.start.column.min(range.end.column);
                let c2 = col_start + range.start.column.max(range.end.column);
                optimistic_primary_cell.set(Some((sheet_index, r1, c1)));
                let a1_start = format!("{}{}", col_index_to_letters(c1), r1 + 1);
                let a1_end = format!("{}{}", col_index_to_letters(c2), r2 + 1);
                let range_str = if a1_start == a1_end {
                    a1_start
                } else {
                    format!("{a1_start}:{a1_end}")
                };
                selected_target_a1 = Some(range_str.clone());
                let anchor = format!("{sheet_name}!{range_str}");
                let formula_or_raw = cell_meta.get(&(r1, c1)).and_then(|(_, raw)| raw.clone());
                b_sel.send(OfficeUiCommand::SelectAnchor {
                    anchor,
                    label: range_str,
                    formula_or_raw,
                    editable: editable_doc,
                });
            } else if let (Some(vr), Some(c)) = (sel.row, sel.column) {
                let r = row_mapping.visual_to_excel(vr);
                let abs_col = col_start + c;
                optimistic_primary_cell.set(Some((sheet_index, r, abs_col)));
                let a1 = format!("{}{}", col_index_to_letters(abs_col), r + 1);
                selected_target_a1 = Some(a1.clone());
                let anchor = format!("{sheet_name}!{a1}");
                let (disp, formula_or_raw) = cell_meta
                    .get(&(r, abs_col))
                    .cloned()
                    .unwrap_or_else(|| (String::new(), None));
                let label = if disp.is_empty() {
                    a1
                } else {
                    format!("{a1} = {disp}")
                };
                b_sel.send(OfficeUiCommand::SelectAnchor {
                    anchor,
                    label,
                    formula_or_raw,
                    editable: editable_doc,
                });
            } else if let Some(vr) = sel.row {
                let r = row_mapping.visual_to_excel(vr);
                optimistic_primary_cell.set(Some((sheet_index, r, 0)));
                let last_col = prepared.with_untracked(|g| {
                    g.as_ref()
                        .map_or(25, |p| p.col_start + p.col_count.saturating_sub(1))
                });
                let range_str = format!("A{}:{}{}", r + 1, col_index_to_letters(last_col), r + 1);
                selected_target_a1 = Some(range_str.clone());
                let anchor = format!("{sheet_name}!{range_str}");
                b_sel.send(OfficeUiCommand::SelectAnchor {
                    anchor,
                    label: range_str,
                    formula_or_raw: None,
                    editable: editable_doc,
                });
            } else if let Some(c) = sel.column {
                let abs_col = col_start + c;
                optimistic_primary_cell.set(Some((sheet_index, 0, abs_col)));
                let col_ltr = col_index_to_letters(abs_col);
                let last_row = row_mapping.window_excel_rows.last().copied().unwrap_or(59);
                let range_str = format!("{col_ltr}1:{col_ltr}{}", last_row + 1);
                selected_target_a1 = Some(range_str.clone());
                let anchor = format!("{sheet_name}!{range_str}");
                b_sel.send(OfficeUiCommand::SelectAnchor {
                    anchor,
                    label: range_str,
                    formula_or_raw: None,
                    editable: editable_doc,
                });
            }
            if let Some((fp_sheet, fp_source)) = format_painter_source.get_untracked() {
                if fp_sheet == sheet_index {
                    if let Some(dst_a1) = selected_target_a1
                        && dst_a1 != fp_source
                    {
                        format_painter_source.set(None);
                        b_sel.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxApplyFormat {
                                sheet_index,
                                source_range_a1: fp_source,
                                target_range_a1: dst_a1,
                            },
                        ]));
                    }
                } else {
                    format_painter_source.set(None);
                }
            }
            if let Some((commit_sheet, commit_a1, commit_val)) = pending_commit {
                pending_xlsx_cut.set(None);
                b_sel.send(OfficeUiCommand::ApplyEdits(vec![
                    OfficeEditOperation::XlsxSetCellInput {
                        sheet_index: commit_sheet,
                        cell_a1: commit_a1,
                        input: commit_val,
                    },
                ]));
            }
        })
        .on_double_press({
            let table_handle = dt_ref;
            move |target: &DataTableTarget| {
                let (Some(vr), Some(c)) = (target.row, target.column) else {
                    return;
                };
                let Some((
                    sheet_index,
                    sheet_name,
                    col_start,
                    editable_doc,
                    can_edit,
                    cell_meta,
                    row_mapping,
                )) = prepared.with_untracked(|g| {
                    g.as_ref().map(|p| {
                        (
                            p.sheet_index,
                            p.sheet_name.clone(),
                            p.col_start,
                            p.editable_doc,
                            p.can_edit,
                            Arc::clone(&p.cell_meta),
                            Arc::clone(&p.row_mapping),
                        )
                    })
                })
                else {
                    return;
                };
                let r = row_mapping.visual_to_excel(vr);
                let abs_col = col_start + c;
                optimistic_primary_cell.set(Some((sheet_index, r, abs_col)));
                let a1 = format!("{}{}", col_index_to_letters(abs_col), r + 1);
                let anchor = format!("{sheet_name}!{a1}");
                let (disp, formula_or_raw) = cell_meta
                    .get(&(r, abs_col))
                    .cloned()
                    .unwrap_or_else(|| (String::new(), None));
                let seed = formula_or_raw.clone().unwrap_or(disp);
                b_dbl.send(OfficeUiCommand::SelectAnchor {
                    anchor,
                    label: a1.clone(),
                    formula_or_raw,
                    editable: editable_doc,
                });
                if can_edit {
                    if let Some(api) = table_handle.api::<DataTableApi>() {
                        api.scroll_to_row(vr, Some(false));
                        api.scroll_to_column(format!("c{abs_col}"), Some(false));
                    }
                    let (initial_val, draft_val) =
                        if let Some(existing) = active_cell_edit.get_untracked() {
                            if existing.sheet_index == sheet_index
                                && existing.row == r
                                && existing.abs_col == abs_col
                            {
                                (existing.initial_value, formula_draft.get_untracked())
                            } else {
                                let prev_draft = formula_draft.get_untracked();
                                if prev_draft != existing.initial_value {
                                    pending_xlsx_cut.set(None);
                                    b_dbl.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::XlsxSetCellInput {
                                            sheet_index: existing.sheet_index,
                                            cell_a1: existing.cell_a1,
                                            input: prev_draft,
                                        },
                                    ]));
                                }
                                (seed.clone(), seed)
                            }
                        } else {
                            (seed.clone(), seed)
                        };
                    let caret_end = draft_val.encode_utf16().count() as u32;
                    formula_draft.set(draft_val);
                    active_cell_edit.set(Some(ActiveCellEdit {
                        edit_serial: next_edit_serial(edit_serial_counter),
                        sheet_index,
                        sheet_name,
                        row: r,
                        abs_col,
                        cell_a1: a1,
                        initial_value: initial_val,
                        seed_caret_utf16: caret_end,
                        origin: XlsxEditFocusOrigin::InCell,
                    }));
                    formula_editing.set(true);
                }
            }
        })
        .on_visible_rows_change(move |range: &DataTableRange| {
            let Some((sheet_index, col_start, row_count_window, col_count, row_mapping)) = prepared
                .with_untracked(|g| {
                    g.as_ref().map(|p| {
                        (
                            p.sheet_index,
                            p.col_start,
                            p.row_count_window,
                            p.col_count,
                            Arc::clone(&p.row_mapping),
                        )
                    })
                })
            else {
                return;
            };
            let visual_start = row_mapping.visual_data_start;
            let visual_window_end = visual_start.saturating_add(row_count_window);
            if range.start < visual_start || range.end > visual_window_end {
                let next_visual_start = range.start.saturating_sub(20);
                let next_excel_start = row_mapping.visual_to_excel(next_visual_start);
                let desired_rows = (range.end.saturating_sub(range.start) + 56).clamp(72, 160);
                let (clamped_rows, clamped_cols) =
                    clamp_xlsx_viewport_dimensions(desired_rows, col_count);
                b_rows.send(OfficeUiCommand::SheetViewportChanged {
                    sheet_index,
                    row_start: next_excel_start,
                    col_start,
                    row_count: clamped_rows,
                    col_count: clamped_cols,
                });
            }
        })
        .on_visible_columns_change(move |range: &DataTableRange| {
            // Never swap the column window mid-resize drag (which would shift
            // `col_start` and interrupt active column resize tracking).
            if active_resize.with_untracked(Option::is_some) {
                return;
            }
            maybe_request_shifted_columns(*range, prepared, &b_cols);
        })
        .w_full()
        .h_full();

    // Shared drag state & double-tap tracker across centered header divider handles.
    let drag_session: Rc<RefCell<Option<DragResizeSession>>> = Rc::new(RefCell::new(None));
    let trailing_timer: Rc<RefCell<Option<Spawned<()>>>> = Rc::new(RefCell::new(None));
    let last_divider_tap: Rc<Cell<Option<(u32, nsh_core::time::Instant)>>> =
        Rc::new(Cell::new(None));
    {
        let timer_cleanup = Rc::clone(&trailing_timer);
        cleanup(move || {
            timer_cleanup.borrow_mut().take();
        });
    }

    let header_resize_overlay = view()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(HEADER_HEIGHT_PX))
        .overflow_hidden()
        .pointer_events(PointerEvents::BoxNone)
        .child(each(
            handle_slots_memo,
            |&lc: &usize| lc,
            move |lc_sig, _| {
                let lc = lc_sig.get_untracked();
                let bx_memo = computed(move || {
                    let lead = lead_width_memo.get();
                    let frozen_local = frozen_local_memo.get();
                    let sx = scroll_x.get();
                    live_col_widths.with(|widths| {
                        compute_column_boundary_x(lc, lead, frozen_local, widths, sx)
                    })
                });
                let hidden_memo = computed(move || {
                    if active_resize.with(|a| a.is_some_and(|r| r.lc == lc)) {
                        return false;
                    }
                    if live_col_widths.with(|widths| widths.get(lc).copied().unwrap_or(0.0) <= 0.5)
                    {
                        return true;
                    }
                    let Some(bx) = bx_memo.get() else {
                        return true;
                    };
                    let lead = lead_width_memo.get();
                    let frozen_local = frozen_local_memo.get();
                    let fixed_w: f32 = live_col_widths.with(|widths| {
                        let n = frozen_local.min(widths.len());
                        widths[..n].iter().copied().sum()
                    });
                    if lc >= frozen_local && bx < lead + fixed_w - 1.0 {
                        return true;
                    }
                    let tw = table_total_w.get();
                    tw > 0.0 && bx > tw + HANDLE_HALF_HIT_PX
                });
                let highlighted_memo = computed(move || {
                    hovered_divider.get() == Some(lc)
                        || active_resize.with(|a| a.is_some_and(|r| r.lc == lc))
                });
                let has_hidden_neighbor_memo = computed(move || {
                    prepared.with(|g| {
                        g.as_ref().is_some_and(|p| {
                            let abs_col = p.col_start + lc as u32;
                            p.hidden_cols.contains(&(abs_col + 1))
                        })
                    })
                });

                let ds_grant = Rc::clone(&drag_session);
                let ds_move = Rc::clone(&drag_session);
                let ds_release = Rc::clone(&drag_session);
                let ds_cancel = Rc::clone(&drag_session);

                let tt_grant = Rc::clone(&trailing_timer);
                let tt_move = Rc::clone(&trailing_timer);
                let tt_release = Rc::clone(&trailing_timer);
                let tt_cancel = Rc::clone(&trailing_timer);

                let tap_release = Rc::clone(&last_divider_tap);
                let b_after = Arc::clone(&b_cols_after_resize);
                let dt_move = dt_ref;
                let dt_release = dt_ref;
                let dt_cancel = dt_ref;

                view()
                    .role(AccessibilityRole::Splitter)
                    .label(move || {
                        let (col_start, locale) = prepared.with(|g| {
                            let cs = g.as_ref().map_or(0, |p| p.col_start);
                            let loc = effective_snap.with(|s| s.locale);
                            (cs, loc)
                        });
                        let col_ltr = col_index_to_letters(col_start + lc as u32);
                        SharedString::from(locale.tr_fmt(
                            "Resize column {col}",
                            "调整列 {col} 宽度",
                            "調整欄 {col} 寬度",
                            &[("col", col_ltr)],
                        ))
                    })
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .w(px(HANDLE_HALF_HIT_PX * 2.0))
                    .left(move || {
                        Length::from(px(bx_memo.get().unwrap_or(-100.0) - HANDLE_HALF_HIT_PX))
                    })
                    .style_when(move || hidden_memo.get(), |s| s.hidden())
                    .cursor(Cursor::ColResize)
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .on_mouse_enter(move |_: &MouseEvent| {
                        hovered_divider.set(Some(lc));
                    })
                    .on_mouse_leave(move |_: &MouseEvent| {
                        if hovered_divider.get_untracked() == Some(lc) {
                            hovered_divider.set(None);
                        }
                    })
                    .claim_touches(TouchClaim::on_start())
                    .keep_touches(true)
                    .on_responder_grant(move |_: &ResponderEvent| {
                        tt_grant.borrow_mut().take();
                        let start_w = live_col_widths
                            .with_untracked(|w| w.get(lc).copied())
                            .unwrap_or(104.0);
                        let col_start =
                            prepared.with_untracked(|g| g.as_ref().map_or(0, |p| p.col_start));
                        let abs_col = col_start + lc as u32;
                        *ds_grant.borrow_mut() = Some(DragResizeSession {
                            lc,
                            abs_col,
                            start_w,
                            last_applied_w: start_w,
                            pending_w: None,
                            last_apply_at: None,
                            moved: false,
                        });
                        active_resize.set(Some(ActiveColResize {
                            lc,
                            abs_col,
                            start_w,
                            current_w: start_w,
                            moved: false,
                        }));
                    })
                    .on_responder_move(move |e: &ResponderEvent| {
                        let dx = e.gesture.delta.x.0;
                        let now = nsh_core::time::now();
                        let mut apply_now: Option<(u32, f32)> = None;
                        let mut schedule_trailing = false;
                        {
                            let mut borrow = ds_move.borrow_mut();
                            let Some(sess) = borrow.as_mut() else {
                                return;
                            };
                            if sess.lc != lc {
                                return;
                            }
                            let target_w =
                                (sess.start_w + dx).clamp(MIN_COL_WIDTH_PX, MAX_COL_WIDTH_PX);
                            sess.moved |= dx.abs() > RESIZE_MOVE_SLOP_PX;
                            // 1. Update 1:1 cursor-locked guide line & width pill immediately (O(1)).
                            active_resize.set(Some(ActiveColResize {
                                lc,
                                abs_col: sess.abs_col,
                                start_w: sess.start_w,
                                current_w: target_w,
                                moved: sess.moved,
                            }));

                            // 2. Frame-pace DataTable column relayout to 60 fps (16 ms) so
                            // high-frequency 500–1000 Hz pointer packets never stall the engine.
                            if sess.moved && (target_w - sess.last_applied_w).abs() >= 0.5 {
                                let ready = sess.last_apply_at.is_none_or(|t| {
                                    now.duration_since(t)
                                        >= Duration::from_millis(LIVE_RESIZE_FRAME_MS)
                                });
                                if ready {
                                    sess.last_applied_w = target_w;
                                    sess.last_apply_at = Some(now);
                                    sess.pending_w = None;
                                    apply_now = Some((sess.abs_col, target_w));
                                } else {
                                    sess.pending_w = Some(target_w);
                                    schedule_trailing = tt_move.borrow().is_none();
                                }
                            }
                        }
                        if let Some((abs_col, w)) = apply_now {
                            tt_move.borrow_mut().take();
                            apply_live_column_width(&dt_move, live_col_widths, lc, abs_col, w);
                        } else if schedule_trailing {
                            let ds_timer = Rc::clone(&ds_move);
                            let tt_timer = Rc::clone(&tt_move);
                            let dt_timer = dt_move;
                            let task = set_timeout(
                                Duration::from_millis(LIVE_RESIZE_FRAME_MS),
                                move || {
                                    tt_timer.borrow_mut().take();
                                    let pending = {
                                        let mut borrow = ds_timer.borrow_mut();
                                        borrow.as_mut().and_then(|sess| {
                                            let w = sess.pending_w.take()?;
                                            sess.last_applied_w = w;
                                            sess.last_apply_at = Some(nsh_core::time::now());
                                            Some((sess.lc, sess.abs_col, w))
                                        })
                                    };
                                    if let Some((slot_lc, abs_col, w)) = pending {
                                        apply_live_column_width(
                                            &dt_timer,
                                            live_col_widths,
                                            slot_lc,
                                            abs_col,
                                            w,
                                        );
                                    }
                                },
                            );
                            *tt_move.borrow_mut() = Some(task);
                        }
                    })
                    .on_responder_release(move |e: &ResponderEvent| {
                        tt_release.borrow_mut().take();
                        let Some(sess) = ds_release.borrow_mut().take() else {
                            active_resize.set(None);
                            return;
                        };
                        active_resize.set(None);
                        let dx = e.gesture.delta.x.0;
                        let now = nsh_core::time::now();

                        if !sess.moved && dx.abs() <= RESIZE_MOVE_SLOP_PX {
                            let prev = tap_release.take();
                            if let Some((prev_col, at)) = prev
                                && prev_col == sess.abs_col
                                && now.duration_since(at) < Duration::from_millis(DOUBLE_TAP_MS)
                            {
                                let sel_anchor = effective_snap.with_untracked(|s| {
                                    s.selection.as_ref().map(|sel| sel.anchor.clone())
                                });
                                let (fit_c1, fit_c2, fit_range_a1) =
                                    plan_xlsx_autofit_columns(sess.abs_col, sel_anchor.as_deref());
                                if let Some((
                                    doc_version,
                                    sheet_index,
                                    col_start,
                                    col_count,
                                    font_pt,
                                    zoom_scale,
                                    can_edit,
                                    cell_meta,
                                    multi_col_merged,
                                )) = prepared.with_untracked(|g| {
                                    g.as_ref().map(|p| {
                                        (
                                            p.doc_version.clone(),
                                            p.sheet_index,
                                            p.col_start,
                                            p.col_count,
                                            p.font_pt,
                                            p.zoom_scale,
                                            p.can_edit,
                                            Arc::clone(&p.cell_meta),
                                            Arc::clone(&p.multi_col_merged),
                                        )
                                    })
                                }) {
                                    for fit_col in fit_c1..=fit_c2 {
                                        let mut w = measure_optimistic_autofit_width_px(
                                            fit_col,
                                            font_pt,
                                            zoom_scale,
                                            &cell_meta,
                                            &multi_col_merged,
                                        );
                                        let has_multi_merge =
                                            multi_col_merged.iter().any(|&(_, mc)| mc == fit_col);
                                        if !has_multi_merge
                                            && let Some(api) = dt_release.api::<DataTableApi>()
                                            && let Ok(dt_fitted) =
                                                api.fit_column(format!("c{fit_col}"))
                                        {
                                            let max_fit =
                                                (480.0 * zoom_scale).min(MAX_COL_WIDTH_PX);
                                            w = w.max(dt_fitted.0).clamp(MIN_COL_WIDTH_PX, max_fit);
                                        }
                                        if fit_col >= col_start && fit_col < col_start + col_count {
                                            let fit_lc = (fit_col - col_start) as usize;
                                            apply_live_column_width(
                                                &dt_release,
                                                live_col_widths,
                                                fit_lc,
                                                fit_col,
                                                w,
                                            );
                                        }
                                        user_col_widths_pt.update(|map| {
                                            map.insert(
                                                (sheet_index, fit_col),
                                                (doc_version.clone(), w / zoom_scale.max(0.1)),
                                            );
                                        });
                                    }
                                    if can_edit {
                                        b_after.send(OfficeUiCommand::ApplyEdits(vec![
                                            OfficeEditOperation::XlsxAutoFitColumns {
                                                sheet_index,
                                                range_a1: fit_range_a1,
                                            },
                                        ]));
                                    }
                                }
                            } else {
                                tap_release.set(Some((sess.abs_col, now)));
                            }
                            return;
                        }

                        tap_release.set(None);
                        let final_w = (sess.start_w + dx).clamp(MIN_COL_WIDTH_PX, MAX_COL_WIDTH_PX);
                        apply_live_column_width(
                            &dt_release,
                            live_col_widths,
                            sess.lc,
                            sess.abs_col,
                            final_w,
                        );
                        if let Some((doc_version, sheet_index, zoom_scale, can_edit)) = prepared
                            .with_untracked(|g| {
                                g.as_ref().map(|p| {
                                    (
                                        p.doc_version.clone(),
                                        p.sheet_index,
                                        p.zoom_scale,
                                        p.can_edit,
                                    )
                                })
                            })
                        {
                            let base_pt = final_w / zoom_scale.max(0.1);
                            user_col_widths_pt.update(|map| {
                                map.insert((sheet_index, sess.abs_col), (doc_version, base_pt));
                            });
                            if can_edit {
                                b_after.send(OfficeUiCommand::ApplyEdits(vec![
                                    OfficeEditOperation::XlsxSetColumnWidth {
                                        sheet_index,
                                        range_a1: format!(
                                            "{}1",
                                            col_index_to_letters(sess.abs_col)
                                        ),
                                        width_pt: Some(base_pt.round().clamp(24.0, 900.0) as u16),
                                    },
                                ]));
                            }
                        }
                        if let Some(api) = dt_release.api::<DataTableApi>() {
                            maybe_request_shifted_columns(
                                api.visible_columns(),
                                prepared,
                                &b_after,
                            );
                        }
                    })
                    .on_responder_terminate(move |_: &ResponderEvent| {
                        tt_cancel.borrow_mut().take();
                        let prev = ds_cancel.borrow_mut().take();
                        active_resize.set(None);
                        if let Some(sess) = prev {
                            apply_live_column_width(
                                &dt_cancel,
                                live_col_widths,
                                sess.lc,
                                sess.abs_col,
                                sess.start_w,
                            );
                        }
                    })
                    .child(
                        view()
                            .w(px(2.0))
                            .h(px(14.0))
                            .rounded(px(1.0))
                            .pointer_events(PointerEvents::None)
                            .bg(move || {
                                let base = OfficeTheme::from_snapshot(&effective_snap.get()).base;
                                if highlighted_memo.get() {
                                    base.primary
                                } else if has_hidden_neighbor_memo.get() {
                                    vibex_nsh_ui::with_alpha(
                                        base.primary,
                                        if base.dark { 0.80 } else { 0.72 },
                                    )
                                } else {
                                    vibex_nsh_ui::with_alpha(base.primary, 0.0)
                                }
                            }),
                    )
            },
        ));

    // Full-height 1:1 cursor-locked column resize guide line & live width pill.
    let guide_x_memo = computed(move || {
        let r = active_resize.get()?;
        if !r.moved {
            return None;
        }
        let lead = lead_width_memo.get();
        let frozen_local = frozen_local_memo.get();
        let sx = scroll_x.get();
        live_col_widths.with(|widths| {
            compute_resize_guide_x(r.lc, r.current_w, lead, frozen_local, widths, sx)
        })
    });

    let active_resize_guide_overlay = when(
        move || guide_x_memo.get().is_some(),
        move || {
            view()
                .absolute()
                .inset_0()
                .overflow_hidden()
                .pointer_events(PointerEvents::None)
                .child(
                    view()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .w(px(1.5))
                        .left(move || Length::from(px(guide_x_memo.get().unwrap_or(0.0) - 0.75)))
                        .bg(move || {
                            OfficeTheme::from_snapshot(&effective_snap.get())
                                .base
                                .primary
                        }),
                )
                .child(
                    view()
                        .absolute()
                        .top(px(3.0))
                        .left(move || {
                            let gx = guide_x_memo.get().unwrap_or(0.0);
                            let tw = table_total_w.get();
                            let pill_x = if tw > 96.0 && gx + 84.0 > tw {
                                (gx - 82.0).max(4.0)
                            } else {
                                gx + 6.0
                            };
                            Length::from(px(pill_x))
                        })
                        .h(px(20.0))
                        .px(px(6.0))
                        .rounded(px(5.0))
                        .bg(move || OfficeTheme::from_snapshot(&effective_snap.get()).island_bg)
                        .border_1()
                        .border_color(move || {
                            OfficeTheme::from_snapshot(&effective_snap.get())
                                .base
                                .primary
                        })
                        .flex_row()
                        .items_center()
                        .child(
                            text(move || {
                                active_resize
                                    .get()
                                    .map(|r| {
                                        format!(
                                            "{} · {} px",
                                            col_index_to_letters(r.abs_col),
                                            r.current_w.round() as i32
                                        )
                                    })
                                    .unwrap_or_default()
                            })
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .tabular_nums()
                            .text_color(move || {
                                OfficeTheme::from_snapshot(&effective_snap.get())
                                    .base
                                    .primary
                            }),
                        ),
                )
        },
    );

    // Excel-style floating in-cell editor mounted directly over the active cell
    // whenever typed directly, double-clicked, or activated via `F2`
    // (`XlsxEditFocusOrigin::InCell`).
    let in_cell_mount_key = computed(move || {
        let edit = active_cell_edit.get()?;
        if edit.origin != XlsxEditFocusOrigin::InCell {
            return None;
        }
        Some((
            edit.edit_serial,
            edit.sheet_index,
            edit.sheet_name,
            edit.row,
            edit.abs_col,
            edit.cell_a1,
            edit.seed_caret_utf16,
        ))
    });

    let in_cell_rect_memo = computed(move || {
        let edit = active_cell_edit.get()?;
        if edit.origin != XlsxEditFocusOrigin::InCell {
            return None;
        }
        let (col_start, row_h, font_pt, row_mapping) = prepared.with(|g| {
            let p = g.as_ref()?;
            Some((p.col_start, p.row_h, p.font_pt, Arc::clone(&p.row_mapping)))
        })?;
        let vis_row = row_mapping.excel_to_visual_exact(edit.row)?;
        let lead = lead_width_memo.get();
        let frozen_local = frozen_local_memo.get();
        let pinned_rows = pinned_rows_memo.get();
        let sx = scroll_x.get();
        let sy = scroll_y.get();
        let tw = table_total_w.get();
        let th = table_total_h.get();
        let draft = formula_draft.get();
        let text_css = format!("{font_pt}px system-ui");
        let desired_text_w = if draft.is_empty() {
            0.0
        } else {
            measure_text(&text_css, &draft).0 + 22.0
        };
        live_col_widths.with(|widths| {
            compute_cell_editor_rect_with_frozen_rows(
                vis_row,
                edit.abs_col,
                col_start,
                row_h,
                lead,
                frozen_local,
                pinned_rows,
                widths,
                sx,
                sy,
                tw,
                th,
                desired_text_w,
            )
        })
    });

    let in_cell_editor_overlay = view()
        .absolute()
        .top(px(HEADER_HEIGHT_PX))
        .left_0()
        .right_0()
        .bottom_0()
        .overflow_hidden()
        .pointer_events(PointerEvents::BoxNone)
        .child(dynamic(move || {
            let Some((_serial, sheet_index, sheet_name, _row, _abs_col, cell_a1, caret_end)) =
                in_cell_mount_key.get()
            else {
                return view().into_element();
            };
            let b_submit = Arc::clone(&b_cell_edit);
            let b_tab = Arc::clone(&b_cell_edit);
            let dt_submit = dt_ref;
            let dt_tab = dt_ref;
            let dt_esc = dt_ref;
            let s_name_submit = sheet_name.clone();
            let a1_submit = cell_a1.clone();
            let s_name_tab = sheet_name;
            let a1_tab = cell_a1;

            view()
                .absolute()
                .style_when(move || in_cell_rect_memo.get().is_none(), |s| s.hidden())
                .left(move || Length::from(px(in_cell_rect_memo.get().map_or(0.0, |r| r.left))))
                .top(move || Length::from(px(in_cell_rect_memo.get().map_or(0.0, |r| r.body_top))))
                .w(move || Length::from(px(in_cell_rect_memo.get().map_or(104.0, |r| r.width))))
                .h(move || Length::from(px(in_cell_rect_memo.get().map_or(27.0, |r| r.height))))
                .px(px(6.0))
                .bg(move || {
                    OfficeTheme::from_snapshot(&effective_snap.get())
                        .base
                        .canvas_bg
                })
                .border_2()
                .border_color(move || {
                    OfficeTheme::from_snapshot(&effective_snap.get())
                        .base
                        .primary
                })
                .flex_row()
                .items_center()
                .child(
                    input()
                        .value(move || formula_draft.get())
                        .selected_range((caret_end, caret_end))
                        .auto_focus(true)
                        .caret_color(move || {
                            OfficeTheme::from_snapshot(&effective_snap.get())
                                .base
                                .primary
                        })
                        .text_size(move || {
                            px(prepared.with(|g| g.as_ref().map_or(12.0, |p| p.font_pt)))
                        })
                        .text_color(move || {
                            OfficeTheme::from_snapshot(&effective_snap.get()).base.fg
                        })
                        .w_full()
                        .on_change(move |v: &str| {
                            formula_draft.set(v.to_owned());
                        })
                        .on_key_press(move |k: &str| {
                            if k == "Escape" {
                                active_cell_edit.set(None);
                                formula_editing.set(false);
                                if let Some(api) = dt_esc.api::<DataTableApi>() {
                                    api.focus();
                                }
                            } else if k == "Tab" {
                                pending_xlsx_cut.set(None);
                                let val = formula_draft.get_untracked();
                                let mapping = prepared.with_untracked(|g| {
                                    g.as_ref().map(|p| Arc::clone(&p.row_mapping))
                                });
                                let stepped = commit_active_cell_edit(
                                    active_cell_edit,
                                    formula_editing,
                                    (sheet_index, &s_name_tab, &a1_tab),
                                    val,
                                    (0, 1),
                                    mapping.as_deref(),
                                    &b_tab,
                                );
                                if let Some((nr, nc)) = stepped {
                                    optimistic_primary_cell.set(Some((sheet_index, nr, nc)));
                                }
                                if let Some(api) = dt_tab.api::<DataTableApi>() {
                                    if let Some((nr, nc)) = stepped {
                                        let target_vr = mapping
                                            .as_deref()
                                            .map_or(nr, |m| m.excel_to_visual_floor(nr));
                                        api.scroll_to_row(target_vr, Some(false));
                                        api.scroll_to_column(format!("c{nc}"), Some(false));
                                    }
                                    api.focus();
                                }
                            }
                        })
                        .on_submit(move |v: &str| {
                            pending_xlsx_cut.set(None);
                            let mapping = prepared
                                .with_untracked(|g| g.as_ref().map(|p| Arc::clone(&p.row_mapping)));
                            let stepped = commit_active_cell_edit(
                                active_cell_edit,
                                formula_editing,
                                (sheet_index, &s_name_submit, &a1_submit),
                                v.to_owned(),
                                (1, 0),
                                mapping.as_deref(),
                                &b_submit,
                            );
                            if let Some((nr, nc)) = stepped {
                                optimistic_primary_cell.set(Some((sheet_index, nr, nc)));
                            }
                            if let Some(api) = dt_submit.api::<DataTableApi>() {
                                if let Some((nr, nc)) = stepped {
                                    let target_vr = mapping
                                        .as_deref()
                                        .map_or(nr, |m| m.excel_to_visual_floor(nr));
                                    api.scroll_to_row(target_vr, Some(false));
                                    api.scroll_to_column(format!("c{nc}"), Some(false));
                                }
                                api.focus();
                            }
                        }),
                )
                .into_element()
        }));

    // Excel-style `2 px` dashed accent frame rendered directly over an active
    // `Ctrl/Cmd+X` cut rectangle on the active sheet until pasted or cancelled.
    let cut_overlay_rect_memo = computed(move || {
        let cut = pending_xlsx_cut.get()?;
        let (sheet_index, col_start, row_h, row_mapping) = prepared.with(|g| {
            let p = g.as_ref()?;
            Some((
                p.sheet_index,
                p.col_start,
                p.row_h,
                Arc::clone(&p.row_mapping),
            ))
        })?;
        if cut.sheet_index != sheet_index {
            return None;
        }
        let (vr1, vr2) = row_mapping.excel_range_to_visual(cut.bounds.0, cut.bounds.2)?;
        let vis_bounds = (vr1, cut.bounds.1, vr2, cut.bounds.3);
        let lead = lead_width_memo.get();
        let frozen_local = frozen_local_memo.get();
        let pinned_rows = pinned_rows_memo.get();
        let sx = scroll_x.get();
        let sy = scroll_y.get();
        let tw = table_total_w.get();
        let th = table_total_h.get();
        live_col_widths.with(|widths| {
            compute_range_overlay_rect_with_frozen_rows(
                vis_bounds,
                col_start,
                row_h,
                lead,
                frozen_local,
                pinned_rows,
                widths,
                sx,
                sy,
                tw,
                th,
            )
        })
    });

    let cut_range_overlay = view()
        .absolute()
        .top(px(HEADER_HEIGHT_PX))
        .left_0()
        .right_0()
        .bottom_0()
        .overflow_hidden()
        .pointer_events(PointerEvents::None)
        .child(when(
            move || cut_overlay_rect_memo.get().is_some(),
            move || {
                view()
                    .absolute()
                    .left(move || {
                        Length::from(px(cut_overlay_rect_memo.get().map_or(0.0, |r| r.left)))
                    })
                    .top(move || {
                        Length::from(px(cut_overlay_rect_memo.get().map_or(0.0, |r| r.body_top)))
                    })
                    .w(move || {
                        Length::from(px(cut_overlay_rect_memo.get().map_or(0.0, |r| r.width)))
                    })
                    .h(move || {
                        Length::from(px(cut_overlay_rect_memo.get().map_or(0.0, |r| r.height)))
                    })
                    .bg(move || {
                        let primary = OfficeTheme::from_snapshot(&effective_snap.get())
                            .base
                            .primary;
                        vibex_nsh_ui::with_alpha(primary, 0.07)
                    })
                    .border_2()
                    .border_dashed()
                    .border_color(move || {
                        OfficeTheme::from_snapshot(&effective_snap.get())
                            .base
                            .primary
                    })
            },
        ));

    // Interactive Excel bottom-right Fill Handle (`8x8 px` solid primary square inside a
    // `14x14 px` crosshair hit target) + live `2 px` dashed auto-fill preview & target pill.
    let active_selection_bounds_memo = computed(move || {
        if formula_editing.get() || active_cell_edit.get().is_some() {
            return None;
        }
        let can_edit = prepared.with(|g| g.as_ref().is_some_and(|p| p.can_edit));
        if !can_edit {
            return None;
        }
        let snap = effective_snap.get();
        let anchor = snap
            .selection
            .as_ref()
            .map(|s| s.anchor.as_str())
            .unwrap_or("A1");
        parse_a1_range_zero_based(anchor).or(Some((0, 0, 0, 0)))
    });

    let fill_handle_corner_memo = computed(move || {
        let bounds = active_selection_bounds_memo.get()?;
        let (col_start, row_h, row_mapping) = prepared.with(|g| {
            let p = g.as_ref()?;
            Some((p.col_start, p.row_h, Arc::clone(&p.row_mapping)))
        })?;
        let (vr1, vr2) = row_mapping.excel_range_to_visual(bounds.0, bounds.2)?;
        let vis_bounds = (vr1, bounds.1, vr2, bounds.3);
        let lead = lead_width_memo.get();
        let frozen_local = frozen_local_memo.get();
        let pinned_rows = pinned_rows_memo.get();
        let sx = scroll_x.get();
        let sy = scroll_y.get();
        let tw = table_total_w.get();
        let th = table_total_h.get();
        live_col_widths.with(|widths| {
            compute_fill_handle_corner_with_frozen_rows(
                vis_bounds,
                col_start,
                row_h,
                lead,
                frozen_local,
                pinned_rows,
                widths,
                sx,
                sy,
                tw,
                th,
            )
        })
    });

    let fill_preview_rect_memo = computed(move || {
        let drag = active_fill_drag.get()?;
        if !drag.moved || drag.target_bounds == drag.source_bounds {
            return None;
        }
        let (col_start, row_h, row_mapping) = prepared.with(|g| {
            let p = g.as_ref()?;
            Some((p.col_start, p.row_h, Arc::clone(&p.row_mapping)))
        })?;
        let (vr1, vr2) =
            row_mapping.excel_range_to_visual(drag.target_bounds.0, drag.target_bounds.2)?;
        let vis_target = (vr1, drag.target_bounds.1, vr2, drag.target_bounds.3);
        let lead = lead_width_memo.get();
        let frozen_local = frozen_local_memo.get();
        let pinned_rows = pinned_rows_memo.get();
        let sx = scroll_x.get();
        let sy = scroll_y.get();
        let tw = table_total_w.get();
        let th = table_total_h.get();
        live_col_widths.with(|widths| {
            compute_range_overlay_rect_with_frozen_rows(
                vis_target,
                col_start,
                row_h,
                lead,
                frozen_local,
                pinned_rows,
                widths,
                sx,
                sy,
                tw,
                th,
            )
        })
    });

    let last_fill_handle_tap: Rc<Cell<Option<nsh_core::time::Instant>>> = Rc::new(Cell::new(None));
    let fill_tap_release = Rc::clone(&last_fill_handle_tap);

    let fill_handle_overlay = view()
        .absolute()
        .top(px(HEADER_HEIGHT_PX))
        .left_0()
        .right_0()
        .bottom_0()
        .overflow_hidden()
        .pointer_events(PointerEvents::BoxNone)
        // 1. Live dashed target preview rectangle + target range badge while dragging
        .child(when(
            move || fill_preview_rect_memo.get().is_some(),
            move || {
                view()
                    .absolute()
                    .pointer_events(PointerEvents::None)
                    .left(move || {
                        Length::from(px(fill_preview_rect_memo.get().map_or(0.0, |r| r.left)))
                    })
                    .top(move || {
                        Length::from(px(fill_preview_rect_memo.get().map_or(0.0, |r| r.body_top)))
                    })
                    .w(move || {
                        Length::from(px(fill_preview_rect_memo.get().map_or(0.0, |r| r.width)))
                    })
                    .h(move || {
                        Length::from(px(fill_preview_rect_memo.get().map_or(0.0, |r| r.height)))
                    })
                    .bg(move || {
                        let primary = OfficeTheme::from_snapshot(&effective_snap.get())
                            .base
                            .primary;
                        vibex_nsh_ui::with_alpha(primary, 0.06)
                    })
                    .border_2()
                    .border_dashed()
                    .border_color(move || {
                        OfficeTheme::from_snapshot(&effective_snap.get())
                            .base
                            .primary
                    })
                    .child(
                        view()
                            .absolute()
                            .right(px(4.0))
                            .bottom(px(4.0))
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(move || OfficeTheme::from_snapshot(&effective_snap.get()).island_bg)
                            .border_1()
                            .border_color(move || {
                                OfficeTheme::from_snapshot(&effective_snap.get())
                                    .base
                                    .primary
                            })
                            .shadow_sm()
                            .child(
                                text(move || {
                                    active_fill_drag
                                        .get()
                                        .map(|d| {
                                            let (r1, c1, r2, c2) = d.target_bounds;
                                            format_zero_based_range_a1(r1, c1, r2, c2)
                                        })
                                        .unwrap_or_default()
                                })
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .tabular_nums()
                                .text_color(move || {
                                    OfficeTheme::from_snapshot(&effective_snap.get())
                                        .base
                                        .primary
                                }),
                            ),
                    )
            },
        ))
        // 2. Interactive `8x8 px` Fill Handle square at the bottom-right corner of the active selection
        .child(when(
            move || fill_handle_corner_memo.get().is_some(),
            move || {
                let b_commit = Arc::clone(&b_fill);
                let tap_tracker = Rc::clone(&fill_tap_release);
                view()
                    .label(move || {
                        let locale = effective_snap.with(|s| s.locale);
                        SharedString::from(locale.tr(
                            "Drag or double-click to auto-fill cells",
                            "拖动或双击填充柄以自动填充序列与公式",
                            "拖曳或連按兩下填滿控點以自動填滿數列與公式",
                        ))
                    })
                    .absolute()
                    .w(px(14.0))
                    .h(px(14.0))
                    .left(move || {
                        Length::from(px(fill_handle_corner_memo
                            .get()
                            .map_or(-50.0, |p| p.0 - 7.0)))
                    })
                    .top(move || {
                        Length::from(px(fill_handle_corner_memo
                            .get()
                            .map_or(-50.0, |p| p.1 - 7.0)))
                    })
                    .cursor(Cursor::Crosshair)
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .claim_touches(TouchClaim::on_start())
                    .keep_touches(true)
                    .on_responder_grant(move |_: &ResponderEvent| {
                        if let Some(src) = active_selection_bounds_memo.get_untracked() {
                            active_fill_drag.set(Some(ActiveFillDrag {
                                source_bounds: src,
                                target_bounds: src,
                                moved: false,
                            }));
                        }
                    })
                    .on_responder_move(move |e: &ResponderEvent| {
                        let Some(cur) = active_fill_drag.get_untracked() else {
                            return;
                        };
                        let dx = e.gesture.delta.x.0;
                        let dy = e.gesture.delta.y.0;
                        let moved = cur.moved || dx.abs() > 3.5 || dy.abs() > 3.5;
                        let (col_start, row_h, row_mapping) = prepared.with_untracked(|g| {
                            g.as_ref().map_or((0, 27.0, None), |p| {
                                (p.col_start, p.row_h, Some(Arc::clone(&p.row_mapping)))
                            })
                        });
                        let next_target = live_col_widths.with_untracked(|widths| {
                            if let Some(m) = row_mapping.as_deref()
                                && m.has_hidden_rows()
                                && let Some((vsr1, vsr2)) = m
                                    .excel_range_to_visual(cur.source_bounds.0, cur.source_bounds.2)
                            {
                                let vis_src =
                                    (vsr1, cur.source_bounds.1, vsr2, cur.source_bounds.3);
                                let vis_dst = compute_fill_handle_drag_target(
                                    vis_src,
                                    (dx, dy),
                                    col_start,
                                    row_h,
                                    widths,
                                );
                                let excel_r2 = if vis_dst.2 == vsr2 {
                                    cur.source_bounds.2
                                } else {
                                    m.visual_to_excel(vis_dst.2)
                                };
                                (
                                    cur.source_bounds.0,
                                    cur.source_bounds.1,
                                    excel_r2,
                                    vis_dst.3,
                                )
                            } else {
                                compute_fill_handle_drag_target(
                                    cur.source_bounds,
                                    (dx, dy),
                                    col_start,
                                    row_h,
                                    widths,
                                )
                            }
                        });
                        active_fill_drag.set(Some(ActiveFillDrag {
                            source_bounds: cur.source_bounds,
                            target_bounds: next_target,
                            moved,
                        }));
                    })
                    .on_responder_release(move |_: &ResponderEvent| {
                        let Some(drag) = active_fill_drag.get_untracked() else {
                            return;
                        };
                        active_fill_drag.set(None);
                        let Some((sheet_index, sheet_name, total_rows, cell_meta)) = prepared
                            .with_untracked(|g| {
                                g.as_ref().map(|p| {
                                    (
                                        p.sheet_index,
                                        p.sheet_name.clone(),
                                        p.total_rows,
                                        Arc::clone(&p.cell_meta),
                                    )
                                })
                            })
                        else {
                            return;
                        };

                        let now = nsh_core::time::now();
                        let final_target = if !drag.moved {
                            let prev_tap = tap_tracker.take();
                            if let Some(at) = prev_tap
                                && now.duration_since(at) < Duration::from_millis(DOUBLE_TAP_MS)
                            {
                                compute_fill_handle_double_click_row(
                                    drag.source_bounds,
                                    |r, c| {
                                        cell_meta.get(&(r, c)).is_some_and(|(disp, raw)| {
                                            !disp.is_empty()
                                                || raw.as_deref().is_some_and(|s| !s.is_empty())
                                        })
                                    },
                                    total_rows,
                                )
                                .map(|end_r| {
                                    (
                                        drag.source_bounds.0,
                                        drag.source_bounds.1,
                                        end_r,
                                        drag.source_bounds.3,
                                    )
                                })
                            } else {
                                tap_tracker.set(Some(now));
                                None
                            }
                        } else if drag.target_bounds != drag.source_bounds {
                            tap_tracker.take();
                            Some(drag.target_bounds)
                        } else {
                            None
                        };

                        if let Some((dr1, dc1, dr2, dc2)) = final_target {
                            pending_xlsx_cut.set(None);
                            let (sr1, sc1, sr2, sc2) = drag.source_bounds;
                            let src_a1 = format_zero_based_range_a1(sr1, sc1, sr2, sc2);
                            let dst_a1 = format_zero_based_range_a1(dr1, dc1, dr2, dc2);
                            b_commit.send(OfficeUiCommand::SelectAnchor {
                                anchor: format!("{sheet_name}!{dst_a1}"),
                                label: dst_a1.clone(),
                                formula_or_raw: None,
                                editable: true,
                            });
                            b_commit.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::XlsxFillRange {
                                    sheet_index,
                                    source_range_a1: src_a1,
                                    target_range_a1: dst_a1,
                                },
                            ]));
                        }
                    })
                    .on_responder_terminate(move |_: &ResponderEvent| {
                        active_fill_drag.set(None);
                    })
                    .child(
                        view()
                            .size(px(8.0))
                            .bg(move || {
                                OfficeTheme::from_snapshot(&effective_snap.get())
                                    .base
                                    .primary
                            })
                            .border_1()
                            .border_color(move || {
                                OfficeTheme::from_snapshot(&effective_snap.get())
                                    .base
                                    .canvas_bg
                            }),
                    )
            },
        ));

    // Sticky frozen top rows (`0..pinned_rows`) mounted directly below the column
    // header bar whenever the worksheet is scrolled vertically (`scroll_y > 0.5`),
    // plus crisp `2 px` structural freeze-pane divider lines for both frozen rows
    // and frozen columns.
    let last_frozen_cell_tap: Rc<Cell<Option<(u32, u32, nsh_core::time::Instant)>>> =
        Rc::new(Cell::new(None));
    let frozen_tap_tracker = Rc::clone(&last_frozen_cell_tap);

    let frozen_rows_overlay = when(
        move || pinned_rows_memo.get() > 0 && scroll_y.get() > 0.5,
        move || {
            let b_fr = Arc::clone(&b_frozen_rows);
            let tap_rc = Rc::clone(&frozen_tap_tracker);
            view()
                .absolute()
                .top(px(HEADER_HEIGHT_PX))
                .left_0()
                .right_0()
                .overflow_hidden()
                .child(dynamic(move || {
                    let pinned_rows = pinned_rows_memo.get();
                    if pinned_rows == 0 {
                        return view().into_element();
                    }
                    let snap = effective_snap.get();
                    let theme = OfficeTheme::from_snapshot(&snap);
                    let base = theme.base;
                    let active_cell_tint =
                        vibex_nsh_ui::with_alpha(base.primary, if base.dark { 0.14 } else { 0.08 });
                    let sel_bounds = snap
                        .selection
                        .as_ref()
                        .and_then(|s| parse_a1_range_zero_based(&s.anchor))
                        .unwrap_or((0, 0, 0, 0));

                    let Some((
                        sheet_index,
                        sheet_name,
                        col_start,
                        col_count,
                        row_h,
                        font_pt,
                        editable_doc,
                        can_edit,
                        pinned_map,
                        row_mapping,
                    )) = prepared.with(|g| {
                        g.as_ref().map(|p| {
                            (
                                p.sheet_index,
                                p.sheet_name.clone(),
                                p.col_start,
                                p.col_count,
                                p.row_h,
                                p.font_pt,
                                p.editable_doc,
                                p.can_edit,
                                Arc::clone(&p.pinned_row_cells),
                                Arc::clone(&p.row_mapping),
                            )
                        })
                    })
                    else {
                        return view().into_element();
                    };

                    let lead = lead_width_memo.get();
                    let frozen_local = frozen_local_memo.get();
                    let sx = scroll_x.get();
                    let widths = live_col_widths.get();
                    let fixed_n = frozen_local.min(widths.len());
                    let fixed_w: f32 = widths[..fixed_n].iter().copied().sum();
                    let last_col = col_start + col_count.saturating_sub(1);

                    let build_frozen_cell = |r: u32, lc: usize, w: f32| -> AnyElement {
                        let abs_col = col_start + lc as u32;
                        let cell_opt = pinned_map.get(&(r, abs_col));
                        let in_sel = r >= sel_bounds.0
                            && r <= sel_bounds.2
                            && abs_col >= sel_bounds.1
                            && abs_col <= sel_bounds.3;
                        let is_primary = r == sel_bounds.0 && abs_col == sel_bounds.1;
                        let bg_col = if is_primary {
                            active_cell_tint
                        } else if in_sel {
                            theme.selection_wash
                        } else {
                            cell_opt
                                .and_then(|c| c.fill_color)
                                .unwrap_or(base.canvas_bg)
                        };
                        let disp = cell_opt
                            .map(|c| c.display_value.clone())
                            .unwrap_or_default();
                        let raw_seed = cell_opt.and_then(|c| c.raw_or_formula.clone());
                        let is_num = cell_opt.is_some_and(|c| c.is_numeric);
                        let is_bold = cell_opt.is_some_and(|c| c.bold);
                        let is_italic = cell_opt.is_some_and(|c| c.italic);
                        let align_opt = cell_opt.and_then(|c| c.horizontal_align.clone());
                        let fg_col = cell_opt.and_then(|c| c.text_color).unwrap_or(base.fg);

                        let b_press = Arc::clone(&b_fr);
                        let s_name = sheet_name.clone();
                        let tap_cell = Rc::clone(&tap_rc);
                        let disp_str = disp.to_string();

                        let mut txt = text(disp)
                            .w_full()
                            .number_of_lines(1)
                            .text_size(px(font_pt))
                            .text_color(fg_col)
                            .truncate();
                        if is_bold {
                            txt = txt.font_weight(FontWeight::SEMIBOLD);
                        }
                        if is_italic {
                            txt = txt.italic();
                        }
                        if is_num {
                            txt = txt.tabular_nums();
                        }
                        match align_opt.as_deref() {
                            Some("center") => txt = txt.text_center(),
                            Some("right") => txt = txt.text_right(),
                            Some("left") => {}
                            _ if is_num => txt = txt.text_right(),
                            _ => {}
                        }

                        let mut cell_btn = button()
                            .on_press(move || {
                                let pending_commit =
                                    active_cell_edit.get_untracked().and_then(|ed| {
                                        let draft = formula_draft.get_untracked();
                                        (draft != ed.initial_value).then_some((
                                            ed.sheet_index,
                                            ed.cell_a1,
                                            draft,
                                        ))
                                    });
                                active_cell_edit.set(None);
                                formula_editing.set(false);
                                optimistic_primary_cell.set(Some((sheet_index, r, abs_col)));
                                let a1 = format!("{}{}", col_index_to_letters(abs_col), r + 1);
                                let anchor = format!("{s_name}!{a1}");
                                let label = if disp_str.is_empty() {
                                    a1.clone()
                                } else {
                                    format!("{a1} = {disp_str}")
                                };
                                b_press.send(OfficeUiCommand::SelectAnchor {
                                    anchor,
                                    label,
                                    formula_or_raw: raw_seed.clone(),
                                    editable: editable_doc,
                                });
                                if let Some((cs, ca1, cval)) = pending_commit {
                                    pending_xlsx_cut.set(None);
                                    b_press.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::XlsxSetCellInput {
                                            sheet_index: cs,
                                            cell_a1: ca1,
                                            input: cval,
                                        },
                                    ]));
                                }

                                let now = nsh_core::time::now();
                                let prev = tap_cell.take();
                                if can_edit
                                    && let Some((prev_r, prev_c, at)) = prev
                                    && (prev_r, prev_c) == (r, abs_col)
                                    && now.duration_since(at) < Duration::from_millis(DOUBLE_TAP_MS)
                                {
                                    let seed = raw_seed.clone().unwrap_or_else(|| disp_str.clone());
                                    let caret = seed.encode_utf16().count() as u32;
                                    formula_draft.set(seed.clone());
                                    active_cell_edit.set(Some(ActiveCellEdit {
                                        edit_serial: next_edit_serial(edit_serial_counter),
                                        sheet_index,
                                        sheet_name: s_name.clone(),
                                        row: r,
                                        abs_col,
                                        cell_a1: a1,
                                        initial_value: seed,
                                        seed_caret_utf16: caret,
                                        origin: XlsxEditFocusOrigin::InCell,
                                    }));
                                    formula_editing.set(true);
                                } else {
                                    tap_cell.set(Some((r, abs_col, now)));
                                }
                            })
                            .w(px(w))
                            .h(px(row_h))
                            .px(px(8.0))
                            .flex_shrink_0()
                            .bg(bg_col)
                            .flex_row()
                            .items_center();

                        if is_primary {
                            cell_btn = cell_btn.border_2().border_color(base.primary);
                        } else {
                            cell_btn = cell_btn
                                .border_r_1()
                                .border_b_1()
                                .border_color(base.divider_border);
                        }

                        cell_btn.child(txt).into_element()
                    };

                    let mut stack = view()
                        .w_full()
                        .h(px((pinned_rows as f32) * row_h))
                        .bg(base.canvas_bg)
                        .flex_col();

                    for &r in row_mapping
                        .pinned_excel_rows
                        .iter()
                        .take(pinned_rows as usize)
                    {
                        let row_highlighted = r >= sel_bounds.0 && r <= sel_bounds.2;
                        let b_rh = Arc::clone(&b_fr);
                        let s_name_rh = sheet_name.clone();
                        let row_hdr = button()
                            .on_press(move || {
                                optimistic_primary_cell.set(Some((sheet_index, r, 0)));
                                let range_str = format!(
                                    "A{}:{}{}",
                                    r + 1,
                                    col_index_to_letters(last_col),
                                    r + 1
                                );
                                b_rh.send(OfficeUiCommand::SelectAnchor {
                                    anchor: format!("{s_name_rh}!{range_str}"),
                                    label: range_str,
                                    formula_or_raw: None,
                                    editable: editable_doc,
                                });
                            })
                            .w(px(lead))
                            .h(px(row_h))
                            .flex_shrink_0()
                            .bg(if row_highlighted {
                                theme.selection_wash
                            } else {
                                theme.sub_well_bg
                            })
                            .border_r_1()
                            .border_b_1()
                            .border_color(base.divider_border)
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .child(
                                text(format!("{}", r + 1))
                                    .text_size(px((font_pt - 0.5).max(10.0)))
                                    .tabular_nums()
                                    .font_weight(if row_highlighted {
                                        FontWeight::BOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if row_highlighted {
                                        base.primary
                                    } else {
                                        base.fg_muted
                                    }),
                            );

                        let mut fixed_band = view()
                            .w(px(fixed_w))
                            .h(px(row_h))
                            .flex_shrink_0()
                            .flex_row();
                        for (lc, &w) in widths.iter().enumerate().take(fixed_n) {
                            if w <= 0.5 {
                                continue;
                            }
                            fixed_band = fixed_band.child(build_frozen_cell(r, lc, w));
                        }

                        let mut scroll_inner =
                            view().relative().left(px(-sx)).h(px(row_h)).flex_row();
                        for (lc, &w) in widths.iter().enumerate().skip(fixed_n) {
                            if w <= 0.5 {
                                continue;
                            }
                            scroll_inner = scroll_inner.child(build_frozen_cell(r, lc, w));
                        }

                        let scroll_clip = view()
                            .flex_1()
                            .min_w(px(0.0))
                            .h(px(row_h))
                            .overflow_hidden()
                            .child(scroll_inner);

                        stack = stack.child(
                            view()
                                .w_full()
                                .h(px(row_h))
                                .flex_row()
                                .child(row_hdr)
                                .child(fixed_band)
                                .child(scroll_clip),
                        );
                    }
                    stack.into_element()
                }))
        },
    );

    // Authentic Excel row-number gutter overlay rendered ONLY when rows are
    // hidden or filtered (`!hidden_rows.is_empty()`), displaying true Excel row
    // numbers (`1, 2, 5, 8`) with primary tint and `2 px` hidden-row gap bars.
    let hidden_row_gutter_overlay = when(
        move || has_hidden_rows_memo.get(),
        move || {
            let b_gut = Arc::clone(&b_gutter);
            view()
                .absolute()
                .top(px(HEADER_HEIGHT_PX))
                .left_0()
                .bottom_0()
                .w(move || Length::from(px(lead_width_memo.get())))
                .overflow_hidden()
                .child(dynamic(move || {
                    let Some((
                        sheet_index,
                        sheet_name,
                        col_start,
                        col_count,
                        row_h,
                        font_pt,
                        editable_doc,
                        row_mapping,
                    )) = prepared.with(|g| {
                        g.as_ref().map(|p| {
                            (
                                p.sheet_index,
                                p.sheet_name.clone(),
                                p.col_start,
                                p.col_count,
                                p.row_h,
                                p.font_pt,
                                p.editable_doc,
                                Arc::clone(&p.row_mapping),
                            )
                        })
                    })
                    else {
                        return view().into_element();
                    };
                    if !row_mapping.has_hidden_rows() {
                        return view().into_element();
                    }

                    let snap = effective_snap.get();
                    let theme = OfficeTheme::from_snapshot(&snap);
                    let base = theme.base;
                    let sel_bounds = snap
                        .selection
                        .as_ref()
                        .and_then(|s| parse_a1_range_zero_based(&s.anchor));
                    let sy = scroll_y.get();
                    let th = table_total_h.get();
                    let body_h = (th - HEADER_HEIGHT_PX).max(240.0);
                    let first_vr = (sy / row_h.max(12.0)).floor().max(0.0) as u32;
                    let vis_count = ((body_h / row_h.max(12.0)).ceil() as u32)
                        .saturating_add(2)
                        .min(96);
                    let end_vr = first_vr
                        .saturating_add(vis_count)
                        .min(row_mapping.visible_total_rows);
                    let last_col = col_start + col_count.saturating_sub(1);

                    let mut col_box = view().relative().w_full().h_full().bg(theme.sub_well_bg);
                    let mut prev_excel_r: Option<u32> = first_vr
                        .checked_sub(1)
                        .map(|pvr| row_mapping.visual_to_excel(pvr));

                    for vr in first_vr..end_vr {
                        let excel_r = row_mapping.visual_to_excel(vr);
                        let top_y = (vr as f32) * row_h - sy;
                        let has_gap_above = match prev_excel_r {
                            None => excel_r > 0,
                            Some(prev) => excel_r > prev + 1,
                        };
                        let shifted = has_gap_above || excel_r != vr;
                        let row_selected =
                            sel_bounds.is_some_and(|(r1, _, r2, _)| excel_r >= r1 && excel_r <= r2);
                        prev_excel_r = Some(excel_r);

                        let b_click = Arc::clone(&b_gut);
                        let s_name = sheet_name.clone();
                        let mut cell_btn = button()
                            .on_press(move || {
                                optimistic_primary_cell.set(Some((sheet_index, excel_r, 0)));
                                let range_str = format!(
                                    "A{}:{}{}",
                                    excel_r + 1,
                                    col_index_to_letters(last_col),
                                    excel_r + 1
                                );
                                b_click.send(OfficeUiCommand::SelectAnchor {
                                    anchor: format!("{s_name}!{range_str}"),
                                    label: range_str,
                                    formula_or_raw: None,
                                    editable: editable_doc,
                                });
                            })
                            .absolute()
                            .left_0()
                            .right_0()
                            .top(px(top_y))
                            .h(px(row_h))
                            .bg(if row_selected {
                                theme.selection_wash
                            } else {
                                theme.sub_well_bg
                            })
                            .border_r_1()
                            .border_b_1()
                            .border_color(base.divider_border)
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .child(
                                text(format!("{}", excel_r + 1))
                                    .text_size(px((font_pt - 0.5).max(10.0)))
                                    .tabular_nums()
                                    .font_weight(if row_selected || shifted {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if row_selected || shifted {
                                        base.primary
                                    } else {
                                        base.fg_muted
                                    }),
                            );
                        if has_gap_above {
                            cell_btn = cell_btn.child(
                                view()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .right_0()
                                    .h(px(2.0))
                                    .bg(base.primary)
                                    .pointer_events(PointerEvents::None),
                            );
                        }
                        col_box = col_box.child(cell_btn);
                    }
                    col_box.into_element()
                }))
        },
    );

    let freeze_pane_dividers_overlay = when(
        move || pinned_rows_memo.get() > 0 || frozen_local_memo.get() > 0,
        move || {
            view()
                .absolute()
                .inset_0()
                .overflow_hidden()
                .pointer_events(PointerEvents::None)
                .child(when(
                    move || pinned_rows_memo.get() > 0,
                    move || {
                        view()
                            .absolute()
                            .left_0()
                            .right_0()
                            .h(px(2.0))
                            .top(move || {
                                let pr = pinned_rows_memo.get() as f32;
                                let rh = prepared.with(|g| g.as_ref().map_or(27.0, |p| p.row_h));
                                Length::from(px(HEADER_HEIGHT_PX + pr * rh - 1.0))
                            })
                            .bg(move || {
                                let base = OfficeTheme::from_snapshot(&effective_snap.get()).base;
                                vibex_nsh_ui::with_alpha(
                                    base.primary,
                                    if base.dark { 0.55 } else { 0.42 },
                                )
                            })
                    },
                ))
                .child(when(
                    move || frozen_local_memo.get() > 0,
                    move || {
                        view()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .w(px(2.0))
                            .left(move || {
                                let lead = lead_width_memo.get();
                                let fn_cols = frozen_local_memo.get();
                                let fw: f32 = live_col_widths.with(|widths| {
                                    let n = fn_cols.min(widths.len());
                                    widths[..n].iter().copied().sum()
                                });
                                Length::from(px(lead + fw - 1.0))
                            })
                            .bg(move || {
                                let base = OfficeTheme::from_snapshot(&effective_snap.get()).base;
                                vibex_nsh_ui::with_alpha(
                                    base.primary,
                                    if base.dark { 0.55 } else { 0.42 },
                                )
                            })
                    },
                ))
        },
    );

    // Interactive Excel row-header divider drag-resize & double-click AutoFit layer
    // positioned along the left row-number gutter (`PointerEvents::BoxNone` preserves
    // row selection clicks while exposing `Cursor::RowResize` on every row border).
    let last_row_divider_tap: Rc<Cell<Option<(u32, nsh_core::time::Instant)>>> =
        Rc::new(Cell::new(None));
    let row_resize_overlay = view()
        .absolute()
        .top(px(HEADER_HEIGHT_PX))
        .left_0()
        .bottom_0()
        .w(move || Length::from(px(lead_width_memo.get())))
        .overflow_hidden()
        .pointer_events(PointerEvents::BoxNone)
        .child(dynamic(move || {
            let Some((
                doc_version,
                sheet_index,
                row_start,
                row_h,
                zoom_scale,
                can_edit,
                row_mapping,
                row_heights_pt,
            )) = prepared.with(|g| {
                g.as_ref().map(|p| {
                    (
                        p.doc_version.clone(),
                        p.sheet_index,
                        p.row_start,
                        p.row_h,
                        p.zoom_scale,
                        p.can_edit,
                        Arc::clone(&p.row_mapping),
                        Arc::clone(&p.row_heights_pt),
                    )
                })
            })
            else {
                return view().into_element();
            };
            if !can_edit {
                return view().into_element();
            }
            let sy = scroll_y.get();
            let th = table_total_h.get();
            let body_h = (th - HEADER_HEIGHT_PX).max(240.0);
            let first_vr = (sy / row_h.max(12.0)).floor().max(0.0) as u32;
            let vis_count = ((body_h / row_h.max(12.0)).ceil() as u32)
                .saturating_add(1)
                .min(72);
            let end_vr = first_vr
                .saturating_add(vis_count)
                .min(row_mapping.visible_total_rows);

            let mut handles = view()
                .relative()
                .w_full()
                .h_full()
                .pointer_events(PointerEvents::BoxNone);

            for vr in first_vr..end_vr {
                let excel_r = row_mapping.visual_to_excel(vr);
                let base_bottom_y = ((vr + 1) as f32) * row_h - sy;
                if base_bottom_y < 4.0 || base_bottom_y > body_h {
                    continue;
                }
                let default_pt = user_row_heights_pt.with_untracked(|map| {
                    map.get(&(sheet_index, excel_r))
                        .filter(|(v, _)| v == &doc_version)
                        .map(|(_, pt)| *pt)
                        .unwrap_or_else(|| {
                            excel_r
                                .checked_sub(row_start)
                                .and_then(|off| row_heights_pt.get(off as usize).copied())
                                .unwrap_or(20.0)
                        })
                });
                let b_commit = Arc::clone(&b_row_resize);
                let tap_cell = Rc::clone(&last_row_divider_tap);
                let ver_commit = doc_version.clone();

                handles = handles.child(
                    view()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(base_bottom_y - 4.0))
                        .h(px(8.0))
                        .cursor(Cursor::RowResize)
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .on_mouse_enter(move |_: &MouseEvent| {
                            hovered_row_divider.set(Some(excel_r));
                        })
                        .on_mouse_leave(move |_: &MouseEvent| {
                            if hovered_row_divider.get_untracked() == Some(excel_r) {
                                hovered_row_divider.set(None);
                            }
                        })
                        .claim_touches(TouchClaim::on_start())
                        .keep_touches(true)
                        .on_responder_grant(move |_: &ResponderEvent| {
                            active_row_resize.set(Some(ActiveRowResize {
                                excel_row: excel_r,
                                boundary_y: base_bottom_y,
                                start_pt: default_pt,
                                current_pt: default_pt,
                                moved: false,
                            }));
                        })
                        .on_responder_move(move |e: &ResponderEvent| {
                            let Some(cur) = active_row_resize.get_untracked() else {
                                return;
                            };
                            let dy = e.gesture.delta.y.0;
                            let moved = cur.moved || dy.abs() > RESIZE_MOVE_SLOP_PX;
                            let delta_pt = (dy * 72.0 / 96.0) / zoom_scale.max(0.25);
                            let next_pt = (cur.start_pt + delta_pt).clamp(14.0, 320.0);
                            active_row_resize.set(Some(ActiveRowResize {
                                excel_row: cur.excel_row,
                                boundary_y: (base_bottom_y + dy).max(8.0),
                                start_pt: cur.start_pt,
                                current_pt: next_pt,
                                moved,
                            }));
                        })
                        .on_responder_release(move |_: &ResponderEvent| {
                            let Some(done) = active_row_resize.get_untracked() else {
                                return;
                            };
                            active_row_resize.set(None);
                            let sel_anchor = effective_snap
                                .with_untracked(|s| s.selection.as_ref().map(|a| a.anchor.clone()));
                            let (r1, r2, range_a1) =
                                plan_xlsx_autofit_rows(done.excel_row, sel_anchor.as_deref());
                            if done.moved {
                                let final_pt = done.current_pt.round().clamp(14.0, 320.0);
                                user_row_heights_pt.update(|map| {
                                    for rr in r1..=r2 {
                                        map.insert(
                                            (sheet_index, rr),
                                            (ver_commit.clone(), final_pt),
                                        );
                                    }
                                });
                                b_commit.send(OfficeUiCommand::ApplyEdits(vec![
                                    OfficeEditOperation::XlsxSetRowHeight {
                                        sheet_index,
                                        range_a1,
                                        height_pt: Some(final_pt as u16),
                                    },
                                ]));
                            } else {
                                let now = nsh_core::time::now();
                                let prev = tap_cell.take();
                                if let Some((prev_r, at)) = prev
                                    && prev_r == done.excel_row
                                    && now.duration_since(at) < Duration::from_millis(DOUBLE_TAP_MS)
                                {
                                    b_commit.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::XlsxAutoFitRows {
                                            sheet_index,
                                            range_a1,
                                        },
                                    ]));
                                } else {
                                    tap_cell.set(Some((done.excel_row, now)));
                                }
                            }
                        })
                        .on_responder_terminate(move |_: &ResponderEvent| {
                            active_row_resize.set(None);
                        })
                        .child(
                            view()
                                .w_full()
                                .h(px(2.0))
                                .pointer_events(PointerEvents::None)
                                .bg(move || {
                                    let base =
                                        OfficeTheme::from_snapshot(&effective_snap.get()).base;
                                    let is_hi = hovered_row_divider.get() == Some(excel_r)
                                        || active_row_resize
                                            .get()
                                            .is_some_and(|r| r.excel_row == excel_r);
                                    if is_hi {
                                        base.primary
                                    } else {
                                        vibex_nsh_ui::with_alpha(base.primary, 0.0)
                                    }
                                }),
                        ),
                );
            }
            handles.into_element()
        }));

    // Full-width horizontal row resize guide line & live height pill (`Row N · H pt`).
    let active_row_resize_guide_overlay = when(
        move || active_row_resize.get().is_some_and(|r| r.moved),
        move || {
            view()
                .absolute()
                .top(px(HEADER_HEIGHT_PX))
                .left_0()
                .right_0()
                .bottom_0()
                .overflow_hidden()
                .pointer_events(PointerEvents::None)
                .child(
                    view()
                        .absolute()
                        .left_0()
                        .right_0()
                        .h(px(1.5))
                        .top(move || {
                            Length::from(px(active_row_resize
                                .get()
                                .map_or(0.0, |r| r.boundary_y - 0.75)))
                        })
                        .bg(move || {
                            OfficeTheme::from_snapshot(&effective_snap.get())
                                .base
                                .primary
                        }),
                )
                .child(
                    view()
                        .absolute()
                        .left(move || Length::from(px(lead_width_memo.get() + 6.0)))
                        .top(move || {
                            let gy = active_row_resize.get().map_or(0.0, |r| r.boundary_y);
                            Length::from(px((gy - 24.0).max(4.0)))
                        })
                        .h(px(20.0))
                        .px(px(6.0))
                        .rounded(px(5.0))
                        .bg(move || OfficeTheme::from_snapshot(&effective_snap.get()).island_bg)
                        .border_1()
                        .border_color(move || {
                            OfficeTheme::from_snapshot(&effective_snap.get())
                                .base
                                .primary
                        })
                        .flex_row()
                        .items_center()
                        .child(
                            text(move || {
                                let loc = effective_snap.get().locale;
                                active_row_resize
                                    .get()
                                    .map(|r| {
                                        loc.tr_fmt(
                                            "Row {row} · {pt} pt",
                                            "第 {row} 行 · {pt} pt",
                                            "第 {row} 列 · {pt} pt",
                                            &[
                                                ("row", (r.excel_row + 1).to_string()),
                                                ("pt", (r.current_pt.round() as i32).to_string()),
                                            ],
                                        )
                                    })
                                    .unwrap_or_default()
                            })
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .tabular_nums()
                            .text_color(move || {
                                OfficeTheme::from_snapshot(&effective_snap.get())
                                    .base
                                    .primary
                            }),
                        ),
                )
        },
    );

    view()
        .relative()
        .w_full()
        .h_full()
        .on_key_down({
            let table_handle = dt_ref;
            move |e: &KeyEvent| {
                if formula_editing.get_untracked() || active_cell_edit.get_untracked().is_some() {
                    return;
                }
                let Some(typed) =
                    classify_direct_cell_typing_key(&e.key, e.modifiers, e.is_composing)
                else {
                    return;
                };
                let Some((next_edit, initial_draft)) = resolve_selected_cell_edit(
                    &effective_snap.get_untracked(),
                    &prepared,
                    optimistic_primary_cell.get_untracked(),
                    edit_serial_counter,
                    XlsxEditFocusOrigin::InCell,
                    CellEditSeedMode::ReplaceWithTyped(typed),
                ) else {
                    return;
                };
                if let Some(api) = table_handle.api::<DataTableApi>() {
                    let target_vr = prepared.with_untracked(|g| {
                        g.as_ref().map_or(next_edit.row, |p| {
                            p.row_mapping.excel_to_visual_floor(next_edit.row)
                        })
                    });
                    let pinned_r = pinned_rows_memo.get_untracked();
                    if !(pinned_r > 0 && scroll_y.get_untracked() > 0.5 && target_vr < pinned_r) {
                        api.scroll_to_row(target_vr, Some(false));
                    }
                    api.scroll_to_column(format!("c{}", next_edit.abs_col), Some(false));
                }
                formula_draft.set(initial_draft);
                active_cell_edit.set(Some(next_edit));
                formula_editing.set(true);
            }
        })
        .on_layout(move |b: &Bounds<Points>| {
            if b.size.width.0 > 0.0 && (table_total_w.get_untracked() - b.size.width.0).abs() > 0.5
            {
                table_total_w.set(b.size.width.0);
            }
            if b.size.height.0 > 0.0
                && (table_total_h.get_untracked() - b.size.height.0).abs() > 0.5
            {
                table_total_h.set(b.size.height.0);
            }
        })
        .child(table_el)
        .child(hidden_row_gutter_overlay)
        .child(row_resize_overlay)
        .child(frozen_rows_overlay)
        .child(freeze_pane_dividers_overlay)
        .child(cut_range_overlay)
        .child(fill_handle_overlay)
        .child(in_cell_editor_overlay)
        .child(header_resize_overlay)
        .child(active_resize_guide_overlay)
        .child(active_row_resize_guide_overlay)
}

fn sanitize_hex6(raw: &str) -> Option<u32> {
    let hex = raw.trim().trim_start_matches('#');
    let rgb_str = if hex.len() == 8 { &hex[2..] } else { hex };
    if rgb_str.len() != 6 {
        return None;
    }
    u32::from_str_radix(rgb_str, 16).ok()
}

fn format_tailwind_hex_class(raw: &str, dark_theme: bool, is_fill: bool) -> Option<String> {
    let val = sanitize_hex6(raw)?;
    if is_fill {
        if dark_theme {
            Some(format!("bg-[#{val:06x}]/25"))
        } else {
            Some(format!("bg-[#{val:06x}]"))
        }
    } else if dark_theme && val == 0x000000 {
        None
    } else {
        Some(format!("text-[#{val:06x}]"))
    }
}

fn parse_hex_color(raw: &str, dark_theme: bool, is_fill: bool) -> Option<Hsla> {
    let val = sanitize_hex6(raw)?;
    let c: Hsla = rgb(val).into();
    if is_fill && dark_theme {
        Some(vibex_nsh_ui::with_alpha(c, 0.24))
    } else if !is_fill && dark_theme && val == 0x000000 {
        None
    } else {
        Some(c)
    }
}

pub fn col_index_to_letters(mut index: u32) -> String {
    let mut chars = Vec::new();
    loop {
        let rem = (index % 26) as u8;
        chars.push((b'A' + rem) as char);
        if index < 26 {
            break;
        }
        index = (index / 26) - 1;
    }
    chars.into_iter().rev().collect()
}

#[cfg(test)]
mod tests {
    use vibex_core::{
        OfficeAccessMode, OfficeEngineFamily, OfficeFormatSummary, OfficeProposalChangeHunk,
        OfficeProposalId, OfficeProposalSummary, OfficeSelectionStats, OfficeSessionId,
        OfficeVariantRole, OfficeViewportCell, OfficeXlsxSummary,
    };

    use super::*;
    use crate::bridge::OfficeActiveSelection;

    fn sample_cell(
        row: u32,
        col: u32,
        kind: OfficeCellValueKind,
        text: &str,
    ) -> OfficeViewportCell {
        OfficeViewportCell {
            row,
            col,
            a1: format!("{}{}", col_index_to_letters(col), row + 1),
            value_kind: kind,
            display_value: text.to_owned(),
            raw_input: text.to_owned(),
            formula: None,
            bold: false,
            italic: false,
            fill_color: None,
            text_color: None,
            horizontal_align: None,
            merge_span: None,
            wrap_text: false,
            has_border: false,
            underline: false,
            strikethrough: false,
            font_size_pt: None,
            vertical_align: None,
            hyperlink: None,
            comment: None,
            comment_author: None,
            validation_options: None,
        }
    }

    fn sample_doc(proposals: Vec<OfficeProposalSummary>) -> OfficeDocumentSnapshot {
        OfficeDocumentSnapshot {
            session_id: OfficeSessionId::new(),
            workspace_id: None,
            path: Some("orders.xlsx".to_owned()),
            detected_extension: "xlsx".to_owned(),
            engine: OfficeEngineFamily::Xlsx,
            role: OfficeVariantRole::Document,
            access_mode: OfficeAccessMode::Editable,
            doc_version: "v1".to_owned(),
            fs_revision: None,
            dirty: false,
            can_undo: false,
            can_redo: false,
            can_export_pdf: false,
            summary: OfficeFormatSummary::Xlsx(OfficeXlsxSummary {
                active_sheet_index: 0,
                sheets: Vec::new(),
                defined_name_count: 0,
                unevaluated_formula_count: 0,
            }),
            proposals,
            font_substitutions: Vec::new(),
        }
    }

    #[test]
    fn column_boundary_and_resize_guide_match_fixed_and_scrolled_geometry() {
        let widths = [100.0_f32, 120.0, 80.0, 150.0];
        // No frozen columns, scrolled horizontally by 35 px, lead row-header = 40 px.
        assert_eq!(
            compute_column_boundary_x(0, 40.0, 0, &widths, 35.0),
            Some(105.0)
        );
        assert_eq!(
            compute_column_boundary_x(1, 40.0, 0, &widths, 35.0),
            Some(225.0)
        );
        assert_eq!(compute_column_boundary_x(4, 40.0, 0, &widths, 35.0), None);

        // 1 frozen column (`A` = 100 px stays fixed at 140 px regardless of `scroll_x`).
        assert_eq!(
            compute_column_boundary_x(0, 40.0, 1, &widths, 50.0),
            Some(140.0)
        );
        assert_eq!(
            compute_column_boundary_x(1, 40.0, 1, &widths, 50.0),
            Some(210.0)
        );

        // Live 1:1 cursor guide X for column 1 dragged to `current_w = 195.0` MUST remain
        // identical before and after the 60 fps frame-paced flush into `widths[1]`.
        let before_flush = [100.0_f32, 120.0, 80.0, 150.0];
        let after_flush = [100.0_f32, 195.0, 80.0, 150.0];
        let gx_before = compute_resize_guide_x(1, 195.0, 40.0, 1, &before_flush, 50.0);
        let gx_after = compute_resize_guide_x(1, 195.0, 40.0, 1, &after_flush, 50.0);
        assert_eq!(gx_before, Some(285.0));
        assert_eq!(gx_after, Some(285.0));
    }

    #[test]
    fn styled_sheets_without_review_badges_stay_on_native_zero_renderer_fast_path() {
        let mut header_a = sample_cell(0, 0, OfficeCellValueKind::Text, "Order ID");
        header_a.bold = true;
        header_a.fill_color = Some("#E2E8F0".to_owned());

        let mut header_b = sample_cell(0, 1, OfficeCellValueKind::Text, "Amount");
        header_b.bold = true;
        header_b.fill_color = Some("FFE2E8F0".to_owned());

        let row1_a = sample_cell(1, 0, OfficeCellValueKind::Text, "ORD-001");
        let row1_b = sample_cell(1, 1, OfficeCellValueKind::Number, "1280.50");
        let row2_b = sample_cell(2, 1, OfficeCellValueKind::Number, "940.00");

        let vp = OfficeSheetViewport {
            doc_version: "v1".to_owned(),
            sheet_index: 0,
            sheet_name: "Orders".to_owned(),
            row_start: 0,
            col_start: 0,
            row_count: 10,
            col_count: 2,
            total_rows: 100,
            total_cols: 2,
            frozen_rows: 1,
            frozen_cols: 0,
            column_widths_pt: vec![120.0, 100.0],
            row_heights_pt: vec![24.0; 10],
            charts: Vec::new(),
            selection_stats: None,
            hidden_rows: Vec::new(),
            hidden_cols: Vec::new(),
            auto_filter_range: None,
            active_column_filter: None,
            cells: vec![header_a, header_b, row1_a, row1_b, row2_b],
        };

        let snap = OfficeUiSnapshot {
            dark_mode: true,
            document: Some(PtrEqArc::new(sample_doc(Vec::new()))),
            xlsx_viewport: Some(PtrEqArc::new(vp)),
            ..OfficeUiSnapshot::default()
        };

        let grid = prepare_grid_from_snapshot(&snap).expect("prepared grid");
        // Neither column has AI proposals or review notes -> zero custom cell renderers!
        assert_eq!(grid.badge_cols, vec![false, false]);
        assert_eq!(grid.columns[0].cell_class.as_deref(), Some("px-2"));
        assert_eq!(
            grid.columns[1].cell_class.as_deref(),
            Some("px-2 tabular-nums")
        );
        assert_eq!(grid.columns[1].align, DataTableAlign::End);
        // Only the 2 bold/filled header cells need per-cell class overrides; plain numeric
        // cells in column B inherit `tabular-nums` from column B's `cell_class`.
        assert_eq!(grid.cell_classes.len(), 2);
        assert!(grid.cell_classes[0].class.contains("font-semibold"));
        assert!(grid.cell_classes[0].class.contains("bg-[#e2e8f0]/25"));
    }

    #[test]
    fn review_note_promotes_only_its_own_column_to_badge_renderer() {
        let vp = OfficeSheetViewport {
            doc_version: "v1".to_owned(),
            sheet_index: 0,
            sheet_name: "Orders".to_owned(),
            row_start: 0,
            col_start: 0,
            row_count: 5,
            col_count: 3,
            total_rows: 5,
            total_cols: 3,
            frozen_rows: 0,
            frozen_cols: 0,
            column_widths_pt: vec![100.0; 3],
            row_heights_pt: vec![24.0; 5],
            charts: Vec::new(),
            selection_stats: None,
            hidden_rows: Vec::new(),
            hidden_cols: Vec::new(),
            auto_filter_range: None,
            active_column_filter: None,
            cells: vec![
                sample_cell(0, 0, OfficeCellValueKind::Text, "A1"),
                sample_cell(0, 1, OfficeCellValueKind::Text, "B1"),
                sample_cell(0, 2, OfficeCellValueKind::Text, "C1"),
            ],
        };
        let proposal = OfficeProposalSummary {
            proposal_id: OfficeProposalId::new(),
            author: "Agent".to_owned(),
            note: Some("Update B1".to_owned()),
            status: OfficeProposalStatus::Pending,
            base_version: "v1".to_owned(),
            hunks: vec![OfficeProposalChangeHunk {
                anchor: "Orders!B1".to_owned(),
                before_excerpt: "B1".to_owned(),
                after_excerpt: "B1-updated".to_owned(),
            }],
            recalculated_cells: 0,
            verify_report: None,
        };
        let note = OfficeReviewNote {
            id: 1,
            anchor: "Orders!B1".to_owned(),
            target_label: "B1".to_owned(),
            text: "Verify".to_owned(),
            page_or_slide: None,
            sheet_index: Some(0),
        };
        let snap = OfficeUiSnapshot {
            document: Some(PtrEqArc::new(sample_doc(vec![proposal]))),
            xlsx_viewport: Some(PtrEqArc::new(vp)),
            review_notes: PtrEqArc::from_arc(Arc::from(vec![note])),
            ..OfficeUiSnapshot::default()
        };

        let grid = prepare_grid_from_snapshot(&snap).expect("prepared grid");
        assert_eq!(grid.badge_cols, vec![false, true, false]);
        assert_eq!(grid.columns[0].cell_class.as_deref(), Some("px-2"));
        assert!(grid.columns[1].cell_class.is_none());
        assert_eq!(grid.columns[2].cell_class.as_deref(), Some("px-2"));
    }

    #[test]
    fn in_cell_editor_rect_tracks_cell_bounds_expands_for_long_formulas_and_clips_offscreen() {
        let widths = [120.0_f32, 80.0, 90.0, 88.0];
        // Unscrolled cell `D4` (`row = 3`, `abs_col = 3`), `lead = 40.0`, `row_h = 27.0`.
        let rect = compute_cell_editor_rect(
            3, 3, 0, 27.0, 40.0, 0, &widths, 0.0, 0.0, 800.0, 500.0, 42.0,
        )
        .expect("D4 rect");
        assert_eq!(
            rect,
            CellEditorRect {
                left: 330.0,
                body_top: 81.0,
                width: 88.0,
                height: 27.0,
            }
        );

        // Long formula (`desired_text_w = 210.0`) expands rightward past 88 px up to viewport edge.
        let expanded = compute_cell_editor_rect(
            3, 3, 0, 27.0, 40.0, 0, &widths, 0.0, 0.0, 500.0, 500.0, 210.0,
        )
        .expect("expanded D4 rect");
        assert_eq!(expanded.left, 330.0);
        assert_eq!(expanded.width, 166.0); // clamped to `500.0 - 330.0 - 4.0`

        // Frozen column `A` (`frozen_local_cols = 1`) stays pinned at `left = 40.0` under horizontal scroll.
        let frozen_a = compute_cell_editor_rect(
            1, 0, 0, 27.0, 40.0, 1, &widths, 95.0, 10.0, 800.0, 500.0, 50.0,
        )
        .expect("frozen A2 rect");
        assert_eq!(frozen_a.left, 40.0);
        assert_eq!(frozen_a.body_top, 17.0);

        // Scrolling column `B` (`abs_col = 1`) completely under frozen column `A` hides the overlay.
        let scrolled_under_frozen = compute_cell_editor_rect(
            1, 1, 0, 27.0, 40.0, 1, &widths, 95.0, 0.0, 800.0, 500.0, 50.0,
        );
        assert_eq!(scrolled_under_frozen, None);

        // Vertically scrolled above the header (`body_top + row_h <= 0`) hides the overlay.
        let scrolled_above = compute_cell_editor_rect(
            0, 0, 0, 27.0, 40.0, 0, &widths, 0.0, 30.0, 800.0, 500.0, 50.0,
        );
        assert_eq!(scrolled_above, None);
    }

    #[test]
    fn direct_cell_typing_key_classifier_accepts_printable_input_and_ignores_shortcuts_and_navigation()
     {
        let none = KeyModifiers::default();
        let shift = KeyModifiers {
            shift: true,
            ..KeyModifiers::default()
        };
        let ctrl = KeyModifiers {
            ctrl: true,
            ..KeyModifiers::default()
        };
        let cmd = KeyModifiers {
            cmd: true,
            ..KeyModifiers::default()
        };
        let alt = KeyModifiers {
            alt: true,
            ..KeyModifiers::default()
        };
        let alt_gr = KeyModifiers {
            ctrl: true,
            alt: true,
            alt_graph: true,
            ..KeyModifiers::default()
        };

        // Digits, letters, formulas, symbols, and CJK/Unicode characters enter edit mode.
        assert_eq!(
            classify_direct_cell_typing_key("5", none, false),
            Some("5".to_owned())
        );
        assert_eq!(
            classify_direct_cell_typing_key("0", none, false),
            Some("0".to_owned())
        );
        assert_eq!(
            classify_direct_cell_typing_key("a", none, false),
            Some("a".to_owned())
        );
        assert_eq!(
            classify_direct_cell_typing_key("Z", shift, false),
            Some("Z".to_owned())
        );
        assert_eq!(
            classify_direct_cell_typing_key("=", none, false),
            Some("=".to_owned())
        );
        assert_eq!(
            classify_direct_cell_typing_key("+", shift, false),
            Some("+".to_owned())
        );
        assert_eq!(
            classify_direct_cell_typing_key("-", none, false),
            Some("-".to_owned())
        );
        assert_eq!(
            classify_direct_cell_typing_key(".", none, false),
            Some(".".to_owned())
        );
        assert_eq!(
            classify_direct_cell_typing_key("'", none, false),
            Some("'".to_owned())
        );
        assert_eq!(
            classify_direct_cell_typing_key("中", none, false),
            Some("中".to_owned())
        );
        assert_eq!(
            classify_direct_cell_typing_key("@", alt_gr, false),
            Some("@".to_owned())
        );

        // Shortcut chords, active IME composition, named navigation keys, Space, and `[` / `]` toggles are excluded.
        assert_eq!(classify_direct_cell_typing_key("c", ctrl, false), None);
        assert_eq!(classify_direct_cell_typing_key("v", cmd, false), None);
        assert_eq!(classify_direct_cell_typing_key("q", alt, false), None);
        assert_eq!(classify_direct_cell_typing_key("n", none, true), None);
        assert_eq!(classify_direct_cell_typing_key(" ", none, false), None);
        assert_eq!(classify_direct_cell_typing_key("[", none, false), None);
        assert_eq!(classify_direct_cell_typing_key("]", none, false), None);
        assert_eq!(classify_direct_cell_typing_key("\x08", none, false), None);
        for named in [
            "Enter",
            "Escape",
            "Tab",
            "Backspace",
            "Delete",
            "ArrowUp",
            "ArrowDown",
            "ArrowLeft",
            "ArrowRight",
            "F2",
            "PageDown",
            "Home",
            "Shift",
            "Unidentified",
        ] {
            assert_eq!(
                classify_direct_cell_typing_key(named, none, false),
                None,
                "named key `{named}` must not trigger direct typing"
            );
        }
    }

    #[test]
    fn cell_edit_seed_preserves_initial_value_for_escape_on_direct_typing_and_appends_on_f2() {
        // Double-click / F2 keeps existing formula and places caret at UTF-16 end.
        let (init_f2, draft_f2, caret_f2) =
            compute_cell_edit_seed("=SUM(B2:B5)".to_owned(), CellEditSeedMode::ExistingContent);
        assert_eq!(init_f2, "=SUM(B2:B5)");
        assert_eq!(draft_f2, "=SUM(B2:B5)");
        assert_eq!(caret_f2, 11);

        // Direct typing replaces draft and places caret right after typed char while keeping `initial_value` for Escape rollback.
        let (init_type, draft_type, caret_type) = compute_cell_edit_seed(
            "1280.50".to_owned(),
            CellEditSeedMode::ReplaceWithTyped("5".to_owned()),
        );
        assert_eq!(init_type, "1280.50");
        assert_eq!(draft_type, "5");
        assert_eq!(caret_type, 1);

        // Non-BMP characters measure caret in UTF-16 code units.
        let (init_emoji, draft_emoji, caret_emoji) = compute_cell_edit_seed(
            String::new(),
            CellEditSeedMode::ReplaceWithTyped("🧮".to_owned()),
        );
        assert_eq!(init_emoji, "");
        assert_eq!(draft_emoji, "🧮");
        assert_eq!(caret_emoji, 2);
    }

    #[test]
    fn clipboard_tabular_parser_handles_tsv_trailing_crlf_quoted_multiline_and_markdown_tables() {
        assert_eq!(parse_clipboard_tabular_matrix(""), None);
        assert_eq!(parse_clipboard_tabular_matrix("\r\n"), None);

        // Excel single-cell copy appends `\r\n` and must stay `1x1` (no blank row below).
        assert_eq!(
            parse_clipboard_tabular_matrix("42\r\n"),
            Some(vec![vec!["42".to_owned()]])
        );

        // Multi-row, multi-column TSV with ragged row padding and empty cells.
        assert_eq!(
            parse_clipboard_tabular_matrix("Item\tQty\tFormula\r\nPen\t12\t=B2*5\r\nBook\t8\r\n"),
            Some(vec![
                vec!["Item".to_owned(), "Qty".to_owned(), "Formula".to_owned()],
                vec!["Pen".to_owned(), "12".to_owned(), "=B2*5".to_owned()],
                vec!["Book".to_owned(), "8".to_owned(), String::new()],
            ])
        );

        // RFC-4180 / Excel quoted cell with embedded newline, tab, and escaped double quotes.
        assert_eq!(
            parse_clipboard_tabular_matrix(
                "Name\tNotes\r\nAlice\t\"Line 1\r\nLine\t2\"\r\nBob\t\"Said \"\"OK\"\"\"\r\n15\" Monitor\t1299"
            ),
            Some(vec![
                vec!["Name".to_owned(), "Notes".to_owned()],
                vec!["Alice".to_owned(), "Line 1\nLine\t2".to_owned()],
                vec!["Bob".to_owned(), "Said \"OK\"".to_owned()],
                vec!["15\" Monitor".to_owned(), "1299".to_owned()],
            ])
        );

        // Strict GFM Markdown pipe table strips separator row and splits clean columns.
        let md = "| Module | Crates | Tests |\n| --- | ---: | :---: |\n| Office | 3 | 42 |\n| Core | 1 | 18 |\n";
        assert_eq!(
            parse_clipboard_tabular_matrix(md),
            Some(vec![
                vec!["Module".to_owned(), "Crates".to_owned(), "Tests".to_owned()],
                vec!["Office".to_owned(), "3".to_owned(), "42".to_owned()],
                vec!["Core".to_owned(), "1".to_owned(), "18".to_owned()],
            ])
        );
    }

    #[test]
    fn plan_xlsx_paste_target_expands_from_selected_cell_and_tiles_exact_multiples() {
        let block_3x2 = vec![
            vec!["A".to_owned(), "10".to_owned()],
            vec!["B".to_owned(), "20".to_owned()],
            vec!["C".to_owned(), "30".to_owned()],
        ];

        // Selecting a single cell `C4` and pasting `3x2` expands to `C4:D6`.
        let planned = plan_xlsx_paste_target(Some("Orders!C4"), block_3x2.clone()).expect("C4:D6");
        assert_eq!(planned.range_a1, "C4:D6");
        assert_eq!(planned.bounds, (3, 2, 5, 3));
        assert_eq!(planned.inputs, block_3x2);

        // Selecting `B2:D4` (`3x3`) and pasting `1x1` (`"0"`) repeat-fills all 9 cells of `B2:D4`.
        let tiled = plan_xlsx_paste_target(Some("Sheet1!B2:D4"), vec![vec!["0".to_owned()]])
            .expect("tiled B2:D4");
        assert_eq!(tiled.range_a1, "B2:D4");
        assert_eq!(tiled.bounds, (1, 1, 3, 3));
        assert_eq!(tiled.inputs, vec![vec!["0".to_owned(); 3]; 3]);

        // Selecting a non-multiple range `B2:E5` (`4x4`) and pasting `3x2` anchors at `B2` -> `B2:C4`.
        let non_mult =
            plan_xlsx_paste_target(Some("Sheet1!B2:E5"), block_3x2.clone()).expect("B2:C4");
        assert_eq!(non_mult.range_a1, "B2:C4");
        assert_eq!(non_mult.bounds, (1, 1, 3, 2));
        assert_eq!(non_mult.inputs, block_3x2);
    }

    #[test]
    fn cut_move_planner_and_dashed_range_overlay_geometry_track_selection_and_scroll() {
        // Cutting `B2:D4` (`(1, 1, 3, 3)`, 3x3) and pasting onto `E6:G9` anchors at `E6` -> `E6:G8`.
        let moved =
            plan_xlsx_cut_move_target(Some("Orders!E6:G9"), (1, 1, 3, 3)).expect("cut move");
        assert_eq!(moved.target_cell_a1, "E6");
        assert_eq!(moved.target_range_a1, "E6:G8");
        assert_eq!(moved.bounds, (5, 4, 7, 6));

        let widths = [100.0_f32, 80.0, 90.0, 110.0];
        // Cut range `B2:C3` (`(1, 1, 2, 2)`) with `lead = 40.0`, `row_h = 27.0`, unscrolled:
        // `left = 40 + 100 = 140`, `width = 80 + 90 = 170`, `body_top = 27`, `height = 54`.
        let rect = compute_range_overlay_rect(
            (1, 1, 2, 2),
            0,
            27.0,
            40.0,
            1,
            &widths,
            0.0,
            0.0,
            800.0,
            500.0,
        )
        .expect("B2:C3 cut overlay");
        assert_eq!(
            rect,
            CellEditorRect {
                left: 140.0,
                body_top: 27.0,
                width: 170.0,
                height: 54.0,
            }
        );

        // Scrolling right by 50 px with frozen col A (`frozen_local_cols = 1`) clips `B2:C3`'s left edge cleanly against frozen col A (`140.0`).
        let clipped = compute_range_overlay_rect(
            (1, 1, 2, 2),
            0,
            27.0,
            40.0,
            1,
            &widths,
            50.0,
            0.0,
            800.0,
            500.0,
        )
        .expect("clipped B2:C3 cut overlay");
        assert_eq!(clipped.left, 140.0);
        assert_eq!(clipped.width, 120.0);
    }

    #[test]
    fn fill_handle_drag_double_click_shortcut_fill_and_autosum_match_excel_conventions() {
        let widths = [100.0_f32, 80.0, 90.0, 110.0];
        // Dragging downward by 60 px (`row_h = 27`) from `B2` (`(1, 1, 1, 1)`) adds 2 rows -> `B2:B4`.
        assert_eq!(
            compute_fill_handle_drag_target((1, 1, 1, 1), (8.0, 60.0), 0, 27.0, &widths),
            (1, 1, 3, 1)
        );
        // Dragging rightward by 150 px (`col C = 90`, `col D = 110`) from `B2` adds 2 cols -> `B2:D2`.
        assert_eq!(
            compute_fill_handle_drag_target((1, 1, 1, 1), (150.0, 6.0), 0, 27.0, &widths),
            (1, 1, 1, 3)
        );

        // Double-click Fill Handle scans contiguous left/right neighbor rows (`A2..A6`).
        assert_eq!(
            compute_fill_handle_double_click_row(
                (1, 1, 1, 1),
                |r, c| c == 0 && (1..=5).contains(&r),
                20
            ),
            Some(5)
        );

        // `Ctrl+D` and `Ctrl+R` handle both multi-row/col selections and single-cell copy-from-neighbor.
        assert_eq!(
            plan_xlsx_shortcut_fill(Some("Sheet1!B2:D6"), false),
            Some(("B2:D2".to_owned(), "B2:D6".to_owned()))
        );
        assert_eq!(
            plan_xlsx_shortcut_fill(Some("Sheet1!B3"), false),
            Some(("B2".to_owned(), "B2:B3".to_owned()))
        );
        assert_eq!(
            plan_xlsx_shortcut_fill(Some("Sheet1!C2:C4"), true),
            Some(("B2:B4".to_owned(), "B2:C4".to_owned()))
        );

        // `Alt+=` AutoSum inspects contiguous numeric cells above or places `=SUM(...)` below a selected column range.
        assert_eq!(
            plan_xlsx_autosum(Some("Sheet1!B5"), |r, c| c == 1 && (1..=3).contains(&r)),
            Some(("B5".to_owned(), "=SUM(B2:B4)".to_owned()))
        );
        assert_eq!(
            plan_xlsx_autosum(Some("Sheet1!C2:C6"), |_, _| true),
            Some(("C7".to_owned(), "=SUM(C2:C6)".to_owned()))
        );
    }

    #[test]
    fn freeze_panes_planner_autofit_columns_and_sticky_frozen_row_geometry_work() {
        // 1. Freeze Panes selection planner matches Excel's arbitrary cell, row, column, and A1 rules.
        assert_eq!(
            plan_xlsx_freeze_panes_for_selection(Some("Sheet1!C4")),
            (3, 2, "C4".to_owned())
        );
        assert_eq!(
            plan_xlsx_freeze_panes_for_selection(Some("Sheet1!A4:Z4")),
            (3, 0, "A4".to_owned())
        );
        assert_eq!(
            plan_xlsx_freeze_panes_for_selection(Some("Sheet1!D1:D60")),
            (0, 3, "D1".to_owned())
        );
        assert_eq!(
            plan_xlsx_freeze_panes_for_selection(Some("Sheet1!A1")),
            (1, 1, "B2".to_owned())
        );

        // 2. Double-clicking a column divider AutoFits all selected columns when inside a multi-column selection.
        assert_eq!(
            plan_xlsx_autofit_columns(2, Some("Orders!B1:E20")),
            (1, 4, "B1:E1".to_owned())
        );
        assert_eq!(
            plan_xlsx_autofit_columns(5, Some("Orders!B1:E20")),
            (5, 5, "F1".to_owned())
        );
        assert_eq!(
            plan_xlsx_autofit_columns(0, Some("Orders!A3")),
            (0, 0, "A1".to_owned())
        );

        // 3. Sticky frozen rows cap cleanly to 55% of viewport body height.
        assert_eq!(compute_effective_pinned_rows(3, 27.0, 500.0), 3);
        assert_eq!(compute_effective_pinned_rows(15, 27.0, 226.0), 4);

        // 4. Pinned row cells stay locked at `row * row_h` while scrolling cells clip cleanly below the freeze line.
        let widths = [100.0_f32, 90.0, 110.0];
        let pinned_editor = compute_cell_editor_rect_with_frozen_rows(
            1, 2, 0, 27.0, 40.0, 1, 3, &widths, 30.0, 240.0, 800.0, 500.0, 60.0,
        )
        .expect("editor on pinned row 2 while scrolled down");
        assert_eq!(pinned_editor.body_top, 27.0);
        assert_eq!(pinned_editor.left, 200.0);

        // Row 4 (`row = 3`, just below 3 frozen rows) scrolled up by 120 px (`81 - 120 = -39`) hides behind frozen rows.
        assert_eq!(
            compute_cell_editor_rect_with_frozen_rows(
                3, 2, 0, 27.0, 40.0, 1, 3, &widths, 0.0, 120.0, 800.0, 500.0, 60.0,
            ),
            None
        );
        assert_eq!(
            compute_fill_handle_corner_with_frozen_rows(
                (3, 2, 3, 2),
                0,
                27.0,
                40.0,
                1,
                3,
                &widths,
                0.0,
                40.0,
                800.0,
                500.0,
            ),
            None
        );
        // Fill Handle on a pinned frozen cell (`row = 1 < 3`) stays pinned at `2 * 27 = 54.0` regardless of `scroll_y`.
        assert_eq!(
            compute_fill_handle_corner_with_frozen_rows(
                (1, 0, 1, 0),
                0,
                27.0,
                40.0,
                1,
                3,
                &widths,
                80.0,
                240.0,
                800.0,
                500.0,
            ),
            Some((140.0, 54.0))
        );
    }

    #[test]
    fn hidden_rows_and_cols_visible_row_mapping_and_selection_translate_accurately() {
        // Hide Excel 0-based rows 2, 3, 5 (rows 3, 4, 6 in 1-based Excel).
        let mapping = VisibleRowMapping::new(20, 0, 10, 2, vec![5, 2, 3, 2]);
        assert!(mapping.has_hidden_rows());
        assert_eq!(mapping.visible_total_rows, 17);
        assert_eq!(mapping.visual_data_start, 0);
        assert_eq!(mapping.pinned_excel_rows, vec![0, 1]);

        // Forward visual -> Excel mapping skips 2, 3, and 5 cleanly.
        assert_eq!(mapping.visual_to_excel(0), 0);
        assert_eq!(mapping.visual_to_excel(1), 1);
        assert_eq!(mapping.visual_to_excel(2), 4);
        assert_eq!(mapping.visual_to_excel(3), 6);
        assert_eq!(mapping.visual_to_excel(4), 7);

        // Reverse Excel -> visual mapping returns None on hidden rows and exact visual index on visible rows.
        assert_eq!(mapping.excel_to_visual_exact(1), Some(1));
        assert_eq!(mapping.excel_to_visual_exact(2), None);
        assert_eq!(mapping.excel_to_visual_exact(3), None);
        assert_eq!(mapping.excel_to_visual_exact(4), Some(2));
        assert_eq!(mapping.excel_to_visual_exact(6), Some(3));
        assert_eq!(mapping.next_visible_excel_row(1), 4);
        assert_eq!(mapping.next_visible_excel_row(4), 6);

        // Excel range spanning hidden rows collapses cleanly to the visible visual range.
        assert_eq!(mapping.excel_range_to_visual(2, 3), None);
        assert_eq!(mapping.excel_range_to_visual(1, 6), Some((1, 3)));
        let mapped_sel =
            map_anchor_to_table_selection_with_mapping("Orders!B2:C7", 0, 6, Some(&mapping))
                .expect("mapped visible selection");
        assert_eq!(mapped_sel.row, Some(1));
        assert_eq!(
            mapped_sel.range,
            Some(DataTableCellRange::new(
                DataTableCellPosition::new(1, 1),
                DataTableCellPosition::new(3, 2),
            ))
        );

        // Hidden column B (`col = 1`) sets `DataTableColumn::hidden = true` while preserving column indices.
        let mut cell_r4 = sample_cell(4, 2, OfficeCellValueKind::Text, "Visible C5");
        cell_r4.bold = true;
        let vp = OfficeSheetViewport {
            doc_version: "v2".to_owned(),
            sheet_index: 0,
            sheet_name: "Orders".to_owned(),
            row_start: 0,
            col_start: 0,
            row_count: 6,
            col_count: 3,
            total_rows: 10,
            total_cols: 3,
            frozen_rows: 1,
            frozen_cols: 0,
            column_widths_pt: vec![100.0, 0.0, 120.0],
            row_heights_pt: vec![24.0; 6],
            charts: Vec::new(),
            selection_stats: None,
            hidden_rows: vec![2, 3],
            hidden_cols: vec![1],
            auto_filter_range: Some("A1:C10".to_owned()),
            active_column_filter: None,
            cells: vec![
                sample_cell(0, 0, OfficeCellValueKind::Text, "Header"),
                sample_cell(2, 0, OfficeCellValueKind::Text, "Hidden Row 3"),
                cell_r4,
            ],
        };
        let snap = OfficeUiSnapshot {
            document: Some(PtrEqArc::new(sample_doc(Vec::new()))),
            xlsx_viewport: Some(PtrEqArc::new(vp)),
            ..OfficeUiSnapshot::default()
        };
        let grid = prepare_grid_from_snapshot(&snap).expect("prepared filtered grid");
        assert!(!grid.columns[0].hidden);
        assert!(grid.columns[1].hidden);
        assert!(!grid.columns[2].hidden);
        // Excel row 4 (`C5`) maps to visual row 2 in `cell_classes` because rows 2 & 3 are hidden.
        assert_eq!(grid.cell_classes.len(), 1);
        assert_eq!(grid.cell_classes[0].row, 2);
        assert_eq!(grid.cell_classes[0].column, 2);
    }

    #[test]
    fn transpose_matrix_and_rich_cell_style_classes_cover_underline_strike_and_hyperlinks() {
        let matrix = vec![
            vec!["A".to_owned(), "B".to_owned(), "C".to_owned()],
            vec!["1".to_owned(), "2".to_owned(), "3".to_owned()],
        ];
        assert_eq!(
            transpose_tabular_matrix(matrix),
            vec![
                vec!["A".to_owned(), "1".to_owned()],
                vec!["B".to_owned(), "2".to_owned()],
                vec!["C".to_owned(), "3".to_owned()],
            ]
        );
        assert!(transpose_tabular_matrix(Vec::new()).is_empty());

        let mut styled = sample_cell(0, 0, OfficeCellValueKind::Text, "Deprecated");
        styled.underline = true;
        styled.strikethrough = true;

        let mut linked = sample_cell(0, 1, OfficeCellValueKind::Text, "Docs");
        linked.hyperlink = Some("https://vibex.dev".to_owned());

        let vp = OfficeSheetViewport {
            doc_version: "v3".to_owned(),
            sheet_index: 0,
            sheet_name: "Links".to_owned(),
            row_start: 0,
            col_start: 0,
            row_count: 5,
            col_count: 2,
            total_rows: 5,
            total_cols: 2,
            frozen_rows: 0,
            frozen_cols: 0,
            column_widths_pt: vec![100.0, 100.0],
            row_heights_pt: vec![24.0; 5],
            charts: Vec::new(),
            selection_stats: None,
            hidden_rows: Vec::new(),
            hidden_cols: Vec::new(),
            auto_filter_range: None,
            active_column_filter: None,
            cells: vec![styled, linked],
        };
        let snap = OfficeUiSnapshot {
            document: Some(PtrEqArc::new(sample_doc(Vec::new()))),
            xlsx_viewport: Some(PtrEqArc::new(vp)),
            ..OfficeUiSnapshot::default()
        };
        let grid = prepare_grid_from_snapshot(&snap).expect("prepared rich grid");
        assert_eq!(grid.cell_classes.len(), 2);
        assert!(grid.cell_classes[0].class.contains("underline"));
        assert!(grid.cell_classes[0].class.contains("line-through"));
        assert!(grid.cell_classes[1].class.contains("underline"));
        assert!(grid.cell_classes[1].class.contains("text-[#"));
    }

    #[test]
    fn row_autofit_planner_and_comment_validation_badge_promotion_work() {
        assert_eq!(
            plan_xlsx_autofit_rows(3, Some("Orders!A2:D5")),
            (1, 4, "A2:A5".to_owned())
        );
        assert_eq!(
            plan_xlsx_autofit_rows(7, Some("Orders!A2:D5")),
            (7, 7, "A8".to_owned())
        );

        let mut commented = sample_cell(0, 0, OfficeCellValueKind::Number, "90");
        commented.comment = Some("Verified".to_owned());
        let mut validated = sample_cell(0, 1, OfficeCellValueKind::Empty, "");
        validated.validation_options = Some(vec!["Todo".to_owned(), "Done".to_owned()]);

        let vp = OfficeSheetViewport {
            doc_version: "v4".to_owned(),
            sheet_index: 0,
            sheet_name: "Batch2".to_owned(),
            row_start: 0,
            col_start: 0,
            row_count: 5,
            col_count: 3,
            total_rows: 5,
            total_cols: 3,
            frozen_rows: 0,
            frozen_cols: 0,
            column_widths_pt: vec![100.0; 3],
            row_heights_pt: vec![24.0; 5],
            charts: Vec::new(),
            selection_stats: None,
            hidden_rows: Vec::new(),
            hidden_cols: Vec::new(),
            auto_filter_range: None,
            active_column_filter: None,
            cells: vec![commented, validated],
        };
        let snap = OfficeUiSnapshot {
            document: Some(PtrEqArc::new(sample_doc(Vec::new()))),
            xlsx_viewport: Some(PtrEqArc::new(vp)),
            ..OfficeUiSnapshot::default()
        };
        let grid = prepare_grid_from_snapshot(&snap).expect("prepared batch2 grid");
        assert_eq!(grid.badge_cols, vec![true, true, false]);
        assert!(grid.badge_map.get(&(0, 0)).is_some_and(|b| b.has_comment));
        assert!(
            grid.badge_map
                .get(&(0, 1))
                .is_some_and(|b| b.has_validation)
        );
    }

    #[test]
    fn prepared_grid_inputs_skips_rebuilds_on_selection_stats_drawer_and_notice_changes() {
        let vp = OfficeSheetViewport {
            doc_version: "v5".to_owned(),
            sheet_index: 0,
            sheet_name: "Budget".to_owned(),
            row_start: 0,
            col_start: 0,
            row_count: 10,
            col_count: 4,
            total_rows: 100,
            total_cols: 10,
            frozen_rows: 1,
            frozen_cols: 0,
            column_widths_pt: vec![100.0; 4],
            row_heights_pt: vec![24.0; 10],
            charts: Vec::new(),
            selection_stats: None,
            hidden_rows: Vec::new(),
            hidden_cols: Vec::new(),
            auto_filter_range: None,
            active_column_filter: None,
            cells: vec![sample_cell(0, 0, OfficeCellValueKind::Number, "100")],
        };
        let doc_arc = PtrEqArc::new(sample_doc(Vec::new()));
        let vp_arc = PtrEqArc::new(vp.clone());
        let notes_arc: PtrEqArc<[OfficeReviewNote]> = PtrEqArc::from_arc(Arc::from([]));

        let base_snap = OfficeUiSnapshot {
            revision: 1,
            dark_mode: true,
            theme_palette: Some(NshThemePalette::default_for_mode(true)),
            zoom_percent: 100,
            interaction_mode: OfficeInteractionMode::Edit,
            document: Some(doc_arc.clone()),
            xlsx_viewport: Some(vp_arc.clone()),
            review_notes: notes_arc.clone(),
            ..OfficeUiSnapshot::default()
        };
        let base_inputs = PreparedGridInputs::from_snapshot(&base_snap);

        // Non-structural high-frequency changes (selection, stats, drawers, notices, busy)
        // must compare strictly equal when PtrEqArc pointers are shared.
        let mut selection_mut = base_snap.clone();
        selection_mut.revision = 2;
        selection_mut.selection = Some(OfficeActiveSelection {
            anchor: "Budget!B2:D5".to_owned(),
            label: "B2:D5".to_owned(),
            formula_or_raw: Some("=SUM(A1:A5)".to_owned()),
            editable: true,
        });
        selection_mut.xlsx_selection_stats = Some(OfficeSelectionStats {
            non_empty_count: 4,
            numeric_count: 4,
            sum: Some(400.0),
            average: Some(100.0),
            min: Some(100.0),
            max: Some(100.0),
        });
        selection_mut.navigator_open = !base_snap.navigator_open;
        selection_mut.review_drawer_open = !base_snap.review_drawer_open;
        selection_mut.status_notice = Some("Copied 4 cells".to_owned());
        selection_mut.busy = true;
        assert!(
            PreparedGridInputs::from_snapshot(&selection_mut) == base_inputs,
            "selection, stats, drawer toggle, and notice updates must not invalidate grid inputs"
        );

        // Structural / visual input changes must compare unequal.
        let mut new_vp_snap = base_snap.clone();
        new_vp_snap.xlsx_viewport = Some(PtrEqArc::new(vp));
        assert!(PreparedGridInputs::from_snapshot(&new_vp_snap) != base_inputs);

        let mut new_doc_snap = base_snap.clone();
        new_doc_snap.document = Some(PtrEqArc::new(sample_doc(Vec::new())));
        assert!(PreparedGridInputs::from_snapshot(&new_doc_snap) != base_inputs);

        let mut new_notes_snap = base_snap.clone();
        new_notes_snap.review_notes = PtrEqArc::from_arc(Arc::from(vec![OfficeReviewNote {
            id: 1,
            anchor: "Budget!A1".to_owned(),
            target_label: "A1".to_owned(),
            text: "Check".to_owned(),
            page_or_slide: None,
            sheet_index: Some(0),
        }]));
        assert!(PreparedGridInputs::from_snapshot(&new_notes_snap) != base_inputs);

        let mut zoom_snap = base_snap.clone();
        zoom_snap.zoom_percent = 125;
        assert!(PreparedGridInputs::from_snapshot(&zoom_snap) != base_inputs);

        let mut mode_snap = base_snap.clone();
        mode_snap.interaction_mode = OfficeInteractionMode::Read;
        assert!(PreparedGridInputs::from_snapshot(&mode_snap) != base_inputs);

        let mut dark_snap = base_snap.clone();
        dark_snap.dark_mode = false;
        assert!(PreparedGridInputs::from_snapshot(&dark_snap) != base_inputs);

        let mut palette_snap = base_snap.clone();
        palette_snap.theme_palette = Some(NshThemePalette::default_for_mode(false));
        assert!(PreparedGridInputs::from_snapshot(&palette_snap) != base_inputs);
    }

    #[test]
    fn prepare_grid_anchor_fast_path_matches_pending_proposals_and_review_notes_accurately() {
        let vp = OfficeSheetViewport {
            doc_version: "v6".to_owned(),
            sheet_index: 0,
            sheet_name: "Summary".to_owned(),
            row_start: 0,
            col_start: 0,
            row_count: 4,
            col_count: 3,
            total_rows: 4,
            total_cols: 3,
            frozen_rows: 0,
            frozen_cols: 0,
            column_widths_pt: vec![100.0; 3],
            row_heights_pt: vec![24.0; 4],
            charts: Vec::new(),
            selection_stats: None,
            hidden_rows: Vec::new(),
            hidden_cols: Vec::new(),
            auto_filter_range: None,
            active_column_filter: None,
            cells: vec![
                sample_cell(0, 0, OfficeCellValueKind::Text, "A1"),
                sample_cell(0, 1, OfficeCellValueKind::Text, "B1"),
                sample_cell(1, 2, OfficeCellValueKind::Number, "42"),
            ],
        };

        // 1. Only non-pending (Accepted) proposals and 0 review notes -> fast path produces no badges.
        let accepted_proposal = OfficeProposalSummary {
            proposal_id: OfficeProposalId::new(),
            author: "Agent".to_owned(),
            note: None,
            status: OfficeProposalStatus::Accepted,
            base_version: "v6".to_owned(),
            hunks: vec![OfficeProposalChangeHunk {
                anchor: "Summary!A1".to_owned(),
                before_excerpt: "A1".to_owned(),
                after_excerpt: "A1-done".to_owned(),
            }],
            recalculated_cells: 0,
            verify_report: None,
        };
        let empty_badge_snap = OfficeUiSnapshot {
            document: Some(PtrEqArc::new(sample_doc(vec![accepted_proposal]))),
            xlsx_viewport: Some(PtrEqArc::new(vp.clone())),
            ..OfficeUiSnapshot::default()
        };
        let clean_grid = prepare_grid_from_snapshot(&empty_badge_snap).expect("clean grid");
        assert_eq!(clean_grid.badge_cols, vec![false, false, false]);
        assert!(clean_grid.badge_map.is_empty());

        // 2. Pending proposal on A1 + review note #1 on C2 resolve accurately on their exact cells.
        let pending_proposal = OfficeProposalSummary {
            proposal_id: OfficeProposalId::new(),
            author: "Agent".to_owned(),
            note: Some("Fix A1".to_owned()),
            status: OfficeProposalStatus::Pending,
            base_version: "v6".to_owned(),
            hunks: vec![OfficeProposalChangeHunk {
                anchor: "Summary!A1".to_owned(),
                before_excerpt: "A1".to_owned(),
                after_excerpt: "A1-new".to_owned(),
            }],
            recalculated_cells: 0,
            verify_report: None,
        };
        let note = OfficeReviewNote {
            id: 7,
            anchor: "Summary!C2".to_owned(),
            target_label: "C2".to_owned(),
            text: "Audit".to_owned(),
            page_or_slide: None,
            sheet_index: Some(0),
        };
        let annotated_snap = OfficeUiSnapshot {
            document: Some(PtrEqArc::new(sample_doc(vec![pending_proposal]))),
            xlsx_viewport: Some(PtrEqArc::new(vp)),
            review_notes: PtrEqArc::from_arc(Arc::from(vec![note])),
            ..OfficeUiSnapshot::default()
        };
        let annotated_grid = prepare_grid_from_snapshot(&annotated_snap).expect("annotated grid");
        assert_eq!(annotated_grid.badge_cols, vec![true, false, true]);
        let a1_badge = annotated_grid.badge_map.get(&(0, 0)).expect("A1 badge");
        assert!(a1_badge.has_pending);
        assert_eq!(a1_badge.note_num, None);
        let c2_badge = annotated_grid.badge_map.get(&(1, 2)).expect("C2 badge");
        assert!(!c2_badge.has_pending);
        assert_eq!(c2_badge.note_num, Some(1));
        assert!(!annotated_grid.badge_map.contains_key(&(0, 1)));
    }
}
