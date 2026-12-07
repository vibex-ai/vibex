//! Collapsible `Bots` section rendered above `Projects` in the desktop left
//! sidebar. Preserves calm visual hierarchy: quiet at rest, priority badges when
//! collapsed (`Needs you` > `Working` > quiet), and quick `Pause All` / `Hide
//! bot worktrees` / `+ New Bot` controls.

use std::rc::Rc;

use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use vibex_core::{BotExpressionState, BotId};
use vibex_desktop_model::{BotSidebarCollapsedBadge, BotSidebarEntry, BotSidebarProjection};
use vibex_ui::{BOT_CARD_ACCENT_STRIPE_PX, bot_expression_label_for_locale};

use crate::bot_avatar::{bot_accent_color, render_bot_avatar};
use crate::locale::{shared_locale, text, text_filled};

/// Callbacks supplied by the root desktop shell for the `Bots` sidebar section.
#[derive(Clone)]
pub struct BotSidebarActions {
    pub on_toggle_collapsed: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_open_create_dialog: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_select_bot: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_toggle_pause_all: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_toggle_hide_bot_worktrees: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_open_needs_you: Rc<dyn Fn(&mut Window, &mut App)>,
}

pub fn render_bot_sidebar_section(
    projection: &BotSidebarProjection,
    collapsed: bool,
    hide_bot_worktrees: bool,
    actions: BotSidebarActions,
    cx: &App,
) -> AnyElement {
    let border_color = cx.theme().sidebar_border;
    let muted_fg = cx.theme().muted_foreground;
    let fg = cx.theme().sidebar_foreground;
    let accent = cx.theme().accent;
    let warning = cx.theme().warning;

    let toggle_collapsed = actions.on_toggle_collapsed.clone();
    let open_create = actions.on_open_create_dialog.clone();
    let toggle_pause_all = actions.on_toggle_pause_all.clone();
    let toggle_hide_wt = actions.on_toggle_hide_bot_worktrees.clone();
    let open_needs_you = actions.on_open_needs_you.clone();

    let chevron = if collapsed {
        IconName::ChevronRight
    } else {
        IconName::ChevronDown
    };

    let mut header = h_flex()
        .id("bot-sidebar-header")
        .w_full()
        .h(px(28.0))
        .px_3()
        .items_center()
        .justify_between()
        .gap_1()
        .child(
            h_flex()
                .id("bot-sidebar-collapse-trigger")
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_1p5()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    (toggle_collapsed)(window, cx);
                })
                .child(Icon::new(chevron).xsmall().text_color(muted_fg))
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(muted_fg)
                        .child(text("Bots", "机器人", "機器人")),
                )
                .when(collapsed, |row| match projection.collapsed_badge {
                    BotSidebarCollapsedBadge::NeedsYou(count) => row.child(
                        div()
                            .px_1p5()
                            .py(px(1.0))
                            .rounded_full()
                            .bg(warning.opacity(0.18))
                            .text_color(warning)
                            .text_xs()
                            .font_semibold()
                            .child(text_filled(
                                "{count} needs you",
                                "{count} 项待你处理",
                                "{count} 項待你處理",
                                &[("count", count.to_string())],
                            )),
                    ),
                    BotSidebarCollapsedBadge::Working(count) => row.child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(div().size(px(6.0)).rounded_full().bg(accent))
                            .child(div().text_xs().text_color(muted_fg).child(text_filled(
                                "{count} active",
                                "{count} 个运行中",
                                "{count} 個執行中",
                                &[("count", count.to_string())],
                            ))),
                    ),
                    BotSidebarCollapsedBadge::Quiet => row,
                }),
        );

    let mut header_actions = h_flex().flex_none().items_center().gap_1();
    if !projection.entries.is_empty() {
        let pause_label = if projection.all_paused {
            text("All paused", "已全部暂停", "已全部暫停")
        } else {
            text("Pause All", "全部暂停", "全部暫停")
        };
        header_actions = header_actions.child(
            Button::new("bot-sidebar-pause-all")
                .xsmall()
                .ghost()
                .label(pause_label)
                .on_click(move |_, window, cx| {
                    (toggle_pause_all)(window, cx);
                }),
        );
    }
    header_actions = header_actions.child(
        Button::new("bot-sidebar-new")
            .xsmall()
            .ghost()
            .icon(IconName::Plus)
            .tooltip(text("New Bot", "新建 Bot", "新建 Bot"))
            .on_click(move |_, window, cx| {
                (open_create)(window, cx);
            }),
    );
    header = header.child(header_actions);

    let mut section = v_flex()
        .id("bot-sidebar-section")
        .w_full()
        .flex_none()
        .pb_2()
        .mb_1()
        .border_b_1()
        .border_color(border_color)
        .child(header);

    if collapsed {
        return section.into_any_element();
    }

    if projection.total_needs_you > 0 {
        section = section.child(
            div().px_3().pb_1().child(
                h_flex()
                    .id("bot-sidebar-needs-you-banner")
                    .w_full()
                    .px_2p5()
                    .py_1()
                    .rounded(px(6.0))
                    .bg(warning.opacity(0.14))
                    .border_1()
                    .border_color(warning.opacity(0.32))
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        (open_needs_you)(window, cx);
                    })
                    .child(div().text_xs().font_medium().text_color(fg).child(text(
                        "Needs you",
                        "待你处理",
                        "待你處理",
                    )))
                    .child(
                        div()
                            .px_1p5()
                            .rounded_full()
                            .bg(warning)
                            .text_color(cx.theme().background)
                            .text_xs()
                            .font_semibold()
                            .child(projection.total_needs_you.to_string()),
                    ),
            ),
        );
    }

    if projection.entries.is_empty() {
        let open_create_empty = actions.on_open_create_dialog.clone();
        section = section.child(
            div().px_3().py_1().child(
                Button::new("bot-sidebar-create-first")
                    .small()
                    .ghost()
                    .w_full()
                    .justify_start()
                    .icon(IconName::Bot)
                    .label(text("New Bot", "新建 Bot", "新建 Bot"))
                    .on_click(move |_, window, cx| {
                        (open_create_empty)(window, cx);
                    }),
            ),
        );
    } else {
        let mut rows = v_flex().w_full().gap(px(2.0)).px_2();
        for entry in &projection.entries {
            rows = rows.child(render_bot_sidebar_row(
                entry,
                actions.on_select_bot.clone(),
                cx,
            ));
        }
        section = section.child(rows);

        // Quiet worktree fold control at the bottom of the Bots section.
        let filter_label = if hide_bot_worktrees {
            text(
                "Bot worktrees hidden",
                "已隐藏 Bot 工作树",
                "已隱藏 Bot 工作樹",
            )
        } else {
            text(
                "Showing bot worktrees",
                "显示 Bot 工作树",
                "顯示 Bot 工作樹",
            )
        };
        section = section.child(
            h_flex().w_full().px_3().pt_1().justify_end().child(
                Button::new("bot-sidebar-worktree-filter")
                    .xsmall()
                    .ghost()
                    .label(filter_label)
                    .on_click(move |_, window, cx| {
                        (toggle_hide_wt)(window, cx);
                    }),
            ),
        );
    }

    section.into_any_element()
}

