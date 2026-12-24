//! Shared native read-only Markdown block renderer for mobile screens.
//!
//! Wraps `nsh_base::text_view` once with:
//! - emphasized autolink normalization (`**https://...**`)
//! - CJK emphasis preprocessing (`**中文**标点`)
//! - clickable external link handling (`TextViewLinks::Open`)
//! - native text selection coordinated with the horizontal pager guard so
//!   dragging selection handles never fights pager swipes
//! - Markdown-aware collapsible excerpts that keep blank lines intact and
//!   close open fenced code blocks when collapsed.

use std::borrow::Cow;

use nsh_base::text_view::{
    MarkdownOptions, TextViewElement, TextViewLinks, TextViewSelectionEvent, text_view,
};
use nsh_core::prelude::*;

use crate::{screens::session, theme};

/// Result of slicing a Markdown document for a collapsed card preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownExcerpt {
    /// Valid Markdown snippet safe to pass straight into [`prepare_markdown`].
    pub text: String,
    /// `true` when the original document was longer than the collapsed budget.
    pub truncated: bool,
    /// Total number of lines in the trimmed source document.
    pub total_lines: usize,
}

/// Normalizes autolinks and CJK emphasis delimiters before handing Markdown to
/// `nsh_base::text_view` or `MarkdownStream`.
pub fn prepare_markdown_streaming(raw: &str, streaming: bool) -> String {
    let normalized = vibex_ui::markdown::normalize_emphasized_autolinks(raw, streaming);
    match vibex_ui::markdown::prepare_cjk_emphasis(&normalized).text {
        Cow::Borrowed(_) => normalized,
        Cow::Owned(rewritten) => rewritten,
    }
}

/// Normalizes autolinks and CJK emphasis delimiters before handing settled
/// Markdown to `nsh_base::text_view`.
pub fn prepare_markdown(raw: &str) -> String {
    prepare_markdown_streaming(raw, false)
}

/// Strips a leading YAML frontmatter block (`---\nkey: value\n---`) when a
/// non-empty Markdown body follows it, so documents like `SKILL.md` do not
/// render frontmatter metadata as a CommonMark Setext heading.
pub fn strip_yaml_frontmatter(raw: &str) -> &str {
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let trimmed_leading = trimmed.trim_start_matches(['\r', '\n']);
    let Some(first_line_end) = trimmed_leading.find('\n') else {
        return raw;
    };
    let first_line = trimmed_leading[..first_line_end]
        .trim_end_matches('\r')
        .trim_end_matches([' ', '\t']);
    if first_line != "---" {
        return raw;
    }

    let rest = &trimmed_leading[first_line_end + 1..];
    let mut offset = 0usize;
    let mut saw_yaml_key = false;
    let mut first_inner = true;

    for segment in rest.split_inclusive('\n') {
        let line = segment.trim_end_matches(['\r', '\n']);
        let line_trimmed = line.trim_end_matches([' ', '\t']);
        if first_inner {
            first_inner = false;
            // Require a YAML mapping line immediately after `---` so a leading
            // thematic break (`---\n\n# Heading\n---`) is never treated as
            // frontmatter.
            if line_trimmed.is_empty()
                || line.starts_with([' ', '\t', '#'])
                || !line_trimmed.contains(':')
            {
                return raw;
            }
            saw_yaml_key = true;
            offset += segment.len();
            continue;
        }

        if line_trimmed == "---" || line_trimmed == "..." {
            if !saw_yaml_key {
                return raw;
            }
            let after = rest[offset + segment.len()..].trim_start_matches(['\r', '\n']);
            return if after.trim().is_empty() { raw } else { after };
        }
        offset += segment.len();
    }

    raw
}

