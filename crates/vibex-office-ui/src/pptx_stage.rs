//! 16:9 zoomable PPTX slide stage (`pptx_stage.rs`) with interactive shape
//! hit-boxes, slide prev/next transport, Selection Action Capsule, and
//! collapsible bottom Speaker Notes panel.

use std::sync::Arc;

use nsh_base::input;
use nsh_core::prelude::*;
use vibex_core::{OfficeDocumentSnapshot, OfficeEditOperation, OfficeFormatSummary};
use vibex_nsh_ui::{empty_state, ghost_btn, icon_btn, icons, primary_btn};

use crate::{
    bridge::{OfficeBridge, OfficeUiCommand, OfficeUiSnapshot},
    docx_stage::render_hit_box_overlay,
    overlays::render_selection_capsule,
    theme::OfficeTheme,
};

#[allow(clippy::too_many_arguments)]
pub fn render_pptx_stage(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    inline_edit_open: Signal<bool>,
    inline_edit_draft: Signal<String>,
    notes_editing: Signal<bool>,
    notes_draft: Signal<String>,
    ask_agent_open: Signal<bool>,
    ask_agent_draft: Signal<String>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let scale = (snap.zoom_percent.clamp(50, 300) as f32) / 100.0;
    let is_editable = doc.access_mode.allows_in_place_save();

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
                    inline_edit_open,
                    inline_edit_draft,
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

    // Transport & slide authoring bar under slide (`< Slide M / N >` + authoring + `Speaker notes`).
    let b_prev = Arc::clone(&bridge);
    let b_next = Arc::clone(&bridge);
    let b_notes = Arc::clone(&bridge);
    let mut transport = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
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
                notes_editing.set(false);
                b_prev.send(OfficeUiCommand::SelectPageOrSlide(
                    active_idx.saturating_sub(1),
                ));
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
            move || {
                notes_editing.set(false);
                b_next.send(OfficeUiCommand::SelectPageOrSlide(active_idx + 1));
            },
        ));

    if is_editable {
        let b_ins = Arc::clone(&bridge);
        let b_dup = Arc::clone(&bridge);
        let b_tb = Arc::clone(&bridge);
        transport = transport
            .child(ghost_btn(
                locale.tr("Add slide", "新建幻灯片", "新增投影片"),
                Some(icons::plus()),
                false,
                snap.busy,
                24.0,
                base,
                move || {
                    b_ins.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::PptxInsertSlide {
                            index: active_idx + 1,
                        },
                    ]));
                },
            ))
            .child(ghost_btn(
                locale.tr("Duplicate", "复制", "複製"),
                Some(icons::copy()),
                false,
                snap.busy,
                24.0,
                base,
                move || {
                    b_dup.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::PptxDuplicateSlide {
                            slide_index: active_idx,
                        },
                    ]));
                },
            ))
            .child(ghost_btn(
                locale.tr("Add text box", "添加文本框", "新增文字方塊"),
                Some(icons::pencil()),
                false,
                snap.busy,
                24.0,
                base,
                move || {
                    b_tb.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::PptxAddTextBox {
                            slide_index: active_idx,
                            text: "New text box".to_owned(),
                        },
                    ]));
                },
            ));
        if slide_total > 1 {
            let b_del = Arc::clone(&bridge);
            transport = transport.child(ghost_btn(
                locale.tr("Delete slide", "删除幻灯片", "刪除投影片"),
                None,
                false,
                snap.busy,
                24.0,
                base,
                move || {
                    b_del.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::PptxDeleteSlide {
                            slide_index: active_idx,
                        },
                    ]));
                },
            ));
        }
    }

    transport = transport.child(ghost_btn(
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
        let authored_notes = snap
            .outline
            .as_ref()
            .and_then(|o| {
                o.items
                    .iter()
                    .find(|n| n.anchor == notes_anchor)
                    .and_then(|n| n.excerpt.clone())
            })
            .unwrap_or_default();
        let b_quote_notes = Arc::clone(&bridge);
        let anchor_for_quote = notes_anchor.clone();

        let notes_body: AnyElement = if is_editable {
            let cur_notes = authored_notes.clone();
            let b_save_enter = Arc::clone(&bridge);
            let b_save_btn = bridge;
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_1()
                        .h(px(30.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .bg(base.field_bg(false))
                        .border_1()
                        .border_color(base.input_border)
                        .flex_row()
                        .items_center()
                        .child(
                            input()
                                .value(move || {
                                    if notes_editing.get() {
                                        notes_draft.get()
                                    } else {
                                        cur_notes.clone()
                                    }
                                })
                                .placeholder(locale.tr(
                                    "Add speaker notes for this slide",
                                    "输入当前幻灯片的演讲者备注，按 Enter 保存",
                                    "輸入目前投影片的講者備忘稿，按 Enter 儲存",
                                ))
                                .placeholder_color(base.fg_muted)
                                .caret_color(base.primary)
                                .text_size(px(12.0))
                                .text_color(base.fg)
                                .w_full()
                                .on_change(move |v: &str| {
                                    notes_editing.set(true);
                                    notes_draft.set(v.to_owned());
                                })
                                .on_key_press(move |k: &str| {
                                    if k == "Escape" {
                                        notes_editing.set(false);
                                    }
                                })
                                .on_submit(move |v: &str| {
                                    notes_editing.set(false);
                                    b_save_enter.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::PptxSetSlideNotes {
                                            slide_index: active_idx,
                                            text: v.to_owned(),
                                        },
                                    ]));
                                }),
                        ),
                )
                .child(primary_btn(
                    locale.tr("Save notes", "保存备注", "儲存備忘稿"),
                    Some(icons::check()),
                    snap.busy,
                    26.0,
                    base,
                    move || {
                        let val = if notes_editing.get_untracked() {
                            notes_draft.get_untracked()
                        } else {
                            authored_notes.clone()
                        };
                        notes_editing.set(false);
                        b_save_btn.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxSetSlideNotes {
                                slide_index: active_idx,
                                text: val,
                            },
                        ]));
                    },
                ))
                .into_element()
        } else {
            let fallback = if authored_notes.is_empty() {
                locale
                    .tr(
                        "No speaker notes on this slide.",
                        "当前幻灯片暂无演讲者备注。",
                        "目前投影片暫無講者備忘稿。",
                    )
                    .to_owned()
            } else {
                authored_notes
            };
            scroll()
                .flex_1()
                .w_full()
                .child(text(fallback).text_size(px(12.0)).text_color(base.fg))
                .into_element()
        };

        stage = stage.child(
            view()
                .w_full()
                .h(px(96.0))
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
                .child(notes_body),
        );
    }

    stage.into_element()
}
