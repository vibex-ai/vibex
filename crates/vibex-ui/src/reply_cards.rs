//! Platform-neutral parser and data model for inline Markdown `ui` cards.
//!
//! Agents can weave lightweight visual cards directly inside Markdown prose
//! using fenced blocks tagged ```` ```ui <kind> ```` containing optional
//! `key: value` settings followed by a Markdown table, list, or raw payload.
//! Every client surface (Desktop GPUI, Mobile, TUI) shares this parser and
//! degrades cleanly to a standard Markdown table or plain text when cards are
//! disabled or partially streamed.

use std::collections::BTreeMap;

/// Fenced code-block language tag for inline reply cards.
pub const REPLY_CARD_LANGUAGE: &str = "ui";

/// Built-in inline card families.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReplyCardKind {
    Chart,
    Stats,
    Usage,
    Points,
    Facts,
    Links,
    Files,
    Timeline,
    Checks,
    Steps,
    Compare,
    Gallery,
    Code,
    Todo,
    Draft,
    Choice,
    Ask,
    Form,
    App,
    Table,
}

impl ReplyCardKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Chart => "chart",
            Self::Stats => "stats",
            Self::Usage => "usage",
            Self::Points => "points",
            Self::Facts => "facts",
            Self::Links => "links",
            Self::Files => "files",
            Self::Timeline => "timeline",
            Self::Checks => "checks",
            Self::Steps => "steps",
            Self::Compare => "compare",
            Self::Gallery => "gallery",
            Self::Code => "code",
            Self::Todo => "todo",
            Self::Draft => "draft",
            Self::Choice => "choice",
            Self::Ask => "ask",
            Self::Form => "form",
            Self::App => "app",
            Self::Table => "table",
        }
    }

    /// Whether this card waits for user selection/submission to send a reply.
    pub const fn is_interactive_reply(self) -> bool {
        matches!(self, Self::Choice | Self::Ask | Self::Form)
    }

    /// Whether this card can toggle between visual view and raw table view.
    pub const fn supports_table_toggle(self) -> bool {
        matches!(self, Self::Chart | Self::Stats)
    }
}

/// Semantic state parsed from check/step/timeline cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReplyCardState {
    Ok,
    Bad,
    Warn,
    Running,
    Pending,
}

/// Parsed inline reply card ready for cross-surface rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyCard {
    pub kind: ReplyCardKind,
    pub raw_kind: String,
    pub settings: BTreeMap<String, String>,
    pub headers: Option<Vec<String>>,
    pub rows: Vec<Vec<String>>,
    pub raw_body: Option<String>,
    pub fallback_text: Vec<String>,
    pub done: bool,
}

impl ReplyCard {
    pub fn setting(&self, key: &str) -> Option<&str> {
        self.settings
            .get(key)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }

    pub fn title(&self) -> Option<&str> {
        self.setting("title").or_else(|| {
            (self.kind == ReplyCardKind::Draft)
                .then(|| self.setting("subject"))
                .flatten()
        })
    }

