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

use vibex_core::{BotId, BotRoomRecord, BotRoomReplyMode, BotRoomRouteOutcome};

/// Upper bound on concurrent room broadcast targets to guard against runaway
/// fan-out in unusually large rooms while waking every member in normal rooms.
pub const MAX_ROOM_BROADCAST_TARGETS: usize = 12;

/// Maximum Bot-to-Bot `@mention` handoff depth within a single root user turn.
pub const MAX_ROOM_HANDOFF_DEPTH: usize = 3;

/// Member descriptor used to match `@mention` tokens in a `BotRoom`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotRoomMember {
    pub bot_id: BotId,
    pub slug: String,
    pub name: String,
    /// `true` when backed by an external hosted Cloud Assistant. Cloud Assistant
    /// members NEVER receive unmentioned room broadcasts (`@everyone`,
    /// `ReplyMode::All`, natural-language broadcasts, bare-name matches, or
    /// `DefaultBot` fallbacks) and are invoked ONLY on explicit `@CloudBot`.
    pub is_cloud_assistant: bool,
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
        "大家好",
        "大家都",
        "大家说",
        "大家来",
        "大家讲",
        "大家打个招呼",
        "大家打招呼",
        "大家给",
        "大家觉得",
        "大家看",
        "大家怎么",
        "各位",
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
        let hyphenated = member.name.replace(' ', "-");
        let compact: String = member.name.split_whitespace().collect();
        for raw in [
            member.slug.as_str(),
            member.name.as_str(),
            hyphenated.as_str(),
            compact.as_str(),
        ] {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                candidate_handles.push((trimmed.to_string(), &member.bot_id));
            }
        }
    }
    candidate_handles.sort_by_key(|a| std::cmp::Reverse(a.0.chars().count()));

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
                            let lower_name = member.name.to_ascii_lowercase();
                            let compact_name: String = lower_name.split_whitespace().collect();
                            member.slug.to_ascii_lowercase() == handle
                                || lower_name == handle
                                || lower_name.replace(' ', "-") == handle
                                || compact_name == handle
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

fn match_leading_bare_handle<'a>(input: &'a str, handle: &str) -> Option<&'a str> {
    if handle.chars().count() < 2 {
        return None;
    }
    let handle_lower = handle.to_lowercase();
    let handle_chars: Vec<char> = handle_lower.chars().collect();
    let mut iter = input.char_indices();
    let mut end_byte = 0usize;
    for expected in &handle_chars {
        let (idx, actual) = iter.next()?;
        if actual.to_lowercase().next() != Some(*expected) {
            return None;
        }
        end_byte = idx + actual.len_utf8();
    }
    let rest = &input[end_byte..];
    if let Some(next_ch) = rest.chars().next() {
        let handle_is_ascii = handle_chars.iter().all(|c| c.is_ascii());
        if handle_is_ascii {
            if next_ch.is_ascii() && !is_mention_boundary_char(next_ch) {
                return None;
            }
        } else if let Some(&last_ch) = handle_chars.last()
            && is_ascii_word_char(last_ch)
            && is_ascii_word_char(next_ch)
        {
            return None;
        }
    }
    Some(rest)
}

fn strip_leading_address_prefix(text: &str) -> &str {
    let trimmed = text.trim_start();
    const ASCII_PREFIXES: &[&str] = &["hello", "hey", "hi"];
    let lower = trimmed.to_ascii_lowercase();
    for prefix in ASCII_PREFIXES {
        if let Some(after) = lower.strip_prefix(prefix) {
            let rest = &trimmed[prefix.len()..];
            if let Some(next_ch) = after.chars().next()
                && (next_ch.is_whitespace() || matches!(next_ch, ',' | '，' | ':' | '：'))
            {
                return rest.trim_start_matches(|c: char| {
                    c.is_whitespace() || matches!(c, ',' | '，' | ':' | '：')
                });
            }
        }
    }
    const ZH_PREFIXES: &[&str] = &[
        "帮我叫",
        "帮我问",
        "请问",
        "问一下",
        "问下",
        "麻烦",
        "请",
        "让",
        "叫",
        "问",
    ];
    for prefix in ZH_PREFIXES {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return rest.trim_start();
        }
    }
    trimmed
}

