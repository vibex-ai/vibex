//! `26 px` footer status bar displaying current page/sheet/slide coordinates,
//! XLSX numeric selection quick stats (`Sum` / `Average` / `Count`),
//! transparent font-substitution indicator, and zoom level.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{OfficeDocumentSnapshot, OfficeFormatSummary};
use vibex_nsh_ui::icons;

use crate::{
    bridge::{OfficeBridge, OfficeUiCommand, OfficeUiSnapshot},
    theme::{OfficeTheme, STATUS_BAR_HEIGHT_PX},
};

pub fn render_status_bar(
    snap: &OfficeUiSnapshot,
    theme: OfficeTheme,
    font_anchor: &ElementRef,
    font_popover_open: Signal<bool>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;

    let mut left = view()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .min_w(px(0.0))
        .flex_1();

    if let Some(doc) = snap.document.as_ref() {
        left = left.child(
            text(summary_location_label(snap, doc))
                .text_size(px(11.0))
                .tabular_nums()
                .text_color(base.fg_secondary)
                .truncate(),
        );

        if let Some(selection) = snap.selection.as_ref() {
            left = left.child(
                text(format!("#{}", selection.anchor))
                    .text_size(px(11.0))
                    .font_family(SharedString::from("monospace"))
                    .text_color(base.primary)
                    .truncate(),
            );
        }

        if let Some(notice) = snap.status_notice.as_ref() {
            let b_dismiss = Arc::clone(&bridge);
            left = left.child(
                button()
                    .on_press(move || b_dismiss.send(OfficeUiCommand::DismissNotice))
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        text(notice.clone())
                            .text_size(px(11.0))
                            .text_color(base.fg_muted)
                            .truncate(),
                    ),
            );
        }
    }

    let mut right = view()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .flex_shrink_0();

    // XLSX multi-cell quick stats (`Sum` / `Avg` / `Count`).
    if let Some(vp) = snap.xlsx_viewport.as_ref()
        && let Some(stats) = vp.selection_stats.as_ref()
        && stats.non_empty_count > 0
    {
        let mut parts = vec![format!(
            "{}: {}",
            locale.tr("Count", "计数", "計數"),
            stats.non_empty_count
        )];
        if let Some(avg) = stats.average {
            parts.push(format!("{}: {:.2}", locale.tr("Avg", "均值", "平均"), avg));
        }
        if let Some(sum) = stats.sum {
            parts.push(format!("{}: {:.2}", locale.tr("Sum", "求和", "總和"), sum));
        }
        right = right.child(
            text(parts.join("  ·  "))
                .text_size(px(11.0))
                .tabular_nums()
                .font_family(SharedString::from("monospace"))
                .text_color(base.fg_secondary),
        );
    }

    // Transparent Font Substitution button (`Font substituted (N)`).
    if let Some(doc) = snap.document.as_ref()
        && !doc.font_substitutions.is_empty()
    {
        let count = doc.font_substitutions.len();
        let label = locale.tr_fmt(
            "Font substituted ({n})",
            "字体已度量替换 ({n})",
            "字型已度量替換 ({n})",
            &[("n", count.to_string())],
        );
        right = right.child(
            view().element_ref(font_anchor).child(
                button()
                    .on_press(move || font_popover_open.set(!font_popover_open.get_untracked()))
                    .h(px(20.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .hover(move |s| s.bg(base.surface_hover))
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        svg(icons::info())
                            .size(px(11.5))
                            .flex_shrink_0()
                            .text_color(base.fg_muted),
                    )
                    .child(
                        text(label)
                            .text_size(px(11.0))
                            .tabular_nums()
                            .text_color(base.fg_secondary),
                    ),
            ),
        );
    }

    right = right.child(
        text(format!("{}%", snap.zoom_percent))
            .text_size(px(11.0))
            .tabular_nums()
            .text_color(base.fg_muted),
    );

    view()
        .w_full()
        .h(px(STATUS_BAR_HEIGHT_PX))
        .px(px(12.0))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .bg(base.card_surface)
        .border_t_1()
        .border_color(base.divider_border)
        .child(left)
        .child(right)
        .into_element()
}

fn summary_location_label(snap: &OfficeUiSnapshot, doc: &OfficeDocumentSnapshot) -> String {
    let locale = snap.locale;
    match &doc.summary {
        OfficeFormatSummary::Docx(d) => {
            let page_total = snap.rendered_pages.len().max(1);
            let cur = (snap.active_page_or_slide + 1).min(page_total);
            locale.tr_fmt(
                "Page {cur} / {total} · {paras} paragraphs · {tables} tables",
                "第 {cur} / {total} 页 · {paras} 段落 · {tables} 表格",
                "第 {cur} / {total} 頁 · {paras} 段落 · {tables} 表格",
                &[
                    ("cur", cur.to_string()),
                    ("total", page_total.to_string()),
                    ("paras", d.body_paragraphs.to_string()),
                    ("tables", d.body_tables.to_string()),
                ],
            )
        }
        OfficeFormatSummary::Xlsx(x) => {
            let sheet_label = x
                .sheets
                .get(snap.active_sheet_index)
                .map(|s| format!("{} ({}×{})", s.name, s.total_rows, s.total_cols))
                .unwrap_or_else(|| "Sheet".to_owned());
            locale.tr_fmt(
                "{sheet} · {count} sheets",
                "{sheet} · 共 {count} 张工作表",
                "{sheet} · 共 {count} 張工作表",
                &[
                    ("sheet", sheet_label),
                    ("count", x.sheets.len().to_string()),
                ],
            )
        }
        OfficeFormatSummary::Pptx(p) => {
            let total = p.slide_count.max(1);
            let cur = (snap.active_page_or_slide + 1).min(total);
            locale.tr_fmt(
                "Slide {cur} / {total}",
                "幻灯片 {cur} / {total}",
                "投影片 {cur} / {total}",
                &[("cur", cur.to_string()), ("total", total.to_string())],
            )
        }
        OfficeFormatSummary::Metafile(m) => {
            format!("{:?} · {}×{} px", m.kind, m.width_px, m.height_px)
        }
        OfficeFormatSummary::Ods(o) => locale.tr_fmt(
            "ODS · {rows}×{cols} · {sheets} sheets",
            "ODS · {rows}×{cols} · {sheets} 张工作表",
            "ODS · {rows}×{cols} · {sheets} 張工作表",
            &[
                ("rows", o.active_sheet_rows.to_string()),
                ("cols", o.active_sheet_cols.to_string()),
                ("sheets", o.sheet_names.len().to_string()),
            ],
        ),
        OfficeFormatSummary::Unsupported(u) => u.reason_code.clone(),
    }
}
