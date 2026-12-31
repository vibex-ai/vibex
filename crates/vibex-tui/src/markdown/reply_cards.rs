//! Character-grid renderer for inline fenced ```` ```vibex-card <kind> ````
//! Agent reply cards inside the Vibex TUI.
//!
//! Consumes the shared [`vibex_ui::reply_cards`] parser so Desktop, Bot Space,
//! Mobile, and TUI share identical fence syntax and semantics while rendering
//! strictly within TUI's display-width budget, colour-degradation contract
//! (`TrueColor` -> `Ansi256` -> `Ansi16` -> `NO_COLOR`), and Unicode/ASCII
//! glyph fallback contract (`GlyphTier::Full` / `GlyphTier::Legacy`).

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use vibex_ui::reply_cards::{
    ReplyCard, ReplyCardKind, ReplyCardState, ReplyCardSummaryLayout, classify_state_token,
    extract_unit, is_no_token, is_yes_token, lower_is_better_unit, parse_file_diff_counts,
    parse_inline_markdown, parse_numeric_value, parse_reply_card, split_option_list,
};

use crate::glyphs::{self, GlyphTier};
use crate::markdown::render::{Builder, LiteralKind, classify_literal, wrap_styled_spans};
use crate::text::{display_width, take_width};
use crate::theme::TuiTheme;

pub(super) fn render_reply_card(
    builder: &mut Builder<'_>,
    meta: Option<&str>,
    source: &str,
    done: bool,
    indent: usize,
) {
    let card = parse_reply_card(meta, source, done);
    let tier = GlyphTier::of(builder.theme);

    // Pure fallback prose when no structured rows or raw body parsed.
    if !card.fallback_text.is_empty() && card.rows.is_empty() && card.raw_body.is_none() {
        if let Some(title) = card.title() {
            push_header_line(builder, indent, tier, title, None);
        }
        for line in &card.fallback_text {
            push_body_line(
                builder,
                indent,
                tier,
                inline_markdown_spans(line, builder.prose, builder, true),
            );
        }
        return;
    }

    let title = card_display_title(&card, builder);
    let aside = card_header_aside(&card);
    if title.is_some() || aside.is_some() {
        let heading = title.unwrap_or_else(|| card_kind_label(card.kind, builder).to_string());
        push_header_line(builder, indent, tier, &heading, aside.as_deref());
    }

    match card.kind {
        ReplyCardKind::Matrix | ReplyCardKind::Table => {
            render_data_table(builder, &card, indent, tier);
        }
        ReplyCardKind::Kpi => render_stats(builder, &card, indent, tier),
        ReplyCardKind::Chart => render_chart(builder, &card, indent, tier),
        ReplyCardKind::Quota => render_usage(builder, &card, indent, tier),
        ReplyCardKind::Status => {
            render_state_list(builder, &card, indent, tier);
        }
        ReplyCardKind::Summary => match card.summary_layout() {
            ReplyCardSummaryLayout::Facts => render_facts(builder, &card, indent, tier),
            ReplyCardSummaryLayout::Points => render_points(builder, &card, indent, tier),
            ReplyCardSummaryLayout::Table => render_data_table(builder, &card, indent, tier),
        },
        ReplyCardKind::Refs => render_links(builder, &card, indent, tier),
        ReplyCardKind::Changeset => render_files(builder, &card, indent, tier),
        ReplyCardKind::Milestones => render_timeline(builder, &card, indent, tier),
        ReplyCardKind::Snippet | ReplyCardKind::Widget => render_code(builder, &card, indent, tier),
        ReplyCardKind::Checklist => render_todo(builder, &card, indent, tier),
        ReplyCardKind::Compose => render_draft(builder, &card, indent, tier),
        ReplyCardKind::Pick => render_choice(builder, &card, indent, tier),
        ReplyCardKind::Survey => render_ask(builder, &card, indent, tier),
        ReplyCardKind::Params => render_form(builder, &card, indent, tier),
    }

    if !card.kind.is_interactive_reply()
        && let Some(caption) = card.caption()
    {
        push_body_line(
            builder,
            indent,
            tier,
            inline_markdown_spans(caption, builder.theme.muted(), builder, true),
        );
    }
}

/// Renders inline Markdown syntax (inline code with literal-kind palette,
/// bold/CJK bold, italic, double-tilde strikethrough, and links/file tokens)
/// into styled `ratatui` spans matching TUI prose conventions.
fn inline_markdown_spans(
    raw: &str,
    base: Style,
    builder: &Builder<'_>,
    show_link_targets: bool,
) -> Vec<Span<'static>> {
    if raw.is_empty() {
        return Vec::new();
    }
    let parsed = parse_inline_markdown(raw);
    if parsed.is_plain() {
        return vec![Span::styled(parsed.text, base)];
    }

    let segments = parsed.segments();
    let mut out: Vec<Span<'static>> = Vec::with_capacity(segments.len());
    let mut idx = 0usize;
    while idx < segments.len() {
        if let Some(url) = segments[idx].link_url {
            let start = idx;
            while idx < segments.len() && segments[idx].link_url == Some(url) {
                idx += 1;
            }
            let group = &segments[start..idx];
            let label: String = group.iter().map(|seg| seg.text).collect();
            if let Some(token) =
                vibex_ui::inline_token::classify_markdown_link(url, &label, builder.known)
            {
                out.extend(crate::inline_tokens::token_spans(
                    &token,
                    builder.theme,
                    base,
                ));
                continue;
            }
            for seg in group {
                let mut style = base
                    .fg(builder.theme.roles.link)
                    .add_modifier(Modifier::UNDERLINED);
                if seg.flags.bold {
                    style = style.add_modifier(Modifier::BOLD);
                }
                if seg.flags.italic {
                    style = style.add_modifier(Modifier::ITALIC);
                }
                if seg.flags.strikethrough {
                    style = style.add_modifier(Modifier::CROSSED_OUT);
                }
                out.push(Span::styled(seg.text.to_string(), style));
            }
            if show_link_targets && !url.is_empty() && !label.contains(url) {
                out.push(Span::styled(
                    format!(" <{url}>"),
                    Style::default().fg(builder.theme.markdown.link_target),
                ));
            }
            continue;
        }

        let seg = segments[idx];
        idx += 1;
        let mut style = base;
        if seg.flags.bold {
            style = style
                .fg(builder.theme.roles.foreground)
                .add_modifier(Modifier::BOLD);
        }
        if seg.flags.italic {
            style = style.add_modifier(Modifier::ITALIC);
        }
        if seg.flags.strikethrough {
            style = style.add_modifier(Modifier::CROSSED_OUT);
        }
        if seg.flags.code {
            let palette = builder.theme.markdown;
            let colour = match classify_literal(seg.text) {
                LiteralKind::Number => palette.code_number,
                LiteralKind::Path => palette.code_path,
                LiteralKind::Code => palette.code,
            };
            style = style.fg(colour);
        }
        out.push(Span::styled(seg.text.to_string(), style));
    }
    out
}

