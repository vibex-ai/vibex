//! Shared inline placeholder and reference token rendering for the native
//! mobile client (`nsh`).
//!
//! Renders Agents, Bots, sessions, files, images, pasted blocks, slash
//! commands, skills, UI surface quotes, and delegated tasks as inline colored
//! icon + medium-weight text elements across the composer chip strip, user
//! message bubbles, and AI / Bot Markdown replies.

use std::{collections::BTreeMap, ops::Range, rc::Rc};

use nsh_base::{
    button,
    text_view::{Block, CustomNode, Document, Inline, ListItem, Table, TableCell},
};
use nsh_core::{element::ImageSrc, prelude::*};

use crate::theme;

pub const INLINE_TOKEN_CUSTOM_NODE: &str = "vibex-inline-token";

/// Category of an inline placeholder or reference token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InlineTokenKind {
    Image,
    File,
    Agent,
    Bot,
    Session,
    Paste,
    Command,
    Skill,
    UiSurface,
    Task,
}

impl InlineTokenKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::File => "file",
            Self::Agent => "agent",
            Self::Bot => "bot",
            Self::Session => "session",
            Self::Paste => "paste",
            Self::Command => "command",
            Self::Skill => "skill",
            Self::UiSurface => "ui-surface",
            Self::Task => "task",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "image" => Some(Self::Image),
            "file" => Some(Self::File),
            "agent" => Some(Self::Agent),
            "bot" => Some(Self::Bot),
            "session" => Some(Self::Session),
            "paste" => Some(Self::Paste),
            "command" => Some(Self::Command),
            "skill" => Some(Self::Skill),
            "ui-surface" => Some(Self::UiSurface),
            "task" => Some(Self::Task),
            _ => None,
        }
    }
}

/// A parsed inline placeholder/reference token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineToken {
    pub kind: InlineTokenKind,
    pub label: String,
    pub raw: String,
    pub target: String,
    pub agent_identity: Option<String>,
}

/// Byte span of a detected inline token in a text string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineTokenSpan {
    pub range: Range<usize>,
    pub token: InlineToken,
}

/// A known Agent, Bot, or Session that can be recognized in message text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownInlineEntity {
    pub kind: InlineTokenKind,
    pub name: String,
    pub target: String,
    pub agent_identity: Option<String>,
    pub avatar_svg: Option<String>,
}

/// Callback invoked when the user taps an inline token.
pub type InlineTokenAction = Rc<dyn Fn(InlineToken)>;

/// Distinct semantic foreground color for each token category.
pub fn token_color(kind: InlineTokenKind) -> Hsla {
    match kind {
        InlineTokenKind::Agent | InlineTokenKind::Bot => theme::accent_blue(),
        InlineTokenKind::Session | InlineTokenKind::Skill => theme::accent_purple(),
        InlineTokenKind::File => theme::accent_cyan(),
        InlineTokenKind::Image => theme::accent_green(),
        InlineTokenKind::Paste | InlineTokenKind::Command => theme::accent_yellow(),
        InlineTokenKind::UiSurface | InlineTokenKind::Task => theme::accent_blue(),
    }
}

/// Icon asset for an inline token, resolving Agent brand marks when known.
pub fn token_icon_src(kind: InlineTokenKind, agent_identity: Option<&str>) -> ImageSrc {
    match kind {
        InlineTokenKind::Agent => {
            if let Some(identity) = agent_identity.filter(|s| !s.trim().is_empty())
                && let Some(bytes) = vibex_brands::agent_mark(identity)
                    .and_then(|mark| vibex_brands::mark_bytes(mark.path))
                && let Ok(markup) = std::str::from_utf8(bytes)
            {
                return ImageSrc::svg_markup(markup);
            }
            icon!("bot")
        }
        InlineTokenKind::Bot => icon!("bot"),
        InlineTokenKind::Session => icon!("message-square"),
        InlineTokenKind::File => icon!("file-text"),
        InlineTokenKind::Image => icon!("image"),
        InlineTokenKind::Paste => icon!("copy"),
        InlineTokenKind::Command => icon!("square-terminal"),
        InlineTokenKind::Skill => icon!("sparkles"),
        InlineTokenKind::UiSurface => icon!("layers"),
        InlineTokenKind::Task => icon!("list-checks"),
    }
}

