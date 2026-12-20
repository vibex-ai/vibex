//! Shared sliding hover highlight indicator for vertical NSH navigation lists.
//!
//! Renders a single non-interactive background layer behind a list's rows that
//! snaps into place and fades in on initial pointer entry, smoothly slides
//! between rows as the pointer moves across the list, steps aside transparently
//! over rows that paint their own active/selected fill (while staying anchored
//! so moving to an adjacent row glides smoothly out from it), and fades out in
//! place when the pointer leaves the container.

use nsh_core::{element::ElementRef, prelude::*};

use crate::motion::{HOVER_HIGHLIGHT_FADE_MS, hover_highlight_transition};

/// Reactive state driving a single shared sliding hover highlight inside a
/// vertical NSH list or navigation rail.
#[derive(Clone, Copy)]
pub struct HoverHighlightState {
    target: Signal<Option<ElementRef>>,
    visible: Signal<bool>,
    in_zone: Signal<bool>,
    animate_move: Signal<bool>,
}

impl Default for HoverHighlightState {
    fn default() -> Self {
        Self::new()
    }
}

impl HoverHighlightState {
    /// Creates an idle hover highlight state with no initial anchor.
    pub fn new() -> Self {
        Self {
            target: signal(None),
            visible: signal(false),
            in_zone: signal(false),
            animate_move: signal(false),
        }
    }

    /// Records that the pointer entered a row represented by `target`.
    ///
    /// - First entry from outside the container snaps the highlight directly to
    ///   `target` and fades opacity in.
    /// - Moving from another row inside the container slides smoothly via
    ///   [`hover_highlight_transition`] unless reduced motion is enabled.
    /// - When `owns_fill` is `true` (e.g. the currently active/selected row),
    ///   the highlight stays anchored on `target` at zero opacity so it never
    ///   double-blends, and glides smoothly out when moving to a neighbor.
    pub fn enter(&self, target: ElementRef, owns_fill: bool) {
        let state = *self;
        batch(move || {
            let was_in_zone = state.in_zone.get_untracked();
            state.animate_move.set(was_in_zone && !reduce_motion());
            state.target.set(Some(target));
            state.in_zone.set(true);
            state.visible.set(!owns_fill);
        });
    }

    /// Hides the highlight in place when the pointer leaves the list container
    /// (or rests over a non-interactive region).
    ///
    /// Keeps the last `target` anchor intact so opacity fades out in place
    /// instead of jumping back to the container origin; the next [`Self::enter`]
    /// snaps cleanly without sliding from the stale row.
    pub fn leave(&self) {
        let state = *self;
        batch(move || {
            state.in_zone.set(false);
            state.visible.set(false);
        });
    }

    /// Marks the currently hovered row as owning its own fill (for example,
    /// immediately after a click makes it the active selection) while keeping
    /// the pointer inside the list zone so subsequent movement glides out from
    /// this row.
    pub fn suppress_at(&self, target: ElementRef) {
        let state = *self;
        batch(move || {
            state.target.set(Some(target));
            state.visible.set(false);
        });
    }

    /// Returns whether the highlight is currently tracking a pointer inside the
    /// list zone.
    pub fn is_in_zone(&self) -> bool {
        self.in_zone.get_untracked()
    }

    /// Returns whether the highlight opacity target is currently visible.
    pub fn is_visible(&self) -> bool {
        self.visible.get_untracked()
    }

    /// Builds the background highlight layer to mount as the first child of a
    /// vertical (`flex_col`) container.
    ///
    /// `inset_x_px` should match the container's horizontal padding so the
    /// highlight aligns flush with full-width rows.
    pub fn indicator(&self, inset_x_px: f32, radius_px: f32, bg: Hsla) -> View {
        self.indicator_with_suppression(inset_x_px, radius_px, bg, || false)
    }

    /// Like [`Self::indicator`], but also hides the highlight whenever
    /// `is_suppressed()` reactively evaluates to `true` (for example, when an
    /// active-selection signal updates to match the hovered row).
    pub fn indicator_with_suppression(
        &self,
        inset_x_px: f32,
        radius_px: f32,
        bg: Hsla,
        is_suppressed: impl Fn() -> bool + 'static,
    ) -> View {
        let target = self.target;
        let visible = self.visible;
        let animate_move = self.animate_move;
        view()
            .absolute()
            .left(px(inset_x_px))
            .right(px(inset_x_px))
            .rounded(px(radius_px))
            .bg(bg)
            .pointer_events(PointerEvents::None)
            .accessibility_elements_hidden(true)
            .transition_opacity()
            .duration(HOVER_HIGHLIGHT_FADE_MS)
            .ease_out()
            .opacity(move || {
                if visible.get() && !is_suppressed() {
                    1.0_f32
                } else {
                    0.0_f32
                }
            })
            .follow(move || target.get())
            .follow_transition(move || {
                (animate_move.get() && !reduce_motion()).then(hover_highlight_transition)
            })
    }
}
