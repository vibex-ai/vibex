//! Shared sliding hover highlight indicator for vertical NSH navigation lists.
//!
//! Renders a single non-interactive background layer behind a list's rows driven
//! directly by NSH's native UI-thread animation graph (`AnimatedValue` bound via
//! `bind_translate_y` and `bind_opacity`).
//!
//! Compared to `View::follow` + `LayoutTransition`, driving translation and
//! opacity through `AnimatedValue` avoids per-hover `MountItem::Frame` /
//! `MountItem::ViewStyle` layout commits and preserves continuous velocity and
//! last-frame timestamps across rapid mid-flight pointer retargeting so sweeping
//! across rows never stalls at row boundaries.

use nsh_core::{animation::Easing, geometry::Points, prelude::*};

use crate::motion::{HOVER_HIGHLIGHT_FADE_MS, hover_highlight_spring};

const HEIGHT_EPSILON: f32 = 0.5;
const OPACITY_EPSILON: f32 = 1e-4;

#[derive(Debug, Clone, Copy, PartialEq)]
enum ScalarOp {
    Snap(f32),
    Spring(f32),
    Fade(f32),
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct HoverActions {
    y: Option<ScalarOp>,
    opacity: Option<ScalarOp>,
    height: Option<f32>,
}

/// Pure geometry and transition tracker for [`HoverHighlightState`].
#[derive(Debug, Default)]
struct HoverHighlightTracker {
    in_zone: bool,
    visible: bool,
    hovered_row: Option<u32>,
    suppressed: bool,
    pending_snap: bool,
    opacity_target: f32,
    current_height: f32,
    last_y: Option<f32>,
    /// Optional vertical offsets of nested group/section containers directly
    /// inside the indicator's parent (`group_key -> origin_y`).
    groups: Vec<(u32, f32)>,
    /// Recorded row layouts (`row_key -> (group_key, origin_y_in_group, height)`).
    rows: Vec<(u32, Option<u32>, f32, f32)>,
}

impl HoverHighlightTracker {
    fn with_initial_height(height_px: f32) -> Self {
        Self {
            current_height: height_px.max(0.0),
            ..Self::default()
        }
    }

    fn group_offset(&self, group_key: u32) -> f32 {
        self.groups
            .iter()
            .find_map(|&(k, y)| (k == group_key).then_some(y))
            .unwrap_or(0.0)
    }

    fn resolve_row(&self, row_key: u32) -> Option<(f32, f32)> {
        let &(_, group_key, row_y, height) =
            self.rows.iter().find(|&&(k, _, _, _)| k == row_key)?;
        let y = group_key.map_or(0.0, |g| self.group_offset(g)) + row_y;
        Some((y, height))
    }

    fn record_group_layout(&mut self, group_key: u32, origin_y: f32) -> HoverActions {
        if let Some(entry) = self.groups.iter_mut().find(|(k, _)| *k == group_key) {
            if (entry.1 - origin_y).abs() <= 0.1 {
                return HoverActions::default();
            }
            entry.1 = origin_y;
        } else {
            self.groups.push((group_key, origin_y));
        }

        let Some(active_row) = self.hovered_row else {
            return HoverActions::default();
        };
        let belongs = self
            .rows
            .iter()
            .any(|&(k, g, _, _)| k == active_row && g == Some(group_key));
        if !belongs {
            return HoverActions::default();
        }
        self.sync_active_geometry(active_row)
    }

    fn record_row_layout(
        &mut self,
        row_key: u32,
        group_key: Option<u32>,
        origin_y: f32,
        height: f32,
    ) -> HoverActions {
        if let Some(entry) = self.rows.iter_mut().find(|(k, _, _, _)| *k == row_key) {
            entry.1 = group_key;
            entry.2 = origin_y;
            entry.3 = height;
        } else {
            self.rows.push((row_key, group_key, origin_y, height));
        }

        let mut actions = HoverActions::default();
        // Prime the indicator's resting height during initial layout before any
        // pointer enters so hovering across equal-height rows never mutates the
        // reactive height signal.
        if self.current_height <= HEIGHT_EPSILON && height > HEIGHT_EPSILON {
            self.current_height = height;
            actions.height = Some(height);
        }

        if self.hovered_row == Some(row_key) {
            let sync = self.sync_active_geometry(row_key);
            if sync.height.is_some() {
                actions.height = sync.height;
            }
            actions.y = sync.y;
            actions.opacity = sync.opacity;
        }
        actions
    }

