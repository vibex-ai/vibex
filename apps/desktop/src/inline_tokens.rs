//! Inline placeholder and reference token rendering for the desktop workbench.
//!
//! Renders typed references (Agents, Bots, sessions, files, images, pasted
//! blocks, slash commands, skills, UI surfaces, delegated tasks) with a
//! semantic colored icon and matching medium-weight text across:
//! - the composer's atomic inline tokens and attachment overlay chips,
//! - user message bubbles, and
//! - AI / Bot Markdown replies.

use std::{
    cell::Cell,
    collections::{BTreeMap, HashMap},
    future::Future,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex, OnceLock},
};

use gpui::{
    AnyElement, App, Asset, Bounds, ClipboardItem, ElementId, FontWeight, Hsla, ImageCacheError,
    InteractiveElement as _, IntoElement as _, MouseButton, ObjectFit, ParentElement as _, Pixels,
    RenderImage, Rgba, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, Window, canvas, div, img, prelude::FluentBuilder as _, px,
};
use gpui_base::text::{
    InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin,
    markdown_ast::Node as MarkdownAst,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, h_flex,
    hover_card::{HoverCard, HoverCardState},
    input::InlineTokenContext,
    menu::{ContextMenuExt as _, PopupMenuItem},
    tooltip::Tooltip,
};
use vibex_core::{BotAvatar, BotAvatarKind, BotExpressionState, FileEntryKind};
use vibex_desktop_model::{FileIconKind, file_icon_descriptor};
use vibex_ui::{
    bot_avatar::{AvatarRenderPalette, AvatarRgba, render_bot_avatar_svg},
    file_preview::{
        WorkspaceFileIndex, normalize_relative_slash_path, parse_file_target_with_range,
        resolve_inline_code_file_ref, strip_workspace_root,
    },
    inline_token::{
        InlineToken, InlineTokenKind, KnownInlineEntity, SIDE_CHAT_PARENT_TITLE_MAX_COLS,
        classify_composer_token, classify_markdown_link, decode_inline_token_url,
        split_side_chat_mention_label, truncate_side_chat_parent_title,
    },
};

use crate::assets::{agent_brand_icon, file_icon};
use crate::file_hover_preview::{
    FILE_HOVER_CLOSE_DELAY, FILE_HOVER_OPEN_DELAY, FileHoverTarget, resolve_file_hover_anchor,
};
use crate::locale::{ResolvedLocale, text_for};

const PLUGIN_NAME: &str = "vibex-inline-token";
const BOT_AVATAR_SVG_INTRINSIC_SIZE: u32 = 64;
const BOT_AVATAR_SVG_CACHE_LIMIT: usize = 128;

/// Invoked when the user clicks an inline token inside a rendered message.
pub(super) type InlineTokenActivate = Arc<dyn Fn(InlineToken, &mut Window, &mut App) + Send + Sync>;

/// Invoked when the user clicks an inline attachment link (`vibex-attachment:N`).
pub(super) type InlineAttachmentActivate = Arc<dyn Fn(String, &mut Window, &mut App) + Send + Sync>;

/// Builds an interactive hover preview card for an inline attachment chip
/// (such as a collapsed pasted-text block).
pub(super) type InlineAttachmentHoverRender = Arc<
    dyn Fn(String, gpui::WeakEntity<HoverCardState>, &mut Window, &mut App) -> Option<AnyElement>
        + Send
        + Sync,
>;

/// Invoked when a file chip hover card opens so the workbench can ensure the
/// file/folder preview payload is loaded into the shared cache.
pub(super) type FileHoverOpenCallback = Arc<dyn Fn(FileHoverTarget, &mut App) + Send + Sync>;

/// Builds the live file/folder hover preview card inside an open `HoverCard`.
pub(super) type FileHoverRenderCallback = Arc<
    dyn Fn(FileHoverTarget, gpui::WeakEntity<HoverCardState>, &mut Window, &mut App) -> AnyElement
        + Send
        + Sync,
>;

/// Optional interactive hover preview wiring for inline file reference chips.
#[derive(Clone)]
pub(super) struct FileHoverProvider {
    pub enabled: bool,
    pub workspace_index: Arc<WorkspaceFileIndex>,
    pub on_hover_open: FileHoverOpenCallback,
    pub render_preview: FileHoverRenderCallback,
}

fn syntax_color(style: Option<gpui_component::highlighter::ThemeStyle>) -> Option<Hsla> {
    style.and_then(|entry| gpui::HighlightStyle::from(entry).color)
}

fn is_chromatic(color: Hsla) -> bool {
    color.s >= 0.08
}

/// Distinct semantic foreground color for each inline token category, derived
/// from the user's active theme palette so icons and labels change harmoniously
/// whenever the theme switches (built-in or custom).
pub(crate) fn inline_token_color(kind: InlineTokenKind, cx: &App) -> Hsla {
    let theme = cx.theme();
    let syntax = &theme.highlight_theme.style.syntax;
    match kind {
        InlineTokenKind::Agent | InlineTokenKind::Bot => {
            let link = syntax_color(syntax.link_text);
            let image = syntax_color(syntax.string);
            let keyword = syntax_color(syntax.keyword).filter(|c| is_chromatic(*c));
            let function = syntax_color(syntax.function).filter(|c| is_chromatic(*c));
            match link {
                Some(color) if Some(color) != image => color,
                _ => keyword.or(function).or(link).unwrap_or(theme.blue),
            }
        }
        InlineTokenKind::Session | InlineTokenKind::Skill => syntax_color(syntax.type_)
            .or_else(|| syntax_color(syntax.constructor))
            .unwrap_or(theme.magenta),
        InlineTokenKind::File => syntax_color(syntax.attribute)
            .or_else(|| syntax_color(syntax.link_uri))
            .unwrap_or(theme.cyan),
        InlineTokenKind::Image => syntax_color(syntax.string)
            .or_else(|| syntax_color(syntax.string_escape))
            .unwrap_or(theme.green),
        InlineTokenKind::Paste => syntax_color(syntax.constant)
            .or_else(|| syntax_color(syntax.number))
            .unwrap_or(theme.warning),
        InlineTokenKind::Command => theme.warning,
        InlineTokenKind::UiSurface | InlineTokenKind::Task => syntax_color(syntax.function)
            .or_else(|| syntax_color(syntax.keyword).filter(|c| is_chromatic(*c)))
            .unwrap_or(theme.info),
    }
}

/// Fully opaque (`alpha == 1.0`) tinted chip surface over the active composer
/// plate.
///
/// Composer attachment overlays and atomic tokens are painted directly over the
/// input's text layout; keeping the composited surface strictly opaque prevents
/// underlying marker text (such as `attachment_…_vbx`) from bleeding through in
/// any theme or wallpaper mode.
pub(super) fn inline_token_opaque_chip_bg(color: Hsla, tint_opacity: f32, cx: &App) -> Hsla {
    let base = crate::theme::semantic_color("composer-surface", cx.theme().is_dark()).alpha(1.0);
    base.blend(color.opacity(tint_opacity)).alpha(1.0)
}

fn hash_bot_avatar(avatar: &BotAvatar, dark: bool, hasher: &mut impl Hasher) {
    dark.hash(hasher);
    avatar.revision.hash(hasher);
    avatar.tile_color.hash(hasher);
    avatar.outfit.hash(hasher);
    match &avatar.kind {
        BotAvatarKind::Silhouette { spec } => {
            0u8.hash(hasher);
            spec.id.hash(hasher);
            spec.body_path.hash(hasher);
            spec.eyes.x.to_bits().hash(hasher);
            spec.eyes.y.to_bits().hash(hasher);
            spec.eyes.spacing.to_bits().hash(hasher);
            spec.eyes.scale.to_bits().hash(hasher);
        }
        BotAvatarKind::CustomImage { asset_path, crop } => {
            1u8.hash(hasher);
            asset_path.hash(hasher);
            crop.zoom.to_bits().hash(hasher);
            crop.focus_x.to_bits().hash(hasher);
            crop.focus_y.to_bits().hash(hasher);
        }
        BotAvatarKind::Emoji { emoji } => {
            2u8.hash(hasher);
            emoji.hash(hasher);
        }
    }
}

