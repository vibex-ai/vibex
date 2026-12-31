//! Shared interactive inline reference token rendering for the NSH Bot Space.
//!
//! Renders typed references (`@Bot`, `@Agent`, `vibex://session/...`, files,
//! images, pasted blocks, slash commands, skills, UI surfaces, delegated tasks)
//! as interactive colored inline pills across both Bot Markdown replies (final
//! and streaming) and user message bubbles in Direct and Group chats.

use std::{collections::BTreeSet, sync::Arc};

use nsh_base::{
    button,
    text_view::{
        Block, CustomNode, Document, Image as MarkdownImage, ImageLength, Inline, ListItem,
        MarkdownOptions, Parser, Table, TableCell, TextViewImageContext, TextViewLinkPressEvent,
        text_view,
    },
    tooltip,
};
use nsh_core::{
    element::{ImageSrc, InContext},
    prelude::*,
};
use vibex_core::{
    BotAvatar, BotAvatarColor, BotExpressionState, BotStatusSnapshot, MessageAttachment,
};
use vibex_ui::{
    bot_avatar::AvatarRenderPalette,
    inline_token::{
        InlineScanOptions, InlineToken, InlineTokenKind, KnownInlineEntity, attachment_is_image,
        classify_attachment, classify_markdown_link, decode_inline_token_url,
        parse_bot_avatar_color_tag, scan_inline_tokens,
    },
};

use crate::{
    avatar::bot_avatar_circle,
    bridge::{
        BotSpaceAppearance, BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot,
    },
    icons,
    theme::{SpaceTheme, with_alpha},
};

pub const INLINE_TOKEN_CUSTOM_NODE: &str = "vibex-inline-token";
pub const INLINE_ATTACHMENT_CUSTOM_NODE: &str = "vibex-inline-attachment";

/// Thumbnail tile side length (px) above user message bubbles (matches project sessions).
pub const USER_MESSAGE_ATTACHMENT_TILE_PX: f32 = 64.0;
/// Gap (px) between adjacent thumbnail tiles above user message bubbles.
pub const USER_MESSAGE_ATTACHMENT_GAP_PX: f32 = 8.0;
/// Vertical gap (px) between the thumbnail strip and the user message bubble.
pub const USER_MESSAGE_ATTACHMENT_BUBBLE_GAP_PX: f32 = 4.0;

/// Typography and 3-line preview viewport contract for Bot pre-send queue rows
/// (aligned with the 13.5px Bot composer and desktop 3-line queue clamp).
pub(crate) const QUEUE_ITEM_TEXT_SIZE_PX: f32 = 13.0;
pub(crate) const QUEUE_ITEM_LINE_HEIGHT_PX: f32 = 20.0;
pub(crate) const QUEUE_ITEM_MAX_LINES: u32 = 3;
pub(crate) const QUEUE_ITEM_MAX_HEIGHT_PX: f32 =
    QUEUE_ITEM_LINE_HEIGHT_PX * QUEUE_ITEM_MAX_LINES as f32;
const QUEUE_ITEM_PILL_TEXT_SIZE_PX: f32 = 12.5;
const QUEUE_ITEM_PILL_MAX_WIDTH_PX: f32 = 220.0;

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

fn entity_kind_rank(kind: InlineTokenKind) -> u8 {
    match kind {
        InlineTokenKind::Bot => 0,
        InlineTokenKind::Session => 1,
        InlineTokenKind::Agent => 2,
        _ => 3,
    }
}

fn contains_word_bounded(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let bytes = haystack.as_bytes();
    let needle_bytes = needle.as_bytes();
    let starts_ascii_word = needle_bytes
        .first()
        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
    let ends_ascii_word = needle_bytes
        .last()
        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
    let mut start = 0;
    while let Some(offset) = haystack[start..].find(needle) {
        let index = start + offset;
        let end = index + needle.len();
        let before_ok = !starts_ascii_word
            || index == 0
            || !(bytes[index - 1].is_ascii_alphanumeric() || bytes[index - 1] == b'_');
        let after_ok = !ends_ascii_word
            || end == bytes.len()
            || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
        if before_ok && after_ok {
            return true;
        }
        let step = haystack[index..].chars().next().map_or(1, char::len_utf8);
        start = index + step;
    }
    false
}

fn collect_referenced_vibex_uris(
    text: &str,
    bot_ids: &mut std::collections::HashSet<String>,
    session_ids: &mut std::collections::HashSet<String>,
    agent_ids: &mut std::collections::HashSet<String>,
) {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i + 8 <= bytes.len() {
        if bytes[i..i + 8].eq_ignore_ascii_case(b"vibex://") {
            let rest = &text[i + 8..];
            let end = rest
                .find(|c: char| {
                    c.is_whitespace()
                        || matches!(
                            c,
                            ')' | ']' | '}' | '>' | '"' | '\'' | '`' | ',' | ';' | '?' | '#'
                        )
                })
                .unwrap_or(rest.len());
            let path = rest[..end].trim_end_matches('.');
            if let Some((kind, id_tail)) = path.split_once('/') {
                let id = id_tail.split('/').next().unwrap_or("");
                if !id.is_empty() {
                    if kind.eq_ignore_ascii_case("bot") {
                        bot_ids.insert(id.to_ascii_lowercase());
                    } else if kind.eq_ignore_ascii_case("session") {
                        session_ids.insert(id.to_ascii_lowercase());
                    } else if kind.eq_ignore_ascii_case("agent") {
                        agent_ids.insert(id.to_ascii_lowercase());
                    }
                }
            }
            i += 8 + end;
        } else {
            i += 1;
        }
    }
}

/// Projects only the workspace entities (`@Bot`, `@Agent`, `vibex://...`) and
/// Bot mascot visuals that are actually referenced by `texts`, sorted in a
/// canonical deterministic order preserving `Bot > Session > Agent` precedence.
///
/// This isolates chat stream memos from volatile ordering in
/// `snap.mention_sessions` (sorted by `updated_at_ms DESC`) and from edits to
/// unrelated sessions, Bots, or Agents.
pub fn build_referenced_inline_context<'a>(
    snap: &BotSpaceSnapshot,
    texts: impl IntoIterator<Item = &'a str>,
) -> (Vec<KnownInlineEntity>, Vec<BotTokenVisual>) {
    let raw_texts: Vec<&'a str> = texts.into_iter().filter(|t| !t.is_empty()).collect();
    if raw_texts.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let mut referenced_bot_ids = std::collections::HashSet::new();
    let mut referenced_session_ids = std::collections::HashSet::new();
    let mut referenced_agent_ids = std::collections::HashSet::new();
    let mut lower_at_texts: Vec<String> = Vec::new();
    let mut lower_token_texts: Vec<String> = Vec::new();

    for &t in &raw_texts {
        if t.contains("://") {
            collect_referenced_vibex_uris(
                t,
                &mut referenced_bot_ids,
                &mut referenced_session_ids,
                &mut referenced_agent_ids,
            );
            if t.to_ascii_lowercase().contains("vibex-token://") {
                lower_token_texts.push(t.to_lowercase());
            }
        }
        if t.contains('@') {
            lower_at_texts.push(t.to_lowercase());
        }
    }

    let has_at = !lower_at_texts.is_empty();
    let has_vibex_token = !lower_token_texts.is_empty();
    let any_at_contains = |needle: &str| -> bool {
        !needle.is_empty() && lower_at_texts.iter().any(|t| t.contains(needle))
    };
    let any_token_contains = |needle: &str| -> bool {
        !needle.is_empty() && lower_token_texts.iter().any(|t| t.contains(needle))
    };

    let mut known_entities = Vec::new();
    let mut bot_visuals = Vec::new();

    for status in &snap.statuses {
        if status.bot.archived_at_ms.is_some() {
            continue;
        }
        let bot_id = status.bot.id.as_str();
        let bot_id_lower = bot_id.to_ascii_lowercase();
        let clean_name = status.bot.name.trim().trim_start_matches('@').trim();
        let name_lower = if has_at || has_vibex_token {
            clean_name.to_lowercase()
        } else {
            String::new()
        };

        let matched_uri = referenced_bot_ids.contains(&bot_id_lower);
        let matched_at =
            has_at && !name_lower.is_empty() && any_at_contains(&format!("@{name_lower}"));
        let matched_bare = clean_name.chars().count() >= 2
            && raw_texts
                .iter()
                .any(|t| contains_word_bounded(t, clean_name));
        let matched_known = matched_uri || matched_at || matched_bare;
        let matched_token_visual = has_vibex_token
            && (any_token_contains(&bot_id_lower)
                || (!name_lower.is_empty() && any_token_contains(&name_lower)));

        if matched_known {
            known_entities.push(KnownInlineEntity::bot_with_color(
                status.bot.name.clone(),
                bot_id,
                status.bot.avatar.tile_color,
            ));
        }
        if matched_known || matched_token_visual {
            bot_visuals.push(BotTokenVisual {
                id: bot_id.to_string(),
                name: status.bot.name.clone(),
                avatar: status.bot.avatar.clone(),
            });
        }
    }

    if !referenced_session_ids.is_empty() {
        for session in &snap.mention_sessions {
            let sid = session.id.as_str();
            if referenced_session_ids.contains(&sid.to_ascii_lowercase()) {
                known_entities.push(KnownInlineEntity {
                    kind: InlineTokenKind::Session,
                    name: session.title.clone(),
                    target: format!("vibex://session/{sid}"),
                    agent_identity: None,
                });
            }
        }
    }

    if (!referenced_agent_ids.is_empty() || has_at)
        && let Some(catalog) = snap.runtime_catalog.as_ref()
    {
        for agent in &catalog.agents {
            let aid = agent.agent_id.as_str();
            let clean_name = agent.label.trim().trim_start_matches('@').trim();
            let matched_uri = referenced_agent_ids.contains(&aid.to_ascii_lowercase());
            let matched_at = has_at && !clean_name.is_empty() && {
                let name_lower = clean_name.to_lowercase();
                any_at_contains(&format!("@{name_lower}"))
            };

            if matched_uri || matched_at {
                known_entities.push(KnownInlineEntity::agent(
                    agent.label.clone(),
                    format!("vibex://agent/{aid}"),
                    Some(aid.to_string()),
                ));
            }
        }
    }

    known_entities.sort_by(|a, b| {
        entity_kind_rank(a.kind)
            .cmp(&entity_kind_rank(b.kind))
            .then_with(|| a.kind.as_str().cmp(b.kind.as_str()))
            .then_with(|| a.target.cmp(&b.target))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.agent_identity.cmp(&b.agent_identity))
    });
    known_entities.dedup();

    bot_visuals.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| a.name.cmp(&b.name)));
    bot_visuals.dedup_by(|a, b| a.id == b.id && a.name == b.name && a.avatar == b.avatar);

    (known_entities, bot_visuals)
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
                rgb(0x15803D).into()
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

