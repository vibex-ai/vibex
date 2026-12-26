//! Rich hover inspector for the session composer token ring and shared
//! quota/usage presentation helpers.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Entity, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::tab::{Tab, TabBar};
use gpui_component::tooltip::Tooltip;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use vibex_core::{
    AgentQuotaStatus, AgentQuotaWindow, AgentSubscriptionQuota, AgentTokenUsage, unix_timestamp_ms,
};

use crate::context_map::{
    ContextItemTag, ContextMapCategory, ContextMapItem, SessionContextMap, TreemapLayoutOptions,
    TreemapTile, layout_context_treemap, layout_context_waffle,
};
use crate::locale::{self, ResolvedLocale};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ComposerUsageHoverTab {
    #[default]
    Session,
    ContextMap,
    AccountQuota,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ContextMapLook {
    #[default]
    Treemap,
    Grid,
}

#[derive(Debug, Clone, Default)]
struct ContextMapUiState {
    look: ContextMapLook,
    filter: Option<ContextMapCategory>,
    show_all: bool,
}

#[derive(Clone)]
pub struct ComposerUsageHoverModel {
    pub locale: ResolvedLocale,
    pub active_tab: ComposerUsageHoverTab,
    pub agent_label: String,
    pub model_label: Option<String>,
    pub token_usage: Option<AgentTokenUsage>,
    pub context_map: Option<SessionContextMap>,
    pub quota: Option<AgentSubscriptionQuota>,
    pub quota_loading: bool,
}

pub type TabSelectCallback = Box<dyn Fn(ComposerUsageHoverTab, &mut Window, &mut App) + 'static>;
pub type HoverActionCallback = Box<dyn Fn(&mut Window, &mut App) + 'static>;
type SharedTabSelectCallback = Rc<TabSelectCallback>;
type SharedHoverActionCallback = Rc<HoverActionCallback>;

pub struct ComposerUsageHoverCallbacks {
    pub on_select_tab: TabSelectCallback,
    pub on_refresh_quota: HoverActionCallback,
    pub on_open_usage: HoverActionCallback,
    pub on_redraw: HoverActionCallback,
}

pub fn render_composer_usage_hover_card(
    model: ComposerUsageHoverModel,
    callbacks: ComposerUsageHoverCallbacks,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let locale = model.locale;
    let ui_state = window.use_keyed_state("composer-context-map-ui", cx, |_, _| {
        ContextMapUiState::default()
    });
    let theme = cx.theme();
    let border = theme.border;
    let muted_fg = theme.muted_foreground;

    let on_tab_select = Rc::new(callbacks.on_select_tab);
    let on_tab_session_body = on_tab_select.clone();
    let on_refresh = Rc::new(callbacks.on_refresh_quota);
    let on_open_usage = Rc::new(callbacks.on_open_usage);
    let on_redraw = Rc::new(callbacks.on_redraw);

    let quota_dot_color = model.quota.as_ref().map(|q| quota_status_color(q, cx));
    let context_dot_color = model
        .context_map
        .as_ref()
        .filter(|map| map.has_visual_data())
        .map(|map| context_health_color(map.used_fraction(), cx));

    let active_tab_index = match model.active_tab {
        ComposerUsageHoverTab::Session => 0,
        ComposerUsageHoverTab::ContextMap => 1,
        ComposerUsageHoverTab::AccountQuota => 2,
    };

    let header = h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap_2()
        .pb_2()
        .border_b_1()
        .border_color(border.opacity(0.65))
        .child(
            TabBar::new("usage-hover-tabs")
                .segmented()
                .small()
                .selected_index(active_tab_index)
                .on_click(move |index, window, cx| {
                    let tab = match *index {
                        0 => ComposerUsageHoverTab::Session,
                        1 => ComposerUsageHoverTab::ContextMap,
                        2 => ComposerUsageHoverTab::AccountQuota,
                        _ => return,
                    };
                    on_tab_select(tab, window, cx);
                })
                .child(render_usage_hover_tab(
                    "usage-hover-tab-session",
                    locale::text_for(locale, "Session", "当前会话", "目前會話"),
                    None,
                ))
                .child(render_usage_hover_tab(
                    "usage-hover-tab-context-map",
                    locale::text_for(locale, "Context map", "上下文地图", "上下文地圖"),
                    context_dot_color,
                ))
                .child(render_usage_hover_tab(
                    "usage-hover-tab-quota",
                    locale::text_for(locale, "Quota", "订阅额度", "訂閱額度"),
                    quota_dot_color,
                )),
        )
        .child(
            h_flex()
                .flex_none()
                .items_center()
                .gap_1()
                .child(
                    Button::new("usage-hover-refresh-quota")
                        .xsmall()
                        .ghost()
                        .compact()
                        .icon(crate::theme::refresh_icon())
                        .disabled(model.quota_loading)
                        .tooltip(locale::text_for(
                            locale,
                            "Refresh account quota",
                            "刷新订阅额度",
                            "重新整理訂閱額度",
                        ))
                        .on_click(move |_, window, cx| on_refresh(window, cx)),
                )
                .child(
                    Button::new("usage-hover-open-stats")
                        .xsmall()
                        .ghost()
                        .compact()
                        .label(locale::text_for(locale, "Stats", "用量详情", "用量詳情"))
                        .on_click(move |_, window, cx| on_open_usage(window, cx)),
                ),
        );

    let (card_width, card_max_width) = match model.active_tab {
        ComposerUsageHoverTab::ContextMap => (464.0, 484.0),
        ComposerUsageHoverTab::Session | ComposerUsageHoverTab::AccountQuota => (392.0, 412.0),
    };

    let body = match model.active_tab {
        ComposerUsageHoverTab::Session => render_session_tab(&model, on_tab_session_body, cx),
        ComposerUsageHoverTab::ContextMap => {
            render_context_map_tab(&model, ui_state, on_redraw, cx)
        }
        ComposerUsageHoverTab::AccountQuota => render_quota_tab(&model, cx),
    };

    v_flex()
        .id("composer-usage-hover-surface")
        .w(px(card_width))
        .max_w(px(card_max_width))
        .gap_3()
        .p_3()
        .text_xs()
        .text_color(theme.popover_foreground)
        .child(header)
        .child(body)
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .pt_1()
                .border_t_1()
                .border_color(border.opacity(0.45))
                .text_color(muted_fg)
                .child(div().text_size(px(11.0)).truncate().child(
                    match model.model_label.as_deref() {
                        Some(m) if !m.is_empty() => format!("{} · {m}", model.agent_label),
                        _ => model.agent_label.clone(),
                    },
                ))
                .child(div().text_size(px(11.0)).child(locale::text_for(
                    locale,
                    "Click ring for full usage",
                    "点击圆环查看完整统计",
                    "點擊圓環檢視完整統計",
                ))),
        )
        .into_any_element()
}

fn render_usage_hover_tab(id: &'static str, label: &'static str, status_dot: Option<Hsla>) -> Tab {
    let mut content = h_flex().items_center().gap(px(5.0));
    if let Some(dot) = status_dot {
        content = content.child(div().size(px(6.0)).rounded_full().bg(dot));
    }
    content = content.child(div().text_size(px(11.5)).child(label));

    Tab::new()
        .aria_label(label)
        .debug_selector(move || id.to_string())
        .child(content)
}

