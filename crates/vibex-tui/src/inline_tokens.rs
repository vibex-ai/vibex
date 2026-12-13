//! Inline placeholder and reference token styling and interaction for the TUI.
//!
//! Renders Agents, Bots, sessions, files, pasted images, collapsed pastes,
//! slash commands, skills, UI surface quotes, and delegated tasks with a
//! strictly 1-column semantic glyph and distinct theme color across the
//! composer, user message bubbles, and AI / Bot Markdown replies.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;
use vibex_core::BotAvatarColor;
use vibex_ui::GpuiThemeMode;
use vibex_ui::bot_avatar::{AvatarRenderPalette, AvatarRgba};
use vibex_ui::inline_token::{
    InlineScanOptions, InlineToken, InlineTokenKind, KnownInlineEntity, classify_markdown_link,
    parse_bot_avatar_color_tag, scan_inline_tokens,
};

use crate::glyphs::GlyphTier;
use crate::markdown::RenderedMarkdown;
use crate::text::display_width;
use crate::theme::TuiTheme;

/// Strictly 1-column semantic glyph for each inline token category.
///
/// Widths are fixed at one terminal cell in both Unicode (`Full`) and ASCII
/// (`Legacy`) modes so inline tokens never shift surrounding columns
/// unpredictably across terminal emulators.
pub const fn token_glyph(kind: InlineTokenKind, tier: GlyphTier) -> &'static str {
    match (kind, tier) {
        (InlineTokenKind::Image, GlyphTier::Full) => "▣",
        (InlineTokenKind::File, GlyphTier::Full) => "▤",
        (InlineTokenKind::Agent, GlyphTier::Full) => "◆",
        (InlineTokenKind::Bot, GlyphTier::Full) => "◉",
        (InlineTokenKind::Session, GlyphTier::Full) => "◈",
        (InlineTokenKind::Paste, GlyphTier::Full) => "❐",
        (InlineTokenKind::Command, GlyphTier::Full) => "⌘",
        (InlineTokenKind::Skill, GlyphTier::Full) => "✦",
        (InlineTokenKind::UiSurface, GlyphTier::Full) => "◫",
        (InlineTokenKind::Task, GlyphTier::Full) => "◎",
        (InlineTokenKind::Image, GlyphTier::Legacy) => "I",
        (InlineTokenKind::File, GlyphTier::Legacy) => "F",
        (InlineTokenKind::Agent, GlyphTier::Legacy) => "@",
        (InlineTokenKind::Bot, GlyphTier::Legacy) => "B",
        (InlineTokenKind::Session, GlyphTier::Legacy) => "#",
        (InlineTokenKind::Paste, GlyphTier::Legacy) => "P",
        (InlineTokenKind::Command, GlyphTier::Legacy) => "/",
        (InlineTokenKind::Skill, GlyphTier::Legacy) => "$",
        (InlineTokenKind::UiSurface, GlyphTier::Legacy) => "U",
        (InlineTokenKind::Task, GlyphTier::Legacy) => "T",
    }
}

/// Short semantic category label shown in token previews and pickers.
pub const fn token_kind_label(kind: InlineTokenKind) -> &'static str {
    match kind {
        InlineTokenKind::Image => "Image",
        InlineTokenKind::File => "File",
        InlineTokenKind::Agent => "Agent",
        InlineTokenKind::Bot => "Bot",
        InlineTokenKind::Session => "Session",
        InlineTokenKind::Paste => "Paste",
        InlineTokenKind::Command => "Command",
        InlineTokenKind::Skill => "Skill",
        InlineTokenKind::UiSurface => "UI",
        InlineTokenKind::Task => "Task",
    }
}

