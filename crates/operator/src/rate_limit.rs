//! Sliding-window per-principal rate limiter (60-second window).

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use vibex_core::{OperatorPrincipalId, VibexError, VibexResult};

const WINDOW_MS: i64 = 60_000;
const PRUNE_MIN_BUCKETS: usize = 64;
const PRUNE_NEW_KEY_BUCKETS: usize = 256;

#[derive(Debug, Default)]
struct RateLimiterBuckets {
    entries: HashMap<OperatorPrincipalId, VecDeque<i64>>,
    last_pruned_ms: Option<i64>,
}

#[derive(Debug, Default)]
pub struct OperatorRateLimiter {
    buckets: Mutex<RateLimiterBuckets>,
}

impl OperatorRateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn check_and_record(
        &self,
        principal_id: &OperatorPrincipalId,
        limit_per_minute: u32,
        exempt: bool,
        now_ms: i64,
    ) -> VibexResult<()> {
        if exempt {
            return Ok(());
        }
        let limit = usize::try_from(limit_per_minute.max(1)).unwrap_or(60);
        let cutoff = now_ms.saturating_sub(WINDOW_MS);
        let mut guard = self
            .buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let is_new_key = !guard.entries.contains_key(principal_id);
        let should_prune = guard.entries.len() >= PRUNE_MIN_BUCKETS
            && (guard
                .last_pruned_ms
                .is_none_or(|last| now_ms.saturating_sub(last) >= WINDOW_MS)
                || (is_new_key && guard.entries.len() >= PRUNE_NEW_KEY_BUCKETS));
        if should_prune {
            guard
                .entries
                .retain(|_, queue| queue.back().is_some_and(|&ts| ts > cutoff));
            guard.last_pruned_ms = Some(now_ms);
        }
        let queue = guard.entries.entry(principal_id.clone()).or_default();
        while queue.front().is_some_and(|&ts| ts <= cutoff) {
            queue.pop_front();
        }
        if queue.len() >= limit {
            return Err(VibexError::conflict(
                "operator_rate_limited",
                format!("operator rate limit exceeded ({limit_per_minute} requests/minute)"),
            ));
        }
        queue.push_back(now_ms);
        Ok(())
    }

    pub fn clear_principal(&self, principal_id: &OperatorPrincipalId) {
        let mut guard = self
            .buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.entries.remove(principal_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_rate_limit_within_window_and_allows_after_expiry() {
        let limiter = OperatorRateLimiter::new();
        let principal = OperatorPrincipalId::new();

        // Exempt requests never trigger limiting or insert buckets.
        limiter
            .check_and_record(&principal, 1, true, 1_000)
            .expect("exempt call succeeds");
        assert!(limiter.buckets.lock().unwrap().entries.is_empty());

        limiter
            .check_and_record(&principal, 2, false, 1_000)
            .expect("first call succeeds");
        limiter
            .check_and_record(&principal, 2, false, 2_000)
            .expect("second call succeeds");
        let err = limiter
            .check_and_record(&principal, 2, false, 3_000)
            .expect_err("third call within window is rejected");
        assert!(err.to_string().contains("operator rate limit exceeded"));

        // Once the first timestamp falls out of WINDOW_MS, a new call succeeds.
        limiter
            .check_and_record(&principal, 2, false, 1_000 + WINDOW_MS)
            .expect("call succeeds after oldest entry expires");
    }

    #[test]
    fn clear_principal_removes_bucket_and_resets_quota() {
        let limiter = OperatorRateLimiter::new();
        let principal = OperatorPrincipalId::new();

        limiter
            .check_and_record(&principal, 1, false, 5_000)
            .expect("first call succeeds");
        assert!(
            limiter
                .check_and_record(&principal, 1, false, 5_500)
                .is_err()
        );

        limiter.clear_principal(&principal);
        assert!(
            !limiter
                .buckets
                .lock()
                .unwrap()
                .entries
                .contains_key(&principal)
        );
        limiter
            .check_and_record(&principal, 1, false, 5_600)
            .expect("call succeeds immediately after clear_principal");
    }

    #[test]
    fn prunes_expired_idle_buckets_past_window_while_keeping_active_ones() {
        let limiter = OperatorRateLimiter::new();
        let mut idle_principals = Vec::new();
        for _ in 0..PRUNE_MIN_BUCKETS {
            let principal = OperatorPrincipalId::new();
            limiter
                .check_and_record(&principal, 10, false, 10_000)
                .expect("idle principal recorded");
            idle_principals.push(principal);
        }

        // One active principal arrives later so it is still inside WINDOW_MS
        // when the initial 64 idle principals expire.
        let active = OperatorPrincipalId::new();
        limiter
            .check_and_record(&active, 10, false, 50_000)
            .expect("active principal recorded");
        assert_eq!(
            limiter.buckets.lock().unwrap().entries.len(),
            PRUNE_MIN_BUCKETS + 1
        );

        // At 50_000, the 65th insert ran the initial prune (setting
        // last_pruned_ms = 50_000). Refresh `active` before advancing to
        // 50_000 + WINDOW_MS so the next periodic prune drops the 64 expired
        // idle principals while keeping `active`.
        limiter
            .check_and_record(&active, 10, false, 80_000)
            .expect("active principal refreshed");

        let trigger = OperatorPrincipalId::new();
        limiter
            .check_and_record(&trigger, 10, false, 50_000 + WINDOW_MS)
            .expect("trigger call prunes expired principals");

        let guard = limiter.buckets.lock().unwrap();
        assert_eq!(guard.entries.len(), 2);
        assert!(guard.entries.contains_key(&active));
        assert!(guard.entries.contains_key(&trigger));
        for idle in &idle_principals {
            assert!(!guard.entries.contains_key(idle));
        }
    }

    #[test]
    fn prunes_expired_buckets_when_inserting_new_key_at_high_water_mark() {
        let limiter = OperatorRateLimiter::new();
        // Seed 256 principals at t = 1_000 (initial prune sets last_pruned_ms = 1_000
        // once length reaches PRUNE_MIN_BUCKETS).
        for _ in 0..PRUNE_NEW_KEY_BUCKETS {
            let principal = OperatorPrincipalId::new();
            limiter
                .check_and_record(&principal, 10, false, 1_000)
                .expect("seed principal");
        }
        // Simulate a recent prune timestamp (e.g. 50_000) while those 256 keys
        // have expired by t = 62_000 (< WINDOW_MS since 50_000, > WINDOW_MS since 1_000).
        limiter.buckets.lock().unwrap().last_pruned_ms = Some(50_000);

        let fresh = OperatorPrincipalId::new();
        limiter
            .check_and_record(&fresh, 10, false, 62_000)
            .expect("new key insert at high-water mark triggers prune");

        let guard = limiter.buckets.lock().unwrap();
        assert_eq!(guard.entries.len(), 1);
        assert!(guard.entries.contains_key(&fresh));
    }
}
