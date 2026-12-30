//! Native GPUI renderer and `MarkdownPlugin` for inline fenced `ui` cards.
//!
//! Renders structured visual and interactive cards directly inside session
//! Markdown flows (between prose paragraphs, with streaming row placeholders,
//! hover-revealed tools, and lossless Markdown/table fallback).

use std::collections::{BTreeMap, BTreeSet, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClipboardItem, FontWeight, HighlightStyle, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledText, Window, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_base::text::{MarkdownNode, MarkdownParseContext, MarkdownPlugin, markdown_ast};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Rope, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    clipboard::Clipboard,
    h_flex,
    highlighter::SyntaxHighlighter,
    v_flex,
};
use vibex_core::{FileEntryKind, IntelligentUiMode, UiTableColumn};
use vibex_desktop_model::file_icon_descriptor;
use vibex_ui::reply_cards::{
    REPLY_CARD_LANGUAGE, ReplyCard, ReplyCardKind, ReplyCardState, classify_state_token,
    extract_unit, is_no_token, is_yes_token, less_is_better_unit, parse_file_diff_counts,
    parse_numeric_value, parse_reply_card, split_option_list,
};
use vibex_ui::ui_surface::compute_table_column_weights;

use crate::assets::file_icon;
use crate::locale::{self, ResolvedLocale};

const REPLY_CARD_NODE_NAME: &str = "vibex-reply-card";

/// Per-card interaction memory retained across re-renders on `VibexWorkbench`.
#[derive(Debug, Clone, Default)]
pub struct ReplyCardMemory {
    pub show_table: bool,
    pub sent_answer: Option<String>,
    pub expanded_after_settled: bool,
    pub ticked_todos: BTreeSet<usize>,
    pub ask_selections: BTreeMap<usize, String>,
}

/// Bounded map of inline card interaction memories keyed by card identity.
#[derive(Debug, Default)]
pub struct ReplyCardStore {
    by_key: BTreeMap<String, ReplyCardMemory>,
}

impl ReplyCardStore {
    pub fn get(&self, key: &str) -> ReplyCardMemory {
        self.by_key.get(key).cloned().unwrap_or_default()
    }

    pub fn update<F>(&mut self, key: &str, f: F)
    where
        F: FnOnce(&mut ReplyCardMemory),
    {
        if self.by_key.len() > 256
            && !self.by_key.contains_key(key)
            && let Some(first_key) = self.by_key.keys().next().cloned()
        {
            self.by_key.remove(&first_key);
        }
        let entry = self.by_key.entry(key.to_string()).or_default();
        f(entry);
    }
}

pub type ReadReplyCardMemory = Arc<dyn Fn(&str, &App) -> ReplyCardMemory + Send + Sync>;
pub type ReplyCardMemoryMutator = Box<dyn FnOnce(&mut ReplyCardMemory) + Send>;
pub type MutateReplyCardMemory =
    Arc<dyn Fn(String, ReplyCardMemoryMutator, &mut App) + Send + Sync>;
pub type ReplyCardWindowAction = Arc<dyn Fn(String, &mut Window, &mut App) + Send + Sync>;

/// Callbacks wired from `VibexWorkbench` into inline reply cards.
#[derive(Clone)]
pub struct ReplyCardCallbacks {
    pub read_memory: ReadReplyCardMemory,
    pub mutate_memory: MutateReplyCardMemory,
    pub send_reply: ReplyCardWindowAction,
    pub open_file: ReplyCardWindowAction,
    pub open_link: ReplyCardWindowAction,
}

#[derive(Clone)]
struct ParsedReplyCardNode {
    card: ReplyCard,
    card_key: String,
}

/// Block-level `MarkdownPlugin` that intercepts fenced ```` ```ui <kind> ````
/// blocks and renders them as clean inline cards inside `TextView`.
pub struct ReplyCardMarkdownPlugin {
    session_scope: String,
    mode: IntelligentUiMode,
    streaming: bool,
    locale: ResolvedLocale,
    callbacks: Option<ReplyCardCallbacks>,
    parser_revision: u64,
}

impl ReplyCardMarkdownPlugin {
    pub fn new(
        session_scope: impl Into<String>,
        mode: IntelligentUiMode,
        streaming: bool,
        locale: ResolvedLocale,
        callbacks: Option<ReplyCardCallbacks>,
    ) -> Self {
        let session_scope = session_scope.into();
        let mut hasher = DefaultHasher::new();
        REPLY_CARD_NODE_NAME.hash(&mut hasher);
        session_scope.hash(&mut hasher);
        mode.to_u8().hash(&mut hasher);
        streaming.hash(&mut hasher);
        Self {
            session_scope,
            mode,
            streaming,
            locale,
            callbacks,
            parser_revision: hasher.finish(),
        }
    }

    pub fn parser_revision(&self) -> u64 {
        self.parser_revision
    }
}

