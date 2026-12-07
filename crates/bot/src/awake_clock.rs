//! Production scheduler guardrails: 12-hour offline catch-up coalescing,
//! 15-second routine staggering, exponential failure backoff (alert-once), and
//! awake-only duration tracking (`P2-T05`).

/// Maximum offline catch-up lookback window (12 hours).
pub const BOT_CATCHUP_WINDOW_MS: i64 = 12 * 60 * 60 * 1000;

/// Stagger spacing applied when multiple coalesced routines are due at once (15 seconds).
pub const BOT_ROUTINE_STAGGER_MS: i64 = 15 * 1000;

/// Consecutive failure count at which exponential backoff activates and emits a
/// single alert.
pub const BOT_BACKOFF_ALERT_THRESHOLD: u32 = 3;

/// Default base backoff delay (5 minutes) and cap (6 hours).
pub const BOT_BACKOFF_BASE_MS: i64 = 5 * 60 * 1000;
pub const BOT_BACKOFF_MAX_MS: i64 = 6 * 60 * 60 * 1000;

/// Wall-clock jump larger than 60 seconds between ticks is treated as machine
/// sleep rather than awake execution time.
pub const AWAKE_CLOCK_SLEEP_JUMP_MS: i64 = 60 * 1000;

/// Collapses all missed runs for a single routine within the trailing 12-hour
/// window into at most ONE catch-up run (the latest missed timestamp).
///
/// Missed runs older than `max_window_ms` are silently dropped.
pub fn coalesce_missed_runs(
    missed_due_timestamps_ms: &[i64],
    now_ms: i64,
    max_window_ms: i64,
) -> Option<i64> {
    let cutoff = now_ms.saturating_sub(max_window_ms.max(0));
    missed_due_timestamps_ms
        .iter()
        .copied()
        .filter(|&ts| ts <= now_ms && ts >= cutoff)
        .max()
}

/// Computes staggered start timestamps spaced by `stagger_ms` (default 15s) so
/// multiple routines waking up after offline sleep never stampede at once.
pub fn stagger_routine_starts(routine_count: usize, base_now_ms: i64, stagger_ms: i64) -> Vec<i64> {
    let step = stagger_ms.max(0);
    (0..routine_count)
        .map(|index| base_now_ms.saturating_add((index as i64).saturating_mul(step)))
        .collect()
}

/// Exponential failure backoff tracker for a single scheduled routine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoutineBackoffState {
    pub consecutive_failures: u32,
    pub backoff_until_ms: Option<i64>,
    pub alert_emitted: bool,
}

/// Outcome of recording a routine failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackoffOutcome {
    pub consecutive_failures: u32,
    pub next_allowed_ms: i64,
    pub emit_single_alert: bool,
}

impl RoutineBackoffState {
    /// Returns `true` when the routine is still inside a cooldown window.
    pub fn is_in_backoff(&self, now_ms: i64) -> bool {
        self.backoff_until_ms.is_some_and(|until| now_ms < until)
    }

    /// Records a failure and computes exponential backoff delay.
    ///
    /// `emit_single_alert` is `true` **only once** when entering backoff
    /// (`consecutive_failures == BOT_BACKOFF_ALERT_THRESHOLD`), preventing
    /// repetitive alert spam on persistent upstream outages.
    pub fn record_failure(&mut self, now_ms: i64) -> BackoffOutcome {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        let exponent = self.consecutive_failures.saturating_sub(1).min(10);
        let delay = BOT_BACKOFF_BASE_MS
            .saturating_mul(1_i64 << exponent)
            .min(BOT_BACKOFF_MAX_MS);
        let next_allowed_ms = now_ms.saturating_add(delay);
        self.backoff_until_ms = Some(next_allowed_ms);

        let emit_single_alert =
            if !self.alert_emitted && self.consecutive_failures >= BOT_BACKOFF_ALERT_THRESHOLD {
                self.alert_emitted = true;
                true
            } else {
                false
            };

        BackoffOutcome {
            consecutive_failures: self.consecutive_failures,
            next_allowed_ms,
            emit_single_alert,
        }
    }

    /// Resets failure counters and alert latches once a run succeeds.
    pub fn record_success(&mut self) {
        self.consecutive_failures = 0;
        self.backoff_until_ms = None;
        self.alert_emitted = false;
    }
}

/// Deterministic awake-only clock that excludes laptop sleep intervals from
/// local timeout calculations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AwakeClock {
    last_wall_ms: i64,
    awake_elapsed_ms: i64,
    sleep_jump_threshold_ms: i64,
    prevent_sleep_active: bool,
}

