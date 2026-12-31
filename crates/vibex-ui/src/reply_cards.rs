//! Platform-neutral DSL parser and typed data model for Vibex inline reply cards.
//!
//! Agents can embed structured cards inside Markdown prose using fenced blocks
//! tagged ```` ```vibex-card <kind> ```` (or ```` ```vibex-card:<kind> ````)
//! with a typed top header section followed by a Markdown table, task list, or
//! raw payload. Desktop (GPUI), Bot Space (NSH), Mobile (NSH), and TUI
//! (Ratatui) all share this parser and degrade cleanly to plain Markdown when
//! cards are disabled or partially streamed.

use std::ops::Range;

use ::markdown::{Constructs, ParseOptions, mdast};

use crate::markdown::{CJK_EMPHASIS_MARK, mark_cjk_emphasis};

/// Canonical fenced code-block language tag for Vibex inline cards.
pub const REPLY_CARD_LANGUAGE: &str = "vibex-card";

/// Focused Vibex workbench inline card families.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReplyCardKind {
    /// Side-by-side option comparison table (`recommended:` highlights winner column).
    Matrix,
    /// Compact numeric KPI tiles (`Metric | Value | Delta`).
    Kpi,
    /// Quantitative bar/column/line/area/stacked/donut visualization.
    Chart,
    /// Capacity, token budget, or quota utilization meters (`Resource | Used | Limit | Note`).
    Quota,
    /// Verification checks, CI gates, and rollout step progress (`Item | Status | Detail`).
    Status,
    /// Highlighted takeaways (`Point | Detail | Metric`) or key-value facts (`Field | Value`).
    Summary,
    /// Clickable documentation, PR, issue, and external URL references (`Label | URL | Status | Detail`).
    Refs,
    /// Clickable workspace modified files with `+add -del` diff counts (`File | Delta | Summary`).
    Changeset,
    /// Chronological events, release stages, or incident milestones (`When | Event | Detail | Status`).
    Milestones,
    /// Annotated code excerpt (`syntax:`, `path:`) with optional callout table (`Callout | Explanation`).
    Snippet,
    /// Interactive checkable action items (`Action | Guidance`).
    Checklist,
    /// Copy-ready draft email, PR description, or announcement (`recipient:`, `subject:`, `---` body).
    Compose,
    /// Interactive single-choice decision cards (`Option | Rationale | Impact`).
    Pick,
    /// Interactive multi-question quick selector (`Prompt | Choices | Default`).
    Survey,
    /// Interactive parameter adjustment form (`Param | Value | Unit`).
    Params,
    /// Self-contained HTML/SVG micro-widget (Full Intelligent UI mode only).
    Widget,
    /// General structured data table fallback.
    Table,
}

impl ReplyCardKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Matrix => "matrix",
            Self::Kpi => "kpi",
            Self::Chart => "chart",
            Self::Quota => "quota",
            Self::Status => "status",
            Self::Summary => "summary",
            Self::Refs => "refs",
            Self::Changeset => "changeset",
            Self::Milestones => "milestones",
            Self::Snippet => "snippet",
            Self::Checklist => "checklist",
            Self::Compose => "compose",
            Self::Pick => "pick",
            Self::Survey => "survey",
            Self::Params => "params",
            Self::Widget => "widget",
            Self::Table => "table",
        }
    }

    /// Whether this card captures user selection/submission to send a follow-up reply.
    pub const fn is_interactive_reply(self) -> bool {
        matches!(self, Self::Pick | Self::Survey | Self::Params)
    }

    /// Whether this card supports toggling between visual layout and raw data table.
    pub const fn supports_table_toggle(self) -> bool {
        matches!(self, Self::Chart | Self::Kpi)
    }

    /// Whether this card carries a verbatim body payload rather than a primary table.
    const fn has_raw_body(self) -> bool {
        matches!(self, Self::Snippet | Self::Compose | Self::Widget)
    }
}

/// Semantic execution/verification status parsed from status cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReplyCardState {
    Passed,
    Failed,
    Warning,
    Active,
    Pending,
}

/// Layout family selected for [`ReplyCardKind::Summary`] cards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReplyCardSummaryLayout {
    /// Two-column key-value facts (`Field | Value`).
    Facts,
    /// Three-column highlighted takeaways (`Point | Detail | Metric`).
    Points,
    /// Four or more columns that would lose data in the 3-slot points layout.
    Table,
}

/// Typed header metadata parsed from the top section of a ```` ```vibex-card ```` block.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplyCardHeader {
    pub title: Option<String>,
    pub caption: Option<String>,
    pub recommended: Option<String>,
    pub variant: Option<String>,
    pub unit: Option<String>,
    pub baseline: Option<String>,
    pub path: Option<String>,
    pub syntax: Option<String>,
    pub recipient: Option<String>,
    pub subject: Option<String>,
    pub action: Option<String>,
}

impl ReplyCardHeader {
    fn set_field(&mut self, key: &str, value: String) -> bool {
        let slot = match key {
            "title" => &mut self.title,
            "caption" => &mut self.caption,
            "recommended" => &mut self.recommended,
            "variant" => &mut self.variant,
            "unit" => &mut self.unit,
            "baseline" => &mut self.baseline,
            "path" => &mut self.path,
            "syntax" => &mut self.syntax,
            "recipient" => &mut self.recipient,
            "subject" => &mut self.subject,
            "action" => &mut self.action,
            _ => return false,
        };
        if !value.is_empty() {
            *slot = Some(value);
        }
        true
    }
}

/// Parsed inline reply card ready for cross-surface rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyCard {
    pub kind: ReplyCardKind,
    pub raw_kind: String,
    pub header: ReplyCardHeader,
    pub headers: Option<Vec<String>>,
    pub rows: Vec<Vec<String>>,
    pub raw_body: Option<String>,
    pub fallback_text: Vec<String>,
    pub done: bool,
}

impl ReplyCard {
    pub fn title(&self) -> Option<&str> {
        non_empty(self.header.title.as_deref()).or_else(|| {
            (self.kind == ReplyCardKind::Compose)
                .then(|| non_empty(self.header.subject.as_deref()))
                .flatten()
        })
    }

    pub fn caption(&self) -> Option<&str> {
        non_empty(self.header.caption.as_deref())
    }

    pub fn recommended(&self) -> Option<&str> {
        non_empty(self.header.recommended.as_deref())
    }

    pub fn chart_variant(&self) -> &str {
        non_empty(self.header.variant.as_deref()).unwrap_or("bar")
    }

    pub fn unit(&self) -> Option<&str> {
        non_empty(self.header.unit.as_deref())
    }

    pub fn baseline(&self) -> Option<&str> {
        non_empty(self.header.baseline.as_deref())
    }

