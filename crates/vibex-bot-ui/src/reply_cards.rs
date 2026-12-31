//! Native Shell (`nsh`) renderer for inline fenced ```` ```vibex-card <kind> ````
//! reply cards inside Bot Space Markdown messages (Direct chats, Multi-Bot
//! Group Rooms, and Peer Bot chats).
//!
//! Shares the authoritative `vibex_ui::reply_cards` parser and semantics with
//! Desktop project sessions so Bot replies render structured Vibex cards
//! (`matrix`, `kpi`, `chart`, `quota`, `status`, `summary`, `refs`,
//! `changeset`, `milestones`, `snippet`, `checklist`, `compose`, `pick`,
//! `survey`, `params`, `widget`, and `table`) seamlessly inside Bot bubbles.

use std::collections::{BTreeMap, BTreeSet, HashMap, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use nsh_base::{button, input, text_view::CustomNode};
use nsh_core::prelude::*;
use vibex_core::IntelligentUiMode;
use vibex_ui::reply_cards::{
    ReplyCard, ReplyCardKind, ReplyCardState, ReplyCardSummaryLayout, classify_state_token,
    extract_unit, is_no_token, is_yes_token, lower_is_better_unit, parse_file_diff_counts,
    parse_inline_markdown, parse_numeric_value, parse_reply_card, should_stack_trailing_cell,
    split_option_list,
};

use crate::{
    bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceViewTarget},
    icons,
    theme::{SpaceTheme, with_alpha},
};

pub const REPLY_CARD_CUSTOM_NODE: &str = "vibex-reply-card";
const MAX_STORED_CARDS: usize = 256;
const MAX_INLINE_TRAILING_COLS: usize = 28;

/// Per-card interaction memory retained across re-renders inside `BotMainRoot`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BotReplyCardMemory {
    pub show_table: bool,
    pub sent_answer: Option<String>,
    pub expanded_after_settled: bool,
    pub ticked_todos: BTreeSet<usize>,
    pub ask_selections: BTreeMap<usize, String>,
    pub form_values: BTreeMap<usize, String>,
}

/// Reactive store provided via NSH context in `BotMainRoot` so inline
/// `vibex-card` blocks inside any Bot bubble keep their interactive state
/// across streaming updates and message re-renders.
#[derive(Clone, Copy)]
pub struct BotReplyCardStore {
    by_key: Signal<HashMap<String, BotReplyCardMemory>>,
}

impl BotReplyCardStore {
    pub fn new() -> Self {
        Self {
            by_key: signal(HashMap::new()),
        }
    }

    pub fn get(self, key: &str) -> BotReplyCardMemory {
        self.by_key
            .with(|map| map.get(key).cloned().unwrap_or_default())
    }

