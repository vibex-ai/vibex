//! Per-`(host, account)` rate-limit circuit breaker and backoff tracker.

use std::collections::HashMap;
use std::sync::Mutex;

use vibex_core::unix_timestamp_ms;

const DEFAULT_PRIMARY_BACKOFF_MS: i64 = 60_000;
const DEFAULT_SECONDARY_BACKOFF_MS: i64 = 120_000;
const MAX_BACKOFF_MS: i64 = 15 * 60_000;

#[derive(Debug, Clone)]
struct BreakerEntry {
    reset_at_ms: i64,
    consecutive_hits: u32,
}

/// Tracks rate-limit cooldown windows keyed by `(host, account_login)`.
#[derive(Debug, Default)]
pub struct RateLimitBreaker {
    entries: Mutex<HashMap<(String, String), BreakerEntry>>,
}

impl RateLimitBreaker {
    pub fn new() -> Self {
        Self::default()
    }

    fn normalize_key(host: &str, account: Option<&str>) -> (String, String) {
        (
            host.trim().to_ascii_lowercase(),
            account.unwrap_or_default().trim().to_ascii_lowercase(),
        )
    }

    /// Returns `Some(reset_at_ms)` if the circuit breaker is currently open.
    pub fn active_reset_at_ms(&self, host: &str, account: Option<&str>) -> Option<i64> {
        let now = unix_timestamp_ms();
        let key = Self::normalize_key(host, account);
        let mut guard = self.entries.lock().expect("rate limit lock poisoned");
        match guard.get(&key) {
            Some(entry) if entry.reset_at_ms > now => Some(entry.reset_at_ms),
            Some(_) => {
                guard.remove(&key);
                None
            }
            None => None,
        }
    }

    /// Records a rate-limit response and returns the computed `reset_at_ms`.
    pub fn record_rate_limit(
        &self,
        host: &str,
        account: Option<&str>,
        explicit_reset_at_ms: Option<i64>,
        secondary: bool,
    ) -> i64 {
        let now = unix_timestamp_ms();
        let key = Self::normalize_key(host, account);
        let mut guard = self.entries.lock().expect("rate limit lock poisoned");
        let hits = guard
            .get(&key)
            .map(|e| e.consecutive_hits.saturating_add(1))
            .unwrap_or(1);

        let base = if secondary {
            DEFAULT_SECONDARY_BACKOFF_MS
        } else {
            DEFAULT_PRIMARY_BACKOFF_MS
        };
        let exp_backoff = base
            .saturating_mul(1_i64 << (hits.saturating_sub(1).min(4)))
            .min(MAX_BACKOFF_MS);
        let fallback_reset = now.saturating_add(exp_backoff);
        let reset_at_ms = explicit_reset_at_ms
            .filter(|ts| *ts > now)
            .unwrap_or(fallback_reset);

        guard.insert(
            key,
            BreakerEntry {
                reset_at_ms,
                consecutive_hits: hits,
            },
        );
        reset_at_ms
    }

    /// Clears consecutive hit counters after a successful call.
    pub fn record_success(&self, host: &str, account: Option<&str>) {
        let key = Self::normalize_key(host, account);
        let mut guard = self.entries.lock().expect("rate limit lock poisoned");
        guard.remove(&key);
    }
}

/// Inspects CLI stderr/stdout for GitHub / GitLab / Forgejo rate-limit signals.
pub fn detect_rate_limit_signal(stderr: &str) -> Option<(Option<i64>, bool)> {
    let lower = stderr.to_ascii_lowercase();
    let is_secondary = lower.contains("secondary rate limit")
        || lower.contains("abuse detection")
        || lower.contains("too many requests");
    let is_primary = lower.contains("api rate limit exceeded")
        || lower.contains("rate limit exceeded")
        || lower.contains("http 429")
        || lower.contains("x-ratelimit-remaining: 0");

    if !is_primary && !is_secondary {
        return None;
    }

    // Attempt to parse `retry-after: <seconds>` if present.
    let retry_after_ms = lower.find("retry-after:").and_then(|idx| {
        let rest = &lower[idx + "retry-after:".len()..];
        let secs = rest.split_whitespace().next().and_then(|tok| {
            tok.trim_end_matches(|c: char| !c.is_ascii_digit())
                .parse::<i64>()
                .ok()
        })?;
        Some(unix_timestamp_ms().saturating_add(secs.saturating_mul(1000)))
    });

    Some((retry_after_ms, is_secondary))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breaker_opens_and_resets_on_success() {
        let breaker = RateLimitBreaker::new();
        assert!(
            breaker
                .active_reset_at_ms("github.com", Some("alice"))
                .is_none()
        );

        let reset = breaker.record_rate_limit("github.com", Some("alice"), None, false);
        assert!(reset > unix_timestamp_ms());
        assert_eq!(
            breaker.active_reset_at_ms("github.com", Some("alice")),
            Some(reset)
        );
        assert!(
            breaker
                .active_reset_at_ms("github.com", Some("bob"))
                .is_none()
        );

        breaker.record_success("github.com", Some("alice"));
        assert!(
            breaker
                .active_reset_at_ms("github.com", Some("alice"))
                .is_none()
        );
    }

    #[test]
    fn detects_primary_and_secondary_limits() {
        assert_eq!(
            detect_rate_limit_signal("API rate limit exceeded for user"),
            Some((None, false))
        );
        let sec =
            detect_rate_limit_signal("You have exceeded a secondary rate limit. Retry-After: 30");
        assert!(matches!(sec, Some((Some(_), true))));
        assert!(detect_rate_limit_signal("not found").is_none());
    }
}