/// Builds a Markdown-safe preview excerpt while preserving blank lines and
/// closing any unclosed fenced code block if the cut lands inside one.
pub fn preview_excerpt(markdown: &str, max_lines: usize, max_chars: usize) -> MarkdownExcerpt {
    let trimmed = trim_outer_blank_lines(markdown);
    if trimmed.is_empty() {
        return MarkdownExcerpt {
            text: String::new(),
            truncated: false,
            total_lines: 0,
        };
    }

    let lines: Vec<&str> = trimmed.lines().collect();
    let total_lines = lines.len();
    let max_lines = max_lines.max(1);
    let max_chars = max_chars.max(32);

    let mut kept: Vec<String> = Vec::new();
    let mut char_count = 0usize;
    let mut in_fence: Option<(char, usize)> = None;
    let mut truncated = false;

    for (idx, line) in lines.iter().enumerate() {
        let line_chars = line.chars().count();
        let added_chars = if kept.is_empty() {
            line_chars
        } else {
            line_chars + 1
        };

        if !kept.is_empty() && (kept.len() >= max_lines || char_count + added_chars > max_chars) {
            truncated = true;
            break;
        }

        if kept.is_empty() && line_chars > max_chars {
            kept.push(truncate_single_line(line, max_chars));
            truncated = true;
            // A truncated single line may still be followed by more lines; we
            // stop here and track fence state only if it wasn't truncated mid-line.
            if let Some(fence) = opening_fence(line) {
                in_fence = Some(fence);
            }
            break;
        }

        if let Some((fence_ch, fence_len)) = in_fence {
            if is_closing_fence(line, fence_ch, fence_len) {
                in_fence = None;
            }
        } else if let Some(fence) = opening_fence(line) {
            in_fence = Some(fence);
        }

        kept.push((*line).to_owned());
        char_count += added_chars;

        if idx + 1 == total_lines {
            break;
        }
    }

    if truncated {
        while kept.len() > 1 && kept.last().is_some_and(|line| line.trim().is_empty()) {
            kept.pop();
        }
        // Avoid leaving an orphaned ATX heading at the bottom of a collapsed preview.
        if in_fence.is_none()
            && kept.len() > 1
            && kept
                .last()
                .is_some_and(|line| is_atx_heading(line.trim_start()))
        {
            kept.pop();
            while kept.len() > 1 && kept.last().is_some_and(|line| line.trim().is_empty()) {
                kept.pop();
            }
        }
        if let Some((fence_ch, fence_len)) = in_fence {
            kept.push(std::iter::repeat_n(fence_ch, fence_len).collect());
        }
    }

    MarkdownExcerpt {
        text: kept.join("\n"),
        truncated,
        total_lines,
    }
}

/// Renders a reactive read-only Markdown block with consistent mobile sizing,
/// link opening, CJK emphasis support, and pager-safe text selection.
pub fn reactive_block(
    content: impl Fn() -> String + 'static,
    font_size: f32,
    color: impl Fn() -> Hsla + Copy + 'static,
) -> TextViewElement {
    let selection = session::track_text_selection();
    text_view()
        .w_full()
        .min_w(px(0.0))
        .markdown(move || {
            let raw = content();
            if raw.trim().is_empty() {
                None
            } else {
                Some(SharedString::from(prepare_markdown(&raw)))
            }
        })
        .options(MarkdownOptions::default)
        .links(TextViewLinks::Open)
        .selectable(true)
        .text_size(px(font_size))
        .line_height(theme::line_height_for(font_size))
        .text_color(color)
        .on_selection_change(move |event: &TextViewSelectionEvent| {
            selection.set_active(!event.text.is_empty());
        })
}

/// Renders a static read-only Markdown block with consistent mobile sizing,
/// link opening, CJK emphasis support, and pager-safe text selection.
pub fn static_block(
    content: String,
    font_size: f32,
    color: impl Fn() -> Hsla + Copy + 'static,
) -> TextViewElement {
    let selection = session::track_text_selection();
    let prepared = if content.trim().is_empty() {
        None
    } else {
        Some(SharedString::from(prepare_markdown(&content)))
    };
    text_view()
        .w_full()
        .min_w(px(0.0))
        .markdown(prepared)
        .options(MarkdownOptions::default)
        .links(TextViewLinks::Open)
        .selectable(true)
        .text_size(px(font_size))
        .line_height(theme::line_height_for(font_size))
        .text_color(color)
        .on_selection_change(move |event: &TextViewSelectionEvent| {
            selection.set_active(!event.text.is_empty());
        })
}

fn trim_outer_blank_lines(markdown: &str) -> &str {
    let lines: Vec<&str> = markdown.lines().collect();
    let Some(first) = lines.iter().position(|line| !line.trim().is_empty()) else {
        return "";
    };
    let last = lines
        .iter()
        .rposition(|line| !line.trim().is_empty())
        .unwrap_or(first);

    // Slice the original string directly so internal line breaks remain exact.
    let mut start_byte = 0usize;
    for line in &lines[..first] {
        start_byte += line.len();
        if markdown[start_byte..].starts_with("\r\n") {
            start_byte += 2;
        } else if markdown[start_byte..].starts_with('\n') {
            start_byte += 1;
        }
    }

    let mut end_byte = start_byte;
    for (offset, line) in lines[first..=last].iter().enumerate() {
        if offset > 0 {
            if markdown[end_byte..].starts_with("\r\n") {
                end_byte += 2;
            } else if markdown[end_byte..].starts_with('\n') {
                end_byte += 1;
            }
        }
        end_byte += line.len();
    }

    &markdown[start_byte..end_byte]
}