fn spans_display_width(spans: &[Span<'_>]) -> usize {
    spans
        .iter()
        .map(|span| display_width(span.content.as_ref()))
        .sum()
}

fn pad_styled_spans(
    mut spans: Vec<Span<'static>>,
    width: usize,
    tier: GlyphTier,
    pad_style: Style,
) -> Vec<Span<'static>> {
    if width == 0 {
        return Vec::new();
    }
    let current = spans_display_width(&spans);
    if current <= width {
        let pad = width - current;
        if pad > 0 {
            spans.push(Span::styled(" ".repeat(pad), pad_style));
        }
        return spans;
    }

    let ellipsis = match tier {
        GlyphTier::Full => "…",
        GlyphTier::Legacy => ".",
    };
    let ellipsis_w = display_width(ellipsis);
    let mut remaining = width.saturating_sub(ellipsis_w);
    let mut out: Vec<Span<'static>> = Vec::with_capacity(spans.len() + 2);
    for span in spans {
        if remaining == 0 {
            break;
        }
        let span_w = display_width(span.content.as_ref());
        if span_w <= remaining {
            remaining -= span_w;
            out.push(span);
        } else {
            let (prefix, _) = take_width(span.content.as_ref(), remaining);
            if !prefix.is_empty() {
                out.push(Span::styled(prefix.to_string(), span.style));
            }
            break;
        }
    }
    if ellipsis_w <= width {
        out.push(Span::styled(ellipsis.to_string(), pad_style));
    }
    let final_w = spans_display_width(&out);
    if final_w < width {
        out.push(Span::styled(" ".repeat(width - final_w), pad_style));
    }
    out
}

fn rail_header_marker(theme: &TuiTheme, tier: GlyphTier) -> Vec<Span<'static>> {
    vec![Span::styled(
        format!("{} ", glyphs::accent_bar(tier)),
        Style::default().fg(theme.roles.accent_running),
    )]
}

fn rail_body_marker(theme: &TuiTheme, tier: GlyphTier) -> Vec<Span<'static>> {
    vec![Span::styled(
        format!("{} ", glyphs::connector(tier)),
        Style::default().fg(theme.markdown.table_border),
    )]
}

fn push_header_line(
    builder: &mut Builder<'_>,
    indent: usize,
    tier: GlyphTier,
    title: &str,
    aside: Option<&str>,
) {
    let mut spans = inline_markdown_spans(title, builder.theme.strong(), builder, true);
    if let Some(aside) = aside.filter(|s| !s.is_empty()) {
        spans.push(Span::styled(
            format!("  {}", glyphs::separator(tier)),
            builder.theme.muted(),
        ));
        spans.push(Span::styled(format!(" {aside}"), builder.theme.muted()));
    }
    builder.logical_with(indent, rail_header_marker(builder.theme, tier), spans);
}

fn push_body_line(
    builder: &mut Builder<'_>,
    indent: usize,
    tier: GlyphTier,
    spans: Vec<Span<'static>>,
) {
    builder.logical_with(indent, rail_body_marker(builder.theme, tier), spans);
}

fn push_loading_placeholder(builder: &mut Builder<'_>, indent: usize, tier: GlyphTier) {
    let label = if tier == GlyphTier::Legacy {
        "..."
    } else {
        builder.strings.loading()
    };
    push_body_line(
        builder,
        indent,
        tier,
        vec![Span::styled(label.to_string(), builder.theme.muted())],
    );
}

fn chart_colors(theme: &TuiTheme) -> [Color; 5] {
    [
        theme.roles.accent_running,
        theme.roles.success,
        theme.roles.warning,
        theme.roles.accent_thinking,
        theme.roles.danger,
    ]
}

fn bar_glyphs(tier: GlyphTier) -> (&'static str, &'static str) {
    match tier {
        GlyphTier::Full => ("█", "░"),
        GlyphTier::Legacy => ("#", "-"),
    }
}

fn state_glyph_and_style(
    state: ReplyCardState,
    theme: &TuiTheme,
    tier: GlyphTier,
) -> (&'static str, Style) {
    match state {
        ReplyCardState::Passed => (glyphs::check_mark(tier), theme.success()),
        ReplyCardState::Failed => (glyphs::ballot_x(tier), theme.danger()),
        ReplyCardState::Warning => ("!", theme.warning()),
        ReplyCardState::Active => (
            glyphs::unread_marker(tier),
            Style::default().fg(theme.roles.accent_running),
        ),
        ReplyCardState::Pending => (glyphs::diamond_hollow(tier), theme.muted()),
    }
}

fn delta_style(change: &str, theme: &TuiTheme) -> Style {
    let t = change.trim();
    if t.starts_with('+') || t.starts_with('↑') {
        theme.success()
    } else if t.starts_with('-') || t.starts_with('\u{2212}') || t.starts_with('↓') {
        theme.danger()
    } else {
        theme.muted()
    }
}