impl MarkdownPlugin for ReplyCardMarkdownPlugin {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        REPLY_CARD_NODE_NAME
    }

    fn parse(
        &self,
        node: &markdown_ast::Node,
        cx: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let markdown_ast::Node::Code(code) = node else {
            return None;
        };
        let lang = code.lang.as_deref()?.trim();
        if !lang.eq_ignore_ascii_case(REPLY_CARD_LANGUAGE) {
            return None;
        }
        let card = parse_reply_card(code.meta.as_deref(), &code.value, !self.streaming);
        let summary = card.plain_summary();
        let markdown = cx
            .node_source(node)
            .map(str::to_string)
            .unwrap_or_else(|| card.to_markdown());
        let mut hasher = DefaultHasher::new();
        card.raw_kind.hash(&mut hasher);
        code.value.hash(&mut hasher);
        let card_key = format!(
            "{}:{}:{:x}",
            self.session_scope,
            card.kind.as_str(),
            hasher.finish()
        );
        let label = card
            .title()
            .map(str::to_string)
            .unwrap_or_else(|| summary.clone());

        Some(
            MarkdownNode::new(REPLY_CARD_NODE_NAME, ParsedReplyCardNode { card, card_key })
                .text(summary)
                .markdown(markdown)
                .accessibility_label(label),
        )
    }

    fn render(&self, node: &MarkdownNode, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(parsed) = node.data::<ParsedReplyCardNode>() else {
            return div().child(node.as_text().to_string()).into_any_element();
        };
        let plain = matches!(self.mode, IntelligentUiMode::Off);
        render_reply_card_frame(
            &parsed.card,
            &parsed.card_key,
            plain,
            false,
            self.locale,
            self.callbacks.as_ref(),
            window,
            cx,
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn render_reply_card_frame(
    card: &ReplyCard,
    card_key: &str,
    plain: bool,
    enlarged: bool,
    locale: ResolvedLocale,
    callbacks: Option<&ReplyCardCallbacks>,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme();
    let memory = callbacks
        .map(|cb| (cb.read_memory)(card_key, cx))
        .unwrap_or_default();

    // Pure fallback text when card had no rows or raw body.
    if !card.fallback_text.is_empty() && card.rows.is_empty() && card.raw_body.is_none() {
        return v_flex()
            .w_full()
            .min_w_0()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(card_surface_bg(theme))
            .px_4()
            .py_3()
            .gap_1p5()
            .when_some(card.title(), |this, title| {
                this.child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.foreground)
                        .child(title.to_string()),
                )
            })
            .children(card.fallback_text.iter().map(|line| {
                div()
                    .text_xs()
                    .text_color(theme.foreground)
                    .child(line.clone())
            }))
            .into_any_element();
    }

    // Settled interactive cards collapse into a quiet one-line summary.
    if !plain
        && !enlarged
        && card.done
        && card.kind.is_interactive_reply()
        && let Some(answer) = memory.sent_answer.as_deref()
        && !memory.expanded_after_settled
    {
        let expand_key = card_key.to_string();
        let expand_cb = callbacks.cloned();
        return h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap_2()
            .rounded(px(10.0))
            .bg(theme
                .secondary
                .opacity(if theme.is_dark() { 0.45 } else { 0.65 }))
            .px_3p5()
            .py_2()
            .child(
                h_flex()
                    .min_w_0()
                    .flex_1()
                    .items_center()
                    .gap_2()
                    .child(
                        Icon::new(IconName::Check)
                            .size(px(14.0))
                            .text_color(theme.success),
                    )
                    .when_some(card.title(), |this, title| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .truncate()
                                .child(title.to_string()),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child(answer.to_string()),
                    ),
            )
            .child(
                Button::new(SharedString::from(format!("rc-expand:{card_key}")))
                    .xsmall()
                    .ghost()
                    .compact()
                    .label(locale::text_for(locale, "Expand", "展开", "展開"))
                    .icon(IconName::ChevronDown)
                    .on_click(move |_, _, cx| {
                        if let Some(cb) = expand_cb.as_ref() {
                            (cb.mutate_memory)(
                                expand_key.clone(),
                                Box::new(|mem| mem.expanded_after_settled = true),
                                cx,
                            );
                        }
                    }),
            )
            .into_any_element();
    }

    let hover_group: SharedString = format!("rc-group:{card_key}").into();
    let framed = !enlarged && (plain || card.kind != ReplyCardKind::Stats);
    let title = card_display_title(card, locale);
    let aside = card_header_aside(card, &memory, plain);
    let show_tools = !enlarged && card.done && (plain || !card.kind.is_interactive_reply());
    let can_toggle_table = !plain && card.kind.supports_table_toggle() && card.headers.is_some();

    let copy_md = card.to_markdown();
    let toggle_key = card_key.to_string();
    let toggle_cb = callbacks.cloned();
    let is_table_view = memory.show_table;

    let enlarge_card = card.clone();
    let enlarge_key = card_key.to_string();
    let enlarge_cb = callbacks.cloned();
    let enlarge_title = title.clone().unwrap_or_else(|| {
        locale::text_for(locale, "Card view", "卡片详情", "卡片詳情").to_string()
    });

    let fold_button =
        (!plain && !enlarged && memory.sent_answer.is_some() && memory.expanded_after_settled)
            .then(|| {
                let fold_key = card_key.to_string();
                let fold_cb = callbacks.cloned();
                Button::new(SharedString::from(format!("rc-fold:{card_key}")))
                    .xsmall()
                    .ghost()
                    .compact()
                    .label(locale::text_for(locale, "Collapse", "收起", "收起"))
                    .icon(IconName::ChevronUp)
                    .on_click(move |_, _, cx| {
                        if let Some(cb) = fold_cb.as_ref() {
                            (cb.mutate_memory)(
                                fold_key.clone(),
                                Box::new(|mem| mem.expanded_after_settled = false),
                                cx,
                            );
                        }
                    })
            });

    let header = (!enlarged
        && (title.is_some() || aside.is_some() || show_tools || fold_button.is_some()))
    .then(|| {
        h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap_3()
            .mb_3()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.foreground)
                    .when_some(title.clone(), |this, title| this.child(title)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    .when_some(aside, |this, aside| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(aside),
                        )
                    })
                    .when_some(fold_button, |this, btn| this.child(btn))
                    .when(show_tools, |this| {
                        this.child(
                            h_flex()
                                .items_center()
                                .gap_0p5()
                                .opacity(0.0)
                                .group_hover(hover_group.clone(), |style| style.opacity(1.0))
                                .when(can_toggle_table, |bar| {
                                    let toggle_cb = toggle_cb.clone();
                                    let toggle_key = toggle_key.clone();
                                    bar.child(
                                        Button::new(SharedString::from(format!(
                                            "rc-toggle-view:{card_key}"
                                        )))
                                        .xsmall()
                                        .ghost()
                                        .compact()
                                        .label(if is_table_view {
                                            locale::text_for(locale, "Visual", "图表", "圖表")
                                        } else {
                                            locale::text_for(locale, "Table", "表格", "表格")
                                        })
                                        .on_click(
                                            move |_, _, cx| {
                                                if let Some(cb) = toggle_cb.as_ref() {
                                                    (cb.mutate_memory)(
                                                        toggle_key.clone(),
                                                        Box::new(|mem| {
                                                            mem.show_table = !mem.show_table
                                                        }),
                                                        cx,
                                                    );
                                                }
                                            },
                                        ),
                                    )
                                })
                                .child(
                                    Clipboard::new(SharedString::from(format!(
                                        "rc-copy:{card_key}"
                                    )))
                                    .xsmall()
                                    .value(copy_md)
                                    .tooltip(locale::text_for(locale, "Copy", "复制", "複製")),
                                )
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "rc-enlarge:{card_key}"
                                    )))
                                    .xsmall()
                                    .ghost()
                                    .compact()
                                    .icon(IconName::Maximize)
                                    .tooltip(locale::text_for(
                                        locale,
                                        "Expand",
                                        "放大查看",
                                        "放大檢視",
                                    ))
                                    .on_click(
                                        move |_, window, cx| {
                                            let dialog_card = enlarge_card.clone();
                                            let dialog_key = enlarge_key.clone();
                                            let dialog_cb = enlarge_cb.clone();
                                            let dialog_title = enlarge_title.clone();
                                            window.open_dialog(cx, move |dialog, window, cx| {
                                                let content = render_reply_card_frame(
                                                    &dialog_card,
                                                    &dialog_key,
                                                    plain,
                                                    true,
                                                    locale,
                                                    dialog_cb.as_ref(),
                                                    window,
                                                    cx,
                                                );
                                                dialog
                                                    .title(dialog_title.clone())
                                                    .w(px(820.0))
                                                    .child(
                                                        div()
                                                            .id("rc-dialog-scroll")
                                                            .max_h(px(560.0))
                                                            .overflow_y_scroll()
                                                            .child(content),
                                                    )
                                            });
                                        },
                                    ),
                                ),
                        )
                    }),
            )
    });

    let body = if plain || (can_toggle_table && memory.show_table) {
        render_plain_fallback(card, card_key, locale, cx)
    } else {
        match card.kind {
            ReplyCardKind::Compare => render_compare_card(card, card_key, locale, cx),
            ReplyCardKind::Stats => render_stats_card(card, cx),
            ReplyCardKind::Chart => render_chart_card(card, card_key, cx),
            ReplyCardKind::Usage => render_usage_card(card, cx),
            ReplyCardKind::Checks => render_checks_card(card, cx),
            ReplyCardKind::Steps => render_steps_card(card, cx),
            ReplyCardKind::Points => render_points_card(card, cx),
            ReplyCardKind::Facts => render_facts_card(card, cx),
            ReplyCardKind::Links => render_links_card(card, callbacks, cx),
            ReplyCardKind::Files => render_files_card(card, callbacks, cx),
            ReplyCardKind::Timeline => render_timeline_card(card, cx),
            ReplyCardKind::Code => render_code_card(card, card_key, cx),
            ReplyCardKind::Todo => render_todo_card(card, card_key, &memory, locale, callbacks, cx),
            ReplyCardKind::Draft => render_draft_card(card, card_key, locale, cx),
            ReplyCardKind::Choice => {
                render_choice_card(card, card_key, &memory, locale, callbacks, cx)
            }
            ReplyCardKind::Ask => render_ask_card(card, card_key, &memory, locale, callbacks, cx),
            ReplyCardKind::Form => render_form_card(card, card_key, &memory, locale, callbacks, cx),
            ReplyCardKind::Gallery => render_gallery_card(card, callbacks, cx),
            ReplyCardKind::App => render_app_card(card, card_key, locale, cx),
            ReplyCardKind::Table => render_data_table(card, card_key, cx),
        }
    };

    let note = (!card.kind.is_interactive_reply())
        .then(|| card.note())
        .flatten();

    v_flex()
        .w_full()
        .min_w_0()
        .my_2()
        .group(hover_group)
        .when(framed, |this| {
            this.rounded(px(12.0))
                .border_1()
                .border_color(theme.border)
                .bg(card_surface_bg(theme))
                .px_4()
                .py_3p5()
        })
        .when_some(header, |this, header| this.child(header))
        .child(body)
        .when_some(note, |this, note| {
            this.child(
                div()
                    .mt_2p5()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(note.to_string()),
            )
        })
        .into_any_element()
}

fn card_surface_bg(theme: &gpui_component::Theme) -> Hsla {
    if theme.is_dark() {
        theme.secondary.opacity(0.28)
    } else {
        theme.background
    }
}

fn card_display_title(card: &ReplyCard, locale: ResolvedLocale) -> Option<String> {
    if let Some(title) = card.title() {
        return Some(title.to_string());
    }
    if !card.done {
        return None;
    }
    match card.kind {
        ReplyCardKind::Files if !card.rows.is_empty() => Some(format!(
            "{}{}{}",
            locale::text_for(locale, "", "共变更 ", "共變更 "),
            card.rows.len(),
            locale::text_for(locale, " changed files", " 个文件", " 個檔案"),
        )),
        ReplyCardKind::Todo if !card.rows.is_empty() => Some(format!(
            "{}{}{}",
            locale::text_for(locale, "", "待办清单（", "待辦清單（"),
            card.rows.len(),
            locale::text_for(locale, " next steps", " 项）", " 項）"),
        )),
        _ => None,
    }
}