fn render_session_tab(
    model: &ComposerUsageHoverModel,
    on_select_tab: SharedTabSelectCallback,
    cx: &App,
) -> AnyElement {
    let locale = model.locale;
    let theme = cx.theme();
    let usage = model.token_usage.as_ref();
    let on_open_context_map = on_select_tab.clone();
    let on_open_quota_tab = on_select_tab;

    let mut col = v_flex().w_full().gap_2p5();

    // 1. Context Window Budget Card
    let context_used = usage.and_then(|u| u.context_window_used_tokens);
    let context_size = usage
        .and_then(|u| u.context_window_size_tokens)
        .filter(|&s| s > 0);
    let context_fraction = match (context_used, context_size) {
        (Some(used), Some(size)) => Some((used as f64 / size as f64).clamp(0.0, 1.0)),
        _ => None,
    };

    let (status_label, status_color) = match context_fraction {
        Some(f) if f >= 0.90 => (
            locale::text_for(locale, "Critical", "接近上限", "接近上限"),
            theme.danger,
        ),
        Some(f) if f >= 0.70 => (
            locale::text_for(locale, "Elevated", "偏高", "偏高"),
            theme.warning,
        ),
        Some(_) => (
            locale::text_for(locale, "Healthy", "正常", "正常"),
            theme.success,
        ),
        None => (
            locale::text_for(locale, "Not reported", "未上报", "未回報"),
            theme.muted_foreground,
        ),
    };

    let mut budget_card = v_flex()
        .w_full()
        .gap_2()
        .p_2p5()
        .rounded(px(10.0))
        .bg(theme.muted.opacity(0.38))
        .border_1()
        .border_color(theme.border.opacity(0.65))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .font_semibold()
                        .text_size(px(12.0))
                        .child(locale::text_for(
                            locale,
                            "Context window",
                            "上下文窗口用量",
                            "上下文視窗用量",
                        )),
                )
                .child(render_status_badge(status_label, status_color)),
        );

    if let (Some(used), Some(size), Some(fraction)) = (context_used, context_size, context_fraction)
    {
        let remaining = size.saturating_sub(used);
        let used_pct = fraction * 100.0;
        let rem_pct = (100.0 - used_pct).max(0.0);

        budget_card = budget_card
            .child(render_segmented_budget_bar(
                fraction as f32,
                status_color,
                cx,
            ))
            .child(
                h_flex()
                    .w_full()
                    .gap_1p5()
                    .child(render_kpi_tile(
                        locale::text_for(locale, "Used", "当前已用", "目前已用"),
                        format!("{} ({used_pct:.1}%)", format_compact_tokens(used)),
                        cx,
                    ))
                    .child(render_kpi_tile(
                        locale::text_for(locale, "Limit", "窗口上限", "視窗上限"),
                        format_compact_tokens(size),
                        cx,
                    ))
                    .child(render_kpi_tile(
                        locale::text_for(locale, "Remaining", "剩余可用", "剩餘可用"),
                        format!("{} ({rem_pct:.1}%)", format_compact_tokens(remaining)),
                        cx,
                    )),
            );
    } else {
        budget_card = budget_card.child(
            div()
                .text_size(px(11.5))
                .text_color(theme.muted_foreground)
                .child(locale::text_for(
                    locale,
                    "This Agent has not reported a live context window budget yet.",
                    "当前 Agent 尚未上报实时上下文窗口上限。",
                    "目前 Agent 尚未回報即時上下文視窗上限。",
                )),
        );
    }

    if let Some(map) = model
        .context_map
        .as_ref()
        .filter(|map| map.has_visual_data())
    {
        budget_card = budget_card.child(render_mini_context_map(
            map,
            locale,
            on_open_context_map,
            cx,
        ));
    }

    col = col.child(budget_card);

    // 2. Token Composition & Prompt Cache Diagnostics
    if let Some(u) = usage {
        let breakdown = compute_usage_hover_breakdown(u);
        let uncached_input = breakdown.uncached_input;
        let cache_read = breakdown.cache_read;
        let cache_write = breakdown.cache_write;
        let visible_output = breakdown.visible_output;
        let thought = breakdown.thought;
        let total_parts = breakdown.total_parts;

        if total_parts > 0 || u.total_tokens.unwrap_or(0) > 0 {
            let segments: Vec<(&str, u64, Hsla)> = vec![
                (
                    locale::text_for(locale, "Input", "输入", "輸入"),
                    uncached_input,
                    theme.chart_1,
                ),
                (
                    locale::text_for(locale, "Cache read", "缓存读取", "快取讀取"),
                    cache_read,
                    theme.chart_2,
                ),
                (
                    locale::text_for(locale, "Cache write", "缓存写入", "快取寫入"),
                    cache_write,
                    theme.chart_4,
                ),
                (
                    locale::text_for(locale, "Output", "输出", "輸出"),
                    visible_output,
                    theme.chart_3,
                ),
                (
                    locale::text_for(locale, "Thought", "思考", "思考"),
                    thought,
                    theme.chart_5,
                ),
            ]
            .into_iter()
            .filter(|(_, value, _)| *value > 0)
            .collect();

            let mut comp_card = v_flex()
                .w_full()
                .gap_2()
                .p_2p5()
                .rounded(px(10.0))
                .bg(theme.muted.opacity(0.24))
                .border_1()
                .border_color(theme.border.opacity(0.55))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .font_medium()
                                .text_size(px(11.5))
                                .child(locale::text_for(
                                    locale,
                                    "Token breakdown",
                                    "Token 构成明细",
                                    "Token 構成明細",
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_medium()
                                .text_color(theme.muted_foreground)
                                .child(format!(
                                    "{} {}",
                                    format_compact_tokens(u.total_tokens.unwrap_or(total_parts)),
                                    locale::text_for(locale, "total", "总计", "總計")
                                )),
                        ),
                );

            if total_parts > 0 && !segments.is_empty() {
                comp_card = comp_card.child(render_multi_segment_bar(&segments, total_parts, cx));
                let mut rows = v_flex().w_full().gap(px(4.0));
                for (label, value, color) in &segments {
                    let share = (*value as f64 / total_parts as f64) * 100.0;
                    rows = rows.child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .text_size(px(11.0))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(div().size(px(7.0)).rounded_full().bg(*color))
                                    .child(div().text_color(theme.muted_foreground).child(*label)),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().font_medium().child(format_compact_tokens(*value)))
                                    .child(
                                        div()
                                            .w(px(38.0))
                                            .text_right()
                                            .text_color(theme.muted_foreground)
                                            .child(format!("{share:.1}%")),
                                    ),
                            ),
                    );
                }
                comp_card = comp_card.child(rows);
            }

            // Prompt cache hit rate strip when input + cache data exists
            if let Some(hit_pct) = breakdown.prompt_cache_hit_pct {
                let hit_color = if hit_pct >= 50.0 {
                    theme.success
                } else if hit_pct >= 15.0 {
                    theme.warning
                } else {
                    theme.muted_foreground
                };
                comp_card = comp_card.child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .pt_1p5()
                        .border_t_1()
                        .border_color(theme.border.opacity(0.45))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme.muted_foreground)
                                .child(locale::text_for(
                                    locale,
                                    "Prompt cache hit",
                                    "Prompt 缓存命中率",
                                    "Prompt 快取命中率",
                                )),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .child(render_status_badge(&format!("{hit_pct:.1}%"), hit_color)),
                        ),
                );
            }

            col = col.child(comp_card);
        }
    }

    // 3. Inline Subscription Account Quota Preview (click to inspect all windows)
    col = col.child(render_inline_quota_preview(model, on_open_quota_tab, cx));

    col.into_any_element()
}

fn render_inline_quota_preview(
    model: &ComposerUsageHoverModel,
    on_open_quota_tab: SharedTabSelectCallback,
    cx: &App,
) -> AnyElement {
    let locale = model.locale;
    let theme = cx.theme();

    let mut card = v_flex()
        .id("usage-hover-quota-preview")
        .cursor_pointer()
        .w_full()
        .gap_1p5()
        .p_2p5()
        .rounded(px(10.0))
        .bg(theme.muted.opacity(0.32))
        .border_1()
        .border_color(theme.border.opacity(0.6))
        .hover(|s| s.border_color(theme.primary.opacity(0.55)))
        .on_click(move |_, window, cx| {
            on_open_quota_tab(ComposerUsageHoverTab::AccountQuota, window, cx)
        });

    let Some(quota) = model.quota.as_ref() else {
        return card
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_medium()
                            .text_size(px(11.5))
                            .child(locale::text_for(
                                locale,
                                "Subscription quota",
                                "订阅账户额度",
                                "訂閱帳戶額度",
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.muted_foreground)
                            .child(if model.quota_loading {
                                locale::text_for(locale, "Loading…", "查询中…", "查詢中…")
                            } else {
                                locale::text_for(locale, "Inspect →", "查看详情 →", "檢視詳情 →")
                            }),
                    ),
            )
            .into_any_element();
    };

    let status_text = quota_status_label(quota.status, locale);
    let status_color = quota_status_color(quota, cx);

    let title_text = match (quota.plan_label.as_deref(), quota.account_label.as_deref()) {
        (Some(plan), Some(acc)) => format!("{plan} · {acc}"),
        (Some(plan), None) => plan.to_string(),
        (None, Some(acc)) => acc.to_string(),
        (None, None) => quota.agent_label.clone(),
    };

    card = card.child(
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_medium()
                    .text_size(px(11.5))
                    .child(title_text),
            )
            .child(render_status_badge(status_text, status_color)),
    );

    if !quota.windows.is_empty() {
        for window in quota.windows.iter().take(2) {
            card = card.child(render_compact_quota_bar_row(window, locale, cx));
        }
    } else if let Some(bal) = quota.balances.first() {
        card = card.child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .text_size(px(11.0))
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(bal.label.clone()),
                )
                .child(
                    div()
                        .font_semibold()
                        .text_color(theme.success)
                        .child(format_balance_amount(bal.total, &bal.currency)),
                ),
        );
    } else if let Some(note) = quota.note.as_deref() {
        card = card.child(
            div()
                .text_size(px(11.0))
                .text_color(theme.muted_foreground)
                .child(note.to_string()),
        );
    }

    card.into_any_element()
}

