//! Shared native read-only Markdown block renderer for mobile screens.
//!
//! Wraps `nsh_base::text_view` once with:
//! - emphasized autolink normalization (`**https://...**`)
//! - CJK emphasis preprocessing (`**中文**标点`)
//! - safe external link handling (only `http:`, `https:`, `mailto:`, `tel:`
//!   are handed to `open_url`; local paths and `vibex://` links never leak to
//!   the OS browser, and `.md` file previews can route local paths in-app)
//! - built-in touch-friendly Copy button on every fenced code block
//! - shared mobile `TextViewParts` typography, `font_scale` scaling, and
//!   compact code block styling for narrow screens and nested cards
//! - native text selection coordinated with the horizontal pager guard so
//!   dragging selection handles never fights pager swipes
//! - Markdown-aware collapsible excerpts that keep blank lines intact and
//!   close open fenced code blocks when collapsed.

use std::borrow::Cow;

use nsh_base::{
    TextViewPart, TextViewParts,
    text_view::{
        MarkdownOptions, Parser, TextViewCodeAction, TextViewElement, TextViewLinkPressEvent,
        TextViewLinks, TextViewSelectionEvent, text_view,
    },
};
use nsh_core::prelude::*;
use vibex_ui::markdown::MarkdownLinkKind;

use crate::{copy, screens::session, theme};

/// Classified destination of a Markdown link pressed inside mobile UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkdownLinkTarget {
    /// External URL safe to open via the platform (`http:`, `https:`, `mailto:`, `tel:`).
    External(String),
    /// Document-local fragment anchor (`#section`).
    Anchor(String),
    /// Workspace-relative path or `file://` URI with an optional target line.
    LocalPath { path: String, line: Option<u32> },
    /// Internal `vibex://...` deep link.
    VibexUri(String),
    /// Empty or disallowed scheme (for example `javascript:` or `data:`).
    Unsupported,
}

/// Built-in code block actions for mobile Markdown surfaces: a touch-friendly
/// Copy button floating over each fenced code block's top-right corner.
pub fn default_code_block_actions() -> Vec<TextViewCodeAction> {
    vec![TextViewCodeAction::new("copy").with_label(copy::text(
        "Copy code",
        "复制代码",
        "複製程式碼",
    ))]
}

/// Shared `nsh-base` `TextView` part styling for the mobile client.
///
/// Unifies narrow-screen code block padding, hairline borders, adaptive surface
/// contrast inside nested cards, mobile monospace typography
/// (`theme::TERMINAL_FONT_FAMILY`), and `font_scale` scaling across inline
/// code, fenced code blocks, and Markdown tables.
pub fn mobile_text_view_parts() -> TextViewParts {
    TextViewParts::new()
        .part(TextViewPart::Root, |s| s.gap(px(8.0)))
        .part(TextViewPart::List, |s| s.gap(px(3.0)))
        .part(TextViewPart::ListItemContent, |s| s.gap(px(4.0)))
        .part(TextViewPart::Code, |s| {
            let (fg, bg) = theme::inline_code_tint_adaptive();
            s.font_family(theme::TERMINAL_FONT_FAMILY)
                .text_size(px(theme::font_micro()))
                .text_color(fg)
                .bg(bg)
                .rounded(px(4.0))
                .px(px(4.0))
                .py(px(0.5))
        })
        .part(TextViewPart::Keyboard, |s| {
            s.font_family(theme::TERMINAL_FONT_FAMILY)
                .text_size(px(theme::font_micro()))
                .bg(theme::inline_code_bg_adaptive())
                .rounded(px(4.0))
        })
        .part(TextViewPart::CodeBlock, |s| {
            s.rounded(px(theme::RADIUS_CONTROL))
                .border_1()
                .border_color(theme::hairline_adaptive())
                .bg(theme::code_surface_adaptive())
        })
        .part(TextViewPart::CodeBlockHeader, |s| {
            s.top(px(5.0)).right(px(5.0))
        })
        .part(TextViewPart::CodeBlockCode, |s| {
            let code_size = theme::font_micro();
            s.font_family(theme::TERMINAL_FONT_FAMILY)
                .text_size(px(code_size))
                .line_height(px(code_size * 1.5))
                // Compact narrow-screen padding with right-edge clearance for
                // the floating top-right Copy button on touch screens.
                .pl(px(12.0))
                .pr(px(36.0))
                .py(px(10.0))
        })
        .part(TextViewPart::Table, |s| {
            let table_size = theme::font_caption();
            s.text_size(px(table_size))
                .line_height(theme::line_height_for(table_size))
        })
}

