//! Proactive read-only `Look around` history injection, `Up next` negative
//! feedback suppression, orphan worktree discovery, and failure circuit breaker (`P2-T08`).

use std::collections::HashSet;

use vibex_core::{BotLookAroundConfig, BotSuggestionStatus, BotUpNextSuggestion};

/// Consecutive failed `Look around` runs before the host automatically
/// disables proactive scanning and leaves a quiet notice.
pub const LOOK_AROUND_MAX_CONSECUTIVE_FAILURES: u32 = 3;

/// Summary of an orphan worktree discovered during `Look around` that has no
/// active Bot owner yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrphanWorktreeCandidate {
    pub workspace_id: String,
    pub project_name: String,
    pub branch: String,
    pub dirty_files: usize,
}

/// Renders the three-part negative-feedback history section injected into a
/// `Look around` prompt (`Still listed`, `Started recently`, `Dismissed`) plus
/// optional orphan worktree candidates so the Bot never repeats dismissed ideas.
pub fn build_look_around_history_section(
    suggestions: &[BotUpNextSuggestion],
    orphan_worktrees: &[OrphanWorktreeCandidate],
) -> String {
    let mut still_listed = Vec::new();
    let mut started_recently = Vec::new();
    let mut dismissed = Vec::new();

    for suggestion in suggestions {
        match suggestion.status {
            BotSuggestionStatus::Listed => still_listed.push(suggestion),
            BotSuggestionStatus::Started => started_recently.push(suggestion),
            BotSuggestionStatus::Dismissed => dismissed.push(suggestion),
        }
    }

    let mut out = String::new();
    out.push_str("## Look-Around Feedback History\n");
    out.push_str(
        "You are running in strict host-enforced read-only mode. Propose only genuinely new, \
         high-signal engineering follow-ups. NEVER re-propose anything under `Dismissed` or \
         duplicate anything under `Still listed` or `Started recently`.\n\n",
    );

    out.push_str("### Still listed\n");
    if still_listed.is_empty() {
        out.push_str("- (none)\n");
    } else {
        for s in still_listed {
            out.push_str(&format!("- {} — {}\n", s.title, s.detail));
        }
    }

    out.push_str("\n### Started recently\n");
    if started_recently.is_empty() {
        out.push_str("- (none)\n");
    } else {
        for s in started_recently {
            out.push_str(&format!("- {}\n", s.title));
        }
    }

    out.push_str("\n### Dismissed (DO NOT SUGGEST AGAIN)\n");
    if dismissed.is_empty() {
        out.push_str("- (none)\n");
    } else {
        for s in dismissed {
            out.push_str(&format!("- {}\n", s.title));
        }
    }

    if !orphan_worktrees.is_empty() {
        out.push_str("\n### Unclaimed Orphan Worktrees\n");
        for orphan in orphan_worktrees {
            out.push_str(&format!(
                "- [{}] branch `{}` ({} dirty file(s), workspace_id={}) — may offer to claim\n",
                orphan.project_name, orphan.branch, orphan.dirty_files, orphan.workspace_id
            ));
        }
    }

    out
}

/// Filters newly proposed `Look around` suggestions against existing history,
/// strictly suppressing anything matching a previously `Dismissed`, `Listed`,
/// or `Started` title (case- and punctuation-normalized).
pub fn filter_new_look_around_suggestions(
    existing: &[BotUpNextSuggestion],
    candidates: Vec<BotUpNextSuggestion>,
) -> Vec<BotUpNextSuggestion> {
    let blocked_keys: HashSet<String> = existing
        .iter()
        .map(|s| normalize_suggestion_key(&s.title))
        .collect();

    let mut seen_new = HashSet::new();
    let mut accepted = Vec::new();
    for candidate in candidates {
        let key = normalize_suggestion_key(&candidate.title);
        if key.is_empty() || blocked_keys.contains(&key) || !seen_new.insert(key) {
            continue;
        }
        accepted.push(candidate);
    }
    accepted
}

