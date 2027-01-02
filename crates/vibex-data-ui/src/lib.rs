//! Cross-platform Native Shell (`nsh`) Spatial Structured Data Workbench (`vibex-data-ui`).
//!
//! Renders `CSV`, `TSV`, read-only `SQLite`, and `Parquet` files inside both
//! Desktop GPUI (`DataWorkbenchRoot`) and Native Mobile (`render_data_workbench_with_bridge`)
//! using the shared `vibex-nsh-ui::workbench` concentric floating-island spatial shell.
//!
//! # Invariants
//! - `#![forbid(unsafe_code)]`, zero `gpui`, zero `desktop-runtime` dependencies.
//! - All colors resolve strictly through `SpatialWorkbenchTheme` across all 36 themes.
//! - Zero trailing ellipses (`…`) on any button, menu, or trigger label.

#![forbid(unsafe_code)]

pub mod bridge;
mod schema_stage;
mod table_stage;

use std::sync::Arc;

use futures_util::StreamExt as _;
use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{DataRelationKind, DataSourceFormat, FileEncoding};
use vibex_nsh_ui::{
    NshLocale, bottom_sheet_drawer, icons,
    workbench::{
        COMPACT_BREAKPOINT, LEFT_ISLAND_W, SpatialWorkbenchTheme, ai_pod_button,
        bottom_floating_dock_frame, floating_island_frame, floating_pod_shell, pod_icon_btn,
        pod_text_btn, popover_card_shell, popover_item_btn, spatial_top_bar, sub_well,
        zoom_stepper_well,
    },
};

pub use crate::bridge::{
    DATA_MAX_ZOOM, DATA_MIN_ZOOM, DATA_ZOOM_STEP, DataActiveCell, DataBridge, DataContentPhase,
    DataSelectionStats, DataUiCommand, DataUiSnapshot, DataViewMode, PtrEqArc, clamp_data_zoom,
    compute_viewport_selection_stats, format_compact_number, format_human_bytes,
};

fn use_data_bridge() -> (Arc<DataBridge>, Signal<Arc<DataUiSnapshot>>) {
    vibex_nsh_ui::use_bridge_snapshot()
}

/// Root NSH component mounted inside Desktop `CodeWorkbench` structured data tabs.
#[component]
pub fn DataWorkbenchRoot() -> impl IntoElement {
    let (bridge, snapshot) = use_data_bridge();
    mount_data_workbench_tree(bridge, snapshot)
}

/// Mounts the exact same reactive structured data workbench directly from an
/// explicit [`DataBridge`] handle (used by Native Mobile screens).
pub fn render_data_workbench_with_bridge(bridge: Arc<DataBridge>) -> AnyElement {
    let snapshot = signal(bridge.latest_snapshot());
    let mut rx = bridge.subscribe_snapshots();
    spawn(async move {
        while let Some(mut next) = rx.next().await {
            while let Ok(newer) = rx.try_recv() {
                next = newer;
            }
            snapshot.set(next);
        }
    });
    mount_data_workbench_tree(bridge, snapshot).into_element()
}

