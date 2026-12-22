//! The working mark: a ring of six dots with one highlight walking it.
//!
//! Every surface that reports "still working" draws this one mark, so a row,
//! a tab and a header never disagree about what a running session looks
//! like. The lap runs on the platform's own animation clock; nothing here
//! wakes the app per frame.

use nsh_core::{
    element::{Animation, Timing},
    prelude::*,
};

/// The slot the ring is drawn in.
pub const ACTIVITY_SLOT: f32 = 20.0;
/// One lap of the highlight, in milliseconds: eight spinner frames at 100 ms.
const ACTIVITY_LAP_MS: f32 = 800.0;
/// One full turn of the standard circular loading spinner, in milliseconds.
const SPINNER_LAP_MS: f32 = 850.0;

/// One full back-and-forth cycle of the V's highlight, in milliseconds.
///
/// The desktop's timeline indicator takes this long to sweep from left to right
/// and back to the left, and the two clients read as the same thing only at
/// the same speed.
pub const V_LAP_MS: f32 = 2100.0;
/// Interpolation breakpoints sampled across one back-and-forth V sweep.
///
/// Dense enough that every dot reaches its peak smoothly along the cosine
/// bounce without clipping between linear segments.
const V_STOPS: usize = 48;
/// The dots, in ring order: down the left column, back up the right one.
const RING: [(f32, f32); 6] = [
    (0.0, 0.0),
    (0.0, 1.0),
    (0.0, 2.0),
    (1.0, 2.0),
    (1.0, 1.0),
    (1.0, 0.0),
];

/// The clock every ring on a page follows, so they turn together.
#[derive(Clone, Copy)]
pub struct ActivityClock {
    phase: AnimatedValue,
    moving: bool,
}

impl ActivityClock {
    /// Starts the lap under the current owner. With Reduce Motion the ring is
    /// drawn still, its highlight parked at the lap's start.
    pub fn start() -> Self {
        Self::with_lap(ACTIVITY_LAP_MS)
    }

    /// The same clock, lapping in `lap_ms`.
    ///
    /// The V sweeps back and forth across seven dots from left to right and
    /// back again: the desktop gives one full round-trip 2100 ms, and at the
    /// ring's 800 ms the highlight jumps between dots instead of travelling.
    pub fn with_lap(lap_ms: f32) -> Self {
        let phase = animated_value(0.0);
        let moving = !crate::motion::reduce_motion();
        if moving {
            Animation::timing(&phase, 1.0, Timing::new(lap_ms, Easing::Linear))
                .looped(None)
                .start();
        }
        Self { phase, moving }
    }
}

/// How bright dot `index` is while the highlight is `head` dots along.
fn brightness(index: usize, head: f32) -> f32 {
    let lap = RING.len() as f32;
    let offset = (index as f32 - head).rem_euclid(lap);
    let distance = offset.min(lap - offset);
    let intensity = 0.5 + 0.5 * (distance / lap * std::f32::consts::TAU).cos();
    0.28 + 0.72 * intensity
}

/// How bright dot `index` of the V is at normalized cycle `phase` (`0.0..=1.0`).
///
/// Matches the desktop's timeline indicator (`timeline_mark`): the highlight
/// eases from the left tip (`head = 0.0`) to the right tip (`head = 1.0`) over
/// the first half of the cycle, then back from right to left over the second
/// half, forming a seamless back-and-forth loop.
fn v_brightness(index: usize, phase: f32) -> f32 {
    let head = 0.5 - 0.5 * (phase * std::f32::consts::TAU).cos();
    let position = index as f32 / (V_DOTS.len() - 1) as f32;
    let distance = ((position - head).abs() / 0.42).min(1.0);
    let intensity = 0.5 + 0.5 * (distance * std::f32::consts::PI).cos();
    0.28 + 0.72 * intensity
}

/// The ring in `color`, following `clock`.
pub fn activity_ring(clock: ActivityClock, color: impl Fn() -> Hsla + Copy + 'static) -> View {
    let center = ACTIVITY_SLOT / 2.0;
    let pitch = ACTIVITY_SLOT * 0.26;
    let diameter = ACTIVITY_SLOT * 0.16;
    // The highlight's place at each sixth of the lap; the platform interpolates
    // between them, which is the cosine sampled where it turns.
    let stops: Vec<f32> = (0..=12).map(|step| step as f32 / 12.0).collect();
    view()
        .w(px(ACTIVITY_SLOT))
        .h(px(ACTIVITY_SLOT))
        .flex_shrink_0()
        .relative()
        .children(
            RING.into_iter()
                .enumerate()
                .map(move |(index, (column, row))| {
                    let x = center + (column - 0.5) * pitch - diameter * 0.5;
                    let y = center + (row - 1.0) * pitch - diameter * 0.5;
                    let dot = view()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(diameter))
                        .h(px(diameter))
                        .rounded(px(diameter * 0.5))
                        .bg(color);
                    if clock.moving {
                        let levels: Vec<f32> = stops
                            .iter()
                            .map(|stop| brightness(index, stop * RING.len() as f32))
                            .collect();
                        dot.bind_opacity(&clock.phase.interpolate(&stops, &levels))
                    } else {
                        dot.opacity(brightness(index, 0.0))
                    }
                }),
        )
}

