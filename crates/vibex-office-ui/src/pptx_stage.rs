//! Spatial 16:9 persistent PPTX stage (`pptx_stage.rs`) supporting 3 modes:
//! - `SingleSlide`: Persistent `Scroll` stage with constant headroom (`0 px`
//!   jump on selection), direct drag-move & interactive 8-handle resize
//!   (`PptxTransformShape`), double-click coordinate-aligned multiline text
//!   editing, target-anchored floating object bar, and floating Speaker Notes.
//! - `SlideWall`: Persistent `Scroll` responsive visual storyboard grid.
//! - `Presentation`: Full-stage distraction-free presentation playback.

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    OfficeDocumentSnapshot, OfficeEditOperation, OfficeEngineFamily, OfficeFormatSummary,
    OfficeHitBox,
};
use vibex_nsh_ui::{empty_state, icon_btn, icons, primary_btn, secondary_btn};

use crate::{
    bridge::{
        OfficeBridge, OfficeInteractionMode, OfficePptxViewLayout, OfficeRenderedPageEntry,
        OfficeUiCommand, OfficeUiSnapshot, clean_human_label,
    },
    docx_stage::{flow_review_badge, mini_bar_btn},
    overlays::build_anchor_text_edit_op,
    theme::{
        FLOATING_BOTTOM_CLEARANCE_PX, NAVIGATOR_WIDTH_PX, OfficeTheme, REVIEW_DRAWER_WIDTH_PX,
    },
};

#[allow(clippy::too_many_arguments)]
pub fn render_persistent_pptx_single_stage(
    effective_snap: Memo<Arc<OfficeUiSnapshot>>,
    inline_edit_open: Signal<bool>,
    inline_edit_draft: Signal<String>,
    notes_editing: Signal<bool>,
    notes_draft: Signal<String>,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let h_scroll_ref = element_ref();
    let last_h_scroll_serial = signal(0_u64);
    {
        let h_ref = h_scroll_ref;
        effect(move || {
            if let Some((serial, dx)) = effective_snap.with(|s| s.h_scroll_request)
                && serial > last_h_scroll_serial.get_untracked()
            {
                last_h_scroll_serial.set(serial);
                h_ref.scroll_by(Point {
                    x: Points(dx),
                    y: Points::ZERO,
                });
            }
        });
    }

    view()
        .w_full()
        .h_full()
        .bg(move || OfficeTheme::from_snapshot(&effective_snap.get()).stage_well_bg)
        .child(
            scroll().w_full().h_full().child(
                scroll()
                    .horizontal()
                    .element_ref(&h_scroll_ref)
                    .w_full()
                    .child(dynamic(move || {
                        let snap = effective_snap.get();
                        let Some(doc) = snap.document.as_ref() else {
                            return view().w_full().into_element();
                        };
                        let theme = OfficeTheme::from_snapshot(&snap);
                        render_single_slide_inner(
                            &snap,
                            doc,
                            inline_edit_open,
                            inline_edit_draft,
                            notes_editing,
                            notes_draft,
                            ai_popover_open,
                            note_popover_open,
                            theme,
                            Arc::clone(&bridge),
                        )
                    })),
            ),
        )
        .into_element()
}

