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

/// Resolved foreground color for an inline token, matching a Bot token's text
/// to its mascot avatar's primary body color when available.
pub fn resolved_token_color(kind: InlineTokenKind, bot_primary_rgb: Option<(u8, u8, u8)>) -> Hsla {
    if kind == InlineTokenKind::Bot
        && let Some(rgb) = bot_primary_rgb
    {
        return adapt_bot_color_for_surface(rgb, dark());
    }
    token_color(kind)
}

/// Extracts the primary body RGB color from a rendered Bot avatar SVG.
///
/// Volumetric silhouette avatars emit body slices as `<path ... fill="#RRGGBB" ... fill-rule="..."/>`
/// (or a `url(#id)` slice gradient) ahead of eye paths; emoji badge avatars carry
/// their semantic color on `<circle ... stroke="#RRGGBB" .../>`.
pub fn extract_bot_avatar_primary_rgb(svg_markup: &str) -> Option<(u8, u8, u8)> {
    let trimmed = svg_markup.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 1. Primary volumetric body slice (`<path ... fill-rule="..."/>`).
    for tag in svg_tags(trimmed) {
        if tag_name(tag) == Some("path")
            && extract_svg_attr(tag, "fill-rule").is_some()
            && let Some(fill) = extract_svg_attr(tag, "fill")
        {
            if let Some(rgb) = parse_hex_rgb(fill) {
                return Some(rgb);
            }
            if let Some(grad_id) = parse_url_ref_id(fill)
                && let Some(rgb) = extract_gradient_stop_rgb(trimmed, grad_id)
            {
                return Some(rgb);
            }
        }
    }

    // 2. Emoji avatar badge (`<circle ... stroke="#RRGGBB" .../>`).
    for tag in svg_tags(trimmed) {
        if tag_name(tag) == Some("circle")
            && let Some(stroke) = extract_svg_attr(tag, "stroke")
            && let Some(rgb) = parse_hex_rgb(stroke)
        {
            return Some(rgb);
        }
    }

    // 3. Generic fallback: first filled shape tag with an explicit hex fill.
    for tag in svg_tags(trimmed) {
        if matches!(
            tag_name(tag),
            Some("path" | "circle" | "rect" | "ellipse" | "polygon")
        ) && let Some(fill) = extract_svg_attr(tag, "fill")
            && let Some(rgb) = parse_hex_rgb(fill)
        {
            return Some(rgb);
        }
    }

    None
}

/// Adapts a Bot mascot's primary body RGB color so inline text keeps the bot's
/// signature hue and tone while staying legible on light and dark surfaces.
pub fn adapt_bot_color_for_surface(rgb: (u8, u8, u8), is_dark: bool) -> Hsla {
    let base = rgb_to_hsla(rgb.0, rgb.1, rgb.2);
    let lum = hsla_relative_luminance(base);

    if is_dark {
        // Dark surface (~#141417, Y≈0.01): require >= 4.5:1 contrast (Y >= 0.22).
        const MIN_DARK_LUMINANCE: f32 = 0.22;
        if lum >= MIN_DARK_LUMINANCE {
            return base;
        }
        // Achromatic dark mascots (e.g. Monochrome black cat) invert to crisp
        // light neutral on dark surfaces, matching Monochrome's dark palette.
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
        // Light surface (~#F5F5F7, Y≈0.92): require >= 3.2:1 contrast (Y <= 0.253).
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

fn svg_tags(svg: &str) -> impl Iterator<Item = &str> {
    let mut rest = svg;
    std::iter::from_fn(move || {
        let start = rest.find('<')?;
        let after = &rest[start..];
        let end = after.find('>')?;
        let tag = &after[..=end];
        rest = &after[end + 1..];
        Some(tag)
    })
}

fn tag_name(tag: &str) -> Option<&str> {
    let inner = tag.strip_prefix('<')?.trim_start();
    if inner.starts_with(['/', '!', '?']) {
        return None;
    }
    let end = inner
        .find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
        .unwrap_or(inner.len());
    let name = &inner[..end];
    (!name.is_empty()).then_some(name)
}

fn extract_svg_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let bytes = tag.as_bytes();
    let name_bytes = name.as_bytes();
    let mut idx = 0;
    while idx + name_bytes.len() < bytes.len() {
        if let Some(rel) = tag[idx..].find(name) {
            let pos = idx + rel;
            let preceded_by_ws = pos > 0 && bytes[pos - 1].is_ascii_whitespace();
            let after_name = pos + name_bytes.len();
            if preceded_by_ws {
                let mut cursor = after_name;
                while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                    cursor += 1;
                }
                if cursor < bytes.len() && bytes[cursor] == b'=' {
                    cursor += 1;
                    while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                        cursor += 1;
                    }
                    if cursor < bytes.len() && (bytes[cursor] == b'"' || bytes[cursor] == b'\'') {
                        let quote = bytes[cursor];
                        let val_start = cursor + 1;
                        if let Some(val_rel_end) = tag[val_start..].find(quote as char) {
                            return Some(tag[val_start..val_start + val_rel_end].trim());
                        }
                    }
                }
            }
            idx = after_name;
        } else {
            break;
        }
    }
    None
}