    pub fn update<F>(self, key: &str, mutate: F)
    where
        F: FnOnce(&mut BotReplyCardMemory),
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

impl Default for BotReplyCardStore {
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
/// [`CustomNode`] carrying its parsed summary text for selection/copying and
/// raw source attributes for rich card rendering.
pub fn custom_node_for_reply_card(meta: Option<&str>, source: &str, streaming: bool) -> CustomNode {
    let done = !streaming;
    let card = parse_reply_card(meta, source, done);
    let summary = card.plain_summary();
    let mut hasher = DefaultHasher::new();
    card.raw_kind.hash(&mut hasher);
    source.hash(&mut hasher);
    let card_key = format!("bot-rc:{}:{:x}", card.kind.as_str(), hasher.finish());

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

/// Renders a [`REPLY_CARD_CUSTOM_NODE`] block inside a Bot Markdown bubble.
pub fn render_bot_reply_card_node(
    node: &CustomNode,
    theme: SpaceTheme,
    mode: IntelligentUiMode,
    locale: BotSpaceLocale,
    bridge: &Arc<BotSpaceBridge>,
) -> AnyElement {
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
        .unwrap_or_else(|| format!("bot-rc:{}", card.kind.as_str()));
    let store = use_context::<BotReplyCardStore>().unwrap_or_default();
    let plain = matches!(mode, IntelligentUiMode::Off);
    let bridge = Arc::clone(bridge);

    let key_for_memo = card_key.clone();
    let mem_memo = computed(move || store.get(&key_for_memo));

    dynamic(move || {
        let memory = mem_memo.get();
        render_reply_card_frame(
            &card, &card_key, &memory, store, plain, theme, locale, &bridge,
        )
    })
    .into_element()
}

fn send_bot_reply_card_message(bridge: &Arc<BotSpaceBridge>, text: String) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    let snap = bridge.latest_snapshot();
    match &snap.target {
        BotSpaceViewTarget::Bot(bot_id) => {
            let bot_id = bot_id.clone();
            let session_id = snap.selected_session_by_bot.get(&bot_id).cloned();
            bridge.send(BotSpaceCommand::SendDirectMessage {
                bot_id,
                session_id,
                text: trimmed.to_string(),
                attachments: Vec::new(),
                desired_runtime: None,
            });
        }
        BotSpaceViewTarget::Room(room_id) => {
            bridge.send(BotSpaceCommand::SendRoomMessage {
                room_id: room_id.clone(),
                text: trimmed.to_string(),
                attachments: Vec::new(),
            });
        }
        BotSpaceViewTarget::PeerBot {
            instance_id,
            bot_id,
        } => {
            let remote_bot_name = snap
                .remote_peer_bots
                .get(instance_id)
                .and_then(|bots| bots.iter().find(|b| &b.bot_id == bot_id))
                .map(|b| b.name.clone())
                .unwrap_or_default();
            bridge.send(BotSpaceCommand::SendPeerDirectMessage {
                instance_id: instance_id.clone(),
                bot_id: bot_id.clone(),
                remote_bot_name,
                text: trimmed.to_string(),
            });
        }
        _ => {}
    }
}

fn card_surface_bg(theme: SpaceTheme) -> Hsla {
    if theme.dark {
        with_alpha(theme.surface_card, 0.92)
    } else {
        theme.surface_card
    }
}

fn state_color(state: ReplyCardState, theme: SpaceTheme) -> Hsla {
    match state {
        ReplyCardState::Passed => theme.success,
        ReplyCardState::Failed => theme.danger,
        ReplyCardState::Warning => theme.warning,
        ReplyCardState::Active => theme.info,
        ReplyCardState::Pending => theme.fg_muted,
    }
}

fn chart_palette(theme: SpaceTheme) -> [Hsla; 5] {
    [
        theme.chart_1,
        theme.chart_2,
        theme.chart_3,
        theme.chart_4,
        theme.chart_5,
    ]
}

fn render_state_badge_icon(state: ReplyCardState, theme: SpaceTheme) -> AnyElement {
    let color = state_color(state, theme);
    match state {
        ReplyCardState::Passed => view()
            .w(px(16.0))
            .h(px(16.0))
            .flex_shrink_0()
            .rounded_full()
            .bg(with_alpha(color, 0.14))
            .items_center()
            .justify_center()
            .child(svg(icons::check()).size(px(10.5)).text_color(color))
            .into_element(),
        ReplyCardState::Failed => view()
            .w(px(16.0))
            .h(px(16.0))
            .flex_shrink_0()
            .rounded_full()
            .bg(with_alpha(color, 0.14))
            .items_center()
            .justify_center()
            .child(svg(icons::x_mark()).size(px(10.5)).text_color(color))
            .into_element(),
        ReplyCardState::Warning => view()
            .w(px(16.0))
            .h(px(16.0))
            .flex_shrink_0()
            .rounded_full()
            .bg(with_alpha(color, 0.14))
            .items_center()
            .justify_center()
            .child(
                svg(icons::alert_triangle())
                    .size(px(10.5))
                    .text_color(color),
            )
            .into_element(),
        ReplyCardState::Active => view()
            .w(px(16.0))
            .h(px(16.0))
            .flex_shrink_0()
            .rounded_full()
            .bg(with_alpha(color, 0.16))
            .items_center()
            .justify_center()
            .child(view().w(px(7.0)).h(px(7.0)).rounded_full().bg(color))
            .into_element(),
        ReplyCardState::Pending => view()
            .w(px(16.0))
            .h(px(16.0))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .child(
                view()
                    .w(px(9.0))
                    .h(px(9.0))
                    .rounded_full()
                    .border(px(1.5))
                    .border_color(with_alpha(color, 0.65)),
            )
            .into_element(),
    }
}

fn card_display_title(card: &ReplyCard, locale: BotSpaceLocale) -> Option<String> {
    if let Some(title) = card.title() {
        return Some(title.to_string());
    }
    if !card.done {
        return None;
    }
    match card.kind {
        ReplyCardKind::Changeset if !card.rows.is_empty() => Some(format!(
            "{}{}{}",
            locale.tr("", "共变更 ", "共變更 "),
            card.rows.len(),
            locale.tr(" changed files", " 个文件", " 個檔案"),
        )),
        ReplyCardKind::Checklist if !card.rows.is_empty() => Some(format!(
            "{}{}{}",
            locale.tr("", "待办清单（", "待辦清單（"),
            card.rows.len(),
            locale.tr(" next steps", " 项）", " 項）"),
        )),
        _ => None,
    }
}

fn card_header_aside(card: &ReplyCard, memory: &BotReplyCardMemory, plain: bool) -> Option<String> {
    if card.kind == ReplyCardKind::Snippet {
        return card.path().map(str::to_string);
    }
    if plain || !card.done {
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

fn render_wait_rows(count: usize, theme: SpaceTheme) -> AnyElement {
    let widths = [0.76_f32, 0.90, 0.62, 0.84];
    let mut col = view().w_full().min_w(px(200.0)).gap(px(8.0)).py(px(4.0));
    for idx in 0..count {
        let w = widths[idx % widths.len()];
        col = col.child(
            view()
                .h(px(10.0))
                .w(relative(w))
                .rounded(px(4.0))
                .bg(theme.surface_subtle),
        );
    }
    col.into_element()
}

#[derive(Clone)]
struct BotCardTextStyle {
    theme: SpaceTheme,
    code_font: SharedString,
    code_font_weight: u16,
    inline_code_tint: bool,
    bridge: Arc<BotSpaceBridge>,
}

impl BotCardTextStyle {
    fn from_bridge(theme: SpaceTheme, bridge: &Arc<BotSpaceBridge>) -> Self {
        let snap = bridge.latest_snapshot();
        let appearance = &snap.appearance;
        Self {
            theme,
            code_font: SharedString::from(appearance.code_font_family_or_default().to_string()),
            code_font_weight: appearance.clamped_code_font_weight(),
            inline_code_tint: appearance.inline_code_highlight_enabled,
            bridge: Arc::clone(bridge),
        }
    }

    fn md(&self, raw: &str) -> Text {
        self.render_inline(raw, true)
    }

    fn md_passive(&self, raw: &str) -> Text {
        self.render_inline(raw, false)
    }

    fn render_inline(&self, raw: &str, interactive_links: bool) -> Text {
        let parsed = parse_inline_markdown(raw);
        if parsed.is_plain() {
            return text(parsed.text);
        }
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
                    span = span.font_family(self.code_font.clone());
                    if !seg.flags.bold {
                        span = span.font_weight(FontWeight(self.code_font_weight));
                    }
                    span = span.rounded(px(4.0)).px(px(4.0)).py(px(0.5));
                    if self.inline_code_tint {
                        if !seg.flags.link {
                            span = span.text_color(self.theme.inline_code_fg);
                        }
                        span = span.bg(self.theme.inline_code_bg);
                    } else {
                        span = span.bg(self.theme.surface_subtle);
                    }
                }
                if seg.flags.link {
                    let link_color = self.theme.info;
                    span = span
                        .text_color(link_color)
                        .underline()
                        .text_decoration_color(with_alpha(link_color, 0.65))
                        .text_decoration_thickness(px(1.0));
                    if interactive_links && let Some(url) = seg.link_url {
                        let url_owned = url.to_string();
                        let b_open = Arc::clone(&self.bridge);
                        span = span
                            .role(AccessibilityRole::Link)
                            .cursor_pointer()
                            .on_press(move || {
                                b_open.send(BotSpaceCommand::OpenExternalUrl(url_owned.clone()));
                            });
                    }
                }
                span.into_element()
            })
            .collect();
        text("").children(spans)
    }
}

#[allow(clippy::too_many_arguments)]
fn render_reply_card_frame(
    card: &ReplyCard,
    card_key: &str,
    memory: &BotReplyCardMemory,
    store: BotReplyCardStore,
    plain: bool,
    theme: SpaceTheme,
    locale: BotSpaceLocale,
    bridge: &Arc<BotSpaceBridge>,
) -> AnyElement {
    let style = BotCardTextStyle::from_bridge(theme, bridge);

    // Pure fallback text when card had no rows or raw body.
    if !card.fallback_text.is_empty() && card.rows.is_empty() && card.raw_body.is_none() {
        let mut box_v = view()
            .w_full()
            .min_w(px(0.0))
            .my(px(4.0))
            .rounded(px(12.0))
            .border(px(1.0))
            .border_color(theme.border)
            .bg(card_surface_bg(theme))
            .px(px(14.0))
            .py(px(10.0))
            .gap(px(4.0));
        if let Some(title) = card.title() {
            box_v = box_v.child(
                style
                    .md(title)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
            );
        }
        for line in &card.fallback_text {
            box_v = box_v.child(
                style
                    .md(line)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(12.5))
                    .text_color(theme.fg_secondary),
            );
        }
        return box_v.into_element();
    }