/// Installs [`mobile_text_view_parts`] and the shared inline reply card store
/// in the current `nsh` component tree so every descendant `TextView` inherits
/// unified mobile Markdown typography, code block styling, and inline `ui`
/// reply card state.
pub fn install_text_view_parts() {
    provide_context(mobile_text_view_parts());
    provide_context(crate::ui::reply_cards::MobileReplyCardStore::new());
}

/// Classifies a Markdown link destination, optionally resolving relative paths
/// against `base_file` (the workspace-relative path of the current `.md` file).
pub fn classify_markdown_link(url: &str, base_file: Option<&str>) -> MarkdownLinkTarget {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return MarkdownLinkTarget::Unsupported;
    }
    if trimmed.starts_with('#') {
        return MarkdownLinkTarget::Anchor(trimmed.to_owned());
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("vibex://") {
        return MarkdownLinkTarget::VibexUri(trimmed.to_owned());
    }
    if (lower.starts_with("mailto:") && trimmed.len() > "mailto:".len())
        || (lower.starts_with("tel:") && trimmed.len() > "tel:".len())
    {
        return MarkdownLinkTarget::External(trimmed.to_owned());
    }

    match vibex_ui::markdown::markdown_link_kind(trimmed) {
        MarkdownLinkKind::Web => MarkdownLinkTarget::External(trimmed.to_owned()),
        MarkdownLinkKind::Local => {
            let line = extract_markdown_link_line(trimmed);
            if vibex_ui::markdown::is_file_url(trimmed) {
                let decoded = vibex_ui::markdown::normalize_local_file_path(trimmed);
                if decoded.is_empty() {
                    MarkdownLinkTarget::Unsupported
                } else {
                    MarkdownLinkTarget::LocalPath {
                        path: decoded,
                        line,
                    }
                }
            } else {
                let base_dir = base_file
                    .map(vibex_ui::markdown::base_path_for_file)
                    .unwrap_or_default();
                match vibex_ui::markdown::resolve_workspace_path(&base_dir, trimmed) {
                    Some(path) => MarkdownLinkTarget::LocalPath { path, line },
                    None => MarkdownLinkTarget::Unsupported,
                }
            }
        }
        MarkdownLinkKind::Unsupported => MarkdownLinkTarget::Unsupported,
    }
}

/// Opens `url` through the platform only when it is a validated external link
/// (`http:`, `https:`, `mailto:`, `tel:`). Local paths, `vibex://` URIs,
/// `#anchors`, and disallowed schemes are ignored safely.
pub fn open_external_link_if_allowed(url: &str) -> bool {
    match classify_markdown_link(url, None) {
        MarkdownLinkTarget::External(external) => {
            drop(open_url(external));
            true
        }
        MarkdownLinkTarget::Anchor(_)
        | MarkdownLinkTarget::LocalPath { .. }
        | MarkdownLinkTarget::VibexUri(_)
        | MarkdownLinkTarget::Unsupported => false,
    }
}