    fn sync_active_geometry(&mut self, row_key: u32) -> HoverActions {
        let Some((y, height)) = self.resolve_row(row_key) else {
            return HoverActions::default();
        };
        let mut actions = HoverActions::default();
        if height > HEIGHT_EPSILON && (self.current_height - height).abs() > HEIGHT_EPSILON {
            self.current_height = height;
            actions.height = Some(height);
        }
        if self.pending_snap || self.last_y.is_none_or(|prev| (prev - y).abs() > 0.1) {
            self.pending_snap = false;
            self.last_y = Some(y);
            actions.y = Some(ScalarOp::Snap(y));
        }
        actions
    }

    fn enter(&mut self, row_key: u32, owns_fill: bool, reduced: bool) -> HoverActions {
        let was_in_zone = self.in_zone;
        let same_row = was_in_zone && self.hovered_row == Some(row_key);
        self.in_zone = true;
        self.hovered_row = Some(row_key);
        self.suppressed = owns_fill;
        self.visible = !owns_fill;

        let mut actions = HoverActions::default();
        if let Some((y, height)) = self.resolve_row(row_key) {
            self.pending_snap = false;
            if height > HEIGHT_EPSILON && (self.current_height - height).abs() > HEIGHT_EPSILON {
                self.current_height = height;
                actions.height = Some(height);
            }
            if !same_row || self.last_y.is_none_or(|prev| (prev - y).abs() > 0.1) {
                self.last_y = Some(y);
                actions.y = Some(if !was_in_zone || reduced {
                    ScalarOp::Snap(y)
                } else {
                    ScalarOp::Spring(y)
                });
            }
        } else if !was_in_zone || reduced {
            self.pending_snap = true;
        }

        let target_alpha = if owns_fill { 0.0 } else { 1.0 };
        if (self.opacity_target - target_alpha).abs() > OPACITY_EPSILON {
            self.opacity_target = target_alpha;
            actions.opacity = Some(if reduced {
                ScalarOp::Snap(target_alpha)
            } else {
                ScalarOp::Fade(target_alpha)
            });
        }
        actions
    }

    fn leave(&mut self, reduced: bool) -> HoverActions {
        self.in_zone = false;
        self.hovered_row = None;
        self.visible = false;
        self.suppressed = false;
        self.pending_snap = false;

        let mut actions = HoverActions::default();
        if self.opacity_target > OPACITY_EPSILON {
            self.opacity_target = 0.0;
            actions.opacity = Some(if reduced {
                ScalarOp::Snap(0.0)
            } else {
                ScalarOp::Fade(0.0)
            });
        }
        actions
    }

    fn suppress_at(&mut self, row_key: u32) -> HoverActions {
        self.in_zone = true;
        self.hovered_row = Some(row_key);
        self.suppressed = true;
        self.visible = false;
        self.pending_snap = false;

        let mut actions = HoverActions::default();
        if let Some((y, height)) = self.resolve_row(row_key) {
            if height > HEIGHT_EPSILON && (self.current_height - height).abs() > HEIGHT_EPSILON {
                self.current_height = height;
                actions.height = Some(height);
            }
            if self.last_y.is_none_or(|prev| (prev - y).abs() > 0.1) {
                self.last_y = Some(y);
                actions.y = Some(ScalarOp::Snap(y));
            }
        }
        if self.opacity_target > OPACITY_EPSILON {
            self.opacity_target = 0.0;
            // Snap opacity aside immediately on click so the indicator never
            // double-blends over the row's instant active fill.
            actions.opacity = Some(ScalarOp::Snap(0.0));
        }
        actions
    }