    // Settled interactive cards collapse into a compact confirmation bar.
    if !plain
        && card.done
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
                svg(icons::check())
                    .size(px(13.0))
                    .flex_shrink_0()
                    .text_color(theme.success),
            );
        if let Some(title) = card.title() {
            left = left.child(
                style
                    .md_passive(title)
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted)
                    .truncate(),
            );
        }
        left = left.child(
            style
                .md_passive(answer)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg)
                .truncate(),
        );
        return view()
            .w_full()
            .min_w(px(0.0))
            .my(px(4.0))
            .rounded(px(10.0))
            .border(px(1.0))
            .border_color(theme.border_subtle)
            .bg(card_surface_bg(theme))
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
                    .px(px(7.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .flex_row()
                    .items_center()
                    .gap(px(3.0))
                    .child(
                        text(locale.tr("Expand", "展开", "展開"))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        svg(icons::chevron_down())
                            .size(px(11.0))
                            .text_color(theme.fg_muted),
                    ),
            )
            .into_element();
    }

    let framed = plain || card.kind != ReplyCardKind::Kpi;
    let title = card_display_title(card, locale);
    let aside = card_header_aside(card, memory, plain);
    let show_tools = card.done && (plain || !card.kind.is_interactive_reply());
    let can_toggle_table = !plain && card.kind.supports_table_toggle() && card.headers.is_some();
    let show_fold = !plain && memory.sent_answer.is_some() && memory.expanded_after_settled;

    let mut container = view().w_full().min_w(px(0.0)).my(px(5.0)).gap(px(8.0));
    if framed {
        container = container
            .rounded(px(12.0))
            .border(px(1.0))
            .border_color(theme.border)
            .bg(card_surface_bg(theme))
            .px(px(14.0))
            .py(px(11.0));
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
                    .max_w(px(200.0))
                    .truncate()
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
            );
        }
        if show_fold {
            let fold_key = card_key.to_string();
            right = right.child(
                button()
                    .on_press(move || {
                        store.update(&fold_key, |mem| mem.expanded_after_settled = false);
                    })
                    .px(px(6.0))
                    .py(px(2.5))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .flex_row()
                    .items_center()
                    .gap(px(3.0))
                    .child(
                        text(locale.tr("Collapse", "收起", "收起"))
                            .text_size(px(11.0))
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        svg(icons::chevron_up())
                            .size(px(10.5))
                            .text_color(theme.fg_muted),
                    ),
            );
        }
        if show_tools {
            if can_toggle_table {
                let toggle_key = card_key.to_string();
                let toggle_label = if memory.show_table {
                    locale.tr("Visual", "图表", "圖表")
                } else {
                    locale.tr("Table", "表格", "表格")
                };
                right = right.child(
                    button()
                        .on_press(move || {
                            store.update(&toggle_key, |mem| mem.show_table = !mem.show_table);
                        })
                        .px(px(6.0))
                        .py(px(2.5))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .child(
                            text(toggle_label)
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                        ),
                );
            }
            let copy_md = card.to_markdown();
            let b_copy = Arc::clone(bridge);
            right = right.child(
                button()
                    .on_press(move || {
                        b_copy.send(BotSpaceCommand::CopyText(copy_md.clone()));
                    })
                    .w(px(22.0))
                    .h(px(22.0))
                    .rounded(px(6.0))
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(svg(icons::copy()).size(px(12.0)).text_color(theme.fg_muted)),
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
                style
                    .md(&title_text)
                    .flex_1()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(13.0))
                    .line_height(px(18.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
            );
        } else {
            header = header.child(view().flex_1());
        }
        header = header.child(right);
        container = container.child(header);
    }

    let body = if plain || (can_toggle_table && memory.show_table) {
        render_plain_fallback(card, &style, locale)
    } else {
        match card.kind {
            ReplyCardKind::Matrix => render_compare_card(card, &style, locale),
            ReplyCardKind::Kpi => render_stats_card(card, &style),
            ReplyCardKind::Chart => render_chart_card(card, &style),
            ReplyCardKind::Quota => render_usage_card(card, &style),
            ReplyCardKind::Status => render_state_list_card(card, &style),
            ReplyCardKind::Summary => match card.summary_layout() {
                ReplyCardSummaryLayout::Facts => render_facts_card(card, &style),
                ReplyCardSummaryLayout::Points => render_points_card(card, &style),
                ReplyCardSummaryLayout::Table => render_data_table(card, &style, locale),
            },
            ReplyCardKind::Refs => render_links_card(card, &style),
            ReplyCardKind::Changeset => render_files_card(card, &style),
            ReplyCardKind::Milestones => render_timeline_card(card, &style),
            ReplyCardKind::Snippet => render_code_card(card, &style, locale),
            ReplyCardKind::Checklist => render_todo_card(card, card_key, memory, store, &style),
            ReplyCardKind::Compose => {
                render_draft_card(card, card_key, memory, store, &style, locale)
            }
            ReplyCardKind::Pick => {
                render_choice_card(card, card_key, memory, store, &style, locale)
            }
            ReplyCardKind::Survey => render_ask_card(card, card_key, memory, store, &style, locale),
            ReplyCardKind::Params => {
                render_form_card(card, card_key, memory, store, &style, locale)
            }
            ReplyCardKind::Widget => render_app_card(card, &style, locale),
            ReplyCardKind::Table => render_data_table(card, &style, locale),
        }
    };
    container = container.child(body);

    if !card.kind.is_interactive_reply()
        && let Some(caption) = card.caption()
    {
        container = container.child(
            style
                .md(caption)
                .w_full()
                .min_w(px(0.0))
                .whitespace_normal()
                .text_size(px(11.5))
                .line_height(px(16.5))
                .text_color(theme.fg_muted),
        );
    }

    container.into_element()
}

fn render_plain_fallback(
    card: &ReplyCard,
    style: &BotCardTextStyle,
    locale: BotSpaceLocale,
) -> AnyElement {
    if matches!(card.kind, ReplyCardKind::Snippet | ReplyCardKind::Widget) {
        return render_code_card(card, style, locale);
    }
    if card.kind == ReplyCardKind::Compose {
        let empty = BotReplyCardMemory::default();
        return render_draft_card(
            card,
            "plain",
            &empty,
            BotReplyCardStore::new(),
            style,
            locale,
        );
    }
    render_data_table(card, style, locale)
}

fn render_state_list_card(card: &ReplyCard, style: &BotCardTextStyle) -> AnyElement {
    let theme = style.theme;
    if card.rows.is_empty() {
        return render_wait_rows(3, theme);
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
        let color = state_color(state, theme);

        let mut text_col = view().flex_1().min_w(px(0.0)).gap(px(2.0)).child(
            style
                .md(name)
                .w_full()
                .min_w(px(0.0))
                .whitespace_normal()
                .text_size(px(12.5))
                .line_height(px(17.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg),
        );
        if !state_raw.is_empty() && stack_badge {
            text_col = text_col.child(
                view()
                    .self_start()
                    .max_w(relative(1.0))
                    .min_w(px(0.0))
                    .rounded(px(5.0))
                    .px(px(6.5))
                    .py(px(1.5))
                    .bg(with_alpha(color, 0.12))
                    .child(
                        style
                            .md(state_raw)
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color),
                    ),
            );
        }
        if !detail.is_empty() {
            text_col = text_col.child(
                style
                    .md(detail)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(11.5))
                    .line_height(px(16.5))
                    .text_color(theme.fg_muted),
            );
        }

        let left = view()
            .flex_1()
            .min_w(px(0.0))
            .flex_row()
            .items_start()
            .gap(px(8.0))
            .child(
                view()
                    .pt(px(1.5))
                    .child(render_state_badge_icon(state, theme)),
            )
            .child(text_col);

        let mut row_view = view()
            .w_full()
            .min_w(px(0.0))
            .py(px(7.0))
            .flex_row()
            .items_start()
            .justify_between()
            .gap(px(10.0))
            .child(left);
        if !is_last {
            row_view = row_view.border_b_1().border_color(theme.border_subtle);
        }
        if !state_raw.is_empty() && !stack_badge {
            row_view = row_view.child(
                view()
                    .min_w(px(0.0))
                    .flex_shrink_1()
                    .max_w(relative(0.38))
                    .rounded(px(5.0))
                    .px(px(6.5))
                    .py(px(1.5))
                    .bg(with_alpha(color, 0.12))
                    .child(
                        style
                            .md(state_raw)
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color),
                    ),
            );
        }
        list = list.child(row_view);
    }
    list.into_element()
}

