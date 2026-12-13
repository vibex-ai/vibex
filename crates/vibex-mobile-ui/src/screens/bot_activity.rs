//! Full-screen mobile Bot Detail page (mobile counterpart of the desktop Bot
//! Inspector). Opened by tapping the Bot's avatar in Bot chat or from the
//! sidebar Bot long-press menu; dismissed via the top-left `×` button or system
//! back gesture.

use std::rc::Rc;

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};

use crate::{
    copy,
    screens::{
        bot_chat::{BotAvatarRenderer, BotPauseCallback, render_bot_avatar},
        needs_you_inbox::{NeedsYouCardView, SnoozeUntilCallback},
    },
    theme,
    ui::{action, surface},
};

/// One delegated Worktree Worker row inside the mobile Bot Detail page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotWorkerRowView {
    pub delegation_id: String,
    pub title: String,
    pub status: String,
    pub child_session_id: Option<String>,
    pub human_controlled: bool,
}

/// One open BotItem row inside the mobile Bot Detail page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotItemRowView {
    pub id: String,
    pub number: u64,
    pub title: String,
    pub status: String,
}

/// Dual-section 24-hour `Today` digest summary for mobile Bot Detail (`P2-T02`).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct BotTodaySummaryView {
    pub delivered: Vec<String>,
    pub blockers: Vec<String>,
}

/// One proactive `Up next` suggestion row inside mobile Bot Detail (`P2-T08`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotUpNextRowView {
    pub id: String,
    pub title: String,
    pub detail: String,
}

/// Compact memory + automation snapshot for the mobile Bot Detail page.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct BotMemorySummaryView {
    pub global_lines: usize,
    pub global_max_lines: usize,
    pub global_kib: usize,
    pub global_max_kib: usize,
    pub has_soul_drift: bool,
    pub excerpt: String,
    pub look_around_enabled: bool,
    pub look_around_interval_minutes: u32,
}

/// One multi-Bot collaboration room row inside the mobile Bot Detail page (`P3-T02`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotRoomRowView {
    pub id: String,
    pub title: String,
    pub member_count: usize,
    pub lead_name: String,
    pub last_addressed_name: Option<String>,
}

/// Compact summary of the latest cross-session DREAM distillation scan (`P3-T02`).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct BotDreamSummaryView {
    pub scanned_sessions: usize,
    pub candidate_count: usize,
    pub applied_count: usize,
}

/// Active tab inside the mobile Bot Detail page's 5-icon segmented bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BotDetailTab {
    Activity,
    NeedsYou,
    Runtime,
    Memory,
    Controls,
}

/// Callbacks and reactive state for the mobile Bot Detail page.
#[derive(Clone)]
pub struct BotActivityHost {
    pub open: Signal<bool>,
    pub bot_id: Signal<SharedString>,
    pub bot_name: Signal<SharedString>,
    pub avatar_svg: Signal<Option<String>>,
    pub expression_label: Signal<SharedString>,
    pub description: Signal<SharedString>,
    pub is_paused: Signal<bool>,
    pub authority_host_label: Signal<SharedString>,
    pub is_headless_server: Signal<bool>,
    pub autonomy_label: Signal<SharedString>,
    pub reply_style_label: Signal<SharedString>,
    pub execution_policy_label: Signal<SharedString>,
    pub authorized_projects: Signal<Vec<String>>,
    pub needs_you: Signal<Vec<NeedsYouCardView>>,
    pub today: Signal<BotTodaySummaryView>,
    pub today_collapsed: Signal<bool>,
    pub workers: Signal<Vec<BotWorkerRowView>>,
    pub items: Signal<Vec<BotItemRowView>>,
    pub suggestions: Signal<Vec<BotUpNextRowView>>,
    pub rooms: Signal<Vec<BotRoomRowView>>,
    pub dream: Signal<BotDreamSummaryView>,
    pub memory: Signal<BotMemorySummaryView>,
    pub busy: Signal<bool>,
    pub error: Signal<Option<SharedString>>,
    pub render_avatar: Option<BotAvatarRenderer>,
    pub on_refresh: Rc<dyn Fn()>,
    pub on_toggle_pause: BotPauseCallback,
    pub on_start_fresh: Rc<dyn Fn(&str)>,
    pub on_open_worker_session: Rc<dyn Fn(&str)>,
    pub on_open_worker_diff: Rc<dyn Fn(&str)>,
    pub on_dismiss_item: Rc<dyn Fn(&str)>,
    pub on_start_suggestion: Rc<dyn Fn(&str)>,
    pub on_dismiss_suggestion: Rc<dyn Fn(&str)>,
    pub on_toggle_look_around: Rc<dyn Fn(bool)>,
    pub on_open_needs_you_session: Rc<dyn Fn(&str)>,
    pub on_approve_needs_you: Rc<dyn Fn(&str)>,
    pub on_snooze_needs_you: Rc<dyn Fn(&str)>,
    pub on_snooze_needs_you_until: Option<SnoozeUntilCallback>,
    pub on_dismiss_needs_you: Rc<dyn Fn(&str)>,
    pub on_close: Rc<dyn Fn()>,
}