    pub fn path(&self) -> Option<&str> {
        non_empty(self.header.path.as_deref())
    }

    pub fn syntax(&self) -> Option<&str> {
        non_empty(self.header.syntax.as_deref())
    }

    pub fn recipient(&self) -> Option<&str> {
        non_empty(self.header.recipient.as_deref())
    }

    pub fn subject(&self) -> Option<&str> {
        non_empty(self.header.subject.as_deref())
    }

    pub fn action_label(&self) -> Option<&str> {
        non_empty(self.header.action.as_deref())
    }

    /// Selects the structured layout for [`ReplyCardKind::Summary`] cards:
    /// 2-column facts (`Field | Value`), 3-column highlighted takeaways
    /// (`Point | Detail | Metric`), or a full table when 4+ columns are present.
    pub fn summary_layout(&self) -> ReplyCardSummaryLayout {
        let col_count = self
            .headers
            .as_ref()
            .map_or(0, Vec::len)
            .max(self.rows.iter().map(Vec::len).max().unwrap_or(0));
        if col_count >= 4 {
            ReplyCardSummaryLayout::Table
        } else if col_count >= 3
            || self
                .rows
                .iter()
                .any(|row| row.get(2).is_some_and(|cell| !cell.trim().is_empty()))
        {
            ReplyCardSummaryLayout::Points
        } else {
            ReplyCardSummaryLayout::Facts
        }
    }

    /// Distinguishes 3-column highlighted takeaways (`Point | Detail | Metric`)
    /// from 2-column key-value facts (`Field | Value`) for [`ReplyCardKind::Summary`].
    pub fn summary_uses_points_layout(&self) -> bool {
        self.summary_layout() == ReplyCardSummaryLayout::Points
    }

    /// Plain-text summary used by search indexing and accessibility labels.
    pub fn plain_summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(title) = self.title() {
            parts.push(title.to_string());
        }
        if let Some(headers) = self.headers.as_ref() {
            let joined = headers
                .iter()
                .filter(|cell| !cell.is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join(" | ");
            if !joined.is_empty() {
                parts.push(joined);
            }
        }
        for row in &self.rows {
            let joined = row
                .iter()
                .filter(|cell| !cell.is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join(" | ");
            if !joined.is_empty() {
                parts.push(joined);
            }
        }
        if let Some(raw) = self.raw_body.as_deref()
            && !raw.trim().is_empty()
        {
            parts.push(raw.trim().to_string());
        }
        if parts.is_empty() && !self.fallback_text.is_empty() {
            parts.extend(self.fallback_text.iter().cloned());
        }
        parts.join("\n")
    }

    /// Lossless Markdown representation for copying or fallback presentation.
    pub fn to_markdown(&self) -> String {
        if matches!(self.kind, ReplyCardKind::Snippet | ReplyCardKind::Widget)
            && let Some(raw) = self.raw_body.as_deref()
        {
            return raw.trim().to_string();
        }
        if self.kind == ReplyCardKind::Compose {
            let mut lines = Vec::new();
            if let Some(recipient) = self.recipient() {
                lines.push(format!("To: {recipient}"));
            }
            if let Some(subject) = self.subject() {
                lines.push(format!("Subject: {subject}"));
            }
            if !lines.is_empty() {
                lines.push(String::new());
            }
            if let Some(raw) = self.raw_body.as_deref() {
                lines.push(raw.trim().to_string());
            }
            return lines.join("\n");
        }
        let mut out = String::new();
        if let Some(title) = self.title() {
            out.push_str("### ");
            out.push_str(title);
            out.push_str("\n\n");
        }
        if let Some(headers) = self.headers.as_ref()
            && !headers.is_empty()
        {
            let cols = headers
                .len()
                .max(self.rows.iter().map(Vec::len).max().unwrap_or(0));
            let push_row = |buf: &mut String, cells: &[String]| {
                buf.push('|');
                for idx in 0..cols {
                    buf.push(' ');
                    let cell = cells.get(idx).map(String::as_str).unwrap_or("");
                    buf.push_str(&cell.replace('|', "\\|"));
                    buf.push_str(" |");
                }
                buf.push('\n');
            };
            push_row(&mut out, headers);
            out.push('|');
            for _ in 0..cols {
                out.push_str(" --- |");
            }
            out.push('\n');
            for row in &self.rows {
                push_row(&mut out, row);
            }
        } else if !self.fallback_text.is_empty() {
            out.push_str(&self.fallback_text.join("\n"));
        }
        if let Some(caption) = self.caption() {
            if !out.ends_with('\n') && !out.is_empty() {
                out.push('\n');
            }
            out.push('\n');
            out.push_str(caption);
        }
        out.trim().to_string()
    }
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}

/// Recognizes fenced code blocks tagged ```` ```vibex-card <kind> ```` or
/// ```` ```vibex-card:<kind> ```` and extracts the optional card kind meta.
pub fn extract_reply_card_fence_meta<'a>(
    language: Option<&'a str>,
    meta: Option<&'a str>,
) -> Option<Option<&'a str>> {
    let lang = language?.trim();
    if lang.eq_ignore_ascii_case(REPLY_CARD_LANGUAGE) {
        return Some(meta.map(str::trim).filter(|s| !s.is_empty()));
    }
    let prefix_len = REPLY_CARD_LANGUAGE.len();
    if lang.len() > prefix_len + 1
        && lang[..prefix_len].eq_ignore_ascii_case(REPLY_CARD_LANGUAGE)
        && lang.as_bytes()[prefix_len] == b':'
    {
        let inline_kind = lang[prefix_len + 1..].trim();
        if !inline_kind.is_empty() {
            return Some(Some(inline_kind));
        }
        return Some(meta.map(str::trim).filter(|s| !s.is_empty()));
    }
    None
}

/// Parses a raw Markdown fence info string (everything after ```` ``` ````)
/// and returns `Some(kind_meta)` when the fence declares a Vibex inline card.
pub fn parse_reply_card_fence_info(info: &str) -> Option<Option<String>> {
    let trimmed = info.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let first = parts.next().unwrap_or("");
    let rest = parts.next().map(str::trim).filter(|s| !s.is_empty());
    extract_reply_card_fence_meta(Some(first), rest).map(|meta| meta.map(str::to_string))
}

/// Extracts the normalized card kind token from fence metadata, defaulting to `"table"`.
pub fn reply_card_name(meta: Option<&str>) -> String {
    let raw = meta.unwrap_or("").trim();
    if raw.is_empty() {
        return "table".to_string();
    }
    let token = raw
        .split_whitespace()
        .next()
        .unwrap_or("table")
        .trim_start_matches(':')
        .to_ascii_lowercase();
    if token.is_empty() {
        "table".to_string()
    } else {
        token
    }
}

