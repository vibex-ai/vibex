//! Virtualized `nsh_base::data_table` grid + subheader filter/edit/SQL bar (`table_stage.rs`).

use std::sync::Arc;

use nsh_base::{
    button,
    data_table::{
        DataTableAlign, DataTableCell, DataTableColumn, DataTableRows, DataTableSelection,
        DataTableStyles, data_table,
    },
    input,
    text_view::PartStyle,
};
use nsh_core::{
    element::{Style, StyleRefinement},
    prelude::*,
};
use vibex_core::{DataColumnMeta, DataSortDirection, DataSourceFormat, DataViewport};
use vibex_nsh_ui::{
    icons,
    workbench::{
        FLOATING_BOTTOM_CLEARANCE, SpatialWorkbenchTheme, WORKBENCH_SUBHEADER_H, pod_icon_btn,
        pod_text_btn,
    },
};

use crate::bridge::{DataBridge, DataUiCommand, DataUiSnapshot, DataViewMode, clamp_data_zoom};

fn part_style(build: impl FnOnce(StyleRefinement) -> StyleRefinement) -> PartStyle {
    PartStyle(Style::from(build(StyleRefinement::default())))
}

#[derive(Clone)]
struct PreparedDataGrid {
    is_sql: bool,
    row_start: u64,
    col_start: usize,
    total_rows: u32,
    row_h: f32,
    font_pt: f32,
    columns: Vec<DataTableColumn>,
    rows: DataTableRows,
    null_cells: Arc<Vec<Vec<bool>>>,
    numeric_cols: Arc<Vec<bool>>,
}

impl PartialEq for PreparedDataGrid {
    fn eq(&self, other: &Self) -> bool {
        self.is_sql == other.is_sql
            && self.row_start == other.row_start
            && self.col_start == other.col_start
            && self.total_rows == other.total_rows
            && (self.row_h - other.row_h).abs() < 0.01
            && (self.font_pt - other.font_pt).abs() < 0.01
            && Arc::ptr_eq(&self.null_cells, &other.null_cells)
            && Arc::ptr_eq(&self.numeric_cols, &other.numeric_cols)
    }
}

fn prepare_grid_from_viewport(snap: &DataUiSnapshot) -> Option<PreparedDataGrid> {
    let zoom_scale = f32::from(clamp_data_zoom(snap.zoom_percent)) / 100.0;
    let row_h = (28.0 * zoom_scale).clamp(22.0, 44.0);
    let font_pt = (12.0 * zoom_scale).clamp(10.5, 18.0);

    if snap.mode == DataViewMode::Sql {
        let res = snap.sql_result.as_ref()?;
        return Some(build_grid(
            true,
            0,
            0,
            &res.columns,
            &res.rows,
            res.row_count as u32,
            None,
            zoom_scale,
            row_h,
            font_pt,
        ));
    }

    let vp: &DataViewport = snap.viewport.as_ref()?;
    Some(build_grid(
        false,
        vp.row_start,
        vp.col_start,
        &vp.columns,
        &vp.rows,
        vp.row_count as u32,
        snap.sort,
        zoom_scale,
        row_h,
        font_pt,
    ))
}