/// The dots of the V a running turn leads with, in glyph coordinates.
///
/// They follow the mark from its left tip down to the point and back up to the
/// right one: the path the desktop's timeline indicator walks. One highlight
/// sweeps left-to-right and back right-to-left along that stroke, so the shape
/// reads as the product's V rather than as a generic spinner.
const V_DOTS: [(f32, f32); 7] = [
    (0.14, 0.20),
    (0.26, 0.40),
    (0.38, 0.60),
    (0.50, 0.80),
    (0.62, 0.60),
    (0.74, 0.40),
    (0.86, 0.20),
];

/// The V of dots, with one highlight sweeping left-to-right and back again.
///
/// The mark a running turn leads with on the desktop. The dots sit on the V's
/// own path and the highlight is a back-and-forth brightness wave along it, so
/// the glyph is the product's mark and the motion happens inside it.
pub fn activity_v(clock: ActivityClock, color: impl Fn() -> Hsla + Copy + 'static) -> View {
    let size = ACTIVITY_SLOT;
    let diameter = size * 0.16;
    let stops: Vec<f32> = (0..=V_STOPS)
        .map(|step| step as f32 / V_STOPS as f32)
        .collect();
    view()
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
        .relative()
        .children(
            V_DOTS
                .into_iter()
                .enumerate()
                .map(move |(index, (column, row))| {
                    let x = column * size - diameter * 0.5;
                    let y = row * size - diameter * 0.5;
                    let dot = view()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(diameter))
                        .h(px(diameter))
                        .rounded(px(diameter * 0.5))
                        .bg(color);
                    if clock.moving {
                        let levels: Vec<f32> = stops
                            .iter()
                            .map(|&stop| v_brightness(index, stop))
                            .collect();
                        dot.bind_opacity(&clock.phase.interpolate(&stops, &levels))
                    } else {
                        dot.opacity(1.0)
                    }
                }),
        )
}

/// A standard rotating circular loading spinner (`loader-circle`), driven on
/// the platform's own animation clock. With Reduce Motion it stands still.
pub fn spinner(size: f32, color: impl Fn() -> Hsla + Copy + 'static) -> View {
    let box_view = view()
        .size(px(size))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(svg(icon!("loader-circle")).size(px(size)).text_color(color));
    if crate::motion::reduce_motion() {
        box_view
    } else {
        let angle = animated_value(0.0);
        Animation::timing(&angle, 360.0, Timing::new(SPINNER_LAP_MS, Easing::Linear))
            .looped(None)
            .start();
        box_view.bind_rotate(&angle)
    }
}

/// How bright the inline streaming caret is at normalized cycle `phase`
/// (`0.0..=1.0`).
fn caret_brightness(phase: f32) -> f32 {
    let intensity = 0.5 + 0.5 * (phase * std::f32::consts::TAU).cos();
    0.26 + 0.70 * intensity
}

/// A quiet inline breathing dot rendered at the end of a streaming Markdown
/// reply via `TextView::streaming_caret`.
///
/// Shares the transcript's [`ActivityClock`] so it runs on the platform's own
/// animation clock with zero per-frame Rust wakeups. Under Reduce Motion it
/// stays static at a restrained opacity.
pub fn streaming_caret(clock: ActivityClock, color: impl Fn() -> Hsla + Copy + 'static) -> View {
    const STOPS: usize = 16;
    let stops: Vec<f32> = (0..=STOPS).map(|step| step as f32 / STOPS as f32).collect();
    let dot = view()
        .test_id("streaming-caret")
        .w(px(6.0))
        .h(px(6.0))
        .ml(px(4.0))
        .mb(px(2.0))
        .rounded_full()
        .bg(color);
    if clock.moving {
        let levels: Vec<f32> = stops.iter().map(|&stop| caret_brightness(stop)).collect();
        dot.bind_opacity(&clock.phase.interpolate(&stops, &levels))
    } else {
        dot.opacity(0.65)
    }
}