fn render_mini_context_map(
    map: &SessionContextMap,
    locale: ResolvedLocale,
    on_open_context_map: SharedTabSelectCallback,
    cx: &App,
) -> AnyElement {
    const MINI_W: f32 = 344.0;
    const MINI_H: f32 = 58.0;

    let theme = cx.theme();
    let is_dark = theme.is_dark();
    let tiles = layout_context_treemap(map, TreemapLayoutOptions::mini(MINI_W, MINI_H));

    let mut canvas = div()
        .id("usage-hover-mini-context-canvas")
        .relative()
        .w(px(MINI_W))
        .h(px(MINI_H))
        .rounded(px(7.0))
        .overflow_hidden();

    for (idx, tile) in tiles.iter().enumerate() {
        let on_open = on_open_context_map.clone();
        let tooltip_text = SharedString::from(format_tile_tooltip(tile, map, locale));
        let left = tile.x + 1.0;
        let top = tile.y + 1.0;
        let tile_w = (tile.w - 2.0).max(2.0);
        let tile_h = (tile.h - 2.0).max(2.0);
        let title = context_tile_display_title(tile, locale);

        let (fill, border_col, title_col, sub_col) = if tile.is_free {
            (
                theme.background.opacity(if is_dark { 0.42 } else { 0.55 }),
                theme.border.opacity(0.55),
                theme.muted_foreground,
                theme.muted_foreground.opacity(0.8),
            )
        } else {
            let base =
                context_category_color(tile.category.unwrap_or(ContextMapCategory::System), cx);
            (
                base.opacity(if is_dark { 0.16 } else { 0.14 }),
                base.opacity(if is_dark { 0.42 } else { 0.46 }),
                base,
                theme.muted_foreground,
            )
        };

        let mut tile_el = v_flex()
            .id(("usage-hover-mini-tile", idx))
            .cursor_pointer()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(tile_w))
            .h(px(tile_h))
            .px(px(5.0))
            .py(px(3.0))
            .rounded(px(5.0))
            .bg(fill)
            .border_1()
            .border_color(border_col)
            .overflow_hidden()
            .hover(move |s| {
                s.border_color(if tile.is_free {
                    theme.primary.opacity(0.5)
                } else {
                    border_col.opacity(0.9)
                })
            })
            .tooltip(move |window, cx| Tooltip::new(tooltip_text.clone()).build(window, cx))
            .on_click(move |_, window, cx| on_open(ComposerUsageHoverTab::ContextMap, window, cx));

        if tile_w >= 42.0 && tile_h >= 22.0 {
            tile_el = tile_el.child(
                div()
                    .text_size(px(10.0))
                    .line_height(px(12.0))
                    .font_medium()
                    .text_color(title_col)
                    .truncate()
                    .child(title),
            );
            if tile_w >= 54.0 && tile_h >= 36.0 {
                let sub = if tile.is_free {
                    if let Some(limit) = map.window_size_tokens.filter(|&w| w > 0) {
                        let free_pct =
                            ((tile.tokens as f64 / limit as f64) * 100.0).clamp(0.0, 100.0);
                        format!("{} · {:.0}%", format_compact_tokens(tile.tokens), free_pct)
                    } else {
                        format_compact_tokens(tile.tokens)
                    }
                } else {
                    format_compact_tokens(tile.tokens)
                };
                tile_el = tile_el.child(
                    div()
                        .text_size(px(9.5))
                        .line_height(px(11.0))
                        .text_color(sub_col)
                        .truncate()
                        .child(sub),
                );
            }
        }

        canvas = canvas.child(tile_el);
    }

    let mut legend = h_flex()
        .w_full()
        .flex_wrap()
        .items_center()
        .gap_x_2()
        .gap_y(px(3.0));
    for part in map.parts.iter().take(4) {
        let color = context_category_color(part.category, cx);
        legend = legend.child(
            h_flex()
                .items_center()
                .gap(px(4.0))
                .text_size(px(10.0))
                .child(div().size(px(6.0)).rounded(px(2.0)).bg(color))
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(context_category_label(part.category, locale)),
                )
                .child(
                    div()
                        .font_medium()
                        .text_color(theme.foreground.opacity(0.85))
                        .child(format_compact_tokens(part.tokens)),
                ),
        );
    }

    let on_open_header = on_open_context_map;
    v_flex()
        .w_full()
        .gap_1p5()
        .pt_2()
        .border_t_1()
        .border_color(theme.border.opacity(0.45))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_medium()
                                .text_color(theme.muted_foreground)
                                .child(locale::text_for(
                                    locale,
                                    "Context map",
                                    "上下文地图",
                                    "上下文地圖",
                                )),
                        )
                        .when(!map.calibrated, |el| {
                            el.child(
                                div()
                                    .text_size(px(9.5))
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded_full()
                                    .bg(theme.muted.opacity(0.7))
                                    .text_color(theme.muted_foreground)
                                    .child(locale::text_for(locale, "Est.", "估算", "估算")),
                            )
                        }),
                )
                .child(
                    div()
                        .id("usage-hover-open-context-map")
                        .cursor_pointer()
                        .text_size(px(10.5))
                        .text_color(theme.primary)
                        .hover(|s| s.underline())
                        .on_click(move |_, window, cx| {
                            on_open_header(ComposerUsageHoverTab::ContextMap, window, cx)
                        })
                        .child(locale::text_for(
                            locale,
                            "Inspect map →",
                            "查看完整地图 →",
                            "檢視完整地圖 →",
                        )),
                ),
        )
        .child(canvas)
        .child(legend)
        .into_any_element()
}