#[allow(clippy::too_many_arguments)]
fn build_grid(
    is_sql: bool,
    row_start: u64,
    col_start: usize,
    cols_meta: &[DataColumnMeta],
    rows_data: &[Vec<vibex_core::DataCellValue>],
    row_count_window: u32,
    sort: Option<vibex_core::DataSortSpec>,
    zoom_scale: f32,
    row_h: f32,
    font_pt: f32,
) -> PreparedDataGrid {
    let col_count = cols_meta.len();
    let mut columns = Vec::with_capacity(col_count);
    let mut rows_builder = DataTableRows::new(rows_data.len());
    let mut numeric_cols = Vec::with_capacity(col_count);

    for (lc, meta) in cols_meta.iter().enumerate() {
        let abs_col = col_start + lc;
        let key = format!("d{abs_col}");
        let is_num = meta.data_type.is_numeric();
        numeric_cols.push(is_num);

        let sort_glyph = sort.and_then(|s| {
            (s.column_index == abs_col).then_some(match s.direction {
                DataSortDirection::Asc => " ↑",
                DataSortDirection::Desc => " ↓",
            })
        });
        let title = match sort_glyph {
            Some(glyph) => format!("{}{glyph}", meta.name),
            None => format!("{} · {}", meta.name, meta.data_type.short_label()),
        };

        let sample_max_chars = rows_data
            .iter()
            .take(40)
            .filter_map(|r| r.get(lc))
            .map(|c| c.display.chars().count())
            .max()
            .unwrap_or(0);
        let title_chars = title.chars().count();
        let est_width = ((sample_max_chars.max(title_chars) as f32 * 7.4 + 26.0) * zoom_scale)
            .clamp(84.0, 340.0);

        let mut col_def = DataTableColumn::default();
        col_def.key = SharedString::from(key.clone());
        col_def.title = Some(SharedString::from(title));
        col_def.width = Some(Points(est_width));
        col_def.min_width = Some(Points(64.0));
        col_def.align = if is_num {
            DataTableAlign::End
        } else {
            DataTableAlign::Start
        };
        col_def.movable = Some(false);
        columns.push(col_def);

        let col_texts: Vec<&str> = rows_data
            .iter()
            .map(|r| r.get(lc).map(|c| c.display.as_str()).unwrap_or(""))
            .collect();
        rows_builder = rows_builder.texts(&key, col_texts);
    }

    let null_cells: Vec<Vec<bool>> = rows_data
        .iter()
        .map(|r| r.iter().map(|c| c.is_null).collect())
        .collect();

    PreparedDataGrid {
        is_sql,
        row_start,
        col_start,
        total_rows: row_count_window,
        row_h,
        font_pt,
        columns,
        rows: rows_builder,
        null_cells: Arc::new(null_cells),
        numeric_cols: Arc::new(numeric_cols),
    }
}

fn build_data_table_styles(theme: SpatialWorkbenchTheme) -> DataTableStyles {
    let base = theme.base;
    let active_tint = vibex_nsh_ui::with_alpha(base.primary, if base.dark { 0.14 } else { 0.08 });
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
        s.bg(active_tint).border_2().border_color(base.primary)
    }));
    styles.cell_column_selected = Some(part_style(|s| s.bg(theme.selection_wash)));
    styles.row_selected = Some(part_style(|s| s.bg(theme.selection_wash)));
    styles.selection_fill = Some(part_style(|s| s.bg(theme.selection_wash)));
    styles.selection_outline = Some(part_style(|s| s.border_2().border_color(base.primary)));
    styles.resize_handle = Some(part_style(|s| {
        s.bg(vibex_nsh_ui::with_alpha(base.primary, 0.36))
    }));
    styles
}

