//! Per-`(host, account)` rate-limit circuit breaker and backoff tracker.

use std::collections::HashMap;
use std::sync::Mutex;

use vibex_core::unix_timestamp_ms;

const DEFAULT_PRIMARY_BACKOFF_MS: i64 = 60_000;
const DEFAULT_SECONDARY_BACKOFF_MS: i64 = 120_000;
const MAX_BACKOFF_MS: i64 = 15 * 60_000;
const PRUNE_THRESHOLD: usize = 64;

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
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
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
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() >= PRUNE_THRESHOLD {
            guard.retain(|_, entry| entry.reset_at_ms > now);
        }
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
        let max_reset = now.saturating_add(MAX_BACKOFF_MS);
        let reset_at_ms = explicit_reset_at_ms
            .filter(|ts| *ts > now)
            .map(|ts| ts.min(max_reset))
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
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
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
        let line = rest.split(['\r', '\n']).next().unwrap_or("");
        let tok = line.split_whitespace().next()?;
        let trimmed = tok.trim_end_matches([',', ';', '.', ')', ']', '}', '"', '\'']);
        if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let max_secs = MAX_BACKOFF_MS / 1000;
        let secs = match trimmed.parse::<i64>() {
            Ok(secs) if secs > 0 => secs.min(max_secs),
            Ok(_) => return None,
            Err(_) => max_secs,
        };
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

    #[test]
    fn explicit_reset_and_huge_retry_after_clamp_to_max_backoff() {
        let breaker = RateLimitBreaker::new();

        let before = unix_timestamp_ms();
        let reset = breaker.record_rate_limit(
            "github.com",
            Some("alice"),
            Some(before + 86_400_000),
            false,
        );
        let after = unix_timestamp_ms();
        assert!(reset >= before + MAX_BACKOFF_MS);
        assert!(reset <= after + MAX_BACKOFF_MS);

        let before = unix_timestamp_ms();
        let huge_reset =
            breaker.record_rate_limit("github.com", Some("bob"), Some(i64::MAX), false);
        let after = unix_timestamp_ms();
        assert!(huge_reset >= before + MAX_BACKOFF_MS);
        assert!(huge_reset <= after + MAX_BACKOFF_MS);

        let before = unix_timestamp_ms();
        let (retry_after_ms, is_secondary) =
            detect_rate_limit_signal("HTTP 429 Too Many Requests. Retry-After: 86400")
                .expect("should detect rate limit");
        let after = unix_timestamp_ms();
        assert!(is_secondary);
        let ts = retry_after_ms.expect("should parse positive Retry-After");
        assert!(ts >= before + MAX_BACKOFF_MS);
        assert!(ts <= after + MAX_BACKOFF_MS);

        let before = unix_timestamp_ms();
        let (overflow_retry_ms, _) = detect_rate_limit_signal(
            "API rate limit exceeded. Retry-After: 99999999999999999999999999",
        )
        .expect("should detect rate limit");
        let after = unix_timestamp_ms();
        let ts = overflow_retry_ms.expect("overflowing positive digits should clamp, not overflow");
        assert!(ts >= before + MAX_BACKOFF_MS);
        assert!(ts <= after + MAX_BACKOFF_MS);
    }

    #[test]
    fn detect_rate_limit_rejects_non_positive_and_http_date_retry_after() {
        assert_eq!(
            detect_rate_limit_signal("HTTP 429 Too Many Requests. Retry-After: 0"),
            Some((None, true))
        );
        assert_eq!(
            detect_rate_limit_signal("API rate limit exceeded. Retry-After: -10"),
            Some((None, false))
        );
        assert_eq!(
            detect_rate_limit_signal(
                "HTTP 429 Too Many Requests. Retry-After: Wed, 21 Oct 2026 07:28:00 GMT"
            ),
            Some((None, true))
        );

        let before = unix_timestamp_ms();
        let (retry_ms, is_secondary) =
            detect_rate_limit_signal("API rate limit exceeded. Retry-After: 45, please wait")
                .expect("should detect rate limit");
        let after = unix_timestamp_ms();
        assert!(!is_secondary);
        let ts = retry_ms.expect("positive Retry-After with trailing punctuation should parse");
        assert!(ts >= before + 45_000);
        assert!(ts <= after + 45_000);
    }

    #[test]
    fn record_rate_limit_prunes_expired_entries_and_preserves_active() {
        let breaker = RateLimitBreaker::new();
        let now = unix_timestamp_ms();
        {
            let mut guard = breaker.entries.lock().unwrap();
            for i in 0..PRUNE_THRESHOLD {
                guard.insert(
                    (format!("expired-{i}.example"), "user".to_string()),
                    BreakerEntry {
                        reset_at_ms: now - 10_000,
                        consecutive_hits: 1,
                    },
                );
            }
            guard.insert(
                ("active-a.example".to_string(), "alice".to_string()),
                BreakerEntry {
                    reset_at_ms: now + 60_000,
                    consecutive_hits: 1,
                },
            );
            guard.insert(
                ("active-b.example".to_string(), "bob".to_string()),
                BreakerEntry {
                    reset_at_ms: now + 120_000,
                    consecutive_hits: 2,
                },
            );
        }

        let new_reset = breaker.record_rate_limit("github.com", Some("fresh"), None, false);
        assert!(new_reset > now);

        let guard = breaker.entries.lock().unwrap();
        assert_eq!(
            guard.len(),
            3,
            "all expired entries must be pruned while preserving active ones and the new entry"
        );
        drop(guard);

        assert!(
            breaker
                .active_reset_at_ms("active-a.example", Some("alice"))
                .is_some()
        );
        assert!(
            breaker
                .active_reset_at_ms("active-b.example", Some("bob"))
                .is_some()
        );
        assert_eq!(
            breaker.active_reset_at_ms("github.com", Some("fresh")),
            Some(new_reset)
        );
    }

    #[test]
    fn breaker_recovers_from_poisoned_mutex() {
        use std::sync::Arc;

        let breaker = Arc::new(RateLimitBreaker::new());
        let poisoned = Arc::clone(&breaker);
        let _ = std::thread::spawn(move || {
            let _guard = poisoned.entries.lock().unwrap();
            panic!("poison rate limit mutex");
        })
        .join();

        assert!(
            breaker
                .active_reset_at_ms("github.com", Some("alice"))
                .is_none()
        );
        let reset = breaker.record_rate_limit("github.com", Some("alice"), None, false);
        assert_eq!(
            breaker.active_reset_at_ms("github.com", Some("alice")),
            Some(reset)
        );
        breaker.record_success("github.com", Some("alice"));
        assert!(
            breaker
                .active_reset_at_ms("github.com", Some("alice"))
                .is_none()
        );
    }
}