fn render_context_map_tab(
    model: &ComposerUsageHoverModel,
    ui_state: Entity<ContextMapUiState>,
    on_redraw: SharedHoverActionCallback,
    cx: &App,
) -> AnyElement {
    const MAP_W: f32 = 418.0;
    const MAP_H: f32 = 144.0;
    const DEFAULT_VISIBLE_ITEMS: usize = 6;

    let locale = model.locale;
    let theme = cx.theme();

    let Some(map) = model
        .context_map
        .as_ref()
        .filter(|map| map.has_visual_data())
    else {
        return v_flex()
            .w_full()
            .py_6()
            .items_center()
            .justify_center()
            .gap_1()
            .text_color(theme.muted_foreground)
            .child(
                div()
                    .font_medium()
                    .text_size(px(12.0))
                    .child(locale::text_for(
                        locale,
                        "No context occupancy yet",
                        "当前会话尚未产生上下文占用",
                        "目前會話尚未產生上下文佔用",
                    )),
            )
            .child(div().text_size(px(11.0)).child(locale::text_for(
                locale,
                "Send a message or run a tool to inspect the live context map.",
                "发送消息或执行工具后即可查看实时上下文地图。",
                "傳送訊息或執行工具後即可檢視即時上下文地圖。",
            )))
            .into_any_element();
    };

    let state_snapshot = ui_state.read(cx).clone();
    let active_filter = state_snapshot.filter.filter(|cat| map.part(*cat).is_some());
    let look = state_snapshot.look;
    let show_all = state_snapshot.show_all;

    let used_fraction = map.used_fraction();
    let health_color = context_health_color(used_fraction, cx);
    let health_label = match used_fraction {
        Some(f) if f >= 0.90 => locale::text_for(locale, "Critical", "接近上限", "接近上限"),
        Some(f) if f >= 0.70 => locale::text_for(locale, "Elevated", "偏高", "偏高"),
        Some(_) => locale::text_for(locale, "Healthy", "健康", "健康"),
        None => locale::text_for(locale, "Tracked", "已记录", "已記錄"),
    };
    let source_label = if map.calibrated {
        locale::text_for(locale, "Calibrated", "已校准", "已校準")
    } else {
        locale::text_for(locale, "Estimated", "本地估算", "本地估算")
    };

    let usage_caption = match (used_fraction, map.free_tokens) {
        (Some(f), Some(free)) => {
            let pct = f * 100.0;
            let comfort = if f >= 0.90 {
                locale::text_for(locale, "near limit", "建议整理或压缩", "建議整理或壓縮")
            } else if f >= 0.70 {
                locale::text_for(locale, "moderate headroom", "余量适中", "餘量適中")
            } else {
                locale::text_for(locale, "plenty of room", "余量充足", "餘量充足")
            };
            locale::text_filled_for(
                locale,
                "{pct}% used · {free} free · {comfort}",
                "已用 {pct}% · 剩余 {free} · {comfort}",
                "已用 {pct}% · 剩餘 {free} · {comfort}",
                &[
                    ("pct", format!("{pct:.1}")),
                    ("free", format_compact_tokens(free)),
                    ("comfort", comfort.to_string()),
                ],
            )
        }
        _ => locale::text_for(
            locale,
            "Estimated from active session timeline",
            "按当前活跃时间线内容估算",
            "依目前活躍時間線內容估算",
        )
        .to_string(),
    };

    let left_metrics = v_flex()
        .min_w_0()
        .gap(px(3.0))
        .child(
            h_flex()
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.muted_foreground)
                        .child(locale::text_for(
                            locale,
                            "Used context",
                            "已用上下文",
                            "已用上下文",
                        )),
                )
                .child(render_status_badge(health_label, health_color))
                .child(
                    div()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded_full()
                        .bg(theme.muted.opacity(0.75))
                        .text_size(px(9.5))
                        .text_color(theme.muted_foreground)
                        .child(source_label),
                ),
        )
        .child(
            h_flex()
                .items_baseline()
                .gap_1()
                .child(
                    div()
                        .text_size(px(18.0))
                        .line_height(px(21.0))
                        .font_bold()
                        .text_color(theme.foreground)
                        .child(format_compact_tokens(map.used_tokens)),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.muted_foreground)
                        .child({
                            let unit = locale::text_for(locale, "tokens", "Token", "Token");
                            match map.window_size_tokens {
                                Some(limit) => {
                                    format!("/ {} {unit}", format_compact_tokens(limit))
                                }
                                None => unit.to_string(),
                            }
                        }),
                ),
        )
        .child(
            div()
                .text_size(px(10.5))
                .text_color(theme.muted_foreground)
                .truncate()
                .child(usage_caption),
        );

    let mut top_row = h_flex()
        .w_full()
        .items_start()
        .justify_between()
        .gap_3()
        .child(left_metrics);

    if let Some(hit_ratio) = map.cache_hit_ratio {
        let hit_pct = (hit_ratio * 100.0).clamp(0.0, 100.0);
        let hit_color = if hit_pct >= 50.0 {
            theme.success
        } else if hit_pct >= 15.0 {
            theme.warning
        } else {
            theme.muted_foreground
        };
        let cache_sub = match (map.cache_read_tokens, map.uncached_input_tokens) {
            (Some(cached), Some(fresh)) => locale::text_filled_for(
                locale,
                "{cached} cached · {fresh} fresh",
                "{cached} 缓存 · {fresh} 新增",
                "{cached} 快取 · {fresh} 新增",
                &[
                    ("cached", format_compact_tokens(cached)),
                    ("fresh", format_compact_tokens(fresh)),
                ],
            ),
            _ => String::new(),
        };

        top_row = top_row.child(
            v_flex()
                .flex_none()
                .items_end()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme.muted_foreground)
                        .child(locale::text_for(
                            locale,
                            "Prompt cache",
                            "提示词缓存",
                            "提示詞快取",
                        )),
                )
                .child(
                    h_flex()
                        .items_baseline()
                        .gap(px(3.0))
                        .child(
                            div()
                                .text_size(px(15.0))
                                .line_height(px(18.0))
                                .font_bold()
                                .text_color(theme.foreground)
                                .child(format!("{hit_pct:.1}%")),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(hit_color)
                                .font_medium()
                                .child(locale::text_for(locale, "hit", "命中", "命中")),
                        ),
                )
                .child(
                    div()
                        .w(px(122.0))
                        .h(px(4.0))
                        .rounded_full()
                        .bg(theme.border.opacity(0.55))
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(relative(hit_ratio as f32))
                                .rounded_full()
                                .bg(hit_color),
                        ),
                )
                .when(!cache_sub.is_empty(), |el| {
                    el.child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme.muted_foreground)
                            .child(cache_sub),
                    )
                }),
        );
    }

    let visualization = match look {
        ContextMapLook::Treemap => render_treemap_canvas(
            map,
            active_filter,
            MAP_W,
            MAP_H,
            locale,
            &ui_state,
            &on_redraw,
            cx,
        ),
        ContextMapLook::Grid => render_waffle_grid(
            map,
            active_filter,
            MAP_W,
            MAP_H,
            locale,
            &ui_state,
            &on_redraw,
            cx,
        ),
    };

    // Legend chips (click any category chip to toggle filter) + Treemap/Grid switch
    let mut legend_items = h_flex()
        .flex_1()
        .min_w_0()
        .flex_wrap()
        .items_center()
        .gap_x_2()
        .gap_y(px(4.0));

    for part in &map.parts {
        let cat = part.category;
        let color = context_category_color(cat, cx);
        let selected = active_filter == Some(cat);
        let dimmed = active_filter.is_some() && !selected;
        let ui_handle = ui_state.clone();
        let redraw = on_redraw.clone();

        legend_items = legend_items.child(
            h_flex()
                .id(("ctx-legend-cat", cat as usize))
                .cursor_pointer()
                .items_center()
                .gap(px(4.0))
                .px(px(4.0))
                .py(px(1.5))
                .rounded(px(5.0))
                .when(selected, |s| {
                    s.bg(color.opacity(0.16))
                        .border_1()
                        .border_color(color.opacity(0.45))
                })
                .when(!selected, |s| s.hover(|h| h.bg(theme.muted.opacity(0.65))))
                .opacity(if dimmed { 0.45 } else { 1.0 })
                .text_size(px(10.5))
                .on_click(move |_, window, cx| {
                    ui_handle.update(cx, |s, _| {
                        s.filter = if s.filter == Some(cat) {
                            None
                        } else {
                            Some(cat)
                        };
                    });
                    redraw(window, cx);
                })
                .child(div().size(px(6.5)).rounded(px(2.0)).bg(color))
                .child(
                    div()
                        .text_color(if selected {
                            theme.foreground
                        } else {
                            theme.muted_foreground
                        })
                        .child(context_category_label(cat, locale)),
                )
                .child(
                    div()
                        .font_medium()
                        .text_color(theme.foreground.opacity(0.85))
                        .child(format_compact_tokens(part.tokens)),
                ),
        );
    }

    if let Some(free) = map.free_tokens.filter(|&f| f > 0) {
        let ui_handle = ui_state.clone();
        let redraw = on_redraw.clone();
        legend_items = legend_items.child(
            h_flex()
                .id("ctx-legend-free")
                .cursor_pointer()
                .items_center()
                .gap(px(4.0))
                .px(px(4.0))
                .py(px(1.5))
                .rounded(px(5.0))
                .hover(|h| h.bg(theme.muted.opacity(0.65)))
                .text_size(px(10.5))
                .on_click(move |_, window, cx| {
                    ui_handle.update(cx, |s, _| s.filter = None);
                    redraw(window, cx);
                })
                .child(
                    div()
                        .size(px(6.5))
                        .rounded(px(2.0))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.muted.opacity(0.4)),
                )
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(locale::text_for(locale, "Free", "剩余空间", "剩餘空間")),
                )
                .child(
                    div()
                        .font_medium()
                        .text_color(theme.muted_foreground)
                        .child(format_compact_tokens(free)),
                ),
        );
    }

    let look_switch = TabBar::new("ctx-look-switch")
        .flex_none()
        .segmented()
        .xsmall()
        .selected_index(match look {
            ContextMapLook::Treemap => 0,
            ContextMapLook::Grid => 1,
        })
        .on_click({
            let ui_handle = ui_state.clone();
            let redraw = on_redraw.clone();
            move |index, window, cx| {
                let next_look = match *index {
                    0 => ContextMapLook::Treemap,
                    1 => ContextMapLook::Grid,
                    _ => return,
                };
                ui_handle.update(cx, |s, _| s.look = next_look);
                redraw(window, cx);
            }
        })
        .child(
            Tab::new()
                .label(locale::text_for(locale, "Map", "地图", "地圖"))
                .debug_selector(|| "ctx-look-treemap".to_string()),
        )
        .child(
            Tab::new()
                .label(locale::text_for(locale, "Grid", "网格", "網格"))
                .debug_selector(|| "ctx-look-grid".to_string()),
        );

    let map_card = v_flex()
        .w_full()
        .gap_2()
        .p_2p5()
        .rounded(px(10.0))
        .bg(theme.muted.opacity(0.32))
        .border_1()
        .border_color(theme.border.opacity(0.65))
        .child(top_row)
        .child(visualization)
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .child(legend_items)
                .child(look_switch),
        );

    // Card 2: Ranked Content Breakdown
    let ranked = map.ranked_items(active_filter);
    let total_ranked = ranked.len();
    let max_item_tokens = ranked.first().map(|item| item.tokens).unwrap_or(1).max(1);
    let visible_limit = if show_all {
        total_ranked
    } else {
        total_ranked.min(DEFAULT_VISIBLE_ITEMS)
    };

    let mut filter_pills = h_flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(px(3.0))
        .child(render_filter_pill(
            "ctx-filter-all",
            locale::text_for(locale, "All", "全部", "全部"),
            active_filter.is_none(),
            None,
            {
                let ui_handle = ui_state.clone();
                let redraw = on_redraw.clone();
                move |window, cx| {
                    ui_handle.update(cx, |s, _| s.filter = None);
                    redraw(window, cx);
                }
            },
            cx,
        ));

    for part in &map.parts {
        let cat = part.category;
        let ui_handle = ui_state.clone();
        let redraw = on_redraw.clone();
        filter_pills = filter_pills.child(render_filter_pill(
            ("ctx-filter-cat", cat as usize),
            context_category_label(cat, locale),
            active_filter == Some(cat),
            Some(context_category_color(cat, cx)),
            move |window, cx| {
                ui_handle.update(cx, |s, _| {
                    s.filter = if s.filter == Some(cat) {
                        None
                    } else {
                        Some(cat)
                    };
                });
                redraw(window, cx);
            },
            cx,
        ));
    }

    let mut rows = v_flex()
        .id("ctx-ranked-items-list")
        .w_full()
        .gap(px(3.0))
        .when(show_all && total_ranked > DEFAULT_VISIBLE_ITEMS, |s| {
            s.max_h(px(196.0)).overflow_y_scroll().pr_1()
        });

    for (idx, item) in ranked.iter().take(visible_limit).enumerate() {
        rows = rows.child(render_context_item_row(
            idx,
            item,
            max_item_tokens,
            map.used_tokens,
            locale,
            cx,
        ));
    }

    let mut content_card = v_flex()
        .w_full()
        .gap_2()
        .p_2p5()
        .rounded(px(10.0))
        .bg(theme.muted.opacity(0.22))
        .border_1()
        .border_color(theme.border.opacity(0.55))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .font_medium()
                                .text_size(px(11.5))
                                .child(locale::text_for(locale, "Contents", "内容", "內容")),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme.muted_foreground)
                                .child(format!("({total_ranked})")),
                        ),
                )
                .child(filter_pills),
        )
        .child(rows);

    if total_ranked > DEFAULT_VISIBLE_ITEMS {
        let ui_handle = ui_state.clone();
        let redraw = on_redraw.clone();
        let toggle_label = if show_all {
            locale::text_for(locale, "Show less", "收起", "收合").to_string()
        } else {
            locale::text_filled_for(
                locale,
                "Show all {count} items",
                "显示全部 {count} 项",
                "顯示全部 {count} 項",
                &[("count", total_ranked.to_string())],
            )
        };
        content_card = content_card.child(
            div()
                .id("ctx-toggle-show-all")
                .cursor_pointer()
                .pt_0p5()
                .text_size(px(10.5))
                .text_color(theme.muted_foreground)
                .hover(|s| s.text_color(theme.foreground))
                .on_click(move |_, window, cx| {
                    ui_handle.update(cx, |s, _| s.show_all = !s.show_all);
                    redraw(window, cx);
                })
                .child(toggle_label),
        );
    }

    // Activity summary footer strip
    let activity_left = locale::text_filled_for(
        locale,
        "{turns} turns · {ops} tool ops",
        "{turns} 轮对话 · {ops} 次工具操作",
        "{turns} 輪對話 · {ops} 次工具操作",
        &[
            ("turns", map.turn_count.to_string()),
            ("ops", map.tool_call_count.to_string()),
        ],
    );
    let activity_right = if map.compacted {
        locale::text_for(
            locale,
            "Post-compaction window",
            "已计入上下文压缩摘要",
            "已計入上下文壓縮摘要",
        )
    } else if map.calibrated {
        locale::text_for(
            locale,
            "Anchored to live token report",
            "已按实时 Token 报告校准",
            "已依即時 Token 報告校準",
        )
    } else {
        locale::text_for(
            locale,
            "Local content estimate",
            "基于当前会话内容估算",
            "基於目前會話內容估算",
        )
    };

    v_flex()
        .w_full()
        .gap_2p5()
        .child(map_card)
        .child(content_card)
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .px_0p5()
                .text_size(px(10.5))
                .text_color(theme.muted_foreground)
                .child(activity_left)
                .child(activity_right),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_treemap_canvas(
    map: &SessionContextMap,
    active_filter: Option<ContextMapCategory>,
    width: f32,
    height: f32,
    locale: ResolvedLocale,
    ui_state: &Entity<ContextMapUiState>,
    on_redraw: &SharedHoverActionCallback,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let is_dark = theme.is_dark();
    let tiles = layout_context_treemap(map, TreemapLayoutOptions::full(width, height));

    let mut canvas = div()
        .id("ctx-treemap-canvas")
        .relative()
        .w(px(width))
        .h(px(height))
        .rounded(px(8.0))
        .overflow_hidden();

    for (idx, tile) in tiles.iter().enumerate() {
        let left = tile.x + 1.5;
        let top = tile.y + 1.5;
        let tile_w = (tile.w - 3.0).max(2.0);
        let tile_h = (tile.h - 3.0).max(2.0);
        let tooltip_text = SharedString::from(format_tile_tooltip(tile, map, locale));
        let title = context_tile_display_title(tile, locale);
        let ui_handle = ui_state.clone();
        let redraw = on_redraw.clone();
        let tile_cat = tile.category;

        let is_selected = active_filter.is_some() && active_filter == tile_cat;
        let is_dimmed = active_filter.is_some() && !tile.is_free && !is_selected;

        let (fill, border_col, hover_border, title_col, sub_col) = if tile.is_free {
            (
                theme.background.opacity(if is_dark { 0.40 } else { 0.52 }),
                theme.border.opacity(0.55),
                theme.border.opacity(0.95),
                theme.muted_foreground,
                theme.muted_foreground.opacity(0.8),
            )
        } else {
            let base = context_category_color(tile_cat.unwrap_or(ContextMapCategory::System), cx);
            let fill_alpha = if is_selected {
                if is_dark { 0.24 } else { 0.20 }
            } else if is_dimmed {
                0.05
            } else if is_dark {
                0.14
            } else {
                0.12
            };
            let border_alpha = if is_selected {
                0.85
            } else if is_dimmed {
                0.18
            } else if is_dark {
                0.40
            } else {
                0.44
            };
            (
                base.opacity(fill_alpha),
                base.opacity(border_alpha),
                base.opacity(0.92),
                if is_dimmed { base.opacity(0.45) } else { base },
                if is_dimmed {
                    theme.muted_foreground.opacity(0.45)
                } else {
                    theme.muted_foreground
                },
            )
        };

        let mut tile_el = v_flex()
            .id(("ctx-treemap-tile", idx))
            .cursor_pointer()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(tile_w))
            .h(px(tile_h))
            .px(px(6.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .bg(fill)
            .border_1()
            .border_color(border_col)
            .overflow_hidden()
            .hover(move |s| s.border_color(hover_border))
            .tooltip(move |window, cx| Tooltip::new(tooltip_text.clone()).build(window, cx))
            .on_click(move |_, window, cx| {
                ui_handle.update(cx, |s, _| {
                    s.filter = match tile_cat {
                        Some(cat) if s.filter == Some(cat) => None,
                        Some(cat) => Some(cat),
                        None => None,
                    };
                });
                redraw(window, cx);
            });

        if tile_w >= 46.0 && tile_h >= 22.0 {
            tile_el = tile_el.child(
                div()
                    .text_size(px(10.5))
                    .line_height(px(13.0))
                    .font_medium()
                    .text_color(title_col)
                    .truncate()
                    .child(title),
            );
            if tile_w >= 54.0 && tile_h >= 38.0 {
                let subtitle = if tile.is_free {
                    if let Some(limit) = map.window_size_tokens.filter(|&w| w > 0) {
                        let free_pct =
                            ((tile.tokens as f64 / limit as f64) * 100.0).clamp(0.0, 100.0);
                        format!("{} · {:.0}%", format_compact_tokens(tile.tokens), free_pct)
                    } else {
                        format_compact_tokens(tile.tokens)
                    }
                } else if tile_w >= 86.0 {
                    let cat_label = tile_cat
                        .map(|c| context_category_label(c, locale))
                        .unwrap_or("");
                    if cat_label.is_empty() {
                        format_compact_tokens(tile.tokens)
                    } else {
                        format!("{} · {cat_label}", format_compact_tokens(tile.tokens))
                    }
                } else {
                    format_compact_tokens(tile.tokens)
                };
                tile_el = tile_el.child(
                    div()
                        .text_size(px(9.5))
                        .line_height(px(12.0))
                        .text_color(sub_col)
                        .truncate()
                        .child(subtitle),
                );
            }
        }

        canvas = canvas.child(tile_el);
    }

    canvas.into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_waffle_grid(
    map: &SessionContextMap,
    active_filter: Option<ContextMapCategory>,
    width: f32,
    height: f32,
    locale: ResolvedLocale,
    ui_state: &Entity<ContextMapUiState>,
    on_redraw: &SharedHoverActionCallback,
    cx: &App,
) -> AnyElement {
    const COLS: usize = 20;
    const ROWS: usize = 5;

    let theme = cx.theme();
    let is_dark = theme.is_dark();
    let cells = layout_context_waffle(map, COLS * ROWS);
    let scale = map
        .window_size_tokens
        .unwrap_or(map.used_tokens)
        .max(map.used_tokens)
        .max(1);

    let mut grid = v_flex()
        .id("ctx-waffle-grid")
        .w(px(width))
        .h(px(height))
        .p(px(6.0))
        .gap(px(4.0))
        .rounded(px(8.0))
        .bg(theme.background.opacity(if is_dark { 0.32 } else { 0.48 }))
        .border_1()
        .border_color(theme.border.opacity(0.45));

    for row in 0..ROWS {
        let mut row_el = h_flex().w_full().flex_1().gap(px(4.0));
        for col in 0..COLS {
            let idx = row * COLS + col;
            let cat = cells.get(idx).and_then(|c| c.category);
            let selected = active_filter.is_some() && active_filter == cat;
            let dimmed = active_filter.is_some() && cat.is_some() && !selected;

            let (bg, border_col) = match cat {
                Some(c) => {
                    let base = context_category_color(c, cx);
                    let alpha = if selected {
                        0.92
                    } else if dimmed {
                        0.16
                    } else if is_dark {
                        0.72
                    } else {
                        0.78
                    };
                    (
                        base.opacity(alpha),
                        base.opacity(if selected { 1.0 } else { 0.45 }),
                    )
                }
                None => (
                    theme.muted.opacity(if is_dark { 0.42 } else { 0.65 }),
                    theme.border.opacity(0.35),
                ),
            };

            let tip = match cat {
                Some(c) => {
                    let tokens = map.part(c).map(|p| p.tokens).unwrap_or(0);
                    let pct = ((tokens as f64 / scale as f64) * 100.0).clamp(0.0, 100.0);
                    SharedString::from(format!(
                        "{} · {} ({pct:.1}%)",
                        context_category_label(c, locale),
                        format_compact_tokens(tokens)
                    ))
                }
                None => {
                    let free = map.free_tokens.unwrap_or(0);
                    let pct = ((free as f64 / scale as f64) * 100.0).clamp(0.0, 100.0);
                    SharedString::from(format!(
                        "{} · {} ({pct:.1}%)",
                        locale::text_for(locale, "Free space", "剩余空间", "剩餘空間"),
                        format_compact_tokens(free)
                    ))
                }
            };

            let ui_handle = ui_state.clone();
            let redraw = on_redraw.clone();
            row_el = row_el.child(
                div()
                    .id(("ctx-waffle-cell", idx))
                    .cursor_pointer()
                    .flex_1()
                    .h_full()
                    .rounded(px(3.5))
                    .bg(bg)
                    .border_1()
                    .border_color(border_col)
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .on_click(move |_, window, cx| {
                        ui_handle.update(cx, |s, _| {
                            s.filter = match cat {
                                Some(c) if s.filter == Some(c) => None,
                                Some(c) => Some(c),
                                None => None,
                            };
                        });
                        redraw(window, cx);
                    }),
            );
        }
        grid = grid.child(row_el);
    }

    grid.into_any_element()
}

fn render_context_item_row(
    idx: usize,
    item: &ContextMapItem,
    max_tokens: u64,
    total_used: u64,
    locale: ResolvedLocale,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let color = context_category_color(item.category, cx);
    let bar_ratio = (item.tokens as f32 / max_tokens.max(1) as f32).clamp(0.05, 1.0);
    let share_pct = if total_used > 0 {
        ((item.tokens as f64 / total_used as f64) * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    let display_name = context_item_display_name(item, locale);
    let tooltip_text = SharedString::from(format!(
        "{display_name}\n{} · {} ({share_pct:.1}%)",
        context_category_label(item.category, locale),
        format_compact_tokens(item.tokens)
    ));

    let name_el: AnyElement = if item.category == ContextMapCategory::Files
        && let Some((base, dir)) = split_file_display_name(&display_name)
    {
        h_flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(5.0))
            .overflow_hidden()
            .child(
                div()
                    .flex_none()
                    .max_w(px(145.0))
                    .truncate()
                    .font_medium()
                    .text_color(theme.foreground)
                    .child(base.to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(10.0))
                    .text_color(theme.muted_foreground)
                    .child(dir.to_string()),
            )
            .into_any_element()
    } else {
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(theme.foreground)
            .child(display_name)
            .into_any_element()
    };

    let mut right = h_flex().flex_none().items_center().gap(px(6.0));
    if item.count > 1 && item.tag != ContextItemTag::Turn {
        right = right.child(
            div()
                .text_size(px(10.0))
                .text_color(theme.muted_foreground)
                .child(format!("×{}", item.count)),
        );
    }
    if let Some(tag_label) = context_tag_label(item.tag, locale) {
        right = right.child(
            div()
                .px(px(5.0))
                .py(px(1.0))
                .rounded(px(4.0))
                .bg(theme.muted.opacity(0.85))
                .border_1()
                .border_color(theme.border.opacity(0.45))
                .text_size(px(9.5))
                .text_color(theme.muted_foreground)
                .child(tag_label),
        );
    }
    right = right
        .child(
            div()
                .w(px(48.0))
                .h(px(4.0))
                .rounded_full()
                .bg(theme.border.opacity(0.45))
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(bar_ratio))
                        .rounded_full()
                        .bg(color),
                ),
        )
        .child(
            div()
                .w(px(40.0))
                .text_right()
                .font_medium()
                .text_color(theme.foreground.opacity(0.9))
                .child(format_compact_tokens(item.tokens)),
        );

    h_flex()
        .id(("ctx-item-row", idx))
        .w_full()
        .items_center()
        .justify_between()
        .gap_2()
        .px(px(5.0))
        .py(px(3.5))
        .rounded(px(5.0))
        .text_size(px(11.0))
        .hover(|s| s.bg(theme.muted.opacity(0.55)))
        .tooltip(move |window, cx| Tooltip::new(tooltip_text.clone()).build(window, cx))
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(6.0))
                .child(div().flex_none().size(px(6.5)).rounded(px(2.0)).bg(color))
                .child(name_el),
        )
        .child(right)
        .into_any_element()
}