fn render_stats_card(card: &ReplyCard, style: &BotCardTextStyle) -> AnyElement {
    let theme = style.theme;
    if card.rows.is_empty() {
        return render_wait_rows(2, theme);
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
        let delta_color = classify_delta_color(change, theme);

        let mut tile = view()
            .flex_grow(1.0)
            .flex_shrink(1.0)
            .min_w(px(132.0))
            .rounded(px(10.0))
            .border(px(1.0))
            .border_color(theme.border)
            .bg(card_surface_bg(theme))
            .px(px(12.0))
            .py(px(10.0))
            .gap(px(4.0))
            .child(
                style
                    .md(name)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
            )
            .child(
                style
                    .md(value)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(16.0))
                    .line_height(px(21.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.fg),
            );
        if !change.is_empty() {
            tile = tile.child(
                style
                    .md(change)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(delta_color),
            );
        }
        grid = grid.child(tile);
    }
    grid.into_element()
}

fn classify_delta_color(change: &str, theme: SpaceTheme) -> Hsla {
    let t = change.trim();
    if t.starts_with('+') || t.starts_with('↑') {
        theme.success
    } else if t.starts_with('-') || t.starts_with('\u{2212}') || t.starts_with('↓') {
        theme.danger
    } else {
        theme.fg_muted
    }
}

fn render_compare_card(
    card: &ReplyCard,
    style: &BotCardTextStyle,
    locale: BotSpaceLocale,
) -> AnyElement {
    render_data_table(card, style, locale)
}

fn render_data_table(
    card: &ReplyCard,
    style: &BotCardTextStyle,
    locale: BotSpaceLocale,
) -> AnyElement {
    let theme = style.theme;
    let headers = card.headers.as_deref().unwrap_or(&[]);
    let col_count = headers
        .len()
        .max(card.rows.iter().map(Vec::len).max().unwrap_or(0));
    if col_count == 0 {
        return render_wait_rows(3, theme);
    }
    let best_name = card.recommended().map(|b| b.trim().to_ascii_lowercase());
    let best_col = best_name.as_deref().and_then(|target| {
        headers.iter().position(|h| {
            let clean = h.trim().to_ascii_lowercase();
            clean == target || clean.contains(target)
        })
    });

    let mut tbl = view()
        .w_full()
        .min_w(px(if col_count > 3 {
            (col_count as f32) * 140.0
        } else {
            0.0
        }))
        .rounded(px(10.0))
        .border(px(1.0))
        .border_color(theme.border_subtle)
        .overflow_hidden();

    if !headers.is_empty() {
        let mut head = view()
            .w_full()
            .min_w(px(0.0))
            .flex_row()
            .items_stretch()
            .bg(theme.surface_subtle)
            .border_b_1()
            .border_color(theme.border_subtle);
        for (c_idx, label) in headers.iter().enumerate() {
            let is_best = best_col == Some(c_idx);
            let mut cell = view()
                .flex_1()
                .min_w(px(0.0))
                .px(px(10.0))
                .py(px(7.0))
                .gap(px(3.0));
            if is_best {
                cell = cell.bg(with_alpha(theme.info, 0.10));
            }
            let mut title_row = view()
                .w_full()
                .min_w(px(0.0))
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0))
                .child(
                    style
                        .md(label)
                        .whitespace_normal()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if is_best {
                            theme.info
                        } else {
                            theme.fg_secondary
                        }),
                );
            if is_best {
                title_row = title_row.child(
                    view()
                        .rounded(px(4.0))
                        .px(px(4.5))
                        .py(px(1.0))
                        .bg(with_alpha(theme.info, 0.16))
                        .child(
                            text(locale.tr("Best", "推荐", "推薦"))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.info),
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
            row_v = row_v.bg(with_alpha(theme.surface_subtle, 0.45));
        }
        if !is_last {
            row_v = row_v.border_b_1().border_color(theme.border_subtle);
        }
        for c_idx in 0..col_count {
            let val = row.get(c_idx).map(String::as_str).unwrap_or("");
            let is_best = best_col == Some(c_idx);
            let mut cell = view().flex_1().min_w(px(0.0)).px(px(10.0)).py(px(7.0));
            if is_best {
                cell = cell.bg(with_alpha(theme.info, 0.05));
            }
            let content: AnyElement = if is_yes_token(val) {
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(svg(icons::check()).size(px(12.0)).text_color(theme.success))
                    .child(
                        text(val.to_string())
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.success),
                    )
                    .into_element()
            } else if is_no_token(val) && val.trim() != "-" && val.trim() != "—" {
                text(val.to_string())
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted)
                    .into_element()
            } else {
                style
                    .md(val)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(12.0))
                    .line_height(px(17.0))
                    .font_weight(if c_idx == 0 {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if c_idx == 0 {
                        theme.fg
                    } else {
                        theme.fg_secondary
                    })
                    .into_element()
            };
            row_v = row_v.child(cell.child(content));
        }
        tbl = tbl.child(row_v);
    }

    if col_count > 3 {
        scroll()
            .horizontal()
            .w_full()
            .min_w(px(0.0))
            .child(tbl)
            .into_element()
    } else {
        tbl.into_element()
    }
}

fn render_chart_card(card: &ReplyCard, style: &BotCardTextStyle) -> AnyElement {
    let theme = style.theme;
    if card.rows.is_empty() {
        return render_wait_rows(4, theme);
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
    let palette = chart_palette(theme);

    if kind == "donut" || kind == "pie" {
        return render_share_chart(card, &unit, palette, style);
    }
    if kind == "column" {
        return render_column_chart(card, &unit, palette, style);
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

    let mut root = view().w_full().min_w(px(0.0)).gap(px(8.0));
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
                    .gap(px(4.0))
                    .child(view().w(px(8.0)).h(px(8.0)).rounded(px(2.0)).bg(color))
                    .child(
                        style
                            .md(&label)
                            .text_size(px(11.0))
                            .text_color(theme.fg_muted),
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
                .min_w(px(180.0))
                .h(px(8.0))
                .rounded_full()
                .bg(theme.pill_track)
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
                                style
                                    .md(&label)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .whitespace_normal()
                                    .text_size(px(12.0))
                                    .text_color(theme.fg_secondary),
                            )
                            .child(
                                text(format_number_with_unit(sum, &unit))
                                    .flex_shrink_0()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg),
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
                    theme.chart_2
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
                                    style
                                        .md(&row_label)
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .whitespace_normal()
                                        .text_size(px(12.0))
                                        .text_color(if s_idx == 0 {
                                            theme.fg_secondary
                                        } else {
                                            theme.fg_muted
                                        }),
                                )
                                .child(
                                    text(value_display)
                                        .flex_shrink_0()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg),
                                ),
                        )
                        .child(
                            view()
                                .w_full()
                                .min_w(px(180.0))
                                .h(px(7.0))
                                .rounded_full()
                                .bg(theme.pill_track)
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
    style: &BotCardTextStyle,
) -> AnyElement {
    let theme = style.theme;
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
                .min_w(px(36.0))
                .items_center()
                .gap(px(4.0))
                .child(
                    text(val_text)
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary)
                        .truncate(),
                )
                .child(
                    view()
                        .w(px(24.0))
                        .h(px(h_px))
                        .rounded(px(5.0))
                        .bg(palette[idx % palette.len()]),
                )
                .child(
                    style
                        .md_passive(label)
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        );
    }
    cols.into_element()
}

