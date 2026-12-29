//! Shared inline placeholder and reference token contract across Desktop,
//! Mobile, and TUI.
//!
//! A Vibex conversation carries typed inline placeholders — pasted images,
//! collapsed pastes, `@Agent` / `@Bot` / `@session` / `@file` mentions,
//! `/command` and `$skill` tokens, UI card quotes, and `vibex://` links —
//! across three surfaces: the composer, user bubbles, and AI replies.
//!
//! This module owns the platform-neutral classification, scanning, and
//! reversible URI encoding so every client renders the same semantic icon,
//! accent color role, clean label, and interactive target.

use std::fmt::Write as _;

use vibex_core::{
    MessageAttachment, VibexUseMention, VibexUseMentionKind, VibexUseRef, VibexUseResourceKind,
    parse_ui_surface_quote_attachment,
};

use crate::markdown::{
    MarkdownLinkKind, escape_markdown_literal, local_file_path, markdown_link_kind,
};

/// Internal URI scheme embedded into Markdown links by
/// [`encode_inline_token_url`] and recognized by Desktop and Mobile renderers.
pub const INLINE_TOKEN_URL_PREFIX: &str = "vibex-token://";

/// Semantic category of an inline placeholder or reference token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InlineTokenKind {
    /// Pasted or attached image (`[Image #1]`, image attachment, local image link).
    Image,
    /// Referenced or attached file (`@path/to/file`, file attachment, local file link).
    File,
    /// Referenced collaborator Agent (`@Claude`, `@Codex`, `vibex://runtime-option/...`, `vibex://agent/...`).
    Agent,
    /// Referenced Bot (`@Bot`, `vibex://bot/...`).
    Bot,
    /// Referenced session (`@session`, `vibex://session/...`).
    Session,
    /// Collapsed pasted text block (`[Pasted: 42 lines]`).
    Paste,
    /// Slash command (`/review`, `/goal`).
    Command,
    /// Skill reference (`$skill`).
    Skill,
    /// Quoted or referenced interactive UI card (`vibex://ui/...`, UI quote attachment).
    UiSurface,
    /// Delegated task or session group (`vibex://task/...`, `vibex://group/...`).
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
            Self::UiSurface => "ui",
            Self::Task => "task",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "image" => Some(Self::Image),
            "file" => Some(Self::File),
            "agent" => Some(Self::Agent),
            "bot" => Some(Self::Bot),
            "session" => Some(Self::Session),
            "paste" => Some(Self::Paste),
            "command" => Some(Self::Command),
            "skill" => Some(Self::Skill),
            "ui" => Some(Self::UiSurface),
            "task" => Some(Self::Task),
            _ => None,
        }
    }

    /// Whether activating this token performs a concrete navigation or preview
    /// action across surfaces.
    pub const fn is_actionable(self) -> bool {
        matches!(
            self,
            Self::Image
                | Self::File
                | Self::Agent
                | Self::Bot
                | Self::Session
                | Self::Paste
                | Self::UiSurface
                | Self::Task
        )
    }
}

/// A parsed inline placeholder or reference token ready for rendering and
/// interaction.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct InlineToken {
    pub kind: InlineTokenKind,
    /// Clean visible label (e.g. `"记忆管理员"`, `"Claude"`, `"app.rs"`, `"Image #1"`).
    pub label: String,
    /// Original raw text for lossless copy/selection round-tripping.
    pub raw: String,
    /// Target identifier for interaction (workspace path, `vibex://...` URI,
    /// encoded [`VibexUseMention`], bot id, attachment key, etc.).
    pub target: String,
    /// Optional agent identity hint for brand icon lookup (e.g. `"claude"`).
    pub agent_identity: Option<String>,
}

/// A matched [`InlineToken`] with its UTF-8 byte span inside the scanned text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineTokenSpan {
    pub start: usize,
    pub end: usize,
    pub token: InlineToken,
}

/// A workspace-known collaborator Agent, Bot, or Session used to resolve bare
/// `@Agent` / `@Bot` mentions and `vibex://...` links in prose.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KnownInlineEntity {
    pub kind: InlineTokenKind,
    pub name: String,
    pub target: String,
    pub agent_identity: Option<String>,
}

impl KnownInlineEntity {
    pub fn agent(
        name: impl Into<String>,
        target: impl Into<String>,
        identity: Option<String>,
    ) -> Self {
        Self {
            kind: InlineTokenKind::Agent,
            name: name.into(),
            target: target.into(),
            agent_identity: identity,
        }
    }

    pub fn bot(name: impl Into<String>, bot_id: &str) -> Self {
        Self {
            kind: InlineTokenKind::Bot,
            name: name.into(),
            target: format!("vibex://bot/{bot_id}"),
            agent_identity: None,
        }
    }

    pub fn bot_with_color(
        name: impl Into<String>,
        bot_id: &str,
        color: vibex_core::BotAvatarColor,
    ) -> Self {
        Self {
            kind: InlineTokenKind::Bot,
            name: name.into(),
            target: format!("vibex://bot/{bot_id}"),
            agent_identity: Some(encode_bot_avatar_color_tag(color)),
        }
    }

    pub fn session(title: impl Into<String>, session_id: &str) -> Self {
        Self {
            kind: InlineTokenKind::Session,
            name: title.into(),
            target: format!("vibex://session/{session_id}"),
            agent_identity: None,
        }
    }
}

const BOT_AVATAR_COLOR_TAG_PREFIX: &str = "bot-color:";

/// Encodes a [`vibex_core::BotAvatarColor`] into a compact tag carried on
/// Bot [`KnownInlineEntity`] / [`InlineToken`] records so clients without a
/// side-table lookup can still match Bot reference text colors to the avatar.
pub fn encode_bot_avatar_color_tag(color: vibex_core::BotAvatarColor) -> String {
    use vibex_core::BotAvatarColor;
    match color {
        BotAvatarColor::Slate => format!("{BOT_AVATAR_COLOR_TAG_PREFIX}slate"),
        BotAvatarColor::Indigo => format!("{BOT_AVATAR_COLOR_TAG_PREFIX}indigo"),
        BotAvatarColor::Sky => format!("{BOT_AVATAR_COLOR_TAG_PREFIX}sky"),
        BotAvatarColor::Teal => format!("{BOT_AVATAR_COLOR_TAG_PREFIX}teal"),
        BotAvatarColor::Emerald => format!("{BOT_AVATAR_COLOR_TAG_PREFIX}emerald"),
        BotAvatarColor::Amber => format!("{BOT_AVATAR_COLOR_TAG_PREFIX}amber"),
        BotAvatarColor::Coral => format!("{BOT_AVATAR_COLOR_TAG_PREFIX}coral"),
        BotAvatarColor::Rose => format!("{BOT_AVATAR_COLOR_TAG_PREFIX}rose"),
        BotAvatarColor::Plum => format!("{BOT_AVATAR_COLOR_TAG_PREFIX}plum"),
        BotAvatarColor::Obsidian => format!("{BOT_AVATAR_COLOR_TAG_PREFIX}obsidian"),
        BotAvatarColor::Monochrome => format!("{BOT_AVATAR_COLOR_TAG_PREFIX}monochrome"),
        BotAvatarColor::Custom { r, g, b } => {
            format!("{BOT_AVATAR_COLOR_TAG_PREFIX}#{r:02X}{g:02X}{b:02X}")
        }
    }
}

