//! Inbound flood control.
//!
//! The outbound queue protects the provider from the runtime. This protects the
//! runtime from a chat: a script driving a paired bot, or a group where several
//! people paste at once, can otherwise start one Agent turn per message.
//!
//! The limits are deliberately generous for a human and tight for a script.
//! Every window is a sliding window in memory: the counters reset when the
//! process restarts, which is the right trade for abuse control — an attacker
//! cannot persist a window across a restart they do not control.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// What one inbound message is allowed to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InboundKind {
    /// Any command, including `/pair`.
    Command,
    /// Plain text that becomes an Agent prompt.
    Prompt,
    /// A pairing attempt, successful or not.
    Pairing,
}

/// A decision about one message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InboundDecision {
    Allow,
    /// The message was over the limit; `retry_after` is how long the caller
    /// should wait before the same message would be accepted.
    Limited {
        retry_after: Duration,
    },
}

/// Prune expired idle windows opportunistically once a bucket map reaches this size.
const PRUNE_THRESHOLD: usize = 64;

struct Window {
    events: VecDeque<Instant>,
    limit: usize,
    window: Duration,
}

impl Window {
    fn new(limit: usize, window: Duration) -> Self {
        Self {
            events: VecDeque::new(),
            limit,
            window,
        }
    }

    fn prune_expired(&mut self, now: Instant) {
        while let Some(front) = self.events.front() {
            if now.saturating_duration_since(*front) >= self.window {
                self.events.pop_front();
            } else {
                break;
            }
        }
    }

    /// Reports how long until there is room, without recording an event.
    fn retry_after(&mut self, now: Instant) -> Option<Duration> {
        self.prune_expired(now);
        if self.limit == 0 {
            return Some(self.window);
        }
        if self.events.len() < self.limit {
            return None;
        }
        // The oldest event has to age out before this one fits.
        self.events.front().map(|front| {
            self.window
                .saturating_sub(now.saturating_duration_since(*front))
        })
    }

    /// Records one event into a window that has room.
    fn record(&mut self, now: Instant) {
        self.prune_expired(now);
        self.events.push_back(now);
    }
}

#[derive(Default)]
struct LimiterBuckets {
    principals: HashMap<String, Window>,
    chats: HashMap<String, Window>,
    pairing: HashMap<String, Window>,
}

/// Per-principal and per-chat attention limits.
pub(crate) struct InboundLimiter {
    buckets: Mutex<LimiterBuckets>,
    principal_limit: usize,
    principal_window: Duration,
    chat_limit: usize,
    chat_window: Duration,
    pairing_limit: usize,
    pairing_window: Duration,
    prune_threshold: usize,
}

impl InboundLimiter {
    /// Human-scale defaults: a person cannot type faster than the per-principal
    /// window, and a busy group still gets a few prompts a minute.
    pub(crate) fn new() -> Self {
        Self {
            buckets: Mutex::new(LimiterBuckets::default()),
            principal_limit: 20,
            principal_window: Duration::from_secs(60),
            chat_limit: 40,
            chat_window: Duration::from_secs(60),
            pairing_limit: 5,
            pairing_window: Duration::from_secs(600),
            prune_threshold: PRUNE_THRESHOLD,
        }
    }

    /// Records a message and decides whether it may proceed.
    ///
    /// The per-chat limit counts every kind so a flood of commands cannot be
    /// split into one flood per principal. Pairing has its own bucket because a
    /// failed code is the one thing worth brute-forcing.
    ///
    /// All applicable buckets are checked before any event is recorded, so a
    /// rejected message never consumes quota from other buckets (for example,
    /// a rate-limited spammer or `/pair` brute-forcer cannot drain a shared
    /// group chat's budget).
    pub(crate) fn check(&self, principal: &str, chat: &str, kind: InboundKind) -> InboundDecision {
        self.check_at(principal, chat, kind, Instant::now())
    }

