//! Spatial 16:9 persistent PPTX stage (`pptx_stage.rs`) supporting 3 modes:
//! - `SingleSlide`: Persistent `Scroll` stage with constant headroom (`0 px`
//!   jump on selection), direct drag-move & interactive 8-handle resize
//!   (`PptxTransformShape`), double-click coordinate-aligned multiline text
//!   editing, target-anchored floating object bar, and floating Speaker Notes.
//! - `SlideWall`: Persistent `Scroll` responsive visual storyboard grid.
//! - `Presentation`: Full-stage distraction-free presentation playback.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    OfficeDocumentSnapshot, OfficeEditOperation, OfficeEngineFamily, OfficeFormatSummary,
    OfficeHitBox,
};
use vibex_nsh_ui::{
    empty_state, icon_btn, icons, primary_btn, secondary_btn, tonal_tooltip, with_alpha,
};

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

/// Visual alignment guide emitted when a dragged shape snaps to the slide
/// center, slide margins, or a sibling shape's edge/centerline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SnapGuideLine {
    pub vertical: bool,
    pub pos_pt: f32,
}

/// Result of snapping a dragged shape's raw coordinates in slide points.
#[derive(Debug, Clone, PartialEq)]
pub struct SnapDragResult {
    pub x_pt: f32,
    pub y_pt: f32,
    pub guides: Vec<SnapGuideLine>,
}

const SLIDE_SNAP_THRESHOLD_PT: f32 = 6.0;
const SLIDE_SNAP_MARGIN_PT: f32 = 24.0;

/// Snaps a dragged shape `(raw_x_pt, raw_y_pt, w_pt, h_pt)` to slide centers,
/// standard margins, and sibling shape edges/centers within `threshold_pt`.
#[allow(clippy::too_many_arguments)]
pub fn compute_shape_drag_snap(
    raw_x_pt: f32,
    raw_y_pt: f32,
    w_pt: f32,
    h_pt: f32,
    peers: &[(f32, f32, f32, f32)],
    slide_w_pt: f32,
    slide_h_pt: f32,
    threshold_pt: f32,
) -> SnapDragResult {
    let max_x = (slide_w_pt - w_pt.min(slide_w_pt)).max(0.0);
    let max_y = (slide_h_pt - h_pt.min(slide_h_pt)).max(0.0);
    let clamped_x = raw_x_pt.clamp(0.0, max_x);
    let clamped_y = raw_y_pt.clamp(0.0, max_y);

    let mut x_targets = Vec::with_capacity(3 + peers.len() * 3);
    x_targets.push(slide_w_pt * 0.5);
    x_targets.push(SLIDE_SNAP_MARGIN_PT);
    x_targets.push((slide_w_pt - SLIDE_SNAP_MARGIN_PT).max(SLIDE_SNAP_MARGIN_PT));
    for &(px, _, pw, _) in peers {
        x_targets.push(px);
        x_targets.push(px + pw * 0.5);
        x_targets.push(px + pw);
    }

    let mut y_targets = Vec::with_capacity(3 + peers.len() * 3);
    y_targets.push(slide_h_pt * 0.5);
    y_targets.push(SLIDE_SNAP_MARGIN_PT);
    y_targets.push((slide_h_pt - SLIDE_SNAP_MARGIN_PT).max(SLIDE_SNAP_MARGIN_PT));
    for &(_, py, _, ph) in peers {
        y_targets.push(py);
        y_targets.push(py + ph * 0.5);
        y_targets.push(py + ph);
    }

    let x_anchors = [clamped_x, clamped_x + w_pt * 0.5, clamped_x + w_pt];
    let mut best_x: Option<(f32, f32)> = None;
    for anchor in x_anchors {
        for &target in &x_targets {
            let delta = target - anchor;
            if delta.abs() <= threshold_pt
                && best_x.is_none_or(|(prev_d, _)| delta.abs() < prev_d.abs())
            {
                best_x = Some((delta, target));
            }
        }
    }

    let y_anchors = [clamped_y, clamped_y + h_pt * 0.5, clamped_y + h_pt];
    let mut best_y: Option<(f32, f32)> = None;
    for anchor in y_anchors {
        for &target in &y_targets {
            let delta = target - anchor;
            if delta.abs() <= threshold_pt
                && best_y.is_none_or(|(prev_d, _)| delta.abs() < prev_d.abs())
            {
                best_y = Some((delta, target));
            }
        }
    }

    let mut guides = Vec::with_capacity(2);
    let final_x = if let Some((dx, pos)) = best_x {
        guides.push(SnapGuideLine {
            vertical: true,
            pos_pt: pos,
        });
        (clamped_x + dx).clamp(0.0, max_x)
    } else {
        clamped_x
    };
    let final_y = if let Some((dy, pos)) = best_y {
        guides.push(SnapGuideLine {
            vertical: false,
            pos_pt: pos,
        });
        (clamped_y + dy).clamp(0.0, max_y)
    } else {
        clamped_y
    };

    SnapDragResult {
        x_pt: final_x,
        y_pt: final_y,
        guides,
    }
}

/// Steps to the next non-hidden slide in Presentation mode (`delta > 0` forward,
/// `delta < 0` backward). Stays at `cur` when no visible slide exists in that
/// direction, and falls back gracefully if every slide in the deck is hidden.
pub fn next_visible_presentation_slide(slides_hidden: &[bool], cur: usize, delta: i32) -> usize {
    if slides_hidden.is_empty() {
        return 0;
    }
    let last = slides_hidden.len() - 1;
    let clamped = cur.min(last);
    let dir = delta.signum();
    if dir == 0 {
        return clamped;
    }
    let all_hidden = slides_hidden.iter().all(|&h| h);
    if all_hidden {
        return ((clamped as i32) + dir).clamp(0, last as i32) as usize;
    }
    let mut probe = clamped as i32 + dir;
    while probe >= 0 && (probe as usize) <= last {
        if !slides_hidden[probe as usize] {
            return probe as usize;
        }
        probe += dir;
    }
    clamped
}

/// Returns the first non-hidden slide index (or `0` if all slides are hidden).
pub fn first_visible_presentation_slide(slides_hidden: &[bool]) -> usize {
    slides_hidden.iter().position(|&h| !h).unwrap_or(0)
}

/// Returns the last non-hidden slide index (or the final index if all slides are hidden).
pub fn last_visible_presentation_slide(slides_hidden: &[bool]) -> usize {
    if slides_hidden.is_empty() {
        return 0;
    }
    slides_hidden
        .iter()
        .rposition(|&h| !h)
        .unwrap_or(slides_hidden.len() - 1)
}

