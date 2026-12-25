//! Coalescing for a live subscription that fell behind.
//!
//! A broadcast receiver reports a lag once per reading, and a runtime that
//! produces faster than the channel consumes reports it again before the last
//! recovery has finished. Recovering once per reading turned one backlog into a
//! stream of identical notices: the chat spammed itself exactly while it was
//! already behind, and every send made the next reading later still.
//!
//! Two things fix that. The backlog is drained beside the subscription instead
//! of inside it, one drain at a time, and a reading that arrives while a drain
//! runs folds into one more round of the same drain. And the notice is sent once
//! per backlog: readings that keep arriving belong to the same episode, so a
//! chat is told when it starts falling behind, not once per batch. The approval
//! cards are still re-sent on every round — a pending card the chat never saw is
//! the one thing it cannot find any other way.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use vibex_core::ImBindingId;

/// How long a run of lag readings has to pause before the next reading counts as
/// a new backlog. A runtime that keeps producing faster than the channel drains
/// is one episode, however many readings it reports.
const EPISODE_GAP_MS: i64 = 2 * 60 * 1000;
/// Hard cap on tracked bindings in `State::noticed_ms` so deleted or ephemeral
/// bindings cannot grow memory unboundedly.
const MAX_NOTICED_BINDINGS: usize = 256;

#[derive(Default)]
struct State {
    /// Which drain owns the backlog, if any. A generation rather than a flag:
    /// only the drain that claimed the slot may release it, so a cancelled task
    /// cannot clear the slot a newer drain has already taken.
    running: Option<u64>,
    next_generation: u64,
    /// A reading arrived while that drain was running, so it owes another
    /// round once the current one settles.
    another_round: bool,
    /// When the last lag reading arrived.
    last_lag_ms: i64,
    /// When the run of readings the last one belongs to began.
    episode_started_ms: i64,
    /// When each binding was last told about a backlog.
    noticed_ms: HashMap<ImBindingId, i64>,
}

impl State {
    fn note_lag(&mut self, now_ms: i64) {
        if now_ms.saturating_sub(self.last_lag_ms) > EPISODE_GAP_MS {
            self.episode_started_ms = now_ms;
        }
        self.last_lag_ms = now_ms;
    }

    fn release(&mut self) {
        self.running = None;
        // Nobody owns the slot now, so no round is owed; the next reading
        // claims the slot from scratch.
        self.another_round = false;
    }
}

/// Coalesces recovery from dropped live events.
#[derive(Default)]
pub(crate) struct LagRecovery {
    state: Mutex<State>,
}

impl LagRecovery {
    fn lock_state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Claims the drain and returns its generation.
    ///
    /// `None` means a drain already owns the backlog: the reading that just
    /// arrived is folded into it instead of starting a second drain that would
    /// compete for the same provider quota.
    pub(crate) fn try_begin(&self, now_ms: i64) -> Option<u64> {
        let mut state = self.lock_state();
        state.note_lag(now_ms);
        if state.running.is_some() {
            state.another_round = true;
            return None;
        }
        let generation = state.next_generation;
        state.next_generation = state.next_generation.wrapping_add(1);
        state.running = Some(generation);
        Some(generation)
    }

    /// Ends one round of `generation`.
    ///
    /// `true` means a reading arrived while it ran, so the same drain owes one
    /// more round; that round covers every reading up to the flag being taken.
    /// `false` means the drain is done. A generation that no longer owns the
    /// slot reports `false` without touching it.
    pub(crate) fn finish_round(&self, generation: u64) -> bool {
        let mut state = self.lock_state();
        if state.running != Some(generation) {
            return false;
        }
        if state.another_round {
            state.another_round = false;
            true
        } else {
            state.running = None;
            false
        }
    }

    /// Releases the slot of a drain that is stopping early.
    pub(crate) fn abandon(&self, generation: u64) {
        let mut state = self.lock_state();
        if state.running == Some(generation) {
            state.release();
        }
    }