fn bot_id_from_target(target: &str) -> Option<&str> {
    let trimmed = target.trim();
    if let Some(rest) = trimmed.strip_prefix("vibex://bot/") {
        let id = rest.split(['?', '#']).next().unwrap_or(rest).trim();
        return (!id.is_empty()).then_some(id);
    }
    if let Some(rest) = trimmed.strip_prefix("reference:bot:") {
        let id = rest.trim();
        return (!id.is_empty()).then_some(id);
    }
    (!trimmed.is_empty()).then_some(trimmed)
}

/// Resolves a Bot token's rendered avatar SVG markup from `known` entities.
pub fn resolve_bot_avatar_svg<'a>(
    token: &InlineToken,
    known: &'a [KnownInlineEntity],
) -> Option<&'a str> {
    if token.kind != InlineTokenKind::Bot {
        return None;
    }
    let token_bot_id = bot_id_from_target(&token.target);
    if let Some(bot_id) = token_bot_id
        && let Some(svg) = known
            .iter()
            .find(|entity| {
                entity.kind == InlineTokenKind::Bot
                    && bot_id_from_target(&entity.target) == Some(bot_id)
            })
            .and_then(|entity| entity.avatar_svg.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return Some(svg);
    }
    let clean_label = token.label.trim().trim_start_matches('@').trim();
    if clean_label.is_empty() {
        return None;
    }
    known
        .iter()
        .find(|entity| entity.kind == InlineTokenKind::Bot && entity.name.trim() == clean_label)
        .and_then(|entity| entity.avatar_svg.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Classify a mobile composer/message attachment into its semantic kind.
pub fn classify_attachment_item(mime_type: &str, label: &str, uri: &str) -> InlineTokenKind {
    let mime = mime_type.trim().to_ascii_lowercase();
    if mime.starts_with("image/") || uri.trim().to_ascii_lowercase().starts_with("data:image/") {
        return InlineTokenKind::Image;
    }
    if uri.trim().to_ascii_lowercase().starts_with("vibex://ui/")
        || mime.contains("vibex-ui-surface")
    {
        return InlineTokenKind::UiSurface;
    }
    if path_has_image_extension(label) || path_has_image_extension(uri) {
        return InlineTokenKind::Image;
    }
    InlineTokenKind::File
}

pub fn path_has_image_extension(path: &str) -> bool {
    let clean = path.split(['?', '#']).next().unwrap_or(path);
    let Some((_, ext)) = clean.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "avif" | "heic" | "heif" | "svg"
    )
}

/// Build an inline `CustomNode` carrying a serialized [`InlineToken`].
pub fn custom_node_for_token(token: &InlineToken) -> CustomNode {
    let mut attributes = BTreeMap::new();
    attributes.insert("kind".to_string(), token.kind.as_str().to_string());
    attributes.insert("label".to_string(), token.label.clone());
    attributes.insert("raw".to_string(), token.raw.clone());
    attributes.insert("target".to_string(), token.target.clone());
    if let Some(identity) = &token.agent_identity {
        attributes.insert("agent".to_string(), identity.clone());
    }
    let mut node = CustomNode::new(INLINE_TOKEN_CUSTOM_NODE);
    node.text = token.label.clone();
    node.attributes = attributes;
    node
}

/// Decode an [`InlineToken`] from a `CustomNode`.
pub fn token_from_custom_node(node: &CustomNode) -> Option<InlineToken> {
    if node.name != INLINE_TOKEN_CUSTOM_NODE {
        return None;
    }
    let kind = InlineTokenKind::from_str(node.attributes.get("kind")?.as_str())?;
    let label = node
        .attributes
        .get("label")
        .cloned()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| node.text.clone());
    let raw = node
        .attributes
        .get("raw")
        .cloned()
        .unwrap_or_else(|| label.clone());
    let target = node.attributes.get("target").cloned().unwrap_or_default();
    let agent_identity = node.attributes.get("agent").cloned();
    Some(InlineToken {
        kind,
        label,
        raw,
        target,
        agent_identity,
    })
}