pub fn render_persistent_pptx_wall_stage(
    effective_snap: Memo<Arc<OfficeUiSnapshot>>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let last_revealed_serial = signal(0_u64);
    view()
        .w_full()
        .h_full()
        .bg(move || OfficeTheme::from_snapshot(&effective_snap.get()).stage_well_bg)
        .child(scroll().w_full().h_full().child(dynamic(move || {
            let snap = effective_snap.get();
            let Some(doc) = snap.document.as_ref() else {
                return view().w_full().into_element();
            };
            let theme = OfficeTheme::from_snapshot(&snap);
            render_slide_wall_inner(&snap, doc, last_revealed_serial, theme, Arc::clone(&bridge))
        })))
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_single_slide_inner(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    inline_edit_open: Signal<bool>,
    inline_edit_draft: Signal<String>,
    notes_editing: Signal<bool>,
    notes_draft: Signal<String>,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let scale = (snap.zoom_percent.clamp(50, 300) as f32) / 100.0;
    let mode = snap.effective_interaction_mode();
    let can_edit = mode == OfficeInteractionMode::Edit && doc.access_mode.allows_in_place_save();

    let left_pad = if snap.navigator_open && !snap.compact_mode {
        NAVIGATOR_WIDTH_PX + 28.0
    } else {
        24.0
    };
    let right_pad = if snap.review_drawer_open && !snap.compact_mode {
        REVIEW_DRAWER_WIDTH_PX + 28.0
    } else {
        24.0
    };

    let active_idx = snap.active_page_or_slide;
    let active_page = snap
        .rendered_pages
        .iter()
        .find(|p| p.index == active_idx)
        .or_else(|| snap.rendered_pages.first());

    let Some(slide_entry) = active_page else {
        return view()
            .w_full()
            .p(px(24.0))
            .child(empty_state(
                icons::monitor(),
                locale.tr(
                    "Rendering slide",
                    "正在渲染幻灯片画布",
                    "正在彩現投影片畫布",
                ),
                None,
                None,
                base,
            ))
            .into_element();
    };

    let page_w_pt = slide_entry.page_width_pt.max(100.0);
    let page_h_pt = slide_entry.page_height_pt.max(75.0);
    let display_w = (page_w_pt * scale).round().max(260.0);
    let display_h = (page_h_pt * scale).round().max(146.0);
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
    let display_to_pt_x = page_w_pt / display_w;
    let display_to_pt_y = page_h_pt / display_h;

    let selected_hit: Option<&OfficeHitBox> = snap.selection.as_ref().and_then(|sel| {
        slide_entry
            .interactive_boxes
            .iter()
            .find(|h| h.anchor == sel.anchor)
    });

    let b_bg_clear = Arc::clone(&bridge);
    let mut slide_card = view()
        .w(px(display_w))
        .h(px(display_h))
        .relative()
        .rounded(px(8.0))
        .bg(theme.paper_surface)
        .border_1()
        .border_color(theme.paper_border)
        .shadow_lg()
        .overflow_hidden()
        .on_press(move |_: &PressEvent| {
            inline_edit_open.set(false);
            b_bg_clear.send(OfficeUiCommand::ClearSelection);
        })
        .child(
            image(slide_entry.image_src.clone())
                .w(px(display_w))
                .h(px(display_h)),
        );

    for hit in &slide_entry.interactive_boxes {
        slide_card = slide_card.child(render_interactive_slide_shape(
            snap,
            active_idx,
            hit,
            scale_x,
            scale_y,
            display_to_pt_x,
            display_to_pt_y,
            page_w_pt,
            page_h_pt,
            can_edit,
            inline_edit_open,
            inline_edit_draft,
            theme,
            Arc::clone(&bridge),
        ));
    }

    let mut slide_stage_wrapper = view()
        .w(px(display_w))
        .h(px(display_h))
        .relative()
        .child(slide_card);

    if let Some(hit) = selected_hit {
        slide_stage_wrapper = slide_stage_wrapper.child(render_shape_selection_handles(
            active_idx,
            hit,
            scale_x,
            scale_y,
            display_to_pt_x,
            display_to_pt_y,
            page_w_pt,
            page_h_pt,
            can_edit,
            theme,
            Arc::clone(&bridge),
        ));
        slide_stage_wrapper = slide_stage_wrapper.child(render_anchored_shape_bar(
            snap,
            active_idx,
            hit,
            display_w,
            display_h,
            scale_x,
            scale_y,
            can_edit,
            inline_edit_open,
            inline_edit_draft,
            ai_popover_open,
            note_popover_open,
            theme,
            Arc::clone(&bridge),
        ));

        if can_edit && inline_edit_open.get() {
            slide_stage_wrapper = slide_stage_wrapper.child(render_anchored_shape_editor(
                snap,
                hit,
                display_w,
                display_h,
                scale_x,
                scale_y,
                inline_edit_open,
                inline_edit_draft,
                theme,
                Arc::clone(&bridge),
            ));
        }
    }

    // Constant 42 px top headroom so selecting/deselecting shapes causes 0 px jump!
    let mut stage_stack = view()
        .min_w(relative(1.0))
        .pt(px(42.0))
        .pb(px(FLOATING_BOTTOM_CLEARANCE_PX + 20.0))
        .pl(px(left_pad))
        .pr(px(right_pad))
        .flex_col()
        .items_center()
        .gap(px(14.0))
        .child(slide_stage_wrapper);

    if snap.speaker_notes_open {
        stage_stack = stage_stack.child(render_floating_speaker_notes_card(
            snap,
            active_idx,
            display_w,
            can_edit,
            notes_editing,
            notes_draft,
            theme,
            bridge,
        ));
    }

    stage_stack.into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_interactive_slide_shape(
    snap: &OfficeUiSnapshot,
    slide_idx: usize,
    hit: &OfficeHitBox,
    scale_x: f32,
    scale_y: f32,
    display_to_pt_x: f32,
    display_to_pt_y: f32,
    page_w_pt: f32,
    page_h_pt: f32,
    can_edit: bool,
    inline_edit_open: Signal<bool>,
    inline_edit_draft: Signal<String>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let base = theme.base;
    let is_selected = snap
        .selection
        .as_ref()
        .is_some_and(|s| s.anchor == hit.anchor);
    let has_pending = snap.anchor_has_pending_proposal(&hit.anchor);
    let note_num = snap.review_note_number_for_anchor(&hit.anchor);

    let (bg, border) = if is_selected {
        (theme.selection_wash, theme.selection_border)
    } else if has_pending {
        (theme.proposal_wash, theme.proposal_border)
    } else if note_num.is_some() {
        (vibex_nsh_ui::with_alpha(base.warning, 0.14), base.warning)
    } else {
        (rgba(0x00000000).into(), rgba(0x00000000).into())
    };
    let hover_wash = theme.selection_wash;
    let hover_border = theme.selection_border;

    let x = (hit.x_px * scale_x).max(0.0);
    let y = (hit.y_px * scale_y).max(0.0);
    let w = (hit.width_px * scale_x).max(16.0);
    let h = (hit.height_px * scale_y).max(14.0);

    let base_x_pt = x * display_to_pt_x;
    let base_y_pt = y * display_to_pt_y;
    let base_w_pt = w * display_to_pt_x;
    let base_h_pt = h * display_to_pt_y;

    let anchor = hit.anchor.clone();
    let label = hit
        .label
        .clone()
        .filter(|l| !l.trim().is_empty())
        .unwrap_or_else(|| clean_human_label(&hit.anchor, &hit.anchor, snap.locale));
    let raw_excerpt = hit.text_excerpt.clone();
    let editable = hit.editable;
    let b_press = Arc::clone(&bridge);

    let mut box_el = view()
        .on_press(move |e: &PressEvent| {
            b_press.send(OfficeUiCommand::SelectAnchor {
                anchor: anchor.clone(),
                label: label.clone(),
                formula_or_raw: raw_excerpt.clone(),
                editable,
            });
            if can_edit && editable && e.clicks >= 2 {
                inline_edit_draft.set(raw_excerpt.clone().unwrap_or_default());
                inline_edit_open.set(true);
            } else if !is_selected {
                inline_edit_open.set(false);
            }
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
        .hover(move |s| s.bg(hover_wash).border_color(hover_border));

    // Direct canvas drag-move in Edit mode (`PptxTransformShape`).
    if can_edit && let Some(shape_id) = extract_shape_id(&hit.anchor) {
        let a_drag = hit.anchor.clone();
        let l_drag = hit
            .label
            .clone()
            .unwrap_or_else(|| clean_human_label(&hit.anchor, &hit.anchor, snap.locale));
        let r_drag = hit.text_excerpt.clone();
        let b_drag = bridge;
        box_el = box_el.on_pan_end(move |e: &PanEvent| {
            if e.cancelled || (e.translation.x.0.abs() < 3.0 && e.translation.y.0.abs() < 3.0) {
                return;
            }
            let dx_pt = e.translation.x.0 * display_to_pt_x;
            let dy_pt = e.translation.y.0 * display_to_pt_y;
            let next_x = (base_x_pt + dx_pt)
                .clamp(0.0, (page_w_pt - base_w_pt.min(page_w_pt)).max(0.0))
                .round() as i32;
            let next_y = (base_y_pt + dy_pt)
                .clamp(0.0, (page_h_pt - base_h_pt.min(page_h_pt)).max(0.0))
                .round() as i32;
            if !is_selected {
                b_drag.send(OfficeUiCommand::SelectAnchor {
                    anchor: a_drag.clone(),
                    label: l_drag.clone(),
                    formula_or_raw: r_drag.clone(),
                    editable,
                });
            }
            b_drag.send(OfficeUiCommand::ApplyEdits(vec![
                OfficeEditOperation::PptxTransformShape {
                    slide_index: slide_idx,
                    shape_id: shape_id.clone(),
                    x_pt: next_x,
                    y_pt: next_y,
                    width_pt: base_w_pt.round().max(24.0) as i32,
                    height_pt: base_h_pt.round().max(18.0) as i32,
                },
            ]));
        });
    }

    if has_pending {
        box_el = box_el.child(
            view()
                .absolute()
                .top(px(2.0))
                .right(px(2.0))
                .child(flow_review_badge("P", base.primary, base.primary_fg)),
        );
    } else if let Some(n) = note_num {
        box_el = box_el.child(view().absolute().top(px(2.0)).right(px(2.0)).child(
            flow_review_badge(&format!("#{n}"), base.warning, base.canvas_bg),
        ));
    }

    box_el.into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_shape_selection_handles(
    slide_idx: usize,
    hit: &OfficeHitBox,
    scale_x: f32,
    scale_y: f32,
    display_to_pt_x: f32,
    display_to_pt_y: f32,
    page_w_pt: f32,
    page_h_pt: f32,
    can_edit: bool,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let base = theme.base;
    let x = (hit.x_px * scale_x).max(0.0);
    let y = (hit.y_px * scale_y).max(0.0);
    let w = (hit.width_px * scale_x).max(16.0);
    let h = (hit.height_px * scale_y).max(14.0);

    let base_x_pt = x * display_to_pt_x;
    let base_y_pt = y * display_to_pt_y;
    let base_w_pt = (w * display_to_pt_x).max(24.0);
    let base_h_pt = (h * display_to_pt_y).max(18.0);
    let shape_id = extract_shape_id(&hit.anchor);

    let mut frame = view()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(w))
        .h(px(h))
        .pointer_events(PointerEvents::BoxNone)
        .border_2()
        .border_color(base.primary);

    let hs = 8.5_f32;
    let half = hs * 0.5;
    // (hx, hy, dir_x: -1 left | 0 none | 1 right, dir_y: -1 top | 0 none | 1 bottom)
    for (hx, hy, dir_x, dir_y) in [
        (-half, -half, -1i32, -1i32),
        (w * 0.5 - half, -half, 0, -1),
        (w - half, -half, 1, -1),
        (-half, h * 0.5 - half, -1, 0),
        (w - half, h * 0.5 - half, 1, 0),
        (-half, h - half, -1, 1),
        (w * 0.5 - half, h - half, 0, 1),
        (w - half, h - half, 1, 1),
    ] {
        let mut handle = view()
            .absolute()
            .left(px(hx))
            .top(px(hy))
            .size(px(hs))
            .rounded(px(2.5))
            .bg(theme.paper_surface)
            .border_1()
            .border_color(base.primary)
            .hit_slop(EdgeInsets::all(Points(5.0)));

        if can_edit && let Some(ref sid) = shape_id {
            let sid_handle = sid.clone();
            let b_resize = Arc::clone(&bridge);
            handle = handle
                .pointer_events(PointerEvents::Auto)
                .hover(move |s| s.bg(base.primary))
                .on_pan_end(move |e: &PanEvent| {
                    if e.cancelled
                        || (e.translation.x.0.abs() < 2.0 && e.translation.y.0.abs() < 2.0)
                    {
                        return;
                    }
                    let dx_pt = e.translation.x.0 * display_to_pt_x;
                    let dy_pt = e.translation.y.0 * display_to_pt_y;

                    let (mut nx, mut nw) = match dir_x {
                        -1 => {
                            let max_shift = (base_w_pt - 24.0).max(0.0);
                            let shift = dx_pt.clamp(-base_x_pt, max_shift);
                            (base_x_pt + shift, base_w_pt - shift)
                        }
                        1 => (
                            base_x_pt,
                            (base_w_pt + dx_pt).clamp(24.0, (page_w_pt - base_x_pt).max(24.0)),
                        ),
                        _ => (base_x_pt, base_w_pt),
                    };
                    let (mut ny, mut nh) = match dir_y {
                        -1 => {
                            let max_shift = (base_h_pt - 18.0).max(0.0);
                            let shift = dy_pt.clamp(-base_y_pt, max_shift);
                            (base_y_pt + shift, base_h_pt - shift)
                        }
                        1 => (
                            base_y_pt,
                            (base_h_pt + dy_pt).clamp(18.0, (page_h_pt - base_y_pt).max(18.0)),
                        ),
                        _ => (base_y_pt, base_h_pt),
                    };
                    nx = nx.max(0.0);
                    ny = ny.max(0.0);
                    nw = nw.max(24.0);
                    nh = nh.max(18.0);

                    b_resize.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::PptxTransformShape {
                            slide_index: slide_idx,
                            shape_id: sid_handle.clone(),
                            x_pt: nx.round() as i32,
                            y_pt: ny.round() as i32,
                            width_pt: nw.round() as i32,
                            height_pt: nh.round() as i32,
                        },
                    ]));
                });
        } else {
            handle = handle.pointer_events(PointerEvents::None);
        }

        frame = frame.child(handle);
    }

    frame.into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_anchored_shape_bar(
    snap: &OfficeUiSnapshot,
    slide_idx: usize,
    hit: &OfficeHitBox,
    slide_w: f32,
    slide_h: f32,
    scale_x: f32,
    scale_y: f32,
    can_edit: bool,
    inline_edit_open: Signal<bool>,
    inline_edit_draft: Signal<String>,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let x = (hit.x_px * scale_x).max(0.0);
    let y = (hit.y_px * scale_y).max(0.0);
    let h = (hit.height_px * scale_y).max(14.0);

    let bar_w_est = if can_edit { 660.0_f32 } else { 230.0_f32 };
    let bar_left = x.clamp(4.0, (slide_w - bar_w_est).max(4.0));
    let bar_top = if y >= 10.0 {
        y - 36.0
    } else {
        (y + h + 8.0).min((slide_h - 34.0).max(4.0))
    };

    let shape_id = extract_shape_id(&hit.anchor);
    let cur_size = hit.font_size_pt.unwrap_or(18.0).round().clamp(8.0, 96.0) as u16;
    let cur_bold = hit.bold;
    let cur_italic = hit.italic;
    let cur_rot = hit.rotation_deg.unwrap_or(0);
    let next_fill = next_palette_cycle(
        hit.fill_color.as_deref(),
        &[
            "#EEF2FF", "#FEF3C7", "#DCFCE7", "#FFE4E6", "#1E293B", "#FFFFFF",
        ],
    );
    let next_fg = next_palette_cycle(
        hit.text_color.as_deref(),
        &["#0F172A", "#2563EB", "#DC2626", "#059669", "#FFFFFF"],
    );

    let mut bar = view()
        .p(px(3.0))
        .rounded(px(10.0))
        .bg(theme.island_bg)
        .border_1()
        .border_color(theme.island_rim)
        .shadow_lg()
        .flex_row()
        .items_center()
        .gap(px(3.0));

    if can_edit {
        if let Some(ref sid) = shape_id {
            let b_dec = Arc::clone(&bridge);
            let s_dec = sid.clone();
            let b_inc = Arc::clone(&bridge);
            let s_inc = sid.clone();
            let b_bold = Arc::clone(&bridge);
            let s_bold = sid.clone();
            let b_ital = Arc::clone(&bridge);
            let s_ital = sid.clone();
            let b_fg = Arc::clone(&bridge);
            let s_fg = sid.clone();
            let b_fill = Arc::clone(&bridge);
            let s_fill = sid.clone();
            let b_stroke = Arc::clone(&bridge);
            let s_stroke = sid.clone();
            let b_rot = Arc::clone(&bridge);
            let s_rot = sid.clone();

            bar = bar
                .child(mini_bar_btn("−", None, false, theme, move || {
                    b_dec.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::PptxPatchShapeStyle {
                            slide_index: slide_idx,
                            shape_id: s_dec.clone(),
                            bold: None,
                            italic: None,
                            underline: None,
                            font_size_pt: Some(cur_size.saturating_sub(2).max(8)),
                            text_color: None,
                            fill_color: None,
                            alignment: None,
                            stroke_color: None,
                            stroke_width_pt: None,
                            rotation_deg: None,
                        },
                    ]));
                }))
                .child(
                    text(format!("{cur_size}"))
                        .px(px(3.0))
                        .text_size(px(11.0))
                        .tabular_nums()
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.fg),
                )
                .child(mini_bar_btn("+", None, false, theme, move || {
                    b_inc.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::PptxPatchShapeStyle {
                            slide_index: slide_idx,
                            shape_id: s_inc.clone(),
                            bold: None,
                            italic: None,
                            underline: None,
                            font_size_pt: Some((cur_size + 2).min(96)),
                            text_color: None,
                            fill_color: None,
                            alignment: None,
                            stroke_color: None,
                            stroke_width_pt: None,
                            rotation_deg: None,
                        },
                    ]));
                }))
                .child(mini_bar_btn("B", None, cur_bold, theme, move || {
                    b_bold.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::PptxPatchShapeStyle {
                            slide_index: slide_idx,
                            shape_id: s_bold.clone(),
                            bold: Some(!cur_bold),
                            italic: None,
                            underline: None,
                            font_size_pt: None,
                            text_color: None,
                            fill_color: None,
                            alignment: None,
                            stroke_color: None,
                            stroke_width_pt: None,
                            rotation_deg: None,
                        },
                    ]));
                }))
                .child(mini_bar_btn("I", None, cur_italic, theme, move || {
                    b_ital.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::PptxPatchShapeStyle {
                            slide_index: slide_idx,
                            shape_id: s_ital.clone(),
                            bold: None,
                            italic: Some(!cur_italic),
                            underline: None,
                            font_size_pt: None,
                            text_color: None,
                            fill_color: None,
                            alignment: None,
                            stroke_color: None,
                            stroke_width_pt: None,
                            rotation_deg: None,
                        },
                    ]));
                }))
                .child(mini_bar_btn(
                    locale.tr("Color", "字色", "字色"),
                    None,
                    false,
                    theme,
                    move || {
                        b_fg.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxPatchShapeStyle {
                                slide_index: slide_idx,
                                shape_id: s_fg.clone(),
                                bold: None,
                                italic: None,
                                underline: None,
                                font_size_pt: None,
                                text_color: Some(next_fg.to_owned()),
                                fill_color: None,
                                alignment: None,
                                stroke_color: None,
                                stroke_width_pt: None,
                                rotation_deg: None,
                            },
                        ]));
                    },
                ))
                .child(mini_bar_btn(
                    locale.tr("Fill", "填充", "填滿"),
                    Some(icons::palette()),
                    false,
                    theme,
                    move || {
                        b_fill.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxPatchShapeStyle {
                                slide_index: slide_idx,
                                shape_id: s_fill.clone(),
                                bold: None,
                                italic: None,
                                underline: None,
                                font_size_pt: None,
                                text_color: None,
                                fill_color: Some(next_fill.to_owned()),
                                alignment: None,
                                stroke_color: None,
                                stroke_width_pt: None,
                                rotation_deg: None,
                            },
                        ]));
                    },
                ))
                .child(mini_bar_btn(
                    locale.tr("Border", "描边", "框線"),
                    None,
                    false,
                    theme,
                    move || {
                        b_stroke.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxPatchShapeStyle {
                                slide_index: slide_idx,
                                shape_id: s_stroke.clone(),
                                bold: None,
                                italic: None,
                                underline: None,
                                font_size_pt: None,
                                text_color: None,
                                fill_color: None,
                                alignment: None,
                                stroke_color: Some("#2563EB".to_owned()),
                                stroke_width_pt: Some(2),
                                rotation_deg: None,
                            },
                        ]));
                    },
                ))
                .child(mini_bar_btn(
                    locale.tr("90°", "旋转", "旋轉"),
                    Some(icons::rotate_cw()),
                    cur_rot != 0,
                    theme,
                    move || {
                        b_rot.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxPatchShapeStyle {
                                slide_index: slide_idx,
                                shape_id: s_rot.clone(),
                                bold: None,
                                italic: None,
                                underline: None,
                                font_size_pt: None,
                                text_color: None,
                                fill_color: None,
                                alignment: None,
                                stroke_color: None,
                                stroke_width_pt: None,
                                rotation_deg: Some((cur_rot + 90).rem_euclid(360)),
                            },
                        ]));
                    },
                ));

            for (align_code, align_lbl) in [
                ("l", locale.tr("L", "左", "左")),
                ("ctr", locale.tr("C", "中", "中")),
                ("r", locale.tr("R", "右", "右")),
            ] {
                let b_al = Arc::clone(&bridge);
                let s_al = sid.clone();
                let ac = align_code.to_owned();
                bar = bar.child(mini_bar_btn(align_lbl, None, false, theme, move || {
                    b_al.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::PptxPatchShapeStyle {
                            slide_index: slide_idx,
                            shape_id: s_al.clone(),
                            bold: None,
                            italic: None,
                            underline: None,
                            font_size_pt: None,
                            text_color: None,
                            fill_color: None,
                            alignment: Some(ac.clone()),
                            stroke_color: None,
                            stroke_width_pt: None,
                            rotation_deg: None,
                        },
                    ]));
                }));
            }

            let b_dup = Arc::clone(&bridge);
            let s_dup = sid.clone();
            let b_fwd = Arc::clone(&bridge);
            let s_fwd = sid.clone();
            let b_bwd = Arc::clone(&bridge);
            let s_bwd = sid.clone();
            let b_front = Arc::clone(&bridge);
            let s_front = sid.clone();
            let b_back = Arc::clone(&bridge);
            let s_back = sid.clone();
            bar = bar
                .child(mini_bar_btn(
                    locale.tr("Copy", "复制", "複製"),
                    Some(icons::copy()),
                    false,
                    theme,
                    move || {
                        b_dup.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxDuplicateShape {
                                slide_index: slide_idx,
                                shape_id: s_dup.clone(),
                            },
                        ]));
                    },
                ))
                .child(mini_bar_btn(
                    locale.tr("Up", "上移", "上移"),
                    None,
                    false,
                    theme,
                    move || {
                        b_fwd.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxReorderShape {
                                slide_index: slide_idx,
                                shape_id: s_fwd.clone(),
                                to_front: true,
                                step_only: true,
                            },
                        ]));
                    },
                ))
                .child(mini_bar_btn(
                    locale.tr("Down", "下移", "下移"),
                    None,
                    false,
                    theme,
                    move || {
                        b_bwd.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxReorderShape {
                                slide_index: slide_idx,
                                shape_id: s_bwd.clone(),
                                to_front: false,
                                step_only: true,
                            },
                        ]));
                    },
                ))
                .child(mini_bar_btn(
                    locale.tr("Front", "顶层", "最上層"),
                    None,
                    false,
                    theme,
                    move || {
                        b_front.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxReorderShape {
                                slide_index: slide_idx,
                                shape_id: s_front.clone(),
                                to_front: true,
                                step_only: false,
                            },
                        ]));
                    },
                ))
                .child(mini_bar_btn(
                    locale.tr("Back", "底层", "最下層"),
                    None,
                    false,
                    theme,
                    move || {
                        b_back.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxReorderShape {
                                slide_index: slide_idx,
                                shape_id: s_back.clone(),
                                to_front: false,
                                step_only: false,
                            },
                        ]));
                    },
                ));
        }

        if hit.editable {
            let seed = snap
                .selection
                .as_ref()
                .and_then(|s| s.formula_or_raw.clone())
                .or_else(|| hit.text_excerpt.clone())
                .unwrap_or_default();
            bar = bar.child(mini_bar_btn(
                locale.tr("Edit text", "编辑文字", "編輯文字"),
                Some(icons::pencil()),
                inline_edit_open.get(),
                theme,
                move || {
                    let next = !inline_edit_open.get_untracked();
                    if next {
                        inline_edit_draft.set(seed.clone());
                    }
                    inline_edit_open.set(next);
                },
            ));
        }
    }

    let b_quote = Arc::clone(&bridge);
    let a_quote = hit.anchor.clone();
    bar = bar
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
        ))
        .child(mini_bar_btn(
            locale.tr("AI rewrite", "AI 改写", "AI 改寫"),
            Some(icons::sparkles()),
            ai_popover_open.get(),
            theme,
            move || {
                note_popover_open.set(false);
                ai_popover_open.set(!ai_popover_open.get_untracked());
            },
        ));

    if can_edit && let Some(sid) = shape_id {
        let b_del = bridge;
        bar = bar.child(icon_btn(
            icons::trash(),
            22.0,
            12.0,
            base.fg_muted,
            false,
            base,
            move || {
                inline_edit_open.set(false);
                b_del.send(OfficeUiCommand::ClearSelection);
                b_del.send(OfficeUiCommand::ApplyEdits(vec![
                    OfficeEditOperation::PptxDeleteShape {
                        slide_index: slide_idx,
                        shape_id: sid.clone(),
                    },
                ]));
            },
        ));
    }

    view()
        .absolute()
        .left(px(bar_left))
        .top(px(bar_top))
        .child(bar)
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_anchored_shape_editor(
    snap: &OfficeUiSnapshot,
    hit: &OfficeHitBox,
    slide_w: f32,
    slide_h: f32,
    scale_x: f32,
    scale_y: f32,
    inline_edit_open: Signal<bool>,
    inline_edit_draft: Signal<String>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let x = (hit.x_px * scale_x).max(4.0);
    let y = (hit.y_px * scale_y).max(4.0);
    let w = (hit.width_px * scale_x).clamp(260.0, (slide_w - 16.0).max(260.0));
    let min_h = (hit.height_px * scale_y).clamp(64.0, (slide_h - 16.0).max(64.0));
    let left = x.min((slide_w - w - 4.0).max(4.0));
    let top = y.min((slide_h - min_h - 4.0).max(4.0));

    let orig_text = snap
        .selection
        .as_ref()
        .and_then(|s| s.formula_or_raw.clone())
        .or_else(|| hit.text_excerpt.clone())
        .unwrap_or_default();
    let a_blur = hit.anchor.clone();
    let b_blur = Arc::clone(&bridge);
    let a_save = hit.anchor.clone();
    let b_save = bridge;

    view()
        .absolute()
        .left(px(left))
        .top(px(top))
        .w(px(w))
        .min_h(px(min_h))
        .p(px(8.0))
        .rounded(px(9.0))
        .bg(theme.island_bg)
        .border_2()
        .border_color(base.primary)
        .shadow_lg()
        .flex_col()
        .gap(px(6.0))
        .child(
            input()
                .multiline(true)
                .value(move || inline_edit_draft.get())
                .placeholder(locale.tr(
                    "Edit shape text (multiline supported, Esc to cancel)",
                    "直接编辑元素文本（支持多行段落，点击外部自动生效，Esc 取消）",
                    "直接編輯元素文字（支援多行段落，點擊外部自動生效，Esc 取消）",
                ))
                .placeholder_color(base.fg_muted)
                .caret_color(base.primary)
                .text_size(px(13.0))
                .text_color(base.fg)
                .auto_focus(true)
                .w_full()
                .on_change(move |v: &str| inline_edit_draft.set(v.to_owned()))
                .on_key_press(move |k: &str| {
                    if k == "Escape" {
                        inline_edit_open.set(false);
                    }
                })
                .on_blur(move || {
                    if inline_edit_open.get_untracked() {
                        let val = inline_edit_draft.get_untracked();
                        inline_edit_open.set(false);
                        if val != orig_text
                            && let Some(op) = build_anchor_text_edit_op(
                                &a_blur,
                                Some(OfficeEngineFamily::Pptx),
                                val,
                            )
                        {
                            b_blur.send(OfficeUiCommand::ApplyEdits(vec![op]));
                        }
                    }
                }),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .justify_end()
                .gap(px(6.0))
                .child(secondary_btn(
                    locale.tr("Cancel", "取消", "取消"),
                    None,
                    false,
                    false,
                    24.0,
                    base,
                    move || inline_edit_open.set(false),
                ))
                .child(primary_btn(
                    locale.tr("Apply", "完成", "完成"),
                    Some(icons::check()),
                    false,
                    24.0,
                    base,
                    move || {
                        let val = inline_edit_draft.get_untracked();
                        inline_edit_open.set(false);
                        if let Some(op) =
                            build_anchor_text_edit_op(&a_save, Some(OfficeEngineFamily::Pptx), val)
                        {
                            b_save.send(OfficeUiCommand::ApplyEdits(vec![op]));
                        }
                    },
                )),
        )
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_floating_speaker_notes_card(
    snap: &OfficeUiSnapshot,
    active_idx: usize,
    slide_w: f32,
    can_edit: bool,
    notes_editing: Signal<bool>,
    notes_draft: Signal<String>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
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

    let b_quote = Arc::clone(&bridge);
    let a_quote = notes_anchor;
    let b_close = Arc::clone(&bridge);

    let body: AnyElement = if can_edit {
        let cur_notes = authored_notes.clone();
        let b_save = bridge;
        view()
            .w_full()
            .flex_row()
            .items_start()
            .gap(px(8.0))
            .child(
                view()
                    .flex_1()
                    .min_h(px(44.0))
                    .p(px(8.0))
                    .rounded(px(8.0))
                    .bg(base.field_bg(false))
                    .border_1()
                    .border_color(base.input_border)
                    .child(
                        input()
                            .multiline(true)
                            .value(move || {
                                if notes_editing.get() {
                                    notes_draft.get()
                                } else {
                                    cur_notes.clone()
                                }
                            })
                            .placeholder(locale.tr(
                                "Speaker notes for this slide",
                                "输入当前幻灯片演讲者备注",
                                "輸入目前投影片講者備忘稿",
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
                            }),
                    ),
            )
            .child(primary_btn(
                locale.tr("Save", "保存备注", "儲存備忘"),
                Some(icons::check()),
                false,
                26.0,
                base,
                move || {
                    let val = if notes_editing.get_untracked() {
                        notes_draft.get_untracked()
                    } else {
                        authored_notes.clone()
                    };
                    notes_editing.set(false);
                    b_save.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::PptxSetSlideNotes {
                            slide_index: active_idx,
                            text: val,
                        },
                    ]));
                },
            ))
            .into_element()
    } else {
        text(if authored_notes.is_empty() {
            locale
                .tr(
                    "No speaker notes on this slide.",
                    "当前页暂无演讲者备注。",
                    "目前頁暫無講者備忘稿。",
                )
                .to_owned()
        } else {
            authored_notes
        })
        .text_size(px(12.0))
        .text_color(base.fg_secondary)
        .into_element()
    };

    view()
        .w(px(slide_w))
        .p(px(12.0))
        .rounded(px(12.0))
        .bg(theme.island_bg)
        .border_1()
        .border_color(theme.island_rim)
        .shadow_md()
        .flex_col()
        .gap(px(8.0))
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
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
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
                        ))
                        .child(icon_btn(
                            icons::x_mark(),
                            20.0,
                            11.5,
                            base.fg_muted,
                            false,
                            base,
                            move || b_close.send(OfficeUiCommand::ToggleSpeakerNotes),
                        )),
                ),
        )
        .child(body)
        .into_element()
}