fn strip_bare_name_conjunction(text: &str) -> Option<&str> {
    let trimmed = text.trim_start();
    for sep in ["、", "和", "跟", "与", "&", "，", ","] {
        if let Some(rest) = trimmed.strip_prefix(sep) {
            return Some(rest.trim_start());
        }
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("and")
        && trimmed[3..]
            .chars()
            .next()
            .is_some_and(|c| c.is_whitespace())
    {
        return Some(trimmed[3..].trim_start());
    }
    None
}

/// Detects unambiguous leading bare-name addressing (without `@`) such as
/// `"小猫你评价下吧"`, `"请旺财写首诗"`, or `"Reviewer, please check this"`.
fn extract_leading_bare_name_targets(text: &str, members: &[BotRoomMember]) -> Vec<BotId> {
    let mut candidate_handles: Vec<(String, &BotId)> = Vec::new();
    for member in members {
        let hyphenated = member.name.replace(' ', "-");
        let compact: String = member.name.split_whitespace().collect();
        for raw in [
            member.name.as_str(),
            member.slug.as_str(),
            hyphenated.as_str(),
            compact.as_str(),
        ] {
            let trimmed = raw.trim();
            if trimmed.chars().count() >= 2 {
                candidate_handles.push((trimmed.to_string(), &member.bot_id));
            }
        }
    }
    candidate_handles.sort_by_key(|a| std::cmp::Reverse(a.0.chars().count()));

    let mut targets = Vec::new();
    let mut seen = HashSet::new();
    let mut cursor = strip_leading_address_prefix(text);

    while let Some((bot_id, rest)) = candidate_handles.iter().find_map(|(handle, bot_id)| {
        match_leading_bare_handle(cursor, handle).map(|rest| (*bot_id, rest))
    }) {
        if seen.insert(bot_id.clone()) {
            targets.push(bot_id.clone());
        }
        let Some(after_sep) = strip_bare_name_conjunction(rest) else {
            break;
        };
        cursor = after_sep;
    }

    targets
}

fn cloud_assistant_member_ids(members: &[BotRoomMember]) -> HashSet<&BotId> {
    members
        .iter()
        .filter(|m| m.is_cloud_assistant)
        .map(|m| &m.bot_id)
        .collect()
}

fn collect_broadcast_room_members(
    room: &BotRoomRecord,
    members: &[BotRoomMember],
) -> (Vec<BotId>, bool) {
    let cloud_ids = cloud_assistant_member_ids(members);
    let effective = room.effective_member_refs();
    let mut targets = Vec::new();
    let mut seen = HashSet::new();
    let mut eligible_count = 0usize;
    for member_ref in &effective {
        let bot_id = &member_ref.bot_id;
        if cloud_ids.contains(bot_id) {
            continue;
        }
        eligible_count += 1;
        if seen.insert(bot_id.clone()) && targets.len() < MAX_ROOM_BROADCAST_TARGETS {
            targets.push(bot_id.clone());
        }
    }
    if targets.is_empty() && !cloud_ids.contains(&room.lead_bot_id) {
        targets.push(room.lead_bot_id.clone());
    }
    let truncated = eligible_count > targets.len();
    (targets, truncated)
}

/// Strips Markdown fenced code blocks, inline code spans, `>` blockquote
/// lines, and single-line double/curved quoted strings (`"..."` / `“...”`) so
/// Bot-to-Bot `@mention` handoff detection only matches live prose.
fn strip_markdown_non_handoff_regions(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    let mut at_line_start = true;
    let mut fence: Option<(u8, usize)> = None;
    let mut inline_ticks: Option<usize> = None;

    while i < bytes.len() {
        if at_line_start && inline_ticks.is_none() {
            let mut j = i;
            while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                j += 1;
            }
            // Check fenced code block open/close
            if j < bytes.len() && (bytes[j] == b'`' || bytes[j] == b'~') {
                let ch = bytes[j];
                let mut k = j;
                while k < bytes.len() && bytes[k] == ch {
                    k += 1;
                }
                let run = k - j;
                if run >= 3 {
                    match fence {
                        None => {
                            fence = Some((ch, run));
                            while k < bytes.len() && bytes[k] != b'\n' {
                                k += 1;
                            }
                            if k < bytes.len() {
                                k += 1;
                            }
                            out.push('\n');
                            i = k;
                            at_line_start = true;
                            continue;
                        }
                        Some((fch, flen)) if fch == ch && run >= flen => {
                            let mut rest = k;
                            while rest < bytes.len()
                                && (bytes[rest] == b' '
                                    || bytes[rest] == b'\t'
                                    || bytes[rest] == b'\r')
                            {
                                rest += 1;
                            }
                            if rest == bytes.len() || bytes[rest] == b'\n' {
                                fence = None;
                                out.push('\n');
                                i = if rest < bytes.len() { rest + 1 } else { rest };
                                at_line_start = true;
                                continue;
                            }
                        }
                        _ => {}
                    }
                }
            }
            // Skip blockquote lines (`> ...`) when outside fenced blocks
            if fence.is_none() && j < bytes.len() && bytes[j] == b'>' {
                let mut k = j;
                while k < bytes.len() && bytes[k] != b'\n' {
                    k += 1;
                }
                if k < bytes.len() {
                    k += 1;
                }
                out.push('\n');
                i = k;
                at_line_start = true;
                continue;
            }
        }

        if fence.is_some() {
            if bytes[i] == b'\n' {
                out.push('\n');
                at_line_start = true;
            }
            i += 1;
            continue;
        }

        if bytes[i] == b'`' {
            let mut k = i;
            while k < bytes.len() && bytes[k] == b'`' {
                k += 1;
            }
            let run = k - i;
            match inline_ticks {
                None => {
                    inline_ticks = Some(run);
                    out.push(' ');
                }
                Some(open) if open == run => {
                    inline_ticks = None;
                    out.push(' ');
                }
                _ => {}
            }
            at_line_start = false;
            i = k;
            continue;
        }

        if inline_ticks.is_some() {
            if bytes[i] == b'\n' {
                out.push('\n');
                at_line_start = true;
            }
            i += 1;
            continue;
        }

        // Mask single-line ASCII double-quoted strings ("...") when closed on the same line.
        if bytes[i] == b'"' {
            let mut k = i + 1;
            let mut closed_end = None;
            while k < bytes.len() && bytes[k] != b'\n' {
                if bytes[k] == b'\\' && k + 1 < bytes.len() && bytes[k + 1] != b'\n' {
                    k += 2;
                    continue;
                }
                if bytes[k] == b'"' {
                    closed_end = Some(k + 1);
                    break;
                }
                k += 1;
            }
            if let Some(end) = closed_end {
                out.push(' ');
                at_line_start = false;
                i = end;
                continue;
            }
        }

        let Some(ch) = text[i..].chars().next() else {
            break;
        };

        // Mask single-line Chinese curved-quoted strings (“...”) when closed on the same line.
        if ch == '\u{201C}' {
            let mut k = i + ch.len_utf8();
            let mut closed_end = None;
            while let Some(next_ch) = text[k..].chars().next() {
                if next_ch == '\n' {
                    break;
                }
                let next_k = k + next_ch.len_utf8();
                if next_ch == '\u{201D}' {
                    closed_end = Some(next_k);
                    break;
                }
                k = next_k;
            }
            if let Some(end) = closed_end {
                out.push(' ');
                at_line_start = false;
                i = end;
                continue;
            }
        }

        out.push(ch);
        at_line_start = ch == '\n';
        i += ch.len_utf8();
    }

    out
}

