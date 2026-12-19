//! Zero-token Rust precheck evaluator for scheduled Bot routines (`P2-T05`).
//!
//! Before waking an LLM session for a routine, the host computes a lightweight
//! fingerprint (Git HEAD, PR state, overdue open items). When the fingerprint
//! is unchanged since the previous run, the routine is skipped at zero token cost.

use std::path::Path;
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use vibex_core::{BotItem, BotItemStatus};

use crate::home_fs::sha256_hex;

/// Precheck strategy attached to a `BotRoutine`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BotPrecheckSpec {
    /// Run only when `git rev-parse HEAD` in any listed repository path changed.
    GitHeadChanged { repo_paths: Vec<String> },
    /// Run only when the externally supplied PR state fingerprint changed.
    PrStateChanged { current_state_fingerprint: String },
    /// Run only when open items exist past the given age threshold.
    OverdueItemsPresent { overdue_threshold_ms: i64 },
}

/// Outcome of running a zero-token precheck.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrecheckDecision {
    /// Nothing changed; skip LLM invocation completely (0 tokens).
    SkipZeroTokens { fingerprint: String, reason: String },
    /// Change or actionable condition detected; proceed with the routine.
    RunRequired { fingerprint: String, reason: String },
}

/// Evaluates a precheck against `previous_fingerprint`.
pub fn evaluate_precheck(
    spec: &BotPrecheckSpec,
    previous_fingerprint: Option<&str>,
    items: &[BotItem],
    now_ms: i64,
) -> PrecheckDecision {
    match spec {
        BotPrecheckSpec::GitHeadChanged { repo_paths } => {
            let mut heads = Vec::with_capacity(repo_paths.len());
            for path in repo_paths {
                let head = read_git_head(Path::new(path)).unwrap_or_else(|| "missing".to_string());
                heads.push(format!("{path}={head}"));
            }
            heads.sort();
            let fingerprint = sha256_hex(heads.join("\n").as_bytes());
            if previous_fingerprint == Some(fingerprint.as_str()) {
                PrecheckDecision::SkipZeroTokens {
                    fingerprint,
                    reason: "Git HEAD unchanged across watched repositories".to_string(),
                }
            } else {
                PrecheckDecision::RunRequired {
                    fingerprint,
                    reason: "Git HEAD changed in one or more watched repositories".to_string(),
                }
            }
        }
        BotPrecheckSpec::PrStateChanged {
            current_state_fingerprint,
        } => {
            let fingerprint = sha256_hex(current_state_fingerprint.trim().as_bytes());
            if previous_fingerprint == Some(fingerprint.as_str()) {
                PrecheckDecision::SkipZeroTokens {
                    fingerprint,
                    reason: "PR state fingerprint unchanged".to_string(),
                }
            } else {
                PrecheckDecision::RunRequired {
                    fingerprint,
                    reason: "PR state changed since last check".to_string(),
                }
            }
        }
        BotPrecheckSpec::OverdueItemsPresent {
            overdue_threshold_ms,
        } => {
            let threshold = (*overdue_threshold_ms).max(0);
            let mut overdue_ids: Vec<String> = items
                .iter()
                .filter(|item| {
                    item.status.is_open()
                        && item.status != BotItemStatus::Planned
                        && now_ms.saturating_sub(item.updated_at_ms) >= threshold
                })
                .map(|item| format!("{}:{}", item.id.as_str(), item.updated_at_ms))
                .collect();
            overdue_ids.sort();
            let fingerprint = sha256_hex(overdue_ids.join(",").as_bytes());
            if overdue_ids.is_empty() {
                PrecheckDecision::SkipZeroTokens {
                    fingerprint,
                    reason: "No overdue open items".to_string(),
                }
            } else if previous_fingerprint == Some(fingerprint.as_str()) {
                PrecheckDecision::SkipZeroTokens {
                    fingerprint,
                    reason: "Overdue item set unchanged since last check".to_string(),
                }
            } else {
                PrecheckDecision::RunRequired {
                    fingerprint,
                    reason: format!("{} overdue item(s) detected", overdue_ids.len()),
                }
            }
        }
    }
}

fn read_git_head(repo_path: &Path) -> Option<String> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repo_path)
        .args(["rev-parse", "HEAD"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    vibex_core::process_environment::apply_windows_no_window(&mut command);
    let child =
        vibex_core::process_environment::spawn_std_command_with_parent_death_signal(command)
            .ok()?;
    let output = child.wait_with_output().ok()?;
    if !output.status.success() {
        return None;
    }
    let sha = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if sha.is_empty() { None } else { Some(sha) }
}

#[cfg(test)]
mod tests {
    use vibex_core::{BotId, BotItemId};

    use super::*;

    #[test]
    fn pr_state_precheck_skips_with_zero_tokens_when_fingerprint_unchanged() {
        let spec = BotPrecheckSpec::PrStateChanged {
            current_state_fingerprint: "pr#42:sha=abc:ci=green".to_string(),
        };
        let first = evaluate_precheck(&spec, None, &[], 1_750_000_000_000);
        let fp = match first {
            PrecheckDecision::RunRequired { fingerprint, .. } => fingerprint,
            other => panic!("expected RunRequired, got {other:?}"),
        };

        let second = evaluate_precheck(&spec, Some(&fp), &[], 1_750_000_060_000);
        assert!(matches!(second, PrecheckDecision::SkipZeroTokens { .. }));
    }

    #[test]
    fn overdue_items_precheck_skips_when_empty_and_runs_when_overdue() {
        let now = 1_750_000_000_000_i64;
        let spec = BotPrecheckSpec::OverdueItemsPresent {
            overdue_threshold_ms: 3600 * 1000,
        };
        let empty = evaluate_precheck(&spec, None, &[], now);
        assert!(matches!(empty, PrecheckDecision::SkipZeroTokens { .. }));

        let overdue = BotItem {
            id: BotItemId::new(),
            bot_id: BotId::new(),
            number: 1,
            title: "Stuck PR".to_string(),
            summary: None,
            status: BotItemStatus::Waiting,
            origin_session_id: None,
            linked_delegation_ids: Vec::new(),
            linked_pr_refs: Vec::new(),
            linked_issue_refs: Vec::new(),
            question: None,
            snoozed_until_ms: None,
            dismissed_at_ms: None,
            created_at_ms: now - 4 * 3600 * 1000,
            updated_at_ms: now - 2 * 3600 * 1000,
        };
        let detected = evaluate_precheck(&spec, None, &[overdue], now);
        assert!(matches!(detected, PrecheckDecision::RunRequired { .. }));
    }

    #[test]
    fn read_git_head_applies_windows_no_window_and_linux_pdeathsig() {
        let source = include_str!("precheck.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("precheck.rs test module boundary");
        assert!(production.contains("apply_windows_no_window"));
        assert!(production.contains("spawn_std_command_with_parent_death_signal"));
        assert!(!production.contains(".output()"));
    }
}