fn render_filter_pill(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    active: bool,
    accent: Option<Hsla>,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let active_bg = accent
        .map(|c| c.opacity(0.18))
        .unwrap_or_else(|| theme.background);
    let active_border = accent
        .map(|c| c.opacity(0.55))
        .unwrap_or_else(|| theme.border.opacity(0.75));
    let active_fg = accent.unwrap_or(theme.foreground);

    div()
        .id(id)
        .cursor_pointer()
        .px(px(6.0))
        .py(px(1.5))
        .rounded(px(5.0))
        .text_size(px(10.0))
        .when(active, |s| {
            s.bg(active_bg)
                .border_1()
                .border_color(active_border)
                .font_medium()
                .text_color(active_fg)
        })
        .when(!active, |s| {
            s.text_color(theme.muted_foreground)
                .hover(|h| h.bg(theme.muted.opacity(0.6)).text_color(theme.foreground))
        })
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(label)
        .into_any_element()
}

fn context_health_color(fraction: Option<f64>, cx: &App) -> Hsla {
    let theme = cx.theme();
    match fraction {
        Some(f) if f >= 0.90 => theme.danger,
        Some(f) if f >= 0.70 => theme.warning,
        Some(_) => theme.success,
        None => theme.primary,
    }
}

fn context_category_color(category: ContextMapCategory, cx: &App) -> Hsla {
    let is_dark = cx.theme().is_dark();
    match category {
        ContextMapCategory::System => gpui::hsla(
            268.0 / 360.0,
            if is_dark { 0.72 } else { 0.62 },
            if is_dark { 0.72 } else { 0.48 },
            1.0,
        ),
        ContextMapCategory::Tools => gpui::hsla(
            198.0 / 360.0,
            if is_dark { 0.78 } else { 0.72 },
            if is_dark { 0.62 } else { 0.40 },
            1.0,
        ),
        ContextMapCategory::Files => gpui::hsla(
            44.0 / 360.0,
            if is_dark { 0.82 } else { 0.78 },
            if is_dark { 0.60 } else { 0.42 },
            1.0,
        ),
        ContextMapCategory::ToolResults => gpui::hsla(
            24.0 / 360.0,
            if is_dark { 0.84 } else { 0.76 },
            if is_dark { 0.65 } else { 0.46 },
            1.0,
        ),
        ContextMapCategory::Reasoning => gpui::hsla(
            166.0 / 360.0,
            if is_dark { 0.66 } else { 0.62 },
            if is_dark { 0.56 } else { 0.36 },
            1.0,
        ),
        ContextMapCategory::Conversation => gpui::hsla(
            232.0 / 360.0,
            if is_dark { 0.78 } else { 0.66 },
            if is_dark { 0.72 } else { 0.50 },
            1.0,
        ),
    }
}