#[allow(clippy::too_many_arguments)]
pub fn render_persistent_pptx_single_stage(
    effective_snap: Memo<Arc<OfficeUiSnapshot>>,
    inline_edit_open: Signal<bool>,
    inline_edit_draft: Signal<String>,
    notes_editing: Signal<bool>,
    notes_draft: Signal<String>,
    multi_selected_shapes: Signal<Vec<String>>,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let h_scroll_ref = element_ref();
    let last_h_scroll_serial = signal(0_u64);
    let active_snap_guides = signal(Vec::<SnapGuideLine>::new());
    let snap_guide_epoch = signal(0_u64);
    let table_cell_target = signal(None::<(String, usize, usize)>);
    let table_cell_draft = signal(String::new());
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
    {
        effect(move || {
            let epoch = snap_guide_epoch.get();
            if epoch > 0 && !active_snap_guides.get_untracked().is_empty() {
                drop(set_timeout(Duration::from_millis(900), move || {
                    if snap_guide_epoch.get_untracked() == epoch {
                        active_snap_guides.set(Vec::new());
                    }
                }));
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
                            multi_selected_shapes,
                            active_snap_guides,
                            snap_guide_epoch,
                            table_cell_target,
                            table_cell_draft,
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
    multi_selected_shapes: Signal<Vec<String>>,
    active_snap_guides: Signal<Vec<SnapGuideLine>>,
    snap_guide_epoch: Signal<u64>,
    table_cell_target: Signal<Option<(String, usize, usize)>>,
    table_cell_draft: Signal<String>,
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
    let pt_to_display_x = display_w / page_w_pt;
    let pt_to_display_y = display_h / page_h_pt;

    let selected_hit: Option<&OfficeHitBox> = snap.selection.as_ref().and_then(|sel| {
        slide_entry
            .interactive_boxes
            .iter()
            .find(|h| h.anchor == sel.anchor)
    });

    let multi_anchors = multi_selected_shapes.get();
    let multi_shape_ids: Vec<String> = multi_anchors
        .iter()
        .filter(|a| {
            slide_entry
                .interactive_boxes
                .iter()
                .any(|h| &h.anchor == *a)
        })
        .filter_map(|a| extract_shape_id(a))
        .collect();
    let has_multi_select = can_edit && multi_shape_ids.len() >= 2;

    let all_rects_pt: Vec<_> = slide_entry
        .interactive_boxes
        .iter()
        .map(|h| {
            let rx = (h.x_px * scale_x).max(0.0) * display_to_pt_x;
            let ry = (h.y_px * scale_y).max(0.0) * display_to_pt_y;
            let rw = (h.width_px * scale_x).max(16.0) * display_to_pt_x;
            let rh = (h.height_px * scale_y).max(14.0) * display_to_pt_y;
            (h.anchor.as_str(), (rx, ry, rw, rh))
        })
        .collect();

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
            table_cell_target.set(None);
            multi_selected_shapes.set(Vec::new());
            active_snap_guides.set(Vec::new());
            b_bg_clear.send(OfficeUiCommand::ClearSelection);
        })
        .child(
            image(slide_entry.image_src.clone())
                .w(px(display_w))
                .h(px(display_h)),
        );

    for hit in &slide_entry.interactive_boxes {
        let peers_pt: Vec<(f32, f32, f32, f32)> = all_rects_pt
            .iter()
            .filter(|(a, _)| *a != hit.anchor.as_str())
            .map(|(_, rect)| *rect)
            .collect();
        let is_multi_member = multi_anchors.iter().any(|a| a == &hit.anchor);
        slide_card = slide_card.child(render_interactive_slide_shape(
            snap,
            active_idx,
            hit,
            peers_pt,
            is_multi_member,
            scale_x,
            scale_y,
            display_to_pt_x,
            display_to_pt_y,
            page_w_pt,
            page_h_pt,
            can_edit,
            inline_edit_open,
            inline_edit_draft,
            multi_selected_shapes,
            active_snap_guides,
            snap_guide_epoch,
            table_cell_target,
            table_cell_draft,
            theme,
            Arc::clone(&bridge),
        ));
    }

    // Crisp 1 px alignment snap guides overlaid across the slide canvas after snapping.
    for guide in active_snap_guides.get() {
        if guide.vertical {
            let gx = (guide.pos_pt * pt_to_display_x).clamp(0.0, display_w);
            slide_card = slide_card.child(
                view()
                    .absolute()
                    .left(px(gx))
                    .top(px(0.0))
                    .w(px(1.0))
                    .h(px(display_h))
                    .bg(with_alpha(base.primary, 0.85))
                    .pointer_events(PointerEvents::None),
            );
        } else {
            let gy = (guide.pos_pt * pt_to_display_y).clamp(0.0, display_h);
            slide_card = slide_card.child(
                view()
                    .absolute()
                    .left(px(0.0))
                    .top(px(gy))
                    .w(px(display_w))
                    .h(px(1.0))
                    .bg(with_alpha(base.primary, 0.85))
                    .pointer_events(PointerEvents::None),
            );
        }
    }

    let mut slide_stage_wrapper = view()
        .w(px(display_w))
        .h(px(display_h))
        .relative()
        .child(slide_card);

    if has_multi_select {
        slide_stage_wrapper = slide_stage_wrapper.child(render_multi_shape_align_bar(
            locale,
            active_idx,
            multi_shape_ids,
            display_w,
            multi_selected_shapes,
            theme,
            Arc::clone(&bridge),
        ));
    } else if let Some(hit) = selected_hit {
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
            table_cell_target,
            table_cell_draft,
            ai_popover_open,
            note_popover_open,
            theme,
            Arc::clone(&bridge),
        ));

        if can_edit && inline_edit_open.get() && hit.table_dims.is_none() {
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
        } else if can_edit
            && hit.table_dims.is_some()
            && let Some((ref target_anchor, row_idx, col_idx)) = table_cell_target.get()
            && target_anchor == &hit.anchor
        {
            slide_stage_wrapper = slide_stage_wrapper.child(render_anchored_table_cell_editor(
                snap,
                active_idx,
                hit,
                row_idx,
                col_idx,
                display_w,
                display_h,
                scale_x,
                scale_y,
                table_cell_target,
                table_cell_draft,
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
    peers_pt: Vec<(f32, f32, f32, f32)>,
    is_multi_member: bool,
    scale_x: f32,
    scale_y: f32,
    display_to_pt_x: f32,
    display_to_pt_y: f32,
    page_w_pt: f32,
    page_h_pt: f32,
    can_edit: bool,
    inline_edit_open: Signal<bool>,
    inline_edit_draft: Signal<String>,
    multi_selected_shapes: Signal<Vec<String>>,
    active_snap_guides: Signal<Vec<SnapGuideLine>>,
    snap_guide_epoch: Signal<u64>,
    table_cell_target: Signal<Option<(String, usize, usize)>>,
    table_cell_draft: Signal<String>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let base = theme.base;
    let is_selected = snap
        .selection
        .as_ref()
        .is_some_and(|s| s.anchor == hit.anchor);
    let active_sel_anchor = snap.selection.as_ref().map(|s| s.anchor.clone());
    let has_pending = snap.anchor_has_pending_proposal(&hit.anchor);
    let note_num = snap.review_note_number_for_anchor(&hit.anchor);

    let (bg, border) = if is_selected || is_multi_member {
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
    let is_table = hit.table_dims.is_some();
    let first_cell_text = hit
        .table_cells
        .as_ref()
        .and_then(|rows| rows.first())
        .and_then(|row| row.first())
        .cloned()
        .unwrap_or_default();
    let b_press = Arc::clone(&bridge);

    let mut box_el = view()
        .on_press(move |e: &PressEvent| {
            let additive = can_edit && (e.modifiers.shift || e.modifiers.cmd || e.modifiers.ctrl);
            if additive {
                inline_edit_open.set(false);
                table_cell_target.set(None);
                multi_selected_shapes.update(|list| {
                    if list.is_empty()
                        && let Some(ref cur_sel) = active_sel_anchor
                        && cur_sel != &anchor
                    {
                        list.push(cur_sel.clone());
                    }
                    if let Some(pos) = list.iter().position(|a| a == &anchor) {
                        list.remove(pos);
                    } else {
                        list.push(anchor.clone());
                    }
                });
                b_press.send(OfficeUiCommand::SelectAnchor {
                    anchor: anchor.clone(),
                    label: label.clone(),
                    formula_or_raw: raw_excerpt.clone(),
                    editable,
                });
                return;
            }

            multi_selected_shapes.set(Vec::new());
            active_snap_guides.set(Vec::new());
            b_press.send(OfficeUiCommand::SelectAnchor {
                anchor: anchor.clone(),
                label: label.clone(),
                formula_or_raw: raw_excerpt.clone(),
                editable,
            });
            if can_edit && is_table && e.clicks >= 2 {
                inline_edit_open.set(false);
                table_cell_draft.set(first_cell_text.clone());
                table_cell_target.set(Some((anchor.clone(), 0, 0)));
            } else if can_edit && editable && e.clicks >= 2 {
                table_cell_target.set(None);
                inline_edit_draft.set(raw_excerpt.clone().unwrap_or_default());
                inline_edit_open.set(true);
            } else if !is_selected {
                inline_edit_open.set(false);
                table_cell_target.set(None);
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

    // Direct canvas drag-move in Edit mode (`PptxTransformShape`) with smart snap guides.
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
            let snapped = compute_shape_drag_snap(
                base_x_pt + dx_pt,
                base_y_pt + dy_pt,
                base_w_pt,
                base_h_pt,
                &peers_pt,
                page_w_pt,
                page_h_pt,
                SLIDE_SNAP_THRESHOLD_PT,
            );
            let next_x = snapped.x_pt.round() as i32;
            let next_y = snapped.y_pt.round() as i32;
            active_snap_guides.set(snapped.guides);
            snap_guide_epoch.update(|ep| *ep = ep.saturating_add(1));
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

fn render_multi_shape_align_bar(
    locale: vibex_nsh_ui::NshLocale,
    slide_idx: usize,
    shape_ids: Vec<String>,
    slide_w: f32,
    multi_selected_shapes: Signal<Vec<String>>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let base = theme.base;
    let count = shape_ids.len();
    let mut bar = view()
        .p(px(3.0))
        .rounded(px(10.0))
        .bg(theme.island_bg)
        .border_1()
        .border_color(theme.island_rim)
        .shadow_lg()
        .flex_row()
        .items_center()
        .gap(px(3.0))
        .child(
            text(locale.tr_fmt(
                "{n} selected",
                "已选 {n} 项",
                "已選 {n} 項",
                &[("n", count.to_string())],
            ))
            .px(px(6.0))
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(base.primary),
        );

    let mut actions: Vec<(&'static str, &'static str)> = vec![
        ("left", locale.tr("Left", "左对齐", "靠左")),
        ("center_h", locale.tr("Center H", "水平居中", "水平置中")),
        ("right", locale.tr("Right", "右对齐", "靠右")),
        ("top", locale.tr("Top", "顶对齐", "靠上")),
        ("center_v", locale.tr("Center V", "垂直居中", "垂直置中")),
        ("bottom", locale.tr("Bottom", "底对齐", "靠下")),
    ];
    if count >= 3 {
        actions.push(("distribute_h", locale.tr("Dist H", "水平分布", "水平均分")));
        actions.push(("distribute_v", locale.tr("Dist V", "垂直分布", "垂直均分")));
    }

    for (code, label) in actions {
        let b_al = Arc::clone(&bridge);
        let ids = shape_ids.clone();
        let align_code = code.to_owned();
        bar = bar.child(mini_bar_btn(label, None, false, theme, move || {
            b_al.send(OfficeUiCommand::ApplyEdits(vec![
                OfficeEditOperation::PptxAlignShapes {
                    slide_index: slide_idx,
                    shape_ids: ids.clone(),
                    alignment: align_code.clone(),
                },
            ]));
        }));
    }

    bar = bar.child(icon_btn(
        icons::x_mark(),
        22.0,
        11.5,
        base.fg_muted,
        false,
        base,
        move || multi_selected_shapes.set(Vec::new()),
    ));

    view()
        .absolute()
        .left(px(0.0))
        .w(px(slide_w))
        .top(px(-36.0))
        .pointer_events(PointerEvents::BoxNone)
        .flex_row()
        .justify_center()
        .child(view().pointer_events(PointerEvents::Auto).child(bar))
        .into_element()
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
    table_cell_target: Signal<Option<(String, usize, usize)>>,
    table_cell_draft: Signal<String>,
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

    let is_table = hit.table_dims.is_some();
    let bar_w_est = if can_edit {
        if is_table { 580.0_f32 } else { 780.0_f32 }
    } else {
        230.0_f32
    };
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
    let cur_bullets = hit.has_bullets;
    let cur_spacing_pct = hit.line_spacing_pct.unwrap_or(100);
    let next_spacing_pct = match cur_spacing_pct {
        0..=105 => 120u16,
        106..=135 => 150u16,
        136..=175 => 200u16,
        _ => 100u16,
    };
    let spacing_label = format!("{:.1}×", (cur_spacing_pct as f32) / 100.0);
    let cur_opacity_pct = hit.fill_opacity_pct.unwrap_or(100);
    let next_opacity_pct = match cur_opacity_pct {
        88..=100 => 75u8,
        63..=87 => 50u8,
        38..=62 => 25u8,
        _ => 100u8,
    };
    let opacity_label = format!("{cur_opacity_pct}%");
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
        if let (Some((rows, cols)), Some(sid)) = (hit.table_dims, shape_id.as_ref()) {
            let cells_open = table_cell_target
                .get()
                .is_some_and(|(ref a, _, _)| a == &hit.anchor);
            let a_tbl = hit.anchor.clone();
            let first_cell = hit
                .table_cells
                .as_ref()
                .and_then(|r| r.first())
                .and_then(|c| c.first())
                .cloned()
                .unwrap_or_default();

            bar = bar
                .child(
                    text(format!("{rows}×{cols}"))
                        .px(px(5.0))
                        .text_size(px(11.0))
                        .tabular_nums()
                        .font_family(SharedString::from("monospace"))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(base.primary),
                )
                .child(mini_bar_btn(
                    locale.tr("Edit cells", "编辑单元格", "編輯儲存格"),
                    Some(icons::pencil()),
                    cells_open,
                    theme,
                    move || {
                        if cells_open {
                            table_cell_target.set(None);
                        } else {
                            inline_edit_open.set(false);
                            table_cell_draft.set(first_cell.clone());
                            table_cell_target.set(Some((a_tbl.clone(), 0, 0)));
                        }
                    },
                ));

            let b_add_r = Arc::clone(&bridge);
            let s_add_r = sid.clone();
            bar = bar.child(mini_bar_btn(
                locale.tr("+Row", "+行", "+列"),
                None,
                false,
                theme,
                move || {
                    b_add_r.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::PptxModifyTableStructure {
                            slide_index: slide_idx,
                            shape_id: s_add_r.clone(),
                            action: "add_row".to_owned(),
                            index: None,
                        },
                    ]));
                },
            ));
            if rows > 1 {
                let b_del_r = Arc::clone(&bridge);
                let s_del_r = sid.clone();
                bar = bar.child(mini_bar_btn(
                    locale.tr("-Row", "-行", "-列"),
                    None,
                    false,
                    theme,
                    move || {
                        b_del_r.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxModifyTableStructure {
                                slide_index: slide_idx,
                                shape_id: s_del_r.clone(),
                                action: "delete_row".to_owned(),
                                index: None,
                            },
                        ]));
                    },
                ));
            }
            let b_add_c = Arc::clone(&bridge);
            let s_add_c = sid.clone();
            bar = bar.child(mini_bar_btn(
                locale.tr("+Col", "+列", "+欄"),
                None,
                false,
                theme,
                move || {
                    b_add_c.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::PptxModifyTableStructure {
                            slide_index: slide_idx,
                            shape_id: s_add_c.clone(),
                            action: "add_col".to_owned(),
                            index: None,
                        },
                    ]));
                },
            ));
            if cols > 1 {
                let b_del_c = Arc::clone(&bridge);
                let s_del_c = sid.clone();
                bar = bar.child(mini_bar_btn(
                    locale.tr("-Col", "-列", "-欄"),
                    None,
                    false,
                    theme,
                    move || {
                        b_del_c.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxModifyTableStructure {
                                slide_index: slide_idx,
                                shape_id: s_del_c.clone(),
                                action: "delete_col".to_owned(),
                                index: None,
                            },
                        ]));
                    },
                ));
            }
            let b_ch = Arc::clone(&bridge);
            let s_ch = sid.clone();
            let b_cv = Arc::clone(&bridge);
            let s_cv = sid.clone();
            bar = bar
                .child(mini_bar_btn(
                    locale.tr("Ctr H", "居中", "置中"),
                    None,
                    false,
                    theme,
                    move || {
                        b_ch.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxAlignShapes {
                                slide_index: slide_idx,
                                shape_ids: vec![s_ch.clone()],
                                alignment: "center_h".to_owned(),
                            },
                        ]));
                    },
                ))
                .child(mini_bar_btn(
                    locale.tr("Ctr V", "垂中", "垂中"),
                    None,
                    false,
                    theme,
                    move || {
                        b_cv.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxAlignShapes {
                                slide_index: slide_idx,
                                shape_ids: vec![s_cv.clone()],
                                alignment: "center_v".to_owned(),
                            },
                        ]));
                    },
                ));
        } else if let Some(ref sid) = shape_id {
            let b_dec = Arc::clone(&bridge);
            let s_dec = sid.clone();
            let b_inc = Arc::clone(&bridge);
            let s_inc = sid.clone();
            let b_bold = Arc::clone(&bridge);
            let s_bold = sid.clone();
            let b_ital = Arc::clone(&bridge);
            let s_ital = sid.clone();
            let b_bull = Arc::clone(&bridge);
            let s_bull = sid.clone();
            let b_sp = Arc::clone(&bridge);
            let s_sp = sid.clone();
            let b_fg = Arc::clone(&bridge);
            let s_fg = sid.clone();
            let b_fill = Arc::clone(&bridge);
            let s_fill = sid.clone();
            let b_op = Arc::clone(&bridge);
            let s_op = sid.clone();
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
                            fill_opacity_pct: None,
                            bullet: None,
                            line_spacing_pct: None,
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
                            fill_opacity_pct: None,
                            bullet: None,
                            line_spacing_pct: None,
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
                            fill_opacity_pct: None,
                            bullet: None,
                            line_spacing_pct: None,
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
                            fill_opacity_pct: None,
                            bullet: None,
                            line_spacing_pct: None,
                        },
                    ]));
                }))
                .child(mini_bar_btn("•", None, cur_bullets, theme, move || {
                    b_bull.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::PptxPatchShapeStyle {
                            slide_index: slide_idx,
                            shape_id: s_bull.clone(),
                            bold: None,
                            italic: None,
                            underline: None,
                            font_size_pt: None,
                            text_color: None,
                            fill_color: None,
                            alignment: None,
                            stroke_color: None,
                            stroke_width_pt: None,
                            rotation_deg: None,
                            fill_opacity_pct: None,
                            bullet: Some(!cur_bullets),
                            line_spacing_pct: None,
                        },
                    ]));
                }))
                .child(mini_bar_btn(
                    &spacing_label,
                    None,
                    cur_spacing_pct != 100,
                    theme,
                    move || {
                        b_sp.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxPatchShapeStyle {
                                slide_index: slide_idx,
                                shape_id: s_sp.clone(),
                                bold: None,
                                italic: None,
                                underline: None,
                                font_size_pt: None,
                                text_color: None,
                                fill_color: None,
                                alignment: None,
                                stroke_color: None,
                                stroke_width_pt: None,
                                rotation_deg: None,
                                fill_opacity_pct: None,
                                bullet: None,
                                line_spacing_pct: Some(next_spacing_pct),
                            },
                        ]));
                    },
                ))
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
                                fill_opacity_pct: None,
                                bullet: None,
                                line_spacing_pct: None,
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
                                fill_opacity_pct: None,
                                bullet: None,
                                line_spacing_pct: None,
                            },
                        ]));
                    },
                ))
                .child(mini_bar_btn(
                    &opacity_label,
                    None,
                    cur_opacity_pct < 100,
                    theme,
                    move || {
                        b_op.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxPatchShapeStyle {
                                slide_index: slide_idx,
                                shape_id: s_op.clone(),
                                bold: None,
                                italic: None,
                                underline: None,
                                font_size_pt: None,
                                text_color: None,
                                fill_color: None,
                                alignment: None,
                                stroke_color: None,
                                stroke_width_pt: None,
                                rotation_deg: None,
                                fill_opacity_pct: Some(next_opacity_pct),
                                bullet: None,
                                line_spacing_pct: None,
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
                                fill_opacity_pct: None,
                                bullet: None,
                                line_spacing_pct: None,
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
                                fill_opacity_pct: None,
                                bullet: None,
                                line_spacing_pct: None,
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
                            fill_opacity_pct: None,
                            bullet: None,
                            line_spacing_pct: None,
                        },
                    ]));
                }));
            }

            let b_ch = Arc::clone(&bridge);
            let s_ch = sid.clone();
            let b_cv = Arc::clone(&bridge);
            let s_cv = sid.clone();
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
                    locale.tr("Ctr H", "居中", "置中"),
                    None,
                    false,
                    theme,
                    move || {
                        b_ch.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxAlignShapes {
                                slide_index: slide_idx,
                                shape_ids: vec![s_ch.clone()],
                                alignment: "center_h".to_owned(),
                            },
                        ]));
                    },
                ))
                .child(mini_bar_btn(
                    locale.tr("Ctr V", "垂中", "垂中"),
                    None,
                    false,
                    theme,
                    move || {
                        b_cv.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxAlignShapes {
                                slide_index: slide_idx,
                                shape_ids: vec![s_cv.clone()],
                                alignment: "center_v".to_owned(),
                            },
                        ]));
                    },
                ))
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

        if hit.editable && !is_table {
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
                table_cell_target.set(None);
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
fn render_anchored_table_cell_editor(
    snap: &OfficeUiSnapshot,
    slide_idx: usize,
    hit: &OfficeHitBox,
    row_idx: usize,
    col_idx: usize,
    slide_w: f32,
    slide_h: f32,
    scale_x: f32,
    scale_y: f32,
    table_cell_target: Signal<Option<(String, usize, usize)>>,
    table_cell_draft: Signal<String>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let Some((raw_rows, raw_cols)) = hit.table_dims else {
        return view().into_element();
    };
    let Some(shape_id) = extract_shape_id(&hit.anchor) else {
        return view().into_element();
    };
    let rows = (raw_rows as usize).max(1);
    let cols = (raw_cols as usize).max(1);
    let r_cur = row_idx.min(rows - 1);
    let c_cur = col_idx.min(cols - 1);
    let cells = hit.table_cells.clone().unwrap_or_default();

    let x = (hit.x_px * scale_x).max(4.0);
    let y = (hit.y_px * scale_y).max(4.0);
    let h = (hit.height_px * scale_y).max(24.0);
    let panel_w = 340.0_f32.min((slide_w - 12.0).max(240.0));
    let left = x.clamp(4.0, (slide_w - panel_w - 4.0).max(4.0));
    let top = if y + h + 180.0 <= slide_h {
        y + h + 8.0
    } else {
        (y + 8.0).min((slide_h - 160.0).max(4.0))
    };

    let visible_rows = rows.min(6);
    let visible_cols = cols.min(6);
    let mut grid = view().w_full().flex_col().gap(px(3.0));
    for r in 0..visible_rows {
        let mut row_el = view().w_full().flex_row().items_center().gap(px(3.0));
        for c in 0..visible_cols {
            let active = r == r_cur && c == c_cur;
            let cell_val = cells
                .get(r)
                .and_then(|row| row.get(c))
                .cloned()
                .unwrap_or_default();
            let display = if cell_val.trim().is_empty() {
                format!("R{}C{}", r + 1, c + 1)
            } else {
                cell_val.clone()
            };
            let a_pick = hit.anchor.clone();
            row_el = row_el.child(
                button()
                    .on_press(move || {
                        table_cell_draft.set(cell_val.clone());
                        table_cell_target.set(Some((a_pick.clone(), r, c)));
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(22.0))
                    .px(px(5.0))
                    .rounded(px(5.0))
                    .bg(if active {
                        theme.selection_wash
                    } else {
                        theme.sub_well_bg
                    })
                    .border_1()
                    .border_color(if active {
                        base.primary
                    } else {
                        base.card_border
                    })
                    .flex_row()
                    .items_center()
                    .child(
                        text(display)
                            .text_size(px(10.5))
                            .text_color(if active { base.primary } else { base.fg })
                            .truncate(),
                    ),
            );
        }
        grid = grid.child(row_el);
    }

    let next_rc = if c_cur + 1 < cols {
        (r_cur, c_cur + 1)
    } else if r_cur + 1 < rows {
        (r_cur + 1, 0)
    } else {
        (r_cur, c_cur)
    };
    let next_cell_val = cells
        .get(next_rc.0)
        .and_then(|row| row.get(next_rc.1))
        .cloned()
        .unwrap_or_default();

    let b_submit = Arc::clone(&bridge);
    let sid_submit = shape_id.clone();
    let a_submit = hit.anchor.clone();
    let next_val_submit = next_cell_val.clone();
    let b_apply = bridge;
    let sid_apply = shape_id;
    let a_apply = hit.anchor.clone();

    view()
        .absolute()
        .left(px(left))
        .top(px(top))
        .w(px(panel_w))
        .p(px(9.0))
        .rounded(px(10.0))
        .bg(theme.island_bg)
        .border_2()
        .border_color(base.primary)
        .shadow_lg()
        .flex_col()
        .gap(px(6.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(locale.tr_fmt(
                        "Table cell R{r}C{c}",
                        "编辑表格单元格 R{r}C{c}",
                        "編輯表格儲存格 R{r}C{c}",
                        &[
                            ("r", (r_cur + 1).to_string()),
                            ("c", (c_cur + 1).to_string()),
                        ],
                    ))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(base.fg),
                )
                .child(icon_btn(
                    icons::x_mark(),
                    20.0,
                    11.0,
                    base.fg_muted,
                    false,
                    base,
                    move || table_cell_target.set(None),
                )),
        )
        .child(grid)
        .child(
            view()
                .w_full()
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(7.0))
                .bg(base.field_bg(false))
                .border_1()
                .border_color(base.input_border)
                .flex_row()
                .items_center()
                .child(
                    input()
                        .value(move || table_cell_draft.get())
                        .placeholder(locale.tr(
                            "Enter cell text (Enter to save & advance)",
                            "输入单元格内容（按 Enter 保存并跳至下一格）",
                            "輸入儲存格內容（按 Enter 儲存並跳至下一格）",
                        ))
                        .placeholder_color(base.fg_muted)
                        .caret_color(base.primary)
                        .text_size(px(12.0))
                        .text_color(base.fg)
                        .auto_focus(true)
                        .w_full()
                        .on_change(move |v: &str| table_cell_draft.set(v.to_owned()))
                        .on_key_press(move |k: &str| {
                            if k == "Escape" {
                                table_cell_target.set(None);
                            }
                        })
                        .on_submit(move |v: &str| {
                            b_submit.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::PptxEditTableCell {
                                    slide_index: slide_idx,
                                    shape_id: sid_submit.clone(),
                                    row_index: r_cur,
                                    col_index: c_cur,
                                    text: v.to_owned(),
                                },
                            ]));
                            if next_rc != (r_cur, c_cur) {
                                table_cell_draft.set(next_val_submit.clone());
                                table_cell_target.set(Some((
                                    a_submit.clone(),
                                    next_rc.0,
                                    next_rc.1,
                                )));
                            } else {
                                table_cell_target.set(None);
                            }
                        }),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .justify_end()
                .gap(px(6.0))
                .child(secondary_btn(
                    locale.tr("Close", "关闭", "關閉"),
                    None,
                    false,
                    false,
                    24.0,
                    base,
                    move || table_cell_target.set(None),
                ))
                .child(primary_btn(
                    locale.tr("Apply", "保存", "儲存"),
                    Some(icons::check()),
                    false,
                    24.0,
                    base,
                    move || {
                        let val = table_cell_draft.get_untracked();
                        b_apply.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxEditTableCell {
                                slide_index: slide_idx,
                                shape_id: sid_apply.clone(),
                                row_index: r_cur,
                                col_index: c_cur,
                                text: val,
                            },
                        ]));
                        if next_rc != (r_cur, c_cur) {
                            table_cell_draft.set(next_cell_val.clone());
                            table_cell_target.set(Some((a_apply.clone(), next_rc.0, next_rc.1)));
                        } else {
                            table_cell_target.set(None);
                        }
                    },
                )),
        )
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
                slide.hidden,
                has_pending,
                note_num,
                locale,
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
    hidden: bool,
    has_pending: bool,
    note_num: Option<usize>,
    locale: vibex_nsh_ui::NshLocale,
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
                text(clean_human_label(&title, "", locale))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(base.fg)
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
                        .text_color(if hidden { base.fg_muted } else { base.fg })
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

    let mut thumb_frame = view()
        .relative()
        .w(px(260.0))
        .h(px(146.25))
        .rounded(px(7.0))
        .bg(theme.paper_surface)
        .border_1()
        .border_color(theme.paper_border)
        .overflow_hidden()
        .child(preview);
    if hidden {
        thumb_frame = thumb_frame.opacity(0.55).child(
            view()
                .absolute()
                .top(px(6.0))
                .left(px(6.0))
                .px(px(6.0))
                .h(px(18.0))
                .rounded(px(5.0))
                .bg(theme.island_bg)
                .border_1()
                .border_color(theme.island_rim)
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(
                    svg(icons::eye_off())
                        .size(px(10.5))
                        .text_color(base.fg_muted),
                )
                .child(
                    text(locale.tr("Hidden", "已隐藏", "已隱藏"))
                        .text_size(px(10.0))
                        .text_color(base.fg_muted),
                ),
        );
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
        .child(thumb_frame)
        .child(header)
        .into_element()
}