fn render_bot_sidebar_row(
    entry: &BotSidebarEntry,
    on_select: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    cx: &App,
) -> AnyElement {
    let locale = shared_locale();
    let bot_id = entry.bot_id.clone();
    let accent = bot_accent_color(entry.avatar.tile_color);
    let warning = cx.theme().warning;
    let muted_fg = cx.theme().muted_foreground;
    let fg = cx.theme().sidebar_foreground;
    let hover_bg = cx.theme().sidebar_accent.opacity(0.6);
    let selected_bg = cx.theme().sidebar_accent;

    let subtitle: Option<String> = if entry.needs_you_count > 0 {
        Some(text_filled(
            "Needs you · {count}",
            "待你处理 · {count}",
            "待你處理 · {count}",
            &[("count", entry.needs_you_count.to_string())],
        ))
    } else if entry.paused {
        Some(text("Paused", "已暂停", "已暫停").to_string())
    } else if entry.active_workers == 1 {
        Some(text_filled(
            "Working · {count} worker",
            "工作中 · {count} 个工作代理",
            "工作中 · {count} 個工作代理",
            &[("count", "1".to_string())],
        ))
    } else if entry.active_workers > 1 {
        Some(text_filled(
            "Working · {count} workers",
            "工作中 · {count} 个工作代理",
            "工作中 · {count} 個工作代理",
            &[("count", entry.active_workers.to_string())],
        ))
    } else if entry.expression == BotExpressionState::Working {
        Some(bot_expression_label_for_locale(entry.expression, locale).to_string())
    } else {
        None
    };

    let row_id = SharedString::from(format!("bot-sidebar-row-{}", entry.bot_id.as_str()));

    h_flex()
        .id(row_id)
        .relative()
        .w_full()
        .px_2()
        .py_1p5()
        .rounded(px(6.0))
        .items_center()
        .gap_2()
        .cursor_pointer()
        .when(entry.selected, |row| row.bg(selected_bg))
        .hover(move |style| style.bg(hover_bg))
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            (on_select)(bot_id.clone(), window, cx);
        })
        // Subtle 2px Bot identity accent stripe when selected or active.
        .when(
            entry.selected || entry.expression == BotExpressionState::Working,
            |row| {
                row.child(
                    div()
                        .w(px(BOT_CARD_ACCENT_STRIPE_PX))
                        .h(px(18.0))
                        .rounded_full()
                        .flex_none()
                        .bg(accent),
                )
            },
        )
        .child(render_bot_avatar(&entry.avatar, entry.expression, 24.0, cx))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(1.0))
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .truncate()
                        .text_color(if entry.paused { muted_fg } else { fg })
                        .child(entry.name.clone()),
                )
                .when_some(subtitle, |col, sub| {
                    col.child(
                        div()
                            .text_xs()
                            .truncate()
                            .text_color(if entry.needs_you_count > 0 {
                                warning
                            } else {
                                muted_fg
                            })
                            .child(sub),
                    )
                }),
        )
        .when(entry.needs_you_count > 0, |row| {
            row.child(
                div()
                    .flex_none()
                    .px_1p5()
                    .py(px(1.0))
                    .rounded_full()
                    .bg(warning.opacity(0.2))
                    .text_color(warning)
                    .text_xs()
                    .font_semibold()
                    .child(entry.needs_you_count.to_string()),
            )
        })
        .into_any_element()
}