impl AwakeClock {
    pub fn new(start_wall_ms: i64) -> Self {
        Self {
            last_wall_ms: start_wall_ms,
            awake_elapsed_ms: 0,
            sleep_jump_threshold_ms: AWAKE_CLOCK_SLEEP_JUMP_MS,
            prevent_sleep_active: false,
        }
    }

    pub fn with_sleep_threshold(mut self, threshold_ms: i64) -> Self {
        self.sleep_jump_threshold_ms = threshold_ms.max(1_000);
        self
    }

    pub fn set_prevent_sleep(&mut self, active: bool) {
        self.prevent_sleep_active = active;
    }

    pub fn prevent_sleep_active(&self) -> bool {
        self.prevent_sleep_active
    }

    /// Advances the clock to `current_wall_ms`. Any jump larger than
    /// `sleep_jump_threshold_ms` is treated as host sleep and NOT billed to
    /// awake execution time.
    pub fn tick(&mut self, current_wall_ms: i64) -> i64 {
        let delta = current_wall_ms.saturating_sub(self.last_wall_ms);
        self.last_wall_ms = current_wall_ms;
        if delta > 0 && delta <= self.sleep_jump_threshold_ms {
            self.awake_elapsed_ms = self.awake_elapsed_ms.saturating_add(delta);
        }
        self.awake_elapsed_ms
    }

    pub fn awake_elapsed_ms(&self) -> i64 {
        self.awake_elapsed_ms
    }

    pub fn has_timed_out(&self, timeout_ms: i64) -> bool {
        self.awake_elapsed_ms >= timeout_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesces_ten_offline_missed_runs_into_one_latest_within_12h() {
        let now = 1_750_000_000_000_i64;
        // 10 missed runs: 3 older than 12h, 7 within 12h
        let missed: Vec<i64> = (1..=10)
            .map(|hours_ago| now - (hours_ago * 2) * 3600 * 1000)
            .collect();
        let latest = coalesce_missed_runs(&missed, now, BOT_CATCHUP_WINDOW_MS);
        assert_eq!(latest, Some(now - 2 * 3600 * 1000));

        // All older than 12h -> None
        let too_old = vec![now - 13 * 3600 * 1000, now - 20 * 3600 * 1000];
        assert_eq!(
            coalesce_missed_runs(&too_old, now, BOT_CATCHUP_WINDOW_MS),
            None
        );
    }

    #[test]
    fn staggers_multiple_routines_by_15_seconds() {
        let starts = stagger_routine_starts(4, 100_000, BOT_ROUTINE_STAGGER_MS);
        assert_eq!(starts, vec![100_000, 115_000, 130_000, 145_000]);
    }

    #[test]
    fn exponential_backoff_alerts_once_and_resets_on_recovery() {
        let mut state = RoutineBackoffState::default();
        let t0 = 1_000_000_i64;

        let f1 = state.record_failure(t0);
        assert!(!f1.emit_single_alert);
        assert_eq!(f1.next_allowed_ms, t0 + BOT_BACKOFF_BASE_MS);

        let f2 = state.record_failure(t0 + 1);
        assert!(!f2.emit_single_alert);
        assert_eq!(f2.next_allowed_ms, t0 + 1 + BOT_BACKOFF_BASE_MS * 2);

        let f3 = state.record_failure(t0 + 2);
        assert!(f3.emit_single_alert);
        assert_eq!(f3.next_allowed_ms, t0 + 2 + BOT_BACKOFF_BASE_MS * 4);

        // 4th failure must NOT emit a second alert
        let f4 = state.record_failure(t0 + 3);
        assert!(!f4.emit_single_alert);
        assert!(state.is_in_backoff(t0 + 10));

        state.record_success();
        assert!(!state.is_in_backoff(t0 + 10));
        assert_eq!(state.consecutive_failures, 0);
        assert!(!state.alert_emitted);
    }

    #[test]
    fn awake_clock_ignores_laptop_sleep_gap_for_timeouts() {
        let mut clock = AwakeClock::new(0);
        clock.tick(10_000);
        clock.tick(20_000);
        // Simulate 4-hour laptop lid-closed sleep
        clock.tick(20_000 + 4 * 3600 * 1000);
        clock.tick(30_000 + 4 * 3600 * 1000);

        assert_eq!(clock.awake_elapsed_ms(), 30_000);
        assert!(!clock.has_timed_out(60_000));
    }
}
