//! Shared interactive inline reference token rendering for the NSH Bot Space.
//!
//! Renders typed references (`@Bot`, `@Agent`, `vibex://session/...`, files,
//! images, pasted blocks, slash commands, skills, UI surfaces, delegated tasks)
//! as interactive colored inline pills across both Bot Markdown replies (final
//! and streaming) and user message bubbles in Direct and Group chats.

use std::sync::Arc;

use nsh_base::{
    button,
    text_view::{
        Block, CustomNode, Document, Inline, ListItem, MarkdownOptions, Parser, Table, TableCell,
        TextViewLinkPressEvent, text_view,
    },
};
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_core::{BotAvatar, BotAvatarColor, BotExpressionState, BotStatusSnapshot};
use vibex_ui::{
    bot_avatar::{AvatarRenderPalette, render_bot_avatar_svg},
    inline_token::{
        InlineScanOptions, InlineToken, InlineTokenKind, KnownInlineEntity, classify_markdown_link,
        decode_inline_token_url, parse_bot_avatar_color_tag, scan_inline_tokens,
    },
};

use crate::{
    bridge::{BotSpaceAppearance, BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot},
    icons,
    theme::{SpaceTheme, with_alpha},
};

pub const INLINE_TOKEN_CUSTOM_NODE: &str = "vibex-inline-token";

/// Precomputed Bot mascot visual metadata for inline `@Bot` token rendering.
#[derive(Debug, Clone, PartialEq)]
pub struct BotTokenVisual {
    pub id: String,
    pub name: String,
    pub avatar: BotAvatar,
}

/// Builds the full list of known workspace entities (Bots, Project Sessions,
/// Agents) from a [`BotSpaceSnapshot`] for inline token detection.
pub fn build_known_inline_entities(snap: &BotSpaceSnapshot) -> Vec<KnownInlineEntity> {
    let mut entities = Vec::new();

    for status in &snap.statuses {
        if status.bot.archived_at_ms.is_some() {
            continue;
        }
        entities.push(KnownInlineEntity::bot_with_color(
            status.bot.name.clone(),
            status.bot.id.as_str(),
            status.bot.avatar.tile_color,
        ));
    }

    for session in &snap.mention_sessions {
        entities.push(KnownInlineEntity {
            kind: InlineTokenKind::Session,
            name: session.title.clone(),
            target: format!("vibex://session/{}", session.id.as_str()),
            agent_identity: None,
        });
    }

    if let Some(catalog) = snap.runtime_catalog.as_ref() {
        for agent in &catalog.agents {
            entities.push(KnownInlineEntity::agent(
                agent.label.clone(),
                format!("vibex://agent/{}", agent.agent_id.as_str()),
                Some(agent.agent_id.as_str().to_string()),
            ));
        }
    }

    entities
}

pub fn build_bot_token_visuals(statuses: &[BotStatusSnapshot]) -> Vec<BotTokenVisual> {
    statuses
        .iter()
        .filter(|s| s.bot.archived_at_ms.is_none())
        .map(|s| BotTokenVisual {
            id: s.bot.id.as_str().to_string(),
            name: s.bot.name.clone(),
            avatar: s.bot.avatar.clone(),
        })
        .collect()
}

/// Distinct semantic foreground color for each token category in Bot Space.
pub fn semantic_token_color(kind: InlineTokenKind, dark: bool) -> Hsla {
    match kind {
        InlineTokenKind::Agent | InlineTokenKind::Bot => {
            if dark {
                rgb(0x60A5FA).into()
            } else {
                rgb(0x2563EB).into()
            }
        }
        InlineTokenKind::Session | InlineTokenKind::Skill => {
            if dark {
                rgb(0xC084FC).into()
            } else {
                rgb(0x7C3AED).into()
            }
        }
        InlineTokenKind::File => {
            if dark {
                rgb(0x22D3EE).into()
            } else {
                rgb(0x0891B2).into()
            }
        }
        InlineTokenKind::Image => {
            if dark {
                rgb(0x4ADE80).into()
            } else {
                rgb(0x16A34A).into()
            }
        }
        InlineTokenKind::Paste | InlineTokenKind::Command => {
            if dark {
                rgb(0xFBBF24).into()
            } else {
                rgb(0xD97706).into()
            }
        }
        InlineTokenKind::UiSurface | InlineTokenKind::Task => {
            if dark {
                rgb(0x38BDF8).into()
            } else {
                rgb(0x0284C7).into()
            }
        }
    }
}