    pub fn note(&self) -> Option<&str> {
        self.setting("note")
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
        if matches!(self.kind, ReplyCardKind::Code | ReplyCardKind::App)
            && let Some(raw) = self.raw_body.as_deref()
        {
            return raw.trim().to_string();
        }
        if self.kind == ReplyCardKind::Draft {
            let mut lines = Vec::new();
            if let Some(to) = self.setting("to") {
                lines.push(format!("To: {to}"));
            }
            if let Some(subject) = self.setting("subject") {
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
        if let Some(note) = self.note() {
            if !out.ends_with('\n') && !out.is_empty() {
                out.push('\n');
            }
            out.push('\n');
            out.push_str(note);
        }
        out.trim().to_string()
    }
}

/// Extracts the card name token after ```` ```ui ```` from a code block's meta
/// string (e.g. `"compare"` from ```` ```ui compare ````), defaulting to `"table"`.
pub fn reply_card_name(meta: Option<&str>) -> String {
    let raw = meta.unwrap_or("").trim();
    if raw.is_empty() {
        return "table".to_string();
    }
    let token = raw
        .split_whitespace()
        .next()
        .unwrap_or("table")
        .trim_start_matches('@')
        .to_ascii_lowercase();
    if token.is_empty() {
        "table".to_string()
    } else {
        token
    }
}

fn resolve_kind_and_preset(name: &str) -> (ReplyCardKind, Option<&'static str>) {
    match name {
        "chart" => (ReplyCardKind::Chart, None),
        "bar" => (ReplyCardKind::Chart, Some("bar")),
        "column" => (ReplyCardKind::Chart, Some("column")),
        "line" => (ReplyCardKind::Chart, Some("line")),
        "area" => (ReplyCardKind::Chart, Some("area")),
        "stacked" => (ReplyCardKind::Chart, Some("stacked")),
        "share" | "pie" | "donut" => (ReplyCardKind::Chart, Some("share")),
        "scatter" => (ReplyCardKind::Chart, Some("scatter")),
        "stats" | "stat" | "metric" | "metrics" => (ReplyCardKind::Stats, None),
        "usage" => (ReplyCardKind::Usage, None),
        "points" | "point" => (ReplyCardKind::Points, None),
        "facts" | "fact" => (ReplyCardKind::Facts, None),
        "links" | "link" => (ReplyCardKind::Links, None),
        "files" | "file" => (ReplyCardKind::Files, None),
        "timeline" | "schedule" | "agenda" => (ReplyCardKind::Timeline, None),
        "checks" | "check" => (ReplyCardKind::Checks, None),
        "steps" | "step" => (ReplyCardKind::Steps, None),
        "compare" => (ReplyCardKind::Compare, None),
        "gallery" => (ReplyCardKind::Gallery, None),
        "code" => (ReplyCardKind::Code, None),
        "todo" => (ReplyCardKind::Todo, None),
        "draft" => (ReplyCardKind::Draft, None),
        "choice" => (ReplyCardKind::Choice, None),
        "ask" | "question" | "questions" => (ReplyCardKind::Ask, None),
        "form" => (ReplyCardKind::Form, None),
        "app" => (ReplyCardKind::App, None),
        _ => (ReplyCardKind::Table, None),
    }
}

/// Parses an inline ```` ```ui <kind> ```` block into a [`ReplyCard`].
pub fn parse_reply_card(meta: Option<&str>, source: &str, done: bool) -> ReplyCard {
    let raw_kind = reply_card_name(meta);
    let (kind, preset_chart_kind) = resolve_kind_and_preset(&raw_kind);
    let mut settings = BTreeMap::new();
    if let Some(chart_kind) = preset_chart_kind {
        settings.insert("kind".to_string(), chart_kind.to_string());
    }
    let mut headers: Option<Vec<String>> = None;
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut raw_body: Option<String> = None;
    let mut fallback_text: Vec<String> = Vec::new();

    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed_source = normalized.strip_suffix('\n').unwrap_or(&normalized);
    let all_lines: Vec<&str> = if trimmed_source.is_empty() {
        Vec::new()
    } else {
        trimmed_source.split('\n').collect()
    };

    let remaining_lines: &[&str] = match kind {
        ReplyCardKind::Code | ReplyCardKind::Draft | ReplyCardKind::App => {
            let (body, tail) = parse_raw_card_sections(kind, &all_lines, done, &mut settings);
            raw_body = body;
            tail
        }
        _ => &all_lines,
    };

    parse_structured_lines(
        remaining_lines,
        done,
        &mut settings,
        &mut headers,
        &mut rows,
    );

    if done
        && rows.is_empty()
        && raw_body.as_deref().is_none_or(|b| b.trim().is_empty())
        && !settings.contains_key("images")
    {
        fallback_text = remaining_lines
            .iter()
            .filter(|line| !line.trim().is_empty() && parse_setting_line(line).is_none())
            .map(|line| line.trim().trim_start_matches('#').trim().to_string())
            .filter(|line| !line.is_empty())
            .collect();
    }

    settle_card(kind, &mut settings, &mut headers, &mut rows);

    ReplyCard {
        kind,
        raw_kind,
        settings,
        headers,
        rows,
        raw_body,
        fallback_text,
        done,
    }
}

fn parse_raw_card_sections<'a>(
    kind: ReplyCardKind,
    lines: &'a [&'a str],
    done: bool,
    settings: &mut BTreeMap<String, String>,
) -> (Option<String>, &'a [&'a str]) {
    let mut idx = 0usize;
    while idx < lines.len() {
        let Some((key, value)) = parse_raw_setting_line(lines[idx]) else {
            break;
        };
        if done || idx + 1 < lines.len() || key == "title" {
            settings.insert(key, value);
        }
        idx += 1;
    }

    if kind == ReplyCardKind::Code {
        if idx > 0 && lines.get(idx).is_some_and(|line| line.trim().is_empty()) {
            idx += 1;
        } else if !done && idx >= lines.len().saturating_sub(1) {
            idx = lines.len();
        }
        let effective_end = if !done
            && lines
                .last()
                .is_some_and(|line| !line.is_empty() && line.bytes().all(|b| b == b'`'))
        {
            lines.len().saturating_sub(1)
        } else {
            lines.len()
        };
        let slice = &lines[idx.min(effective_end)..effective_end];
        if let Some(notes_at) = find_code_notes_table_start(slice) {
            let code_lines = &slice[..notes_at];
            let notes_lines = &slice[notes_at..];
            return (Some(code_lines.join("\n")), notes_lines);
        }
        return (Some(slice.join("\n")), &[]);
    }

    // Draft / App: optional `---` separator or blank line after settings.
    if lines
        .get(idx)
        .is_some_and(|line| is_horizontal_rule_or_blank(line))
    {
        idx += 1;
    } else if !done && idx >= lines.len().saturating_sub(1) {
        idx = lines.len();
    }
    let effective_end = if !done
        && lines
            .last()
            .is_some_and(|line| !line.is_empty() && line.bytes().all(|b| b == b'`'))
    {
        lines.len().saturating_sub(1)
    } else {
        lines.len()
    };
    let mut body = lines[idx.min(effective_end)..effective_end].join("\n");
    if let Some(stripped) = strip_optional_inner_fence(&body) {
        body = stripped;
    }
    (Some(body), &[])
}