// ---------------------------------------------------------------------------
// Presentation Theater Mode (`OfficePptxViewLayout::Presentation`)
// ---------------------------------------------------------------------------

pub const PRESENTATION_ZOOM_MIN_PCT: u16 = 50;
pub const PRESENTATION_ZOOM_MAX_PCT: u16 = 250;
pub const PRESENTATION_ZOOM_STEP_PCT: i32 = 20;

const PRESENTATION_WHEEL_COOLDOWN: Duration = Duration::from_millis(180);
const PRESENTATION_WHEEL_IDLE_RESET: Duration = Duration::from_millis(280);
const PRESENTATION_WHEEL_LINE_THRESHOLD: f32 = 0.5;
const PRESENTATION_WHEEL_POINT_THRESHOLD: f32 = 48.0;

/// Slide display sizing mode inside Presentation Theater (`OfficePptxViewLayout::Presentation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PresentationScaleMode {
    /// Automatically fits the full slide cleanly inside the theater stage with
    /// clearance for edge navigation controls and the bottom floating HUD.
    #[default]
    Fit,
    /// Maximizes the slide edge-to-edge within the theater stage while
    /// preserving its exact aspect ratio (HUD and arrows float above).
    Fill,
    /// Explicit scale percentage relative to the `Fit` size (`50%`–`250%`).
    Custom(u16),
}

