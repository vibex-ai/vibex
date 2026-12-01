//! Sliding-window per-principal rate limiter (60-second window).

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use vibex_core::{OperatorPrincipalId, VibexError, VibexResult};

const WINDOW_MS: i64 = 60_000;

#[derive(Debug, Default)]
pub struct OperatorRateLimiter {
    buckets: Mutex<HashMap<OperatorPrincipalId, VecDeque<i64>>>,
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
        let queue = guard.entry(principal_id.clone()).or_default();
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
        guard.remove(principal_id);
    }
}