fn context_category_label(category: ContextMapCategory, locale: ResolvedLocale) -> &'static str {
    match category {
        ContextMapCategory::System => {
            locale::text_for(locale, "System", "系统提示词", "系統提示詞")
        }
        ContextMapCategory::Tools => locale::text_for(locale, "Tools", "工具", "工具"),
        ContextMapCategory::Files => locale::text_for(locale, "Files", "文件", "檔案"),
        ContextMapCategory::ToolResults => {
            locale::text_for(locale, "Tool results", "工具结果", "工具結果")
        }
        ContextMapCategory::Reasoning => locale::text_for(locale, "Reasoning", "思考", "思考"),
        ContextMapCategory::Conversation => {
            locale::text_for(locale, "Conversation", "会话内容", "會話內容")
        }
    }
}

fn context_item_display_name(item: &ContextMapItem, locale: ResolvedLocale) -> String {
    localize_known_context_name(&item.name, item.tag, locale)
}

fn context_tile_display_title(tile: &TreemapTile, locale: ResolvedLocale) -> String {
    if tile.is_free {
        return locale::text_for(locale, "Free space", "剩余空间", "剩餘空間").to_string();
    }
    if tile.tag == Some(ContextItemTag::More) {
        return locale::text_filled_for(
            locale,
            "+{count} more",
            "另外 {count} 项",
            "另外 {count} 項",
            &[("count", tile.count.to_string())],
        );
    }
    if tile.tag.is_none()
        && let Some(cat) = tile.category
    {
        return context_category_label(cat, locale).to_string();
    }
    let localized = localize_known_context_name(
        &tile.title,
        tile.tag.unwrap_or(ContextItemTag::System),
        locale,
    );
    let compact = if tile.category == Some(ContextMapCategory::Files) {
        split_file_display_name(&localized)
            .map(|(base, _)| base.to_string())
            .unwrap_or(localized)
    } else {
        localized
    };
    if tile.count > 1 && tile.tag != Some(ContextItemTag::Turn) {
        format!("{compact} ×{}", tile.count)
    } else {
        compact
    }
}

fn localize_known_context_name(name: &str, tag: ContextItemTag, locale: ResolvedLocale) -> String {
    match name {
        "System prompt & tools" => locale::text_for(
            locale,
            "System prompt & tools",
            "系统提示词与工具定义",
            "系統提示詞與工具定義",
        )
        .to_string(),
        "Compacted summary" => {
            locale::text_for(locale, "Compacted summary", "历史压缩摘要", "歷史壓縮摘要")
                .to_string()
        }
        "Model reasoning" => {
            locale::text_for(locale, "Model reasoning", "模型思考过程", "模型思考過程").to_string()
        }
        "Plan & tasks" => {
            locale::text_for(locale, "Plan & tasks", "计划与待办", "計劃與待辦").to_string()
        }
        "System notices" => {
            locale::text_for(locale, "System notices", "系统通知", "系統通知").to_string()
        }
        "Web search" => locale::text_for(locale, "Web search", "网页搜索", "網頁搜尋").to_string(),
        "Agent delegation" => {
            locale::text_for(locale, "Agent delegation", "多 Agent 协作", "多 Agent 協作")
                .to_string()
        }
        "Generated image" => {
            locale::text_for(locale, "Generated image", "生成图片", "產生圖片").to_string()
        }
        other => {
            if tag == ContextItemTag::Turn
                && let Some(num) = other.strip_prefix("Turn ")
            {
                return locale::text_filled_for(
                    locale,
                    "Turn {num}",
                    "第 {num} 轮",
                    "第 {num} 輪",
                    &[("num", num.to_string())],
                );
            }
            other.to_string()
        }
    }
}

fn context_tag_label(tag: ContextItemTag, locale: ResolvedLocale) -> Option<&'static str> {
    match tag {
        ContextItemTag::System => Some(locale::text_for(locale, "system", "系统", "系統")),
        ContextItemTag::Compacted => Some(locale::text_for(locale, "compact", "压缩", "壓縮")),
        ContextItemTag::Mcp => Some("MCP"),
        ContextItemTag::Tool => None,
        ContextItemTag::Shell => Some(locale::text_for(locale, "shell", "终端", "終端")),
        ContextItemTag::Search => Some(locale::text_for(locale, "search", "搜索", "搜尋")),
        ContextItemTag::Result => Some(locale::text_for(locale, "result", "结果", "結果")),
        ContextItemTag::Read => Some(locale::text_for(locale, "read", "读取", "讀取")),
        ContextItemTag::Edit => Some(locale::text_for(locale, "edit", "编辑", "編輯")),
        ContextItemTag::Write => Some(locale::text_for(locale, "write", "写入", "寫入")),
        ContextItemTag::Delete => Some(locale::text_for(locale, "del", "删除", "刪除")),
        ContextItemTag::Image => Some(locale::text_for(locale, "img", "图片", "圖片")),
        ContextItemTag::Attachment => Some(locale::text_for(locale, "file", "文件", "檔案")),
        ContextItemTag::Thought => Some(locale::text_for(locale, "thought", "思考", "思考")),
        ContextItemTag::Turn | ContextItemTag::More => None,
    }
}

fn split_file_display_name(name: &str) -> Option<(&str, &str)> {
    let (dir, base) = name.rsplit_once('/')?;
    if base.is_empty() || dir.is_empty() {
        return None;
    }
    Some((base, dir))
}