/// Render a `CustomNode` inline token as a tappable colored icon + text run.
pub fn render_custom_inline_token(
    node: &CustomNode,
    known: &[KnownInlineEntity],
    on_activate: Option<InlineTokenAction>,
) -> AnyElement {
    let Some(token) = token_from_custom_node(node) else {
        return text(node.text.clone()).into_element();
    };
    let kind = token.kind;
    let label = token.label.clone();
    let bot_avatar_svg = resolve_bot_avatar_svg(&token, known);
    let icon_src = token_icon_src(kind, token.agent_identity.as_deref());
    let activate_token = token.clone();

    let leading_icon = if let Some(svg_markup) = bot_avatar_svg {
        image(ImageSrc::svg_markup(svg_markup))
            .size(px(16.0))
            .flex_shrink_0()
            .into_element()
    } else {
        svg(icon_src)
            .size(px(14.0))
            .flex_shrink_0()
            .text_color(move || token_color(kind))
            .into_element()
    };

    let pill = button()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .px(px(3.0))
        .rounded(px(4.0))
        .accessibility_label(label.clone())
        .active(move |style| style.bg(token_color(kind).opacity(0.16)))
        .child(leading_icon)
        .child(
            text(label)
                .text_size(px(theme::font_body()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || token_color(kind)),
        );

    if let Some(on_activate) = on_activate {
        pill.on_press(move || on_activate(activate_token.clone()))
            .into_element()
    } else {
        pill.into_element()
    }
}

/// Transform a parsed Markdown [`Document`] so `vibex://` links, local
/// file/image links, and inline placeholder/reference tokens become interactive
/// [`Inline::Custom`] nodes.
pub fn transform_document_inline_tokens(
    mut document: Document,
    known: &[KnownInlineEntity],
    streaming: bool,
) -> Document {
    document.blocks = document
        .blocks
        .into_iter()
        .map(|block| transform_block(block, known, streaming))
        .collect();
    document.footnotes = document
        .footnotes
        .into_iter()
        .map(|mut footnote| {
            footnote.children = footnote
                .children
                .into_iter()
                .map(|block| transform_block(block, known, streaming))
                .collect();
            footnote
        })
        .collect();
    document
}

/// Build a [`Document`] for a user message bubble so inline placeholders,
/// mentions, file references, slash commands, and skills render with colored
/// icons and tap interaction.
pub fn build_user_message_document(body: &str, known: &[KnownInlineEntity]) -> Document {
    let mut blocks = Vec::new();
    for line in body.split('\n') {
        let mut content = Vec::new();
        split_text_into_inlines(line, known, true, false, &mut content);
        if content.is_empty() {
            content.push(Inline::Text {
                text: String::new(),
            });
        }
        blocks.push(Block::Paragraph {
            content,
            align: Default::default(),
        });
    }
    Document::new(blocks)
}

fn transform_block(block: Block, known: &[KnownInlineEntity], streaming: bool) -> Block {
    match block {
        Block::Paragraph { content, align } => Block::Paragraph {
            content: transform_inlines(content, known, streaming),
            align,
        },
        Block::Heading {
            level,
            content,
            anchor,
            align,
        } => Block::Heading {
            level,
            content: transform_inlines(content, known, streaming),
            anchor,
            align,
        },
        Block::Blockquote { children, alert } => Block::Blockquote {
            children: children
                .into_iter()
                .map(|child| transform_block(child, known, streaming))
                .collect(),
            alert,
        },
        Block::List {
            ordered,
            start,
            loose,
            items,
        } => Block::List {
            ordered,
            start,
            loose,
            items: items
                .into_iter()
                .map(|item| {
                    let mut out = ListItem::new(
                        item.children
                            .into_iter()
                            .map(|child| transform_block(child, known, streaming))
                            .collect(),
                    );
                    out.checked = item.checked;
                    out
                })
                .collect(),
        },
        Block::Table(table) => Block::Table(transform_table(table, known, streaming)),
        Block::Details {
            open,
            summary,
            children,
        } => Block::Details {
            open,
            summary: transform_inlines(summary, known, streaming),
            children: children
                .into_iter()
                .map(|child| transform_block(child, known, streaming))
                .collect(),
        },
        other => other,
    }
}

fn transform_table(table: Table, known: &[KnownInlineEntity], streaming: bool) -> Table {
    let mut out = Table::default();
    out.align = table.align;
    out.head = table
        .head
        .into_iter()
        .map(|cell| {
            let mut c = TableCell::new(transform_inlines(cell.content, known, streaming));
            c.colspan = cell.colspan;
            c
        })
        .collect();
    out.rows = table
        .rows
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|cell| {
                    let mut c = TableCell::new(transform_inlines(cell.content, known, streaming));
                    c.colspan = cell.colspan;
                    c
                })
                .collect()
        })
        .collect();
    out
}