fn card_kind_label(kind: ReplyCardKind, builder: &Builder<'_>) -> &'static str {
    let loc = builder.strings.locale;
    match kind {
        ReplyCardKind::Matrix => loc.text("Comparison", "方案对比", "方案對比"),
        ReplyCardKind::Kpi => loc.text("Metrics", "指标概览", "指標概覽"),
        ReplyCardKind::Chart => loc.text("Chart", "图表", "圖表"),
        ReplyCardKind::Quota => loc.text("Quota", "配额与用量", "配額與用量"),
        ReplyCardKind::Status => loc.text("Status", "状态与进度", "狀態與進度"),
        ReplyCardKind::Summary => loc.text("Summary", "摘要", "摘要"),
        ReplyCardKind::Refs => loc.text("References", "参考链接", "參考連結"),
        ReplyCardKind::Changeset => loc.text("Changeset", "变更文件", "變更檔案"),
        ReplyCardKind::Milestones => loc.text("Milestones", "里程碑", "里程碑"),
        ReplyCardKind::Snippet => loc.text("Snippet", "代码片段", "程式碼片段"),
        ReplyCardKind::Checklist => loc.text("Checklist", "待办清单", "待辦清單"),
        ReplyCardKind::Compose => loc.text("Draft", "消息草稿", "訊息草稿"),
        ReplyCardKind::Pick => loc.text("Decision", "选择方案", "選擇方案"),
        ReplyCardKind::Survey => loc.text("Questions", "需要确认", "需要確認"),
        ReplyCardKind::Params => loc.text("Parameters", "参数配置", "參數配置"),
        ReplyCardKind::Widget => loc.text("Widget", "交互组件", "互動元件"),
        ReplyCardKind::Table => loc.text("Table", "表格", "表格"),
    }
}

fn card_display_title(card: &ReplyCard, builder: &Builder<'_>) -> Option<String> {
    if let Some(title) = card.title() {
        return Some(title.to_string());
    }
    if !card.done {
        return None;
    }
    let loc = builder.strings.locale;
    match card.kind {
        ReplyCardKind::Changeset if !card.rows.is_empty() => Some(loc.text_filled(
            "{count} changed files",
            "共变更 {count} 个文件",
            "共變更 {count} 個檔案",
            &[("count", card.rows.len().to_string())],
        )),
        ReplyCardKind::Checklist if !card.rows.is_empty() => Some(loc.text_filled(
            "{count} next steps",
            "待办清单（{count} 项）",
            "待辦清單（{count} 項）",
            &[("count", card.rows.len().to_string())],
        )),
        _ => None,
    }
}

fn card_header_aside(card: &ReplyCard) -> Option<String> {
    if card.kind == ReplyCardKind::Snippet {
        return card.path().map(str::to_string);
    }
    if !card.done {
        return None;
    }
    match card.kind {
        ReplyCardKind::Status => {
            let done = card
                .rows
                .iter()
                .filter(|r| {
                    r.get(1)
                        .is_some_and(|s| classify_state_token(s) == ReplyCardState::Passed)
                })
                .count();
            Some(format!("{done} / {}", card.rows.len()))
        }
        ReplyCardKind::Changeset => {
            let mut added = 0u64;
            let mut removed = 0u64;
            for row in &card.rows {
                if let Some(cell) = row.get(1) {
                    let (a, r) = parse_file_diff_counts(cell);
                    added += a.unwrap_or(0);
                    removed += r.unwrap_or(0);
                }
            }
            (added > 0 || removed > 0).then(|| format!("+{added} -{removed}"))
        }
        _ => None,
    }
}

fn format_number_with_unit(val: f64, unit: &str) -> String {
    let formatted = if val.fract().abs() < 1e-6 {
        format!("{}", val.round() as i64)
    } else {
        format!("{val:.1}")
    };
    if unit.is_empty() {
        formatted
    } else {
        format!("{formatted} {unit}")
    }
}

fn render_state_list(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    if card.rows.is_empty() {
        push_loading_placeholder(builder, indent, tier);
        return;
    }
    for row in &card.rows {
        let name = row.first().map(String::as_str).unwrap_or("");
        let state_raw = row.get(1).map(String::as_str).unwrap_or("");
        let detail = row.get(2).map(String::as_str).unwrap_or("");
        let state = classify_state_token(state_raw);
        let (glyph, state_style) = state_glyph_and_style(state, builder.theme, tier);

        let name_style = Style::default()
            .fg(builder.theme.roles.foreground)
            .add_modifier(Modifier::BOLD);
        let mut spans = vec![Span::styled(format!("{glyph} "), state_style)];
        spans.extend(inline_markdown_spans(name, name_style, builder, true));
        if !state_raw.is_empty() {
            spans.push(Span::raw("  "));
            spans.push(Span::styled("[", state_style));
            spans.extend(inline_markdown_spans(state_raw, state_style, builder, true));
            spans.push(Span::styled("]", state_style));
        }
        push_body_line(builder, indent, tier, spans);

        if !detail.is_empty() {
            let mut detail_spans = vec![Span::raw("  ")];
            detail_spans.extend(inline_markdown_spans(
                detail,
                builder.theme.muted(),
                builder,
                true,
            ));
            push_body_line(builder, indent, tier, detail_spans);
        }
    }
}

fn render_stats(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    if card.rows.is_empty() {
        push_loading_placeholder(builder, indent, tier);
        return;
    }
    let sep = format!("  {}  ", glyphs::separator(tier));
    let available = builder.width.saturating_sub(indent + 2).max(12);
    let mut line_spans: Vec<Span<'static>> = Vec::new();
    let mut line_width = 0usize;

    for row in &card.rows {
        let name = row.first().map(String::as_str).unwrap_or("");
        let value = row.get(1).map(String::as_str).unwrap_or("");
        let change = row.get(2).map(String::as_str).unwrap_or("");

        let mut item_spans = inline_markdown_spans(name, builder.theme.muted(), builder, true);
        item_spans.push(Span::styled(": ", builder.theme.muted()));
        item_spans.extend(inline_markdown_spans(
            value,
            builder.theme.strong(),
            builder,
            true,
        ));
        if !change.is_empty() {
            let ch_style = delta_style(change, builder.theme);
            item_spans.push(Span::styled(" (", ch_style));
            item_spans.extend(inline_markdown_spans(change, ch_style, builder, true));
            item_spans.push(Span::styled(")", ch_style));
        }
        let item_w = spans_display_width(&item_spans);
        let sep_w = if line_spans.is_empty() {
            0
        } else {
            display_width(&sep)
        };

        if !line_spans.is_empty() && line_width + sep_w + item_w > available {
            push_body_line(builder, indent, tier, std::mem::take(&mut line_spans));
            line_width = 0;
        }
        if !line_spans.is_empty() {
            line_spans.push(Span::styled(sep.clone(), builder.theme.muted()));
            line_width += display_width(&sep);
        }
        line_spans.extend(item_spans);
        line_width += item_w;
    }
    if !line_spans.is_empty() {
        push_body_line(builder, indent, tier, line_spans);
    }
}

fn render_data_table(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    let headers = card.headers.as_deref().unwrap_or(&[]);
    let col_count = headers
        .len()
        .max(card.rows.iter().map(Vec::len).max().unwrap_or(0));
    if col_count == 0 {
        push_loading_placeholder(builder, indent, tier);
        return;
    }

    let best_name = card
        .recommended()
        .map(|b| parse_inline_markdown(b).text.trim().to_ascii_lowercase());
    let best_col = best_name.as_deref().and_then(|target| {
        headers.iter().position(|h| {
            let clean = parse_inline_markdown(h).text.trim().to_ascii_lowercase();
            clean == target || clean.contains(target)
        })
    });
    let best_badge = format!(
        " {}",
        builder.strings.locale.text(
            if tier == GlyphTier::Full {
                "★ Best"
            } else {
                "* Best"
            },
            if tier == GlyphTier::Full {
                "★ 推荐"
            } else {
                "* 推荐"
            },
            if tier == GlyphTier::Full {
                "★ 推薦"
            } else {
                "* 推薦"
            },
        )
    );

    let has_header = !headers.is_empty();
    let mut header_spans: Vec<Vec<Span<'static>>> = Vec::with_capacity(col_count);
    if has_header {
        for c_idx in 0..col_count {
            let raw = headers.get(c_idx).map(String::as_str).unwrap_or("");
            let is_best = best_col == Some(c_idx);
            let hdr_style = if is_best {
                Style::default()
                    .fg(builder.theme.roles.accent_running)
                    .add_modifier(Modifier::BOLD)
            } else {
                builder.theme.strong()
            };
            let mut spans = inline_markdown_spans(raw, hdr_style, builder, true);
            if is_best {
                spans.push(Span::styled(best_badge.clone(), hdr_style));
            }
            header_spans.push(spans);
        }
    }

    let mut body_cells: Vec<Vec<(Vec<Span<'static>>, Style)>> = Vec::with_capacity(card.rows.len());
    for row in &card.rows {
        let mut r = Vec::with_capacity(col_count);
        for c_idx in 0..col_count {
            let raw = row.get(c_idx).map(String::as_str).unwrap_or("");
            let is_best = best_col == Some(c_idx);
            let base_style = table_cell_style(raw, c_idx == 0, is_best, builder);
            let spans = if is_yes_token(raw)
                || (is_no_token(raw) && raw.trim() != "-" && raw.trim() != "—")
            {
                vec![Span::styled(raw.to_string(), base_style)]
            } else {
                inline_markdown_spans(raw, base_style, builder, true)
            };
            r.push((spans, base_style));
        }
        body_cells.push(r);
    }

    let inner_indent = indent + 2;
    let separators = col_count * 3 + 1;
    let available = builder.width.saturating_sub(inner_indent);
    if available < separators + col_count * 3 {
        // Narrow terminal fallback: vertical key: value records so no cell clips.
        for (r_idx, row) in body_cells.iter().enumerate() {
            for (c_idx, (cell_spans, base_style)) in row.iter().enumerate() {
                let raw = card
                    .rows
                    .get(r_idx)
                    .and_then(|r| r.get(c_idx))
                    .map(String::as_str)
                    .unwrap_or("");
                let mut spans = Vec::new();
                if has_header {
                    let hdr_style = if best_col == Some(c_idx) {
                        Style::default()
                            .fg(builder.theme.roles.accent_running)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        builder.theme.strong()
                    };
                    spans.extend(header_spans[c_idx].clone());
                    spans.push(Span::styled(": ", hdr_style));
                }
                if is_yes_token(raw) {
                    spans.push(Span::styled(
                        format!("{} {raw}", glyphs::check_mark(tier)),
                        *base_style,
                    ));
                } else {
                    spans.extend(cell_spans.clone());
                }
                push_body_line(builder, indent, tier, spans);
            }
        }
        return;
    }

    let budget = available - separators;
    let mut widths = vec![3usize; col_count];
    if has_header {
        for (c_idx, spans) in header_spans.iter().enumerate() {
            widths[c_idx] = widths[c_idx].max(spans_display_width(spans).min(budget));
        }
    }
    for row in &body_cells {
        for (c_idx, (spans, _)) in row.iter().enumerate() {
            widths[c_idx] = widths[c_idx].max(spans_display_width(spans).min(budget));
        }
    }
    while widths.iter().sum::<usize>() > budget {
        let widest = widths
            .iter()
            .enumerate()
            .max_by_key(|(_, w)| **w)
            .map(|(i, _)| i)
            .unwrap_or(0);
        widths[widest] = widths[widest].saturating_sub(1);
    }

    let unicode = tier == GlyphTier::Full;
    let (vertical, horizontal) = if unicode { ("│", "─") } else { ("|", "-") };
    let border = Style::default().fg(builder.theme.markdown.table_border);
    let rule = |left: &str, middle: &str, right: &str| {
        let (l, m, r) = if unicode {
            (left, middle, right)
        } else {
            ("+", "+", "+")
        };
        let mut out = String::from(l);
        for (idx, w) in widths.iter().enumerate() {
            out.push_str(&horizontal.repeat(w + 2));
            out.push_str(if idx + 1 == widths.len() { r } else { m });
        }
        out
    };

    let rail = format!("{} ", glyphs::connector(tier));
    let push_row = |builder: &mut Builder<'_>, mut spans: Vec<Span<'static>>| {
        let mut prefixed = Vec::with_capacity(spans.len() + 1);
        prefixed.push(Span::styled(rail.clone(), border));
        prefixed.append(&mut spans);
        builder.push_preformatted(indent, prefixed, None);
    };

    push_row(builder, vec![Span::styled(rule("┌", "┬", "┐"), border)]);
    if has_header {
        let wrapped: Vec<Vec<Vec<Span<'static>>>> = header_spans
            .iter()
            .zip(&widths)
            .map(|(cell, w)| wrap_styled_spans(cell, (*w).max(1)))
            .collect();
        let height = wrapped.iter().map(Vec::len).max().unwrap_or(1).max(1);
        for line_idx in 0..height {
            let mut spans = vec![Span::styled(format!("{vertical} "), border)];
            for (c_idx, w) in widths.iter().enumerate() {
                let is_best = best_col == Some(c_idx);
                let pad_style = if is_best {
                    Style::default()
                        .fg(builder.theme.roles.accent_running)
                        .add_modifier(Modifier::BOLD)
                } else {
                    builder.theme.strong()
                };
                let line = wrapped[c_idx].get(line_idx).cloned().unwrap_or_default();
                spans.extend(pad_styled_spans(line, *w, tier, pad_style));
                let edge = if c_idx + 1 == widths.len() {
                    format!(" {vertical}")
                } else {
                    format!(" {vertical} ")
                };
                spans.push(Span::styled(edge, border));
            }
            push_row(builder, spans);
        }
        push_row(builder, vec![Span::styled(rule("├", "┼", "┤"), border)]);
    }
    for row in &body_cells {
        let wrapped: Vec<Vec<Vec<Span<'static>>>> = row
            .iter()
            .zip(&widths)
            .map(|((cell, _), w)| wrap_styled_spans(cell, (*w).max(1)))
            .collect();
        let height = wrapped.iter().map(Vec::len).max().unwrap_or(1).max(1);
        for line_idx in 0..height {
            let mut spans = vec![Span::styled(format!("{vertical} "), border)];
            for (c_idx, w) in widths.iter().enumerate() {
                let pad_style = row[c_idx].1;
                let line = wrapped[c_idx].get(line_idx).cloned().unwrap_or_default();
                spans.extend(pad_styled_spans(line, *w, tier, pad_style));
                let edge = if c_idx + 1 == widths.len() {
                    format!(" {vertical}")
                } else {
                    format!(" {vertical} ")
                };
                spans.push(Span::styled(edge, border));
            }
            push_row(builder, spans);
        }
    }
    push_row(builder, vec![Span::styled(rule("└", "┴", "┘"), border)]);
}

fn table_cell_style(raw: &str, is_first_col: bool, is_best: bool, builder: &Builder<'_>) -> Style {
    if is_yes_token(raw) {
        builder.theme.success()
    } else if is_no_token(raw) && raw.trim() != "-" && raw.trim() != "—" {
        builder.theme.muted()
    } else if is_best {
        Style::default()
            .fg(builder.theme.roles.accent_running)
            .add_modifier(Modifier::BOLD)
    } else if is_first_col {
        Style::default().fg(builder.theme.roles.foreground)
    } else {
        builder.prose
    }
}

fn render_chart(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    if card.rows.is_empty() {
        push_loading_placeholder(builder, indent, tier);
        return;
    }
    let kind = card.chart_variant().trim().to_ascii_lowercase();
    let unit = card
        .unit()
        .map(str::to_string)
        .or_else(|| {
            card.rows
                .iter()
                .filter_map(|r| r.get(1).map(|v| extract_unit(v)).filter(|u| !u.is_empty()))
                .next()
        })
        .unwrap_or_default();
    let palette = chart_colors(builder.theme);
    let (fill_ch, empty_ch) = bar_glyphs(tier);

    if kind == "donut" || kind == "pie" {
        render_share_chart(builder, card, &unit, palette, indent, tier);
        return;
    }

    let headers = card.headers.as_deref().unwrap_or(&[]);
    let series_count = headers
        .len()
        .saturating_sub(1)
        .max(
            card.rows
                .iter()
                .map(|r| r.len().saturating_sub(1))
                .max()
                .unwrap_or(1),
        )
        .max(1);
    let is_stacked = kind == "stacked" && series_count > 1;
    let lower_is_better = lower_is_better_unit(&unit);

    let max_val = if is_stacked {
        card.rows
            .iter()
            .map(|r| {
                (1..=series_count)
                    .filter_map(|i| r.get(i).and_then(|v| parse_numeric_value(v)))
                    .map(f64::abs)
                    .sum::<f64>()
            })
            .fold(0.0_f64, f64::max)
            .max(1.0)
    } else {
        card.rows
            .iter()
            .flat_map(|r| {
                (1..=series_count)
                    .filter_map(|i| r.get(i).and_then(|v| parse_numeric_value(v)))
                    .map(f64::abs)
            })
            .fold(0.0_f64, f64::max)
            .max(1.0)
    };

    if series_count > 1 && headers.len() > 1 {
        let mut legend = Vec::new();
        for s_idx in 0..series_count {
            if s_idx > 0 {
                legend.push(Span::raw("  "));
            }
            let lbl = headers
                .get(s_idx + 1)
                .cloned()
                .unwrap_or_else(|| format!("S{}", s_idx + 1));
            legend.push(Span::styled(
                format!("{fill_ch} "),
                Style::default().fg(palette[s_idx % palette.len()]),
            ));
            legend.extend(inline_markdown_spans(
                &lbl,
                builder.theme.muted(),
                builder,
                false,
            ));
        }
        push_body_line(builder, indent, tier, legend);
    }

    let available = builder.width.saturating_sub(indent + 2);
    let row_labels: Vec<Vec<Span<'static>>> = card
        .rows
        .iter()
        .map(|r| {
            let raw = r.first().map(String::as_str).unwrap_or("");
            inline_markdown_spans(raw, builder.prose, builder, false)
        })
        .collect();
    let label_col = row_labels
        .iter()
        .map(|spans| spans_display_width(spans))
        .max()
        .unwrap_or(6)
        .clamp(4, available.saturating_div(3).clamp(6, 18));
    let bar_width = available.saturating_sub(label_col + 16).clamp(6, 28);

    for (row, label_spans) in card.rows.iter().zip(row_labels) {
        if is_stacked {
            let vals: Vec<f64> = (1..=series_count)
                .map(|i| {
                    row.get(i)
                        .and_then(|v| parse_numeric_value(v))
                        .unwrap_or(0.0)
                        .max(0.0)
                })
                .collect();
            let sum: f64 = vals.iter().sum();
            let mut spans = pad_styled_spans(label_spans, label_col, tier, builder.prose);
            spans.push(Span::raw(" "));
            let mut used_cells = 0usize;
            for (s_idx, v) in vals.iter().enumerate() {
                if *v > 0.0 && used_cells < bar_width {
                    let cells = (((*v / max_val) * bar_width as f64).round() as usize)
                        .max(1)
                        .min(bar_width - used_cells);
                    used_cells += cells;
                    spans.push(Span::styled(
                        fill_ch.repeat(cells),
                        Style::default().fg(palette[s_idx % palette.len()]),
                    ));
                }
            }
            if used_cells < bar_width {
                spans.push(Span::styled(
                    empty_ch.repeat(bar_width - used_cells),
                    builder.theme.muted(),
                ));
            }
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                format_number_with_unit(sum, &unit),
                builder.theme.strong(),
            ));
            push_body_line(builder, indent, tier, spans);
        } else {
            for s_idx in 0..series_count {
                let raw_val = row.get(s_idx + 1).map(String::as_str).unwrap_or("");
                let num = parse_numeric_value(raw_val).unwrap_or(0.0);
                let ratio = (num.abs() / max_val).clamp(0.0, 1.0);
                let filled = (ratio * bar_width as f64).round() as usize;
                let bar_color = if series_count == 1 && lower_is_better {
                    palette[1]
                } else {
                    palette[s_idx % palette.len()]
                };
                let value_display = if unit.is_empty() || raw_val.contains(&unit) {
                    raw_val.to_string()
                } else {
                    format!("{raw_val} {unit}")
                };
                let mut spans = if s_idx == 0 {
                    pad_styled_spans(label_spans.clone(), label_col, tier, builder.prose)
                } else {
                    let series_lbl = headers
                        .get(s_idx + 1)
                        .cloned()
                        .unwrap_or_else(|| format!("S{}", s_idx + 1));
                    let series_spans =
                        inline_markdown_spans(&series_lbl, builder.theme.muted(), builder, false);
                    pad_styled_spans(series_spans, label_col, tier, builder.theme.muted())
                };
                spans.extend([
                    Span::raw(" "),
                    Span::styled(
                        fill_ch.repeat(filled.min(bar_width)),
                        Style::default().fg(bar_color),
                    ),
                    Span::styled(
                        empty_ch.repeat(bar_width.saturating_sub(filled)),
                        builder.theme.muted(),
                    ),
                    Span::raw(" "),
                    Span::styled(value_display, builder.theme.strong()),
                ]);
                push_body_line(builder, indent, tier, spans);
            }
        }
    }
}