fn truncate_single_line(line: &str, max_chars: usize) -> String {
    let keep = max_chars.saturating_sub(1);
    let mut out = String::with_capacity(keep + 4);
    for ch in line.chars().take(keep) {
        out.push(ch);
    }
    while out.ends_with(' ') || out.ends_with('\t') {
        out.pop();
    }
    out.push('…');
    out
}

fn strip_up_to_three_spaces(line: &str) -> Option<&str> {
    let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
    if leading_spaces > 3 {
        None
    } else {
        Some(&line[leading_spaces..])
    }
}

fn opening_fence(line: &str) -> Option<(char, usize)> {
    let rest = strip_up_to_three_spaces(line)?;
    let first = rest.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = rest.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let info = &rest[count..];
    if first == '`' && info.contains('`') {
        return None;
    }
    Some((first, count))
}

fn is_closing_fence(line: &str, fence_ch: char, min_len: usize) -> bool {
    let Some(rest) = strip_up_to_three_spaces(line) else {
        return false;
    };
    let count = rest.chars().take_while(|&c| c == fence_ch).count();
    count >= min_len && rest[count..].trim().is_empty()
}

fn is_atx_heading(trimmed: &str) -> bool {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    (1..=6).contains(&hashes)
        && trimmed[hashes..]
            .chars()
            .next()
            .is_none_or(|c| c == ' ' || c == '\t')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_excerpt_preserves_blank_lines_for_short_markdown() {
        let doc = "\n# Rules\n\n- Keep replies concise\n- Verify `clippy`\n\n";
        let excerpt = preview_excerpt(doc, 10, 600);
        assert!(!excerpt.truncated);
        assert_eq!(excerpt.total_lines, 4);
        assert_eq!(
            excerpt.text,
            "# Rules\n\n- Keep replies concise\n- Verify `clippy`"
        );
    }

    #[test]
    fn preview_excerpt_closes_unclosed_code_fence_when_truncated() {
        let doc = "## Example\n\n```rust\nfn one() {}\nfn two() {}\nfn three() {}\n```\n\nTail";
        let excerpt = preview_excerpt(doc, 5, 600);
        assert!(excerpt.truncated);
        assert_eq!(excerpt.total_lines, 9);
        assert_eq!(
            excerpt.text,
            "## Example\n\n```rust\nfn one() {}\nfn two() {}\n```"
        );
    }

    #[test]
    fn preview_excerpt_drops_dangling_trailing_heading() {
        let doc = "Intro paragraph\n\n## Next Section\nLine under heading";
        let excerpt = preview_excerpt(doc, 3, 600);
        assert!(excerpt.truncated);
        assert_eq!(excerpt.text, "Intro paragraph");
    }

    #[test]
    fn preview_excerpt_truncates_single_overlong_cjk_line_safely() {
        let doc = "中文记忆内容".repeat(20);
        let excerpt = preview_excerpt(&doc, 6, 40);
        assert!(excerpt.truncated);
        assert!(excerpt.text.ends_with('…'));
        assert!(excerpt.text.chars().count() <= 40);
    }

    #[test]
    fn prepare_markdown_normalizes_autolinks_and_cjk_emphasis() {
        let prepared = prepare_markdown("**https://vibex.dev** 和 **重要**：测试");
        assert!(prepared.contains("https://vibex.dev"));
        assert!(prepared.contains("重要"));
    }

    #[test]
    fn strip_yaml_frontmatter_removes_skill_header_when_body_follows() {
        let doc = "---\nname: gpui-kit\ndescription: Desktop UI guide\n---\n\n# Usage\n\n- Run `cargo clippy`";
        assert_eq!(
            strip_yaml_frontmatter(doc),
            "# Usage\n\n- Run `cargo clippy`"
        );
    }

    #[test]
    fn strip_yaml_frontmatter_keeps_thematic_break_and_frontmatter_only_docs() {
        let thematic_break = "---\n\n# Section\n\n---";
        assert_eq!(strip_yaml_frontmatter(thematic_break), thematic_break);

        let only_frontmatter = "---\nname: solo\n---\n";
        assert_eq!(strip_yaml_frontmatter(only_frontmatter), only_frontmatter);
    }
}
