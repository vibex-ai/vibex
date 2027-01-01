//! Native mobile (`nsh`) renderer for inline fenced ```` ```vibex-card <kind> ````
//! Agent reply cards across Project Sessions, Bot Direct Chats, Bot Group
//! Rooms, and Markdown document previews.
//!
//! Shares the authoritative [`vibex_ui::reply_cards`] parser and state
//! semantics with Desktop and Bot Space while tuning typography, touch
//! targets, narrow-screen wrapping, and pager-safe horizontal scrolling for
//! phones and tablets.

use std::collections::{BTreeMap, BTreeSet, HashMap, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use nsh_base::{
    button, input,
    text_view::{Block, CustomNode, Document, ListItem},
};
use nsh_core::prelude::*;
use vibex_ui::reply_cards::{
    ReplyCard, ReplyCardKind, ReplyCardState, ReplyCardSummaryLayout, classify_state_token,
    extract_unit, is_no_token, is_yes_token, lower_is_better_unit, parse_file_diff_counts,
    parse_inline_markdown, parse_numeric_value, parse_reply_card, should_stack_trailing_cell,
    split_option_list,
};

use crate::{
    copy,
    screens::session::pager,
    theme,
    ui::{
        inline_token::{self, FileIconKind},
        markdown,
    },
};

pub const REPLY_CARD_CUSTOM_NODE: &str = "vibex-reply-card";
const MAX_STORED_CARDS: usize = 256;
const MAX_INLINE_TRAILING_COLS: usize = 18;

/// Callback invoked when an interactive reply card submits a user reply.
pub type ReplyCardSendAction = Rc<dyn Fn(&str)>;
/// Callback invoked when a `changeset` reply card taps a workspace path (`path, line`).
pub type ReplyCardOpenFileAction = Rc<dyn Fn(&str, Option<u32>)>;

/// Scoped action callbacks provided via NSH context by chat screens
/// (Project Session / Bot Direct Chat / Bot Group Room) so inline interactive
/// reply cards can submit replies or jump into workspace files.
#[derive(Clone, Default)]
pub struct MobileReplyCardActions {
    pub on_send: Option<ReplyCardSendAction>,
    pub on_open_file: Option<ReplyCardOpenFileAction>,
}

impl MobileReplyCardActions {
    fn send(&self, text: &str) {
        let trimmed = text.trim();
        if !trimmed.is_empty()
            && let Some(on_send) = &self.on_send
        {
            crate::motion::tick();
            on_send(trimmed);
        }
    }

    fn open_file(&self, raw_path: &str) {
        let trimmed = raw_path.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Some(on_open_file) = &self.on_open_file {
            match markdown::classify_markdown_link(trimmed, None) {
                markdown::MarkdownLinkTarget::LocalPath { path, line } if !path.is_empty() => {
                    crate::motion::tick();
                    on_open_file(&path, line);
                }
                _ => {
                    let clean = vibex_ui::local_path_string_from_file_uri(trimmed)
                        .or_else(|| trimmed.strip_prefix("vibex://file/").map(str::to_string))
                        .unwrap_or_else(|| trimmed.to_string());
                    if !clean.is_empty() {
                        crate::motion::tick();
                        on_open_file(&clean, None);
                    }
                }
            }
        }
    }
}

/// Per-card interaction memory retained across re-renders inside mobile chat
/// screens.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MobileReplyCardMemory {
    pub show_table: bool,
    pub sent_answer: Option<String>,
    pub expanded_after_settled: bool,
    pub ticked_todos: BTreeSet<usize>,
    pub ask_selections: BTreeMap<usize, String>,
    pub form_values: BTreeMap<usize, String>,
}

/// Reactive store provided via NSH context in
/// [`crate::ui::markdown::install_text_view_parts`] so inline `ui` cards keep
/// interactive state across streaming ticks and list recycling.
#[derive(Clone, Copy)]
pub struct MobileReplyCardStore {
    by_key: Signal<HashMap<String, MobileReplyCardMemory>>,
}

impl MobileReplyCardStore {
    pub fn new() -> Self {
        Self {
            by_key: signal(HashMap::new()),
        }
    }

    pub fn get(self, key: &str) -> MobileReplyCardMemory {
        self.by_key
            .with(|map| map.get(key).cloned().unwrap_or_default())
    }

    pub fn update<F>(self, key: &str, mutate: F)
    where
        F: FnOnce(&mut MobileReplyCardMemory),
    {
        self.by_key.update(|map| {
            if map.len() >= MAX_STORED_CARDS
                && !map.contains_key(key)
                && let Some(evict) = map.keys().next().cloned()
            {
                map.remove(&evict);
            }
            let entry = map.entry(key.to_string()).or_default();
            mutate(entry);
        });
    }
}

impl Default for MobileReplyCardStore {
    fn default() -> Self {
        Self::new()
    }
}

/// Extracts the inline card meta hint when a fenced code block targets
/// `vibex-card` (e.g. ```` ```vibex-card status ```` or ```` ```vibex-card:status ````).
pub fn extract_reply_card_fence_meta<'a>(
    language: Option<&'a str>,
    meta: Option<&'a str>,
) -> Option<Option<&'a str>> {
    vibex_ui::reply_cards::extract_reply_card_fence_meta(language, meta)
}

/// Converts a fenced ```` ```vibex-card <kind> ```` code block into an NSH
/// [`CustomNode`] carrying its plain-text summary for selection/copying and
/// raw source attributes for rich mobile card rendering.
pub fn custom_node_for_reply_card(meta: Option<&str>, source: &str, streaming: bool) -> CustomNode {
    let done = !streaming;
    let card = parse_reply_card(meta, source, done);
    let summary = card.plain_summary();
    let mut hasher = DefaultHasher::new();
    card.raw_kind.hash(&mut hasher);
    source.hash(&mut hasher);
    let card_key = format!("mob-rc:{}:{:x}", card.kind.as_str(), hasher.finish());

    let mut node = CustomNode::new(REPLY_CARD_CUSTOM_NODE)
        .with_text(summary)
        .with_attribute("source", source.to_string())
        .with_attribute("done", if done { "1" } else { "0" })
        .with_attribute("key", card_key);
    if let Some(meta) = meta.map(str::trim).filter(|m| !m.is_empty()) {
        node = node.with_attribute("meta", meta.to_string());
    }
    node
}

/// Walks a parsed Markdown [`Document`] and rewrites any fenced
/// ```` ```vibex-card <kind> ```` code blocks into [`Block::Custom`] reply card nodes.
pub fn transform_document_reply_cards(mut document: Document, streaming: bool) -> Document {
    document.blocks = document
        .blocks
        .into_iter()
        .map(|block| transform_block_reply_cards(block, streaming))
        .collect();
    document.footnotes = document
        .footnotes
        .into_iter()
        .map(|mut footnote| {
            footnote.children = footnote
                .children
                .into_iter()
                .map(|block| transform_block_reply_cards(block, streaming))
                .collect();
            footnote
        })
        .collect();
    document
}

fn transform_block_reply_cards(block: Block, streaming: bool) -> Block {
    match block {
        Block::CodeBlock(code_block) => {
            if let Some(meta) = extract_reply_card_fence_meta(
                code_block.language.as_deref(),
                code_block.meta.as_deref(),
            ) {
                Block::Custom(custom_node_for_reply_card(
                    meta,
                    &code_block.code,
                    streaming,
                ))
            } else {
                Block::CodeBlock(code_block)
            }
        }
        Block::Blockquote { children, alert } => Block::Blockquote {
            children: children
                .into_iter()
                .map(|child| transform_block_reply_cards(child, streaming))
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
                            .map(|child| transform_block_reply_cards(child, streaming))
                            .collect(),
                    );
                    out.checked = item.checked;
                    out
                })
                .collect(),
        },
        Block::Details {
            open,
            summary,
            children,
        } => Block::Details {
            open,
            summary,
            children: children
                .into_iter()
                .map(|child| transform_block_reply_cards(child, streaming))
                .collect(),
        },
        other => other,
    }
}

/// Renders a [`REPLY_CARD_CUSTOM_NODE`] block inside any mobile Markdown
/// `TextView`.
pub fn render_mobile_reply_card_node(node: &CustomNode) -> AnyElement {
    if node.name != REPLY_CARD_CUSTOM_NODE {
        return text(node.text.clone()).into_element();
    }
    let meta = node.attributes.get("meta").map(String::as_str);
    let source = node
        .attributes
        .get("source")
        .map(String::as_str)
        .unwrap_or(node.text.as_str());
    let done = node
        .attributes
        .get("done")
        .map(|v| v != "0")
        .unwrap_or(true);
    let card = Arc::new(parse_reply_card(meta, source, done));
    let card_key = node
        .attributes
        .get("key")
        .cloned()
        .unwrap_or_else(|| format!("mob-rc:{}", card.kind.as_str()));
    let store = use_context::<MobileReplyCardStore>().unwrap_or_default();
    let actions = use_context::<MobileReplyCardActions>().unwrap_or_default();

    let key_for_memo = card_key.clone();
    let mem_memo = computed(move || store.get(&key_for_memo));

    dynamic(move || {
        let memory = mem_memo.get();
        render_reply_card_frame(&card, &card_key, &memory, store, &actions)
    })
    .into_element()
}

fn state_color(state: ReplyCardState) -> Hsla {
    match state {
        ReplyCardState::Passed => theme::accent_success(),
        ReplyCardState::Failed => theme::accent_red(),
        ReplyCardState::Warning => theme::accent_yellow(),
        ReplyCardState::Active => theme::accent_blue(),
        ReplyCardState::Pending => theme::text_muted(),
    }
}

