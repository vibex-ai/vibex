//! Full-bleed 2D virtualized XLSX / ODS spreadsheet stage (`xlsx_grid.rs`).
//!
//! Composes:
//! - Slim `30 px` sub-header: Name Box (`A1`) + `fx` Formula / Inline Cell Editor
//!   + quick contextual `Pin note` / `AI formula` triggers
//! - Styled `nsh_base::data_table::data_table()` rendering authored `bold`,
//!   `italic`, `fill_color`, `text_color`, numeric tabular alignment, `P` / `#N`
//!   review badges, double-click cell editing, and budget-clamped viewport paging
//! - Bottom overscan clearance so floating worksheet & tool capsules never cover
//!   the bottom rows

use std::collections::HashMap;
use std::sync::Arc;

use nsh_base::{
    button,
    data_table::{
        ColumnFixed, DataTableAlign, DataTableCell, DataTableColumn, DataTableRange, DataTableRows,
        DataTableSelection, DataTableTarget, data_table,
    },
    input,
};
use nsh_core::prelude::*;
use vibex_core::{
    OfficeCellValueKind, OfficeDocumentSnapshot, OfficeEditOperation, OfficeSheetViewport,
    clamp_xlsx_viewport_dimensions,
};
use vibex_nsh_ui::{empty_state, icon_btn, icons, primary_btn};

use crate::{
    bridge::{OfficeBridge, OfficeInteractionMode, OfficeUiCommand, OfficeUiSnapshot},
    docx_stage::{flow_review_badge, mini_bar_btn},
    theme::{FLOATING_BOTTOM_CLEARANCE_PX, FORMULA_BAR_HEIGHT_PX, OfficeTheme},
};