/// Decodes a tag produced by [`encode_bot_avatar_color_tag`].
pub fn parse_bot_avatar_color_tag(tag: &str) -> Option<vibex_core::BotAvatarColor> {
    use vibex_core::BotAvatarColor;
    let body = tag.strip_prefix(BOT_AVATAR_COLOR_TAG_PREFIX)?;
    match body {
        "slate" => Some(BotAvatarColor::Slate),
        "indigo" => Some(BotAvatarColor::Indigo),
        "sky" => Some(BotAvatarColor::Sky),
        "teal" => Some(BotAvatarColor::Teal),
        "emerald" => Some(BotAvatarColor::Emerald),
        "amber" => Some(BotAvatarColor::Amber),
        "coral" => Some(BotAvatarColor::Coral),
        "rose" => Some(BotAvatarColor::Rose),
        "plum" => Some(BotAvatarColor::Plum),
        "obsidian" => Some(BotAvatarColor::Obsidian),
        "monochrome" => Some(BotAvatarColor::Monochrome),
        hex => {
            let (r, g, b) = BotAvatarColor::parse_rgb_code(hex)?;
            Some(BotAvatarColor::Custom { r, g, b })
        }
    }
}

/// Classify a [`MessageAttachment`] into its semantic inline token kind.
pub fn classify_attachment(attachment: &MessageAttachment) -> InlineTokenKind {
    if parse_ui_surface_quote_attachment(attachment).is_some() {
        return InlineTokenKind::UiSurface;
    }
    if vibex_core::is_pasted_text_attachment(attachment) {
        return InlineTokenKind::Paste;
    }
    if attachment_is_image(attachment) {
        return InlineTokenKind::Image;
    }
    InlineTokenKind::File
}

/// Whether `attachment` represents an image based on MIME type, data URI, or
/// file extension.
pub fn attachment_is_image(attachment: &MessageAttachment) -> bool {
    if attachment.mime_type.as_deref().is_some_and(|mime| {
        mime.trim()
            .as_bytes()
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"image/"))
    }) {
        return true;
    }
    if let Some(uri) = attachment.uri.as_deref() {
        let trimmed = uri.trim();
        if vibex_core::is_data_image_uri(trimmed) {
            return true;
        }
        // A non-image `data:` URI carries an inline payload rather than a
        // filename; avoid scanning multi-megabyte base64 bodies for extensions.
        if !vibex_core::is_data_uri(trimmed) && path_has_image_extension(trimmed) {
            return true;
        }
    }
    path_has_image_extension(&attachment.label)
}

/// Whether `path` ends with a common raster or vector image file extension.
pub fn path_has_image_extension(path: &str) -> bool {
    let clean = path.split(['?', '#']).next().unwrap_or(path);
    let clean = strip_line_col_suffix(clean);
    let Some((_, ext)) = clean.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico" | "tif" | "tiff" | "avif"
    )
}

/// Classify a composer inline token from its token id, raw text, and label.
pub fn classify_composer_token(id: &str, text: &str, label: &str) -> InlineTokenKind {
    if let Some(mention) = VibexUseMention::parse(id) {
        return match mention.kind {
            VibexUseMentionKind::Agent => InlineTokenKind::Agent,
            VibexUseMentionKind::Session => InlineTokenKind::Session,
        };
    }
    if id.starts_with("reference:bot:") || id.starts_with("vibex://bot/") {
        return InlineTokenKind::Bot;
    }
    if id.starts_with("reference:agent:") || id.starts_with("vibex://agent/") {
        return InlineTokenKind::Agent;
    }
    if let Some(path) = id.strip_prefix("reference:file:") {
        return if path_has_image_extension(path) {
            InlineTokenKind::Image
        } else {
            InlineTokenKind::File
        };
    }
    if id.starts_with("vibex://session/") {
        return InlineTokenKind::Session;
    }
    if id.starts_with("vibex://ui/") {
        return InlineTokenKind::UiSurface;
    }
    if id.starts_with("vibex://task/") || id.starts_with("vibex://group/") {
        return InlineTokenKind::Task;
    }
    if id.starts_with("skill:") || text.starts_with('$') || label.starts_with('$') {
        return InlineTokenKind::Skill;
    }
    if id.starts_with("provider:")
        || id.starts_with("prompt:")
        || text.starts_with('/')
        || label.starts_with('/')
    {
        return InlineTokenKind::Command;
    }
    if is_image_placeholder(text) || is_image_placeholder(label) {
        return InlineTokenKind::Image;
    }
    if is_paste_placeholder(text) || is_paste_placeholder(label) {
        return InlineTokenKind::Paste;
    }
    if text.starts_with('@') || label.starts_with('@') {
        let candidate = text.trim_start_matches('@');
        if path_has_image_extension(candidate) {
            return InlineTokenKind::Image;
        }
        return InlineTokenKind::File;
    }
    InlineTokenKind::File
}

/// Encode an [`InlineToken`] into a Markdown link destination understood by
/// [`decode_inline_token_url`].
pub fn encode_inline_token_url(token: &InlineToken) -> String {
    let mut url = String::with_capacity(
        INLINE_TOKEN_URL_PREFIX.len() + 16 + token.target.len() + token.raw.len(),
    );
    url.push_str(INLINE_TOKEN_URL_PREFIX);
    url.push_str(token.kind.as_str());
    url.push_str("?target=");
    pct_encode_into(&token.target, &mut url);
    if !token.raw.is_empty() && token.raw != token.label {
        url.push_str("&raw=");
        pct_encode_into(&token.raw, &mut url);
    }
    if let Some(identity) = token.agent_identity.as_deref()
        && !identity.is_empty()
    {
        url.push_str("&agent=");
        pct_encode_into(identity, &mut url);
    }
    url
}

/// Decode a `vibex-token://...` link destination back into an [`InlineToken`].
pub fn decode_inline_token_url(url: &str, label: &str) -> Option<InlineToken> {
    let rest = url.strip_prefix(INLINE_TOKEN_URL_PREFIX)?;
    let (kind_str, query) = rest.split_once('?').unwrap_or((rest, ""));
    let kind = InlineTokenKind::parse(kind_str)?;
    let mut target = String::new();
    let mut raw: Option<String> = None;
    let mut agent_identity: Option<String> = None;
    for pair in query.split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        let decoded = pct_decode(value);
        match key {
            "target" => target = decoded,
            "raw" => raw = Some(decoded),
            "agent" if !decoded.is_empty() => agent_identity = Some(decoded),
            _ => {}
        }
    }
    let clean_label = if label.is_empty() {
        default_label_for(kind, &target)
    } else {
        label.to_string()
    };
    let raw = raw.unwrap_or_else(|| clean_label.clone());
    Some(InlineToken {
        kind,
        label: clean_label,
        raw,
        target,
        agent_identity,
    })
}

