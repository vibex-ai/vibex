//! 16:9 zoomable PPTX slide stage (`pptx_stage.rs`) with interactive shape
//! hit-boxes, slide prev/next transport, Selection Action Capsule, and
//! collapsible bottom Speaker Notes panel.

use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_core::{OfficeDocumentSnapshot, OfficeFormatSummary};
use vibex_nsh_ui::{empty_state, ghost_btn, icon_btn, icons};

use crate::{
    bridge::{OfficeBridge, OfficeUiCommand, OfficeUiSnapshot},
    docx_stage::render_hit_box_overlay,
    overlays::render_selection_capsule,
    theme::OfficeTheme,
};

pub fn render_pptx_stage(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    ask_agent_open: Signal<bool>,
    ask_agent_draft: Signal<String>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let scale = (snap.zoom_percent.clamp(50, 300) as f32) / 100.0;

    let slide_total = match &doc.summary {
        OfficeFormatSummary::Pptx(p) => p.slide_count,
        _ => snap.rendered_pages.len(),
    };

    let mut stage = view().w_full().h_full().flex_col().bg(theme.stage_well_bg);

    if let Some(selection) = snap.selection.as_ref() {
        stage = stage.child(
            view()
                .w_full()
                .px(px(16.0))
                .pt(px(10.0))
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

    let active_idx = snap.active_page_or_slide;
    let active_page = snap
        .rendered_pages
        .iter()
        .find(|p| p.index == active_idx)
        .or_else(|| snap.rendered_pages.first());

    let Some(slide_entry) = active_page else {
        return stage
            .child(view().flex_1().w_full().p(px(24.0)).child(empty_state(
                icons::monitor(),
                locale.tr("Rendering slide", "正在渲染幻灯片", "正在彩現投影片"),
                None,
                None,
                base,
            )))
            .into_element();
    };

    let display_w = (slide_entry.page_width_pt * scale).round().max(240.0);
    let display_h = (slide_entry.page_height_pt * scale).round().max(135.0);
    let scale_x = if slide_entry.width_px > 0 {
        display_w / (slide_entry.width_px as f32)
    } else {
        scale
    };
    let scale_y = if slide_entry.height_px > 0 {
        display_h / (slide_entry.height_px as f32)
    } else {
        scale
    };

    let mut slide_card = view()
        .w(px(display_w))
        .h(px(display_h))
        .relative()
        .rounded(px(6.0))
        .bg(theme.paper_surface)
        .border_1()
        .border_color(theme.paper_border)
        .shadow_lg()
        .overflow_hidden()
        .child(
            image(slide_entry.image_src.clone())
                .w(px(display_w))
                .h(px(display_h)),
        );

    for hit in &slide_entry.interactive_boxes {
        slide_card = slide_card.child(render_hit_box_overlay(
            snap,
            hit,
            scale_x,
            scale_y,
            theme,
            Arc::clone(&bridge),
        ));
    }

    // Transport bar under slide (`< Slide M / N >` + `Speaker notes` toggle).
    let b_prev = Arc::clone(&bridge);
    let b_next = Arc::clone(&bridge);
    let b_notes = Arc::clone(&bridge);
    let transport = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(8.0))
        .bg(base.card_surface)
        .border_1()
        .border_color(base.card_border)
        .child(icon_btn(
            icons::chevron_left(),
            24.0,
            13.0,
            base.fg_secondary,
            active_idx == 0,
            base,
            move || {
                b_prev.send(OfficeUiCommand::SelectPageOrSlide(
                    active_idx.saturating_sub(1),
                ))
            },
        ))
        .child(
            text(format!("{} / {}", active_idx + 1, slide_total.max(1)))
                .text_size(px(11.5))
                .tabular_nums()
                .text_color(base.fg_secondary),
        )
        .child(icon_btn(
            icons::chevron_right(),
            24.0,
            13.0,
            base.fg_secondary,
            active_idx + 1 >= slide_total,
            base,
            move || b_next.send(OfficeUiCommand::SelectPageOrSlide(active_idx + 1)),
        ))
        .child(ghost_btn(
            locale.tr("Speaker notes", "演讲者备注", "講者備忘稿"),
            Some(icons::message_circle()),
            snap.speaker_notes_open,
            false,
            24.0,
            base,
            move || b_notes.send(OfficeUiCommand::ToggleSpeakerNotes),
        ));

    stage = stage.child(
        scroll().flex_1().w_full().child(
            view()
                .w_full()
                .p(px(24.0))
                .flex_col()
                .items_center()
                .gap(px(16.0))
                .child(slide_card)
                .child(transport),
        ),
    );

    if snap.speaker_notes_open {
        let notes_anchor = format!("slide-{}/notes", active_idx + 1);
        let notes_excerpt = snap
            .outline
            .as_ref()
            .and_then(|o| {
                o.items
                    .iter()
                    .find(|n| n.anchor == notes_anchor)
                    .and_then(|n| n.excerpt.clone())
            })
            .unwrap_or_else(|| {
                locale
                    .tr(
                        "No speaker notes on this slide.",
                        "当前幻灯片暂无演讲者备注。",
                        "目前投影片暫無講者備忘稿。",
                    )
                    .to_owned()
            });
        let b_quote_notes = bridge;
        let anchor_for_quote = notes_anchor.clone();
        stage = stage.child(
            view()
                .w_full()
                .h(px(108.0))
                .px(px(16.0))
                .py(px(10.0))
                .flex_shrink_0()
                .bg(base.card_surface)
                .border_t_1()
                .border_color(base.divider_border)
                .flex_col()
                .gap(px(6.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr("Speaker notes", "演讲者备注", "講者備忘稿"))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(base.fg_secondary),
                        )
                        .child(ghost_btn(
                            locale.tr("Quote to chat", "引用到对话", "引用到對話"),
                            Some(icons::message_circle()),
                            false,
                            false,
                            22.0,
                            base,
                            move || {
                                b_quote_notes.send(OfficeUiCommand::QuoteSelectionToChat {
                                    anchor: anchor_for_quote.clone(),
                                });
                            },
                        )),
                )
                .child(
                    scroll()
                        .flex_1()
                        .w_full()
                        .child(text(notes_excerpt).text_size(px(12.0)).text_color(base.fg)),
                ),
        );
    }

    stage.into_element()
}