    /// Whether this binding may be told about the current backlog.
    ///
    /// One notice per binding per backlog: the reading that starts an episode
    /// speaks for every reading that follows it. The claim is recorded before
    /// the send, not after: a provider that refuses the notice must not turn
    /// that into a retry loop.
    pub(crate) fn claim_notice(&self, binding_id: &ImBindingId, now_ms: i64) -> bool {
        let mut state = self.lock_state();
        let told = state.noticed_ms.get(binding_id).copied();
        let due = told.is_none_or(|last| last < state.episode_started_ms);
        if due {
            let episode_started_ms = state.episode_started_ms;
            if state.noticed_ms.len() >= MAX_NOTICED_BINDINGS {
                state
                    .noticed_ms
                    .retain(|_, &mut last| last >= episode_started_ms);
                while state.noticed_ms.len() >= MAX_NOTICED_BINDINGS {
                    let Some(oldest) = state
                        .noticed_ms
                        .iter()
                        .min_by_key(|(_, last)| **last)
                        .map(|(id, _)| id.clone())
                    else {
                        break;
                    };
                    state.noticed_ms.remove(&oldest);
                }
            }
            state.noticed_ms.insert(binding_id.clone(), now_ms);
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_drain_owns_the_backlog() {
        let lag = LagRecovery::default();
        let generation = lag.try_begin(1_000).expect("first drain");
        // Readings that arrive while it runs belong to the same drain.
        assert!(lag.try_begin(1_100).is_none());
        // That reading is folded in: the drain owes one more round, and the
        // round after it is the end.
        assert!(lag.finish_round(generation));
        assert!(
            !lag.finish_round(generation),
            "the folded round was the end"
        );
        assert!(lag.try_begin(2_000).is_some(), "the next backlog drains");
    }

    #[test]
    fn a_stale_generation_cannot_release_a_newer_drain() {
        let lag = LagRecovery::default();
        let cancelled = lag.try_begin(1_000).expect("first drain");
        // A cancelled task drops its guard while a new drain may already own
        // the slot; the guard carries the generation it claimed for this.
        lag.abandon(cancelled);
        let current = lag.try_begin(1_100).expect("second drain");
        lag.abandon(cancelled);
        assert!(
            lag.try_begin(1_200).is_none(),
            "the cancelled drain must not free the slot the new one owns"
        );
        lag.abandon(current);
        assert!(lag.try_begin(1_300).is_some());
    }

    #[test]
    fn a_chat_is_told_once_per_backlog_not_once_per_reading() {
        let lag = LagRecovery::default();
        let binding = ImBindingId::new();
        let _first = lag.try_begin(1_000).expect("drain");
        assert!(lag.claim_notice(&binding, 1_000), "the backlog starts here");
        for offset in 1..200 {
            let now = 1_000 + offset * 1_000;
            // Every reading is folded into the same drain and the same episode.
            assert!(lag.try_begin(now).is_none());
            assert!(!lag.claim_notice(&binding, now), "reading {offset} floods");
        }
    }

    #[test]
    fn a_quiet_gap_starts_a_new_backlog_worth_telling_again() {
        let lag = LagRecovery::default();
        let binding = ImBindingId::new();
        let first = lag.try_begin(1_000).expect("drain");
        assert!(lag.claim_notice(&binding, 1_000));
        assert!(!lag.finish_round(first), "the drain ended quietly");
        let _second = lag
            .try_begin(1_000 + EPISODE_GAP_MS + 1)
            .expect("the drain ended long ago");
        assert!(
            lag.claim_notice(&binding, 1_000 + EPISODE_GAP_MS + 1),
            "a later backlog is a new thing to report"
        );
    }

    #[test]
    fn one_chat_being_told_does_not_silence_another() {
        let lag = LagRecovery::default();
        let first = ImBindingId::new();
        let second = ImBindingId::new();
        let _drain = lag.try_begin(1_000).expect("drain");
        assert!(lag.claim_notice(&first, 1_000));
        assert!(lag.claim_notice(&second, 1_000));
        assert!(!lag.claim_notice(&first, 2_000));
        assert!(!lag.claim_notice(&second, 2_000));
    }

    #[test]
    fn noticed_ms_prunes_stale_entries_and_evicts_oldest_at_cap() {
        let lag = LagRecovery::default();
        let first_episode_start = 10_000;
        let drain1 = lag.try_begin(first_episode_start).expect("first drain");
        for offset in 0..MAX_NOTICED_BINDINGS {
            let binding = ImBindingId::new();
            assert!(lag.claim_notice(&binding, first_episode_start + offset as i64));
        }
        assert_eq!(lag.lock_state().noticed_ms.len(), MAX_NOTICED_BINDINGS);
        assert!(!lag.finish_round(drain1));

        // New episode: claiming once at >= MAX_NOTICED_BINDINGS prunes all stale
        // entries from the prior episode instead of keeping them around.
        let second_episode_start = first_episode_start + EPISODE_GAP_MS + 10_000;
        let _drain2 = lag.try_begin(second_episode_start).expect("second drain");
        let fresh_first = ImBindingId::new();
        assert!(lag.claim_notice(&fresh_first, second_episode_start));
        assert_eq!(
            lag.lock_state().noticed_ms.len(),
            1,
            "stale entries older than episode_started_ms must be pruned"
        );

        // Fill the current episode past MAX_NOTICED_BINDINGS; map stays capped
        // at MAX_NOTICED_BINDINGS and evicts the oldest timestamped entries.
        let mut newest = fresh_first.clone();
        for offset in 1..(MAX_NOTICED_BINDINGS + 20) {
            let binding = ImBindingId::new();
            assert!(lag.claim_notice(&binding, second_episode_start + offset as i64));
            newest = binding;
        }
        let state = lag.lock_state();
        assert_eq!(state.noticed_ms.len(), MAX_NOTICED_BINDINGS);
        assert!(
            !state.noticed_ms.contains_key(&fresh_first),
            "oldest entry must be evicted once cap is reached"
        );
        assert!(state.noticed_ms.contains_key(&newest));
    }

    #[test]
    fn lag_recovery_recovers_from_poisoned_mutex_including_drop_abandon() {
        use std::sync::Arc;

        struct AbandonOnDrop {
            lag: Arc<LagRecovery>,
            generation: u64,
        }

        impl Drop for AbandonOnDrop {
            fn drop(&mut self) {
                self.lag.abandon(self.generation);
            }
        }

        let lag = Arc::new(LagRecovery::default());
        let generation = lag.try_begin(1_000).expect("initial drain");

        // Poison the mutex while an AbandonOnDrop guard is live on the stack;
        // Drop runs during unwinding and must recover cleanly without aborting.
        let lag_for_panic = Arc::clone(&lag);
        let res = std::thread::spawn(move || {
            let _guard = AbandonOnDrop {
                lag: Arc::clone(&lag_for_panic),
                generation,
            };
            let _lock = lag_for_panic.state.lock().expect("lock before panic");
            panic!("simulated panic while holding lag recovery lock");
        })
        .join();
        assert!(res.is_err());
        assert!(lag.state.is_poisoned());

        // Abandon ran during Drop and released the slot; subsequent operations succeed.
        let next_gen = lag
            .try_begin(2_000)
            .expect("try_begin must recover poisoned lock and acquire freed slot");
        let binding = ImBindingId::new();
        assert!(lag.claim_notice(&binding, 2_000));
        assert!(!lag.finish_round(next_gen));
    }
}