fn extract_markdown_link_line(url: &str) -> Option<u32> {
    if let Some((_, fragment)) = url.split_once('#') {
        let frag = fragment.trim();
        let digits = frag
            .strip_prefix('L')
            .or_else(|| frag.strip_prefix('l'))
            .unwrap_or("")
            .split(['-', ','])
            .next()
            .unwrap_or("");
        if !digits.is_empty()
            && let Ok(line) = digits.parse::<u32>()
            && line > 0
        {
            return Some(line);
        }
    }

    let without_frag = url.split(['?', '#']).next().unwrap_or(url);
    let rest = vibex_ui::decode_file_uri_or_str(without_frag);
    let mut parts = rest.rsplit(':');
    let last = parts.next()?;
    let last_num = last.parse::<u32>().ok()?;
    if let Some(prev) = parts.next()
        && !prev.is_empty()
        && prev.bytes().all(|b| b.is_ascii_digit())
        && let Ok(line) = prev.parse::<u32>()
    {
        return (line > 0).then_some(line);
    }
    (last_num > 0).then_some(last_num)
}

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
/// safe external link opening, built-in code block copy buttons, inline `ui`
/// reply card rendering, CJK emphasis support, and pager-safe text selection.
pub fn reactive_block(
    content: impl Fn() -> String + 'static,
    font_size: f32,
    color: impl Fn() -> Hsla + Copy + 'static,
) -> TextViewElement {
    reactive_block_with_streaming(content, false, font_size, color)
}

/// Renders a live-streaming reactive Markdown block (for example an in-progress
/// Bot group room reply) so partial fenced ```` ```vibex-card <kind> ```` cards stay
/// in streaming state until finalized.
pub fn reactive_streaming_block(
    content: impl Fn() -> String + 'static,
    font_size: f32,
    color: impl Fn() -> Hsla + Copy + 'static,
) -> TextViewElement {
    reactive_block_with_streaming(content, true, font_size, color)
}

fn reactive_block_with_streaming(
    content: impl Fn() -> String + 'static,
    streaming: bool,
    font_size: f32,
    color: impl Fn() -> Hsla + Copy + 'static,
) -> TextViewElement {
    let selection = session::track_text_selection();
    let options = MarkdownOptions {
        streaming,
        ..MarkdownOptions::default()
    };
    text_view()
        .w_full()
        .min_w(px(0.0))
        .document(move || {
            let raw = content();
            if raw.trim().is_empty() {
                None
            } else {
                let prepared = prepare_markdown_streaming(&raw, streaming);
                let parsed = Parser::new().options(options).markdown(&prepared);
                Some(crate::ui::reply_cards::transform_document_reply_cards(
                    parsed, streaming,
                ))
            }
        })
        .options(move || MarkdownOptions {
            streaming,
            ..MarkdownOptions::default()
        })
        .links(TextViewLinks::Report)
        .code_block_actions(default_code_block_actions)
        .render_custom(crate::ui::reply_cards::render_mobile_reply_card_node)
        .selectable(true)
        .text_size(px(font_size))
        .line_height(theme::line_height_for(font_size))
        .text_color(color)
        .on_link_press(|event: &TextViewLinkPressEvent| {
            open_external_link_if_allowed(&event.url);
        })
        .on_selection_change(move |event: &TextViewSelectionEvent| {
            selection.set_active(!event.text.is_empty());
        })
}

/// Renders a static read-only Markdown block with consistent mobile sizing,
/// safe external link opening, built-in code block copy buttons, inline `ui`
/// reply card rendering, CJK emphasis support, and pager-safe text selection.
pub fn static_block(
    content: String,
    font_size: f32,
    color: impl Fn() -> Hsla + Copy + 'static,
) -> TextViewElement {
    static_block_with_link_handler(content, font_size, color, |url| {
        open_external_link_if_allowed(url);
    })
}