fn transform_inlines(
    inlines: Vec<Inline>,
    known: &[KnownInlineEntity],
    streaming: bool,
) -> Vec<Inline> {
    let mut out = Vec::with_capacity(inlines.len());
    for inline in inlines {
        match inline {
            Inline::Text { text } => {
                split_text_into_inlines(&text, known, false, streaming, &mut out);
            }
            Inline::Link {
                url,
                title,
                content,
            } => {
                let label = inlines_plain_text(&content);
                if let Some(token) = classify_link(&url, &label, known) {
                    out.push(Inline::Custom(custom_node_for_token(&token)));
                } else {
                    out.push(Inline::Link {
                        url,
                        title,
                        content,
                    });
                }
            }
            Inline::Strong { content } => out.push(Inline::Strong {
                content: transform_inlines(content, known, streaming),
            }),
            Inline::Emphasis { content } => out.push(Inline::Emphasis {
                content: transform_inlines(content, known, streaming),
            }),
            Inline::Strikethrough { content } => out.push(Inline::Strikethrough {
                content: transform_inlines(content, known, streaming),
            }),
            Inline::Underline { content } => out.push(Inline::Underline {
                content: transform_inlines(content, known, streaming),
            }),
            Inline::Highlight { content, color } => out.push(Inline::Highlight {
                content: transform_inlines(content, known, streaming),
                color,
            }),
            other => out.push(other),
        }
    }
    out
}

fn split_text_into_inlines(
    text: &str,
    known: &[KnownInlineEntity],
    allow_slash_commands: bool,
    streaming: bool,
    out: &mut Vec<Inline>,
) {
    let spans = scan_inline_tokens(text, known, allow_slash_commands, streaming);
    if spans.is_empty() {
        out.push(Inline::Text {
            text: text.to_string(),
        });
        return;
    }
    let mut cursor = 0usize;
    for span in spans {
        if span.range.start > cursor {
            out.push(Inline::Text {
                text: text[cursor..span.range.start].to_string(),
            });
        }
        out.push(Inline::Custom(custom_node_for_token(&span.token)));
        cursor = span.range.end;
    }
    if cursor < text.len() {
        out.push(Inline::Text {
            text: text[cursor..].to_string(),
        });
    }
}

fn inlines_plain_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for inline in inlines {
        match inline {
            Inline::Text { text } => out.push_str(text),
            Inline::Code { code } => out.push_str(code),
            Inline::Strong { content }
            | Inline::Emphasis { content }
            | Inline::Strikethrough { content }
            | Inline::Underline { content }
            | Inline::Highlight { content, .. }
            | Inline::Link { content, .. } => out.push_str(&inlines_plain_text(content)),
            Inline::Custom(node) => out.push_str(&node.text),
            _ => {}
        }
    }
    out
}

fn classify_link(url: &str, label: &str, known: &[KnownInlineEntity]) -> Option<InlineToken> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("tel:")
    {
        return None;
    }
    if lower.starts_with("vibex://") {
        return classify_vibex_uri(trimmed, Some(label), known);
    }
    if lower.starts_with("file://") || looks_like_local_file_path(trimmed) {
        let kind = if path_has_image_extension(trimmed) {
            InlineTokenKind::Image
        } else {
            InlineTokenKind::File
        };
        let display = if label.trim().is_empty() {
            file_basename(trimmed).to_string()
        } else {
            label.trim().to_string()
        };
        return Some(InlineToken {
            kind,
            label: display,
            raw: trimmed.to_string(),
            target: trimmed.to_string(),
            agent_identity: None,
        });
    }
    None
}