pub fn bot_activity(host: BotActivityHost) -> impl IntoElement {
    let open = host.open;
    let active_tab = signal(BotDetailTab::Activity);
    let items_collapsed = signal(false);
    let workers_collapsed = signal(false);

    when(
        move || open.get(),
        move || {
            let host = host.clone();
            let bot_id = host.bot_id;
            let bot_name = host.bot_name;
            let avatar_svg = host.avatar_svg;
            let expression_label = host.expression_label;
            let is_paused = host.is_paused;
            let authority_host_label = host.authority_host_label;
            let needs_you = host.needs_you;
            let busy = host.busy;
            let error = host.error;
            let render_avatar = host.render_avatar.clone();
            let on_close = host.on_close.clone();
            let on_refresh = host.on_refresh.clone();

            view()
                .absolute()
                .inset_0()
                .z_index(25)
                .bg(theme::block_page_adaptive())
                .flex_col()
                .test_id("bot-detail-page")
                // Top navigation bar: circular close on left, circular refresh on right.
                .child(
                    view().w_full().flex_shrink_0().pt_safe_area().child(
                        view()
                            .w_full()
                            .h(px(theme::HEADER_HEIGHT))
                            .px(px(theme::SPACING_MD))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                surface::round_button(
                                    icon!("x"),
                                    copy::text("Close", "关闭", "關閉"),
                                    move || {
                                        open.set(false);
                                        on_close();
                                    },
                                )
                                .test_id("bot-detail-close")
                                .bg(theme::header_pane)
                                .shadow(theme::floating_pane_shadow()),
                            )
                            .child(
                                surface::round_button(
                                    icon!("refresh"),
                                    copy::text("Refresh", "刷新", "重新整理"),
                                    move || on_refresh(),
                                )
                                .bg(theme::header_pane)
                                .shadow(theme::floating_pane_shadow())
                                .disabled(move || busy.get()),
                            ),
                    ),
                )
                // Main scrollable detail column
                .child(
                    scroll().flex_1().min_h(px(0.0)).w_full().child(
                        view()
                            .w_full()
                            .px(px(theme::SPACING_XL))
                            .pb(px(theme::SPACING_XL * 2.0))
                            .gap(px(theme::SPACING_LG))
                            // Centered interactive Bot avatar hero
                            .child(
                                view()
                                    .w_full()
                                    .items_center()
                                    .gap(px(theme::SPACING_SM))
                                    .pt(px(theme::SPACING_XS))
                                    .child(dynamic(move || {
                                        let id = bot_id.get().to_string();
                                        let fallback = avatar_svg.get();
                                        render_bot_avatar(
                                            &render_avatar,
                                            &id,
                                            fallback.as_deref(),
                                            80.0,
                                            true,
                                        )
                                    }))
                                    .child(
                                        text(move || bot_name.get())
                                            .text_center()
                                            .text_size(px(theme::font_title()))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme::foreground),
                                    )
                                    .child(
                                        text(move || {
                                            if let Some(err) = error.get() {
                                                return err;
                                            }
                                            let status = if is_paused.get() {
                                                copy::text("Paused", "已暂停", "已暫停").to_owned()
                                            } else {
                                                let expr = expression_label.get().to_string();
                                                if expr.is_empty() {
                                                    copy::text("Bot", "Bot", "Bot").to_owned()
                                                } else {
                                                    expr
                                                }
                                            };
                                            let host_label = authority_host_label.get().to_string();
                                            if host_label.is_empty() {
                                                SharedString::from(status)
                                            } else {
                                                SharedString::from(format!(
                                                    "{status} · {host_label}"
                                                ))
                                            }
                                        })
                                        .text_center()
                                        .text_size(px(theme::font_caption()))
                                        .text_color(
                                            move || {
                                                if error.with(Option::is_some) {
                                                    theme::accent_red()
                                                } else {
                                                    theme::text_muted()
                                                }
                                            },
                                        ),
                                    ),
                            )
                            // Rounded pill 5-icon segmented tab bar
                            .child(tab_bar(active_tab, needs_you))
                            // Tab panel body
                            .child(dynamic({
                                let host = host.clone();
                                move || match active_tab.get() {
                                    BotDetailTab::Activity => activity_tab(
                                        host.clone(),
                                        items_collapsed,
                                        workers_collapsed,
                                    )
                                    .into_element(),
                                    BotDetailTab::NeedsYou => {
                                        needs_you_tab(host.clone()).into_element()
                                    }
                                    BotDetailTab::Runtime => {
                                        runtime_tab(host.clone()).into_element()
                                    }
                                    BotDetailTab::Memory => memory_tab(host.clone()).into_element(),
                                    BotDetailTab::Controls => {
                                        controls_tab(host.clone()).into_element()
                                    }
                                }
                            })),
                    ),
                )
        },
    )
}

fn tab_bar(
    active_tab: Signal<BotDetailTab>,
    needs_you: Signal<Vec<NeedsYouCardView>>,
) -> impl IntoElement {
    let tabs = [
        (
            BotDetailTab::Activity,
            icon!("list-checks"),
            "bot-detail-tab-activity",
            copy::text("Activity", "动态", "動態"),
            false,
        ),
        (
            BotDetailTab::NeedsYou,
            icon!("shield-alert"),
            "bot-detail-tab-needs-you",
            copy::text("Needs you", "待你确认", "待你確認"),
            true,
        ),
        (
            BotDetailTab::Runtime,
            icon!("monitor"),
            "bot-detail-tab-runtime",
            copy::text("Runtime", "运行环境", "執行環境"),
            false,
        ),
        (
            BotDetailTab::Memory,
            icon!("brain"),
            "bot-detail-tab-memory",
            copy::text("Memory", "记忆", "記憶"),
            false,
        ),
        (
            BotDetailTab::Controls,
            icon!("sliders-horizontal"),
            "bot-detail-tab-controls",
            copy::text("Controls", "控制", "控制"),
            false,
        ),
    ];

    let mut row = view()
        .w_full()
        .h(px(46.0))
        .p(px(4.0))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .rounded_full()
        .bg(theme::block_surface)
        .border_1()
        .border_color(theme::border_subtle);

    for (tab_kind, icon_src, test_id, label, show_attention_dot) in tabs {
        row = row.child(
            button()
                .test_id(test_id)
                .flex_1()
                .h_full()
                .relative()
                .rounded_full()
                .items_center()
                .justify_center()
                .accessibility_label(label)
                .bg(move || {
                    if active_tab.get() == tab_kind {
                        theme::header_pane()
                    } else {
                        theme::primary().opacity(0.0)
                    }
                })
                .style_when(
                    move || active_tab.get() == tab_kind,
                    |style| style.shadow(theme::floating_pane_shadow()),
                )
                .active(|style| style.opacity(0.7))
                .on_press(move || active_tab.set(tab_kind))
                .child(svg(icon_src).size(px(18.0)).text_color(move || {
                    if active_tab.get() == tab_kind {
                        theme::foreground()
                    } else {
                        theme::text_muted()
                    }
                }))
                .child(when(
                    move || show_attention_dot && needs_you.with(|list| !list.is_empty()),
                    move || {
                        view()
                            .absolute()
                            .top(px(7.0))
                            .right(px(14.0))
                            .size(px(7.0))
                            .rounded_full()
                            .bg(theme::accent_yellow)
                    },
                )),
        );
    }

    row
}

