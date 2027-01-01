//! Persistent 2D virtualized XLSX / ODS spreadsheet stage (`xlsx_grid.rs`).
//!
//! Mounts a single persistent `nsh_base::data_table::data_table()` bound
//! reactively to `Memo<Arc<OfficeUiSnapshot>>` so cell selection, scroll
//! offsets, keyboard focus, and column resizes never reset across edits or
//! selection updates. Styles all headless `DataTableStyles` parts (grid
//! hairlines, active `2 px` cell focus ring, multi-cell range fill & outline,
//! and highlighted row/column headers), and supports standard spreadsheet
//! keyboard navigation (`Enter` commits & steps down, `Tab` commits & steps
//! right, `F2`/double-click edits, `Delete`/`Backspace` clears range).

use std::collections::HashMap;
use std::sync::Arc;

use nsh_base::{
    button,
    data_table::{
        ColumnFixed, DataTable, DataTableAlign, DataTableApi, DataTableCell, DataTableCellPosition,
        DataTableCellRange, DataTableColumn, DataTableRange, DataTableRows, DataTableSelection,
        DataTableStyles, DataTableTarget, data_table,
    },
    input,
    text_view::PartStyle,
};
use nsh_core::{
    element::{Style, StyleRefinement},
    prelude::*,
};
use vibex_core::{
    OfficeCellValueKind, OfficeEditOperation, OfficeSheetViewport, clamp_xlsx_viewport_dimensions,
};
use vibex_nsh_ui::{empty_state, icon_btn, icons, primary_btn};

use crate::{
    bridge::{
        OfficeBridge, OfficeInteractionMode, OfficeUiCommand, OfficeUiSnapshot,
        parse_a1_cell_zero_based, parse_a1_range_zero_based,
    },
    docx_stage::{flow_review_badge, mini_bar_btn},
    theme::{FLOATING_BOTTOM_CLEARANCE_PX, FORMULA_BAR_HEIGHT_PX, OfficeTheme},
};

fn part_style(build: impl FnOnce(StyleRefinement) -> StyleRefinement) -> PartStyle {
    PartStyle(Style::from(build(StyleRefinement::default())))
}

#[derive(Clone)]
struct CellVisualStyle {
    bold: bool,
    italic: bool,
    is_numeric: bool,
    fill_color: Option<Hsla>,
    text_color: Option<Hsla>,
    has_pending: bool,
    note_num: Option<usize>,
}

type CellMetaMap = HashMap<(u32, u32), (String, Option<String>)>;

#[derive(Clone)]
struct PreparedViewportGrid {
    sheet_index: usize,
    sheet_name: String,
    row_start: u32,
    col_start: u32,
    row_count_window: u32,
    col_count: u32,
    total_rows: u32,
    total_cols: u32,
    row_h: f32,
    font_pt: f32,
    editable_doc: bool,
    can_edit: bool,
    columns: Vec<DataTableColumn>,
    rows: DataTableRows,
    cell_meta: Arc<CellMetaMap>,
    style_map: Arc<HashMap<(u32, u32), CellVisualStyle>>,
}

impl PartialEq for PreparedViewportGrid {
    fn eq(&self, other: &Self) -> bool {
        self.sheet_index == other.sheet_index
            && self.row_start == other.row_start
            && self.col_start == other.col_start
            && self.row_count_window == other.row_count_window
            && self.col_count == other.col_count
            && self.total_rows == other.total_rows
            && (self.row_h - other.row_h).abs() < 0.01
            && (self.font_pt - other.font_pt).abs() < 0.01
            && self.editable_doc == other.editable_doc
            && self.can_edit == other.can_edit
            && Arc::ptr_eq(&self.cell_meta, &other.cell_meta)
            && Arc::ptr_eq(&self.style_map, &other.style_map)
    }
}

