//! What a reader sees of a tool call's result, and the full text behind it.
//!
//! An ACP tool call update carries two renderings of a result:
//!
//! - `rawOutput`: what the model was given. For Claude Code that is the raw
//!   `tool_result`, which can hold `<system-reminder>` text meant only for the
//!   model, an `agentId:`/`<usage>` trailer on a subagent's report, or a JSON
//!   array of content blocks with base64 images.
//! - `content`: the Agent's display rendering. `claude-agent-acp` builds it
//!   from the structured result and strips what readers must not see.
//!
//! The timeline row keeps both cut to a few kilobytes. This module derives the
//! reader's text ([`display_output`]) for Agents whose `content` is a display
//! rendering, and the bounded [`AgentEventFullDetail`] that storage keeps
//! beside the row when the tool said more than the row holds.

use serde_json::Value;
use vibex_core::{AgentEventFileDiff, AgentEventFullDetail, AgentEventRawExtension};

/// The reader's rendering of a tool result from the Agent's `content` blocks,
/// or a cleaned `rawOutput` when the Agent sent no text there.
///
/// `terminal_output` is the command output a `terminal` block points at.
/// Diff blocks are left out: they are the tool's changes, kept as diffs.
pub(crate) fn display_output(
    content: Option<&Value>,
    terminal_output: &str,
    raw_output: Option<&str>,
) -> Option<String> {
    let from_content = content.and_then(|content| content_text(content, terminal_output));
    let text = match from_content {
        Some(text) => text,
        None => {
            let raw = raw_output?;
            let cleaned = clean_raw_output(raw);
            // Nothing to clean: the row's own output already says it.
            if cleaned == raw.trim_end() {
                return None;
            }
            cleaned
        }
    };
    let text = strip_model_only_text(&text);
    (!text.trim().is_empty()).then_some(text)
}

/// The file changes the Agent reported as ACP `diff` content blocks.
pub(crate) fn content_diffs(content: Option<&Value>) -> (Vec<AgentEventFileDiff>, bool) {
    let mut truncated = false;
    let diffs = content_items(content)
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("diff"))
        .filter_map(|item| {
            let path = item.get("path").and_then(Value::as_str)?;
            let new_text = item.get("newText").and_then(Value::as_str)?;
            let old_text = item
                .get("oldText")
                .and_then(Value::as_str)
                .map(str::to_string);
            let (diff, cut) = AgentEventFileDiff::new(path, old_text, new_text);
            truncated |= cut;
            Some(diff)
        })
        .collect();
    (diffs, truncated)
}

/// The full detail of a settled tool call, when it says more than its row.
///
/// Input, output and display text are kept only when the row had to cut them;
/// diffs are always kept, since the row carries none.
pub(crate) fn full_detail(
    raw_input: Option<String>,
    raw_output: Option<String>,
    display_output: Option<String>,
    diffs: Vec<AgentEventFileDiff>,
    diffs_truncated: bool,
) -> Option<AgentEventFullDetail> {
    let over = |text: Option<String>| {
        text.filter(|text| text.len() > AgentEventRawExtension::ROW_TEXT_LIMIT)
    };
    let detail = AgentEventFullDetail::new(
        over(raw_input),
        over(raw_output),
        over(display_output),
        diffs,
        diffs_truncated,
    );
    (!detail.is_empty()).then_some(detail)
}

/// The tail of a running command's output that fits a row, so a live reader
/// sees the newest lines rather than the first ones.
pub(crate) fn running_output_tail(text: &str) -> String {
    const MARKER: &str = "...\n";
    let limit = AgentEventRawExtension::ROW_TEXT_LIMIT - MARKER.len() - 32;
    if text.len() <= limit {
        return text.to_string();
    }
    let mut start = text.len() - limit;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    // Start on a whole line when one begins close by.
    if let Some(newline) = text[start..].find('\n').filter(|offset| *offset < 256) {
        start += newline + 1;
    }
    format!("{MARKER}{}", &text[start..])
}

fn content_items(content: Option<&Value>) -> impl Iterator<Item = &Value> {
    let items: &[Value] = match content {
        Some(Value::Array(items)) => items.as_slice(),
        Some(value) => std::slice::from_ref(value),
        None => &[],
    };
    items.iter()
}

fn content_text(content: &Value, terminal_output: &str) -> Option<String> {
    let mut parts = Vec::new();
    for item in content_items(Some(content)) {
        match item.get("type").and_then(Value::as_str) {
            Some("content") => {
                if let Some(text) = item.get("content").and_then(block_text) {
                    parts.push(text);
                }
            }
            Some("terminal") if !terminal_output.trim().is_empty() => {
                parts.push(terminal_output.to_string());
            }
            _ => {}
        }
    }
    let text = parts.join("\n");
    (!text.trim().is_empty()).then(|| unwrap_code_fence(&text).to_string())
}