fn render_share_chart(
    builder: &mut Builder<'_>,
    card: &ReplyCard,
    unit: &str,
    palette: [Color; 5],
    indent: usize,
    tier: GlyphTier,
) {
    let (fill_ch, empty_ch) = bar_glyphs(tier);
    let items: Vec<(String, f64, String)> = card
        .rows
        .iter()
        .map(|r| {
            let label = r.first().cloned().unwrap_or_default();
            let raw = r.get(1).cloned().unwrap_or_default();
            let val = parse_numeric_value(&raw).unwrap_or(0.0).max(0.0);
            (label, val, raw)
        })
        .collect();
    let total: f64 = items.iter().map(|(_, v, _)| *v).sum::<f64>().max(1.0);
    let bar_width = builder.width.saturating_sub(indent + 6).clamp(12, 36);

    let mut bar_spans = Vec::new();
    let mut used = 0usize;
    for (idx, (_, val, _)) in items.iter().enumerate() {
        if *val > 0.0 && used < bar_width {
            let cells = (((*val / total) * bar_width as f64).round() as usize)
                .max(1)
                .min(bar_width - used);
            used += cells;
            bar_spans.push(Span::styled(
                fill_ch.repeat(cells),
                Style::default().fg(palette[idx % palette.len()]),
            ));
        }
    }
    if used < bar_width {
        bar_spans.push(Span::styled(
            empty_ch.repeat(bar_width - used),
            builder.theme.muted(),
        ));
    }
    push_body_line(builder, indent, tier, bar_spans);

    let mut legend = Vec::new();
    for (idx, (label, val, raw)) in items.iter().enumerate() {
        if idx > 0 {
            legend.push(Span::raw("  "));
        }
        let pct = (*val / total * 100.0).round() as i32;
        let suffix = if !unit.is_empty() && !raw.contains(unit) {
            format!("{raw}{unit} ({pct}%)")
        } else if raw.is_empty() {
            format!("{pct}%")
        } else {
            format!("{raw} ({pct}%)")
        };
        legend.push(Span::styled(
            format!("{fill_ch} "),
            Style::default().fg(palette[idx % palette.len()]),
        ));
        legend.extend(inline_markdown_spans(label, builder.prose, builder, false));
        legend.push(Span::raw(" "));
        legend.push(Span::styled(suffix, builder.theme.strong()));
    }
    push_body_line(builder, indent, tier, legend);
}