fn prepare_grid_from_snapshot(snap: &OfficeUiSnapshot) -> Option<PreparedViewportGrid> {
    let doc = snap.document.as_ref()?;
    let vp: &OfficeSheetViewport = snap.xlsx_viewport.as_ref()?;
    let theme = OfficeTheme::from_snapshot(snap);
    let base = theme.base;
    let zoom_scale = (snap.zoom_percent.clamp(70, 200) as f32) / 100.0;
    let col_count = vp.col_count.clamp(1, 64);
    let row_count_window = vp.row_count.clamp(1, 250);
    let total_rows = vp.total_rows.max(vp.row_start + row_count_window).max(60);
    let total_cols = vp.total_cols.max(vp.col_start + col_count).max(26);
    let editable_doc = doc.access_mode.allows_in_place_save();
    let can_edit = snap.effective_interaction_mode() == OfficeInteractionMode::Edit && editable_doc;

    let mut cell_lookup: HashMap<(u32, u32), &vibex_core::OfficeViewportCell> =
        HashMap::with_capacity(vp.cells.len());
    let mut style_map: HashMap<(u32, u32), CellVisualStyle> =
        HashMap::with_capacity(vp.cells.len());
    let mut meta_map: HashMap<(u32, u32), (String, Option<String>)> =
        HashMap::with_capacity(vp.cells.len());
    let mut numeric_votes = vec![0usize; col_count as usize];
    let mut non_empty_votes = vec![0usize; col_count as usize];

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
        meta_map.insert((cell.row, cell.col), (cell.display_value.clone(), raw));

        if cell.row >= vp.row_start && cell.col >= vp.col_start {
            let lr = cell.row - vp.row_start;
            let lc = cell.col - vp.col_start;
            if lr < row_count_window && lc < col_count {
                cell_lookup.insert((lr, lc), cell);
                if cell.value_kind != OfficeCellValueKind::Empty {
                    non_empty_votes[lc as usize] += 1;
                    if cell.value_kind == OfficeCellValueKind::Number {
                        numeric_votes[lc as usize] += 1;
                    }
                }
            }
        }
        let a1 = format!("{}{}", col_index_to_letters(cell.col), cell.row + 1);
        let full_anchor = format!("{}!{a1}", vp.sheet_name);
        let has_pending = snap.anchor_has_pending_proposal(&full_anchor);
        let note_num = snap.review_note_number_for_anchor(&full_anchor);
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
            || cell.value_kind == OfficeCellValueKind::Number
            || fill_hsla.is_some()
            || fg_hsla.is_some()
            || has_pending
            || note_num.is_some()
        {
            style_map.insert(
                (cell.row, cell.col),
                CellVisualStyle {
                    bold: cell.bold,
                    italic: cell.italic,
                    is_numeric: cell.value_kind == OfficeCellValueKind::Number,
                    fill_color: fill_hsla,
                    text_color: fg_hsla,
                    has_pending,
                    note_num,
                },
            );
        }
    }

    let mut columns = Vec::with_capacity(col_count as usize);
    let mut rows_builder = DataTableRows::new(row_count_window as usize);

    for lc in 0..col_count {
        let abs_col = vp.col_start + lc;
        let col_letter = col_index_to_letters(abs_col);
        let key = format!("c{abs_col}");
        let width_pt = (vp
            .column_widths_pt
            .get(lc as usize)
            .copied()
            .unwrap_or(104.0)
            * zoom_scale)
            .clamp(56.0, 440.0);
        let is_numeric_col = non_empty_votes[lc as usize] > 0
            && numeric_votes[lc as usize] * 2 >= non_empty_votes[lc as usize];

        let mut col_def = DataTableColumn::default();
        col_def.key = SharedString::from(key.clone());
        col_def.title = Some(SharedString::from(col_letter));
        col_def.width = Some(Points(width_pt));
        col_def.min_width = Some(Points(48.0));
        col_def.align = if is_numeric_col {
            DataTableAlign::End
        } else {
            DataTableAlign::Start
        };
        col_def.movable = Some(false);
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
        sheet_index: vp.sheet_index,
        sheet_name: vp.sheet_name.clone(),
        row_start: vp.row_start,
        col_start: vp.col_start,
        row_count_window,
        col_count,
        total_rows,
        total_cols,
        row_h,
        font_pt,
        editable_doc,
        can_edit,
        columns,
        rows: rows_builder,
        cell_meta: Arc::new(meta_map),
        style_map: Arc::new(style_map),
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
        s.bg(theme.sub_well_bg)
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
    }));
    styles.cell_selected = Some(part_style(|s| {
        s.bg(active_cell_tint).border_2().border_color(base.primary)
    }));
    styles.cell_column_selected = Some(part_style(|s| s.bg(theme.selection_wash)));
    styles.row_selected = Some(part_style(|s| s.bg(theme.selection_wash)));
    styles.selection_fill = Some(part_style(|s| s.bg(theme.selection_wash)));
    styles.selection_outline = Some(part_style(|s| s.border_2().border_color(base.primary)));
    styles.resize_handle = Some(part_style(|s| {
        s.bg(vibex_nsh_ui::with_alpha(base.primary, 0.36))
    }));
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
    let (r1, c1, r2, c2) = parse_a1_range_zero_based(anchor)?;
    let col_end = col_start.saturating_add(col_count);
    if c2 < col_start || c1 >= col_end {
        return None;
    }
    let lc1 = c1.max(col_start) - col_start;
    let lc2 = c2.min(col_end.saturating_sub(1)) - col_start;

    let mut sel = DataTableSelection::default();
    sel.row = Some(r1);
    sel.column = Some(lc1);
    if r1 != r2 || lc1 != lc2 {
        sel.range = Some(DataTableCellRange::new(
            DataTableCellPosition::new(r1, lc1),
            DataTableCellPosition::new(r2, lc2),
        ));
    }
    Some(sel)
}

