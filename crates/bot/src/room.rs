//! Multi-Bot collaboration room (`BotRoom`) routing engine (`P3-T02`).
//!
//! Enforces clean, intuitive group-chat routing on top of a `SessionGroup`:
//! 1. Broadcasts (`@everyone`, `@all`, `@所有人`, or natural-language all-member
//!    prompts) wake all active room members (bounded by `MAX_ROOM_BROADCAST_TARGETS`).
//! 2. Per-message `@mention` + peer-request deduplication so no Bot wakes twice
//!    in the same turn, with Unicode/CJK punctuation-aware mention parsing.
//! 3. "Others" follow-ups (e.g. "其他人呢？" / "anyone else?") wake the other
//!    member(s) besides `last_addressed_bot_id`.
//! 4. `lastAddressedBot` sticky routing for unaddressed 1-on-1 follow-ups.

use std::collections::HashSet;

use vibex_core::{BotId, BotRoomRecord, BotRoomRouteOutcome};

/// Upper bound on concurrent room broadcast targets to guard against runaway
/// fan-out in unusually large rooms while waking every member in normal rooms.
pub const MAX_ROOM_BROADCAST_TARGETS: usize = 12;

/// Member descriptor used to match `@mention` tokens in a `BotRoom`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotRoomMember {
    pub bot_id: BotId,
    pub slug: String,
    pub name: String,
}

fn is_mention_boundary_char(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            ',' | '.'
                | ':'
                | ';'
                | '!'
                | '?'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '"'
                | '\''
                | '@'
                | '/'
                | '\\'
                | '，'
                | '。'
                | '、'
                | '：'
                | '；'
                | '！'
                | '？'
                | '（'
                | '）'
                | '【'
                | '】'
                | '「'
                | '」'
                | '《'
                | '》'
                | '“'
                | '”'
                | '‘'
                | '’'
        )
}

fn is_ascii_word_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn starts_with_ci_handle(haystack: &str, handle: &str) -> bool {
    if handle.is_empty() {
        return false;
    }
    let handle_lower = handle.to_lowercase();
    let handle_chars: Vec<char> = handle_lower.chars().collect();
    let mut hay_chars = haystack.chars();
    for expected in &handle_chars {
        let Some(actual) = hay_chars.next() else {
            return false;
        };
        if actual.to_lowercase().next() != Some(*expected) {
            return false;
        }
    }
    // If the handle ends with an ASCII word char, ensure the next char isn't
    // another ASCII word char so `@bot` does not falsely match `@bot2`.
    if let (Some(&last_ch), Some(next_ch)) = (handle_chars.last(), hay_chars.next())
        && is_ascii_word_char(last_ch)
        && is_ascii_word_char(next_ch)
    {
        return false;
    }
    true
}

fn contains_english_phrase(lower: &str, phrase: &str) -> bool {
    let bytes = lower.as_bytes();
    let mut search_from = 0;
    while let Some(rel_idx) = lower[search_from..].find(phrase) {
        let start = search_from + rel_idx;
        let end = start + phrase.len();
        let prev_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        let next_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if prev_ok && next_ok {
            return true;
        }
        search_from = start + 1;
    }
    false
}

/// Detects natural-language messages asking all room members to respond.
pub fn is_natural_broadcast_message(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }

    const ZH_BROADCAST_PHRASES: &[&str] = &[
        "所有人",
        "全员",
        "全体",
        "每个人",
        "每人",
        "大家都",
        "大家说",
        "大家来",
        "大家讲",
        "大家打个招呼",
        "大家打招呼",
        "大家给",
        "各位都",
        "各位说",
        "各位打",
        "你们都",
        "你们几个",
        "一起说",
        "轮流说",
        "报个到",
        "自我介绍",
        "都说一句",
        "都说句话",
        "都说说",
        "都来",
        "都打个招呼",
        "都冒个泡",
        "一起打个招呼",
    ];
    if ZH_BROADCAST_PHRASES.iter().any(|p| trimmed.contains(p)) {
        return true;
    }

    let lower = trimmed.to_ascii_lowercase();
    const EN_BROADCAST_PHRASES: &[&str] = &[
        "everyone",
        "everybody",
        "all of you",
        "each of you",
        "all bots",
        "all members",
        "you all",
        "introduce yourselves",
        "say hi all",
    ];
    EN_BROADCAST_PHRASES
        .iter()
        .any(|p| contains_english_phrase(&lower, p))
}