fn find_code_notes_table_start(lines: &[&str]) -> Option<usize> {
    for i in 0..lines.len() {
        let line = lines[i].trim();
        if (line.starts_with('|') || line.contains(" | "))
            && lines.get(i + 1).is_some_and(|next| is_table_rule_row(next))
        {
            return Some(i);
        }
    }
    None
}

fn strip_optional_inner_fence(body: &str) -> Option<String> {
    let trimmed = body.trim();
    if let Some(after_rule) = trimmed.strip_prefix("---") {
        let rest = after_rule.trim_start_matches('-').trim_start_matches('\n');
        return Some(rest.to_string());
    }
    if trimmed.starts_with("```") {
        let first_nl = trimmed.find('\n')?;
        let inner = &trimmed[first_nl + 1..];
        let cleaned = inner
            .trim_end()
            .strip_suffix("```")
            .unwrap_or(inner)
            .trim_end();
        return Some(cleaned.to_string());
    }
    None
}

fn is_horizontal_rule_or_blank(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.is_empty() || (trimmed.len() >= 3 && trimmed.bytes().all(|b| b == b'-'))
}

fn parse_structured_lines(
    lines: &[&str],
    done: bool,
    settings: &mut BTreeMap<String, String>,
    headers: &mut Option<Vec<String>>,
    rows: &mut Vec<Vec<String>>,
) {
    let mut explicit_header = false;
    for (idx, &line) in lines.iter().enumerate() {
        let partial = !done && idx + 1 == lines.len();
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let looks_like_table = trimmed.starts_with('|')
            || (line.contains(" | ") && (headers.is_some() || parse_setting_line(line).is_none()));
        if looks_like_table {
            if partial {
                continue;
            }
            if is_table_rule_row(line) {
                continue;
            }
            let cells = split_table_cells(line);
            if headers.is_some() {
                rows.push(cells);
            } else {
                *headers = Some(cells);
                explicit_header = true;
            }
            continue;
        }

        if !explicit_header && let Some((text, state)) = parse_list_item_line(line) {
            if partial {
                continue;
            }
            if headers.is_none() {
                *headers = Some(vec![String::new(), String::new()]);
            }
            rows.push(vec![text, state]);
            continue;
        }

        if let Some((key, value)) = parse_setting_line(line)
            && (!partial || key == "title")
        {
            settings.insert(key, value);
        }
    }
}

fn parse_setting_line(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim();
    let (key, rest) = trimmed.split_once(':')?;
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let value = unquote(rest.trim());
    Some((key.to_ascii_lowercase(), value))
}

