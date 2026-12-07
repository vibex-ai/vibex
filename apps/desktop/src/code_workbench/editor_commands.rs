//! Pure text editing, search, indentation, and Git gutter hunk helpers for the
//! code editor.

use std::ops::Range;

use regex::RegexBuilder;
use similar::{ChangeTag, TextDiff};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEditResult {
    pub content: String,
    pub selection: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorDiffHunkKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorDiffHunk {
    pub kind: EditorDiffHunkKind,
    /// 0-based line range in the current buffer (`start..end`, `end > start`
    /// for Added/Modified; `start..start+1` anchor line for Deleted).
    pub current_lines: Range<usize>,
    /// 0-based line range in the original (saved/HEAD) buffer.
    pub original_lines: Range<usize>,
}

fn line_comment_delimiters(language: Option<&str>) -> (&'static str, &'static str) {
    match language
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some(
            "python" | "ruby" | "bash" | "sh" | "zsh" | "yaml" | "toml" | "dockerfile" | "makefile"
            | "perl" | "r" | "elixir",
        ) => ("# ", ""),
        Some("sql" | "lua" | "haskell") => ("-- ", ""),
        Some("html" | "xml" | "svg" | "markdown" | "md") => ("<!-- ", " -->"),
        Some("css" | "scss" | "less") => ("/* ", " */"),
        _ => ("// ", ""),
    }
}

fn line_bounds_for_selection(text: &str, selection: Range<usize>) -> (usize, usize) {
    let len = text.len();
    let start = selection.start.min(len);
    let end = selection.end.min(len).max(start);

    let line_start = text[..start].rfind('\n').map_or(0, |idx| idx + 1);
    let effective_end = if end > start && text.as_bytes().get(end.saturating_sub(1)) == Some(&b'\n')
    {
        end.saturating_sub(1)
    } else {
        end
    };
    let line_end = text[effective_end..]
        .find('\n')
        .map_or(len, |rel| effective_end + rel);
    (line_start, line_end)
}

pub fn toggle_line_comment(
    text: &str,
    selection: Range<usize>,
    language: Option<&str>,
) -> TextEditResult {
    let (prefix, suffix) = line_comment_delimiters(language);
    let prefix_trimmed = prefix.trim_end();
    let suffix_trimmed = suffix.trim_start();
    let (block_start, block_end) = line_bounds_for_selection(text, selection.clone());
    let block = &text[block_start..block_end];
    let lines: Vec<&str> = block.split('\n').collect();

    let all_commented = lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .all(|line| {
            let trimmed = line.trim_start();
            trimmed.starts_with(prefix_trimmed)
                && (suffix_trimmed.is_empty() || trimmed.trim_end().ends_with(suffix_trimmed))
        })
        && lines.iter().any(|line| !line.trim().is_empty());

    let mut replaced =
        String::with_capacity(block.len() + lines.len() * (prefix.len() + suffix.len()));
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            replaced.push('\n');
        }
        if line.trim().is_empty() {
            replaced.push_str(line);
            continue;
        }
        let indent_len = line.len() - line.trim_start().len();
        let (indent, rest) = line.split_at(indent_len);
        if all_commented {
            let without_prefix = rest
                .strip_prefix(prefix)
                .or_else(|| rest.strip_prefix(prefix_trimmed))
                .unwrap_or(rest);
            let without_suffix = if suffix.is_empty() {
                without_prefix
            } else {
                without_prefix
                    .strip_suffix(suffix)
                    .or_else(|| without_prefix.trim_end().strip_suffix(suffix_trimmed))
                    .unwrap_or(without_prefix)
            };
            replaced.push_str(indent);
            replaced.push_str(without_suffix);
        } else {
            replaced.push_str(indent);
            replaced.push_str(prefix);
            replaced.push_str(rest);
            replaced.push_str(suffix);
        }
    }

    let mut content = String::with_capacity(text.len() - block.len() + replaced.len());
    content.push_str(&text[..block_start]);
    content.push_str(&replaced);
    content.push_str(&text[block_end..]);

    let new_end = block_start + replaced.len();
    let next_selection = if selection.start == selection.end {
        new_end..new_end
    } else {
        block_start..new_end
    };
    TextEditResult {
        content,
        selection: next_selection,
    }
}

