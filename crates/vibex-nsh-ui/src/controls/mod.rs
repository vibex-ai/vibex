//! Shared three-tier surface & precision hairline UI primitives for Vibex
//! Native Shell (`nsh`) surfaces.
//!
//! Expresses visual hierarchy through three opaque tonal surface tiers
//! (canvas ground → card surface → icon tile / inset surface) paired with
//! subtle 1px hairline strokes, generous radii, and centered workbench stages.

pub mod badges;
pub mod buttons;
pub mod data;
pub mod hover_highlight;
pub mod inputs;
pub mod markdown;
pub mod overlays;
pub mod surfaces;
pub mod tabs;

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::{Duration, Instant};

use nsh_core::{RevealOptions, ScrollAlignment, geometry::Points, prelude::*};

pub use badges::{agent_capsule, brand_mark_slot, keycap, muted_pill, status_badge, status_pill};
pub use buttons::{
    accent_cta_btn, danger_btn, ghost_btn, icon_btn, outline_action_btn, primary_btn,
    quiet_back_btn, secondary_btn, spinning_icon_btn,
};
pub use data::{
    FactItem, FilterChipItem, SortDirection, TableColumn, facts_strip, filter_chip_bar,
    pagination_bar, pill_filter_bar, reorder_controls, sortable_table_header,
};
pub use hover_highlight::HoverHighlightState;
pub use inputs::{
    multiline_field, number_stepper, search_bar, search_bar_submit, secret_field, slider_control,
    text_field, text_field_interactive, toggle_switch,
};
pub use markdown::{markdown_view, markdown_view_with_image_press};
pub use overlays::{
    DropdownOption, anchored_menu_overlay, bottom_sheet_drawer, inline_confirm_strip, modal_dialog,
    modal_dialog_custom, multi_select_chips, select_dropdown, side_drawer, tonal_tooltip,
};
pub use surfaces::{
    bind_card_grid_reveal_slot, callout_banner, card_block, card_grid, card_grid_columns,
    card_grid_from, centered_stage, clamp_card_summary, empty_state, grouped_list_card, icon_tile,
    kv_row, section_card, section_heading, see_all_btn, setting_row, skeleton_bar, tonal_card,
    tonal_tile, workbench_breadcrumb_bar, workbench_card,
};
pub use tabs::{
    SegmentItem, SegmentedSlideState, UnderlineTabItem, breadcrumb_header,
    clear_pending_segment_slide, nav_rail_item, segment_labels_fingerprint, segmented_control,
    underline_tabs, workbench_underline_tabs,
};

// ---------------------------------------------------------------------------
// Per-page deterministic animation keys & search-target reveal
// ---------------------------------------------------------------------------

const SWITCH_SLIDE_WINDOW: Duration = Duration::from_millis(500);

thread_local! {
    static CONTROL_KEY_SCOPE: Cell<u32> = const { Cell::new(0) };
    static CONTROL_KEY_SEQ: Cell<u32> = const { Cell::new(0) };
    static PENDING_HIGHLIGHT_REVEAL: Cell<bool> = const { Cell::new(false) };
    static LAST_TOGGLED_SWITCH: RefCell<Option<(Arc<str>, bool, Instant)>> = const { RefCell::new(None) };
}

/// Resets deterministic control key generation for a page render and
/// optionally arms one-shot auto-scroll for the highlighted row.
pub fn begin_page_render(section_scope: u32, reveal_highlighted: bool) {
    let prev_scope = CONTROL_KEY_SCOPE.with(|s| s.replace(section_scope));
    if prev_scope != section_scope {
        LAST_TOGGLED_SWITCH.with(|slot| *slot.borrow_mut() = None);
        clear_pending_segment_slide();
    }
    CONTROL_KEY_SEQ.with(|n| n.set(0));
    PENDING_HIGHLIGHT_REVEAL.with(|r| r.set(reveal_highlighted));
}

pub(crate) fn next_control_key(prefix: &str, suffix: &str) -> Arc<str> {
    let scope = CONTROL_KEY_SCOPE.with(Cell::get);
    let seq = CONTROL_KEY_SEQ.with(|n| {
        let cur = n.get();
        n.set(cur.wrapping_add(1));
        cur
    });
    if suffix.is_empty() {
        Arc::from(format!("nsh:s{scope}:{prefix}:{seq}"))
    } else {
        Arc::from(format!("nsh:s{scope}:{prefix}:{seq}:{suffix}"))
    }
}

pub(crate) fn record_switch_toggle(key: Arc<str>, prev_checked: bool) {
    LAST_TOGGLED_SWITCH.with(|slot| {
        *slot.borrow_mut() = Some((key, prev_checked, Instant::now()));
    });
}

pub(crate) fn take_switch_slide_delta(key: &str, checked: bool) -> Option<f32> {
    LAST_TOGGLED_SWITCH.with(|slot| {
        let mut guard = slot.borrow_mut();
        let (recorded_key, prev_checked, at) = guard.as_ref()?;
        if at.elapsed() > SWITCH_SLIDE_WINDOW {
            *guard = None;
            return None;
        }
        if recorded_key.as_ref() == key && *prev_checked != checked {
            *guard = None;
            return Some(if checked { -14.0 } else { 14.0 });
        }
        None
    })
}

pub(crate) fn take_pending_reveal() -> bool {
    PENDING_HIGHLIGHT_REVEAL.with(|r| r.replace(false))
}

/// Attach a one-shot smooth scroll-into-view trigger when `el` lays out.
pub fn attach_one_shot_reveal(el: View) -> View {
    let row_ref = element_ref();
    let revealed = Cell::new(false);
    let r_cb = row_ref;
    el.element_ref(&row_ref)
        .on_layout(move |_: &Bounds<Points>| {
            if !revealed.replace(true) {
                r_cb.reveal(
                    RevealOptions::default()
                        .vertical(ScrollAlignment::Center)
                        .animated(!reduce_motion()),
                );
            }
        })
}