fn resolve_kind_and_variant(name: &str) -> (ReplyCardKind, Option<&'static str>) {
    match name {
        "matrix" => (ReplyCardKind::Matrix, None),
        "kpi" => (ReplyCardKind::Kpi, None),
        "chart" => (ReplyCardKind::Chart, None),
        "bar" => (ReplyCardKind::Chart, Some("bar")),
        "column" => (ReplyCardKind::Chart, Some("column")),
        "line" => (ReplyCardKind::Chart, Some("line")),
        "area" => (ReplyCardKind::Chart, Some("area")),
        "stacked" => (ReplyCardKind::Chart, Some("stacked")),
        "donut" => (ReplyCardKind::Chart, Some("donut")),
        "quota" => (ReplyCardKind::Quota, None),
        "status" => (ReplyCardKind::Status, None),
        "summary" => (ReplyCardKind::Summary, None),
        "refs" => (ReplyCardKind::Refs, None),
        "changeset" => (ReplyCardKind::Changeset, None),
        "milestones" => (ReplyCardKind::Milestones, None),
        "snippet" => (ReplyCardKind::Snippet, None),
        "checklist" => (ReplyCardKind::Checklist, None),
        "compose" => (ReplyCardKind::Compose, None),
        "pick" => (ReplyCardKind::Pick, None),
        "survey" => (ReplyCardKind::Survey, None),
        "params" => (ReplyCardKind::Params, None),
        "widget" => (ReplyCardKind::Widget, None),
        _ => (ReplyCardKind::Table, None),
    }
}

/// Parses a fenced ```` ```vibex-card <kind> ```` payload into a typed [`ReplyCard`].
pub fn parse_reply_card(meta: Option<&str>, source: &str, done: bool) -> ReplyCard {
    let raw_kind = reply_card_name(meta);
    let (kind, preset_variant) = resolve_kind_and_variant(&raw_kind);
    let mut header = ReplyCardHeader::default();
    if let Some(variant) = preset_variant {
        header.variant = Some(variant.to_string());
    }

    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed_source = normalized.strip_suffix('\n').unwrap_or(&normalized);
    let all_lines: Vec<&str> = if trimmed_source.is_empty() {
        Vec::new()
    } else {
        trimmed_source.split('\n').collect()
    };

    let (body_start, had_frontmatter) = parse_header_section(&all_lines, done, &mut header);
    let effective_end = trim_streaming_fence_tail(&all_lines, done);
    let body_slice = &all_lines[body_start.min(effective_end)..effective_end];

    let mut headers: Option<Vec<String>> = None;
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut raw_body: Option<String> = None;

    if kind.has_raw_body() {
        let (body, callout_lines) = parse_raw_body_section(kind, body_slice, had_frontmatter, done);
        raw_body = body;
        if !callout_lines.is_empty() {
            parse_tabular_body(callout_lines, done, &mut headers, &mut rows);
        }
    } else {
        parse_tabular_body(body_slice, done, &mut headers, &mut rows);
    }

    let fallback_text =
        if done && rows.is_empty() && raw_body.as_deref().is_none_or(|b| b.trim().is_empty()) {
            body_slice
                .iter()
                .filter(|line| !line.trim().is_empty() && !is_divider_line(line))
                .map(|line| line.trim().trim_start_matches('#').trim().to_string())
                .filter(|line| !line.is_empty())
                .collect()
        } else {
            Vec::new()
        };

    normalize_card_semantics(kind, &mut header, &mut headers, &mut rows);

    ReplyCard {
        kind,
        raw_kind,
        header,
        headers,
        rows,
        raw_body,
        fallback_text,
        done,
    }
}

/// Phase 1: reads either an optional YAML frontmatter block (`---` ... `---`)
/// or leading header directives (`key: value`, `key = value`, `@key value`)
/// strictly at the top of the card before the body starts.
fn parse_header_section(lines: &[&str], done: bool, header: &mut ReplyCardHeader) -> (usize, bool) {
    let mut idx = 0usize;
    while idx < lines.len() && lines[idx].trim().is_empty() {
        idx += 1;
    }
    if idx >= lines.len() {
        return (idx, false);
    }

    // YAML-style frontmatter block: `---` ... `---`.
    if is_divider_line(lines[idx]) {
        let mut cursor = idx + 1;
        while cursor < lines.len() {
            if is_divider_line(lines[cursor]) {
                return (cursor + 1, true);
            }
            let partial = !done && cursor + 1 == lines.len();
            if let Some((key, value)) = parse_header_directive(lines[cursor])
                && (!partial || key == "title")
            {
                header.set_field(&key, value);
            }
            cursor += 1;
        }
        // Unclosed frontmatter while streaming: wait for the closing `---`.
        return (lines.len(), true);
    }

    // Leading key-value header lines before body begins.
    let mut saw_any = false;
    while idx < lines.len() {
        let line = lines[idx];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if saw_any {
                idx += 1;
            }
            break;
        }
        if is_divider_line(trimmed) {
            idx += 1;
            break;
        }
        if looks_like_table_line(line) {
            break;
        }
        let Some((key, value)) = parse_header_directive(line) else {
            break;
        };
        let partial = !done && idx + 1 == lines.len();
        if !partial || key == "title" {
            if !header.set_field(&key, value) {
                break;
            }
            saw_any = true;
        } else {
            // Hold back the final incomplete header line while streaming.
            return (lines.len(), false);
        }
        idx += 1;
    }
    (idx, false)
}

fn parse_header_directive(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Supports `@key value`, `@key: value`, `key: value`, or `key = value`.
    if let Some(after_at) = trimmed.strip_prefix('@') {
        if let Some((k, rest)) = after_at.split_once(':') {
            return valid_header_pair(k, rest);
        }
        if let Some((k, rest)) = after_at.split_once('=') {
            return valid_header_pair(k, rest);
        }
        let mut parts = after_at.splitn(2, char::is_whitespace);
        let k = parts.next()?;
        let rest = parts.next().unwrap_or("");
        return valid_header_pair(k, rest);
    }
    if let Some((k, rest)) = trimmed.split_once(':') {
        return valid_header_pair(k, rest);
    }
    if let Some((k, rest)) = trimmed.split_once('=') {
        return valid_header_pair(k, rest);
    }
    None
}