fn render_state_badge_icon(state: ReplyCardState) -> AnyElement {
    let color = state_color(state);
    match state {
        ReplyCardState::Passed => view()
            .w(px(18.0))
            .h(px(18.0))
            .flex_shrink_0()
            .rounded_full()
            .bg(color.opacity(0.14))
            .items_center()
            .justify_center()
            .child(svg(icon!("check")).size(px(11.0)).text_color(color))
            .into_element(),
        ReplyCardState::Failed => view()
            .w(px(18.0))
            .h(px(18.0))
            .flex_shrink_0()
            .rounded_full()
            .bg(color.opacity(0.14))
            .items_center()
            .justify_center()
            .child(svg(icon!("x")).size(px(11.0)).text_color(color))
            .into_element(),
        ReplyCardState::Warning => view()
            .w(px(18.0))
            .h(px(18.0))
            .flex_shrink_0()
            .rounded_full()
            .bg(color.opacity(0.14))
            .items_center()
            .justify_center()
            .child(
                svg(icon!("triangle-alert"))
                    .size(px(11.0))
                    .text_color(color),
            )
            .into_element(),
        ReplyCardState::Active => view()
            .w(px(18.0))
            .h(px(18.0))
            .flex_shrink_0()
            .rounded_full()
            .bg(color.opacity(0.16))
            .items_center()
            .justify_center()
            .child(view().w(px(7.5)).h(px(7.5)).rounded_full().bg(color))
            .into_element(),
        ReplyCardState::Pending => view()
            .w(px(18.0))
            .h(px(18.0))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .child(
                view()
                    .w(px(10.0))
                    .h(px(10.0))
                    .rounded_full()
                    .border(px(1.5))
                    .border_color(color.opacity(0.65)),
            )
            .into_element(),
    }
}

fn card_display_title(card: &ReplyCard) -> Option<String> {
    if let Some(title) = card.title() {
        return Some(title.to_string());
    }
    if !card.done {
        return None;
    }
    match card.kind {
        ReplyCardKind::Changeset if !card.rows.is_empty() => Some(copy::fill(
            "{count} changed files",
            "共变更 {count} 个文件",
            "共變更 {count} 個檔案",
            &[("count", card.rows.len().to_string())],
        )),
        ReplyCardKind::Checklist if !card.rows.is_empty() => Some(copy::fill(
            "{count} next steps",
            "待办清单（{count} 项）",
            "待辦清單（{count} 項）",
            &[("count", card.rows.len().to_string())],
        )),
        _ => None,
    }
}

fn card_header_aside(card: &ReplyCard, memory: &MobileReplyCardMemory) -> Option<String> {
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
        ReplyCardKind::Checklist => Some(format!(
            "{} / {}",
            memory.ticked_todos.len(),
            card.rows.len()
        )),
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
            (added > 0 || removed > 0).then(|| format!("+{added} \u{2212}{removed}"))
        }
        _ => None,
    }
}

fn render_wait_rows(count: usize) -> AnyElement {
    let widths = [0.76_f32, 0.90, 0.62, 0.84];
    let mut col = view().w_full().min_w(px(160.0)).gap(px(8.0)).py(px(4.0));
    for idx in 0..count {
        let w = widths[idx % widths.len()];
        col = col.child(
            view()
                .h(px(10.0))
                .w(relative(w))
                .rounded(px(4.0))
                .bg(theme::fill),
        );
    }
    col.into_element()
}

fn open_mobile_inline_link(url: &str, actions: &MobileReplyCardActions) {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return;
    }
    match markdown::classify_markdown_link(trimmed, None) {
        markdown::MarkdownLinkTarget::External(_) => {
            crate::motion::tick();
            markdown::open_external_link_if_allowed(trimmed);
        }
        markdown::MarkdownLinkTarget::LocalPath { .. } => {
            actions.open_file(trimmed);
        }
        _ => {}
    }
}

fn md(raw: &str, actions: &MobileReplyCardActions) -> Text {
    render_inline_markdown(raw, actions, true)
}

fn md_passive(raw: &str, actions: &MobileReplyCardActions) -> Text {
    render_inline_markdown(raw, actions, false)
}

fn render_inline_markdown(
    raw: &str,
    actions: &MobileReplyCardActions,
    interactive_links: bool,
) -> Text {
    let parsed = parse_inline_markdown(raw);
    if parsed.is_plain() {
        return text(parsed.text);
    }
    let (code_fg, code_bg) = theme::inline_code_tint_adaptive();
    let spans: Vec<AnyElement> = parsed
        .segments()
        .into_iter()
        .map(|seg| {
            let mut span = text(seg.text.to_string());
            if seg.flags.bold {
                span = span.font_weight(FontWeight::SEMIBOLD);
            }
            if seg.flags.italic {
                span = span.italic();
            }
            if seg.flags.strikethrough {
                span = span.line_through();
            }
            if seg.flags.code {
                span = span
                    .font_family(theme::TERMINAL_FONT_FAMILY)
                    .bg(code_bg)
                    .rounded(px(4.0))
                    .px(px(4.0))
                    .py(px(0.5));
                if !seg.flags.link {
                    span = span.text_color(code_fg);
                }
            }
            if seg.flags.link {
                span = span
                    .text_color(theme::accent_blue)
                    .underline()
                    .text_decoration_color(move || theme::accent_blue().opacity(0.65))
                    .text_decoration_thickness(px(1.0));
                if interactive_links && let Some(url) = seg.link_url {
                    let url_owned = url.to_string();
                    let actions_open = actions.clone();
                    span = span.role(AccessibilityRole::Link).on_press(move || {
                        open_mobile_inline_link(&url_owned, &actions_open);
                    });
                }
            }
            span.into_element()
        })
        .collect();
    text("").children(spans)
}

fn render_reply_card_frame(
    card: &ReplyCard,
    card_key: &str,
    memory: &MobileReplyCardMemory,
    store: MobileReplyCardStore,
    actions: &MobileReplyCardActions,
) -> AnyElement {
    // Pure fallback text when card had no rows or raw body.
    if !card.fallback_text.is_empty() && card.rows.is_empty() && card.raw_body.is_none() {
        let mut box_v = view()
            .w_full()
            .min_w(px(0.0))
            .my(px(4.0))
            .rounded(px(theme::RADIUS_CHIP))
            .border_1()
            .border_color(theme::hairline)
            .bg(theme::block_surface)
            .px(px(14.0))
            .py(px(11.0))
            .gap(px(4.0));
        if let Some(title) = card.title() {
            box_v = box_v.child(
                md(title, actions)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(theme::font_detail()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::foreground),
            );
        }
        for line in &card.fallback_text {
            box_v = box_v.child(
                md(line, actions)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(theme::font_caption()))
                    .line_height(theme::line_height_for(theme::font_caption()))
                    .text_color(theme::text_secondary),
            );
        }
        return box_v.into_element();
    }

    // Settled interactive cards collapse into a compact confirmation bar.
    if card.done
        && card.kind.is_interactive_reply()
        && let Some(answer) = memory.sent_answer.as_deref()
        && !memory.expanded_after_settled
    {
        let expand_key = card_key.to_string();
        let mut left = view()
            .flex_1()
            .min_w(px(0.0))
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(
                svg(icon!("check"))
                    .size(px(14.0))
                    .flex_shrink_0()
                    .text_color(theme::accent_success),
            );
        if let Some(title) = card.title() {
            left = left.child(
                md_passive(title, actions)
                    .text_size(px(theme::font_micro()))
                    .text_color(theme::text_muted)
                    .truncate(),
            );
        }
        left = left.child(
            md_passive(answer, actions)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(theme::font_caption()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::foreground)
                .truncate(),
        );
        return view()
            .w_full()
            .min_w(px(0.0))
            .my(px(4.0))
            .rounded(px(theme::RADIUS_CHIP))
            .border_1()
            .border_color(theme::hairline)
            .bg(theme::block_surface)
            .px(px(12.0))
            .py(px(8.0))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(left)
            .child(
                button()
                    .on_press(move || {
                        store.update(&expand_key, |mem| mem.expanded_after_settled = true);
                    })
                    .min_h(px(30.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(theme::RADIUS_CONTROL))
                    .active(|s| s.bg(theme::row_pressed_bg()))
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        text(copy::text("Expand", "展开", "展開"))
                            .text_size(px(theme::font_micro()))
                            .text_color(theme::text_muted),
                    )
                    .child(
                        svg(icon!("chevron-down"))
                            .size(px(12.0))
                            .text_color(theme::text_muted),
                    ),
            )
            .into_element();
    }

    let framed = card.kind != ReplyCardKind::Kpi;
    let title = card_display_title(card);
    let aside = card_header_aside(card, memory);
    let show_tools = card.done && !card.kind.is_interactive_reply();
    let can_toggle_table = card.kind.supports_table_toggle() && card.headers.is_some();
    let show_fold = memory.sent_answer.is_some() && memory.expanded_after_settled;

    let mut container = view().w_full().min_w(px(0.0)).my(px(6.0)).gap(px(10.0));
    if framed {
        container = container
            .rounded(px(theme::RADIUS_CHIP))
            .border_1()
            .border_color(theme::hairline)
            .bg(theme::block_surface)
            .px(px(14.0))
            .py(px(12.0));
    }

    if title.is_some() || aside.is_some() || show_tools || show_fold {
        let mut right = view()
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .gap(px(6.0));
        if let Some(aside_text) = aside {
            right = right.child(
                text(aside_text)
                    .min_w(px(0.0))
                    .max_w(px(140.0))
                    .truncate()
                    .text_size(px(theme::font_hint()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::text_muted),
            );
        }
        if show_fold {
            let fold_key = card_key.to_string();
            right = right.child(
                button()
                    .on_press(move || {
                        store.update(&fold_key, |mem| mem.expanded_after_settled = false);
                    })
                    .min_h(px(28.0))
                    .px(px(7.0))
                    .py(px(3.0))
                    .rounded(px(theme::RADIUS_CONTROL))
                    .active(|s| s.bg(theme::row_pressed_bg()))
                    .flex_row()
                    .items_center()
                    .gap(px(3.0))
                    .child(
                        text(copy::text("Collapse", "收起", "收起"))
                            .text_size(px(theme::font_hint()))
                            .text_color(theme::text_muted),
                    )
                    .child(
                        svg(icon!("chevron-up"))
                            .size(px(11.5))
                            .text_color(theme::text_muted),
                    ),
            );
        }
        if show_tools {
            if can_toggle_table {
                let toggle_key = card_key.to_string();
                let toggle_label = if memory.show_table {
                    copy::text("Visual", "图表", "圖表")
                } else {
                    copy::text("Table", "表格", "表格")
                };
                right = right.child(
                    button()
                        .on_press(move || {
                            store.update(&toggle_key, |mem| mem.show_table = !mem.show_table);
                        })
                        .min_h(px(28.0))
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(theme::RADIUS_CONTROL))
                        .bg(theme::fill)
                        .active(|s| s.bg(theme::fill_strong()))
                        .child(
                            text(toggle_label)
                                .text_size(px(theme::font_hint()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::text_secondary),
                        ),
                );
            }
            let copy_md = card.to_markdown();
            right = right.child(
                button()
                    .accessibility_label(copy::text("Copy card", "复制卡片", "複製卡片"))
                    .on_press(move || {
                        crate::motion::tick();
                        drop(set_clipboard_text(copy_md.clone()));
                    })
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(px(theme::RADIUS_CONTROL))
                    .items_center()
                    .justify_center()
                    .active(|s| s.bg(theme::row_pressed_bg()))
                    .child(
                        svg(icon!("copy"))
                            .size(px(13.5))
                            .text_color(theme::text_muted),
                    ),
            );
        }

        let mut header = view()
            .w_full()
            .min_w(px(0.0))
            .flex_row()
            .items_start()
            .justify_between()
            .gap(px(10.0));
        if let Some(title_text) = title {
            header = header.child(
                md(&title_text, actions)
                    .flex_1()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(theme::font_detail()))
                    .line_height(theme::line_height_for(theme::font_detail()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::foreground),
            );
        } else {
            header = header.child(view().flex_1());
        }
        header = header.child(right);
        container = container.child(header);
    }

    let body = if can_toggle_table && memory.show_table {
        render_data_table(card, actions)
    } else {
        match card.kind {
            ReplyCardKind::Matrix | ReplyCardKind::Table => render_data_table(card, actions),
            ReplyCardKind::Kpi => render_stats_card(card, actions),
            ReplyCardKind::Chart => render_chart_card(card, actions),
            ReplyCardKind::Quota => render_usage_card(card, actions),
            ReplyCardKind::Status => render_state_list_card(card, actions),
            ReplyCardKind::Summary => match card.summary_layout() {
                ReplyCardSummaryLayout::Facts => render_facts_card(card, actions),
                ReplyCardSummaryLayout::Points => render_points_card(card, actions),
                ReplyCardSummaryLayout::Table => render_data_table(card, actions),
            },
            ReplyCardKind::Refs => render_links_card(card, actions),
            ReplyCardKind::Changeset => render_files_card(card, actions),
            ReplyCardKind::Milestones => render_timeline_card(card, actions),
            ReplyCardKind::Snippet | ReplyCardKind::Widget => render_code_card(card, actions),
            ReplyCardKind::Checklist => render_todo_card(card, card_key, memory, store, actions),
            ReplyCardKind::Compose => render_draft_card(card, card_key, memory, store, actions),
            ReplyCardKind::Pick => render_choice_card(card, card_key, memory, store, actions),
            ReplyCardKind::Survey => render_ask_card(card, card_key, memory, store, actions),
            ReplyCardKind::Params => render_form_card(card, card_key, memory, store, actions),
        }
    };
    container = container.child(body);

    if !card.kind.is_interactive_reply()
        && let Some(caption) = card.caption()
    {
        container = container.child(
            md(caption, actions)
                .w_full()
                .min_w(px(0.0))
                .whitespace_normal()
                .text_size(px(theme::font_micro()))
                .line_height(theme::line_height_for(theme::font_micro()))
                .text_color(theme::text_muted),
        );
    }

    container.into_element()
}