fn card_header_aside(card: &ReplyCard, memory: &ReplyCardMemory, plain: bool) -> Option<String> {
    if card.kind == ReplyCardKind::Code {
        return card.setting("file").map(str::to_string);
    }
    if plain || !card.done {
        return None;
    }
    match card.kind {
        ReplyCardKind::Steps => {
            let done = card
                .rows
                .iter()
                .filter(|r| {
                    r.get(1)
                        .is_some_and(|s| classify_state_token(s) == ReplyCardState::Ok)
                })
                .count();
            Some(format!("{done} / {}", card.rows.len()))
        }
        ReplyCardKind::Checks => {
            let passed = card
                .rows
                .iter()
                .filter(|r| {
                    r.get(1)
                        .is_some_and(|s| classify_state_token(s) == ReplyCardState::Ok)
                })
                .count();
            Some(format!("{passed} / {}", card.rows.len()))
        }
        ReplyCardKind::Todo => Some(format!(
            "{} / {}",
            memory.ticked_todos.len(),
            card.rows.len()
        )),
        ReplyCardKind::Files => {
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

fn render_plain_fallback(
    card: &ReplyCard,
    card_key: &str,
    locale: ResolvedLocale,
    cx: &App,
) -> AnyElement {
    if matches!(card.kind, ReplyCardKind::Code | ReplyCardKind::App) {
        return render_code_card(card, card_key, cx);
    }
    if card.kind == ReplyCardKind::Draft {
        return render_draft_card(card, card_key, locale, cx);
    }
    render_data_table(card, card_key, cx)
}

fn reply_card_column_weights(
    headers: &[String],
    rows: &[Vec<String>],
    col_count: usize,
) -> Vec<f32> {
    let columns: Vec<UiTableColumn> = (0..col_count)
        .map(|idx| UiTableColumn {
            key: format!("c{idx}"),
            label: headers.get(idx).cloned().unwrap_or_default(),
        })
        .collect();
    compute_table_column_weights(&columns, rows)
}

fn flex_column_cell(weight: f32) -> gpui::Div {
    let mut cell = div().min_w_0();
    cell.style().flex_grow = Some(weight.max(0.25));
    cell.style().flex_shrink = Some(1.0);
    cell.style().flex_basis = Some(px(0.0).into());
    cell
}

fn render_compare_card(
    card: &ReplyCard,
    card_key: &str,
    locale: ResolvedLocale,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let Some(headers) = card.headers.as_ref().filter(|h| h.len() >= 2) else {
        return render_wait_rows(3, cx);
    };
    let options = &headers[1..];
    let col_count = headers
        .len()
        .max(card.rows.iter().map(Vec::len).max().unwrap_or(0));
    let weights = reply_card_column_weights(headers, &card.rows, col_count);

    let best_name = card.setting("best").unwrap_or("");
    let best_col_idx = (!best_name.is_empty())
        .then(|| {
            options
                .iter()
                .position(|name| name.trim() == best_name.trim())
                .map(|idx| idx + 1)
        })
        .flatten();

    let border_subtle = theme.border.opacity(0.65);
    let accent = theme.info;
    let best_bg = accent.opacity(if theme.is_dark() { 0.08 } else { 0.045 });
    let best_border = accent.opacity(if theme.is_dark() { 0.72 } else { 0.58 });
    let suggested_label = locale::text_for(locale, "Suggested", "建议", "建議");

    // Precompute numeric winner index per row (when all cells share a lower-is-better unit).
    let row_winners: Vec<Option<usize>> = card
        .rows
        .iter()
        .map(|row| compare_numeric_winner(row, options.len()))
        .collect();

    // Render row-by-row so every column in a row automatically shares one
    // stretched height when multi-line cells wrap, while keeping a continuous
    // rounded accent frame around the recommended (`best:`) column.
    let header_row = h_flex()
        .w_full()
        .min_w_0()
        .items_stretch()
        .children((0..col_count).map(|c_idx| {
            let weight = weights.get(c_idx).copied().unwrap_or(1.0);
            let is_label = c_idx == 0;
            let is_best = best_col_idx == Some(c_idx);
            let label = headers.get(c_idx).cloned().unwrap_or_default();

            let inner = if is_label {
                div()
                    .w_full()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .px_2p5()
                    .py_2()
                    .border_b_1()
                    .border_color(border_subtle)
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .text_xs()
                            .line_height(relative(1.4))
                            .text_color(theme.muted_foreground)
                            .child(label),
                    )
            } else {
                div()
                    .w_full()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(if is_best {
                        accent.opacity(0.28)
                    } else {
                        border_subtle
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .flex_wrap()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .min_w_0()
                                    .whitespace_normal()
                                    .text_xs()
                                    .line_height(relative(1.4))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.foreground)
                                    .child(label),
                            )
                            .when(is_best, |this| {
                                this.child(
                                    div()
                                        .flex_none()
                                        .rounded(px(5.0))
                                        .px_1p5()
                                        .py(px(1.0))
                                        .bg(accent.opacity(if theme.is_dark() {
                                            0.22
                                        } else {
                                            0.12
                                        }))
                                        .text_color(accent)
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(suggested_label),
                                )
                            }),
                    )
            };

            flex_column_cell(weight)
                .flex()
                .flex_col()
                .overflow_hidden()
                .when(is_best, |this| {
                    this.rounded_t(px(10.0))
                        .border_t_1()
                        .border_l_1()
                        .border_r_1()
                        .border_color(best_border)
                        .bg(best_bg)
                        .when(card.rows.is_empty(), |cell| {
                            cell.rounded_b(px(10.0)).border_b_1()
                        })
                })
                .child(inner)
        }));

    let body_rows = card.rows.iter().enumerate().map(|(r, row)| {
        let is_last = r + 1 == card.rows.len();
        h_flex()
            .w_full()
            .min_w_0()
            .items_stretch()
            .children((0..col_count).map(|c_idx| {
                let weight = weights.get(c_idx).copied().unwrap_or(1.0);
                let is_label = c_idx == 0;
                let is_best = best_col_idx == Some(c_idx);
                let cell_text = row.get(c_idx).map(String::as_str).unwrap_or("");
                let wins = !is_label
                    && row_winners.get(r).copied().flatten() == Some(c_idx.saturating_sub(1));

                let cell_el: AnyElement = if is_label {
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .text_xs()
                        .line_height(relative(1.45))
                        .text_color(theme.muted_foreground)
                        .child(cell_text.to_string())
                        .into_any_element()
                } else if is_yes_token(cell_text) {
                    Icon::new(IconName::Check)
                        .size(px(14.0))
                        .text_color(theme.success)
                        .into_any_element()
                } else if is_no_token(cell_text) {
                    let shown =
                        if matches!(cell_text.trim(), "×" | "✗" | "✘" | "❌" | "-" | "–" | "—")
                        {
                            "—".to_string()
                        } else {
                            cell_text.to_string()
                        };
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .text_xs()
                        .line_height(relative(1.45))
                        .text_color(theme.muted_foreground)
                        .child(shown)
                        .into_any_element()
                } else {
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .text_xs()
                        .line_height(relative(1.45))
                        .text_color(theme.foreground)
                        .when(wins, |this| this.font_weight(FontWeight::SEMIBOLD))
                        .child(cell_text.to_string())
                        .into_any_element()
                };

                let inner = div()
                    .w_full()
                    .min_w_0()
                    .flex_1()
                    .min_h(px(40.0))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .when(is_label, |this| this.px_2p5().py_2())
                    .when(!is_label, |this| this.px_3().py_2())
                    .when(!is_last, |this| {
                        this.border_b_1().border_color(if is_best {
                            accent.opacity(0.18)
                        } else {
                            border_subtle
                        })
                    })
                    .child(cell_el);

                flex_column_cell(weight)
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .when(is_best, |this| {
                        this.border_l_1()
                            .border_r_1()
                            .border_color(best_border)
                            .bg(best_bg)
                            .when(is_last, |cell| cell.rounded_b(px(10.0)).border_b_1())
                    })
                    .child(inner)
            }))
    });

    let table_body = v_flex()
        .min_w_0()
        .when(col_count <= 4, |this| this.w_full())
        .when(col_count > 4, |this| {
            this.min_w(px((col_count as f32) * 150.0))
        })
        .child(header_row)
        .children(body_rows);

    let table_container: AnyElement = if col_count > 4 {
        div()
            .id(SharedString::from(format!("rc-compare-scroll:{card_key}")))
            .w_full()
            .min_w_0()
            .overflow_x_scroll()
            .child(table_body)
            .into_any_element()
    } else {
        table_body.into_any_element()
    };

    v_flex()
        .w_full()
        .min_w_0()
        .gap_2()
        .child(table_container)
        .when(!card.done && card.rows.len() < 3, |this| {
            this.child(render_wait_rows(3 - card.rows.len(), cx))
        })
        .into_any_element()
}

fn compare_numeric_winner(row: &[String], option_count: usize) -> Option<usize> {
    if option_count < 2 || row.len() < option_count + 1 {
        return None;
    }
    let cells = &row[1..=option_count];
    let mut unit: Option<String> = None;
    let mut values = Vec::with_capacity(option_count);
    for cell in cells {
        let val = parse_numeric_value(cell)?;
        let cell_unit = extract_unit(cell);
        match &unit {
            None => unit = Some(cell_unit),
            Some(existing) if *existing != cell_unit => return None,
            _ => {}
        }
        values.push(val);
    }
    if !less_is_better_unit(unit.as_deref().unwrap_or("")) {
        return None;
    }
    let min_val = values.iter().copied().fold(f64::INFINITY, f64::min);
    let winners: Vec<usize> = values
        .iter()
        .enumerate()
        .filter_map(|(i, &v)| ((v - min_val).abs() < 1e-9).then_some(i))
        .collect();
    match winners.as_slice() {
        [winner] => Some(*winner),
        _ => None,
    }
}

fn render_stats_card(card: &ReplyCard, cx: &App) -> AnyElement {
    let theme = cx.theme();
    if card.rows.is_empty() {
        return render_wait_rows(2, cx);
    }
    let tiles = card.rows.iter().take(4).map(|row| {
        let name = row.first().cloned().unwrap_or_default();
        let value = row.get(1).cloned().unwrap_or_default();
        let change = row.get(2).cloned().unwrap_or_default();
        let change_color = if change.starts_with('+') || change.contains("↑") {
            theme.success
        } else if change.starts_with('-') || change.starts_with('\u{2212}') || change.contains("↓")
        {
            theme.danger
        } else {
            theme.muted_foreground
        };
        v_flex()
            .flex_1()
            .min_w(px(120.0))
            .overflow_hidden()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(card_surface_bg(theme))
            .px_3p5()
            .py_3()
            .gap_1()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(name),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_xl()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.foreground)
                    .truncate()
                    .child(value),
            )
            .when(!change.is_empty(), |this| {
                this.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_xs()
                        .text_color(change_color)
                        .truncate()
                        .child(change),
                )
            })
    });

    h_flex()
        .w_full()
        .flex_wrap()
        .gap_2p5()
        .children(tiles)
        .into_any_element()
}