/// Classify a Markdown link `(url, label)` into an [`InlineToken`] when it
/// represents a Vibex placeholder, entity reference, or local file/image link.
///
/// External `http://` and `https://` links and `#fragment` anchors return
/// `None` so they stay ordinary prose hyperlinks.
pub fn classify_markdown_link(
    url: &str,
    label: &str,
    known: &[KnownInlineEntity],
) -> Option<InlineToken> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(token) = decode_inline_token_url(trimmed, label) {
        return Some(token);
    }
    if let Some(token) = classify_vibex_uri(trimmed, (!label.is_empty()).then_some(label), known) {
        return Some(token);
    }
    match markdown_link_kind(trimmed) {
        MarkdownLinkKind::Local => {
            let local = local_file_path(trimmed);
            let kind = if path_has_image_extension(&local) {
                InlineTokenKind::Image
            } else {
                InlineTokenKind::File
            };
            let display = if label.trim().is_empty() {
                compact_file_label(&local)
            } else {
                label.trim().to_string()
            };
            Some(InlineToken {
                kind,
                label: display,
                raw: label.to_string(),
                target: trimmed.to_string(),
                agent_identity: None,
            })
        }
        MarkdownLinkKind::Web | MarkdownLinkKind::Unsupported => None,
    }
}

/// Classify a `vibex://...` URI into an [`InlineToken`].
pub fn classify_vibex_uri(
    uri: &str,
    explicit_label: Option<&str>,
    known: &[KnownInlineEntity],
) -> Option<InlineToken> {
    let trimmed = uri.trim();
    if !trimmed.starts_with("vibex://") {
        return None;
    }
    // Bot and direct agent links are not part of `VibexUseResourceKind` yet,
    // so recognize them explicitly before falling back to `VibexUseRef::parse`.
    if let Some(bot_id) = trimmed.strip_prefix("vibex://bot/")
        && !bot_id.is_empty()
    {
        let matched = known
            .iter()
            .find(|entity| entity.kind == InlineTokenKind::Bot && entity.target == trimmed);
        let label = explicit_label
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .or_else(|| matched.map(|e| e.name.clone()))
            .unwrap_or_else(|| bot_id.to_string());
        return Some(InlineToken {
            kind: InlineTokenKind::Bot,
            label,
            raw: trimmed.to_string(),
            target: trimmed.to_string(),
            agent_identity: matched.and_then(|e| e.agent_identity.clone()),
        });
    }
    if let Some(agent_id) = trimmed.strip_prefix("vibex://agent/")
        && !agent_id.is_empty()
    {
        let matched = known.iter().find(|entity| {
            entity.kind == InlineTokenKind::Agent
                && (entity.target == trimmed || entity.agent_identity.as_deref() == Some(agent_id))
        });
        let label = explicit_label
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .or_else(|| matched.map(|e| e.name.clone()))
            .unwrap_or_else(|| agent_id.to_string());
        return Some(InlineToken {
            kind: InlineTokenKind::Agent,
            label,
            raw: trimmed.to_string(),
            target: trimmed.to_string(),
            agent_identity: matched
                .and_then(|e| e.agent_identity.clone())
                .or_else(|| Some(agent_id.to_string())),
        });
    }
    let parsed = VibexUseRef::parse(trimmed)?;
    let kind = match parsed.kind {
        VibexUseResourceKind::Session => InlineTokenKind::Session,
        VibexUseResourceKind::RuntimeOption | VibexUseResourceKind::Bot => InlineTokenKind::Agent,
        VibexUseResourceKind::UiSurface => InlineTokenKind::UiSurface,
        VibexUseResourceKind::Task
        | VibexUseResourceKind::Group
        | VibexUseResourceKind::Execution => InlineTokenKind::Task,
        VibexUseResourceKind::Resource => InlineTokenKind::Image,
        VibexUseResourceKind::Workspace
        | VibexUseResourceKind::Operation
        | VibexUseResourceKind::Catalog
        | VibexUseResourceKind::Job
        | VibexUseResourceKind::Worker => {
            return None;
        }
    };
    let matched = known
        .iter()
        .find(|entity| entity.kind == kind && entity.target == trimmed);
    let label = explicit_label
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .or_else(|| matched.map(|e| e.name.clone()))
        .unwrap_or_else(|| default_label_for(kind, &parsed.id));
    Some(InlineToken {
        kind,
        label,
        raw: trimmed.to_string(),
        target: trimmed.to_string(),
        agent_identity: matched.and_then(|e| e.agent_identity.clone()),
    })
}

/// Options controlling which inline token patterns [`scan_inline_tokens`]
/// recognizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InlineScanOptions {
    /// Recognize leading `/command` tokens (enabled for composer and user
    /// messages, disabled for AI replies so Unix paths are never misread).
    pub allow_slash_commands: bool,
    /// When `true`, skip matches touching the very end of the buffer so an
    /// incomplete token in a streaming reply does not flicker.
    pub streaming: bool,
}

impl InlineScanOptions {
    pub const USER_MESSAGE: Self = Self {
        allow_slash_commands: true,
        streaming: false,
    };

    pub const COMPOSER: Self = Self {
        allow_slash_commands: true,
        streaming: false,
    };

    pub const fn assistant_markdown(streaming: bool) -> Self {
        Self {
            allow_slash_commands: false,
            streaming,
        }
    }
}