fn format_tile_tooltip(
    tile: &TreemapTile,
    map: &SessionContextMap,
    locale: ResolvedLocale,
) -> String {
    let title = context_tile_display_title(tile, locale);
    let scale = map
        .window_size_tokens
        .unwrap_or(map.used_tokens)
        .max(map.used_tokens)
        .max(1);
    let window_pct = ((tile.tokens as f64 / scale as f64) * 100.0).clamp(0.0, 100.0);
    let token_unit = locale::text_for(locale, "tokens", "Token", "Token");

    if tile.is_free {
        return format!(
            "{title}\n{} {token_unit} ({window_pct:.1}%)",
            format_compact_tokens(tile.tokens)
        );
    }

    let cat_label = tile
        .category
        .map(|c| context_category_label(c, locale))
        .unwrap_or("");
    let used_pct = if map.used_tokens > 0 {
        ((tile.tokens as f64 / map.used_tokens as f64) * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };

    if map.window_size_tokens.is_some() {
        let detail = locale::text_filled_for(
            locale,
            "{tokens} {unit} ({used_pct}% of used · {window_pct}% of window)",
            "{tokens} {unit}（占已用 {used_pct}% · 占窗口 {window_pct}%）",
            "{tokens} {unit}（佔已用 {used_pct}% · 佔視窗 {window_pct}%）",
            &[
                ("tokens", format_compact_tokens(tile.tokens)),
                ("unit", token_unit.to_string()),
                ("used_pct", format!("{used_pct:.1}")),
                ("window_pct", format!("{window_pct:.1}")),
            ],
        );
        format!("{title} · {cat_label}\n{detail}")
    } else {
        format!(
            "{title} · {cat_label}\n{} {token_unit} ({used_pct:.1}%)",
            format_compact_tokens(tile.tokens)
        )
    }
}

fn render_quota_tab(model: &ComposerUsageHoverModel, cx: &App) -> AnyElement {
    let locale = model.locale;
    let theme = cx.theme();

    if model.quota_loading && model.quota.is_none() {
        return v_flex()
            .w_full()
            .py_6()
            .items_center()
            .justify_center()
            .gap_1()
            .text_color(theme.muted_foreground)
            .child(locale::text_for(
                locale,
                "Fetching native account quota…",
                "正在采集当前 Agent 订阅账户额度…",
                "正在採集目前 Agent 訂閱帳戶額度…",
            ))
            .into_any_element();
    }

    let Some(quota) = model.quota.as_ref() else {
        return v_flex()
            .w_full()
            .py_4()
            .gap_1p5()
            .text_color(theme.muted_foreground)
            .child(locale::text_for(
                locale,
                "No native account quota data loaded yet. Click refresh to query.",
                "尚未加载订阅账户信息，点击右上角刷新按钮即可查询。",
                "尚未載入訂閱帳戶資訊，點擊右上角重新整理按鈕即可查詢。",
            ))
            .into_any_element();
    };

    let mut col = v_flex().w_full().gap_2p5();

    // Account Identity Card
    let status_color = quota_status_color(quota, cx);
    let mut header_card = v_flex()
        .w_full()
        .gap_1p5()
        .p_2p5()
        .rounded(px(10.0))
        .bg(theme.muted.opacity(0.38))
        .border_1()
        .border_color(theme.border.opacity(0.65))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .min_w_0()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .font_semibold()
                                .text_size(px(12.5))
                                .truncate()
                                .child(quota.agent_label.clone()),
                        )
                        .children(
                            quota
                                .plan_label
                                .as_ref()
                                .map(|plan| render_status_badge(plan, theme.primary)),
                        ),
                )
                .child(render_status_badge(
                    quota_status_label(quota.status, locale),
                    status_color,
                )),
        );

    let subtitle = match (quota.account_label.as_deref(), quota.auth_mode.as_deref()) {
        (Some(acc), Some(mode)) => Some(format!("{acc} · {mode}")),
        (Some(acc), None) => Some(acc.to_string()),
        (None, Some(mode)) => Some(mode.to_string()),
        (None, None) => None,
    };
    if let Some(sub) = subtitle {
        header_card = header_card.child(
            div()
                .text_size(px(11.0))
                .text_color(theme.muted_foreground)
                .truncate()
                .child(sub),
        );
    }
    col = col.child(header_card);

    // Quota Windows
    if !quota.windows.is_empty() {
        let mut windows_box = v_flex()
            .w_full()
            .gap_2()
            .p_2p5()
            .rounded(px(10.0))
            .bg(theme.muted.opacity(0.24))
            .border_1()
            .border_color(theme.border.opacity(0.55));
        for window in &quota.windows {
            windows_box = windows_box.child(render_detailed_quota_window(window, locale, cx));
        }
        col = col.child(windows_box);
    }

    // Balances / Credits
    if !quota.balances.is_empty() {
        let mut bal_box = v_flex()
            .w_full()
            .gap_1p5()
            .p_2p5()
            .rounded(px(10.0))
            .bg(theme.muted.opacity(0.24))
            .border_1()
            .border_color(theme.border.opacity(0.55))
            .child(
                div()
                    .font_medium()
                    .text_size(px(11.5))
                    .child(locale::text_for(
                        locale,
                        "Account balance & credits",
                        "账户余额与额度",
                        "帳戶餘額與額度",
                    )),
            );
        for bal in &quota.balances {
            let mut extra_parts = Vec::new();
            if let (Some(used), Some(limit)) = (bal.used, bal.limit) {
                extra_parts.push(format!(
                    "{} / {}",
                    format_balance_amount(used, &bal.currency),
                    format_balance_amount(limit, &bal.currency)
                ));
            }
            if let Some(granted) = bal.granted
                && granted > 0.0
            {
                extra_parts.push(format!(
                    "{}: {}",
                    locale::text_for(locale, "Granted", "赠金", "贈金"),
                    format_balance_amount(granted, &bal.currency)
                ));
            }
            bal_box = bal_box.child(
                v_flex()
                    .w_full()
                    .gap(px(2.0))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_color(theme.muted_foreground)
                                    .child(bal.label.clone()),
                            )
                            .child(
                                div()
                                    .font_semibold()
                                    .text_color(theme.success)
                                    .child(format_balance_amount(bal.total, &bal.currency)),
                            ),
                    )
                    .children((!extra_parts.is_empty()).then(|| {
                        div()
                            .text_size(px(10.5))
                            .text_color(theme.muted_foreground)
                            .child(extra_parts.join(" · "))
                    })),
            );
        }
        col = col.child(bal_box);
    }

    // Native CLI Details
    if !quota.details.is_empty() {
        let mut details_box = v_flex()
            .w_full()
            .gap(px(4.0))
            .p_2p5()
            .rounded(px(10.0))
            .bg(theme.muted.opacity(0.20))
            .border_1()
            .border_color(theme.border.opacity(0.5));
        for item in quota.details.iter().take(6) {
            details_box = details_box.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .text_size(px(11.0))
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(item.label.clone()),
                    )
                    .child(
                        div()
                            .font_medium()
                            .truncate()
                            .max_w(px(200.0))
                            .child(item.value.clone()),
                    ),
            );
        }
        col = col.child(details_box);
    }

    // Note
    if let Some(note) = quota.note.as_deref() {
        col = col.child(
            div()
                .px_2()
                .py_1p5()
                .rounded(px(8.0))
                .bg(theme.muted.opacity(0.32))
                .text_size(px(11.0))
                .text_color(theme.muted_foreground)
                .child(note.to_string()),
        );
    }

    col.into_any_element()
}

pub fn render_compact_quota_bar_row(
    window: &AgentQuotaWindow,
    locale: ResolvedLocale,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let rem_pct = window.effective_remaining_percent();
    let bar_color = quota_remaining_color(rem_pct, window.unlimited, cx);
    let fill_ratio = rem_pct
        .map(|p| (p / 100.0).clamp(0.0, 1.0) as f32)
        .unwrap_or(0.0);

    let readout = if window.unlimited {
        locale::text_for(locale, "Unlimited", "不限量", "不限量").to_string()
    } else if let Some(rem) = rem_pct {
        format!(
            "{:.0}% {}",
            rem,
            locale::text_for(locale, "left", "剩余", "剩餘")
        )
    } else {
        "—".to_string()
    };

    v_flex()
        .w_full()
        .gap(px(4.0))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .text_size(px(11.0))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .child(window.label.clone()),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap_1p5()
                        .children(window.resets_at_ms.and_then(|ms| {
                            format_reset_countdown(ms, locale).map(|txt| {
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme.muted_foreground)
                                    .child(txt)
                            })
                        }))
                        .child(div().font_semibold().text_color(bar_color).child(readout)),
                ),
        )
        .child(
            div()
                .w_full()
                .h(px(5.0))
                .rounded_full()
                .bg(theme.border.opacity(0.5))
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(fill_ratio))
                        .rounded_full()
                        .bg(bar_color),
                ),
        )
        .into_any_element()
}

fn render_detailed_quota_window(
    window: &AgentQuotaWindow,
    locale: ResolvedLocale,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let rem_pct = window.effective_remaining_percent();
    let used_pct = window.effective_used_percent();
    let color = quota_remaining_color(rem_pct, window.unlimited, cx);
    let fill_ratio = rem_pct
        .map(|p| (p / 100.0).clamp(0.0, 1.0) as f32)
        .unwrap_or(0.0);

    let headline = if window.unlimited {
        locale::text_for(locale, "Unlimited", "不限量", "不限量").to_string()
    } else if let Some(rem) = rem_pct {
        format!(
            "{:.1}% {}",
            rem,
            locale::text_for(locale, "remaining", "剩余", "剩餘")
        )
    } else {
        "—".to_string()
    };

    let mut meta_parts = Vec::new();
    if !window.unlimited
        && let Some(used) = used_pct
    {
        meta_parts.push(format!(
            "{} {:.1}%",
            locale::text_for(locale, "Used", "已用", "已用"),
            used
        ));
    }
    if let Some(detail) = window.detail.as_deref() {
        meta_parts.push(detail.to_string());
    } else if let (Some(rem), Some(lim)) = (window.remaining_amount, window.limit_amount) {
        let unit = window.unit.as_deref().unwrap_or("");
        meta_parts.push(format!("{rem:.0} / {lim:.0} {unit}").trim().to_string());
    }
    if let Some(reset_ms) = window.resets_at_ms
        && let Some(countdown) = format_reset_countdown(reset_ms, locale)
    {
        meta_parts.push(countdown);
    }

    v_flex()
        .w_full()
        .gap(px(5.0))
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
                        .font_medium()
                        .text_size(px(11.5))
                        .child(window.label.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .font_semibold()
                        .text_size(px(11.5))
                        .text_color(color)
                        .child(headline),
                ),
        )
        .child(
            div()
                .w_full()
                .h(px(6.0))
                .rounded_full()
                .bg(theme.border.opacity(0.5))
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(fill_ratio))
                        .rounded_full()
                        .bg(color),
                ),
        )
        .children((!meta_parts.is_empty()).then(|| {
            div()
                .text_size(px(10.5))
                .text_color(theme.muted_foreground)
                .child(meta_parts.join(" · "))
        }))
        .into_any_element()
}

