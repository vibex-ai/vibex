//! 14-day `Readd Guard` preventing old conversations from silently reviving
//! previously forgotten or archived memory lines (`P2-T07`).

use std::collections::HashSet;

use vibex_core::BotMemoryJournalEntry;

/// Lookback horizon for archived/forgotten memory lines (14 days).
pub const READD_GUARD_WINDOW_MS: i64 = 14 * 24 * 60 * 60 * 1000;

/// Minimum Jaccard similarity against a recently forgotten/archived line to
/// suspect a ghost re-addition.
pub const READD_GUARD_SIMILARITY_THRESHOLD: f32 = 0.80;

/// Minimum lexical coverage from the current user's utterance required to
/// permit intentionally re-adding a previously removed fact.
pub const READD_GUARD_USER_COVERAGE_THRESHOLD: f32 = 0.50;

/// Result of evaluating a candidate memory addition against the 14-day guard.
#[derive(Debug, Clone, PartialEq)]
pub enum ReaddGuardDecision {
    /// Safe to write into active `MEMORY.md`.
    AllowActive,
    /// Intercepted as a ghost revival from stale conversation context; divert
    /// to `memory/archive.md` instead of reviving into active memory.
    DivertToArchive {
        matched_line: String,
        similarity: f32,
        user_turn_coverage: f32,
    },
}

/// Evaluates whether `candidate_fact` should be allowed into active `MEMORY.md`
/// or diverted to `memory/archive.md`.
///
/// A candidate is intercepted when BOTH hold:
/// 1. Its token similarity with any line archived or forgotten within the past
///    14 days is `>= 0.80`; AND
/// 2. Fewer than `50%` of its informative tokens appear in `current_user_turn`
///    (meaning the user did not freshly ask to remember it right now).
pub fn evaluate_readd_guard(
    candidate_fact: &str,
    current_user_turn: Option<&str>,
    journal: &[BotMemoryJournalEntry],
    now_ms: i64,
) -> ReaddGuardDecision {
    let candidate_tokens = tokenize(candidate_fact);
    if candidate_tokens.is_empty() {
        return ReaddGuardDecision::AllowActive;
    }

    let cutoff_ms = now_ms.saturating_sub(READD_GUARD_WINDOW_MS);
    let mut recent_removed: Vec<String> = Vec::new();
    for entry in journal {
        if entry.undone || entry.timestamp_ms < cutoff_ms {
            continue;
        }
        if !entry.archived_lines.is_empty() {
            recent_removed.extend(entry.archived_lines.iter().cloned());
        }
        if entry.action == "forget" {
            // Collect lines present in previous_content that were removed in new_content.
            let kept: HashSet<&str> = entry.new_content.lines().map(str::trim).collect();
            for line in entry.previous_content.lines() {
                let trimmed = line.trim();
                if !trimmed.is_empty() && !trimmed.starts_with('#') && !kept.contains(trimmed) {
                    recent_removed.push(trimmed.to_string());
                }
            }
        }
    }

    if recent_removed.is_empty() {
        return ReaddGuardDecision::AllowActive;
    }

    let user_tokens = current_user_turn.map(tokenize).unwrap_or_default();
    let user_coverage = token_coverage(&candidate_tokens, &user_tokens);

    let mut best_match: Option<(String, f32)> = None;
    for historical in &recent_removed {
        let hist_tokens = tokenize(historical);
        let sim = jaccard_similarity(&candidate_tokens, &hist_tokens);
        if sim >= READD_GUARD_SIMILARITY_THRESHOLD
            && best_match
                .as_ref()
                .is_none_or(|(_, best_sim)| sim > *best_sim)
        {
            best_match = Some((historical.clone(), sim));
        }
    }

    if let Some((matched_line, similarity)) = best_match
        && user_coverage < READD_GUARD_USER_COVERAGE_THRESHOLD
    {
        return ReaddGuardDecision::DivertToArchive {
            matched_line,
            similarity,
            user_turn_coverage: user_coverage,
        };
    }

    ReaddGuardDecision::AllowActive
}

pub fn tokenize(text: &str) -> HashSet<String> {
    let cleaned = text.trim().trim_start_matches('-').trim();
    cleaned
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .map(|tok| tok.trim_matches('-').to_lowercase())
        .filter(|tok| tok.len() >= 2)
        .collect()
}

pub fn jaccard_similarity(a: &HashSet<String>, b: &HashSet<String>) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let intersection = a.intersection(b).count() as f32;
    let union = a.union(b).count() as f32;
    if union == 0.0 {
        0.0
    } else {
        intersection / union
    }
}

pub fn token_coverage(candidate: &HashSet<String>, user_turn: &HashSet<String>) -> f32 {
    if candidate.is_empty() {
        return 1.0;
    }
    if user_turn.is_empty() {
        return 0.0;
    }
    let covered = candidate.intersection(user_turn).count() as f32;
    covered / (candidate.len() as f32)
}

#[cfg(test)]
mod tests {
    use vibex_core::{BotId, BotMemoryScope};

    use super::*;

    fn sample_archive_entry(timestamp_ms: i64, line: &str) -> BotMemoryJournalEntry {
        BotMemoryJournalEntry {
            id: "mem_1".to_string(),
            bot_id: BotId::new(),
            timestamp_ms,
            action: "save".to_string(),
            scope: BotMemoryScope::Global,
            target_file: "MEMORY.md".to_string(),
            summary: "archived old fact".to_string(),
            previous_content: String::new(),
            new_content: String::new(),
            archived_lines: vec![line.to_string()],
            undone: false,
        }
    }

    #[test]
    fn intercepts_stale_revival_when_user_did_not_mention_it() {
        let now = 1_750_000_000_000_i64;
        let journal = vec![sample_archive_entry(
            now - 3 * 24 * 3600 * 1000,
            "- Deploy staging cluster using legacy terraform module v2",
        )];

        let decision = evaluate_readd_guard(
            "Deploy staging cluster using legacy terraform module v2",
            Some("Please check why cargo clippy failed on desktop"),
            &journal,
            now,
        );
        assert!(matches!(
            decision,
            ReaddGuardDecision::DivertToArchive { .. }
        ));
    }

    #[test]
    fn allows_readd_when_user_explicitly_reconfirms_fact_in_current_turn() {
        let now = 1_750_000_000_000_i64;
        let journal = vec![sample_archive_entry(
            now - 3 * 24 * 3600 * 1000,
            "- Deploy staging cluster using legacy terraform module v2",
        )];

        let decision = evaluate_readd_guard(
            "Deploy staging cluster using legacy terraform module v2",
            Some(
                "Actually remember again: deploy staging cluster using legacy terraform module v2",
            ),
            &journal,
            now,
        );
        assert_eq!(decision, ReaddGuardDecision::AllowActive);
    }

    #[test]
    fn ignores_entries_older_than_14_days() {
        let now = 1_750_000_000_000_i64;
        let journal = vec![sample_archive_entry(
            now - 20 * 24 * 3600 * 1000,
            "- Deploy staging cluster using legacy terraform module v2",
        )];
        let decision = evaluate_readd_guard(
            "Deploy staging cluster using legacy terraform module v2",
            Some("unrelated prompt"),
            &journal,
            now,
        );
        assert_eq!(decision, ReaddGuardDecision::AllowActive);
    }
}