fn render_share_chart(
    card: &ReplyCard,
    unit: &str,
    palette: [Hsla; 5],
    style: &BotCardTextStyle,
) -> AnyElement {
    let theme = style.theme;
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
        .min_w(px(180.0))
        .h(px(10.0))
        .rounded_full()
        .bg(theme.pill_track)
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
                    style
                        .md(label)
                        .text_size(px(11.5))
                        .text_color(theme.fg_secondary),
                )
                .child(
                    text(suffix)
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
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

fn render_usage_card(card: &ReplyCard, style: &BotCardTextStyle) -> AnyElement {
    let theme = style.theme;
    if card.rows.is_empty() {
        return render_wait_rows(3, theme);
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
            theme.danger
        } else if ratio >= 0.75 {
            theme.warning
        } else {
            theme.info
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
                        style
                            .md(what)
                            .flex_1()
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                    )
                    .child(
                        text(format!("{used_raw} / {limit_raw} ({pct}%)"))
                            .min_w(px(0.0))
                            .flex_shrink_1()
                            .max_w(relative(0.48))
                            .truncate()
                            .text_right()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(fill_color),
                    ),
            )
            .child(
                view()
                    .w_full()
                    .min_w(px(180.0))
                    .h(px(6.5))
                    .rounded_full()
                    .bg(theme.pill_track)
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
                style
                    .md(note)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted),
            );
        }
        col = col.child(item);
    }
    col.into_element()
}

fn render_points_card(card: &ReplyCard, style: &BotCardTextStyle) -> AnyElement {
    let theme = style.theme;
    if card.rows.is_empty() {
        return render_wait_rows(3, theme);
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
            style
                .md(point)
                .w_full()
                .min_w(px(0.0))
                .whitespace_normal()
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
        );
        if !why.is_empty() {
            primary = primary.child(
                style
                    .md(why)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(11.5))
                    .line_height(px(16.5))
                    .text_color(theme.fg_muted),
            );
        }

        let mut row_v = if stack_figure {
            view()
                .w_full()
                .min_w(px(0.0))
                .py(px(7.0))
                .gap(px(4.0))
                .child(primary)
                .child(
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .mt(px(2.0))
                        .pl(px(9.0))
                        .border_l(px(2.0))
                        .border_l_color(with_alpha(theme.info, 0.55))
                        .child(
                            style
                                .md(figure)
                                .w_full()
                                .min_w(px(0.0))
                                .whitespace_normal()
                                .text_size(px(12.0))
                                .line_height(px(17.5))
                                .text_color(theme.fg),
                        ),
                )
        } else {
            let mut row = view()
                .w_full()
                .min_w(px(0.0))
                .py(px(7.0))
                .flex_row()
                .items_start()
                .justify_between()
                .gap(px(10.0))
                .child(primary);
            if !figure.is_empty() {
                row = row.child(
                    style
                        .md(figure)
                        .min_w(px(0.0))
                        .flex_shrink_1()
                        .max_w(relative(0.40))
                        .whitespace_normal()
                        .text_right()
                        .text_size(px(12.0))
                        .line_height(px(17.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.info),
                );
            }
            row
        };
        if idx + 1 < total {
            row_v = row_v.border_b_1().border_color(theme.border_subtle);
        }
        col = col.child(row_v);
    }
    col.into_element()
}

fn render_facts_card(card: &ReplyCard, style: &BotCardTextStyle) -> AnyElement {
    let theme = style.theme;
    if card.rows.is_empty() {
        return render_wait_rows(3, theme);
    }
    let mut col = view().w_full().min_w(px(0.0));
    let total = card.rows.len();
    for (idx, row) in card.rows.iter().enumerate() {
        let name = row.first().map(String::as_str).unwrap_or("");
        let value = row.get(1).map(String::as_str).unwrap_or("");
        let mut row_v = view()
            .w_full()
            .min_w(px(0.0))
            .py(px(6.0))
            .flex_row()
            .items_start()
            .justify_between()
            .gap(px(12.0))
            .child(
                style
                    .md(name)
                    .w(px(130.0))
                    .max_w(relative(0.40))
                    .min_w(px(0.0))
                    .flex_shrink_0()
                    .whitespace_normal()
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
            )
            .child(
                style
                    .md(value)
                    .flex_1()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
            );
        if idx + 1 < total {
            row_v = row_v.border_b_1().border_color(theme.border_subtle);
        }
        col = col.child(row_v);
    }
    col.into_element()
}

fn render_links_card(card: &ReplyCard, style: &BotCardTextStyle) -> AnyElement {
    let theme = style.theme;
    if card.rows.is_empty() {
        return render_wait_rows(2, theme);
    }
    let mut col = view().w_full().min_w(px(0.0)).gap(px(4.0));
    for row in &card.rows {
        let name = row.first().map(String::as_str).unwrap_or("");
        let url = row.get(1).cloned().unwrap_or_default();
        let state_raw = row.get(2).map(String::as_str).unwrap_or("");
        let note = row.get(3).map(String::as_str).unwrap_or("");
        let stack_state = should_stack_trailing_cell(state_raw, MAX_INLINE_TRAILING_COLS);
        let state_badge_color = state_color(classify_state_token(state_raw), theme);

        let title_el = if name.is_empty() {
            text(url.clone())
        } else {
            style.md_passive(name)
        };
        let mut mid = view().flex_1().min_w(px(0.0)).gap(px(1.5)).child(
            title_el
                .w_full()
                .min_w(px(0.0))
                .whitespace_normal()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.info),
        );
        if !state_raw.is_empty() && stack_state {
            mid = mid.child(
                view()
                    .self_start()
                    .max_w(relative(1.0))
                    .min_w(px(0.0))
                    .rounded(px(5.0))
                    .px(px(6.0))
                    .py(px(1.5))
                    .bg(with_alpha(state_badge_color, 0.12))
                    .child(
                        style
                            .md_passive(state_raw)
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(state_badge_color),
                    ),
            );
        }
        if !note.is_empty() {
            mid = mid.child(
                style
                    .md_passive(note)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
            );
        } else if !url.is_empty() {
            mid = mid.child(
                text(url.clone())
                    .w_full()
                    .min_w(px(0.0))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted)
                    .truncate(),
            );
        }

        let b_open = Arc::clone(&style.bridge);
        let target_url = url.clone();
        let mut row_btn = button()
            .on_press(move || {
                if !target_url.trim().is_empty() {
                    b_open.send(BotSpaceCommand::OpenExternalUrl(target_url.clone()));
                }
            })
            .w_full()
            .min_w(px(0.0))
            .px(px(8.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .cursor_pointer()
            .hover(move |s| s.bg(theme.surface_hover))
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
                            svg(icons::external_link())
                                .size(px(13.0))
                                .text_color(theme.info),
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
                    .px(px(6.0))
                    .py(px(1.5))
                    .bg(with_alpha(state_badge_color, 0.12))
                    .child(
                        style
                            .md_passive(state_raw)
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(state_badge_color),
                    ),
            );
        }
        col = col.child(row_btn);
    }
    col.into_element()
}