#[allow(clippy::too_many_arguments)]
pub fn render_xlsx_stage(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    name_box_editing: Signal<bool>,
    name_box_draft: Signal<String>,
    formula_editing: Signal<bool>,
    formula_draft: Signal<String>,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let can_edit = snap.effective_interaction_mode() == OfficeInteractionMode::Edit
        && doc.access_mode.allows_in_place_save();

    let mut root = view().w_full().h_full().flex_col().bg(base.canvas_bg);

    // 1. Slim `30 px` Name Box + `fx` Formula Bar.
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
        let cur_coord = active_coord.clone();
        let b_jump = Arc::clone(&bridge);
        view()
            .w(px(84.0))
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
        let cur_formula = formula_display.clone();
        let is_editing_cell = formula_editing.get();
        let b_commit = Arc::clone(&bridge);
        let sheet_idx = snap.active_sheet_index;
        let cell_for_enter = primary_cell_a1.clone();
        let b_btn = Arc::clone(&bridge);
        let cell_for_btn = primary_cell_a1;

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
                                "Double-click a cell or enter value / =FORMULA here",
                                "双击单元格或在此输入值与 =公式（按 Enter 实时重算）",
                                "連按兩下儲存格或在此輸入值與 =公式（按 Enter 即時重算）",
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
                                }
                            })
                            .on_submit(move |v: &str| {
                                formula_editing.set(false);
                                b_commit.send(OfficeUiCommand::ApplyEdits(vec![
                                    OfficeEditOperation::XlsxSetCellInput {
                                        sheet_index: sheet_idx,
                                        cell_a1: cell_for_enter.clone(),
                                        input: v.to_owned(),
                                    },
                                ]));
                            }),
                    ),
            );

        if is_editing_cell {
            f_row = f_row
                .child(primary_btn(
                    locale.tr("Apply", "确定", "確定"),
                    Some(icons::check()),
                    snap.busy,
                    22.0,
                    base,
                    move || {
                        let val = formula_draft.get_untracked();
                        formula_editing.set(false);
                        b_btn.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxSetCellInput {
                                sheet_index: sheet_idx,
                                cell_a1: cell_for_btn.clone(),
                                input: val,
                            },
                        ]));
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
                            "Select any cell or range to inspect value or formula",
                            "选择任意单元格或区域以查看数值与公式",
                            "選取任意儲存格或範圍以檢視數值與公式",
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
        let b_quote = Arc::clone(&bridge);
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

    root = root.child(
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
            .child(trailing_quick),
    );

    // 2. Virtualized 2D DataTable body with bottom floating-dock clearance.
    if let Some(vp) = snap.xlsx_viewport.as_ref() {
        if !vp.charts.is_empty() {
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
            root = root.child(chart_strip);
        }

        root = root.child(
            view()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .pb(px(FLOATING_BOTTOM_CLEARANCE_PX - 12.0))
                .child(render_viewport_data_table(
                    snap,
                    vp,
                    doc,
                    can_edit,
                    formula_editing,
                    formula_draft,
                    theme,
                    bridge,
                )),
        );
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

    root.into_element()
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

#[allow(clippy::too_many_arguments)]
fn render_viewport_data_table(
    snap: &OfficeUiSnapshot,
    vp: &OfficeSheetViewport,
    doc: &OfficeDocumentSnapshot,
    can_edit: bool,
    formula_editing: Signal<bool>,
    formula_draft: Signal<String>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let base = theme.base;
    let zoom_scale = (snap.zoom_percent.clamp(70, 200) as f32) / 100.0;
    let col_count = vp.col_count.clamp(1, 64);
    let row_count_window = vp.row_count.clamp(1, 250);
    let total_rows = vp.total_rows.max(vp.row_start + row_count_window);

    let mut cell_lookup: HashMap<(u32, u32), &vibex_core::OfficeViewportCell> =
        HashMap::with_capacity(vp.cells.len());
    let mut style_map: HashMap<(u32, u32), CellVisualStyle> =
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

    let sheet_name = vp.sheet_name.clone();
    let sheet_name_dbl = vp.sheet_name.clone();
    let sheet_index = vp.sheet_index;
    let col_start = vp.col_start;
    let row_start = vp.row_start;
    let editable_doc = doc.access_mode.allows_in_place_save();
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
    let cell_meta_dbl = Arc::clone(&cell_meta);
    let style_arc = Arc::new(style_map);

    let row_h = (27.0 * zoom_scale).clamp(22.0, 42.0);
    let font_pt = (12.0 * zoom_scale).clamp(10.5, 18.0);

    let b_sel = Arc::clone(&bridge);
    let b_dbl = Arc::clone(&bridge);
    let b_scroll = bridge;

    data_table()
        .columns(columns)
        .data(rows_builder)
        .row_count(Some(total_rows))
        .data_start(vp.row_start)
        .row_height(Points(row_h))
        .header_height(Some(Points(26.0)))
        .row_header(Some(true))
        .cell_selectable(true)
        .cell_range_selectable(true)
        .movable_columns(false)
        .resizable_columns(true)
        .font_size(Points(font_pt))
        .render_cell(move |cell: &DataTableCell| {
            let abs_col = col_start + cell.column;
            let vis = style_arc.get(&(cell.row, abs_col));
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
            formula_editing.set(false);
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
            }
        })
        .on_double_press(move |target: &DataTableTarget| {
            let (Some(r), Some(c)) = (target.row, target.column) else {
                return;
            };
            let abs_col = col_start + c;
            let a1 = format!("{}{}", col_index_to_letters(abs_col), r + 1);
            let anchor = format!("{sheet_name_dbl}!{a1}");
            let (disp, formula_or_raw) = cell_meta_dbl
                .get(&(r, abs_col))
                .cloned()
                .unwrap_or_else(|| (String::new(), None));
            let seed = formula_or_raw.clone().unwrap_or_else(|| disp.clone());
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
            let window_end = row_start.saturating_add(row_count_window);
            if range.start < row_start || range.end > window_end {
                let next_start = range.start.saturating_sub(20);
                let desired_rows = (range.end.saturating_sub(range.start) + 56).clamp(72, 160);
                let (clamped_rows, _) = clamp_xlsx_viewport_dimensions(desired_rows, col_count);
                b_scroll.send(OfficeUiCommand::SheetViewportChanged {
                    sheet_index,
                    row_start: next_start,
                    row_count: clamped_rows,
                });
            }
        })
        .w_full()
        .h_full()
        .into_element()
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
        // Soften bright pastel fills in dark mode so foreground text remains WCAG-legible.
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