fn render_chart_card(card: &ReplyCard, card_key: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    if card.rows.is_empty() {
        return render_wait_rows(3, cx);
    }
    let chart_kind = card.setting("kind").unwrap_or("bar").to_ascii_lowercase();
    let unit = card.setting("unit").unwrap_or("");
    let base_col_name = card.setting("base");

    // Check if there are any numeric cells at all; degrade to table otherwise.
    let has_numbers = card.rows.iter().any(|row| {
        row.iter()
            .skip(1)
            .any(|cell| parse_numeric_value(cell).is_some())
    });
    if !has_numbers {
        return render_data_table(card, card_key, cx);
    }

    if matches!(chart_kind.as_str(), "share" | "pie" | "donut") {
        return render_share_chart(card, card_key, unit, cx);
    }
    if chart_kind == "column" {
        return render_column_chart(card, unit, cx);
    }

    // Before / After comparison bars when `base:` matches a header column.
    if let Some(base_name) = base_col_name
        && let Some(headers) = card.headers.as_ref()
        && headers.len() >= 3
        && let Some(base_idx) = headers
            .iter()
            .skip(1)
            .position(|h| h.eq_ignore_ascii_case(base_name))
    {
        let now_idx = if base_idx == 0 { 1 } else { 0 };
        return render_before_after_bars(card, base_idx + 1, now_idx + 1, unit, cx);
    }

    // Horizontal bars (single or multi-series).
    let series_count = card
        .headers
        .as_ref()
        .map(|h| h.len().saturating_sub(1))
        .unwrap_or(1)
        .max(1);
    let max_val = card
        .rows
        .iter()
        .flat_map(|row| row.iter().skip(1).filter_map(|c| parse_numeric_value(c)))
        .fold(0.0f64, |acc, v| acc.max(v.abs()))
        .max(1e-9);
    let palette = chart_series_palette(theme);

    let mut content = v_flex().w_full().gap_2();
    if series_count > 1
        && let Some(headers) = card.headers.as_ref()
    {
        content = content.child(h_flex().flex_wrap().gap_3().mb_1().children(
            headers.iter().skip(1).enumerate().map(|(s, name)| {
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .size(px(8.0))
                            .rounded(px(2.5))
                            .bg(palette[s % palette.len()]),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(name.clone()),
                    )
            }),
        ));
    }

    for row in &card.rows {
        let label = row.first().cloned().unwrap_or_default();
        if series_count == 1 {
            let raw = row.get(1).map(String::as_str).unwrap_or("");
            let val = parse_numeric_value(raw).unwrap_or(0.0).abs();
            let pct = ((val / max_val) as f32).clamp(0.02, 1.0);
            let display = format_chart_value(raw, unit);
            content = content.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_2p5()
                    .h(px(28.0))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .h_full()
                            .rounded(px(6.0))
                            .bg(theme.muted.opacity(0.35))
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left_0()
                                    .w(relative(pct))
                                    .rounded(px(6.0))
                                    .bg(palette[0].opacity(if theme.is_dark() {
                                        0.28
                                    } else {
                                        0.18
                                    })),
                            )
                            .child(
                                div()
                                    .relative()
                                    .px_2p5()
                                    .text_xs()
                                    .text_color(theme.foreground)
                                    .truncate()
                                    .child(label),
                            ),
                    )
                    .child(
                        div()
                            .w(px(76.0))
                            .flex_none()
                            .text_right()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .truncate()
                            .child(display),
                    ),
            );
        } else {
            let bars = (0..series_count).map(|s| {
                let raw = row.get(s + 1).map(String::as_str).unwrap_or("");
                let val = parse_numeric_value(raw).unwrap_or(0.0).abs();
                let pct = ((val / max_val) as f32).clamp(0.02, 1.0);
                let display = format_chart_value(raw, unit);
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .h(px(8.0))
                            .rounded(px(4.0))
                            .bg(theme.muted.opacity(0.3))
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(pct))
                                    .rounded(px(4.0))
                                    .bg(palette[s % palette.len()]),
                            ),
                    )
                    .child(
                        div()
                            .w(px(64.0))
                            .flex_none()
                            .text_right()
                            .text_size(px(11.0))
                            .text_color(theme.muted_foreground)
                            .child(display),
                    )
            });
            content = content.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_3()
                    .py_0p5()
                    .child(
                        div()
                            .w(px(110.0))
                            .flex_none()
                            .text_xs()
                            .text_color(theme.foreground)
                            .truncate()
                            .child(label),
                    )
                    .child(v_flex().flex_1().gap_1().children(bars)),
            );
        }
    }

    content.into_any_element()
}

fn render_before_after_bars(
    card: &ReplyCard,
    base_col: usize,
    now_col: usize,
    unit: &str,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let max_val = card
        .rows
        .iter()
        .flat_map(|row| {
            [
                row.get(base_col).and_then(|c| parse_numeric_value(c)),
                row.get(now_col).and_then(|c| parse_numeric_value(c)),
            ]
        })
        .flatten()
        .fold(0.0f64, |acc, v| acc.max(v.abs()))
        .max(1e-9);
    let accent = theme.info;

    let rows = card.rows.iter().map(|row| {
        let label = row.first().cloned().unwrap_or_default();
        let was_raw = row.get(base_col).map(String::as_str).unwrap_or("");
        let now_raw = row.get(now_col).map(String::as_str).unwrap_or("");
        let was_val = parse_numeric_value(was_raw).unwrap_or(0.0).abs();
        let now_val = parse_numeric_value(now_raw).unwrap_or(0.0).abs();
        let was_pct = ((was_val / max_val) as f32).clamp(0.02, 1.0);
        let now_pct = ((now_val / max_val) as f32).clamp(0.02, 1.0);

        h_flex()
            .w_full()
            .items_center()
            .gap_3()
            .h(px(30.0))
            .child(
                div()
                    .w(px(110.0))
                    .flex_none()
                    .text_xs()
                    .text_color(theme.foreground)
                    .truncate()
                    .child(label),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .h(px(16.0))
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left_0()
                            .w(relative(was_pct))
                            .rounded(px(4.0))
                            .bg(theme.muted_foreground.opacity(0.22)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(4.0))
                            .bottom(px(4.0))
                            .left_0()
                            .w(relative(now_pct))
                            .rounded(px(4.0))
                            .bg(accent),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format_chart_value(was_raw, unit)),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.foreground)
                    .child(format_chart_value(now_raw, unit)),
            )
    });

    v_flex()
        .w_full()
        .gap_1p5()
        .children(rows)
        .into_any_element()
}

fn render_column_chart(card: &ReplyCard, unit: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let max_val = card
        .rows
        .iter()
        .filter_map(|row| row.get(1).and_then(|c| parse_numeric_value(c)))
        .fold(0.0f64, |acc, v| acc.max(v.abs()))
        .max(1e-9);
    let accent = theme.info;
    let max_bar_h = 112.0f32;

    let cols = card.rows.iter().map(|row| {
        let label = row.first().cloned().unwrap_or_default();
        let raw = row.get(1).map(String::as_str).unwrap_or("");
        let val = parse_numeric_value(raw).unwrap_or(0.0).abs();
        let bar_h = (((val / max_val) as f32) * max_bar_h).clamp(4.0, max_bar_h);
        v_flex()
            .flex_1()
            .min_w(px(44.0))
            .items_center()
            .gap_1()
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(format_chart_value(raw, unit)),
            )
            .child(
                div()
                    .w_full()
                    .h(px(max_bar_h))
                    .flex()
                    .items_end()
                    .justify_center()
                    .child(
                        div()
                            .w(px(28.0))
                            .max_w_full()
                            .h(px(bar_h))
                            .rounded_t(px(5.0))
                            .bg(accent.opacity(0.85)),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .text_center()
                    .text_size(px(11.0))
                    .text_color(theme.foreground)
                    .truncate()
                    .child(label),
            )
    });

    h_flex()
        .w_full()
        .items_end()
        .gap_2()
        .pt_1()
        .children(cols)
        .into_any_element()
}

fn render_share_chart(card: &ReplyCard, card_key: &str, unit: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let palette = chart_series_palette(theme);
    let parsed: Vec<(String, String, f64)> = card
        .rows
        .iter()
        .filter_map(|row| {
            let label = row.first()?.clone();
            let raw = row.get(1)?.clone();
            let val = parse_numeric_value(&raw)?.abs();
            Some((label, raw, val))
        })
        .collect();
    let total: f64 = parsed.iter().map(|(_, _, v)| *v).sum();
    if total <= 0.0 {
        return render_data_table(card, card_key, cx);
    }

    let bar = h_flex()
        .w_full()
        .h(px(26.0))
        .gap(px(2.0))
        .rounded(px(7.0))
        .overflow_hidden()
        .children(parsed.iter().enumerate().map(|(i, (_, _, val))| {
            let share = (*val / total) as f32;
            div()
                .h_full()
                .w(relative(share.max(0.01)))
                .bg(palette[i % palette.len()])
        }));

    let legend = v_flex()
        .w_full()
        .gap_1()
        .children(parsed.iter().enumerate().map(|(i, (label, raw, val))| {
            let pct = (*val / total) * 100.0;
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .min_w_0()
                        .flex_1()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .size(px(8.0))
                                .flex_none()
                                .rounded(px(2.5))
                                .bg(palette[i % palette.len()]),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(theme.foreground)
                                .child(label.clone()),
                        ),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format_chart_value(raw, unit)),
                        )
                        .child(
                            div()
                                .w(px(40.0))
                                .text_right()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.foreground)
                                .child(format!("{pct:.0}%")),
                        ),
                )
        }));

    v_flex()
        .w_full()
        .gap_3()
        .child(bar)
        .child(legend)
        .into_any_element()
}