fn render_state_list_card(card: &ReplyCard, actions: &MobileReplyCardActions) -> AnyElement {
    if card.rows.is_empty() {
        return render_wait_rows(3);
    }
    let mut list = view().w_full().min_w(px(0.0));
    let total = card.rows.len();
    for (idx, row) in card.rows.iter().enumerate() {
        let name = row.first().map(String::as_str).unwrap_or("");
        let state_raw = row.get(1).map(String::as_str).unwrap_or("");
        let detail = row.get(2).map(String::as_str).unwrap_or("");
        let state = classify_state_token(state_raw);
        let is_last = idx + 1 == total;
        let stack_badge = should_stack_trailing_cell(state_raw, MAX_INLINE_TRAILING_COLS);
        let color = state_color(state);

        let mut text_col = view().flex_1().min_w(px(0.0)).gap(px(2.0)).child(
            md(name, actions)
                .w_full()
                .min_w(px(0.0))
                .whitespace_normal()
                .text_size(px(theme::font_caption()))
                .line_height(theme::line_height_for(theme::font_caption()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::foreground),
        );
        if !state_raw.is_empty() && stack_badge {
            text_col = text_col.child(
                view()
                    .self_start()
                    .max_w(relative(1.0))
                    .min_w(px(0.0))
                    .rounded(px(6.0))
                    .px(px(7.0))
                    .py(px(2.0))
                    .bg(color.opacity(0.12))
                    .child(
                        md(state_raw, actions)
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(theme::font_hint()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color),
                    ),
            );
        }
        if !detail.is_empty() {
            text_col = text_col.child(
                md(detail, actions)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(theme::font_micro()))
                    .line_height(theme::line_height_for(theme::font_micro()))
                    .text_color(theme::text_muted),
            );
        }

        let left = view()
            .flex_1()
            .min_w(px(0.0))
            .flex_row()
            .items_start()
            .gap(px(9.0))
            .child(view().pt(px(2.0)).child(render_state_badge_icon(state)))
            .child(text_col);

        let mut row_view = view()
            .w_full()
            .min_w(px(0.0))
            .py(px(8.0))
            .flex_row()
            .items_start()
            .justify_between()
            .gap(px(10.0))
            .child(left);
        if !is_last {
            row_view = row_view.border_b_1().border_color(theme::hairline);
        }
        if !state_raw.is_empty() && !stack_badge {
            row_view = row_view.child(
                view()
                    .min_w(px(0.0))
                    .flex_shrink_1()
                    .max_w(relative(0.38))
                    .rounded(px(6.0))
                    .px(px(7.0))
                    .py(px(2.0))
                    .bg(color.opacity(0.12))
                    .child(
                        md(state_raw, actions)
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(theme::font_hint()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color),
                    ),
            );
        }
        list = list.child(row_view);
    }
    list.into_element()
}

fn render_stats_card(card: &ReplyCard, actions: &MobileReplyCardActions) -> AnyElement {
    if card.rows.is_empty() {
        return render_wait_rows(2);
    }
    let mut grid = view()
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .flex_wrap()
        .gap(px(8.0));
    for row in &card.rows {
        let name = row.first().map(String::as_str).unwrap_or("");
        let value = row.get(1).map(String::as_str).unwrap_or("");
        let change = row.get(2).map(String::as_str).unwrap_or("");
        let delta_color = classify_delta_color(change);

        let mut tile = view()
            .flex_grow(1.0)
            .flex_shrink(1.0)
            .min_w(px(136.0))
            .rounded(px(theme::RADIUS_CHIP))
            .border_1()
            .border_color(theme::hairline)
            .bg(theme::block_surface)
            .px(px(12.0))
            .py(px(10.0))
            .gap(px(4.0))
            .child(
                md(name, actions)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(theme::font_hint()))
                    .text_color(theme::text_muted),
            )
            .child(
                md(value, actions)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(theme::font_heading()))
                    .line_height(px(theme::font_heading() * 1.25))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::foreground),
            );
        if !change.is_empty() {
            tile = tile.child(
                md(change, actions)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(theme::font_hint()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(delta_color),
            );
        }
        grid = grid.child(tile);
    }
    grid.into_element()
}

fn classify_delta_color(change: &str) -> Hsla {
    let t = change.trim();
    if t.starts_with('+') || t.starts_with('↑') {
        theme::accent_success()
    } else if t.starts_with('-') || t.starts_with('\u{2212}') || t.starts_with('↓') {
        theme::accent_red()
    } else {
        theme::text_muted()
    }
}