fn detail_card() -> nsh_core::element::View {
    view()
        .w_full()
        .rounded(px(16.0))
        .bg(theme::block_surface)
        .border_1()
        .border_color(theme::border_subtle)
        .p(px(theme::SPACING_MD))
        .gap(px(theme::SPACING_SM))
}

fn round_icon_badge(icon_src: ImageSrc, tint: fn() -> Hsla) -> impl IntoElement {
    view()
        .size(px(40.0))
        .rounded_full()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .bg(theme::header_pane)
        .border_1()
        .border_color(theme::border_subtle)
        .child(svg(icon_src).size(px(18.0)).text_color(tint))
}

fn collapsible_header(
    title: impl Fn() -> SharedString + 'static,
    collapsed: Signal<bool>,
) -> impl IntoElement {
    button()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .py(px(4.0))
        .active(|style| style.opacity(0.65))
        .on_press(move || collapsed.set(!collapsed.get()))
        .child(
            text(title)
                .text_size(px(theme::font_caption()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_muted),
        )
        .child(dynamic(move || {
            let chevron = if collapsed.get() {
                icon!("chevron-down")
            } else {
                icon!("chevron-up")
            };
            svg(chevron)
                .size(px(15.0))
                .text_color(theme::text_muted)
                .into_element()
        }))
}

fn activity_tab(
    host: BotActivityHost,
    items_collapsed: Signal<bool>,
    workers_collapsed: Signal<bool>,
) -> impl IntoElement {
    let items = host.items;
    let workers = host.workers;
    let today = host.today;
    let today_collapsed = host.today_collapsed;
    let suggestions = host.suggestions;
    let busy = host.busy;

    view()
        .w_full()
        .gap(px(theme::SPACING_LG))
        // Open items (collapsible)
        .child(
            view()
                .w_full()
                .gap(px(theme::SPACING_SM))
                .child(collapsible_header(
                    move || {
                        let count = items.with(Vec::len);
                        SharedString::from(copy::fill(
                            "Open items · {count}",
                            "进行中的事项 · {count}",
                            "進行中的事項 · {count}",
                            &[("count", count.to_string())],
                        ))
                    },
                    items_collapsed,
                ))
                .child(when(move || !items_collapsed.get(), {
                    let on_dismiss_item = host.on_dismiss_item.clone();
                    move || {
                        let on_dismiss_item = on_dismiss_item.clone();
                        view()
                            .w_full()
                            .gap(px(theme::SPACING_SM))
                            .child(when(
                                move || items.with(Vec::is_empty),
                                || {
                                    detail_card().child(
                                        text(copy::text(
                                            "No open items.",
                                            "暂无进行中的事项。",
                                            "暫無進行中的事項。",
                                        ))
                                        .text_size(px(theme::font_caption()))
                                        .text_color(theme::text_muted),
                                    )
                                },
                            ))
                            .child(each(
                                move || items.get(),
                                |item| item.id.clone(),
                                move |item, _| item_row(item, busy, on_dismiss_item.clone()),
                            ))
                    }
                })),
        )
        // Active workers (collapsible)
        .child(
            view()
                .w_full()
                .gap(px(theme::SPACING_SM))
                .child(collapsible_header(
                    move || {
                        let count = workers.with(Vec::len);
                        SharedString::from(copy::fill(
                            "Active workers · {count}",
                            "运行中的 Worker · {count}",
                            "執行中的 Worker · {count}",
                            &[("count", count.to_string())],
                        ))
                    },
                    workers_collapsed,
                ))
                .child(when(move || !workers_collapsed.get(), {
                    let on_open_session = host.on_open_worker_session.clone();
                    let on_open_diff = host.on_open_worker_diff.clone();
                    move || {
                        let on_open_session = on_open_session.clone();
                        let on_open_diff = on_open_diff.clone();
                        view()
                            .w_full()
                            .gap(px(theme::SPACING_SM))
                            .child(when(
                                move || workers.with(Vec::is_empty),
                                || {
                                    detail_card().child(
                                        text(copy::text(
                                            "No active worktree workers.",
                                            "当前没有运行中的工作树 Worker。",
                                            "目前沒有執行中的工作樹 Worker。",
                                        ))
                                        .text_size(px(theme::font_caption()))
                                        .text_color(theme::text_muted),
                                    )
                                },
                            ))
                            .child(each(
                                move || workers.get(),
                                |worker| worker.delegation_id.clone(),
                                move |worker, _| {
                                    worker_row(
                                        worker,
                                        busy,
                                        on_open_session.clone(),
                                        on_open_diff.clone(),
                                    )
                                },
                            ))
                    }
                })),
        )
        // Today (24h) digest (collapsible)
        .child(
            view()
                .w_full()
                .gap(px(theme::SPACING_SM))
                .child(collapsible_header(
                    move || {
                        SharedString::from(today.with(|t| {
                            copy::fill(
                                "Today (24h) · {delivered} delivered · {blockers} blockers",
                                "今日（24 小时）· 已交付 {delivered} · 阻塞 {blockers}",
                                "今日（24 小時）· 已交付 {delivered} · 阻塞 {blockers}",
                                &[
                                    ("delivered", t.delivered.len().to_string()),
                                    ("blockers", t.blockers.len().to_string()),
                                ],
                            )
                        }))
                    },
                    today_collapsed,
                ))
                .child(when(
                    move || !today_collapsed.get(),
                    move || {
                        detail_card()
                            .child(when(
                                move || today.with(|t| !t.blockers.is_empty()),
                                move || {
                                    text(move || {
                                        today.with(|t| {
                                            copy::fill(
                                                "Blockers: {list}",
                                                "阻塞项：{list}",
                                                "阻塞項：{list}",
                                                &[("list", t.blockers.join(" · "))],
                                            )
                                        })
                                    })
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::accent_red)
                                },
                            ))
                            .child(
                                text(move || {
                                    today.with(|t| {
                                        if t.delivered.is_empty() {
                                            copy::text(
                                                "No completed deliveries in the past 24 hours.",
                                                "过去 24 小时内暂无完成交付。",
                                                "過去 24 小時內暫無完成交付。",
                                            )
                                            .to_string()
                                        } else {
                                            copy::fill(
                                                "Delivered: {list}",
                                                "已交付：{list}",
                                                "已交付：{list}",
                                                &[("list", t.delivered.join(" · "))],
                                            )
                                        }
                                    })
                                })
                                .text_size(px(theme::font_caption()))
                                .text_color(theme::text_secondary),
                            )
                    },
                )),
        )
        // Up next proactive suggestions (when available)
        .child(when(move || suggestions.with(|list| !list.is_empty()), {
            let on_start = host.on_start_suggestion.clone();
            let on_dismiss = host.on_dismiss_suggestion.clone();
            move || {
                let on_start = on_start.clone();
                let on_dismiss = on_dismiss.clone();
                view()
                    .w_full()
                    .gap(px(theme::SPACING_SM))
                    .child(section_label(copy::text(
                        "Up next",
                        "下一步建议",
                        "下一步建議",
                    )))
                    .child(each(
                        move || suggestions.get(),
                        |sug| sug.id.clone(),
                        move |sug, _| {
                            suggestion_row(sug, busy, on_start.clone(), on_dismiss.clone())
                        },
                    ))
            }
        }))
}