fn attachment_display_label(attachment: &MessageAttachment, locale: BotSpaceLocale) -> String {
    if let Some(quote) = vibex_core::parse_ui_surface_quote_attachment(attachment) {
        if quote.title.trim().is_empty() {
            return locale.tr("UI Card", "智能卡片", "智能卡片").to_string();
        }
        return quote.title;
    }
    let trimmed = attachment.label.trim();
    if trimmed.is_empty() {
        if attachment_is_image(attachment) {
            locale.tr("Image", "图片", "圖片").to_string()
        } else {
            locale.tr("Attachment", "附件", "附件").to_string()
        }
    } else {
        trimmed.to_string()
    }
}

fn custom_node_for_attachment(
    attachment: &MessageAttachment,
    locale: BotSpaceLocale,
) -> CustomNode {
    let kind = if vibex_core::parse_ui_surface_quote_attachment(attachment).is_some() {
        InlineTokenKind::UiSurface
    } else {
        classify_attachment(attachment)
    };
    let label = attachment_display_label(attachment, locale);
    let mut node = CustomNode::new(INLINE_ATTACHMENT_CUSTOM_NODE)
        .with_text(label.clone())
        .with_attribute("kind", kind.as_str())
        .with_attribute("label", label);
    if let Some(uri) = &attachment.uri {
        node = node.with_attribute("uri", uri.clone());
    }
    if let Some(mime_type) = &attachment.mime_type {
        node = node.with_attribute("mime_type", mime_type.clone());
    }
    node
}

pub fn attachment_from_custom_node(
    node: &CustomNode,
) -> Option<(InlineTokenKind, MessageAttachment)> {
    if node.name != INLINE_ATTACHMENT_CUSTOM_NODE {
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
    let uri = node.attributes.get("uri").cloned();
    let mime_type = node.attributes.get("mime_type").cloned();
    Some((
        kind,
        MessageAttachment {
            label,
            mime_type,
            uri,
            inline_text_offset: None,
        },
    ))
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
    if let Some((kind, attachment)) = attachment_from_custom_node(node) {
        let raw_color = semantic_token_color(kind, dark);
        let low_contrast = hsla_contrast_ratio(raw_color, surface_bg) < 3.2;
        let color = if low_contrast { surface_fg } else { raw_color };
        let pill_bg = if low_contrast {
            with_alpha(surface_fg, 0.16)
        } else {
            with_alpha(color, 0.14)
        };
        let pill_hover_bg = if low_contrast {
            with_alpha(surface_fg, 0.24)
        } else {
            with_alpha(color, 0.22)
        };
        let label = attachment.label.clone();
        let actionable = attachment
            .uri
            .as_deref()
            .is_some_and(|u| !u.trim().is_empty());
        let leading_icon = svg(token_icon_src(kind))
            .size(px(13.0))
            .flex_shrink_0()
            .text_color(color);

        let mut pill = button()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .px(px(5.0))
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
            let b_click = bridge.clone();
            pill = pill.cursor_pointer().on_press(move || {
                b_click.send(BotSpaceCommand::PreviewAttachment(attachment.clone()));
            });
        }
        return pill.into_element();
    }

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
        bot_avatar_circle(&visual.avatar, BotExpressionState::Idle, 17.0, dark, false)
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

/// Ordered text and attachment segments of a user message (matching project sessions).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserMessageInlineSegment {
    Text(String),
    Attachment(MessageAttachment),
}

/// Converts a UTF-16 code-unit offset (used by [`MessageAttachment::inline_text_offset`]
/// and NSH `input()` selections) into a valid UTF-8 byte boundary in `text`.
pub fn utf16_offset_to_byte_index(text: &str, offset: usize) -> usize {
    if offset == 0 {
        return 0;
    }
    let mut utf16_cursor = 0usize;
    for (byte_index, ch) in text.char_indices() {
        let next_utf16 = utf16_cursor + ch.len_utf16();
        if offset < next_utf16 {
            return byte_index;
        }
        if offset == next_utf16 {
            return byte_index + ch.len_utf8();
        }
        utf16_cursor = next_utf16;
    }
    text.len()
}

/// Trims leading and trailing whitespace from `text` while keeping every
/// [`MessageAttachment::inline_text_offset`] aligned to the trimmed string.
pub fn trim_message_preserving_inline_offsets(
    text: &str,
    attachments: &mut [MessageAttachment],
) -> String {
    let trimmed_start = text.trim_start();
    let leading_bytes = text.len() - trimmed_start.len();
    let leading_utf16 = text[..leading_bytes].encode_utf16().count();
    let trimmed = trimmed_start.trim_end().to_string();
    let max_utf16 = trimmed.encode_utf16().count();
    for att in attachments.iter_mut() {
        if let Some(offset) = att.inline_text_offset {
            let shifted = (offset as usize)
                .saturating_sub(leading_utf16)
                .min(max_utf16);
            att.inline_text_offset = Some(u32::try_from(shifted).unwrap_or(u32::MAX));
        }
    }
    trimmed
}

/// Shifts every positioned attachment's [`MessageAttachment::inline_text_offset`]
/// forward by `delta_utf16` (for example when prepending a reply-quote header),
/// clamping to `max_utf16`.
pub fn shift_inline_attachment_offsets(
    attachments: &mut [MessageAttachment],
    delta_utf16: usize,
    max_utf16: usize,
) {
    if delta_utf16 == 0 {
        return;
    }
    for att in attachments.iter_mut() {
        if let Some(offset) = att.inline_text_offset {
            let shifted = (offset as usize).saturating_add(delta_utf16).min(max_utf16);
            att.inline_text_offset = Some(u32::try_from(shifted).unwrap_or(u32::MAX));
        }
    }
}

/// Splits `text` and `attachments` into interleaved inline text and attachment
/// segments using each attachment's UTF-16 `inline_text_offset`, matching the
/// project-session desktop renderer.
pub fn user_message_inline_segments(
    text: &str,
    attachments: &[MessageAttachment],
) -> Vec<UserMessageInlineSegment> {
    let mut positioned = attachments
        .iter()
        .cloned()
        .enumerate()
        .filter_map(|(index, attachment)| {
            attachment
                .inline_text_offset
                .map(|offset| (offset as usize, index, attachment))
        })
        .collect::<Vec<_>>();
    positioned.sort_by_key(|(offset, index, _)| (*offset, *index));
    let positioned_indexes = positioned
        .iter()
        .map(|(_, index, _)| *index)
        .collect::<BTreeSet<_>>();
    let mut segments = Vec::new();
    let mut cursor = 0usize;

    for (offset, _, attachment) in positioned {
        let attachment_byte = utf16_offset_to_byte_index(text, offset).max(cursor);
        if attachment_byte > cursor {
            segments.push(UserMessageInlineSegment::Text(
                text[cursor..attachment_byte].to_string(),
            ));
        }
        segments.push(UserMessageInlineSegment::Attachment(attachment));
        cursor = attachment_byte;
        if text[cursor..].starts_with(' ') {
            cursor += 1;
        }
    }

    if cursor < text.len() {
        segments.push(UserMessageInlineSegment::Text(text[cursor..].to_string()));
    }
    for (index, attachment) in attachments.iter().cloned().enumerate() {
        if !positioned_indexes.contains(&index) {
            segments.push(UserMessageInlineSegment::Attachment(attachment));
        }
    }
    if segments.is_empty() {
        segments.push(UserMessageInlineSegment::Text(String::new()));
    }
    segments
}

/// Returns `attachments` in the exact display order they appear in the user
/// message (positioned inline offsets first, then unpositioned attachments).
pub fn user_message_attachments_in_display_order(
    text: &str,
    attachments: &[MessageAttachment],
) -> Vec<MessageAttachment> {
    user_message_inline_segments(text, attachments)
        .into_iter()
        .filter_map(|seg| match seg {
            UserMessageInlineSegment::Attachment(att) => Some(att),
            UserMessageInlineSegment::Text(_) => None,
        })
        .collect()
}

fn decode_percent_escapes(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'%'
            && idx + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[idx + 1]), hex_val(bytes[idx + 2]))
        {
            out.push((hi << 4) | lo);
            idx += 3;
            continue;
        }
        out.push(bytes[idx]);
        idx += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| raw.to_string())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn encode_room_attachment_uri(uri: &str) -> String {
    if uri.to_ascii_lowercase().starts_with("data:") {
        return uri.to_string();
    }
    let mut out = String::with_capacity(uri.len());
    for ch in uri.chars() {
        match ch {
            ' ' => out.push_str("%20"),
            '#' => out.push_str("%23"),
            '?' => out.push_str("%3F"),
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            '[' => out.push_str("%5B"),
            ']' => out.push_str("%5D"),
            _ => out.push(ch),
        }
    }
    out
}

fn infer_mime_type_from_uri(uri: &str) -> Option<String> {
    let lower = uri.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("data:") {
        let meta = rest.split(',').next().unwrap_or("");
        let mime = meta.split(';').next().unwrap_or("").trim();
        if !mime.is_empty() {
            return Some(mime.to_string());
        }
        return None;
    }
    let path_part = if lower.starts_with("http://") || lower.starts_with("https://") {
        lower.split(['?', '#']).next().unwrap_or(&lower)
    } else {
        lower.as_str()
    };
    let ext = path_part.rsplit('.').next()?;
    let mime = match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "tif" | "tiff" => "image/tiff",
        "avif" => "image/avif",
        "heic" => "image/heic",
        "heif" => "image/heif",
        _ => return None,
    };
    Some(mime.to_string())
}

fn strip_file_uri_prefix(uri: &str) -> Option<&str> {
    let prefix = uri.get(..7)?;
    if !prefix.eq_ignore_ascii_case("file://") {
        return None;
    }
    let rest = &uri[7..];
    if rest
        .get(..10)
        .is_some_and(|head| head.eq_ignore_ascii_case("localhost/"))
    {
        Some(&rest[10..])
    } else {
        Some(rest)
    }
}

/// Maximum width (px) for inline Markdown images rendered inside Bot bubbles.
const BOT_MARKDOWN_IMAGE_MAX_WIDTH_PX: f32 = 320.0;
/// Maximum height (px) for inline Markdown images rendered inside Bot bubbles.
const BOT_MARKDOWN_IMAGE_MAX_HEIGHT_PX: f32 = 280.0;
/// Minimum display edge (px) so small or extreme-aspect images remain clickable.
const BOT_MARKDOWN_IMAGE_MIN_EDGE_PX: f32 = 56.0;
/// Initial non-zero fallback dimensions (px) while remote/data image metadata loads.
const BOT_MARKDOWN_IMAGE_FALLBACK_WIDTH_PX: f32 = 240.0;
const BOT_MARKDOWN_IMAGE_FALLBACK_HEIGHT_PX: f32 = 180.0;