fn bot_avatar_fingerprint(avatar: &BotAvatar, dark: bool) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hash_bot_avatar(avatar, dark, &mut hasher);
    hasher.finish()
}

fn bot_avatar_svg_cache() -> &'static Mutex<HashMap<u64, Arc<[u8]>>> {
    static CACHE: OnceLock<Mutex<HashMap<u64, Arc<[u8]>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached_bot_avatar_svg_bytes(avatar: &BotAvatar, dark: bool) -> (u64, Arc<[u8]>) {
    let fingerprint = bot_avatar_fingerprint(avatar, dark);
    let cache = bot_avatar_svg_cache();
    {
        let guard = cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(bytes) = guard.get(&fingerprint) {
            return (fingerprint, bytes.clone());
        }
    }
    let svg = render_bot_avatar_svg(
        avatar,
        BotExpressionState::Idle,
        dark,
        BOT_AVATAR_SVG_INTRINSIC_SIZE,
    );
    let bytes: Arc<[u8]> = Arc::from(svg.into_bytes());
    let mut guard = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if guard.len() >= BOT_AVATAR_SVG_CACHE_LIMIT {
        guard.clear();
    }
    guard.insert(fingerprint, bytes.clone());
    (fingerprint, bytes)
}

#[derive(Clone, Debug)]
struct BotAvatarSvgSource {
    fingerprint: u64,
    logical_size_bits: u32,
    bytes: Arc<[u8]>,
}

impl PartialEq for BotAvatarSvgSource {
    fn eq(&self, other: &Self) -> bool {
        self.fingerprint == other.fingerprint
            && self.logical_size_bits == other.logical_size_bits
            && self.bytes.len() == other.bytes.len()
    }
}

impl Eq for BotAvatarSvgSource {}

impl Hash for BotAvatarSvgSource {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.fingerprint.hash(state);
        self.logical_size_bits.hash(state);
    }
}

enum BotAvatarSvgAsset {}

impl Asset for BotAvatarSvgAsset {
    type Source = BotAvatarSvgSource;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(
        source: Self::Source,
        cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        let svg_renderer = cx.svg_renderer();
        async move {
            let logical_size = f32::from_bits(source.logical_size_bits);
            svg_renderer
                .render_single_frame(
                    &source.bytes,
                    logical_size / BOT_AVATAR_SVG_INTRINSIC_SIZE as f32,
                )
                .map_err(Into::into)
        }
    }
}

fn avatar_rgba_to_hsla(rgba: AvatarRgba) -> Hsla {
    Hsla::from(Rgba {
        r: f32::from(rgba.r) / 255.0,
        g: f32::from(rgba.g) / 255.0,
        b: f32::from(rgba.b) / 255.0,
        a: rgba.a,
    })
}