fn render_segmented_budget_bar(fraction: f32, fill_color: Hsla, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .relative()
        .w_full()
        .h(px(7.0))
        .rounded_full()
        .bg(theme.border.opacity(0.55))
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(relative(fraction.clamp(0.0, 1.0)))
                .rounded_full()
                .bg(fill_color),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(0.55))
                .w(px(1.0))
                .bg(theme.background.opacity(0.7)),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(0.80))
                .w(px(1.0))
                .bg(theme.background.opacity(0.7)),
        )
        .into_any_element()
}

fn render_multi_segment_bar(segments: &[(&str, u64, Hsla)], total: u64, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let mut bar = h_flex()
        .w_full()
        .h(px(8.0))
        .rounded_full()
        .bg(theme.border.opacity(0.45))
        .overflow_hidden()
        .gap(px(1.0));
    for (_, value, color) in segments {
        if *value == 0 || total == 0 {
            continue;
        }
        let ratio = (*value as f32 / total as f32).clamp(0.015, 1.0);
        bar = bar.child(div().h_full().w(relative(ratio)).bg(*color));
    }
    bar.into_any_element()
}

fn render_kpi_tile(label: &str, value: String, cx: &App) -> AnyElement {
    let theme = cx.theme();
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(2.0))
        .px_2()
        .py_1p5()
        .rounded(px(7.0))
        .bg(theme.background.opacity(0.7))
        .border_1()
        .border_color(theme.border.opacity(0.5))
        .child(
            div()
                .text_size(px(10.0))
                .text_color(theme.muted_foreground)
                .truncate()
                .child(label.to_string()),
        )
        .child(
            div()
                .text_size(px(11.5))
                .font_semibold()
                .truncate()
                .child(value),
        )
        .into_any_element()
}

pub fn render_status_badge(label: &str, color: Hsla) -> AnyElement {
    div()
        .flex_none()
        .px(px(6.0))
        .py(px(1.5))
        .rounded_full()
        .bg(color.opacity(0.14))
        .border_1()
        .border_color(color.opacity(0.28))
        .text_size(px(10.5))
        .font_medium()
        .text_color(color)
        .child(label.to_string())
        .into_any_element()
}

pub fn quota_status_label(status: AgentQuotaStatus, locale: ResolvedLocale) -> &'static str {
    match status {
        AgentQuotaStatus::Available => locale::text_for(locale, "Live", "实时额度", "即時額度"),
        AgentQuotaStatus::LocalOnly => locale::text_for(locale, "Signed in", "已登录", "已登入"),
        AgentQuotaStatus::ApiKeyOnly => locale::text_for(locale, "API Key", "API Key", "API Key"),
        AgentQuotaStatus::Unauthenticated => {
            locale::text_for(locale, "Not signed in", "未登录", "未登入")
        }
        AgentQuotaStatus::Unavailable => {
            locale::text_for(locale, "Unavailable", "不可用", "不可用")
        }
        AgentQuotaStatus::Error => locale::text_for(locale, "Error", "查询失败", "查詢失敗"),
    }
}

pub fn quota_remaining_color(remaining_pct: Option<f64>, unlimited: bool, cx: &App) -> Hsla {
    let theme = cx.theme();
    if unlimited {
        return theme.success;
    }
    match remaining_pct {
        Some(p) if p <= 15.0 => theme.danger,
        Some(p) if p <= 35.0 => theme.warning,
        Some(_) => theme.success,
        None => theme.muted_foreground,
    }
}

pub fn quota_status_color(quota: &AgentSubscriptionQuota, cx: &App) -> Hsla {
    let theme = cx.theme();
    match quota.status {
        AgentQuotaStatus::Available => {
            if let Some(lowest) = quota.lowest_remaining_percent() {
                quota_remaining_color(Some(lowest), false, cx)
            } else {
                theme.success
            }
        }
        AgentQuotaStatus::LocalOnly => theme.primary,
        AgentQuotaStatus::ApiKeyOnly => theme.chart_3,
        AgentQuotaStatus::Error => theme.danger,
        AgentQuotaStatus::Unauthenticated | AgentQuotaStatus::Unavailable => theme.muted_foreground,
    }
}

pub fn format_balance_amount(amount: f64, currency: &str) -> String {
    match currency.to_ascii_uppercase().as_str() {
        "USD" => format!("${amount:.2}"),
        "CNY" | "RMB" => format!("¥{amount:.2}"),
        "EUR" => format!("€{amount:.2}"),
        other => format!("{amount:.2} {other}"),
    }
}

pub fn format_reset_countdown(resets_at_ms: i64, locale: ResolvedLocale) -> Option<String> {
    let now_ms = unix_timestamp_ms();
    let diff_ms = resets_at_ms.saturating_sub(now_ms);
    if diff_ms <= 0 {
        return Some(locale::text_for(locale, "Resets soon", "即将重置", "即將重置").to_string());
    }
    let total_mins = (diff_ms / 60_000).max(1);
    let days = total_mins / 1440;
    let hours = (total_mins % 1440) / 60;
    let mins = total_mins % 60;

    let span = if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    };

    Some(locale::text_filled_for(
        locale,
        "Resets in {span}",
        "{span} 后重置",
        "{span} 後重置",
        &[("span", span)],
    ))
}

pub fn format_compact_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000_000 {
        format!("{:.2}B", tokens as f64 / 1_000_000_000.0)
    } else if tokens >= 1_000_000 {
        format!("{:.2}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}K", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct UsageHoverBreakdown {
    uncached_input: u64,
    cache_read: u64,
    cache_write: u64,
    visible_output: u64,
    thought: u64,
    total_parts: u64,
    prompt_cache_hit_pct: Option<f64>,
}

fn compute_usage_hover_breakdown(u: &AgentTokenUsage) -> UsageHoverBreakdown {
    let raw_input = u.input_tokens.unwrap_or(0);
    let cache_read = u.cached_read_tokens.unwrap_or(0);
    let cache_write = u.cached_write_tokens.unwrap_or(0);
    let output = u.output_tokens.unwrap_or(0);
    let thought = u.thought_tokens.unwrap_or(0);
    let uncached_input = crate::usage::uncached_input_tokens_without_cache_double_count(
        raw_input,
        cache_read,
        cache_write,
        output,
        u.total_tokens,
    );
    let visible_output = crate::usage::visible_output_tokens_without_thought_double_count(
        uncached_input,
        cache_read,
        cache_write,
        output,
        thought,
        u.total_tokens,
    );
    let total_parts = uncached_input
        .saturating_add(cache_read)
        .saturating_add(cache_write)
        .saturating_add(visible_output)
        .saturating_add(thought);
    let denom = uncached_input.saturating_add(cache_read);
    let prompt_cache_hit_pct = (u.cached_read_tokens.is_some() && denom > 0)
        .then(|| ((cache_read as f64 / denom as f64) * 100.0).clamp(0.0, 100.0));
    UsageHoverBreakdown {
        uncached_input,
        cache_read,
        cache_write,
        visible_output,
        thought,
        total_parts,
        prompt_cache_hit_pct,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_hover_breakdown_avoids_codex_cache_and_thought_double_count() {
        // Exact Issue #141 Codex scenario (inclusive input + inclusive reasoning output).
        let codex_inclusive = AgentTokenUsage {
            input_tokens: Some(126_900),
            cached_read_tokens: Some(126_321),
            output_tokens: Some(1_000),
            thought_tokens: Some(400),
            total_tokens: Some(127_900),
            ..AgentTokenUsage::default()
        };
        let breakdown = compute_usage_hover_breakdown(&codex_inclusive);
        assert_eq!(breakdown.uncached_input, 579);
        assert_eq!(breakdown.cache_read, 126_321);
        assert_eq!(breakdown.visible_output, 600);
        assert_eq!(breakdown.thought, 400);
        assert_eq!(breakdown.total_parts, 127_900);
        let hit_pct = breakdown.prompt_cache_hit_pct.expect("cache hit pct");
        assert!((hit_pct - 99.5437).abs() < 0.01);
        assert_eq!(format!("{hit_pct:.1}%"), "99.5%");

        // Anthropic / Claude exclusive counters remain untouched.
        let claude_exclusive = AgentTokenUsage {
            input_tokens: Some(600),
            cached_read_tokens: Some(1_400),
            cached_write_tokens: Some(250),
            output_tokens: Some(90),
            thought_tokens: Some(30),
            total_tokens: Some(2_370),
            ..AgentTokenUsage::default()
        };
        let claude = compute_usage_hover_breakdown(&claude_exclusive);
        assert_eq!(claude.uncached_input, 600);
        assert_eq!(claude.cache_read, 1_400);
        assert_eq!(claude.cache_write, 250);
        assert_eq!(claude.visible_output, 90);
        assert_eq!(claude.thought, 30);
        assert_eq!(claude.total_parts, 2_370);
        let claude_hit = claude.prompt_cache_hit_pct.expect("claude cache hit");
        assert!((claude_hit - 70.0).abs() < 0.01);
    }
}