fn needs_you_tab(host: BotActivityHost) -> impl IntoElement {
    let needs_you = host.needs_you;
    let busy = host.busy;
    let autonomy = host.autonomy_label;
    let reply_style = host.reply_style_label;
    let execution_policy = host.execution_policy_label;

    view()
        .w_full()
        .gap(px(theme::SPACING_LG))
        .child(
            view()
                .w_full()
                .gap(px(theme::SPACING_SM))
                .child(section_label(copy::text(
                    "Needs you",
                    "待你确认",
                    "待你確認",
                )))
                .child(when(
                    move || needs_you.with(Vec::is_empty),
                    || {
                        detail_card().child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(theme::SPACING_SM))
                                .child(round_icon_badge(icon!("check"), theme::accent_green))
                                .child(
                                    text(copy::text(
                                        "All caught up — nothing waiting on you.",
                                        "暂无待你确认的事项。",
                                        "暫無待你確認的事項。",
                                    ))
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::text_secondary),
                                ),
                        )
                    },
                ))
                .child(each(
                    move || needs_you.get(),
                    |card| card.id.clone(),
                    move |card, _| {
                        bot_needs_you_card(
                            card,
                            busy,
                            host.on_open_needs_you_session.clone(),
                            host.on_approve_needs_you.clone(),
                            host.on_snooze_needs_you.clone(),
                            host.on_snooze_needs_you_until.clone(),
                            host.on_dismiss_needs_you.clone(),
                        )
                    },
                )),
        )
        .child(
            view()
                .w_full()
                .gap(px(theme::SPACING_SM))
                .child(section_label(copy::text(
                    "Autonomy & policy",
                    "自主权限与策略",
                    "自主權限與策略",
                )))
                .child(
                    detail_card()
                        .child(info_row(
                            icon!("shield-alert"),
                            copy::text("Autonomy", "自主级别", "自主級別"),
                            move || autonomy.get(),
                        ))
                        .child(info_row(
                            icon!("message-square"),
                            copy::text("Reply style", "回复风格", "回覆風格"),
                            move || reply_style.get(),
                        ))
                        .child(info_row(
                            icon!("workflow"),
                            copy::text("Execution policy", "执行策略", "執行策略"),
                            move || execution_policy.get(),
                        )),
                ),
        )
}

