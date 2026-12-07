//! Opt-in cross-session `DREAM` memory distillation (`P3-T02`).
//!
//! Scans 2..=20 recent direct human conversations for a Bot (strictly excluding
//! routines, webhooks, worker reports, and `InfoOnly` external inputs), extracts
//! recurring engineering preferences with `confidence >= 0.7`, preserves
//! verbatim evidence excerpts, and redacts sensitive tokens before returning
//! reviewable candidates.

use std::collections::{BTreeMap, HashSet};

use vibex_core::{BotDreamCandidate, BotDreamReport, BotId, BotInputAuthority, VibexSessionId};

use crate::home_fs::sha256_hex;
use crate::redaction::redact_secrets;

/// Minimum distinct human sessions required before DREAM proposes any fact.
pub const DREAM_MIN_SESSIONS: usize = 2;

/// Maximum recent human sessions scanned in a single DREAM pass.
pub const DREAM_MAX_SESSIONS: usize = 20;

/// Minimum confidence threshold for emitting a DREAM candidate.
pub const DREAM_MIN_CONFIDENCE: f32 = 0.70;

/// One conversation turn considered as input to DREAM distillation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DreamSourceTurn {
    pub session_id: VibexSessionId,
    pub authority: BotInputAuthority,
    pub is_human_author: bool,
    pub text: String,
    pub timestamp_ms: i64,
}

/// All turns belonging to a single candidate Bot session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DreamSessionSample {
    pub session_id: VibexSessionId,
    pub is_routine_or_webhook: bool,
    pub turns: Vec<DreamSourceTurn>,
}

/// Filters sessions strictly to direct human `Owner` conversations bounded to
/// `max_sessions` (clamped to `DREAM_MAX_SESSIONS`).
pub fn filter_human_dream_sessions<'a>(
    sessions: &'a [DreamSessionSample],
    max_sessions: usize,
) -> (Vec<(&'a VibexSessionId, Vec<&'a DreamSourceTurn>)>, usize) {
    let limit = max_sessions.clamp(DREAM_MIN_SESSIONS, DREAM_MAX_SESSIONS);
    let mut kept = Vec::new();
    let mut excluded_non_human = 0usize;

    for session in sessions {
        if session.is_routine_or_webhook {
            excluded_non_human += 1;
            continue;
        }
        let human_turns: Vec<&DreamSourceTurn> = session
            .turns
            .iter()
            .filter(|turn| {
                turn.is_human_author
                    && turn.authority == BotInputAuthority::Owner
                    && !looks_like_synthetic_envelope(&turn.text)
            })
            .collect();
        if human_turns.is_empty() {
            excluded_non_human += 1;
            continue;
        }
        if kept.len() < limit {
            kept.push((&session.session_id, human_turns));
        }
    }

    (kept, excluded_non_human)
}