/// Three horizontal pulsing dots for Bot chat typing bubbles, driven on the
/// platform's own animation clock.
pub fn typing_dots(color: impl Fn() -> Hsla + Copy + 'static) -> View {
    const DOTS: usize = 3;
    const STOPS: usize = 24;
    let clock = ActivityClock::with_lap(1100.0);
    let stops: Vec<f32> = (0..=STOPS).map(|step| step as f32 / STOPS as f32).collect();
    view()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .h(px(18.0))
        .children((0..DOTS).map(move |index| {
            let dot = view().w(px(6.0)).h(px(6.0)).rounded_full().bg(color);
            if clock.moving {
                let offset = index as f32 / DOTS as f32;
                let levels: Vec<f32> = stops
                    .iter()
                    .map(|&stop| {
                        let phase = (stop - offset).rem_euclid(1.0);
                        let intensity = 0.5 + 0.5 * (phase * std::f32::consts::TAU).cos();
                        0.28 + 0.72 * intensity
                    })
                    .collect();
                dot.bind_opacity(&clock.phase.interpolate(&stops, &levels))
            } else {
                dot.opacity(if index == 1 { 0.8 } else { 0.45 })
            }
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dot_under_the_highlight_is_brightest() {
        assert!((brightness(0, 0.0) - 1.0).abs() < 1e-5);
        assert!((brightness(3, 0.0) - 0.28).abs() < 1e-5);
        assert!(brightness(1, 0.0) > brightness(2, 0.0));
    }

    #[test]
    fn the_lap_closes_without_a_jump() {
        for index in 0..RING.len() {
            assert!((brightness(index, 0.0) - brightness(index, 6.0)).abs() < 1e-5);
        }
    }

    /// The V's dots run left to right and dip to the point in the middle: the
    /// shape is the product's mark, not a ring.
    #[test]
    fn the_v_dots_follow_the_marks_stroke() {
        for pair in V_DOTS.windows(2) {
            assert!(pair[0].0 < pair[1].0);
        }
        assert!(V_DOTS[3].1 > V_DOTS[0].1);
        assert!(V_DOTS[3].1 > V_DOTS[6].1);
    }

    /// The V highlight sweeps left-to-right on the first half of the cycle,
    /// reverses right-to-left on the second half, and closes seamlessly.
    #[test]
    fn the_v_highlight_sweeps_left_to_right_and_back() {
        // Left tip peaks at phase 0.0, center at 0.25, right tip at 0.5, center
        // again at 0.75, and back to left tip at 1.0.
        assert!((v_brightness(0, 0.0) - 1.0).abs() < 1e-5);
        assert!((v_brightness(6, 0.0) - 0.28).abs() < 1e-5);
        assert!((v_brightness(3, 0.25) - 1.0).abs() < 1e-5);
        assert!((v_brightness(6, 0.5) - 1.0).abs() < 1e-5);
        assert!((v_brightness(0, 0.5) - 0.28).abs() < 1e-5);
        assert!((v_brightness(3, 0.75) - 1.0).abs() < 1e-5);

        // Seamless loop closure and mirror symmetry between outbound and return.
        for index in 0..V_DOTS.len() {
            assert!((v_brightness(index, 0.0) - v_brightness(index, 1.0)).abs() < 1e-5);
            for step in 0..=V_STOPS {
                let phase = step as f32 / V_STOPS as f32;
                assert!(
                    (v_brightness(index, phase) - v_brightness(index, 1.0 - phase)).abs() < 1e-5,
                    "dot {index} is not symmetric between outbound and return at phase {phase}"
                );
            }
        }

        // Across the outbound half (0.0..=0.5), each dot peaks strictly later
        // than the one to its left, and reaches full brightness under V_STOPS.
        let half = V_STOPS / 2;
        let mut previous_peak_step = None;
        for index in 0..V_DOTS.len() {
            let (peak_step, peak_value) = (0..=half)
                .map(|step| (step, v_brightness(index, step as f32 / V_STOPS as f32)))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap();
            assert!(
                peak_value > 0.98,
                "dot {index} only reached {peak_value} at V_STOPS={V_STOPS}"
            );
            if let Some(prev) = previous_peak_step {
                assert!(
                    peak_step > prev,
                    "dot {index} peaked at step {peak_step}, not after previous dot at {prev}"
                );
            }
            previous_peak_step = Some(peak_step);
        }
    }

    #[test]
    fn streaming_caret_breathes_within_restrained_bounds_and_closes_seamlessly() {
        assert!((caret_brightness(0.0) - caret_brightness(1.0)).abs() < 1e-5);
        assert!((caret_brightness(0.0) - 0.96).abs() < 1e-5);
        assert!((caret_brightness(0.5) - 0.26).abs() < 1e-5);
        assert!((caret_brightness(0.25) - caret_brightness(0.75)).abs() < 1e-5);
    }
}