/// The text of one ACP content block. Media become a short placeholder rather
/// than base64 text.
fn block_text(block: &Value) -> Option<String> {
    match block.get("type").and_then(Value::as_str) {
        Some("text") => block
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_string),
        Some("image") => Some(media_placeholder("image", block)),
        Some("audio") => Some(media_placeholder("audio", block)),
        Some("resource_link") => {
            let name = block
                .get("title")
                .or_else(|| block.get("name"))
                .or_else(|| block.get("uri"))
                .and_then(Value::as_str)?;
            Some(format!("[{name}]"))
        }
        Some("resource") => {
            let resource = block.get("resource")?;
            resource
                .get("text")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| {
                    resource
                        .get("uri")
                        .and_then(Value::as_str)
                        .map(|uri| format!("[{uri}]"))
                })
        }
        _ => None,
    }
}

fn media_placeholder(kind: &str, block: &Value) -> String {
    match block
        .get("mimeType")
        .or_else(|| block.get("mime_type"))
        .and_then(Value::as_str)
    {
        Some(mime) => format!("[{kind}: {mime}]"),
        None => format!("[{kind}]"),
    }
}

/// A raw `tool_result` made readable: a JSON array of content blocks becomes
/// their text, and media become placeholders.
fn clean_raw_output(raw: &str) -> String {
    let trimmed = raw.trim_start();
    if trimmed.starts_with('[')
        && let Ok(Value::Array(blocks)) = serde_json::from_str::<Value>(trimmed)
        && !blocks.is_empty()
        && blocks.iter().all(|block| block.get("type").is_some())
    {
        let parts: Vec<String> = blocks.iter().filter_map(block_text).collect();
        if !parts.is_empty() {
            return strip_model_only_text(&parts.join("\n"));
        }
    }
    strip_model_only_text(raw)
}

/// Removes text Claude Code addresses to the model, not the reader:
/// `<system-reminder>` blocks, and the `agentId:` line and `<usage>` block a
/// subagent's report ends with.
///
/// Only the trailer goes: a file or a command output that mentions `<usage>`
/// or `agentId:` anywhere else is the tool's result and stays whole.
fn strip_model_only_text(text: &str) -> String {
    let mut out = strip_tag_blocks(text, "system-reminder");
    loop {
        let trimmed = out.trim_end().len();
        out.truncate(trimmed);
        // The trailer's block counts the subagent's tokens on lines of its
        // own.
        if out.ends_with("</usage>")
            && let Some(open) = out.rfind("<usage>")
            && (open == 0 || out[..open].ends_with('\n'))
            && out[open..].contains("tokens")
        {
            out.truncate(open);
            continue;
        }
        let last_line_start = out.rfind('\n').map_or(0, |index| index + 1);
        if out[last_line_start..].trim_start().starts_with("agentId: ") {
            out.truncate(last_line_start);
        } else {
            break;
        }
    }
    out
}

fn strip_tag_blocks(text: &str, tag: &str) -> String {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(&open) {
        let Some(end) = rest[start..].find(&close) else {
            break;
        };
        out.push_str(&rest[..start]);
        rest = &rest[start + end + close.len()..];
        // The block sat on lines of its own: take its line break with it.
        if out.ends_with('\n') {
            rest = rest
                .strip_prefix("\r\n")
                .or_else(|| rest.strip_prefix('\n'))
                .unwrap_or(rest);
        }
    }
    out.push_str(rest);
    out
}