/// Computed slide pixel dimensions and overflow state for Presentation mode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PresentationSlideLayout {
    pub width: f32,
    pub height: f32,
    pub fit_width: f32,
    pub fit_height: f32,
    pub fill_width: f32,
    pub fill_height: f32,
    pub effective_percent: u16,
    pub overflows_viewport: bool,
}

/// Computes responsive slide geometry in Presentation mode so slides fill the
/// available theater stage by default (`Fit`), can maximize edge-to-edge (`Fill`),
/// or zoom cleanly (`50%`–`250%`) with viewport overflow detection.
pub fn compute_presentation_slide_layout(
    stage_w: f32,
    stage_h: f32,
    page_w_pt: f32,
    page_h_pt: f32,
    mode: PresentationScaleMode,
    compact: bool,
) -> PresentationSlideLayout {
    let sw = stage_w.max(320.0);
    let sh = stage_h.max(240.0);
    let pw = page_w_pt.max(100.0);
    let ph = page_h_pt.max(75.0);

    let fit_side = if compact { 20.0 } else { 76.0 };
    let fit_top = if compact { 16.0 } else { 22.0 };
    let fit_bottom = if compact { 68.0 } else { 76.0 };
    let fit_avail_w = (sw - fit_side * 2.0).max(220.0);
    let fit_avail_h = (sh - fit_top - fit_bottom).max(140.0);
    let fit_scale = (fit_avail_w / pw).min(fit_avail_h / ph);
    let fit_width = (pw * fit_scale).round().max(220.0);
    let fit_height = (ph * fit_scale).round().max(124.0);

    let fill_pad = if compact { 8.0 } else { 12.0 };
    let fill_avail_w = (sw - fill_pad * 2.0).max(240.0);
    let fill_avail_h = (sh - fill_pad * 2.0).max(150.0);
    let fill_scale = (fill_avail_w / pw).min(fill_avail_h / ph);
    let fill_width = (pw * fill_scale).round().max(fit_width);
    let fill_height = (ph * fill_scale).round().max(fit_height);

    let (width, height, effective_percent) = match mode {
        PresentationScaleMode::Fit => (fit_width, fit_height, 100),
        PresentationScaleMode::Fill => {
            let pct = ((fill_width / fit_width.max(1.0)) * 100.0).round().clamp(
                PRESENTATION_ZOOM_MIN_PCT as f32,
                PRESENTATION_ZOOM_MAX_PCT as f32,
            ) as u16;
            (fill_width, fill_height, pct)
        }
        PresentationScaleMode::Custom(pct) => {
            let clamped = pct.clamp(PRESENTATION_ZOOM_MIN_PCT, PRESENTATION_ZOOM_MAX_PCT);
            let factor = clamped as f32 / 100.0;
            let w = (fit_width * factor).round().max(200.0);
            let h = (fit_height * factor).round().max(112.0);
            (w, h, clamped)
        }
    };

    let overflows_viewport = width > sw - 8.0 || height > sh - 8.0;
    PresentationSlideLayout {
        width,
        height,
        fit_width,
        fit_height,
        fill_width,
        fill_height,
        effective_percent,
        overflows_viewport,
    }
}

