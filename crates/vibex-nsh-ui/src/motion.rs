//! Shared motion specifications for Vibex Native Shell (`nsh`) transitions,
//! popovers, modals, and drawers.
//!
//! All curves use a restrained deceleration bezier (`0.22, 1.0, 0.36, 1.0`) and
//! honor `nsh_core::prelude::reduce_motion()` at call sites.

use nsh_core::animation::{Easing, KeyframeTiming, MotionChannel, MotionSpec};

const DECEL_CURVE: Easing = Easing::Bezier(0.22, 1.0, 0.36, 1.0);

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
