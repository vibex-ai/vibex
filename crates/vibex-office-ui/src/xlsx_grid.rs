//! Virtualized 2D XLSX / ODS spreadsheet stage (`xlsx_grid.rs`).
//!
//! Composes:
//! - `30 px` sub-header: Name Box (`A1` coordinate) + `fx` Formula Bar
//! - `nsh_base::data_table::data_table()` with 2D virtualized rows/columns,
//!   frozen leading columns (`ColumnFixed::Left`), tabular numeric alignment,
//!   rectangular range selection, and debounced `SheetViewportChanged` fetching
//! - Worksheet chart pills & bottom sheet-tab switcher strip

use std::collections::HashMap;
use std::sync::Arc;

use nsh_base::{
    button,
    data_table::{
        ColumnFixed, DataTableAlign, DataTableColumn, DataTableRange, DataTableRows,
        DataTableSelection, data_table,
    },
};
use nsh_core::prelude::*;
use vibex_core::{
    OfficeCellValueKind, OfficeDocumentSnapshot, OfficeFormatSummary, OfficeSheetViewport,
};
use vibex_nsh_ui::{empty_state, icons};

use crate::{
    bridge::{OfficeBridge, OfficeUiCommand, OfficeUiSnapshot},
    overlays::render_selection_capsule,
    theme::{FORMULA_BAR_HEIGHT_PX, OfficeTheme},
};