    fn set_suppressed(&mut self, suppressed: bool, reduced: bool) -> HoverActions {
        if !self.in_zone || self.suppressed == suppressed {
            return HoverActions::default();
        }
        self.suppressed = suppressed;
        self.visible = !suppressed;
        let target_alpha = if suppressed { 0.0 } else { 1.0 };
        let mut actions = HoverActions::default();
        if (self.opacity_target - target_alpha).abs() > OPACITY_EPSILON {
            self.opacity_target = target_alpha;
            actions.opacity = Some(if reduced || suppressed {
                ScalarOp::Snap(target_alpha)
            } else {
                ScalarOp::Fade(target_alpha)
            });
        }
        actions
    }

    fn clear_layouts(&mut self) {
        self.groups.clear();
        self.rows.clear();
    }

    fn clear_group_rows(&mut self, group_key: u32) {
        self.rows.retain(|&(_, g, _, _)| g != Some(group_key));
    }

    fn reset(&mut self) -> HoverActions {
        self.in_zone = false;
        self.visible = false;
        self.hovered_row = None;
        self.suppressed = false;
        self.pending_snap = false;
        self.last_y = None;
        self.groups.clear();
        self.rows.clear();

        let mut actions = HoverActions::default();
        if self.opacity_target > OPACITY_EPSILON {
            self.opacity_target = 0.0;
            actions.opacity = Some(ScalarOp::Snap(0.0));
        }
        actions
    }
}

/// Native animation-graph state driving a single shared sliding hover highlight
/// inside a vertical NSH list or navigation rail.
#[derive(Clone, Copy)]
pub struct HoverHighlightState {
    y: AnimatedValue,
    opacity: AnimatedValue,
    height: Signal<f32>,
    tracker: Stored<HoverHighlightTracker>,
}

impl Default for HoverHighlightState {
    fn default() -> Self {
        Self::new()
    }
}

impl HoverHighlightState {
    /// Creates an idle hover highlight state whose height primes automatically
    /// from the first row's layout.
    pub fn new() -> Self {
        Self::with_initial_height(0.0)
    }

    /// Creates an idle hover highlight state with a known default row height so
    /// even initial layout requires zero height updates on equal-height rows.
    pub fn with_initial_height(height_px: f32) -> Self {
        let initial_h = height_px.max(0.0);
        Self {
            y: animated_value(0.0),
            opacity: animated_value(0.0),
            height: signal(initial_h),
            tracker: stored(HoverHighlightTracker::with_initial_height(initial_h)),
        }
    }

    fn apply_actions(&self, actions: HoverActions) {
        if let Some(h) = actions.height
            && (self.height.get_untracked() - h).abs() > HEIGHT_EPSILON
        {
            self.height.set(h);
        }
        if let Some(op) = actions.y {
            match op {
                ScalarOp::Snap(y) => self.y.set(y),
                ScalarOp::Spring(y) => {
                    let _ = self.y.spring(y, hover_highlight_spring());
                }
                ScalarOp::Fade(y) => {
                    let _ = self.y.timing(y, HOVER_HIGHLIGHT_FADE_MS, Easing::EaseOut);
                }
            }
        }
        if let Some(op) = actions.opacity {
            match op {
                ScalarOp::Snap(a) => self.opacity.set(a),
                ScalarOp::Fade(a) => {
                    let _ = self
                        .opacity
                        .timing(a, HOVER_HIGHLIGHT_FADE_MS, Easing::EaseOut);
                }
                ScalarOp::Spring(a) => {
                    let _ = self.opacity.spring(a, hover_highlight_spring());
                }
            }
        }
    }

    /// Records the vertical position of a nested group/section container that is
    /// a direct child of the indicator's parent container.
    pub fn record_group_layout(&self, group_key: u32, bounds: &Bounds<Points>) {
        if let Some(actions) = self
            .tracker
            .try_with(|t| t.record_group_layout(group_key, bounds.origin.y.0))
        {
            self.apply_actions(actions);
        }
    }

    /// Records a row's layout frame inside either the indicator's parent
    /// (`group_key = None`) or a tracked group container (`group_key = Some(g)`).
    pub fn record_row_layout(&self, row_key: u32, group_key: Option<u32>, bounds: &Bounds<Points>) {
        if let Some(actions) = self.tracker.try_with(|t| {
            t.record_row_layout(row_key, group_key, bounds.origin.y.0, bounds.size.height.0)
        }) {
            self.apply_actions(actions);
        }
    }

