//! Unified magnetic gliding hover highlight (`GlideFill`) primitives for GPUI
//! lists, menus, pickers, queues, workflows, and floating panels.
//!
//! Built directly on [`crate::motion::HoverTracks`] so every interactive list
//! across the desktop workbench shares one gliding highlight implementation
//! with zero layout shift, smooth 120 Hz GPU interpolation, keyboard-focus
//! following, resting-row fallback, and automatic `reduce_motion` support.

use gpui::{AnyElement, App, Bounds, EntityId, Hsla, Pixels, SharedString, Window};
use gpui_component::ActiveTheme as _;

use crate::motion;

/// Standard corner radius (px) for compact list rows using [`GlideFill`].
pub const GLIDE_ROW_RADIUS_SM: f32 = 6.0;
/// Standard corner radius (px) for standard navigation and card rows.
pub const GLIDE_ROW_RADIUS_MD: f32 = 8.0;

/// Resolves the semantic theme fill color for a gliding list highlight pill.
///
/// Always derives from the active theme tokens (never hardcoded raw colors)
/// so every built-in and plugin theme stays cohesive in Light and Dark modes.
pub fn glide_surface_color(cx: &App) -> Hsla {
    if cx.theme().is_dark() {
        cx.theme().muted.opacity(0.68)
    } else {
        cx.theme().muted.opacity(0.75)
    }
}

/// Resolves a softer tint used inside elevated cards, queues, and popovers.
pub fn glide_popover_color(cx: &App) -> Hsla {
    if cx.theme().is_dark() {
        cx.theme().accent.opacity(0.55)
    } else {
        cx.theme().muted.opacity(0.65)
    }
}

/// Paints the shared gliding highlight pill behind a `.relative()` list
/// container's rows.
pub fn glide_backdrop(
    track_id: impl Into<SharedString>,
    color: Hsla,
    suppressed: bool,
) -> AnyElement {
    motion::hover_track_backdrop(track_id, color, suppressed)
}

/// Container `.on_hover` handler that fades the glide fill out (or settles it
/// onto its focus/rest row) when the pointer leaves the list.
pub fn glide_container_listener(
    owner: EntityId,
    track_id: impl Into<SharedString>,
) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    motion::hover_track_container_listener(owner, track_id)
}

/// Row `.on_hover` handler for a gliding list item.
///
/// Set `owns_fill = true` for rows that already paint their own active or
/// selected surface so the glide fill steps aside invisibly while remaining
/// anchored for the next glide.
pub fn glide_row_listener(
    owner: EntityId,
    track_id: impl Into<SharedString>,
    row_key: impl Into<SharedString>,
    owns_fill: bool,
) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    motion::hover_track_row_listener(owner, track_id, row_key, owns_fill)
}

/// Row `.on_prepaint` callback reporting exact window geometry to `track_id`
/// before the backdrop paints on the same frame.
pub fn glide_row_prepaint(
    track_id: impl Into<SharedString>,
    row_key: impl Into<SharedString>,
    radius_px: f32,
    owns_fill: bool,
) -> impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static {
    motion::hover_track_row_prepaint(track_id, row_key, radius_px, owns_fill)
}

/// Glides the highlight pill to `row_key` when keyboard focus moves into it.
pub fn glide_focus_row(
    owner: EntityId,
    track_id: &str,
    row_key: &str,
    owns_fill: bool,
    cx: &mut App,
) {
    motion::hover_track_focus_row(owner, track_id, row_key, owns_fill, cx);
}

/// Clears keyboard focus for `row_key`, settling back to the rest row or
/// fading out when the pointer is not inside the container.
pub fn glide_blur_row(owner: EntityId, track_id: &str, row_key: &str, cx: &mut App) {
    motion::hover_track_blur_row(owner, track_id, row_key, cx);
}