fn classify_vibex_uri(
    uri: &str,
    explicit_label: Option<&str>,
    known: &[KnownInlineEntity],
) -> Option<InlineToken> {
    let trimmed = uri.trim();
    let rest = trimmed.strip_prefix("vibex://")?;
    let (kind_seg, id_seg) = rest.split_once('/')?;
    let id = id_seg.split(['?', '#']).next().unwrap_or(id_seg).trim();
    if id.is_empty() {
        return None;
    }
    let kind = match kind_seg {
        "bot" => InlineTokenKind::Bot,
        "agent" | "runtime-option" => InlineTokenKind::Agent,
        "session" => InlineTokenKind::Session,
        "ui" | "ui-surface" => InlineTokenKind::UiSurface,
        "task" | "group" | "execution" => InlineTokenKind::Task,
        "resource" => InlineTokenKind::Image,
        _ => return None,
    };
    let matched = known
        .iter()
        .find(|entity| entity.kind == kind && entity.target == trimmed);
    let label = explicit_label
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| matched.map(|e| e.name.clone()))
        .unwrap_or_else(|| id.to_string());
    Some(InlineToken {
        kind,
        label,
        raw: trimmed.to_string(),
        target: trimmed.to_string(),
        agent_identity: matched
            .and_then(|e| e.agent_identity.clone())
            .or_else(|| (kind == InlineTokenKind::Agent).then(|| id.to_string())),
    })
}

/// Scan `text` for inline placeholder and reference tokens.
pub fn scan_inline_tokens(
    text: &str,
    known: &[KnownInlineEntity],
    allow_slash_commands: bool,
    streaming: bool,
) -> Vec<InlineTokenSpan> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut spans = Vec::new();
    let mut offset = 0usize;
    let bytes = text.as_bytes();

    while offset < bytes.len() {
        let rest = &text[offset..];
        let ch = rest.chars().next().unwrap();

        if ch == '['
            && let Some((end, token)) = match_bracket_placeholder(text, offset)
            && !(streaming && end == text.len())
        {
            spans.push(InlineTokenSpan {
                range: offset..end,
                token,
            });
            offset = end;
            continue;
        }

        if rest.starts_with("vibex://") && is_token_start_boundary(text, offset) {
            let end = scan_uri_end(text, offset);
            if !(streaming && end == text.len())
                && let Some(token) = classify_vibex_uri(&text[offset..end], None, known)
            {
                spans.push(InlineTokenSpan {
                    range: offset..end,
                    token,
                });
                offset = end;
                continue;
            }
        }

        if ch == '@'
            && is_token_start_boundary(text, offset)
            && let Some((end, token)) = match_at_reference(text, offset, known)
            && !(streaming && end == text.len())
        {
            spans.push(InlineTokenSpan {
                range: offset..end,
                token,
            });
            offset = end;
            continue;
        }

        if ch == '/'
            && allow_slash_commands
            && is_slash_command_boundary(text, offset)
            && let Some((end, token)) = match_slash_command(text, offset)
            && !(streaming && end == text.len())
        {
            spans.push(InlineTokenSpan {
                range: offset..end,
                token,
            });
            offset = end;
            continue;
        }

        if ch == '$'
            && is_token_start_boundary(text, offset)
            && let Some((end, token)) = match_skill_token(text, offset)
            && !(streaming && end == text.len())
        {
            spans.push(InlineTokenSpan {
                range: offset..end,
                token,
            });
            offset = end;
            continue;
        }

        if !known.is_empty()
            && let Some((end, token)) = match_bare_known_bot(text, offset, known)
            && !(streaming && end == text.len())
        {
            spans.push(InlineTokenSpan {
                range: offset..end,
                token,
            });
            offset = end;
            continue;
        }

        offset += ch.len_utf8();
    }

    spans
}

fn match_bare_known_bot(
    text: &str,
    start: usize,
    known: &[KnownInlineEntity],
) -> Option<(usize, InlineToken)> {
    let prev = text[..start].chars().next_back();
    if prev.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '@') {
        return None;
    }
    let rest = &text[start..];
    let mut best: Option<(usize, &KnownInlineEntity)> = None;
    for entity in known {
        if entity.kind != InlineTokenKind::Bot {
            continue;
        }
        let name = entity.name.trim();
        if name.chars().count() < 2 {
            continue;
        }
        if !rest.starts_with(name) {
            continue;
        }
        let end = start + name.len();
        let next = text[end..].chars().next();
        if next.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        if best.is_none_or(|(best_end, _)| end > best_end) {
            best = Some((end, entity));
        }
    }
    let (end, entity) = best?;
    let raw = text[start..end].to_string();
    Some((
        end,
        InlineToken {
            kind: InlineTokenKind::Bot,
            label: entity.name.trim().to_string(),
            raw,
            target: entity.target.clone(),
            agent_identity: entity.agent_identity.clone(),
        },
    ))
}