    /// Records that the pointer entered `row_key`.
    ///
    /// - First entry from outside the container snaps directly to the row and
    ///   fades opacity in.
    /// - Moving between rows inside the container glides smoothly via
    ///   [`hover_highlight_spring`] with continuous velocity and zero retarget
    ///   frame stalls unless reduced motion is enabled.
    /// - When `owns_fill` is `true` (e.g. the active/selected row), the pill
    ///   fades out while staying anchored on the row so moving to an adjacent
    ///   row glides smoothly out from it.
    pub fn enter(&self, row_key: u32, owns_fill: bool) {
        let reduced = reduce_motion();
        if let Some(actions) = self
            .tracker
            .try_with(|t| t.enter(row_key, owns_fill, reduced))
        {
            self.apply_actions(actions);
        }
    }

    /// Hides the highlight in place when the pointer leaves the container or
    /// enters a non-interactive region.
    pub fn leave(&self) {
        let reduced = reduce_motion();
        if let Some(actions) = self.tracker.try_with(|t| t.leave(reduced)) {
            self.apply_actions(actions);
        }
    }

    /// Immediately suppresses the hover highlight at `row_key` (for example,
    /// right after a click turns `row_key` into the active selection) while
    /// keeping the pointer inside the zone so subsequent movement glides out
    /// from this row.
    pub fn suppress_at(&self, row_key: u32) {
        if let Some(actions) = self.tracker.try_with(|t| t.suppress_at(row_key)) {
            self.apply_actions(actions);
        }
    }

    /// Updates suppression for the currently hovered row when an external
    /// reactive selection changes (e.g. keyboard navigation).
    pub fn set_suppressed(&self, suppressed: bool) {
        let reduced = reduce_motion();
        if let Some(actions) = self
            .tracker
            .try_with(|t| t.set_suppressed(suppressed, reduced))
        {
            self.apply_actions(actions);
        }
    }

    /// Clears recorded group/row layout frames ahead of a `dynamic(...)`
    /// rebuild while preserving live `AnimatedValue` state across snapshot
    /// refreshes.
    pub fn clear_layouts(&self) {
        let _ = self.tracker.try_with(HoverHighlightTracker::clear_layouts);
    }

    /// Clears recorded row layout frames belonging to `group_key` before a
    /// nested filtered section rebuilds.
    pub fn clear_group_rows(&self, group_key: u32) {
        let _ = self.tracker.try_with(|t| t.clear_group_rows(group_key));
    }

    /// Resets hover tracking and hides the indicator immediately (e.g. when
    /// switching away from a tab or stage that hosts the list).
    pub fn reset(&self) {
        if let Some(actions) = self.tracker.try_with(HoverHighlightTracker::reset) {
            self.apply_actions(actions);
        }
    }

    /// Returns the currently hovered row key, if any.
    pub fn hovered_row(&self) -> Option<u32> {
        self.tracker.try_with(|t| t.hovered_row).flatten()
    }

    /// Returns whether the highlight is currently tracking a pointer inside the
    /// list zone.
    pub fn is_in_zone(&self) -> bool {
        self.tracker.try_with(|t| t.in_zone).unwrap_or(false)
    }

    /// Returns whether the highlight opacity target is currently visible.
    pub fn is_visible(&self) -> bool {
        self.tracker.try_with(|t| t.visible).unwrap_or(false)
    }