fn parse_url_ref_id(value: &str) -> Option<&str> {
    let inner = value
        .trim()
        .strip_prefix("url(")?
        .strip_suffix(')')?
        .trim()
        .trim_matches(['"', '\'']);
    let id = inner.strip_prefix('#')?.trim();
    (!id.is_empty()).then_some(id)
}

fn extract_gradient_stop_rgb(svg: &str, grad_id: &str) -> Option<(u8, u8, u8)> {
    let mut in_target = false;
    let mut first_rgb = None;
    for tag in svg_tags(svg) {
        if tag.starts_with("</radialGradient") || tag.starts_with("</linearGradient") {
            if in_target {
                break;
            }
            continue;
        }
        if matches!(tag_name(tag), Some("radialGradient" | "linearGradient")) {
            in_target = extract_svg_attr(tag, "id") == Some(grad_id);
            continue;
        }
        if in_target
            && tag_name(tag) == Some("stop")
            && let Some(stop_color) = extract_svg_attr(tag, "stop-color")
            && let Some(rgb) = parse_hex_rgb(stop_color)
        {
            if first_rgb.is_none() {
                first_rgb = Some(rgb);
            }
            if extract_svg_attr(tag, "offset").is_some_and(|off| off != "0%" && off != "100%") {
                return Some(rgb);
            }
        }
    }
    first_rgb
}

fn parse_hex_rgb(raw: &str) -> Option<(u8, u8, u8)> {
    let hex = raw.trim().strip_prefix('#')?;
    match hex.len() {
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some((r, g, b))
        }
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            Some((r, g, b))
        }
        _ => None,
    }
}

fn rgb_to_hsla(r: u8, g: u8, b: u8) -> Hsla {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;
    let l = (max + min) * 0.5;
    if delta <= 1e-6 {
        return hsla(0.0, 0.0, l, 1.0);
    }
    let s = delta / (1.0 - (2.0 * l - 1.0).abs()).max(1e-6);
    let mut h = if (max - rf).abs() <= 1e-6 {
        ((gf - bf) / delta) % 6.0
    } else if (max - gf).abs() <= 1e-6 {
        (bf - rf) / delta + 2.0
    } else {
        (rf - gf) / delta + 4.0
    };
    if h < 0.0 {
        h += 6.0;
    }
    hsla(h / 6.0, s, l, 1.0)
}

fn hsla_to_rgb_f32(color: Hsla) -> (f32, f32, f32) {
    let c = (1.0 - (2.0 * color.l - 1.0).abs()) * color.s;
    let h_prime = (color.h.rem_euclid(1.0)) * 6.0;
    let x = c * (1.0 - (h_prime % 2.0 - 1.0).abs());
    let (r1, g1, b1) = match h_prime as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = color.l - c * 0.5;
    (
        (r1 + m).clamp(0.0, 1.0),
        (g1 + m).clamp(0.0, 1.0),
        (b1 + m).clamp(0.0, 1.0),
    )
}