fn mount_data_workbench_tree(
    bridge: Arc<DataBridge>,
    snapshot: Signal<Arc<DataUiSnapshot>>,
) -> impl IntoElement {
    let filter_draft = signal(String::new());
    let cell_edit_draft = signal(String::new());
    let cell_edit_active = signal(false);
    let sql_draft = signal(String::new());
    let more_open = signal(false);
    let viewport_width = signal(1120.0_f32);

    // Sync initial SQL seed once when a SQLite database opens.
    effect(move || {
        let seeded = snapshot.with(|s| s.sql_query.clone());
        if !seeded.is_empty() && sql_draft.get_untracked().is_empty() {
            sql_draft.set(seeded);
        }
    });

    let effective_snap = computed(move || {
        let mut s = (*snapshot.get()).clone();
        if viewport_width.get() < COMPACT_BREAKPOINT {
            s.compact_mode = true;
        }
        Arc::new(s)
    });

    {
        let b_save = Arc::clone(&bridge);
        on_key("mod+s", move |_| b_save.send(DataUiCommand::Save));
    }
    on_key("escape", move |_| {
        if more_open.get_untracked() {
            more_open.set(false);
        }
    });

    let show_table_stage = computed(move || {
        effective_snap
            .with(|s| s.phase == DataContentPhase::Ready && s.mode != DataViewMode::Schema)
    });

    let stage_table =
        table_stage::render_persistent_table_stage(snapshot, cell_edit_active, Arc::clone(&bridge));

    view()
        .flex_1()
        .w_full()
        .h_full()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .on_layout(move |bounds: &Bounds<Points>| {
            let w = bounds.size.width.0;
            if w > 0.0 && (w - viewport_width.get_untracked()).abs() > 8.0 {
                viewport_width.set(w);
            }
        })
        .flex_col()
        .child(dynamic({
            let bridge = Arc::clone(&bridge);
            move || {
                let snap = effective_snap.get();
                let theme =
                    SpatialWorkbenchTheme::from_palette_or_mode(snap.theme_palette, snap.dark_mode);
                render_top_bar(&snap, theme, more_open, Arc::clone(&bridge))
            }
        }))
        .child(dynamic({
            let bridge = Arc::clone(&bridge);
            move || {
                let snap = effective_snap.get();
                if snap.phase != DataContentPhase::Ready || snap.mode == DataViewMode::Schema {
                    return view().h(px(0.0)).into_element();
                }
                let theme =
                    SpatialWorkbenchTheme::from_palette_or_mode(snap.theme_palette, snap.dark_mode);
                table_stage::render_data_subheader(
                    &snap,
                    filter_draft,
                    cell_edit_draft,
                    cell_edit_active,
                    sql_draft,
                    theme,
                    Arc::clone(&bridge),
                )
            }
        }))
        .child(
            view()
                .relative()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .child(
                    view()
                        .flex_1()
                        .w_full()
                        .h_full()
                        .min_h(px(0.0))
                        .style_when(move || !show_table_stage.get(), |s| s.hidden())
                        .child(stage_table),
                )
                .child(dynamic({
                    let bridge = Arc::clone(&bridge);
                    move || {
                        let snap = effective_snap.get();
                        let theme = SpatialWorkbenchTheme::from_palette_or_mode(
                            snap.theme_palette,
                            snap.dark_mode,
                        );
                        let base = theme.base;
                        let locale = snap.locale;
                        match &snap.phase {
                            DataContentPhase::Loading => view()
                                .absolute()
                                .inset(px(0.0))
                                .bg(theme.stage_well_bg)
                                .items_center()
                                .justify_center()
                                .child(
                                    text(locale.tr(
                                        "Loading structured data",
                                        "正在加载结构化数据",
                                        "正在載入結構化資料",
                                    ))
                                    .text_size(px(13.0))
                                    .text_color(base.fg_muted),
                                )
                                .into_element(),
                            DataContentPhase::Error { code, message } => {
                                let b_retry = Arc::clone(&bridge);
                                let b_open = Arc::clone(&bridge);
                                view()
                                    .absolute()
                                    .inset(px(0.0))
                                    .bg(theme.stage_well_bg)
                                    .px(px(24.0))
                                    .flex_col()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(8.0))
                                    .child(
                                        text(locale.tr(
                                            "Unable to open data file",
                                            "无法打开数据文件",
                                            "無法開啟資料檔案",
                                        ))
                                        .text_size(px(14.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(base.fg),
                                    )
                                    .child(
                                        text(format!("{code}: {message}"))
                                            .text_size(px(12.0))
                                            .text_color(base.fg_muted),
                                    )
                                    .child(
                                        view()
                                            .pt(px(6.0))
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(pod_text_btn(
                                                locale.tr("Retry", "重试", "重試"),
                                                Some(icons::refresh()),
                                                false,
                                                false,
                                                theme,
                                                move || b_retry.send(DataUiCommand::RetryLoad),
                                            ))
                                            .when(snap.system_open_available, |el| {
                                                el.child(pod_text_btn(
                                                    locale.tr(
                                                        "Open in system app",
                                                        "在系统应用中打开",
                                                        "在系統應用中開啟",
                                                    ),
                                                    Some(icons::external_link()),
                                                    false,
                                                    false,
                                                    theme,
                                                    move || {
                                                        b_open.send(DataUiCommand::OpenInSystemApp)
                                                    },
                                                ))
                                            }),
                                    )
                                    .into_element()
                            }
                            DataContentPhase::Ready => {
                                if snap.mode == DataViewMode::Schema {
                                    view()
                                        .absolute()
                                        .inset(px(0.0))
                                        .bg(theme.stage_well_bg)
                                        .child(schema_stage::render_schema_stage(&snap, theme))
                                        .into_element()
                                } else {
                                    view().w(px(0.0)).h(px(0.0)).into_element()
                                }
                            }
                        }
                    }
                }))
                .child(dynamic({
                    let bridge = Arc::clone(&bridge);
                    move || {
                        let snap = effective_snap.get();
                        if snap.phase != DataContentPhase::Ready || !snap.sidebar_open {
                            return view().w(px(0.0)).h(px(0.0)).into_element();
                        }
                        let theme = SpatialWorkbenchTheme::from_palette_or_mode(
                            snap.theme_palette,
                            snap.dark_mode,
                        );
                        render_left_island(&snap, theme, Arc::clone(&bridge))
                    }
                }))
                .child(dynamic({
                    let bridge = Arc::clone(&bridge);
                    move || {
                        let snap = effective_snap.get();
                        if snap.phase != DataContentPhase::Ready {
                            return view().w(px(0.0)).h(px(0.0)).into_element();
                        }
                        let theme = SpatialWorkbenchTheme::from_palette_or_mode(
                            snap.theme_palette,
                            snap.dark_mode,
                        );
                        render_bottom_dock(&snap, theme, Arc::clone(&bridge))
                    }
                }))
                .child(dynamic({
                    let bridge = Arc::clone(&bridge);
                    move || {
                        if !more_open.get() {
                            return view().w(px(0.0)).h(px(0.0)).into_element();
                        }
                        let snap = effective_snap.get();
                        let theme = SpatialWorkbenchTheme::from_palette_or_mode(
                            snap.theme_palette,
                            snap.dark_mode,
                        );
                        render_more_popover(&snap, theme, more_open, Arc::clone(&bridge))
                    }
                }))
                .child(dynamic({
                    let bridge = Arc::clone(&bridge);
                    move || {
                        let snap = effective_snap.get();
                        let Some(notice) = snap.notice.clone() else {
                            return view().w(px(0.0)).h(px(0.0)).into_element();
                        };
                        let theme = SpatialWorkbenchTheme::from_palette_or_mode(
                            snap.theme_palette,
                            snap.dark_mode,
                        );
                        let base = theme.base;
                        let b_dismiss = Arc::clone(&bridge);
                        view()
                            .absolute()
                            .top(px(10.0))
                            .right(px(12.0))
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(9.0))
                            .bg(theme.island_bg)
                            .border_1()
                            .border_color(theme.island_rim)
                            .shadow_lg()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(text(notice).text_size(px(11.5)).text_color(base.fg))
                            .child(pod_icon_btn(
                                icons::x_mark(),
                                false,
                                false,
                                theme,
                                move || b_dismiss.send(DataUiCommand::DismissNotice),
                            ))
                            .into_element()
                    }
                })),
        )
}