/// Resolves a `file://` URI or local filesystem path from a Markdown image
/// `src` into a decoded plain local path (handling `%20`, `#`, `?`, CJK, and
/// Windows drive paths). Returns `None` for `data:` or remote URLs.
pub(crate) fn markdown_image_local_path(src: &str) -> Option<String> {
    let uri = src.trim();
    if uri.is_empty() {
        return None;
    }
    let lower = uri.to_ascii_lowercase();
    if lower.starts_with("data:") || lower.starts_with("http://") || lower.starts_with("https://") {
        return None;
    }
    let local = if let Some(rest) = strip_file_uri_prefix(uri) {
        let decoded = decode_percent_escapes(rest);
        if decoded.is_empty() {
            return None;
        }
        if vibex_ui::markdown::is_windows_drive_path(&decoded) {
            decoded.strip_prefix('/').unwrap_or(&decoded).to_string()
        } else if decoded.starts_with('/') {
            decoded
        } else {
            format!("/{decoded}")
        }
    } else if uri.starts_with('/') || vibex_ui::markdown::is_windows_drive_path(uri) {
        let decoded = decode_percent_escapes(uri);
        if vibex_ui::markdown::is_windows_drive_path(&decoded) {
            decoded.strip_prefix('/').unwrap_or(&decoded).to_string()
        } else {
            decoded
        }
    } else {
        return None;
    };
    (!local.is_empty()).then_some(local)
}

/// Resolves a local file path for an image [`MessageAttachment`], decoding
/// `file://` URIs and percent-escapes so filenames containing `#`, `?`, spaces,
/// or CJK characters open reliably. Returns `None` for `data:` or remote URIs.
pub fn attachment_preview_local_path(attachment: &MessageAttachment) -> Option<String> {
    if !attachment_is_image(attachment) {
        return None;
    }
    let uri = attachment.uri.as_deref()?.trim();
    markdown_image_local_path(uri)
}

/// Resolves an image [`MessageAttachment`] to an NSH [`ImageSrc`] suitable for
/// thumbnail painting. Normalizes `file://` URIs into plain local paths so
/// filenames containing `#`, `?`, spaces, or CJK characters load reliably.
pub fn attachment_preview_image_src(attachment: &MessageAttachment) -> Option<ImageSrc> {
    if !attachment_is_image(attachment) {
        return None;
    }
    let uri = attachment.uri.as_deref()?.trim();
    if uri.is_empty() {
        return None;
    }
    if uri.to_ascii_lowercase().starts_with("data:image/") {
        return Some(ImageSrc::from(uri.to_string()));
    }
    attachment_preview_local_path(attachment).map(ImageSrc::from)
}

/// Formats a Group Room user message string by splicing `[label](uri)` links at
/// each attachment's exact UTF-16 `inline_text_offset` position so persisted
/// room messages round-trip inline attachment positions without DB schema changes.
pub fn format_room_message_with_attachments(
    trimmed: &str,
    attachments: &[MessageAttachment],
) -> String {
    if attachments.is_empty() {
        return trimmed.to_string();
    }
    let segments = user_message_inline_segments(trimmed, attachments);
    let mut out = String::with_capacity(trimmed.len() + attachments.len() * 48);
    for (seg_idx, seg) in segments.iter().enumerate() {
        match seg {
            UserMessageInlineSegment::Text(value) => {
                out.push_str(value);
            }
            UserMessageInlineSegment::Attachment(att) => {
                if out
                    .chars()
                    .next_back()
                    .is_some_and(|ch| !ch.is_whitespace())
                {
                    out.push(' ');
                }
                let raw_label = att.label.replace(['[', ']'], "");
                let label = if raw_label.trim().is_empty() {
                    if attachment_is_image(att) {
                        "Image".to_string()
                    } else {
                        "Attachment".to_string()
                    }
                } else {
                    raw_label
                };
                if let Some(uri) = att.uri.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
                    let encoded = encode_room_attachment_uri(uri);
                    out.push('[');
                    out.push_str(&label);
                    out.push_str("](");
                    out.push_str(&encoded);
                    out.push(')');
                } else {
                    out.push_str(&label);
                }
                let next_needs_space = segments.get(seg_idx + 1).is_some_and(|next| match next {
                    UserMessageInlineSegment::Text(v) => {
                        v.chars().next().is_some_and(|ch| !ch.is_whitespace())
                    }
                    UserMessageInlineSegment::Attachment(_) => true,
                });
                if next_needs_space {
                    out.push(' ');
                }
            }
        }
    }
    out
}

fn is_room_attachment_link_target(target: &str) -> bool {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("vibex://")
        || lower.starts_with("mailto:")
    {
        return false;
    }
    lower.starts_with("file://")
        || lower.starts_with("data:image/")
        || trimmed.starts_with('/')
        || vibex_ui::markdown::is_windows_drive_path(trimmed)
}

/// Extracts persisted local/data-URI Markdown attachment links (`[label](uri)`)
/// from a Group Room user message back into `(clean_text, attachments)` with
/// exact UTF-16 `inline_text_offset`s. Works for both newly formatted inline
/// room messages and legacy newline-appended room attachment lines.
pub fn extract_room_user_message_attachments(raw_text: &str) -> (String, Vec<MessageAttachment>) {
    let bytes = raw_text.as_bytes();
    let mut matches: Vec<(usize, usize, String, String)> = Vec::new();
    let mut idx = 0usize;

    while idx < bytes.len() {
        if bytes[idx] == b'[' {
            let label_start = idx + 1;
            let mut cursor = label_start;
            let mut closed_bracket = None;
            while cursor < bytes.len() {
                match bytes[cursor] {
                    b']' => {
                        closed_bracket = Some(cursor);
                        break;
                    }
                    b'\n' | b'\r' | b'[' => break,
                    _ => cursor += 1,
                }
            }
            if let Some(rb) = closed_bracket
                && bytes.get(rb + 1) == Some(&b'(')
            {
                let url_start = rb + 2;
                let mut ucur = url_start;
                let mut closed_paren = None;
                while ucur < bytes.len() {
                    match bytes[ucur] {
                        b')' => {
                            closed_paren = Some(ucur);
                            break;
                        }
                        b'\n' | b'\r' => break,
                        _ => ucur += 1,
                    }
                }
                if let Some(rp) = closed_paren {
                    let label = raw_text[label_start..rb].to_string();
                    let target = raw_text[url_start..rp].trim().to_string();
                    if is_room_attachment_link_target(&target) {
                        matches.push((idx, rp + 1, label, target));
                        idx = rp + 1;
                        continue;
                    }
                }
            }
        }
        idx += 1;
    }

    if matches.is_empty() {
        return (raw_text.to_string(), Vec::new());
    }

    let mut clean = String::with_capacity(raw_text.len());
    let mut attachments = Vec::with_capacity(matches.len());
    let mut cursor = 0usize;

    for (m_idx, (start, end, label, target)) in matches.iter().enumerate() {
        let mut range_start = *start;
        let mut range_end = *end;

        // Strip one leading space (or a legacy trailing `\n` before attachment-only suffix).
        if range_start > cursor {
            if bytes[range_start - 1] == b' ' {
                range_start -= 1;
            } else if bytes[range_start - 1] == b'\n' {
                let rest_only_links_and_ws = {
                    let mut check_cursor = range_end;
                    let mut ok = true;
                    for (next_start, next_end, _, _) in &matches[m_idx + 1..] {
                        if !raw_text[check_cursor..*next_start].trim().is_empty() {
                            ok = false;
                            break;
                        }
                        check_cursor = *next_end;
                    }
                    ok && raw_text[check_cursor..].trim().is_empty()
                };
                if rest_only_links_and_ws {
                    range_start -= 1;
                }
            }
        }
        if bytes.get(range_end) == Some(&b' ') {
            range_end += 1;
        }

        if range_start > cursor {
            clean.push_str(&raw_text[cursor..range_start]);
        }
        let inline_offset = u32::try_from(clean.encode_utf16().count()).unwrap_or(u32::MAX);
        let decoded_uri = if target.to_ascii_lowercase().starts_with("data:") {
            target.clone()
        } else {
            decode_percent_escapes(target)
        };
        let mime_type = infer_mime_type_from_uri(&decoded_uri);
        attachments.push(MessageAttachment {
            label: label.clone(),
            mime_type,
            uri: Some(decoded_uri),
            inline_text_offset: Some(inline_offset),
        });

        let prev_non_ws = clean
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_whitespace());
        let next_non_ws = raw_text[range_end..]
            .chars()
            .next()
            .is_some_and(|c| !c.is_whitespace());
        if prev_non_ws && next_non_ws {
            clean.push(' ');
        }
        cursor = range_end;
    }

    if cursor < raw_text.len() {
        clean.push_str(&raw_text[cursor..]);
    }
    let trimmed = trim_message_preserving_inline_offsets(&clean, &mut attachments);
    (trimmed, attachments)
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
    build_user_message_document_with_attachments(body, &[], known, BotSpaceLocale::En)
}

/// Build a [`Document`] for a user message bubble with inline [`MessageAttachment`]
/// chips spliced at their exact UTF-16 `inline_text_offset` positions alongside
/// `@Bot`, `vibex://session/...`, slash commands, and file/image tokens.
pub fn build_user_message_document_with_attachments(
    body: &str,
    attachments: &[MessageAttachment],
    known: &[KnownInlineEntity],
    locale: BotSpaceLocale,
) -> Document {
    if attachments.is_empty() {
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
        return Document::new(blocks);
    }

    let segments = user_message_inline_segments(body, attachments);
    let mut blocks: Vec<Block> = Vec::new();
    let mut current_line: Vec<Inline> = Vec::new();

    let last_ends_non_ws = |inlines: &[Inline]| -> bool {
        match inlines.last() {
            Some(Inline::Text { text }) => text
                .chars()
                .next_back()
                .is_some_and(|ch| !ch.is_whitespace()),
            Some(Inline::Custom(_)) => true,
            _ => false,
        }
    };

    for (seg_idx, segment) in segments.iter().enumerate() {
        match segment {
            UserMessageInlineSegment::Text(value) => {
                if value.is_empty() {
                    continue;
                }
                let mut lines = value.split('\n').peekable();
                while let Some(line) = lines.next() {
                    if !line.is_empty() {
                        split_text_into_inlines(line, known, true, false, &mut current_line);
                    }
                    if lines.peek().is_some() {
                        if current_line.is_empty() {
                            current_line.push(Inline::Text {
                                text: String::new(),
                            });
                        }
                        blocks.push(Block::Paragraph {
                            content: std::mem::take(&mut current_line),
                            align: Default::default(),
                        });
                    }
                }
            }
            UserMessageInlineSegment::Attachment(att) => {
                if vibex_core::parse_ui_surface_quote_attachment(att).is_some()
                    && !body.trim().is_empty()
                {
                    continue;
                }
                if last_ends_non_ws(&current_line) {
                    current_line.push(Inline::Text {
                        text: " ".to_string(),
                    });
                }
                current_line.push(Inline::Custom(custom_node_for_attachment(att, locale)));
                let next_needs_space = segments.get(seg_idx + 1).is_some_and(|next| match next {
                    UserMessageInlineSegment::Text(v) => {
                        v.chars().next().is_some_and(|ch| !ch.is_whitespace())
                    }
                    UserMessageInlineSegment::Attachment(_) => true,
                });
                if next_needs_space {
                    current_line.push(Inline::Text {
                        text: " ".to_string(),
                    });
                }
            }
        }
    }

    if !current_line.is_empty() || blocks.is_empty() {
        if current_line.is_empty() {
            current_line.push(Inline::Text {
                text: String::new(),
            });
        }
        blocks.push(Block::Paragraph {
            content: current_line,
            align: Default::default(),
        });
    }

    Document::new(blocks)
}

