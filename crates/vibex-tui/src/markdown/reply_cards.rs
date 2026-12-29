//! Character-grid renderer for inline fenced ```` ```ui <kind> ```` Agent reply
//! cards inside the Vibex TUI.
//!
//! Consumes the shared [`vibex_ui::reply_cards`] parser so Desktop, Bot Space,
//! Mobile, and TUI share identical fence syntax and semantics while rendering
//! strictly within TUI's display-width budget, colour-degradation contract
//! (`TrueColor` -> `Ansi256` -> `Ansi16` -> `NO_COLOR`), and Unicode/ASCII
//! glyph fallback contract (`GlyphTier::Full` / `GlyphTier::Legacy`).

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use vibex_ui::reply_cards::{
    ReplyCard, ReplyCardKind, ReplyCardState, classify_state_token, extract_unit, is_no_token,
    is_yes_token, less_is_better_unit, parse_file_diff_counts, parse_numeric_value,
    parse_reply_card, split_option_list,
};

use crate::glyphs::{self, GlyphTier};
use crate::markdown::render::Builder;
use crate::text::{display_width, take_width, wrap_text};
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
                vec![Span::styled(line.clone(), builder.prose)],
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
        ReplyCardKind::Compare | ReplyCardKind::Table => {
            render_data_table(builder, &card, indent, tier);
        }
        ReplyCardKind::Stats => render_stats(builder, &card, indent, tier),
        ReplyCardKind::Chart => render_chart(builder, &card, indent, tier),
        ReplyCardKind::Usage => render_usage(builder, &card, indent, tier),
        ReplyCardKind::Checks | ReplyCardKind::Steps => {
            render_state_list(builder, &card, indent, tier);
        }
        ReplyCardKind::Points => render_points(builder, &card, indent, tier),
        ReplyCardKind::Facts => render_facts(builder, &card, indent, tier),
        ReplyCardKind::Links => render_links(builder, &card, indent, tier),
        ReplyCardKind::Files => render_files(builder, &card, indent, tier),
        ReplyCardKind::Timeline => render_timeline(builder, &card, indent, tier),
        ReplyCardKind::Code | ReplyCardKind::App => render_code(builder, &card, indent, tier),
        ReplyCardKind::Todo => render_todo(builder, &card, indent, tier),
        ReplyCardKind::Draft => render_draft(builder, &card, indent, tier),
        ReplyCardKind::Choice => render_choice(builder, &card, indent, tier),
        ReplyCardKind::Ask => render_ask(builder, &card, indent, tier),
        ReplyCardKind::Form => render_form(builder, &card, indent, tier),
        ReplyCardKind::Gallery => render_gallery(builder, &card, indent, tier),
    }

    if !card.kind.is_interactive_reply()
        && let Some(note) = card.note()
    {
        push_body_line(
            builder,
            indent,
            tier,
            vec![Span::styled(note.to_string(), builder.theme.muted())],
        );
    }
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
    let mut spans = vec![Span::styled(title.to_string(), builder.theme.strong())];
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
        ReplyCardState::Ok => (glyphs::check_mark(tier), theme.success()),
        ReplyCardState::Bad => (glyphs::ballot_x(tier), theme.danger()),
        ReplyCardState::Warn => ("!", theme.warning()),
        ReplyCardState::Running => (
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
        ReplyCardKind::Compare => loc.text("Comparison", "对比", "對比"),
        ReplyCardKind::Stats => loc.text("Summary", "指标概览", "指標概覽"),
        ReplyCardKind::Chart => loc.text("Chart", "图表", "圖表"),
        ReplyCardKind::Usage => loc.text("Usage", "用量", "用量"),
        ReplyCardKind::Checks => loc.text("Checks", "检查项", "檢查項"),
        ReplyCardKind::Steps => loc.text("Progress", "进度", "進度"),
        ReplyCardKind::Points => loc.text("Key points", "要点", "要點"),
        ReplyCardKind::Facts => loc.text("Details", "详情", "詳情"),
        ReplyCardKind::Links => loc.text("Links", "链接", "連結"),
        ReplyCardKind::Files => loc.text("Files", "文件", "檔案"),
        ReplyCardKind::Timeline => loc.text("Timeline", "时间线", "時間線"),
        ReplyCardKind::Code => loc.text("Code", "代码", "程式碼"),
        ReplyCardKind::Todo => loc.text("Next steps", "待办清单", "待辦清單"),
        ReplyCardKind::Draft => loc.text("Draft", "草稿", "草稿"),
        ReplyCardKind::Choice => loc.text("Choose an option", "请选择", "請選擇"),
        ReplyCardKind::Ask => loc.text("Questions", "需要确认", "需要確認"),
        ReplyCardKind::Form => loc.text("Parameters", "参数填写", "參數填寫"),
        ReplyCardKind::Gallery => loc.text("Gallery", "图片", "圖片"),
        ReplyCardKind::App => loc.text("Widget", "交互组件", "互動元件"),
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
        ReplyCardKind::Files if !card.rows.is_empty() => Some(loc.text_filled(
            "{count} changed files",
            "共变更 {count} 个文件",
            "共變更 {count} 個檔案",
            &[("count", card.rows.len().to_string())],
        )),
        ReplyCardKind::Todo if !card.rows.is_empty() => Some(loc.text_filled(
            "{count} next steps",
            "待办清单（{count} 项）",
            "待辦清單（{count} 項）",
            &[("count", card.rows.len().to_string())],
        )),
        _ => None,
    }
}