fn runtime_tab(host: BotActivityHost) -> impl IntoElement {
    let authority_host = host.authority_host_label;
    let is_headless = host.is_headless_server;
    let is_paused = host.is_paused;
    let projects = host.authorized_projects;
    let memory = host.memory;
    let busy = host.busy;
    let on_toggle_look = host.on_toggle_look_around.clone();

    view()
        .w_full()
        .gap(px(theme::SPACING_LG))
        .child(
            view()
                .w_full()
                .gap(px(theme::SPACING_SM))
                .child(section_label(copy::text(
                    "Authority host",
                    "托管主机",
                    "託管主機",
                )))
                .child(
                    detail_card().child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(theme::SPACING_MD))
                            .child(round_icon_badge(icon!("server"), theme::primary))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .gap(px(2.0))
                                    .child(
                                        text(move || {
                                            if is_headless.get() {
                                                copy::text("Always-on Home", "常驻主机", "常駐主機")
                                            } else {
                                                copy::text("Desktop Home", "桌面主机", "桌面主機")
                                            }
                                        })
                                        .text_size(px(theme::font_detail()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme::foreground),
                                    )
                                    .child(
                                        text(move || authority_host.get())
                                            .truncate()
                                            .text_size(px(theme::font_caption()))
                                            .text_color(theme::text_muted),
                                    ),
                            )
                            .child(surface::badge(
                                move || {
                                    SharedString::from(if is_paused.get() {
                                        copy::text("Paused", "已暂停", "已暫停")
                                    } else {
                                        copy::text("Active", "运行中", "執行中")
                                    })
                                },
                                theme::text_secondary,
                            )),
                    ),
                ),
        )
        .child(
            view()
                .w_full()
                .gap(px(theme::SPACING_SM))
                .child(section_label(copy::text(
                    "Authorized projects",
                    "已授权项目",
                    "已授權專案",
                )))
                .child(
                    detail_card()
                        .child(when(
                            move || projects.with(Vec::is_empty),
                            || {
                                text(copy::text(
                                    "No external projects authorized yet.",
                                    "尚未授权外部项目。",
                                    "尚未授權外部專案。",
                                ))
                                .text_size(px(theme::font_caption()))
                                .text_color(theme::text_muted)
                            },
                        ))
                        .child(each(
                            move || projects.get(),
                            |name| name.clone(),
                            move |name, _| {
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(theme::SPACING_SM))
                                    .child(round_icon_badge(
                                        icon!("folder-open"),
                                        theme::text_secondary,
                                    ))
                                    .child(
                                        text(move || name.get())
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .truncate()
                                            .text_size(px(theme::font_detail()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme::foreground),
                                    )
                            },
                        )),
                ),
        )
        .child(
            view()
                .w_full()
                .gap(px(theme::SPACING_SM))
                .child(section_label(copy::text(
                    "Proactive routine",
                    "定时巡检",
                    "定時巡檢",
                )))
                .child(
                    detail_card().child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(theme::SPACING_SM))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(theme::SPACING_SM))
                                    .child(round_icon_badge(icon!("clock"), theme::text_secondary))
                                    .child(
                                        text(move || {
                                            memory.with(|m| {
                                                if m.look_around_enabled {
                                                    copy::fill(
                                                        "Look around: every {minutes}m",
                                                        "定时巡检：每 {minutes} 分钟",
                                                        "定時巡檢：每 {minutes} 分鐘",
                                                        &[(
                                                            "minutes",
                                                            m.look_around_interval_minutes
                                                                .to_string(),
                                                        )],
                                                    )
                                                } else {
                                                    copy::text(
                                                        "Look around: off",
                                                        "定时巡检：已关闭",
                                                        "定時巡檢：已關閉",
                                                    )
                                                    .to_string()
                                                }
                                            })
                                        })
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .truncate()
                                        .text_size(px(theme::font_caption()))
                                        .text_color(theme::text_secondary),
                                    ),
                            )
                            .child(
                                action::tonal(
                                    copy::text("Toggle routine", "切换巡检", "切換巡檢"),
                                    move || {
                                        let next = memory.with(|m| !m.look_around_enabled);
                                        on_toggle_look(next);
                                    },
                                )
                                .h(px(theme::SEGMENT_HEIGHT))
                                .disabled(move || busy.get()),
                            ),
                    ),
                ),
        )
}

fn memory_tab(host: BotActivityHost) -> impl IntoElement {
    let description = host.description;
    let memory = host.memory;
    let dream = host.dream;

    view()
        .w_full()
        .gap(px(theme::SPACING_LG))
        .child(when(
            move || description.with(|d| !d.trim().is_empty()),
            move || {
                view()
                    .w_full()
                    .gap(px(theme::SPACING_SM))
                    .child(section_label(copy::text("Identity", "身份说明", "身份說明")))
                    .child(
                        detail_card().child(
                            text(move || description.get())
                                .text_size(px(theme::font_caption()))
                                .line_height(theme::line_height_for(theme::font_caption()))
                                .text_color(theme::text_secondary),
                        ),
                    )
            },
        ))
        .child(
            view()
                .w_full()
                .gap(px(theme::SPACING_SM))
                .child(section_label(copy::text(
                    "Long-term memory",
                    "长期记忆",
                    "長期記憶",
                )))
                .child(
                    detail_card()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(theme::SPACING_SM))
                                .child(round_icon_badge(icon!("brain"), theme::primary))
                                .child(
                                    text(move || {
                                        memory.with(|m| {
                                            copy::fill(
                                                "MEMORY.md · {lines}/{max_lines} lines · {kib}/{max_kib} KiB",
                                                "MEMORY.md · {lines}/{max_lines} 行 · {kib}/{max_kib} KiB",
                                                "MEMORY.md · {lines}/{max_lines} 行 · {kib}/{max_kib} KiB",
                                                &[
                                                    ("lines", m.global_lines.to_string()),
                                                    ("max_lines", m.global_max_lines.to_string()),
                                                    ("kib", m.global_kib.to_string()),
                                                    ("max_kib", m.global_max_kib.to_string()),
                                                ],
                                            )
                                        })
                                    })
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(theme::font_detail()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::foreground),
                                ),
                        )
                        .child(when(
                            move || dream.with(|d| d.scanned_sessions > 0),
                            move || {
                                text(move || {
                                    dream.with(|d| {
                                        copy::fill(
                                            "DREAM · {sessions} sessions · {candidates} candidates · {applied} applied",
                                            "DREAM · {sessions} 个会话 · {candidates} 条候选 · 已应用 {applied} 条",
                                            "DREAM · {sessions} 個工作階段 · {candidates} 條候選 · 已套用 {applied} 條",
                                            &[
                                                ("sessions", d.scanned_sessions.to_string()),
                                                ("candidates", d.candidate_count.to_string()),
                                                ("applied", d.applied_count.to_string()),
                                            ],
                                        )
                                    })
                                })
                                .text_size(px(theme::font_caption()))
                                .text_color(theme::text_muted)
                            },
                        ))
                        .child(when(
                            move || memory.with(|m| m.has_soul_drift),
                            || {
                                text(copy::text(
                                    "SOUL.md changed on disk — review on Desktop.",
                                    "SOUL.md 在磁盘上被修改，请在桌面端确认。",
                                    "SOUL.md 在磁碟上被修改，請在桌面端確認。",
                                ))
                                .text_size(px(theme::font_caption()))
                                .text_color(theme::accent_red)
                            },
                        ))
                        .child(when(
                            move || memory.with(|m| !m.excerpt.is_empty()),
                            move || {
                                text(move || memory.with(|m| m.excerpt.clone()))
                                    .text_size(px(theme::font_caption()))
                                    .line_height(theme::line_height_for(theme::font_caption()))
                                    .text_color(theme::text_secondary)
                            },
                        )),
                ),
        )
}

