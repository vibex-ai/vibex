//! Markdown projections shared by the GPUI clients.
//!
//! Rendering belongs to gpui-component's text view; what both clients need on
//! top of it is the same reading of a Markdown source — a plain-text
//! projection for previews and labels, the resource destinations it names, and
//! the workspace-path resolution a click on one of them needs.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::OnceLock;

use ::markdown::mdast;
use regex::Regex;

/// Noncharacter inserted beside CJK-blocked `*` or `~` delimiter runs before
/// running a strict CommonMark parser so it classifies the boundary like the
/// CJK-friendly CommonMark amendment (`commonmark-spec#650`).
pub const CJK_EMPHASIS_MARK: char = '\u{FDD0}';

/// A single delimiter replacement made by [`prepare_cjk_emphasis`], recording
/// both its original byte span and its rewritten byte span so source ranges
/// from a renderer can be mapped back to the raw Markdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownSourceEdit {
    pub original: Range<usize>,
    pub rewritten: Range<usize>,
}

/// Markdown prepared for strict CommonMark renderers (such as `gpui-base`'s
/// `TextView`) that do not implement the CJK-friendly emphasis amendment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedMarkdown<'a> {
    pub text: Cow<'a, str>,
    pub edits: Vec<MarkdownSourceEdit>,
}

/// Insert [`CJK_EMPHASIS_MARK`] beside `*` and `~` delimiter runs that the
/// CJK-friendly CommonMark amendment allows to open or close where strict
/// CommonMark does not, returning the marked text and the sorted byte offsets
/// in `source` where each mark was inserted.
pub fn mark_cjk_emphasis(source: &str) -> (Cow<'_, str>, Vec<usize>) {
    let (marked, marks, _) = mark_cjk_emphasis_runs(source);
    (marked, marks)
}

/// Map a byte offset in a string returned by [`mark_cjk_emphasis`] back to its
/// corresponding byte offset in the original source.
pub fn unmap_cjk_marked_offset(marks: &[usize], marked_offset: usize) -> usize {
    if marks.is_empty() {
        return marked_offset;
    }
    let mark_len = CJK_EMPHASIS_MARK.len_utf8();
    let mut lo = 0usize;
    let mut hi = marks.len();
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let mark_start = marks[mid] + mid * mark_len;
        if mark_start <= marked_offset {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if lo == 0 {
        return marked_offset;
    }
    let prev = lo - 1;
    let prev_start = marks[prev] + prev * mark_len;
    let prev_end = prev_start + mark_len;
    if marked_offset < prev_end {
        marks[prev]
    } else {
        marked_offset - lo * mark_len
    }
}

/// Rewrite only the `*`, `**`, `~`, and `~~` spans blocked by CommonMark's
/// strict flanking rule beside CJK text or punctuation into equivalent inline
/// HTML formatting tags (`<em>`, `<strong>`, `<del>`).
///
/// Code spans, fenced code blocks, links, escaped delimiters, and text without
/// CJK-blocked runs are left untouched and returned borrowed with zero edits.
pub fn prepare_cjk_emphasis(source: &str) -> PreparedMarkdown<'_> {
    let (marked, marks, marked_runs) = mark_cjk_emphasis_runs(source);
    if marks.is_empty() {
        return PreparedMarkdown {
            text: Cow::Borrowed(source),
            edits: Vec::new(),
        };
    }

    let Some(Ok(root)) = parse_gfm_mdast(&marked) else {
        return PreparedMarkdown {
            text: Cow::Borrowed(source),
            edits: Vec::new(),
        };
    };

    let mut replacements = Vec::new();
    collect_cjk_delimiter_replacements(&root, source, &marks, &marked_runs, &mut replacements);
    if replacements.is_empty() {
        return PreparedMarkdown {
            text: Cow::Borrowed(source),
            edits: Vec::new(),
        };
    }

    replacements.sort_by_key(|(range, _)| (range.start, range.end));

    let extra_bytes: usize = replacements
        .iter()
        .map(|(range, tag)| tag.len().saturating_sub(range.len()))
        .sum();
    let mut out = String::with_capacity(source.len() + extra_bytes);
    let mut edits = Vec::with_capacity(replacements.len());
    let mut cursor = 0usize;

    for (range, tag) in replacements {
        if range.start < cursor
            || range.end > source.len()
            || !source.is_char_boundary(range.start)
            || !source.is_char_boundary(range.end)
        {
            continue;
        }
        out.push_str(&source[cursor..range.start]);
        let rewritten_start = out.len();
        out.push_str(tag);
        let rewritten_end = out.len();
        edits.push(MarkdownSourceEdit {
            original: range.clone(),
            rewritten: rewritten_start..rewritten_end,
        });
        cursor = range.end;
    }

    if edits.is_empty() {
        return PreparedMarkdown {
            text: Cow::Borrowed(source),
            edits,
        };
    }

    out.push_str(&source[cursor..]);
    PreparedMarkdown {
        text: Cow::Owned(out),
        edits,
    }
}

/// Map a byte range in text returned by [`prepare_cjk_emphasis`] back to the
/// corresponding byte range in the original Markdown source.
pub fn map_prepared_source_range(
    edits: &[MarkdownSourceEdit],
    range: Range<usize>,
) -> Range<usize> {
    if edits.is_empty() {
        return range;
    }
    let start = map_prepared_offset(edits, range.start, false);
    let end = map_prepared_offset(edits, range.end, true).max(start);
    start..end
}

/// Map a byte range in the original Markdown source forward to the
/// corresponding byte range in text returned by [`prepare_cjk_emphasis`].
pub fn map_raw_source_range_to_prepared(
    edits: &[MarkdownSourceEdit],
    range: Range<usize>,
) -> Range<usize> {
    if edits.is_empty() {
        return range;
    }
    let start = map_raw_offset(edits, range.start, false);
    let end = map_raw_offset(edits, range.end, true).max(start);
    start..end
}

/// The longest prefix of `value` that fits in `max_bytes` without splitting a
/// character.
pub fn utf8_prefix(value: &str, max_bytes: usize) -> &str {
    let mut end = value.len().min(max_bytes);
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

/// The directory a document's relative destinations resolve against.
pub fn base_path_for_file(path: &str) -> String {
    std::path::Path::new(path)
        .parent()
        .map(|parent| normalize_base_path(&parent.to_string_lossy()))
        .unwrap_or_default()
}

/// Escape `text` so a Markdown parser renders it literally.
///
/// User-authored message bodies are shown as written, not interpreted. Every
/// ASCII punctuation character is escapable in CommonMark, and escaping all of
/// them is what keeps a line that happens to start with `#`, `>` or `-`, or a
/// word wrapped in `*`, from turning into a block or inline construct.
///
/// A newline in the source is a Markdown soft break, which a rendered paragraph
/// is free to fold into a space; the writer's own line breaks are kept by
/// ending every line with the two trailing spaces that make it a hard break.
pub fn escape_markdown_literal(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_ascii_punctuation() {
            escaped.push('\\');
        }
        if character == '\n' {
            escaped.push_str("  ");
        }
        escaped.push(character);
    }
    escaped
}

/// The plain text a Markdown source projects to.
///
/// This is the projection the timeline wants for previews, labels and search
/// excerpts: block text in reading order, one line per block, markup removed.
pub fn plain_text(source: &str) -> String {
    let (marked, marks) = mark_cjk_emphasis(source);
    let mut output = String::new();
    match parse_gfm_mdast(&marked) {
        Some(Ok(root)) => append_plain(&root, &mut output),
        // A source the parser rejects is still text the reader typed.
        _ => output.push_str(source),
    }
    if !marks.is_empty() && output.contains(CJK_EMPHASIS_MARK) {
        output = output.replace(CJK_EMPHASIS_MARK, "");
    }
    output.trim_end().to_string()
}

/// One resource a Markdown source points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownResource {
    /// The destination exactly as written in the source.
    pub url: String,
    /// Whether the resource came from an image rather than a link.
    pub image: bool,
}

/// Every link and image destination a source names, in document order.
///
/// Reference-style links are resolved through the document's definitions.
pub fn resources(source: &str) -> Vec<MarkdownResource> {
    let Ok(root) = ::markdown::to_mdast(source, &::markdown::ParseOptions::gfm()) else {
        return Vec::new();
    };
    let mut definitions = BTreeMap::new();
    collect_definitions(&root, &mut definitions);
    let mut resources = Vec::new();
    collect_resources(&root, &definitions, &mut resources);
    resources
}

/// One link in a Markdown document together with the source byte range of its
/// visible label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownLinkSpan {
    /// The resolved link destination.
    pub url: String,
    /// UTF-8 byte range in the Markdown source covering the link's visible text.
    pub visible_range: std::ops::Range<usize>,
}

/// Every link in a Markdown source with the UTF-8 byte span of its visible text,
/// in document order.
pub fn link_spans(source: &str) -> Vec<MarkdownLinkSpan> {
    let Ok(root) = ::markdown::to_mdast(source, &::markdown::ParseOptions::gfm()) else {
        return Vec::new();
    };
    let mut definitions = BTreeMap::new();
    collect_definitions(&root, &mut definitions);
    let mut spans = Vec::new();
    collect_link_spans(source, &root, &definitions, &mut spans);
    spans
}

/// Normalize a workspace path written as a link destination.
///
/// Returns the path relative to the workspace root, or `None` when the
/// destination is not a workspace path: an external URL, a fragment, a data
/// URL, or something that walks out of the workspace.
pub fn resolve_workspace_path(base_path: &str, source: &str) -> Option<String> {
    if source.is_empty() || source.starts_with("//") || source.contains('\0') {
        return None;
    }
    let source = source.split(['?', '#']).next().unwrap_or(source);
    let source = strip_editor_location(source);
    let mut segments = if source.starts_with('/') {
        Vec::new()
    } else {
        normalize_base_path(base_path)
            .split('/')
            .filter(|segment| !segment.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    for segment in source.trim_start_matches('/').replace('\\', "/").split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            segment if segment.contains(':') => return None,
            segment => segments.push(segment.to_string()),
        }
    }
    (!segments.is_empty()).then(|| segments.join("/"))
}

/// What a rendered Markdown link destination names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkdownLinkKind {
    /// A page an embedded or system browser opens.
    Web,
    /// A file this client reads from disk.
    Local,
    /// A scheme with no handler here (`mailto:`, `asset:`, `data:`, ...).
    Unsupported,
}