/// Extracts `@mention` handoff targets from a Bot's completed room reply.
///
/// Only scans prose outside Markdown code fences, inline code spans,
/// blockquotes, and single-line quoted strings (`"..."` / `“...”`).
/// Ignores `@everyone` broadcasts and self-mentions to prevent runaway
/// fan-out or self-loops.
pub fn extract_room_reply_handoff_mentions(
    reply_text: &str,
    members: &[BotRoomMember],
    speaker_bot_id: &BotId,
) -> Vec<BotId> {
    let cleaned = strip_markdown_non_handoff_regions(reply_text);
    let (mentioned, _has_everyone) = extract_room_mentions(&cleaned, members);
    mentioned
        .into_iter()
        .filter(|bot_id| bot_id != speaker_bot_id)
        .collect()
}

/// Live preview of which room member(s) will respond to a composer draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotRoomDraftAudience {
    AllMembers {
        bot_ids: Vec<BotId>,
        explicit_everyone: bool,
    },
    Mentioned {
        bot_ids: Vec<BotId>,
    },
    Others {
        bot_ids: Vec<BotId>,
    },
    DefaultTarget {
        bot_id: BotId,
        is_sticky: bool,
    },
    SilentMentionsOnly,
    None,
}

/// Computes the exact audience preview for a room composer draft, mirroring
/// [`route_bot_room_message`].
pub fn preview_room_draft_audience(
    room: &BotRoomRecord,
    members: &[BotRoomMember],
    draft: &str,
) -> BotRoomDraftAudience {
    let member_set: HashSet<&BotId> = room.member_bot_ids.iter().collect();
    let (explicit_mentions, has_everyone_mention) = extract_room_mentions(draft, members);

    let cloud_ids = cloud_assistant_member_ids(members);
    if has_everyone_mention {
        let (mut targets, _) = collect_broadcast_room_members(room, members);
        for bot_id in explicit_mentions {
            if member_set.contains(&bot_id) && !targets.contains(&bot_id) {
                targets.push(bot_id);
            }
        }
        return if targets.is_empty() {
            BotRoomDraftAudience::None
        } else {
            BotRoomDraftAudience::AllMembers {
                bot_ids: targets,
                explicit_everyone: true,
            }
        };
    }

    let valid_mentions: Vec<BotId> = explicit_mentions
        .into_iter()
        .filter(|bot_id| member_set.contains(bot_id))
        .collect();
    if !valid_mentions.is_empty() {
        return BotRoomDraftAudience::Mentioned {
            bot_ids: valid_mentions,
        };
    }

    match room.reply_mode {
        BotRoomReplyMode::MentionsOnly => BotRoomDraftAudience::SilentMentionsOnly,
        BotRoomReplyMode::All => {
            if !is_natural_broadcast_message(draft) {
                let bare_targets: Vec<BotId> = extract_leading_bare_name_targets(draft, members)
                    .into_iter()
                    .filter(|bot_id| member_set.contains(bot_id) && !cloud_ids.contains(bot_id))
                    .collect();
                if !bare_targets.is_empty() {
                    return BotRoomDraftAudience::Mentioned {
                        bot_ids: bare_targets,
                    };
                }
            }
            let (targets, _) = collect_broadcast_room_members(room, members);
            if targets.is_empty() {
                BotRoomDraftAudience::None
            } else {
                BotRoomDraftAudience::AllMembers {
                    bot_ids: targets,
                    explicit_everyone: false,
                }
            }
        }
        BotRoomReplyMode::DefaultBot => {
            if is_natural_broadcast_message(draft) {
                let (targets, _) = collect_broadcast_room_members(room, members);
                return if targets.is_empty() {
                    BotRoomDraftAudience::None
                } else {
                    BotRoomDraftAudience::AllMembers {
                        bot_ids: targets,
                        explicit_everyone: false,
                    }
                };
            }
            if is_addressing_others_message(draft)
                && let Some(last_bot_id) = room.last_addressed_bot_id.as_ref()
            {
                let mut others = Vec::new();
                let mut seen_others = HashSet::new();
                for bot_id in &room.member_bot_ids {
                    if bot_id != last_bot_id
                        && !cloud_ids.contains(bot_id)
                        && seen_others.insert(bot_id.clone())
                    {
                        others.push(bot_id.clone());
                        if others.len() >= MAX_ROOM_BROADCAST_TARGETS {
                            break;
                        }
                    }
                }
                if !others.is_empty() {
                    return BotRoomDraftAudience::Others { bot_ids: others };
                }
            }
            let bare_targets: Vec<BotId> = extract_leading_bare_name_targets(draft, members)
                .into_iter()
                .filter(|bot_id| member_set.contains(bot_id) && !cloud_ids.contains(bot_id))
                .collect();
            if !bare_targets.is_empty() {
                return BotRoomDraftAudience::Mentioned {
                    bot_ids: bare_targets,
                };
            }
            let fallback = if member_set.contains(&room.lead_bot_id)
                && !cloud_ids.contains(&room.lead_bot_id)
            {
                Some(room.lead_bot_id.clone())
            } else {
                room.member_bot_ids
                    .iter()
                    .find(|id| !cloud_ids.contains(id))
                    .cloned()
            };
            match fallback {
                Some(bot_id) => BotRoomDraftAudience::DefaultTarget {
                    bot_id,
                    is_sticky: false,
                },
                None => BotRoomDraftAudience::None,
            }
        }
    }
}