fn render_usage(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    if card.rows.is_empty() {
        push_loading_placeholder(builder, indent, tier);
        return;
    }
    let (fill_ch, empty_ch) = bar_glyphs(tier);
    let bar_width = builder.width.saturating_sub(indent + 28).clamp(8, 22);

    for row in &card.rows {
        let what = row.first().map(String::as_str).unwrap_or("");
        let used_raw = row.get(1).map(String::as_str).unwrap_or("");
        let limit_raw = row.get(2).map(String::as_str).unwrap_or("");
        let note = row.get(3).map(String::as_str).unwrap_or("");

        let used = parse_numeric_value(used_raw).unwrap_or(0.0).max(0.0);
        let limit = parse_numeric_value(limit_raw).unwrap_or(100.0).max(1e-6);
        let ratio = (used / limit).clamp(0.0, 1.0);
        let pct = (ratio * 100.0).round() as i32;
        let filled = (ratio * bar_width as f64).round() as usize;
        let bar_style = if ratio >= 0.90 {
            builder.theme.danger()
        } else if ratio >= 0.75 {
            builder.theme.warning()
        } else {
            Style::default().fg(builder.theme.roles.accent_running)
        };

        let what_style = Style::default()
            .fg(builder.theme.roles.foreground)
            .add_modifier(Modifier::BOLD);
        let mut spans = inline_markdown_spans(what, what_style, builder, true);
        spans.extend([
            Span::raw("  "),
            Span::styled("[", builder.theme.muted()),
            Span::styled(fill_ch.repeat(filled.min(bar_width)), bar_style),
            Span::styled(
                empty_ch.repeat(bar_width.saturating_sub(filled)),
                builder.theme.muted(),
            ),
            Span::styled("]", builder.theme.muted()),
            Span::raw(" "),
            Span::styled(format!("{used_raw} / {limit_raw} ({pct}%)"), bar_style),
        ]);
        push_body_line(builder, indent, tier, spans);
        if !note.is_empty() {
            let mut note_spans = vec![Span::raw("  ")];
            note_spans.extend(inline_markdown_spans(
                note,
                builder.theme.muted(),
                builder,
                true,
            ));
            push_body_line(builder, indent, tier, note_spans);
        }
    }
}

