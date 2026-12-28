//! Framework-neutral session search normalization, range matching, and excerpts.

use std::ops::Range;

use crate::TimelineRow;

pub const SESSION_SEARCH_EXCERPT_MAX_CHARS: usize = 180;

pub fn session_search_row_text(row: &TimelineRow) -> String {
    let title = row.title.trim();
    let body = row.body.trim();
    match (title.is_empty(), body.is_empty(), title == body) {
        (true, true, _) => String::new(),
        (false, true, _) | (false, false, true) => title.to_string(),
        (true, false, _) => body.to_string(),
        (false, false, false) => format!("{title} {body}"),
    }
}

pub fn normalized_session_search_query(query: &str) -> String {
    query
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub fn session_search_match_ranges_with_limit(
    text: &str,
    query: &str,
    limit: usize,
) -> Vec<Range<usize>> {
    if text.is_empty() || query.is_empty() || limit == 0 {
        return Vec::new();
    }

    let folded_query = query.to_lowercase();
    if folded_query.is_empty() {
        return Vec::new();
    }

    // Case folding only moves offsets for cased characters, and most indexed
    // text is either ASCII or has no case at all (CJK). Searching in place
    // avoids copying the whole document plus a per-character offset map for
    // every document a scan touches.
    if text.is_ascii() && folded_query.is_ascii() {
        return ascii_case_insensitive_match_ranges(text, folded_query.as_bytes(), limit);
    }
    if !text.chars().any(char::is_uppercase) {
        return merge_session_search_ranges(
            text.match_indices(&folded_query)
                .take(limit)
                .map(|(start, matched)| start..start + matched.len()),
        );
    }

    session_search_folded_match_ranges(text, &folded_query, limit)
}

/// Byte ranges of the first `limit` case-insensitive occurrences of an ASCII
/// `folded_query` in an ASCII `text`.
pub fn ascii_case_insensitive_match_ranges(
    text: &str,
    folded_query: &[u8],
    limit: usize,
) -> Vec<Range<usize>> {
    let haystack = text.as_bytes();
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut index = 0;
    while ranges.len() < limit && index + folded_query.len() <= haystack.len() {
        if haystack[index..index + folded_query.len()].eq_ignore_ascii_case(folded_query) {
            ranges.push(index..index + folded_query.len());
            index += folded_query.len();
        } else {
            index += 1;
        }
    }
    ranges
}

pub fn merge_session_search_ranges(
    ranges: impl Iterator<Item = Range<usize>>,
) -> Vec<Range<usize>> {
    let mut merged: Vec<Range<usize>> = Vec::new();
    for next in ranges {
        if let Some(last) = merged.last_mut()
            && last.end >= next.start
        {
            last.end = last.end.max(next.end);
        } else {
            merged.push(next);
        }
    }
    merged
}

/// Folds the whole document before searching, for text where case folding can
/// change offsets. Only mixed-case non-ASCII documents reach this path.
pub fn session_search_folded_match_ranges(
    text: &str,
    folded_query: &str,
    limit: usize,
) -> Vec<Range<usize>> {
    let mut folded_text = String::new();
    let mut character_ranges = Vec::new();
    for (original_start, character) in text.char_indices() {
        let folded_start = folded_text.len();
        folded_text.extend(character.to_lowercase());
        character_ranges.push((
            folded_start..folded_text.len(),
            original_start..original_start + character.len_utf8(),
        ));
    }

    let mut ranges: Vec<Range<usize>> = Vec::new();
    for (folded_start, _) in folded_text.match_indices(folded_query).take(limit) {
        let folded_end = folded_start + folded_query.len();
        let first_character =
            character_ranges.partition_point(|(folded, _)| folded.end <= folded_start);
        let last_character =
            character_ranges.partition_point(|(folded, _)| folded.start < folded_end);
        if first_character >= character_ranges.len() || last_character == 0 {
            continue;
        }
        let next =
            character_ranges[first_character].1.start..character_ranges[last_character - 1].1.end;
        if let Some(last) = ranges.last_mut()
            && last.end >= next.start
        {
            last.end = last.end.max(next.end);
        } else {
            ranges.push(next);
        }
    }
    ranges
}

/// Every case-insensitive occurrence of `query` in `text`.
///
/// Shared with the code workbench, whose previews search their rendered text
/// with the folding the conversation's find already uses.
pub fn session_search_match_ranges(text: &str, query: &str) -> Vec<Range<usize>> {
    session_search_match_ranges_with_limit(text, query, usize::MAX)
}

/// Collapses whitespace runs without the intermediate word vector that
/// `split_whitespace().collect::<Vec<_>>().join(" ")` builds per document.
pub fn compact_session_search_text(text: &str) -> String {
    let mut compact = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !compact.is_empty() {
            compact.push(' ');
        }
        compact.push_str(word);
    }
    compact
}

pub fn session_search_excerpt(text: &str, normalized_query: &str) -> Option<String> {
    let compact = compact_session_search_text(text);
    if compact.is_empty() {
        return None;
    }
    let match_range = session_search_match_ranges_with_limit(&compact, normalized_query, 1)
        .into_iter()
        .next()?;
    let match_char = compact[..match_range.start].chars().count();
    let query_chars = compact[match_range].chars().count();
    let chars = compact.chars().collect::<Vec<_>>();
    let context = SESSION_SEARCH_EXCERPT_MAX_CHARS.saturating_sub(query_chars) / 2;
    let start = match_char.saturating_sub(context);
    let end = (match_char + query_chars + context).min(chars.len());
    let mut excerpt = chars[start..end].iter().collect::<String>();
    if start > 0 {
        excerpt.insert_str(0, "...");
    }
    if end < chars.len() {
        excerpt.push_str("...");
    }
    Some(excerpt)
}