/// Distinct semantic foreground color for each inline token category, derived
/// from the active [`TuiTheme`]'s syntax palette so icons and labels follow the
/// user's chosen theme while degrading cleanly through truecolor / 256 / 16 /
/// `NO_COLOR`.
pub fn token_color(kind: InlineTokenKind, theme: &TuiTheme) -> Color {
    match kind {
        InlineTokenKind::Agent | InlineTokenKind::Bot => match theme.syntax.link_text {
            Some(color) if Some(color) != theme.syntax.string => color,
            link => theme
                .syntax
                .keyword
                .filter(|c| is_chromatic_tui_color(*c))
                .or_else(|| theme.syntax.function.filter(|c| is_chromatic_tui_color(*c)))
                .or(link)
                .unwrap_or(theme.roles.link),
        },
        InlineTokenKind::Session | InlineTokenKind::Skill => {
            theme.syntax.type_name.unwrap_or(theme.markdown.special)
        }
        InlineTokenKind::File => theme.syntax.attribute.unwrap_or(theme.markdown.code_path),
        InlineTokenKind::Image => theme.syntax.string.unwrap_or(theme.roles.success),
        InlineTokenKind::Paste => theme
            .syntax
            .constant
            .or(theme.syntax.number)
            .unwrap_or(theme.roles.warning),
        InlineTokenKind::Command => theme.roles.warning,
        InlineTokenKind::UiSurface | InlineTokenKind::Task => theme
            .syntax
            .function
            .or_else(|| theme.syntax.keyword.filter(|c| is_chromatic_tui_color(*c)))
            .unwrap_or(theme.roles.link),
    }
}

fn is_chromatic_tui_color(color: Color) -> bool {
    match color {
        Color::Rgb(r, g, b) => r.max(g).max(b).saturating_sub(r.min(g).min(b)) >= 18,
        Color::Reset | Color::Black | Color::White | Color::Gray | Color::DarkGray => false,
        _ => true,
    }
}

fn linearize_srgb(channel: f32) -> f32 {
    if channel <= 0.03928 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

fn rgb_relative_luminance(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * linearize_srgb(r) + 0.7152 * linearize_srgb(g) + 0.0722 * linearize_srgb(b)
}

fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    let delta = max - min;
    if delta < 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = delta / (1.0 - (2.0 * l - 1.0).abs()).max(1e-6);
    let mut h = if (max - r).abs() < 1e-6 {
        ((g - b) / delta) % 6.0
    } else if (max - g).abs() < 1e-6 {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    } / 6.0;
    if h < 0.0 {
        h += 1.0;
    }
    (h, s.clamp(0.0, 1.0), l.clamp(0.0, 1.0))
}

fn hue_to_rgb(p: f32, q: f32, mut t: f32) -> f32 {
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        p + (q - p) * 6.0 * t
    } else if t < 0.5 {
        q
    } else if t < 2.0 / 3.0 {
        p + (q - p) * (2.0 / 3.0 - t) * 6.0
    } else {
        p
    }
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    if s < 1e-6 {
        return (l, l, l);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    (
        hue_to_rgb(p, q, h + 1.0 / 3.0),
        hue_to_rgb(p, q, h),
        hue_to_rgb(p, q, h - 1.0 / 3.0),
    )
}