pub(crate) fn render_data_subheader(
    snap: &DataUiSnapshot,
    filter_draft: Signal<String>,
    cell_edit_draft: Signal<String>,
    cell_edit_active: Signal<bool>,
    sql_draft: Signal<String>,
    theme: SpatialWorkbenchTheme,
    bridge: Arc<DataBridge>,
) -> AnyElement {
    let base = theme.base;
    let locale = snap.locale;

    if snap.mode == DataViewMode::Sql {
        let b_run = Arc::clone(&bridge);
        let b_export = Arc::clone(&bridge);
        let has_result = snap.sql_result.is_some();
        let timing_label = snap.sql_result.as_ref().map(|r| {
            let trunc = if r.truncated { "+" } else { "" };
            let rows = format!("{}{trunc}", r.row_count);
            locale.tr_fmt(
                "{rows} rows · {ms} ms",
                "{rows} 行 · {ms} ms",
                "{rows} 列 · {ms} ms",
                &[("rows", rows), ("ms", r.elapsed_ms.to_string())],
            )
        });
        return view()
            .w_full()
            .px(px(12.0))
            .py(px(6.0))
            .flex_shrink_0()
            .bg(base.canvas_bg)
            .border_b_1()
            .border_color(base.divider_border)
            .flex_col()
            .gap(px(6.0))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(140.0))
                            .h(px(28.0))
                            .px(px(8.0))
                            .rounded(px(7.0))
                            .bg(theme.sub_well_bg)
                            .border_1()
                            .border_color(base.card_border)
                            .flex_row()
                            .items_center()
                            .child(
                                input()
                                    .value(move || sql_draft.get())
                                    .placeholder(locale.tr(
                                        "SELECT * FROM table LIMIT 100",
                                        "SELECT * FROM table LIMIT 100",
                                        "SELECT * FROM table LIMIT 100",
                                    ))
                                    .placeholder_color(base.fg_muted)
                                    .caret_color(base.primary)
                                    .font_family(SharedString::from("monospace"))
                                    .text_size(px(12.0))
                                    .text_color(base.fg)
                                    .w_full()
                                    .on_change(move |v: &str| sql_draft.set(v.to_owned()))
                                    .on_submit({
                                        let b = Arc::clone(&bridge);
                                        move |v: &str| {
                                            b.send(DataUiCommand::ExecuteSql(v.to_owned()));
                                        }
                                    }),
                            ),
                    )
                    .child(
                        button()
                            .on_press(move || {
                                b_run.send(DataUiCommand::ExecuteSql(sql_draft.get_untracked()));
                            })
                            .h(px(28.0))
                            .px(px(10.0))
                            .rounded(px(7.0))
                            .bg(base.primary)
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                svg(icons::play())
                                    .size(px(12.0))
                                    .flex_shrink_0()
                                    .text_color(base.primary_fg),
                            )
                            .child(
                                text(locale.tr("Run SQL", "执行 SQL", "執行 SQL"))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(base.primary_fg),
                            ),
                    )
                    .when(has_result, |el| {
                        el.child(pod_text_btn(
                            locale.tr("Export CSV", "导出 CSV", "匯出 CSV"),
                            Some(icons::download()),
                            false,
                            false,
                            theme,
                            move || b_export.send(DataUiCommand::ExportCsv { from_sql: true }),
                        ))
                    })
                    .when_some(timing_label, |el, label| {
                        el.child(
                            text(label)
                                .text_size(px(11.0))
                                .font_family(SharedString::from("monospace"))
                                .text_color(base.fg_muted),
                        )
                    }),
            )
            .when_some(snap.sql_error.clone(), |el, err| {
                el.child(
                    view()
                        .w_full()
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(vibex_nsh_ui::with_alpha(base.danger, 0.12))
                        .border_1()
                        .border_color(vibex_nsh_ui::with_alpha(base.danger, 0.35))
                        .child(text(err).text_size(px(11.5)).text_color(base.danger)),
                )
            })
            .into_element();
    }

    let b_filter_submit = Arc::clone(&bridge);
    let b_filter_clear = Arc::clone(&bridge);
    let b_sort_clear = Arc::clone(&bridge);
    let has_filter = !snap.filter_query.trim().is_empty();
    let editable_csv = snap.document.as_ref().is_some_and(|d| d.editable);

    let sort_chip = snap.sort.map(|spec| {
        let col_name = snap
            .document
            .as_ref()
            .and_then(|d| d.columns.get(spec.column_index))
            .map(|c| c.name.as_str())
            .unwrap_or("col");
        let arrow = match spec.direction {
            DataSortDirection::Asc => "↑",
            DataSortDirection::Desc => "↓",
        };
        button()
            .on_press(move || b_sort_clear.send(DataUiCommand::ClearSort))
            .h(px(22.0))
            .px(px(7.0))
            .rounded(px(6.0))
            .bg(theme.ai_pill_bg)
            .border_1()
            .border_color(theme.ai_pill_border)
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(
                text(format!("{col_name} {arrow}"))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(base.primary),
            )
            .child(svg(icons::x_mark()).size(px(10.0)).text_color(base.primary))
    });

    // Inline CSV cell editor bar when a workspace CSV/TSV cell is selected.
    let cell_bar = if editable_csv && let Some(cell) = snap.selected_cell.clone() {
        let b_commit = Arc::clone(&bridge);
        let row = cell.row;
        let col = cell.col;
        let display_seed = cell.raw_value.clone();
        let coord_tag = format!("R{} · {}", row + 1, cell.col_name);
        Some(
            view()
                .flex_1()
                .min_w(px(160.0))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    view()
                        .px(px(6.0))
                        .h(px(22.0))
                        .rounded(px(6.0))
                        .bg(theme.sub_well_bg)
                        .flex_row()
                        .items_center()
                        .child(
                            text(coord_tag)
                                .text_size(px(10.5))
                                .font_family(SharedString::from("monospace"))
                                .text_color(base.fg_secondary),
                        ),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(100.0))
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
                                    if cell_edit_active.get() {
                                        cell_edit_draft.get()
                                    } else {
                                        display_seed.clone()
                                    }
                                })
                                .placeholder(locale.tr("Edit cell", "编辑单元格", "編輯儲存格"))
                                .placeholder_color(base.fg_muted)
                                .caret_color(base.primary)
                                .text_size(px(11.5))
                                .text_color(base.fg)
                                .w_full()
                                .on_change(move |v: &str| {
                                    cell_edit_active.set(true);
                                    cell_edit_draft.set(v.to_owned());
                                })
                                .on_key_press(move |k: &str| {
                                    if k == "Escape" {
                                        cell_edit_active.set(false);
                                    }
                                })
                                .on_submit(move |v: &str| {
                                    cell_edit_active.set(false);
                                    b_commit.send(DataUiCommand::UpdateCellValue {
                                        row,
                                        col,
                                        value: v.to_owned(),
                                    });
                                }),
                        ),
                ),
        )
    } else {
        None
    };

    view()
        .w_full()
        .h(px(WORKBENCH_SUBHEADER_H))
        .px(px(12.0))
        .flex_shrink_0()
        .bg(base.canvas_bg)
        .border_b_1()
        .border_color(base.divider_border)
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            view()
                .w(px(if snap.compact_mode { 150.0 } else { 220.0 }))
                .h(px(22.0))
                .px(px(7.0))
                .rounded(px(6.0))
                .bg(theme.sub_well_bg)
                .border_1()
                .border_color(base.card_border)
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(
                    svg(icons::search())
                        .size(px(11.5))
                        .flex_shrink_0()
                        .text_color(base.fg_muted),
                )
                .child(
                    input()
                        .value(move || filter_draft.get())
                        .placeholder(locale.tr("Filter rows", "筛选行", "篩選列"))
                        .placeholder_color(base.fg_muted)
                        .caret_color(base.primary)
                        .text_size(px(11.5))
                        .text_color(base.fg)
                        .w_full()
                        .on_change(move |v: &str| filter_draft.set(v.to_owned()))
                        .on_submit(move |v: &str| {
                            b_filter_submit.send(DataUiCommand::ApplyFilter(v.to_owned()));
                        }),
                )
                .when(has_filter, |el| {
                    el.child(pod_icon_btn(
                        icons::x_mark(),
                        false,
                        false,
                        theme,
                        move || {
                            filter_draft.set(String::new());
                            b_filter_clear.send(DataUiCommand::ApplyFilter(String::new()));
                        },
                    ))
                }),
        )
        .when_some(sort_chip, |el, chip| el.child(chip))
        .when_some(cell_bar, |el, bar| el.child(bar))
        .into_element()
}