fn render_points(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    if card.rows.is_empty() {
        push_loading_placeholder(builder, indent, tier);
        return;
    }
    let bullet = if tier == GlyphTier::Full {
        "• "
    } else {
        "* "
    };
    for row in &card.rows {
        let point = row.first().map(String::as_str).unwrap_or("");
        let why = row.get(1).map(String::as_str).unwrap_or("");
        let figure = row.get(2).map(String::as_str).unwrap_or("");

        let mut spans = vec![Span::styled(
            bullet.to_string(),
            Style::default().fg(builder.theme.markdown.marker),
        )];
        spans.extend(inline_markdown_spans(
            point,
            builder.theme.strong(),
            builder,
            true,
        ));
        if !figure.is_empty() {
            let fig_style = Style::default()
                .fg(builder.theme.roles.accent_running)
                .add_modifier(Modifier::BOLD);
            spans.push(Span::raw("  "));
            spans.extend(inline_markdown_spans(figure, fig_style, builder, true));
        }
        push_body_line(builder, indent, tier, spans);
        if !why.is_empty() {
            let mut why_spans = vec![Span::raw("  ")];
            why_spans.extend(inline_markdown_spans(
                why,
                builder.theme.muted(),
                builder,
                true,
            ));
            push_body_line(builder, indent, tier, why_spans);
        }
    }
}

fn render_facts(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    if card.rows.is_empty() {
        push_loading_placeholder(builder, indent, tier);
        return;
    }
    let key_spans_list: Vec<Vec<Span<'static>>> = card
        .rows
        .iter()
        .map(|r| {
            let raw = r.first().map(String::as_str).unwrap_or("");
            inline_markdown_spans(raw, builder.theme.muted(), builder, false)
        })
        .collect();
    let key_w = key_spans_list
        .iter()
        .map(|spans| spans_display_width(spans))
        .max()
        .unwrap_or(6)
        .clamp(4, 20);
    for (row, key_spans) in card.rows.iter().zip(key_spans_list) {
        let value = row.get(1).map(String::as_str).unwrap_or("");
        let mut spans = pad_styled_spans(key_spans, key_w, tier, builder.theme.muted());
        spans.push(Span::styled(" : ", builder.theme.muted()));
        spans.extend(inline_markdown_spans(
            value,
            Style::default().fg(builder.theme.roles.foreground),
            builder,
            true,
        ));
        push_body_line(builder, indent, tier, spans);
    }
}

fn render_links(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    if card.rows.is_empty() {
        push_loading_placeholder(builder, indent, tier);
        return;
    }
    for row in &card.rows {
        let name = row.first().map(String::as_str).unwrap_or("");
        let url = row.get(1).cloned().unwrap_or_default();
        let state_raw = row.get(2).map(String::as_str).unwrap_or("");
        let note = row.get(3).map(String::as_str).unwrap_or("");

        let link_style = Style::default()
            .fg(builder.theme.roles.link)
            .add_modifier(Modifier::UNDERLINED);
        let mut spans = if name.is_empty() {
            vec![Span::styled(url.clone(), link_style)]
        } else {
            inline_markdown_spans(name, link_style, builder, false)
        };
        if !url.is_empty() {
            spans.push(Span::styled(
                format!(" <{url}>"),
                Style::default().fg(builder.theme.markdown.link_target),
            ));
        }
        if !state_raw.is_empty() {
            let state = classify_state_token(state_raw);
            let (_, style) = state_glyph_and_style(state, builder.theme, tier);
            spans.push(Span::raw(" "));
            spans.push(Span::styled("[", style));
            spans.extend(inline_markdown_spans(state_raw, style, builder, true));
            spans.push(Span::styled("]", style));
        }
        push_body_line(builder, indent, tier, spans);
        if !note.is_empty() {
            let mut note_spans = vec![Span::raw("  ")];
            note_spans.extend(inline_markdown_spans(
                note,
                builder.theme.muted(),
                builder,
                true,
            ));
            push_body_line(builder, indent, tier, note_spans);
        }
    }
}

fn render_files(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    if card.rows.is_empty() {
        push_loading_placeholder(builder, indent, tier);
        return;
    }
    for row in &card.rows {
        let path = row.first().cloned().unwrap_or_default();
        let diff_raw = row.get(1).map(String::as_str).unwrap_or("");
        let note = row.get(2).map(String::as_str).unwrap_or("");
        let (added, removed) = parse_file_diff_counts(diff_raw);

        let mut spans = vec![Span::styled(
            path,
            Style::default().fg(builder.theme.markdown.code_path),
        )];
        if let Some(a) = added {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(format!("+{a}"), builder.theme.success()));
        }
        if let Some(r) = removed {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(format!("-{r}"), builder.theme.danger()));
        }
        push_body_line(builder, indent, tier, spans);
        if !note.is_empty() {
            let mut note_spans = vec![Span::raw("  ")];
            note_spans.extend(inline_markdown_spans(
                note,
                builder.theme.muted(),
                builder,
                true,
            ));
            push_body_line(builder, indent, tier, note_spans);
        }
    }
}

fn render_timeline(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    if card.rows.is_empty() {
        push_loading_placeholder(builder, indent, tier);
        return;
    }
    for row in &card.rows {
        let time = row.first().cloned().unwrap_or_default();
        let what = row.get(1).map(String::as_str).unwrap_or("");
        let detail = row.get(2).map(String::as_str).unwrap_or("");
        let state_raw = row.get(3).map(String::as_str).unwrap_or("");
        let state = if state_raw.is_empty() {
            ReplyCardState::Pending
        } else {
            classify_state_token(state_raw)
        };
        let (glyph, style) = state_glyph_and_style(state, builder.theme, tier);

        let mut spans = vec![Span::styled(format!("{glyph} "), style)];
        if !time.is_empty() {
            spans.push(Span::styled(format!("{time} "), builder.theme.muted()));
        }
        spans.extend(inline_markdown_spans(
            what,
            builder.theme.strong(),
            builder,
            true,
        ));
        if !state_raw.is_empty() {
            spans.push(Span::raw(" "));
            spans.push(Span::styled("[", style));
            spans.extend(inline_markdown_spans(state_raw, style, builder, true));
            spans.push(Span::styled("]", style));
        }
        push_body_line(builder, indent, tier, spans);
        if !detail.is_empty() {
            let mut detail_spans = vec![Span::raw("  ")];
            detail_spans.extend(inline_markdown_spans(
                detail,
                builder.theme.muted(),
                builder,
                true,
            ));
            push_body_line(builder, indent, tier, detail_spans);
        }
    }
}

fn render_code(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    let raw = card.raw_body.as_deref().unwrap_or("");
    let lang = card.syntax();
    let base = builder.theme.code().fg(builder.theme.markdown.code);
    let border = Style::default().fg(builder.theme.markdown.table_border);
    let rail = format!("{} ", glyphs::connector(tier));

    if let Some(lang) = lang.filter(|s| !s.is_empty()) {
        push_body_line(
            builder,
            indent,
            tier,
            vec![Span::styled(
                lang.to_string(),
                Style::default().fg(builder.theme.markdown.code_language),
            )],
        );
    }

    let lines: Vec<&str> = raw.split('\n').collect();
    let lines = match lines.split_last() {
        Some((last, rest)) if last.trim().is_empty() => rest.to_vec(),
        _ => lines,
    };
    for line in lines {
        let mut spans = vec![Span::styled(rail.clone(), border)];
        spans.extend(builder.highlight.highlight(lang, line, base, builder.theme));
        builder.push_preformatted(indent, spans, Some(base));
    }

    for row in &card.rows {
        let mark = row.first().cloned().unwrap_or_default();
        let note = row.get(1).map(String::as_str).unwrap_or("");
        let mut spans = vec![Span::styled(
            format!("[{mark}] "),
            Style::default()
                .fg(builder.theme.roles.accent_running)
                .add_modifier(Modifier::BOLD),
        )];
        spans.extend(inline_markdown_spans(note, builder.prose, builder, true));
        push_body_line(builder, indent, tier, spans);
    }
}

