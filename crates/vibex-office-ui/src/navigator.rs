//! Floating rounded Left Structural Island (`navigator.rs`):
//! - PPTX: Real 16:9 rendered slide preview thumbnails with `P1` / `#1` review markers
//!   and `+ Add slide` footer in `Edit` mode
//! - DOCX: Clean chapter heading hierarchy (`H1–H6`), tables, and form controls
//!   (filtering out noisy body `Paragraph N` rows)
//! - XLSX / ODS: Worksheets, charts, and defined names when toggled open

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{
    OfficeDocumentSnapshot, OfficeEditOperation, OfficeFormatSummary, OfficeOutlineNode,
    OfficeOutlineNodeKind,
};
use vibex_nsh_ui::{icon_btn, icons, secondary_btn};

use crate::{
    bridge::{
        OfficeBridge, OfficeInteractionMode, OfficeRenderedPageEntry, OfficeUiCommand,
        OfficeUiSnapshot, clean_human_label,
    },
    theme::{
        FLOATING_BOTTOM_CLEARANCE_PX, FLOATING_EDGE_INSET_PX, NAVIGATOR_WIDTH_PX, OfficeTheme,
    },
};

pub fn render_navigator(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let is_editing = snap.effective_interaction_mode() == OfficeInteractionMode::Edit;

    let section_title = match &doc.summary {
        OfficeFormatSummary::Docx(_) => locale
            .tr("Chapter directory", "章节目录", "章節目錄")
            .to_owned(),
        OfficeFormatSummary::Xlsx(x) => locale.tr_fmt(
            "Sheets · {n}",
            "工作表 · {n}",
            "工作表 · {n}",
            &[("n", x.sheets.len().to_string())],
        ),
        OfficeFormatSummary::Ods(o) => locale.tr_fmt(
            "Sheets · {n}",
            "工作表 · {n}",
            "工作表 · {n}",
            &[("n", o.sheet_names.len().to_string())],
        ),
        OfficeFormatSummary::Pptx(p) => locale.tr_fmt(
            "Storyboard · {n}",
            "分镜 · {n} 页",
            "分鏡 · {n} 頁",
            &[("n", p.slide_count.to_string())],
        ),
        OfficeFormatSummary::Metafile(_) | OfficeFormatSummary::Unsupported(_) => {
            locale.tr("Structure", "结构", "結構").to_owned()
        }
    };

    let mut items_col = view().w_full().flex_col().gap(px(6.0)).p(px(8.0));

    match &doc.summary {
        OfficeFormatSummary::Pptx(pptx) => {
            for slide in &pptx.slides {
                let idx = slide.index;
                let selected = snap.active_page_or_slide == idx;
                let anchor = format!("slide-{}", idx + 1);
                let has_pending = snap.anchor_has_pending_proposal(&anchor);
                let note_num = snap.review_note_number_for_anchor(&anchor);
                let rendered_thumb = snap.rendered_pages.iter().find(|p| p.index == idx);
                let title = slide
                    .title
                    .clone()
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| {
                        locale.tr_fmt(
                            "Slide {n}",
                            "第 {n} 页",
                            "第 {n} 頁",
                            &[("n", format!("{:02}", idx + 1))],
                        )
                    });
                let b_slide = Arc::clone(&bridge);
                items_col = items_col.child(render_slide_thumbnail_card(
                    idx + 1,
                    title,
                    rendered_thumb,
                    slide.has_notes,
                    selected,
                    has_pending,
                    note_num,
                    theme,
                    move || b_slide.send(OfficeUiCommand::SelectPageOrSlide(idx)),
                ));
            }

            if is_editing {
                let next_idx = pptx.slide_count;
                let b_add = Arc::clone(&bridge);
                items_col = items_col.child(view().pt(px(4.0)).w_full().child(secondary_btn(
                    locale.tr("Add slide", "新增幻灯片", "新增投影片"),
                    Some(icons::plus()),
                    snap.busy,
                    true,
                    27.0,
                    base,
                    move || {
                        b_add.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxInsertSlide { index: next_idx },
                        ]));
                    },
                )));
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
                    None,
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
                        let note_num = snap.review_note_number_for_anchor(&node.anchor);
                        let b_node = Arc::clone(&bridge);
                        items_col = items_col.child(render_outline_row(
                            outline_node_icon(node.kind),
                            node.label.clone(),
                            node.excerpt.clone(),
                            1,
                            selected,
                            has_pending,
                            note_num,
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
                    None,
                    theme,
                    move || b_sheet.send(OfficeUiCommand::SelectSheet(idx)),
                ));
            }
        }
        _ => {
            if let Some(outline) = snap.outline.as_ref() {
                // Prefer genuine structural items (Headings, Tables, ContentControls)
                // instead of spamming every body paragraph as `Paragraph 4..30`.
                let structural: Vec<&OfficeOutlineNode> = outline
                    .items
                    .iter()
                    .filter(|n| {
                        matches!(
                            n.kind,
                            OfficeOutlineNodeKind::Heading
                                | OfficeOutlineNodeKind::Table
                                | OfficeOutlineNodeKind::ContentControl
                        )
                    })
                    .collect();

                if !structural.is_empty() {
                    for node in structural {
                        items_col = items_col.child(render_docx_outline_node(
                            snap,
                            node,
                            theme,
                            Arc::clone(&bridge),
                        ));
                    }
                } else {
                    // Fallback for flat documents without explicit heading styles:
                    // show at most 18 clean non-empty paragraph excerpts without `Paragraph N`.
                    let excerpts: Vec<&OfficeOutlineNode> = outline
                        .items
                        .iter()
                        .filter(|n| n.excerpt.as_ref().is_some_and(|e| !e.trim().is_empty()))
                        .take(18)
                        .collect();
                    if excerpts.is_empty() {
                        items_col = items_col.child(
                            view().p(px(10.0)).child(
                                text(locale.tr(
                                    "No chapter headings",
                                    "当前文档暂无章节标题",
                                    "目前文件暫無章節標題",
                                ))
                                .text_size(px(11.5))
                                .text_color(base.fg_muted),
                            ),
                        );
                    } else {
                        for node in excerpts {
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
    }

    let b_close = bridge;
    view()
        .absolute()
        .top(px(FLOATING_EDGE_INSET_PX))
        .left(px(FLOATING_EDGE_INSET_PX))
        .bottom(px(FLOATING_BOTTOM_CLEARANCE_PX - 4.0))
        .w(px(NAVIGATOR_WIDTH_PX))
        .rounded(px(14.0))
        .bg(theme.island_bg)
        .border_1()
        .border_color(theme.island_rim)
        .shadow_lg()
        .overflow_hidden()
        .flex_col()
        .child(
            view()
                .w_full()
                .h(px(34.0))
                .pl(px(12.0))
                .pr(px(6.0))
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(base.divider_border)
                .child(
                    text(section_title)
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(base.fg_secondary)
                        .truncate(),
                )
                .child(icon_btn(
                    icons::x_mark(),
                    22.0,
                    12.0,
                    base.fg_muted,
                    false,
                    base,
                    move || b_close.send(OfficeUiCommand::ToggleNavigator),
                )),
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
    let locale = snap.locale;
    let indent = node.level.unwrap_or(1).saturating_sub(1).min(3) as usize;
    let selected = snap
        .selection
        .as_ref()
        .is_some_and(|s| s.anchor == node.anchor);
    let has_pending = snap.anchor_has_pending_proposal(&node.anchor);
    let note_num = snap.review_note_number_for_anchor(&node.anchor);
    let anchor = node.anchor.clone();
    let display = if node.kind == OfficeOutlineNodeKind::Paragraph {
        node.excerpt
            .clone()
            .unwrap_or_else(|| clean_human_label(&node.label, &node.anchor, locale))
    } else {
        clean_human_label(&node.label, &node.anchor, locale)
    };
    render_outline_row(
        outline_node_icon(node.kind),
        display,
        None,
        indent,
        selected,
        has_pending,
        note_num,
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
    note_num: Option<usize>,
    theme: OfficeTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let base = theme.base;
    let bg = if selected {
        theme.selection_wash
    } else {
        rgba(0x00000000).into()
    };
    let fg = if selected {
        base.primary
    } else {
        base.fg_secondary
    };
    let pad_left = 8.0 + (indent_level as f32) * 10.0;

    let mut row = button()
        .on_press(on_press)
        .w_full()
        .min_h(px(28.0))
        .pl(px(pad_left))
        .pr(px(8.0))
        .py(px(4.0))
        .rounded(px(8.0))
        .bg(bg)
        .hover(move |s| s.bg(base.surface_hover))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(svg(icon).size(px(12.5)).flex_shrink_0().text_color(fg))
        .child(
            text(label)
                .text_size(px(12.0))
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if selected { base.fg } else { fg })
                .flex_1()
                .truncate(),
        );

    if has_pending {
        row = row.child(render_mini_marker("P", base.primary, base.primary_fg));
    } else if let Some(n) = note_num {
        row = row.child(render_mini_marker(
            &format!("#{n}"),
            base.warning,
            base.canvas_bg,
        ));
    }

    if let Some(meta) = trailing {
        row = row.child(
            text(meta)
                .text_size(px(10.5))
                .tabular_nums()
                .font_family(SharedString::from("monospace"))
                .text_color(base.fg_muted)
                .flex_shrink_0()
                .truncate(),
        );
    }
    row.into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_slide_thumbnail_card(
    number: usize,
    title: String,
    rendered_thumb: Option<&OfficeRenderedPageEntry>,
    has_notes: bool,
    selected: bool,
    has_pending: bool,
    note_num: Option<usize>,
    theme: OfficeTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let base = theme.base;
    let row_bg = if selected {
        theme.selection_wash
    } else {
        rgba(0x00000000).into()
    };
    let thumb_border = if selected {
        base.primary
    } else if has_pending {
        theme.proposal_border
    } else {
        theme.paper_border
    };

    let thumb_w = 152.0_f32;
    let thumb_h = 85.5_f32;

    let mut thumb_box = view()
        .w(px(thumb_w))
        .h(px(thumb_h))
        .relative()
        .rounded(px(6.0))
        .bg(theme.paper_surface)
        .border_1()
        .border_color(thumb_border)
        .overflow_hidden();

    if let Some(entry) = rendered_thumb {
        thumb_box = thumb_box.child(image(entry.image_src.clone()).w(px(thumb_w)).h(px(thumb_h)));
    } else {
        // Warm paper skeleton with title before raster thumbnail arrives.
        thumb_box = thumb_box.child(
            view()
                .w_full()
                .h_full()
                .p(px(8.0))
                .flex_col()
                .justify_between()
                .child(
                    view()
                        .w(px(18.0))
                        .h(px(2.5))
                        .rounded(px(1.0))
                        .bg(base.primary),
                )
                .child(
                    text(title.clone())
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(base.canvas_bg)
                        .truncate(),
                ),
        );
    }

    if has_pending {
        thumb_box = thumb_box.child(
            view()
                .absolute()
                .top(px(4.0))
                .right(px(4.0))
                .child(render_mini_marker("P", base.primary, base.primary_fg)),
        );
    } else if let Some(n) = note_num {
        thumb_box = thumb_box.child(view().absolute().top(px(4.0)).right(px(4.0)).child(
            render_mini_marker(&format!("#{n}"), base.warning, base.canvas_bg),
        ));
    } else if has_notes {
        thumb_box = thumb_box.child(
            view()
                .absolute()
                .bottom(px(4.0))
                .right(px(4.0))
                .size(px(14.0))
                .rounded(px(4.0))
                .bg(theme.island_bg)
                .flex_row()
                .items_center()
                .justify_center()
                .child(
                    svg(icons::message_square())
                        .size(px(9.0))
                        .text_color(base.fg_muted),
                ),
        );
    }

    button()
        .on_press(on_press)
        .w_full()
        .p(px(4.0))
        .rounded(px(9.0))
        .bg(row_bg)
        .hover(move |s| s.bg(base.surface_hover))
        .flex_row()
        .items_start()
        .gap(px(6.0))
        .child(
            text(format!("{number:02}"))
                .w(px(18.0))
                .pt(px(3.0))
                .text_size(px(10.5))
                .font_weight(if selected {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                })
                .tabular_nums()
                .font_family(SharedString::from("monospace"))
                .text_color(if selected {
                    base.primary
                } else {
                    base.fg_muted
                }),
        )
        .child(thumb_box)
        .into_element()
}

fn render_mini_marker(label: &str, bg: Hsla, fg: Hsla) -> AnyElement {
    view()
        .h(px(14.0))
        .px(px(4.0))
        .rounded(px(4.0))
        .bg(bg)
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .child(
            text(label.to_owned())
                .text_size(px(9.0))
                .font_weight(FontWeight::BOLD)
                .font_family(SharedString::from("monospace"))
                .text_color(fg),
        )
        .into_element()
}

fn outline_node_icon(kind: OfficeOutlineNodeKind) -> nsh_core::element::ImageSrc {
    match kind {
        OfficeOutlineNodeKind::Heading | OfficeOutlineNodeKind::Paragraph => icons::file_text(),
        OfficeOutlineNodeKind::Table | OfficeOutlineNodeKind::Sheet => icons::layers(),
        OfficeOutlineNodeKind::ContentControl => icons::check_circle(),
        OfficeOutlineNodeKind::Comment | OfficeOutlineNodeKind::SlideNotes => {
            icons::message_square()
        }
        OfficeOutlineNodeKind::DefinedName => icons::link(),
        OfficeOutlineNodeKind::Chart => icons::bar_chart(),
        OfficeOutlineNodeKind::Slide | OfficeOutlineNodeKind::Shape => icons::monitor(),
    }
}