fn resolve_target_member_refs(
    room: &BotRoomRecord,
    target_bot_ids: &[BotId],
) -> Vec<vibex_core::QualifiedBotRef> {
    let refs = room.effective_member_refs();
    target_bot_ids
        .iter()
        .map(|bot_id| {
            refs.iter()
                .find(|member| &member.bot_id == bot_id)
                .cloned()
                .unwrap_or_else(|| vibex_core::QualifiedBotRef::local(bot_id.clone()))
        })
        .collect()
}

fn build_room_route_outcome(
    room: &BotRoomRecord,
    target_bot_ids: Vec<BotId>,
    deduped_bot_ids: Vec<BotId>,
    used_sticky_routing: bool,
    used_everyone_funnel: bool,
    reason: String,
) -> BotRoomRouteOutcome {
    let target_member_refs = resolve_target_member_refs(room, &target_bot_ids);
    BotRoomRouteOutcome {
        room_id: room.id.clone(),
        target_bot_ids,
        deduped_bot_ids,
        target_member_refs,
        unreachable_members: Vec::new(),
        used_sticky_routing,
        used_everyone_funnel,
        reason,
    }
}

/// Resolves which Bot(s) in a `BotRoom` should wake for a single incoming message.
pub fn route_bot_room_message(
    room: &BotRoomRecord,
    members: &[BotRoomMember],
    text: &str,
    peer_requested_bot_ids: &[BotId],
) -> BotRoomRouteOutcome {
    let effective_refs = room.effective_member_refs();
    let member_set: HashSet<&BotId> = effective_refs.iter().map(|r| &r.bot_id).collect();
    let cloud_ids = cloud_assistant_member_ids(members);
    let (explicit_mentions, has_everyone_mention) = extract_room_mentions(text, members);

    // 1. Explicit `@everyone` / `@所有人` broadcasts to all non-cloud room members
    // (plus any Cloud Assistant that was ALSO explicitly `@mention`ed).
    if has_everyone_mention {
        let (mut targets, truncated) = collect_broadcast_room_members(room, members);
        let mut seen: HashSet<BotId> = targets.iter().cloned().collect();
        let mut deduped = Vec::new();
        for bot_id in &explicit_mentions {
            if member_set.contains(bot_id) {
                if seen.insert(bot_id.clone()) {
                    targets.push(bot_id.clone());
                } else if !deduped.contains(bot_id) {
                    deduped.push(bot_id.clone());
                }
            }
        }
        for bot_id in peer_requested_bot_ids {
            if member_set.contains(bot_id) && seen.contains(bot_id) && !deduped.contains(bot_id) {
                deduped.push(bot_id.clone());
            }
        }
        return build_room_route_outcome(
            room,
            targets,
            deduped,
            false,
            truncated,
            "Broadcast @everyone message to all active room members.".to_string(),
        );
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
        return build_room_route_outcome(room, targets, deduped, false, false, reason);
    }

    // 3. Unaddressed message routing governed by `room.reply_mode`.
    match room.reply_mode {
        BotRoomReplyMode::MentionsOnly => build_room_route_outcome(
            room,
            Vec::new(),
            Vec::new(),
            false,
            false,
            "Mentions-only mode: no explicit @mention provided; staying quiet.".to_string(),
        ),
        BotRoomReplyMode::All => {
            if !is_natural_broadcast_message(text) {
                let bare_targets: Vec<BotId> = extract_leading_bare_name_targets(text, members)
                    .into_iter()
                    .filter(|bot_id| member_set.contains(bot_id) && !cloud_ids.contains(bot_id))
                    .collect();
                if !bare_targets.is_empty() {
                    return build_room_route_outcome(
                        room,
                        bare_targets,
                        Vec::new(),
                        false,
                        false,
                        "Routed directly to room member(s) addressed by name.".to_string(),
                    );
                }
            }
            let (targets, truncated) = collect_broadcast_room_members(room, members);
            build_room_route_outcome(
                room,
                targets,
                Vec::new(),
                false,
                truncated,
                "Room reply mode is all-members; routed to all active members.".to_string(),
            )
        }
        BotRoomReplyMode::DefaultBot => {
            // 3a. Natural-language all-member prompt wakes all active non-cloud members.
            if is_natural_broadcast_message(text) {
                let (targets, truncated) = collect_broadcast_room_members(room, members);
                return build_room_route_outcome(
                    room,
                    targets,
                    Vec::new(),
                    false,
                    truncated,
                    "Detected all-member group prompt; routed to all active room members."
                        .to_string(),
                );
            }

            // 3b. Addressing "the others" wakes remaining non-cloud member(s) besides `last_addressed_bot_id`.
            if is_addressing_others_message(text)
                && let Some(last_bot_id) = room.last_addressed_bot_id.as_ref()
            {
                let mut others = Vec::new();
                let mut seen_others = HashSet::new();
                for bot_ref in &effective_refs {
                    let bot_id = &bot_ref.bot_id;
                    if bot_id != last_bot_id
                        && !cloud_ids.contains(bot_id)
                        && seen_others.insert(bot_id.clone())
                    {
                        others.push(bot_id.clone());
                        if others.len() >= MAX_ROOM_BROADCAST_TARGETS {
                            break;
                        }
                    }
                }
                if !others.is_empty() {
                    return build_room_route_outcome(
                        room,
                        others,
                        Vec::new(),
                        false,
                        false,
                        "Routed follow-up to the other room member(s).".to_string(),
                    );
                }
            }

            // 3c. Unambiguous leading bare-name addressing (local Bots only; Cloud Assistants require explicit `@mention`).
            let bare_targets: Vec<BotId> = extract_leading_bare_name_targets(text, members)
                .into_iter()
                .filter(|bot_id| member_set.contains(bot_id) && !cloud_ids.contains(bot_id))
                .collect();
            if !bare_targets.is_empty() {
                return build_room_route_outcome(
                    room,
                    bare_targets,
                    Vec::new(),
                    false,
                    false,
                    "Routed directly to room member(s) addressed by name.".to_string(),
                );
            }

            // 3d. Deterministic default route to `lead_bot_id` (falling back to first non-cloud member)
            // without sticky drift to whichever Bot happened to speak last.
            let default_bot = if member_set.contains(&room.lead_bot_id)
                && !cloud_ids.contains(&room.lead_bot_id)
            {
                Some(room.lead_bot_id.clone())
            } else {
                effective_refs
                    .iter()
                    .find(|r| !cloud_ids.contains(&r.bot_id))
                    .map(|r| r.bot_id.clone())
            };

            let target_bot_ids = default_bot.into_iter().collect();
            build_room_route_outcome(
                room,
                target_bot_ids,
                Vec::new(),
                false,
                false,
                "No @mention provided; routed to the room's default (Lead) Bot.".to_string(),
            )
        }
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
            member_refs: Vec::new(),
            lead_bot_id: lead.clone(),
            reply_mode: BotRoomReplyMode::DefaultBot,
            last_addressed_bot_id: Some(review.clone()),
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        let members = vec![
            BotRoomMember {
                bot_id: lead.clone(),
                slug: "eng-lead".to_string(),
                name: "Eng Lead".to_string(),
                is_cloud_assistant: false,
            },
            BotRoomMember {
                bot_id: review.clone(),
                slug: "reviewer".to_string(),
                name: "Reviewer".to_string(),
                is_cloud_assistant: false,
            },
            BotRoomMember {
                bot_id: release.clone(),
                slug: "release-bot".to_string(),
                name: "Release Bot".to_string(),
                is_cloud_assistant: false,
            },
        ];
        (room, members, lead, review, release)
    }

    #[test]
    fn default_bot_mode_routes_unaddressed_messages_to_lead_without_sticky_drift() {
        let (room, members, lead, _, _) = sample_room();
        let outcome = route_bot_room_message(&room, &members, "Can you check the diff again?", &[]);
        assert_eq!(outcome.target_bot_ids, vec![lead]);
        assert!(!outcome.used_sticky_routing);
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

    #[test]
    fn mentions_only_mode_stays_quiet_without_explicit_mentions() {
        let (mut room, members, lead, review, release) = sample_room();
        room.reply_mode = BotRoomReplyMode::MentionsOnly;

        let unaddressed = route_bot_room_message(&room, &members, "让所有人都说句话", &[]);
        assert!(unaddressed.target_bot_ids.is_empty());
        assert_eq!(
            preview_room_draft_audience(&room, &members, "随便聊聊"),
            BotRoomDraftAudience::SilentMentionsOnly
        );

        let explicit = route_bot_room_message(&room, &members, "@reviewer 帮我看下", &[]);
        assert_eq!(explicit.target_bot_ids, vec![review.clone()]);

        let everyone = route_bot_room_message(&room, &members, "@everyone 开会", &[]);
        assert_eq!(everyone.target_bot_ids, vec![lead, review, release]);
    }

    #[test]
    fn all_mode_wakes_all_members_on_unaddressed_but_honors_explicit_mention() {
        let (mut room, members, lead, review, release) = sample_room();
        room.reply_mode = BotRoomReplyMode::All;

        let unaddressed = route_bot_room_message(&room, &members, "今天怎么安排？", &[]);
        assert_eq!(
            unaddressed.target_bot_ids,
            vec![lead, review.clone(), release]
        );
        assert!(!unaddressed.used_sticky_routing);

        let targeted = route_bot_room_message(&room, &members, "@reviewer 只看这个 diff", &[]);
        assert_eq!(targeted.target_bot_ids, vec![review]);
    }

    #[test]
    fn handoff_extraction_ignores_code_blocks_inline_code_quotes_self_and_everyone() {
        let (_room, members, lead, review, release) = sample_room();
        let reply = "\
I checked the diff — looks good to me.
> Quoted: @eng-lead said earlier
```txt
@eng-lead inside fenced code
```
Also ignore `@eng-lead` in inline code, \"@eng-lead\" in ASCII quotes, \u{201C}@eng-lead 明天发版\u{201D} in Chinese quotes, @everyone, and self @reviewer.
Topic: \u{201C}Midnight Lamp\u{201D} — over to @release-bot to cut the tag!";
        let targets = extract_room_reply_handoff_mentions(reply, &members, &review);
        assert_eq!(targets, vec![release.clone()]);
        assert!(!targets.contains(&lead));
        assert!(!targets.contains(&review));

        // An unclosed ASCII quote on a line must not swallow a valid live @mention.
        let unclosed = "Need a 3\" pipe spec from @release-bot please";
        assert_eq!(
            extract_room_reply_handoff_mentions(unclosed, &members, &review),
            vec![release]
        );
    }

    #[test]
    fn draft_preview_matches_routing_modes() {
        let (mut room, members, lead, review, release) = sample_room();
        assert_eq!(
            preview_room_draft_audience(&room, &members, ""),
            BotRoomDraftAudience::DefaultTarget {
                bot_id: lead.clone(),
                is_sticky: false,
            }
        );
        assert_eq!(
            preview_room_draft_audience(&room, &members, "@release-bot ready?"),
            BotRoomDraftAudience::Mentioned {
                bot_ids: vec![release.clone()],
            }
        );
        room.reply_mode = BotRoomReplyMode::All;
        assert_eq!(
            preview_room_draft_audience(&room, &members, "hello"),
            BotRoomDraftAudience::AllMembers {
                bot_ids: vec![lead, review, release],
                explicit_everyone: false,
            }
        );
    }

    #[test]
    fn natural_broadcast_handles_gewei_and_dajiahao() {
        let (room, members, lead, review, release) = sample_room();
        let all = vec![lead, review, release];
        for msg in ["hi，各位", "大家好", "各位怎么看？"] {
            let outcome = route_bot_room_message(&room, &members, msg, &[]);
            assert_eq!(outcome.target_bot_ids, all, "failed for: {msg}");
            assert!(!outcome.used_sticky_routing);
            assert_eq!(
                preview_room_draft_audience(&room, &members, msg),
                BotRoomDraftAudience::AllMembers {
                    bot_ids: all.clone(),
                    explicit_everyone: false,
                }
            );
        }
    }

    #[test]
    fn default_bot_mode_routes_leading_bare_name_and_fixed_lead_default() {
        let cat = BotId::new();
        let big = BotId::new();
        let room = BotRoomRecord {
            id: "room-zh".to_string(),
            group_id: None,
            title: "AAAA".to_string(),
            member_bot_ids: vec![cat.clone(), big.clone()],
            member_refs: Vec::new(),
            lead_bot_id: cat.clone(),
            reply_mode: BotRoomReplyMode::DefaultBot,
            last_addressed_bot_id: Some(big.clone()),
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        let members = vec![
            BotRoomMember {
                bot_id: cat.clone(),
                slug: "xiao-mao".to_string(),
                name: "小猫".to_string(),
                is_cloud_assistant: false,
            },
            BotRoomMember {
                bot_id: big.clone(),
                slug: "big-bot".to_string(),
                name: "我的大 Bot".to_string(),
                is_cloud_assistant: false,
            },
        ];

        // Leading bare name wakes the addressed member directly
        let eval = route_bot_room_message(&room, &members, "小猫你评价下吧，可以给他点建议", &[]);
        assert_eq!(eval.target_bot_ids, vec![cat.clone()]);
        assert!(!eval.used_sticky_routing);
        assert_eq!(
            preview_room_draft_audience(&room, &members, "小猫你评价下吧，可以给他点建议"),
            BotRoomDraftAudience::Mentioned {
                bot_ids: vec![cat.clone()],
            }
        );

        // Unaddressed prompt routes deterministically to Lead (`cat`), never drifting to `big`
        let unaddressed =
            route_bot_room_message(&room, &members, "你给我的大 Bot 想个主题让它写首诗", &[]);
        assert_eq!(unaddressed.target_bot_ids, vec![cat.clone()]);
        assert!(!unaddressed.used_sticky_routing);

        // Talking to `小猫` about `我的大 Bot` wakes only `小猫`, not `我的大 Bot`
        let assign = route_bot_room_message(
            &room,
            &members,
            "小猫给我的大 Bot 布置一个写散文的任务",
            &[],
        );
        assert_eq!(assign.target_bot_ids, vec![cat.clone()]);

        // Polite/imperative prefix still addresses the named member
        let polite = route_bot_room_message(&room, &members, "请小猫评价一下", &[]);
        assert_eq!(polite.target_bot_ids, vec![cat.clone()]);

        // Conjoined leading bare names wake both in order
        let both = route_bot_room_message(&room, &members, "小猫和我的大 Bot 看看这个", &[]);
        assert_eq!(both.target_bot_ids, vec![cat.clone(), big.clone()]);

        // English prefix + boundary check
        let (en_room, en_members, lead, _review, release) = sample_room();
        let en = route_bot_room_message(&en_room, &en_members, "Hey Release Bot, cut the tag", &[]);
        assert_eq!(en.target_bot_ids, vec![release.clone()]);
        // Unrelated text falls back deterministically to Lead (`lead`), not sticky `review`
        let default_route =
            route_bot_room_message(&en_room, &en_members, "history looks clean", &[]);
        assert_eq!(default_route.target_bot_ids, vec![lead]);
        assert!(!default_route.used_sticky_routing);

        // MentionsOnly still stays quiet without explicit `@`
        let mut mentions_only = room.clone();
        mentions_only.reply_mode = BotRoomReplyMode::MentionsOnly;
        assert!(
            route_bot_room_message(&mentions_only, &members, "小猫你评价下吧", &[])
                .target_bot_ids
                .is_empty()
        );
        assert!(
            route_bot_room_message(&mentions_only, &members, "hi，各位", &[])
                .target_bot_ids
                .is_empty()
        );

        // All mode also honors unambiguous leading bare-name addressing so
        // `"小猫你想个主题让 大Bot 写首诗"` wakes only `小猫`, while still
        // waking everyone on unaddressed / broadcast prompts.
        let mut all_room = room.clone();
        all_room.reply_mode = BotRoomReplyMode::All;
        let single_in_all =
            route_bot_room_message(&all_room, &members, "小猫你想个主题让 大Bot 写首诗", &[]);
        assert_eq!(single_in_all.target_bot_ids, vec![cat.clone()]);
        assert_eq!(
            preview_room_draft_audience(&all_room, &members, "小猫你想个主题让 大Bot 写首诗"),
            BotRoomDraftAudience::Mentioned {
                bot_ids: vec![cat.clone()],
            }
        );
        let broadcast_in_all = route_bot_room_message(&all_room, &members, "hi，各位", &[]);
        assert_eq!(
            broadcast_in_all.target_bot_ids,
            vec![cat.clone(), big.clone()]
        );

        // Space-collapsed bare names & @mentions match members whose names contain spaces.
        let compact_bare = route_bot_room_message(&all_room, &members, "我的大Bot写一首诗", &[]);
        assert_eq!(compact_bare.target_bot_ids, vec![big.clone()]);
        let handoff_with_space = extract_room_reply_handoff_mentions(
            "@我的大 Bot 轮到你了喵～就照这个主题写一首吧",
            &members,
            &cat,
        );
        assert_eq!(handoff_with_space, vec![big.clone()]);
        let handoff_compact = extract_room_reply_handoff_mentions(
            "@我的大Bot 轮到你了喵～就照这个主题写一首吧",
            &members,
            &cat,
        );
        assert_eq!(handoff_compact, vec![big.clone()]);

        // Quoted @mentions do not trigger handoffs.
        let quoted_only = extract_room_reply_handoff_mentions(
            "你可以输入 \"@我的大 Bot\" 或者 \u{201C}@我的大Bot\u{201D} 来测试。",
            &members,
            &cat,
        );
        assert!(quoted_only.is_empty());
        let _ = big;
    }

    #[test]
    fn cloud_assistant_members_require_explicit_mention_and_ignore_broadcasts() {
        let lead = BotId::new();
        let peer = BotId::new();
        let cloud = BotId::new();
        let mut room = BotRoomRecord {
            id: "room-cloud-guard".to_string(),
            group_id: None,
            title: "Mixed Team".to_string(),
            member_bot_ids: vec![lead.clone(), peer.clone(), cloud.clone()],
            member_refs: Vec::new(),
            lead_bot_id: lead.clone(),
            reply_mode: BotRoomReplyMode::All,
            last_addressed_bot_id: Some(lead.clone()),
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        let members = vec![
            BotRoomMember {
                bot_id: lead.clone(),
                slug: "eng-lead".to_string(),
                name: "Eng Lead".to_string(),
                is_cloud_assistant: false,
            },
            BotRoomMember {
                bot_id: peer.clone(),
                slug: "reviewer".to_string(),
                name: "Reviewer".to_string(),
                is_cloud_assistant: false,
            },
            BotRoomMember {
                bot_id: cloud.clone(),
                slug: "manus".to_string(),
                name: "Manus".to_string(),
                is_cloud_assistant: true,
            },
        ];

        // 1. ReplyMode::All unmentioned message MUST NOT leak to Cloud Assistant.
        let all_outcome =
            route_bot_room_message(&room, &members, "Let's review the release diff", &[]);
        assert_eq!(all_outcome.target_bot_ids, vec![lead.clone(), peer.clone()]);
        assert!(!all_outcome.target_bot_ids.contains(&cloud));

        // 2. `@everyone` MUST NOT include Cloud Assistant unless explicitly `@Manus`ed.
        let everyone = route_bot_room_message(&room, &members, "@everyone standup check-in", &[]);
        assert_eq!(everyone.target_bot_ids, vec![lead.clone(), peer.clone()]);

        // 3. Bare-name prefix MUST NOT wake Cloud Assistant (explicit `@` required).
        let bare = route_bot_room_message(&room, &members, "Manus check this", &[]);
        assert!(!bare.target_bot_ids.contains(&cloud));

        // 4. DefaultBot "the others" & natural broadcast MUST NOT include Cloud Assistant.
        room.reply_mode = BotRoomReplyMode::DefaultBot;
        let others = route_bot_room_message(&room, &members, "What do the others think?", &[]);
        assert_eq!(others.target_bot_ids, vec![peer.clone()]);
        let natural = route_bot_room_message(&room, &members, "hi，各位，一起看看这个方案", &[]);
        assert_eq!(natural.target_bot_ids, vec![lead.clone(), peer.clone()]);
        assert!(!natural.target_bot_ids.contains(&cloud));

        // 5. Explicit `@Manus` DOES route cleanly to the Cloud Assistant.
        let explicit =
            route_bot_room_message(&room, &members, "@Manus research Stripe webhooks", &[]);
        assert_eq!(explicit.target_bot_ids, vec![cloud.clone()]);
        assert_eq!(
            preview_room_draft_audience(&room, &members, "@Manus research Stripe webhooks"),
            BotRoomDraftAudience::Mentioned {
                bot_ids: vec![cloud],
            }
        );
    }
}