// ---------------------------------------------------------------------------
// Slide Wall Grid (`OfficePptxViewLayout::SlideWall`)
// ---------------------------------------------------------------------------

fn render_slide_wall_inner(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    last_revealed_serial: Signal<u64>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let can_edit = snap.effective_interaction_mode() == OfficeInteractionMode::Edit
        && doc.access_mode.allows_in_place_save();
    let pending_reveal: Option<(u64, &str)> = snap
        .reveal_request
        .as_ref()
        .filter(|(s, _)| *s > last_revealed_serial.get_untracked())
        .map(|(s, a)| (*s, a.as_str()));

    let left_pad = if snap.navigator_open && !snap.compact_mode {
        NAVIGATOR_WIDTH_PX + 28.0
    } else {
        24.0
    };
    let right_pad = if snap.review_drawer_open && !snap.compact_mode {
        REVIEW_DRAWER_WIDTH_PX + 28.0
    } else {
        24.0
    };

    let mut grid = view()
        .w_full()
        .max_w(px(1080.0))
        .flex_row()
        .flex_wrap()
        .justify_center()
        .gap(px(16.0));

    if let OfficeFormatSummary::Pptx(pptx) = &doc.summary {
        for slide in &pptx.slides {
            let idx = slide.index;
            let active = snap.active_page_or_slide == idx;
            let anchor = format!("slide-{}", idx + 1);
            let has_pending = snap.anchor_has_pending_proposal(&anchor);
            let note_num = snap.review_note_number_for_anchor(&anchor);
            let thumb = snap.rendered_pages.iter().find(|p| p.index == idx);
            let title = slide
                .title
                .clone()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| {
                    locale.tr_fmt(
                        "Slide {n}",
                        "第 {n} 页幻灯片",
                        "第 {n} 頁投影片",
                        &[("n", format!("{:02}", idx + 1))],
                    )
                });
            let b_open = Arc::clone(&bridge);
            let card_el = render_wall_card(
                idx + 1,
                title,
                thumb,
                active,
                has_pending,
                note_num,
                theme,
                move || {
                    b_open.send(OfficeUiCommand::SelectPageOrSlide(idx));
                    b_open.send(OfficeUiCommand::SetPptxLayout(
                        OfficePptxViewLayout::SingleSlide,
                    ));
                },
            );
            let matches_reveal = pending_reveal.is_some_and(|(_, target)| {
                target == format!("page:{idx}") || target.starts_with(&anchor)
            });
            if matches_reveal && let Some((serial, _)) = pending_reveal {
                let card_ref = element_ref();
                grid = grid.child(
                    view()
                        .element_ref(&card_ref)
                        .on_layout(move |_: &Bounds<Points>| {
                            if last_revealed_serial.get_untracked() < serial {
                                last_revealed_serial.set(serial);
                                card_ref.reveal(
                                    RevealOptions::default()
                                        .vertical(ScrollAlignment::Center)
                                        .horizontal(ScrollAlignment::Nearest),
                                );
                            }
                        })
                        .child(card_el),
                );
            } else {
                grid = grid.child(card_el);
            }
        }

        if can_edit {
            let next_idx = pptx.slide_count;
            let b_add = bridge;
            grid = grid.child(
                button()
                    .on_press(move || {
                        b_add.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxInsertSlide { index: next_idx },
                        ]));
                    })
                    .w(px(276.0))
                    .h(px(192.0))
                    .rounded(px(12.0))
                    .bg(theme.sub_well_bg)
                    .border_1()
                    .border_color(base.card_border)
                    .hover(move |s| s.bg(base.surface_hover))
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.0))
                    .child(svg(icons::plus()).size(px(18.0)).text_color(base.primary))
                    .child(
                        text(locale.tr("Add slide", "新增幻灯片", "新增投影片"))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(base.fg_secondary),
                    ),
            );
        }
    }

    view()
        .w_full()
        .pt(px(24.0))
        .pb(px(FLOATING_BOTTOM_CLEARANCE_PX + 24.0))
        .pl(px(left_pad))
        .pr(px(right_pad))
        .flex_col()
        .items_center()
        .child(grid)
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_wall_card(
    number: usize,
    title: String,
    thumb: Option<&OfficeRenderedPageEntry>,
    active: bool,
    has_pending: bool,
    note_num: Option<usize>,
    theme: OfficeTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let base = theme.base;
    let preview: AnyElement = if let Some(entry) = thumb {
        image(entry.image_src.clone())
            .w(px(260.0))
            .h(px(146.25))
            .into_element()
    } else {
        view()
            .w(px(260.0))
            .h(px(146.25))
            .p(px(14.0))
            .bg(theme.paper_surface)
            .flex_col()
            .justify_between()
            .child(
                view()
                    .w(px(28.0))
                    .h(px(3.0))
                    .rounded(px(1.5))
                    .bg(base.primary),
            )
            .child(
                text(clean_human_label(&title, "", vibex_nsh_ui::NshLocale::ZhCn))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(0x111827))
                    .truncate(),
            )
            .into_element()
    };

    let mut header = view()
        .w_full()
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
                    text(format!("{number:02}"))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::BOLD)
                        .tabular_nums()
                        .font_family(SharedString::from("monospace"))
                        .text_color(if active { base.primary } else { base.fg_muted }),
                )
                .child(
                    text(title)
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(base.fg)
                        .flex_1()
                        .min_w(px(0.0))
                        .number_of_lines(1)
                        .truncate(),
                ),
        );

    if has_pending {
        header = header.child(flow_review_badge("P", base.primary, base.primary_fg));
    } else if let Some(n) = note_num {
        header = header.child(flow_review_badge(
            &format!("#{n}"),
            base.warning,
            base.canvas_bg,
        ));
    }

    button()
        .on_press(on_press)
        .w(px(276.0))
        .p(px(8.0))
        .rounded(px(12.0))
        .bg(theme.island_bg)
        .border_1()
        .border_color(if active {
            base.primary
        } else {
            theme.island_rim
        })
        .shadow_md()
        .hover(move |s| s.bg(base.surface_hover))
        .flex_col()
        .gap(px(8.0))
        .child(
            view()
                .w(px(260.0))
                .h(px(146.25))
                .rounded(px(7.0))
                .bg(theme.paper_surface)
                .border_1()
                .border_color(theme.paper_border)
                .overflow_hidden()
                .child(preview),
        )
        .child(header)
        .into_element()
}

