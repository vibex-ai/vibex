//! Schema, column metadata, and DDL / Parquet Thrift schema stage (`schema_stage.rs`).

use nsh_core::prelude::*;
use vibex_nsh_ui::workbench::{FLOATING_BOTTOM_CLEARANCE, SpatialWorkbenchTheme};

use crate::bridge::{DataUiSnapshot, format_human_bytes};

pub(crate) fn render_schema_stage(
    snap: &DataUiSnapshot,
    theme: SpatialWorkbenchTheme,
) -> AnyElement {
    let base = theme.base;
    let locale = snap.locale;
    let Some(doc) = snap.document.as_ref() else {
        return view().flex_1().into_element();
    };

    let mut summary_cards = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .gap(px(8.0))
        .child(meta_card(
            locale.tr("Format", "格式", "格式"),
            doc.format.label().to_string(),
            theme,
        ))
        .child(meta_card(
            locale.tr("Rows", "行数", "列數"),
            doc.total_rows.to_string(),
            theme,
        ))
        .child(meta_card(
            locale.tr("Columns", "列数", "欄數"),
            doc.columns.len().to_string(),
            theme,
        ))
        .child(meta_card(
            locale.tr("Size", "大小", "大小"),
            format_human_bytes(doc.file_size_bytes),
            theme,
        ));

    if let Some(rg) = doc.row_group_count {
        summary_cards = summary_cards.child(meta_card(
            locale.tr("Row groups", "行组数", "列群組數"),
            rg.to_string(),
            theme,
        ));
    }
    if let Some(ref comp) = doc.compression {
        summary_cards = summary_cards.child(meta_card(
            locale.tr("Compression", "压缩格式", "壓縮格式"),
            comp.clone(),
            theme,
        ));
    }
    if let Some(enc) = doc.encoding {
        summary_cards = summary_cards.child(meta_card(
            locale.tr("Encoding", "编码", "編碼"),
            crate::data_encoding_label(enc, locale).to_string(),
            theme,
        ));
    }
    if let Some(delim) = doc.delimiter {
        let label = match delim {
            ',' => locale.tr("Comma (,)", "逗号 (,)", "逗號 (,)"),
            '\t' => locale.tr("Tab (\\t)", "制表符 (\\t)", "定位字元 (\\t)"),
            ';' => locale.tr("Semicolon (;)", "分号 (;)", "分號 (;)"),
            '|' => locale.tr("Pipe (|)", "竖线 (|)", "直線 (|)"),
            _ => locale.tr("Custom", "自定义", "自訂"),
        };
        summary_cards = summary_cards.child(meta_card(
            locale.tr("Delimiter", "分隔符", "分隔符"),
            label.to_string(),
            theme,
        ));
    }

    let mut cols_table = view()
        .w_full()
        .rounded(px(10.0))
        .bg(theme.island_bg)
        .border_1()
        .border_color(theme.island_rim)
        .overflow_hidden()
        .flex_col()
        .child(
            view()
                .w_full()
                .h(px(30.0))
                .px(px(12.0))
                .bg(theme.sub_well_bg)
                .border_b_1()
                .border_color(base.divider_border)
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(header_cell("#", 34.0, theme))
                .child(
                    view().flex_1().min_w(px(80.0)).child(
                        text(locale.tr("Column", "列名", "欄位名稱"))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(base.fg_secondary),
                    ),
                )
                .child(header_cell(locale.tr("Type", "类型", "類型"), 120.0, theme))
                .child(header_cell(
                    locale.tr("Nullable", "可空", "可空"),
                    72.0,
                    theme,
                ))
                .child(header_cell(locale.tr("Key", "键", "鍵"), 56.0, theme)),
        );

    for (idx, col) in doc.columns.iter().enumerate() {
        let is_last = idx + 1 == doc.columns.len();
        let row_view = view()
            .w_full()
            .min_h(px(30.0))
            .px(px(12.0))
            .py(px(5.0))
            .when(!is_last, |el| {
                el.border_b_1().border_color(base.divider_border)
            })
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .child(
                view().w(px(34.0)).child(
                    text((col.index + 1).to_string())
                        .text_size(px(11.5))
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.fg_muted),
                ),
            )
            .child(
                view().flex_1().min_w(px(80.0)).child(
                    text(col.name.clone())
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(base.fg)
                        .truncate(),
                ),
            )
            .child(
                view().w(px(120.0)).child(
                    text(col.raw_type.clone())
                        .text_size(px(11.5))
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.fg_secondary)
                        .truncate(),
                ),
            )
            .child(
                view().w(px(72.0)).child(
                    text(if col.nullable {
                        locale.tr("Yes", "是", "是")
                    } else {
                        locale.tr("No", "否", "否")
                    })
                    .text_size(px(11.5))
                    .text_color(base.fg_muted),
                ),
            )
            .child(
                view().w(px(56.0)).child(
                    text(if col.primary_key { "PK" } else { "—" })
                        .text_size(px(11.0))
                        .font_weight(if col.primary_key {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if col.primary_key {
                            base.primary
                        } else {
                            base.fg_muted
                        }),
                ),
            );
        cols_table = cols_table.child(row_view);
    }

    let ddl_section = doc.schema_ddl.as_ref().map(|ddl| {
        view()
            .w_full()
            .rounded(px(10.0))
            .bg(theme.island_bg)
            .border_1()
            .border_color(theme.island_rim)
            .overflow_hidden()
            .flex_col()
            .child(
                view()
                    .w_full()
                    .h(px(28.0))
                    .px(px(12.0))
                    .bg(theme.sub_well_bg)
                    .border_b_1()
                    .border_color(base.divider_border)
                    .flex_row()
                    .items_center()
                    .child(
                        text(locale.tr("Schema definition", "结构定义", "結構定義"))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(base.fg_secondary),
                    ),
            )
            .child(
                view().w_full().p(px(12.0)).child(
                    text(ddl.clone())
                        .text_size(px(11.5))
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.fg),
                ),
            )
    });

    scroll()
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .child(
            view().w_full().items_center().child(
                view()
                    .w_full()
                    .max_w(px(920.0))
                    .pt(px(16.0))
                    .pb(px(FLOATING_BOTTOM_CLEARANCE + 24.0))
                    .px(px(16.0))
                    .flex_col()
                    .gap(px(14.0))
                    .child(summary_cards)
                    .child(cols_table)
                    .when_some(ddl_section, |el, ddl| el.child(ddl)),
            ),
        )
        .into_element()
}

fn meta_card(label: &str, value: String, theme: SpatialWorkbenchTheme) -> AnyElement {
    let base = theme.base;
    view()
        .min_w(px(118.0))
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(10.0))
        .bg(theme.island_bg)
        .border_1()
        .border_color(theme.island_rim)
        .flex_col()
        .gap(px(2.0))
        .child(
            text(label.to_string())
                .text_size(px(10.5))
                .text_color(base.fg_muted),
        )
        .child(
            text(value)
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(base.fg),
        )
        .into_element()
}

fn header_cell(label: &str, width: f32, theme: SpatialWorkbenchTheme) -> AnyElement {
    let base = theme.base;
    view()
        .w(px(width))
        .child(
            text(label.to_string())
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(base.fg_secondary),
        )
        .into_element()
}