fn match_bracket_placeholder(text: &str, start: usize) -> Option<(usize, InlineToken)> {
    let rest = &text[start..];
    let close_rel = rest.find(']')?;
    let inner = &rest[1..close_rel];
    if inner.is_empty() || inner.contains('\n') || inner.contains('[') {
        return None;
    }
    let end = start + close_rel + 1;
    let raw = &text[start..end];
    if let Some(num) = inner
        .strip_prefix("Image #")
        .or_else(|| inner.strip_prefix("图片 #"))
        && !num.is_empty()
        && num.chars().all(|c| c.is_ascii_digit())
    {
        return Some((
            end,
            InlineToken {
                kind: InlineTokenKind::Image,
                label: inner.to_string(),
                raw: raw.to_string(),
                target: raw.to_string(),
                agent_identity: None,
            },
        ));
    }
    if inner.starts_with("Pasted:")
        || inner.starts_with("Pasted text")
        || inner.starts_with("粘贴内容")
    {
        return Some((
            end,
            InlineToken {
                kind: InlineTokenKind::Paste,
                label: inner.to_string(),
                raw: raw.to_string(),
                target: raw.to_string(),
                agent_identity: None,
            },
        ));
    }
    None
}

fn match_at_reference(
    text: &str,
    start: usize,
    known: &[KnownInlineEntity],
) -> Option<(usize, InlineToken)> {
    let after_at = &text[start + 1..];
    if after_at.is_empty() {
        return None;
    }
    let mut best_known: Option<(usize, &KnownInlineEntity)> = None;
    for entity in known {
        if !matches!(entity.kind, InlineTokenKind::Agent | InlineTokenKind::Bot) {
            continue;
        }
        let name = entity.name.trim();
        if name.is_empty() {
            continue;
        }
        if after_at.starts_with(name) {
            let end = start + 1 + name.len();
            if is_token_end_boundary(text, end)
                && best_known.is_none_or(|(best_end, _)| end > best_end)
            {
                best_known = Some((end, entity));
            }
        }
    }
    if let Some((end, entity)) = best_known {
        return Some((
            end,
            InlineToken {
                kind: entity.kind,
                label: entity.name.clone(),
                raw: text[start..end].to_string(),
                target: entity.target.clone(),
                agent_identity: entity.agent_identity.clone(),
            },
        ));
    }

    let end = scan_path_end(text, start + 1);
    let candidate = &text[start + 1..end];
    if candidate.len() >= 2 && looks_like_local_file_path(candidate) {
        let kind = if path_has_image_extension(candidate) {
            InlineTokenKind::Image
        } else {
            InlineTokenKind::File
        };
        return Some((
            end,
            InlineToken {
                kind,
                label: file_basename(candidate).to_string(),
                raw: text[start..end].to_string(),
                target: candidate.to_string(),
                agent_identity: None,
            },
        ));
    }
    None
}

fn match_slash_command(text: &str, start: usize) -> Option<(usize, InlineToken)> {
    let after = &text[start + 1..];
    let mut len = 0usize;
    for ch in after.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | ':') {
            len += ch.len_utf8();
        } else {
            break;
        }
    }
    if len == 0 {
        return None;
    }
    let end = start + 1 + len;
    if !is_token_end_boundary(text, end) {
        return None;
    }
    let raw = &text[start..end];
    Some((
        end,
        InlineToken {
            kind: InlineTokenKind::Command,
            label: raw.to_string(),
            raw: raw.to_string(),
            target: raw.to_string(),
            agent_identity: None,
        },
    ))
}

fn match_skill_token(text: &str, start: usize) -> Option<(usize, InlineToken)> {
    let after = &text[start + 1..];
    let first = after.chars().next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    let mut len = 0usize;
    for ch in after.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | ':' | '.') {
            len += ch.len_utf8();
        } else {
            break;
        }
    }
    let name = &after[..len];
    if name.len() < 2
        || name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    {
        return None;
    }
    let end = start + 1 + len;
    if !is_token_end_boundary(text, end) {
        return None;
    }
    let raw = &text[start..end];
    Some((
        end,
        InlineToken {
            kind: InlineTokenKind::Skill,
            label: raw.to_string(),
            raw: raw.to_string(),
            target: raw.to_string(),
            agent_identity: None,
        },
    ))
}