pub fn move_lines(text: &str, selection: Range<usize>, up: bool) -> Option<TextEditResult> {
    let (block_start, block_end) = line_bounds_for_selection(text, selection.clone());
    let block = &text[block_start..block_end];
    if up {
        if block_start == 0 {
            return None;
        }
        let prev_end = block_start - 1;
        let prev_start = text[..prev_end].rfind('\n').map_or(0, |idx| idx + 1);
        let prev_line = &text[prev_start..prev_end];
        let mut content = String::with_capacity(text.len());
        content.push_str(&text[..prev_start]);
        content.push_str(block);
        content.push('\n');
        content.push_str(prev_line);
        content.push_str(&text[block_end..]);
        let delta = prev_line.len() + 1;
        let new_start = selection.start.saturating_sub(delta);
        let new_end = selection.end.saturating_sub(delta);
        Some(TextEditResult {
            content,
            selection: new_start..new_end,
        })
    } else {
        if block_end >= text.len() {
            return None;
        }
        let next_start = block_end + 1;
        let next_end = text[next_start..]
            .find('\n')
            .map_or(text.len(), |rel| next_start + rel);
        let next_line = &text[next_start..next_end];
        let mut content = String::with_capacity(text.len());
        content.push_str(&text[..block_start]);
        content.push_str(next_line);
        content.push('\n');
        content.push_str(block);
        content.push_str(&text[next_end..]);
        let delta = next_line.len() + 1;
        let new_start = (selection.start + delta).min(content.len());
        let new_end = (selection.end + delta).min(content.len());
        Some(TextEditResult {
            content,
            selection: new_start..new_end,
        })
    }
}

pub fn duplicate_lines(text: &str, selection: Range<usize>, up: bool) -> TextEditResult {
    let (block_start, block_end) = line_bounds_for_selection(text, selection.clone());
    let block = &text[block_start..block_end];
    let mut content = String::with_capacity(text.len() + block.len() + 1);
    content.push_str(&text[..block_start]);
    content.push_str(block);
    content.push('\n');
    content.push_str(block);
    content.push_str(&text[block_end..]);
    let next_selection = if up {
        selection
    } else {
        let delta = block.len() + 1;
        (selection.start + delta)..(selection.end + delta)
    };
    TextEditResult {
        content,
        selection: next_selection,
    }
}

pub fn delete_lines(text: &str, selection: Range<usize>) -> TextEditResult {
    let (block_start, block_end) = line_bounds_for_selection(text, selection);
    let (cut_start, cut_end) = if block_end < text.len() {
        (block_start, block_end + 1)
    } else if block_start > 0 {
        (block_start - 1, block_end)
    } else {
        (0, text.len())
    };
    let mut content = String::with_capacity(text.len().saturating_sub(cut_end - cut_start));
    content.push_str(&text[..cut_start]);
    content.push_str(&text[cut_end..]);
    let cursor = cut_start.min(content.len());
    TextEditResult {
        content,
        selection: cursor..cursor,
    }
}

/// Auto-detects indentation width (2 or 4) and whether hard tabs are used.
pub fn detect_indentation(text: &str) -> (usize, bool) {
    let mut tab_lines = 0usize;
    let mut space_lines = 0usize;
    let mut two_space_deltas = 0usize;
    let mut four_space_deltas = 0usize;
    let mut prev_spaces = 0usize;

    for line in text.lines().take(400) {
        if line.trim().is_empty() {
            continue;
        }
        if line.starts_with('\t') {
            tab_lines += 1;
            continue;
        }
        let spaces = line.bytes().take_while(|b| *b == b' ').count();
        if spaces > 0 {
            space_lines += 1;
            let delta = spaces.abs_diff(prev_spaces);
            if delta == 2 {
                two_space_deltas += 1;
            } else if delta == 4 {
                four_space_deltas += 1;
            }
        }
        prev_spaces = spaces;
    }

    if tab_lines > space_lines && tab_lines > 0 {
        return (4, true);
    }
    if two_space_deltas > four_space_deltas {
        (2, false)
    } else {
        (4, false)
    }
}

pub fn convert_indentation(text: &str, tab_size: usize, to_spaces: bool) -> String {
    let tab_size = tab_size.clamp(1, 8);
    let spaces_unit = " ".repeat(tab_size);
    let mut out = String::with_capacity(text.len());
    for (idx, line) in text.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let leading_len = line
            .bytes()
            .take_while(|b| *b == b' ' || *b == b'\t')
            .count();
        let (leading, rest) = line.split_at(leading_len);
        if to_spaces {
            for ch in leading.chars() {
                if ch == '\t' {
                    out.push_str(&spaces_unit);
                } else {
                    out.push(' ');
                }
            }
        } else {
            let mut col = 0usize;
            for ch in leading.chars() {
                if ch == '\t' {
                    col += tab_size - (col % tab_size);
                } else {
                    col += 1;
                }
            }
            for _ in 0..(col / tab_size) {
                out.push('\t');
            }
            for _ in 0..(col % tab_size) {
                out.push(' ');
            }
        }
        out.push_str(rest);
    }
    out
}