fn render_files_card(card: &ReplyCard, style: &BotCardTextStyle) -> AnyElement {
    let theme = style.theme;
    if card.rows.is_empty() {
        return render_wait_rows(3, theme);
    }
    let mut col = view().w_full().min_w(px(0.0)).gap(px(3.0));
    for row in &card.rows {
        let path = row.first().cloned().unwrap_or_default();
        let diff_raw = row.get(1).map(String::as_str).unwrap_or("");
        let note = row.get(2).map(String::as_str).unwrap_or("");
        let (added, removed) = parse_file_diff_counts(diff_raw);

        let mut mid = view().flex_1().min_w(px(0.0)).gap(px(1.5)).child(
            text(path.clone())
                .w_full()
                .min_w(px(0.0))
                .whitespace_normal()
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg),
        );
        if !note.is_empty() {
            mid = mid.child(
                style
                    .md_passive(note)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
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
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.success),
            );
        }
        if let Some(r) = removed {
            diff_badges = diff_badges.child(
                text(format!("\u{2212}{r}"))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.danger),
            );
        }

        let b_open = Arc::clone(&style.bridge);
        let open_path = path.clone();
        col = col.child(
            button()
                .on_press(move || {
                    if !open_path.trim().is_empty() {
                        b_open.send(BotSpaceCommand::ActivateInlineToken {
                            kind: "file".to_string(),
                            target: open_path.clone(),
                            raw: open_path.clone(),
                        });
                    }
                })
                .w_full()
                .min_w(px(0.0))
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .hover(move |s| s.bg(theme.surface_hover))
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
                                svg(icons::file_text())
                                    .size(px(13.0))
                                    .text_color(theme.info),
                            ),
                        )
                        .child(mid),
                )
                .child(diff_badges),
        );
    }
    col.into_element()
}

fn render_timeline_card(card: &ReplyCard, style: &BotCardTextStyle) -> AnyElement {
    let theme = style.theme;
    if card.rows.is_empty() {
        return render_wait_rows(3, theme);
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
        let dot_color = state_color(state, theme);
        let is_last = idx + 1 == total;

        let mut rail = view()
            .w(px(16.0))
            .flex_shrink_0()
            .items_center()
            .pt(px(4.0))
            .child(view().w(px(8.0)).h(px(8.0)).rounded_full().bg(dot_color));
        if !is_last {
            rail = rail.child(
                view()
                    .w(px(1.5))
                    .flex_1()
                    .min_h(px(16.0))
                    .mt(px(3.0))
                    .bg(theme.border_subtle),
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
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
            );
        }
        top = top.child(
            style
                .md(what)
                .whitespace_normal()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg),
        );
        if !state_raw.is_empty() {
            top = top.child(
                view()
                    .rounded(px(4.0))
                    .px(px(5.0))
                    .py(px(1.0))
                    .bg(with_alpha(dot_color, 0.12))
                    .child(
                        style
                            .md(state_raw)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(dot_color),
                    ),
            );
        }

        let mut body = view()
            .flex_1()
            .min_w(px(0.0))
            .pb(if is_last { px(0.0) } else { px(10.0) })
            .gap(px(2.0))
            .child(top);
        if !detail.is_empty() {
            body = body.child(
                style
                    .md(detail)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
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

fn render_code_card(
    card: &ReplyCard,
    style: &BotCardTextStyle,
    locale: BotSpaceLocale,
) -> AnyElement {
    let theme = style.theme;
    let raw = card.raw_body.as_deref().unwrap_or("");
    let lang = card.syntax().unwrap_or("");
    let mut root = view().w_full().min_w(px(0.0)).gap(px(8.0));

    let code_copy = raw.to_string();
    let b_copy = Arc::clone(&style.bridge);
    let mut code_box = view()
        .w_full()
        .min_w(px(0.0))
        .rounded(px(8.0))
        .border(px(1.0))
        .border_color(theme.border_subtle)
        .bg(theme.surface_subtle)
        .overflow_hidden();

    if !lang.is_empty() || !raw.is_empty() {
        code_box = code_box.child(
            view()
                .w_full()
                .px(px(10.0))
                .py(px(5.0))
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(if lang.is_empty() {
                        locale.tr("Code", "代码", "程式碼").to_string()
                    } else {
                        lang.to_string()
                    })
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted),
                )
                .child(
                    button()
                        .on_press(move || {
                            b_copy.send(BotSpaceCommand::CopyText(code_copy.clone()));
                        })
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(svg(icons::copy()).size(px(11.0)).text_color(theme.fg_muted))
                        .child(
                            text(locale.tr("Copy", "复制", "複製"))
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                        ),
                ),
        );
    }

    code_box = code_box.child(
        scroll().horizontal().w_full().min_w(px(0.0)).child(
            view().px(px(10.0)).py(px(8.0)).child(
                text(raw.to_string())
                    .font_family("monospace")
                    .text_size(px(12.0))
                    .line_height(px(18.0))
                    .text_color(theme.fg),
            ),
        ),
    );
    root = root.child(code_box);

    if !card.rows.is_empty() {
        let mut notes = view().w_full().min_w(px(0.0)).gap(px(4.0));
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
                            .rounded(px(4.0))
                            .px(px(5.5))
                            .py(px(1.0))
                            .bg(with_alpha(theme.info, 0.14))
                            .child(
                                text(mark)
                                    .min_w(px(0.0))
                                    .whitespace_normal()
                                    .font_family("monospace")
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.info),
                            ),
                    )
                    .child(
                        style
                            .md(note)
                            .flex_1()
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(11.5))
                            .text_color(theme.fg_secondary),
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
    memory: &BotReplyCardMemory,
    store: BotReplyCardStore,
    style: &BotCardTextStyle,
) -> AnyElement {
    let theme = style.theme;
    if card.rows.is_empty() {
        return render_wait_rows(3, theme);
    }
    let mut col = view().w_full().min_w(px(0.0)).gap(px(3.0));
    for (idx, row) in card.rows.iter().enumerate() {
        let what = row.first().map(String::as_str).unwrap_or("");
        let how = row.get(1).map(String::as_str).unwrap_or("");
        let ticked = memory.ticked_todos.contains(&idx);
        let key_toggle = card_key.to_string();

        let checkbox = view()
            .w(px(16.0))
            .h(px(16.0))
            .flex_shrink_0()
            .rounded(px(4.5))
            .border(px(1.2))
            .border_color(if ticked {
                theme.success
            } else {
                theme.border_strong
            })
            .bg(if ticked {
                theme.success
            } else {
                with_alpha(theme.surface_card, 0.0)
            })
            .items_center()
            .justify_center()
            .child(if ticked {
                svg(icons::check())
                    .size(px(10.0))
                    .text_color(theme.primary_fg)
                    .into_element()
            } else {
                view().into_element()
            });

        let mut text_col = view().flex_1().min_w(px(0.0)).gap(px(1.5)).child(
            style
                .md_passive(what)
                .w_full()
                .min_w(px(0.0))
                .whitespace_normal()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if ticked { theme.fg_muted } else { theme.fg }),
        );
        if !how.is_empty() {
            text_col = text_col.child(
                style
                    .md_passive(how)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
            );
        }

        col = col.child(
            button()
                .on_press(move || {
                    store.update(&key_toggle, |mem| {
                        if !mem.ticked_todos.remove(&idx) {
                            mem.ticked_todos.insert(idx);
                        }
                    });
                })
                .w_full()
                .min_w(px(0.0))
                .px(px(6.0))
                .py(px(5.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .hover(move |s| s.bg(theme.surface_hover))
                .flex_row()
                .items_start()
                .gap(px(8.0))
                .child(view().pt(px(2.0)).child(checkbox))
                .child(text_col),
        );
    }
    col.into_element()
}

fn render_draft_card(
    card: &ReplyCard,
    card_key: &str,
    memory: &BotReplyCardMemory,
    store: BotReplyCardStore,
    style: &BotCardTextStyle,
    locale: BotSpaceLocale,
) -> AnyElement {
    let theme = style.theme;
    let bridge = &style.bridge;
    let to = card.recipient().unwrap_or("");
    let subject = card.subject().unwrap_or("");
    let body = card.raw_body.as_deref().unwrap_or("");
    let mut root = view().w_full().min_w(px(0.0)).gap(px(8.0));

    if !to.is_empty() || !subject.is_empty() {
        let mut meta = view()
            .w_full()
            .pb(px(6.0))
            .border_b_1()
            .border_color(theme.border_subtle)
            .gap(px(3.0));
        if !to.is_empty() {
            meta = meta.child(
                view()
                    .w_full()
                    .flex_row()
                    .gap(px(6.0))
                    .child(
                        text(locale.tr("To:", "收件人：", "收件者："))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        text(to.to_string())
                            .flex_1()
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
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
                        text(locale.tr("Subject:", "主题：", "主旨："))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        text(subject.to_string())
                            .flex_1()
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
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
            .text_size(px(12.5))
            .line_height(px(18.5))
            .text_color(theme.fg),
    );

    if card.done && memory.sent_answer.is_none() {
        let copy_body = body.to_string();
        let b_copy = Arc::clone(bridge);
        let send_body = body.to_string();
        let b_send = Arc::clone(bridge);
        let send_key = card_key.to_string();
        root = root.child(
            view()
                .w_full()
                .flex_row()
                .justify_end()
                .gap(px(8.0))
                .child(
                    button()
                        .on_press(move || {
                            b_copy.send(BotSpaceCommand::CopyText(copy_body.clone()));
                        })
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(8.0))
                        .border(px(1.0))
                        .border_color(theme.border)
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .child(
                            text(locale.tr("Copy", "复制", "複製"))
                                .text_size(px(12.0))
                                .text_color(theme.fg_secondary),
                        ),
                )
                .child(
                    button()
                        .on_press(move || {
                            if !send_body.trim().is_empty() {
                                store.update(&send_key, |mem| {
                                    mem.sent_answer = Some(
                                        locale
                                            .tr("Sent draft", "已发送草稿", "已傳送草稿")
                                            .to_string(),
                                    );
                                    mem.expanded_after_settled = false;
                                });
                                send_bot_reply_card_message(&b_send, send_body.clone());
                            }
                        })
                        .px(px(12.0))
                        .py(px(5.0))
                        .rounded(px(8.0))
                        .bg(theme.primary)
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.primary_hover))
                        .child(
                            text(locale.tr("Send", "发送", "傳送"))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.primary_fg),
                        ),
                ),
        );
    }

    root.into_element()
}