fn valid_header_pair(raw_key: &str, raw_value: &str) -> Option<(String, String)> {
    let key = raw_key.trim();
    if key.is_empty()
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphabetic() || b == b'_' || b == b'-')
    {
        return None;
    }
    let normalized_key = key.to_ascii_lowercase();
    if !matches!(
        normalized_key.as_str(),
        "title"
            | "caption"
            | "recommended"
            | "variant"
            | "unit"
            | "baseline"
            | "path"
            | "syntax"
            | "recipient"
            | "subject"
            | "action"
    ) {
        return None;
    }
    Some((normalized_key, strip_matching_quotes(raw_value.trim())))
}

fn strip_matching_quotes(value: &str) -> String {
    if value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')))
    {
        value[1..value.len() - 1].to_string()
    } else {
        value.to_string()
    }
}

fn trim_streaming_fence_tail(lines: &[&str], done: bool) -> usize {
    if !done
        && lines
            .last()
            .is_some_and(|line| !line.is_empty() && line.bytes().all(|b| b == b'`'))
    {
        lines.len().saturating_sub(1)
    } else {
        lines.len()
    }
}

fn parse_raw_body_section<'a>(
    kind: ReplyCardKind,
    lines: &'a [&'a str],
    had_frontmatter: bool,
    done: bool,
) -> (Option<String>, &'a [&'a str]) {
    let mut start = 0usize;
    while start < lines.len() && lines[start].trim().is_empty() {
        start += 1;
    }
    if !had_frontmatter && lines.get(start).is_some_and(|line| is_divider_line(line)) {
        start += 1;
        while start < lines.len() && lines[start].trim().is_empty() {
            start += 1;
        }
    }
    let slice = &lines[start..];

    if kind == ReplyCardKind::Snippet {
        if let Some(table_at) = find_trailing_callout_table(slice) {
            let code_end = slice[..table_at]
                .iter()
                .rposition(|line| !line.trim().is_empty() && !is_divider_line(line))
                .map_or(0, |pos| pos + 1);
            let code = unwrap_optional_code_fence(&slice[..code_end].join("\n"));
            return (Some(code), &slice[table_at..]);
        }
        return (Some(unwrap_optional_code_fence(&slice.join("\n"))), &[]);
    }

    if !done && slice.is_empty() {
        return (None, &[]);
    }
    let body = unwrap_optional_code_fence(&slice.join("\n"));
    (Some(body), &[])
}

fn find_trailing_callout_table(lines: &[&str]) -> Option<usize> {
    for i in 1..lines.len() {
        let preceded_by_break = lines[i - 1].trim().is_empty() || is_divider_line(lines[i - 1]);
        if preceded_by_break
            && looks_like_table_line(lines[i])
            && lines.get(i + 1).is_some_and(|next| is_table_rule_row(next))
        {
            return Some(i);
        }
    }
    None
}

fn unwrap_optional_code_fence(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.starts_with("```")
        && let Some(first_nl) = trimmed.find('\n')
    {
        let inner = &trimmed[first_nl + 1..];
        return inner
            .trim_end()
            .strip_suffix("```")
            .unwrap_or(inner)
            .trim_end()
            .to_string();
    }
    body.to_string()
}

fn is_divider_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.len() >= 3 && trimmed.bytes().all(|b| b == b'-')
}

fn looks_like_table_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with('|') || line.contains(" | ")
}

fn parse_tabular_body(
    lines: &[&str],
    done: bool,
    headers: &mut Option<Vec<String>>,
    rows: &mut Vec<Vec<String>>,
) {
    let mut saw_table_header = false;
    for (idx, &line) in lines.iter().enumerate() {
        let partial = !done && idx + 1 == lines.len();
        let trimmed = line.trim();
        if trimmed.is_empty() || is_divider_line(trimmed) {
            continue;
        }
        if looks_like_table_line(line) {
            if partial || is_table_rule_row(line) {
                continue;
            }
            let cells = split_table_cells(line);
            if headers.is_some() {
                rows.push(cells);
            } else {
                *headers = Some(cells);
                saw_table_header = true;
            }
            continue;
        }
        if !saw_table_header && let Some((label, status)) = parse_task_list_line(line) {
            if partial {
                continue;
            }
            if headers.is_none() {
                *headers = Some(vec![String::new(), String::new()]);
            }
            rows.push(vec![label, status]);
        }
    }
}

fn is_table_rule_row(line: &str) -> bool {
    let trimmed = line.trim().trim_matches('|').trim();
    if trimmed.is_empty() {
        return false;
    }
    let mut has_dashes = false;
    for segment in trimmed.split('|') {
        let cell = segment.trim();
        if cell.is_empty() {
            return false;
        }
        let inner = cell
            .strip_prefix(':')
            .unwrap_or(cell)
            .strip_suffix(':')
            .unwrap_or(cell);
        if inner.is_empty() || !inner.bytes().all(|b| b == b'-') {
            return false;
        }
        has_dashes = true;
    }
    has_dashes
}

fn split_table_cells(line: &str) -> Vec<String> {
    let mut trimmed = line.trim();
    if let Some(rest) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        && rest.contains(" | ")
    {
        trimmed = rest.trim();
    }
    if let Some(rest) = trimmed.strip_prefix('|') {
        trimmed = rest;
    }
    if trimmed.ends_with('|') && !trimmed.ends_with("\\|") {
        trimmed = &trimmed[..trimmed.len() - 1];
    }

    let mut cells = Vec::new();
    let mut current = String::new();
    let mut chars = trimmed.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && chars.peek() == Some(&'|') {
            chars.next();
            current.push('|');
        } else if ch == '|' {
            cells.push(current.trim().to_string());
            current.clear();
        } else {
            current.push(ch);
        }
    }
    cells.push(current.trim().to_string());
    cells
}

fn parse_task_list_line(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim_start();
    let rest = if let Some(after) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
    {
        after
    } else {
        let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 {
            return None;
        }
        trimmed[digits..].strip_prefix(". ")?
    };
    let rest = rest.trim();
    if rest.is_empty() {
        return None;
    }
    if rest.len() >= 4 && rest.starts_with('[') && rest.as_bytes()[2] == b']' {
        let state = match rest.as_bytes()[1] {
            b'x' | b'X' => "passed",
            b' ' => "pending",
            b'~' | b'-' => "active",
            _ => "",
        };
        return Some((rest[3..].trim().to_string(), state.to_string()));
    }
    Some((rest.to_string(), String::new()))
}

fn strip_recommendation_marker(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if let Some(stem) = trimmed.strip_suffix(" *") {
        let clean = stem.trim();
        if !clean.is_empty() {
            return Some(clean.to_string());
        }
    }
    for suffix in ["[recommended]", "(recommended)", "（推荐）", "（推薦）"] {
        if trimmed.len() > suffix.len() {
            let split_at = trimmed.len() - suffix.len();
            if trimmed.is_char_boundary(split_at)
                && trimmed[split_at..].eq_ignore_ascii_case(suffix)
            {
                let clean = trimmed[..split_at].trim();
                if !clean.is_empty() {
                    return Some(clean.to_string());
                }
            }
        }
    }
    None
}