fn render_top_bar(
    snap: &DataUiSnapshot,
    theme: SpatialWorkbenchTheme,
    more_open: Signal<bool>,
    bridge: Arc<DataBridge>,
) -> AnyElement {
    let base = theme.base;
    let locale = snap.locale;
    let doc = snap.document.as_ref();
    let format = doc.map(|d| d.format);
    let dirty = doc.is_some_and(|d| d.dirty);
    let editable = doc.is_some_and(|d| d.editable);

    let b_sidebar = Arc::clone(&bridge);
    let left = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(pod_icon_btn(
            icons::panel_left(),
            snap.sidebar_open,
            snap.phase != DataContentPhase::Ready,
            theme,
            move || b_sidebar.send(DataUiCommand::ToggleSidebar),
        ))
        .when_some(format, |el, fmt| {
            el.child(
                view()
                    .px(px(6.0))
                    .h(px(20.0))
                    .rounded(px(6.0))
                    .bg(theme.sub_well_bg)
                    .flex_row()
                    .items_center()
                    .child(
                        text(fmt.label())
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(base.fg_secondary),
                    ),
            )
        })
        .child(
            text(snap.display_title.clone())
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(base.fg)
                .truncate(),
        )
        .when(dirty, |el| {
            el.child(
                view()
                    .w(px(6.0))
                    .h(px(6.0))
                    .rounded(px(99.0))
                    .bg(base.warning),
            )
        });

    let center: AnyElement = if let Some(fmt) = format {
        let mut pill = sub_well(theme);
        let b_data = Arc::clone(&bridge);
        pill = pill.child(pod_text_btn(
            if fmt.supports_source_toggle() {
                locale.tr("Table", "表格", "表格")
            } else {
                locale.tr("Data", "数据", "資料")
            },
            None,
            snap.mode == DataViewMode::Data,
            false,
            theme,
            move || b_data.send(DataUiCommand::SetMode(DataViewMode::Data)),
        ));

        let b_schema = Arc::clone(&bridge);
        pill = pill.child(pod_text_btn(
            locale.tr("Schema", "结构", "結構"),
            None,
            snap.mode == DataViewMode::Schema,
            false,
            theme,
            move || b_schema.send(DataUiCommand::SetMode(DataViewMode::Schema)),
        ));

        if fmt.supports_sql() {
            let b_sql = Arc::clone(&bridge);
            pill = pill.child(pod_text_btn(
                "SQL",
                None,
                snap.mode == DataViewMode::Sql,
                false,
                theme,
                move || b_sql.send(DataUiCommand::SetMode(DataViewMode::Sql)),
            ));
        }

        if fmt.supports_source_toggle() && !snap.compact_mode {
            let b_src = Arc::clone(&bridge);
            pill = pill.child(pod_text_btn(
                locale.tr("Source", "源码", "原始碼"),
                None,
                false,
                false,
                theme,
                move || b_src.send(DataUiCommand::SwitchToSource),
            ));
        }

        pill.into_element()
    } else {
        view().into_element()
    };

    let b_export = Arc::clone(&bridge);
    let b_save = Arc::clone(&bridge);
    let right = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(6.0))
        .when(
            !snap.compact_mode && snap.phase == DataContentPhase::Ready,
            |el| {
                el.child(pod_text_btn(
                    locale.tr("Export CSV", "导出 CSV", "匯出 CSV"),
                    Some(icons::download()),
                    false,
                    false,
                    theme,
                    move || b_export.send(DataUiCommand::ExportCsv { from_sql: false }),
                ))
            },
        )
        .when(editable && dirty, |el| {
            el.child(
                button()
                    .on_press(move || b_save.send(DataUiCommand::Save))
                    .h(px(26.0))
                    .px(px(10.0))
                    .rounded(px(7.0))
                    .bg(base.primary)
                    .flex_row()
                    .items_center()
                    .child(
                        text(locale.tr("Save", "保存", "儲存"))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(base.primary_fg),
                    ),
            )
        })
        .child(pod_icon_btn(
            icons::more_horizontal(),
            more_open.get(),
            false,
            theme,
            move || more_open.set(!more_open.get_untracked()),
        ));

    spatial_top_bar(left, center, right, theme)
}