fn linearize_srgb(channel: f32) -> f32 {
    if channel <= 0.03928 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

fn hsla_relative_luminance(color: Hsla) -> f32 {
    let rgba = Rgba::from(color);
    0.2126 * linearize_srgb(rgba.r)
        + 0.7152 * linearize_srgb(rgba.g)
        + 0.0722 * linearize_srgb(rgba.b)
}

/// Adapts a Bot mascot's primary body color so inline text matches the avatar's
/// signature hue and tone while staying legible on light and dark surfaces.
fn adapt_bot_color_for_surface(body: AvatarRgba, dark: bool) -> Hsla {
    let base = avatar_rgba_to_hsla(AvatarRgba::rgb(body.r, body.g, body.b));
    let lum = hsla_relative_luminance(base);

    if dark {
        // Dark surface (~#141417, Y≈0.01): require >= 4.5:1 contrast (Y >= 0.22).
        const MIN_DARK_LUMINANCE: f32 = 0.22;
        if lum >= MIN_DARK_LUMINANCE {
            return base;
        }
        if base.s < 0.08 {
            return gpui::hsla(base.h, base.s, 0.80, 1.0);
        }
        let mut lo = base.l;
        let mut hi = 0.88_f32;
        for _ in 0..12 {
            let mid = (lo + hi) * 0.5;
            if hsla_relative_luminance(gpui::hsla(base.h, base.s, mid, 1.0)) >= MIN_DARK_LUMINANCE {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        gpui::hsla(base.h, base.s, hi, 1.0)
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
            if hsla_relative_luminance(gpui::hsla(base.h, base.s, mid, 1.0)) <= MAX_LIGHT_LUMINANCE
            {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        gpui::hsla(base.h, base.s, lo, 1.0)
    }
}

/// Returns the foreground text color matching a Bot avatar's primary body color
/// with light/dark readability adaptation.
pub(super) fn bot_avatar_inline_text_color(avatar: &BotAvatar, dark: bool) -> Hsla {
    let body = AvatarRenderPalette::from_bot_color(avatar.tile_color, dark).body_front;
    adapt_bot_color_for_surface(body, dark)
}

/// Resolves the foreground color for an inline token, matching Bot references
/// to the Bot avatar's primary body color when available.
pub(super) fn resolved_inline_token_color(
    kind: InlineTokenKind,
    bot_avatar: Option<&BotAvatar>,
    cx: &App,
) -> Hsla {
    if kind == InlineTokenKind::Bot
        && let Some(avatar) = bot_avatar
    {
        return bot_avatar_inline_text_color(avatar, cx.theme().is_dark());
    }
    inline_token_color(kind, cx)
}

/// Returns `(badge_bg, badge_border, primary_accent)` for a Bot's visual palette.
pub(super) fn bot_avatar_accent_colors(avatar: &BotAvatar, cx: &App) -> (Hsla, Hsla, Hsla) {
    let palette = AvatarRenderPalette::from_bot_color(avatar.tile_color, cx.theme().is_dark());
    (
        avatar_rgba_to_hsla(palette.badge_bg),
        avatar_rgba_to_hsla(palette.badge_border),
        avatar_rgba_to_hsla(palette.body_front),
    )
}

/// Renders a Bot's visual identity (3D silhouette, emoji badge, or custom image)
/// at inline token scale.
pub(super) fn render_bot_avatar_icon(avatar: &BotAvatar, size: Pixels, cx: &App) -> AnyElement {
    let dark = cx.theme().is_dark();
    match &avatar.kind {
        BotAvatarKind::Emoji { emoji } if !emoji.trim().is_empty() => {
            let palette = AvatarRenderPalette::from_bot_color(avatar.tile_color, dark);
            let font_px = (f32::from(size) * 0.68).max(9.0);
            div()
                .size(size)
                .flex_none()
                .rounded_full()
                .bg(avatar_rgba_to_hsla(palette.badge_bg))
                .border_1()
                .border_color(avatar_rgba_to_hsla(palette.badge_border))
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .text_size(px(font_px))
                .line_height(size)
                .child(emoji.trim().to_string())
                .into_any_element()
        }
        BotAvatarKind::CustomImage { asset_path, .. }
            if !asset_path.trim().is_empty() && Path::new(asset_path.trim()).is_file() =>
        {
            img(PathBuf::from(asset_path.trim()))
                .size(size)
                .rounded_full()
                .object_fit(ObjectFit::Cover)
                .flex_none()
                .into_any_element()
        }
        _ => {
            let (fingerprint, bytes) = cached_bot_avatar_svg_bytes(avatar, dark);
            let source = BotAvatarSvgSource {
                fingerprint,
                logical_size_bits: f32::from(size).to_bits(),
                bytes,
            };
            img(move |window: &mut Window, cx: &mut App| {
                window.get_asset::<BotAvatarSvgAsset>(&source, cx)
            })
            .size(size)
            .flex_none()
            .into_any_element()
        }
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
    let decoded = percent_encoding::percent_decode_str(basename).decode_utf8_lossy();
    let kind = file_icon_descriptor(decoded.as_ref(), FileEntryKind::File).kind;
    if matches!(kind, FileIconKind::File | FileIconKind::Other) {
        None
    } else {
        Some(kind)
    }
}

/// Resolves the dedicated [`FileIconKind`] for a file reference from its
/// target path/URI (preferred) or visible label, returning `None` when no
/// specific file icon applies so the caller falls back to the generic glyph.
pub(super) fn resolve_file_icon_kind(
    target: Option<&str>,
    label: Option<&str>,
) -> Option<FileIconKind> {
    target
        .and_then(file_icon_kind_for_hint)
        .or_else(|| label.and_then(file_icon_kind_for_hint))
}

/// Renders the icon paired with an inline token at `size` and tinted with `color`.
///
/// File tokens with a recognized [`FileIconKind`] use that file type's own
/// glyph and semantic icon color, falling back to the generic file glyph tinted
/// with `color` when no specific file icon matches.
pub(super) fn inline_token_icon(
    kind: InlineTokenKind,
    agent_identity: Option<&str>,
    bot_avatar: Option<&BotAvatar>,
    file_icon_kind: Option<FileIconKind>,
    size: Pixels,
    color: Hsla,
    cx: &App,
) -> AnyElement {
    match kind {
        InlineTokenKind::Agent => {
            if let Some(identity) = agent_identity.filter(|s| !s.trim().is_empty()) {
                agent_brand_icon(identity, size, Some(color))
            } else {
                Icon::new(IconName::Bot)
                    .size(size)
                    .text_color(color)
                    .into_any_element()
            }
        }
        InlineTokenKind::Bot => {
            if let Some(avatar) = bot_avatar {
                render_bot_avatar_icon(avatar, size, cx)
            } else {
                Icon::new(IconName::Bot)
                    .size(size)
                    .text_color(color)
                    .into_any_element()
            }
        }
        InlineTokenKind::Session => Icon::default()
            .path("icons/vibex/message-square.svg")
            .size(size)
            .text_color(color)
            .into_any_element(),
        InlineTokenKind::File => {
            if let Some(file_kind) = file_icon_kind {
                file_icon(file_kind, cx).size(size).into_any_element()
            } else {
                Icon::default()
                    .path("icons/vibex/file-text.svg")
                    .size(size)
                    .text_color(color)
                    .into_any_element()
            }
        }
        InlineTokenKind::Image => Icon::default()
            .path("icons/vibex/image.svg")
            .size(size)
            .text_color(color)
            .into_any_element(),
        InlineTokenKind::Paste => Icon::new(IconName::Copy)
            .size(size)
            .text_color(color)
            .into_any_element(),
        InlineTokenKind::Command => Icon::new(IconName::SquareTerminal)
            .size(size)
            .text_color(color)
            .into_any_element(),
        InlineTokenKind::Skill => Icon::default()
            .path("icons/vibex/sparkles.svg")
            .size(size)
            .text_color(color)
            .into_any_element(),
        InlineTokenKind::UiSurface => Icon::default()
            .path("icons/vibex/boxes.svg")
            .size(size)
            .text_color(color)
            .into_any_element(),
        InlineTokenKind::Task => Icon::default()
            .path("icons/vibex/list-checks.svg")
            .size(size)
            .text_color(color)
            .into_any_element(),
    }
}

/// Concise localized hover tooltip naming the action for an inline token.
pub(super) fn inline_token_tooltip(
    kind: InlineTokenKind,
    label: &str,
    locale: ResolvedLocale,
) -> String {
    let verb = match kind {
        InlineTokenKind::Image => text_for(locale, "Preview image", "预览图片", "預覽圖片"),
        InlineTokenKind::File => text_for(locale, "Open file", "打开文件", "開啟檔案"),
        InlineTokenKind::Agent => text_for(locale, "Agent", "智能体", "智能體"),
        InlineTokenKind::Bot => text_for(locale, "Open Bot", "打开 Bot", "開啟 Bot"),
        InlineTokenKind::Session => text_for(locale, "Open session", "打开会话", "開啟會話"),
        InlineTokenKind::Paste => text_for(locale, "Pasted block", "粘贴内容", "貼上內容"),
        InlineTokenKind::Command => text_for(locale, "Command", "命令", "指令"),
        InlineTokenKind::Skill => text_for(locale, "Skill", "技能", "技能"),
        InlineTokenKind::UiSurface => text_for(locale, "Reveal UI card", "定位卡片", "定位卡片"),
        InlineTokenKind::Task => text_for(locale, "Open task", "查看任务", "查看任務"),
    };
    format!("{verb}: {label}")
}

fn session_id_from_target(target: &str) -> Option<&str> {
    let trimmed = target.trim();
    if let Some(rest) = trimmed.strip_prefix("vibex://session/") {
        let id = rest.split(['?', '#']).next().unwrap_or(rest).trim();
        return (!id.is_empty()).then_some(id);
    }
    if let Some(rest) = trimmed.strip_prefix("reference:session:") {
        let id = rest.trim();
        return (!id.is_empty()).then_some(id);
    }
    None
}

fn resolve_composer_bot_avatar<'a>(
    token_id: &str,
    token_label: &str,
    bots: &'a [(String, String, BotAvatar)],
) -> Option<&'a BotAvatar> {
    if let Some(id) = bot_id_from_target(token_id)
        && let Some((_, _, avatar)) = bots.iter().find(|(bot_id, _, _)| bot_id == id)
    {
        return Some(avatar);
    }
    let clean_label = token_label.trim().trim_start_matches('@').trim();
    if clean_label.is_empty() {
        return None;
    }
    bots.iter()
        .find(|(_, name, _)| name.trim() == clean_label)
        .map(|(_, _, avatar)| avatar)
}

/// Renders one atomic inline token inside the desktop composer input.
///
/// Every placeholder kind (Agent, Bot, session, file, image, paste, command,
/// skill) carries its semantic icon and matching color so users can distinguish
/// references at a glance while editing.
pub(super) fn render_styled_composer_token(
    context: &InlineTokenContext,
    agents: &[(String, String)],
    bots: &[(String, String, BotAvatar)],
    active: Option<std::ops::Range<usize>>,
    cx: &mut App,
) -> AnyElement {
    let token = context.token();
    let kind = classify_composer_token(token.id(), token.text(), token.label());
    let agent_identity = super::composer_token_agent_identity(token, agents);
    let bot_avatar = (kind == InlineTokenKind::Bot)
        .then(|| resolve_composer_bot_avatar(token.id(), token.label(), bots))
        .flatten();
    let file_icon_kind = (kind == InlineTokenKind::File)
        .then(|| {
            resolve_file_icon_kind(Some(token.id()), Some(token.text()))
                .or_else(|| resolve_file_icon_kind(Some(token.label()), None))
        })
        .flatten();
    let color = resolved_inline_token_color(kind, bot_avatar, cx);
    let theme = cx.theme();
    let selected = if super::composer_token_is_collaborator(token) {
        active
            .as_ref()
            .is_some_and(|range| *range == context.range())
    } else {
        context.is_selected()
    };
    let bg = if selected {
        let base = crate::theme::semantic_color("composer-surface", theme.is_dark()).alpha(1.0);
        base.blend(theme.selection).alpha(1.0)
    } else {
        inline_token_opaque_chip_bg(color, 0.14, cx)
    };
    let border = if selected {
        theme.selection.alpha(1.0)
    } else {
        inline_token_opaque_chip_bg(color, 0.32, cx)
    };
    let text_color = if selected { theme.foreground } else { color };
    let icon_color = if selected { theme.foreground } else { color };
    let icon_size = if bot_avatar.is_some() {
        px(f32::from(context.line_height()).clamp(14.0, 16.0))
    } else {
        px(14.0)
    };

    let side_chat_parts = (kind == InlineTokenKind::Session)
        .then(|| split_side_chat_mention_label(token.label()))
        .flatten()
        .map(|(tag, parent)| (tag.to_string(), parent.map(str::to_string)));
    let label_element = if let Some((side_tag, parent_title)) = side_chat_parts {
        h_flex()
            .min_w_0()
            .items_center()
            .gap(px(4.0))
            .child(div().flex_none().child(side_tag))
            .when_some(parent_title, |this, parent| {
                this.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight(400.0))
                        .text_color(text_color.opacity(0.72))
                        .child(format!("· {parent}")),
                )
            })
            .into_any_element()
    } else {
        div()
            .min_w_0()
            .truncate()
            .child(token.label().clone())
            .into_any_element()
    };

    div()
        .id("input-token")
        .flex()
        .items_center()
        .gap_1()
        .px_1()
        .h(context.line_height())
        .max_w(context.available_width())
        .rounded(theme.radius)
        .border_1()
        .bg(bg)
        .border_color(border)
        .text_color(text_color)
        .font_weight(FontWeight(500.0))
        .when(context.is_disabled(), |this| this.opacity(0.5))
        .child(
            div()
                .flex_none()
                .when(agent_identity.is_some(), |this| {
                    this.debug_selector(|| "composer-inline-agent-logo".to_string())
                })
                .child(inline_token_icon(
                    kind,
                    agent_identity.as_deref(),
                    bot_avatar,
                    file_icon_kind,
                    icon_size,
                    icon_color,
                    cx,
                )),
        )
        .child(label_element)
        .into_any_element()
}

/// Parsed payload attached to a `MarkdownNode` claimed by [`InlineTokenMarkdownPlugin`].
enum ParsedInlineToken {
    Token(InlineToken),
    Attachment {
        key: String,
        kind: InlineTokenKind,
        label: String,
    },
}

/// Markdown plugin that renders `vibex-token://`, `vibex-attachment:`,
/// `vibex://`, local file/image links, and workspace file inline-code mentions
/// as interactive colored icon + text inline elements with optional hover
/// previews.
pub(super) struct InlineTokenMarkdownPlugin {
    attachment_kinds: Arc<BTreeMap<String, InlineTokenKind>>,
    bot_avatars: Arc<BTreeMap<String, BotAvatar>>,
    side_chat_parent_titles: Arc<BTreeMap<String, Option<String>>>,
    known: Arc<Vec<KnownInlineEntity>>,
    file_hover: Option<FileHoverProvider>,
    attachment_hover: Option<InlineAttachmentHoverRender>,
    locale: ResolvedLocale,
    on_activate: InlineTokenActivate,
    on_attachment_activate: Option<InlineAttachmentActivate>,
    parser_revision: u64,
}

impl InlineTokenMarkdownPlugin {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        known: Arc<Vec<KnownInlineEntity>>,
        bot_avatars: Arc<BTreeMap<String, BotAvatar>>,
        side_chat_parent_titles: Arc<BTreeMap<String, Option<String>>>,
        attachment_kinds: Arc<BTreeMap<String, InlineTokenKind>>,
        file_hover: Option<FileHoverProvider>,
        locale: ResolvedLocale,
        on_activate: InlineTokenActivate,
        on_attachment_activate: Option<InlineAttachmentActivate>,
    ) -> Self {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        PLUGIN_NAME.hash(&mut hasher);
        attachment_kinds.len().hash(&mut hasher);
        for (key, kind) in attachment_kinds.iter() {
            key.hash(&mut hasher);
            kind.as_str().hash(&mut hasher);
        }
        known.len().hash(&mut hasher);
        for entity in known.iter() {
            entity.kind.as_str().hash(&mut hasher);
            entity.target.hash(&mut hasher);
        }
        bot_avatars.len().hash(&mut hasher);
        for (bot_id, avatar) in bot_avatars.iter() {
            bot_id.hash(&mut hasher);
            hash_bot_avatar(avatar, false, &mut hasher);
        }
        side_chat_parent_titles.len().hash(&mut hasher);
        for (side_id, parent_title) in side_chat_parent_titles.iter() {
            side_id.hash(&mut hasher);
            parent_title.hash(&mut hasher);
        }
        if let Some(hover) = file_hover.as_ref() {
            hover.enabled.hash(&mut hasher);
            hover.workspace_index.fingerprint().hash(&mut hasher);
        }
        Self {
            attachment_kinds,
            bot_avatars,
            side_chat_parent_titles,
            known,
            file_hover,
            attachment_hover: None,
            locale,
            on_activate,
            on_attachment_activate,
            parser_revision: hasher.finish(),
        }
    }

    pub(super) fn with_attachment_hover(mut self, hover: InlineAttachmentHoverRender) -> Self {
        self.attachment_hover = Some(hover);
        self
    }

    pub(super) fn parser_revision(&self) -> u64 {
        self.parser_revision
    }

    fn resolve_bot_avatar(&self, token: &InlineToken) -> Option<&BotAvatar> {
        if token.kind != InlineTokenKind::Bot {
            return None;
        }
        if let Some(bot_id) = bot_id_from_target(&token.target)
            && let Some(avatar) = self.bot_avatars.get(bot_id)
        {
            return Some(avatar);
        }
        let clean_label = token.label.trim().trim_start_matches('@').trim();
        if clean_label.is_empty() {
            return None;
        }
        self.known
            .iter()
            .find(|entity| entity.kind == InlineTokenKind::Bot && entity.name.trim() == clean_label)
            .and_then(|entity| bot_id_from_target(&entity.target))
            .and_then(|bot_id| self.bot_avatars.get(bot_id))
    }
}