/// Classify a Markdown link destination.
///
/// The URL parser must not be asked blindly: a Windows drive path such as
/// `C:\work\a.md` parses as a URL whose scheme is the drive letter, and a bare
/// filename with an editor line suffix such as `cancellation.rs:42` parses as a
/// URL with RFC 3986 scheme `cancellation.rs` (since `.` is allowed in URI
/// schemes). A `file:` URL, a drive-letter path, and a bare local filename with
/// a `:line` / `:line-end` / `:line:col` suffix are local; `http`/`https` are
/// web; and every other parseable scheme is unsupported.
pub fn markdown_link_kind(destination: &str) -> MarkdownLinkKind {
    let destination = destination.trim();
    if destination.is_empty() || destination.starts_with('#') {
        return MarkdownLinkKind::Unsupported;
    }
    if is_file_url(destination) || is_windows_drive_path(destination) {
        return MarkdownLinkKind::Local;
    }
    match url::Url::parse(destination) {
        Ok(parsed) if matches!(parsed.scheme(), "http" | "https") => MarkdownLinkKind::Web,
        Ok(_) if is_bare_local_file_with_line_location(destination) => MarkdownLinkKind::Local,
        Ok(_) => MarkdownLinkKind::Unsupported,
        Err(_) => MarkdownLinkKind::Local,
    }
}

/// Whether `destination` is a bare single-segment local filename followed by a
/// `:line`, `:line-end` / `:line–end`, or `:line:col` editor location suffix
/// (such as `cancellation.rs:42`, `Cargo.toml:10-24`, `app.rs:12:4`, or
/// `Makefile:15`) that `url::Url::parse` mistakes for an RFC 3986 URI scheme.
///
/// Real opaque URI schemes with numeric tails (such as `tel:555-1234`,
/// `sms:10086`, `javascript:1`, `mailto:123`, `data:123`) and hierarchical URIs
/// (`ftp://host:21`, `asset://localhost/a.png`) return `false`.
fn is_bare_local_file_with_line_location(destination: &str) -> bool {
    let before_query = destination.split(['?', '#']).next().unwrap_or(destination);
    let (base, range) = crate::file_preview::parse_file_target_with_range(before_query);
    if range.is_none() || base.is_empty() || base.contains(':') {
        return false;
    }
    looks_like_bare_local_filename(&base)
}

fn looks_like_bare_local_filename(name: &str) -> bool {
    if matches!(
        name,
        "Makefile"
            | "Dockerfile"
            | "Containerfile"
            | "Gemfile"
            | "Rakefile"
            | "Justfile"
            | "Procfile"
            | "Vagrantfile"
            | "Brewfile"
            | "LICENSE"
            | "README"
            | "CHANGELOG"
    ) {
        return true;
    }
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && !stem.starts_with('.')
        && !stem.ends_with('.')
        && !ext.is_empty()
        && ext.len() <= 12
        && ext
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'+')
        && ext.bytes().any(|byte| byte.is_ascii_alphabetic())
}

/// Whether `destination` starts with the `file:` scheme.
pub fn is_file_url(destination: &str) -> bool {
    destination
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:"))
}

/// Whether `destination` is an absolute Windows path such as `C:\work\a.md`.
///
/// The test is lexical and host-independent, so a client can recognise the
/// shape everywhere and route it to the platform path resolver instead of the
/// URL parser. A POSIX spelling of the same path keeps a leading `/` before
/// the drive (`/C:/work/a.md`), which a shell such as Git Bash produces; both
/// name the drive.
pub fn is_windows_drive_path(destination: &str) -> bool {
    let destination = destination.trim();
    let bytes = destination.as_bytes();
    let drive = if bytes.first() == Some(&b'/') {
        &bytes[1..]
    } else {
        bytes
    };
    drive.len() >= 3
        && drive[0].is_ascii_alphabetic()
        && drive[1] == b':'
        && matches!(drive[2], b'\\' | b'/')
}

/// The platform path a local Markdown destination names.
///
/// An editor location (`:line` or `:line:column`) belongs to the click, not to
/// the file, and a Windows path written from a POSIX shell keeps a leading `/`
/// before its drive. Both are removed here so the platform path resolver sees
/// the path the filesystem actually has.
pub fn local_file_path(destination: &str) -> String {
    let destination = destination.trim();
    let path = destination.split(['?', '#']).next().unwrap_or(destination);
    let path = strip_editor_location(path);
    if is_windows_drive_path(path) {
        path.trim_start_matches('/').to_string()
    } else {
        path.to_string()
    }
}

/// Normalize a local file link or `file://` URI into a decoded filesystem path.
///
/// Handles:
/// - `file:///C:/Users/...#L10-L20` and `file://C:/Users/...`
/// - `file://localhost/C:/...` and POSIX `file:///path/...`
/// - Percent-encoded spaces, CJK, and special UTF-8 bytes
/// - Fragment anchors (`#L10`, `#L10-L20`), query strings (`?...`), and
///   editor locations (`:12`, `:12:4`)
/// - Leading `/` before a Windows drive letter (`/C:/...` -> `C:/...`)
pub fn normalize_local_file_path(destination: &str) -> String {
    let trimmed = destination.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let decoded = if is_file_url(trimmed) {
        vibex_core::local_path_string_from_file_uri(trimmed).unwrap_or_default()
    } else {
        let before_fragment = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
        if before_fragment.contains('%') {
            percent_encoding::percent_decode_str(before_fragment)
                .decode_utf8_lossy()
                .into_owned()
        } else {
            before_fragment.to_string()
        }
    };

    let stripped = strip_editor_location(decoded.trim());
    if is_windows_drive_path(stripped) {
        stripped.trim_start_matches('/').to_string()
    } else {
        stripped.to_string()
    }
}

/// Rewrite bare `http://` / `https://` URLs wrapped in emphasis delimiters
/// (`**https://...**`, `***https://...***`, `__https://...__`, etc.) into
/// explicit Markdown links so GFM autolink literals do not swallow the closing
/// emphasis markers and any immediately following non-URL text (such as CJK
/// prose or parenthetical notes).
///
/// Fenced code blocks, inline code spans, existing Markdown links/images, and
/// `<https://...>` angle autolinks are left completely untouched. When
/// `streaming` is true, an unclosed or half-closed trailing emphasis delimiter
/// at the end of a line is left untouched until it closes.
pub fn normalize_emphasized_autolinks(markdown: &str, streaming: bool) -> String {
    if markdown.is_empty()
        || (!markdown.contains("http://") && !markdown.contains("https://"))
        || (!markdown.contains('*') && !markdown.contains('_'))
    {
        return markdown.to_string();
    }

    let mut out = String::with_capacity(markdown.len() + 32);
    let mut modified = false;
    let mut in_fence: Option<(u8, usize)> = None;
    let mut line_start = 0usize;

    while line_start < markdown.len() {
        let line_end = markdown[line_start..]
            .find('\n')
            .map(|rel| line_start + rel + 1)
            .unwrap_or(markdown.len());
        let line = &markdown[line_start..line_end];
        let trimmed_start = line.trim_start_matches([' ', '\t']);

        if let Some((fence_ch, fence_len)) = in_fence {
            out.push_str(line);
            if is_closing_markdown_fence(trimmed_start, fence_ch, fence_len) {
                in_fence = None;
            }
            line_start = line_end;
            continue;
        }
        if let Some(fence) = opening_markdown_fence(trimmed_start) {
            in_fence = Some(fence);
            out.push_str(line);
            line_start = line_end;
            continue;
        }

        let is_last_line = line_end == markdown.len();
        if normalize_emphasized_autolinks_line(line, streaming && is_last_line, &mut out) {
            modified = true;
        }
        line_start = line_end;
    }

    if modified { out } else { markdown.to_string() }
}

fn opening_markdown_fence(trimmed_start: &str) -> Option<(u8, usize)> {
    let first = *trimmed_start.as_bytes().first()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let count = trimmed_start
        .bytes()
        .take_while(|&byte| byte == first)
        .count();
    if count < 3 {
        return None;
    }
    if first == b'`' && trimmed_start[count..].contains('`') {
        return None;
    }
    Some((first, count))
}

fn is_closing_markdown_fence(trimmed_start: &str, fence_ch: u8, fence_len: usize) -> bool {
    let count = trimmed_start
        .bytes()
        .take_while(|&byte| byte == fence_ch)
        .count();
    count >= fence_len && trimmed_start[count..].trim().is_empty()
}

