//! Multi-Bot collaboration room (`BotRoom`) routing engine (`P3-T02`).
//!
//! Enforces three anti-storm invariants on top of a `SessionGroup`:
//! 1. `lastAddressedBot` sticky routing for unaddressed follow-up messages.
//! 2. Per-message `@mention` + peer-request deduplication so no Bot wakes twice
//!    in the same turn.
//! 3. `@everyone` / `@all` single-entry funnel to the room's lead Bot so group
//!    broadcasts never trigger an N-way fan-out token storm.

use std::collections::HashSet;

use vibex_core::{BotId, BotRoomRecord, BotRoomRouteOutcome};

/// Member descriptor used to match `@mention` tokens in a `BotRoom`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotRoomMember {
    pub bot_id: BotId,
    pub slug: String,
    pub name: String,
}

/// Extracts explicit `@slug` / `@name` mentions and detects `@everyone` / `@all`.
pub fn extract_room_mentions(text: &str, members: &[BotRoomMember]) -> (Vec<BotId>, bool) {
    let mut mentioned = Vec::new();
    let mut seen = HashSet::new();
    let mut has_everyone = false;

    for token in text.split_whitespace() {
        let cleaned = token.trim_matches(|ch: char| {
            matches!(
                ch,
                ',' | '.' | ':' | ';' | '!' | '?' | '(' | ')' | '[' | ']' | '"' | '\''
            )
        });
        let Some(raw_handle) = cleaned.strip_prefix('@') else {
            continue;
        };
        let handle = raw_handle.trim().to_ascii_lowercase();
        if handle.is_empty() {
            continue;
        }
        if matches!(handle.as_str(), "everyone" | "all" | "here" | "所有人") {
            has_everyone = true;
            continue;
        }
        if let Some(member) = members.iter().find(|member| {
            member.slug.to_ascii_lowercase() == handle
                || member.name.to_ascii_lowercase() == handle
                || member.name.to_ascii_lowercase().replace(' ', "-") == handle
        }) && seen.insert(member.bot_id.clone())
        {
            mentioned.push(member.bot_id.clone());
        }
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
    let (explicit_mentions, has_everyone) = extract_room_mentions(text, members);

    // 1. `@everyone` single-entry funnel: always route ONLY to the room's lead Bot
    // (or first member) to prevent N-way fan-out storms.
    if has_everyone {
        let entry_bot = if member_set.contains(&room.lead_bot_id) {
            room.lead_bot_id.clone()
        } else {
            room.member_bot_ids
                .first()
                .cloned()
                .unwrap_or_else(|| room.lead_bot_id.clone())
        };
        let mut deduped = Vec::new();
        for bot_id in explicit_mentions
            .iter()
            .chain(peer_requested_bot_ids.iter())
        {
            if bot_id != &entry_bot && member_set.contains(bot_id) && !deduped.contains(bot_id) {
                deduped.push(bot_id.clone());
            }
        }
        return BotRoomRouteOutcome {
            room_id: room.id.clone(),
            target_bot_ids: vec![entry_bot],
            deduped_bot_ids: deduped,
            used_sticky_routing: false,
            used_everyone_funnel: true,
            reason:
                "Funneled @everyone broadcast through the room lead Bot to prevent N-way fan-out."
                    .to_string(),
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

    // 3. Unaddressed follow-up: sticky route to `last_addressed_bot_id` (or fallback to lead).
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
    fn everyone_broadcast_funnels_through_lead_bot_only() {
        let (room, members, lead, review, release) = sample_room();
        let outcome = route_bot_room_message(
            &room,
            &members,
            "@everyone freeze merges for v0.2.0",
            &[review.clone(), release.clone()],
        );
        assert_eq!(outcome.target_bot_ids, vec![lead]);
        assert_eq!(outcome.deduped_bot_ids, vec![review, release]);
        assert!(outcome.used_everyone_funnel);
    }
}