pub(crate) fn render_persistent_table_stage(
    snapshot: Signal<Arc<DataUiSnapshot>>,
    cell_edit_active: Signal<bool>,
    bridge: Arc<DataBridge>,
) -> AnyElement {
    let prepared = computed(move || {
        let snap = snapshot.get();
        prepare_grid_from_viewport(&snap)
    });
    let has_grid = computed(move || prepared.with(|g| g.is_some()));

    view()
        .relative()
        .flex_1()
        .w_full()
        .h_full()
        .min_h(px(0.0))
        .pb(px(FLOATING_BOTTOM_CLEARANCE - 10.0))
        .child(
            when(
                move || has_grid.get(),
                move || mount_data_table(snapshot, prepared, cell_edit_active, Arc::clone(&bridge)),
            )
            .otherwise(move || {
                let snap = snapshot.get();
                let theme =
                    SpatialWorkbenchTheme::from_palette_or_mode(snap.theme_palette, snap.dark_mode);
                let base = theme.base;
                let locale = snap.locale;

                if snap.mode == DataViewMode::Sql && snap.sql_result.is_none() {
                    let hint = if snap.format() == Some(DataSourceFormat::Sqlite) {
                        locale.tr(
                            "Enter a read-only SELECT query above and press Run SQL",
                            "在上方输入只读 SELECT 查询并点击执行 SQL",
                            "在上方輸入唯讀 SELECT 查詢並點擊執行 SQL",
                        )
                    } else {
                        locale.tr(
                            "SQL queries are available for SQLite databases",
                            "仅 SQLite 数据库支持 SQL 查询",
                            "僅 SQLite 資料庫支援 SQL 查詢",
                        )
                    };
                    return view()
                        .w_full()
                        .h_full()
                        .items_center()
                        .justify_center()
                        .p(px(24.0))
                        .child(text(hint).text_size(px(12.5)).text_color(base.fg_muted))
                        .into_element();
                }

                view()
                    .w_full()
                    .h_full()
                    .items_center()
                    .justify_center()
                    .p(px(24.0))
                    .child(
                        text(locale.tr("Loading rows", "正在加载数据行", "正在載入資料列"))
                            .text_size(px(12.5))
                            .text_color(base.fg_muted),
                    )
                    .into_element()
            }),
        )
        .into_element()
}