fn chart_series_palette(theme: &gpui_component::Theme) -> [Hsla; 4] {
    [theme.info, theme.success, theme.warning, theme.magenta]
}

fn format_chart_value(raw: &str, unit: &str) -> String {
    let trimmed = raw.trim();
    if unit.is_empty() || trimmed.ends_with(unit) || !extract_unit(trimmed).is_empty() {
        trimmed.to_string()
    } else if unit == "%" {
        format!("{trimmed}%")
    } else {
        format!("{trimmed} {unit}")
    }
}

fn render_usage_card(card: &ReplyCard, cx: &App) -> AnyElement {
    let theme = cx.theme();
    if card.rows.is_empty() {
        return render_wait_rows(2, cx);
    }
    let rows = card.rows.iter().map(|row| {
        let what = row.first().cloned().unwrap_or_default();
        let used_str = row.get(1).cloned().unwrap_or_default();
        let limit_str = row.get(2).cloned().unwrap_or_default();
        let note = row.get(3).cloned().unwrap_or_default();
        let used = parse_numeric_value(&used_str).unwrap_or(0.0).max(0.0);
        let limit = parse_numeric_value(&limit_str).unwrap_or(100.0).max(1e-9);
        let frac = (used / limit).clamp(0.0, 1.0) as f32;
        let fill = if frac >= 0.9 {
            theme.danger
        } else if frac >= 0.75 {
            theme.warning
        } else {
            theme.info
        };

        v_flex()
            .w_full()
            .gap_1()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child(what),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("{used_str} / {limit_str}")),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(7.0))
                    .rounded_full()
                    .bg(theme.muted.opacity(0.45))
                    .overflow_hidden()
                    .child(div().h_full().w(relative(frac)).rounded_full().bg(fill)),
            )
            .when(!note.is_empty(), |this| {
                this.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.muted_foreground)
                        .child(note),
                )
            })
    });

    v_flex().w_full().gap_3().children(rows).into_any_element()
}

fn render_checks_card(card: &ReplyCard, cx: &App) -> AnyElement {
    render_state_list_card(card, cx)
}

fn render_steps_card(card: &ReplyCard, cx: &App) -> AnyElement {
    render_state_list_card(card, cx)
}

fn render_state_list_card(card: &ReplyCard, cx: &App) -> AnyElement {
    let theme = cx.theme();
    if card.rows.is_empty() {
        return render_wait_rows(3, cx);
    }
    let rows = card.rows.iter().enumerate().map(|(idx, row)| {
        let name = row.first().cloned().unwrap_or_default();
        let state_raw = row.get(1).map(String::as_str).unwrap_or("");
        let detail = row.get(2).cloned().unwrap_or_default();
        let state = classify_state_token(state_raw);
        let is_last = idx + 1 == card.rows.len();

        h_flex()
            .w_full()
            .items_start()
            .justify_between()
            .gap_3()
            .py_1p5()
            .when(!is_last, |this| {
                this.border_b_1().border_color(theme.border.opacity(0.45))
            })
            .child(
                h_flex()
                    .min_w_0()
                    .flex_1()
                    .items_start()
                    .gap_2()
                    .child(div().pt(px(2.0)).child(render_state_badge_icon(state, cx)))
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .gap_0p5()
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .whitespace_normal()
                                    .text_xs()
                                    .line_height(relative(1.45))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(name),
                            )
                            .when(!detail.is_empty(), |this| {
                                this.child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .whitespace_normal()
                                        .text_xs()
                                        .line_height(relative(1.45))
                                        .text_color(theme.muted_foreground)
                                        .child(detail),
                                )
                            }),
                    ),
            )
            .when(!state_raw.is_empty(), |this| {
                let color = state_color(state, theme);
                this.child(
                    div()
                        .flex_none()
                        .rounded(px(5.0))
                        .px_1p5()
                        .py(px(1.0))
                        .bg(color.opacity(0.12))
                        .text_color(color)
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .child(state_raw.to_string()),
                )
            })
    });

    v_flex().w_full().children(rows).into_any_element()
}

fn render_points_card(card: &ReplyCard, cx: &App) -> AnyElement {
    let theme = cx.theme();
    if card.rows.is_empty() {
        return render_wait_rows(3, cx);
    }
    let rows = card.rows.iter().enumerate().map(|(idx, row)| {
        let point = row.first().cloned().unwrap_or_default();
        let why = row.get(1).cloned().unwrap_or_default();
        let figure = row.get(2).cloned().unwrap_or_default();
        let is_last = idx + 1 == card.rows.len();

        h_flex()
            .w_full()
            .items_start()
            .justify_between()
            .gap_3()
            .py_2()
            .when(!is_last, |this| {
                this.border_b_1().border_color(theme.border.opacity(0.45))
            })
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .gap_0p5()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .text_xs()
                            .line_height(relative(1.45))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.foreground)
                            .child(point),
                    )
                    .when(!why.is_empty(), |this| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .line_height(relative(1.45))
                                .text_color(theme.muted_foreground)
                                .child(why),
                        )
                    }),
            )
            .when(!figure.is_empty(), |this| {
                this.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.info)
                        .child(figure),
                )
            })
    });

    v_flex().w_full().children(rows).into_any_element()
}

fn render_facts_card(card: &ReplyCard, cx: &App) -> AnyElement {
    let theme = cx.theme();
    if card.rows.is_empty() {
        return render_wait_rows(3, cx);
    }
    let rows = card.rows.iter().enumerate().map(|(idx, row)| {
        let key = row.first().cloned().unwrap_or_default();
        let val = row.get(1).cloned().unwrap_or_default();
        let is_last = idx + 1 == card.rows.len();
        h_flex()
            .w_full()
            .min_w_0()
            .items_start()
            .justify_between()
            .gap_4()
            .py_1p5()
            .when(!is_last, |this| {
                this.border_b_1().border_color(theme.border.opacity(0.45))
            })
            .child(
                div()
                    .w(px(140.0))
                    .flex_none()
                    .overflow_hidden()
                    .whitespace_normal()
                    .text_xs()
                    .line_height(relative(1.45))
                    .text_color(theme.muted_foreground)
                    .child(key),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_normal()
                    .text_xs()
                    .line_height(relative(1.45))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .child(val),
            )
    });

    v_flex().w_full().children(rows).into_any_element()
}

fn render_links_card(
    card: &ReplyCard,
    callbacks: Option<&ReplyCardCallbacks>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    if card.rows.is_empty() {
        return render_wait_rows(2, cx);
    }
    let rows = card.rows.iter().enumerate().map(|(idx, row)| {
        let name = row.first().cloned().unwrap_or_default();
        let url = row.get(1).cloned().unwrap_or_default();
        let state = row.get(2).cloned().unwrap_or_default();
        let note = row.get(3).cloned().unwrap_or_default();
        let is_last = idx + 1 == card.rows.len();
        let open_cb = callbacks.map(|cb| cb.open_link.clone());
        let click_url = url.clone();

        h_flex()
            .id(SharedString::from(format!("rc-link:{idx}:{name}")))
            .w_full()
            .items_center()
            .justify_between()
            .gap_3()
            .py_1p5()
            .px_1p5()
            .rounded_md()
            .when(!is_last, |this| {
                this.border_b_1().border_color(theme.border.opacity(0.45))
            })
            .when(!click_url.is_empty() && open_cb.is_some(), |this| {
                let hover_bg = theme.accent.opacity(0.5);
                this.cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(move |_, window, cx| {
                        if let Some(cb) = open_cb.as_ref() {
                            cb(click_url.clone(), window, cx);
                        }
                    })
            })
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Icon::new(IconName::ExternalLink)
                                    .size(px(12.0))
                                    .text_color(theme.link),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(name),
                            ),
                    )
                    .when(!note.is_empty(), |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .truncate()
                                .child(note),
                        )
                    }),
            )
            .when(!state.is_empty(), |this| {
                let color = state_color(classify_state_token(&state), theme);
                this.child(
                    div()
                        .flex_none()
                        .rounded(px(5.0))
                        .px_1p5()
                        .py(px(1.0))
                        .bg(color.opacity(0.12))
                        .text_color(color)
                        .text_size(px(11.0))
                        .child(state),
                )
            })
    });

    v_flex().w_full().children(rows).into_any_element()
}