/// Scan plain text `text` for inline placeholder and reference tokens.
///
/// Returned spans are non-overlapping and sorted by ascending byte offset.
pub fn scan_inline_tokens(
    text: &str,
    mentions: &[VibexUseMention],
    known: &[KnownInlineEntity],
    options: InlineScanOptions,
) -> Vec<InlineTokenSpan> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut spans = Vec::new();
    let mut offset = 0usize;
    let bytes = text.as_bytes();

    while offset < bytes.len() {
        let ch = text[offset..].chars().next().unwrap_or('\0');
        let at_boundary = is_token_start_boundary(text, offset);

        // 1. Bracketed placeholders: `[Image #1]`, `[Pasted: 40 lines]`
        if ch == '['
            && let Some((end, token)) = match_bracket_placeholder(text, offset)
            && !(options.streaming && end == bytes.len())
        {
            spans.push(InlineTokenSpan {
                start: offset,
                end,
                token,
            });
            offset = end;
            continue;
        }

        // 2. Bare `vibex://...` URIs
        if at_boundary
            && text[offset..].starts_with("vibex://")
            && let Some((end, token)) = match_vibex_uri(text, offset, known)
            && !(options.streaming && end == bytes.len())
        {
            spans.push(InlineTokenSpan {
                start: offset,
                end,
                token,
            });
            offset = end;
            continue;
        }

        // 3. `@` mentions: explicit `mentions`, known agents/bots/sessions, or `@file`
        if ch == '@'
            && at_boundary
            && let Some((end, token)) = match_at_mention(text, offset, mentions, known)
            && !(options.streaming && end == bytes.len())
        {
            spans.push(InlineTokenSpan {
                start: offset,
                end,
                token,
            });
            offset = end;
            continue;
        }

        // 4. Leading `/command` on a line (user messages and composer only)
        if options.allow_slash_commands
            && ch == '/'
            && is_line_start_after_whitespace(text, offset)
            && let Some((end, token)) = match_slash_command(text, offset)
            && !(options.streaming && end == bytes.len())
        {
            spans.push(InlineTokenSpan {
                start: offset,
                end,
                token,
            });
            offset = end;
            continue;
        }

        // 5. `$skill` references
        if ch == '$'
            && at_boundary
            && let Some((end, token)) = match_skill_token(text, offset)
            && !(options.streaming && end == bytes.len())
        {
            spans.push(InlineTokenSpan {
                start: offset,
                end,
                token,
            });
            offset = end;
            continue;
        }

        // 6. Bare known Bot names (e.g. `叫 记忆管理员。`) on safe boundaries
        if !known.is_empty()
            && let Some((end, token)) = match_bare_known_bot(text, offset, known)
            && !(options.streaming && end == bytes.len())
        {
            spans.push(InlineTokenSpan {
                start: offset,
                end,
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

/// Escape plain user text for Markdown while turning inline tokens into
/// `vibex-token://` Markdown links.
pub fn render_escaped_markdown_with_tokens(
    text: &str,
    mentions: &[VibexUseMention],
    known: &[KnownInlineEntity],
) -> String {
    let spans = scan_inline_tokens(text, mentions, known, InlineScanOptions::USER_MESSAGE);
    if spans.is_empty() {
        return escape_markdown_literal(text);
    }
    let mut output = String::with_capacity(text.len() + spans.len() * 48);
    let mut cursor = 0usize;
    for span in spans {
        if span.start > cursor {
            output.push_str(&escape_markdown_literal(&text[cursor..span.start]));
        }
        push_markdown_token_link(&mut output, &span.token);
        cursor = span.end;
    }
    if cursor < text.len() {
        output.push_str(&escape_markdown_literal(&text[cursor..]));
    }
    output
}

/// Annotate bare inline tokens in an AI reply's Markdown source into
/// `vibex-token://` links while leaving fenced code blocks, inline code spans,
/// existing Markdown links/images, and autolinks completely untouched.
pub fn annotate_markdown_inline_tokens(
    markdown: &str,
    known: &[KnownInlineEntity],
    streaming: bool,
) -> String {
    if markdown.is_empty() {
        return String::new();
    }
    let normalized = crate::markdown::normalize_emphasized_autolinks(markdown, streaming);
    // Fast path: if the original document has none of the inline-token trigger
    // characters, avoid scanning for inline tokens.
    if !markdown.contains('@')
        && !markdown.contains('[')
        && !markdown.contains('$')
        && !markdown.contains("vibex://")
    {
        return normalized;
    }

    let source = normalized.as_str();
    let options = InlineScanOptions::assistant_markdown(streaming);
    let mut out = String::with_capacity(source.len());
    let mut modified = false;
    let mut in_fence: Option<(u8, usize)> = None;
    let mut line_start = 0usize;

    while line_start < source.len() {
        let line_end = source[line_start..]
            .find('\n')
            .map(|rel| line_start + rel + 1)
            .unwrap_or(source.len());
        let line = &source[line_start..line_end];
        let trimmed_start = line.trim_start_matches([' ', '\t']);

        if let Some((fence_ch, fence_len)) = in_fence {
            out.push_str(line);
            if is_closing_fence(trimmed_start, fence_ch, fence_len) {
                in_fence = None;
            }
            line_start = line_end;
            continue;
        }
        if let Some(fence) = opening_fence(trimmed_start) {
            in_fence = Some(fence);
            out.push_str(line);
            line_start = line_end;
            continue;
        }

        // Process one non-fence line, skipping inline code spans, links, and autolinks.
        if annotate_markdown_line(line, known, options, &mut out) {
            modified = true;
        }
        line_start = line_end;
    }

    if modified { out } else { normalized }
}

fn push_markdown_token_link(out: &mut String, token: &InlineToken) {
    out.push('[');
    out.push_str(&escape_markdown_literal(&token.label));
    out.push_str("](");
    out.push_str(&encode_inline_token_url(token));
    out.push(')');
}

fn annotate_markdown_line(
    line: &str,
    known: &[KnownInlineEntity],
    options: InlineScanOptions,
    out: &mut String,
) -> bool {
    let bytes = line.as_bytes();
    let mut pos = 0usize;
    let mut plain_start = 0usize;
    let mut modified = false;

    while pos < bytes.len() {
        match bytes[pos] {
            b'`' => {
                // Flush prose before inline code span.
                if plain_start < pos {
                    modified |=
                        flush_plain_markdown_segment(&line[plain_start..pos], known, options, out);
                }
                let tick_len = bytes[pos..].iter().take_while(|&&b| b == b'`').count();
                let mut end = pos + tick_len;
                let mut closed = false;
                while end < bytes.len() {
                    if bytes[end] == b'`' {
                        let run = bytes[end..].iter().take_while(|&&b| b == b'`').count();
                        if run == tick_len {
                            end += run;
                            closed = true;
                            break;
                        }
                        end += run;
                    } else {
                        end += 1;
                    }
                }
                if !closed {
                    end = bytes.len();
                }
                out.push_str(&line[pos..end]);
                pos = end;
                plain_start = pos;
            }
            b'!' if pos + 1 < bytes.len() && bytes[pos + 1] == b'[' => {
                if let Some(end) = skip_markdown_link(line, pos + 1) {
                    if plain_start < pos {
                        modified |= flush_plain_markdown_segment(
                            &line[plain_start..pos],
                            known,
                            options,
                            out,
                        );
                    }
                    out.push_str(&line[pos..end]);
                    pos = end;
                    plain_start = pos;
                    continue;
                }
                pos += 1;
            }
            b'[' => {
                if let Some(end) = skip_markdown_link(line, pos) {
                    if plain_start < pos {
                        modified |= flush_plain_markdown_segment(
                            &line[plain_start..pos],
                            known,
                            options,
                            out,
                        );
                    }
                    out.push_str(&line[pos..end]);
                    pos = end;
                    plain_start = pos;
                    continue;
                }
                pos += 1;
            }
            b'<' => {
                if let Some(end) = skip_autolink(line, pos) {
                    if plain_start < pos {
                        modified |= flush_plain_markdown_segment(
                            &line[plain_start..pos],
                            known,
                            options,
                            out,
                        );
                    }
                    out.push_str(&line[pos..end]);
                    pos = end;
                    plain_start = pos;
                    continue;
                }
                pos += 1;
            }
            _ => {
                let ch = line[pos..].chars().next().unwrap_or('\0');
                pos += ch.len_utf8();
            }
        }
    }

    if plain_start < bytes.len() {
        modified |= flush_plain_markdown_segment(&line[plain_start..], known, options, out);
    }
    modified
}

fn flush_plain_markdown_segment(
    segment: &str,
    known: &[KnownInlineEntity],
    options: InlineScanOptions,
    out: &mut String,
) -> bool {
    let spans = scan_inline_tokens(segment, &[], known, options);
    if spans.is_empty() {
        out.push_str(segment);
        return false;
    }
    let mut cursor = 0usize;
    for span in spans {
        if span.start > cursor {
            out.push_str(&segment[cursor..span.start]);
        }
        push_markdown_token_link(out, &span.token);
        cursor = span.end;
    }
    if cursor < segment.len() {
        out.push_str(&segment[cursor..]);
    }
    true
}

fn opening_fence(trimmed: &str) -> Option<(u8, usize)> {
    let first = *trimmed.as_bytes().first()?;
    if !matches!(first, b'`' | b'~') {
        return None;
    }
    let count = trimmed.bytes().take_while(|&b| b == first).count();
    (count >= 3).then_some((first, count))
}

fn is_closing_fence(trimmed: &str, fence_ch: u8, fence_len: usize) -> bool {
    let count = trimmed.bytes().take_while(|&b| b == fence_ch).count();
    count >= fence_len && trimmed[count..].trim().is_empty()
}

fn skip_markdown_link(line: &str, open_bracket: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = open_bracket + 1;
    let mut depth = 1usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'[' => {
                depth += 1;
                i += 1;
            }
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    if depth != 0 || i + 1 >= bytes.len() {
        return None;
    }
    match bytes[i + 1] {
        b'(' => {
            let mut j = i + 2;
            let mut paren_depth = 1usize;
            while j < bytes.len() {
                match bytes[j] {
                    b'\\' => j += 2,
                    b'(' => {
                        paren_depth += 1;
                        j += 1;
                    }
                    b')' => {
                        paren_depth -= 1;
                        if paren_depth == 0 {
                            return Some(j + 1);
                        }
                        j += 1;
                    }
                    _ => j += 1,
                }
            }
            None
        }
        b'[' => {
            let close = line[i + 2..].find(']')?;
            Some(i + 2 + close + 1)
        }
        _ => None,
    }
}

fn skip_autolink(line: &str, open: usize) -> Option<usize> {
    let close = line[open + 1..].find('>')?;
    let inner = &line[open + 1..open + 1 + close];
    if inner.contains(char::is_whitespace) || !inner.contains("://") {
        return None;
    }
    Some(open + 1 + close + 1)
}

fn match_bracket_placeholder(text: &str, start: usize) -> Option<(usize, InlineToken)> {
    let rest = &text[start..];
    let close = rest.find(']')?;
    if close > 48 {
        return None;
    }
    let raw = &rest[..=close];
    if raw.contains('\n') {
        return None;
    }
    if is_image_placeholder(raw) {
        let inner = &raw[1..raw.len() - 1];
        return Some((
            start + close + 1,
            InlineToken {
                kind: InlineTokenKind::Image,
                label: inner.to_string(),
                raw: raw.to_string(),
                target: raw.to_string(),
                agent_identity: None,
            },
        ));
    }
    if is_paste_placeholder(raw) {
        let inner = &raw[1..raw.len() - 1];
        return Some((
            start + close + 1,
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

fn is_image_placeholder(raw: &str) -> bool {
    let Some(inner) = raw
        .strip_prefix("[Image #")
        .and_then(|s| s.strip_suffix(']'))
    else {
        return false;
    };
    !inner.is_empty() && inner.bytes().all(|b| b.is_ascii_digit())
}

fn is_paste_placeholder(raw: &str) -> bool {
    let Some(inner) = raw
        .strip_prefix("[Pasted: ")
        .and_then(|s| s.strip_suffix(']'))
    else {
        return false;
    };
    !inner.is_empty() && !inner.contains(['\n', '\r', ']'])
}

fn match_vibex_uri(
    text: &str,
    start: usize,
    known: &[KnownInlineEntity],
) -> Option<(usize, InlineToken)> {
    let rest = &text[start..];
    let mut end_rel = rest
        .find(|ch: char| {
            ch.is_whitespace() || matches!(ch, '<' | '>' | '"' | '\'' | '`' | '(' | ')' | '[' | ']')
        })
        .unwrap_or(rest.len());
    while end_rel > 0 {
        let candidate = &rest[..end_rel];
        let Some(last) = candidate.chars().next_back() else {
            break;
        };
        if matches!(
            last,
            '.' | ',' | ';' | ':' | '!' | '?' | '。' | '，' | '；' | '：' | '！' | '？' | '、'
        ) {
            end_rel -= last.len_utf8();
        } else {
            break;
        }
    }
    let uri = &rest[..end_rel];
    let token = classify_vibex_uri(uri, None, known)?;
    Some((start + end_rel, token))
}

fn match_at_mention(
    text: &str,
    start: usize,
    mentions: &[VibexUseMention],
    known: &[KnownInlineEntity],
) -> Option<(usize, InlineToken)> {
    let after_at = &text[start + 1..];
    if after_at.is_empty() {
        return None;
    }

    // 1. Explicit typed mentions carried by the message (longest label first).
    let mut best_mention: Option<(usize, InlineToken)> = None;
    for mention in mentions {
        let Some(raw_label) = mention.label.as_deref() else {
            continue;
        };
        let name = raw_label.trim().trim_start_matches('@').trim();
        if name.is_empty() {
            continue;
        }
        if let Some(matched_len) = match_name_prefix(after_at, name)
            && is_token_end_boundary(after_at, matched_len)
        {
            let end = start + 1 + matched_len;
            if best_mention
                .as_ref()
                .is_none_or(|(best_end, _)| end > *best_end)
            {
                let kind = match mention.kind {
                    VibexUseMentionKind::Agent => InlineTokenKind::Agent,
                    VibexUseMentionKind::Session => InlineTokenKind::Session,
                };
                let target = match mention.kind {
                    VibexUseMentionKind::Agent => mention.encode(),
                    VibexUseMentionKind::Session => mention.reference.as_uri(),
                };
                let agent_identity = mention
                    .agent_id
                    .as_ref()
                    .map(|id| id.as_str().to_string())
                    .or_else(|| {
                        known
                            .iter()
                            .find(|e| {
                                e.kind == InlineTokenKind::Agent
                                    && e.name.eq_ignore_ascii_case(name)
                            })
                            .and_then(|e| e.agent_identity.clone())
                    });
                best_mention = Some((
                    end,
                    InlineToken {
                        kind,
                        label: name.to_string(),
                        raw: text[start..end].to_string(),
                        target,
                        agent_identity,
                    },
                ));
            }
        }
    }
    if best_mention.is_some() {
        return best_mention;
    }

    // 2. Known Agents and Bots (longest name first).
    // Sessions are excluded from bare `@title` scanning: explicit `@session`
    // mentions are carried in `mentions` (step 1) and `vibex://session/...`
    // links resolve titles via `classify_vibex_uri`. Session titles are
    // free-form prose — and a new session's auto-derived title is literally
    // its first user message — so matching them here would swallow an entire
    // `@file ...` message into a single Session token.
    let mut best_known: Option<(usize, InlineToken)> = None;
    for entity in known {
        if !matches!(entity.kind, InlineTokenKind::Agent | InlineTokenKind::Bot) {
            continue;
        }
        let name = entity.name.trim().trim_start_matches('@').trim();
        if name.is_empty() {
            continue;
        }
        if let Some(matched_len) = match_name_prefix(after_at, name)
            && is_token_end_boundary(after_at, matched_len)
        {
            let end = start + 1 + matched_len;
            if best_known
                .as_ref()
                .is_none_or(|(best_end, _)| end > *best_end)
            {
                best_known = Some((
                    end,
                    InlineToken {
                        kind: entity.kind,
                        label: name.to_string(),
                        raw: text[start..end].to_string(),
                        target: entity.target.clone(),
                        agent_identity: entity.agent_identity.clone(),
                    },
                ));
            }
        }
    }
    if best_known.is_some() {
        return best_known;
    }

    // 3. `@path/to/file` mentions.
    let mut end_rel = after_at
        .find(|ch: char| {
            ch.is_whitespace()
                || matches!(
                    ch,
                    '<' | '>'
                        | '"'
                        | '\''
                        | '`'
                        | '('
                        | ')'
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | '，'
                        | '。'
                        | '、'
                        | '；'
                        | '：'
                        | '！'
                        | '？'
                        | '（'
                        | '）'
                        | '【'
                        | '】'
                )
        })
        .unwrap_or(after_at.len());
    while end_rel > 0 {
        let candidate = &after_at[..end_rel];
        let Some(last) = candidate.chars().next_back() else {
            break;
        };
        if matches!(last, '.' | ',' | ';' | ':' | '!' | '?') {
            end_rel -= last.len_utf8();
        } else {
            break;
        }
    }
    let candidate = &after_at[..end_rel];
    if looks_like_file_reference(candidate) {
        let kind = if path_has_image_extension(candidate) {
            InlineTokenKind::Image
        } else {
            InlineTokenKind::File
        };
        let end = start + 1 + end_rel;
        return Some((
            end,
            InlineToken {
                kind,
                label: candidate.to_string(),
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
    let first = after.chars().next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    let mut end_rel = first.len_utf8();
    for ch in after[end_rel..].chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | ':') {
            end_rel += ch.len_utf8();
        } else {
            break;
        }
    }
    if end_rel > 48 {
        return None;
    }
    // Reject paths like `/usr/bin/env`.
    if after[end_rel..].starts_with('/') {
        return None;
    }
    if !after[end_rel..].is_empty()
        && !after[end_rel..]
            .chars()
            .next()
            .is_some_and(char::is_whitespace)
    {
        return None;
    }
    let end = start + 1 + end_rel;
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
    let mut end_rel = first.len_utf8();
    for ch in after[end_rel..].chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | ':') {
            end_rel += ch.len_utf8();
        } else {
            break;
        }
    }
    if !(2..=48).contains(&end_rel) {
        return None;
    }
    let name = &after[..end_rel];
    // Skip ALL_CAPS environment variables such as `$HOME`, `$PATH`, `$CARGO_HOME`.
    if !name.bytes().any(|b| b.is_ascii_lowercase()) {
        return None;
    }
    if !is_token_end_boundary(after, end_rel) {
        return None;
    }
    let end = start + 1 + end_rel;
    let raw = &text[start..end];
    Some((
        end,
        InlineToken {
            kind: InlineTokenKind::Skill,
            label: raw.to_string(),
            raw: raw.to_string(),
            target: name.to_string(),
            agent_identity: None,
        },
    ))
}

fn looks_like_file_reference(candidate: &str) -> bool {
    if candidate.is_empty() || candidate.len() > 260 {
        return false;
    }
    if candidate.starts_with("http://") || candidate.starts_with("https://") {
        return false;
    }
    if candidate.contains('/') || candidate.contains('\\') {
        // Must have at least one non-slash path segment character.
        return candidate
            .chars()
            .any(|ch| ch.is_alphanumeric() || ch == '_');
    }
    let stripped = strip_line_col_suffix(candidate);
    let Some((stem, ext)) = stripped.rsplit_once('.') else {
        return false;
    };
    if stem.is_empty()
        || ext.is_empty()
        || ext.len() > 8
        || !ext.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return false;
    }
    // Avoid matching domain-like handles such as `@example.com` when no slash
    // is present.
    !matches!(
        ext.to_ascii_lowercase().as_str(),
        "com" | "org" | "net" | "io" | "dev" | "ai" | "cn" | "edu" | "gov" | "co" | "me" | "app"
    )
}

fn match_name_prefix(haystack: &str, needle: &str) -> Option<usize> {
    if haystack.starts_with(needle) {
        return Some(needle.len());
    }
    if needle.is_ascii() {
        let len = needle.len();
        if haystack.is_char_boundary(len) && haystack[..len].eq_ignore_ascii_case(needle) {
            return Some(len);
        }
    }
    None
}

fn is_token_start_boundary(text: &str, offset: usize) -> bool {
    if offset == 0 {
        return true;
    }
    let Some(prev) = text[..offset].chars().next_back() else {
        return true;
    };
    // Allow start after whitespace, ASCII punctuation (except email-ish word
    // chars), or CJK text/punctuation so Chinese prose like `叫@记忆管理员` or
    // `看@app.rs` still matches cleanly.
    if prev.is_whitespace() {
        return true;
    }
    if prev.is_ascii_alphanumeric() || matches!(prev, '_' | '-' | '.') {
        return false;
    }
    true
}

fn is_token_end_boundary(text: &str, offset: usize) -> bool {
    if offset >= text.len() {
        return true;
    }
    let Some(next) = text[offset..].chars().next() else {
        return true;
    };
    if next.is_whitespace() {
        return true;
    }
    if next.is_ascii_alphanumeric() || matches!(next, '_' | '-' | '/') {
        return false;
    }
    true
}

fn is_line_start_after_whitespace(text: &str, offset: usize) -> bool {
    let line_start = text[..offset].rfind('\n').map(|ix| ix + 1).unwrap_or(0);
    text[line_start..offset]
        .chars()
        .all(|ch| ch == ' ' || ch == '\t')
}

fn strip_line_col_suffix(source: &str) -> &str {
    let Some((without_last, last)) = source.rsplit_once(':') else {
        return source;
    };
    if last.is_empty() || !last.bytes().all(|b| b.is_ascii_digit()) {
        return source;
    }
    let Some((without_line, line)) = without_last.rsplit_once(':') else {
        return without_last;
    };
    if !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()) {
        without_line
    } else {
        without_last
    }
}

/// Default visual column budget for a side-chat mention's parent session title.
///
/// Counts CJK / wide characters as 2 columns and ASCII as 1 column (7 CJK chars
/// or 14 ASCII chars before `…`) so the `"Side Chat"` / `"侧聊"` tag remains
/// prominent and never gets crowded out by a long main-session title.
pub const SIDE_CHAT_PARENT_TITLE_MAX_COLS: usize = 14;

/// Whether `title` is a canonical localized Side Chat title (`Side Chat` / `侧聊` / `側聊`).
pub fn is_side_chat_base_title(title: &str) -> bool {
    matches!(title.trim(), "Side Chat" | "侧聊" | "側聊")
}

/// Truncates a parent session title to at most `max_display_cols` display
/// columns (CJK / wide characters = 2, ASCII = 1), collapsing whitespace and
/// appending `…` only when truncated.
pub fn truncate_side_chat_parent_title(title: &str, max_display_cols: usize) -> String {
    let collapsed = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() || max_display_cols == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut cols = 0usize;
    for ch in collapsed.chars() {
        let width = if ch.is_ascii() { 1 } else { 2 };
        if cols + width > max_display_cols {
            let trimmed = out.trim_end();
            return format!("{trimmed}…");
        }
        out.push(ch);
        cols += width;
    }
    out
}

/// Formats a side-chat reference label (without leading `@`) combining the side
/// chat title with a compact parent main-chat title, e.g. `侧聊 · 主会话标题…`.
pub fn format_side_chat_mention_label(side_chat_title: &str, parent_title: Option<&str>) -> String {
    let base = side_chat_title.trim().trim_start_matches('@').trim();
    let base = if base.is_empty() { "Side Chat" } else { base };
    let Some(parent) = parent_title
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return base.to_string();
    };
    let short_parent = truncate_side_chat_parent_title(parent, SIDE_CHAT_PARENT_TITLE_MAX_COLS);
    if short_parent.is_empty() {
        base.to_string()
    } else {
        format!("{base} · {short_parent}")
    }
}

/// Splits a side-chat mention label (with or without leading `@`) into
/// `(side_chat_tag, optional_parent_title)` when the label begins with a
/// canonical Side Chat title (`Side Chat` / `侧聊` / `側聊`).
pub fn split_side_chat_mention_label(label: &str) -> Option<(&str, Option<&str>)> {
    let trimmed = label.trim().trim_start_matches('@').trim();
    if is_side_chat_base_title(trimmed) {
        return Some((trimmed, None));
    }
    let (prefix, suffix) = trimmed.split_once(" · ")?;
    let prefix = prefix.trim();
    let suffix = suffix.trim();
    if is_side_chat_base_title(prefix) {
        Some((prefix, (!suffix.is_empty()).then_some(suffix)))
    } else {
        None
    }
}

fn compact_file_label(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .find(|segment| !segment.is_empty())
        .unwrap_or(path)
        .to_string()
}

fn default_label_for(kind: InlineTokenKind, id: &str) -> String {
    let short = if id.len() > 24 {
        let mut cut = 24;
        while cut > 0 && !id.is_char_boundary(cut) {
            cut -= 1;
        }
        &id[..cut]
    } else {
        id
    };
    match kind {
        InlineTokenKind::Session => {
            if short.is_empty() {
                "Session".to_string()
            } else {
                short.to_string()
            }
        }
        InlineTokenKind::Bot => {
            if short.is_empty() {
                "Bot".to_string()
            } else {
                short.to_string()
            }
        }
        InlineTokenKind::Agent => {
            if short.is_empty() {
                "Agent".to_string()
            } else {
                short.to_string()
            }
        }
        InlineTokenKind::UiSurface => "UI Card".to_string(),
        InlineTokenKind::Task => "Task".to_string(),
        InlineTokenKind::Image => "Image".to_string(),
        InlineTokenKind::File => compact_file_label(id),
        InlineTokenKind::Paste => "Pasted".to_string(),
        InlineTokenKind::Command | InlineTokenKind::Skill => id.to_string(),
    }
}

fn pct_encode_into(input: &str, out: &mut String) {
    for &byte in input.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
}

fn pct_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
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

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{AgentId, VibexSessionId};

    #[test]
    fn encodes_and_decodes_inline_token_url_round_trip() {
        let token = InlineToken {
            kind: InlineTokenKind::Bot,
            label: "记忆管理员".into(),
            raw: "@记忆管理员".into(),
            target: "vibex://bot/bot_mem_01".into(),
            agent_identity: None,
        };
        let url = encode_inline_token_url(&token);
        let decoded = decode_inline_token_url(&url, "记忆管理员").expect("decoded token");
        assert_eq!(decoded, token);
    }

    #[test]
    fn scans_user_message_with_mentions_files_images_commands_and_skills() {
        let agent = VibexUseMention::agent(
            &AgentId::parse("claude").unwrap(),
            &VibexUseRef::runtime_option("opt_claude"),
            Some("@Claude Code"),
        );
        let session = VibexUseMention::session(
            &VibexSessionId::parse("session_a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4").unwrap(),
            Some("@Release Notes"),
        );
        let text = "/review 请让 @Claude Code 参考 @Release Notes 和 @apps/desktop/src/app.rs 以及 [Image #1] 用 $gpui-kit 检查";
        let spans = scan_inline_tokens(
            text,
            &[agent, session],
            &[],
            InlineScanOptions::USER_MESSAGE,
        );
        let kinds: Vec<(InlineTokenKind, &str)> = spans
            .iter()
            .map(|span| (span.token.kind, span.token.label.as_str()))
            .collect();
        assert_eq!(
            kinds,
            vec![
                (InlineTokenKind::Command, "/review"),
                (InlineTokenKind::Agent, "Claude Code"),
                (InlineTokenKind::Session, "Release Notes"),
                (InlineTokenKind::File, "apps/desktop/src/app.rs"),
                (InlineTokenKind::Image, "Image #1"),
                (InlineTokenKind::Skill, "$gpui-kit"),
            ]
        );
    }

    #[test]
    fn does_not_false_positive_on_emails_prices_or_env_vars() {
        let text = "Email user@example.com costs $100 with $HOME and /usr/bin/env";
        let spans = scan_inline_tokens(text, &[], &[], InlineScanOptions::USER_MESSAGE);
        assert!(spans.is_empty(), "unexpected spans: {spans:?}");
    }

    #[test]
    fn annotates_assistant_markdown_while_skipping_code_and_existing_links() {
        let known = vec![
            KnownInlineEntity::bot("记忆管理员", "bot_mem_1"),
            KnownInlineEntity::agent("Claude", "vibex://agent/claude", Some("claude".into())),
        ];
        let source = "Master，记忆管理 bot 建好了，叫 @记忆管理员。\n\n```rust\n// @记忆管理员\nlet x = \"@apps/desktop/src/app.rs\";\n```\n\n看 `@Claude` 和 [已有链接](https://example.com) 以及 @apps/desktop/src/app.rs。";
        let annotated = annotate_markdown_inline_tokens(source, &known, false);
        assert!(annotated.contains("vibex-token://bot?target=vibex%3A%2F%2Fbot%2Fbot_mem_1"));
        assert!(annotated.contains("vibex-token://file?target=apps%2Fdesktop%2Fsrc%2Fapp.rs"));
        // Inside fenced code and inline code must stay literal.
        assert!(annotated.contains("// @记忆管理员"));
        assert!(annotated.contains("`@Claude`"));
        assert!(annotated.contains("[已有链接](https://example.com)"));
    }

    #[test]
    fn classifies_vibex_and_local_markdown_links_but_keeps_web_links() {
        let known = vec![KnownInlineEntity::bot("记忆管理员", "bot_mem_1")];
        let bot = classify_markdown_link("vibex://bot/bot_mem_1", "记忆管理员", &known)
            .expect("bot link");
        assert_eq!(bot.kind, InlineTokenKind::Bot);
        assert_eq!(bot.label, "记忆管理员");

        let file =
            classify_markdown_link("apps/desktop/src/app.rs#L10", "app.rs", &known).expect("file");
        assert_eq!(file.kind, InlineTokenKind::File);

        let image =
            classify_markdown_link("screenshots/demo.png", "demo.png", &known).expect("image");
        assert_eq!(image.kind, InlineTokenKind::Image);

        assert!(classify_markdown_link("https://example.com", "Example", &known).is_none());
    }

    #[test]
    fn auto_session_title_does_not_swallow_at_file_user_message() {
        let message = "@仲裁文书公告.zip 这个 zip 里有大量的劳动纠纷仲裁案例，你帮我把这些 PDF 案例放入到 @flex-work-ai 项目的知识库（PG）中，用于 AI 回答可以查询作为案例进行引用";
        let session_id = "session_a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4";
        let known = vec![
            // Simulates the current session's auto-derived title right after sending
            // the first message (starts with `@file ...`).
            KnownInlineEntity::session(message, session_id),
            // Simulates another session whose title matches the unprefixed text.
            KnownInlineEntity::session(
                message.trim_start_matches('@'),
                "session_b1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4",
            ),
        ];

        let spans = scan_inline_tokens(message, &[], &known, InlineScanOptions::USER_MESSAGE);
        assert_eq!(spans.len(), 1, "unexpected spans: {spans:?}");
        assert_eq!(spans[0].start, 0);
        assert_eq!(spans[0].end, "@仲裁文书公告.zip".len());
        assert_eq!(spans[0].token.kind, InlineTokenKind::File);
        assert_eq!(spans[0].token.label, "仲裁文书公告.zip");
        assert_eq!(spans[0].token.target, "仲裁文书公告.zip");

        // `vibex://session/...` URIs still resolve their display title via `known`.
        let uri_text = format!("请查看 vibex://session/{session_id}");
        let uri_spans = scan_inline_tokens(&uri_text, &[], &known, InlineScanOptions::USER_MESSAGE);
        assert_eq!(uri_spans.len(), 1, "unexpected uri spans: {uri_spans:?}");
        assert_eq!(uri_spans[0].token.kind, InlineTokenKind::Session);
        assert_eq!(uri_spans[0].token.label, message);
    }

    #[test]
    fn annotate_markdown_normalizes_bold_autolinks_even_on_fast_path() {
        let plain_bold = "**https://example.com/a?x=1**后续中文";
        let annotated = annotate_markdown_inline_tokens(plain_bold, &[], false);
        assert_eq!(
            crate::markdown::resources(&annotated)
                .into_iter()
                .map(|r| r.url)
                .collect::<Vec<_>>(),
            vec!["https://example.com/a?x=1"]
        );
        assert_eq!(
            crate::markdown::plain_text(&annotated),
            "https://example.com/a?x=1后续中文"
        );

        let known = vec![KnownInlineEntity::bot("助手", "bot_1")];
        let mixed = "请 @助手 查看 ***https://example.com/a*** (说明)";
        let mixed_annotated = annotate_markdown_inline_tokens(mixed, &known, false);
        let urls: Vec<_> = crate::markdown::resources(&mixed_annotated)
            .into_iter()
            .map(|r| r.url)
            .collect();
        assert!(urls.iter().any(|u| u.starts_with("vibex-token://bot")));
        assert!(urls.iter().any(|u| u == "https://example.com/a"));
        assert_eq!(
            crate::markdown::plain_text(&mixed_annotated),
            "请 助手 查看 https://example.com/a (说明)"
        );
    }

    #[test]
    fn side_chat_mention_label_truncates_parent_without_hiding_side_chat() {
        assert_eq!(
            format_side_chat_mention_label("侧聊", Some("修复打开侧聊时轮次预览条抽搐问题")),
            "侧聊 · 修复打开侧聊时…"
        );
        assert_eq!(
            format_side_chat_mention_label("侧聊", Some("短标题")),
            "侧聊 · 短标题"
        );
        assert_eq!(
            format_side_chat_mention_label("Side Chat", Some("Investigate mobile mention routing")),
            "Side Chat · Investigate mo…"
        );
        assert_eq!(
            split_side_chat_mention_label("@侧聊 · 修复打开侧聊时…"),
            Some(("侧聊", Some("修复打开侧聊时…")))
        );
        assert_eq!(split_side_chat_mention_label("侧聊"), Some(("侧聊", None)));
        assert_eq!(split_side_chat_mention_label("普通会话 · 详情"), None);

        let sid = vibex_core::VibexSessionId::new();
        let mention = VibexUseMention::session(&sid, Some("@侧聊 · 修复打开侧聊时…"));
        let msg = "你看下 @侧聊 · 修复打开侧聊时… 中聊的内容";
        let spans = scan_inline_tokens(msg, &[mention], &[], InlineScanOptions::USER_MESSAGE);
        assert_eq!(spans.len(), 1, "unexpected spans: {spans:?}");
        assert_eq!(spans[0].token.kind, InlineTokenKind::Session);
        assert_eq!(spans[0].token.label, "侧聊 · 修复打开侧聊时…");
        assert_eq!(
            spans[0].token.target,
            format!("vibex://session/{}", sid.as_str())
        );
    }

    #[test]
    fn attachment_is_image_handles_data_uris_without_scanning_non_image_payloads() {
        let data_img = MessageAttachment {
            label: "clip".to_string(),
            mime_type: None,
            uri: Some("  DATA:Image/PNG;base64,AAAA".to_string()),
            inline_text_offset: None,
        };
        assert!(attachment_is_image(&data_img));

        let non_image_data = MessageAttachment {
            label: "blob".to_string(),
            mime_type: None,
            uri: Some("data:application/octet-stream;base64,AAAA.png".to_string()),
            inline_text_offset: None,
        };
        assert!(!attachment_is_image(&non_image_data));

        let utf8_uri = MessageAttachment {
            label: "说明".to_string(),
            mime_type: None,
            uri: Some("中文路径/文档.txt".to_string()),
            inline_text_offset: None,
        };
        assert!(!attachment_is_image(&utf8_uri));

        let pasted = MessageAttachment {
            label: "Pasted · 15 lines".to_string(),
            mime_type: Some(vibex_core::PASTED_TEXT_ATTACHMENT_MIME_TYPE.to_string()),
            uri: Some("file:///tmp/clipboard-paste-abc.txt".to_string()),
            inline_text_offset: Some(0),
        };
        assert_eq!(classify_attachment(&pasted), InlineTokenKind::Paste);
        assert!(!attachment_is_image(&pasted));
    }
}