fn render_todo(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    if card.rows.is_empty() {
        push_loading_placeholder(builder, indent, tier);
        return;
    }
    for row in &card.rows {
        let what = row.first().map(String::as_str).unwrap_or("");
        let how = row.get(1).map(String::as_str).unwrap_or("");
        let mut spans = vec![Span::styled(
            format!("{} ", glyphs::checkbox(false, tier)),
            Style::default().fg(builder.theme.markdown.task_todo),
        )];
        spans.extend(inline_markdown_spans(
            what,
            builder.theme.strong(),
            builder,
            true,
        ));
        push_body_line(builder, indent, tier, spans);
        if !how.is_empty() {
            let mut how_spans = vec![Span::raw("    ")];
            how_spans.extend(inline_markdown_spans(
                how,
                builder.theme.muted(),
                builder,
                true,
            ));
            push_body_line(builder, indent, tier, how_spans);
        }
    }
}

fn render_draft(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    let loc = builder.strings.locale;
    if let Some(to) = card.recipient() {
        push_body_line(
            builder,
            indent,
            tier,
            vec![
                Span::styled(
                    loc.text("To: ", "收件人：", "收件者：").to_string(),
                    builder.theme.muted(),
                ),
                Span::styled(to.to_string(), builder.theme.strong()),
            ],
        );
    }
    if let Some(subject) = card.subject() {
        push_body_line(
            builder,
            indent,
            tier,
            vec![
                Span::styled(
                    loc.text("Subject: ", "主题：", "主旨：").to_string(),
                    builder.theme.muted(),
                ),
                Span::styled(subject.to_string(), builder.theme.strong()),
            ],
        );
    }
    if let Some(body) = card.raw_body.as_deref() {
        for line in body.lines() {
            push_body_line(
                builder,
                indent,
                tier,
                vec![Span::styled(line.to_string(), builder.prose)],
            );
        }
    }
}