fn render_files_card(
    card: &ReplyCard,
    callbacks: Option<&ReplyCardCallbacks>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    if card.rows.is_empty() {
        return render_wait_rows(3, cx);
    }
    let rows = card.rows.iter().enumerate().map(|(idx, row)| {
        let path = row.first().cloned().unwrap_or_default();
        let diff_raw = row.get(1).cloned().unwrap_or_default();
        let note = row.get(2).cloned().unwrap_or_default();
        let (added, removed) = parse_file_diff_counts(&diff_raw);
        let kind = file_icon_descriptor(&path, FileEntryKind::File).kind;
        let open_cb = callbacks.map(|cb| cb.open_file.clone());
        let click_path = path.clone();
        let is_last = idx + 1 == card.rows.len();

        h_flex()
            .id(SharedString::from(format!("rc-file:{idx}:{path}")))
            .w_full()
            .items_center()
            .justify_between()
            .gap_3()
            .py_1p5()
            .px_1p5()
            .rounded_md()
            .when(!is_last, |this| {
                this.border_b_1().border_color(theme.border.opacity(0.45))
            })
            .when(!click_path.is_empty() && open_cb.is_some(), |this| {
                let hover_bg = theme.accent.opacity(0.5);
                this.cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(move |_, window, cx| {
                        if let Some(cb) = open_cb.as_ref() {
                            cb(click_path.clone(), window, cx);
                        }
                    })
            })
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(file_icon(kind, cx).size(px(14.0)))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(theme.mono_font_family.clone())
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(path),
                            ),
                    )
                    .when(!note.is_empty(), |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .truncate()
                                .child(note),
                        )
                    }),
            )
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    .font_family(theme.mono_font_family.clone())
                    .text_xs()
                    .when_some(added, |this, n| {
                        this.child(div().text_color(theme.success).child(format!("+{n}")))
                    })
                    .when_some(removed, |this, n| {
                        this.child(div().text_color(theme.danger).child(format!("\u{2212}{n}")))
                    }),
            )
    });

    v_flex().w_full().children(rows).into_any_element()
}

fn render_timeline_card(card: &ReplyCard, cx: &App) -> AnyElement {
    let theme = cx.theme();
    if card.rows.is_empty() {
        return render_wait_rows(3, cx);
    }
    let rows = card.rows.iter().enumerate().map(|(idx, row)| {
        let time = row.first().cloned().unwrap_or_default();
        let what = row.get(1).cloned().unwrap_or_default();
        let detail = row.get(2).cloned().unwrap_or_default();
        let state = row
            .get(3)
            .map(|s| classify_state_token(s))
            .unwrap_or(ReplyCardState::Pending);
        let dot_color = state_color(state, theme);
        let is_last = idx + 1 == card.rows.len();

        h_flex()
            .w_full()
            .items_start()
            .gap_3()
            .child(
                div()
                    .w(px(86.0))
                    .flex_none()
                    .pt(px(2.0))
                    .font_family(theme.mono_font_family.clone())
                    .text_size(px(11.0))
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(time),
            )
            .child(
                v_flex()
                    .items_center()
                    .flex_none()
                    .pt(px(5.0))
                    .child(div().size(px(8.0)).rounded_full().bg(dot_color))
                    .when(!is_last, |this| {
                        this.child(
                            div()
                                .w(px(1.5))
                                .min_h(px(22.0))
                                .mt_1()
                                .bg(theme.border.opacity(0.8)),
                        )
                    }),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .pb_2p5()
                    .gap_0p5()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child(what),
                    )
                    .when(!detail.is_empty(), |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(detail),
                        )
                    }),
            )
    });

    v_flex().w_full().children(rows).into_any_element()
}

fn render_code_card(card: &ReplyCard, card_key: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let raw = card.raw_body.as_deref().unwrap_or("").trim_end();
    let lang = card
        .setting("lang")
        .or_else(|| card.setting("language"))
        .or_else(|| {
            card.setting("file")
                .map(crate::code_workbench::language_for_path)
        })
        .unwrap_or("text");

    let code_lines: Vec<&str> = raw.lines().collect();
    let mut highlighter = SyntaxHighlighter::new(lang);
    let rope = Rope::from(raw);
    highlighter.update(None, &rope, Some(Duration::from_millis(25)));
    let doc_styles = highlighter.styles(&(0..raw.len()), &*theme.highlight_theme);

    let mut offset = 0usize;
    let mut line_rows = Vec::with_capacity(code_lines.len());
    for (idx, line) in code_lines.iter().enumerate() {
        let start = offset;
        let end = start + line.len();
        offset = end + 1;
        let mut line_hl: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
        for (range, style) in &doc_styles {
            if *style == HighlightStyle::default() || range.end <= start || range.start >= end {
                continue;
            }
            let s = range.start.max(start) - start;
            let e = range.end.min(end) - start;
            if e > s && line.is_char_boundary(s) && line.is_char_boundary(e) {
                line_hl.push((s..e, *style));
            }
        }
        let text = if line.is_empty() {
            " ".to_string()
        } else {
            (*line).to_string()
        };
        let styled = if line_hl.is_empty() {
            StyledText::new(text)
        } else {
            StyledText::new(text).with_highlights(line_hl)
        };
        line_rows.push(
            h_flex()
                .w_full()
                .gap_3()
                .child(
                    div()
                        .w(px(26.0))
                        .flex_none()
                        .text_right()
                        .font_family(theme.mono_font_family.clone())
                        .text_size(px(11.0))
                        .text_color(theme.muted_foreground.opacity(0.65))
                        .child((idx + 1).to_string()),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .whitespace_nowrap()
                        .font_family(theme.mono_font_family.clone())
                        .text_size(px(12.0))
                        .text_color(theme.foreground)
                        .child(styled),
                ),
        );
    }

    let mut out = v_flex().w_full().min_w_0().gap_2p5().child(
        div()
            .id(SharedString::from(format!("rc-code-scroll:{card_key}")))
            .w_full()
            .min_w_0()
            .overflow_x_scroll()
            .rounded_md()
            .bg(theme.muted.opacity(0.4))
            .px_3()
            .py_2p5()
            .child(v_flex().gap_0p5().children(line_rows)),
    );

    if !card.rows.is_empty() {
        out = out.child(
            v_flex()
                .w_full()
                .gap_1p5()
                .children(card.rows.iter().map(|row| {
                    let mark = row.first().cloned().unwrap_or_default();
                    let note = row.get(1).cloned().unwrap_or_default();
                    h_flex()
                        .items_start()
                        .gap_2()
                        .child(
                            div()
                                .flex_none()
                                .rounded(px(4.0))
                                .px_1p5()
                                .py(px(1.0))
                                .bg(theme.info.opacity(0.14))
                                .text_color(theme.info)
                                .font_family(theme.mono_font_family.clone())
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .child(mark),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .text_xs()
                                .text_color(theme.foreground)
                                .child(note),
                        )
                })),
        );
    }
    out.into_any_element()
}

fn render_todo_card(
    card: &ReplyCard,
    card_key: &str,
    memory: &ReplyCardMemory,
    locale: ResolvedLocale,
    callbacks: Option<&ReplyCardCallbacks>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    if card.rows.is_empty() {
        return render_wait_rows(2, cx);
    }
    let rows = card.rows.iter().enumerate().map(|(idx, row)| {
        let what = row.first().cloned().unwrap_or_default();
        let how = row.get(1).cloned().unwrap_or_default();
        let ticked = memory.ticked_todos.contains(&idx);
        let key_clone = card_key.to_string();
        let cb_clone = callbacks.cloned();
        let command = how
            .trim()
            .strip_prefix('$')
            .map(str::trim)
            .filter(|cmd| !cmd.is_empty())
            .map(str::to_string);

        h_flex()
            .id(SharedString::from(format!("rc-todo:{card_key}:{idx}")))
            .w_full()
            .items_start()
            .justify_between()
            .gap_2p5()
            .py_1p5()
            .child(
                h_flex()
                    .id(SharedString::from(format!(
                        "rc-todo-toggle:{card_key}:{idx}"
                    )))
                    .min_w_0()
                    .flex_1()
                    .items_start()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        if let Some(cb) = cb_clone.as_ref() {
                            (cb.mutate_memory)(
                                key_clone.clone(),
                                Box::new(move |mem| {
                                    if !mem.ticked_todos.remove(&idx) {
                                        mem.ticked_todos.insert(idx);
                                    }
                                }),
                                cx,
                            );
                        }
                    })
                    .child(
                        div()
                            .size(px(16.0))
                            .mt(px(1.0))
                            .flex_none()
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(if ticked { theme.success } else { theme.border })
                            .bg(if ticked {
                                theme.success.opacity(0.18)
                            } else {
                                theme.background
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(ticked, |this| {
                                this.child(
                                    Icon::new(IconName::Check)
                                        .size(px(11.0))
                                        .text_color(theme.success),
                                )
                            }),
                    )
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if ticked {
                                        theme.muted_foreground
                                    } else {
                                        theme.foreground
                                    })
                                    .child(what),
                            )
                            .when(!how.is_empty() && command.is_none(), |this| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(how.clone()),
                                )
                            }),
                    ),
            )
            .when_some(command, |this, cmd| {
                let copy_val = cmd.clone();
                this.child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .rounded(px(6.0))
                        .bg(theme.muted.opacity(0.55))
                        .px_2()
                        .py_0p5()
                        .child(
                            div()
                                .max_w(px(220.0))
                                .truncate()
                                .font_family(theme.mono_font_family.clone())
                                .text_size(px(11.0))
                                .text_color(theme.foreground)
                                .child(cmd),
                        )
                        .child(
                            Clipboard::new(SharedString::from(format!(
                                "rc-todo-copy:{card_key}:{idx}"
                            )))
                            .xsmall()
                            .value(copy_val)
                            .tooltip(locale::text_for(
                                locale,
                                "Copy command",
                                "复制命令",
                                "複製指令",
                            )),
                        ),
                )
            })
    });

    v_flex().w_full().children(rows).into_any_element()
}

