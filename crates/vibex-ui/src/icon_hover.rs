//! Timing contract for pointer-driven icon motion in desktop and Bot Space.

use std::time::{Duration, Instant};

pub const MORPH_DURATION: Duration = Duration::from_millis(300);
const ENTER_COOLDOWN: Duration = Duration::from_millis(650);
const LEAVE_COOLDOWN: Duration = Duration::from_millis(450);

#[derive(Debug, Clone, Copy)]
struct Morph {
    from: f32,
    to: f32,
    started: Instant,
    duration: Duration,
}

/// One mounted icon's linear progress, independent of its button's hover styling.
#[derive(Debug, Default, Clone, Copy)]
pub struct IconHover {
    morph: Option<Morph>,
    cooldown_until: Option<Instant>,
}

impl IconHover {
    /// Returns whether an edge started a transition or reduced motion cleared it.
    /// A suppressed enter does not queue a replay when the cooldown expires.
    pub fn set_hover(
        &mut self,
        hovered: bool,
        reduced: bool,
        now: Instant,
        duration: Duration,
    ) -> bool {
        if reduced {
            let changed = self.morph.is_some();
            *self = Self::default();
            return changed;
        }

        let was_hovered = self.morph.is_some_and(|morph| morph.to == 1.0);
        if hovered == was_hovered || (hovered && self.is_cooling_down(now)) {
            return false;
        }

        let deadline = now
            + if hovered {
                ENTER_COOLDOWN
            } else {
                LEAVE_COOLDOWN
            };
        self.cooldown_until = Some(
            self.cooldown_until
                .map_or(deadline, |old| old.max(deadline)),
        );
        self.morph = Some(Morph {
            from: self.progress(now),
            to: if hovered { 1.0 } else { 0.0 },
            started: now,
            duration,
        });
        true
    }

    pub fn progress(&self, now: Instant) -> f32 {
        let Some(morph) = self.morph else {
            return 0.0;
        };
        let elapsed = now.saturating_duration_since(morph.started);
        if elapsed >= morph.duration {
            return morph.to;
        }
        let fraction = elapsed.as_secs_f32() / morph.duration.as_secs_f32();
        morph.from + (morph.to - morph.from) * fraction
    }

    pub fn is_animating(&self, now: Instant) -> bool {
        self.morph.is_some_and(|morph| {
            morph.from != morph.to && now.saturating_duration_since(morph.started) < morph.duration
        })
    }

    pub fn is_cooling_down(&self, now: Instant) -> bool {
        self.cooldown_until.is_some_and(|until| now < until)
    }

    pub fn is_hovered(&self) -> bool {
        self.morph.is_some_and(|morph| morph.to == 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn early_leave_reverses_without_jump_and_jitter_never_replays() {
        let mut hover = IconHover::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);

        assert!(hover.set_hover(true, false, start, MORPH_DURATION));
        let before_leave = hover.progress(at(100));
        assert!(before_leave > 0.0 && before_leave < 1.0);
        assert!(hover.set_hover(false, false, at(100), MORPH_DURATION));
        assert_eq!(hover.progress(at(100)), before_leave);
        assert!(!hover.set_hover(true, false, at(120), MORPH_DURATION));
        assert!(hover.progress(at(180)) < before_leave);
        assert_eq!(hover.progress(at(650)), 0.0);
        assert!(!hover.is_animating(at(500)));
        assert!(!hover.set_hover(false, false, at(650), MORPH_DURATION));
        assert!(hover.set_hover(true, false, at(651), MORPH_DURATION));
    }

    #[test]
    fn even_a_long_hover_needs_a_quiet_period_after_leaving() {
        let mut hover = IconHover::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);

        hover.set_hover(true, false, start, MORPH_DURATION);
        assert_eq!(hover.progress(at(2000)), 1.0);
        assert!(hover.set_hover(false, false, at(2000), MORPH_DURATION));
        assert!(!hover.set_hover(true, false, at(2400), MORPH_DURATION));
        assert!(hover.set_hover(true, false, at(2450), MORPH_DURATION));
    }

    #[test]
    fn cooldown_is_local_and_reduced_motion_clears_transition() {
        let mut first = IconHover::default();
        let mut second = IconHover::default();
        let now = Instant::now();
        assert!(first.set_hover(true, false, now, MORPH_DURATION));
        assert!(second.set_hover(true, false, now, MORPH_DURATION));

        assert!(first.set_hover(true, true, now, MORPH_DURATION));
        assert_eq!(first.progress(now), 0.0);
        assert!(!first.is_animating(now));
        assert!(!first.is_cooling_down(now));
        assert!(second.is_animating(now));
    }
}