fn controls_tab(host: BotActivityHost) -> impl IntoElement {
    let bot_id = host.bot_id;
    let is_paused = host.is_paused;
    let rooms = host.rooms;
    let busy = host.busy;
    let open = host.open;
    let on_toggle_pause = host.on_toggle_pause.clone();
    let on_start_fresh = host.on_start_fresh.clone();
    let on_refresh = host.on_refresh.clone();

    view()
        .w_full()
        .gap(px(theme::SPACING_LG))
        .child(when(
            move || rooms.with(|list| !list.is_empty()),
            move || {
                view()
                    .w_full()
                    .gap(px(theme::SPACING_SM))
                    .child(section_label(copy::text(
                        "Bot rooms",
                        "Bot 协作房间",
                        "Bot 協作房間",
                    )))
                    .child(each(
                        move || rooms.get(),
                        |room| room.id.clone(),
                        move |room, _| room_row(room),
                    ))
            },
        ))
        .child(
            view()
                .w_full()
                .gap(px(theme::SPACING_SM))
                .child(section_label(copy::text(
                    "Session controls",
                    "会话控制",
                    "工作階段控制",
                )))
                .child(
                    detail_card()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(theme::SPACING_SM))
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .flex_row()
                                        .items_center()
                                        .gap(px(theme::SPACING_SM))
                                        .child(round_icon_badge(
                                            icon!("pause"),
                                            theme::text_secondary,
                                        ))
                                        .child(
                                            view()
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .child(
                                                    text(move || {
                                                        if is_paused.get() {
                                                            copy::text(
                                                                "Bot is paused",
                                                                "Bot 已暂停",
                                                                "Bot 已暫停",
                                                            )
                                                        } else {
                                                            copy::text(
                                                                "Bot is active",
                                                                "Bot 运行中",
                                                                "Bot 執行中",
                                                            )
                                                        }
                                                    })
                                                    .text_size(px(theme::font_detail()))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme::foreground),
                                                )
                                                .child(
                                                    text(copy::text(
                                                        "Pause proactive routines and background runs.",
                                                        "暂停例行巡检与后台任务。",
                                                        "暫停例行巡檢與背景任務。",
                                                    ))
                                                    .text_size(px(theme::font_caption()))
                                                    .text_color(theme::text_muted),
                                                ),
                                        ),
                                )
                                .child(
                                    action::tonal(
                                        copy::text(
                                            "Pause / Resume",
                                            "暂停 / 恢复",
                                            "暫停 / 恢復",
                                        ),
                                        move || {
                                            let id = bot_id.get_untracked().to_string();
                                            let next_paused = !is_paused.get_untracked();
                                            if !id.is_empty() {
                                                on_toggle_pause(&id, next_paused);
                                            }
                                        },
                                    )
                                    .h(px(theme::SEGMENT_HEIGHT))
                                    .disabled(move || busy.get()),
                                ),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(theme::SPACING_SM))
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .flex_row()
                                        .items_center()
                                        .gap(px(theme::SPACING_SM))
                                        .child(round_icon_badge(
                                            icon!("rotate-ccw"),
                                            theme::text_secondary,
                                        ))
                                        .child(
                                            view()
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .child(
                                                    text(copy::text(
                                                        "Start fresh",
                                                        "新开对话",
                                                        "新開對話",
                                                    ))
                                                    .text_size(px(theme::font_detail()))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme::foreground),
                                                )
                                                .child(
                                                    text(copy::text(
                                                        "Starts a clean thread while keeping memory.",
                                                        "保留长期记忆并开启全新对话。",
                                                        "保留長期記憶並開啟全新對話。",
                                                    ))
                                                    .text_size(px(theme::font_caption()))
                                                    .text_color(theme::text_muted),
                                                ),
                                        ),
                                )
                                .child(
                                    action::tonal(
                                        copy::text("Start fresh", "新开对话", "新開對話"),
                                        move || {
                                            let id = bot_id.get_untracked().to_string();
                                            if !id.is_empty() {
                                                open.set(false);
                                                on_start_fresh(&id);
                                            }
                                        },
                                    )
                                    .h(px(theme::SEGMENT_HEIGHT))
                                    .disabled(move || busy.get()),
                                ),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(theme::SPACING_SM))
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .flex_row()
                                        .items_center()
                                        .gap(px(theme::SPACING_SM))
                                        .child(round_icon_badge(
                                            icon!("refresh"),
                                            theme::text_secondary,
                                        ))
                                        .child(
                                            text(copy::text(
                                                "Sync latest status",
                                                "同步最新状态",
                                                "同步最新狀態",
                                            ))
                                            .text_size(px(theme::font_detail()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme::foreground),
                                        ),
                                )
                                .child(
                                    action::tonal(
                                        copy::text("Refresh", "刷新", "重新整理"),
                                        move || on_refresh(),
                                    )
                                    .h(px(theme::SEGMENT_HEIGHT))
                                    .disabled(move || busy.get()),
                                ),
                        ),
                ),
        )
}

fn info_row(
    icon_src: ImageSrc,
    label: &'static str,
    value: impl Fn() -> SharedString + 'static,
) -> impl IntoElement {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_MD))
        .child(round_icon_badge(icon_src, theme::text_secondary))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(2.0))
                .child(
                    text(label)
                        .text_size(px(theme::font_caption()))
                        .text_color(theme::text_muted),
                )
                .child(
                    text(value)
                        .truncate()
                        .text_size(px(theme::font_detail()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground),
                ),
        )
}