    /// Builds the background highlight layer to mount as the first child of a
    /// vertical (`flex_col`) container.
    ///
    /// `inset_x_px` should match the container's horizontal padding so the
    /// highlight aligns flush with full-width rows.
    pub fn indicator(&self, inset_x_px: f32, radius_px: f32, bg: Hsla) -> View {
        let height = self.height;
        view()
            .absolute()
            .top(px(0.0))
            .left(px(inset_x_px))
            .right(px(inset_x_px))
            .h(move || px(height.get()))
            .rounded(px(radius_px))
            .bg(bg)
            .pointer_events(PointerEvents::None)
            .accessibility_elements_hidden(true)
            .bind_translate_y(&self.y)
            .bind_opacity(&self.opacity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_snaps_on_first_entry_springs_between_rows_and_fades_in_place() {
        let mut tracker = HoverHighlightTracker::with_initial_height(32.0);
        // Group 0 at y = 0 with two rows, Group 1 at y = 100 with one row.
        assert_eq!(tracker.record_group_layout(0, 0.0), HoverActions::default());
        assert_eq!(
            tracker.record_row_layout(1, Some(0), 20.0, 32.0),
            HoverActions::default()
        );
        assert_eq!(
            tracker.record_row_layout(2, Some(0), 54.0, 32.0),
            HoverActions::default()
        );
        assert_eq!(
            tracker.record_group_layout(1, 100.0),
            HoverActions::default()
        );
        assert_eq!(
            tracker.record_row_layout(3, Some(1), 20.0, 32.0),
            HoverActions::default()
        );

        // 1. First entry snaps y immediately and fades opacity in; height stays untouched.
        assert_eq!(
            tracker.enter(1, false, false),
            HoverActions {
                y: Some(ScalarOp::Snap(20.0)),
                opacity: Some(ScalarOp::Fade(1.0)),
                height: None,
            }
        );

        // 2. Moving to row 2 inside the zone springs y without touching opacity or height.
        assert_eq!(
            tracker.enter(2, false, false),
            HoverActions {
                y: Some(ScalarOp::Spring(54.0)),
                opacity: None,
                height: None,
            }
        );

        // 3. Moving across groups to an active row (owns_fill = true) springs to
        //    group_offset + row_y (120.0) and fades opacity aside.
        assert_eq!(
            tracker.enter(3, true, false),
            HoverActions {
                y: Some(ScalarOp::Spring(120.0)),
                opacity: Some(ScalarOp::Fade(0.0)),
                height: None,
            }
        );

        // 4. Moving off the active row back to row 2 glides out smoothly and fades in.
        assert_eq!(
            tracker.enter(2, false, false),
            HoverActions {
                y: Some(ScalarOp::Spring(54.0)),
                opacity: Some(ScalarOp::Fade(1.0)),
                height: None,
            }
        );

        // 5. Clicking row 2 snaps opacity immediately aside while remaining in-zone.
        assert_eq!(
            tracker.suppress_at(2),
            HoverActions {
                y: None,
                opacity: Some(ScalarOp::Snap(0.0)),
                height: None,
            }
        );
        assert!(tracker.in_zone);

        // 6. Leaving fades out in place without touching y; re-entering snaps.
        assert_eq!(
            tracker.enter(1, false, false),
            HoverActions {
                y: Some(ScalarOp::Spring(20.0)),
                opacity: Some(ScalarOp::Fade(1.0)),
                height: None,
            }
        );
        assert_eq!(
            tracker.leave(false),
            HoverActions {
                y: None,
                opacity: Some(ScalarOp::Fade(0.0)),
                height: None,
            }
        );
        assert_eq!(
            tracker.enter(3, false, false),
            HoverActions {
                y: Some(ScalarOp::Snap(120.0)),
                opacity: Some(ScalarOp::Fade(1.0)),
                height: None,
            }
        );

        // 7. Layout shift of the active group snaps y immediately without sliding.
        assert_eq!(
            tracker.record_group_layout(1, 116.0),
            HoverActions {
                y: Some(ScalarOp::Snap(136.0)),
                opacity: None,
                height: None,
            }
        );
    }

    #[test]
    fn tracker_honors_reduced_motion_and_primes_height_lazily() {
        let mut tracker = HoverHighlightTracker::default();
        assert_eq!(
            tracker.record_row_layout(0, None, 8.0, 44.0),
            HoverActions {
                y: None,
                opacity: None,
                height: Some(44.0),
            }
        );
        assert_eq!(
            tracker.record_row_layout(1, None, 56.0, 44.0),
            HoverActions::default()
        );
        assert_eq!(
            tracker.enter(0, false, true),
            HoverActions {
                y: Some(ScalarOp::Snap(8.0)),
                opacity: Some(ScalarOp::Snap(1.0)),
                height: None,
            }
        );
        assert_eq!(
            tracker.enter(1, false, true),
            HoverActions {
                y: Some(ScalarOp::Snap(56.0)),
                opacity: None,
                height: None,
            }
        );
    }
}