/// Outcome of recording a `Look around` execution failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookAroundFailureOutcome {
    pub auto_disabled: bool,
    pub quiet_notice: Option<String>,
}

/// Increments consecutive failures on `BotLookAroundConfig`; when reaching
/// `LOOK_AROUND_MAX_CONSECUTIVE_FAILURES`, automatically disables `look_around`
/// and returns a quiet notice for the Bot status panel.
pub fn record_look_around_failure(
    config: &mut BotLookAroundConfig,
    error_summary: &str,
) -> LookAroundFailureOutcome {
    config.consecutive_failures = config.consecutive_failures.saturating_add(1);
    if config.enabled && config.consecutive_failures >= LOOK_AROUND_MAX_CONSECUTIVE_FAILURES {
        config.enabled = false;
        LookAroundFailureOutcome {
            auto_disabled: true,
            quiet_notice: Some(format!(
                "Look around paused after {} consecutive failures (last: {}). Re-enable in Automation when ready.",
                config.consecutive_failures,
                error_summary.trim()
            )),
        }
    } else {
        LookAroundFailureOutcome {
            auto_disabled: false,
            quiet_notice: None,
        }
    }
}

/// Resets failure counter after a clean `Look around` run.
pub fn record_look_around_success(config: &mut BotLookAroundConfig) {
    config.consecutive_failures = 0;
}

fn normalize_suggestion_key(title: &str) -> String {
    title
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use vibex_core::BotId;

    use super::*;

    fn mk_suggestion(
        bot_id: &BotId,
        title: &str,
        status: BotSuggestionStatus,
    ) -> BotUpNextSuggestion {
        BotUpNextSuggestion {
            id: format!("sug_{title}"),
            bot_id: bot_id.clone(),
            title: title.to_string(),
            detail: "Detail".to_string(),
            project_id: None,
            orphan_workspace_id: None,
            status,
            created_at_ms: 1_750_000_000_000,
            updated_at_ms: 1_750_000_000_000,
        }
    }

    #[test]
    fn negative_feedback_suppresses_dismissed_and_duplicate_suggestions() {
        let bot_id = BotId::new();
        let history = vec![
            mk_suggestion(
                &bot_id,
                "Upgrade tokio to 1.44",
                BotSuggestionStatus::Dismissed,
            ),
            mk_suggestion(&bot_id, "Fix flaky relay test", BotSuggestionStatus::Listed),
            mk_suggestion(&bot_id, "Audit cargo deny", BotSuggestionStatus::Started),
        ];

        let prompt_section = build_look_around_history_section(&history, &[]);
        assert!(prompt_section.contains("### Dismissed (DO NOT SUGGEST AGAIN)"));
        assert!(prompt_section.contains("Upgrade tokio to 1.44"));

        let incoming = vec![
            mk_suggestion(
                &bot_id,
                "upgrade tokio to 1.44!",
                BotSuggestionStatus::Listed,
            ),
            mk_suggestion(&bot_id, "Fix flaky relay test", BotSuggestionStatus::Listed),
            mk_suggestion(
                &bot_id,
                "Claim orphan branch fix/timeout",
                BotSuggestionStatus::Listed,
            ),
        ];
        let kept = filter_new_look_around_suggestions(&history, incoming);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].title, "Claim orphan branch fix/timeout");
    }

    #[test]
    fn consecutive_failures_auto_disable_look_around_with_quiet_notice() {
        let mut cfg = BotLookAroundConfig {
            enabled: true,
            ..BotLookAroundConfig::default()
        };
        assert!(!record_look_around_failure(&mut cfg, "gh rate limited").auto_disabled);
        assert!(!record_look_around_failure(&mut cfg, "gh rate limited").auto_disabled);
        let third = record_look_around_failure(&mut cfg, "gh rate limited");
        assert!(third.auto_disabled);
        assert!(!cfg.enabled);
        assert!(third.quiet_notice.is_some());
    }
}
