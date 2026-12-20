//! Shared motion specifications for Vibex Native Shell (`nsh`) transitions,
//! popovers, modals, and drawers.
//!
//! All curves use a restrained deceleration bezier (`0.22, 1.0, 0.36, 1.0`) and
//! honor `nsh_core::prelude::reduce_motion()` at call sites.

use nsh_core::{
    LayoutCurve, LayoutTransition,
    animation::{Easing, KeyframeTiming, MotionChannel, MotionSpec},
    element::{Motion, Spring, motion, reduce_motion},
};

const DECEL_CURVE: Easing = Easing::Bezier(0.22, 1.0, 0.36, 1.0);
const HOVER_HIGHLIGHT_CURVE: [f32; 4] = [0.16, 1.0, 0.3, 1.0];

/// Duration (ms) for sliding a shared hover highlight pill between rows.
pub const HOVER_HIGHLIGHT_MOVE_MS: f32 = 180.0;

/// Duration (ms) for fading a shared hover highlight pill in or out.
pub const HOVER_HIGHLIGHT_FADE_MS: f32 = 160.0;

/// Critically damped spring response (ms) for sliding a shared hover highlight
/// pill on the native UI-thread animation graph.
///
/// Critically damped (`damping_ratio = 1.0`, zero overshoot) keeps settling
/// crisp while preserving continuous velocity and last-frame timestamps across
/// rapid pointer retargeting between rows.
pub const HOVER_HIGHLIGHT_SPRING_RESPONSE_MS: f32 = 145.0;

/// Critically damped spring driving a shared hover highlight pill across rows.
pub fn hover_highlight_spring() -> Spring {
    Spring::new(HOVER_HIGHLIGHT_SPRING_RESPONSE_MS)
}

/// Exponential-out layout transition for a shared hover highlight pill
/// moving between adjacent rows.
pub fn hover_highlight_transition() -> LayoutTransition {
    LayoutTransition::new(
        LayoutCurve::Bezier(HOVER_HIGHLIGHT_CURVE),
        HOVER_HIGHLIGHT_MOVE_MS,
    )
}

/// Subtle page / section enter transition (210ms fade + 6px vertical settle).
pub fn page_enter_motion_spec() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(210.0).easing(DECEL_CURVE))
        .values(MotionChannel::Opacity, [0.0, 1.0])
        .values(MotionChannel::TranslateY, [6.0, 0.0])
}

/// Restrained chrome / navigation fade-in (`200ms` deceleration opacity only,
/// keeping pinned bars visually anchored while cards rise underneath).
pub fn page_chrome_fade_motion_spec() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(200.0).easing(DECEL_CURVE))
        .values(MotionChannel::Opacity, [0.0, 1.0])
}

/// Top-level page chrome / header reveal (240ms deceleration fade + 8px rise).
pub fn page_reveal_motion_spec() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(240.0).easing(DECEL_CURVE))
        .values(MotionChannel::Opacity, [0.0, 1.0])
        .values(MotionChannel::TranslateY, [8.0, 0.0])
}

/// Number of stagger slots in a [`StaggeredReveal`] wave (slot 0 for header,
/// slot 1 for toolbar/banner, and slots 2..=15 for up to 14 distinct staggered
/// card/section bands above the fold; further items clamp to the final wave).
pub const STAGGERED_REVEAL_SLOTS: usize = 16;

/// Per-slot stagger interval (ms) between consecutive rising cards/sections.
pub const STAGGERED_REVEAL_STEP_MS: f32 = 18.0;

/// Staggered rise transition for one slot in a page reveal wave (`240ms`
/// deceleration curve, `12px` upward settle, `18ms` stagger per slot).
pub fn staggered_rise_motion_spec(slot: usize) -> MotionSpec {
    let clamped = slot.min(STAGGERED_REVEAL_SLOTS.saturating_sub(1)) as f32;
    MotionSpec::new(
        KeyframeTiming::new(240.0)
            .delay(clamped * STAGGERED_REVEAL_STEP_MS)
            .easing(DECEL_CURVE),
    )
    .values(MotionChannel::Opacity, [0.0, 1.0])
    .values(MotionChannel::TranslateY, [12.0, 0.0])
}

/// Stops any running animation on `handle` and parks each animated channel at
/// the spec's initial keyframe (or resets cleanly to rest under reduced motion).
///
/// Parking an off-screen retained surface prevents a 1-frame flash of settled
/// content when navigating back to it before the next entrance wave begins.
pub fn park_motion_at_start(handle: &Motion, spec: MotionSpec) {
    if reduce_motion() {
        handle.reset();
        return;
    }
    handle.stop();
    for (channel, start) in spec.start_values() {
        handle.value(channel).set(start);
    }
}

/// Sets each animated channel of `handle` to the spec's initial keyframe and
/// plays `spec` on the UI-thread animation graph (or resets to rest under
/// reduced motion). Setting start values before `play` prevents a 1-frame flash
/// while delayed slots wait for their stagger window.
pub fn play_motion_from_start(handle: &Motion, spec: MotionSpec) {
    if reduce_motion() {
        handle.reset();
        return;
    }
    handle.stop();
    for (channel, start) in spec.start_values() {
        handle.value(channel).set(start);
    }
    let _ = handle.play(spec);
}

/// Reusable UI-thread staggered entrance controller for NSH page surfaces.
///
/// Owning the [`Motion`] bank at the page root ensures routine reactive updates
/// (typing, filtering, toggling switches) never replay entrance animations;
/// only explicit page-open or section-switch triggers invoke [`Self::play`].
#[derive(Clone, Copy)]
pub struct StaggeredReveal {
    slots: [Motion; STAGGERED_REVEAL_SLOTS],
}

impl Default for StaggeredReveal {
    fn default() -> Self {
        Self::new()
    }
}