fn render_left_island(
    snap: &DataUiSnapshot,
    theme: SpatialWorkbenchTheme,
    bridge: Arc<DataBridge>,
) -> AnyElement {
    let base = theme.base;
    let locale = snap.locale;
    let Some(doc) = snap.document.as_ref() else {
        return view().into_element();
    };

    let is_sqlite = doc.format == DataSourceFormat::Sqlite;
    let title = if is_sqlite {
        locale.tr("Tables & Views", "表与视图", "資料表與檢視")
    } else {
        locale.tr("Columns", "列结构", "欄位結構")
    };

    let mut list = view().w_full().flex_col().gap(px(2.0));
    if is_sqlite {
        for rel in &doc.relations {
            let active = rel.name == doc.active_relation;
            let rel_name = rel.name.clone();
            let b_rel = Arc::clone(&bridge);
            let badge = match rel.kind {
                DataRelationKind::View => "VIEW".to_string(),
                _ => rel
                    .row_count
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "—".to_string()),
            };
            list = list.child(
                button()
                    .on_press(move || b_rel.send(DataUiCommand::SelectRelation(rel_name.clone())))
                    .w_full()
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(7.0))
                    .when(active, |el| el.bg(theme.selection_wash))
                    .hover(move |s| s.bg(base.surface_hover))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                svg(icons::database())
                                    .size(px(12.0))
                                    .flex_shrink_0()
                                    .text_color(if active { base.primary } else { base.fg_muted }),
                            )
                            .child(
                                text(rel.name.clone())
                                    .text_size(px(11.5))
                                    .font_weight(if active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if active { base.primary } else { base.fg })
                                    .truncate(),
                            ),
                    )
                    .child(
                        text(badge)
                            .text_size(px(10.5))
                            .font_family(SharedString::from("monospace"))
                            .text_color(base.fg_muted),
                    ),
            );
        }
    } else {
        for col in &doc.columns {
            let col_idx = col.index;
            let b_col = Arc::clone(&bridge);
            list = list.child(
                button()
                    .on_press(move || b_col.send(DataUiCommand::ToggleSortColumn(col_idx)))
                    .w_full()
                    .h(px(26.0))
                    .px(px(8.0))
                    .rounded(px(7.0))
                    .hover(move |s| s.bg(base.surface_hover))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        text(col.name.clone())
                            .text_size(px(11.5))
                            .text_color(base.fg)
                            .truncate(),
                    )
                    .child(
                        text(col.data_type.short_label())
                            .text_size(px(10.0))
                            .font_family(SharedString::from("monospace"))
                            .text_color(base.fg_muted),
                    ),
            );
        }
    }

    let b_close = Arc::clone(&bridge);
    if snap.compact_mode {
        return bottom_sheet_drawer(
            title,
            None,
            340.0,
            scroll().max_h(px(280.0)).child(list).into_element(),
            None,
            base,
            move || b_close.send(DataUiCommand::ToggleSidebar),
        );
    }

    floating_island_frame(true, LEFT_ISLAND_W, title, list, theme, move || {
        b_close.send(DataUiCommand::ToggleSidebar)
    })
}