fn normalize_emphasized_autolinks_line(line: &str, streaming_tail: bool, out: &mut String) -> bool {
    let bytes = line.as_bytes();
    let mut pos = 0usize;
    let mut modified = false;
    let mut open_delims: Vec<(u8, usize)> = Vec::new();

    while pos < bytes.len() {
        match bytes[pos] {
            b'\\' if pos + 1 < bytes.len() && bytes[pos + 1].is_ascii_punctuation() => {
                out.push_str(&line[pos..pos + 2]);
                pos += 2;
            }
            b'`' => {
                let tick_len = bytes[pos..].iter().take_while(|&&b| b == b'`').count();
                let mut end = pos + tick_len;
                let mut closed = false;
                while end < bytes.len() {
                    if bytes[end] == b'`' {
                        let run = bytes[end..].iter().take_while(|&&b| b == b'`').count();
                        if run == tick_len {
                            end += run;
                            closed = true;
                            break;
                        }
                        end += run;
                    } else {
                        end += 1;
                    }
                }
                if !closed {
                    end = bytes.len();
                }
                out.push_str(&line[pos..end]);
                pos = end;
            }
            b'!' if pos + 1 < bytes.len() && bytes[pos + 1] == b'[' => {
                if let Some(end) = skip_existing_markdown_link(line, pos + 1) {
                    out.push_str(&line[pos..end]);
                    pos = end;
                    continue;
                }
                out.push('!');
                pos += 1;
            }
            b'[' => {
                if let Some(end) = skip_existing_markdown_link(line, pos) {
                    out.push_str(&line[pos..end]);
                    pos = end;
                    continue;
                }
                out.push('[');
                pos += 1;
            }
            b'<' => {
                if let Some(end) = skip_existing_angle_autolink(line, pos) {
                    out.push_str(&line[pos..end]);
                    pos = end;
                    continue;
                }
                out.push('<');
                pos += 1;
            }
            b'*' | b'_' => {
                let delim = bytes[pos];
                let run_len = bytes[pos..].iter().take_while(|&&b| b == delim).count();
                let after_open = pos + run_len;
                let (can_open, can_close) =
                    emphasis_delimiter_flanking(line, pos, after_open, delim);
                if can_open
                    && let Some(wrapped) =
                        match_wrapped_autolink(line, after_open, delim, run_len, streaming_tail)
                {
                    let matched_len = run_len.min(wrapped.close_run);
                    let url = &line[after_open..wrapped.url_end];
                    let trailing = &line[wrapped.url_end..wrapped.close_start];
                    for _ in 0..(run_len - matched_len) {
                        out.push(delim as char);
                    }
                    if trailing.is_empty() {
                        out.push('[');
                        for _ in 0..matched_len {
                            out.push(delim as char);
                        }
                        push_escaped_url_label(out, url);
                        for _ in 0..matched_len {
                            out.push(delim as char);
                        }
                        out.push_str("](");
                        push_markdown_link_dest(out, url);
                        out.push(')');
                    } else {
                        for _ in 0..matched_len {
                            out.push(delim as char);
                        }
                        out.push('[');
                        push_escaped_url_label(out, url);
                        out.push_str("](");
                        push_markdown_link_dest(out, url);
                        out.push(')');
                        out.push_str(trailing);
                        for _ in 0..matched_len {
                            out.push(delim as char);
                        }
                    }
                    if run_len > matched_len {
                        open_delims.push((delim, run_len - matched_len));
                    }
                    pos = wrapped.close_start + matched_len;
                    modified = true;
                    continue;
                }
                update_open_emphasis_stack(&mut open_delims, delim, run_len, can_open, can_close);
                out.push_str(&line[pos..after_open]);
                pos = after_open;
            }
            b'h' if starts_with_http_scheme(&line[pos..])
                && !open_delims.is_empty()
                && is_url_start_boundary(line, pos) =>
            {
                if let Some(url_end) =
                    match_autolink_before_closing_emphasis(line, pos, &open_delims, streaming_tail)
                {
                    let url = &line[pos..url_end];
                    out.push('[');
                    push_escaped_url_label(out, url);
                    out.push_str("](");
                    push_markdown_link_dest(out, url);
                    out.push(')');
                    pos = url_end;
                    modified = true;
                    continue;
                }
                out.push('h');
                pos += 1;
            }
            _ => {
                let ch = line[pos..].chars().next().unwrap();
                out.push(ch);
                pos += ch.len_utf8();
            }
        }
    }

    modified
}

fn emphasis_delimiter_flanking(line: &str, start: usize, end: usize, delim: u8) -> (bool, bool) {
    let before = line[..start].chars().next_back();
    let after = line[end..].chars().next();
    let before_ws = before.is_none_or(char::is_whitespace);
    let after_ws = after.is_none_or(char::is_whitespace);
    let before_punct = before.is_some_and(is_commonmark_punctuation);
    let after_punct = after.is_some_and(is_commonmark_punctuation);

    let left_flanking = !after_ws && (!after_punct || before_ws || before_punct);
    let right_flanking = !before_ws && (!before_punct || after_ws || after_punct);

    if delim == b'_' {
        let can_open = left_flanking && (!right_flanking || before_punct);
        let can_close = right_flanking && (!left_flanking || after_punct);
        (can_open, can_close)
    } else {
        (left_flanking, right_flanking)
    }
}

fn update_open_emphasis_stack(
    open_delims: &mut Vec<(u8, usize)>,
    delim: u8,
    mut run_len: usize,
    can_open: bool,
    can_close: bool,
) {
    if can_close {
        while run_len > 0 {
            let Some(idx) = open_delims.iter().rposition(|&(d, _)| d == delim) else {
                break;
            };
            let open_len = open_delims[idx].1;
            if open_len <= run_len {
                run_len -= open_len;
                open_delims.truncate(idx);
            } else {
                open_delims[idx].1 -= run_len;
                open_delims.truncate(idx + 1);
                run_len = 0;
            }
        }
    }
    if run_len > 0 && can_open {
        open_delims.push((delim, run_len));
    }
}

fn starts_with_http_scheme(slice: &str) -> bool {
    slice.starts_with("https://") || slice.starts_with("http://")
}

fn is_url_start_boundary(line: &str, pos: usize) -> bool {
    if pos == 0 {
        return true;
    }
    let Some(prev) = line[..pos].chars().next_back() else {
        return true;
    };
    !prev.is_ascii_alphanumeric() && !matches!(prev, '/' | '-' | '_' | ':')
}

fn has_valid_http_host(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or_default();
    let Some(first) = rest.bytes().next() else {
        return false;
    };
    first.is_ascii_alphanumeric() || first == b'['
}

fn is_cjk_url_stop_char(ch: char) -> bool {
    matches!(
        ch,
        '，' | '。'
            | '、'
            | '；'
            | '：'
            | '！'
            | '？'
            | '（'
            | '）'
            | '【'
            | '】'
            | '《'
            | '》'
            | '「'
            | '」'
            | '『'
            | '』'
            | '“'
            | '”'
            | '‘'
            | '’'
            | '…'
    )
}

fn trim_trailing_url_punctuation(url: &str) -> &str {
    let mut end = url.len();
    loop {
        let slice = &url[..end];
        let Some(last) = slice.chars().next_back() else {
            break;
        };
        if matches!(last, '.' | ',' | '!' | '?' | ':' | ';' | '\'' | '"' | '~')
            || is_cjk_url_stop_char(last)
        {
            end -= last.len_utf8();
            continue;
        }
        if last == ')' {
            let opens = slice.bytes().filter(|&b| b == b'(').count();
            let closes = slice.bytes().filter(|&b| b == b')').count();
            if closes > opens {
                end -= 1;
                continue;
            }
        }
        break;
    }
    &url[..end]
}

fn is_non_url_delimiter_terminator(rest: &str) -> bool {
    let Some(next) = rest.chars().next() else {
        return true;
    };
    next.is_whitespace()
        || !next.is_ascii()
        || matches!(
            next,
            ')' | ']'
                | '}'
                | ','
                | '.'
                | ';'
                | ':'
                | '!'
                | '?'
                | '"'
                | '\''
                | '<'
                | '>'
                | '*'
                | '_'
        )
}

struct WrappedAutolinkMatch {
    url_end: usize,
    close_start: usize,
    close_run: usize,
}

fn match_wrapped_autolink(
    line: &str,
    url_start: usize,
    delim: u8,
    open_run: usize,
    streaming_tail: bool,
) -> Option<WrappedAutolinkMatch> {
    if !starts_with_http_scheme(&line[url_start..]) {
        return None;
    }
    let bytes = line.as_bytes();
    let mut scan = url_start;
    while scan < bytes.len() {
        let b = bytes[scan];
        if b == delim {
            let close_run = bytes[scan..].iter().take_while(|&&c| c == delim).count();
            let after_close = scan + close_run;
            if streaming_tail && after_close == bytes.len() && close_run < open_run {
                return None;
            }
            if close_run >= open_run || is_non_url_delimiter_terminator(&line[after_close..]) {
                let raw_url = &line[url_start..scan];
                let trimmed = trim_trailing_url_punctuation(raw_url);
                if has_valid_http_host(trimmed) {
                    return Some(WrappedAutolinkMatch {
                        url_end: url_start + trimmed.len(),
                        close_start: scan,
                        close_run,
                    });
                }
                return None;
            }
            scan = after_close;
            continue;
        }
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'<' | b'>' | b'"' | b'`') {
            return None;
        }
        let ch = line[scan..].chars().next()?;
        if ch.is_whitespace() {
            return None;
        }
        scan += ch.len_utf8();
    }
    None
}

fn rest_has_closing_emphasis_before_ws(
    line: &str,
    start: usize,
    open_delims: &[(u8, usize)],
    streaming_tail: bool,
) -> bool {
    let bytes = line.as_bytes();
    let mut scan = start;
    while scan < bytes.len() {
        let b = bytes[scan];
        if let Some(&(_, expected_run)) = open_delims.iter().rev().find(|&&(d, _)| d == b) {
            let close_run = bytes[scan..].iter().take_while(|&&c| c == b).count();
            let after_close = scan + close_run;
            if streaming_tail && after_close == bytes.len() && close_run < expected_run {
                return false;
            }
            if is_non_url_delimiter_terminator(&line[after_close..]) {
                return true;
            }
            scan = after_close;
            continue;
        }
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'<' | b'>' | b'"' | b'`') {
            return false;
        }
        let Some(ch) = line[scan..].chars().next() else {
            return false;
        };
        if ch.is_whitespace() {
            return false;
        }
        scan += ch.len_utf8();
    }
    false
}

fn match_autolink_before_closing_emphasis(
    line: &str,
    url_start: usize,
    open_delims: &[(u8, usize)],
    streaming_tail: bool,
) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut scan = url_start;
    let mut paren_depth = 0usize;
    while scan < bytes.len() {
        let b = bytes[scan];
        if let Some(&(_, expected_run)) = open_delims.iter().rev().find(|&&(d, _)| d == b) {
            let close_run = bytes[scan..].iter().take_while(|&&c| c == b).count();
            let after_close = scan + close_run;
            if streaming_tail && after_close == bytes.len() && close_run < expected_run {
                return None;
            }
            if is_non_url_delimiter_terminator(&line[after_close..]) {
                let raw_url = &line[url_start..scan];
                let trimmed = trim_trailing_url_punctuation(raw_url);
                if has_valid_http_host(trimmed) {
                    return Some(url_start + trimmed.len());
                }
                return None;
            }
            scan = after_close;
            continue;
        }
        if b == b'(' {
            paren_depth += 1;
            scan += 1;
            continue;
        }
        if b == b')' {
            if paren_depth > 0 {
                paren_depth -= 1;
                scan += 1;
                continue;
            }
            if rest_has_closing_emphasis_before_ws(line, scan + 1, open_delims, streaming_tail) {
                let raw_url = &line[url_start..scan];
                let trimmed = trim_trailing_url_punctuation(raw_url);
                if has_valid_http_host(trimmed) {
                    return Some(url_start + trimmed.len());
                }
            }
            return None;
        }
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'<' | b'>' | b'"' | b'`') {
            return None;
        }
        let ch = line[scan..].chars().next()?;
        if ch.is_whitespace() {
            return None;
        }
        if is_cjk_url_stop_char(ch) {
            if rest_has_closing_emphasis_before_ws(
                line,
                scan + ch.len_utf8(),
                open_delims,
                streaming_tail,
            ) {
                let raw_url = &line[url_start..scan];
                let trimmed = trim_trailing_url_punctuation(raw_url);
                if has_valid_http_host(trimmed) {
                    return Some(url_start + trimmed.len());
                }
            }
            return None;
        }
        scan += ch.len_utf8();
    }
    None
}

