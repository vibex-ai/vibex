//! Zoomable paginated DOCX print-layout stage (`docx_stage.rs`).
//!
//! Renders pre-rasterized page PNGs on an elevated paper well, overlays
//! pointer-interactive hit boxes (`OfficeHitBox`) for paragraph, table-cell,
//! and content-control grounding, and surfaces the Selection Action Capsule.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{OfficeDocumentSnapshot, OfficeFormatSummary, OfficeHitBox, OfficeHitBoxKind};
use vibex_nsh_ui::{empty_state, ghost_btn, icons};

use crate::{
    bridge::{OfficeBridge, OfficeRenderedPageEntry, OfficeUiCommand, OfficeUiSnapshot},
    overlays::render_selection_capsule,
    theme::OfficeTheme,
};

#[allow(clippy::too_many_arguments)]
pub fn render_docx_stage(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    inline_edit_open: Signal<bool>,
    inline_edit_draft: Signal<String>,
    ask_agent_open: Signal<bool>,
    ask_agent_draft: Signal<String>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let scale = (snap.zoom_percent.clamp(50, 300) as f32) / 100.0;

    let mut stage_col = view().w_full().h_full().flex_col().bg(theme.stage_well_bg);

    // Optional Form-Fill banner when document contains Word Content Controls.
    if let OfficeFormatSummary::Docx(docx) = &doc.summary
        && docx.content_controls > 0
    {
        let b_toggle = Arc::clone(&bridge);
        stage_col = stage_col.child(
            view()
                .w_full()
                .h(px(30.0))
                .px(px(12.0))
                .flex_shrink_0()
                .bg(base.card_surface)
                .border_b_1()
                .border_color(base.divider_border)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(locale.tr_fmt(
                        "Structured form document · {n} fillable controls",
                        "结构化表单文档 · 含 {n} 个可填控件",
                        "結構化表單文件 · 含 {n} 個可填控制項",
                        &[("n", docx.content_controls.to_string())],
                    ))
                    .text_size(px(11.5))
                    .text_color(base.fg_secondary),
                )
                .child(ghost_btn(
                    locale.tr("Highlight fields", "高亮表单域", "醒目提示表單欄位"),
                    Some(icons::check_circle()),
                    snap.form_fill_highlight,
                    false,
                    24.0,
                    base,
                    move || b_toggle.send(OfficeUiCommand::ToggleFormFillHighlight),
                )),
        );
    }

    if let Some(selection) = snap.selection.as_ref() {
        stage_col = stage_col.child(
            view()
                .w_full()
                .px(px(16.0))
                .pt(px(10.0))
                .flex_shrink_0()
                .child(render_selection_capsule(
                    snap,
                    selection,
                    inline_edit_open,
                    inline_edit_draft,
                    ask_agent_open,
                    ask_agent_draft,
                    theme,
                    Arc::clone(&bridge),
                )),
        );
    }

    if snap.rendered_pages.is_empty() {
        return stage_col
            .child(view().flex_1().w_full().p(px(24.0)).child(empty_state(
                icons::file_text(),
                locale.tr(
                    "Rendering document pages",
                    "正在渲染文档页面",
                    "正在彩現文件頁面",
                ),
                None,
                None,
                base,
            )))
            .into_element();
    }

    let mut pages_stack = view()
        .w_full()
        .py(px(20.0))
        .px(px(20.0))
        .flex_col()
        .items_center()
        .gap(px(20.0));

    for page in snap.rendered_pages.iter() {
        pages_stack = pages_stack.child(render_docx_page_card(
            snap,
            page,
            scale,
            theme,
            Arc::clone(&bridge),
        ));
    }

    stage_col
        .child(scroll().flex_1().w_full().child(pages_stack))
        .into_element()
}

fn render_docx_page_card(
    snap: &OfficeUiSnapshot,
    page: &OfficeRenderedPageEntry,
    scale: f32,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let base = theme.base;
    let display_w = (page.page_width_pt * scale).round().max(180.0);
    let display_h = (page.page_height_pt * scale).round().max(220.0);
    let px_to_display_x = if page.width_px > 0 {
        display_w / (page.width_px as f32)
    } else {
        scale
    };
    let px_to_display_y = if page.height_px > 0 {
        display_h / (page.height_px as f32)
    } else {
        scale
    };

    let mut card = view()
        .w(px(display_w))
        .h(px(display_h))
        .relative()
        .rounded(px(4.0))
        .bg(theme.paper_surface)
        .border_1()
        .border_color(theme.paper_border)
        .shadow_md()
        .overflow_hidden()
        .child(
            image(page.image_src.clone())
                .w(px(display_w))
                .h(px(display_h)),
        );

    for hit in &page.interactive_boxes {
        card = card.child(render_hit_box_overlay(
            snap,
            hit,
            px_to_display_x,
            px_to_display_y,
            theme,
            Arc::clone(&bridge),
        ));
    }

    let page_num = page.index + 1;
    let b_focus = bridge;
    let idx = page.index;
    view()
        .flex_col()
        .items_center()
        .gap(px(6.0))
        .on_press(move |_: &PressEvent| {
            b_focus.send(OfficeUiCommand::SelectPageOrSlide(idx));
        })
        .child(card)
        .child(
            text(format!("{page_num}"))
                .text_size(px(11.0))
                .tabular_nums()
                .text_color(base.fg_muted),
        )
        .into_element()
}

pub(crate) fn render_hit_box_overlay(
    snap: &OfficeUiSnapshot,
    hit: &OfficeHitBox,
    scale_x: f32,
    scale_y: f32,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let is_selected = snap
        .selection
        .as_ref()
        .is_some_and(|s| s.anchor == hit.anchor);
    let has_pending = snap.anchor_has_pending_proposal(&hit.anchor);
    let is_highlighted_form =
        snap.form_fill_highlight && hit.kind == OfficeHitBoxKind::ContentControl;

    let (bg, border) = if is_selected {
        (theme.selection_wash, theme.selection_border)
    } else if has_pending {
        (theme.proposal_wash, theme.proposal_border)
    } else if is_highlighted_form {
        (theme.form_field_wash, theme.form_field_border)
    } else {
        (rgba(0x00000000).into(), rgba(0x00000000).into())
    };
    let hover_wash = theme.selection_wash;
    let hover_border = theme.selection_border;

    let x = (hit.x_px * scale_x).max(0.0);
    let y = (hit.y_px * scale_y).max(0.0);
    let w = (hit.width_px * scale_x).max(16.0);
    let h = (hit.height_px * scale_y).max(14.0);

    let anchor = hit.anchor.clone();
    let label = format!("{:?} · {}", hit.kind, hit.anchor);
    let editable = hit.editable;

    button()
        .on_press(move || {
            bridge.send(OfficeUiCommand::SelectAnchor {
                anchor: anchor.clone(),
                label: label.clone(),
                formula_or_raw: None,
                editable,
            });
        })
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(w))
        .h(px(h))
        .rounded(px(3.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .hover(move |s| s.bg(hover_wash).border_color(hover_border))
        .into_element()
}