pub fn word_range_at_offset(text: &str, offset: usize) -> Option<Range<usize>> {
    let offset = offset.min(text.len());
    let is_word = |ch: char| ch.is_alphanumeric() || ch == '_';
    let mut start = offset;
    for (idx, ch) in text[..offset].char_indices().rev() {
        if is_word(ch) {
            start = idx;
        } else {
            break;
        }
    }
    let mut end = offset;
    for (rel, ch) in text[offset..].char_indices() {
        if is_word(ch) {
            end = offset + rel + ch.len_utf8();
        } else {
            break;
        }
    }
    (end > start).then_some(start..end)
}

pub fn find_next_occurrence(text: &str, needle: &str, after_offset: usize) -> Option<Range<usize>> {
    if needle.is_empty() {
        return None;
    }
    let search_from = after_offset.min(text.len());
    if let Some(rel) = text[search_from..].find(needle) {
        let start = search_from + rel;
        return Some(start..(start + needle.len()));
    }
    text[..search_from]
        .find(needle)
        .map(|start| start..(start + needle.len()))
}

pub fn find_all_occurrences(text: &str, needle: &str) -> Vec<Range<usize>> {
    if needle.is_empty() {
        return Vec::new();
    }
    let mut matches = Vec::new();
    let mut offset = 0usize;
    while let Some(rel) = text[offset..].find(needle) {
        let start = offset + rel;
        let end = start + needle.len();
        matches.push(start..end);
        offset = end.max(start + 1);
    }
    matches
}

pub fn compute_advanced_find_matches(
    text: &str,
    query: &str,
    case_sensitive: bool,
    whole_word: bool,
    use_regex: bool,
    selection_bounds: Option<Range<usize>>,
) -> Result<Vec<Range<usize>>, String> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let pattern = if use_regex {
        if whole_word {
            format!(r"\b(?:{query})\b")
        } else {
            query.to_string()
        }
    } else {
        let escaped = regex::escape(query);
        if whole_word {
            format!(r"\b{escaped}\b")
        } else {
            escaped
        }
    };
    let regex = RegexBuilder::new(&pattern)
        .case_insensitive(!case_sensitive)
        .multi_line(true)
        .size_limit(2 * 1024 * 1024)
        .build()
        .map_err(|error| error.to_string())?;

    let (slice_start, slice) = if let Some(bounds) = selection_bounds {
        let s = bounds.start.min(text.len());
        let e = bounds.end.min(text.len()).max(s);
        (s, &text[s..e])
    } else {
        (0, text)
    };

    let mut matches = Vec::new();
    for m in regex.find_iter(slice) {
        if matches.len() >= 10_000 {
            break;
        }
        if m.start() < m.end() {
            matches.push((slice_start + m.start())..(slice_start + m.end()));
        }
    }
    Ok(matches)
}

pub fn replace_all_matches(
    text: &str,
    query: &str,
    replacement: &str,
    case_sensitive: bool,
    whole_word: bool,
    use_regex: bool,
) -> Result<(String, usize), String> {
    let ranges =
        compute_advanced_find_matches(text, query, case_sensitive, whole_word, use_regex, None)?;
    if ranges.is_empty() {
        return Ok((text.to_string(), 0));
    }
    let mut output = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut count = 0usize;
    for range in ranges {
        if range.start < cursor || range.end > text.len() {
            continue;
        }
        output.push_str(&text[cursor..range.start]);
        output.push_str(replacement);
        cursor = range.end;
        count += 1;
    }
    output.push_str(&text[cursor..]);
    Ok((output, count))
}