fn normalize_card_semantics(
    kind: ReplyCardKind,
    header: &mut ReplyCardHeader,
    headers: &mut Option<Vec<String>>,
    rows: &mut [Vec<String>],
) {
    if kind == ReplyCardKind::Pick {
        for row in rows.iter_mut() {
            if let Some(first) = row.first_mut()
                && let Some(clean) = strip_recommendation_marker(first)
            {
                *first = clean.clone();
                if header.recommended.is_none() {
                    header.recommended = Some(clean);
                }
            }
        }
    }

    if kind == ReplyCardKind::Matrix
        && let Some(head) = headers.as_mut()
    {
        for col in head.iter_mut().skip(1) {
            if let Some(clean) = strip_recommendation_marker(col) {
                *col = clean.clone();
                if header.recommended.is_none() {
                    header.recommended = Some(clean);
                }
            }
        }
    }
}

/// Parses a number from a cell value (supporting commas, currency symbols,
/// percentages, and trailing unit/magnitude suffixes).
pub fn parse_numeric_value(raw: &str) -> Option<f64> {
    let trimmed = raw.trim().replace(',', "").replace('\u{2212}', "-");
    let trimmed = trimmed
        .trim_start_matches(['$', '€', '£', '¥', '+', '~', '≈'])
        .trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut end = 0usize;
    let bytes = trimmed.as_bytes();
    if bytes.first() == Some(&b'-') {
        end = 1;
    }
    let mut saw_digit = false;
    let mut saw_dot = false;
    while end < bytes.len() {
        let b = bytes[end];
        if b.is_ascii_digit() {
            saw_digit = true;
            end += 1;
        } else if b == b'.' && !saw_dot {
            saw_dot = true;
            end += 1;
        } else {
            break;
        }
    }
    if !saw_digit {
        return None;
    }
    let mut value = trimmed[..end].parse::<f64>().ok()?;
    let suffix = trimmed[end..].trim().to_ascii_lowercase();
    match suffix.as_str() {
        "k" => value *= 1_000.0,
        "m" => value *= 1_000_000.0,
        "b" => value *= 1_000_000_000.0,
        _ => {}
    }
    value.is_finite().then_some(value)
}

/// Extracts a trailing unit label from a numeric cell (e.g. `"180 ms"` -> `"ms"`).
pub fn extract_unit(raw: &str) -> String {
    let trimmed = raw.trim();
    let idx = trimmed
        .find(|ch: char| {
            !ch.is_ascii_digit()
                && !matches!(
                    ch,
                    '.' | ',' | '-' | '+' | '\u{2212}' | ' ' | '$' | '€' | '£' | '¥'
                )
        })
        .unwrap_or(trimmed.len());
    trimmed[idx..].trim().to_string()
}

/// Whether smaller values indicate improvement for a unit (latency, memory, size).
pub fn lower_is_better_unit(unit: &str) -> bool {
    matches!(
        unit.trim().to_ascii_lowercase().as_str(),
        "ms" | "s" | "sec" | "secs" | "min" | "mins" | "b" | "kb" | "mb" | "gb" | "kib" | "mib"
    )
}

/// Classifies a status cell into a semantic [`ReplyCardState`].
pub fn classify_state_token(raw: &str) -> ReplyCardState {
    let lower = raw.trim().to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "ok" | "pass"
            | "passed"
            | "done"
            | "complete"
            | "completed"
            | "ready"
            | "merged"
            | "success"
            | "✓"
            | "✔"
            | "✅"
            | "通过"
            | "完成"
            | "已完成"
            | "正常"
    ) {
        return ReplyCardState::Passed;
    }
    if matches!(
        lower.as_str(),
        "bad"
            | "fail"
            | "failed"
            | "error"
            | "broken"
            | "blocked"
            | "closed"
            | "×"
            | "✗"
            | "✘"
            | "❌"
            | "失败"
            | "错误"
            | "阻塞"
    ) {
        return ReplyCardState::Failed;
    }
    if matches!(
        lower.as_str(),
        "warn" | "warning" | "degraded" | "partial" | "flaky" | "⚠" | "警告" | "注意" | "部分"
    ) {
        return ReplyCardState::Warning;
    }
    if matches!(
        lower.as_str(),
        "run"
            | "running"
            | "doing"
            | "wip"
            | "in_progress"
            | "in-progress"
            | "in progress"
            | "active"
            | "now"
            | "进行中"
            | "执行中"
            | "处理中"
    ) {
        return ReplyCardState::Active;
    }
    ReplyCardState::Pending
}

pub fn is_yes_token(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "✓" | "✔" | "✅" | "是" | "有" | "支持" | "可以" | "能" | "yes" | "true" | "supported"
    )
}

pub fn is_no_token(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "×" | "✗"
            | "✘"
            | "❌"
            | "否"
            | "无"
            | "不支持"
            | "没有"
            | "不行"
            | "不能"
            | "no"
            | "none"
            | "false"
            | "—"
            | "–"
            | "-"
            | "n/a"
    )
}

/// Parses `+42 -12` / `+42 −12` line diff counts from a `changeset` cell.
pub fn parse_file_diff_counts(raw: &str) -> (Option<u64>, Option<u64>) {
    let mut added = None;
    let mut removed = None;
    for token in raw.split_whitespace() {
        if let Some(num) = token.strip_prefix('+') {
            if let Ok(v) = num.parse::<u64>() {
                added = Some(v);
            }
        } else if let Some(num) = token
            .strip_prefix('-')
            .or_else(|| token.strip_prefix('\u{2212}'))
            && let Ok(v) = num.parse::<u64>()
        {
            removed = Some(v);
        }
    }
    (added, removed)
}

/// Splits comma/Chinese-comma separated options in `survey` cells.
pub fn split_option_list(raw: &str) -> Vec<String> {
    raw.split([',', '，', '、'])
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

/// Inline text styling flags extracted from a Vibex card cell or title.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InlineStyleFlags {
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    pub code: bool,
    pub link: bool,
}

impl InlineStyleFlags {
    /// Returns true when no inline Markdown formatting applies.
    pub const fn is_plain(self) -> bool {
        !self.bold && !self.italic && !self.strikethrough && !self.code && !self.link
    }
}

/// One contiguous inline-styled slice of a [`ParsedInlineMarkdown`] string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InlineMarkdownSegment<'a> {
    pub text: &'a str,
    pub flags: InlineStyleFlags,
    pub link_url: Option<&'a str>,
}