fn parse_raw_setting_line(line: &str) -> Option<(String, String)> {
    let (key, value) = parse_setting_line(line)?;
    matches!(
        key.as_str(),
        "title"
            | "file"
            | "lang"
            | "language"
            | "note"
            | "to"
            | "cc"
            | "subject"
            | "kind"
            | "submit"
            | "tone"
            | "height"
            | "src"
    )
    .then_some((key, value))
}

fn unquote(value: &str) -> String {
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        value[1..value.len() - 1].to_string()
    } else {
        value.to_string()
    }
}

fn is_table_rule_row(line: &str) -> bool {
    let trimmed = line.trim().trim_matches('|').trim();
    if trimmed.is_empty() {
        return false;
    }
    let mut saw_dash = false;
    for part in trimmed.split('|') {
        let cell = part.trim();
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
        saw_dash = true;
    }
    saw_dash
}

fn split_table_cells(line: &str) -> Vec<String> {
    let mut trimmed = line.trim();
    // Strip leading bullet if model wrote `- Foo | Bar`.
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

fn parse_list_item_line(line: &str) -> Option<(String, String)> {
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
        let after_digits = &trimmed[digits..];
        after_digits.strip_prefix(". ")?
    };
    let rest = rest.trim();
    if rest.is_empty() {
        return None;
    }
    if rest.len() >= 4 && rest.starts_with('[') && rest.as_bytes()[2] == b']' {
        let marker = rest.as_bytes()[1];
        let text = rest[3..].trim().to_string();
        let state = match marker {
            b'x' | b'X' => "done",
            b' ' => "waiting",
            b'~' | b'-' => "running",
            _ => "",
        };
        return Some((text, state.to_string()));
    }
    let inferred = if rest.ends_with('中') || rest.starts_with("正在") {
        "running"
    } else {
        ""
    };
    Some((rest.to_string(), inferred.to_string()))
}

fn strip_recommended_suffix(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let (open, close) = if trimmed.ends_with(')') {
        ('(', ')')
    } else if trimmed.ends_with('）') {
        ('（', '）')
    } else {
        return None;
    };
    let start = trimmed.rfind(open)?;
    let inside = trimmed[start + open.len_utf8()..trimmed.len() - close.len_utf8()]
        .trim()
        .to_ascii_lowercase();
    if matches!(
        inside.as_str(),
        "recommended" | "suggested" | "推荐" | "建议" | "首选" | "おすすめ" | "추천"
    ) {
        Some(trimmed[..start].trim().to_string())
    } else {
        None
    }
}

fn settle_card(
    kind: ReplyCardKind,
    settings: &mut BTreeMap<String, String>,
    headers: &mut Option<Vec<String>>,
    rows: &mut [Vec<String>],
) {
    // Strip uniform leading numbers (`1. `, `2. `) from row labels.
    if rows.len() > 1
        && rows.iter().enumerate().all(|(i, row)| {
            let prefix_dot = format!("{}. ", i + 1);
            let prefix_cn = format!("{}、", i + 1);
            row.first()
                .is_some_and(|cell| cell.starts_with(&prefix_dot) || cell.starts_with(&prefix_cn))
        })
    {
        for (i, row) in rows.iter_mut().enumerate() {
            if let Some(first) = row.first_mut() {
                let prefix_dot = format!("{}. ", i + 1);
                let prefix_cn = format!("{}、", i + 1);
                if let Some(rest) = first
                    .strip_prefix(&prefix_dot)
                    .or_else(|| first.strip_prefix(&prefix_cn))
                {
                    *first = rest.trim().to_string();
                }
            }
        }
    }

    if kind == ReplyCardKind::Choice {
        if !settings.contains_key("title")
            && let Some(q) = settings.get("question").cloned()
            && !q.is_empty()
        {
            settings.insert("title".to_string(), q);
        }
        for row in rows.iter_mut() {
            if let Some(first) = row.first_mut()
                && let Some(clean) = strip_recommended_suffix(first)
            {
                *first = clean.clone();
                settings.entry("best".to_string()).or_insert(clean);
            }
        }
    }

    if kind == ReplyCardKind::Compare
        && let Some(head) = headers.as_mut()
    {
        for col in head.iter_mut().skip(1) {
            if let Some(clean) = strip_recommended_suffix(col) {
                *col = clean.clone();
                settings.entry("best".to_string()).or_insert(clean);
            }
        }
    }
}