/// Steps presentation slide scale up/down cleanly relative to `Fit = 100%`.
pub fn step_presentation_scale(
    _mode: PresentationScaleMode,
    layout: PresentationSlideLayout,
    delta_pct: i32,
    snap_to_fit: bool,
) -> PresentationScaleMode {
    let next = (layout.effective_percent as i32 + delta_pct).clamp(
        PRESENTATION_ZOOM_MIN_PCT as i32,
        PRESENTATION_ZOOM_MAX_PCT as i32,
    ) as u16;
    if snap_to_fit && next == 100 {
        PresentationScaleMode::Fit
    } else {
        PresentationScaleMode::Custom(next)
    }
}

/// Toggles between `Fit` and `Fill` (or resets `Custom` zoom back to `Fit`).
pub fn toggle_presentation_fit_fill(mode: PresentationScaleMode) -> PresentationScaleMode {
    match mode {
        PresentationScaleMode::Fit => PresentationScaleMode::Fill,
        PresentationScaleMode::Fill | PresentationScaleMode::Custom(_) => {
            PresentationScaleMode::Fit
        }
    }
}

/// Debounced wheel accumulator state so a single mouse notch or trackpad flick
/// steps exactly one slide without skipping.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PresentationWheelState {
    pub accum: f32,
    pub last_event_at: Option<Instant>,
    pub last_step_at: Option<Instant>,
}

/// Evaluates a non-modifier wheel gesture in Presentation mode and returns
/// `Some(1)` for next slide, `Some(-1)` for previous slide, or `None`.
pub fn evaluate_presentation_wheel_step(
    state: &mut PresentationWheelState,
    delta: WheelDelta,
    now: Instant,
) -> Option<i32> {
    if state
        .last_step_at
        .is_some_and(|t| now.saturating_duration_since(t) < PRESENTATION_WHEEL_COOLDOWN)
    {
        state.accum = 0.0;
        state.last_event_at = Some(now);
        return None;
    }

    if state
        .last_event_at
        .is_some_and(|t| now.saturating_duration_since(t) > PRESENTATION_WHEEL_IDLE_RESET)
    {
        state.accum = 0.0;
    }
    state.last_event_at = Some(now);

    let (impulse, threshold) = match delta {
        WheelDelta::Lines(l) => {
            let primary = if l.y.abs() >= l.x.abs() { l.y } else { l.x };
            (primary, PRESENTATION_WHEEL_LINE_THRESHOLD)
        }
        WheelDelta::Points(p) => {
            let primary = if p.y.0.abs() >= p.x.0.abs() {
                p.y.0
            } else {
                p.x.0
            };
            (primary, PRESENTATION_WHEEL_POINT_THRESHOLD)
        }
    };

    if impulse.abs() < f32::EPSILON {
        return None;
    }
    if state.accum != 0.0 && state.accum.signum() != impulse.signum() {
        state.accum = 0.0;
    }
    state.accum += impulse;

    if state.accum.abs() >= threshold {
        let dir = if state.accum > 0.0 { 1 } else { -1 };
        state.accum = 0.0;
        state.last_step_at = Some(now);
        Some(dir)
    } else {
        None
    }
}

fn active_presentation_slide_metrics(
    snap: &OfficeUiSnapshot,
) -> (usize, usize, Vec<bool>, f32, f32) {
    let (slide_total, hidden_flags) = snap
        .document
        .as_ref()
        .map(|doc| match &doc.summary {
            OfficeFormatSummary::Pptx(p) => (
                p.slide_count.max(1),
                p.slides.iter().map(|s| s.hidden).collect::<Vec<bool>>(),
            ),
            _ => {
                let len = snap.rendered_pages.len().max(1);
                (len, vec![false; len])
            }
        })
        .unwrap_or_else(|| (1, vec![false]));
    let cur = snap.active_page_or_slide.min(slide_total.saturating_sub(1));
    let active_page = snap
        .rendered_pages
        .iter()
        .find(|p| p.index == cur)
        .or_else(|| snap.rendered_pages.first());
    let (pw, ph) = active_page
        .map(|p| (p.page_width_pt.max(100.0), p.page_height_pt.max(75.0)))
        .unwrap_or((720.0, 405.0));
    (cur, slide_total, hidden_flags, pw, ph)
}