fn is_token_start_boundary(text: &str, offset: usize) -> bool {
    if offset == 0 {
        return true;
    }
    let Some(prev) = text[..offset].chars().next_back() else {
        return true;
    };
    !prev.is_ascii_alphanumeric() && prev != '_'
}

fn is_slash_command_boundary(text: &str, offset: usize) -> bool {
    let prefix = text[..offset].trim_start();
    prefix.is_empty() || text[..offset].ends_with('\n')
}

fn is_token_end_boundary(text: &str, end: usize) -> bool {
    if end >= text.len() {
        return true;
    }
    let Some(next) = text[end..].chars().next() else {
        return true;
    };
    !next.is_ascii_alphanumeric() && next != '_'
}

fn scan_uri_end(text: &str, start: usize) -> usize {
    let mut end = start;
    for ch in text[start..].chars() {
        if ch.is_whitespace() || matches!(ch, ')' | ']' | '>' | '"' | '\'' | ',' | ';') {
            break;
        }
        end += ch.len_utf8();
    }
    while end > start {
        let last = text[start..end].chars().next_back().unwrap();
        if matches!(last, '.' | '!' | '?' | ':') {
            end -= last.len_utf8();
        } else {
            break;
        }
    }
    end
}

fn scan_path_end(text: &str, start: usize) -> usize {
    let mut end = start;
    for ch in text[start..].chars() {
        if ch.is_whitespace()
            || matches!(
                ch,
                ')' | ']' | '>' | '"' | '\'' | ',' | ';' | '。' | '，' | '、' | '；' | '：'
            )
        {
            break;
        }
        end += ch.len_utf8();
    }
    while end > start {
        let last = text[start..end].chars().next_back().unwrap();
        if matches!(last, '.' | '!' | '?' | ':') {
            end -= last.len_utf8();
        } else {
            break;
        }
    }
    end
}

fn looks_like_local_file_path(value: &str) -> bool {
    let clean = value.split(['?', '#']).next().unwrap_or(value).trim();
    if clean.is_empty() || clean.contains("://") || clean.contains('@') {
        return false;
    }
    if clean.contains('/') {
        return clean.split('/').any(|seg| !seg.is_empty());
    }
    if let Some((stem, ext)) = clean.rsplit_once('.') {
        return !stem.is_empty()
            && (1..=8).contains(&ext.len())
            && ext.chars().all(|c| c.is_ascii_alphanumeric());
    }
    false
}