fn render_data_table(card: &ReplyCard, actions: &MobileReplyCardActions) -> AnyElement {
    let headers = card.headers.as_deref().unwrap_or(&[]);
    let col_count = headers
        .len()
        .max(card.rows.iter().map(Vec::len).max().unwrap_or(0));
    if col_count == 0 {
        return render_wait_rows(3);
    }
    let best_name = card.recommended().map(|b| b.trim().to_ascii_lowercase());
    let best_col = best_name.as_deref().and_then(|target| {
        headers.iter().position(|h| {
            let clean = h.trim().to_ascii_lowercase();
            clean == target || clean.contains(target)
        })
    });
    let wide = col_count > 2;
    let info = theme::accent_blue();

    let mut tbl = view()
        .w_full()
        .min_w(px(if wide {
            (col_count as f32) * 124.0
        } else {
            0.0
        }))
        .rounded(px(theme::RADIUS_CONTROL))
        .border_1()
        .border_color(theme::hairline)
        .overflow_hidden();

    if !headers.is_empty() {
        let mut head = view()
            .w_full()
            .min_w(px(0.0))
            .flex_row()
            .items_stretch()
            .bg(theme::fill)
            .border_b_1()
            .border_color(theme::hairline);
        for (c_idx, label) in headers.iter().enumerate() {
            let is_best = best_col == Some(c_idx);
            let mut cell = view()
                .flex_1()
                .min_w(px(0.0))
                .px(px(10.0))
                .py(px(8.0))
                .gap(px(3.0));
            if is_best {
                cell = cell.bg(info.opacity(0.10));
            }
            let mut title_row = view()
                .w_full()
                .min_w(px(0.0))
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0))
                .child(
                    md(label, actions)
                        .whitespace_normal()
                        .text_size(px(theme::font_micro()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if is_best {
                            info
                        } else {
                            theme::text_secondary()
                        }),
                );
            if is_best {
                title_row = title_row.child(
                    view()
                        .rounded(px(4.0))
                        .px(px(5.0))
                        .py(px(1.0))
                        .bg(info.opacity(0.16))
                        .child(
                            text(copy::text("Best", "推荐", "推薦"))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(info),
                        ),
                );
            }
            head = head.child(cell.child(title_row));
        }
        tbl = tbl.child(head);
    }

    for (r_idx, row) in card.rows.iter().enumerate() {
        let is_last = r_idx + 1 == card.rows.len();
        let mut row_v = view().w_full().min_w(px(0.0)).flex_row().items_stretch();
        if r_idx % 2 == 1 {
            row_v = row_v.bg(theme::fill().opacity(0.45));
        }
        if !is_last {
            row_v = row_v.border_b_1().border_color(theme::hairline);
        }
        for c_idx in 0..col_count {
            let val = row.get(c_idx).map(String::as_str).unwrap_or("");
            let is_best = best_col == Some(c_idx);
            let mut cell = view().flex_1().min_w(px(0.0)).px(px(10.0)).py(px(8.0));
            if is_best {
                cell = cell.bg(info.opacity(0.05));
            }
            let content: AnyElement = if is_yes_token(val) {
                let ok = theme::accent_success();
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(svg(icon!("check")).size(px(13.0)).text_color(ok))
                    .child(
                        text(val.to_string())
                            .text_size(px(theme::font_micro()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(ok),
                    )
                    .into_element()
            } else if is_no_token(val) && val.trim() != "-" && val.trim() != "—" {
                text(val.to_string())
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(theme::font_micro()))
                    .text_color(theme::text_muted)
                    .into_element()
            } else {
                md(val, actions)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(theme::font_micro()))
                    .line_height(theme::line_height_for(theme::font_micro()))
                    .font_weight(if c_idx == 0 {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if c_idx == 0 {
                        theme::foreground()
                    } else {
                        theme::text_secondary()
                    })
                    .into_element()
            };
            row_v = row_v.child(cell.child(content));
        }
        tbl = tbl.child(row_v);
    }

    if wide {
        pager::guard_horizontal_scroll(scroll().horizontal().w_full().min_w(px(0.0)))
            .child(tbl)
            .into_element()
    } else {
        tbl.into_element()
    }
}

fn render_chart_card(card: &ReplyCard, actions: &MobileReplyCardActions) -> AnyElement {
    if card.rows.is_empty() {
        return render_wait_rows(4);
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
    let palette = theme::chart_palette();

    if kind == "donut" || kind == "pie" {
        return render_share_chart(card, &unit, palette, actions);
    }
    if kind == "column" {
        return render_column_chart(card, &unit, palette, actions);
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

    let mut root = view().w_full().min_w(px(0.0)).gap(px(9.0));
    if series_count > 1 && headers.len() > 1 {
        let mut legend = view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(10.0));
        for s_idx in 0..series_count {
            let label = headers
                .get(s_idx + 1)
                .cloned()
                .unwrap_or_else(|| format!("Series {}", s_idx + 1));
            let color = palette[s_idx % palette.len()];
            legend = legend.child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(view().w(px(8.0)).h(px(8.0)).rounded(px(2.0)).bg(color))
                    .child(
                        md(&label, actions)
                            .text_size(px(theme::font_hint()))
                            .text_color(theme::text_muted),
                    ),
            );
        }
        root = root.child(legend);
    }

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
            let mut track = view()
                .w_full()
                .min_w(px(160.0))
                .h(px(8.0))
                .rounded_full()
                .bg(theme::fill)
                .overflow_hidden()
                .flex_row();
            for (s_idx, v) in vals.iter().enumerate() {
                if *v > 0.0 {
                    let frac = (*v / max_val).clamp(0.01, 1.0) as f32;
                    track = track.child(
                        view()
                            .h_full()
                            .w(relative(frac))
                            .bg(palette[s_idx % palette.len()]),
                    );
                }
            }
            root = root.child(
                view()
                    .w_full()
                    .gap(px(4.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                md(&label, actions)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .whitespace_normal()
                                    .text_size(px(theme::font_micro()))
                                    .text_color(theme::text_secondary),
                            )
                            .child(
                                text(format_number_with_unit(sum, &unit))
                                    .flex_shrink_0()
                                    .text_size(px(theme::font_micro()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::foreground),
                            ),
                    )
                    .child(track),
            );
        } else {
            let mut group = view().w_full().gap(px(4.0));
            for s_idx in 0..series_count {
                let raw_val = row.get(s_idx + 1).map(String::as_str).unwrap_or("");
                let num = parse_numeric_value(raw_val).unwrap_or(0.0);
                let frac = (num.abs() / max_val).clamp(0.02, 1.0) as f32;
                let color = if series_count == 1 && lower_is_better {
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
                group = group.child(
                    view()
                        .w_full()
                        .gap(px(3.0))
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    md(&row_label, actions)
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .whitespace_normal()
                                        .text_size(px(theme::font_micro()))
                                        .text_color(if s_idx == 0 {
                                            theme::text_secondary()
                                        } else {
                                            theme::text_muted()
                                        }),
                                )
                                .child(
                                    text(value_display)
                                        .flex_shrink_0()
                                        .text_size(px(theme::font_micro()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme::foreground),
                                ),
                        )
                        .child(
                            view()
                                .w_full()
                                .min_w(px(160.0))
                                .h(px(7.5))
                                .rounded_full()
                                .bg(theme::fill)
                                .overflow_hidden()
                                .child(view().h_full().w(relative(frac)).rounded_full().bg(color)),
                        ),
                );
            }
            root = root.child(group);
        }
    }
    root.into_element()
}

fn render_column_chart(
    card: &ReplyCard,
    unit: &str,
    palette: [Hsla; 5],
    actions: &MobileReplyCardActions,
) -> AnyElement {
    let max_val = card
        .rows
        .iter()
        .filter_map(|r| r.get(1).and_then(|v| parse_numeric_value(v)))
        .map(f64::abs)
        .fold(0.0_f64, f64::max)
        .max(1.0);
    let mut cols = view()
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .items_end()
        .gap(px(8.0))
        .pt(px(8.0));
    for (idx, row) in card.rows.iter().enumerate() {
        let label = row.first().map(String::as_str).unwrap_or("");
        let raw_val = row.get(1).map(String::as_str).unwrap_or("");
        let num = parse_numeric_value(raw_val).unwrap_or(0.0);
        let h_px = ((num.abs() / max_val) as f32 * 96.0).clamp(6.0, 96.0);
        let val_text = if unit.is_empty() || raw_val.contains(unit) {
            raw_val.to_string()
        } else {
            format!("{raw_val}{unit}")
        };
        cols = cols.child(
            view()
                .flex_1()
                .min_w(px(40.0))
                .items_center()
                .gap(px(4.0))
                .child(
                    text(val_text)
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text_secondary)
                        .truncate(),
                )
                .child(
                    view()
                        .w(px(22.0))
                        .h(px(h_px))
                        .rounded(px(5.0))
                        .bg(palette[idx % palette.len()]),
                )
                .child(
                    md_passive(label, actions)
                        .text_size(px(11.0))
                        .text_color(theme::text_muted)
                        .truncate(),
                ),
        );
    }
    if card.rows.len() > 5 {
        pager::guard_horizontal_scroll(scroll().horizontal().w_full().min_w(px(0.0)))
            .child(cols.min_w(px((card.rows.len() as f32) * 56.0)))
            .into_element()
    } else {
        cols.into_element()
    }
}

fn render_share_chart(
    card: &ReplyCard,
    unit: &str,
    palette: [Hsla; 5],
    actions: &MobileReplyCardActions,
) -> AnyElement {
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

    let mut bar = view()
        .w_full()
        .min_w(px(160.0))
        .h(px(10.0))
        .rounded_full()
        .bg(theme::fill)
        .overflow_hidden()
        .flex_row()
        .gap(px(1.5));
    let mut legend = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(10.0));

    for (idx, (label, val, raw)) in items.iter().enumerate() {
        let frac = (*val / total).clamp(0.01, 1.0) as f32;
        let pct = (*val / total * 100.0).round() as i32;
        let color = palette[idx % palette.len()];
        bar = bar.child(view().h_full().w(relative(frac)).bg(color));
        let suffix = if !unit.is_empty() && !raw.contains(unit) {
            format!("{raw}{unit} ({pct}%)")
        } else if raw.is_empty() {
            format!("{pct}%")
        } else {
            format!("{raw} ({pct}%)")
        };
        legend = legend.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(view().w(px(8.0)).h(px(8.0)).rounded_full().bg(color))
                .child(
                    md(label, actions)
                        .text_size(px(theme::font_hint()))
                        .text_color(theme::text_secondary),
                )
                .child(
                    text(suffix)
                        .text_size(px(theme::font_hint()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground),
                ),
        );
    }

    view()
        .w_full()
        .gap(px(8.0))
        .child(bar)
        .child(legend)
        .into_element()
}