fn render_choice_card(
    card: &ReplyCard,
    card_key: &str,
    memory: &BotReplyCardMemory,
    store: BotReplyCardStore,
    style: &BotCardTextStyle,
    locale: BotSpaceLocale,
) -> AnyElement {
    let theme = style.theme;
    let bridge = &style.bridge;
    if card.rows.is_empty() {
        return render_wait_rows(2, theme);
    }
    let best = card.recommended().map(|s| s.trim().to_ascii_lowercase());
    let settled = memory.sent_answer.is_some();
    let mut col = view().w_full().min_w(px(0.0)).gap(px(6.0));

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
                style
                    .md_passive(&option)
                    .whitespace_normal()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if is_chosen { theme.success } else { theme.fg }),
            );
        if is_best {
            head = head.child(
                view()
                    .rounded(px(4.0))
                    .px(px(5.0))
                    .py(px(1.0))
                    .bg(with_alpha(theme.info, 0.14))
                    .child(
                        text(locale.tr("Recommended", "推荐", "推薦"))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.info),
                    ),
            );
        }

        let stack_cost = should_stack_trailing_cell(cost, MAX_INLINE_TRAILING_COLS);
        let mut left = view().flex_1().min_w(px(0.0)).gap(px(2.0)).child(head);
        if !why.is_empty() {
            left = left.child(
                style
                    .md_passive(why)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
            );
        }
        if !cost.is_empty() && stack_cost {
            left = left.child(
                style
                    .md_passive(cost)
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(11.0))
                    .line_height(px(16.0))
                    .text_color(theme.fg_muted),
            );
        }

        let opt_send = option.clone();
        let key_send = card_key.to_string();
        let b_send = Arc::clone(bridge);
        let can_pick = card.done && !settled;
        let mut item = button()
            .w_full()
            .min_w(px(0.0))
            .px(px(11.0))
            .py(px(8.0))
            .rounded(px(9.0))
            .border(px(1.0))
            .border_color(if is_chosen {
                theme.success
            } else if is_best {
                with_alpha(theme.info, 0.45)
            } else {
                theme.border_subtle
            })
            .bg(if is_chosen {
                with_alpha(theme.success, 0.08)
            } else {
                theme.surface_subtle
            })
            .flex_row()
            .items_start()
            .justify_between()
            .gap(px(8.0))
            .child(left);
        if !cost.is_empty() && !stack_cost {
            item = item.child(
                style
                    .md_passive(cost)
                    .min_w(px(0.0))
                    .flex_shrink_1()
                    .max_w(relative(0.38))
                    .whitespace_normal()
                    .text_right()
                    .text_size(px(11.0))
                    .line_height(px(16.0))
                    .text_color(theme.fg_muted),
            );
        }
        if can_pick {
            item = item
                .cursor_pointer()
                .hover(move |s| s.bg(theme.surface_hover))
                .on_press(move || {
                    store.update(&key_send, |mem| {
                        mem.sent_answer = Some(opt_send.clone());
                        mem.expanded_after_settled = false;
                    });
                    send_bot_reply_card_message(&b_send, opt_send.clone());
                });
        }
        col = col.child(item);
    }

    col.into_element()
}