/// Parsed inline-only Markdown result with stripped display text, styled byte
/// ranges, inline-code pill ranges, and clickable link destinations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedInlineMarkdown {
    pub text: String,
    pub spans: Vec<(Range<usize>, InlineStyleFlags)>,
    pub code_ranges: Vec<Range<usize>>,
    pub links: Vec<(Range<usize>, String)>,
}

impl ParsedInlineMarkdown {
    /// Returns true when the parsed text has neither inline styles nor links.
    pub fn is_plain(&self) -> bool {
        self.spans.is_empty() && self.links.is_empty()
    }

    /// Splits [`Self::text`] into ordered, contiguous styled segments covering
    /// the full display text for rich text renderers.
    pub fn segments(&self) -> Vec<InlineMarkdownSegment<'_>> {
        if self.text.is_empty() {
            return Vec::new();
        }
        if self.is_plain() {
            return vec![InlineMarkdownSegment {
                text: self.text.as_str(),
                flags: InlineStyleFlags::default(),
                link_url: None,
            }];
        }

        let len = self.text.len();
        let mut cuts = Vec::with_capacity(self.spans.len() * 2 + self.links.len() * 2 + 2);
        cuts.push(0);
        cuts.push(len);
        for (range, _) in &self.spans {
            cuts.push(range.start.min(len));
            cuts.push(range.end.min(len));
        }
        for (range, _) in &self.links {
            cuts.push(range.start.min(len));
            cuts.push(range.end.min(len));
        }
        cuts.sort_unstable();
        cuts.dedup();

        let mut out = Vec::with_capacity(cuts.len().saturating_sub(1));
        for win in cuts.windows(2) {
            let (start, end) = (win[0], win[1]);
            if start >= end
                || !self.text.is_char_boundary(start)
                || !self.text.is_char_boundary(end)
            {
                continue;
            }
            let mut flags = InlineStyleFlags::default();
            for (range, span_flags) in &self.spans {
                if range.start <= start && end <= range.end {
                    flags.bold |= span_flags.bold;
                    flags.italic |= span_flags.italic;
                    flags.strikethrough |= span_flags.strikethrough;
                    flags.code |= span_flags.code;
                    flags.link |= span_flags.link;
                }
            }
            let link_url = self
                .links
                .iter()
                .find(|(range, _)| range.start <= start && end <= range.end)
                .map(|(_, url)| url.as_str());
            if link_url.is_some() {
                flags.link = true;
            }
            out.push(InlineMarkdownSegment {
                text: &self.text[start..end],
                flags,
                link_url,
            });
        }
        out
    }
}

/// Returns true when an already-stripped visible trailing text string is too
/// long or multi-line to sit beside the primary column without squeezing it.
pub fn should_stack_visible_trailing_text(visible: &str, max_inline_cols: usize) -> bool {
    let trimmed = visible.trim();
    if trimmed.is_empty() {
        return false;
    }
    trimmed.contains('\n') || crate::ui_surface::display_text_width(trimmed) > max_inline_cols
}

/// Estimates the rendered display column width of a reply-card cell after
/// stripping inline Markdown delimiters (links, inline code, emphasis).
pub fn visible_cell_display_width(raw: &str) -> usize {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return 0;
    }
    if contains_inline_markdown_syntax(trimmed) {
        let parsed = parse_inline_markdown(trimmed);
        crate::ui_surface::display_text_width(parsed.text.trim())
    } else {
        crate::ui_surface::display_text_width(trimmed)
    }
}

/// Returns true when a trailing metadata/metric/status cell is too long or
/// multi-line to sit beside the primary column without cramping or squeezing
/// the row, so renderers should stack it cleanly below the primary content.
pub fn should_stack_trailing_cell(raw: &str, max_inline_cols: usize) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.contains('\n') {
        return true;
    }
    if contains_inline_markdown_syntax(trimmed) {
        let parsed = parse_inline_markdown(trimmed);
        should_stack_visible_trailing_text(&parsed.text, max_inline_cols)
    } else {
        should_stack_visible_trailing_text(trimmed, max_inline_cols)
    }
}

/// Returns true when `raw` may contain inline Markdown syntax requiring AST parsing.
pub fn contains_inline_markdown_syntax(raw: &str) -> bool {
    raw.bytes()
        .any(|b| matches!(b, b'`' | b'*' | b'_' | b'~' | b'[' | b'<' | b'\\' | b'&'))
        || raw.contains("http://")
        || raw.contains("https://")
}

fn inline_markdown_parse_options() -> ParseOptions {
    ParseOptions {
        constructs: Constructs {
            attention: true,
            autolink: true,
            character_escape: true,
            character_reference: true,
            code_text: true,
            gfm_autolink_literal: true,
            gfm_strikethrough: true,
            hard_break_escape: true,
            hard_break_trailing: true,
            label_start_image: true,
            label_start_link: true,
            label_end: true,
            // Keep block syntax inert so table cells like `#9262`, `- item`,
            // or `1. step` render as inline text rather than headings/lists.
            block_quote: false,
            code_indented: false,
            code_fenced: false,
            definition: false,
            frontmatter: false,
            gfm_footnote_definition: false,
            gfm_label_start_footnote: false,
            gfm_table: false,
            gfm_task_list_item: false,
            heading_atx: false,
            heading_setext: false,
            html_flow: false,
            html_text: false,
            list_item: false,
            math_flow: false,
            math_text: false,
            mdx_esm: false,
            mdx_expression_flow: false,
            mdx_expression_text: false,
            mdx_jsx_flow: false,
            mdx_jsx_text: false,
            thematic_break: false,
        },
        gfm_strikethrough_single_tilde: false,
        ..ParseOptions::default()
    }
}

fn push_inline_leaf(
    out: &mut ParsedInlineMarkdown,
    raw_piece: &str,
    strip_cjk_marks: bool,
    flags: InlineStyleFlags,
    link_url: Option<&str>,
) {
    let start = out.text.len();
    if strip_cjk_marks && raw_piece.contains(CJK_EMPHASIS_MARK) {
        for ch in raw_piece.chars() {
            if ch != CJK_EMPHASIS_MARK {
                out.text.push(ch);
            }
        }
    } else {
        out.text.push_str(raw_piece);
    }
    let end = out.text.len();
    if end <= start {
        return;
    }
    if !flags.is_plain() {
        out.spans.push((start..end, flags));
    }
    if flags.code {
        out.code_ranges.push(start..end);
    }
    if let Some(url) = link_url.filter(|u| !u.is_empty()) {
        if let Some((prev_range, prev_url)) = out.links.last_mut()
            && prev_range.end == start
            && prev_url == url
        {
            prev_range.end = end;
        } else {
            out.links.push((start..end, url.to_string()));
        }
    }
}