    fn check_at(
        &self,
        principal: &str,
        chat: &str,
        kind: InboundKind,
        now: Instant,
    ) -> InboundDecision {
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        prune_expired_windows(&mut buckets.chats, self.prune_threshold, now);
        prune_expired_windows(&mut buckets.principals, self.prune_threshold, now);
        prune_expired_windows(&mut buckets.pairing, self.prune_threshold, now);

        // Phase 1: check every applicable window without consuming tokens.
        if kind == InboundKind::Pairing
            && let Some(wait) = peek_wait(
                &mut buckets.pairing,
                chat,
                self.pairing_limit,
                self.pairing_window,
                now,
            )
        {
            return InboundDecision::Limited { retry_after: wait };
        }
        if let Some(wait) = peek_wait(
            &mut buckets.principals,
            principal,
            self.principal_limit,
            self.principal_window,
            now,
        ) {
            return InboundDecision::Limited { retry_after: wait };
        }
        if let Some(wait) = peek_wait(
            &mut buckets.chats,
            chat,
            self.chat_limit,
            self.chat_window,
            now,
        ) {
            return InboundDecision::Limited { retry_after: wait };
        }

        // Phase 2: all applicable windows allow this message; record into each.
        record_event(
            &mut buckets.chats,
            chat,
            self.chat_limit,
            self.chat_window,
            now,
        );
        record_event(
            &mut buckets.principals,
            principal,
            self.principal_limit,
            self.principal_window,
            now,
        );
        if kind == InboundKind::Pairing {
            record_event(
                &mut buckets.pairing,
                chat,
                self.pairing_limit,
                self.pairing_window,
                now,
            );
        }
        InboundDecision::Allow
    }
}

fn prune_expired_windows(
    windows: &mut HashMap<String, Window>,
    prune_threshold: usize,
    now: Instant,
) {
    // A bot that has been idle for hours must not keep one entry per chat
    // forever; an expired window is indistinguishable from a missing one.
    if windows.len() >= prune_threshold {
        windows.retain(|_, window| {
            window.prune_expired(now);
            !window.events.is_empty()
        });
    }
}

fn peek_wait(
    windows: &mut HashMap<String, Window>,
    key: &str,
    limit: usize,
    window_duration: Duration,
    now: Instant,
) -> Option<Duration> {
    if limit == 0 {
        return Some(window_duration);
    }
    let window = windows.get_mut(key)?;
    let wait = window.retry_after(now);
    if window.events.is_empty() {
        windows.remove(key);
    }
    wait
}