fn format_number_with_unit(val: f64, unit: &str) -> String {
    let formatted = if (val.fract()).abs() < 1e-6 {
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

fn render_usage_card(card: &ReplyCard, actions: &MobileReplyCardActions) -> AnyElement {
    if card.rows.is_empty() {
        return render_wait_rows(3);
    }
    let mut col = view().w_full().min_w(px(0.0)).gap(px(10.0));
    for row in &card.rows {
        let what = row.first().map(String::as_str).unwrap_or("");
        let used_raw = row.get(1).map(String::as_str).unwrap_or("");
        let limit_raw = row.get(2).map(String::as_str).unwrap_or("");
        let note = row.get(3).map(String::as_str).unwrap_or("");

        let used = parse_numeric_value(used_raw).unwrap_or(0.0).max(0.0);
        let limit = parse_numeric_value(limit_raw).unwrap_or(100.0).max(1e-6);
        let ratio = (used / limit).clamp(0.0, 1.0) as f32;
        let pct = (ratio * 100.0).round() as i32;
        let fill_color = if ratio >= 0.90 {
            theme::accent_red()
        } else if ratio >= 0.75 {
            theme::accent_yellow()
        } else {
            theme::accent_blue()
        };

        let mut item = view()
            .w_full()
            .gap(px(4.0))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        md(what, actions)
                            .flex_1()
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(theme::font_caption()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::foreground),
                    )
                    .child(
                        text(format!("{used_raw} / {limit_raw} ({pct}%)"))
                            .min_w(px(0.0))
                            .flex_shrink_1()
                            .max_w(relative(0.48))
                            .truncate()
                            .text_right()
                            .text_size(px(theme::font_hint()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(fill_color),
                    ),
            )
            .child(
                view()
                    .w_full()
                    .min_w(px(160.0))
                    .h(px(7.0))
                    .rounded_full()
                    .bg(theme::fill)
                    .overflow_hidden()
                    .child(
                        view()
                            .h_full()
                            .w(relative(ratio.clamp(0.02, 1.0)))
                            .rounded_full()
                            .bg(fill_color),
                    ),
            );
        if !note.is_empty() {
            item = item.child(
                md(note, actions)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(theme::font_hint()))
                    .text_color(theme::text_muted),
            );
        }
        col = col.child(item);
    }
    col.into_element()
}

fn render_points_card(card: &ReplyCard, actions: &MobileReplyCardActions) -> AnyElement {
    if card.rows.is_empty() {
        return render_wait_rows(3);
    }
    let mut col = view().w_full().min_w(px(0.0));
    let total = card.rows.len();
    for (idx, row) in card.rows.iter().enumerate() {
        let point = row.first().map(String::as_str).unwrap_or("");
        let why = row.get(1).map(String::as_str).unwrap_or("");
        let figure = row.get(2).map(String::as_str).unwrap_or("");
        let stack_figure = should_stack_trailing_cell(figure, MAX_INLINE_TRAILING_COLS);

        let mut primary = view().min_w(px(0.0)).gap(px(2.0));
        if stack_figure {
            primary = primary.w_full();
        } else {
            primary = primary.flex_1();
        }
        primary = primary.child(
            md(point, actions)
                .w_full()
                .min_w(px(0.0))
                .whitespace_normal()
                .text_size(px(theme::font_caption()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground),
        );
        if !why.is_empty() {
            primary = primary.child(
                md(why, actions)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(theme::font_micro()))
                    .line_height(theme::line_height_for(theme::font_micro()))
                    .text_color(theme::text_muted),
            );
        }

        let mut row_v = if stack_figure {
            let accent = theme::accent_blue();
            view()
                .w_full()
                .min_w(px(0.0))
                .py(px(8.0))
                .gap(px(4.0))
                .child(primary)
                .child(
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .mt(px(2.0))
                        .pl(px(9.0))
                        .border_l(px(2.0))
                        .border_l_color(accent.opacity(0.55))
                        .child(
                            md(figure, actions)
                                .w_full()
                                .min_w(px(0.0))
                                .whitespace_normal()
                                .text_size(px(theme::font_micro()))
                                .line_height(theme::line_height_for(theme::font_micro()))
                                .text_color(theme::foreground),
                        ),
                )
        } else {
            let mut row = view()
                .w_full()
                .min_w(px(0.0))
                .py(px(8.0))
                .flex_row()
                .items_start()
                .justify_between()
                .gap(px(10.0))
                .child(primary);
            if !figure.is_empty() {
                row = row.child(
                    md(figure, actions)
                        .min_w(px(0.0))
                        .flex_shrink_1()
                        .max_w(relative(0.40))
                        .whitespace_normal()
                        .text_right()
                        .text_size(px(theme::font_caption()))
                        .line_height(theme::line_height_for(theme::font_caption()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::accent_blue),
                );
            }
            row
        };
        if idx + 1 < total {
            row_v = row_v.border_b_1().border_color(theme::hairline);
        }
        col = col.child(row_v);
    }
    col.into_element()
}

fn render_facts_card(card: &ReplyCard, actions: &MobileReplyCardActions) -> AnyElement {
    if card.rows.is_empty() {
        return render_wait_rows(3);
    }
    let mut col = view().w_full().min_w(px(0.0));
    let total = card.rows.len();
    for (idx, row) in card.rows.iter().enumerate() {
        let name = row.first().map(String::as_str).unwrap_or("");
        let value = row.get(1).map(String::as_str).unwrap_or("");
        let mut row_v = view()
            .w_full()
            .min_w(px(0.0))
            .py(px(7.0))
            .flex_row()
            .items_start()
            .justify_between()
            .gap(px(10.0))
            .child(
                md(name, actions)
                    .w(px(104.0))
                    .max_w(relative(0.40))
                    .min_w(px(0.0))
                    .flex_shrink_0()
                    .whitespace_normal()
                    .text_size(px(theme::font_micro()))
                    .text_color(theme::text_muted),
            )
            .child(
                md(value, actions)
                    .flex_1()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(theme::font_micro()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::foreground),
            );
        if idx + 1 < total {
            row_v = row_v.border_b_1().border_color(theme::hairline);
        }
        col = col.child(row_v);
    }
    col.into_element()
}

fn render_links_card(card: &ReplyCard, actions: &MobileReplyCardActions) -> AnyElement {
    if card.rows.is_empty() {
        return render_wait_rows(2);
    }
    let mut col = view().w_full().min_w(px(0.0)).gap(px(4.0));
    for row in &card.rows {
        let name = row.first().map(String::as_str).unwrap_or("");
        let url = row.get(1).cloned().unwrap_or_default();
        let state_raw = row.get(2).map(String::as_str).unwrap_or("");
        let note = row.get(3).map(String::as_str).unwrap_or("");
        let stack_state = should_stack_trailing_cell(state_raw, MAX_INLINE_TRAILING_COLS);
        let state_badge_color = state_color(classify_state_token(state_raw));

        let title_el = if name.is_empty() {
            text(url.clone())
        } else {
            md_passive(name, actions)
        };
        let mut mid = view().flex_1().min_w(px(0.0)).gap(px(2.0)).child(
            title_el
                .w_full()
                .min_w(px(0.0))
                .whitespace_normal()
                .text_size(px(theme::font_caption()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::accent_blue),
        );
        if !state_raw.is_empty() && stack_state {
            mid = mid.child(
                view()
                    .self_start()
                    .max_w(relative(1.0))
                    .min_w(px(0.0))
                    .rounded(px(5.0))
                    .px(px(6.5))
                    .py(px(2.0))
                    .bg(state_badge_color.opacity(0.12))
                    .child(
                        md_passive(state_raw, actions)
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(theme::font_hint()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(state_badge_color),
                    ),
            );
        }
        if !note.is_empty() {
            mid = mid.child(
                md_passive(note, actions)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(theme::font_micro()))
                    .text_color(theme::text_muted),
            );
        } else if !url.is_empty() {
            mid = mid.child(
                text(url.clone())
                    .w_full()
                    .min_w(px(0.0))
                    .text_size(px(theme::font_hint()))
                    .text_color(theme::text_muted)
                    .truncate(),
            );
        }

        let target_url = url.clone();
        let actions_open = actions.clone();
        let mut row_btn = button()
            .on_press(move || {
                open_mobile_inline_link(&target_url, &actions_open);
            })
            .w_full()
            .min_w(px(0.0))
            .min_h(px(36.0))
            .px(px(8.0))
            .py(px(7.0))
            .rounded(px(theme::RADIUS_CONTROL))
            .active(|s| s.bg(theme::row_pressed_bg()))
            .flex_row()
            .items_start()
            .justify_between()
            .gap(px(8.0))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_start()
                    .gap(px(8.0))
                    .child(
                        view().pt(px(2.0)).child(
                            svg(icon!("globe"))
                                .size(px(14.0))
                                .text_color(theme::accent_blue),
                        ),
                    )
                    .child(mid),
            );
        if !state_raw.is_empty() && !stack_state {
            row_btn = row_btn.child(
                view()
                    .min_w(px(0.0))
                    .flex_shrink_1()
                    .max_w(relative(0.36))
                    .rounded(px(5.0))
                    .px(px(6.5))
                    .py(px(2.0))
                    .bg(state_badge_color.opacity(0.12))
                    .child(
                        md_passive(state_raw, actions)
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(theme::font_hint()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(state_badge_color),
                    ),
            );
        }
        col = col.child(row_btn);
    }
    col.into_element()
}

fn render_files_card(card: &ReplyCard, actions: &MobileReplyCardActions) -> AnyElement {
    if card.rows.is_empty() {
        return render_wait_rows(3);
    }
    let mut col = view().w_full().min_w(px(0.0)).gap(px(4.0));
    for row in &card.rows {
        let path = row.first().cloned().unwrap_or_default();
        let diff_raw = row.get(1).map(String::as_str).unwrap_or("");
        let note = row.get(2).map(String::as_str).unwrap_or("");
        let (added, removed) = parse_file_diff_counts(diff_raw);
        let file_icon_kind = inline_token::resolve_file_icon_kind(Some(&path), None);
        let icon_src = file_icon_kind
            .map(FileIconKind::icon)
            .unwrap_or_else(|| icon!("file-text"));
        let icon_color = file_icon_kind
            .map(FileIconKind::color)
            .unwrap_or_else(theme::accent_blue);

        let mut mid = view().flex_1().min_w(px(0.0)).gap(px(2.0)).child(
            text(path.clone())
                .w_full()
                .min_w(px(0.0))
                .whitespace_normal()
                .text_size(px(theme::font_micro()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::foreground),
        );
        if !note.is_empty() {
            mid = mid.child(
                md_passive(note, actions)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(theme::font_hint()))
                    .text_color(theme::text_muted),
            );
        }

        let mut diff_badges = view()
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .gap(px(5.0));
        if let Some(a) = added {
            diff_badges = diff_badges.child(
                text(format!("+{a}"))
                    .text_size(px(theme::font_hint()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::accent_success),
            );
        }
        if let Some(r) = removed {
            diff_badges = diff_badges.child(
                text(format!("\u{2212}{r}"))
                    .text_size(px(theme::font_hint()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::accent_red),
            );
        }

        let actions_open = actions.clone();
        let open_path = path.clone();
        col = col.child(
            button()
                .on_press(move || {
                    actions_open.open_file(&open_path);
                })
                .w_full()
                .min_w(px(0.0))
                .min_h(px(36.0))
                .px(px(8.0))
                .py(px(7.0))
                .rounded(px(theme::RADIUS_CONTROL))
                .active(|s| s.bg(theme::row_pressed_bg()))
                .flex_row()
                .items_start()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_start()
                        .gap(px(8.0))
                        .child(view().pt(px(2.0)).child(
                            if file_icon_kind.is_some_and(FileIconKind::is_polychrome) {
                                image(icon_src).size(px(14.0)).into_element()
                            } else {
                                svg(icon_src)
                                    .size(px(14.0))
                                    .text_color(icon_color)
                                    .into_element()
                            },
                        ))
                        .child(mid),
                )
                .child(diff_badges),
        );
    }
    col.into_element()
}

fn render_timeline_card(card: &ReplyCard, actions: &MobileReplyCardActions) -> AnyElement {
    if card.rows.is_empty() {
        return render_wait_rows(3);
    }
    let mut col = view().w_full().min_w(px(0.0));
    let total = card.rows.len();
    for (idx, row) in card.rows.iter().enumerate() {
        let time = row.first().cloned().unwrap_or_default();
        let what = row.get(1).map(String::as_str).unwrap_or("");
        let detail = row.get(2).map(String::as_str).unwrap_or("");
        let state_raw = row.get(3).map(String::as_str).unwrap_or("");
        let state = if state_raw.is_empty() {
            ReplyCardState::Pending
        } else {
            classify_state_token(state_raw)
        };
        let dot_color = state_color(state);
        let is_last = idx + 1 == total;

        let mut rail = view()
            .w(px(16.0))
            .flex_shrink_0()
            .items_center()
            .pt(px(5.0))
            .child(view().w(px(8.0)).h(px(8.0)).rounded_full().bg(dot_color));
        if !is_last {
            rail = rail.child(
                view()
                    .w(px(1.5))
                    .flex_1()
                    .min_h(px(16.0))
                    .mt(px(3.0))
                    .bg(theme::hairline),
            );
        }

        let mut top = view()
            .w_full()
            .min_w(px(0.0))
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0));
        if !time.is_empty() {
            top = top.child(
                text(time)
                    .text_size(px(theme::font_hint()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::text_muted),
            );
        }
        top = top.child(
            md(what, actions)
                .whitespace_normal()
                .text_size(px(theme::font_caption()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::foreground),
        );
        if !state_raw.is_empty() {
            top = top.child(
                view()
                    .rounded(px(4.5))
                    .px(px(5.5))
                    .py(px(1.5))
                    .bg(dot_color.opacity(0.12))
                    .child(
                        md(state_raw, actions)
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(dot_color),
                    ),
            );
        }

        let mut body = view()
            .flex_1()
            .min_w(px(0.0))
            .pb(if is_last { px(0.0) } else { px(11.0) })
            .gap(px(2.0))
            .child(top);
        if !detail.is_empty() {
            body = body.child(
                md(detail, actions)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(theme::font_micro()))
                    .line_height(theme::line_height_for(theme::font_micro()))
                    .text_color(theme::text_muted),
            );
        }

        col = col.child(
            view()
                .w_full()
                .min_w(px(0.0))
                .flex_row()
                .items_stretch()
                .gap(px(8.0))
                .child(rail)
                .child(body),
        );
    }
    col.into_element()
}

fn render_code_card(card: &ReplyCard, actions: &MobileReplyCardActions) -> AnyElement {
    let raw = card.raw_body.as_deref().unwrap_or("");
    let lang = card.syntax().unwrap_or("");
    let mut root = view().w_full().min_w(px(0.0)).gap(px(8.0));

    let code_copy = raw.to_string();
    let mut code_box = view()
        .w_full()
        .min_w(px(0.0))
        .rounded(px(theme::RADIUS_CONTROL))
        .border_1()
        .border_color(theme::hairline)
        .bg(theme::code_surface_adaptive())
        .overflow_hidden();

    if !lang.is_empty() || !raw.is_empty() {
        code_box = code_box.child(
            view()
                .w_full()
                .px(px(10.0))
                .py(px(6.0))
                .border_b_1()
                .border_color(theme::hairline)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(if lang.is_empty() {
                        copy::text("Code", "代码", "程式碼").to_string()
                    } else {
                        lang.to_string()
                    })
                    .text_size(px(theme::font_hint()))
                    .text_color(theme::text_muted),
                )
                .child(
                    button()
                        .on_press(move || {
                            crate::motion::tick();
                            drop(set_clipboard_text(code_copy.clone()));
                        })
                        .min_h(px(26.0))
                        .px(px(7.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .active(|s| s.bg(theme::row_pressed_bg()))
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            svg(icon!("copy"))
                                .size(px(12.0))
                                .text_color(theme::text_muted),
                        )
                        .child(
                            text(copy::text("Copy", "复制", "複製"))
                                .text_size(px(theme::font_hint()))
                                .text_color(theme::text_muted),
                        ),
                ),
        );
    }

    let code_size = theme::font_micro();
    code_box = code_box.child(
        pager::guard_horizontal_scroll(scroll().horizontal().w_full().min_w(px(0.0))).child(
            view().px(px(12.0)).py(px(10.0)).child(
                text(raw.to_string())
                    .font_family(theme::TERMINAL_FONT_FAMILY)
                    .text_size(px(code_size))
                    .line_height(px(code_size * 1.5))
                    .text_color(theme::foreground),
            ),
        ),
    );
    root = root.child(code_box);

    if !card.rows.is_empty() {
        let info = theme::accent_blue();
        let mut notes = view().w_full().min_w(px(0.0)).gap(px(5.0));
        for row in &card.rows {
            let mark = row.first().cloned().unwrap_or_default();
            let note = row.get(1).map(String::as_str).unwrap_or("");
            notes = notes.child(
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_start()
                    .gap(px(8.0))
                    .child(
                        view()
                            .min_w(px(0.0))
                            .flex_shrink_1()
                            .max_w(relative(0.36))
                            .rounded(px(4.5))
                            .px(px(6.0))
                            .py(px(1.5))
                            .bg(info.opacity(0.14))
                            .child(
                                text(mark)
                                    .min_w(px(0.0))
                                    .whitespace_normal()
                                    .font_family(theme::TERMINAL_FONT_FAMILY)
                                    .text_size(px(theme::font_hint()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(info),
                            ),
                    )
                    .child(
                        md(note, actions)
                            .flex_1()
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(theme::font_micro()))
                            .line_height(theme::line_height_for(theme::font_micro()))
                            .text_color(theme::text_secondary),
                    ),
            );
        }
        root = root.child(notes);
    }

    root.into_element()
}

fn render_todo_card(
    card: &ReplyCard,
    card_key: &str,
    memory: &MobileReplyCardMemory,
    store: MobileReplyCardStore,
    actions: &MobileReplyCardActions,
) -> AnyElement {
    if card.rows.is_empty() {
        return render_wait_rows(3);
    }
    let mut col = view().w_full().min_w(px(0.0)).gap(px(4.0));
    for (idx, row) in card.rows.iter().enumerate() {
        let what = row.first().map(String::as_str).unwrap_or("");
        let how = row.get(1).map(String::as_str).unwrap_or("");
        let ticked = memory.ticked_todos.contains(&idx);
        let key_toggle = card_key.to_string();
        let ok = theme::accent_success();

        let checkbox = view()
            .w(px(18.0))
            .h(px(18.0))
            .flex_shrink_0()
            .rounded(px(5.0))
            .border(px(1.5))
            .border_color(if ticked { ok } else { theme::border_input() })
            .bg(if ticked {
                ok
            } else {
                theme::block_surface().alpha(0.0)
            })
            .items_center()
            .justify_center()
            .child(if ticked {
                svg(icon!("check"))
                    .size(px(11.0))
                    .text_color(theme::action_primary_label)
                    .into_element()
            } else {
                view().into_element()
            });

        let mut text_col = view().flex_1().min_w(px(0.0)).gap(px(2.0)).child(
            md_passive(what, actions)
                .w_full()
                .min_w(px(0.0))
                .whitespace_normal()
                .text_size(px(theme::font_caption()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if ticked {
                    theme::text_muted()
                } else {
                    theme::foreground()
                }),
        );
        if !how.is_empty() {
            text_col = text_col.child(
                md_passive(how, actions)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(theme::font_micro()))
                    .text_color(theme::text_muted),
            );
        }

        col = col.child(
            button()
                .on_press(move || {
                    crate::motion::tick();
                    store.update(&key_toggle, |mem| {
                        if !mem.ticked_todos.remove(&idx) {
                            mem.ticked_todos.insert(idx);
                        }
                    });
                })
                .w_full()
                .min_w(px(0.0))
                .min_h(px(36.0))
                .px(px(6.0))
                .py(px(6.0))
                .rounded(px(theme::RADIUS_CONTROL))
                .active(|s| s.bg(theme::row_pressed_bg()))
                .flex_row()
                .items_start()
                .gap(px(9.0))
                .child(view().pt(px(2.0)).child(checkbox))
                .child(text_col),
        );
    }
    col.into_element()
}

fn render_draft_card(
    card: &ReplyCard,
    card_key: &str,
    memory: &MobileReplyCardMemory,
    store: MobileReplyCardStore,
    actions: &MobileReplyCardActions,
) -> AnyElement {
    let to = card.recipient().unwrap_or("");
    let subject = card.subject().unwrap_or("");
    let body = card.raw_body.as_deref().unwrap_or("");
    let mut root = view().w_full().min_w(px(0.0)).gap(px(9.0));

    if !to.is_empty() || !subject.is_empty() {
        let mut meta = view()
            .w_full()
            .pb(px(7.0))
            .border_b_1()
            .border_color(theme::hairline)
            .gap(px(4.0));
        if !to.is_empty() {
            meta = meta.child(
                view()
                    .w_full()
                    .flex_row()
                    .gap(px(6.0))
                    .child(
                        text(copy::text("To:", "收件人：", "收件者："))
                            .text_size(px(theme::font_micro()))
                            .text_color(theme::text_muted),
                    )
                    .child(
                        text(to.to_string())
                            .flex_1()
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(theme::font_micro()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::foreground),
                    ),
            );
        }
        if !subject.is_empty() {
            meta = meta.child(
                view()
                    .w_full()
                    .flex_row()
                    .gap(px(6.0))
                    .child(
                        text(copy::text("Subject:", "主题：", "主旨："))
                            .text_size(px(theme::font_micro()))
                            .text_color(theme::text_muted),
                    )
                    .child(
                        text(subject.to_string())
                            .flex_1()
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(theme::font_micro()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::foreground),
                    ),
            );
        }
        root = root.child(meta);
    }

    root = root.child(
        text(body.to_string())
            .w_full()
            .min_w(px(0.0))
            .whitespace_normal()
            .text_size(px(theme::font_caption()))
            .line_height(theme::line_height_for(theme::font_caption()))
            .text_color(theme::foreground),
    );

    if card.done && memory.sent_answer.is_none() {
        let copy_body = body.to_string();
        let mut action_row = view().w_full().flex_row().justify_end().gap(px(8.0)).child(
            button()
                .on_press(move || {
                    crate::motion::tick();
                    drop(set_clipboard_text(copy_body.clone()));
                })
                .min_h(px(36.0))
                .px(px(12.0))
                .py(px(7.0))
                .rounded(px(theme::RADIUS_CONTROL))
                .border_1()
                .border_color(theme::hairline)
                .bg(theme::fill)
                .active(|s| s.bg(theme::fill_strong()))
                .items_center()
                .justify_center()
                .child(
                    text(copy::text("Copy", "复制", "複製"))
                        .text_size(px(theme::font_micro()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text_secondary),
                ),
        );
        if actions.on_send.is_some() {
            let send_body = body.to_string();
            let actions_send = actions.clone();
            let send_key = card_key.to_string();
            action_row = action_row.child(
                button()
                    .on_press(move || {
                        if !send_body.trim().is_empty() {
                            store.update(&send_key, |mem| {
                                mem.sent_answer = Some(
                                    copy::text("Sent draft", "已发送草稿", "已傳送草稿")
                                        .to_string(),
                                );
                                mem.expanded_after_settled = false;
                            });
                            actions_send.send(&send_body);
                        }
                    })
                    .min_h(px(36.0))
                    .px(px(14.0))
                    .py(px(7.0))
                    .rounded(px(theme::RADIUS_CONTROL))
                    .bg(theme::action_primary)
                    .active(|s| s.opacity(0.8))
                    .items_center()
                    .justify_center()
                    .child(
                        text(copy::text("Send", "发送", "傳送"))
                            .text_size(px(theme::font_micro()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::action_primary_label),
                    ),
            );
        }
        root = root.child(action_row);
    }

    root.into_element()
}

fn render_choice_card(
    card: &ReplyCard,
    card_key: &str,
    memory: &MobileReplyCardMemory,
    store: MobileReplyCardStore,
    actions: &MobileReplyCardActions,
) -> AnyElement {
    if card.rows.is_empty() {
        return render_wait_rows(2);
    }
    let best = card.recommended().map(|s| s.trim().to_ascii_lowercase());
    let settled = memory.sent_answer.is_some();
    let info = theme::accent_blue();
    let ok = theme::accent_success();
    let mut col = view().w_full().min_w(px(0.0)).gap(px(8.0));

    for row in &card.rows {
        let option = row.first().cloned().unwrap_or_default();
        let why = row.get(1).map(String::as_str).unwrap_or("");
        let cost = row.get(2).map(String::as_str).unwrap_or("");
        let is_best = best
            .as_deref()
            .is_some_and(|b| option.trim().to_ascii_lowercase() == b);
        let is_chosen = memory.sent_answer.as_deref() == Some(option.as_str());

        let mut head = view()
            .w_full()
            .min_w(px(0.0))
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .child(
                md_passive(&option, actions)
                    .whitespace_normal()
                    .text_size(px(theme::font_caption()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if is_chosen { ok } else { theme::foreground() }),
            );
        if is_best {
            head = head.child(
                view()
                    .rounded(px(5.0))
                    .px(px(6.0))
                    .py(px(1.5))
                    .bg(info.opacity(0.14))
                    .child(
                        text(copy::text("Recommended", "推荐", "推薦"))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(info),
                    ),
            );
        }

        let stack_cost = should_stack_trailing_cell(cost, MAX_INLINE_TRAILING_COLS);
        let mut left = view().flex_1().min_w(px(0.0)).gap(px(3.0)).child(head);
        if !why.is_empty() {
            left = left.child(
                md_passive(why, actions)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(theme::font_micro()))
                    .line_height(theme::line_height_for(theme::font_micro()))
                    .text_color(theme::text_muted),
            );
        }
        if !cost.is_empty() && stack_cost {
            left = left.child(
                md_passive(cost, actions)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(theme::font_hint()))
                    .line_height(theme::line_height_for(theme::font_hint()))
                    .text_color(theme::text_muted),
            );
        }

        let can_pick = card.done && !settled && actions.on_send.is_some();
        let mut item = button()
            .w_full()
            .min_w(px(0.0))
            .min_h(px(42.0))
            .px(px(12.0))
            .py(px(9.0))
            .rounded(px(theme::RADIUS_CARD))
            .border_1()
            .border_color(if is_chosen {
                ok
            } else if is_best {
                info.opacity(0.45)
            } else {
                theme::hairline()
            })
            .bg(if is_chosen {
                ok.opacity(0.08)
            } else {
                theme::fill()
            })
            .flex_row()
            .items_start()
            .justify_between()
            .gap(px(8.0))
            .child(left);
        if !cost.is_empty() && !stack_cost {
            item = item.child(
                md_passive(cost, actions)
                    .min_w(px(0.0))
                    .flex_shrink_1()
                    .max_w(relative(0.38))
                    .whitespace_normal()
                    .text_right()
                    .text_size(px(theme::font_hint()))
                    .line_height(theme::line_height_for(theme::font_hint()))
                    .text_color(theme::text_muted),
            );
        }
        if can_pick {
            let opt_send = option.clone();
            let key_send = card_key.to_string();
            let actions_send = actions.clone();
            item = item
                .active(|s| s.bg(theme::fill_strong()))
                .on_press(move || {
                    store.update(&key_send, |mem| {
                        mem.sent_answer = Some(opt_send.clone());
                        mem.expanded_after_settled = false;
                    });
                    actions_send.send(&opt_send);
                });
        }
        col = col.child(item);
    }

    col.into_element()
}

fn render_ask_card(
    card: &ReplyCard,
    card_key: &str,
    memory: &MobileReplyCardMemory,
    store: MobileReplyCardStore,
    actions: &MobileReplyCardActions,
) -> AnyElement {
    if card.rows.is_empty() {
        return render_wait_rows(2);
    }
    let settled = memory.sent_answer.is_some();
    let info = theme::accent_blue();
    let mut col = view().w_full().min_w(px(0.0)).gap(px(11.0));

    let mut effective_answers: Vec<(String, String)> = Vec::with_capacity(card.rows.len());
    for (idx, row) in card.rows.iter().enumerate() {
        let question = row.first().cloned().unwrap_or_default();
        let options = split_option_list(row.get(1).map(String::as_str).unwrap_or(""));
        let suggested = row.get(2).map(|s| s.trim()).unwrap_or("");
        let selected = memory
            .ask_selections
            .get(&idx)
            .cloned()
            .or_else(|| (!suggested.is_empty()).then(|| suggested.to_string()))
            .or_else(|| options.first().cloned())
            .unwrap_or_default();
        effective_answers.push((question.clone(), selected.clone()));

        let mut pills = view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(7.0));
        for opt in options {
            let is_sel = opt == selected;
            let opt_pick = opt.clone();
            let key_pick = card_key.to_string();
            let mut pill = button()
                .min_h(px(34.0))
                .px(px(11.0))
                .py(px(6.0))
                .rounded(px(theme::RADIUS_CONTROL))
                .border_1()
                .border_color(if is_sel { info } else { theme::hairline() })
                .bg(if is_sel {
                    info.opacity(0.14)
                } else {
                    theme::fill()
                })
                .items_center()
                .justify_center()
                .child(
                    md_passive(&opt, actions)
                        .text_size(px(theme::font_micro()))
                        .font_weight(if is_sel {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if is_sel {
                            info
                        } else {
                            theme::text_secondary()
                        }),
                );
            if card.done && !settled {
                pill = pill
                    .active(|s| s.bg(theme::fill_strong()))
                    .on_press(move || {
                        crate::motion::tick();
                        store.update(&key_pick, |mem| {
                            mem.ask_selections.insert(idx, opt_pick.clone());
                        });
                    });
            }
            pills = pills.child(pill);
        }

        col = col.child(
            view()
                .w_full()
                .min_w(px(0.0))
                .gap(px(6.0))
                .child(
                    md(&question, actions)
                        .w_full()
                        .min_w(px(0.0))
                        .whitespace_normal()
                        .text_size(px(theme::font_caption()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground),
                )
                .child(pills),
        );
    }

    if card.done && !settled && actions.on_send.is_some() {
        let summary_text = effective_answers
            .iter()
            .map(|(q, a)| format!("{q}: {a}"))
            .collect::<Vec<_>>()
            .join("\n");
        let short_summary = effective_answers
            .iter()
            .map(|(_, a)| a.as_str())
            .collect::<Vec<_>>()
            .join(" · ");
        let key_send = card_key.to_string();
        let actions_send = actions.clone();
        col = col.child(
            view().w_full().flex_row().justify_end().child(
                button()
                    .on_press(move || {
                        if !summary_text.trim().is_empty() {
                            store.update(&key_send, |mem| {
                                mem.sent_answer = Some(short_summary.clone());
                                mem.expanded_after_settled = false;
                            });
                            actions_send.send(&summary_text);
                        }
                    })
                    .min_h(px(38.0))
                    .px(px(16.0))
                    .py(px(8.0))
                    .rounded(px(theme::RADIUS_CONTROL))
                    .bg(theme::action_primary)
                    .active(|s| s.opacity(0.8))
                    .items_center()
                    .justify_center()
                    .child(
                        text(copy::text("Submit", "提交回答", "提交回答"))
                            .text_size(px(theme::font_caption()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::action_primary_label),
                    ),
            ),
        );
    }

    col.into_element()
}

fn render_form_card(
    card: &ReplyCard,
    card_key: &str,
    memory: &MobileReplyCardMemory,
    store: MobileReplyCardStore,
    actions: &MobileReplyCardActions,
) -> AnyElement {
    if card.rows.is_empty() {
        return render_wait_rows(2);
    }
    let settled = memory.sent_answer.is_some();
    let mut col = view().w_full().min_w(px(0.0)).gap(px(9.0));

    let mut effective_fields: Vec<(String, String, String)> = Vec::with_capacity(card.rows.len());
    for (idx, row) in card.rows.iter().enumerate() {
        let name = row.first().cloned().unwrap_or_default();
        let default_val = row.get(1).cloned().unwrap_or_default();
        let unit = row.get(2).cloned().unwrap_or_default();
        let current = memory
            .form_values
            .get(&idx)
            .cloned()
            .unwrap_or_else(|| default_val.clone());
        effective_fields.push((name.clone(), current, unit.clone()));

        let key_val = card_key.to_string();
        let key_chg = card_key.to_string();
        let def_clone = default_val.clone();
        let field_input = input()
            .flex_1()
            .min_w(px(0.0))
            .value(move || {
                store
                    .get(&key_val)
                    .form_values
                    .get(&idx)
                    .cloned()
                    .unwrap_or_else(|| def_clone.clone())
            })
            .placeholder(default_val)
            .placeholder_color(theme::muted_foreground)
            .caret_color(theme::primary)
            .text_size(px(theme::font_caption()))
            .text_color(theme::foreground)
            .on_change(move |val: &str| {
                if !settled {
                    store.update(&key_chg, |mem| {
                        mem.form_values.insert(idx, val.to_string());
                    });
                }
            });

        let mut field_box = view()
            .w_full()
            .min_w(px(0.0))
            .min_h(px(40.0))
            .px(px(11.0))
            .py(px(6.0))
            .rounded(px(theme::RADIUS_CONTROL))
            .bg(theme::fill)
            .border_1()
            .border_color(theme::border_input)
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(field_input);
        if !unit.is_empty() {
            field_box = field_box.child(
                md_passive(&unit, actions)
                    .min_w(px(0.0))
                    .flex_shrink_1()
                    .max_w(relative(0.35))
                    .truncate()
                    .text_size(px(theme::font_hint()))
                    .text_color(theme::text_muted),
            );
        }

        col = col.child(
            view()
                .w_full()
                .min_w(px(0.0))
                .gap(px(4.0))
                .child(
                    md(&name, actions)
                        .text_size(px(theme::font_micro()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text_secondary),
                )
                .child(field_box),
        );
    }

    if card.done && !settled && actions.on_send.is_some() {
        let submit_text = effective_fields
            .iter()
            .map(|(n, v, u)| {
                if u.is_empty() {
                    format!("{n}: {v}")
                } else {
                    format!("{n}: {v} {u}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let short_summary = effective_fields
            .iter()
            .map(|(n, v, _)| format!("{n}={v}"))
            .collect::<Vec<_>>()
            .join(", ");
        let key_send = card_key.to_string();
        let actions_send = actions.clone();
        col =
            col.child(
                view().w_full().flex_row().justify_end().child(
                    button()
                        .on_press(move || {
                            if !submit_text.trim().is_empty() {
                                store.update(&key_send, |mem| {
                                    mem.sent_answer = Some(short_summary.clone());
                                    mem.expanded_after_settled = false;
                                });
                                actions_send.send(&submit_text);
                            }
                        })
                        .min_h(px(38.0))
                        .px(px(16.0))
                        .py(px(8.0))
                        .rounded(px(theme::RADIUS_CONTROL))
                        .bg(theme::action_primary)
                        .active(|s| s.opacity(0.8))
                        .items_center()
                        .justify_center()
                        .child(
                            text(card.action_label().map(str::to_string).unwrap_or_else(|| {
                                copy::text("Submit", "提交", "提交").to_string()
                            }))
                            .text_size(px(theme::font_caption()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::action_primary_label),
                        ),
                ),
            );
    }

    col.into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_base::text_view::{MarkdownOptions, Parser};
    use nsh_engine::{EngineConfig, Root};
    use nsh_testing::Headless;

    #[test]
    fn extract_reply_card_fence_meta_supports_space_and_colon_syntax() {
        assert_eq!(
            extract_reply_card_fence_meta(Some("vibex-card"), Some("status")),
            Some(Some("status"))
        );
        assert_eq!(
            extract_reply_card_fence_meta(Some("VIBEX-CARD"), Some("matrix")),
            Some(Some("matrix"))
        );
        assert_eq!(
            extract_reply_card_fence_meta(Some("vibex-card"), None),
            Some(None)
        );
        assert_eq!(
            extract_reply_card_fence_meta(Some("vibex-card:kpi"), None),
            Some(Some("kpi"))
        );
        assert_eq!(extract_reply_card_fence_meta(Some("rust"), None), None);
        assert_eq!(extract_reply_card_fence_meta(None, Some("status")), None);
    }

    #[test]
    fn transform_document_reply_cards_rewrites_vibex_card_code_fences_only() {
        let md = "Intro\n\n```vibex-card status\ntitle: Release\n| Item | Status | Detail |\n| --- | --- | --- |\n| Build | done | OK |\n```\n\n```rust\nfn main() {}\n```";
        let doc = Parser::new()
            .options(MarkdownOptions::default())
            .markdown(md);
        let transformed = transform_document_reply_cards(doc, false);
        assert!(transformed.blocks.iter().any(|b| matches!(
            b,
            Block::Custom(node) if node.name == REPLY_CARD_CUSTOM_NODE
                && node.attributes.get("meta").map(String::as_str) == Some("status")
        )));
        assert!(transformed.blocks.iter().any(|b| matches!(
            b,
            Block::CodeBlock(code) if code.language.as_deref() == Some("rust")
        )));
    }

    #[component]
    fn MobileReplyCardStatusRoot() -> impl IntoElement {
        markdown::install_text_view_parts();
        let md = "已启动任务：\n\n```vibex-card status\ntitle: PR #145 进度\n| Item | Status | Detail |\n| --- | --- | --- |\n| 核对分支 | done | 无冲突 |\n| 合并代码 | doing | 正在执行 |\n```";
        view().size_full().child(markdown::static_block(
            md.to_string(),
            theme::font_body(),
            theme::foreground,
        ))
    }

    #[test]
    fn mobile_markdown_mounts_fenced_vibex_card_status() {
        let prev = copy::preference();
        copy::set_preference(copy::LanguagePreference::SimplifiedChinese);

        let mut config = EngineConfig::new(Root::of::<MobileReplyCardStatusRoot>());
        config.viewport = nsh_core::geometry::Size::new(px(390.0), px(720.0));
        let mut app = Headless::start(config).unwrap();

        app.wait_for("PR #145 进度").unwrap();
        app.wait_for("1 / 2").unwrap();
        app.wait_for("核对分支").unwrap();
        app.wait_for("合并代码").unwrap();

        copy::set_preference(prev);
    }

    #[component]
    fn MobileInlineCodeTintCheckRoot() -> impl IntoElement {
        markdown::install_text_view_parts();
        let (fg, bg) = theme::inline_code_tint_adaptive();
        assert!(fg.light.a >= 0.99 && fg.dark.a >= 0.99);
        assert!(bg.light.a > 0.05 && bg.dark.a > 0.05);
        assert!(fg.light.l < 0.50, "light inline code fg should be dark");
        assert!(fg.dark.l > 0.55, "dark inline code fg should be light");
        assert!(
            (10.0 / 360.0..=35.0 / 360.0).contains(&fg.dark.h),
            "Vibex Dark inline code should use warm orange hue, got {:?}",
            fg.dark
        );
        view().size_full().child(markdown::static_block(
            "Use `cargo clippy` before commit.".to_string(),
            theme::font_body(),
            theme::foreground,
        ))
    }

    #[test]
    fn mobile_inline_code_tint_meets_wcag_aa_in_light_and_dark() {
        let mut config = EngineConfig::new(Root::of::<MobileInlineCodeTintCheckRoot>());
        config.viewport = nsh_core::geometry::Size::new(px(390.0), px(400.0));
        let mut app = Headless::start(config).unwrap();
        app.wait_for("Use cargo clippy before commit.").unwrap();
    }

    #[component]
    fn MobileReplyCardInlineMarkdownRoot() -> impl IntoElement {
        markdown::install_text_view_parts();
        let md = concat!(
            "```vibex-card summary\n",
            "title: `0.12.0` **升级评估**\n",
            "| Field | Value |\n",
            "| --- | --- |\n",
            "| 风险 | **无 P0 崩溃**，详见 [session/mod.rs](file:///work/session/mod.rs#L5555) 与 `top_glass`（卡顿 ~0.5s 而非 ~~旧方案~~） |\n",
            "```",
        );
        view().size_full().child(markdown::static_block(
            md.to_string(),
            theme::font_body(),
            theme::foreground,
        ))
    }

    #[test]
    fn mobile_reply_card_renders_inline_markdown_without_raw_delimiters() {
        let mut config = EngineConfig::new(Root::of::<MobileReplyCardInlineMarkdownRoot>());
        config.viewport = nsh_core::geometry::Size::new(px(390.0), px(720.0));
        let mut app = Headless::start(config).unwrap();

        app.wait_for("0.12.0 升级评估").unwrap();
        app.wait_for("无 P0 崩溃，详见 session/mod.rs 与 top_glass（卡顿 ~0.5s 而非 旧方案）")
            .unwrap();
    }
}