fn file_basename(path: &str) -> &str {
    let clean = path.split(['?', '#']).next().unwrap_or(path);
    clean
        .rsplit(['/', '\\'])
        .find(|seg| !seg.is_empty())
        .unwrap_or(clean)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_known_bot_agent_session_and_placeholders() {
        let known = vec![
            KnownInlineEntity {
                kind: InlineTokenKind::Bot,
                name: "记忆管理员".to_string(),
                target: "vibex://bot/bot-1".to_string(),
                agent_identity: None,
                avatar_svg: Some("<svg/>".to_string()),
            },
            KnownInlineEntity {
                kind: InlineTokenKind::Agent,
                name: "Claude".to_string(),
                target: "vibex://agent/claude".to_string(),
                agent_identity: Some("claude".to_string()),
                avatar_svg: None,
            },
        ];
        let text = "叫 记忆管理员，看 [Image #1] 和 @src/app.rs 以及 @Claude";
        let spans = scan_inline_tokens(text, &known, true, false);
        assert!(
            spans
                .iter()
                .any(|s| s.token.kind == InlineTokenKind::Bot && s.token.label == "记忆管理员")
        );
        assert!(
            spans
                .iter()
                .any(|s| s.token.kind == InlineTokenKind::Image && s.token.label == "Image #1")
        );
        assert!(
            spans
                .iter()
                .any(|s| s.token.kind == InlineTokenKind::File && s.token.target == "src/app.rs")
        );
        assert!(
            spans
                .iter()
                .any(|s| s.token.kind == InlineTokenKind::Agent && s.token.label == "Claude")
        );
    }

    #[test]
    fn resolves_bot_avatar_svg_by_target_and_label() {
        let known = vec![
            KnownInlineEntity {
                kind: InlineTokenKind::Bot,
                name: "小猫".to_string(),
                target: "vibex://bot/bot_cat".to_string(),
                agent_identity: None,
                avatar_svg: Some("<svg id=\"cat\"/>".to_string()),
            },
            KnownInlineEntity {
                kind: InlineTokenKind::Agent,
                name: "Claude".to_string(),
                target: "vibex://agent/claude".to_string(),
                agent_identity: Some("claude".to_string()),
                avatar_svg: None,
            },
        ];

        let by_uri = InlineToken {
            kind: InlineTokenKind::Bot,
            label: "小猫".to_string(),
            raw: "@小猫".to_string(),
            target: "vibex://bot/bot_cat".to_string(),
            agent_identity: None,
        };
        assert_eq!(
            resolve_bot_avatar_svg(&by_uri, &known),
            Some("<svg id=\"cat\"/>")
        );

        let by_label = InlineToken {
            kind: InlineTokenKind::Bot,
            label: "@小猫".to_string(),
            raw: "@小猫".to_string(),
            target: String::new(),
            agent_identity: None,
        };
        assert_eq!(
            resolve_bot_avatar_svg(&by_label, &known),
            Some("<svg id=\"cat\"/>")
        );

        let agent = InlineToken {
            kind: InlineTokenKind::Agent,
            label: "Claude".to_string(),
            raw: "@Claude".to_string(),
            target: "vibex://agent/claude".to_string(),
            agent_identity: Some("claude".to_string()),
        };
        assert_eq!(resolve_bot_avatar_svg(&agent, &known), None);
    }

    #[test]
    fn custom_node_roundtrip_preserves_token_fields() {
        let token = InlineToken {
            kind: InlineTokenKind::Bot,
            label: "记忆管理员".to_string(),
            raw: "记忆管理员".to_string(),
            target: "vibex://bot/bot-1".to_string(),
            agent_identity: None,
        };
        let node = custom_node_for_token(&token);
        let decoded = token_from_custom_node(&node).expect("should decode token");
        assert_eq!(decoded, token);
    }

    #[test]
    fn classifies_attachments_by_mime_and_extension() {
        assert_eq!(
            classify_attachment_item("image/png", "photo.png", "data:image/png;base64,xx"),
            InlineTokenKind::Image
        );
        assert_eq!(
            classify_attachment_item("text/plain", "src/main.rs", "file:///src/main.rs"),
            InlineTokenKind::File
        );
        assert_eq!(
            classify_attachment_item("application/json", "card", "vibex://ui/s1"),
            InlineTokenKind::UiSurface
        );
    }

    #[test]
    fn session_title_does_not_swallow_at_file_message() {
        let message = "@仲裁文书公告.zip 这个 zip 里有大量的劳动纠纷仲裁案例，帮我导入知识库";
        let known = vec![
            KnownInlineEntity {
                kind: InlineTokenKind::Session,
                name: message.to_string(),
                target: "vibex://session/session_auto_1".to_string(),
                agent_identity: None,
                avatar_svg: None,
            },
            KnownInlineEntity {
                kind: InlineTokenKind::Session,
                name: message.trim_start_matches('@').to_string(),
                target: "vibex://session/session_auto_2".to_string(),
                agent_identity: None,
                avatar_svg: None,
            },
        ];
        let spans = scan_inline_tokens(message, &known, true, false);
        assert_eq!(spans.len(), 1, "unexpected spans: {spans:?}");
        assert_eq!(spans[0].token.kind, InlineTokenKind::File);
        assert_eq!(spans[0].token.label, "仲裁文书公告.zip");
        assert_eq!(spans[0].token.target, "仲裁文书公告.zip");

        let uri_spans =
            scan_inline_tokens("参考 vibex://session/session_auto_1", &known, true, false);
        assert_eq!(uri_spans.len(), 1);
        assert_eq!(uri_spans[0].token.kind, InlineTokenKind::Session);
        assert_eq!(uri_spans[0].token.label, message);
    }
}