impl StaggeredReveal {
    pub fn new() -> Self {
        Self {
            slots: std::array::from_fn(|_| motion()),
        }
    }

    /// Creates a reveal controller already parked at its initial hidden
    /// keyframes (unless reduced motion is active), preventing a frame-0 flash
    /// on first mount before the opening wave begins.
    pub fn new_parked() -> Self {
        let reveal = Self::new();
        reveal.park();
        reveal
    }

    /// Returns the [`Motion`] handle for `index`, or `None` once past the
    /// initial above-the-fold reveal budget.
    pub fn slot(&self, index: usize) -> Option<Motion> {
        self.slots.get(index).copied()
    }

    /// Returns the [`Motion`] handle for `index`, clamping to the final slot so
    /// trailing cards still ride smoothly with the end of the wave.
    pub fn slot_clamped(&self, index: usize) -> Motion {
        self.slots[index.min(STAGGERED_REVEAL_SLOTS - 1)]
    }

    /// Parks all slots at their initial hidden keyframes without starting an
    /// animation (used while a retained page surface is off-screen so returning
    /// to it never flashes stale settled content).
    pub fn park(&self) {
        if reduce_motion() {
            self.reset();
            return;
        }
        for (index, handle) in self.slots.iter().enumerate() {
            park_motion_at_start(handle, staggered_rise_motion_spec(index));
        }
    }

    /// Immediately resets all slots to their resting state (`opacity: 1`,
    /// `translateY: 0`).
    pub fn reset(&self) {
        for handle in &self.slots {
            handle.reset();
        }
    }

    /// Replays the staggered rise across all slots (or snaps cleanly to rest
    /// when reduced motion is active).
    pub fn play(&self) {
        if reduce_motion() {
            self.reset();
            return;
        }
        for (index, handle) in self.slots.iter().enumerate() {
            play_motion_from_start(handle, staggered_rise_motion_spec(index));
        }
    }
}

/// Ambient NSH context marker enabling automatic staggered entrance reveals on
/// [`crate::card_grid`] cards and section headers inside opted-in page roots.
#[derive(Clone, Copy)]
pub struct CardGridReveal(pub StaggeredReveal);

/// Anchored popover / dropdown enter transition (150ms fade + slight scale & drop).
pub fn popover_enter_motion_spec() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(150.0).easing(DECEL_CURVE))
        .values(MotionChannel::Opacity, [0.0, 1.0])
        .values(MotionChannel::ScaleX, [0.97, 1.0])
        .values(MotionChannel::ScaleY, [0.97, 1.0])
        .values(MotionChannel::TranslateY, [-4.0, 0.0])
}

/// Modal / drawer backdrop scrim fade-in (180ms).
pub fn modal_scrim_motion_spec() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(180.0).easing(DECEL_CURVE))
        .values(MotionChannel::Opacity, [0.0, 1.0])
}

/// Centered modal card enter transition (220ms fade + subtle scale & rise).
pub fn modal_card_motion_spec() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(220.0).easing(DECEL_CURVE))
        .values(MotionChannel::Opacity, [0.0, 1.0])
        .values(MotionChannel::ScaleX, [0.98, 1.0])
        .values(MotionChannel::ScaleY, [0.98, 1.0])
        .values(MotionChannel::TranslateY, [-6.0, 0.0])
}

/// Right-anchored side drawer enter transition (220ms fade + horizontal slide).
pub fn side_drawer_enter_motion_spec() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(220.0).easing(DECEL_CURVE))
        .values(MotionChannel::Opacity, [0.0, 1.0])
        .values(MotionChannel::TranslateX, [18.0, 0.0])
}

/// Bottom-anchored sheet drawer enter transition (220ms fade + upward slide).
pub fn bottom_sheet_enter_motion_spec() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(220.0).easing(DECEL_CURVE))
        .values(MotionChannel::Opacity, [0.0, 1.0])
        .values(MotionChannel::TranslateY, [18.0, 0.0])
}

/// Spring-driven sliding indicator transition for segmented controls.
///
/// Uses `Spring::new(280.0).damping_ratio(0.85)` — matching `gpui-component`'s
/// `spring_move` curve — so NSH segmented controls glide identically to GPUI
/// `TabBar::segmented()`.
pub fn segmented_thumb_motion_spec(delta_x: f32, scale_x: f32) -> MotionSpec {
    let mut spec = MotionSpec::new(KeyframeTiming::new(280.0))
        .spring(Spring::new(280.0).damping_ratio(0.85))
        .values(MotionChannel::TranslateX, [delta_x, 0.0]);
    if (scale_x - 1.0).abs() > 0.005 {
        spec = spec.values(MotionChannel::ScaleX, [scale_x, 1.0]);
    }
    spec
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staggered_rise_delays_increase_and_clamp_at_reveal_budget() {
        let first = staggered_rise_motion_spec(0);
        let second = staggered_rise_motion_spec(1);
        let max_slot = staggered_rise_motion_spec(STAGGERED_REVEAL_SLOTS - 1);
        let beyond = staggered_rise_motion_spec(STAGGERED_REVEAL_SLOTS + 12);
        assert_eq!(first.timing.delay_ms, 0.0);
        assert_eq!(second.timing.delay_ms, STAGGERED_REVEAL_STEP_MS);
        assert_eq!(beyond.timing.delay_ms, max_slot.timing.delay_ms);
        assert_eq!(page_reveal_motion_spec().timing.delay_ms, 0.0);
        assert_eq!(page_chrome_fade_motion_spec().timing.delay_ms, 0.0);
        assert_eq!(
            page_chrome_fade_motion_spec()
                .start_values()
                .collect::<Vec<_>>(),
            vec![(MotionChannel::Opacity, 0.0)]
        );
    }
}