fn linearize_srgb(channel: f32) -> f32 {
    if channel <= 0.03928 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

fn hsla_relative_luminance(color: Hsla) -> f32 {
    let (r, g, b) = hsla_to_rgb_f32(color);
    0.2126 * linearize_srgb(r) + 0.7152 * linearize_srgb(g) + 0.0722 * linearize_srgb(b)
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

/// Dedicated file-type icon category matching Desktop's `FileIconKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileIconKind {
    Directory,
    Code,
    Java,
    Rust,
    TypeScript,
    JavaScript,
    Json,
    Markdown,
    Image,
    Svg,
    Audio,
    Video,
    Archive,
    Database,
    Spreadsheet,
    Excel,
    Word,
    PowerPoint,
    Font,
    Pdf,
    Office,
    Config,
    Lock,
    Secret,
    Script,
    Style,
    Markup,
    Text,
    Symlink,
}

impl FileIconKind {
    /// Icon SVG matching Desktop's file-icon mapping.
    pub fn icon(self) -> ImageSrc {
        match self {
            Self::Directory => icon!("folder"),
            Self::Code | Self::Rust | Self::TypeScript | Self::JavaScript => icon!("file-code"),
            Self::Java => icon!("coffee"),
            Self::Script => icon!("file-terminal"),
            Self::Json => icon!("file-braces"),
            Self::Markdown => icon!("book-open-text"),
            Self::Image => icon!("image"),
            Self::Svg | Self::Markup => icon!("code-xml"),
            Self::Archive => icon!("file-archive"),
            Self::Database => icon!("database"),
            Self::Spreadsheet => icon!("file-spreadsheet"),
            Self::Excel => ImageSrc::svg_markup(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><defs><linearGradient id="vscodeExcelGrad" x1="4.494" x2="13.832" y1="-2092.086" y2="-2075.914" gradientTransform="translate(0 2100)" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="#18884f"/><stop offset=".5" stop-color="#117e43"/><stop offset="1" stop-color="#0b6631"/></linearGradient></defs><path fill="#185c37" d="M19.581 15.35L8.512 13.4v14.409A1.19 1.19 0 0 0 9.705 29h19.1A1.19 1.19 0 0 0 30 27.809V22.5Z"/><path fill="#21a366" d="M19.581 3H9.705a1.19 1.19 0 0 0-1.193 1.191V9.5L19.581 16l5.861 1.95L30 16V9.5Z"/><path fill="#107c41" d="M8.512 9.5h11.069V16H8.512Z"/><path d="M16.434 8.2H8.512v16.25h7.922a1.2 1.2 0 0 0 1.194-1.191V9.391A1.2 1.2 0 0 0 16.434 8.2" opacity=".1"/><path d="M15.783 8.85H8.512V25.1h7.271a1.2 1.2 0 0 0 1.194-1.191V10.041a1.2 1.2 0 0 0-1.194-1.191" opacity=".2"/><path d="M15.783 8.85H8.512V23.8h7.271a1.2 1.2 0 0 0 1.194-1.191V10.041a1.2 1.2 0 0 0-1.194-1.191" opacity=".2"/><path d="M15.132 8.85h-6.62V23.8h6.62a1.2 1.2 0 0 0 1.194-1.191V10.041a1.2 1.2 0 0 0-1.194-1.191" opacity=".2"/><path fill="url(#vscodeExcelGrad)" d="M3.194 8.85h11.938a1.193 1.193 0 0 1 1.194 1.191v11.918a1.193 1.193 0 0 1-1.194 1.191H3.194A1.19 1.19 0 0 1 2 21.959V10.041A1.19 1.19 0 0 1 3.194 8.85"/><path fill="#fff" d="m5.7 19.873l2.511-3.884l-2.3-3.862h1.847L9.013 14.6c.116.234.2.408.238.524h.017q.123-.281.26-.546l1.342-2.447h1.7l-2.359 3.84l2.419 3.905h-1.809l-1.45-2.711A2.4 2.4 0 0 1 9.2 16.8h-.024a1.7 1.7 0 0 1-.168.351l-1.493 2.722Z"/><path fill="#33c481" d="M28.806 3h-9.225v6.5H30V4.191A1.19 1.19 0 0 0 28.806 3"/><path fill="#107c41" d="M19.581 16H30v6.5H19.581Z"/></svg>"##,
            ),
            Self::Word => ImageSrc::svg_markup(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><defs><linearGradient id="vscodeWordGrad" x1="4.494" x2="13.832" y1="-1712.086" y2="-1695.914" gradientTransform="translate(0 1720)" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="#2368c4"/><stop offset=".5" stop-color="#1a5dbe"/><stop offset="1" stop-color="#1146ac"/></linearGradient></defs><path fill="#41a5ee" d="M28.806 3H9.705a1.19 1.19 0 0 0-1.193 1.191V9.5l11.069 3.25L30 9.5V4.191A1.19 1.19 0 0 0 28.806 3"/><path fill="#2b7cd3" d="M30 9.5H8.512V16l11.069 1.95L30 16Z"/><path fill="#185abd" d="M8.512 16v6.5l10.418 1.3L30 22.5V16Z"/><path fill="#103f91" d="M9.705 29h19.1A1.19 1.19 0 0 0 30 27.809V22.5H8.512v5.309A1.19 1.19 0 0 0 9.705 29"/><path d="M16.434 8.2H8.512v16.25h7.922a1.2 1.2 0 0 0 1.194-1.191V9.391A1.2 1.2 0 0 0 16.434 8.2" opacity=".1"/><path d="M15.783 8.85H8.512V25.1h7.271a1.2 1.2 0 0 0 1.194-1.191V10.041a1.2 1.2 0 0 0-1.194-1.191" opacity=".2"/><path d="M15.783 8.85H8.512V23.8h7.271a1.2 1.2 0 0 0 1.194-1.191V10.041a1.2 1.2 0 0 0-1.194-1.191" opacity=".2"/><path d="M15.132 8.85h-6.62V23.8h6.62a1.2 1.2 0 0 0 1.194-1.191V10.041a1.2 1.2 0 0 0-1.194-1.191" opacity=".2"/><path fill="url(#vscodeWordGrad)" d="M3.194 8.85h11.938a1.193 1.193 0 0 1 1.194 1.191v11.918a1.193 1.193 0 0 1-1.194 1.191H3.194A1.19 1.19 0 0 1 2 21.959V10.041A1.19 1.19 0 0 1 3.194 8.85"/><path fill="#fff" d="M6.9 17.988q.035.276.046.481h.028q.015-.195.065-.47c.05-.275.062-.338.089-.465l1.255-5.407h1.624l1.3 5.326a8 8 0 0 1 .162 1h.022a8 8 0 0 1 .135-.975l1.039-5.358h1.477l-1.824 7.748h-1.727l-1.237-5.126q-.054-.222-.122-.578t-.084-.52h-.021q-.021.189-.084.561t-.1.552L7.78 19.871H6.024L4.19 12.127h1.5l1.131 5.418a5 5 0 0 1 .079.443"/></svg>"##,
            ),
            Self::PowerPoint => ImageSrc::svg_markup(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><defs><linearGradient id="vscodePptGrad" x1="4.494" x2="13.832" y1="-1748.086" y2="-1731.914" gradientTransform="translate(0 1756)" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="#ca4c28"/><stop offset=".5" stop-color="#c5401e"/><stop offset="1" stop-color="#b62f14"/></linearGradient></defs><path fill="#ed6c47" d="M18.93 17.3L16.977 3h-.146A12.9 12.9 0 0 0 3.953 15.854V16Z"/><path fill="#ff8f6b" d="M17.123 3h-.146v13l6.511 2.6L30 16v-.146A12.9 12.9 0 0 0 17.123 3"/><path fill="#d35230" d="M30 16v.143A12.905 12.905 0 0 1 17.12 29h-.287a12.907 12.907 0 0 1-12.88-12.857V16Z"/><path d="M17.628 9.389V23.26a1.2 1.2 0 0 1-.742 1.1a1.2 1.2 0 0 1-.45.091H7.027a10 10 0 0 1-.521-.65a12.74 12.74 0 0 1-2.553-7.657v-.286A12.7 12.7 0 0 1 6.05 8.85a9 9 0 0 1 .456-.65h9.93a1.2 1.2 0 0 1 1.192 1.189" opacity=".1"/><path d="M16.977 10.04v13.871a1.2 1.2 0 0 1-.091.448a1.2 1.2 0 0 1-1.1.741H7.62q-.309-.314-.593-.65a10 10 0 0 1-.521-.65a12.74 12.74 0 0 1-2.553-7.657v-.286A12.7 12.7 0 0 1 6.05 8.85h9.735a1.2 1.2 0 0 1 1.192 1.19" opacity=".2"/><path d="M16.977 10.04v12.571a1.2 1.2 0 0 1-1.192 1.189H6.506a12.74 12.74 0 0 1-2.553-7.657v-.286A12.7 12.7 0 0 1 6.05 8.85h9.735a1.2 1.2 0 0 1 1.192 1.19" opacity=".2"/><path d="M16.326 10.04v12.571a1.2 1.2 0 0 1-1.192 1.189H6.506a12.74 12.74 0 0 1-2.553-7.657v-.286A12.7 12.7 0 0 1 6.05 8.85h9.084a1.2 1.2 0 0 1 1.192 1.19" opacity=".2"/><path fill="url(#vscodePptGrad)" d="M3.194 8.85h11.938a1.193 1.193 0 0 1 1.194 1.191v11.918a1.193 1.193 0 0 1-1.194 1.191H3.194A1.19 1.19 0 0 1 2 21.959V10.041A1.19 1.19 0 0 1 3.194 8.85"/><path fill="#fff" d="M9.293 12.028a3.3 3.3 0 0 1 2.174.636a2.27 2.27 0 0 1 .756 1.841a2.56 2.56 0 0 1-.373 1.376a2.5 2.5 0 0 1-1.059.935a3.6 3.6 0 0 1-1.591.334H7.687v2.8H6.141v-7.922ZM7.686 15.94h1.331a1.74 1.74 0 0 0 1.177-.351a1.3 1.3 0 0 0 .4-1.025q0-1.309-1.525-1.31H7.686z"/></svg>"##,
            ),
            Self::Style => icon!("hash"),
            Self::Audio => icon!("audio-lines"),
            Self::Video => icon!("file-video-camera"),
            Self::Symlink => icon!("file-symlink"),
            Self::Config => icon!("file-cog"),
            Self::Lock => icon!("file-lock"),
            Self::Secret => icon!("file-key"),
            Self::Font => icon!("file-type"),
            Self::Pdf | Self::Office | Self::Text => icon!("file-text"),
        }
    }

    pub const fn is_polychrome(self) -> bool {
        matches!(self, Self::Word | Self::Excel | Self::PowerPoint)
    }

    /// Semantic token name in `apps/mobile/theme.json` for this file icon.
    pub const fn color_token_name(self) -> &'static str {
        match self {
            Self::Archive => "right-rail-file-icon-archive",
            Self::Audio => "right-rail-file-icon-audio",
            Self::Code | Self::Java | Self::Rust | Self::TypeScript => "right-rail-file-icon-code",
            Self::Config => "right-rail-file-icon-config",
            Self::Database | Self::Spreadsheet | Self::Excel => "right-rail-file-icon-data",
            Self::Directory => "right-rail-file-icon-directory",
            Self::Font => "right-rail-file-icon-font",
            Self::Image | Self::Svg => "right-rail-file-icon-image",
            Self::Json => "right-rail-file-icon-json",
            Self::Lock => "right-rail-file-icon-lock",
            Self::Markdown | Self::Word => "right-rail-file-icon-markdown",
            Self::Markup | Self::PowerPoint => "right-rail-file-icon-markup",
            Self::JavaScript | Self::Script => "right-rail-file-icon-script",
            Self::Secret => "right-rail-file-icon-secret",
            Self::Style => "right-rail-file-icon-style",
            Self::Symlink => "right-rail-file-icon-symlink",
            Self::Video => "right-rail-file-icon-video",
            Self::Pdf | Self::Office | Self::Text => "right-rail-file-icon-text",
        }
    }

    /// Resolved icon foreground color for the current light/dark appearance.
    pub fn color(self) -> Hsla {
        let fallback: fn() -> Hsla = match self {
            Self::Code
            | Self::Java
            | Self::Rust
            | Self::TypeScript
            | Self::Markdown
            | Self::Word => theme::accent_blue,
            Self::Image | Self::Svg => theme::accent_blue,
            Self::JavaScript | Self::Script | Self::Archive | Self::Lock | Self::Secret => {
                theme::accent_yellow
            }
            Self::Markup | Self::PowerPoint => theme::accent_yellow,
            Self::Config => theme::accent_red,
            Self::Database | Self::Spreadsheet | Self::Excel => theme::accent_green,
            Self::Style => theme::accent_cyan,
            Self::Json | Self::Audio | Self::Video | Self::Font | Self::Symlink => {
                theme::accent_purple
            }
            Self::Directory | Self::Pdf | Self::Office | Self::Text => theme::text_muted,
        };
        theme::color_token_or(self.color_token_name(), fallback)
    }
}