fn render_choice(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    if card.rows.is_empty() {
        push_loading_placeholder(builder, indent, tier);
        return;
    }
    let best = card
        .recommended()
        .map(|s| parse_inline_markdown(s).text.trim().to_ascii_lowercase());
    let loc = builder.strings.locale;

    for (idx, row) in card.rows.iter().enumerate() {
        let option = row.first().map(String::as_str).unwrap_or("");
        let why = row.get(1).map(String::as_str).unwrap_or("");
        let cost = row.get(2).map(String::as_str).unwrap_or("");
        let is_best = best.as_deref().is_some_and(|b| {
            parse_inline_markdown(option)
                .text
                .trim()
                .to_ascii_lowercase()
                == b
        });

        let mut spans = vec![Span::styled(
            format!("{}. ", idx + 1),
            Style::default().fg(builder.theme.markdown.marker),
        )];
        spans.extend(inline_markdown_spans(
            option,
            builder.theme.strong(),
            builder,
            true,
        ));
        if is_best {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                format!(
                    "[{} {}]",
                    glyphs::pin_marker(tier),
                    loc.text("Recommended", "推荐", "推薦")
                ),
                Style::default()
                    .fg(builder.theme.roles.accent_running)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        if !cost.is_empty() {
            spans.push(Span::styled("  (", builder.theme.muted()));
            spans.extend(inline_markdown_spans(
                cost,
                builder.theme.muted(),
                builder,
                true,
            ));
            spans.push(Span::styled(")", builder.theme.muted()));
        }
        push_body_line(builder, indent, tier, spans);
        if !why.is_empty() {
            let mut why_spans = vec![Span::raw("   ")];
            why_spans.extend(inline_markdown_spans(
                why,
                builder.theme.muted(),
                builder,
                true,
            ));
            push_body_line(builder, indent, tier, why_spans);
        }
    }
}

fn render_ask(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    if card.rows.is_empty() {
        push_loading_placeholder(builder, indent, tier);
        return;
    }
    for row in &card.rows {
        let question = row.first().map(String::as_str).unwrap_or("");
        let options = split_option_list(row.get(1).map(String::as_str).unwrap_or(""));
        let suggested = row.get(2).map(|s| s.trim()).unwrap_or("");

        let mut q_spans = vec![Span::styled(
            "? ",
            Style::default().fg(builder.theme.roles.accent_running),
        )];
        q_spans.extend(inline_markdown_spans(
            question,
            builder.theme.strong(),
            builder,
            true,
        ));
        push_body_line(builder, indent, tier, q_spans);
        if !options.is_empty() {
            let mut spans = vec![Span::raw("  ")];
            for (idx, opt) in options.iter().enumerate() {
                if idx > 0 {
                    spans.push(Span::raw("  "));
                }
                let chosen = !suggested.is_empty() && opt == suggested;
                let style = if chosen {
                    Style::default()
                        .fg(builder.theme.roles.accent_running)
                        .add_modifier(Modifier::BOLD)
                } else {
                    builder.prose
                };
                spans.push(Span::styled(
                    format!("{} ", glyphs::radio(chosen, tier)),
                    style,
                ));
                spans.extend(inline_markdown_spans(opt, style, builder, true));
            }
            push_body_line(builder, indent, tier, spans);
        }
    }
}

fn render_form(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    if card.rows.is_empty() {
        push_loading_placeholder(builder, indent, tier);
        return;
    }
    let key_spans_list: Vec<Vec<Span<'static>>> = card
        .rows
        .iter()
        .map(|r| {
            let raw = r.first().map(String::as_str).unwrap_or("");
            inline_markdown_spans(raw, builder.theme.muted(), builder, false)
        })
        .collect();
    let key_w = key_spans_list
        .iter()
        .map(|spans| spans_display_width(spans))
        .max()
        .unwrap_or(6)
        .clamp(4, 20);
    for (row, key_spans) in card.rows.iter().zip(key_spans_list) {
        let value = row.get(1).cloned().unwrap_or_default();
        let unit = row.get(2).map(String::as_str).unwrap_or("");

        let mut spans = pad_styled_spans(key_spans, key_w, tier, builder.theme.muted());
        spans.push(Span::styled(" : ", builder.theme.muted()));
        spans.push(Span::styled(
            format!("[{}]", if value.is_empty() { " " } else { &value }),
            Style::default().fg(builder.theme.roles.foreground),
        ));
        if !unit.is_empty() {
            spans.push(Span::styled(" ", builder.theme.muted()));
            spans.extend(inline_markdown_spans(
                unit,
                builder.theme.muted(),
                builder,
                false,
            ));
        }
        push_body_line(builder, indent, tier, spans);
    }
}

#[cfg(test)]
mod tests {
    use crate::locale::{Locale, Strings};
    use crate::markdown::{
        Block, MarkdownInput, StreamingMarkdown, parse_markdown, render_markdown,
    };
    use crate::theme::{ColorCapability, ColorMode, GlyphMode, TuiTheme};
    use vibex_ui::GpuiThemeMode;

    fn test_theme(glyphs: GlyphMode, color_mode: ColorMode) -> TuiTheme {
        TuiTheme::resolve(
            Some("vibex-dark"),
            GpuiThemeMode::Dark,
            ColorCapability {
                mode: color_mode,
                glyphs,
            },
        )
    }

    #[test]
    fn parser_turns_vibex_card_and_colon_fences_into_reply_card_blocks() {
        let md = "Intro\n\n```vibex-card status\ntitle: PR #145\n| Item | Status | Detail |\n| --- | --- | --- |\n| Check | done | Clean |\n```\n\n```vibex-card:kpi\n| Metric | Value |\n| --- | --- |\n| Latency | 12ms |\n```\n\n```rust\nfn main() {}\n```";
        let doc = parse_markdown(MarkdownInput::new(md, "", 0));
        let cards: Vec<_> = doc
            .blocks
            .iter()
            .filter_map(|b| match &b.kind {
                Block::ReplyCard {
                    meta,
                    closed,
                    source,
                } => Some((meta.as_deref(), *closed, source.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].0, Some("status"));
        assert!(cards[0].1);
        assert_eq!(cards[1].0, Some("kpi"));
        assert!(cards[1].1);
        assert!(doc.blocks.iter().any(|b| matches!(
            &b.kind,
            Block::Code { language: Some(lang), .. } if lang == "rust"
        )));
    }

    #[test]
    fn renders_status_matrix_chart_and_quota_in_unicode_and_ascii_without_raw_pipes() {
        let md = concat!(
            "```vibex-card status\n",
            "title: PR #145 进度\n",
            "| Item | Status | Detail |\n",
            "| --- | --- | --- |\n",
            "| 核对分支 | done | 无冲突 |\n",
            "| 合并代码 | doing | 进行中 |\n",
            "```\n\n",
            "```vibex-card matrix\n",
            "title: Runtime choice\n",
            "recommended: Local\n",
            "| Feature | Local | Cloud |\n",
            "| --- | --- | --- |\n",
            "| Offline | yes | no |\n",
            "```\n\n",
            "```vibex-card chart\n",
            "variant: bar\n",
            "unit: ms\n",
            "| Stage | Cost |\n",
            "| --- | --- |\n",
            "| Parse | 12 |\n",
            "| Render | 24 |\n",
            "```\n\n",
            "```vibex-card quota\n",
            "| Resource | Used | Limit | Note |\n",
            "| --- | --- | --- | --- |\n",
            "| Memory | 68 | 100 | Peak |\n",
            "```\n",
        );

        let strings_zh = Strings::for_locale(Locale::ZhCn);
        let unicode = render_markdown(
            md,
            &test_theme(GlyphMode::Unicode, ColorMode::TrueColor),
            80,
            strings_zh,
        );
        let text = unicode.text();
        assert!(text.contains("PR #145 进度"));
        assert!(text.contains("1 / 2"));
        assert!(text.contains("✓ 核对分支"));
        assert!(text.contains("● 合并代码"));
        assert!(text.contains("★ 推荐"));
        assert!(text.contains("█"));
        assert!(text.contains("68 / 100 (68%)"));
        assert!(!text.contains("| --- |"));

        // Legacy ASCII + NO_COLOR must remain completely legible with zero box-drawing chars.
        let ascii = render_markdown(
            md,
            &test_theme(GlyphMode::Ascii, ColorMode::None),
            80,
            Strings::for_locale(Locale::En),
        );
        let ascii_text = ascii.text();
        assert!(ascii_text.contains("v 核对分支"));
        assert!(ascii_text.contains("* Best"));
        assert!(ascii_text.contains('#'));
        for forbidden in ["┃", "│", "✓", "●", "█", "░", "┌", "└", "★"] {
            assert!(
                !ascii_text.contains(forbidden),
                "ASCII fallback leaked {forbidden:?} in:\n{ascii_text}"
            );
        }
    }

    #[test]
    fn narrow_terminal_wraps_matrix_and_streaming_card_settles_cleanly() {
        let md = "```vibex-card matrix\ntitle: Compact\nrecommended: A\n| Key | A | B |\n| --- | --- | --- |\n| Speed | fast | slow |\n```\n";
        let theme = test_theme(GlyphMode::Unicode, ColorMode::TrueColor);
        let strings = Strings::for_locale(Locale::En);

        let narrow = render_markdown(md, &theme, 24, strings);
        assert!(narrow.text().contains("Compact"));
        assert!(narrow.text().contains("fast"));

        let mut stream = StreamingMarkdown::new();
        stream.push(
            "```vibex-card status\ntitle: Build\n",
            &theme,
            60,
            strings,
            theme.prose(),
        );
        assert!(stream.rendered().text().contains("Build"));
        stream.push(
            "| Item | Status |\n| --- | --- |\n| Compile | done |\n```\n\nDone.",
            &theme,
            60,
            strings,
            theme.prose(),
        );
        assert!(stream.rendered().text().contains("1 / 1"));
        assert!(stream.rendered().text().contains("Compile"));
    }

    #[test]
    fn renders_inline_markdown_styles_and_tokens_inside_cards_for_unicode_and_ascii() {
        use ratatui::style::Modifier;

        let md = concat!(
            "```vibex-card status\n",
            "title: `0.12.0` **发布评估**\n",
            "| Item | Status | Detail |\n",
            "| --- | --- | --- |\n",
            "| `#9262` Android *blur* | 高风险（PR `#9272` 待合并） | **直接命中 Vibex**：[session/mod.rs](file:///work/session/mod.rs#L5555)，卡顿 ~0.5s 而非 ~20ms（~~旧方案~~） |\n",
            "```\n\n",
            "```vibex-card matrix\n",
            "title: **依赖对比**\n",
            "recommended: `v0.12.0`\n",
            "| 维度 | `v0.12.0` | `v0.11.1` |\n",
            "| --- | --- | --- |\n",
            "| 状态 | **可用**，见 [notes](https://example.com/notes) | ~~旧版~~ |\n",
            "```\n",
        );

        let theme = test_theme(GlyphMode::Unicode, ColorMode::TrueColor);
        let rendered = render_markdown(md, &theme, 100, Strings::for_locale(Locale::ZhCn));
        let plain = rendered.text();

        assert!(plain.contains("0.12.0 发布评估"), "got:\n{plain}");
        assert!(
            plain.contains("#9262 Android blur  [高风险（PR #9272 待合并）]")
                || plain.contains("#9262 Android blur [高风险（PR #9272 待合并）]"),
            "got:\n{plain}"
        );
        assert!(
            plain.contains("直接命中 Vibex：▤ session/mod.rs，卡顿 ~0.5s 而非 ~20ms（旧方案）"),
            "got:\n{plain}"
        );
        assert!(plain.contains("v0.12.0 ★ 推荐"), "got:\n{plain}");
        assert!(
            plain.contains("notes <https://example.com/notes>"),
            "got:\n{plain}"
        );
        for raw_syntax in ["**", "~~", "`", "file:///"] {
            assert!(
                !plain.contains(raw_syntax),
                "raw markdown delimiter {raw_syntax:?} leaked in:\n{plain}"
            );
        }

        let all_spans: Vec<_> = rendered
            .lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .collect();
        assert!(all_spans.iter().any(|span| {
            span.content.as_ref().contains("blur")
                && span.style.add_modifier.contains(Modifier::ITALIC)
        }));
        assert!(all_spans.iter().any(|span| {
            span.content.as_ref().contains("旧方案")
                && span.style.add_modifier.contains(Modifier::CROSSED_OUT)
        }));
        assert!(
            !all_spans.iter().any(|span| {
                span.content.as_ref().contains("0.5s")
                    && span.style.add_modifier.contains(Modifier::CROSSED_OUT)
            }),
            "single tildes (~0.5s ... ~20ms) must not become strikethrough"
        );
        assert!(all_spans.iter().any(|span| {
            span.content.as_ref() == "0.12.0" && span.style.fg == Some(theme.markdown.code_number)
        }));
        assert!(all_spans.iter().any(|span| {
            span.content.as_ref() == "notes"
                && span.style.add_modifier.contains(Modifier::UNDERLINED)
                && span.style.fg == Some(theme.roles.link)
        }));

        // ASCII + NO_COLOR fallback must stay strictly ASCII with `F session/mod.rs`.
        let ascii = render_markdown(
            md,
            &test_theme(GlyphMode::Ascii, ColorMode::None),
            100,
            Strings::for_locale(Locale::En),
        );
        let ascii_text = ascii.text();
        assert!(
            ascii_text.contains("F session/mod.rs"),
            "got:\n{ascii_text}"
        );
        for forbidden in ["▤", "┃", "│", "★", "…"] {
            assert!(
                !ascii_text.contains(forbidden),
                "ASCII fallback leaked {forbidden:?} in:\n{ascii_text}"
            );
        }
    }
}