/// The body of a text that is exactly one fenced code block, as Claude Code's
/// adapter wraps a command's output (```` ```console ````).
fn unwrap_code_fence(text: &str) -> &str {
    let trimmed = text.trim();
    let fence_len = trimmed.chars().take_while(|ch| *ch == '`').count();
    if fence_len < 3 {
        return text;
    }
    let Some(first_newline) = trimmed.find('\n') else {
        return text;
    };
    let info = &trimmed[fence_len..first_newline];
    if info.contains('`') {
        return text;
    }
    let fence = &trimmed[..fence_len];
    let body = &trimmed[first_newline + 1..];
    let Some(body) = body.strip_suffix(fence) else {
        return text;
    };
    // The closing fence is on a line of its own and is the only one. Lines
    // may end in CRLF, as a Windows command's output does.
    let Some(body) = body
        .strip_suffix("\r\n")
        .or_else(|| body.strip_suffix('\n'))
        .or(Some(body).filter(|body| body.is_empty()))
    else {
        return text;
    };
    if body.lines().any(|line| line.trim_end() == fence) {
        return text;
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn content_text_is_preferred_over_the_raw_tool_result() {
        let content = json!([
            { "type": "content", "content": { "type": "text", "text": "     1\tfn main() {}" } }
        ]);
        let raw = "     1\tfn main() {}\n<system-reminder>\nWhenever you read a file...\n</system-reminder>\n";
        assert_eq!(
            display_output(Some(&content), "", Some(raw)).as_deref(),
            Some("     1\tfn main() {}")
        );
    }

    #[test]
    fn a_raw_result_loses_its_reminders_and_subagent_trailer() {
        let raw = "The report.\n<system-reminder>\nmodel only\n</system-reminder>\nagentId: a1b2c3 (for resuming)\n<usage>total_tokens: 1200\ntool_uses: 3</usage>";
        assert_eq!(
            display_output(None, "", Some(raw)).as_deref(),
            Some("The report.")
        );
    }

    #[test]
    fn usage_inside_a_result_is_the_tools_text_and_stays() {
        let file = "     1\t<usage>\n     2\t  cargo run\n     3\t</usage>\n     4\tdone";
        let raw = format!("{file}\n<system-reminder>\nmodel only\n</system-reminder>\n");
        assert_eq!(display_output(None, "", Some(&raw)).as_deref(), Some(file));
        let inline = "Run it as: tool <usage>--help</usage>";
        assert_eq!(strip_model_only_text(inline), inline);
        let middle = "<usage>keep</usage>\nmore output";
        assert_eq!(strip_model_only_text(middle), middle);
        let help = "error: missing argument\n<usage>\n  tool <path>\n</usage>";
        assert_eq!(strip_model_only_text(help), help);
    }

    #[test]
    fn a_raw_block_array_becomes_text_and_images_become_placeholders() {
        let raw = json!([
            { "type": "text", "text": "Screenshot taken" },
            { "type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png" }
        ])
        .to_string();
        assert_eq!(
            display_output(None, "", Some(&raw)).as_deref(),
            Some("Screenshot taken\n[image: image/png]")
        );
    }

    #[test]
    fn a_plain_raw_result_needs_no_display_copy() {
        assert_eq!(display_output(None, "", Some("ok\n")), None);
    }

    #[test]
    fn a_fenced_command_output_is_unwrapped_and_a_terminal_block_reads_its_output() {
        let fenced = json!([{
            "type": "content",
            "content": { "type": "text", "text": "```console\nline one\nline two\n```" }
        }]);
        assert_eq!(
            display_output(Some(&fenced), "", None).as_deref(),
            Some("line one\nline two")
        );
        let terminal = json!([{ "type": "terminal", "terminalId": "call-1" }]);
        assert_eq!(
            display_output(Some(&terminal), "built\n", None).as_deref(),
            Some("built")
        );
    }

    #[test]
    fn a_crlf_fenced_output_is_unwrapped_whole() {
        let fenced = json!([{
            "type": "content",
            "content": { "type": "text", "text": "```console\r\nline one\r\nline two\r\n```" }
        }]);
        assert_eq!(
            display_output(Some(&fenced), "", None).as_deref(),
            Some("line one\r\nline two")
        );
        let raw = "out\r\n<system-reminder>\r\nmodel only\r\n</system-reminder>\r\nmore\r\n";
        assert_eq!(
            display_output(None, "", Some(raw)).as_deref(),
            Some("out\r\nmore")
        );
    }

    #[test]
    fn diffs_are_read_from_diff_blocks_only() {
        let content = json!([
            { "type": "diff", "path": "/w/a.rs", "oldText": "a", "newText": "b" },
            { "type": "diff", "path": "/w/new.rs", "oldText": null, "newText": "c" },
            { "type": "content", "content": { "type": "text", "text": "edited" } }
        ]);
        let (diffs, truncated) = content_diffs(Some(&content));
        assert!(!truncated);
        assert_eq!(diffs.len(), 2);
        assert_eq!(diffs[0].old_text.as_deref(), Some("a"));
        assert_eq!(diffs[1].old_text, None);
        assert_eq!(diffs[1].new_text, "c");
    }

    #[test]
    fn full_detail_keeps_only_what_the_row_had_to_cut() {
        let long = "x".repeat(AgentEventRawExtension::ROW_TEXT_LIMIT + 10);
        assert!(
            full_detail(
                Some("{}".into()),
                Some("ok".into()),
                None,
                Vec::new(),
                false
            )
            .is_none()
        );
        let detail = full_detail(
            Some("{}".into()),
            Some(long.clone()),
            None,
            Vec::new(),
            false,
        )
        .expect("a long output is kept in full");
        assert_eq!(detail.raw_input, None);
        assert_eq!(detail.raw_output.as_deref(), Some(long.as_str()));
    }

    #[test]
    fn a_running_tail_keeps_the_newest_lines() {
        let text: String = (0..2_000).map(|line| format!("line {line}\n")).collect();
        let tail = running_output_tail(&text);
        assert!(tail.len() < AgentEventRawExtension::ROW_TEXT_LIMIT);
        assert!(tail.starts_with("...\nline "));
        assert!(tail.ends_with("line 1999\n"));
    }
}