/// Sets or clears the resting row where the glide fill settles when neither
/// pointer hover nor keyboard focus targets another row.
pub fn glide_set_rest_row(
    owner: EntityId,
    track_id: &str,
    rest_row: Option<(&str, bool)>,
    cx: &mut App,
) {
    motion::hover_track_set_rest_row(owner, track_id, rest_row, cx);
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gpui::EntityId;

    use crate::motion::{HoverTrackRect, HoverTracks};

    #[test]
    fn focus_row_glides_between_keyboard_targets_and_returns_to_rest_row() {
        let mut tracks = HoverTracks::default();
        let owner = EntityId::from(1u64);
        let t0 = Instant::now();
        let row_a = HoverTrackRect {
            x: 10.0,
            y: 20.0,
            width: 200.0,
            height: 32.0,
            radius: 6.0,
        };
        let row_b = HoverTrackRect {
            x: 10.0,
            y: 56.0,
            width: 200.0,
            height: 32.0,
            radius: 6.0,
        };

        // Prime rest row on row_a.
        tracks.set_rest_row_at("menu", Some(("a", false)), false, owner, t0);
        tracks.begin_frame_at("menu", false, t0);
        tracks.record_row_bounds_at("menu", "a", row_a, false, false, t0);
        tracks.record_row_bounds_at("menu", "b", row_b, false, false, t0);
        let rested = tracks
            .sample_paint_at("menu", false, t0 + Duration::from_millis(200))
            .expect("rest row should produce a paint sample");
        let (rect, alpha) = rested.painted.expect("rest row should be visible");
        assert!((rect.y - 20.0).abs() < 0.01);
        assert!((alpha - 1.0).abs() < 0.01);

        // Move keyboard focus to row_b: should glide smoothly from row_a -> row_b.
        let t1 = t0 + Duration::from_millis(220);
        tracks.focus_row_at("menu", "b", false, false, owner, t1);
        tracks.begin_frame_at("menu", false, t1);
        tracks.record_row_bounds_at("menu", "a", row_a, false, false, t1);
        tracks.record_row_bounds_at("menu", "b", row_b, false, false, t1);
        let mid = tracks
            .sample_paint_at("menu", false, t1 + Duration::from_millis(40))
            .and_then(|s| s.painted)
            .expect("mid-glide should paint");
        assert!(
            mid.0.y > 20.0 && mid.0.y < 56.0,
            "expected glide y: {}",
            mid.0.y
        );

        // Blur row_b: should settle back onto rest row_a.
        let t2 = t1 + Duration::from_millis(250);
        tracks.blur_row_at("menu", "b", false, owner, t2);
        tracks.begin_frame_at("menu", false, t2);
        tracks.record_row_bounds_at("menu", "a", row_a, false, false, t2);
        tracks.record_row_bounds_at("menu", "b", row_b, false, false, t2);
        let back = tracks
            .sample_paint_at("menu", false, t2 + Duration::from_millis(250))
            .and_then(|s| s.painted)
            .expect("rest row should reappear after blur");
        assert!((back.0.y - 20.0).abs() < 0.1);
    }

    #[test]
    fn reduced_motion_snaps_keyboard_focus_immediately() {
        let mut tracks = HoverTracks::default();
        let owner = EntityId::from(2u64);
        let t0 = Instant::now();
        let row_a = HoverTrackRect {
            x: 0.0,
            y: 0.0,
            width: 180.0,
            height: 30.0,
            radius: 6.0,
        };
        let row_b = HoverTrackRect {
            x: 0.0,
            y: 64.0,
            width: 180.0,
            height: 30.0,
            radius: 6.0,
        };

        tracks.focus_row_at("list", "a", false, true, owner, t0);
        tracks.begin_frame_at("list", true, t0);
        tracks.record_row_bounds_at("list", "a", row_a, false, true, t0);
        tracks.focus_row_at(
            "list",
            "b",
            false,
            true,
            owner,
            t0 + Duration::from_millis(10),
        );
        tracks.begin_frame_at("list", true, t0 + Duration::from_millis(10));
        tracks.record_row_bounds_at(
            "list",
            "b",
            row_b,
            false,
            true,
            t0 + Duration::from_millis(10),
        );
        let snapped = tracks
            .sample_paint_at("list", false, t0 + Duration::from_millis(10))
            .expect("reduced motion sample");
        assert_eq!(snapped.painted.map(|(r, _)| r.y), Some(64.0));
        assert!(snapped.next_owner.is_none());
    }
}