fn mount_data_table(
    snapshot: Signal<Arc<DataUiSnapshot>>,
    prepared: Memo<Option<PreparedDataGrid>>,
    cell_edit_active: Signal<bool>,
    bridge: Arc<DataBridge>,
) -> impl IntoElement {
    let b_sel = Arc::clone(&bridge);
    let b_sort = Arc::clone(&bridge);

    data_table()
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
        .row_height(move || Points(prepared.with(|g| g.as_ref().map_or(28.0, |p| p.row_h))))
        .header_height(Some(Points(28.0)))
        .row_header(Some(true))
        .cell_selectable(true)
        .cell_range_selectable(true)
        .movable_columns(false)
        .resizable_columns(true)
        .font_size(move || Points(prepared.with(|g| g.as_ref().map_or(12.0, |p| p.font_pt))))
        .styles(move || {
            let snap = snapshot.get();
            let theme =
                SpatialWorkbenchTheme::from_palette_or_mode(snap.theme_palette, snap.dark_mode);
            build_data_table_styles(theme)
        })
        .render_cell(move |cell: &DataTableCell| {
            let snap = snapshot.get_untracked();
            let theme =
                SpatialWorkbenchTheme::from_palette_or_mode(snap.theme_palette, snap.dark_mode);
            let base = theme.base;
            let (font_pt, is_null, is_num) = prepared.with_untracked(|g| {
                if let Some(p) = g.as_ref() {
                    let null_flag = p
                        .null_cells
                        .get(cell.row as usize)
                        .and_then(|r| r.get(cell.column as usize))
                        .copied()
                        .unwrap_or(false);
                    let num_flag = p
                        .numeric_cols
                        .get(cell.column as usize)
                        .copied()
                        .unwrap_or(false);
                    (p.font_pt, null_flag, num_flag)
                } else {
                    (12.0, false, false)
                }
            });

            let mut txt = text(cell.text.clone())
                .text_size(px(font_pt))
                .text_color(if is_null { base.fg_muted } else { base.fg })
                .truncate();
            if is_null {
                txt = txt.italic();
            } else if is_num {
                txt = txt.tabular_nums();
            }

            view()
                .w_full()
                .h_full()
                .px(px(8.0))
                .flex_row()
                .items_center()
                .when(is_num && !is_null, |el| el.justify_end())
                .child(txt)
        })
        .on_selection_change(move |sel: &Option<DataTableSelection>| {
            let Some(sel) = sel else {
                return;
            };
            let Some((is_sql, row_start, col_start)) = prepared
                .with_untracked(|g| g.as_ref().map(|p| (p.is_sql, p.row_start, p.col_start)))
            else {
                return;
            };
            if is_sql {
                return;
            }
            cell_edit_active.set(false);
            if let Some(range) = sel.range {
                let r1 = row_start + u64::from(range.start.row.min(range.end.row));
                let r2 = row_start + u64::from(range.start.row.max(range.end.row));
                let c1 = col_start + (range.start.column.min(range.end.column) as usize);
                let c2 = col_start + (range.start.column.max(range.end.column) as usize);
                b_sel.send(DataUiCommand::SelectRange { r1, c1, r2, c2 });
            } else if let (Some(r), Some(c)) = (sel.row, sel.column) {
                b_sel.send(DataUiCommand::SelectCell {
                    row: row_start + u64::from(r),
                    col: col_start + (c as usize),
                });
            } else if let Some(c) = sel.column {
                // Clicking a column header toggles sort on that column.
                b_sort.send(DataUiCommand::ToggleSortColumn(col_start + (c as usize)));
            }
        })
        .w_full()
        .h_full()
}