#[allow(clippy::too_many_arguments)]
pub fn render_persistent_xlsx_stage(
    effective_snap: Memo<Arc<OfficeUiSnapshot>>,
    name_box_editing: Signal<bool>,
    name_box_draft: Signal<String>,
    formula_editing: Signal<bool>,
    formula_draft: Signal<String>,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let prepared = computed(move || {
        let snap = effective_snap.get();
        prepare_grid_from_snapshot(&snap)
    });
    let has_viewport = computed(move || prepared.with(Option::is_some));

    let b_formula = Arc::clone(&bridge);
    let b_charts = Arc::clone(&bridge);
    let b_table = bridge;

    view()
        .w_full()
        .h_full()
        .flex_col()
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
        let is_editing_cell = formula_editing.get();
        let sheet_idx = snap.active_sheet_index;

        let commit_and_step = {
            let b = Arc::clone(&bridge);
            let cell_a1 = primary_cell_a1.clone();
            let s_name = sheet_name;
            move |val: String, dr: u32, dc: u32| {
                formula_editing.set(false);
                b.send(OfficeUiCommand::ApplyEdits(vec![
                    OfficeEditOperation::XlsxSetCellInput {
                        sheet_index: sheet_idx,
                        cell_a1: cell_a1.clone(),
                        input: val,
                    },
                ]));
                if (dr > 0 || dc > 0)
                    && let Some((r, c)) = parse_a1_cell_zero_based(&cell_a1)
                {
                    let next_a1 = format!(
                        "{}{}",
                        col_index_to_letters(c.saturating_add(dc)),
                        r.saturating_add(dr) + 1
                    );
                    let next_anchor = format!("{s_name}!{next_a1}");
                    b.send(OfficeUiCommand::SelectAnchor {
                        anchor: next_anchor,
                        label: next_a1,
                        formula_or_raw: None,
                        editable: true,
                    });
                }
            }
        };
        let commit_enter = commit_and_step.clone();
        let commit_tab = commit_and_step.clone();
        let commit_btn = commit_and_step;

        let mut f_row = view()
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
                .border_color(if is_editing_cell {
                    base.primary
                } else {
                    base.input_border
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
                            "Double-click / F2 on cell or enter value / =FORMULA (Enter ↓ · Tab →)",
                            "双击单元格 / 按 F2 或在此输入值与 =公式（Enter 下移 · Tab 右移）",
                            "連按兩下儲存格 / 按 F2 或在此輸入值與 =公式（Enter 下移 · Tab 右移）",
                        ))
                        .placeholder_color(base.fg_muted)
                        .caret_color(base.primary)
                        .text_size(px(11.5))
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.fg)
                        .auto_focus(is_editing_cell)
                        .w_full()
                        .on_change(move |v: &str| {
                            formula_editing.set(true);
                            formula_draft.set(v.to_owned());
                        })
                        .on_key_press(move |k: &str| {
                            if k == "Escape" {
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
        );

        if is_editing_cell {
            f_row = f_row
                .child(primary_btn(
                    locale.tr("Apply", "确定", "確定"),
                    Some(icons::check()),
                    false,
                    22.0,
                    base,
                    move || {
                        let val = formula_draft.get_untracked();
                        commit_btn(val, 0, 0);
                    },
                ))
                .child(icon_btn(
                    icons::x_mark(),
                    22.0,
                    12.0,
                    base.fg_muted,
                    false,
                    base,
                    move || formula_editing.set(false),
                ));
        }
        f_row.into_element()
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

fn mount_persistent_data_table(
    effective_snap: Memo<Arc<OfficeUiSnapshot>>,
    prepared: Memo<Option<PreparedViewportGrid>>,
    formula_editing: Signal<bool>,
    formula_draft: Signal<String>,
    bridge: Arc<OfficeBridge>,
) -> impl IntoElement {
    let dt_ref = component_ref::<DataTable>();
    let last_h_scroll_serial = signal(0_u64);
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

    let b_sel = Arc::clone(&bridge);
    let b_dbl = Arc::clone(&bridge);
    let b_rows = Arc::clone(&bridge);
    let b_cols = bridge;

    let controlled_selection = computed(move || {
        let snap = effective_snap.get();
        let sel = snap.selection.as_ref()?;
        prepared.with(|g_opt| {
            let g = g_opt.as_ref()?;
            map_anchor_to_table_selection(&sel.anchor, g.col_start, g.col_count)
        })
    });

    data_table()
        .component_ref(&dt_ref)
        .columns(move || {
            prepared.with(|g| g.as_ref().map(|p| p.columns.clone()).unwrap_or_default())
        })
        .data(move || {
            prepared.with(|g| {
                g.as_ref()
                    .map(|p| p.rows.clone())
                    .unwrap_or_else(|| DataTableRows::new(0))
            })
        })
        .row_count(move || prepared.with(|g| g.as_ref().map(|p| p.total_rows)))
        .data_start(move || prepared.with(|g| g.as_ref().map_or(0, |p| p.row_start)))
        .row_height(move || Points(prepared.with(|g| g.as_ref().map_or(27.0, |p| p.row_h))))
        .header_height(Some(Points(26.0)))
        .row_header(Some(true))
        .cell_selectable(true)
        .cell_range_selectable(true)
        .selection(move || controlled_selection.get())
        .movable_columns(false)
        .resizable_columns(true)
        .font_size(move || Points(prepared.with(|g| g.as_ref().map_or(12.0, |p| p.font_pt))))
        .styles(move || {
            let snap = effective_snap.get();
            build_spreadsheet_styles(OfficeTheme::from_snapshot(&snap))
        })
        .render_cell(move |cell: &DataTableCell| {
            let snap = effective_snap.get_untracked();
            let theme = OfficeTheme::from_snapshot(&snap);
            let base = theme.base;
            let (col_start, font_pt, style_arc) = prepared.with_untracked(|g| {
                if let Some(p) = g.as_ref() {
                    (p.col_start, p.font_pt, Some(Arc::clone(&p.style_map)))
                } else {
                    (0, 12.0, None)
                }
            });
            let abs_col = col_start + cell.column;
            let vis = style_arc.as_ref().and_then(|m| m.get(&(cell.row, abs_col)));

            let mut box_el = view()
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

            let mut txt = text(cell.text.clone())
                .text_size(px(font_pt))
                .text_color(vis.and_then(|v| v.text_color).unwrap_or(base.fg))
                .truncate();
            if let Some(v) = vis {
                if v.bold {
                    txt = txt.font_weight(FontWeight::SEMIBOLD);
                }
                if v.italic {
                    txt = txt.italic();
                }
                if v.is_numeric {
                    txt = txt.tabular_nums();
                }
            }
            box_el = box_el.child(txt);

            if let Some(v) = vis {
                if v.has_pending {
                    box_el = box_el.child(flow_review_badge("P", base.primary, base.primary_fg));
                } else if let Some(n) = v.note_num {
                    box_el = box_el.child(flow_review_badge(
                        &format!("#{n}"),
                        base.warning,
                        base.canvas_bg,
                    ));
                }
            }

            box_el
        })
        .on_selection_change(move |sel: &Option<DataTableSelection>| {
            let Some(sel) = sel else {
                return;
            };
            let Some((sheet_name, col_start, editable_doc, cell_meta)) =
                prepared.with_untracked(|g| {
                    g.as_ref().map(|p| {
                        (
                            p.sheet_name.clone(),
                            p.col_start,
                            p.editable_doc,
                            Arc::clone(&p.cell_meta),
                        )
                    })
                })
            else {
                return;
            };
            formula_editing.set(false);
            if let Some(range) = sel.range {
                let r1 = range.start.row.min(range.end.row);
                let r2 = range.start.row.max(range.end.row);
                let c1 = col_start + range.start.column.min(range.end.column);
                let c2 = col_start + range.start.column.max(range.end.column);
                let a1_start = format!("{}{}", col_index_to_letters(c1), r1 + 1);
                let a1_end = format!("{}{}", col_index_to_letters(c2), r2 + 1);
                let range_str = if a1_start == a1_end {
                    a1_start
                } else {
                    format!("{a1_start}:{a1_end}")
                };
                let anchor = format!("{sheet_name}!{range_str}");
                let formula_or_raw = cell_meta.get(&(r1, c1)).and_then(|(_, raw)| raw.clone());
                b_sel.send(OfficeUiCommand::SelectAnchor {
                    anchor,
                    label: range_str,
                    formula_or_raw,
                    editable: editable_doc,
                });
            } else if let (Some(r), Some(c)) = (sel.row, sel.column) {
                let abs_col = col_start + c;
                let a1 = format!("{}{}", col_index_to_letters(abs_col), r + 1);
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
            } else if let Some(r) = sel.row {
                let last_col = prepared.with_untracked(|g| {
                    g.as_ref()
                        .map_or(25, |p| p.col_start + p.col_count.saturating_sub(1))
                });
                let range_str = format!("A{}:{}{}", r + 1, col_index_to_letters(last_col), r + 1);
                let anchor = format!("{sheet_name}!{range_str}");
                b_sel.send(OfficeUiCommand::SelectAnchor {
                    anchor,
                    label: range_str,
                    formula_or_raw: None,
                    editable: editable_doc,
                });
            } else if let Some(c) = sel.column {
                let abs_col = col_start + c;
                let col_ltr = col_index_to_letters(abs_col);
                let last_row = prepared.with_untracked(|g| {
                    g.as_ref()
                        .map_or(60, |p| p.row_start + p.row_count_window.saturating_sub(1))
                });
                let range_str = format!("{col_ltr}1:{col_ltr}{}", last_row + 1);
                let anchor = format!("{sheet_name}!{range_str}");
                b_sel.send(OfficeUiCommand::SelectAnchor {
                    anchor,
                    label: range_str,
                    formula_or_raw: None,
                    editable: editable_doc,
                });
            }
        })
        .on_double_press(move |target: &DataTableTarget| {
            let (Some(r), Some(c)) = (target.row, target.column) else {
                return;
            };
            let Some((sheet_name, col_start, editable_doc, can_edit, cell_meta)) = prepared
                .with_untracked(|g| {
                    g.as_ref().map(|p| {
                        (
                            p.sheet_name.clone(),
                            p.col_start,
                            p.editable_doc,
                            p.can_edit,
                            Arc::clone(&p.cell_meta),
                        )
                    })
                })
            else {
                return;
            };
            let abs_col = col_start + c;
            let a1 = format!("{}{}", col_index_to_letters(abs_col), r + 1);
            let anchor = format!("{sheet_name}!{a1}");
            let (disp, formula_or_raw) = cell_meta
                .get(&(r, abs_col))
                .cloned()
                .unwrap_or_else(|| (String::new(), None));
            let seed = formula_or_raw.clone().unwrap_or(disp);
            b_dbl.send(OfficeUiCommand::SelectAnchor {
                anchor,
                label: a1,
                formula_or_raw,
                editable: editable_doc,
            });
            if can_edit {
                formula_draft.set(seed);
                formula_editing.set(true);
            }
        })
        .on_visible_rows_change(move |range: &DataTableRange| {
            let Some((sheet_index, row_start, col_start, row_count_window, col_count)) = prepared
                .with_untracked(|g| {
                    g.as_ref().map(|p| {
                        (
                            p.sheet_index,
                            p.row_start,
                            p.col_start,
                            p.row_count_window,
                            p.col_count,
                        )
                    })
                })
            else {
                return;
            };
            let window_end = row_start.saturating_add(row_count_window);
            if range.start < row_start || range.end > window_end {
                let next_start = range.start.saturating_sub(20);
                let desired_rows = (range.end.saturating_sub(range.start) + 56).clamp(72, 160);
                let (clamped_rows, clamped_cols) =
                    clamp_xlsx_viewport_dimensions(desired_rows, col_count);
                b_rows.send(OfficeUiCommand::SheetViewportChanged {
                    sheet_index,
                    row_start: next_start,
                    col_start,
                    row_count: clamped_rows,
                    col_count: clamped_cols,
                });
            }
        })
        .on_visible_columns_change(move |range: &DataTableRange| {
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
                let next_col_start = (col_start + range.start).saturating_sub(4);
                if next_col_start != col_start {
                    let (clamped_rows, clamped_cols) =
                        clamp_xlsx_viewport_dimensions(row_count_window, col_count);
                    b_cols.send(OfficeUiCommand::SheetViewportChanged {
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
                b_cols.send(OfficeUiCommand::SheetViewportChanged {
                    sheet_index,
                    row_start,
                    col_start: next_col_start,
                    row_count: clamped_rows,
                    col_count: clamped_cols,
                });
            }
        })
        .w_full()
        .h_full()
}

fn parse_hex_color(raw: &str, dark_theme: bool, is_fill: bool) -> Option<Hsla> {
    let hex = raw.trim().trim_start_matches('#');
    let rgb_str = if hex.len() == 8 { &hex[2..] } else { hex };
    if rgb_str.len() != 6 {
        return None;
    }
    let val = u32::from_str_radix(rgb_str, 16).ok()?;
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