fn render_draft_card(
    card: &ReplyCard,
    card_key: &str,
    locale: ResolvedLocale,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let body = card.raw_body.as_deref().unwrap_or("").trim().to_string();
    let copy_text = body.clone();

    v_flex()
        .w_full()
        .gap_2()
        .when_some(card.setting("to"), |this, to| {
            this.child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(locale::text_for(locale, "To:", "收件人：", "收件人：")),
                    )
                    .child(div().text_color(theme.foreground).child(to.to_string())),
            )
        })
        .when_some(card.setting("subject"), |this, subject| {
            this.child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(locale::text_for(locale, "Subject:", "主题：", "主旨：")),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child(subject.to_string()),
                    ),
            )
        })
        .child(
            div()
                .w_full()
                .rounded_md()
                .border_1()
                .border_color(theme.border.opacity(0.6))
                .bg(theme.muted.opacity(0.3))
                .p_3()
                .text_xs()
                .text_color(theme.foreground)
                .child(body),
        )
        .child(
            h_flex().w_full().justify_end().child(
                Button::new(SharedString::from(format!("rc-draft-copy:{card_key}")))
                    .xsmall()
                    .outline()
                    .icon(IconName::Copy)
                    .label(locale::text_for(
                        locale,
                        "Copy text",
                        "复制正文",
                        "複製內文",
                    ))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                    }),
            ),
        )
        .into_any_element()
}

fn render_choice_card(
    card: &ReplyCard,
    card_key: &str,
    memory: &ReplyCardMemory,
    locale: ResolvedLocale,
    callbacks: Option<&ReplyCardCallbacks>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    if card.rows.is_empty() {
        return render_wait_rows(2, cx);
    }
    let best = card.setting("best").unwrap_or("");
    let suggested_label = locale::text_for(locale, "Suggested", "建议", "建議");
    let already_sent = memory.sent_answer.is_some();

    let items = card.rows.iter().enumerate().map(|(idx, row)| {
        let option = row.first().cloned().unwrap_or_default();
        let why = row.get(1).cloned().unwrap_or_default();
        let cost = row.get(2).cloned().unwrap_or_default();
        let is_best = !best.is_empty() && option.trim() == best.trim();
        let chosen = memory.sent_answer.as_deref() == Some(option.as_str());
        let accent = theme.info;
        let cb_clone = callbacks.cloned();
        let key_clone = card_key.to_string();
        let reply_text = option.clone();

        h_flex()
            .id(SharedString::from(format!("rc-choice:{card_key}:{idx}")))
            .w_full()
            .items_center()
            .justify_between()
            .gap_3()
            .rounded(px(9.0))
            .border_1()
            .border_color(if chosen || is_best {
                accent.opacity(0.6)
            } else {
                theme.border
            })
            .bg(if chosen || is_best {
                accent.opacity(if theme.is_dark() { 0.10 } else { 0.05 })
            } else {
                theme.background
            })
            .px_3()
            .py_2p5()
            .when(!already_sent && callbacks.is_some(), |this| {
                let hover_bg = accent.opacity(if theme.is_dark() { 0.16 } else { 0.09 });
                this.cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(move |_, window, cx| {
                        if let Some(cb) = cb_clone.as_ref() {
                            let chosen_text = reply_text.clone();
                            (cb.mutate_memory)(
                                key_clone.clone(),
                                Box::new(move |mem| {
                                    mem.sent_answer = Some(chosen_text);
                                    mem.expanded_after_settled = false;
                                }),
                                cx,
                            );
                            (cb.send_reply)(reply_text.clone(), window, cx);
                        }
                    })
            })
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .flex_wrap()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .min_w_0()
                                    .whitespace_normal()
                                    .text_xs()
                                    .line_height(relative(1.45))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.foreground)
                                    .child(option),
                            )
                            .when(is_best, |this| {
                                this.child(
                                    div()
                                        .flex_none()
                                        .rounded(px(5.0))
                                        .px_1p5()
                                        .py(px(1.0))
                                        .bg(accent.opacity(0.16))
                                        .text_color(accent)
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(suggested_label),
                                )
                            }),
                    )
                    .when(!why.is_empty(), |this| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .line_height(relative(1.45))
                                .text_color(theme.muted_foreground)
                                .child(why),
                        )
                    }),
            )
            .when(!cost.is_empty(), |this| {
                this.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(cost),
                )
            })
    });

    v_flex().w_full().gap_2().children(items).into_any_element()
}

fn render_ask_card(
    card: &ReplyCard,
    card_key: &str,
    memory: &ReplyCardMemory,
    locale: ResolvedLocale,
    callbacks: Option<&ReplyCardCallbacks>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    if card.rows.is_empty() {
        return render_wait_rows(2, cx);
    }
    let already_sent = memory.sent_answer.is_some();
    let accent = theme.info;

    let mut effective_answers = Vec::with_capacity(card.rows.len());
    let mut question_views = Vec::with_capacity(card.rows.len());
    for (q_idx, row) in card.rows.iter().enumerate() {
        let question = row.first().cloned().unwrap_or_default();
        let options = split_option_list(row.get(1).map(String::as_str).unwrap_or(""));
        let suggested = row
            .get(2)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let selected = memory
            .ask_selections
            .get(&q_idx)
            .cloned()
            .or_else(|| suggested.clone())
            .or_else(|| options.first().cloned())
            .unwrap_or_default();
        effective_answers.push((question.clone(), selected.clone()));

        let pills = options.into_iter().enumerate().map(|(o_idx, opt)| {
            let is_selected = opt == selected;
            let key_clone = card_key.to_string();
            let cb_clone = callbacks.cloned();
            let opt_val = opt.clone();
            div()
                .id(SharedString::from(format!(
                    "rc-ask-opt:{card_key}:{q_idx}:{o_idx}"
                )))
                .rounded(px(7.0))
                .border_1()
                .border_color(if is_selected { accent } else { theme.border })
                .bg(if is_selected {
                    accent.opacity(if theme.is_dark() { 0.22 } else { 0.12 })
                } else {
                    theme.background
                })
                .px_2p5()
                .py_1()
                .text_xs()
                .font_weight(if is_selected {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if is_selected {
                    accent
                } else {
                    theme.foreground
                })
                .when(!already_sent && callbacks.is_some(), |this| {
                    this.cursor_pointer().on_click(move |_, _, cx| {
                        if let Some(cb) = cb_clone.as_ref() {
                            let val = opt_val.clone();
                            (cb.mutate_memory)(
                                key_clone.clone(),
                                Box::new(move |mem| {
                                    mem.ask_selections.insert(q_idx, val);
                                }),
                                cx,
                            );
                        }
                    })
                })
                .child(opt)
        });

        question_views.push(
            v_flex()
                .w_full()
                .gap_1p5()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(question),
                )
                .child(h_flex().flex_wrap().gap_1p5().children(pills)),
        );
    }

    let summary_text = effective_answers
        .iter()
        .map(|(q, a)| format!("{q}: {a}"))
        .collect::<Vec<_>>()
        .join("\n");
    let compact_summary = effective_answers
        .iter()
        .map(|(_, a)| a.as_str())
        .collect::<Vec<_>>()
        .join(" · ");
    let submit_key = card_key.to_string();
    let submit_cb = callbacks.cloned();

    v_flex()
        .w_full()
        .gap_3()
        .children(question_views)
        .when(!already_sent && callbacks.is_some(), |this| {
            this.child(
                h_flex().w_full().justify_end().pt_1().child(
                    Button::new(SharedString::from(format!("rc-ask-submit:{card_key}")))
                        .small()
                        .primary()
                        .label(locale::text_for(
                            locale,
                            "Send answers",
                            "发送选择",
                            "傳送選擇",
                        ))
                        .on_click(move |_, window, cx| {
                            if let Some(cb) = submit_cb.as_ref() {
                                let settled = compact_summary.clone();
                                (cb.mutate_memory)(
                                    submit_key.clone(),
                                    Box::new(move |mem| {
                                        mem.sent_answer = Some(settled);
                                        mem.expanded_after_settled = false;
                                    }),
                                    cx,
                                );
                                (cb.send_reply)(summary_text.clone(), window, cx);
                            }
                        }),
                ),
            )
        })
        .into_any_element()
}