/// Detects natural-language messages addressing the other room members besides
/// the Bot that just spoke.
pub fn is_addressing_others_message(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }

    const ZH_OTHER_PHRASES: &[&str] = &[
        "其他人",
        "其他bot",
        "其他 bot",
        "别的bot",
        "别的 bot",
        "别的呢",
        "另一个",
        "另一位",
        "剩下的",
        "其余的",
        "还有谁",
    ];
    if ZH_OTHER_PHRASES.iter().any(|p| trimmed.contains(p)) {
        return true;
    }

    let lower = trimmed.to_ascii_lowercase();
    const EN_OTHER_PHRASES: &[&str] = &[
        "anyone else",
        "someone else",
        "who else",
        "the other",
        "the others",
        "other bots",
        "rest of you",
    ];
    EN_OTHER_PHRASES
        .iter()
        .any(|p| contains_english_phrase(&lower, p))
}

/// Extracts explicit `@slug` / `@name` mentions and detects `@everyone` / `@all` / `@所有人`.
pub fn extract_room_mentions(text: &str, members: &[BotRoomMember]) -> (Vec<BotId>, bool) {
    let mut mentioned = Vec::new();
    let mut seen = HashSet::new();
    let mut has_everyone = false;

    // Sort candidate member handles longest-first so `@release-bot` wins over `@release`.
    let mut candidate_handles: Vec<(String, &BotId)> = Vec::new();
    for member in members {
        for raw in [
            member.slug.as_str(),
            member.name.as_str(),
            &member.name.replace(' ', "-"),
        ] {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                candidate_handles.push((trimmed.to_string(), &member.bot_id));
            }
        }
    }
    candidate_handles.sort_by(|a, b| b.0.chars().count().cmp(&a.0.chars().count()));

    const EVERYONE_HANDLES: &[&str] =
        &["everyone", "all", "here", "所有人", "全员", "大家", "全体"];

    let mut prev_char: Option<char> = None;
    for (idx, ch) in text.char_indices() {
        if ch == '@' {
            // Skip email-like substrings such as `user@example.com`.
            let preceded_by_email_char =
                prev_char.is_some_and(|p| p.is_ascii_alphanumeric() || p == '_' || p == '.');
            if !preceded_by_email_char {
                let after = &text[idx + ch.len_utf8()..];
                if EVERYONE_HANDLES
                    .iter()
                    .any(|h| starts_with_ci_handle(after, h))
                {
                    has_everyone = true;
                } else if let Some((_, bot_id)) = candidate_handles
                    .iter()
                    .find(|(handle, _)| starts_with_ci_handle(after, handle))
                {
                    if seen.insert((*bot_id).clone()) {
                        mentioned.push((*bot_id).clone());
                    }
                } else {
                    // Fallback exact token match up to the next boundary char.
                    let token_end = after
                        .char_indices()
                        .find(|(_, c)| is_mention_boundary_char(*c))
                        .map(|(i, _)| i)
                        .unwrap_or(after.len());
                    let handle = after[..token_end].trim().to_ascii_lowercase();
                    if !handle.is_empty()
                        && let Some(member) = members.iter().find(|member| {
                            member.slug.to_ascii_lowercase() == handle
                                || member.name.to_ascii_lowercase() == handle
                                || member.name.to_ascii_lowercase().replace(' ', "-") == handle
                        })
                        && seen.insert(member.bot_id.clone())
                    {
                        mentioned.push(member.bot_id.clone());
                    }
                }
            }
        }
        prev_char = Some(ch);
    }

    (mentioned, has_everyone)
}