fn skip_existing_markdown_link(line: &str, start: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    if bytes.get(start) != Some(&b'[') {
        return None;
    }
    let mut pos = start + 1;
    let mut depth = 1usize;
    while pos < bytes.len() && depth > 0 {
        match bytes[pos] {
            b'\\' => pos += 2,
            b'[' => {
                depth += 1;
                pos += 1;
            }
            b']' => {
                depth -= 1;
                pos += 1;
            }
            _ => pos += 1,
        }
    }
    if depth != 0 || bytes.get(pos) != Some(&b'(') {
        return None;
    }
    pos += 1;
    let mut paren_depth = 1usize;
    while pos < bytes.len() && paren_depth > 0 {
        match bytes[pos] {
            b'\\' => pos += 2,
            b'(' => {
                paren_depth += 1;
                pos += 1;
            }
            b')' => {
                paren_depth -= 1;
                pos += 1;
            }
            _ => pos += 1,
        }
    }
    (paren_depth == 0).then_some(pos)
}

fn skip_existing_angle_autolink(line: &str, start: usize) -> Option<usize> {
    let rest = line.get(start + 1..)?;
    let close = rest.find('>')?;
    let inside = &rest[..close];
    if inside.contains(char::is_whitespace) || inside.contains('<') {
        return None;
    }
    if inside.contains("://") || inside.starts_with("mailto:") {
        Some(start + 1 + close + 1)
    } else {
        None
    }
}

fn push_escaped_url_label(out: &mut String, url: &str) {
    for ch in url.chars() {
        // Escape `:` as well so GFM autolink literals inside the explicit link
        // label do not emit a second nested `Link` node in `markdown = 1.0.0`.
        if matches!(ch, '\\' | '[' | ']' | '*' | '_' | '`' | '<' | '>' | ':') {
            out.push('\\');
        }
        out.push(ch);
    }
}

fn push_markdown_link_dest(out: &mut String, url: &str) {
    let mut paren_depth = 0i32;
    let mut needs_angles = false;
    for ch in url.chars() {
        match ch {
            '(' => paren_depth += 1,
            ')' => {
                paren_depth -= 1;
                if paren_depth < 0 {
                    needs_angles = true;
                }
            }
            _ if ch.is_whitespace() => needs_angles = true,
            _ => {}
        }
    }
    if paren_depth != 0 {
        needs_angles = true;
    }
    if needs_angles && !url.contains('<') && !url.contains('>') {
        out.push('<');
        out.push_str(url);
        out.push('>');
    } else {
        out.push_str(url);
    }
}

fn normalize_base_path(base_path: &str) -> String {
    base_path
        .replace('\\', "/")
        .split('/')
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .fold(Vec::<&str>::new(), |mut segments, segment| {
            if segment == ".." {
                segments.pop();
            } else {
                segments.push(segment);
            }
            segments
        })
        .join("/")
}

/// Drop a trailing `:line`, `:line-end` / `:line–end`, or `:line:column` from
/// a link destination.
fn strip_editor_location(source: &str) -> &str {
    let Some((without_last_number, last_number)) = source.rsplit_once(':') else {
        return source;
    };
    if last_number.is_empty() {
        return source;
    }
    if last_number.bytes().all(|byte| byte.is_ascii_digit()) {
        let Some((without_line, line)) = without_last_number.rsplit_once(':') else {
            return without_last_number;
        };
        return if !line.is_empty() && line.bytes().all(|byte| byte.is_ascii_digit()) {
            without_line
        } else {
            without_last_number
        };
    }
    if let Some((start, end)) = last_number
        .split_once('-')
        .or_else(|| last_number.split_once('\u{2013}'))
        && !start.is_empty()
        && !end.is_empty()
        && start.bytes().all(|byte| byte.is_ascii_digit())
        && end.bytes().all(|byte| byte.is_ascii_digit())
        && (without_last_number.contains(['/', '\\'])
            || looks_like_bare_local_filename(without_last_number))
    {
        return without_last_number;
    }
    source
}

fn append_plain(node: &mdast::Node, output: &mut String) {
    let mut block = true;
    match node {
        mdast::Node::Root(root) => {
            for child in &root.children {
                append_plain(child, output);
            }
            block = false;
        }
        mdast::Node::Paragraph(paragraph) => append_inlines(&paragraph.children, output),
        mdast::Node::Heading(heading) => append_inlines(&heading.children, output),
        mdast::Node::Blockquote(quote) => {
            for child in &quote.children {
                append_plain(child, output);
            }
        }
        mdast::Node::List(list) => {
            for child in &list.children {
                append_plain(child, output);
            }
        }
        mdast::Node::ListItem(item) => {
            for child in &item.children {
                append_plain(child, output);
            }
        }
        mdast::Node::Table(table) => {
            for row in &table.children {
                append_plain(row, output);
            }
        }
        mdast::Node::TableRow(row) => {
            for (index, cell) in row.children.iter().enumerate() {
                if index > 0 {
                    output.push('\t');
                }
                append_plain(cell, output);
                block = false;
            }
        }
        mdast::Node::TableCell(cell) => {
            append_inlines(&cell.children, output);
            block = false;
        }
        mdast::Node::FootnoteDefinition(definition) => {
            output.push_str("[^");
            output.push_str(&definition.identifier);
            output.push_str("]: ");
            for child in &definition.children {
                append_plain(child, output);
            }
        }
        mdast::Node::Code(code) => output.push_str(&code.value),
        mdast::Node::Math(math) => output.push_str(&math.value),
        mdast::Node::Html(html) => output.push_str(&html.value),
        mdast::Node::Yaml(yaml) => output.push_str(&yaml.value),
        mdast::Node::Toml(toml) => output.push_str(&toml.value),
        mdast::Node::MdxjsEsm(esm) => output.push_str(&esm.value),
        mdast::Node::MdxFlowExpression(expression) => output.push_str(&expression.value),
        mdast::Node::MdxTextExpression(expression) => output.push_str(&expression.value),
        // Definitions carry a destination, not reader-visible text, and a
        // thematic break carries nothing at all.
        mdast::Node::Definition(_) | mdast::Node::ThematicBreak(_) => block = false,
        mdast::Node::Text(text) => {
            output.push_str(&text.value);
            block = false;
        }
        mdast::Node::InlineCode(code) => {
            output.push_str(&code.value);
            block = false;
        }
        mdast::Node::InlineMath(math) => {
            output.push_str(&math.value);
            block = false;
        }
        mdast::Node::Break(_) => {
            output.push('\n');
            block = false;
        }
        mdast::Node::Emphasis(emphasis) => {
            append_inlines(&emphasis.children, output);
            block = false;
        }
        mdast::Node::Strong(strong) => {
            append_inlines(&strong.children, output);
            block = false;
        }
        mdast::Node::Delete(delete) => {
            append_inlines(&delete.children, output);
            block = false;
        }
        mdast::Node::Link(link) => {
            append_inlines(&link.children, output);
            block = false;
        }
        mdast::Node::LinkReference(link) => {
            append_inlines(&link.children, output);
            block = false;
        }
        mdast::Node::Image(image) => {
            output.push_str(&image.alt);
            block = false;
        }
        mdast::Node::ImageReference(image) => {
            output.push_str(&image.alt);
            block = false;
        }
        mdast::Node::FootnoteReference(reference) => {
            output.push_str("[^");
            output.push_str(&reference.identifier);
            output.push(']');
            block = false;
        }
        mdast::Node::MdxJsxFlowElement(element) => {
            for child in &element.children {
                append_plain(child, output);
            }
        }
        mdast::Node::MdxJsxTextElement(element) => {
            for child in &element.children {
                append_plain(child, output);
            }
            block = false;
        }
    }
    if block && !output.ends_with('\n') {
        output.push('\n');
    }
}

fn append_inlines(nodes: &[mdast::Node], output: &mut String) {
    for node in nodes {
        append_plain(node, output);
    }
}

fn collect_definitions(node: &mdast::Node, definitions: &mut BTreeMap<String, String>) {
    if let mdast::Node::Definition(definition) = node {
        definitions
            .entry(normalize_identifier(&definition.identifier))
            .or_insert_with(|| definition.url.clone());
    }
    for child in node.children().into_iter().flatten() {
        collect_definitions(child, definitions);
    }
}

fn collect_resources(
    node: &mdast::Node,
    definitions: &BTreeMap<String, String>,
    resources: &mut Vec<MarkdownResource>,
) {
    match node {
        mdast::Node::Link(link) => resources.push(MarkdownResource {
            url: link.url.clone(),
            image: false,
        }),
        mdast::Node::Image(image) => resources.push(MarkdownResource {
            url: image.url.clone(),
            image: true,
        }),
        mdast::Node::LinkReference(link) => {
            if let Some(url) = definitions.get(&normalize_identifier(&link.identifier)) {
                resources.push(MarkdownResource {
                    url: url.clone(),
                    image: false,
                });
            }
        }
        mdast::Node::ImageReference(image) => {
            if let Some(url) = definitions.get(&normalize_identifier(&image.identifier)) {
                resources.push(MarkdownResource {
                    url: url.clone(),
                    image: true,
                });
            }
        }
        mdast::Node::Html(html) => collect_html_resources(&html.value, resources),
        _ => {}
    }
    for child in node.children().into_iter().flatten() {
        collect_resources(child, definitions, resources);
    }
}

