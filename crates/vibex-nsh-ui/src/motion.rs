//! Shared motion specifications for Vibex Native Shell (`nsh`) transitions,
//! popovers, modals, and drawers.
//!
//! All curves use a restrained deceleration bezier (`0.22, 1.0, 0.36, 1.0`) and
//! honor `nsh_core::prelude::reduce_motion()` at call sites.

use nsh_core::{
    LayoutCurve, LayoutTransition,
    animation::{Easing, KeyframeTiming, MotionChannel, MotionSpec},
    element::Spring,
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