fn collect_inline_mdast(
    node: &mdast::Node,
    out: &mut ParsedInlineMarkdown,
    strip_cjk_marks: bool,
    flags: InlineStyleFlags,
    link_url: Option<&str>,
) {
    match node {
        mdast::Node::Root(root) => {
            for (ix, child) in root.children.iter().enumerate() {
                if ix > 0 && !out.text.is_empty() && !out.text.ends_with('\n') {
                    out.text.push('\n');
                }
                collect_inline_mdast(child, out, strip_cjk_marks, flags, link_url);
            }
        }
        mdast::Node::Paragraph(paragraph) => {
            for child in &paragraph.children {
                collect_inline_mdast(child, out, strip_cjk_marks, flags, link_url);
            }
        }
        mdast::Node::Text(text) => {
            push_inline_leaf(out, &text.value, strip_cjk_marks, flags, link_url);
        }
        mdast::Node::InlineCode(code) => {
            let code_flags = InlineStyleFlags {
                code: true,
                ..flags
            };
            push_inline_leaf(out, &code.value, strip_cjk_marks, code_flags, link_url);
        }
        mdast::Node::Strong(strong) => {
            let strong_flags = InlineStyleFlags {
                bold: true,
                ..flags
            };
            for child in &strong.children {
                collect_inline_mdast(child, out, strip_cjk_marks, strong_flags, link_url);
            }
        }
        mdast::Node::Emphasis(em) => {
            let em_flags = InlineStyleFlags {
                italic: true,
                ..flags
            };
            for child in &em.children {
                collect_inline_mdast(child, out, strip_cjk_marks, em_flags, link_url);
            }
        }
        mdast::Node::Delete(del) => {
            let del_flags = InlineStyleFlags {
                strikethrough: true,
                ..flags
            };
            for child in &del.children {
                collect_inline_mdast(child, out, strip_cjk_marks, del_flags, link_url);
            }
        }
        mdast::Node::Link(link) => {
            let url = link.url.trim();
            let link_flags = InlineStyleFlags {
                link: !url.is_empty(),
                ..flags
            };
            if link.children.is_empty() && !url.is_empty() {
                push_inline_leaf(out, url, strip_cjk_marks, link_flags, Some(url));
            } else {
                for child in &link.children {
                    collect_inline_mdast(
                        child,
                        out,
                        strip_cjk_marks,
                        link_flags,
                        (!url.is_empty()).then_some(url),
                    );
                }
            }
        }
        mdast::Node::Image(image) => {
            let label = if image.alt.is_empty() {
                image.url.as_str()
            } else {
                image.alt.as_str()
            };
            push_inline_leaf(out, label, strip_cjk_marks, flags, link_url);
        }
        mdast::Node::Break(_) => {
            out.text.push('\n');
        }
        mdast::Node::Html(html) => {
            push_inline_leaf(out, &html.value, strip_cjk_marks, flags, link_url);
        }
        other => {
            if let Some(children) = other.children() {
                for child in children {
                    collect_inline_mdast(child, out, strip_cjk_marks, flags, link_url);
                }
            }
        }
    }
}