fn strip_line_col_suffix(source: &str) -> &str {
    let Some((without_last, last)) = source.rsplit_once(':') else {
        return source;
    };
    if last.is_empty() || !last.bytes().all(|byte| byte.is_ascii_digit()) {
        return source;
    }
    let Some((without_line, line)) = without_last.rsplit_once(':') else {
        return without_last;
    };
    if !line.is_empty() && line.bytes().all(|byte| byte.is_ascii_digit()) {
        without_line
    } else {
        without_last
    }
}

fn pct_decode_segment(input: &str) -> String {
    if !input.contains('%') {
        return input.to_string();
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    let hex_val = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    };
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn file_icon_kind_for_name(name: &str) -> Option<FileIconKind> {
    let lower = name.to_lowercase();
    if lower.starts_with(".env") {
        return Some(FileIconKind::Secret);
    }
    if lower.starts_with(".git") {
        return Some(FileIconKind::Config);
    }
    match lower.as_str() {
        ".dockerignore" | ".editorconfig" | ".eslintignore" | ".eslintrc" | ".npmrc"
        | ".prettierrc" | "cargo.toml" | "dockerfile" | "go.mod" | "tsconfig.json"
        | "vite.config.js" | "vite.config.mjs" | "vite.config.ts" => {
            return Some(FileIconKind::Config);
        }
        "bun.lock" | "cargo.lock" | "go.sum" | "package-lock.json" | "pnpm-lock.yaml"
        | "yarn.lock" => return Some(FileIconKind::Lock),
        "justfile" | "makefile" => return Some(FileIconKind::Script),
        "license" => return Some(FileIconKind::Text),
        "readme" => return Some(FileIconKind::Markdown),
        "package.json" => return Some(FileIconKind::Json),
        _ => {}
    }
    let extension =
        if lower.ends_with(".d.ts") || lower.ends_with(".d.mts") || lower.ends_with(".d.cts") {
            Some("ts")
        } else {
            lower.rsplit_once('.').map(|(_, ext)| ext)
        };
    match extension {
        Some(
            "c" | "clj" | "cpp" | "cs" | "dart" | "erl" | "ex" | "exs" | "fs" | "fsx" | "go" | "h"
            | "hpp" | "kt" | "kts" | "lua" | "php" | "py" | "r" | "rb" | "scala" | "swift",
        ) => Some(FileIconKind::Code),
        Some("java") => Some(FileIconKind::Java),
        Some("rs") => Some(FileIconKind::Rust),
        Some("ts" | "tsx") => Some(FileIconKind::TypeScript),
        Some("js" | "jsx" | "mjs" | "cjs") => Some(FileIconKind::JavaScript),
        Some("json" | "json5" | "jsonc" | "jsonl") => Some(FileIconKind::Json),
        Some("md" | "mdx" | "markdown") => Some(FileIconKind::Markdown),
        Some(
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "avif" | "heic" | "ico" | "tiff",
        ) => Some(FileIconKind::Image),
        Some("svg") => Some(FileIconKind::Svg),
        Some("aac" | "flac" | "m4a" | "mp3" | "ogg" | "wav") => Some(FileIconKind::Audio),
        Some("avi" | "mkv" | "mov" | "mp4" | "webm") => Some(FileIconKind::Video),
        Some("zip" | "gz" | "tar" | "7z" | "bz2" | "rar" | "tgz" | "xz") => {
            Some(FileIconKind::Archive)
        }
        Some("db" | "sqlite" | "sql") => Some(FileIconKind::Database),
        Some("csv" | "tsv") => Some(FileIconKind::Spreadsheet),
        Some("ods" | "xls" | "xlsx" | "xltx" | "xlsm" | "xltm" | "xlam") => {
            Some(FileIconKind::Excel)
        }
        Some("otf" | "ttf" | "woff" | "woff2") => Some(FileIconKind::Font),
        Some("pdf") => Some(FileIconKind::Pdf),
        Some("doc" | "docx" | "dotx" | "docm" | "dotm" | "odt" | "rtf") => Some(FileIconKind::Word),
        Some("ppt" | "pptx" | "potx" | "ppsx" | "pptm" | "potm" | "ppsm" | "ppam" | "odp") => {
            Some(FileIconKind::PowerPoint)
        }
        Some("vsdx") => Some(FileIconKind::Office),
        Some("toml" | "yaml" | "yml" | "ini" | "env" | "conf") => Some(FileIconKind::Config),
        Some("lock") => Some(FileIconKind::Lock),
        Some("bash" | "bat" | "cmd" | "fish" | "ps1" | "sh" | "zsh") => Some(FileIconKind::Script),
        Some("css" | "less" | "sass" | "scss") => Some(FileIconKind::Style),
        Some("astro" | "htm" | "html" | "svelte" | "vue" | "xml") => Some(FileIconKind::Markup),
        Some("cer" | "crt" | "key" | "p12" | "pem") => Some(FileIconKind::Secret),
        Some("log" | "txt") => Some(FileIconKind::Text),
        _ => None,
    }
}

fn file_icon_kind_for_hint(hint: &str) -> Option<FileIconKind> {
    let trimmed = hint.trim();
    if trimmed.is_empty() {
        return None;
    }
    let trimmed = trimmed
        .strip_prefix("reference:file:")
        .unwrap_or(trimmed)
        .trim_start_matches('@');
    let without_query = trimmed.split(['?', '#']).next().unwrap_or(trimmed).trim();
    if without_query.is_empty() {
        return None;
    }
    let without_scheme = if without_query
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file://"))
    {
        &without_query[7..]
    } else {
        without_query
    };
    let clean = strip_line_col_suffix(without_scheme);
    if clean.is_empty() {
        return None;
    }
    if (clean.ends_with('/') || clean.ends_with('\\'))
        && clean.chars().any(|ch| ch != '/' && ch != '\\')
    {
        return Some(FileIconKind::Directory);
    }
    let basename = clean
        .rsplit(['/', '\\'])
        .find(|segment| !segment.is_empty())?;
    let decoded = pct_decode_segment(basename);
    file_icon_kind_for_name(&decoded)
}

/// Resolves the dedicated [`FileIconKind`] for a file reference from its
/// target path/URI (preferred) or visible label, returning `None` when no
/// specific file icon applies so the caller falls back to the generic glyph.
pub fn resolve_file_icon_kind(target: Option<&str>, label: Option<&str>) -> Option<FileIconKind> {
    target
        .and_then(file_icon_kind_for_hint)
        .or_else(|| label.and_then(file_icon_kind_for_hint))
}

/// Render a `CustomNode` inline token as a tappable colored icon + text run.
pub fn render_custom_inline_token(
    node: &CustomNode,
    known: &[KnownInlineEntity],
    on_activate: Option<InlineTokenAction>,
) -> AnyElement {
    if node.name == crate::ui::reply_cards::REPLY_CARD_CUSTOM_NODE {
        return crate::ui::reply_cards::render_mobile_reply_card_node(node);
    }
    let Some(token) = token_from_custom_node(node) else {
        return text(node.text.clone()).into_element();
    };
    let kind = token.kind;
    let label = token.label.clone();
    let bot_avatar_svg = resolve_bot_avatar_svg(&token, known);
    let bot_primary_rgb = bot_avatar_svg.and_then(extract_bot_avatar_primary_rgb);
    let file_icon_kind = (kind == InlineTokenKind::File)
        .then(|| resolve_file_icon_kind(Some(&token.target), Some(&label)))
        .flatten();
    let icon_src = file_icon_kind
        .map(FileIconKind::icon)
        .unwrap_or_else(|| token_icon_src(kind, token.agent_identity.as_deref()));
    let activate_token = token.clone();

    let leading_icon = if let Some(svg_markup) = bot_avatar_svg {
        image(ImageSrc::svg_markup(svg_markup))
            .size(px(20.0))
            .flex_shrink_0()
            .into_element()
    } else if file_icon_kind.is_some_and(FileIconKind::is_polychrome) {
        image(icon_src)
            .size(px(14.0))
            .flex_shrink_0()
            .into_element()
    } else {
        svg(icon_src)
            .size(px(14.0))
            .flex_shrink_0()
            .text_color(move || {
                file_icon_kind
                    .map(FileIconKind::color)
                    .unwrap_or_else(|| resolved_token_color(kind, bot_primary_rgb))
            })
            .into_element()
    };

    let side_chat_parts = (kind == InlineTokenKind::Session)
        .then(|| vibex_ui::inline_token::split_side_chat_mention_label(&label))
        .flatten()
        .map(|(tag, parent)| (tag.to_string(), parent.map(str::to_string)));

    let pill = if let Some((side_tag, parent_title)) = side_chat_parts {
        let pill = button()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .px(px(5.0))
            .py(px(1.0))
            .rounded(px(5.0))
            .bg(move || resolved_token_color(kind, bot_primary_rgb).opacity(0.11))
            .border_1()
            .border_color(move || resolved_token_color(kind, bot_primary_rgb).opacity(0.28))
            .accessibility_label(label.clone())
            .active(move |style| {
                style.bg(resolved_token_color(kind, bot_primary_rgb).opacity(0.20))
            })
            .child(leading_icon)
            .child(
                text(side_tag)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || resolved_token_color(kind, bot_primary_rgb)),
            );
        if let Some(parent_title) = parent_title {
            pill.child(
                text(format!("· {parent_title}"))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(move || resolved_token_color(kind, bot_primary_rgb).opacity(0.72)),
            )
        } else {
            pill
        }
    } else {
        button()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .px(px(3.0))
            .rounded(px(4.0))
            .accessibility_label(label.clone())
            .active(move |style| {
                style.bg(resolved_token_color(kind, bot_primary_rgb).opacity(0.16))
            })
            .child(leading_icon)
            .child(
                text(label)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || resolved_token_color(kind, bot_primary_rgb)),
            )
    };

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
        Block::CodeBlock(code_block) => {
            if let Some(meta) = crate::ui::reply_cards::extract_reply_card_fence_meta(
                code_block.language.as_deref(),
                code_block.meta.as_deref(),
            ) {
                Block::Custom(crate::ui::reply_cards::custom_node_for_reply_card(
                    meta,
                    &code_block.code,
                    streaming,
                ))
            } else {
                Block::CodeBlock(code_block)
            }
        }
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
    let bytes = text.as_bytes();
    let has_syntax_trigger = bytes
        .iter()
        .any(|&b| matches!(b, b'[' | b'@' | b'$') || (allow_slash_commands && b == b'/'))
        || text.contains("vibex://");
    let present_bots: Vec<&KnownInlineEntity> = known
        .iter()
        .filter(|entity| {
            entity.kind == InlineTokenKind::Bot && {
                let name = entity.name.trim();
                name.chars().count() >= 2 && text.contains(name)
            }
        })
        .collect();
    if !has_syntax_trigger && present_bots.is_empty() {
        return Vec::new();
    }

    let mut spans = Vec::new();
    let mut offset = 0usize;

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

        if !present_bots.is_empty()
            && let Some((end, token)) = match_bare_known_bot(text, offset, &present_bots)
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
    bot_entities: &[&KnownInlineEntity],
) -> Option<(usize, InlineToken)> {
    let prev = text[..start].chars().next_back();
    if prev.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '@') {
        return None;
    }
    let rest = &text[start..];
    let mut best: Option<(usize, &KnownInlineEntity)> = None;
    for &entity in bot_entities {
        let name = entity.name.trim();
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

    #[test]
    fn extracts_primary_body_rgb_from_bot_avatar_svgs() {
        let amber_mascot = concat!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="96" viewBox="0 0 100 100" fill="none">"##,
            r##"<path d="M10 10L90 10L90 90Z" fill="#FFFFFF" stroke="#FFFFFF" stroke-width="6"/>"##,
            r##"<path d="M20 20L80 80Z" fill="#F59E0B" fill-opacity="1.00" fill-rule="nonzero"/>"##,
            r##"<path d="M40 40L45 45Z" fill="#0F172A" fill-opacity="1.00"/>"##,
            r##"</svg>"##,
        );
        assert_eq!(
            extract_bot_avatar_primary_rgb(amber_mascot),
            Some((0xF5, 0x9E, 0x0B))
        );

        let black_cat = concat!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="96" viewBox="0 0 100 100" fill="none">"##,
            r##"<path d="M10 10L90 90Z" fill="#18181B" fill-opacity="1.00" fill-rule="evenodd"/>"##,
            r##"<path d="M40 40L45 45Z" fill="#FAFAFC" fill-opacity="1.00"/>"##,
            r##"</svg>"##,
        );
        assert_eq!(
            extract_bot_avatar_primary_rgb(black_cat),
            Some((0x18, 0x18, 0x1B))
        );

        let gradient_bot = concat!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" fill="none">"##,
            r##"<defs><radialGradient id="sg0" cx="50" cy="50" r="40">"##,
            r##"<stop offset="0%" stop-color="#FDE68A" stop-opacity="1.00"/>"##,
            r##"<stop offset="56%" stop-color="#F59E0B" stop-opacity="1.00"/>"##,
            r##"<stop offset="100%" stop-color="#B45309" stop-opacity="1.00"/>"##,
            r##"</radialGradient></defs>"##,
            r##"<path d="M10 10L90 90Z" fill="url(#sg0)" fill-rule="nonzero"/>"##,
            r##"</svg>"##,
        );
        assert_eq!(
            extract_bot_avatar_primary_rgb(gradient_bot),
            Some((0xF5, 0x9E, 0x0B))
        );

        let emoji_bot = concat!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="96" viewBox="0 0 100 100" fill="none">"##,
            r##"<circle cx="50" cy="50" r="48" fill="#FDF5E8" stroke="#D97706" stroke-opacity="0.22" stroke-width="1.8"/>"##,
            r##"<text x="50" y="52">🤖</text>"##,
            r##"</svg>"##,
        );
        assert_eq!(
            extract_bot_avatar_primary_rgb(emoji_bot),
            Some((0xD9, 0x77, 0x06))
        );

        assert_eq!(extract_bot_avatar_primary_rgb("<svg/>"), None);
        assert_eq!(extract_bot_avatar_primary_rgb(""), None);
    }

    #[test]
    fn adapts_bot_primary_color_for_light_and_dark_readability() {
        let amber = (0xF5, 0x9E, 0x0B);
        let amber_base = rgb_to_hsla(amber.0, amber.1, amber.2);
        let amber_light = adapt_bot_color_for_surface(amber, false);
        let amber_dark = adapt_bot_color_for_surface(amber, true);
        assert!((amber_light.h - amber_base.h).abs() < 1e-4);
        assert!(hsla_relative_luminance(amber_light) <= 0.255);
        assert_eq!(amber_dark, amber_base);

        let monochrome_black = (0x18, 0x18, 0x1B);
        let mono_base = rgb_to_hsla(monochrome_black.0, monochrome_black.1, monochrome_black.2);
        let mono_light = adapt_bot_color_for_surface(monochrome_black, false);
        let mono_dark = adapt_bot_color_for_surface(monochrome_black, true);
        assert_eq!(mono_light, mono_base);
        assert!(mono_dark.l >= 0.75);

        let indigo = (0x59, 0x57, 0xE5);
        let indigo_base = rgb_to_hsla(indigo.0, indigo.1, indigo.2);
        let indigo_light = adapt_bot_color_for_surface(indigo, false);
        let indigo_dark = adapt_bot_color_for_surface(indigo, true);
        assert_eq!(indigo_light, indigo_base);
        assert!((indigo_dark.h - indigo_base.h).abs() < 1e-4);
        assert!(hsla_relative_luminance(indigo_dark) >= 0.22);

        let pure_white = (0xFF, 0xFF, 0xFF);
        let white_light = adapt_bot_color_for_surface(pure_white, false);
        let white_dark = adapt_bot_color_for_surface(pure_white, true);
        assert!(hsla_relative_luminance(white_light) <= 0.255);
        assert!(white_dark.l > 0.99);
    }

    #[test]
    fn resolves_file_icon_kind_for_links_and_fallbacks() {
        assert_eq!(
            resolve_file_icon_kind(
                Some("file:///home/user/vibex/apps/desktop/src/theme.rs#L10-L20"),
                Some("theme::apply_appearance"),
            ),
            Some(FileIconKind::Rust)
        );
        assert_eq!(
            resolve_file_icon_kind(
                Some("file:///C:/work/notes%20plan.md:354"),
                Some("notes plan"),
            ),
            Some(FileIconKind::Markdown)
        );
        assert_eq!(
            resolve_file_icon_kind(Some("reference:file:Cargo.toml"), Some("Cargo.toml")),
            Some(FileIconKind::Config)
        );
        assert_eq!(
            resolve_file_icon_kind(Some("@scripts/release.sh:12:4"), Some("release.sh")),
            Some(FileIconKind::Script)
        );
        assert_eq!(
            resolve_file_icon_kind(Some("vibex-attachment:0"), Some("report.json")),
            Some(FileIconKind::Json)
        );
        assert_eq!(
            resolve_file_icon_kind(
                Some("file:///home/user/vibex/apps/desktop/"),
                Some("desktop")
            ),
            Some(FileIconKind::Directory)
        );
        assert_eq!(
            resolve_file_icon_kind(
                Some("file:///home/user/vibex/unknown_blob"),
                Some("unknown")
            ),
            None
        );
        assert_eq!(resolve_file_icon_kind(Some("file:///"), None), None);
        assert_eq!(
            FileIconKind::Rust.color_token_name(),
            "right-rail-file-icon-code"
        );
        assert_eq!(
            FileIconKind::Config.color_token_name(),
            "right-rail-file-icon-config"
        );
    }
}