/// Adapts a Bot mascot's primary body RGB color so inline `@Bot` labels keep
/// the Bot's signature hue while maintaining crisp contrast on light and dark
/// surfaces.
pub fn adapt_bot_color_for_surface(color: BotAvatarColor, dark: bool) -> Hsla {
    let palette = AvatarRenderPalette::from_bot_color(color, dark);
    let primary = palette.body_front;
    let base: Hsla = Rgba {
        r: f32::from(primary.r) / 255.0,
        g: f32::from(primary.g) / 255.0,
        b: f32::from(primary.b) / 255.0,
        a: 1.0,
    }
    .into();
    let lum = hsla_relative_luminance(base);

    if dark {
        const MIN_DARK_LUMINANCE: f32 = 0.22;
        if lum >= MIN_DARK_LUMINANCE {
            return base;
        }
        if base.s < 0.08 {
            return hsla(base.h, base.s, 0.80, 1.0);
        }
        let mut lo = base.l;
        let mut hi = 0.88_f32;
        for _ in 0..12 {
            let mid = (lo + hi) * 0.5;
            if hsla_relative_luminance(hsla(base.h, base.s, mid, 1.0)) >= MIN_DARK_LUMINANCE {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        hsla(base.h, base.s, hi, 1.0)
    } else {
        const MAX_LIGHT_LUMINANCE: f32 = 0.253;
        if lum <= MAX_LIGHT_LUMINANCE {
            return base;
        }
        let mut lo = 0.0_f32;
        let mut hi = base.l;
        for _ in 0..12 {
            let mid = (lo + hi) * 0.5;
            if hsla_relative_luminance(hsla(base.h, base.s, mid, 1.0)) <= MAX_LIGHT_LUMINANCE {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        hsla(base.h, base.s, lo, 1.0)
    }
}

fn hsla_relative_luminance(color: Hsla) -> f32 {
    let rgba = color.to_rgb();
    let linear = |c: f32| {
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(rgba.r) + 0.7152 * linear(rgba.g) + 0.0722 * linear(rgba.b)
}

fn token_icon_src(kind: InlineTokenKind) -> ImageSrc {
    match kind {
        InlineTokenKind::Image => icons::image_frame(),
        InlineTokenKind::File => icons::file_text(),
        InlineTokenKind::Agent => icons::cpu(),
        InlineTokenKind::Bot => icons::sparkles(),
        InlineTokenKind::Session => icons::message_circle(),
        InlineTokenKind::Paste => icons::clipboard_list(),
        InlineTokenKind::Command => icons::terminal(),
        InlineTokenKind::Skill => icons::zap(),
        InlineTokenKind::UiSurface => icons::layers(),
        InlineTokenKind::Task => icons::list_checks(),
    }
}

fn custom_node_for_token(token: &InlineToken) -> CustomNode {
    let mut node = CustomNode::new(INLINE_TOKEN_CUSTOM_NODE)
        .with_text(token.label.clone())
        .with_attribute("kind", token.kind.as_str())
        .with_attribute("label", token.label.clone())
        .with_attribute("raw", token.raw.clone())
        .with_attribute("target", token.target.clone());
    if let Some(identity) = &token.agent_identity {
        node = node.with_attribute("identity", identity.clone());
    }
    node
}

pub fn token_from_custom_node(node: &CustomNode) -> Option<InlineToken> {
    if node.name != INLINE_TOKEN_CUSTOM_NODE {
        return None;
    }
    let kind = node
        .attributes
        .get("kind")
        .and_then(|s| InlineTokenKind::parse(s))?;
    let label = node
        .attributes
        .get("label")
        .cloned()
        .unwrap_or_else(|| node.text.clone());
    let raw = node
        .attributes
        .get("raw")
        .cloned()
        .unwrap_or_else(|| label.clone());
    let target = node.attributes.get("target").cloned().unwrap_or_default();
    let agent_identity = node.attributes.get("identity").cloned();
    Some(InlineToken {
        kind,
        label,
        raw,
        target,
        agent_identity,
    })
}

fn resolve_bot_visual<'a>(
    token: &InlineToken,
    bots: &'a [BotTokenVisual],
) -> Option<&'a BotTokenVisual> {
    if token.kind != InlineTokenKind::Bot {
        return None;
    }
    if let Some(bot_id) = token.target.strip_prefix("vibex://bot/")
        && let Some(found) = bots.iter().find(|b| b.id == bot_id)
    {
        return Some(found);
    }
    let clean_label = token.label.trim().trim_start_matches('@');
    bots.iter()
        .find(|b| b.name.eq_ignore_ascii_case(clean_label))
}

fn resolved_token_color(
    token: &InlineToken,
    bot_visual: Option<&BotTokenVisual>,
    dark: bool,
) -> Hsla {
    if token.kind == InlineTokenKind::Bot {
        if let Some(visual) = bot_visual {
            return adapt_bot_color_for_surface(visual.avatar.tile_color, dark);
        }
        if let Some(color) = token
            .agent_identity
            .as_deref()
            .and_then(parse_bot_avatar_color_tag)
        {
            return adapt_bot_color_for_surface(color, dark);
        }
    }
    semantic_token_color(token.kind, dark)
}

fn hsla_contrast_ratio(a: Hsla, b: Hsla) -> f32 {
    let la = hsla_relative_luminance(a);
    let lb = hsla_relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn render_custom_inline_token(
    node: &CustomNode,
    bots: &[BotTokenVisual],
    dark: bool,
    surface_bg: Hsla,
    surface_fg: Hsla,
    bridge: &Arc<BotSpaceBridge>,
) -> AnyElement {
    let Some(token) = token_from_custom_node(node) else {
        return text(node.text.clone()).into_element();
    };
    let bot_visual = resolve_bot_visual(&token, bots);
    let raw_color = resolved_token_color(&token, bot_visual, dark);
    let low_contrast = hsla_contrast_ratio(raw_color, surface_bg) < 3.5;
    let color = if low_contrast { surface_fg } else { raw_color };
    let pill_bg = if low_contrast {
        with_alpha(surface_fg, 0.16)
    } else {
        with_alpha(color, 0.10)
    };
    let pill_hover_bg = if low_contrast {
        with_alpha(surface_fg, 0.24)
    } else {
        with_alpha(color, 0.18)
    };
    let label = token.label.clone();
    let actionable = token.kind.is_actionable();

    let leading_icon: AnyElement = if let Some(visual) = bot_visual {
        let svg_markup = render_bot_avatar_svg(&visual.avatar, BotExpressionState::Idle, dark, 32);
        image(ImageSrc::svg_markup(&svg_markup))
            .size(px(17.0))
            .flex_shrink_0()
            .into_element()
    } else {
        svg(token_icon_src(token.kind))
            .size(px(13.0))
            .flex_shrink_0()
            .text_color(color)
            .into_element()
    };

    let b_click = bridge.clone();
    let kind_str = token.kind.as_str().to_string();
    let target = token.target.clone();
    let raw = token.raw.clone();

    let mut pill = button()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .px(px(4.0))
        .py(px(1.0))
        .rounded(px(5.0))
        .bg(pill_bg)
        .hover(move |s| s.bg(pill_hover_bg))
        .child(leading_icon)
        .child(
            text(label)
                .font_weight(FontWeight::MEDIUM)
                .text_color(color),
        );

    if actionable {
        pill = pill.cursor_pointer().on_press(move || {
            b_click.send(BotSpaceCommand::ActivateInlineToken {
                kind: kind_str.clone(),
                target: target.clone(),
                raw: raw.clone(),
            });
        });
    }

    pill.into_element()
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

/// Build a [`Document`] for a plain user message bubble so `@Bot`,
/// `vibex://session/...`, files, images, slash commands, and skills render as
/// colored interactive tokens.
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
                if let Some(token) = decode_inline_token_url(&url, &label)
                    .or_else(|| classify_markdown_link(&url, &label, known))
                {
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
    let spans = scan_inline_tokens(
        text,
        &[],
        known,
        InlineScanOptions {
            allow_slash_commands,
            streaming,
        },
    );
    if spans.is_empty() {
        out.push(Inline::Text {
            text: text.to_string(),
        });
        return;
    }
    let mut cursor = 0usize;
    for span in spans {
        if span.start > cursor {
            out.push(Inline::Text {
                text: text[cursor..span.start].to_string(),
            });
        }
        out.push(Inline::Custom(custom_node_for_token(&span.token)));
        cursor = span.end;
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

/// Renders Bot Markdown (final or streaming) with interactive colored inline
/// reference tokens and clickable external links.
pub fn render_bot_markdown_with_tokens(
    markdown: &str,
    streaming: bool,
    known: &[KnownInlineEntity],
    bots: &[BotTokenVisual],
    theme: SpaceTheme,
    _appearance: &BotSpaceAppearance,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    let options = MarkdownOptions {
        streaming,
        ..MarkdownOptions::default()
    };
    let normalized = vibex_ui::markdown::normalize_emphasized_autolinks(markdown, streaming);
    let parsed = Parser::new().options(options).markdown(&normalized);
    let doc = transform_document_inline_tokens(parsed, known, streaming);
    let bots_owned = Arc::new(bots.to_vec());
    let b_custom = bridge.clone();
    let b_link = bridge;

    text_view()
        .min_w(px(0.0))
        .max_w(relative(1.0))
        .document(Some(doc))
        .options(options)
        .selectable(false)
        .text_size(px(13.5))
        .line_height(px(20.5))
        .text_color(theme.fg)
        .render_custom(move |node: &CustomNode| {
            render_custom_inline_token(
                node,
                &bots_owned,
                theme.dark,
                theme.bot_bubble_bg,
                theme.fg,
                &b_custom,
            )
        })
        .on_link_press(move |ev: &TextViewLinkPressEvent| {
            b_link.send(BotSpaceCommand::OpenExternalUrl(ev.url.to_string()));
        })
}

/// Renders a user message bubble's body with interactive colored inline
/// reference tokens.
pub fn render_user_message_with_tokens(
    body: &str,
    known: &[KnownInlineEntity],
    bots: &[BotTokenVisual],
    theme: SpaceTheme,
    _appearance: &BotSpaceAppearance,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    let doc = build_user_message_document(body, known);
    let bots_owned = Arc::new(bots.to_vec());
    let b_custom = bridge.clone();
    let b_link = bridge;
    let surface_is_dark = hsla_relative_luminance(theme.user_bubble_bg) < 0.35;

    text_view()
        .min_w(px(0.0))
        .max_w(relative(1.0))
        .document(Some(doc))
        .selectable(false)
        .text_size(px(13.5))
        .line_height(px(20.5))
        .text_color(theme.user_bubble_fg)
        .render_custom(move |node: &CustomNode| {
            render_custom_inline_token(
                node,
                &bots_owned,
                surface_is_dark,
                theme.user_bubble_bg,
                theme.user_bubble_fg,
                &b_custom,
            )
        })
        .on_link_press(move |ev: &TextViewLinkPressEvent| {
            b_link.send(BotSpaceCommand::OpenExternalUrl(ev.url.to_string()));
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_message_document_detects_bot_session_and_command_tokens() {
        let known = vec![
            KnownInlineEntity::bot_with_color("小猫", "bot-1", BotAvatarColor::Coral),
            KnownInlineEntity {
                kind: InlineTokenKind::Session,
                name: "Auth Refactor".to_string(),
                target: "vibex://session/sess-42".to_string(),
                agent_identity: None,
            },
        ];
        let doc = build_user_message_document(
            "/btw 请 @小猫 参考 vibex://session/sess-42 检查一下",
            &known,
        );
        let Block::Paragraph { content, .. } = &doc.blocks[0] else {
            panic!("expected paragraph");
        };
        let custom_kinds: Vec<_> = content
            .iter()
            .filter_map(|i| match i {
                Inline::Custom(node) => token_from_custom_node(node).map(|t| t.kind),
                _ => None,
            })
            .collect();
        assert!(custom_kinds.contains(&InlineTokenKind::Command));
        assert!(custom_kinds.contains(&InlineTokenKind::Bot));
        assert!(custom_kinds.contains(&InlineTokenKind::Session));
    }

    #[test]
    fn markdown_document_transforms_bot_mentions_and_vibex_links() {
        let known = vec![
            KnownInlineEntity::bot_with_color("小猫", "bot-1", BotAvatarColor::Sky),
            KnownInlineEntity {
                kind: InlineTokenKind::Session,
                name: "Deploy Check".to_string(),
                target: "vibex://session/sess-7".to_string(),
                agent_identity: None,
            },
        ];
        let parsed = Parser::new()
            .options(MarkdownOptions::default())
            .markdown("交给 @小猫 并查看 [Deploy Check](vibex://session/sess-7)");
        let transformed = transform_document_inline_tokens(parsed, &known, false);
        let Block::Paragraph { content, .. } = &transformed.blocks[0] else {
            panic!("expected paragraph");
        };
        let tokens: Vec<_> = content
            .iter()
            .filter_map(|i| match i {
                Inline::Custom(node) => token_from_custom_node(node),
                _ => None,
            })
            .collect();
        assert_eq!(tokens.len(), 2);
        assert_eq!(tokens[0].kind, InlineTokenKind::Bot);
        assert_eq!(tokens[0].target, "vibex://bot/bot-1");
        assert_eq!(tokens[1].kind, InlineTokenKind::Session);
        assert_eq!(tokens[1].target, "vibex://session/sess-7");
    }

    #[test]
    fn bot_markdown_bold_autolink_does_not_swallow_trailing_text() {
        let normalized = vibex_ui::markdown::normalize_emphasized_autolinks(
            "**https://example.com/a?x=1**后续中文",
            false,
        );
        let parsed = Parser::new()
            .options(MarkdownOptions::default())
            .markdown(&normalized);
        let transformed = transform_document_inline_tokens(parsed, &[], false);
        let Block::Paragraph { content, .. } = &transformed.blocks[0] else {
            panic!("expected paragraph");
        };
        let links: Vec<_> = content
            .iter()
            .filter_map(|inline| match inline {
                Inline::Link { url, .. } => Some(url.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(links, vec!["https://example.com/a?x=1"]);
        assert_eq!(
            inlines_plain_text(content),
            "https://example.com/a?x=1后续中文"
        );
    }
}