/// Parses inline Markdown syntax (code spans, bold including CJK punctuation
/// boundaries, italics, double-tilde strikethrough, and links/autolinks) while
/// keeping block constructs inert so card labels like `#9262` or `- item` stay
/// inline.
pub fn parse_inline_markdown(raw: &str) -> ParsedInlineMarkdown {
    if raw.is_empty() || !contains_inline_markdown_syntax(raw) {
        return ParsedInlineMarkdown {
            text: raw.to_string(),
            spans: Vec::new(),
            code_ranges: Vec::new(),
            links: Vec::new(),
        };
    }

    let (marked, marks) = mark_cjk_emphasis(raw);
    let strip_cjk_marks = !marks.is_empty();
    let Ok(root) = ::markdown::to_mdast(&marked, &inline_markdown_parse_options()) else {
        return ParsedInlineMarkdown {
            text: raw.to_string(),
            spans: Vec::new(),
            code_ranges: Vec::new(),
            links: Vec::new(),
        };
    };

    let mut out = ParsedInlineMarkdown {
        text: String::with_capacity(raw.len()),
        spans: Vec::new(),
        code_ranges: Vec::new(),
        links: Vec::new(),
    };
    collect_inline_mdast(
        &root,
        &mut out,
        strip_cjk_marks,
        InlineStyleFlags::default(),
        None,
    );
    if out.text.is_empty() && !raw.is_empty() {
        out.text = raw.to_string();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_space_and_colon_vibex_card_fences() {
        assert_eq!(
            extract_reply_card_fence_meta(Some("vibex-card"), Some("status")),
            Some(Some("status"))
        );
        assert_eq!(
            extract_reply_card_fence_meta(Some("VIBEX-CARD"), Some("matrix")),
            Some(Some("matrix"))
        );
        assert_eq!(
            extract_reply_card_fence_meta(Some("vibex-card:kpi"), None),
            Some(Some("kpi"))
        );
        assert_eq!(
            extract_reply_card_fence_meta(Some("vibex-card"), None),
            Some(None)
        );
        assert_eq!(
            parse_reply_card_fence_info("vibex-card:changeset"),
            Some(Some("changeset".to_string()))
        );
        assert_eq!(
            parse_reply_card_fence_info("vibex-card matrix"),
            Some(Some("matrix".to_string()))
        );
        assert_eq!(extract_reply_card_fence_meta(Some("rust"), None), None);
        assert_eq!(
            extract_reply_card_fence_meta(Some("ui"), Some("steps")),
            None
        );
    }

    #[test]
    fn parses_matrix_card_with_frontmatter_and_markdown_roundtrip() {
        let src = r#"---
title: 移动端实时活动可行性对比
recommended: Android 端（可直接落地）
caption: 基于当前 SDK 能力评估
---
| 维度 | Android 端（可直接落地） | iOS 端（受签名与推送约束） |
|---|---|---|
| 核心机制 | Android 16 Live Updates | ActivityKit + APNs |
| 成本 | 中低 | 高 |
"#;
        let card = parse_reply_card(Some("matrix"), src, true);
        assert_eq!(card.kind, ReplyCardKind::Matrix);
        assert_eq!(card.title(), Some("移动端实时活动可行性对比"));
        assert_eq!(card.recommended(), Some("Android 端（可直接落地）"));
        assert_eq!(card.caption(), Some("基于当前 SDK 能力评估"));
        assert_eq!(card.headers.as_ref().unwrap().len(), 3);
        assert_eq!(card.rows.len(), 2);
        assert!(card.to_markdown().contains("Android 16 Live Updates"));
    }

    #[test]
    fn parses_chart_shorthand_at_directives_and_pick_markers() {
        let chart = parse_reply_card(
            Some("bar"),
            "@title Search latency dropped 10x\n@unit ms\n@baseline Before\n| Page | Before | After |\n|---|---|---|\n| Search | 1900 | 180 |\n",
            true,
        );
        assert_eq!(chart.kind, ReplyCardKind::Chart);
        assert_eq!(chart.chart_variant(), "bar");
        assert_eq!(chart.unit(), Some("ms"));
        assert_eq!(chart.baseline(), Some("Before"));

        let pick = parse_reply_card(
            Some("pick"),
            "title: Rollout strategy\n| Option | Rationale |\n|---|---|\n| Canary [recommended] | Lower blast radius |\n| Full | Faster cutover |\n",
            true,
        );
        assert_eq!(pick.kind, ReplyCardKind::Pick);
        assert_eq!(pick.recommended(), Some("Canary"));
        assert_eq!(pick.rows[0][0], "Canary");
    }

    #[test]
    fn parses_streaming_task_list_status_and_summary_modes() {
        let streaming = parse_reply_card(
            Some("status"),
            "title: Release pipeline\n- [x] Build parser\n- [ ] Wire renderer\n- [ ] Par",
            false,
        );
        assert_eq!(streaming.kind, ReplyCardKind::Status);
        assert_eq!(streaming.rows.len(), 2);
        assert_eq!(streaming.rows[0][1], "passed");
        assert_eq!(streaming.rows[1][1], "pending");

        let kv_summary = parse_reply_card(
            Some("summary"),
            "title: Build metadata\n| Field | Value |\n|---|---|\n| Rust | 1.100.0 |\n",
            true,
        );
        assert!(!kv_summary.summary_uses_points_layout());

        let points_summary = parse_reply_card(
            Some("summary"),
            "title: Benchmarks\n| Point | Detail | Metric |\n|---|---|---|\n| Startup | Cold launch | 42 ms |\n",
            true,
        );
        assert!(points_summary.summary_uses_points_layout());
        assert_eq!(
            points_summary.summary_layout(),
            ReplyCardSummaryLayout::Points
        );

        let wide_summary = parse_reply_card(
            Some("summary"),
            "title: Release matrix\n| Channel | Version | Impact | Notes |\n|---|---|---|---|\n| Desktop | 0.2.3 | Blocked | Redirects |\n",
            true,
        );
        assert_eq!(wide_summary.summary_layout(), ReplyCardSummaryLayout::Table);
        assert!(!wide_summary.summary_uses_points_layout());

        assert_eq!(
            visible_cell_display_width("[source.rs](file:///a/very/long/path/source.rs)"),
            "source.rs".len()
        );
        assert!(!should_stack_trailing_cell("42 ms", 28));
        assert!(!should_stack_trailing_cell(
            "[source.rs](file:///a/very/long/path/source.rs)",
            28
        ));
        assert!(should_stack_trailing_cell(
            "[source.rs](file:///work/source.rs) 优先探测 `HEAD /releases/latest`，改为 Pre-release 后会重定向回 `v0.2.2`",
            28
        ));
        assert!(should_stack_trailing_cell("Line 1\nLine 2", 28));
    }

    #[test]
    fn parses_snippet_with_trailing_callout_table_without_eating_code_colons() {
        let src = r#"title: Cache lookup
syntax: rust
path: src/cache.rs

let hit: Option<Entry> = cache.get(key); // (1)
return hit;

| Callout | Explanation |
|---|---|
| (1) | Returns fresh entry within TTL |
"#;
        let card = parse_reply_card(Some("snippet"), src, true);
        assert_eq!(card.kind, ReplyCardKind::Snippet);
        assert_eq!(card.syntax(), Some("rust"));
        assert_eq!(card.path(), Some("src/cache.rs"));
        assert!(
            card.raw_body
                .as_deref()
                .unwrap()
                .contains("let hit: Option<Entry>")
        );
        assert_eq!(card.rows.len(), 1);
        assert_eq!(card.rows[0][0], "(1)");
    }

    #[test]
    fn parses_inline_markdown_and_contiguous_segments() {
        let plain = parse_inline_markdown("Plain label 42ms");
        assert!(plain.is_plain());
        assert_eq!(
            plain.segments(),
            vec![InlineMarkdownSegment {
                text: "Plain label 42ms",
                flags: InlineStyleFlags::default(),
                link_url: None,
            }]
        );

        let rich = parse_inline_markdown(
            "由 `0.12.0` **直接命中 Vibex**：[session/mod.rs](file:///work/session/mod.rs#L5555)，卡顿 ~0.5s 而非 ~20ms（~~旧结论~~）",
        );
        assert_eq!(
            rich.text,
            "由 0.12.0 直接命中 Vibex：session/mod.rs，卡顿 ~0.5s 而非 ~20ms（旧结论）"
        );
        let segs = rich.segments();
        assert_eq!(
            segs.iter().map(|s| s.text).collect::<String>(),
            rich.text,
            "segments must concatenate back to the exact stripped text"
        );
        assert!(
            segs.iter()
                .any(|s| s.text == "0.12.0" && s.flags.code && s.link_url.is_none())
        );
        assert!(
            segs.iter()
                .any(|s| s.text == "直接命中 Vibex" && s.flags.bold)
        );
        assert!(segs.iter().any(|s| {
            s.text == "session/mod.rs"
                && s.flags.link
                && s.link_url == Some("file:///work/session/mod.rs#L5555")
        }));
        assert!(
            segs.iter()
                .any(|s| s.text == "旧结论" && s.flags.strikethrough)
        );
        assert!(
            !segs
                .iter()
                .any(|s| s.flags.strikethrough && s.text.contains("0.5s")),
            "single tildes must not trigger strikethrough"
        );

        let linked_nested = parse_inline_markdown(
            "See [**PR** `#9272`](https://github.com/example/repo/pull/9272) *now*",
        );
        let linked_segs = linked_nested.segments();
        assert_eq!(
            linked_segs.iter().map(|s| s.text).collect::<String>(),
            "See PR #9272 now"
        );
        assert!(linked_segs.iter().any(|s| {
            s.text == "PR"
                && s.flags.bold
                && s.flags.link
                && s.link_url == Some("https://github.com/example/repo/pull/9272")
        }));
        assert!(linked_segs.iter().any(|s| {
            s.text == "#9272"
                && s.flags.code
                && s.flags.link
                && s.link_url == Some("https://github.com/example/repo/pull/9272")
        }));
        assert!(
            linked_segs
                .iter()
                .any(|s| s.text == "now" && s.flags.italic && s.link_url.is_none())
        );
    }
}