/// Resolves which Bot(s) in a `BotRoom` should wake for a single incoming message.
pub fn route_bot_room_message(
    room: &BotRoomRecord,
    members: &[BotRoomMember],
    text: &str,
    peer_requested_bot_ids: &[BotId],
) -> BotRoomRouteOutcome {
    let member_set: HashSet<&BotId> = room.member_bot_ids.iter().collect();
    let (explicit_mentions, has_everyone_mention) = extract_room_mentions(text, members);
    let natural_broadcast = explicit_mentions.is_empty()
        && peer_requested_bot_ids.is_empty()
        && is_natural_broadcast_message(text);

    // 1. Broadcast (`@everyone` / `@所有人` or natural-language all-member prompt):
    // wake all unique room members (up to `MAX_ROOM_BROADCAST_TARGETS`).
    if has_everyone_mention || natural_broadcast {
        let mut targets = Vec::new();
        let mut seen = HashSet::new();
        for bot_id in &room.member_bot_ids {
            if seen.insert(bot_id.clone()) {
                targets.push(bot_id.clone());
                if targets.len() >= MAX_ROOM_BROADCAST_TARGETS {
                    break;
                }
            }
        }
        if targets.is_empty() {
            targets.push(room.lead_bot_id.clone());
            seen.insert(room.lead_bot_id.clone());
        }
        let mut deduped = Vec::new();
        for bot_id in explicit_mentions
            .iter()
            .chain(peer_requested_bot_ids.iter())
        {
            if member_set.contains(bot_id) && seen.contains(bot_id) && !deduped.contains(bot_id) {
                deduped.push(bot_id.clone());
            }
        }
        let truncated = room.member_bot_ids.len() > targets.len();
        let reason = if has_everyone_mention {
            "Broadcast @everyone message to all active room members.".to_string()
        } else {
            "Detected all-member group prompt; routed to all active room members.".to_string()
        };
        return BotRoomRouteOutcome {
            room_id: room.id.clone(),
            target_bot_ids: targets,
            deduped_bot_ids: deduped,
            used_sticky_routing: false,
            used_everyone_funnel: truncated,
            reason,
        };
    }

    // 2. Explicit `@mention` + peer-requested routing with per-message dedup.
    let mut targets = Vec::new();
    let mut seen = HashSet::new();
    let mut deduped = Vec::new();

    for bot_id in explicit_mentions {
        if member_set.contains(&bot_id) && seen.insert(bot_id.clone()) {
            targets.push(bot_id);
        }
    }
    for bot_id in peer_requested_bot_ids {
        if !member_set.contains(bot_id) {
            continue;
        }
        if seen.insert(bot_id.clone()) {
            targets.push(bot_id.clone());
        } else if !deduped.contains(bot_id) {
            deduped.push(bot_id.clone());
        }
    }

    if !targets.is_empty() {
        let reason = if deduped.is_empty() {
            "Routed directly to explicitly addressed Bot(s).".to_string()
        } else {
            "Routed to addressed Bot(s) and deduplicated overlapping @mention + peer request."
                .to_string()
        };
        return BotRoomRouteOutcome {
            room_id: room.id.clone(),
            target_bot_ids: targets,
            deduped_bot_ids: deduped,
            used_sticky_routing: false,
            used_everyone_funnel: false,
            reason,
        };
    }

    // 3. Addressing "the others" (e.g. "其他人呢？" / "anyone else?"): wake the
    // remaining member(s) other than `last_addressed_bot_id`.
    if is_addressing_others_message(text)
        && let Some(last_bot_id) = room.last_addressed_bot_id.as_ref()
    {
        let mut others = Vec::new();
        let mut seen_others = HashSet::new();
        for bot_id in &room.member_bot_ids {
            if bot_id != last_bot_id && seen_others.insert(bot_id.clone()) {
                others.push(bot_id.clone());
                if others.len() >= MAX_ROOM_BROADCAST_TARGETS {
                    break;
                }
            }
        }
        if !others.is_empty() {
            return BotRoomRouteOutcome {
                room_id: room.id.clone(),
                target_bot_ids: others,
                deduped_bot_ids: Vec::new(),
                used_sticky_routing: false,
                used_everyone_funnel: false,
                reason: "Routed follow-up to the other room member(s).".to_string(),
            };
        }
    }

    // 4. Unaddressed follow-up: sticky route to `last_addressed_bot_id` (or fallback to lead).
    let sticky_bot = room
        .last_addressed_bot_id
        .as_ref()
        .filter(|bot_id| member_set.contains(bot_id))
        .cloned()
        .or_else(|| {
            if member_set.contains(&room.lead_bot_id) {
                Some(room.lead_bot_id.clone())
            } else {
                room.member_bot_ids.first().cloned()
            }
        });

    let target_bot_ids = sticky_bot.into_iter().collect();
    BotRoomRouteOutcome {
        room_id: room.id.clone(),
        target_bot_ids,
        deduped_bot_ids: Vec::new(),
        used_sticky_routing: true,
        used_everyone_funnel: false,
        reason: "No @mention provided; routed via lastAddressedBot sticky routing.".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_room() -> (BotRoomRecord, Vec<BotRoomMember>, BotId, BotId, BotId) {
        let lead = BotId::new();
        let review = BotId::new();
        let release = BotId::new();
        let room = BotRoomRecord {
            id: "room-release".to_string(),
            group_id: None,
            title: "Release Desk".to_string(),
            member_bot_ids: vec![lead.clone(), review.clone(), release.clone()],
            lead_bot_id: lead.clone(),
            last_addressed_bot_id: Some(review.clone()),
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        let members = vec![
            BotRoomMember {
                bot_id: lead.clone(),
                slug: "eng-lead".to_string(),
                name: "Eng Lead".to_string(),
            },
            BotRoomMember {
                bot_id: review.clone(),
                slug: "reviewer".to_string(),
                name: "Reviewer".to_string(),
            },
            BotRoomMember {
                bot_id: release.clone(),
                slug: "release-bot".to_string(),
                name: "Release Bot".to_string(),
            },
        ];
        (room, members, lead, review, release)
    }

    #[test]
    fn sticky_routing_targets_last_addressed_bot_without_waking_room() {
        let (room, members, _, review, _) = sample_room();
        let outcome = route_bot_room_message(&room, &members, "Can you check the diff again?", &[]);
        assert_eq!(outcome.target_bot_ids, vec![review]);
        assert!(outcome.used_sticky_routing);
        assert!(!outcome.used_everyone_funnel);
    }

    #[test]
    fn dedups_overlapping_mention_and_peer_request_in_same_turn() {
        let (room, members, _, review, release) = sample_room();
        let outcome = route_bot_room_message(
            &room,
            &members,
            "@reviewer please inspect PR #42",
            &[review.clone(), release.clone()],
        );
        assert_eq!(outcome.target_bot_ids, vec![review.clone(), release]);
        assert_eq!(outcome.deduped_bot_ids, vec![review]);
        assert!(!outcome.used_sticky_routing);
    }

    #[test]
    fn everyone_broadcast_wakes_all_room_members() {
        let (room, members, lead, review, release) = sample_room();
        let outcome = route_bot_room_message(
            &room,
            &members,
            "@everyone freeze merges for v0.2.0",
            &[review.clone(), release.clone()],
        );
        assert_eq!(
            outcome.target_bot_ids,
            vec![lead, review.clone(), release.clone()]
        );
        assert_eq!(outcome.deduped_bot_ids, vec![review, release]);
        assert!(!outcome.used_sticky_routing);
        assert!(!outcome.used_everyone_funnel);
    }

    #[test]
    fn natural_language_all_member_prompt_wakes_all_room_members() {
        let (room, members, lead, review, release) = sample_room();
        let zh = route_bot_room_message(&room, &members, "让所有人都说句话", &[]);
        assert_eq!(
            zh.target_bot_ids,
            vec![lead.clone(), review.clone(), release.clone()]
        );
        assert!(!zh.used_sticky_routing);

        let en = route_bot_room_message(&room, &members, "Can everyone say hi?", &[]);
        assert_eq!(en.target_bot_ids, vec![lead, review, release]);
    }

    #[test]
    fn addressing_others_wakes_non_sticky_members() {
        let (room, members, lead, _review, release) = sample_room();
        let outcome = route_bot_room_message(&room, &members, "其他人呢？", &[]);
        assert_eq!(outcome.target_bot_ids, vec![lead, release]);
        assert!(!outcome.used_sticky_routing);
    }

    #[test]
    fn cjk_and_punctuation_adjacent_mentions_wake_multiple_members() {
        let (room, members, lead, review, _) = sample_room();
        let outcome =
            route_bot_room_message(&room, &members, "@eng-lead，@reviewer你们一起看看", &[]);
        assert_eq!(outcome.target_bot_ids, vec![lead, review]);
    }
}