/// Extract image and link destinations from raw HTML blocks and inline tags.
///
/// GitHub-style READMEs frequently embed `<img src="...">`, `<picture><source srcset="...">`,
/// and `<a href="...">` inside HTML layout blocks. `mdast` surfaces those fragments as
/// `Node::Html`, so the resource scanner inspects those attributes directly and decodes
/// HTML character references to match the URIs `html5ever` passes to `TextView`.
fn collect_html_resources(html: &str, resources: &mut Vec<MarkdownResource>) {
    let bytes = html.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        let Some(rel_lt) = html[i..].find('<') else {
            break;
        };
        i += rel_lt;
        if html[i..].starts_with("<!--") {
            i = match html[i + 4..].find("-->") {
                Some(end) => i + 4 + end + 3,
                None => break,
            };
            continue;
        }
        i += 1;
        if i >= len || matches!(bytes[i], b'/' | b'!' | b'?') {
            continue;
        }

        let name_start = i;
        while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-') {
            i += 1;
        }
        let tag_name = &html[name_start..i];
        let want_img = tag_name.eq_ignore_ascii_case("img");
        let want_source = tag_name.eq_ignore_ascii_case("source");
        let want_anchor = tag_name.eq_ignore_ascii_case("a");
        let interested = want_img || want_source || want_anchor;

        // Walk attributes until the closing `>`, honoring quotes so a `>` inside
        // an attribute value cannot prematurely terminate the tag.
        while i < len {
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= len {
                break;
            }
            if bytes[i] == b'>' {
                i += 1;
                break;
            }
            if bytes[i] == b'/' {
                i += 1;
                continue;
            }

            let attr_start = i;
            while i < len
                && !bytes[i].is_ascii_whitespace()
                && !matches!(bytes[i], b'=' | b'>' | b'/')
            {
                i += 1;
            }
            let attr_name = &html[attr_start..i];
            if attr_name.is_empty() {
                i += 1;
                continue;
            }

            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= len || bytes[i] != b'=' {
                continue;
            }
            i += 1; // skip '='
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= len {
                break;
            }

            let raw_value = if matches!(bytes[i], b'"' | b'\'') {
                let quote = bytes[i];
                i += 1;
                let val_start = i;
                while i < len && bytes[i] != quote {
                    i += 1;
                }
                let val = &html[val_start..i];
                if i < len {
                    i += 1;
                }
                val
            } else {
                let val_start = i;
                while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                &html[val_start..i]
            };

            if !interested {
                continue;
            }
            if (want_img || want_source) && attr_name.eq_ignore_ascii_case("src") {
                let decoded = decode_html_attr_value(raw_value);
                let trimmed = decoded.trim();
                if !trimmed.is_empty() {
                    resources.push(MarkdownResource {
                        url: trimmed.to_string(),
                        image: true,
                    });
                }
            } else if (want_img || want_source) && attr_name.eq_ignore_ascii_case("srcset") {
                let decoded = decode_html_attr_value(raw_value);
                for candidate in parse_html_srcset_urls(&decoded) {
                    resources.push(MarkdownResource {
                        url: candidate,
                        image: true,
                    });
                }
            } else if want_anchor && attr_name.eq_ignore_ascii_case("href") {
                let decoded = decode_html_attr_value(raw_value);
                let trimmed = decoded.trim();
                if !trimmed.is_empty() {
                    resources.push(MarkdownResource {
                        url: trimmed.to_string(),
                        image: false,
                    });
                }
            }
        }
    }
}

fn parse_html_srcset_urls(srcset: &str) -> Vec<String> {
    let mut urls = Vec::new();
    let mut rest = srcset.trim();
    while !rest.is_empty() {
        // A data: URI contains a comma inside `data:image/png;base64,...`; handle it whole.
        if rest.len() >= 5 && rest[..5].eq_ignore_ascii_case("data:") {
            let end = rest
                .find(|ch: char| ch.is_ascii_whitespace())
                .unwrap_or(rest.len());
            urls.push(rest[..end].to_string());
            rest = match rest[end..].find(',') {
                Some(comma) => rest[end + comma + 1..].trim_start(),
                None => "",
            };
            continue;
        }
        let (candidate, next) = match rest.find(',') {
            Some(comma) => (&rest[..comma], rest[comma + 1..].trim_start()),
            None => (rest, ""),
        };
        if let Some(url) = candidate.split_whitespace().next()
            && !url.is_empty()
        {
            urls.push(url.to_string());
        }
        rest = next;
    }
    urls
}

fn decode_html_attr_value(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp + 1..];
        let Some(semi) = rest.find(';') else {
            out.push('&');
            out.push_str(rest);
            return out;
        };
        let entity = &rest[..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            _ if entity.starts_with('#') => {
                entity[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        if let Some(ch) = decoded {
            out.push(ch);
            rest = &rest[semi + 1..];
        } else {
            out.push('&');
        }
    }
    out.push_str(rest);
    out
}

fn collect_link_spans(
    source: &str,
    node: &mdast::Node,
    definitions: &BTreeMap<String, String>,
    spans: &mut Vec<MarkdownLinkSpan>,
) {
    match node {
        mdast::Node::Link(link) => {
            if let Some(visible_range) =
                link_visible_byte_range(source, &link.children, link.position.as_ref())
            {
                spans.push(MarkdownLinkSpan {
                    url: link.url.clone(),
                    visible_range,
                });
            }
        }
        mdast::Node::LinkReference(link) => {
            if let Some(url) = definitions.get(&normalize_identifier(&link.identifier))
                && let Some(visible_range) =
                    link_visible_byte_range(source, &link.children, link.position.as_ref())
            {
                spans.push(MarkdownLinkSpan {
                    url: url.clone(),
                    visible_range,
                });
            }
        }
        _ => {}
    }
    for child in node.children().into_iter().flatten() {
        collect_link_spans(source, child, definitions, spans);
    }
}

fn collect_visible_leaf_bounds(
    source: &str,
    node: &mdast::Node,
    start: &mut usize,
    end: &mut usize,
) {
    match node {
        mdast::Node::Text(text) => {
            if let Some(position) = text.position.as_ref()
                && position.start.offset < position.end.offset
            {
                *start = (*start).min(position.start.offset);
                *end = (*end).max(position.end.offset);
            }
        }
        mdast::Node::InlineCode(code) => {
            if let Some(position) = code.position.as_ref()
                && let Some(slice) = source.get(position.start.offset..position.end.offset)
            {
                let ticks = slice.bytes().take_while(|&b| b == b'`').count();
                let inner_start = position.start.offset.saturating_add(ticks);
                let inner_end = position.end.offset.saturating_sub(ticks);
                if inner_start < inner_end {
                    *start = (*start).min(inner_start);
                    *end = (*end).max(inner_end);
                } else if position.start.offset < position.end.offset {
                    *start = (*start).min(position.start.offset);
                    *end = (*end).max(position.end.offset);
                }
            }
        }
        _ => {
            if let Some(children) = node.children()
                && !children.is_empty()
            {
                for child in children {
                    collect_visible_leaf_bounds(source, child, start, end);
                }
            } else if let Some(position) = node.position()
                && position.start.offset < position.end.offset
            {
                *start = (*start).min(position.start.offset);
                *end = (*end).max(position.end.offset);
            }
        }
    }
}

fn link_visible_byte_range(
    source: &str,
    children: &[mdast::Node],
    fallback: Option<&::markdown::unist::Position>,
) -> Option<std::ops::Range<usize>> {
    let mut start = usize::MAX;
    let mut end = 0usize;
    for child in children {
        collect_visible_leaf_bounds(source, child, &mut start, &mut end);
    }
    if start < end {
        return Some(start..end);
    }
    fallback
        .filter(|position| position.start.offset < position.end.offset)
        .map(|position| position.start.offset..position.end.offset)
}

fn normalize_identifier(identifier: &str) -> String {
    identifier
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn parse_gfm_mdast(source: &str) -> Option<Result<mdast::Node, String>> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ::markdown::to_mdast(source, &::markdown::ParseOptions::gfm())
    }))
    .ok()
    .map(|result| result.map_err(|err| err.to_string()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CjkMarkSide {
    Before,
    After,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DelimiterNeighborClass {
    Whitespace,
    Punctuation,
    Other,
}

fn delimiter_neighbor_class(c: Option<char>) -> DelimiterNeighborClass {
    match c {
        None => DelimiterNeighborClass::Whitespace,
        Some(c) if c.is_whitespace() => DelimiterNeighborClass::Whitespace,
        Some(c) if is_commonmark_punctuation(c) => DelimiterNeighborClass::Punctuation,
        Some(_) => DelimiterNeighborClass::Other,
    }
}

fn mark_cjk_emphasis_runs(source: &str) -> (Cow<'_, str>, Vec<usize>, Vec<Range<usize>>) {
    if source.is_ascii() || !source.contains(['*', '~']) {
        return (Cow::Borrowed(source), Vec::new(), Vec::new());
    }
    let bytes = source.as_bytes();
    let mut out: Option<String> = None;
    let mut marks = Vec::new();
    let mut runs = Vec::new();
    let mut copied = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let marker = bytes[i];
        if marker != b'*' && marker != b'~' {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i] == marker {
            i += 1;
        }
        if is_escaped(bytes, start) {
            continue;
        }
        let before = source[..start].chars().next_back();
        let after = source[i..].chars().next();
        let at = match cjk_flank_side(&source[..start], before, after) {
            Some(CjkMarkSide::Before) => start,
            Some(CjkMarkSide::After) => i,
            None => continue,
        };
        let out = out.get_or_insert_with(|| String::with_capacity(source.len() + 12));
        out.push_str(&source[copied..at]);
        out.push(CJK_EMPHASIS_MARK);
        marks.push(at);
        runs.push(start..i);
        copied = at;
    }
    let marked = match out {
        Some(mut out) => {
            out.push_str(&source[copied..]);
            Cow::Owned(out)
        }
        None => Cow::Borrowed(source),
    };
    (marked, marks, runs)
}

fn cjk_flank_side(line: &str, before: Option<char>, after: Option<char>) -> Option<CjkMarkSide> {
    let is_delimiter = |c: Option<char>| matches!(c, Some('*' | '_' | '~'));
    if is_delimiter(before) || is_delimiter(after) {
        return None;
    }
    match (
        delimiter_neighbor_class(before),
        delimiter_neighbor_class(after),
    ) {
        (DelimiterNeighborClass::Other, DelimiterNeighborClass::Punctuation)
            if after.is_some_and(is_cjk)
                || before.is_some_and(|c| cjk_before_delimiter(line, c)) =>
        {
            Some(CjkMarkSide::After)
        }
        (DelimiterNeighborClass::Punctuation, DelimiterNeighborClass::Other)
            if (before.is_some_and(is_cjk) || after.is_some_and(is_cjk))
                && !starts_quote_line(line) =>
        {
            Some(CjkMarkSide::Before)
        }
        _ => None,
    }
}

fn cjk_before_delimiter(line: &str, c: char) -> bool {
    match c {
        '\u{E0100}'..='\u{E01EF}' => true,
        '\u{FE00}'..='\u{FE0E}' => {
            let mut chars = line.chars();
            chars.next_back();
            chars.next_back().is_some_and(is_cjk)
        }
        c => is_cjk(c),
    }
}

fn starts_quote_line(line: &str) -> bool {
    let start = line.rfind('\n').map_or(0, |idx| idx + 1);
    line[start..]
        .bytes()
        .all(|byte| matches!(byte, b' ' | b'\t' | b'>'))
}

fn is_escaped(bytes: &[u8], at: usize) -> bool {
    bytes[..at]
        .iter()
        .rev()
        .take_while(|&&byte| byte == b'\\')
        .count()
        % 2
        == 1
}

fn is_commonmark_punctuation(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_punctuation();
    }
    static PUNCTUATION: OnceLock<Regex> = OnceLock::new();
    let regex = PUNCTUATION.get_or_init(|| Regex::new(r"[\p{P}\p{S}]").expect("valid regex"));
    regex.is_match(c.encode_utf8(&mut [0; 4]))
}

/// Whether `c` counts as CJK under the CJK-friendly CommonMark amendment
/// (East Asian Width wide/fullwidth/halfwidth non-emoji and Hangul).
fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x1100..=0x11ff
            | 0x20a9
            | 0x2329..=0x232a
            | 0x2630..=0x2637
            | 0x268a..=0x268f
            | 0x2e80..=0x2e99
            | 0x2e9b..=0x2ef3
            | 0x2f00..=0x2fd5
            | 0x2ff0..=0x303e
            | 0x3041..=0x3096
            | 0x3099..=0x30ff
            | 0x3105..=0x312f
            | 0x3131..=0x318e
            | 0x3190..=0x31e5
            | 0x31ef..=0x321e
            | 0x3220..=0x3247
            | 0x3250..=0xa48c
            | 0xa490..=0xa4c6
            | 0xa960..=0xa97c
            | 0xac00..=0xd7a3
            | 0xd7b0..=0xd7c6
            | 0xd7cb..=0xd7fb
            | 0xf900..=0xfaff
            | 0xfe10..=0xfe19
            | 0xfe30..=0xfe52
            | 0xfe54..=0xfe66
            | 0xfe68..=0xfe6b
            | 0xff01..=0xffbe
            | 0xffc2..=0xffc7
            | 0xffca..=0xffcf
            | 0xffd2..=0xffd7
            | 0xffda..=0xffdc
            | 0xffe0..=0xffe6
            | 0xffe8..=0xffee
            | 0x16fe0..=0x16fe4
            | 0x16ff0..=0x16ff6
            | 0x17000..=0x18cda
            | 0x18cff..=0x18d20
            | 0x18d80..=0x18df2
            | 0x18e00..=0x19191
            | 0x191a0..=0x191d2
            | 0x1aff0..=0x1aff3
            | 0x1aff5..=0x1affb
            | 0x1affd..=0x1affe
            | 0x1b000..=0x1b128
            | 0x1b132
            | 0x1b150..=0x1b152
            | 0x1b155
            | 0x1b164..=0x1b168
            | 0x1b170..=0x1b2fb
            | 0x1d300..=0x1d356
            | 0x1d360..=0x1d376
            | 0x1f1ae
            | 0x1f200
            | 0x1f202
            | 0x1f210..=0x1f219
            | 0x1f21b..=0x1f22e
            | 0x1f230..=0x1f231
            | 0x1f237
            | 0x1f23b
            | 0x1f240..=0x1f248
            | 0x1f260..=0x1f265
            | 0x1f7da
            | 0x20000..=0x3fffd
    )
}