fn render_bottom_dock(
    snap: &DataUiSnapshot,
    theme: SpatialWorkbenchTheme,
    bridge: Arc<DataBridge>,
) -> AnyElement {
    let base = theme.base;
    let locale = snap.locale;

    let (page_label, prev_disabled, next_disabled) = if let Some(vp) = snap.viewport.as_ref() {
        let total = vp.filtered_total_rows;
        if total == 0 || vp.row_count == 0 {
            ("0 / 0".to_string(), true, true)
        } else {
            let from = vp.row_start + 1;
            let to = vp.row_start + (vp.row_count as u64);
            (
                format!("{from}–{to} / {total}"),
                vp.row_start == 0,
                to >= total,
            )
        }
    } else {
        ("—".to_string(), true, true)
    };

    let stats_text = snap.selection_stats.as_ref().and_then(|st| {
        if let (Some(sum), Some(avg)) = (st.sum, st.average) {
            Some(locale.tr_fmt(
                "Σ {sum} · Avg {avg} · Cnt {count}",
                "Σ {sum} · 均值 {avg} · 计数 {count}",
                "Σ {sum} · 均值 {avg} · 計數 {count}",
                &[
                    ("sum", format_compact_number(sum)),
                    ("avg", format_compact_number(avg)),
                    ("count", st.count.to_string()),
                ],
            ))
        } else if st.count > 0 {
            Some(locale.tr_fmt(
                "Cnt {count}",
                "计数 {count}",
                "計數 {count}",
                &[("count", st.count.to_string())],
            ))
        } else {
            None
        }
    });

    let b_prev = Arc::clone(&bridge);
    let b_next = Arc::clone(&bridge);
    let left_pod = floating_pod_shell(theme)
        .child(
            sub_well(theme)
                .child(pod_icon_btn(
                    icons::chevron_left(),
                    false,
                    prev_disabled,
                    theme,
                    move || b_prev.send(DataUiCommand::StepPage { forward: false }),
                ))
                .child(
                    view().px(px(6.0)).child(
                        text(page_label)
                            .text_size(px(11.0))
                            .font_family(SharedString::from("monospace"))
                            .text_color(base.fg),
                    ),
                )
                .child(pod_icon_btn(
                    icons::chevron_right(),
                    false,
                    next_disabled,
                    theme,
                    move || b_next.send(DataUiCommand::StepPage { forward: true }),
                )),
        )
        .when(!snap.compact_mode && stats_text.is_some(), |el| {
            el.child(
                view().px(px(4.0)).child(
                    text(stats_text.unwrap_or_default())
                        .text_size(px(11.0))
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.fg_secondary),
                ),
            )
        });

    let b_quote = Arc::clone(&bridge);
    let center_pod = floating_pod_shell(theme).child(ai_pod_button(
        locale.tr("Quote", "引用", "引用"),
        false,
        theme,
        move || b_quote.send(DataUiCommand::QuoteSelectionToChat),
    ));

    let badge_meta = snap.document.as_ref().and_then(|d| {
        if let Some(comp) = d.compression.as_deref() {
            Some(comp.to_string())
        } else if let Some(enc) = d.encoding {
            Some(data_encoding_label(enc, locale).to_string())
        } else if !d.editable {
            Some(locale.tr("Read-only", "只读", "唯讀").to_string())
        } else {
            None
        }
    });

    let zoom = clamp_data_zoom(snap.zoom_percent);
    let b_zout = Arc::clone(&bridge);
    let b_zreset = Arc::clone(&bridge);
    let b_zin = Arc::clone(&bridge);
    let right_pod = floating_pod_shell(theme)
        .when(!snap.compact_mode && badge_meta.is_some(), |el| {
            el.child(
                view().px(px(6.0)).child(
                    text(badge_meta.unwrap_or_default())
                        .text_size(px(10.5))
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.fg_muted),
                ),
            )
        })
        .child(zoom_stepper_well(
            zoom,
            DATA_MIN_ZOOM,
            DATA_MAX_ZOOM,
            locale,
            theme,
            move || {
                b_zout.send(DataUiCommand::SetZoomPercent(
                    zoom.saturating_sub(DATA_ZOOM_STEP),
                ))
            },
            move || b_zreset.send(DataUiCommand::ResetZoom),
            move || {
                b_zin.send(DataUiCommand::SetZoomPercent(
                    zoom.saturating_add(DATA_ZOOM_STEP),
                ))
            },
        ));

    bottom_floating_dock_frame(left_pod, center_pod, right_pod)
}

