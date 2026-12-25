//! Deduplicated threshold-crossing tracker for Agent subscription quotas.
//!
//! Emits at most one notice per `(agent_id, account_key, window_id)` when usage
//! first crosses 90%, reaches 100% (exhausted), or recovers after a window
//! reset. This keeps background Tier-1/Tier-2 quota refreshes informative
//! without spamming repeated alerts on every polling tick.

use std::collections::HashMap;
use std::sync::Mutex;

use vibex_core::{
    AgentQuotaLimitNotice, AgentQuotaLimitNoticeKind, AgentQuotaStatus, AgentSubscriptionQuota,
    unix_timestamp_ms,
};

const WARNING_THRESHOLD_PERCENT: f64 = 90.0;
const EXHAUSTED_THRESHOLD_PERCENT: f64 = 100.0;
const RECOVERY_CLEAR_THRESHOLD_PERCENT: f64 = 75.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowAlertStage {
    Normal,
    Warned90,
    Exhausted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TrackedWindowState {
    stage: WindowAlertStage,
    last_resets_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct WindowNoticeKey {
    agent_id: String,
    account_key: String,
    window_id: String,
}

/// Stateful, thread-safe tracker that inspects quota snapshots and yields
/// deduplicated threshold notices.
#[derive(Default)]
pub struct AgentLimitNoticeTracker {
    windows: Mutex<HashMap<WindowNoticeKey, TrackedWindowState>>,
}

impl AgentLimitNoticeTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Evaluates `quota` against previously observed states and returns any
    /// newly triggered deduplicated threshold notices.
    pub fn observe(&self, quota: &AgentSubscriptionQuota) -> Vec<AgentQuotaLimitNotice> {
        self.observe_at(quota, unix_timestamp_ms())
    }

    pub fn observe_at(
        &self,
        quota: &AgentSubscriptionQuota,
        observed_at_ms: i64,
    ) -> Vec<AgentQuotaLimitNotice> {
        if quota.status != AgentQuotaStatus::Available {
            return Vec::new();
        }
        let mut state_map = self
            .windows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let account_key = quota
            .account_label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("default")
            .to_ascii_lowercase();

        let mut emitted = Vec::new();
        for window in &quota.windows {
            if window.unlimited {
                continue;
            }
            let Some(used_percent) = window.effective_used_percent() else {
                continue;
            };
            let rounded_used = used_percent.round().clamp(0.0, 100.0) as u8;
            let key = WindowNoticeKey {
                agent_id: quota.agent_id.as_str().to_string(),
                account_key: account_key.clone(),
                window_id: window.id.clone(),
            };

            let prev = state_map.get(&key).cloned().unwrap_or(TrackedWindowState {
                stage: WindowAlertStage::Normal,
                last_resets_at_ms: window.resets_at_ms,
            });

            let reset_advanced = match (prev.last_resets_at_ms, window.resets_at_ms) {
                (Some(prev_reset), Some(next_reset)) => next_reset > prev_reset,
                _ => false,
            };

            let next_stage = if used_percent >= EXHAUSTED_THRESHOLD_PERCENT {
                WindowAlertStage::Exhausted
            } else if used_percent >= WARNING_THRESHOLD_PERCENT {
                WindowAlertStage::Warned90
            } else if reset_advanced || used_percent < RECOVERY_CLEAR_THRESHOLD_PERCENT {
                WindowAlertStage::Normal
            } else {
                // Hysteresis band between 75% and 90% avoids noisy flapping.
                prev.stage
            };

            let notice_kind = match (prev.stage, next_stage) {
                (WindowAlertStage::Normal, WindowAlertStage::Warned90) => {
                    Some(AgentQuotaLimitNoticeKind::Warning90)
                }
                (
                    WindowAlertStage::Normal | WindowAlertStage::Warned90,
                    WindowAlertStage::Exhausted,
                ) => Some(AgentQuotaLimitNoticeKind::Exhausted),
                (
                    WindowAlertStage::Warned90 | WindowAlertStage::Exhausted,
                    WindowAlertStage::Normal,
                ) => Some(AgentQuotaLimitNoticeKind::Recovered),
                _ => None,
            };

            state_map.insert(
                key,
                TrackedWindowState {
                    stage: next_stage,
                    last_resets_at_ms: window.resets_at_ms.or(prev.last_resets_at_ms),
                },
            );

            if let Some(kind) = notice_kind {
                emitted.push(AgentQuotaLimitNotice {
                    agent_id: quota.agent_id.clone(),
                    agent_label: quota.agent_label.clone(),
                    account_label: quota.account_label.clone(),
                    window_id: window.id.clone(),
                    window_label: window.label.clone(),
                    kind,
                    used_percent: rounded_used,
                    resets_at_ms: window.resets_at_ms,
                    observed_at_ms,
                });
            }
        }
        emitted
    }
}

#[cfg(test)]
mod tests {
    use vibex_core::{AgentId, AgentQuotaWindow, AgentQuotaWindowKind};

    use super::*;

    fn quota_with_usage(
        agent: &str,
        account: Option<&str>,
        used_percent: f64,
        resets_at_ms: Option<i64>,
    ) -> AgentSubscriptionQuota {
        let mut window = AgentQuotaWindow::from_used_percent(
            "five_hour",
            "5h window",
            AgentQuotaWindowKind::RollingWindow,
            used_percent,
        );
        window.resets_at_ms = resets_at_ms;
        AgentSubscriptionQuota {
            agent_id: AgentId::parse(agent).unwrap(),
            agent_label: agent.to_string(),
            status: AgentQuotaStatus::Available,
            source: "cli".to_string(),
            account_label: account.map(ToString::to_string),
            plan_label: Some("Max".to_string()),
            auth_mode: Some("OAuth".to_string()),
            windows: vec![window],
            balances: Vec::new(),
            details: Vec::new(),
            note: None,
            fetched_at_ms: 1_000,
        }
    }

    #[test]
    fn emits_deduplicated_warning_exhausted_and_recovered_transitions() {
        let tracker = AgentLimitNoticeTracker::new();

        // Below 90% -> no notice.
        assert!(
            tracker
                .observe_at(
                    &quota_with_usage("claude", Some("a@example.com"), 88.0, Some(10_000)),
                    1_000
                )
                .is_empty()
        );

        // First crossing of 90% -> Warning90 once.
        let first_warn = tracker.observe_at(
            &quota_with_usage("claude", Some("a@example.com"), 91.2, Some(10_000)),
            2_000,
        );
        assert_eq!(first_warn.len(), 1);
        assert_eq!(first_warn[0].kind, AgentQuotaLimitNoticeKind::Warning90);
        assert_eq!(first_warn[0].used_percent, 91);

        // Repeated poll in 90-99% -> deduplicated.
        assert!(
            tracker
                .observe_at(
                    &quota_with_usage("claude", Some("a@example.com"), 95.0, Some(10_000)),
                    3_000
                )
                .is_empty()
        );

        // Hysteresis band (82% without reset) stays quiet.
        assert!(
            tracker
                .observe_at(
                    &quota_with_usage("claude", Some("a@example.com"), 82.0, Some(10_000)),
                    3_500
                )
                .is_empty()
        );

        // Reaching 100% -> Exhausted once.
        let exhausted = tracker.observe_at(
            &quota_with_usage("claude", Some("a@example.com"), 100.0, Some(10_000)),
            4_000,
        );
        assert_eq!(exhausted.len(), 1);
        assert_eq!(exhausted[0].kind, AgentQuotaLimitNoticeKind::Exhausted);

        // Still 100% -> deduplicated.
        assert!(
            tracker
                .observe_at(
                    &quota_with_usage("claude", Some("a@example.com"), 100.0, Some(10_000)),
                    5_000
                )
                .is_empty()
        );

        // Window reset -> Recovered once.
        let recovered = tracker.observe_at(
            &quota_with_usage("claude", Some("a@example.com"), 4.0, Some(28_000)),
            6_000,
        );
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].kind, AgentQuotaLimitNoticeKind::Recovered);
        assert_eq!(recovered[0].used_percent, 4);

        // Separate account on same Agent tracks independently.
        let other_account = tracker.observe_at(
            &quota_with_usage("claude", Some("b@example.com"), 92.0, Some(10_000)),
            7_000,
        );
        assert_eq!(other_account.len(), 1);
        assert_eq!(other_account[0].kind, AgentQuotaLimitNoticeKind::Warning90);
    }

    #[test]
    fn tracker_recovers_poisoned_windows_mutex() {
        let tracker = std::sync::Arc::new(AgentLimitNoticeTracker::new());
        let poison = std::sync::Arc::clone(&tracker);
        let _ = std::thread::spawn(move || {
            let _guard = poison.windows.lock().unwrap();
            panic!("poison agent limit notices mutex");
        })
        .join();
        assert!(tracker.windows.is_poisoned());

        let notices = tracker.observe_at(
            &quota_with_usage("claude", Some("c@example.com"), 93.0, Some(10_000)),
            8_000,
        );
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].kind, AgentQuotaLimitNoticeKind::Warning90);
    }
}