/// Renders a static read-only Markdown block with a caller-supplied link press
/// handler (for example in-app relative file navigation in `.md` file previews).
pub fn static_block_with_link_handler(
    content: String,
    font_size: f32,
    color: impl Fn() -> Hsla + Copy + 'static,
    on_link: impl Fn(&str) + 'static,
) -> TextViewElement {
    let selection = session::track_text_selection();
    let document = if content.trim().is_empty() {
        None
    } else {
        let prepared = prepare_markdown(&content);
        let parsed = Parser::new()
            .options(MarkdownOptions::default())
            .markdown(&prepared);
        Some(crate::ui::reply_cards::transform_document_reply_cards(
            parsed, false,
        ))
    };
    text_view()
        .w_full()
        .min_w(px(0.0))
        .document(document)
        .options(MarkdownOptions::default)
        .links(TextViewLinks::Report)
        .code_block_actions(default_code_block_actions)
        .render_custom(crate::ui::reply_cards::render_mobile_reply_card_node)
        .selectable(true)
        .text_size(px(font_size))
        .line_height(theme::line_height_for(font_size))
        .text_color(color)
        .on_link_press(move |event: &TextViewLinkPressEvent| {
            on_link(&event.url);
        })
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

    #[test]
    fn classify_markdown_link_distinguishes_external_local_vibex_and_unsafe_schemes() {
        assert_eq!(
            classify_markdown_link("https://vibex.dev/docs", None),
            MarkdownLinkTarget::External("https://vibex.dev/docs".to_owned())
        );
        assert_eq!(
            classify_markdown_link("mailto:hello@vibex.dev", None),
            MarkdownLinkTarget::External("mailto:hello@vibex.dev".to_owned())
        );
        assert_eq!(
            classify_markdown_link("#architecture", None),
            MarkdownLinkTarget::Anchor("#architecture".to_owned())
        );
        assert_eq!(
            classify_markdown_link("vibex://session/sess-1", None),
            MarkdownLinkTarget::VibexUri("vibex://session/sess-1".to_owned())
        );
        assert_eq!(
            classify_markdown_link(
                "../specs/README.md#L42-L50",
                Some("docs/architecture/baseline.md")
            ),
            MarkdownLinkTarget::LocalPath {
                path: "docs/specs/README.md".to_owned(),
                line: Some(42),
            }
        );
        assert_eq!(
            classify_markdown_link("file:///repo/src/lib.rs#L18", None),
            MarkdownLinkTarget::LocalPath {
                path: "/repo/src/lib.rs".to_owned(),
                line: Some(18),
            }
        );
        assert_eq!(
            classify_markdown_link(
                "file://localhost/repo/My%20Docs/%E6%96%87%E6%A1%A3.md#L10-L20",
                None
            ),
            MarkdownLinkTarget::LocalPath {
                path: "/repo/My Docs/文档.md".to_owned(),
                line: Some(10),
            }
        );
        assert_eq!(
            classify_markdown_link("file:///C:/Users/Alice/My%20File.rs:42:8", None),
            MarkdownLinkTarget::LocalPath {
                path: "C:/Users/Alice/My File.rs".to_owned(),
                line: Some(42),
            }
        );
        assert_eq!(
            classify_markdown_link("javascript:alert(1)", None),
            MarkdownLinkTarget::Unsupported
        );
        assert_eq!(
            classify_markdown_link("data:text/html,hi", None),
            MarkdownLinkTarget::Unsupported
        );
    }

    #[component]
    fn MarkdownCodeBlockCopyRoot() -> impl IntoElement {
        install_text_view_parts();
        view().size_full().child(static_block(
            "```rust\nfn hello() {}\n```".to_owned(),
            theme::font_body(),
            theme::foreground,
        ))
    }

    #[test]
    fn markdown_code_blocks_mount_copy_button_with_mobile_parts() {
        use nsh_engine::{EngineConfig, Root};
        use nsh_testing::Headless;

        let prev = copy::preference();
        copy::set_preference(copy::LanguagePreference::English);

        let mut config = EngineConfig::new(Root::of::<MarkdownCodeBlockCopyRoot>());
        config.viewport = nsh_core::geometry::Size::new(px(390.0), px(600.0));
        let mut app = Headless::start(config).unwrap();

        app.wait_for("fn hello() {}").unwrap();
        app.wait_for("role:button[Copy code]").unwrap();

        copy::set_preference(prev);
    }
}
