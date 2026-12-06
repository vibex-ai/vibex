//! Tool-verified First Look onboarding state machine.
//!
//! A new Bot's initial check-in (`First Look`) is driven strictly by real host
//! verification outcomes (engine availability, home directory readiness, repo
//! access checks) rather than trusting free-form model text.

use vibex_core::{BotId, FirstLookSnapshot, FirstLookStep, FirstLookStepStatus};

/// Verified outcome emitted by host-side onboarding checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedCheckOutcome {
    pub key: String,
    pub detail: Option<String>,
    pub succeeded: bool,
}

/// Stateful tracker for one Bot's First Look onboarding steps.
#[derive(Debug, Clone)]
pub struct FirstLookTracker {
    bot_id: BotId,
    steps: Vec<FirstLookStep>,
}

impl FirstLookTracker {
    pub fn new(bot_id: BotId, allowed_repo_count: usize) -> Self {
        let mut steps = vec![
            FirstLookStep {
                key: "home_ready".to_string(),
                label: "Prepare isolated Bot home & memory".to_string(),
                detail: None,
                status: FirstLookStepStatus::Pending,
            },
            FirstLookStep {
                key: "runtime_verified".to_string(),
                label: "Verify coding engine readiness".to_string(),
                detail: None,
                status: FirstLookStepStatus::Pending,
            },
        ];
        if allowed_repo_count > 0 {
            steps.push(FirstLookStep {
                key: "repos_scoped".to_string(),
                label: format!("Scope {allowed_repo_count} bound repository(s)"),
                detail: None,
                status: FirstLookStepStatus::Pending,
            });
        }
        Self { bot_id, steps }
    }

    pub fn mark_running(&mut self, key: &str) {
        if let Some(step) = self.steps.iter_mut().find(|s| s.key == key) {
            step.status = FirstLookStepStatus::Running;
        }
    }

    pub fn record_outcome(&mut self, outcome: VerifiedCheckOutcome) {
        if let Some(step) = self.steps.iter_mut().find(|s| s.key == outcome.key) {
            step.detail = outcome.detail;
            step.status = if outcome.succeeded {
                FirstLookStepStatus::Done
            } else {
                FirstLookStepStatus::Stopped
            };
        }
    }

    pub fn is_completed(&self) -> bool {
        !self.steps.is_empty()
            && self.steps.iter().all(|s| {
                matches!(
                    s.status,
                    FirstLookStepStatus::Done | FirstLookStepStatus::Stopped
                )
            })
    }

    pub fn snapshot(&self) -> FirstLookSnapshot {
        FirstLookSnapshot {
            bot_id: self.bot_id.clone(),
            completed: self.is_completed(),
            steps: self.steps.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_only_after_all_verified_checks_finish() {
        let mut tracker = FirstLookTracker::new(BotId::new(), 1);
        assert!(!tracker.is_completed());
        tracker.mark_running("home_ready");
        tracker.record_outcome(VerifiedCheckOutcome {
            key: "home_ready".to_string(),
            detail: Some("Created isolated home".to_string()),
            succeeded: true,
        });
        assert!(!tracker.is_completed());
        tracker.record_outcome(VerifiedCheckOutcome {
            key: "runtime_verified".to_string(),
            detail: Some("Engine reachable".to_string()),
            succeeded: true,
        });
        tracker.record_outcome(VerifiedCheckOutcome {
            key: "repos_scoped".to_string(),
            detail: Some("1 repository authorized".to_string()),
            succeeded: true,
        });
        assert!(tracker.is_completed());
        assert!(tracker.snapshot().completed);
    }
}