fn transform_block(block: Block, known: &[KnownInlineEntity], streaming: bool) -> Block {
    match block {
        Block::CodeBlock(code) => {
            if let Some(meta) = crate::reply_cards::extract_reply_card_fence_meta(
                code.language.as_deref(),
                code.meta.as_deref(),
            ) {
                Block::Custom(crate::reply_cards::custom_node_for_reply_card(
                    meta, &code.code, streaming,
                ))
            } else {
                Block::CodeBlock(code)
            }
        }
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

/// Computes aspect-ratio-preserving display dimensions capped within the Bot
/// bubble image box so images never flash at `0px` or overflow narrow bubbles.
pub(crate) fn fit_bot_markdown_image_box(natural_w: f32, natural_h: f32) -> (f32, f32) {
    if !natural_w.is_finite() || !natural_h.is_finite() || natural_w <= 0.0 || natural_h <= 0.0 {
        return (
            BOT_MARKDOWN_IMAGE_FALLBACK_WIDTH_PX,
            BOT_MARKDOWN_IMAGE_FALLBACK_HEIGHT_PX,
        );
    }
    let scale = (BOT_MARKDOWN_IMAGE_MAX_WIDTH_PX / natural_w)
        .min(BOT_MARKDOWN_IMAGE_MAX_HEIGHT_PX / natural_h)
        .min(1.0);
    (
        (natural_w * scale).round().clamp(
            BOT_MARKDOWN_IMAGE_MIN_EDGE_PX,
            BOT_MARKDOWN_IMAGE_MAX_WIDTH_PX,
        ),
        (natural_h * scale).round().clamp(
            BOT_MARKDOWN_IMAGE_MIN_EDGE_PX,
            BOT_MARKDOWN_IMAGE_MAX_HEIGHT_PX,
        ),
    )
}

fn markdown_image_loadable_src(src: &str) -> Option<(ImageSrc, Option<String>)> {
    let trimmed = src.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(local_path) = markdown_image_local_path(trimmed) {
        return Some((ImageSrc::from(local_path.clone()), Some(local_path)));
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("data:image/")
        || lower.starts_with("https://")
        || lower.starts_with("http://")
    {
        return Some((ImageSrc::from(trimmed.to_string()), None));
    }
    None
}

fn markdown_image_fallback_label(img: &MarkdownImage) -> String {
    let alt = img.alt.trim();
    if !alt.is_empty() {
        return alt.to_string();
    }
    if let Some(local_path) = markdown_image_local_path(&img.src)
        && let Some(file_name) = std::path::Path::new(&local_path)
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::trim)
            .filter(|name| !name.is_empty())
    {
        return file_name.to_string();
    }
    "Image".to_string()
}

fn render_bot_markdown_image_fallback(label: String, theme: SpaceTheme) -> AnyElement {
    view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px(px(10.0))
        .py(px(6.0))
        .max_w(relative(1.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(theme.border_subtle)
        .bg(theme.surface_subtle)
        .child(
            svg(icons::image_frame())
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(theme.fg_muted),
        )
        .child(
            text(label)
                .text_size(px(12.5))
                .text_color(theme.fg_muted)
                .truncate(),
        )
        .into_element()
}

fn render_bot_markdown_image(img: &MarkdownImage, theme: SpaceTheme) -> AnyElement {
    let fallback_label = markdown_image_fallback_label(img);
    let Some((image_src, local_path)) = markdown_image_loadable_src(&img.src) else {
        return render_bot_markdown_image_fallback(fallback_label, theme);
    };

    let (initial_dims, needs_async_size) = match (img.width, img.height) {
        (Some(ImageLength::Points(w)), Some(ImageLength::Points(h))) if w.0 > 0.0 && h.0 > 0.0 => {
            (fit_bot_markdown_image_box(w.0, h.0), false)
        }
        _ => {
            if let Some(ref path) = local_path
                && let Some((nw, nh)) = crate::composer_extras::cached_local_image_dimensions(path)
            {
                (fit_bot_markdown_image_box(nw as f32, nh as f32), false)
            } else {
                (
                    (
                        BOT_MARKDOWN_IMAGE_FALLBACK_WIDTH_PX,
                        BOT_MARKDOWN_IMAGE_FALLBACK_HEIGHT_PX,
                    ),
                    true,
                )
            }
        }
    };

    let dims = signal(initial_dims);
    let failed = signal(false);

    if needs_async_size {
        let async_src = local_path.unwrap_or_else(|| img.src.trim().to_string());
        spawn(async move {
            if let Ok(size) = nsh_core::element::image_size(async_src).await {
                dims.set(fit_bot_markdown_image_box(
                    size.width.0 as f32,
                    size.height.0 as f32,
                ));
            }
        });
    }

    let alt_label = fallback_label.clone();
    let title_hint = img.title.clone();
    let hover_border = theme.border_strong;

    dynamic(move || {
        if failed.get() {
            return render_bot_markdown_image_fallback(fallback_label.clone(), theme);
        }
        view()
            .w(move || px(dims.get().0))
            .h(move || px(dims.get().1))
            .max_w(relative(1.0))
            .rounded(px(12.0))
            .overflow_hidden()
            .border_1()
            .border_color(theme.border_subtle)
            .bg(theme.surface_subtle)
            .cursor_pointer()
            .hover(move |s| s.border_color(hover_border))
            .child(
                image(image_src.clone())
                    .w_full()
                    .h_full()
                    .object_fit(ResizeMode::Contain)
                    .label(SharedString::from(alt_label.clone()))
                    .when_some(title_hint.clone(), |el, title| el.hint(title))
                    .on_error(move |_: &str| failed.set(true)),
            )
            .into_element()
    })
    .into_element()
}

fn handle_bot_markdown_image_press(img: &MarkdownImage, bridge: &Arc<BotSpaceBridge>) {
    let src = img.src.trim();
    if src.is_empty() {
        return;
    }
    if let Some(local_path) = markdown_image_local_path(src) {
        let label = markdown_image_fallback_label(img);
        let mime_type =
            infer_mime_type_from_uri(&local_path).or_else(|| Some("image/png".to_string()));
        bridge.send(BotSpaceCommand::PreviewAttachment(MessageAttachment {
            label,
            mime_type,
            uri: Some(local_path),
            inline_text_offset: None,
        }));
        return;
    }
    let lower = src.to_ascii_lowercase();
    if lower.starts_with("data:image/") {
        let label = markdown_image_fallback_label(img);
        let mime_type = infer_mime_type_from_uri(src).or_else(|| Some("image/png".to_string()));
        bridge.send(BotSpaceCommand::PreviewAttachment(MessageAttachment {
            label,
            mime_type,
            uri: Some(src.to_string()),
            inline_text_offset: None,
        }));
        return;
    }
    if lower.starts_with("https://") || lower.starts_with("http://") {
        bridge.send(BotSpaceCommand::OpenExternalUrl(src.to_string()));
    }
}

/// Renders compact Markdown content (used inside `Needs you` prompts/previews,
/// Bot Link visit records, collaboration cards, and Inspector item details) via
/// `nsh_base::text_view` with normalized autolinks and clickable external links.
pub(crate) fn render_compact_bot_markdown(
    markdown: &str,
    text_size_px: f32,
    line_height_px: f32,
    text_color: Hsla,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    let normalized = vibex_ui::markdown::normalize_emphasized_autolinks(markdown, false);
    text_view()
        .w_full()
        .min_w(px(0.0))
        .max_w(relative(1.0))
        .markdown(normalized)
        .options(MarkdownOptions::default())
        .selectable(false)
        .text_size(px(text_size_px))
        .line_height(px(line_height_px))
        .text_color(text_color)
        .on_link_press(move |ev: &TextViewLinkPressEvent| {
            bridge.send(BotSpaceCommand::OpenExternalUrl(ev.url.to_string()));
        })
}

/// Renders Bot Markdown (final or streaming) with interactive colored inline
/// reference tokens, inline ```` ```vibex-card <kind> ```` reply cards, bounded inline
/// image previews with click-to-lightbox support, and clickable external links.
pub fn render_bot_markdown_with_tokens(
    markdown: &str,
    streaming: bool,
    known: &[KnownInlineEntity],
    bots: &[BotTokenVisual],
    theme: SpaceTheme,
    appearance: &BotSpaceAppearance,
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
    let intelligent_ui_mode = appearance.intelligent_ui_mode;
    let locale = bridge.latest_snapshot().locale;
    let b_custom = bridge.clone();
    let b_image = bridge.clone();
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
            if node.name == crate::reply_cards::REPLY_CARD_CUSTOM_NODE {
                return crate::reply_cards::render_bot_reply_card_node(
                    node,
                    theme,
                    intelligent_ui_mode,
                    locale,
                    &b_custom,
                );
            }
            render_custom_inline_token(
                node,
                &bots_owned,
                theme.dark,
                theme.bot_bubble_bg,
                theme.fg,
                &b_custom,
            )
        })
        .render_image(
            move |item: &InContext<MarkdownImage, TextViewImageContext>| {
                render_bot_markdown_image(&item.0, theme)
            },
        )
        .on_image_press(move |img: &MarkdownImage| {
            handle_bot_markdown_image_press(img, &b_image);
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
    appearance: &BotSpaceAppearance,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    render_user_message_with_tokens_and_attachments(
        body,
        &[],
        known,
        bots,
        BotSpaceLocale::En,
        theme,
        appearance,
        bridge,
    )
}

/// Renders a user message bubble's body with interactive colored inline
/// reference tokens AND inline attachment chips spliced at their exact UTF-16
/// `inline_text_offset` positions.
#[allow(clippy::too_many_arguments)]
pub fn render_user_message_with_tokens_and_attachments(
    body: &str,
    attachments: &[MessageAttachment],
    known: &[KnownInlineEntity],
    bots: &[BotTokenVisual],
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    _appearance: &BotSpaceAppearance,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    let doc = build_user_message_document_with_attachments(body, attachments, known, locale);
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

/// Renders a right-aligned strip of rounded `64×64` image thumbnails above a
/// user message bubble (matching project-session UX). Clicking any thumbnail
/// dispatches [`BotSpaceCommand::PreviewAttachment`] to open the in-app image
/// preview lightbox. Returns `None` when no previewable image attachments exist.
pub fn render_user_message_thumbnail_strip(
    text: &str,
    attachments: &[MessageAttachment],
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> Option<AnyElement> {
    let mut tiles: Vec<AnyElement> = Vec::new();
    for att in user_message_attachments_in_display_order(text, attachments) {
        let Some(src) = attachment_preview_image_src(&att) else {
            continue;
        };
        let b_click = bridge.clone();
        let att_click = att.clone();
        let hover_border = theme.border_strong;
        tiles.push(
            button()
                .on_press(move || {
                    b_click.send(BotSpaceCommand::PreviewAttachment(att_click.clone()));
                })
                .size(px(USER_MESSAGE_ATTACHMENT_TILE_PX))
                .flex_shrink_0()
                .rounded(px(12.0))
                .overflow_hidden()
                .border_1()
                .border_color(theme.border_subtle)
                .bg(theme.surface_subtle)
                .cursor_pointer()
                .hover(move |s| s.border_color(hover_border))
                .child(
                    image(src)
                        .size(px(USER_MESSAGE_ATTACHMENT_TILE_PX))
                        .object_fit(ResizeMode::Cover),
                )
                .into_element(),
        );
    }
    if tiles.is_empty() {
        return None;
    }
    let mut row = view()
        .w_full()
        .min_w(px(0.0))
        .pb(px(USER_MESSAGE_ATTACHMENT_BUBBLE_GAP_PX))
        .flex_row()
        .flex_wrap()
        .justify_end()
        .gap(px(USER_MESSAGE_ATTACHMENT_GAP_PX));
    for tile in tiles {
        row = row.child(tile);
    }
    Some(row.into_element())
}

/// Returns `true` when `body` contains any inline reference token (`@Bot`,
/// `@Agent`, `@file`, `/command`, `$skill`, `[Pasted: ...]`, `vibex://...`)
/// that should render as an interactive inline pill in the pre-send queue tray.
pub fn queue_item_has_inline_tokens(body: &str, known: &[KnownInlineEntity]) -> bool {
    !scan_inline_tokens(body, &[], known, InlineScanOptions::USER_MESSAGE).is_empty()
}

/// Builds a compact single-paragraph [`Document`] for a pre-send queued message
/// with inline attachment chips at their exact `inline_text_offset` positions.
pub fn build_queue_item_document(
    body: &str,
    attachments: &[MessageAttachment],
    locale: BotSpaceLocale,
) -> Document {
    build_queue_item_document_with_tokens(body, attachments, &[], locale)
}

/// Builds a compact single-paragraph [`Document`] for a pre-send queued message
/// with inline attachment chips at their exact `inline_text_offset` positions,
/// interactive inline reference tokens (`@Bot`, `@file`, `/command`, etc.), and
/// preserved single-line breaks (`Inline::Break`) so multi-line drafts stay
/// faithful to the composer without inter-paragraph gaps.
pub fn build_queue_item_document_with_tokens(
    body: &str,
    attachments: &[MessageAttachment],
    known: &[KnownInlineEntity],
    locale: BotSpaceLocale,
) -> Document {
    let segments = user_message_inline_segments(body, attachments);
    let mut content: Vec<Inline> = Vec::new();

    let last_ends_non_ws = |inlines: &[Inline]| -> bool {
        match inlines.last() {
            Some(Inline::Text { text }) => text
                .chars()
                .next_back()
                .is_some_and(|ch| !ch.is_whitespace()),
            Some(Inline::Custom(_)) => true,
            _ => false,
        }
    };

    for (seg_idx, segment) in segments.iter().enumerate() {
        match segment {
            UserMessageInlineSegment::Text(value) => {
                if value.is_empty() {
                    continue;
                }
                let mut lines = value.split('\n').peekable();
                while let Some(line) = lines.next() {
                    if !line.is_empty() {
                        split_text_into_inlines(line, known, true, false, &mut content);
                    }
                    if lines.peek().is_some() {
                        content.push(Inline::Break);
                    }
                }
            }
            UserMessageInlineSegment::Attachment(att) => {
                if last_ends_non_ws(&content) {
                    content.push(Inline::Text {
                        text: " ".to_string(),
                    });
                }
                content.push(Inline::Custom(custom_node_for_attachment(att, locale)));
                let next_needs_space = segments.get(seg_idx + 1).is_some_and(|next| match next {
                    UserMessageInlineSegment::Text(v) => {
                        v.chars().next().is_some_and(|ch| !ch.is_whitespace())
                    }
                    UserMessageInlineSegment::Attachment(_) => true,
                });
                if next_needs_space {
                    content.push(Inline::Text {
                        text: " ".to_string(),
                    });
                }
            }
        }
    }

    if content.is_empty() {
        content.push(Inline::Text {
            text: String::new(),
        });
    }
    Document::new(vec![Block::Paragraph {
        content,
        align: Default::default(),
    }])
}

fn queue_token_tooltip_label(kind: InlineTokenKind, label: &str, locale: BotSpaceLocale) -> String {
    let verb = match kind {
        InlineTokenKind::Image => locale.tr("Preview image", "预览图片", "預覽圖片"),
        InlineTokenKind::File => locale.tr("Open attachment", "打开附件", "開啟附件"),
        InlineTokenKind::Agent => locale.tr("Agent", "智能体", "智能體"),
        InlineTokenKind::Bot => locale.tr("Open Bot", "打开 Bot", "開啟 Bot"),
        InlineTokenKind::Session => locale.tr("Open session", "打开会话", "開啟會話"),
        InlineTokenKind::Paste => locale.tr("Pasted block", "粘贴内容", "貼上內容"),
        InlineTokenKind::Command => locale.tr("Command", "命令", "指令"),
        InlineTokenKind::Skill => locale.tr("Skill", "技能", "技能"),
        InlineTokenKind::UiSurface => locale.tr("Reveal UI card", "定位卡片", "定位卡片"),
        InlineTokenKind::Task => locale.tr("Open task", "查看任务", "查看任務"),
    };
    format!("{verb}: {label}")
}

fn render_queue_inline_token(
    node: &CustomNode,
    bots: &[BotTokenVisual],
    surface_bg: Hsla,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: &Arc<BotSpaceBridge>,
) -> AnyElement {
    if let Some((kind, attachment)) = attachment_from_custom_node(node) {
        let raw_color = semantic_token_color(kind, theme.dark);
        let low_contrast = hsla_contrast_ratio(raw_color, surface_bg) < 3.2;
        let color = if low_contrast { theme.fg } else { raw_color };
        let (pill_bg, pill_hover_bg, pill_border, pill_hover_border) = if low_contrast {
            (
                with_alpha(theme.fg, 0.14),
                with_alpha(theme.fg, 0.22),
                with_alpha(theme.fg, 0.30),
                with_alpha(theme.fg, 0.48),
            )
        } else {
            (
                with_alpha(color, 0.14),
                with_alpha(color, 0.22),
                with_alpha(color, 0.32),
                with_alpha(color, 0.50),
            )
        };
        let label = attachment.label.clone();
        let is_img = kind == InlineTokenKind::Image;
        let actionable = attachment
            .uri
            .as_deref()
            .is_some_and(|u| !u.trim().is_empty());
        let leading_icon = svg(token_icon_src(kind))
            .size(px(12.5))
            .flex_shrink_0()
            .text_color(color);

        let mut pill = button()
            .max_w(px(QUEUE_ITEM_PILL_MAX_WIDTH_PX))
            .overflow_hidden()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .px(px(5.5))
            .py(px(1.0))
            .rounded(px(5.5))
            .border_1()
            .bg(pill_bg)
            .border_color(pill_border)
            .hover(move |s| s.bg(pill_hover_bg).border_color(pill_hover_border))
            .child(leading_icon)
            .child(
                text(label.clone())
                    .min_w(px(0.0))
                    .text_size(px(QUEUE_ITEM_PILL_TEXT_SIZE_PX))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color)
                    .truncate(),
            );
        if is_img && let Some(src) = attachment_preview_image_src(&attachment) {
            let (preview_w, preview_h) =
                crate::composer_extras::hover_preview_image_box_size(&attachment);
            pill = pill.tooltip(
                tooltip()
                    .placement(Placement::Top)
                    .align(Align::Start)
                    .delay(180.0)
                    .offset(Points(8.0))
                    .margin(Points(12.0))
                    .p(px(
                        crate::composer_extras::COMPOSER_IMAGE_HOVER_PREVIEW_PADDING,
                    ))
                    .rounded(px(12.0))
                    .bg(theme.surface_elevated)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_xl()
                    .child(
                        view()
                            .rounded(px(9.0))
                            .overflow_hidden()
                            .bg(theme.surface_subtle)
                            .child(
                                image(src)
                                    .w(px(preview_w))
                                    .h(px(preview_h))
                                    .object_fit(ResizeMode::Contain),
                            ),
                    ),
            );
        } else {
            let hint_text = queue_token_tooltip_label(kind, &label, locale);
            pill = pill.tooltip(
                tooltip()
                    .placement(Placement::Top)
                    .align(Align::Start)
                    .delay(250.0)
                    .offset(Points(6.0))
                    .margin(Points(12.0))
                    .px(px(8.0))
                    .py(px(4.5))
                    .rounded(px(8.0))
                    .bg(theme.surface_elevated)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_md()
                    .child(
                        text(hint_text)
                            .text_size(px(11.5))
                            .text_color(theme.fg_secondary),
                    ),
            );
        }
        if actionable {
            let b_click = bridge.clone();
            pill = pill.cursor_pointer().on_press(move || {
                b_click.send(BotSpaceCommand::PreviewAttachment(attachment.clone()));
            });
        }
        return pill.into_element();
    }

    let Some(token) = token_from_custom_node(node) else {
        return text(node.text.clone())
            .text_size(px(QUEUE_ITEM_TEXT_SIZE_PX))
            .into_element();
    };
    let bot_visual = resolve_bot_visual(&token, bots);
    let raw_color = resolved_token_color(&token, bot_visual, theme.dark);
    let low_contrast = hsla_contrast_ratio(raw_color, surface_bg) < 3.5;
    let color = if low_contrast { theme.fg } else { raw_color };
    let (pill_bg, pill_hover_bg, pill_border, pill_hover_border) = if low_contrast {
        (
            with_alpha(theme.fg, 0.14),
            with_alpha(theme.fg, 0.22),
            with_alpha(theme.fg, 0.30),
            with_alpha(theme.fg, 0.48),
        )
    } else {
        (
            with_alpha(color, 0.14),
            with_alpha(color, 0.22),
            with_alpha(color, 0.32),
            with_alpha(color, 0.50),
        )
    };
    let label = token.label.clone();
    let actionable = token.kind.is_actionable();
    let leading_icon: AnyElement = if let Some(visual) = bot_visual {
        bot_avatar_circle(
            &visual.avatar,
            BotExpressionState::Idle,
            15.0,
            theme.dark,
            false,
        )
        .into_element()
    } else {
        svg(token_icon_src(token.kind))
            .size(px(12.5))
            .flex_shrink_0()
            .text_color(color)
            .into_element()
    };

    let b_click = bridge.clone();
    let kind_str = token.kind.as_str().to_string();
    let target = token.target.clone();
    let raw = token.raw.clone();
    let hint_text = queue_token_tooltip_label(token.kind, &label, locale);

    let mut pill = button()
        .max_w(px(QUEUE_ITEM_PILL_MAX_WIDTH_PX))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .px(px(5.5))
        .py(px(1.0))
        .rounded(px(5.5))
        .border_1()
        .bg(pill_bg)
        .border_color(pill_border)
        .hover(move |s| s.bg(pill_hover_bg).border_color(pill_hover_border))
        .tooltip(
            tooltip()
                .placement(Placement::Top)
                .align(Align::Start)
                .delay(250.0)
                .offset(Points(6.0))
                .margin(Points(12.0))
                .px(px(8.0))
                .py(px(4.5))
                .rounded(px(8.0))
                .bg(theme.surface_elevated)
                .border_1()
                .border_color(theme.border)
                .shadow_md()
                .child(
                    text(hint_text)
                        .text_size(px(11.5))
                        .text_color(theme.fg_secondary),
                ),
        )
        .child(leading_icon)
        .child(
            text(label)
                .min_w(px(0.0))
                .text_size(px(QUEUE_ITEM_PILL_TEXT_SIZE_PX))
                .font_weight(FontWeight::MEDIUM)
                .text_color(color)
                .truncate(),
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

/// Renders a pre-send queued message row's body with inline image/file
/// placeholder chips at their exact `inline_text_offset` positions.
pub fn render_queue_item_inline_content(
    body: &str,
    attachments: &[MessageAttachment],
    surface_bg: Hsla,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    render_queue_item_inline_content_with_tokens(
        body,
        attachments,
        &[],
        &[],
        surface_bg,
        locale,
        theme,
        bridge,
    )
}

/// Renders a pre-send queued message row's body with inline image/file
/// attachment pills and `@Bot` / `@file` / `/command` reference pills flowing
/// inline inside a 3-line (`60px`) clipped preview matching the Bot composer.
#[allow(clippy::too_many_arguments)]
pub fn render_queue_item_inline_content_with_tokens(
    body: &str,
    attachments: &[MessageAttachment],
    known: &[KnownInlineEntity],
    bots: &[BotTokenVisual],
    surface_bg: Hsla,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    let doc = build_queue_item_document_with_tokens(body, attachments, known, locale);
    let bots_owned = Arc::new(bots.to_vec());
    let b_custom = bridge.clone();
    let b_link = bridge;

    let text_el = text_view()
        .min_w(px(0.0))
        .max_w(relative(1.0))
        .document(Some(doc))
        .selectable(false)
        .text_size(px(QUEUE_ITEM_TEXT_SIZE_PX))
        .line_height(px(QUEUE_ITEM_LINE_HEIGHT_PX))
        .text_color(theme.fg)
        .render_custom(move |node: &CustomNode| {
            render_queue_inline_token(node, &bots_owned, surface_bg, locale, theme, &b_custom)
        })
        .on_link_press(move |ev: &TextViewLinkPressEvent| {
            b_link.send(BotSpaceCommand::OpenExternalUrl(ev.url.to_string()));
        });

    view()
        .flex_1()
        .min_w(px(0.0))
        .max_h(px(QUEUE_ITEM_MAX_HEIGHT_PX))
        .overflow_hidden()
        .child(text_el)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img_att(label: &str, uri: &str, offset: Option<u32>) -> MessageAttachment {
        MessageAttachment {
            label: label.to_string(),
            mime_type: Some("image/png".to_string()),
            uri: Some(uri.to_string()),
            inline_text_offset: offset,
        }
    }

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

    #[test]
    fn user_message_document_with_attachments_places_image_chips_at_exact_utf16_offsets() {
        // "请看 " (2 CJK + 1 space) with emoji "🎉" (2 UTF-16 code units)
        let body = "请看🎉 这里";
        let emoji_end_utf16 = "请看🎉".encode_utf16().count() as u32;
        assert_eq!(emoji_end_utf16, 4);
        let att = img_att(
            "粘贴的图片.png",
            "file:///tmp/shot.png",
            Some(emoji_end_utf16),
        );
        let doc = build_user_message_document_with_attachments(
            body,
            std::slice::from_ref(&att),
            &[],
            BotSpaceLocale::ZhCn,
        );
        let Block::Paragraph { content, .. } = &doc.blocks[0] else {
            panic!("expected paragraph");
        };
        assert_eq!(inlines_plain_text(content), "请看🎉 粘贴的图片.png 这里");
        let custom_atts: Vec<_> = content
            .iter()
            .filter_map(|i| match i {
                Inline::Custom(node) => attachment_from_custom_node(node),
                _ => None,
            })
            .collect();
        assert_eq!(custom_atts.len(), 1);
        assert_eq!(custom_atts[0].0, InlineTokenKind::Image);
        assert_eq!(custom_atts[0].1.label, "粘贴的图片.png");
        assert_eq!(
            custom_atts[0].1.uri.as_deref(),
            Some("file:///tmp/shot.png")
        );
    }

    #[test]
    fn user_message_document_handles_image_only_message() {
        let att = img_att("粘贴的图片.png", "file:///home/u/pic.png", Some(0));
        let doc =
            build_user_message_document_with_attachments("", &[att], &[], BotSpaceLocale::ZhCn);
        let Block::Paragraph { content, .. } = &doc.blocks[0] else {
            panic!("expected paragraph");
        };
        let custom_atts: Vec<_> = content
            .iter()
            .filter_map(|i| match i {
                Inline::Custom(node) => attachment_from_custom_node(node),
                _ => None,
            })
            .collect();
        assert_eq!(custom_atts.len(), 1);
        assert_eq!(custom_atts[0].0, InlineTokenKind::Image);
        assert_eq!(custom_atts[0].1.label, "粘贴的图片.png");
    }

    #[test]
    fn room_message_format_and_extract_round_trips_inline_positions_and_special_chars() {
        let att1 = img_att(
            "粘贴的图片.png",
            "file:///home/user/My Shots/pic (1).png",
            Some(2),
        );
        let att2 = img_att("second.jpg", "file:///home/user/second.jpg", Some(6));
        let formatted = format_room_message_with_attachments("看看 和对比 吧", &[att1, att2]);
        assert_eq!(
            formatted,
            "看看 [粘贴的图片.png](file:///home/user/My%20Shots/pic%20%281%29.png) 和对比 [second.jpg](file:///home/user/second.jpg) 吧"
        );

        let (clean, extracted) = extract_room_user_message_attachments(&formatted);
        assert_eq!(clean, "看看 和对比 吧");
        assert_eq!(extracted.len(), 2);
        assert_eq!(extracted[0].label, "粘贴的图片.png");
        assert_eq!(
            extracted[0].uri.as_deref(),
            Some("file:///home/user/My Shots/pic (1).png")
        );
        assert_eq!(extracted[0].mime_type.as_deref(), Some("image/png"));
        assert_eq!(extracted[0].inline_text_offset, Some(2));
        assert_eq!(extracted[1].label, "second.jpg");
        assert_eq!(extracted[1].mime_type.as_deref(), Some("image/jpeg"));
        assert_eq!(extracted[1].inline_text_offset, Some(6));

        let segments = user_message_inline_segments(&clean, &extracted);
        assert_eq!(segments.len(), 5);
        assert_eq!(
            segments[0],
            UserMessageInlineSegment::Text("看看".to_string())
        );
        assert!(matches!(
            segments[1],
            UserMessageInlineSegment::Attachment(_)
        ));
        assert_eq!(
            segments[2],
            UserMessageInlineSegment::Text("和对比".to_string())
        );
        assert!(matches!(
            segments[3],
            UserMessageInlineSegment::Attachment(_)
        ));
        assert_eq!(
            segments[4],
            UserMessageInlineSegment::Text("吧".to_string())
        );
    }

    #[test]
    fn extract_room_user_message_attachments_handles_legacy_newline_and_ignores_web_links() {
        let legacy = "看看 [Docs](https://example.com) 的截图\n[shot.png](file:///home/u/shot.png)";
        let (clean, extracted) = extract_room_user_message_attachments(legacy);
        assert_eq!(clean, "看看 [Docs](https://example.com) 的截图");
        assert_eq!(extracted.len(), 1);
        assert_eq!(extracted[0].label, "shot.png");
        assert_eq!(extracted[0].uri.as_deref(), Some("file:///home/u/shot.png"));
        assert_eq!(
            extracted[0].inline_text_offset,
            Some(clean.encode_utf16().count() as u32)
        );
    }

    #[test]
    fn queue_item_document_renders_inline_image_chips_at_exact_offsets() {
        let att = img_att("粘贴的图片.png", "file:///a/b.png", Some(4));
        let doc = build_queue_item_document("Look here", &[att], BotSpaceLocale::En);
        let Block::Paragraph { content, .. } = &doc.blocks[0] else {
            panic!("expected paragraph");
        };
        assert_eq!(inlines_plain_text(content), "Look 粘贴的图片.png here");
        let custom_atts: Vec<_> = content
            .iter()
            .filter_map(|i| match i {
                Inline::Custom(node) => attachment_from_custom_node(node),
                _ => None,
            })
            .collect();
        assert_eq!(custom_atts.len(), 1);
        assert_eq!(custom_atts[0].0, InlineTokenKind::Image);
        assert_eq!(custom_atts[0].1.label, "粘贴的图片.png");
    }

    #[test]
    fn queue_item_document_with_tokens_preserves_breaks_and_annotates_mentions() {
        let known = vec![KnownInlineEntity::bot("架构师", "bot_arch")];
        let body = "请 @架构师 看下\n@src/main.rs 这里";
        let att = img_att("粘贴的图片.png", "file:///a/b.png", Some(10));
        let doc = build_queue_item_document_with_tokens(
            body,
            std::slice::from_ref(&att),
            &known,
            BotSpaceLocale::ZhCn,
        );
        let Block::Paragraph { content, .. } = &doc.blocks[0] else {
            panic!("expected single paragraph with inline breaks");
        };
        assert!(
            content.iter().any(|inline| matches!(inline, Inline::Break)),
            "explicit newlines should remain Inline::Break inside the queue preview"
        );
        let kinds: Vec<InlineTokenKind> = content
            .iter()
            .filter_map(|inline| match inline {
                Inline::Custom(node) => attachment_from_custom_node(node)
                    .map(|(k, _)| k)
                    .or_else(|| token_from_custom_node(node).map(|t| t.kind)),
                _ => None,
            })
            .collect();
        assert_eq!(
            kinds,
            vec![
                InlineTokenKind::Bot,
                InlineTokenKind::Image,
                InlineTokenKind::File
            ]
        );
        assert!(queue_item_has_inline_tokens(body, &known));
        assert!(!queue_item_has_inline_tokens("plain message", &known));
    }

    #[test]
    fn attachment_preview_image_src_normalizes_file_uri_with_spaces_and_hash() {
        let att = img_att("shot #1.png", "file:///home/u/my%20shot%20#1.png", None);
        let src = attachment_preview_image_src(&att).expect("should resolve image src");
        assert_eq!(src, ImageSrc::from("/home/u/my shot #1.png"));

        let encoded_hash = img_att("shot #1.png", "file:///home/u/my%20shot%20%231.png", None);
        assert_eq!(
            attachment_preview_image_src(&encoded_hash),
            Some(ImageSrc::from("/home/u/my shot #1.png"))
        );

        let localhost_posix = img_att(
            "shot #1.png",
            "file://localhost/home/u/my%20shot%20%231.png",
            None,
        );
        assert_eq!(
            attachment_preview_image_src(&localhost_posix),
            Some(ImageSrc::from("/home/u/my shot #1.png"))
        );

        let win_uri = img_att(
            "shot #1.png",
            "file:///C:/Users/Alice/my%20shot%20%231.png",
            None,
        );
        assert_eq!(
            attachment_preview_image_src(&win_uri),
            Some(ImageSrc::from("C:/Users/Alice/my shot #1.png"))
        );

        let win_localhost = img_att(
            "shot.png",
            "file://localhost/C:/Users/Alice/my%20shot.png",
            None,
        );
        assert_eq!(
            attachment_preview_image_src(&win_localhost),
            Some(ImageSrc::from("C:/Users/Alice/my shot.png"))
        );

        let win_two_slash = img_att("shot.png", "file://C:/Users/Alice/my%20shot.png", None);
        assert_eq!(
            attachment_preview_image_src(&win_two_slash),
            Some(ImageSrc::from("C:/Users/Alice/my shot.png"))
        );

        let data_att = img_att("inline.png", "data:image/png;base64,AAAA", None);
        let data_src = attachment_preview_image_src(&data_att).expect("should resolve data src");
        assert_eq!(data_src, ImageSrc::from("data:image/png;base64,AAAA"));

        let file_att = MessageAttachment {
            label: "notes.txt".to_string(),
            mime_type: Some("text/plain".to_string()),
            uri: Some("file:///home/u/notes.txt".to_string()),
            inline_text_offset: None,
        };
        assert!(attachment_preview_image_src(&file_att).is_none());
    }

    #[test]
    fn referenced_inline_context_ignores_unreferenced_churn_and_preserves_referenced_entities() {
        use vibex_core::{
            AgentId, AgentSessionSafety, AgentSessionState, BotAutonomyPreset, BotExecutionPolicy,
            BotId, BotLookAroundConfig, BotMemoryConfig, BotRecord, BotReplyStyle,
            RuntimeAgentSummary, SessionRuntimeOptionCatalog, SessionToolSettings, VibexSessionId,
            WorkspaceId,
        };

        use crate::bridge::BotMentionSessionChoice;

        fn make_status(id: BotId, name: &str, color: BotAvatarColor) -> BotStatusSnapshot {
            let avatar = BotAvatar {
                tile_color: color,
                ..Default::default()
            };
            BotStatusSnapshot {
                bot: BotRecord {
                    id,
                    slug: name.to_lowercase(),
                    name: name.to_string(),
                    description: String::new(),
                    backing_kind: Default::default(),
                    cloud_assistant_account_id: None,
                    template_id: None,
                    avatar,
                    reply_style: BotReplyStyle::default(),
                    soul: String::new(),
                    soul_sha256: String::new(),
                    paused: false,
                    first_look_completed: true,
                    default_runtime: None,
                    autonomy_preset: BotAutonomyPreset::default(),
                    safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                    tools: SessionToolSettings::default(),
                    execution_policy: BotExecutionPolicy::default(),
                    allowed_project_ids: Vec::new(),
                    skill_project_ids: Vec::new(),
                    home_workspace_id: WorkspaceId::new(),
                    home_session_id: None,
                    accepted_offers: Vec::new(),
                    memory_config: BotMemoryConfig::default(),
                    look_around: BotLookAroundConfig::default(),
                    peer_link_preset: Default::default(),
                    created_at_ms: 1_000,
                    updated_at_ms: 1_000,
                    archived_at_ms: None,
                },
                expression: BotExpressionState::Idle,
                active_workers: Vec::new(),
                needs_you: Vec::new(),
                pending_waits: Vec::new(),
                open_items: Vec::new(),
                unread_count: 0,
                first_look: None,
                authority_host_label: "local".into(),
                is_headless_server: false,
                quota_resume_at_ms: None,
                pending_offers: Vec::new(),
                managed_sessions: Vec::new(),
            }
        }

        let bot_ref = BotId::parse("bot_ref").unwrap();
        let bot_other = BotId::parse("bot_other").unwrap();
        let sess_ref = VibexSessionId::parse("session_ref").unwrap();
        let sess_w1 = VibexSessionId::parse("session_w1").unwrap();
        let sess_w2 = VibexSessionId::parse("session_w2").unwrap();
        let claude_id = AgentId::parse("claude").unwrap();
        let codex_id = AgentId::parse("codex").unwrap();

        let mut snap = BotSpaceSnapshot {
            statuses: vec![
                make_status(bot_ref.clone(), "Alpha", BotAvatarColor::Sky),
                make_status(bot_other.clone(), "UnrelatedBot", BotAvatarColor::Coral),
            ],
            mention_sessions: vec![
                BotMentionSessionChoice {
                    id: sess_w1.clone(),
                    title: "Worker One".into(),
                    project_name: "vibex".into(),
                    state: AgentSessionState::Running,
                    updated_at_ms: 5_000,
                },
                BotMentionSessionChoice {
                    id: sess_ref.clone(),
                    title: "Deploy Check".into(),
                    project_name: "vibex".into(),
                    state: AgentSessionState::Idle,
                    updated_at_ms: 4_000,
                },
                BotMentionSessionChoice {
                    id: sess_w2.clone(),
                    title: "Worker Two".into(),
                    project_name: "vibex".into(),
                    state: AgentSessionState::Running,
                    updated_at_ms: 3_000,
                },
            ]
            .into(),
            runtime_catalog: Some(std::sync::Arc::new(SessionRuntimeOptionCatalog {
                revision: 1,
                agents: vec![
                    RuntimeAgentSummary {
                        agent_id: claude_id.clone(),
                        label: "Claude Code".into(),
                    },
                    RuntimeAgentSummary {
                        agent_id: codex_id.clone(),
                        label: "Codex".into(),
                    },
                ],
                auth_sources: Vec::new(),
                options: Vec::new(),
            })),
            ..Default::default()
        };

        let texts = [
            "Ask @alpha and @codex to inspect vibex://session/session_ref",
            "Plain follow-up text",
        ];
        let (known_base, visuals_base) = build_referenced_inline_context(&snap, texts);

        assert_eq!(known_base.len(), 3);
        assert!(
            known_base
                .iter()
                .any(|e| e.kind == InlineTokenKind::Bot && e.target == "vibex://bot/bot_ref")
        );
        assert!(
            known_base
                .iter()
                .any(|e| e.kind == InlineTokenKind::Agent && e.target == "vibex://agent/codex")
        );
        assert!(known_base.iter().any(|e| {
            e.kind == InlineTokenKind::Session
                && e.target == "vibex://session/session_ref"
                && e.name == "Deploy Check"
        }));
        assert_eq!(visuals_base.len(), 1);
        assert_eq!(visuals_base[0].id, "bot_ref");

        // Reorder mention_sessions, swap statuses, rename/remove/add unreferenced sessions & bots.
        snap.mention_sessions.swap(0, 2);
        snap.mention_sessions[0].title = "Worker Two Renamed".into();
        snap.mention_sessions.push(BotMentionSessionChoice {
            id: VibexSessionId::parse("session_w3").unwrap(),
            title: "Plain follow-up text".into(),
            project_name: "vibex".into(),
            state: AgentSessionState::Running,
            updated_at_ms: 9_999,
        });
        snap.statuses.swap(0, 1);
        snap.statuses[0].bot.name = "UnrelatedRenamed".into();
        snap.statuses[0].bot.avatar.tile_color = BotAvatarColor::Amber;
        std::sync::Arc::make_mut(snap.runtime_catalog.as_mut().unwrap()).agents[0].label =
            "Claude Renamed".into();

        let (known_after_churn, visuals_after_churn) =
            build_referenced_inline_context(&snap, texts);
        assert_eq!(known_base, known_after_churn);
        assert_eq!(visuals_base, visuals_after_churn);

        // Updating referenced session title, referenced bot color, or referenced agent label MUST update.
        snap.mention_sessions
            .iter_mut()
            .find(|s| s.id == sess_ref)
            .unwrap()
            .title = "Deploy Check v2".into();
        let (known_after_sess_rename, _) = build_referenced_inline_context(&snap, texts);
        assert_ne!(known_after_churn, known_after_sess_rename);
        assert!(known_after_sess_rename.iter().any(|e| {
            e.kind == InlineTokenKind::Session
                && e.target == "vibex://session/session_ref"
                && e.name == "Deploy Check v2"
        }));

        snap.statuses
            .iter_mut()
            .find(|s| s.bot.id == bot_ref)
            .unwrap()
            .bot
            .avatar
            .tile_color = BotAvatarColor::Emerald;
        let (known_after_bot_color, visuals_after_bot_color) =
            build_referenced_inline_context(&snap, texts);
        assert_ne!(known_after_sess_rename, known_after_bot_color);
        assert_ne!(visuals_after_churn, visuals_after_bot_color);
        assert_eq!(
            visuals_after_bot_color[0].avatar.tile_color,
            BotAvatarColor::Emerald
        );

        // Bot precedence over Agent with identical name, plus word-bounded bare bot matching.
        let bot_codex = BotId::parse("bot_codex").unwrap();
        let bot_ai = BotId::parse("bot_ai").unwrap();
        snap.statuses
            .push(make_status(bot_codex.clone(), "Codex", BotAvatarColor::Sky));
        snap.statuses
            .push(make_status(bot_ai, "AI", BotAvatarColor::Coral));
        let (same_name_known, _) =
            build_referenced_inline_context(&snap, ["Ask @Codex to check main branch"]);
        let bot_pos = same_name_known
            .iter()
            .position(|e| e.kind == InlineTokenKind::Bot && e.name == "Codex")
            .expect("Codex Bot must be included");
        let agent_pos = same_name_known
            .iter()
            .position(|e| e.kind == InlineTokenKind::Agent && e.name == "Codex")
            .expect("Codex Agent must be included");
        assert!(
            bot_pos < agent_pos,
            "Bot must sort ahead of same-named Agent so @Codex resolves to the Bot"
        );
        assert!(
            !same_name_known.iter().any(|e| e.name == "AI"),
            "short bare Bot name 'AI' must not substring-match 'main'"
        );
    }

    #[test]
    fn inline_bot_token_renders_synchronous_canvas_avatar_without_deferred_image() {
        use std::sync::Arc;

        use nsh_core::{
            AttributedText, Core, MountItem, Points, Size, TextEngine, TextLayout, ViewKind,
            element::{IntoElement, Root, component},
        };
        use vibex_core::{BotAvatar, BotAvatarColor, BotId};
        use vibex_ui::inline_token::{InlineTokenKind, KnownInlineEntity};

        use crate::{
            bridge::{BotSpaceAppearance, BotSpaceBridge, BotSpaceSnapshot},
            theme::SpaceTheme,
        };

        #[derive(Default)]
        struct NoopTextEngine;

        impl TextEngine for NoopTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, _: Option<Points>) -> Size<Points> {
                Size {
                    width: Points(chars as f32 * 8.0),
                    height: Points(16.0),
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        #[component]
        fn InlineTokenCanvasRoot() -> impl IntoElement {
            let bot_id = BotId::parse("bot_inline_sync").unwrap();
            let snap = BotSpaceSnapshot::default();
            let theme = SpaceTheme::from_snapshot(&snap);
            let (bridge, _rx) = BotSpaceBridge::new(snap);
            let known = vec![KnownInlineEntity {
                kind: InlineTokenKind::Bot,
                name: "Nova".into(),
                target: bot_id.as_str().to_string(),
                agent_identity: None,
            }];
            let visuals = vec![super::BotTokenVisual {
                id: bot_id.as_str().to_string(),
                name: "Nova".into(),
                avatar: BotAvatar {
                    tile_color: BotAvatarColor::Indigo,
                    ..BotAvatar::default()
                },
            }];
            super::render_bot_markdown_with_tokens(
                "Ask @Nova to inspect this",
                true,
                &known,
                &visuals,
                theme,
                &BotSpaceAppearance::default(),
                bridge,
            )
            .into_element()
        }

        let mut core = Core::new(
            NoopTextEngine,
            Size {
                width: Points(480.0),
                height: Points(120.0),
            },
        );
        let root = Root::new::<InlineTokenCanvasRoot>(|| ());
        core.mount_root(&root);

        let mut canvas_count = 0usize;
        let mut image_count = 0usize;
        for _ in 0..6 {
            let Some(batch) = core.commit() else {
                break;
            };
            for item in batch.items {
                if let MountItem::Create { kind, .. } = item {
                    match kind {
                        ViewKind::Canvas => canvas_count += 1,
                        ViewKind::Image => image_count += 1,
                        _ => {}
                    }
                }
            }
        }

        assert!(
            canvas_count >= 1,
            "inline @Bot pill should mount a synchronous Canvas avatar"
        );
        assert_eq!(
            image_count, 0,
            "inline @Bot pill must not mount a deferred ViewKind::Image SVG"
        );
    }

    #[test]
    fn bot_markdown_transforms_and_mounts_inline_ui_reply_cards() {
        use std::sync::Arc;

        use nsh_core::{
            AttributedText, Core, Points, Size, TextEngine, TextLayout,
            element::{IntoElement, Root, component},
        };

        use crate::{
            bridge::{BotSpaceAppearance, BotSpaceBridge, BotSpaceSnapshot},
            theme::SpaceTheme,
        };

        let sample = concat!(
            "顺便说明一下：\n\n",
            "```vibex-card status\n",
            "title: PR #145 合入与边角修复进度\n",
            "| Item | Status | Detail |\n",
            "| --- | --- | --- |\n",
            "| 核对分支 | done | 无冲突 |\n",
            "| 合入主分支 | doing | 正在合入 |\n",
            "| 跑检查 | todo | 待执行 |\n",
            "```\n\n",
            "完成后我来汇报。"
        );

        let parsed = Parser::new()
            .options(MarkdownOptions::default())
            .markdown(sample);
        let transformed = transform_document_inline_tokens(parsed, &[], false);
        assert!(
            transformed.blocks.iter().any(|block| matches!(
                block,
                Block::Custom(node) if node.name == crate::reply_cards::REPLY_CARD_CUSTOM_NODE
            )),
            "expected ```vibex-card status fence to become a vibex-reply-card CustomNode block"
        );
        assert!(
            !transformed
                .blocks
                .iter()
                .any(|block| matches!(block, Block::CodeBlock(_))),
            "vibex-card fence must not fall back to a plain CodeBlock"
        );

        #[derive(Default)]
        struct NoopTextEngine;

        impl TextEngine for NoopTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, _: Option<Points>) -> Size<Points> {
                Size {
                    width: Points(chars as f32 * 8.0),
                    height: Points(16.0),
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        #[component]
        fn ReplyCardMountRoot() -> impl IntoElement {
            provide_context(crate::reply_cards::BotReplyCardStore::new());
            let snap = BotSpaceSnapshot::default();
            let theme = SpaceTheme::from_snapshot(&snap);
            let (bridge, _rx) = BotSpaceBridge::new(snap);
            super::render_bot_markdown_with_tokens(
                "```vibex-card status\ntitle: PR #145 进度\n| Item | Status | Detail |\n| --- | --- | --- |\n| 核对分支 | done | 无冲突 |\n| 合并 | doing | 进行中 |\n```",
                false,
                &[],
                &[],
                theme,
                &BotSpaceAppearance::default(),
                bridge,
            )
            .into_element()
        }

        let mut core = Core::new(
            NoopTextEngine,
            Size {
                width: Points(560.0),
                height: Points(400.0),
            },
        );
        let root = Root::new::<ReplyCardMountRoot>(|| ());
        core.mount_root(&root);
        let batch = core
            .commit()
            .expect("initial mount should produce a commit batch");
        assert!(!batch.items.is_empty());
    }

    #[test]
    fn bot_markdown_image_box_preserves_aspect_ratio_and_bounds() {
        assert_eq!(fit_bot_markdown_image_box(512.0, 512.0), (280.0, 280.0));
        assert_eq!(fit_bot_markdown_image_box(1200.0, 800.0), (320.0, 213.0));
        assert_eq!(fit_bot_markdown_image_box(800.0, 1200.0), (187.0, 280.0));
        assert_eq!(fit_bot_markdown_image_box(64.0, 64.0), (64.0, 64.0));
        assert_eq!(fit_bot_markdown_image_box(1000.0, 40.0), (320.0, 56.0));
        assert_eq!(fit_bot_markdown_image_box(0.0, 0.0), (240.0, 180.0));
        assert_eq!(fit_bot_markdown_image_box(f32::NAN, 100.0), (240.0, 180.0));
    }

    #[test]
    fn bot_markdown_renders_local_file_uri_image_and_routes_press_commands() {
        use std::cell::RefCell;
        use std::sync::Arc;

        use nsh_core::{
            AttributedText, Core, MountItem, Points, Size, TextEngine, TextLayout, ViewKind,
            element::{IntoElement, Root, component},
        };

        use crate::{
            bridge::{BotSpaceAppearance, BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot},
            theme::SpaceTheme,
        };

        assert_eq!(
            markdown_image_local_path(
                "file:///home/u/my%20images/peatboy%20%231%20%E5%A4%B4%E5%83%8F.webp"
            )
            .as_deref(),
            Some("/home/u/my images/peatboy #1 头像.webp")
        );
        assert_eq!(
            markdown_image_local_path("https://example.com/a.webp"),
            None
        );
        assert_eq!(
            markdown_image_local_path("data:image/png;base64,AAAA"),
            None
        );

        let base_tmp = std::env::var_os("TMPDIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let probe_path = base_tmp.join(format!(
            "vibex-bot-md-image-test-{}.png",
            std::process::id()
        ));
        // Minimal valid 2x2 PNG header (IHDR width=2, height=2).
        let png_bytes: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x08, 0x02, 0x00, 0x00,
            0x00, 0xFD, 0xD4, 0x9A, 0x73,
        ];
        std::fs::write(&probe_path, png_bytes).unwrap();
        let file_uri = format!("file://{}", probe_path.to_string_lossy());
        let markdown = format!("PeatBoy 头像\n\n![PeatBoy 头像](<{file_uri}>)");

        thread_local! {
            static TEST_MD: RefCell<String> = const { RefCell::new(String::new()) };
        }
        TEST_MD.with(|cell| *cell.borrow_mut() = markdown.clone());

        #[derive(Default)]
        struct NoopTextEngine;

        impl TextEngine for NoopTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, _: Option<Points>) -> Size<Points> {
                Size {
                    width: Points(chars as f32 * 8.0),
                    height: Points(16.0),
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        #[component]
        fn MarkdownImageRoot() -> impl IntoElement {
            let md = TEST_MD.with(|cell| cell.borrow().clone());
            let snap = BotSpaceSnapshot::default();
            let theme = SpaceTheme::from_snapshot(&snap);
            let (bridge, _rx) = BotSpaceBridge::new(snap);
            super::render_bot_markdown_with_tokens(
                &md,
                false,
                &[],
                &[],
                theme,
                &BotSpaceAppearance::default(),
                bridge,
            )
            .into_element()
        }

        let mut core = Core::new(
            NoopTextEngine,
            Size {
                width: Points(480.0),
                height: Points(360.0),
            },
        );
        let root = Root::new::<MarkdownImageRoot>(|| ());
        core.mount_root(&root);

        let mut image_count = 0usize;
        for _ in 0..6 {
            let Some(batch) = core.commit() else {
                break;
            };
            for item in batch.items {
                if let MountItem::Create {
                    kind: ViewKind::Image,
                    ..
                } = item
                {
                    image_count += 1;
                }
            }
        }
        let _ = std::fs::remove_file(&probe_path);

        assert!(
            image_count >= 1,
            "Markdown local file:// image must mount a native ViewKind::Image inside Bot bubbles"
        );

        // Press handler routes local / data URIs to PreviewAttachment and HTTPS to OpenExternalUrl.
        let (bridge, mut rx) = BotSpaceBridge::new(BotSpaceSnapshot::default());
        let mut local_img = MarkdownImage::new(file_uri);
        local_img.alt = "PeatBoy 头像".to_string();
        handle_bot_markdown_image_press(&local_img, &bridge);
        match rx.try_recv().expect("expected PreviewAttachment command") {
            BotSpaceCommand::PreviewAttachment(att) => {
                assert_eq!(att.label, "PeatBoy 头像");
                assert_eq!(att.mime_type.as_deref(), Some("image/png"));
                assert_eq!(
                    att.uri.as_deref(),
                    Some(probe_path.to_string_lossy().as_ref())
                );
            }
            other => panic!("unexpected command for local image press: {other:?}"),
        }

        let https_img = MarkdownImage::new("https://cdn.example.com/avatar.webp");
        handle_bot_markdown_image_press(&https_img, &bridge);
        match rx.try_recv().expect("expected OpenExternalUrl command") {
            BotSpaceCommand::OpenExternalUrl(url) => {
                assert_eq!(url, "https://cdn.example.com/avatar.webp");
            }
            other => panic!("unexpected command for https image press: {other:?}"),
        }
    }
}