fn render_more_popover(
    snap: &DataUiSnapshot,
    theme: SpatialWorkbenchTheme,
    more_open: Signal<bool>,
    bridge: Arc<DataBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let is_csv_family = snap
        .format()
        .is_some_and(|f| matches!(f, DataSourceFormat::Csv | DataSourceFormat::Tsv));

    let mut card = popover_card_shell(210.0, theme);

    if is_csv_family {
        let b_hdr = Arc::clone(&bridge);
        let has_header = snap.document.as_ref().is_some_and(|d| d.has_header);
        card = card.child(popover_item_btn(
            if has_header {
                locale.tr("First row is data", "首行作为数据", "首列作為資料")
            } else {
                locale.tr("First row is header", "首行作为表头", "首列作為標題")
            },
            theme,
            move || {
                more_open.set(false);
                b_hdr.send(DataUiCommand::ToggleHasHeader);
            },
        ));

        for (delim, label) in [
            (
                ',',
                locale.tr(
                    "Delimiter: Comma (,)",
                    "分隔符：逗号 (,)",
                    "分隔符：逗號 (,)",
                ),
            ),
            (
                '\t',
                locale.tr(
                    "Delimiter: Tab (\\t)",
                    "分隔符：制表符 (\\t)",
                    "分隔符：定位字元 (\\t)",
                ),
            ),
            (
                ';',
                locale.tr(
                    "Delimiter: Semicolon (;)",
                    "分隔符：分号 (;)",
                    "分隔符：分號 (;)",
                ),
            ),
            (
                '|',
                locale.tr(
                    "Delimiter: Pipe (|)",
                    "分隔符：竖线 (|)",
                    "分隔符：直線 (|)",
                ),
            ),
        ] {
            let b_d = Arc::clone(&bridge);
            card = card.child(popover_item_btn(label, theme, move || {
                more_open.set(false);
                b_d.send(DataUiCommand::SetDelimiter(delim));
            }));
        }
    }

    let b_export = Arc::clone(&bridge);
    let export_from_sql = snap.mode == DataViewMode::Sql && snap.sql_result.is_some();
    card = card.child(popover_item_btn(
        locale.tr("Export CSV", "导出 CSV", "匯出 CSV"),
        theme,
        move || {
            more_open.set(false);
            b_export.send(DataUiCommand::ExportCsv {
                from_sql: export_from_sql,
            });
        },
    ));

    if snap.system_open_available {
        let b_open = Arc::clone(&bridge);
        card = card.child(popover_item_btn(
            locale.tr("Open in system app", "在系统应用中打开", "在系統應用中開啟"),
            theme,
            move || {
                more_open.set(false);
                b_open.send(DataUiCommand::OpenInSystemApp);
            },
        ));
    }

    view()
        .absolute()
        .top(px(6.0))
        .right(px(12.0))
        .child(card)
        .into_element()
}

pub(crate) fn data_encoding_label(enc: FileEncoding, locale: NshLocale) -> &'static str {
    match enc {
        FileEncoding::Utf8 => "UTF-8",
        FileEncoding::Utf8Bom => "UTF-8 BOM",
        FileEncoding::Utf16Le => "UTF-16 LE",
        FileEncoding::Utf16Be => "UTF-16 BE",
        FileEncoding::Gb18030 => "GB18030",
        FileEncoding::Big5 => "Big5",
        FileEncoding::ShiftJis => "Shift-JIS",
        FileEncoding::EucKr => "EUC-KR",
        FileEncoding::Windows1252 => "Windows-1252",
        FileEncoding::Latin1 => "Latin-1",
        FileEncoding::Binary => locale.tr("Binary", "二进制", "二進位"),
    }
}