pub fn render_xlsx_stage(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    ask_agent_open: Signal<bool>,
    ask_agent_draft: Signal<String>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;

    let mut root = view().w_full().h_full().flex_col().bg(base.canvas_bg);

    // 1. Sub-header (`30 px`): Name Box + `fx` Formula Bar.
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
    let formula_display = snap
        .selection
        .as_ref()
        .and_then(|s| s.formula_or_raw.clone())
        .unwrap_or_default();

    root = root.child(
        view()
            .w_full()
            .h(px(FORMULA_BAR_HEIGHT_PX))
            .px(px(12.0))
            .flex_shrink_0()
            .bg(base.card_surface)
            .border_b_1()
            .border_color(base.divider_border)
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(
                view()
                    .min_w(px(74.0))
                    .h(px(22.0))
                    .px(px(8.0))
                    .rounded(px(5.0))
                    .bg(base.tile_surface)
                    .border_1()
                    .border_color(base.control_border)
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .child(
                        text(active_coord)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .font_family(SharedString::from("monospace"))
                            .tabular_nums()
                            .text_color(base.fg),
                    ),
            )
            .child(
                text("fx")
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .font_family(SharedString::from("monospace"))
                    .text_color(base.fg_muted)
                    .flex_shrink_0(),
            )
            .child(
                view()
                    .flex_1()
                    .h(px(22.0))
                    .px(px(8.0))
                    .rounded(px(5.0))
                    .bg(base.field_bg(false))
                    .border_1()
                    .border_color(base.input_border)
                    .flex_row()
                    .items_center()
                    .child(
                        text(if formula_display.is_empty() {
                            locale
                                .tr(
                                    "Select a cell or range to inspect value or formula",
                                    "选择单元格或区域以查看值与公式",
                                    "選取儲存格或範圍以檢視值與公式",
                                )
                                .to_owned()
                        } else {
                            formula_display.clone()
                        })
                        .text_size(px(11.5))
                        .font_family(SharedString::from("monospace"))
                        .text_color(if formula_display.is_empty() {
                            base.fg_muted
                        } else {
                            base.fg
                        })
                        .truncate(),
                    ),
            ),
    );

    // Selection Action Capsule (`Quote to chat` / `Ask Agent to edit`).
    if let Some(selection) = snap.selection.as_ref() {
        root = root.child(
            view()
                .w_full()
                .px(px(12.0))
                .py(px(6.0))
                .flex_shrink_0()
                .child(render_selection_capsule(
                    snap,
                    selection,
                    ask_agent_open,
                    ask_agent_draft,
                    theme,
                    Arc::clone(&bridge),
                )),
        );
    }

    // 2. Virtualized 2D DataTable body.
    if let Some(vp) = snap.xlsx_viewport.as_ref() {
        if !vp.charts.is_empty() {
            let mut chart_strip = view()
                .w_full()
                .px(px(12.0))
                .py(px(5.0))
                .flex_shrink_0()
                .bg(base.tile_surface)
                .border_b_1()
                .border_color(base.divider_border)
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    svg(icons::bar_chart())
                        .size(px(13.0))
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
                let label = format!("{title} ({anchor})");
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
                        .h(px(22.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .bg(base.card_surface)
                        .border_1()
                        .border_color(base.control_border)
                        .hover(move |s| s.bg(base.surface_hover))
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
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
            root = root.child(chart_strip);
        }

        root = root.child(view().flex_1().w_full().min_h(px(0.0)).child(
            render_viewport_data_table(vp, doc, theme, Arc::clone(&bridge)),
        ));
    } else {
        root = root.child(view().flex_1().w_full().p(px(24.0)).child(empty_state(
            icons::layers(),
            locale.tr(
                "Loading worksheet cells",
                "正在加载工作表单元格",
                "正在載入工作表儲存格",
            ),
            None,
            None,
            base,
        )));
    }

    // 3. Bottom sheet switcher strip.
    let sheet_names: Vec<(usize, String)> = match &doc.summary {
        OfficeFormatSummary::Xlsx(x) => {
            x.sheets.iter().map(|s| (s.index, s.name.clone())).collect()
        }
        OfficeFormatSummary::Ods(o) => o.sheet_names.iter().cloned().enumerate().collect(),
        _ => Vec::new(),
    };
    if sheet_names.len() > 1 {
        let mut tabs_row = view()
            .w_full()
            .h(px(28.0))
            .px(px(10.0))
            .flex_shrink_0()
            .bg(base.card_surface)
            .border_t_1()
            .border_color(base.divider_border)
            .flex_row()
            .items_center()
            .gap(px(4.0));

        for (idx, name) in sheet_names {
            let active = idx == snap.active_sheet_index;
            let b_tab = Arc::clone(&bridge);
            let bg = if active {
                base.surface_active
            } else {
                rgba(0x00000000).into()
            };
            tabs_row = tabs_row.child(
                button()
                    .on_press(move || b_tab.send(OfficeUiCommand::SelectSheet(idx)))
                    .h(px(22.0))
                    .px(px(10.0))
                    .rounded(px(5.0))
                    .bg(bg)
                    .hover(move |s| s.bg(base.surface_hover))
                    .flex_row()
                    .items_center()
                    .child(
                        text(name)
                            .text_size(px(11.5))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if active { base.fg } else { base.fg_secondary }),
                    ),
            );
        }
        root = root.child(tabs_row);
    }

    root.into_element()
}

type CellMetaMap = HashMap<(u32, u32), (String, Option<String>)>;

fn render_viewport_data_table(
    vp: &OfficeSheetViewport,
    doc: &OfficeDocumentSnapshot,
    _theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let col_count = vp.col_count.clamp(1, 64);
    let row_count_window = vp.row_count.clamp(1, 250);
    let total_rows = vp.total_rows.max(vp.row_start + row_count_window);

    // Index sparse viewport cells by `(local_row, local_col)`.
    let mut cell_lookup: HashMap<(u32, u32), &vibex_core::OfficeViewportCell> =
        HashMap::with_capacity(vp.cells.len());
    let mut numeric_votes = vec![0usize; col_count as usize];
    let mut non_empty_votes = vec![0usize; col_count as usize];

    for cell in &vp.cells {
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
    }

    let mut columns = Vec::with_capacity(col_count as usize);
    let mut rows_builder = DataTableRows::new(row_count_window as usize);

    for lc in 0..col_count {
        let abs_col = vp.col_start + lc;
        let col_letter = col_index_to_letters(abs_col);
        let key = format!("c{abs_col}");
        let width_pt = vp
            .column_widths_pt
            .get(lc as usize)
            .copied()
            .unwrap_or(96.0)
            .clamp(56.0, 420.0);
        let is_numeric_col = non_empty_votes[lc as usize] > 0
            && numeric_votes[lc as usize] * 2 >= non_empty_votes[lc as usize];

        let mut col_def = DataTableColumn::default();
        col_def.key = SharedString::from(key.clone());
        col_def.title = Some(SharedString::from(col_letter));
        col_def.width = Some(Points(width_pt));
        col_def.min_width = Some(Points(44.0));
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

    // Clone lookup metadata needed by the selection listener.
    let sheet_name = vp.sheet_name.clone();
    let sheet_index = vp.sheet_index;
    let col_start = vp.col_start;
    let row_start = vp.row_start;
    let editable = doc.access_mode.allows_in_place_save();
    let cell_meta: Arc<CellMetaMap> = Arc::new(
        vp.cells
            .iter()
            .map(|c| {
                let raw = c
                    .formula
                    .as_ref()
                    .map(|f| {
                        if f.starts_with('=') {
                            f.clone()
                        } else {
                            format!("={f}")
                        }
                    })
                    .or_else(|| (!c.raw_input.is_empty()).then(|| c.raw_input.clone()))
                    .or_else(|| (!c.display_value.is_empty()).then(|| c.display_value.clone()));
                ((c.row, c.col), (c.display_value.clone(), raw))
            })
            .collect(),
    );

    let b_sel = Arc::clone(&bridge);
    let b_scroll = bridge;

    data_table()
        .columns(columns)
        .data(rows_builder)
        .row_count(Some(total_rows))
        .data_start(vp.row_start)
        .row_height(Points(26.0))
        .header_height(Some(Points(26.0)))
        .row_header(Some(true))
        .cell_selectable(true)
        .cell_range_selectable(true)
        .movable_columns(false)
        .resizable_columns(true)
        .font_size(Points(12.0))
        .on_selection_change(move |sel: &Option<DataTableSelection>| {
            let Some(sel) = sel else {
                return;
            };
            if let Some(range) = sel.range {
                let r1 = range.start.row.min(range.end.row);
                let r2 = range.start.row.max(range.end.row);
                let c1 = col_start + range.start.column.min(range.end.column);
                let c2 = col_start + range.start.column.max(range.end.column);
                let a1_start = format!("{}{}", col_index_to_letters(c1), r1 + 1);
                let a1_end = format!("{}{}", col_index_to_letters(c2), r2 + 1);
                let range_str = if a1_start == a1_end {
                    a1_start.clone()
                } else {
                    format!("{a1_start}:{a1_end}")
                };
                let anchor = format!("{sheet_name}!{range_str}");
                let formula_or_raw = cell_meta.get(&(r1, c1)).and_then(|(_, raw)| raw.clone());
                b_sel.send(OfficeUiCommand::SelectAnchor {
                    anchor,
                    label: range_str,
                    formula_or_raw,
                    editable,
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
                    editable,
                });
            }
        })
        .on_visible_rows_change(move |range: &DataTableRange| {
            let window_end = row_start.saturating_add(row_count_window);
            if range.start < row_start || range.end > window_end {
                let next_start = range.start.saturating_sub(20);
                let next_count = (range.end.saturating_sub(range.start) + 60).clamp(80, 200);
                b_scroll.send(OfficeUiCommand::SheetViewportChanged {
                    sheet_index,
                    row_start: next_start,
                    row_count: next_count,
                });
            }
        })
        .w_full()
        .h_full()
        .into_element()
}

pub fn col_index_to_letters(mut index: u32) -> String {
    let mut chars = Vec::new();
    loop {
        let rem = (index % 26) as u8;
        chars.push((b'A' + rem) as char);
        if index < 26 {
            break;
        }
        index = index / 26 - 1;
    }
    chars.into_iter().rev().collect()
}