fn render_ask_card(
    card: &ReplyCard,
    card_key: &str,
    memory: &BotReplyCardMemory,
    store: BotReplyCardStore,
    style: &BotCardTextStyle,
    locale: BotSpaceLocale,
) -> AnyElement {
    let theme = style.theme;
    let bridge = &style.bridge;
    if card.rows.is_empty() {
        return render_wait_rows(2, theme);
    }
    let settled = memory.sent_answer.is_some();
    let mut col = view().w_full().min_w(px(0.0)).gap(px(10.0));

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
            .gap(px(6.0));
        for opt in options {
            let is_sel = opt == selected;
            let opt_pick = opt.clone();
            let key_pick = card_key.to_string();
            let mut pill = button()
                .px(px(9.0))
                .py(px(4.5))
                .rounded(px(7.0))
                .border(px(1.0))
                .border_color(if is_sel {
                    theme.info
                } else {
                    theme.border_subtle
                })
                .bg(if is_sel {
                    with_alpha(theme.info, 0.14)
                } else {
                    theme.surface_subtle
                })
                .child(
                    style
                        .md_passive(&opt)
                        .text_size(px(11.5))
                        .font_weight(if is_sel {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if is_sel {
                            theme.info
                        } else {
                            theme.fg_secondary
                        }),
                );
            if card.done && !settled {
                pill = pill
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .on_press(move || {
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
                .gap(px(5.0))
                .child(
                    style
                        .md(&question)
                        .w_full()
                        .min_w(px(0.0))
                        .whitespace_normal()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                )
                .child(pills),
        );
    }

    if card.done && !settled {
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
        let b_send = Arc::clone(bridge);
        col = col.child(
            view().w_full().flex_row().justify_end().child(
                button()
                    .on_press(move || {
                        if !summary_text.trim().is_empty() {
                            store.update(&key_send, |mem| {
                                mem.sent_answer = Some(short_summary.clone());
                                mem.expanded_after_settled = false;
                            });
                            send_bot_reply_card_message(&b_send, summary_text.clone());
                        }
                    })
                    .px(px(12.0))
                    .py(px(5.5))
                    .rounded(px(8.0))
                    .bg(theme.primary)
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.primary_hover))
                    .child(
                        text(locale.tr("Submit", "提交回答", "提交回答"))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.primary_fg),
                    ),
            ),
        );
    }

    col.into_element()
}

fn render_form_card(
    card: &ReplyCard,
    card_key: &str,
    memory: &BotReplyCardMemory,
    store: BotReplyCardStore,
    style: &BotCardTextStyle,
    locale: BotSpaceLocale,
) -> AnyElement {
    let theme = style.theme;
    let bridge = &style.bridge;
    if card.rows.is_empty() {
        return render_wait_rows(2, theme);
    }
    let settled = memory.sent_answer.is_some();
    let mut col = view().w_full().min_w(px(0.0)).gap(px(8.0));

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
            .placeholder_color(theme.fg_muted)
            .caret_color(theme.info)
            .text_size(px(12.0))
            .text_color(theme.fg)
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
            .px(px(9.0))
            .py(px(5.5))
            .rounded(px(8.0))
            .bg(theme.input_bg)
            .border(px(1.0))
            .border_color(theme.composer_border)
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(field_input);
        if !unit.is_empty() {
            field_box = field_box.child(
                style
                    .md_passive(&unit)
                    .min_w(px(0.0))
                    .flex_shrink_1()
                    .max_w(relative(0.35))
                    .truncate()
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted),
            );
        }

        col = col.child(
            view()
                .w_full()
                .min_w(px(0.0))
                .gap(px(3.5))
                .child(
                    style
                        .md(&name)
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                )
                .child(field_box),
        );
    }

    if card.done && !settled {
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
        let b_send = Arc::clone(bridge);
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
                                send_bot_reply_card_message(&b_send, submit_text.clone());
                            }
                        })
                        .px(px(12.0))
                        .py(px(5.5))
                        .rounded(px(8.0))
                        .bg(theme.primary)
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.primary_hover))
                        .child(
                            text(card.action_label().map(str::to_string).unwrap_or_else(|| {
                                locale.tr("Submit", "提交", "提交").to_string()
                            }))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.primary_fg),
                        ),
                ),
            );
    }

    col.into_element()
}

fn render_app_card(
    card: &ReplyCard,
    style: &BotCardTextStyle,
    locale: BotSpaceLocale,
) -> AnyElement {
    render_code_card(card, style, locale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_reply_card_fence_meta_matches_space_and_colon_syntax() {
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
    fn custom_node_for_reply_card_encodes_summary_and_attributes() {
        let src = "title: PR #145 进度\n| Item | Status | Detail |\n| --- | --- | --- |\n| 核对分支 | done | 无冲突 |\n| 合并代码 | doing | 进行中 |\n";
        let node = custom_node_for_reply_card(Some("status"), src, false);
        assert_eq!(node.name, REPLY_CARD_CUSTOM_NODE);
        assert_eq!(
            node.attributes.get("meta").map(String::as_str),
            Some("status")
        );
        assert_eq!(node.attributes.get("done").map(String::as_str), Some("1"));
        assert!(node.text.contains("PR #145"));
    }

    #[test]
    fn bot_reply_card_renders_inline_markdown_without_raw_delimiters() {
        use std::sync::Mutex;

        use nsh_core::element::Root;
        use nsh_core::{AttributedText, Core, Points, Size, TextEngine, TextLayout};

        use crate::bridge::BotSpaceSnapshot;

        #[derive(Clone, Default)]
        struct RecordingTextEngine {
            seen: Arc<Mutex<Vec<String>>>,
        }

        impl TextEngine for RecordingTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                self.seen
                    .lock()
                    .unwrap()
                    .push(text.visible_text().into_owned());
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
        fn BotInlineMarkdownCardRoot() -> impl IntoElement {
            let snap = BotSpaceSnapshot::default();
            let theme = SpaceTheme::from_snapshot(&snap);
            let (bridge, _rx) = BotSpaceBridge::new(snap);
            let src = concat!(
                "title: `0.12.0` **升级评估**\n",
                "| Field | Value |\n",
                "| --- | --- |\n",
                "| 风险 | **无 P0 崩溃**，见 [session/mod.rs](file:///work/session/mod.rs#L5555) 与 `top_glass`（卡顿 ~0.5s 而非 ~~旧方案~~） |\n",
            );
            let node = custom_node_for_reply_card(Some("summary"), src, false);
            provide_context(BotReplyCardStore::new());
            render_bot_reply_card_node(
                &node,
                theme,
                IntelligentUiMode::Full,
                BotSpaceLocale::ZhCn,
                &bridge,
            )
        }

        let engine = RecordingTextEngine::default();
        let seen = Arc::clone(&engine.seen);
        let mut core = Core::new(
            engine,
            Size {
                width: Points(640.0),
                height: Points(480.0),
            },
        );
        let root = Root::new::<BotInlineMarkdownCardRoot>(|| ());
        core.mount_root(&root);
        for _ in 0..6 {
            if core.commit().is_none() {
                break;
            }
        }

        let rendered = seen.lock().unwrap();
        assert!(
            rendered.iter().any(|s| s == "0.12.0 升级评估"),
            "card title should strip inline markdown delimiters, got {rendered:?}"
        );
        assert!(
            rendered.iter().any(|s| {
                s.contains("无 P0 崩溃")
                    && s.contains("session/mod.rs")
                    && s.contains("top_glass")
                    && s.contains("~0.5s")
                    && s.contains("旧方案")
                    && !s.contains("**")
                    && !s.contains('`')
                    && !s.contains("~~")
                    && !s.contains("file:///")
            }),
            "card value should render inline markdown without raw delimiters, got {rendered:?}"
        );
    }
}