fn render_form_card(
    card: &ReplyCard,
    card_key: &str,
    memory: &ReplyCardMemory,
    locale: ResolvedLocale,
    callbacks: Option<&ReplyCardCallbacks>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    if card.rows.is_empty() {
        return render_wait_rows(2, cx);
    }
    let already_sent = memory.sent_answer.is_some();
    let summary_lines: Vec<String> = card
        .rows
        .iter()
        .map(|row| {
            let name = row.first().cloned().unwrap_or_default();
            let val = row.get(1).cloned().unwrap_or_default();
            let unit = row.get(2).cloned().unwrap_or_default();
            if unit.is_empty() {
                format!("{name}: {val}")
            } else {
                format!("{name}: {val} {unit}")
            }
        })
        .collect();
    let send_text = summary_lines.join("\n");
    let compact = summary_lines.join(" · ");
    let submit_key = card_key.to_string();
    let submit_cb = callbacks.cloned();

    v_flex()
        .w_full()
        .gap_2()
        .children(card.rows.iter().map(|row| {
            let name = row.first().cloned().unwrap_or_default();
            let val = row.get(1).cloned().unwrap_or_default();
            let unit = row.get(2).cloned().unwrap_or_default();
            h_flex()
                .w_full()
                .min_w_0()
                .items_start()
                .justify_between()
                .gap_3()
                .py_1()
                .border_b_1()
                .border_color(theme.border.opacity(0.45))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .whitespace_normal()
                        .text_xs()
                        .line_height(relative(1.45))
                        .text_color(theme.muted_foreground)
                        .child(name),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.foreground)
                                .child(val),
                        )
                        .when(!unit.is_empty(), |this| {
                            this.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(unit),
                            )
                        }),
                )
        }))
        .when(!already_sent && callbacks.is_some(), |this| {
            this.child(
                h_flex().w_full().justify_end().pt_1().child(
                    Button::new(SharedString::from(format!("rc-form-submit:{card_key}")))
                        .small()
                        .primary()
                        .label(card.setting("submit").unwrap_or_else(|| {
                            locale::text_for(locale, "Confirm", "确认参数", "確認參數")
                        }))
                        .on_click(move |_, window, cx| {
                            if let Some(cb) = submit_cb.as_ref() {
                                let settled = compact.clone();
                                (cb.mutate_memory)(
                                    submit_key.clone(),
                                    Box::new(move |mem| {
                                        mem.sent_answer = Some(settled);
                                        mem.expanded_after_settled = false;
                                    }),
                                    cx,
                                );
                                (cb.send_reply)(send_text.clone(), window, cx);
                            }
                        }),
                ),
            )
        })
        .into_any_element()
}

fn render_gallery_card(
    card: &ReplyCard,
    callbacks: Option<&ReplyCardCallbacks>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    if card.rows.is_empty() {
        return render_wait_rows(2, cx);
    }
    let items = card.rows.iter().enumerate().map(|(idx, row)| {
        let file = row.first().cloned().unwrap_or_default();
        let caption = row.get(1).cloned().unwrap_or_default();
        let open_cb = callbacks.map(|cb| cb.open_file.clone());
        let click_path = file.clone();

        v_flex()
            .id(SharedString::from(format!("rc-gallery:{idx}:{file}")))
            .flex_1()
            .min_w(px(160.0))
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted.opacity(0.25))
            .p_2p5()
            .gap_1()
            .when(!click_path.is_empty() && open_cb.is_some(), |this| {
                this.cursor_pointer().on_click(move |_, window, cx| {
                    if let Some(cb) = open_cb.as_ref() {
                        cb(click_path.clone(), window, cx);
                    }
                })
            })
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        Icon::new(IconName::File)
                            .size(px(14.0))
                            .text_color(theme.info),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child(file),
                    ),
            )
            .when(!caption.is_empty(), |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(caption),
                )
            })
    });

    h_flex()
        .w_full()
        .flex_wrap()
        .gap_2()
        .children(items)
        .into_any_element()
}

fn render_app_card(
    card: &ReplyCard,
    card_key: &str,
    locale: ResolvedLocale,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let html = card.raw_body.as_deref().unwrap_or("").trim().to_string();
    let copy_html = html.clone();
    let preview_lines: String = html.lines().take(12).collect::<Vec<_>>().join("\n");

    v_flex()
        .w_full()
        .gap_2()
        .child(
            div()
                .w_full()
                .rounded_md()
                .bg(theme.muted.opacity(0.35))
                .p_3()
                .font_family(theme.mono_font_family.clone())
                .text_size(px(11.5))
                .text_color(theme.muted_foreground)
                .child(if preview_lines.is_empty() {
                    "<html>...</html>".to_string()
                } else {
                    preview_lines
                }),
        )
        .child(
            h_flex().w_full().justify_end().child(
                Button::new(SharedString::from(format!("rc-app-copy:{card_key}")))
                    .xsmall()
                    .outline()
                    .icon(IconName::Copy)
                    .label(locale::text_for(
                        locale,
                        "Copy HTML",
                        "复制 HTML",
                        "複製 HTML",
                    ))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_html.clone()));
                    }),
            ),
        )
        .into_any_element()
}

fn render_data_table(card: &ReplyCard, card_key: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let Some(headers) = card.headers.as_ref().filter(|h| !h.is_empty()) else {
        if card.rows.is_empty() {
            return render_wait_rows(3, cx);
        }
        return v_flex()
            .w_full()
            .min_w_0()
            .gap_1()
            .children(card.rows.iter().map(|row| {
                div()
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
                    .text_xs()
                    .line_height(relative(1.45))
                    .text_color(theme.foreground)
                    .child(row.join(" · "))
            }))
            .into_any_element();
    };
    let cols = headers
        .len()
        .max(card.rows.iter().map(Vec::len).max().unwrap_or(0));
    let weights = reply_card_column_weights(headers, &card.rows, cols);

    let header_row = h_flex()
        .w_full()
        .min_w_0()
        .items_stretch()
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.table_head)
        .children((0..cols).map(|c| {
            let weight = weights.get(c).copied().unwrap_or(1.0);
            flex_column_cell(weight)
                .flex()
                .flex_col()
                .justify_center()
                .overflow_hidden()
                .px_2p5()
                .py_2()
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .text_xs()
                        .line_height(relative(1.4))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.table_head_foreground)
                        .child(headers.get(c).cloned().unwrap_or_default()),
                )
        }));

    let body_rows = card.rows.iter().enumerate().map(|(r, row)| {
        let is_last = r + 1 == card.rows.len();
        h_flex()
            .w_full()
            .min_w_0()
            .items_stretch()
            .when(!is_last, |this| {
                this.border_b_1().border_color(theme.border.opacity(0.55))
            })
            .hover(|s| s.bg(theme.table_hover))
            .children((0..cols).map(|c| {
                let weight = weights.get(c).copied().unwrap_or(1.0);
                flex_column_cell(weight)
                    .flex()
                    .flex_col()
                    .justify_center()
                    .overflow_hidden()
                    .px_2p5()
                    .py_2()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .text_xs()
                            .line_height(relative(1.45))
                            .text_color(theme.foreground)
                            .child(row.get(c).cloned().unwrap_or_default()),
                    )
            }))
    });

    let table_inner = v_flex()
        .min_w_0()
        .when(cols <= 4, |this| this.w_full())
        .when(cols > 4, |this| this.min_w(px((cols as f32) * 140.0)))
        .child(header_row)
        .children(body_rows);

    if cols > 4 {
        div()
            .id(SharedString::from(format!("rc-table-scroll:{card_key}")))
            .w_full()
            .min_w_0()
            .overflow_x_scroll()
            .rounded_md()
            .border_1()
            .border_color(theme.border.opacity(0.8))
            .child(table_inner)
            .into_any_element()
    } else {
        div()
            .w_full()
            .min_w_0()
            .rounded_md()
            .border_1()
            .border_color(theme.border.opacity(0.8))
            .overflow_hidden()
            .child(table_inner)
            .into_any_element()
    }
}

fn render_wait_rows(count: usize, cx: &App) -> AnyElement {
    let bar = cx.theme().muted.opacity(0.6);
    v_flex()
        .w_full()
        .gap_2()
        .py_1()
        .children((0..count).map(|i| {
            let width = match i % 3 {
                0 => px(260.0),
                1 => px(340.0),
                _ => px(210.0),
            };
            div().h(px(10.0)).w(width).rounded_sm().bg(bar)
        }))
        .into_any_element()
}

fn state_color(state: ReplyCardState, theme: &gpui_component::Theme) -> Hsla {
    match state {
        ReplyCardState::Ok => theme.success,
        ReplyCardState::Bad => theme.danger,
        ReplyCardState::Warn => theme.warning,
        ReplyCardState::Running => theme.info,
        ReplyCardState::Pending => theme.muted_foreground,
    }
}

fn render_state_badge_icon(state: ReplyCardState, cx: &App) -> AnyElement {
    let theme = cx.theme();
    match state {
        ReplyCardState::Ok => Icon::new(IconName::Check)
            .size(px(13.0))
            .text_color(theme.success)
            .into_any_element(),
        ReplyCardState::Bad => Icon::new(IconName::Close)
            .size(px(13.0))
            .text_color(theme.danger)
            .into_any_element(),
        ReplyCardState::Warn => Icon::new(IconName::TriangleAlert)
            .size(px(13.0))
            .text_color(theme.warning)
            .into_any_element(),
        ReplyCardState::Running => div()
            .size(px(9.0))
            .mt(px(2.0))
            .rounded_full()
            .bg(theme.info)
            .into_any_element(),
        ReplyCardState::Pending => div()
            .size(px(9.0))
            .mt(px(2.0))
            .rounded_full()
            .border_1()
            .border_color(theme.muted_foreground.opacity(0.6))
            .into_any_element(),
    }
}