// ---------------------------------------------------------------------------
// Presentation Theater Mode (`OfficePptxViewLayout::Presentation`)
// ---------------------------------------------------------------------------

pub fn render_pptx_presentation_stage(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    elapsed_secs: Signal<u64>,
    notes_open: Signal<bool>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let slide_total = match &doc.summary {
        OfficeFormatSummary::Pptx(p) => p.slide_count.max(1),
        _ => snap.rendered_pages.len().max(1),
    };
    let cur = snap.active_page_or_slide;
    let active_page = snap
        .rendered_pages
        .iter()
        .find(|p| p.index == cur)
        .or_else(|| snap.rendered_pages.first());
    let slide_notes = snap.outline.as_ref().and_then(|o| {
        let target = format!("slide-{}/notes", cur + 1);
        o.items
            .iter()
            .find(|it| it.anchor == target)
            .and_then(|it| it.excerpt.clone())
    });

    let scale = ((snap.zoom_percent.clamp(60, 300) as f32) / 100.0) * 1.18;

    let slide_body: AnyElement = if let Some(entry) = active_page {
        let w = (entry.page_width_pt * scale).round().max(320.0);
        let h = (entry.page_height_pt * scale).round().max(180.0);
        view()
            .w(px(w))
            .h(px(h))
            .rounded(px(8.0))
            .bg(theme.paper_surface)
            .shadow_lg()
            .overflow_hidden()
            .child(image(entry.image_src.clone()).w(px(w)).h(px(h)))
            .into_element()
    } else {
        empty_state(
            icons::monitor(),
            locale.tr("Loading slide", "正在加载放映页", "正在載入放映頁"),
            None,
            None,
            base,
        )
    };

    let b_prev = Arc::clone(&bridge);
    let b_next = Arc::clone(&bridge);
    let b_exit = bridge;

    let timer_pill = button()
        .on_press(move || elapsed_secs.set(0))
        .h(px(26.0))
        .px(px(8.0))
        .rounded(px(7.0))
        .bg(theme.sub_well_bg)
        .hover(move |s| s.bg(base.surface_hover))
        .flex_row()
        .items_center()
        .child(
            text(move || {
                let total = elapsed_secs.get();
                format!("{:02}:{:02}", total / 60, total % 60)
            })
            .text_size(px(11.5))
            .tabular_nums()
            .font_family(SharedString::from("monospace"))
            .text_color(base.fg_secondary),
        );

    let hud = view()
        .h(px(36.0))
        .px(px(10.0))
        .rounded(px(12.0))
        .bg(theme.island_bg)
        .border_1()
        .border_color(theme.island_rim)
        .shadow_lg()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(icon_btn(
            icons::chevron_left(),
            26.0,
            13.5,
            base.fg,
            cur == 0,
            base,
            move || b_prev.send(OfficeUiCommand::SelectPageOrSlide(cur.saturating_sub(1))),
        ))
        .child(
            text(format!(
                "{:02} / {:02}",
                (cur + 1).min(slide_total),
                slide_total
            ))
            .text_size(px(12.0))
            .tabular_nums()
            .font_family(SharedString::from("monospace"))
            .text_color(base.fg),
        )
        .child(icon_btn(
            icons::chevron_right(),
            26.0,
            13.5,
            base.fg,
            cur + 1 >= slide_total,
            base,
            move || b_next.send(OfficeUiCommand::SelectPageOrSlide(cur + 1)),
        ))
        .child(timer_pill)
        .child(secondary_btn(
            locale.tr("Notes", "演讲备注", "演講備忘"),
            Some(icons::message_square()),
            notes_open.get(),
            false,
            26.0,
            base,
            move || notes_open.set(!notes_open.get_untracked()),
        ))
        .child(secondary_btn(
            locale.tr("Exit show (Esc)", "退出放映 (Esc)", "結束放映 (Esc)"),
            Some(icons::x_mark()),
            false,
            false,
            26.0,
            base,
            move || {
                b_exit.send(OfficeUiCommand::SetPptxLayout(
                    OfficePptxViewLayout::SingleSlide,
                ));
            },
        ));

    let mut stage = view()
        .w_full()
        .h_full()
        .relative()
        .bg(rgb(0x0B0E14))
        .flex_col()
        .items_center()
        .justify_center()
        .p(px(20.0))
        .child(slide_body);

    if notes_open.get() {
        let note_body = slide_notes.unwrap_or_else(|| {
            locale
                .tr(
                    "No speaker notes on this slide",
                    "当前幻灯片暂无演讲者备注",
                    "目前投影片尚無演講者備忘稿",
                )
                .to_owned()
        });
        stage = stage.child(
            view()
                .absolute()
                .left(px(0.0))
                .right(px(0.0))
                .bottom(px(62.0))
                .pointer_events(PointerEvents::BoxNone)
                .flex_row()
                .justify_center()
                .child(
                    view()
                        .w(px(540.0))
                        .max_h(px(120.0))
                        .p(px(10.0))
                        .rounded(px(10.0))
                        .bg(theme.island_bg)
                        .border_1()
                        .border_color(theme.island_rim)
                        .shadow_lg()
                        .child(
                            scroll().w_full().max_h(px(98.0)).child(
                                text(note_body)
                                    .text_size(px(12.0))
                                    .text_color(base.fg_secondary),
                            ),
                        ),
                ),
        );
    }

    stage
        .child(
            view()
                .absolute()
                .left(px(0.0))
                .right(px(0.0))
                .bottom(px(16.0))
                .pointer_events(PointerEvents::BoxNone)
                .flex_row()
                .justify_center()
                .child(hud),
        )
        .into_element()
}

pub fn extract_shape_id(anchor: &str) -> Option<String> {
    let (_, sub) = anchor.split_once('/')?;
    if sub == "notes" {
        return None;
    }
    Some(sub.strip_prefix("shape-").unwrap_or(sub).to_owned())
}

fn next_palette_cycle<'a>(current: Option<&str>, palette: &[&'a str]) -> &'a str {
    if let Some(cur) = current
        && let Some(pos) = palette.iter().position(|p| p.eq_ignore_ascii_case(cur))
    {
        return palette[(pos + 1) % palette.len()];
    }
    palette[0]
}