fn overlaps_marked_run(marked_runs: &[Range<usize>], span: &Range<usize>) -> bool {
    marked_runs
        .iter()
        .any(|run| span.start < run.end && run.start < span.end)
}

fn contains_tag_ascii_case_insensitive(haystack: &str, tag_name: &str) -> bool {
    let bytes = haystack.as_bytes();
    let needle = tag_name.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let mut j = i + 1;
            if j < bytes.len() && bytes[j] == b'/' {
                j += 1;
            }
            if j + needle.len() <= bytes.len()
                && bytes[j..j + needle.len()].eq_ignore_ascii_case(needle)
            {
                let next = bytes.get(j + needle.len()).copied();
                if matches!(
                    next,
                    None | Some(b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r')
                ) {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

fn choose_inline_tags(
    inner: &str,
    primary_name: &str,
    primary: (&'static str, &'static str),
    fallback_name: &str,
    fallback: (&'static str, &'static str),
) -> Option<(&'static str, &'static str)> {
    if !contains_tag_ascii_case_insensitive(inner, primary_name) {
        Some(primary)
    } else if !contains_tag_ascii_case_insensitive(inner, fallback_name) {
        Some(fallback)
    } else {
        None
    }
}

fn collect_cjk_delimiter_replacements(
    node: &mdast::Node,
    source: &str,
    marks: &[usize],
    marked_runs: &[Range<usize>],
    replacements: &mut Vec<(Range<usize>, &'static str)>,
) {
    if let Some(position) = node.position() {
        let orig_start = unmap_cjk_marked_offset(marks, position.start.offset);
        let orig_end = unmap_cjk_marked_offset(marks, position.end.offset);
        let bytes = source.as_bytes();

        match node {
            mdast::Node::Strong(_) => {
                if orig_end >= orig_start + 4
                    && bytes.get(orig_start..orig_start + 2) == Some(b"**")
                    && bytes.get(orig_end - 2..orig_end) == Some(b"**")
                {
                    let open = orig_start..orig_start + 2;
                    let close = orig_end - 2..orig_end;
                    if (overlaps_marked_run(marked_runs, &open)
                        || overlaps_marked_run(marked_runs, &close))
                        && let Some(inner) = source.get(open.end..close.start)
                        && let Some((open_tag, close_tag)) = choose_inline_tags(
                            inner,
                            "strong",
                            ("<strong>", "</strong>"),
                            "b",
                            ("<b>", "</b>"),
                        )
                    {
                        replacements.push((open, open_tag));
                        replacements.push((close, close_tag));
                    }
                }
            }
            mdast::Node::Emphasis(_) => {
                if orig_end >= orig_start + 2
                    && bytes.get(orig_start) == Some(&b'*')
                    && bytes.get(orig_end - 1) == Some(&b'*')
                {
                    let open = orig_start..orig_start + 1;
                    let close = orig_end - 1..orig_end;
                    if (overlaps_marked_run(marked_runs, &open)
                        || overlaps_marked_run(marked_runs, &close))
                        && let Some(inner) = source.get(open.end..close.start)
                        && let Some((open_tag, close_tag)) =
                            choose_inline_tags(inner, "em", ("<em>", "</em>"), "i", ("<i>", "</i>"))
                    {
                        replacements.push((open, open_tag));
                        replacements.push((close, close_tag));
                    }
                }
            }
            mdast::Node::Delete(delete) => {
                let open_len = delete
                    .children
                    .first()
                    .and_then(|child| child.position())
                    .map(|pos| {
                        unmap_cjk_marked_offset(marks, pos.start.offset).saturating_sub(orig_start)
                    })
                    .unwrap_or(0);
                let close_len = delete
                    .children
                    .last()
                    .and_then(|child| child.position())
                    .map(|pos| {
                        orig_end.saturating_sub(unmap_cjk_marked_offset(marks, pos.end.offset))
                    })
                    .unwrap_or(0);
                if matches!(open_len, 1 | 2)
                    && open_len == close_len
                    && orig_end >= orig_start + open_len + close_len
                    && bytes
                        .get(orig_start..orig_start + open_len)
                        .is_some_and(|slice| slice.iter().all(|&b| b == b'~'))
                    && bytes
                        .get(orig_end - close_len..orig_end)
                        .is_some_and(|slice| slice.iter().all(|&b| b == b'~'))
                {
                    let open = orig_start..orig_start + open_len;
                    let close = orig_end - close_len..orig_end;
                    if (overlaps_marked_run(marked_runs, &open)
                        || overlaps_marked_run(marked_runs, &close))
                        && let Some(inner) = source.get(open.end..close.start)
                        && let Some((open_tag, close_tag)) = choose_inline_tags(
                            inner,
                            "del",
                            ("<del>", "</del>"),
                            "s",
                            ("<s>", "</s>"),
                        )
                    {
                        replacements.push((open, open_tag));
                        replacements.push((close, close_tag));
                    }
                }
            }
            _ => {}
        }
    }

    for child in node.children().into_iter().flatten() {
        collect_cjk_delimiter_replacements(child, source, marks, marked_runs, replacements);
    }
}

fn map_prepared_offset(edits: &[MarkdownSourceEdit], offset: usize, is_end: bool) -> usize {
    let mut delta: isize = 0;
    for edit in edits {
        if is_end {
            if offset <= edit.rewritten.start {
                break;
            }
            if offset <= edit.rewritten.end {
                return edit.original.end;
            }
        } else {
            if offset < edit.rewritten.start {
                break;
            }
            if offset < edit.rewritten.end {
                return edit.original.start;
            }
        }
        delta += edit.rewritten.len() as isize - edit.original.len() as isize;
    }
    (offset as isize - delta).max(0) as usize
}

fn map_raw_offset(edits: &[MarkdownSourceEdit], offset: usize, is_end: bool) -> usize {
    let mut delta: isize = 0;
    for edit in edits {
        if is_end {
            if offset <= edit.original.start {
                break;
            }
            if offset <= edit.original.end {
                return edit.rewritten.end;
            }
        } else {
            if offset < edit.original.start {
                break;
            }
            if offset < edit.original.end {
                return edit.rewritten.start;
            }
        }
        delta += edit.rewritten.len() as isize - edit.original.len() as isize;
    }
    (offset as isize + delta).max(0) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_drops_markup_and_keeps_block_order() {
        let text = plain_text("# Title\n\nBody **bold** and `code`.\n\n- one\n- two\n");
        assert_eq!(text, "Title\nBody bold and code.\none\ntwo");
    }

    #[test]
    fn plain_text_keeps_code_and_link_labels() {
        let text = plain_text("See [the guide](docs/guide.md):\n\n```rust\nfn main() {}\n```\n");
        assert!(text.contains("See the guide:"), "{text}");
        assert!(text.contains("fn main() {}"), "{text}");
    }

    #[test]
    fn plain_text_rejects_nothing_it_cannot_parse() {
        assert_eq!(plain_text("[unclosed"), "[unclosed");
    }

    #[test]
    fn resources_collect_links_images_and_references() {
        let found =
            resources("![a](a.png) [b](https://example.com)\n\n[c][ref]\n\n[ref]: docs/c.md\n");
        let urls: Vec<&str> = found.iter().map(|item| item.url.as_str()).collect();
        assert_eq!(urls, vec!["a.png", "https://example.com", "docs/c.md"]);
        assert!(found[0].image);
        assert!(!found[2].image);
    }

    #[test]
    fn resources_collect_html_img_source_and_anchor_targets() {
        let md = concat!(
            "<p align=\"center\">\n",
            "  <a href=\"LICENSE\"><img src=\"docs/assets/badge.svg\" alt=\"License\" /></a>\n",
            "  <img src='docs/assets/cover.webp' width=\"100%\" />\n",
            "  <!-- <img src=\"docs/assets/ignored.png\" /> -->\n",
            "</p>\n\n",
            "<picture>\n",
            "  <source media=\"(prefers-color-scheme: dark)\" srcset=\"docs/dark.png 1x, docs/dark@2x.png 2x\" />\n",
            "  <img src=\"docs/light.png?v=1&amp;mode=light\" />\n",
            "</picture>\n",
        );
        let found = resources(md);
        assert_eq!(
            found,
            vec![
                MarkdownResource {
                    url: "LICENSE".to_string(),
                    image: false,
                },
                MarkdownResource {
                    url: "docs/assets/badge.svg".to_string(),
                    image: true,
                },
                MarkdownResource {
                    url: "docs/assets/cover.webp".to_string(),
                    image: true,
                },
                MarkdownResource {
                    url: "docs/dark.png".to_string(),
                    image: true,
                },
                MarkdownResource {
                    url: "docs/dark@2x.png".to_string(),
                    image: true,
                },
                MarkdownResource {
                    url: "docs/light.png?v=1&mode=light".to_string(),
                    image: true,
                },
            ]
        );
    }

    #[test]
    fn link_destinations_classify_before_the_url_parser_reads_them() {
        for web in ["https://example.com/a.md", "http://example.com"] {
            assert_eq!(markdown_link_kind(web), MarkdownLinkKind::Web, "{web}");
        }
        // A Windows drive path parses as a URL whose scheme is the drive
        // letter; it must stay local so the platform path resolver sees it.
        for local in [
            r"C:\work\notes.md",
            r"C:\work\notes.md:12:3",
            "C:/work/notes.md",
            "C:/work/notes.md:12-20",
            "/C:/10000000/vibex/apps/desktop/src/timeline_activity.rs:354",
            r"/C:\work\notes.md",
            "file:///C:/work/notes.md",
            "FILE:///tmp/notes.md",
            "docs/notes.md",
            "docs/notes.md:12-20",
            "../notes.md",
            "cancellation.rs:42",
            "cancellation.rs:42-50",
            "cancellation.rs:42\u{2013}50",
            "cancellation.rs:42:8",
            "Cargo.toml:10:2",
            "Makefile:15",
            "Dockerfile:1-8",
        ] {
            assert_eq!(
                markdown_link_kind(local),
                MarkdownLinkKind::Local,
                "{local}"
            );
        }
        for unsupported in [
            "#fragment",
            "mailto:someone@example.com",
            "mailto:12345",
            "javascript:alert(1)",
            "javascript:1",
            "data:image/png;base64,AA",
            "data:123",
            "ftp://example.com/cancellation.rs",
            "ftp://example.com:21",
            "tel:555-1234",
            "tel:123456",
            "sms:10086",
            "asset://localhost/a.png",
            "vibex://session/sess-1",
            "about:blank",
            "",
        ] {
            assert_eq!(
                markdown_link_kind(unsupported),
                MarkdownLinkKind::Unsupported,
                "{unsupported}"
            );
        }
    }

    #[test]
    fn local_file_paths_drop_the_editor_location_and_posix_drive_slash() {
        // The exact shape a Windows tool prints from a POSIX shell: a leading
        // slash before the drive and a trailing `:line`.
        assert_eq!(
            local_file_path("/C:/10000000/vibex/apps/desktop/src/timeline_activity.rs:354"),
            "C:/10000000/vibex/apps/desktop/src/timeline_activity.rs"
        );
        assert_eq!(
            local_file_path(r"/C:\work\notes.md:12:3"),
            r"C:\work\notes.md"
        );
        // A plain Windows path and a relative path keep their shape.
        assert_eq!(local_file_path(r"C:\work\notes.md:12"), r"C:\work\notes.md");
        assert_eq!(
            local_file_path(r"C:\work\notes.md:12-20"),
            r"C:\work\notes.md"
        );
        assert_eq!(local_file_path("docs/notes.md:12:3"), "docs/notes.md");
        assert_eq!(local_file_path("docs/notes.md:12-20"), "docs/notes.md");
        assert_eq!(local_file_path("cancellation.rs:42-50"), "cancellation.rs");
        assert_eq!(
            local_file_path("cancellation.rs:42\u{2013}50"),
            "cancellation.rs"
        );
        // A POSIX absolute path is not a drive path and stays untouched.
        assert_eq!(
            local_file_path("/home/user/notes.md:9"),
            "/home/user/notes.md"
        );
        // A `file:` URL keeps its scheme for the URL-aware resolver.
        assert_eq!(
            local_file_path("file:///C:/work/notes.md:354"),
            "file:///C:/work/notes.md"
        );
        assert_eq!(resolve_workspace_path("docs", "tel:555-1234"), None);
    }

    #[test]
    fn workspace_paths_resolve_against_the_document_directory() {
        assert_eq!(
            resolve_workspace_path("docs/guide", "../assets/a.png").as_deref(),
            Some("docs/assets/a.png")
        );
        assert_eq!(
            resolve_workspace_path("", "/README.md").as_deref(),
            Some("README.md")
        );
        assert_eq!(
            resolve_workspace_path("docs", "notes.md:12:3").as_deref(),
            Some("docs/notes.md")
        );
        assert_eq!(resolve_workspace_path("docs", "https://example.com"), None);
        assert_eq!(
            resolve_workspace_path("docs", "data:image/png;base64,AA"),
            None
        );
        assert_eq!(resolve_workspace_path("", "#fragment"), None);
        assert_eq!(resolve_workspace_path("", "../../escape.md"), None);
    }

    #[test]
    fn literal_escaping_keeps_every_character_readable() {
        let source = "# not a heading *not emphasis* [not a link](x) 2. not a list";
        let escaped = escape_markdown_literal(source);
        assert!(!escaped.is_empty());
        assert!(escaped.contains("\\#"));
        assert!(escaped.contains("\\*"));
        assert!(escaped.contains("\\["));
        assert_eq!(plain_text(&escaped), source);
    }

    #[test]
    fn literal_escaping_keeps_the_writers_line_breaks() {
        let source = "first line\nsecond line\n\n  indented text";
        let escaped = escape_markdown_literal(source);
        // Every source line ends in the two spaces that make it a hard break,
        // so a renderer cannot fold the writer's newlines into spaces.
        assert!(escaped.contains("first line  \nsecond line  \n"));
        assert!(escaped.ends_with("  indented text"));
        assert_eq!(
            plain_text(&escaped),
            "first line\nsecond line\nindented text"
        );
    }

    #[test]
    fn cjk_emphasis_rewrites_screenshot_and_common_cjk_cases() {
        // Exact failing case from the screenshot: closing `**` after fullwidth `）` before `下`.
        let screenshot = "你截图里看到的是**默认分支（`main`）**下的状态";
        let prepared = prepare_cjk_emphasis(screenshot);
        assert_eq!(
            prepared.text,
            "你截图里看到的是<strong>默认分支（`main`）</strong>下的状态"
        );
        assert_eq!(
            plain_text(screenshot),
            "你截图里看到的是默认分支（main）下的状态"
        );

        // Opening and closing beside CJK punctuation.
        assert_eq!(
            prepare_cjk_emphasis("这是**「重点」**吗").text,
            "这是<strong>「重点」</strong>吗"
        );
        assert_eq!(
            prepare_cjk_emphasis("中**“引号”**中").text,
            "中<strong>“引号”</strong>中"
        );
        // Closing after fullwidth colon before ASCII digit/letter.
        assert_eq!(
            prepare_cjk_emphasis("**涨幅：**5%").text,
            "<strong>涨幅：</strong>5%"
        );
        assert_eq!(
            prepare_cjk_emphasis("**注意：**这里").text,
            "<strong>注意：</strong>这里"
        );
        // Inline code wrapped directly in bold between CJK characters.
        assert_eq!(
            prepare_cjk_emphasis("请修改**`Cargo.toml`**文件").text,
            "请修改<strong>`Cargo.toml`</strong>文件"
        );
        // Italic and strikethrough beside CJK punctuation.
        assert_eq!(
            prepare_cjk_emphasis("这是*「斜体」*吗").text,
            "这是<em>「斜体」</em>吗"
        );
        assert_eq!(
            prepare_cjk_emphasis("~~删除：~~了").text,
            "<del>删除：</del>了"
        );
        // Nested bold+italic sharing a single `***` run.
        assert_eq!(
            prepare_cjk_emphasis("中***「重点」***中").text,
            "中<em><strong>「重点」</strong></em>中"
        );
        // Table cell with CJK bold.
        assert_eq!(
            prepare_cjk_emphasis("| **默认分支（`main`）**下的状态 |\n| --- |\n| ok |").text,
            "| <strong>默认分支（`main`）</strong>下的状态 |\n| --- |\n| ok |"
        );
    }

    #[test]
    fn cjk_emphasis_leaves_code_escaped_and_ordinary_markdown_untouched() {
        for unchanged in [
            "**bold** and *italic*",
            "中**文**字",
            "naïve**“q”**x",
            "`**默认分支（main）**下的状态`",
            "```markdown\n**默认分支（`main`）**下的状态\n```",
            "\\**涨幅：\\**5%",
            "> **中文**",
            ">**中文**",
            "- 列表 * 项",
            "你截图里看到的是**默认分支（`main`）",
        ] {
            let prepared = prepare_cjk_emphasis(unchanged);
            assert!(
                matches!(prepared.text, Cow::Borrowed(_)),
                "expected borrowed output for {unchanged:?}, got {:?}",
                prepared.text
            );
            assert!(
                prepared.edits.is_empty(),
                "unexpected edits for {unchanged:?}"
            );
        }
        assert_eq!(
            plain_text("`**默认分支（main）**下的状态`"),
            "**默认分支（main）**下的状态"
        );
    }

    #[test]
    fn cjk_emphasis_source_ranges_map_back_to_original_markdown() {
        let source = "是**默认分支（`main`）**下";
        let prepared = prepare_cjk_emphasis(source);
        assert_eq!(prepared.text, "是<strong>默认分支（`main`）</strong>下");

        // Selecting the full prepared text maps back to the full original source.
        assert_eq!(
            &source[map_prepared_source_range(&prepared.edits, 0..prepared.text.len())],
            source
        );

        // Selecting the inner text between `<strong>` and `</strong>` maps to the inner raw slice.
        let inner = "默认分支（`main`）";
        let inner_start = prepared.text.find(inner).expect("inner in prepared");
        let inner_end = inner_start + inner.len();
        assert_eq!(
            &source[map_prepared_source_range(&prepared.edits, inner_start..inner_end)],
            inner
        );

        // Selecting across the opening and closing tags maps to the raw `**...**` slice.
        let tag_start = prepared.text.find("<strong>").expect("open tag");
        let tag_end = prepared.text.find("</strong>").expect("close tag") + "</strong>".len();
        assert_eq!(
            &source[map_prepared_source_range(&prepared.edits, tag_start..tag_end)],
            "**默认分支（`main`）**"
        );

        // Selecting text strictly before or after the rewritten span maps cleanly.
        assert_eq!(
            &source[map_prepared_source_range(&prepared.edits, 0.."是".len())],
            "是"
        );
        let tail_start = prepared.text.len() - "下".len();
        assert_eq!(
            &source[map_prepared_source_range(&prepared.edits, tail_start..prepared.text.len())],
            "下"
        );
    }

    #[test]
    fn normalize_local_file_path_decodes_windows_file_urls_anchors_and_utf8() {
        assert_eq!(
            normalize_local_file_path(
                "file:///C:/Users/Alice/My%20Docs/%E6%B5%8B%E8%AF%95.md#L10-L20"
            ),
            "C:/Users/Alice/My Docs/测试.md"
        );
        assert_eq!(
            normalize_local_file_path("file://C:/Users/Alice/report.rs:42:8"),
            "C:/Users/Alice/report.rs"
        );
        assert_eq!(
            normalize_local_file_path("file://localhost/C:/work/notes%201.txt#L5"),
            "C:/work/notes 1.txt"
        );
        assert_eq!(
            normalize_local_file_path("file:///Users/alice/My%20Folder/%E6%96%87%E6%A1%A3.md#L3"),
            "/Users/alice/My Folder/文档.md"
        );
        assert_eq!(
            normalize_local_file_path("/C:/work/file.rs:12:4"),
            "C:/work/file.rs"
        );
        assert_eq!(
            normalize_local_file_path("docs/guide.md#L10-L20"),
            "docs/guide.md"
        );
    }

    #[test]
    fn link_spans_report_visible_label_ranges_for_inline_autolink_and_reference_links() {
        let source = "Visit [Docs](https://example.com/docs) or https://example.com/raw and [Ref][r].\n\n[r]: docs/a.md\n";
        let spans = link_spans(source);
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].url, "https://example.com/docs");
        assert_eq!(&source[spans[0].visible_range.clone()], "Docs");
        assert_eq!(spans[1].url, "https://example.com/raw");
        assert_eq!(
            &source[spans[1].visible_range.clone()],
            "https://example.com/raw"
        );
        assert_eq!(spans[2].url, "docs/a.md");
        assert_eq!(&source[spans[2].visible_range.clone()], "Ref");

        let formatted = "See [**https\\://example.com/a**](https://example.com/a) and [`code`](https://example.com/code).";
        let formatted_spans = link_spans(formatted);
        assert_eq!(formatted_spans.len(), 2);
        assert_eq!(formatted_spans[0].url, "https://example.com/a");
        assert_eq!(
            &formatted[formatted_spans[0].visible_range.clone()],
            "https\\://example.com/a"
        );
        assert_eq!(formatted_spans[1].url, "https://example.com/code");
        assert_eq!(&formatted[formatted_spans[1].visible_range.clone()], "code");
    }

    #[test]
    fn normalize_emphasized_autolinks_keeps_bold_url_boundaries_clean_in_gfm_ast() {
        let cases = [
            (
                "**https://example.com/a?x=1**后续中文",
                "https://example.com/a?x=1",
                "https://example.com/a?x=1后续中文",
            ),
            (
                "**https://example.com/a** (说明)",
                "https://example.com/a",
                "https://example.com/a (说明)",
            ),
            (
                "***https://example.com/a***后续",
                "https://example.com/a",
                "https://example.com/a后续",
            ),
            (
                "__https://example.com/a/b__，继续",
                "https://example.com/a/b",
                "https://example.com/a/b，继续",
            ),
            (
                "**查看 https://example.com/a** (说明)",
                "https://example.com/a",
                "查看 https://example.com/a (说明)",
            ),
            (
                "* **查看 https://example.com/a**后续中文",
                "https://example.com/a",
                "查看 https://example.com/a后续中文",
            ),
            (
                "**见 (https://example.com/a)**",
                "https://example.com/a",
                "见 (https://example.com/a)",
            ),
            (
                "**https://en.wikipedia.org/wiki/Rust_(programming_language)**后续",
                "https://en.wikipedia.org/wiki/Rust_(programming_language)",
                "https://en.wikipedia.org/wiki/Rust_(programming_language)后续",
            ),
            (
                "**查看 https://example.com/a，说明**后续",
                "https://example.com/a",
                "查看 https://example.com/a，说明后续",
            ),
            (
                "**https://example.com/a。**后续",
                "https://example.com/a",
                "https://example.com/a。后续",
            ),
        ];

        for (input, expected_url, expected_plain) in cases {
            let normalized = normalize_emphasized_autolinks(input, false);
            let found = resources(&normalized);
            assert_eq!(
                found.len(),
                1,
                "expected 1 link for `{input}`, got `{normalized}` -> {found:?}"
            );
            assert_eq!(
                found[0].url, expected_url,
                "unexpected link URL for `{input}` (normalized: `{normalized}`)"
            );
            assert_eq!(
                plain_text(&normalized),
                expected_plain,
                "closing markers leaked into plain text for `{input}` (normalized: `{normalized}`)"
            );
        }
    }

    #[test]
    fn normalize_emphasized_autolinks_skips_code_existing_links_and_streaming_tails() {
        let untouched = [
            "`**https://example.com**`",
            "```markdown\n**https://example.com/a**后续中文\n```",
            "~~~\n***https://example.com/a***\n~~~",
            "**[标题](https://example.com)**后续中文",
            "**<https://example.com>**",
            "![alt](https://example.com/a.png)",
            "my_var https://example.com/foo_.png",
            "a * b https://example.com/foo*.png",
        ];
        for sample in untouched {
            assert_eq!(
                normalize_emphasized_autolinks(sample, false),
                sample,
                "sample should not be rewritten: `{sample}`"
            );
        }

        // Unclosed or half-closed emphasis while streaming must stay untouched.
        assert_eq!(
            normalize_emphasized_autolinks("**https://example.com/a", true),
            "**https://example.com/a"
        );
        assert_eq!(
            normalize_emphasized_autolinks("**https://example.com/a*", true),
            "**https://example.com/a*"
        );
        // Once the closing ** arrives, streaming mode normalizes it immediately.
        let closed = normalize_emphasized_autolinks("**https://example.com/a**", true);
        assert_eq!(resources(&closed).len(), 1);
        assert_eq!(resources(&closed)[0].url, "https://example.com/a");
        assert_eq!(plain_text(&closed), "https://example.com/a");
    }

    #[test]
    fn emphasized_autolinks_and_cjk_emphasis_compose_cleanly_with_link_spans() {
        let combined = "你看到的是**默认分支（`main`）**下的 **https://example.com/a?x=1**后续中文，另见 [文档](https://example.com/docs)";
        let normalized = normalize_emphasized_autolinks(combined, false);
        let prepared = prepare_cjk_emphasis(&normalized);

        assert!(
            prepared
                .text
                .contains("<strong>默认分支（`main`）</strong>"),
            "CJK emphasis should remain intact alongside bold URLs: {}",
            prepared.text
        );
        assert_eq!(
            plain_text(&normalized),
            "你看到的是默认分支（main）下的 https://example.com/a?x=1后续中文，另见 文档"
        );

        let spans = link_spans(&prepared.text);
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].url, "https://example.com/a?x=1");
        assert_eq!(spans[1].url, "https://example.com/docs");
        assert_eq!(&prepared.text[spans[1].visible_range.clone()], "文档");

        // Bold prose ending with a bare URL followed immediately by CJK text.
        let mixed = "**查看 https://example.com/a**后续中文";
        let mixed_norm = normalize_emphasized_autolinks(mixed, false);
        let mixed_prep = prepare_cjk_emphasis(&mixed_norm);
        assert!(
            mixed_prep.text.contains("<strong>查看 ")
                && mixed_prep.text.contains("</strong>后续中文"),
            "expected CJK emphasis to close cleanly after normalized URL link: {}",
            mixed_prep.text
        );
        assert_eq!(resources(&mixed_prep.text).len(), 1);
        assert_eq!(resources(&mixed_prep.text)[0].url, "https://example.com/a");
    }

    #[test]
    fn map_raw_source_range_to_prepared_round_trips_cjk_emphasis_edits() {
        let raw = "前言**中文（测试）**后缀，第二段**示例（值）**结束";
        let prepared = prepare_cjk_emphasis(raw);
        assert!(!prepared.edits.is_empty());

        // Plain segment after rewritten emphasis maps forward and back cleanly.
        let suffix_start = raw.find("后缀").expect("suffix present");
        let suffix_end = suffix_start + "后缀".len();
        let mapped = map_raw_source_range_to_prepared(&prepared.edits, suffix_start..suffix_end);
        assert_eq!(&prepared.text[mapped.clone()], "后缀");
        assert_eq!(
            map_prepared_source_range(&prepared.edits, mapped),
            suffix_start..suffix_end
        );

        // Segment spanning a rewritten bold span covers the rewritten HTML span.
        let bold_start = raw.find("**中文").expect("bold start");
        let bold_end = bold_start + "**中文（测试）**".len();
        let mapped_bold = map_raw_source_range_to_prepared(&prepared.edits, bold_start..bold_end);
        assert_eq!(
            &prepared.text[mapped_bold.clone()],
            "<strong>中文（测试）</strong>"
        );
        assert_eq!(
            map_prepared_source_range(&prepared.edits, mapped_bold),
            bold_start..bold_end
        );
    }
}
