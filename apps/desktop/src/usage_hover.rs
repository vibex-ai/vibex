//! Rich hover inspector for the session composer token ring and shared
//! quota/usage presentation helpers.

use gpui::{
    AnyElement, App, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use vibex_core::{
    AgentQuotaStatus, AgentQuotaWindow, AgentSubscriptionQuota, AgentTokenUsage, unix_timestamp_ms,
};

use crate::locale::{self, ResolvedLocale};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ComposerUsageHoverTab {
    #[default]
    Session,
    AccountQuota,
}

#[derive(Clone)]
pub struct ComposerUsageHoverModel {
    pub locale: ResolvedLocale,
    pub active_tab: ComposerUsageHoverTab,
    pub agent_label: String,
    pub model_label: Option<String>,
    pub token_usage: Option<AgentTokenUsage>,
    pub quota: Option<AgentSubscriptionQuota>,
    pub quota_loading: bool,
}

pub type TabSelectCallback =
    Box<dyn Fn(ComposerUsageHoverTab, &mut gpui::Window, &mut App) + 'static>;
pub type HoverActionCallback = Box<dyn Fn(&mut gpui::Window, &mut App) + 'static>;
type SharedTabSelectCallback = std::rc::Rc<TabSelectCallback>;

pub struct ComposerUsageHoverCallbacks {
    pub on_select_tab: TabSelectCallback,
    pub on_refresh_quota: HoverActionCallback,
    pub on_open_usage: HoverActionCallback,
}

pub fn render_composer_usage_hover_card(
    model: ComposerUsageHoverModel,
    callbacks: ComposerUsageHoverCallbacks,
    cx: &App,
) -> AnyElement {
    let locale = model.locale;
    let theme = cx.theme();
    let border = theme.border;
    let muted_fg = theme.muted_foreground;

    let on_tab_session = std::rc::Rc::new(callbacks.on_select_tab);
    let on_tab_quota = on_tab_session.clone();
    let on_tab_quota_preview = on_tab_session.clone();
    let on_refresh = std::rc::Rc::new(callbacks.on_refresh_quota);
    let on_open_usage = std::rc::Rc::new(callbacks.on_open_usage);

    let quota_dot_color = model.quota.as_ref().map(|q| quota_status_color(q, cx));

    let header = h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap_2()
        .pb_2()
        .border_b_1()
        .border_color(border.opacity(0.65))
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .p(px(2.0))
                .rounded(px(8.0))
                .bg(theme.muted.opacity(0.65))
                .child(render_tab_pill(
                    "usage-hover-tab-session",
                    locale::text_for(locale, "Session", "当前会话", "目前會話"),
                    model.active_tab == ComposerUsageHoverTab::Session,
                    None,
                    {
                        let cb = on_tab_session.clone();
                        move |window, cx| cb(ComposerUsageHoverTab::Session, window, cx)
                    },
                    cx,
                ))
                .child(render_tab_pill(
                    "usage-hover-tab-quota",
                    locale::text_for(locale, "Account quota", "订阅额度", "訂閱額度"),
                    model.active_tab == ComposerUsageHoverTab::AccountQuota,
                    quota_dot_color,
                    {
                        let cb = on_tab_quota.clone();
                        move |window, cx| cb(ComposerUsageHoverTab::AccountQuota, window, cx)
                    },
                    cx,
                )),
        )
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .child(
                    Button::new("usage-hover-refresh-quota")
                        .xsmall()
                        .ghost()
                        .compact()
                        .icon(IconName::Redo2)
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

    let body = match model.active_tab {
        ComposerUsageHoverTab::Session => render_session_tab(&model, on_tab_quota_preview, cx),
        ComposerUsageHoverTab::AccountQuota => render_quota_tab(&model, cx),
    };

    v_flex()
        .id("composer-usage-hover-surface")
        .w(px(368.0))
        .max_w(px(388.0))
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

fn render_tab_pill(
    id: &'static str,
    label: &'static str,
    active: bool,
    status_dot: Option<Hsla>,
    on_click: impl Fn(&mut gpui::Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let bg = if active {
        theme.background
    } else {
        gpui::transparent_black()
    };
    let fg = if active {
        theme.foreground
    } else {
        theme.muted_foreground
    };

    let mut pill = h_flex()
        .id(id)
        .cursor_pointer()
        .items_center()
        .gap(px(5.0))
        .px_2()
        .py(px(4.0))
        .rounded(px(6.0))
        .bg(bg)
        .text_size(px(11.5))
        .text_color(fg)
        .on_click(move |_, window, cx| on_click(window, cx));
    if active {
        pill = pill
            .font_medium()
            .border_1()
            .border_color(theme.border.opacity(0.6));
    }
    if let Some(dot) = status_dot {
        pill = pill.child(div().size(px(6.0)).rounded_full().bg(dot));
    }
    pill.child(label).into_any_element()
}

fn render_session_tab(
    model: &ComposerUsageHoverModel,
    on_open_quota_tab: SharedTabSelectCallback,
    cx: &App,
) -> AnyElement {
    let locale = model.locale;
    let theme = cx.theme();
    let usage = model.token_usage.as_ref();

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
    col = col.child(budget_card);

    // 2. Token Composition & Prompt Cache Diagnostics
    if let Some(u) = usage {
        let raw_input = u.input_tokens.unwrap_or(0);
        let cache_read = u.cached_read_tokens.unwrap_or(0);
        let cache_write = u.cached_write_tokens.unwrap_or(0);
        let output = u.output_tokens.unwrap_or(0);
        let thought = u.thought_tokens.unwrap_or(0);
        let uncached_input = raw_input.saturating_sub(cache_read);
        let total_parts = uncached_input
            .saturating_add(cache_read)
            .saturating_add(cache_write)
            .saturating_add(output)
            .saturating_add(thought);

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
                    output,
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
            let denom = raw_input.max(cache_read);
            if u.cached_read_tokens.is_some() && denom > 0 {
                let hit_pct = ((cache_read as f64 / denom as f64) * 100.0).clamp(0.0, 100.0);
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

    Some(match locale {
        ResolvedLocale::ZhCn => format!("{span} 后重置"),
        ResolvedLocale::ZhTw => format!("{span} 後重置"),
        _ => format!("Resets in {span}"),
    })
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