pub fn compute_git_gutter_hunks(original: &str, current: &str) -> Vec<EditorDiffHunk> {
    if original == current {
        return Vec::new();
    }
    let orig_norm = if original.is_empty() || original.ends_with('\n') {
        std::borrow::Cow::Borrowed(original)
    } else {
        std::borrow::Cow::Owned(format!("{original}\n"))
    };
    let curr_norm = if current.is_empty() || current.ends_with('\n') {
        std::borrow::Cow::Borrowed(current)
    } else {
        std::borrow::Cow::Owned(format!("{current}\n"))
    };
    let diff = TextDiff::from_lines(orig_norm.as_ref(), curr_norm.as_ref());
    let mut hunks = Vec::new();
    let mut orig_line = 0usize;
    let mut curr_line = 0usize;

    let mut pending_del_start: Option<usize> = None;
    let mut pending_del_count = 0usize;
    let mut pending_ins_start: Option<usize> = None;
    let mut pending_ins_count = 0usize;

    let flush = |hunks: &mut Vec<EditorDiffHunk>,
                 del_start: &mut Option<usize>,
                 del_count: &mut usize,
                 ins_start: &mut Option<usize>,
                 ins_count: &mut usize,
                 curr_line: usize,
                 orig_line: usize| {
        if *del_count == 0 && *ins_count == 0 {
            return;
        }
        let orig_s = del_start.unwrap_or(orig_line);
        let curr_s = ins_start.unwrap_or(curr_line);
        let kind = match (*del_count > 0, *ins_count > 0) {
            (false, true) => EditorDiffHunkKind::Added,
            (true, true) => EditorDiffHunkKind::Modified,
            (true, false) => EditorDiffHunkKind::Deleted,
            (false, false) => unreachable!(),
        };
        let current_lines = if *ins_count > 0 {
            curr_s..(curr_s + *ins_count)
        } else {
            let anchor = curr_s.saturating_sub(1);
            anchor..(anchor + 1)
        };
        hunks.push(EditorDiffHunk {
            kind,
            current_lines,
            original_lines: orig_s..(orig_s + *del_count),
        });
        *del_start = None;
        *del_count = 0;
        *ins_start = None;
        *ins_count = 0;
    };

    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Equal => {
                flush(
                    &mut hunks,
                    &mut pending_del_start,
                    &mut pending_del_count,
                    &mut pending_ins_start,
                    &mut pending_ins_count,
                    curr_line,
                    orig_line,
                );
                orig_line += 1;
                curr_line += 1;
            }
            ChangeTag::Delete => {
                if pending_del_start.is_none() {
                    pending_del_start = Some(orig_line);
                }
                pending_del_count += 1;
                orig_line += 1;
            }
            ChangeTag::Insert => {
                if pending_ins_start.is_none() {
                    pending_ins_start = Some(curr_line);
                }
                pending_ins_count += 1;
                curr_line += 1;
            }
        }
    }
    flush(
        &mut hunks,
        &mut pending_del_start,
        &mut pending_del_count,
        &mut pending_ins_start,
        &mut pending_ins_count,
        curr_line,
        orig_line,
    );
    hunks
}

pub fn revert_diff_hunk(original: &str, current: &str, hunk: &EditorDiffHunk) -> String {
    let orig_lines: Vec<&str> = original.split('\n').collect();
    let curr_lines: Vec<&str> = current.split('\n').collect();
    let mut out: Vec<&str> = Vec::with_capacity(curr_lines.len());
    let (replace_start, replace_end) = match hunk.kind {
        EditorDiffHunkKind::Deleted => {
            let insert_at = (hunk.current_lines.start + 1).min(curr_lines.len());
            (insert_at, insert_at)
        }
        EditorDiffHunkKind::Added | EditorDiffHunkKind::Modified => (
            hunk.current_lines.start.min(curr_lines.len()),
            hunk.current_lines.end.min(curr_lines.len()),
        ),
    };
    out.extend_from_slice(&curr_lines[..replace_start]);
    let orig_s = hunk.original_lines.start.min(orig_lines.len());
    let orig_e = hunk.original_lines.end.min(orig_lines.len());
    out.extend_from_slice(&orig_lines[orig_s..orig_e]);
    out.extend_from_slice(&curr_lines[replace_end..]);
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_line_comment_adds_and_removes_prefix() {
        let result = toggle_line_comment("    let x = 1;\n    let y = 2;", 0..14, Some("rust"));
        assert_eq!(result.content, "    // let x = 1;\n    let y = 2;");
        let undone = toggle_line_comment(&result.content, 0..17, Some("rust"));
        assert_eq!(undone.content, "    let x = 1;\n    let y = 2;");
    }

    #[test]
    fn move_and_duplicate_and_delete_lines_work() {
        let moved = move_lines("one\ntwo\nthree", 4..7, true).expect("move up");
        assert_eq!(moved.content, "two\none\nthree");
        let dup = duplicate_lines("one\ntwo", 0..3, false);
        assert_eq!(dup.content, "one\none\ntwo");
        let deleted = delete_lines("one\ntwo\nthree", 4..7);
        assert_eq!(deleted.content, "one\nthree");
    }

    #[test]
    fn git_gutter_hunks_and_revert_roundtrip() {
        let orig = "a\nb\nc\nd";
        let curr = "a\nB\nc\nd\ne";
        let hunks = compute_git_gutter_hunks(orig, curr);
        assert_eq!(hunks.len(), 2);
        assert_eq!(hunks[0].kind, EditorDiffHunkKind::Modified);
        assert_eq!(hunks[1].kind, EditorDiffHunkKind::Added);
        let reverted = revert_diff_hunk(orig, curr, &hunks[0]);
        assert_eq!(reverted, "a\nb\nc\nd\ne");
    }
}
