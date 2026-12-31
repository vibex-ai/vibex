//! Collapsible left structural navigator:
//! - DOCX: Heading hierarchy, tables, content controls, and comments
//! - XLSX / ODS: Worksheets, defined names, and charts
//! - PPTX: Numbered 16:9 slide cards with titles and pending-proposal indicators

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{
    OfficeDocumentSnapshot, OfficeFormatSummary, OfficeOutlineNode, OfficeOutlineNodeKind,
};
use vibex_nsh_ui::icons;

use crate::{
    bridge::{OfficeBridge, OfficeUiCommand, OfficeUiSnapshot},
    theme::{NAVIGATOR_WIDTH_PX, OfficeTheme},
};

pub fn render_navigator(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;

    let section_title = match &doc.summary {
        OfficeFormatSummary::Docx(_) => locale.tr("Document outline", "文档大纲", "文件大綱"),
        OfficeFormatSummary::Xlsx(_) | OfficeFormatSummary::Ods(_) => {
            locale.tr("Sheets & ranges", "工作表与区域", "工作表與範圍")
        }
        OfficeFormatSummary::Pptx(_) => locale.tr("Slides", "幻灯片", "投影片"),
        OfficeFormatSummary::Metafile(_) | OfficeFormatSummary::Unsupported(_) => {
            locale.tr("Structure", "结构", "結構")
        }
    };

    let mut items_col = view().w_full().flex_col().gap(px(3.0)).p(px(8.0));

    match &doc.summary {
        OfficeFormatSummary::Pptx(pptx) => {
            for slide in &pptx.slides {
                let idx = slide.index;
                let selected = snap.active_page_or_slide == idx;
                let anchor = format!("slide-{}", idx + 1);
                let has_pending = snap.anchor_has_pending_proposal(&anchor);
                let title = slide
                    .title
                    .clone()
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| {
                        locale.tr_fmt(
                            "Slide {n}",
                            "第 {n} 页",
                            "第 {n} 頁",
                            &[("n", (idx + 1).to_string())],
                        )
                    });
                let b_slide = Arc::clone(&bridge);
                items_col = items_col.child(render_slide_nav_item(
                    idx + 1,
                    title,
                    slide.shape_count,
                    slide.has_notes,
                    selected,
                    has_pending,
                    theme,
                    move || b_slide.send(OfficeUiCommand::SelectPageOrSlide(idx)),
                ));
            }
        }
        OfficeFormatSummary::Xlsx(xlsx) => {
            for sheet in &xlsx.sheets {
                let idx = sheet.index;
                let selected = snap.active_sheet_index == idx;
                let has_pending = snap.anchor_has_pending_proposal(&format!("{}!", sheet.name));
                let meta = format!("{}×{}", sheet.total_rows, sheet.total_cols);
                let b_sheet = Arc::clone(&bridge);
                items_col = items_col.child(render_outline_row(
                    icons::layers(),
                    sheet.name.clone(),
                    Some(meta),
                    0,
                    selected,
                    has_pending,
                    theme,
                    move || b_sheet.send(OfficeUiCommand::SelectSheet(idx)),
                ));
            }
            if let Some(outline) = snap.outline.as_ref() {
                for node in &outline.items {
                    if matches!(
                        node.kind,
                        OfficeOutlineNodeKind::DefinedName | OfficeOutlineNodeKind::Chart
                    ) {
                        let anchor = node.anchor.clone();
                        let selected = snap
                            .selection
                            .as_ref()
                            .is_some_and(|s| s.anchor == node.anchor);
                        let has_pending = snap.anchor_has_pending_proposal(&node.anchor);
                        let b_node = Arc::clone(&bridge);
                        items_col = items_col.child(render_outline_row(
                            outline_node_icon(node.kind),
                            node.label.clone(),
                            node.excerpt.clone(),
                            1,
                            selected,
                            has_pending,
                            theme,
                            move || {
                                b_node.send(OfficeUiCommand::SelectOutlineAnchor(anchor.clone()))
                            },
                        ));
                    }
                }
            }
        }
        OfficeFormatSummary::Ods(ods) => {
            for (idx, name) in ods.sheet_names.iter().enumerate() {
                let selected = snap.active_sheet_index == idx;
                let b_sheet = Arc::clone(&bridge);
                items_col = items_col.child(render_outline_row(
                    icons::layers(),
                    name.clone(),
                    None,
                    0,
                    selected,
                    false,
                    theme,
                    move || b_sheet.send(OfficeUiCommand::SelectSheet(idx)),
                ));
            }
        }
        _ => {
            if let Some(outline) = snap.outline.as_ref() {
                if outline.items.is_empty() {
                    items_col = items_col.child(
                        view().p(px(12.0)).child(
                            text(locale.tr(
                                "No structural headings",
                                "暂无结构化标题",
                                "暫無結構化標題",
                            ))
                            .text_size(px(12.0))
                            .text_color(base.fg_muted),
                        ),
                    );
                } else {
                    for node in &outline.items {
                        items_col = items_col.child(render_docx_outline_node(
                            snap,
                            node,
                            theme,
                            Arc::clone(&bridge),
                        ));
                    }
                }
            }
        }
    }

    view()
        .w(px(NAVIGATOR_WIDTH_PX))
        .h_full()
        .flex_shrink_0()
        .flex_col()
        .bg(base.sidebar_bg)
        .border_r_1()
        .border_color(base.divider_border)
        .child(
            view()
                .w_full()
                .h(px(32.0))
                .px(px(12.0))
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .border_b_1()
                .border_color(base.divider_border)
                .child(
                    text(section_title)
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(base.fg_secondary)
                        .truncate(),
                ),
        )
        .child(scroll().flex_1().w_full().child(items_col))
        .into_element()
}