fn pack_rgb(r: f32, g: f32, b: f32) -> u32 {
    let ru = (r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let gu = (g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let bu = (b.clamp(0.0, 1.0) * 255.0).round() as u32;
    (ru << 16) | (gu << 8) | bu
}

fn adapt_bot_color_for_surface(body: AvatarRgba, dark: bool) -> u32 {
    let (r, g, b) = (
        f32::from(body.r) / 255.0,
        f32::from(body.g) / 255.0,
        f32::from(body.b) / 255.0,
    );
    let lum = rgb_relative_luminance(r, g, b);
    let (h, s, l) = rgb_to_hsl(r, g, b);

    if dark {
        const MIN_DARK_LUMINANCE: f32 = 0.22;
        if lum >= MIN_DARK_LUMINANCE {
            return pack_rgb(r, g, b);
        }
        if s < 0.08 {
            let (nr, ng, nb) = hsl_to_rgb(h, s, 0.80);
            return pack_rgb(nr, ng, nb);
        }
        let mut lo = l;
        let mut hi = 0.88_f32;
        for _ in 0..12 {
            let mid = (lo + hi) * 0.5;
            let (mr, mg, mb) = hsl_to_rgb(h, s, mid);
            if rgb_relative_luminance(mr, mg, mb) >= MIN_DARK_LUMINANCE {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        let (nr, ng, nb) = hsl_to_rgb(h, s, hi);
        pack_rgb(nr, ng, nb)
    } else {
        const MAX_LIGHT_LUMINANCE: f32 = 0.253;
        if lum <= MAX_LIGHT_LUMINANCE {
            return pack_rgb(r, g, b);
        }
        let mut lo = 0.0_f32;
        let mut hi = l;
        for _ in 0..12 {
            let mid = (lo + hi) * 0.5;
            let (mr, mg, mb) = hsl_to_rgb(h, s, mid);
            if rgb_relative_luminance(mr, mg, mb) <= MAX_LIGHT_LUMINANCE {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let (nr, ng, nb) = hsl_to_rgb(h, s, lo);
        pack_rgb(nr, ng, nb)
    }
}

/// Resolves the readable sRGB foreground color matching a Bot avatar's primary
/// body color for dark or light terminal themes.
pub fn bot_avatar_inline_rgb(color: BotAvatarColor, dark: bool) -> u32 {
    let body = AvatarRenderPalette::from_bot_color(color, dark).body_front;
    adapt_bot_color_for_surface(body, dark)
}

/// Foreground color for a specific [`InlineToken`], matching Bot references to
/// their avatar's primary body color (degraded through the terminal's color
/// capability) and falling back to [`token_color`] for other token kinds.
pub fn token_color_for(token: &InlineToken, theme: &TuiTheme) -> Color {
    if token.kind == InlineTokenKind::Bot
        && let Some(bot_color) = token
            .agent_identity
            .as_deref()
            .and_then(parse_bot_avatar_color_tag)
    {
        let dark = matches!(theme.mode, GpuiThemeMode::Dark);
        let rgb = bot_avatar_inline_rgb(bot_color, dark);
        return theme.capability.mode.color(rgb).unwrap_or(Color::Reset);
    }
    token_color(token.kind, theme)
}

/// Styled foreground + bold emphasis for an inline token category, inheriting
/// any background color from `base`.
pub fn token_style(kind: InlineTokenKind, theme: &TuiTheme, base: Style) -> Style {
    let mut style = Style::default()
        .fg(token_color(kind, theme))
        .add_modifier(Modifier::BOLD);
    if let Some(bg) = base.bg {
        style = style.bg(bg);
    }
    style
}

/// Styled foreground + bold emphasis for a concrete [`InlineToken`], using the
/// Bot avatar's primary color when available.
pub fn token_style_for(token: &InlineToken, theme: &TuiTheme, base: Style) -> Style {
    let mut style = Style::default()
        .fg(token_color_for(token, theme))
        .add_modifier(Modifier::BOLD);
    if let Some(bg) = base.bg {
        style = style.bg(bg);
    }
    style
}

/// Render an inline token as a colored 1-column glyph followed by its colored
/// label. Used in read-only transcript lines (user bubbles and AI replies).
pub fn token_spans(token: &InlineToken, theme: &TuiTheme, base: Style) -> Vec<Span<'static>> {
    let tier = GlyphTier::of(theme);
    let glyph = token_glyph(token.kind, tier);
    let style = token_style_for(token, theme, base);
    vec![Span::styled(format!("{glyph} {}", token.label), style)]
}

/// Scan the editable composer buffer for inline placeholders and references.
///
/// Returns `(start_byte, end_byte, InlineToken)` ranges in ascending order so
/// [`crate::view`] can color exact buffer ranges without inserting extra
/// characters that would shift caret column coordinates.
pub fn scan_composer_tokens(
    text: &str,
    known: &[KnownInlineEntity],
) -> Vec<(usize, usize, InlineToken)> {
    scan_inline_tokens(text, &[], known, InlineScanOptions::COMPOSER)
        .into_iter()
        .map(|span| (span.start, span.end, span.token))
        .collect()
}

/// Classify a composer chip slice (such as `[Image #1]` or `[Pasted: 40 lines]`)
/// into its [`InlineTokenKind`].
pub fn classify_composer_chip(slice: &str) -> InlineTokenKind {
    let trimmed = slice.trim();
    if trimmed.starts_with("[Image ") || trimmed.starts_with("[图片") {
        InlineTokenKind::Image
    } else if trimmed.starts_with("[Pasted") || trimmed.starts_with("[粘贴") {
        InlineTokenKind::Paste
    } else if trimmed.starts_with('@') {
        InlineTokenKind::File
    } else if trimmed.starts_with('/') {
        InlineTokenKind::Command
    } else if trimmed.starts_with('$') {
        InlineTokenKind::Skill
    } else {
        InlineTokenKind::Paste
    }
}

/// Return the inline token under or immediately touching `cursor` in `text`,
/// used to render the anchored token peek bar above the composer.
pub fn token_at_offset(
    text: &str,
    cursor: usize,
    known: &[KnownInlineEntity],
) -> Option<InlineToken> {
    scan_inline_tokens(text, &[], known, InlineScanOptions::COMPOSER)
        .into_iter()
        .find(|span| cursor >= span.start && cursor <= span.end)
        .map(|span| span.token)
}

/// Render a plain text run inside Markdown prose, upgrading detected inline
/// tokens into colored icon + text spans.
pub fn push_text_with_tokens(
    text: &str,
    style: Style,
    known: &[KnownInlineEntity],
    streaming: bool,
    theme: &TuiTheme,
    out: &mut Vec<Span<'static>>,
) {
    let spans = scan_inline_tokens(
        text,
        &[],
        known,
        InlineScanOptions::assistant_markdown(streaming),
    );
    if spans.is_empty() {
        out.push(Span::styled(text.to_string(), style));
        return;
    }
    let mut cursor = 0usize;
    for found in spans {
        if found.start > cursor {
            out.push(Span::styled(text[cursor..found.start].to_string(), style));
        }
        out.extend(token_spans(&found.token, theme, style));
        cursor = found.end;
    }
    if cursor < text.len() {
        out.push(Span::styled(text[cursor..].to_string(), style));
    }
}

/// Render a user message bubble body with colored 1-column icon + text tokens
/// on the `surface_raised` background, wrapped to `width` terminal columns.
pub fn render_user_message(
    body: &str,
    known: &[KnownInlineEntity],
    theme: &TuiTheme,
    width: usize,
) -> RenderedMarkdown {
    let base = theme.base().bg(theme.roles.surface_raised);
    let max_width = width.max(1);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut plain: Vec<String> = Vec::new();

    for raw_line in body.split('\n') {
        let raw_line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if raw_line.is_empty() {
            lines.push(Line::from(Span::styled(String::new(), base)));
            plain.push(String::new());
            continue;
        }
        let spans = scan_inline_tokens(raw_line, &[], known, InlineScanOptions::USER_MESSAGE);
        let mut logical: Vec<Span<'static>> = Vec::new();
        if spans.is_empty() {
            logical.push(Span::styled(raw_line.to_string(), base));
        } else {
            let mut cursor = 0usize;
            for found in spans {
                if found.start > cursor {
                    logical.push(Span::styled(
                        raw_line[cursor..found.start].to_string(),
                        base,
                    ));
                }
                logical.extend(token_spans(&found.token, theme, base));
                cursor = found.end;
            }
            if cursor < raw_line.len() {
                logical.push(Span::styled(raw_line[cursor..].to_string(), base));
            }
        }
        let wrapped = wrap_styled_spans(&logical, max_width, base);
        for (line, text) in wrapped {
            lines.push(line);
            plain.push(text);
        }
    }

    RenderedMarkdown { lines, plain }
}

/// Extract deduplicated interactive inline tokens from a transcript block body.
pub fn extract_block_tokens(
    body: &str,
    known: &[KnownInlineEntity],
    is_user: bool,
) -> Vec<InlineToken> {
    let mut out: Vec<InlineToken> = Vec::new();
    let mut push_unique = |token: InlineToken| {
        if !out.iter().any(|existing| {
            existing.kind == token.kind
                && existing.label == token.label
                && existing.target == token.target
        }) {
            out.push(token);
        }
    };

    let options = if is_user {
        InlineScanOptions::USER_MESSAGE
    } else {
        InlineScanOptions::assistant_markdown(false)
    };

    if !is_user {
        // Also collect structured Markdown links (`vibex://...`, local file/image links).
        let input = crate::markdown::MarkdownInput::new(body, "", 0);
        let doc = crate::markdown::parse_markdown(input);
        collect_markdown_link_tokens(&doc.blocks, known, &mut push_unique);
    }

    for span in scan_inline_tokens(body, &[], known, options) {
        push_unique(span.token);
    }

    out
}

fn collect_markdown_link_tokens(
    blocks: &[crate::markdown::BlockNode],
    known: &[KnownInlineEntity],
    push: &mut impl FnMut(InlineToken),
) {
    use crate::markdown::Block;
    for node in blocks {
        match &node.kind {
            Block::Paragraph(inlines)
            | Block::Heading {
                content: inlines, ..
            } => {
                collect_inline_link_tokens(inlines, known, push);
            }
            Block::Quote(children)
            | Block::Callout { children, .. }
            | Block::Details { children, .. }
            | Block::FootnoteDefinition { children, .. }
            | Block::SafeHtml(children) => collect_markdown_link_tokens(children, known, push),
            Block::List { items, .. } => {
                for item in items {
                    collect_markdown_link_tokens(&item.children, known, push);
                }
            }
            Block::Table { header, rows, .. } => {
                if let Some(header_row) = header {
                    for cell in &header_row.cells {
                        collect_inline_link_tokens(cell, known, push);
                    }
                }
                for row in rows {
                    for cell in &row.cells {
                        collect_inline_link_tokens(cell, known, push);
                    }
                }
            }
            _ => {}
        }
    }
}

fn collect_inline_link_tokens(
    inlines: &[crate::markdown::InlineNode],
    known: &[KnownInlineEntity],
    push: &mut impl FnMut(InlineToken),
) {
    use crate::markdown::Inline;
    for node in inlines {
        match &node.kind {
            Inline::Link {
                destination,
                children,
                ..
            } => {
                let label = inline_plain_text(children);
                if let Some(token) = classify_markdown_link(&destination.source, &label, known) {
                    push(token);
                }
            }
            Inline::Image(image) => {
                let source = image.destination.source.as_str();
                let label = if image.alt.trim().is_empty() {
                    source
                        .rsplit(['/', '\\'])
                        .next()
                        .unwrap_or(source)
                        .to_string()
                } else {
                    image.alt.clone()
                };
                push(InlineToken {
                    kind: InlineTokenKind::Image,
                    label: label.clone(),
                    raw: format!("![{label}]({source})"),
                    target: source.to_string(),
                    agent_identity: None,
                });
            }
            Inline::Emphasis(c)
            | Inline::Strong(c)
            | Inline::Deletion(c)
            | Inline::Underline(c)
            | Inline::Superscript(c)
            | Inline::Subscript(c)
            | Inline::Mark(c)
            | Inline::Keycap(c) => collect_inline_link_tokens(c, known, push),
            _ => {}
        }
    }
}

fn inline_plain_text(inlines: &[crate::markdown::InlineNode]) -> String {
    use crate::markdown::Inline;
    let mut out = String::new();
    for node in inlines {
        match &node.kind {
            Inline::Text(t) | Inline::Literal(t) | Inline::Code(t) => out.push_str(t),
            Inline::Emphasis(c)
            | Inline::Strong(c)
            | Inline::Deletion(c)
            | Inline::Underline(c)
            | Inline::Superscript(c)
            | Inline::Subscript(c)
            | Inline::Mark(c)
            | Inline::Keycap(c)
            | Inline::Link { children: c, .. } => out.push_str(&inline_plain_text(c)),
            Inline::Break => out.push(' '),
            _ => {}
        }
    }
    out
}

/// Grapheme-aware span wrapper preserving per-span styles across wrapped rows.
fn wrap_styled_spans(
    spans: &[Span<'static>],
    max_width: usize,
    empty_style: Style,
) -> Vec<(Line<'static>, String)> {
    let mut rows: Vec<(Line<'static>, String)> = Vec::new();
    let mut current_spans: Vec<Span<'static>> = Vec::new();
    let mut current_plain = String::new();
    let mut current_width = 0usize;

    let flush = |rows: &mut Vec<(Line<'static>, String)>,
                 current_spans: &mut Vec<Span<'static>>,
                 current_plain: &mut String,
                 current_width: &mut usize| {
        if current_spans.is_empty() {
            rows.push((
                Line::from(Span::styled(String::new(), empty_style)),
                String::new(),
            ));
        } else {
            rows.push((
                Line::from(std::mem::take(current_spans)),
                std::mem::take(current_plain),
            ));
        }
        *current_width = 0;
    };

    for span in spans {
        let style = span.style;
        let mut run = String::new();
        for grapheme in span.content.as_ref().graphemes(true) {
            let gw = display_width(grapheme);
            if current_width > 0 && current_width + gw > max_width {
                if !run.is_empty() {
                    current_spans.push(Span::styled(std::mem::take(&mut run), style));
                }
                flush(
                    &mut rows,
                    &mut current_spans,
                    &mut current_plain,
                    &mut current_width,
                );
            }
            run.push_str(grapheme);
            current_plain.push_str(grapheme);
            current_width += gw;
        }
        if !run.is_empty() {
            current_spans.push(Span::styled(run, style));
        }
    }

    if !current_spans.is_empty() || rows.is_empty() {
        flush(
            &mut rows,
            &mut current_spans,
            &mut current_plain,
            &mut current_width,
        );
    }

    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{ColorCapability, ColorMode, GlyphMode, TuiTheme};
    use vibex_ui::GpuiThemeMode;

    #[test]
    fn all_token_glyphs_are_strictly_one_column_wide() {
        let kinds = [
            InlineTokenKind::Image,
            InlineTokenKind::File,
            InlineTokenKind::Agent,
            InlineTokenKind::Bot,
            InlineTokenKind::Session,
            InlineTokenKind::Paste,
            InlineTokenKind::Command,
            InlineTokenKind::Skill,
            InlineTokenKind::UiSurface,
            InlineTokenKind::Task,
        ];
        for kind in kinds {
            for tier in [GlyphTier::Full, GlyphTier::Legacy] {
                let glyph = token_glyph(kind, tier);
                assert_eq!(
                    display_width(glyph),
                    1,
                    "glyph {glyph:?} for {kind:?} ({tier:?}) must be 1 column"
                );
            }
        }
    }

    #[test]
    fn renders_user_message_with_icon_and_colored_tokens() {
        let theme = TuiTheme::resolve(
            None,
            GpuiThemeMode::Dark,
            ColorCapability {
                mode: ColorMode::TrueColor,
                glyphs: GlyphMode::Unicode,
            },
        );
        let known = vec![
            KnownInlineEntity::bot("记忆管理员", "bot-1"),
            KnownInlineEntity::agent("Claude", "vibex://agent/claude", Some("claude".into())),
        ];
        let rendered = render_user_message(
            "请 @Claude 看看 [Image #1] 和 @src/app.rs，通知 记忆管理员",
            &known,
            &theme,
            80,
        );
        let text = rendered.text();
        assert!(text.contains("◆ Claude"), "rendered: {text}");
        assert!(text.contains("▣ Image #1"), "rendered: {text}");
        assert!(text.contains("▤ src/app.rs"), "rendered: {text}");
        assert!(text.contains("◉ 记忆管理员"), "rendered: {text}");
        let bot_color = token_color(InlineTokenKind::Bot, &theme);
        let has_colored_bold = rendered.lines.iter().flat_map(|l| l.spans.iter()).any(|s| {
            s.style.fg == Some(bot_color) && s.style.add_modifier.contains(Modifier::BOLD)
        });
        assert!(has_colored_bold);
    }

    #[test]
    fn token_colors_adapt_to_selected_theme() {
        let cap = ColorCapability {
            mode: ColorMode::TrueColor,
            glyphs: GlyphMode::Unicode,
        };
        let vibex = TuiTheme::resolve(Some("vibex-dark"), GpuiThemeMode::Dark, cap);
        let rose = TuiTheme::resolve(Some("rose-pine"), GpuiThemeMode::Dark, cap);
        let gruvbox = TuiTheme::resolve(Some("gruvbox-dark"), GpuiThemeMode::Dark, cap);

        assert_ne!(
            token_color(InlineTokenKind::Bot, &vibex),
            token_color(InlineTokenKind::Bot, &rose)
        );
        assert_ne!(
            token_color(InlineTokenKind::Bot, &rose),
            token_color(InlineTokenKind::Bot, &gruvbox)
        );
        assert_ne!(
            token_color(InlineTokenKind::Image, &vibex),
            token_color(InlineTokenKind::Image, &gruvbox)
        );
        assert_ne!(
            token_color(InlineTokenKind::Bot, &rose),
            token_color(InlineTokenKind::Image, &rose)
        );
    }

    #[test]
    fn composer_scan_preserves_exact_byte_spans() {
        let known = vec![KnownInlineEntity::bot("记忆管理员", "bot-1")];
        let draft = "发给 @记忆管理员 看 [Image #1] 和 @crates/vibex-tui/src/view.rs";
        let spans = scan_composer_tokens(draft, &known);
        assert_eq!(spans.len(), 3);
        assert_eq!(&draft[spans[0].0..spans[0].1], "@记忆管理员");
        assert_eq!(spans[0].2.kind, InlineTokenKind::Bot);
        assert_eq!(&draft[spans[1].0..spans[1].1], "[Image #1]");
        assert_eq!(spans[1].2.kind, InlineTokenKind::Image);
        assert_eq!(
            &draft[spans[2].0..spans[2].1],
            "@crates/vibex-tui/src/view.rs"
        );
        assert_eq!(spans[2].2.kind, InlineTokenKind::File);
    }

    #[test]
    fn extracts_tokens_from_assistant_markdown_links_and_bare_bot() {
        let known = vec![KnownInlineEntity::bot("记忆管理员", "bot-1")];
        let md = "Master，记忆管理 bot 建好了，叫 记忆管理员。详情看 [app.rs](apps/desktop/src/app.rs)。";
        let tokens = extract_block_tokens(md, &known, false);
        assert!(
            tokens
                .iter()
                .any(|t| t.kind == InlineTokenKind::Bot && t.label == "记忆管理员")
        );
        assert!(
            tokens
                .iter()
                .any(|t| t.kind == InlineTokenKind::File && t.target == "apps/desktop/src/app.rs")
        );
    }

    #[test]
    fn bot_tokens_match_avatar_body_color_and_stay_legible() {
        let dark = TuiTheme::resolve(
            None,
            GpuiThemeMode::Dark,
            ColorCapability {
                mode: ColorMode::TrueColor,
                glyphs: GlyphMode::Unicode,
            },
        );
        let light = TuiTheme::resolve(
            None,
            GpuiThemeMode::Light,
            ColorCapability {
                mode: ColorMode::TrueColor,
                glyphs: GlyphMode::Unicode,
            },
        );
        for color in BotAvatarColor::ALL {
            let dark_rgb = bot_avatar_inline_rgb(color, true);
            let light_rgb = bot_avatar_inline_rgb(color, false);
            let lum = |rgb: u32| {
                rgb_relative_luminance(
                    ((rgb >> 16) & 0xff) as f32 / 255.0,
                    ((rgb >> 8) & 0xff) as f32 / 255.0,
                    (rgb & 0xff) as f32 / 255.0,
                )
            };
            assert!(
                lum(dark_rgb) >= 0.215,
                "dark color for {color:?} should stay legible: #{dark_rgb:06x}"
            );
            assert!(
                lum(light_rgb) <= 0.26,
                "light color for {color:?} should stay legible: #{light_rgb:06x}"
            );
        }

        let known = vec![
            KnownInlineEntity::bot_with_color("小猫", "bot-cat", BotAvatarColor::Monochrome),
            KnownInlineEntity::bot_with_color("大白", "bot-amber", BotAvatarColor::Amber),
        ];
        let rendered_dark = render_user_message("找 小猫 和 大白 看看", &known, &dark, 80);
        let cat_dark = dark
            .capability
            .mode
            .color(bot_avatar_inline_rgb(BotAvatarColor::Monochrome, true))
            .unwrap();
        let amber_dark = dark
            .capability
            .mode
            .color(bot_avatar_inline_rgb(BotAvatarColor::Amber, true))
            .unwrap();
        assert_ne!(cat_dark, amber_dark);
        let spans_dark: Vec<_> = rendered_dark
            .lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .collect();
        assert!(
            spans_dark
                .iter()
                .any(|s| s.content.contains("小猫") && s.style.fg == Some(cat_dark))
        );
        assert!(
            spans_dark
                .iter()
                .any(|s| s.content.contains("大白") && s.style.fg == Some(amber_dark))
        );

        let rendered_light = render_user_message("找 小猫 和 大白 看看", &known, &light, 80);
        let cat_light = light
            .capability
            .mode
            .color(bot_avatar_inline_rgb(BotAvatarColor::Monochrome, false))
            .unwrap();
        assert_ne!(cat_light, cat_dark);
        assert!(
            rendered_light
                .lines
                .iter()
                .flat_map(|l| l.spans.iter())
                .any(|s| s.content.contains("小猫") && s.style.fg == Some(cat_light))
        );
    }

    #[test]
    fn bot_avatar_color_degrades_across_terminal_color_modes() {
        let known = vec![KnownInlineEntity::bot_with_color(
            "大白",
            "bot-amber",
            BotAvatarColor::Amber,
        )];
        let token = scan_composer_tokens("@大白", &known)[0].2.clone();
        for (mode, check) in [
            (ColorMode::TrueColor, "rgb"),
            (ColorMode::Ansi256, "indexed"),
            (ColorMode::Ansi16, "ansi16"),
            (ColorMode::None, "reset"),
        ] {
            let theme = TuiTheme::resolve(
                None,
                GpuiThemeMode::Dark,
                ColorCapability {
                    mode,
                    glyphs: GlyphMode::Unicode,
                },
            );
            let fg = token_color_for(&token, &theme);
            match check {
                "rgb" => assert!(matches!(fg, Color::Rgb(_, _, _))),
                "indexed" => assert!(matches!(fg, Color::Indexed(_))),
                "ansi16" => assert!(!matches!(
                    fg,
                    Color::Rgb(_, _, _) | Color::Indexed(_) | Color::Reset
                )),
                "reset" => assert_eq!(fg, Color::Reset),
                _ => unreachable!(),
            }
        }
    }
}