#[allow(clippy::too_many_arguments)]
pub fn render_persistent_pptx_presentation_stage(
    effective_snap: Memo<Arc<OfficeUiSnapshot>>,
    viewport_size: Signal<(f32, f32)>,
    scale_mode: Signal<PresentationScaleMode>,
    elapsed_secs: Signal<u64>,
    notes_open: Signal<bool>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let initial_size = viewport_size.get_untracked();
    let stage_size = signal((initial_size.0.max(320.0), initial_size.1.max(240.0)));
    let wheel_nav = signal(PresentationWheelState::default());
    let wheel_zoom_accum = signal(0.0_f32);

    let step_slide = {
        let b = Arc::clone(&bridge);
        move |delta: i32| {
            let target = effective_snap.with_untracked(|s| {
                let (cur, _total, hidden_flags, _, _) = active_presentation_slide_metrics(s);
                let next = next_visible_presentation_slide(&hidden_flags, cur, delta);
                (next != cur).then_some(next)
            });
            if let Some(next) = target {
                b.send(OfficeUiCommand::SelectPageOrSlide(next));
            }
        }
    };

    let step_zoom = move |delta_pct: i32, snap_to_fit: bool| {
        let (sw, sh) = stage_size.get_untracked();
        let (compact, pw, ph) = effective_snap.with_untracked(|s| {
            let (_, _, _, pw, ph) = active_presentation_slide_metrics(s);
            (s.compact_mode || sw < 720.0, pw, ph)
        });
        let cur_mode = scale_mode.get_untracked();
        let layout = compute_presentation_slide_layout(sw, sh, pw, ph, cur_mode, compact);
        scale_mode.set(step_presentation_scale(
            cur_mode,
            layout,
            delta_pct,
            snap_to_fit,
        ));
    };

    // Presentation-scoped keybindings attached to this stage's `Owner`:
    // registered on enter and cleaned up automatically upon exiting presentation.
    let pres_nav_opts = KeyOptions {
        when: nsh_core::keymap::When::NotEditing,
        repeat: true,
        over_focused: nsh_core::keymap::OverFocused::Pointer,
        ..KeyOptions::default()
    };
    let pres_toggle_opts = KeyOptions {
        when: nsh_core::keymap::When::NotEditing,
        repeat: false,
        over_focused: nsh_core::keymap::OverFocused::Pointer,
        ..KeyOptions::default()
    };

    for next_key in ["space", "enter", "n"] {
        let step = step_slide.clone();
        on_key_with(next_key, pres_nav_opts, move |_| step(1));
    }
    for prev_key in ["shift+space", "p"] {
        let step = step_slide.clone();
        on_key_with(prev_key, pres_nav_opts, move |_| step(-1));
    }
    {
        let b = Arc::clone(&bridge);
        on_key_with("home", pres_toggle_opts, move |_| {
            let target = effective_snap.with_untracked(|s| {
                let (cur, _, hidden_flags, _, _) = active_presentation_slide_metrics(s);
                let first = first_visible_presentation_slide(&hidden_flags);
                (cur != first).then_some(first)
            });
            if let Some(first) = target {
                b.send(OfficeUiCommand::SelectPageOrSlide(first));
            }
        });
    }
    {
        let b = Arc::clone(&bridge);
        on_key_with("end", pres_toggle_opts, move |_| {
            let target = effective_snap.with_untracked(|s| {
                let (cur, _, hidden_flags, _, _) = active_presentation_slide_metrics(s);
                let last = last_visible_presentation_slide(&hidden_flags);
                (cur != last).then_some(last)
            });
            if let Some(last) = target {
                b.send(OfficeUiCommand::SelectPageOrSlide(last));
            }
        });
    }
    on_key_with("f", pres_toggle_opts, move |_| {
        scale_mode.update(|m| *m = toggle_presentation_fit_fill(*m));
    });
    on_key_with("0", pres_toggle_opts, move |_| {
        scale_mode.set(PresentationScaleMode::Fit);
    });
    for zoom_in_key in ["=", "shift+="] {
        on_key_with(zoom_in_key, pres_nav_opts, move |_| {
            step_zoom(PRESENTATION_ZOOM_STEP_PCT, true);
        });
    }
    on_key_with("-", pres_nav_opts, move |_| {
        step_zoom(-PRESENTATION_ZOOM_STEP_PCT, true);
    });
    on_key_with("s", pres_toggle_opts, move |_| {
        notes_open.update(|open| *open = !*open);
    });

    let step_wheel = step_slide.clone();
    view()
        .w_full()
        .h_full()
        .relative()
        .bg(rgb(0x0B0E14))
        .on_layout(move |bounds: &Bounds<Points>| {
            let w = bounds.size.width.0;
            let h = bounds.size.height.0;
            if w > 0.0 && h > 0.0 {
                let (prev_w, prev_h) = stage_size.get_untracked();
                if (w - prev_w).abs() > 1.0 || (h - prev_h).abs() > 1.0 {
                    stage_size.set((w, h));
                }
            }
        })
        .on_wheel(move |e: &WheelEvent| {
            if e.modifiers.ctrl || e.modifiers.cmd {
                let pct_delta = match e.delta {
                    WheelDelta::Lines(l) => -l.y * 10.0,
                    WheelDelta::Points(p) => -p.y.0 * 0.25,
                };
                if pct_delta.abs() > f32::EPSILON {
                    let next_acc = wheel_zoom_accum.get_untracked() + pct_delta;
                    let step = next_acc.trunc() as i32;
                    if step != 0 {
                        wheel_zoom_accum.set(next_acc - step as f32);
                        step_zoom(step, false);
                    } else {
                        wheel_zoom_accum.set(next_acc);
                    }
                }
                return;
            }

            let (sw, sh) = stage_size.get_untracked();
            let (compact, pw, ph) = effective_snap.with_untracked(|s| {
                let (_, _, _, pw, ph) = active_presentation_slide_metrics(s);
                (s.compact_mode || sw < 720.0, pw, ph)
            });
            let layout = compute_presentation_slide_layout(
                sw,
                sh,
                pw,
                ph,
                scale_mode.get_untracked(),
                compact,
            );
            if layout.overflows_viewport {
                return;
            }

            let mut nav = wheel_nav.get_untracked();
            let dir = evaluate_presentation_wheel_step(&mut nav, e.delta, Instant::now());
            wheel_nav.set(nav);
            if let Some(delta) = dir {
                step_wheel(delta);
            }
        })
        .child(dynamic(move || {
            let snap = effective_snap.get();
            let Some(doc) = snap.document.as_ref() else {
                return view().w_full().h_full().into_element();
            };
            let theme = OfficeTheme::from_snapshot(&snap);
            let (sw, sh) = stage_size.get();
            render_pptx_presentation_stage_inner(
                &snap,
                doc,
                sw,
                sh,
                scale_mode,
                elapsed_secs,
                notes_open,
                theme,
                Arc::clone(&bridge),
            )
        }))
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_pptx_presentation_stage_inner(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    stage_w: f32,
    stage_h: f32,
    scale_mode: Signal<PresentationScaleMode>,
    elapsed_secs: Signal<u64>,
    notes_open: Signal<bool>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let compact = snap.compact_mode || stage_w < 720.0;
    let narrow_hud = stage_w < 680.0;

    let (slide_total, hidden_flags) = match &doc.summary {
        OfficeFormatSummary::Pptx(p) => (
            p.slide_count.max(1),
            p.slides.iter().map(|s| s.hidden).collect::<Vec<bool>>(),
        ),
        _ => {
            let len = snap.rendered_pages.len().max(1);
            (len, vec![false; len])
        }
    };
    let cur = snap.active_page_or_slide.min(slide_total.saturating_sub(1));
    let prev_target = next_visible_presentation_slide(&hidden_flags, cur, -1);
    let next_target = next_visible_presentation_slide(&hidden_flags, cur, 1);
    let can_prev = prev_target != cur;
    let can_next = next_target != cur;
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

    let cur_mode = scale_mode.get();
    let (page_w_pt, page_h_pt) = active_page
        .map(|entry| {
            (
                entry.page_width_pt.max(100.0),
                entry.page_height_pt.max(75.0),
            )
        })
        .unwrap_or((720.0, 405.0));
    let layout = compute_presentation_slide_layout(
        stage_w, stage_h, page_w_pt, page_h_pt, cur_mode, compact,
    );

    let b_stage_click = Arc::clone(&bridge);
    let b_stage_swipe = Arc::clone(&bridge);
    let slide_body: AnyElement = if let Some(entry) = active_page {
        let mut slide_card = view()
            .w(px(layout.width))
            .h(px(layout.height))
            .rounded(px(8.0))
            .bg(theme.paper_surface)
            .shadow_lg()
            .overflow_hidden()
            .child(
                image(entry.image_src.clone())
                    .w(px(layout.width))
                    .h(px(layout.height)),
            );

        if layout.overflows_viewport {
            let b_slide_press = Arc::clone(&bridge);
            let slide_w = layout.width;
            slide_card = slide_card.on_press(move |e: &PressEvent| {
                if e.modifiers.shift || e.position.x.0 < slide_w * 0.22 {
                    if can_prev {
                        b_slide_press.send(OfficeUiCommand::SelectPageOrSlide(prev_target));
                    }
                } else if can_next {
                    b_slide_press.send(OfficeUiCommand::SelectPageOrSlide(next_target));
                }
            });
        }
        slide_card.into_element()
    } else {
        empty_state(
            icons::monitor(),
            locale.tr("Loading slide", "正在加载放映页", "正在載入放映頁"),
            None,
            None,
            base,
        )
    };

    // Sibling Layer 1: Slide canvas (centered when fitting; bidirectional scroll when zoomed > stage).
    let canvas_layer: AnyElement = if layout.overflows_viewport {
        view()
            .w_full()
            .h_full()
            .child(
                scroll().w_full().h_full().child(
                    scroll().horizontal().w_full().child(
                        view()
                            .min_w(px(stage_w))
                            .min_h(px(stage_h))
                            .pt(px(20.0))
                            .pb(px(84.0))
                            .px(px(24.0))
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .child(slide_body),
                    ),
                ),
            )
            .into_element()
    } else {
        let (pad_top, pad_bottom, pad_side) = match cur_mode {
            PresentationScaleMode::Fill => {
                let pad = if compact { 8.0 } else { 12.0 };
                (pad, pad, pad)
            }
            PresentationScaleMode::Fit | PresentationScaleMode::Custom(_) => {
                if compact {
                    (16.0, 68.0, 20.0)
                } else {
                    (22.0, 76.0, 76.0)
                }
            }
        };

        view()
            .w_full()
            .h_full()
            .flex_col()
            .items_center()
            .justify_center()
            .pt(px(pad_top))
            .pb(px(pad_bottom))
            .px(px(pad_side))
            .on_press(move |e: &PressEvent| {
                if e.modifiers.shift || e.position.x.0 < stage_w * 0.22 {
                    if can_prev {
                        b_stage_click.send(OfficeUiCommand::SelectPageOrSlide(prev_target));
                    }
                } else if can_next {
                    b_stage_click.send(OfficeUiCommand::SelectPageOrSlide(next_target));
                }
            })
            .on_pan_end(move |e: &PanEvent| {
                if e.cancelled {
                    return;
                }
                let dx = e.translation.x.0;
                let dy = e.translation.y.0;
                if dx.abs() >= 48.0 && dx.abs() > dy.abs() * 1.2 {
                    if dx < 0.0 && can_next {
                        b_stage_swipe.send(OfficeUiCommand::SelectPageOrSlide(next_target));
                    } else if dx > 0.0 && can_prev {
                        b_stage_swipe.send(OfficeUiCommand::SelectPageOrSlide(prev_target));
                    }
                }
            })
            .child(slide_body)
            .into_element()
    };

    // Sibling Layer 2: Floating Left / Right edge navigation controls.
    let edge_inset = if compact { 8.0 } else { 16.0 };
    let edge_w = if compact { 36.0 } else { 44.0 };
    let edge_h = if compact { 54.0 } else { 68.0 };
    let edge_bg = with_alpha(theme.island_bg, 0.84);
    let edge_hover_bg = theme.island_bg;
    let edge_rim = theme.island_rim;

    let b_edge_prev = Arc::clone(&bridge);
    let prev_tip = locale.tr(
        "Previous slide (Left / Wheel up)",
        "上一页 (← / 滚轮向上)",
        "上一頁 (← / 滾輪向上)",
    );
    let mut left_edge_btn = button()
        .on_press(move || {
            if can_prev {
                b_edge_prev.send(OfficeUiCommand::SelectPageOrSlide(prev_target));
            }
        })
        .w(px(edge_w))
        .h(px(edge_h))
        .rounded(px(14.0))
        .bg(edge_bg)
        .border_1()
        .border_color(edge_rim)
        .shadow_md()
        .flex_row()
        .items_center()
        .justify_center()
        .child(
            svg(icons::chevron_left())
                .size(px(20.0))
                .text_color(if can_prev { base.fg } else { base.fg_muted }),
        );
    if can_prev {
        left_edge_btn =
            left_edge_btn.hover(move |s| s.bg(edge_hover_bg).border_color(base.primary));
    } else {
        left_edge_btn = left_edge_btn.opacity(0.28);
    }

    let b_edge_next = Arc::clone(&bridge);
    let next_tip = locale.tr(
        "Next slide (Right / Space / Click)",
        "下一页 (→ / 空格 / 点击画面)",
        "下一頁 (→ / 空白鍵 / 點擊畫面)",
    );
    let mut right_edge_btn = button()
        .on_press(move || {
            if can_next {
                b_edge_next.send(OfficeUiCommand::SelectPageOrSlide(next_target));
            }
        })
        .w(px(edge_w))
        .h(px(edge_h))
        .rounded(px(14.0))
        .bg(edge_bg)
        .border_1()
        .border_color(edge_rim)
        .shadow_md()
        .flex_row()
        .items_center()
        .justify_center()
        .child(
            svg(icons::chevron_right())
                .size(px(20.0))
                .text_color(if can_next { base.fg } else { base.fg_muted }),
        );
    if can_next {
        right_edge_btn =
            right_edge_btn.hover(move |s| s.bg(edge_hover_bg).border_color(base.primary));
    } else {
        right_edge_btn = right_edge_btn.opacity(0.28);
    }

    let left_edge_overlay = view()
        .absolute()
        .top(px(0.0))
        .bottom(px(64.0))
        .left(px(edge_inset))
        .pointer_events(PointerEvents::BoxNone)
        .flex_col()
        .justify_center()
        .child(
            view()
                .pointer_events(PointerEvents::Auto)
                .tooltip(tonal_tooltip(prev_tip, base))
                .child(left_edge_btn),
        );

    let right_edge_overlay = view()
        .absolute()
        .top(px(0.0))
        .bottom(px(64.0))
        .right(px(edge_inset))
        .pointer_events(PointerEvents::BoxNone)
        .flex_col()
        .justify_center()
        .child(
            view()
                .pointer_events(PointerEvents::Auto)
                .tooltip(tonal_tooltip(next_tip, base))
                .child(right_edge_btn),
        );

    // Sibling Layer 4: Concentric Bottom Floating HUD with Slide Size & Zoom Switcher.
    let b_prev = Arc::clone(&bridge);
    let b_next = Arc::clone(&bridge);
    let b_exit = bridge;

    let nav_group = view()
        .h(px(28.0))
        .px(px(3.0))
        .rounded(px(8.0))
        .bg(theme.sub_well_bg)
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(icon_btn(
            icons::chevron_left(),
            22.0,
            13.0,
            base.fg,
            !can_prev,
            base,
            move || b_prev.send(OfficeUiCommand::SelectPageOrSlide(prev_target)),
        ))
        .child(
            text(format!("{:02} / {:02}", cur + 1, slide_total))
                .px(px(2.0))
                .text_size(px(11.5))
                .tabular_nums()
                .font_family(SharedString::from("monospace"))
                .text_color(base.fg),
        )
        .child(icon_btn(
            icons::chevron_right(),
            22.0,
            13.0,
            base.fg,
            !can_next,
            base,
            move || b_next.send(OfficeUiCommand::SelectPageOrSlide(next_target)),
        ));

    let is_fit = cur_mode == PresentationScaleMode::Fit;
    let is_fill = cur_mode == PresentationScaleMode::Fill;
    let fit_tip = locale.tr("Fit to window (0)", "适应窗口 (0)", "適應視窗 (0)");
    let fill_tip = locale.tr("Fill screen (F)", "满屏显示 (F)", "滿版顯示 (F)");
    let zoom_out_tip = locale.tr("Zoom out (-)", "缩小画面 (-)", "縮小畫面 (-)");
    let zoom_in_tip = locale.tr("Zoom in (+)", "放大画面 (+)", "放大畫面 (+)");
    let reset_tip = locale.tr(
        "Reset to Fit (0)",
        "点击重置为适应窗口 (0)",
        "點擊重設為適應視窗 (0)",
    );

    let mut size_group = view()
        .h(px(28.0))
        .px(px(3.0))
        .rounded(px(8.0))
        .bg(theme.sub_well_bg)
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .child(
            view()
                .tooltip(tonal_tooltip(fit_tip, base))
                .child(mini_bar_btn(
                    locale.tr("Fit", "适应", "適應"),
                    None,
                    is_fit,
                    theme,
                    move || scale_mode.set(PresentationScaleMode::Fit),
                )),
        )
        .child(
            view()
                .tooltip(tonal_tooltip(fill_tip, base))
                .child(mini_bar_btn(
                    locale.tr("Fill", "满屏", "滿版"),
                    None,
                    is_fill,
                    theme,
                    move || scale_mode.set(PresentationScaleMode::Fill),
                )),
        );

    if !narrow_hud {
        let can_zoom_out = layout.effective_percent > PRESENTATION_ZOOM_MIN_PCT;
        let can_zoom_in = layout.effective_percent < PRESENTATION_ZOOM_MAX_PCT;
        size_group = size_group
            .child(
                view()
                    .w(px(1.0))
                    .h(px(14.0))
                    .mx(px(2.0))
                    .bg(base.card_border),
            )
            .child(
                view()
                    .tooltip(tonal_tooltip(zoom_out_tip, base))
                    .child(icon_btn(
                        icons::minus(),
                        22.0,
                        12.0,
                        base.fg,
                        !can_zoom_out,
                        base,
                        move || {
                            scale_mode.set(step_presentation_scale(
                                cur_mode,
                                layout,
                                -PRESENTATION_ZOOM_STEP_PCT,
                                true,
                            ));
                        },
                    )),
            )
            .child(
                view().tooltip(tonal_tooltip(reset_tip, base)).child(
                    button()
                        .on_press(move || scale_mode.set(PresentationScaleMode::Fit))
                        .h(px(22.0))
                        .px(px(5.0))
                        .rounded(px(5.0))
                        .hover(move |s| s.bg(base.surface_hover))
                        .flex_row()
                        .items_center()
                        .child(
                            text(format!("{}%", layout.effective_percent))
                                .text_size(px(11.0))
                                .tabular_nums()
                                .font_family(SharedString::from("monospace"))
                                .text_color(
                                    if matches!(cur_mode, PresentationScaleMode::Custom(_)) {
                                        base.primary
                                    } else {
                                        base.fg_secondary
                                    },
                                ),
                        ),
                ),
            )
            .child(
                view()
                    .tooltip(tonal_tooltip(zoom_in_tip, base))
                    .child(icon_btn(
                        icons::plus(),
                        22.0,
                        12.0,
                        base.fg,
                        !can_zoom_in,
                        base,
                        move || {
                            scale_mode.set(step_presentation_scale(
                                cur_mode,
                                layout,
                                PRESENTATION_ZOOM_STEP_PCT,
                                true,
                            ));
                        },
                    )),
            );
    }

    let mut hud = view()
        .h(px(38.0))
        .px(px(6.0))
        .rounded(px(12.0))
        .bg(theme.island_bg)
        .border_1()
        .border_color(theme.island_rim)
        .shadow_lg()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(nav_group)
        .child(size_group);

    if !narrow_hud {
        let timer_pill = button()
            .on_press(move || elapsed_secs.set(0))
            .h(px(28.0))
            .px(px(8.0))
            .rounded(px(8.0))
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
        hud = hud.child(timer_pill);
    }

    let exit_tip = locale.tr(
        "Exit presentation (Esc)",
        "退出放映 (Esc)",
        "結束放映 (Esc)",
    );
    hud = hud
        .child(secondary_btn(
            locale.tr("Notes", "演讲备注", "演講備忘"),
            Some(icons::message_square()),
            notes_open.get(),
            false,
            28.0,
            base,
            move || notes_open.set(!notes_open.get_untracked()),
        ))
        .child(
            view()
                .tooltip(tonal_tooltip(exit_tip, base))
                .child(secondary_btn(
                    locale.tr("Exit show", "退出放映", "結束放映"),
                    Some(icons::x_mark()),
                    false,
                    false,
                    28.0,
                    base,
                    move || {
                        b_exit.send(OfficeUiCommand::SetPptxLayout(
                            OfficePptxViewLayout::SingleSlide,
                        ));
                    },
                )),
        );

    let progress = ((cur + 1) as f32 / (slide_total as f32)).clamp(0.0, 1.0);
    let progress_bar = view()
        .absolute()
        .left(px(0.0))
        .right(px(0.0))
        .bottom(px(0.0))
        .h(px(2.5))
        .pointer_events(PointerEvents::None)
        .child(
            view()
                .h_full()
                .w(relative(progress))
                .bg(with_alpha(base.primary, 0.72)),
        );

    let mut stage = view()
        .w_full()
        .h_full()
        .relative()
        .child(canvas_layer)
        .child(left_edge_overlay)
        .child(right_edge_overlay);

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
        let notes_w = (stage_w - 32.0).clamp(280.0, 560.0);
        stage = stage.child(
            view()
                .absolute()
                .left(px(0.0))
                .right(px(0.0))
                .bottom(px(64.0))
                .pointer_events(PointerEvents::BoxNone)
                .flex_row()
                .justify_center()
                .child(
                    view()
                        .w(px(notes_w))
                        .max_h(px(124.0))
                        .p(px(10.0))
                        .rounded(px(10.0))
                        .bg(theme.island_bg)
                        .border_1()
                        .border_color(theme.island_rim)
                        .shadow_lg()
                        .child(
                            scroll().w_full().max_h(px(102.0)).child(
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
                .bottom(px(14.0))
                .pointer_events(PointerEvents::BoxNone)
                .flex_row()
                .justify_center()
                .child(hud),
        )
        .child(progress_bar)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presentation_fit_scales_slide_to_fill_viewport_with_hud_clearance() {
        let layout = compute_presentation_slide_layout(
            1440.0,
            900.0,
            720.0,
            405.0,
            PresentationScaleMode::Fit,
            false,
        );
        // Available box is (1440 - 152) x (900 - 98) = 1288 x 802; 16:9 fits width-bound at 1288 x 725.
        assert!(
            (layout.width - 1288.0).abs() <= 2.0,
            "width={}",
            layout.width
        );
        assert!(
            (layout.height - 725.0).abs() <= 2.0,
            "height={}",
            layout.height
        );
        assert_eq!(layout.effective_percent, 100);
        assert!(!layout.overflows_viewport);
    }

    #[test]
    fn presentation_fill_enlarges_beyond_fit_without_overflowing_stage() {
        let fit = compute_presentation_slide_layout(
            1600.0,
            900.0,
            720.0,
            405.0,
            PresentationScaleMode::Fit,
            false,
        );
        let fill = compute_presentation_slide_layout(
            1600.0,
            900.0,
            720.0,
            405.0,
            PresentationScaleMode::Fill,
            false,
        );
        assert!(fill.width > fit.width);
        assert!(fill.height > fit.height);
        assert!(fill.effective_percent > 100);
        assert!(!fill.overflows_viewport);
    }

    #[test]
    fn presentation_custom_zoom_clamps_and_detects_viewport_overflow() {
        let zoomed_out = compute_presentation_slide_layout(
            1280.0,
            800.0,
            720.0,
            405.0,
            PresentationScaleMode::Custom(10),
            false,
        );
        assert_eq!(zoomed_out.effective_percent, PRESENTATION_ZOOM_MIN_PCT);
        assert!(!zoomed_out.overflows_viewport);

        let zoomed_in = compute_presentation_slide_layout(
            1280.0,
            800.0,
            720.0,
            405.0,
            PresentationScaleMode::Custom(400),
            false,
        );
        assert_eq!(zoomed_in.effective_percent, PRESENTATION_ZOOM_MAX_PCT);
        assert!(zoomed_in.overflows_viewport);

        let fit = compute_presentation_slide_layout(
            1280.0,
            800.0,
            720.0,
            405.0,
            PresentationScaleMode::Fit,
            false,
        );
        let up = step_presentation_scale(PresentationScaleMode::Fit, fit, 20, true);
        assert_eq!(up, PresentationScaleMode::Custom(120));
        let back = step_presentation_scale(
            up,
            compute_presentation_slide_layout(1280.0, 800.0, 720.0, 405.0, up, false),
            -20,
            true,
        );
        assert_eq!(back, PresentationScaleMode::Fit);
        assert_eq!(
            toggle_presentation_fit_fill(PresentationScaleMode::Fit),
            PresentationScaleMode::Fill
        );
        assert_eq!(
            toggle_presentation_fit_fill(PresentationScaleMode::Fill),
            PresentationScaleMode::Fit
        );
        assert_eq!(
            toggle_presentation_fit_fill(PresentationScaleMode::Custom(140)),
            PresentationScaleMode::Fit
        );
    }

    #[test]
    fn presentation_wheel_steps_single_slide_with_cooldown_and_reversal_reset() {
        let mut state = PresentationWheelState::default();
        let t0 = Instant::now();

        // Small touchpad nudge below 48pt threshold accumulates without flipping.
        assert_eq!(
            evaluate_presentation_wheel_step(
                &mut state,
                WheelDelta::Points(Point {
                    x: Points::ZERO,
                    y: Points(24.0),
                }),
                t0,
            ),
            None
        );
        // Reaching 48pt advances exactly +1 slide.
        assert_eq!(
            evaluate_presentation_wheel_step(
                &mut state,
                WheelDelta::Points(Point {
                    x: Points::ZERO,
                    y: Points(28.0),
                }),
                t0 + Duration::from_millis(20),
            ),
            Some(1)
        );
        // Momentum tick inside 180ms cooldown does not double-advance.
        assert_eq!(
            evaluate_presentation_wheel_step(
                &mut state,
                WheelDelta::Points(Point {
                    x: Points::ZERO,
                    y: Points(90.0),
                }),
                t0 + Duration::from_millis(90),
            ),
            None
        );
        // After cooldown, a mouse-wheel notch up steps -1 slide.
        assert_eq!(
            evaluate_presentation_wheel_step(
                &mut state,
                WheelDelta::Lines(Point { x: 0.0, y: -1.0 }),
                t0 + Duration::from_millis(250),
            ),
            Some(-1)
        );
    }

    #[test]
    fn shape_drag_snap_aligns_to_slide_center_margins_and_peer_edges() {
        // Snap horizontally to slide center (720 / 2 = 360; shape w = 100 -> x = 310)
        // and vertically to a peer's top edge (y = 80).
        let peers = vec![(40.0, 80.0, 120.0, 60.0)];
        let snapped = compute_shape_drag_snap(313.5, 76.5, 100.0, 50.0, &peers, 720.0, 405.0, 6.0);
        assert!((snapped.x_pt - 310.0).abs() < 0.01, "x={}", snapped.x_pt);
        assert!((snapped.y_pt - 80.0).abs() < 0.01, "y={}", snapped.y_pt);
        assert!(
            snapped
                .guides
                .iter()
                .any(|g| g.vertical && (g.pos_pt - 360.0).abs() < 0.01)
        );
        assert!(
            snapped
                .guides
                .iter()
                .any(|g| !g.vertical && (g.pos_pt - 80.0).abs() < 0.01)
        );

        // Outside threshold leaves coordinates unchanged and emits zero guides.
        let free = compute_shape_drag_snap(215.0, 260.0, 100.0, 50.0, &peers, 720.0, 405.0, 6.0);
        assert!((free.x_pt - 215.0).abs() < 0.01);
        assert!((free.y_pt - 260.0).abs() < 0.01);
        assert!(free.guides.is_empty());
    }

    #[test]
    fn presentation_navigation_skips_hidden_slides_and_handles_all_hidden_decks() {
        let deck = [false, true, true, false, true];
        assert_eq!(first_visible_presentation_slide(&deck), 0);
        assert_eq!(last_visible_presentation_slide(&deck), 3);
        assert_eq!(next_visible_presentation_slide(&deck, 0, 1), 3);
        assert_eq!(next_visible_presentation_slide(&deck, 3, 1), 3);
        assert_eq!(next_visible_presentation_slide(&deck, 3, -1), 0);
        assert_eq!(next_visible_presentation_slide(&deck, 0, -1), 0);

        // Graceful fallback if every slide is marked hidden.
        let all_hidden = [true, true, true];
        assert_eq!(first_visible_presentation_slide(&all_hidden), 0);
        assert_eq!(last_visible_presentation_slide(&all_hidden), 2);
        assert_eq!(next_visible_presentation_slide(&all_hidden, 0, 1), 1);
        assert_eq!(next_visible_presentation_slide(&all_hidden, 1, -1), 0);
    }
}
