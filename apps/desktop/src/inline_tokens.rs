//! Inline placeholder and reference token rendering for the desktop workbench.
//!
//! Renders typed references (Agents, Bots, sessions, files, images, pasted
//! blocks, slash commands, skills, UI surfaces, delegated tasks) with a
//! semantic colored icon and matching medium-weight text across:
//! - the composer's atomic inline tokens and attachment overlay chips,
//! - user message bubbles, and
//! - AI / Bot Markdown replies.

use std::{
    collections::BTreeMap,
    hash::{Hash as _, Hasher as _},
    sync::Arc,
};

use gpui::{
    AnyElement, App, ElementId, FontWeight, Hsla, InteractiveElement as _, IntoElement as _,
    MouseButton, ParentElement as _, Pixels, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::text::{
    InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin,
    markdown_ast::Node as MarkdownAst,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, h_flex, input::InlineTokenContext, tooltip::Tooltip,
};
use vibex_ui::inline_token::{
    InlineToken, InlineTokenKind, KnownInlineEntity, classify_composer_token,
    classify_markdown_link, decode_inline_token_url,
};

use crate::assets::agent_brand_icon;
use crate::locale::{ResolvedLocale, text_for};

const PLUGIN_NAME: &str = "vibex-inline-token";

/// Invoked when the user clicks an inline token inside a rendered message.
pub(super) type InlineTokenActivate = Arc<dyn Fn(InlineToken, &mut Window, &mut App) + Send + Sync>;

/// Invoked when the user clicks an inline attachment link (`vibex-attachment:N`).
pub(super) type InlineAttachmentActivate = Arc<dyn Fn(String, &mut Window, &mut App) + Send + Sync>;

fn syntax_color(style: Option<gpui_component::highlighter::ThemeStyle>) -> Option<Hsla> {
    style.and_then(|entry| gpui::HighlightStyle::from(entry).color)
}

fn is_chromatic(color: Hsla) -> bool {
    color.s >= 0.08
}

/// Distinct semantic foreground color for each inline token category, derived
/// from the user's active theme palette so icons and labels change harmoniously
/// whenever the theme switches (built-in or custom).
pub(super) fn inline_token_color(kind: InlineTokenKind, cx: &App) -> Hsla {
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

/// Renders the icon paired with an inline token at `size` and tinted with `color`.
pub(super) fn inline_token_icon(
    kind: InlineTokenKind,
    agent_identity: Option<&str>,
    size: Pixels,
    color: Hsla,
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
        InlineTokenKind::Bot => Icon::new(IconName::Bot)
            .size(size)
            .text_color(color)
            .into_any_element(),
        InlineTokenKind::Session => Icon::default()
            .path("icons/vibex/message-square.svg")
            .size(size)
            .text_color(color)
            .into_any_element(),
        InlineTokenKind::File => Icon::default()
            .path("icons/vibex/file-text.svg")
            .size(size)
            .text_color(color)
            .into_any_element(),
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

/// Renders one atomic inline token inside the desktop composer input.
///
/// Every placeholder kind (Agent, Bot, session, file, image, paste, command,
/// skill) carries its semantic icon and matching color so users can distinguish
/// references at a glance while editing.
pub(super) fn render_styled_composer_token(
    context: &InlineTokenContext,
    agents: &[(String, String)],
    active: Option<std::ops::Range<usize>>,
    cx: &mut App,
) -> AnyElement {
    let token = context.token();
    let kind = classify_composer_token(token.id(), token.text(), token.label());
    let agent_identity = super::composer_token_agent_identity(token, agents);
    let color = inline_token_color(kind, cx);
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
                    px(14.0),
                    icon_color,
                )),
        )
        .child(div().min_w_0().truncate().child(token.label().clone()))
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
/// `vibex://`, and local file/image links as interactive colored icon + text
/// inline elements.
pub(super) struct InlineTokenMarkdownPlugin {
    attachment_kinds: Arc<BTreeMap<String, InlineTokenKind>>,
    known: Arc<Vec<KnownInlineEntity>>,
    locale: ResolvedLocale,
    on_activate: InlineTokenActivate,
    on_attachment_activate: Option<InlineAttachmentActivate>,
    parser_revision: u64,
}

impl InlineTokenMarkdownPlugin {
    pub(super) fn new(
        known: Arc<Vec<KnownInlineEntity>>,
        attachment_kinds: Arc<BTreeMap<String, InlineTokenKind>>,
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
        Self {
            attachment_kinds,
            known,
            locale,
            on_activate,
            on_attachment_activate,
            parser_revision: hasher.finish(),
        }
    }

    pub(super) fn parser_revision(&self) -> u64 {
        self.parser_revision
    }
}

impl MarkdownPlugin for InlineTokenMarkdownPlugin {
    fn name(&self) -> &str {
        PLUGIN_NAME
    }

    fn parse(&self, node: &MarkdownAst, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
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
        _window: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let parsed = node.data::<ParsedInlineToken>()?;
        let (kind, label, agent_identity) = match parsed {
            ParsedInlineToken::Token(token) => (
                token.kind,
                token.label.clone(),
                token.agent_identity.as_deref(),
            ),
            ParsedInlineToken::Attachment { kind, label, .. } => (*kind, label.clone(), None),
        };

        let color = inline_token_color(kind, cx);
        let font_size = f32::from(context.font_size()).max(11.0);
        let line_height = f32::from(context.line_height()).max(font_size * 1.25);
        let pill_height = (font_size * 1.38).min(line_height);
        let icon_size = px((font_size * 0.92).clamp(12.0, 16.0));
        let baseline = ((pill_height - font_size) * 0.5) + font_size * 0.80;

        let start = node.source_range().map(|range| range.start).unwrap_or(0);
        let id = SharedString::from(format!("inline-token:{start}:{}:{label}", kind.as_str()));
        let tooltip_label = inline_token_tooltip(kind, &label, self.locale);
        let aria_label = tooltip_label.clone();
        let hover_bg = color.opacity(0.13);
        let active_bg = color.opacity(0.22);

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

        let element = h_flex()
            .id(ElementId::Name(id))
            .debug_selector(move || format!("vibex-inline-token-{}", kind.as_str()))
            .flex_none()
            .items_center()
            .gap(px(3.5))
            .px(px(3.0))
            .h(px(pill_height))
            .rounded(px(4.0))
            .text_size(px(font_size))
            .line_height(px(pill_height))
            .font_weight(FontWeight(500.0))
            .text_color(color)
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .role(Role::Button)
            .aria_label(aria_label)
            .tooltip(move |window, cx| Tooltip::new(tooltip_label.clone()).build(window, cx))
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
                    .child(inline_token_icon(kind, agent_identity, icon_size, color)),
            )
            .child(div().flex_none().child(label));

        Some(InlineElement::new(element).with_baseline(px(baseline)))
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