fn section_label(label: &'static str) -> impl IntoElement {
    text(label)
        .text_size(px(theme::font_caption()))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::text_muted)
}

fn room_row(room: ReadSignal<BotRoomRowView>) -> impl IntoElement {
    detail_card().child(
        view()
            .flex_row()
            .items_center()
            .gap(px(theme::SPACING_SM))
            .child(round_icon_badge(icon!("message-square"), theme::primary))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(2.0))
                    .child(
                        text(move || room.with(|r| r.title.clone()))
                            .truncate()
                            .text_size(px(theme::font_detail()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::foreground),
                    )
                    .child(
                        text(move || {
                            room.with(|r| match &r.last_addressed_name {
                                Some(last) => copy::fill(
                                    "Lead: {lead} · Sticky: @{last}",
                                    "主控：{lead} · 粘性：@{last}",
                                    "主控：{lead} · 黏性：@{last}",
                                    &[("lead", r.lead_name.clone()), ("last", last.clone())],
                                ),
                                None => copy::fill(
                                    "Lead: {lead}",
                                    "主控：{lead}",
                                    "主控：{lead}",
                                    &[("lead", r.lead_name.clone())],
                                ),
                            })
                        })
                        .truncate()
                        .text_size(px(theme::font_caption()))
                        .text_color(theme::text_muted),
                    ),
            )
            .child(surface::badge(
                move || {
                    SharedString::from(room.with(|r| {
                        copy::fill(
                            "{count} bots",
                            "{count} 个 Bot",
                            "{count} 個 Bot",
                            &[("count", r.member_count.to_string())],
                        )
                    }))
                },
                theme::text_secondary,
            )),
    )
}

fn worker_row(
    worker: ReadSignal<BotWorkerRowView>,
    busy: Signal<bool>,
    on_open_session: Rc<dyn Fn(&str)>,
    on_open_diff: Rc<dyn Fn(&str)>,
) -> impl IntoElement {
    let child_session_id = worker.with(|w| w.child_session_id.clone());

    detail_card()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(round_icon_badge(icon!("git-branch"), theme::accent_green))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            text(move || worker.with(|w| w.title.clone()))
                                .truncate()
                                .text_size(px(theme::font_detail()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::foreground),
                        )
                        .child(
                            text(move || {
                                worker.with(|w| {
                                    if w.human_controlled {
                                        copy::text("Human", "人工接管", "人工接管").to_string()
                                    } else {
                                        w.status.clone()
                                    }
                                })
                            })
                            .truncate()
                            .text_size(px(theme::font_caption()))
                            .text_color(theme::text_muted),
                        ),
                ),
        )
        .child(when(move || child_session_id.is_some(), {
            let sid = worker
                .with(|w| w.child_session_id.clone())
                .unwrap_or_default();
            let on_open_session = on_open_session.clone();
            let on_open_diff = on_open_diff.clone();
            move || {
                let sid_a = sid.clone();
                let sid_b = sid.clone();
                let on_open_session = on_open_session.clone();
                let on_open_diff = on_open_diff.clone();
                view()
                    .flex_row()
                    .gap(px(theme::SPACING_SM))
                    .child(
                        action::solid(
                            copy::text("Open session", "打开会话", "開啟會話"),
                            move || on_open_session(&sid_a),
                        )
                        .h(px(theme::SEGMENT_HEIGHT))
                        .disabled(move || busy.get()),
                    )
                    .child(
                        action::tonal(
                            copy::text("Git diff", "查看变更", "檢視變更"),
                            move || on_open_diff(&sid_b),
                        )
                        .h(px(theme::SEGMENT_HEIGHT))
                        .disabled(move || busy.get()),
                    )
            }
        }))
}

fn item_row(
    item: ReadSignal<BotItemRowView>,
    busy: Signal<bool>,
    on_dismiss: Rc<dyn Fn(&str)>,
) -> impl IntoElement {
    let item_id = item.with(|i| i.id.clone());

    detail_card().child(
        view()
            .flex_row()
            .items_center()
            .gap(px(theme::SPACING_SM))
            .child(round_icon_badge(icon!("list-checks"), theme::primary))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(2.0))
                    .child(
                        text(move || item.with(|i| format!("#{} {}", i.number, i.title)))
                            .truncate()
                            .text_size(px(theme::font_detail()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::foreground),
                    )
                    .child(
                        text(move || item.with(|i| i.status.clone()))
                            .truncate()
                            .text_size(px(theme::font_caption()))
                            .text_color(theme::text_muted),
                    ),
            )
            .child(
                action::tonal(copy::text("Dismiss", "忽略", "忽略"), move || {
                    on_dismiss(&item_id)
                })
                .h(px(theme::SEGMENT_HEIGHT))
                .disabled(move || busy.get()),
            ),
    )
}

fn suggestion_row(
    suggestion: ReadSignal<BotUpNextRowView>,
    busy: Signal<bool>,
    on_start: Rc<dyn Fn(&str)>,
    on_dismiss: Rc<dyn Fn(&str)>,
) -> impl IntoElement {
    let sug_id_a = suggestion.with(|s| s.id.clone());
    let sug_id_b = sug_id_a.clone();

    detail_card()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(round_icon_badge(icon!("sparkles"), theme::primary))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            text(move || suggestion.with(|s| s.title.clone()))
                                .truncate()
                                .text_size(px(theme::font_detail()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::foreground),
                        )
                        .child(when(
                            move || suggestion.with(|s| !s.detail.is_empty()),
                            move || {
                                text(move || suggestion.with(|s| s.detail.clone()))
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::text_secondary)
                            },
                        )),
                ),
        )
        .child(
            view()
                .flex_row()
                .gap(px(theme::SPACING_SM))
                .child(
                    action::solid(copy::text("Start", "开始", "開始"), move || {
                        on_start(&sug_id_a)
                    })
                    .h(px(theme::SEGMENT_HEIGHT))
                    .disabled(move || busy.get()),
                )
                .child(
                    action::tonal(copy::text("Dismiss", "忽略", "忽略"), move || {
                        on_dismiss(&sug_id_b)
                    })
                    .h(px(theme::SEGMENT_HEIGHT))
                    .disabled(move || busy.get()),
                ),
        )
}