/// Runs deterministic cross-session `DREAM` preference distillation over recent
/// Bot sessions.
pub fn distill_dream_candidates(
    bot_id: &BotId,
    sessions: &[DreamSessionSample],
    existing_memory_markdown: &str,
    min_confidence: f32,
    max_sessions: usize,
    now_ms: i64,
) -> BotDreamReport {
    let threshold = min_confidence.clamp(DREAM_MIN_CONFIDENCE, 0.99);
    let (human_sessions, excluded_non_human_count) =
        filter_human_dream_sessions(sessions, max_sessions);
    let scanned_session_count = human_sessions.len();

    if scanned_session_count < DREAM_MIN_SESSIONS {
        return BotDreamReport {
            bot_id: bot_id.clone(),
            scanned_session_count,
            excluded_non_human_count,
            candidates: Vec::new(),
            applied_count: 0,
            generated_at_ms: now_ms,
        };
    }

    let existing_lower = existing_memory_markdown.to_ascii_lowercase();
    let mut buckets: BTreeMap<String, CandidateBucket> = BTreeMap::new();

    for (session_id, turns) in &human_sessions {
        for turn in turns {
            for sentence in split_candidate_sentences(&turn.text) {
                let Some(extracted) = extract_preference_fact(sentence) else {
                    continue;
                };
                let redacted_fact = redact_secrets(&extracted.fact).sanitized;
                let redacted_excerpt = redact_secrets(sentence.trim()).sanitized;
                if redacted_fact.len() < 10 {
                    continue;
                }
                let canonical = canonicalize_fact(&redacted_fact);
                if canonical.is_empty() || existing_lower.contains(&canonical) {
                    continue;
                }

                let entry = buckets.entry(canonical).or_insert_with(|| CandidateBucket {
                    fact: redacted_fact,
                    topic: extracted.topic,
                    evidence_excerpt: truncate_chars(&redacted_excerpt, 200),
                    source_sessions: HashSet::new(),
                    source_session_order: Vec::new(),
                    explicit_markers: 0,
                });
                if entry.source_sessions.insert((*session_id).clone()) {
                    entry.source_session_order.push((*session_id).clone());
                }
                if extracted.is_strong_directive {
                    entry.explicit_markers += 1;
                }
            }
        }
    }

    let mut candidates = Vec::new();
    for (canonical, bucket) in buckets {
        let session_support = bucket.source_sessions.len();
        if session_support < DREAM_MIN_SESSIONS {
            continue;
        }
        // Confidence starts at 0.72 for 2 distinct human sessions and scales up
        // with additional session support and explicit directive markers.
        let support_bonus = ((session_support.saturating_sub(2)) as f32 * 0.08).min(0.20);
        let directive_bonus = if bucket.explicit_markers >= 2 {
            0.06
        } else if bucket.explicit_markers == 1 {
            0.03
        } else {
            0.0
        };
        let confidence = (0.72 + support_bonus + directive_bonus).min(0.98);
        if confidence < threshold {
            continue;
        }
        let id = format!(
            "dream-{}",
            &sha256_hex(format!("{}:{canonical}", bot_id.as_str()).as_bytes())[..12]
        );
        candidates.push(BotDreamCandidate {
            id,
            fact: bucket.fact,
            topic: bucket.topic,
            confidence,
            evidence_excerpt: bucket.evidence_excerpt,
            source_session_ids: bucket.source_session_order,
            replaces_hint: None,
        });
    }

    candidates.sort_by(|a, b| {
        b.confidence
            .total_cmp(&a.confidence)
            .then_with(|| a.fact.cmp(&b.fact))
    });

    BotDreamReport {
        bot_id: bot_id.clone(),
        scanned_session_count,
        excluded_non_human_count,
        candidates,
        applied_count: 0,
        generated_at_ms: now_ms,
    }
}

struct CandidateBucket {
    fact: String,
    topic: Option<String>,
    evidence_excerpt: String,
    source_sessions: HashSet<VibexSessionId>,
    source_session_order: Vec<VibexSessionId>,
    explicit_markers: usize,
}

struct ExtractedFact {
    fact: String,
    topic: Option<String>,
    is_strong_directive: bool,
}

fn looks_like_synthetic_envelope(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.starts_with("<vibex_provenance")
        || trimmed.starts_with("[Routine:")
        || trimmed.starts_with("[Webhook:")
        || trimmed.starts_with("[Worker report:")
}