impl MarkdownPlugin for InlineTokenMarkdownPlugin {
    fn name(&self) -> &str {
        PLUGIN_NAME
    }

    fn parse(&self, node: &MarkdownAst, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        if let MarkdownAst::InlineCode(code) = node {
            let hover = self.file_hover.as_ref()?;
            if hover.workspace_index.is_empty() {
                return None;
            }
            let resolved = resolve_inline_code_file_ref(&code.value, &hover.workspace_index)?;
            let label = resolved.chip_label();
            let target = if resolved.is_directory {
                format!("{}/", resolved.path.trim_end_matches('/'))
            } else {
                resolved.target_with_range()
            };
            let markdown = cx
                .node_source(node)
                .map(str::to_string)
                .unwrap_or_else(|| format!("`{}`", code.value));
            let token = InlineToken {
                kind: InlineTokenKind::File,
                label: label.clone(),
                raw: code.value.clone(),
                target,
                agent_identity: None,
            };
            return Some(
                MarkdownNode::new(PLUGIN_NAME, ParsedInlineToken::Token(token))
                    .text(label.clone())
                    .markdown(markdown)
                    .accessibility_label(label),
            );
        }

        let MarkdownAst::Link(link) = node else {
            return None;
        };
        let link_text = mdast_plain_text(node);
        let markdown = cx
            .node_source(node)
            .map(str::to_string)
            .unwrap_or_else(|| format!("[{link_text}]({})", link.url));

        if link.url.starts_with("vibex-attachment:") {
            let kind = self
                .attachment_kinds
                .get(&link.url)
                .copied()
                .unwrap_or(InlineTokenKind::File);
            let label = if link_text.trim().is_empty() {
                link.url.clone()
            } else {
                link_text
            };
            let data = ParsedInlineToken::Attachment {
                key: link.url.clone(),
                kind,
                label: label.clone(),
            };
            return Some(
                MarkdownNode::new(PLUGIN_NAME, data)
                    .text(label.clone())
                    .markdown(markdown)
                    .accessibility_label(label),
            );
        }

        let token = if let Some(decoded) = decode_inline_token_url(&link.url, &link_text) {
            decoded
        } else {
            classify_markdown_link(&link.url, &link_text, &self.known)?
        };

        let label = token.label.clone();
        let data = ParsedInlineToken::Token(token);
        Some(
            MarkdownNode::new(PLUGIN_NAME, data)
                .text(label.clone())
                .markdown(markdown)
                .accessibility_label(label),
        )
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let parsed = node.data::<ParsedInlineToken>()?;
        let (kind, label, target, agent_identity, bot_avatar) = match parsed {
            ParsedInlineToken::Token(token) => (
                token.kind,
                token.label.clone(),
                Some(token.target.as_str()),
                token.agent_identity.as_deref(),
                self.resolve_bot_avatar(token),
            ),
            ParsedInlineToken::Attachment { kind, label, .. } => {
                (*kind, label.clone(), None, None, None)
            }
        };
        let file_icon_kind = (kind == InlineTokenKind::File)
            .then(|| resolve_file_icon_kind(target, Some(&label)))
            .flatten();

        let color = resolved_inline_token_color(kind, bot_avatar, cx);
        let font_size = f32::from(context.font_size()).max(11.0);
        let line_height = f32::from(context.line_height()).max(font_size * 1.25);
        let pill_height = (font_size * 1.38).min(line_height);
        let icon_size = if bot_avatar.is_some() {
            px((font_size * 1.15).clamp(14.0, 18.0).min(pill_height))
        } else {
            px((font_size * 0.92).clamp(12.0, 16.0))
        };
        let baseline = ((pill_height - font_size) * 0.5) + font_size * 0.80;

        let range_key = match node.source_range() {
            Some(range) => format!("{}-{}", range.start, range.end),
            None => format!("node-{:x}", std::ptr::from_ref(node) as usize),
        };
        let id = SharedString::from(format!(
            "inline-token:{range_key}:{}:{label}",
            kind.as_str()
        ));
        let side_chat_display = (kind == InlineTokenKind::Session)
            .then(|| {
                let known_entry = target
                    .and_then(session_id_from_target)
                    .and_then(|sid| self.side_chat_parent_titles.get(sid));
                let parsed_label = split_side_chat_mention_label(&label);
                if known_entry.is_none() && parsed_label.is_none() {
                    return None;
                }
                let (side_tag, label_parent) = match parsed_label {
                    Some((tag, parent)) => (tag.to_string(), parent.map(str::to_string)),
                    None => (label.trim().to_string(), None),
                };
                let full_parent = known_entry
                    .and_then(|title| title.as_deref())
                    .map(str::trim)
                    .filter(|title| !title.is_empty())
                    .map(str::to_string);
                let display_parent = label_parent.or_else(|| {
                    full_parent.as_deref().and_then(|title| {
                        let short =
                            truncate_side_chat_parent_title(title, SIDE_CHAT_PARENT_TITLE_MAX_COLS);
                        (!short.is_empty()).then_some(short)
                    })
                });
                let tooltip_parent = full_parent.or_else(|| display_parent.clone());
                Some((side_tag, display_parent, tooltip_parent))
            })
            .flatten();

        let tooltip_label = if let Some((_, _, ref tooltip_parent)) = side_chat_display {
            let verb = text_for(self.locale, "Open side chat", "打开侧聊", "開啟側聊");
            match tooltip_parent {
                Some(parent) => format!("{verb}: {parent}"),
                None => verb.to_string(),
            }
        } else {
            inline_token_tooltip(kind, &label, self.locale)
        };
        let aria_label = tooltip_label.clone();
        let is_side_chat_pill = side_chat_display.is_some();
        let hover_bg = if is_side_chat_pill {
            color.opacity(0.18)
        } else {
            color.opacity(0.13)
        };
        let active_bg = if is_side_chat_pill {
            color.opacity(0.26)
        } else {
            color.opacity(0.22)
        };

        let locale = self.locale;
        let on_activate = self.on_activate.clone();
        let on_attachment_activate = self.on_attachment_activate.clone();
        let click_token = match parsed {
            ParsedInlineToken::Token(token) => Some(token.clone()),
            ParsedInlineToken::Attachment { .. } => None,
        };
        let click_attachment_key = match parsed {
            ParsedInlineToken::Attachment { key, .. } => Some(key.clone()),
            ParsedInlineToken::Token(_) => None,
        };
        let menu_copy = click_token.as_ref().and_then(inline_token_copy_target);
        let menu_can_open = click_token.is_some()
            || (click_attachment_key.is_some() && on_attachment_activate.is_some());
        let menu_on_activate = on_activate.clone();
        let menu_on_attachment_activate = on_attachment_activate.clone();
        let menu_token = click_token.clone();
        let menu_attachment_key = click_attachment_key.clone();

        let file_hover_target = matches!(kind, InlineTokenKind::File | InlineTokenKind::Image)
            .then(|| {
                let provider = self.file_hover.as_ref()?;
                if !provider.enabled {
                    return None;
                }
                let raw_target = target?;
                resolve_file_hover_target(raw_target, &provider.workspace_index)
            })
            .flatten();
        let paste_hover_key = (kind == InlineTokenKind::Paste && self.attachment_hover.is_some())
            .then(|| click_attachment_key.clone())
            .flatten();

        let element = h_flex()
            .id(ElementId::Name(id.clone()))
            .debug_selector(move || format!("vibex-inline-token-{}", kind.as_str()))
            .flex_none()
            .items_center()
            .gap(px(3.5))
            .px(if is_side_chat_pill { px(5.0) } else { px(3.0) })
            .h(px(pill_height))
            .rounded(if is_side_chat_pill { px(5.0) } else { px(4.0) })
            .when(is_side_chat_pill, |this| {
                this.bg(color.opacity(0.10))
                    .border_1()
                    .border_color(color.opacity(0.26))
            })
            .text_size(px(font_size))
            .line_height(px(pill_height))
            .font_weight(FontWeight(500.0))
            .text_color(color)
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .role(Role::Button)
            .aria_label(aria_label)
            .when(
                file_hover_target.is_none() && paste_hover_key.is_none(),
                |this| {
                    let tooltip_label = tooltip_label.clone();
                    this.tooltip(move |window, cx| {
                        Tooltip::new(tooltip_label.clone()).build(window, cx)
                    })
                },
            )
            .hover(move |style| style.bg(hover_bg))
            .active(move |style| style.bg(active_bg))
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                // Claim the press so the window-level transcript text-selection
                // layer does not anchor a drag behind the click action.
                gpui_base::GlobalState::suppress_text_selection(cx);
            })
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                if let Some(key) = click_attachment_key.as_ref() {
                    if let Some(handler) = on_attachment_activate.as_ref() {
                        handler(key.clone(), window, cx);
                    }
                } else if let Some(token) = click_token.as_ref() {
                    on_activate(token.clone(), window, cx);
                }
            })
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .child(inline_token_icon(
                        kind,
                        agent_identity,
                        bot_avatar,
                        file_icon_kind,
                        icon_size,
                        color,
                        cx,
                    )),
            )
            .child(
                if let Some((side_tag, display_parent, _)) = side_chat_display {
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap(px(4.0))
                        .child(div().flex_none().child(side_tag))
                        .when_some(display_parent, |this, parent| {
                            this.child(
                                div()
                                    .flex_none()
                                    .font_weight(FontWeight(400.0))
                                    .text_color(color.opacity(0.72))
                                    .child(format!("· {parent}")),
                            )
                        })
                        .into_any_element()
                } else if kind == InlineTokenKind::File
                    && let Some((name_part, line_suffix)) = split_file_chip_line_suffix(&label)
                {
                    h_flex()
                        .flex_none()
                        .items_center()
                        .child(div().flex_none().child(name_part.to_string()))
                        .child(
                            div()
                                .flex_none()
                                .font_weight(FontWeight(400.0))
                                .text_color(cx.theme().muted_foreground)
                                .child(format!(":{line_suffix}")),
                        )
                        .into_any_element()
                } else {
                    div().flex_none().child(label).into_any_element()
                },
            );

        let element = if menu_copy.is_some() || menu_can_open {
            element
                .context_menu(move |mut menu, _, _| {
                    if let Some((copy_kind, copy_value)) = menu_copy.clone() {
                        let copy_label = match copy_kind {
                            InlineTokenCopyKind::Path => {
                                text_for(locale, "Copy Path", "复制路径", "複製路徑")
                            }
                            InlineTokenCopyKind::Link => {
                                text_for(locale, "Copy Link", "复制链接", "複製連結")
                            }
                        };
                        menu = menu.item(
                            PopupMenuItem::new(copy_label)
                                .icon(IconName::Copy)
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy_value.clone(),
                                    ));
                                }),
                        );
                    }
                    if menu_can_open {
                        let open_token = menu_token.clone();
                        let open_attachment_key = menu_attachment_key.clone();
                        let on_activate = menu_on_activate.clone();
                        let on_attachment_activate = menu_on_attachment_activate.clone();
                        menu = menu.item(
                            PopupMenuItem::new(text_for(locale, "Open", "打开", "開啟"))
                                .icon(IconName::ExternalLink)
                                .on_click(move |_, window, cx| {
                                    if let Some(key) = open_attachment_key.as_ref() {
                                        if let Some(handler) = on_attachment_activate.as_ref() {
                                            handler(key.clone(), window, cx);
                                        }
                                    } else if let Some(token) = open_token.as_ref() {
                                        on_activate(token.clone(), window, cx);
                                    }
                                }),
                        );
                    }
                    menu
                })
                .into_any_element()
        } else {
            element.into_any_element()
        };

        let final_element = if let (Some(hover_key), Some(render_hover)) =
            (paste_hover_key, self.attachment_hover.as_ref())
        {
            let render_hover = render_hover.clone();
            let bounds_state = window.use_keyed_state(
                SharedString::from(format!("paste-hover-bounds:{id}")),
                cx,
                |_, _| Rc::new(Cell::new(None::<Bounds<Pixels>>)),
            );
            let bounds_cell = bounds_state.read(cx).clone();
            let anchor = crate::pasted_text_preview::resolve_pasted_text_hover_anchor(
                bounds_cell.get(),
                window.viewport_size(),
                true,
            );
            let tracked_trigger = div().relative().child(element).child(
                canvas(
                    move |bounds, _, _| {
                        bounds_cell.set(Some(bounds));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full()
                .top_0()
                .left_0(),
            );
            HoverCard::new(SharedString::from(format!("paste-hover-card:{id}")))
                .anchor(anchor)
                .open_delay(crate::pasted_text_preview::PASTE_HOVER_OPEN_DELAY)
                .close_delay(crate::pasted_text_preview::PASTE_HOVER_CLOSE_DELAY)
                .p_0()
                .trigger(tracked_trigger)
                .content(move |_, window, cx| {
                    let hover_entity = cx.entity().downgrade();
                    render_hover(hover_key.clone(), hover_entity, window, cx)
                        .unwrap_or_else(|| div().into_any_element())
                })
                .into_any_element()
        } else if let (Some(hover_target), Some(provider)) =
            (file_hover_target, self.file_hover.as_ref())
        {
            let on_hover_open = provider.on_hover_open.clone();
            let render_preview = provider.render_preview.clone();
            let open_target = hover_target.clone();
            let render_target = hover_target;
            let bounds_state = window.use_keyed_state(
                SharedString::from(format!("file-hover-bounds:{id}")),
                cx,
                |_, _| Rc::new(Cell::new(None::<Bounds<Pixels>>)),
            );
            let bounds_cell = bounds_state.read(cx).clone();
            let anchor =
                resolve_file_hover_anchor(bounds_cell.get(), window.viewport_size().height);
            let tracked_trigger = div().relative().child(element).child(
                canvas(
                    move |bounds, _, _| {
                        bounds_cell.set(Some(bounds));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full()
                .top_0()
                .left_0(),
            );
            HoverCard::new(SharedString::from(format!("file-hover-card:{id}")))
                .anchor(anchor)
                .open_delay(FILE_HOVER_OPEN_DELAY)
                .close_delay(FILE_HOVER_CLOSE_DELAY)
                .p_0()
                .on_open_change(move |open, _, cx| {
                    if *open {
                        on_hover_open(open_target.clone(), cx);
                    }
                })
                .trigger(tracked_trigger)
                .content(move |_, window, cx| {
                    let hover_entity = cx.entity().downgrade();
                    render_preview(render_target.clone(), hover_entity, window, cx)
                })
                .into_any_element()
        } else {
            element
        };

        Some(InlineElement::new(final_element).with_baseline(px(baseline)))
    }
}

fn resolve_file_hover_target(
    raw_target: &str,
    workspace_index: &WorkspaceFileIndex,
) -> Option<FileHoverTarget> {
    let trimmed = raw_target.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("vibex://")
        || trimmed.starts_with("vibex-attachment:")
    {
        return None;
    }
    let stripped = trimmed
        .strip_prefix("reference:file:")
        .unwrap_or(trimmed)
        .trim_start_matches('@')
        .trim();
    if stripped.is_empty()
        || stripped.starts_with("vibex://")
        || stripped.starts_with("vibex-attachment:")
        || matches!(
            vibex_ui::markdown::markdown_link_kind(stripped),
            vibex_ui::markdown::MarkdownLinkKind::Web
                | vibex_ui::markdown::MarkdownLinkKind::Unsupported
        )
    {
        return None;
    }
    let (without_range, range) = parse_file_target_with_range(stripped);
    let decoded = vibex_ui::markdown::normalize_local_file_path(&without_range);
    let clean = decoded.trim();
    if clean.is_empty() {
        return None;
    }
    let trailing_slash = clean.ends_with('/') || clean.ends_with('\\');
    let is_abs_local = Path::new(clean).is_absolute()
        || clean.starts_with('/')
        || vibex_ui::markdown::is_windows_drive_path(clean);

    let (path, is_directory) =
        if let Some(rel) = strip_workspace_root(clean, workspace_index.workspace_root.as_deref()) {
            let is_dir = trailing_slash || workspace_index.contains_directory(&rel);
            (rel, is_dir)
        } else if is_abs_local {
            let trimmed_abs = clean.trim_end_matches(['/', '\\']).to_string();
            if trimmed_abs.is_empty() {
                return None;
            }
            (trimmed_abs, trailing_slash)
        } else {
            let rel = normalize_relative_slash_path(clean);
            if rel.is_empty() {
                return None;
            }
            if let Some((resolved, is_dir)) = workspace_index.resolve_relative_entry(&rel) {
                (resolved, trailing_slash || is_dir)
            } else {
                (rel, trailing_slash)
            }
        };

    Some(FileHoverTarget {
        path,
        range: if is_directory { None } else { range },
        is_directory,
    })
}

fn split_file_chip_line_suffix(label: &str) -> Option<(&str, &str)> {
    let (name, suffix) = label.rsplit_once(':')?;
    if name.is_empty() || suffix.is_empty() {
        return None;
    }
    let valid_suffix = suffix
        .chars()
        .all(|ch| ch.is_ascii_digit() || ch == '-' || ch == '\u{2013}')
        && suffix.chars().any(|ch| ch.is_ascii_digit());
    valid_suffix.then_some((name, suffix))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InlineTokenCopyKind {
    Path,
    Link,
}

/// Returns the normalized copy target and menu label kind for an inline token's
/// right-click menu.
pub(crate) fn inline_token_copy_target(
    token: &InlineToken,
) -> Option<(InlineTokenCopyKind, String)> {
    let target = token.target.trim();
    if target.is_empty() {
        return None;
    }
    match token.kind {
        InlineTokenKind::File | InlineTokenKind::Image => {
            if matches!(
                vibex_ui::markdown::markdown_link_kind(target),
                vibex_ui::markdown::MarkdownLinkKind::Web
            ) {
                Some((InlineTokenCopyKind::Link, target.to_string()))
            } else {
                let normalized = vibex_ui::markdown::normalize_local_file_path(target);
                (!normalized.is_empty()).then_some((InlineTokenCopyKind::Path, normalized))
            }
        }
        InlineTokenKind::Session
        | InlineTokenKind::Agent
        | InlineTokenKind::Bot
        | InlineTokenKind::Skill
        | InlineTokenKind::Command
        | InlineTokenKind::UiSurface
        | InlineTokenKind::Task => Some((InlineTokenCopyKind::Link, target.to_string())),
        InlineTokenKind::Paste => None,
    }
}

fn mdast_plain_text(node: &MarkdownAst) -> String {
    let mut out = String::new();
    collect_mdast_text(node, &mut out);
    out
}

fn collect_mdast_text(node: &MarkdownAst, out: &mut String) {
    match node {
        MarkdownAst::Text(text) => out.push_str(&text.value),
        MarkdownAst::InlineCode(code) => out.push_str(&code.value),
        MarkdownAst::Image(image) => out.push_str(&image.alt),
        MarkdownAst::Link(link) => {
            for child in &link.children {
                collect_mdast_text(child, out);
            }
        }
        MarkdownAst::Strong(strong) => {
            for child in &strong.children {
                collect_mdast_text(child, out);
            }
        }
        MarkdownAst::Emphasis(emphasis) => {
            for child in &emphasis.children {
                collect_mdast_text(child, out);
            }
        }
        MarkdownAst::Delete(delete) => {
            for child in &delete.children {
                collect_mdast_text(child, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::BotAvatarColor;
    use vibex_ui::bot_avatar::gallery_presets;

    #[test]
    fn bot_id_from_target_parses_uri_reference_and_bare_ids() {
        assert_eq!(bot_id_from_target("vibex://bot/bot_cat"), Some("bot_cat"));
        assert_eq!(
            bot_id_from_target("vibex://bot/bot_cat?tab=chat#top"),
            Some("bot_cat")
        );
        assert_eq!(bot_id_from_target("reference:bot:bot_cat"), Some("bot_cat"));
        assert_eq!(bot_id_from_target("bot_cat"), Some("bot_cat"));
        assert_eq!(bot_id_from_target("vibex://bot/"), None);
        assert_eq!(bot_id_from_target("   "), None);
    }

    #[test]
    fn bot_avatar_svg_rasterizes_cleanly_at_inline_size() {
        let renderer = gpui::SvgRenderer::new(Arc::new(crate::assets::VibexAssets));
        for preset in gallery_presets().iter().take(4) {
            let avatar = BotAvatar {
                kind: BotAvatarKind::Silhouette {
                    spec: preset.spec.clone(),
                },
                tile_color: preset.default_color,
                outfit: None,
                revision: 1,
            };
            for dark in [false, true] {
                let (_, bytes) = cached_bot_avatar_svg_bytes(&avatar, dark);
                let image = renderer
                    .render_single_frame(&bytes, 16.0 / BOT_AVATAR_SVG_INTRINSIC_SIZE as f32)
                    .expect("bot avatar svg should rasterize");
                assert_eq!(u32::from(image.size(0).width), 32);
                assert_eq!(u32::from(image.size(0).height), 32);
            }
        }
    }

    #[test]
    fn bot_avatar_fingerprint_tracks_visual_changes() {
        let base = BotAvatar::default();
        let mut recolored = base.clone();
        recolored.tile_color = BotAvatarColor::Coral;
        let emoji = BotAvatar {
            kind: BotAvatarKind::Emoji {
                emoji: "🐱".to_string(),
            },
            ..base.clone()
        };
        assert_ne!(
            bot_avatar_fingerprint(&base, true),
            bot_avatar_fingerprint(&base, false)
        );
        assert_ne!(
            bot_avatar_fingerprint(&base, true),
            bot_avatar_fingerprint(&recolored, true)
        );
        assert_ne!(
            bot_avatar_fingerprint(&base, true),
            bot_avatar_fingerprint(&emoji, true)
        );
    }

    #[test]
    fn bot_avatar_inline_text_color_matches_body_and_stays_legible() {
        for color in BotAvatarColor::ALL {
            let avatar = BotAvatar {
                tile_color: color,
                ..BotAvatar::default()
            };
            let light = bot_avatar_inline_text_color(&avatar, false);
            let dark = bot_avatar_inline_text_color(&avatar, true);
            assert!(
                hsla_relative_luminance(light) <= 0.255,
                "light text color for {color:?} should stay legible on light surfaces: {light:?}"
            );
            assert!(
                hsla_relative_luminance(dark) >= 0.22,
                "dark text color for {color:?} should stay legible on dark surfaces: {dark:?}"
            );
        }

        let monochrome = BotAvatar {
            tile_color: BotAvatarColor::Monochrome,
            ..BotAvatar::default()
        };
        let mono_light = bot_avatar_inline_text_color(&monochrome, false);
        let mono_dark = bot_avatar_inline_text_color(&monochrome, true);
        assert!(mono_light.l < 0.15);
        assert!(mono_dark.l > 0.90);

        let amber = BotAvatar {
            tile_color: BotAvatarColor::Amber,
            ..BotAvatar::default()
        };
        let amber_base = avatar_rgba_to_hsla(
            AvatarRenderPalette::from_bot_color(BotAvatarColor::Amber, true).body_front,
        );
        let amber_light = bot_avatar_inline_text_color(&amber, false);
        let amber_dark = bot_avatar_inline_text_color(&amber, true);
        assert!((amber_light.h - amber_base.h).abs() < 1e-3);
        assert_eq!(amber_dark, amber_base);

        for custom in [
            BotAvatarColor::Custom { r: 0, g: 0, b: 0 },
            BotAvatarColor::Custom {
                r: 255,
                g: 255,
                b: 255,
            },
        ] {
            let avatar = BotAvatar {
                tile_color: custom,
                ..BotAvatar::default()
            };
            assert!(hsla_relative_luminance(bot_avatar_inline_text_color(&avatar, false)) <= 0.255);
            assert!(hsla_relative_luminance(bot_avatar_inline_text_color(&avatar, true)) >= 0.22);
        }
    }

    #[test]
    fn resolves_file_icon_kind_for_links_attachments_and_fallbacks() {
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
    }

    #[test]
    fn inline_token_copy_target_normalizes_paths_and_preserves_links() {
        let file_url = InlineToken {
            kind: InlineTokenKind::File,
            label: "测试.md".to_string(),
            target: "file:///C:/Users/Alice/My%20Docs/%E6%B5%8B%E8%AF%95.md#L10-L20".to_string(),
            raw: "测试.md".to_string(),
            agent_identity: None,
        };
        assert_eq!(
            inline_token_copy_target(&file_url),
            Some((
                InlineTokenCopyKind::Path,
                "C:/Users/Alice/My Docs/测试.md".to_string()
            ))
        );

        let relative_img = InlineToken {
            kind: InlineTokenKind::Image,
            label: "demo.png".to_string(),
            target: "screenshots/demo.png".to_string(),
            raw: "@screenshots/demo.png".to_string(),
            agent_identity: None,
        };
        assert_eq!(
            inline_token_copy_target(&relative_img),
            Some((
                InlineTokenCopyKind::Path,
                "screenshots/demo.png".to_string()
            ))
        );

        let session = InlineToken {
            kind: InlineTokenKind::Session,
            label: "Auth".to_string(),
            target: "vibex://session/sess-1".to_string(),
            raw: "vibex://session/sess-1".to_string(),
            agent_identity: None,
        };
        assert_eq!(
            inline_token_copy_target(&session),
            Some((
                InlineTokenCopyKind::Link,
                "vibex://session/sess-1".to_string()
            ))
        );

        let paste = InlineToken {
            kind: InlineTokenKind::Paste,
            label: "[Pasted: 5 lines]".to_string(),
            target: "paste-1".to_string(),
            raw: "[Pasted: 5 lines]".to_string(),
            agent_identity: None,
        };
        assert_eq!(inline_token_copy_target(&paste), None);
    }

    #[test]
    fn bot_avatar_svg_cache_recovers_from_poisoned_mutex() {
        let cache = bot_avatar_svg_cache();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = cache.lock().unwrap_or_else(|e| e.into_inner());
            panic!("intentional poison for bot avatar svg cache recovery test");
        }));
        assert!(cache.is_poisoned());

        let avatar = BotAvatar::default();
        let (fp1, first) = cached_bot_avatar_svg_bytes(&avatar, true);
        let (fp2, second) = cached_bot_avatar_svg_bytes(&avatar, true);
        assert_eq!(fp1, fp2);
        assert!(std::str::from_utf8(&first).unwrap().contains("<svg"));
        assert!(Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn resolve_file_hover_target_decodes_file_uris_ranges_and_boundaries() {
        let index = WorkspaceFileIndex::new(
            Some("/home/peatboy/code/peatboy/vibex-dev/vibex".to_string()),
            [
                ("apps/server/Cargo.toml".to_string(), false),
                ("crates/db/src/cancellation.rs".to_string(), false),
                ("apps/desktop".to_string(), true),
            ],
        );

        let cargo = resolve_file_hover_target(
            "file:///home/peatboy/code/peatboy/vibex-dev/vibex/apps/server/Cargo.toml",
            &index,
        )
        .expect("file:// URI inside workspace should resolve to relative path");
        assert_eq!(cargo.path, "apps/server/Cargo.toml");
        assert_eq!(cargo.range, None);
        assert!(!cargo.is_directory);

        let ranged = resolve_file_hover_target(
            "file:///home/peatboy/code/peatboy/vibex-dev/vibex/apps/server/Cargo.toml#L10-L24",
            &index,
        )
        .expect("file:// URI with hash line range should resolve");
        assert_eq!(ranged.path, "apps/server/Cargo.toml");
        assert_eq!(
            ranged.range,
            Some(vibex_ui::file_preview::FileLineRange { start: 10, end: 24 })
        );

        let encoded = resolve_file_hover_target(
            "file:///home/peatboy/code/peatboy/vibex-dev/vibex/docs/%E8%AE%BE%E8%AE%A1%20spec.md#L5",
            &index,
        )
        .expect("percent-encoded UTF-8 file:// URI should decode");
        assert_eq!(encoded.path, "docs/设计 spec.md");
        assert_eq!(
            encoded.range,
            Some(vibex_ui::file_preview::FileLineRange { start: 5, end: 5 })
        );

        let external_sibling = resolve_file_hover_target(
            "file:///home/peatboy/code/peatboy/vibex-dev/vibex-other/Cargo.toml",
            &index,
        )
        .expect("sibling path outside workspace must remain absolute");
        assert_eq!(
            external_sibling.path,
            "/home/peatboy/code/peatboy/vibex-dev/vibex-other/Cargo.toml"
        );
        assert!(!external_sibling.is_directory);

        let dir_without_slash = resolve_file_hover_target(
            "file:///home/peatboy/code/peatboy/vibex-dev/vibex/apps/desktop",
            &index,
        )
        .expect("known directory without trailing slash should mark is_directory");
        assert_eq!(dir_without_slash.path, "apps/desktop");
        assert!(dir_without_slash.is_directory);
        assert_eq!(dir_without_slash.range, None);

        let bare_link = resolve_file_hover_target("cancellation.rs:42", &index)
            .expect("unique basename link should resolve via workspace index");
        assert_eq!(bare_link.path, "crates/db/src/cancellation.rs");
        assert_eq!(
            bare_link.range,
            Some(vibex_ui::file_preview::FileLineRange { start: 42, end: 42 })
        );

        let win_index = WorkspaceFileIndex::new(Some(r"C:\Users\Alice\repo".to_string()), []);
        let win_file =
            resolve_file_hover_target("file:///C:/Users/Alice/repo/src/lib.rs#L12-L18", &win_index)
                .expect("Windows file:// URI inside workspace should resolve");
        assert_eq!(win_file.path, "src/lib.rs");
        assert_eq!(
            win_file.range,
            Some(vibex_ui::file_preview::FileLineRange { start: 12, end: 18 })
        );

        assert!(resolve_file_hover_target("https://example.com/foo.rs", &index).is_none());
        assert!(resolve_file_hover_target("file://", &index).is_none());

        let bare_range = resolve_file_hover_target("cancellation.rs:42-50", &index)
            .expect("unique basename link with line range should resolve");
        assert_eq!(bare_range.path, "crates/db/src/cancellation.rs");
        assert_eq!(
            bare_range.range,
            Some(vibex_ui::file_preview::FileLineRange { start: 42, end: 50 })
        );

        let bare_col = resolve_file_hover_target("cancellation.rs:42:8", &index)
            .expect("unique basename link with line:col should resolve");
        assert_eq!(bare_col.path, "crates/db/src/cancellation.rs");
        assert_eq!(
            bare_col.range,
            Some(vibex_ui::file_preview::FileLineRange { start: 42, end: 42 })
        );

        let ref_prefixed = resolve_file_hover_target("reference:file:cancellation.rs:42", &index)
            .expect("reference:file: target should strip prefix before link classification");
        assert_eq!(ref_prefixed.path, "crates/db/src/cancellation.rs");
        assert_eq!(
            ref_prefixed.range,
            Some(vibex_ui::file_preview::FileLineRange { start: 42, end: 42 })
        );

        let win_colon_range =
            resolve_file_hover_target(r"C:\Users\Alice\repo\src\lib.rs:12:4", &win_index)
                .expect("Windows path with :line:col should resolve");
        assert_eq!(win_colon_range.path, "src/lib.rs");
        assert_eq!(
            win_colon_range.range,
            Some(vibex_ui::file_preview::FileLineRange { start: 12, end: 12 })
        );

        for rejected in [
            "mailto:someone@example.com",
            "javascript:alert(1)",
            "javascript:1",
            "data:text/plain,hello",
            "ftp://example.com/cancellation.rs",
            "tel:555-1234",
            "vibex://session/sess-1",
            "vibex-attachment:0",
            "reference:file:mailto:someone@example.com",
        ] {
            assert!(
                resolve_file_hover_target(rejected, &index).is_none(),
                "unsupported scheme or non-file URI must be rejected: {rejected}"
            );
        }
    }
}