fn render_docx_outline_node(
    snap: &OfficeUiSnapshot,
    node: &OfficeOutlineNode,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let indent = node.level.unwrap_or(1).saturating_sub(1).min(4) as usize;
    let selected = snap
        .selection
        .as_ref()
        .is_some_and(|s| s.anchor == node.anchor);
    let has_pending = snap.anchor_has_pending_proposal(&node.anchor);
    let anchor = node.anchor.clone();
    let page_badge = node.page_or_slide.map(|p| format!("P{}", p + 1));
    render_outline_row(
        outline_node_icon(node.kind),
        node.label.clone(),
        page_badge.or_else(|| node.excerpt.clone()),
        indent,
        selected,
        has_pending,
        theme,
        move || bridge.send(OfficeUiCommand::SelectOutlineAnchor(anchor.clone())),
    )
}

#[allow(clippy::too_many_arguments)]
fn render_outline_row(
    icon: nsh_core::element::ImageSrc,
    label: String,
    trailing: Option<String>,
    indent_level: usize,
    selected: bool,
    has_pending: bool,
    theme: OfficeTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let base = theme.base;
    let bg = if selected {
        base.surface_active
    } else {
        rgba(0x00000000).into()
    };
    let fg = if selected { base.fg } else { base.fg_secondary };
    let pad_left = 8.0 + (indent_level as f32) * 10.0;

    let mut row = button()
        .on_press(on_press)
        .w_full()
        .min_h(px(28.0))
        .pl(px(pad_left))
        .pr(px(8.0))
        .py(px(4.0))
        .rounded(px(7.0))
        .bg(bg)
        .hover(move |s| s.bg(base.surface_hover))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(svg(icon).size(px(13.0)).flex_shrink_0().text_color(fg))
        .child(
            text(label)
                .text_size(px(12.0))
                .font_weight(if selected {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(fg)
                .flex_1()
                .truncate(),
        );

    if has_pending {
        row = row.child(
            view()
                .size(px(6.0))
                .rounded_full()
                .flex_shrink_0()
                .bg(base.warning),
        );
    }
    if let Some(meta) = trailing {
        row = row.child(
            text(meta)
                .text_size(px(10.5))
                .tabular_nums()
                .text_color(base.fg_muted)
                .flex_shrink_0()
                .truncate(),
        );
    }
    row.into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_slide_nav_item(
    number: usize,
    title: String,
    shape_count: usize,
    has_notes: bool,
    selected: bool,
    has_pending: bool,
    theme: OfficeTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let base = theme.base;
    let bg = if selected {
        base.surface_active
    } else {
        base.card_surface
    };
    let border = if selected {
        theme.selection_border
    } else if has_pending {
        theme.proposal_border
    } else {
        base.card_border
    };

    let mut meta_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            text(format!("{number}"))
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .tabular_nums()
                .text_color(if selected {
                    base.primary
                } else {
                    base.fg_muted
                }),
        );

    let mut badges = view().flex_row().items_center().gap(px(5.0));
    if has_pending {
        badges = badges.child(view().size(px(6.0)).rounded_full().bg(base.warning));
    }
    if has_notes {
        badges = badges.child(
            svg(icons::message_circle())
                .size(px(11.0))
                .text_color(base.fg_muted),
        );
    }
    badges = badges.child(
        text(format!("{shape_count}"))
            .text_size(px(10.5))
            .tabular_nums()
            .text_color(base.fg_muted),
    );
    meta_row = meta_row.child(badges);

    button()
        .on_press(on_press)
        .w_full()
        .p(px(8.0))
        .rounded(px(8.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .hover(move |s| s.bg(base.surface_hover))
        .flex_col()
        .gap(px(4.0))
        .child(meta_row)
        .child(
            text(title)
                .text_size(px(12.0))
                .font_weight(if selected {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(base.fg)
                .truncate(),
        )
        .into_element()
}

fn outline_node_icon(kind: OfficeOutlineNodeKind) -> nsh_core::element::ImageSrc {
    match kind {
        OfficeOutlineNodeKind::Heading | OfficeOutlineNodeKind::Paragraph => icons::file_text(),
        OfficeOutlineNodeKind::Table | OfficeOutlineNodeKind::Sheet => icons::layers(),
        OfficeOutlineNodeKind::ContentControl => icons::check_circle(),
        OfficeOutlineNodeKind::Comment | OfficeOutlineNodeKind::SlideNotes => {
            icons::message_circle()
        }
        OfficeOutlineNodeKind::DefinedName => icons::link(),
        OfficeOutlineNodeKind::Chart => icons::bar_chart(),
        OfficeOutlineNodeKind::Slide | OfficeOutlineNodeKind::Shape => icons::monitor(),
    }
}