fn bot_needs_you_card(
    card: ReadSignal<NeedsYouCardView>,
    busy: Signal<bool>,
    on_open: Rc<dyn Fn(&str)>,
    on_approve: Rc<dyn Fn(&str)>,
    on_snooze: Rc<dyn Fn(&str)>,
    on_snooze_until: Option<SnoozeUntilCallback>,
    on_dismiss: Rc<dyn Fn(&str)>,
) -> impl IntoElement {
    let card_id = card.with(|c| c.id.clone());
    let target_session = card.with(|c| c.target_session_id.clone());
    let approve_id = card_id.clone();
    let snooze_id = card_id.clone();
    let dismiss_id = card_id.clone();
    let presets = card.with(|c| c.snooze_presets.clone());

    detail_card()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(round_icon_badge(
                    icon!("shield-alert"),
                    theme::accent_yellow,
                ))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            text(move || card.with(|c| c.title.clone()))
                                .text_size(px(theme::font_detail()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::foreground),
                        )
                        .child(when(
                            move || card.with(|c| !c.detail.is_empty()),
                            move || {
                                text(move || card.with(|c| c.detail.clone()))
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::text_secondary)
                            },
                        )),
                ),
        )
        .child({
            let mut row = view()
                .flex_row()
                .flex_wrap()
                .gap(px(theme::SPACING_SM))
                .child(when(move || card.with(|c| c.can_approve), {
                    let approve_id = approve_id.clone();
                    let on_approve = on_approve.clone();
                    move || {
                        let approve_id = approve_id.clone();
                        let on_approve = on_approve.clone();
                        action::solid(copy::text("Approve", "批准", "核准"), move || {
                            on_approve(&approve_id)
                        })
                        .h(px(theme::SEGMENT_HEIGHT))
                        .disabled(move || busy.get())
                    }
                }));

            if card.with(|c| c.can_snooze) {
                if let Some(on_until) = on_snooze_until.clone()
                    && !presets.is_empty()
                {
                    for preset in presets {
                        let pid = snooze_id.clone();
                        let on_until = on_until.clone();
                        let until_ms = preset.until_ms;
                        row = row.child(
                            action::tonal(SharedString::from(preset.label), move || {
                                on_until(&pid, until_ms)
                            })
                            .h(px(theme::SEGMENT_HEIGHT))
                            .disabled(move || busy.get()),
                        );
                    }
                } else {
                    let snooze_id = snooze_id.clone();
                    let on_snooze = on_snooze.clone();
                    row = row.child(
                        action::tonal(
                            copy::text("Snooze", "稍后提醒", "稍後提醒"),
                            move || on_snooze(&snooze_id),
                        )
                        .h(px(theme::SEGMENT_HEIGHT))
                        .disabled(move || busy.get()),
                    );
                }
            }

            row.child(when(move || card.with(|c| c.can_dismiss), {
                let dismiss_id = dismiss_id.clone();
                let on_dismiss = on_dismiss.clone();
                move || {
                    let dismiss_id = dismiss_id.clone();
                    let on_dismiss = on_dismiss.clone();
                    action::tonal(copy::text("Dismiss", "忽略", "忽略"), move || {
                        on_dismiss(&dismiss_id)
                    })
                    .h(px(theme::SEGMENT_HEIGHT))
                    .disabled(move || busy.get())
                }
            }))
            .child({
                let has_session = !target_session.is_empty();
                let target_session = target_session.clone();
                let on_open = on_open.clone();
                when(
                    move || has_session,
                    move || {
                        let target_session = target_session.clone();
                        let on_open = on_open.clone();
                        action::tonal(
                            copy::text("Open session", "打开会话", "開啟會話"),
                            move || on_open(&target_session),
                        )
                        .h(px(theme::SEGMENT_HEIGHT))
                        .disabled(move || busy.get())
                    },
                )
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bot_memory_summary_defaults_are_clean() {
        let summary = BotMemorySummaryView {
            global_lines: 42,
            global_max_lines: 200,
            global_kib: 4,
            global_max_kib: 24,
            has_soul_drift: false,
            excerpt: "Prefer worktrees for risky edits.".to_string(),
            look_around_enabled: true,
            look_around_interval_minutes: 30,
        };
        assert_eq!(summary.global_lines, 42);
        assert!(summary.look_around_enabled);
    }

    #[test]
    fn bot_today_and_up_next_views_are_compact() {
        let today = BotTodaySummaryView {
            delivered: vec!["Fix reconnect race".to_string()],
            blockers: vec!["Approve deploy".to_string()],
        };
        let suggestion = BotUpNextRowView {
            id: "sug-1".to_string(),
            title: "Clean stale worktree".to_string(),
            detail: "Untouched for 9 days.".to_string(),
        };
        assert_eq!(today.delivered.len(), 1);
        assert_eq!(today.blockers.len(), 1);
        assert_eq!(suggestion.id, "sug-1");
    }

    #[test]
    fn bot_room_and_dream_views_capture_phase3_state() {
        let room = BotRoomRowView {
            id: "room-1".to_string(),
            title: "Release Room".to_string(),
            member_count: 2,
            lead_name: "Nova".to_string(),
            last_addressed_name: Some("Atlas".to_string()),
        };
        let dream = BotDreamSummaryView {
            scanned_sessions: 5,
            candidate_count: 2,
            applied_count: 1,
        };
        assert_eq!(room.member_count, 2);
        assert_eq!(room.last_addressed_name.as_deref(), Some("Atlas"));
        assert_eq!(dream.candidate_count, 2);
    }
}
