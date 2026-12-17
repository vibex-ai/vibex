//! `/btw` side-question context extractor (zero main-timeline pollution) and
//! restrained empty-composer `SuggestedReply` evaluator (`P2-T09`).

use vibex_core::BotSuggestedReply;

/// Maximum plain-text messages read before the `/btw` anchor.
pub const BOT_BTW_MAX_CONTEXT_MESSAGES: usize = 10;

/// Plain-text excerpt of a single message fed into `/btw`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtwContextMessage {
    pub role: String,
    pub sequence: u64,
    pub text: String,
}

/// Extracts at most 10 plain-text messages ending at `anchor_sequence` (or the
/// end of the slice when `None`), stripping empty entries without touching the
/// underlying conversation timeline.
pub fn extract_btw_context(
    messages: &[BtwContextMessage],
    anchor_sequence: Option<u64>,
) -> Vec<BtwContextMessage> {
    let filtered: Vec<&BtwContextMessage> = messages
        .iter()
        .filter(|m| !m.text.trim().is_empty())
        .filter(|m| anchor_sequence.is_none_or(|anchor| m.sequence <= anchor))
        .collect();

    let start = filtered.len().saturating_sub(BOT_BTW_MAX_CONTEXT_MESSAGES);
    filtered[start..]
        .iter()
        .map(|m| BtwContextMessage {
            role: m.role.clone(),
            sequence: m.sequence,
            text: m.text.trim().to_string(),
        })
        .collect()
}

/// Builds a lightweight side-question answer grounded in the extracted anchor
/// window when no live LLM round-trip is invoked, or prepares the prompt for
/// an ephemeral side-query turn.
pub fn build_btw_prompt(bot_name: &str, context: &[BtwContextMessage], question: &str) -> String {
    let mut out = format!(
        "You are {bot_name} answering a quick `/btw` side question.\n\
         This exchange is ephemeral and will NOT be appended to the main conversation timeline.\n\
         Answer concisely based only on the anchor context below.\n\n\
         ## Recent Anchor Context ({} message(s))\n",
        context.len()
    );
    for msg in context {
        out.push_str(&format!(
            "- [{} #{}]: {}\n",
            msg.role, msg.sequence, msg.text
        ));
    }
    out.push_str(&format!("\n## Side Question\n{}\n", question.trim()));
    out
}

/// Builds the seed message injected into a newly forked Bot thread when the
/// user clicks `Fork to thread` from the `/btw` overlay.
pub fn build_btw_fork_seed(context: &[BtwContextMessage], question: &str, answer: &str) -> String {
    let mut out = String::from("Forked from a `/btw` side question.\n\n");
    if !context.is_empty() {
        out.push_str("### Inherited Context\n");
        for msg in context {
            let preview = if msg.text.chars().count() > 240 {
                let truncated: String = msg.text.chars().take(240).collect();
                format!("{truncated}...")
            } else {
                msg.text.clone()
            };
            out.push_str(&format!("- [{}]: {}\n", msg.role, preview));
        }
        out.push('\n');
    }
    out.push_str(&format!("### Side Question\n{}\n\n", question.trim()));
    out.push_str(&format!("### Side Answer\n{}\n", answer.trim()));
    out
}

/// Restrained `SuggestedReply` evaluator:
///
/// Only produces a subtle ghost suggestion when:
/// 1. The composer is currently empty;
/// 2. There is NO active approval / offer / interactive card pending;
/// 3. The latest assistant turn is substantive plain text (`>= 40` chars) and
///    naturally invites a next step (question or clear engineering handoff).
pub fn evaluate_suggested_reply(
    latest_assistant_text: Option<&str>,
    has_interactive_card: bool,
    composer_is_empty: bool,
) -> Option<BotSuggestedReply> {
    if !composer_is_empty || has_interactive_card {
        return None;
    }
    let text = latest_assistant_text?.trim();
    if text.len() < 40 {
        return None;
    }
    let lower = text.to_lowercase();

    if lower.contains("pr ") || lower.contains("pull request") || lower.contains("diff") {
        return Some(BotSuggestedReply {
            text: "Open the diff and summarize any risky changes".to_string(),
            rationale: Some("Follow up on PR or diff summary".to_string()),
        });
    }
    if lower.contains("test") && (lower.contains("fail") || lower.contains("error")) {
        return Some(BotSuggestedReply {
            text: "Fix the failing test in an isolated worktree and re-run".to_string(),
            rationale: Some("Delegate test fix to worker".to_string()),
        });
    }
    if text.ends_with('?') || text.ends_with('？') || lower.contains("next step") {
        return Some(BotSuggestedReply {
            text: "Go ahead with the recommended plan".to_string(),
            rationale: Some("Confirm assistant proposal".to_string()),
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn btw_context_caps_at_ten_messages_before_anchor() {
        let msgs: Vec<BtwContextMessage> = (1..=15)
            .map(|seq| BtwContextMessage {
                role: if seq % 2 == 0 { "assistant" } else { "user" }.to_string(),
                sequence: seq,
                text: format!("Message {seq}"),
            })
            .collect();

        let extracted = extract_btw_context(&msgs, Some(12));
        assert_eq!(extracted.len(), 10);
        assert_eq!(extracted.first().unwrap().sequence, 3);
        assert_eq!(extracted.last().unwrap().sequence, 12);
    }

    #[test]
    fn suggested_reply_stays_silent_when_interactive_card_or_draft_exists() {
        let reply =
            "I finished analyzing the regression in `crates/relay`. Should I open a worktree fix?";
        assert!(evaluate_suggested_reply(Some(reply), true, true).is_none());
        assert!(evaluate_suggested_reply(Some(reply), false, false).is_none());
        assert!(evaluate_suggested_reply(Some("Done."), false, true).is_none());

        let suggestion = evaluate_suggested_reply(Some(reply), false, true);
        assert!(suggestion.is_some());
    }

    #[test]
    fn btw_fork_seed_handles_multibyte_utf8_without_panicking() {
        let long_cjk = "中文上下文测试内容".repeat(40);
        let ctx = vec![BtwContextMessage {
            role: "assistant".to_string(),
            sequence: 1,
            text: long_cjk,
        }];
        let seed = build_btw_fork_seed(&ctx, "为什么这里会触发回调？", "因为共享了队列");
        assert!(seed.contains("Forked from a `/btw` side question."));
        assert!(seed.contains("..."));
        assert!(seed.contains("### Side Question\n为什么这里会触发回调？"));
        assert!(seed.contains("### Side Answer\n因为共享了队列"));
    }
}