fn record_event(
    windows: &mut HashMap<String, Window>,
    key: &str,
    limit: usize,
    window: Duration,
    now: Instant,
) {
    windows
        .entry(key.to_string())
        .or_insert_with(|| Window::new(limit, window))
        .record(now);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_human_is_never_limited() {
        let limiter = InboundLimiter::new();
        for _ in 0..20 {
            assert_eq!(
                limiter.check("user", "chat", InboundKind::Command),
                InboundDecision::Allow
            );
        }
    }

    #[test]
    fn the_twenty_first_message_in_a_minute_is_limited() {
        let limiter = InboundLimiter::new();
        for _ in 0..20 {
            let _ = limiter.check("user", "chat", InboundKind::Prompt);
        }
        match limiter.check("user", "chat", InboundKind::Prompt) {
            InboundDecision::Limited { retry_after } => {
                assert!(retry_after <= Duration::from_secs(60));
            }
            InboundDecision::Allow => panic!("the 21st message must be limited"),
        }
    }

    #[test]
    fn one_principal_cannot_spend_another_chat_allowance() {
        let limiter = InboundLimiter::new();
        for _ in 0..20 {
            let _ = limiter.check("noisy", "chat-a", InboundKind::Prompt);
        }
        // A different principal in a different chat is unaffected.
        assert_eq!(
            limiter.check("quiet", "chat-b", InboundKind::Prompt),
            InboundDecision::Allow
        );
        // A different principal in the same chat is unaffected by the
        // principal limit but still shares the chat budget.
        assert_eq!(
            limiter.check("quiet", "chat-a", InboundKind::Prompt),
            InboundDecision::Allow
        );
    }

    #[test]
    fn pairing_attempts_are_limited_per_chat() {
        let limiter = InboundLimiter::new();
        for _ in 0..5 {
            assert_eq!(
                limiter.check("guess", "chat", InboundKind::Pairing),
                InboundDecision::Allow
            );
        }
        assert!(matches!(
            limiter.check("guess", "chat", InboundKind::Pairing),
            InboundDecision::Limited { .. }
        ));
        // A plain command is still allowed: only the pairing guesses are spent.
        assert_eq!(
            limiter.check("guess", "chat", InboundKind::Command),
            InboundDecision::Allow
        );
    }

    #[test]
    fn rate_limited_spammer_does_not_exhaust_shared_chat_allowance_for_others() {
        let limiter = InboundLimiter::new();
        for _ in 0..20 {
            assert_eq!(
                limiter.check("noisy", "chat-a", InboundKind::Prompt),
                InboundDecision::Allow
            );
        }
        // 100 rejected messages from the rate-limited spammer must not consume
        // any of chat-a's remaining shared quota.
        for _ in 0..100 {
            assert!(matches!(
                limiter.check("noisy", "chat-a", InboundKind::Prompt),
                InboundDecision::Limited { .. }
            ));
        }
        // Another user in the same chat still gets their full 20-message slice
        // of the 40-message chat budget.
        for i in 0..20 {
            assert_eq!(
                limiter.check("quiet", "chat-a", InboundKind::Prompt),
                InboundDecision::Allow,
                "quiet user message #{i} must not be blocked by noisy's rejected messages"
            );
        }
    }

    #[test]
    fn rejected_pairing_attempts_do_not_exhaust_principal_or_chat_allowance() {
        let limiter = InboundLimiter::new();
        for _ in 0..5 {
            assert_eq!(
                limiter.check("guess", "chat-p", InboundKind::Pairing),
                InboundDecision::Allow
            );
        }
        // 50 rejected pairing attempts must not burn principal or chat tokens.
        for _ in 0..50 {
            assert!(matches!(
                limiter.check("guess", "chat-p", InboundKind::Pairing),
                InboundDecision::Limited { .. }
            ));
        }
        // The same principal still has 15 normal commands left in this minute.
        for i in 0..15 {
            assert_eq!(
                limiter.check("guess", "chat-p", InboundKind::Command),
                InboundDecision::Allow,
                "normal command #{i} should still fit in principal and chat budgets"
            );
        }
        // And another member of the same chat still has 20 commands left (5 + 15 + 20 = 40).
        for i in 0..20 {
            assert_eq!(
                limiter.check("member", "chat-p", InboundKind::Command),
                InboundDecision::Allow,
                "member command #{i} should still fit in chat budget"
            );
        }
    }

    #[test]
    fn expired_idle_windows_are_pruned_when_new_keys_arrive() {
        let limiter = InboundLimiter::new();
        let t0 = Instant::now();
        for i in 0..PRUNE_THRESHOLD {
            assert_eq!(
                limiter.check_at(
                    &format!("idle-user-{i}"),
                    &format!("idle-chat-{i}"),
                    InboundKind::Prompt,
                    t0,
                ),
                InboundDecision::Allow
            );
        }
        // One newer entry that has not yet expired when t0 + 61s arrives.
        let t_recent = t0 + Duration::from_secs(50);
        assert_eq!(
            limiter.check_at("active-user", "active-chat", InboundKind::Prompt, t_recent),
            InboundDecision::Allow
        );

        let t_after_expiry = t0 + Duration::from_secs(61);
        assert_eq!(
            limiter.check_at(
                "fresh-user",
                "fresh-chat",
                InboundKind::Prompt,
                t_after_expiry,
            ),
            InboundDecision::Allow
        );

        let buckets = limiter.buckets.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(
            buckets.chats.len(),
            2,
            "all expired idle chat windows must be pruned while keeping active and fresh chats"
        );
        assert!(buckets.chats.contains_key("active-chat"));
        assert!(buckets.chats.contains_key("fresh-chat"));
        assert_eq!(
            buckets.principals.len(),
            2,
            "all expired idle principal windows must be pruned while keeping active and fresh users"
        );
        assert!(buckets.principals.contains_key("active-user"));
        assert!(buckets.principals.contains_key("fresh-user"));
    }

    #[test]
    fn inbound_limiter_recovers_from_poisoned_mutex() {
        use std::sync::Arc;

        let limiter = Arc::new(InboundLimiter::new());
        let poisoned = Arc::clone(&limiter);
        let _ = std::thread::spawn(move || {
            let _guard = poisoned.buckets.lock().unwrap();
            panic!("poison inbound limiter mutex");
        })
        .join();

        assert!(limiter.buckets.lock().is_err());
        assert_eq!(
            limiter.check("user", "chat", InboundKind::Command),
            InboundDecision::Allow
        );
    }
}