fn card_header_aside(card: &ReplyCard) -> Option<String> {
    if card.kind == ReplyCardKind::Code {
        return card.setting("file").map(str::to_string);
    }
    if !card.done {
        return None;
    }
    match card.kind {
        ReplyCardKind::Steps | ReplyCardKind::Checks => {
            let done = card
                .rows
                .iter()
                .filter(|r| {
                    r.get(1)
                        .is_some_and(|s| classify_state_token(s) == ReplyCardState::Ok)
                })
                .count();
            Some(format!("{done} / {}", card.rows.len()))
        }
        ReplyCardKind::Files => {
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

fn truncate_cell(text: &str, width: usize, tier: GlyphTier) -> String {
    if display_width(text) <= width {
        return text.to_string();
    }
    let ellipsis = match tier {
        GlyphTier::Full => "…",
        GlyphTier::Legacy => ".",
    };
    let keep = width.saturating_sub(display_width(ellipsis));
    format!("{}{ellipsis}", take_width(text, keep).0)
}

fn pad_left(text: &str, width: usize, tier: GlyphTier) -> String {
    let text = truncate_cell(text, width, tier);
    let pad = width.saturating_sub(display_width(&text));
    format!("{text}{}", " ".repeat(pad))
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
        let name = row.first().cloned().unwrap_or_default();
        let state_raw = row.get(1).map(String::as_str).unwrap_or("");
        let detail = row.get(2).cloned().unwrap_or_default();
        let state = classify_state_token(state_raw);
        let (glyph, state_style) = state_glyph_and_style(state, builder.theme, tier);

        let mut spans = vec![
            Span::styled(format!("{glyph} "), state_style),
            Span::styled(
                name,
                Style::default()
                    .fg(builder.theme.roles.foreground)
                    .add_modifier(Modifier::BOLD),
            ),
        ];
        if !state_raw.is_empty() {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(format!("[{state_raw}]"), state_style));
        }
        push_body_line(builder, indent, tier, spans);

        if !detail.is_empty() {
            push_body_line(
                builder,
                indent,
                tier,
                vec![Span::raw("  "), Span::styled(detail, builder.theme.muted())],
            );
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
        let name = row.first().cloned().unwrap_or_default();
        let value = row.get(1).cloned().unwrap_or_default();
        let change = row.get(2).cloned().unwrap_or_default();

        let mut item_text = format!("{name}: {value}");
        if !change.is_empty() {
            item_text.push_str(&format!(" ({change})"));
        }
        let item_w = display_width(&item_text);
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
        line_spans.push(Span::styled(format!("{name}: "), builder.theme.muted()));
        line_spans.push(Span::styled(value, builder.theme.strong()));
        if !change.is_empty() {
            line_spans.push(Span::styled(
                format!(" ({change})"),
                delta_style(&change, builder.theme),
            ));
        }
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

    let best_name = card.setting("best").map(|b| b.trim().to_ascii_lowercase());
    let best_col = best_name.as_deref().and_then(|target| {
        headers.iter().position(|h| {
            let clean = h.trim().to_ascii_lowercase();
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
    let mut cells: Vec<Vec<String>> = Vec::with_capacity(card.rows.len() + usize::from(has_header));
    if has_header {
        let mut hrow = Vec::with_capacity(col_count);
        for c_idx in 0..col_count {
            let mut label = headers.get(c_idx).cloned().unwrap_or_default();
            if best_col == Some(c_idx) {
                label.push_str(&best_badge);
            }
            hrow.push(label);
        }
        cells.push(hrow);
    }
    for row in &card.rows {
        let mut r = Vec::with_capacity(col_count);
        for c_idx in 0..col_count {
            r.push(row.get(c_idx).cloned().unwrap_or_default());
        }
        cells.push(r);
    }

    let inner_indent = indent + 2;
    let separators = col_count * 3 + 1;
    let available = builder.width.saturating_sub(inner_indent);
    if available < separators + col_count * 3 {
        // Narrow terminal fallback: vertical key: value records so no cell clips.
        let offset = usize::from(has_header);
        for row in cells.iter().skip(offset) {
            for (c_idx, cell) in row.iter().enumerate() {
                let mut spans = Vec::new();
                if has_header {
                    let hdr_style = if best_col == Some(c_idx) {
                        Style::default()
                            .fg(builder.theme.roles.accent_running)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        builder.theme.strong()
                    };
                    spans.push(Span::styled(format!("{}: ", cells[0][c_idx]), hdr_style));
                }
                spans.push(format_table_cell_span(
                    cell,
                    c_idx == 0,
                    best_col == Some(c_idx),
                    builder,
                    tier,
                ));
                push_body_line(builder, indent, tier, spans);
            }
        }
        return;
    }

    let budget = available - separators;
    let mut widths = vec![3usize; col_count];
    for row in &cells {
        for (c_idx, cell) in row.iter().enumerate() {
            widths[c_idx] = widths[c_idx].max(display_width(cell).min(budget));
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
    for (r_idx, row) in cells.iter().enumerate() {
        let is_head = r_idx == 0 && has_header;
        let wrapped: Vec<Vec<_>> = row
            .iter()
            .zip(&widths)
            .map(|(cell, w)| wrap_text(cell, (*w).max(1)))
            .collect();
        let height = wrapped.iter().map(Vec::len).max().unwrap_or(1).max(1);
        for line_idx in 0..height {
            let mut spans = vec![Span::styled(format!("{vertical} "), border)];
            for (c_idx, w) in widths.iter().enumerate() {
                let raw = wrapped[c_idx]
                    .get(line_idx)
                    .map(|l| l.text.as_str())
                    .unwrap_or_default();
                let is_best = best_col == Some(c_idx);
                let style = if is_head {
                    if is_best {
                        Style::default()
                            .fg(builder.theme.roles.accent_running)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        builder.theme.strong()
                    }
                } else {
                    table_cell_style(raw, c_idx == 0, is_best, builder)
                };
                let padded = pad_left(raw, *w, tier);
                spans.push(Span::styled(padded, style));
                let edge = if c_idx + 1 == widths.len() {
                    format!(" {vertical}")
                } else {
                    format!(" {vertical} ")
                };
                spans.push(Span::styled(edge, border));
            }
            push_row(builder, spans);
        }
        if is_head {
            push_row(builder, vec![Span::styled(rule("├", "┼", "┤"), border)]);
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

fn format_table_cell_span(
    raw: &str,
    is_first_col: bool,
    is_best: bool,
    builder: &Builder<'_>,
    tier: GlyphTier,
) -> Span<'static> {
    let style = table_cell_style(raw, is_first_col, is_best, builder);
    let label = if is_yes_token(raw) {
        format!("{} {raw}", glyphs::check_mark(tier))
    } else {
        raw.to_string()
    };
    Span::styled(label, style)
}

fn render_chart(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    if card.rows.is_empty() {
        push_loading_placeholder(builder, indent, tier);
        return;
    }
    let kind = card
        .setting("kind")
        .unwrap_or("bar")
        .trim()
        .to_ascii_lowercase();
    let unit = card
        .setting("unit")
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

    if kind == "share" || kind == "pie" || kind == "donut" {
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
    let lower_is_better = less_is_better_unit(&unit);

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
            legend.push(Span::styled(lbl, builder.theme.muted()));
        }
        push_body_line(builder, indent, tier, legend);
    }

    let available = builder.width.saturating_sub(indent + 2);
    let label_col = card
        .rows
        .iter()
        .map(|r| display_width(r.first().map(String::as_str).unwrap_or("")))
        .max()
        .unwrap_or(6)
        .clamp(4, available.saturating_div(3).clamp(6, 18));
    let bar_width = available.saturating_sub(label_col + 16).clamp(6, 28);

    for row in &card.rows {
        let label = row.first().cloned().unwrap_or_default();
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
            let mut spans = vec![
                Span::styled(pad_left(&label, label_col, tier), builder.prose),
                Span::raw(" "),
            ];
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
                let row_label = if s_idx == 0 {
                    label.clone()
                } else {
                    headers
                        .get(s_idx + 1)
                        .cloned()
                        .unwrap_or_else(|| format!("S{}", s_idx + 1))
                };
                let spans = vec![
                    Span::styled(
                        pad_left(&row_label, label_col, tier),
                        if s_idx == 0 {
                            builder.prose
                        } else {
                            builder.theme.muted()
                        },
                    ),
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
                ];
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
        legend.push(Span::styled(format!("{label} "), builder.prose));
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
        let what = row.first().cloned().unwrap_or_default();
        let used_raw = row.get(1).map(String::as_str).unwrap_or("");
        let limit_raw = row.get(2).map(String::as_str).unwrap_or("");
        let note = row.get(3).cloned().unwrap_or_default();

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

        let spans = vec![
            Span::styled(
                what,
                Style::default()
                    .fg(builder.theme.roles.foreground)
                    .add_modifier(Modifier::BOLD),
            ),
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
        ];
        push_body_line(builder, indent, tier, spans);
        if !note.is_empty() {
            push_body_line(
                builder,
                indent,
                tier,
                vec![Span::raw("  "), Span::styled(note, builder.theme.muted())],
            );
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
        let point = row.first().cloned().unwrap_or_default();
        let why = row.get(1).cloned().unwrap_or_default();
        let figure = row.get(2).cloned().unwrap_or_default();

        let mut spans = vec![
            Span::styled(
                bullet.to_string(),
                Style::default().fg(builder.theme.markdown.marker),
            ),
            Span::styled(point, builder.theme.strong()),
        ];
        if !figure.is_empty() {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                figure,
                Style::default()
                    .fg(builder.theme.roles.accent_running)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        push_body_line(builder, indent, tier, spans);
        if !why.is_empty() {
            push_body_line(
                builder,
                indent,
                tier,
                vec![Span::raw("  "), Span::styled(why, builder.theme.muted())],
            );
        }
    }
}

fn render_facts(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    if card.rows.is_empty() {
        push_loading_placeholder(builder, indent, tier);
        return;
    }
    let key_w = card
        .rows
        .iter()
        .map(|r| display_width(r.first().map(String::as_str).unwrap_or("")))
        .max()
        .unwrap_or(6)
        .clamp(4, 20);
    for row in &card.rows {
        let name = row.first().cloned().unwrap_or_default();
        let value = row.get(1).cloned().unwrap_or_default();
        push_body_line(
            builder,
            indent,
            tier,
            vec![
                Span::styled(pad_left(&name, key_w, tier), builder.theme.muted()),
                Span::styled(" : ", builder.theme.muted()),
                Span::styled(value, Style::default().fg(builder.theme.roles.foreground)),
            ],
        );
    }
}

fn render_links(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    if card.rows.is_empty() {
        push_loading_placeholder(builder, indent, tier);
        return;
    }
    for row in &card.rows {
        let name = row.first().cloned().unwrap_or_default();
        let url = row.get(1).cloned().unwrap_or_default();
        let state_raw = row.get(2).cloned().unwrap_or_default();
        let note = row.get(3).cloned().unwrap_or_default();

        let label = if name.is_empty() { url.clone() } else { name };
        let mut spans = vec![Span::styled(
            label,
            Style::default()
                .fg(builder.theme.roles.link)
                .add_modifier(Modifier::UNDERLINED),
        )];
        if !url.is_empty() {
            spans.push(Span::styled(
                format!(" <{url}>"),
                Style::default().fg(builder.theme.markdown.link_target),
            ));
        }
        if !state_raw.is_empty() {
            let state = classify_state_token(&state_raw);
            let (_, style) = state_glyph_and_style(state, builder.theme, tier);
            spans.push(Span::raw(" "));
            spans.push(Span::styled(format!("[{state_raw}]"), style));
        }
        push_body_line(builder, indent, tier, spans);
        if !note.is_empty() {
            push_body_line(
                builder,
                indent,
                tier,
                vec![Span::raw("  "), Span::styled(note, builder.theme.muted())],
            );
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
        let note = row.get(2).cloned().unwrap_or_default();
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
            push_body_line(
                builder,
                indent,
                tier,
                vec![Span::raw("  "), Span::styled(note, builder.theme.muted())],
            );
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
        let what = row.get(1).cloned().unwrap_or_default();
        let detail = row.get(2).cloned().unwrap_or_default();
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
        spans.push(Span::styled(what, builder.theme.strong()));
        if !state_raw.is_empty() {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(format!("[{state_raw}]"), style));
        }
        push_body_line(builder, indent, tier, spans);
        if !detail.is_empty() {
            push_body_line(
                builder,
                indent,
                tier,
                vec![Span::raw("  "), Span::styled(detail, builder.theme.muted())],
            );
        }
    }
}

fn render_code(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    let raw = card.raw_body.as_deref().unwrap_or("");
    let lang = card.setting("lang");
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
        let note = row.get(1).cloned().unwrap_or_default();
        push_body_line(
            builder,
            indent,
            tier,
            vec![
                Span::styled(
                    format!("[{mark}] "),
                    Style::default()
                        .fg(builder.theme.roles.accent_running)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(note, builder.prose),
            ],
        );
    }
}

fn render_todo(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    if card.rows.is_empty() {
        push_loading_placeholder(builder, indent, tier);
        return;
    }
    for row in &card.rows {
        let what = row.first().cloned().unwrap_or_default();
        let how = row.get(1).cloned().unwrap_or_default();
        push_body_line(
            builder,
            indent,
            tier,
            vec![
                Span::styled(
                    format!("{} ", glyphs::checkbox(false, tier)),
                    Style::default().fg(builder.theme.markdown.task_todo),
                ),
                Span::styled(what, builder.theme.strong()),
            ],
        );
        if !how.is_empty() {
            push_body_line(
                builder,
                indent,
                tier,
                vec![Span::raw("    "), Span::styled(how, builder.theme.muted())],
            );
        }
    }
}

fn render_draft(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    let loc = builder.strings.locale;
    if let Some(to) = card.setting("to").filter(|s| !s.is_empty()) {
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
    if let Some(subject) = card.setting("subject").filter(|s| !s.is_empty()) {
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
    let best = card.setting("best").map(|s| s.trim().to_ascii_lowercase());
    let loc = builder.strings.locale;

    for (idx, row) in card.rows.iter().enumerate() {
        let option = row.first().cloned().unwrap_or_default();
        let why = row.get(1).cloned().unwrap_or_default();
        let cost = row.get(2).cloned().unwrap_or_default();
        let is_best = best
            .as_deref()
            .is_some_and(|b| option.trim().to_ascii_lowercase() == b);

        let mut spans = vec![
            Span::styled(
                format!("{}. ", idx + 1),
                Style::default().fg(builder.theme.markdown.marker),
            ),
            Span::styled(option, builder.theme.strong()),
        ];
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
            spans.push(Span::styled(format!("  ({cost})"), builder.theme.muted()));
        }
        push_body_line(builder, indent, tier, spans);
        if !why.is_empty() {
            push_body_line(
                builder,
                indent,
                tier,
                vec![Span::raw("   "), Span::styled(why, builder.theme.muted())],
            );
        }
    }
}

fn render_ask(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    if card.rows.is_empty() {
        push_loading_placeholder(builder, indent, tier);
        return;
    }
    for row in &card.rows {
        let question = row.first().cloned().unwrap_or_default();
        let options = split_option_list(row.get(1).map(String::as_str).unwrap_or(""));
        let suggested = row.get(2).map(|s| s.trim()).unwrap_or("");

        push_body_line(
            builder,
            indent,
            tier,
            vec![
                Span::styled(
                    "? ",
                    Style::default().fg(builder.theme.roles.accent_running),
                ),
                Span::styled(question, builder.theme.strong()),
            ],
        );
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
                    format!("{} {opt}", glyphs::radio(chosen, tier)),
                    style,
                ));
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
    let key_w = card
        .rows
        .iter()
        .map(|r| display_width(r.first().map(String::as_str).unwrap_or("")))
        .max()
        .unwrap_or(6)
        .clamp(4, 20);
    for row in &card.rows {
        let name = row.first().cloned().unwrap_or_default();
        let value = row.get(1).cloned().unwrap_or_default();
        let unit = row.get(2).cloned().unwrap_or_default();

        let mut spans = vec![
            Span::styled(pad_left(&name, key_w, tier), builder.theme.muted()),
            Span::styled(" : ", builder.theme.muted()),
            Span::styled(
                format!("[{}]", if value.is_empty() { " " } else { &value }),
                Style::default().fg(builder.theme.roles.foreground),
            ),
        ];
        if !unit.is_empty() {
            spans.push(Span::styled(format!(" {unit}"), builder.theme.muted()));
        }
        push_body_line(builder, indent, tier, spans);
    }
}

fn render_gallery(builder: &mut Builder<'_>, card: &ReplyCard, indent: usize, tier: GlyphTier) {
    if card.rows.is_empty() {
        push_loading_placeholder(builder, indent, tier);
        return;
    }
    let img_label = builder.strings.transcript_image();
    for row in &card.rows {
        let title = row.first().cloned().unwrap_or_default();
        let src = row.get(1).cloned().unwrap_or_default();
        let note = row.get(2).cloned().unwrap_or_default();

        let mut spans = vec![Span::styled(
            format!("[{img_label}] "),
            Style::default().fg(builder.theme.markdown.special),
        )];
        if !title.is_empty() {
            spans.push(Span::styled(title, builder.theme.strong()));
        }
        if !src.is_empty() {
            spans.push(Span::styled(
                format!(" <{src}>"),
                Style::default().fg(builder.theme.markdown.link_target),
            ));
        }
        push_body_line(builder, indent, tier, spans);
        if !note.is_empty() {
            push_body_line(
                builder,
                indent,
                tier,
                vec![Span::raw("  "), Span::styled(note, builder.theme.muted())],
            );
        }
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
    fn parser_turns_ui_and_ui_colon_fences_into_reply_card_blocks() {
        let md = "Intro\n\n```ui steps\ntitle: PR #145\n| Step | State | Detail |\n| --- | --- | --- |\n| Check | done | Clean |\n```\n\n```ui:stats\n| Name | Value |\n| --- | --- |\n| Latency | 12ms |\n```\n\n```rust\nfn main() {}\n```";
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
        assert_eq!(cards[0].0, Some("steps"));
        assert!(cards[0].1);
        assert_eq!(cards[1].0, Some("stats"));
        assert!(cards[1].1);
        assert!(doc.blocks.iter().any(|b| matches!(
            &b.kind,
            Block::Code { language: Some(lang), .. } if lang == "rust"
        )));
    }

    #[test]
    fn renders_steps_compare_chart_and_usage_in_unicode_and_ascii_without_raw_pipes() {
        let md = concat!(
            "```ui steps\n",
            "title: PR #145 进度\n",
            "| Step | State | Detail |\n",
            "| --- | --- | --- |\n",
            "| 核对分支 | done | 无冲突 |\n",
            "| 合并代码 | doing | 进行中 |\n",
            "```\n\n",
            "```ui compare\n",
            "title: Runtime choice\n",
            "best: Local\n",
            "| Feature | Local | Cloud |\n",
            "| --- | --- | --- |\n",
            "| Offline | yes | no |\n",
            "```\n\n",
            "```ui chart\n",
            "kind: bar\n",
            "unit: ms\n",
            "| Stage | Cost |\n",
            "| --- | --- |\n",
            "| Parse | 12 |\n",
            "| Render | 24 |\n",
            "```\n\n",
            "```ui usage\n",
            "| Quota | Used | Limit | Note |\n",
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
    fn narrow_terminal_wraps_compare_and_streaming_card_settles_cleanly() {
        let md = "```ui compare\ntitle: Compact\nbest: A\n| Key | A | B |\n| --- | --- | --- |\n| Speed | fast | slow |\n```\n";
        let theme = test_theme(GlyphMode::Unicode, ColorMode::TrueColor);
        let strings = Strings::for_locale(Locale::En);

        let narrow = render_markdown(md, &theme, 24, strings);
        assert!(narrow.text().contains("Compact"));
        assert!(narrow.text().contains("fast"));

        let mut stream = StreamingMarkdown::new();
        stream.push(
            "```ui steps\ntitle: Build\n",
            &theme,
            60,
            strings,
            theme.prose(),
        );
        assert!(stream.rendered().text().contains("Build"));
        stream.push(
            "| Step | State |\n| --- | --- |\n| Compile | done |\n```\n\nDone.",
            &theme,
            60,
            strings,
            theme.prose(),
        );
        assert!(stream.rendered().text().contains("1 / 1"));
        assert!(stream.rendered().text().contains("Compile"));
    }
}