fn split_candidate_sentences(text: &str) -> Vec<&str> {
    text.split(['\n', '.', '!', '?', '。', '！', '？', ';', '；'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

fn extract_preference_fact(sentence: &str) -> Option<ExtractedFact> {
    let trimmed = sentence.trim().trim_start_matches(['-', '*', ' ']);
    if trimmed.is_empty() || trimmed.len() > 240 {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let strong_en = [
        "always ",
        "never ",
        "prefer ",
        "avoid ",
        "please always ",
        "please never ",
        "remember to ",
        "make sure to ",
        "use ",
    ];
    let strong_zh = [
        "必须",
        "不要",
        "禁止",
        "优先",
        "始终",
        "总是",
        "请保持",
        "一律",
    ];

    let is_strong_en = strong_en.iter().any(|prefix| lower.starts_with(prefix));
    let is_strong_zh = strong_zh.iter().any(|marker| trimmed.contains(marker));
    if !is_strong_en && !is_strong_zh {
        return None;
    }

    let cleaned = trimmed
        .trim_start_matches("please ")
        .trim_start_matches("Please ")
        .trim_start_matches("remember to ")
        .trim_start_matches("Remember to ")
        .trim()
        .to_string();

    let topic = infer_topic(&lower);
    Some(ExtractedFact {
        fact: cleaned,
        topic,
        is_strong_directive: is_strong_en || is_strong_zh,
    })
}

fn infer_topic(lower: &str) -> Option<String> {
    if lower.contains("test") || lower.contains("cargo") || lower.contains("测试") {
        Some("testing".to_string())
    } else if lower.contains("commit") || lower.contains("git") || lower.contains("pr") {
        Some("git".to_string())
    } else if lower.contains("rust") || lower.contains("clippy") || lower.contains("fmt") {
        Some("rust".to_string())
    } else {
        None
    }
}

fn canonicalize_fact(fact: &str) -> String {
    fact.to_ascii_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut out: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        out.push_str("...");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn human_turn(session_id: &VibexSessionId, text: &str) -> DreamSourceTurn {
        DreamSourceTurn {
            session_id: session_id.clone(),
            authority: BotInputAuthority::Owner,
            is_human_author: true,
            text: text.to_string(),
            timestamp_ms: 1000,
        }
    }

    #[test]
    fn dream_excludes_routines_webhooks_and_info_only_and_distills_cross_session_facts() {
        let bot_id = BotId::new();
        let s1 = VibexSessionId::new();
        let s2 = VibexSessionId::new();
        let s3_routine = VibexSessionId::new();
        let s4_info = VibexSessionId::new();

        let samples = vec![
            DreamSessionSample {
                session_id: s1.clone(),
                is_routine_or_webhook: false,
                turns: vec![human_turn(
                    &s1,
                    "Always run cargo test with CARGO_BUILD_JOBS=2 before commit.",
                )],
            },
            DreamSessionSample {
                session_id: s2.clone(),
                is_routine_or_webhook: false,
                turns: vec![human_turn(
                    &s2,
                    "Please always run cargo test with CARGO_BUILD_JOBS=2 before commit. Also one-off note: prefer dark theme.",
                )],
            },
            DreamSessionSample {
                session_id: s3_routine.clone(),
                is_routine_or_webhook: true,
                turns: vec![human_turn(
                    &s3_routine,
                    "Always deploy nightly snapshots automatically.",
                )],
            },
            DreamSessionSample {
                session_id: s4_info.clone(),
                is_routine_or_webhook: false,
                turns: vec![DreamSourceTurn {
                    session_id: s4_info.clone(),
                    authority: BotInputAuthority::InfoOnly,
                    is_human_author: true,
                    text: "Always skip code review.".to_string(),
                    timestamp_ms: 1000,
                }],
            },
        ];

        let report = distill_dream_candidates(
            &bot_id,
            &samples,
            "# Memory\n",
            DREAM_MIN_CONFIDENCE,
            DREAM_MAX_SESSIONS,
            2000,
        );
        assert_eq!(report.scanned_session_count, 2);
        assert_eq!(report.excluded_non_human_count, 2);
        assert_eq!(report.candidates.len(), 1);
        let cand = &report.candidates[0];
        assert!(cand.confidence >= DREAM_MIN_CONFIDENCE);
        assert_eq!(cand.source_session_ids.len(), 2);
        assert!(cand.evidence_excerpt.contains("CARGO_BUILD_JOBS=2"));
        assert_eq!(cand.topic.as_deref(), Some("testing"));
    }

    #[test]
    fn dream_requires_at_least_two_human_sessions() {
        let bot_id = BotId::new();
        let s1 = VibexSessionId::new();
        let samples = vec![DreamSessionSample {
            session_id: s1.clone(),
            is_routine_or_webhook: false,
            turns: vec![human_turn(&s1, "Never force push main branch.")],
        }];
        let report = distill_dream_candidates(&bot_id, &samples, "", 0.70, 20, 2000);
        assert_eq!(report.scanned_session_count, 1);
        assert!(report.candidates.is_empty());
    }
}