/// Parses a number from a cell value (supporting commas, currency symbols,
/// percentages, and trailing unit suffixes like `ms`, `KB`, `%`).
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

/// Extracts trailing unit label from a numeric string (e.g. `"180 ms"` -> `"ms"`).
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

/// Whether lower numeric values win for a unit (latency, size, cost, errors).
pub fn less_is_better_unit(unit: &str) -> bool {
    matches!(
        unit.trim().to_ascii_lowercase().as_str(),
        "ms" | "s" | "sec" | "secs" | "min" | "mins" | "b" | "kb" | "mb" | "gb" | "kib" | "mib"
    )
}

/// Classifies a check/step/timeline status cell into a semantic state.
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
        return ReplyCardState::Ok;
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
        return ReplyCardState::Bad;
    }
    if matches!(
        lower.as_str(),
        "warn" | "warning" | "degraded" | "partial" | "flaky" | "⚠" | "警告" | "注意" | "部分"
    ) {
        return ReplyCardState::Warn;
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
        return ReplyCardState::Running;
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

/// Parses `+42 -12` / `+42 −12` diff counts from a `ui files` cell.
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

/// Splits comma/Chinese-comma separated options in `ui ask` cells.
pub fn split_option_list(raw: &str) -> Vec<String> {
    raw.split([',', '，', '、'])
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_compare_card_with_best_column_and_markdown_roundtrip() {
        let src = r#"title: 移动端实时活动可行性对比
best: Android 端（可直接落地）
| 维度 | Android 端（可直接落地） | iOS 端（受签名与推送约束） |
|---|---|---|
| 核心机制 | Android 16 Live Updates | ActivityKit + APNs |
| 成本 | 中低 | 高 |
"#;
        let card = parse_reply_card(Some("compare"), src, true);
        assert_eq!(card.kind, ReplyCardKind::Compare);
        assert_eq!(card.title(), Some("移动端实时活动可行性对比"));
        assert_eq!(card.setting("best"), Some("Android 端（可直接落地）"));
        assert_eq!(card.headers.as_ref().unwrap().len(), 3);
        assert_eq!(card.rows.len(), 2);
        assert!(card.to_markdown().contains("Android 16 Live Updates"));
    }

    #[test]
    fn resolves_aliases_and_recommended_suffixes() {
        let chart = parse_reply_card(
            Some("bar"),
            "title: Search speed\nunit: ms\n| Page | Time |\n|---|---|\n| Search | 180 |\n",
            true,
        );
        assert_eq!(chart.kind, ReplyCardKind::Chart);
        assert_eq!(chart.setting("kind"), Some("bar"));
        assert_eq!(chart.setting("unit"), Some("ms"));

        let choice = parse_reply_card(
            Some("choice"),
            "title: Pick rollout\n| Option | Why |\n|---|---|\n| Canary (建议) | Safer |\n| Full | Faster |\n",
            true,
        );
        assert_eq!(choice.kind, ReplyCardKind::Choice);
        assert_eq!(choice.setting("best"), Some("Canary"));
        assert_eq!(choice.rows[0][0], "Canary");
    }

    #[test]
    fn parses_streaming_partial_line_and_task_list_steps() {
        let streaming = parse_reply_card(
            Some("steps"),
            "title: Rollout\n- [x] Build parser\n- [ ] Wire renderer\n- [ ] Par",
            false,
        );
        assert_eq!(streaming.kind, ReplyCardKind::Steps);
        assert_eq!(streaming.rows.len(), 2);
        assert_eq!(streaming.rows[0][1], "done");
        assert_eq!(streaming.rows[1][1], "waiting");
    }

    #[test]
    fn parses_code_card_with_trailing_notes_table() {
        let src = r#"title: Cache lookup
lang: rust
file: src/cache.rs

let hit = cache.get(key); // (1)
return hit;

| Mark | Note |
|---|---|
| (1) | Returns fresh entry within 15s TTL |
"#;
        let card = parse_reply_card(Some("code"), src, true);
        assert_eq!(card.kind, ReplyCardKind::Code);
        assert_eq!(card.setting("lang"), Some("rust"));
        assert!(card.raw_body.as_deref().unwrap().contains("cache.get(key)"));
        assert_eq!(card.rows.len(), 1);
        assert_eq!(card.rows[0][0], "(1)");
    }
}
