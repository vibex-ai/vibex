//! Collapsible `Bots` section rendered above `Projects` in the desktop left
//! sidebar. Preserves calm visual hierarchy: quiet at rest, priority badges when
//! collapsed (`Needs you` > `Working` > quiet), and quick `Pause All` / `Hide
//! bot worktrees` / `+ New Bot` controls.

use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, rgba,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use vibex_core::{BotAvatar, BotExpressionState, BotId, BotRecord, BotStatusSnapshot};
use vibex_desktop_model::{BotSidebarCollapsedBadge, BotSidebarEntry, BotSidebarProjection};
use vibex_ui::{BOT_CARD_ACCENT_STRIPE_PX, bot_expression_label_for_locale};

use crate::bot_avatar::{bot_accent_color, render_bot_avatar};
use crate::locale::{shared_locale, text, text_filled};

/// Threshold after which an inactive Bot with no active workers or pending
/// `Needs you` items is surfaced in the quiet `Idle Bots` cleanup card (30d).
pub const BOT_IDLE_THRESHOLD_MS: i64 = 30 * 24 * 60 * 60 * 1_000;

/// Summary of one long-idle Bot eligible for optional cleanup review.
#[derive(Debug, Clone, PartialEq)]
pub struct IdleBotEntry {
    pub bot_id: BotId,
    pub name: String,
    pub avatar: BotAvatar,
    pub idle_days: u64,
}

/// Collects non-archived, non-dismissed Bots that have had no activity for at
/// least [`BOT_IDLE_THRESHOLD_MS`] and have no active workers or `Needs you`
/// items waiting on the user.
pub fn collect_idle_bots(
    bots: &[BotRecord],
    statuses: &[BotStatusSnapshot],
    dismissed: &HashSet<BotId>,
    now_ms: i64,
) -> Vec<IdleBotEntry> {
    let mut entries = Vec::new();
    for bot in bots {
        if bot.archived_at_ms.is_some() || dismissed.contains(&bot.id) {
            continue;
        }
        let status = statuses.iter().find(|s| s.bot.id == bot.id);
        if let Some(st) = status {
            if !st.active_workers.is_empty()
                || !st.needs_you.is_empty()
                || st.expression == BotExpressionState::Working
            {
                continue;
            }
        }
        let last_activity_ms = bot.updated_at_ms.max(bot.created_at_ms);
        let idle_ms = now_ms.saturating_sub(last_activity_ms);
        if idle_ms < BOT_IDLE_THRESHOLD_MS {
            continue;
        }
        let idle_days = (idle_ms / (24 * 60 * 60 * 1_000)).max(30) as u64;
        entries.push(IdleBotEntry {
            bot_id: bot.id.clone(),
            name: bot.name.clone(),
            avatar: bot.avatar.clone(),
            idle_days,
        });
    }
    entries.sort_by(|a, b| b.idle_days.cmp(&a.idle_days).then(a.name.cmp(&b.name)));
    entries
}

/// Callbacks supplied by the root desktop shell for the `Bots` sidebar section.
#[derive(Clone)]
pub struct BotSidebarActions {
    pub on_toggle_collapsed: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_open_create_dialog: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_select_bot: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_toggle_pause_all: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_toggle_hide_bot_worktrees: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_open_needs_you: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_open_idle_review: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_dismiss_idle_bots: Rc<dyn Fn(&mut Window, &mut App)>,
}

/// View state for the batch Idle Bots review modal.
pub struct IdleBotsReviewState<'a> {
    pub entries: &'a [IdleBotEntry],
    pub unchecked_ids: &'a HashSet<BotId>,
    pub busy: bool,
}

/// Callbacks emitted by the batch Idle Bots review modal.
#[derive(Clone)]
pub struct IdleBotsReviewActions {
    pub on_toggle_select: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_keep_all: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_delete_selected: Rc<dyn Fn(Vec<BotId>, &mut Window, &mut App)>,
    pub on_close: Rc<dyn Fn(&mut Window, &mut App)>,
}

pub fn render_bot_sidebar_section(
    projection: &BotSidebarProjection,
    idle_bots: &[IdleBotEntry],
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

        // Quiet 30-day Idle Bots cleanup card (stacked 20px avatars + Dismiss + Review)
        if !idle_bots.is_empty() {
            let on_review = actions.on_open_idle_review.clone();
            let on_dismiss = actions.on_dismiss_idle_bots.clone();
            let card_bg = cx.theme().secondary.opacity(0.45);

            let mut stacked_avatars = h_flex().items_center().flex_none();
            for (idx, idle) in idle_bots.iter().take(3).enumerate() {
                stacked_avatars = stacked_avatars.child(
                    div()
                        .when(idx > 0, |d| d.ml(px(-6.0)))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(cx.theme().sidebar)
                        .child(render_bot_avatar(
                            &idle.avatar,
                            BotExpressionState::Idle,
                            20.0,
                            cx,
                        )),
                );
            }

            let title = if idle_bots.len() == 1 {
                text("1 idle Bot", "1 个闲置 Bot", "1 個閒置 Bot").to_string()
            } else {
                text_filled(
                    "{count} idle Bots",
                    "{count} 个闲置 Bot",
                    "{count} 個閒置 Bot",
                    &[("count", idle_bots.len().to_string())],
                )
            };

            section = section.child(
                div().px_2().pt_1p5().child(
                    v_flex()
                        .id("bot-sidebar-idle-card")
                        .w_full()
                        .p_2()
                        .rounded(px(7.0))
                        .bg(card_bg)
                        .border_1()
                        .border_color(border_color)
                        .gap_1p5()
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap_1p5()
                                .child(
                                    h_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .items_center()
                                        .gap_2()
                                        .child(stacked_avatars)
                                        .child(
                                            v_flex()
                                                .flex_1()
                                                .min_w_0()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_medium()
                                                        .truncate()
                                                        .text_color(fg)
                                                        .child(title),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .truncate()
                                                        .text_color(muted_fg)
                                                        .child(text(
                                                            "Inactive 30+ days",
                                                            "已闲置 30 天以上",
                                                            "已閒置 30 天以上",
                                                        )),
                                                ),
                                        ),
                                )
                                .child(
                                    Button::new("bot-sidebar-idle-dismiss")
                                        .xsmall()
                                        .ghost()
                                        .icon(IconName::Close)
                                        .tooltip(text("Dismiss", "忽略", "忽略"))
                                        .on_click(move |_, window, cx| {
                                            (on_dismiss)(window, cx);
                                        }),
                                ),
                        )
                        .child(
                            h_flex().w_full().justify_end().child(
                                Button::new("bot-sidebar-idle-review")
                                    .xsmall()
                                    .outline()
                                    .label(text("Review", "查看", "檢視"))
                                    .on_click(move |_, window, cx| {
                                        (on_review)(window, cx);
                                    }),
                            ),
                        ),
                ),
            );
        }
    }

    section.into_any_element()
}

/// Renders the batch Idle Bots review modal so users can keep all or selectively
/// delete Bots that have been inactive for 30+ days.
pub fn render_idle_bots_review_dialog(
    state: IdleBotsReviewState<'_>,
    actions: IdleBotsReviewActions,
    cx: &App,
) -> AnyElement {
    let bg = cx.theme().popover;
    let secondary = cx.theme().secondary;
    let border = cx.theme().border;
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let accent = cx.theme().accent;

    let close_backdrop = actions.on_close.clone();
    let close_btn = actions.on_close.clone();
    let keep_all_btn = actions.on_keep_all.clone();
    let delete_btn = actions.on_delete_selected.clone();

    let selected_ids: Vec<BotId> = state
        .entries
        .iter()
        .filter(|entry| !state.unchecked_ids.contains(&entry.bot_id))
        .map(|entry| entry.bot_id.clone())
        .collect();
    let selected_count = selected_ids.len();

    let mut rows = v_flex().gap_1p5();
    for entry in state.entries {
        let checked = !state.unchecked_ids.contains(&entry.bot_id);
        let on_toggle = actions.on_toggle_select.clone();
        let bid = entry.bot_id.clone();
        let row_id = SharedString::from(format!("bot-idle-review-row-{}", entry.bot_id.as_str()));
        rows = rows.child(
            h_flex()
                .id(row_id)
                .w_full()
                .px_2p5()
                .py_2()
                .rounded(px(7.0))
                .bg(if checked {
                    secondary.opacity(0.6)
                } else {
                    secondary.opacity(0.25)
                })
                .border_1()
                .border_color(if checked {
                    accent.opacity(0.45)
                } else {
                    border
                })
                .items_center()
                .justify_between()
                .gap_2p5()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    (on_toggle)(bid.clone(), window, cx);
                })
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .size(px(16.0))
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(if checked { accent } else { border })
                                .bg(if checked {
                                    accent
                                } else {
                                    rgba(0x00000000).into()
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(checked, |box_el| {
                                    box_el.child(
                                        Icon::new(IconName::Check)
                                            .xsmall()
                                            .text_color(cx.theme().background),
                                    )
                                }),
                        )
                        .child(render_bot_avatar(
                            &entry.avatar,
                            BotExpressionState::Idle,
                            24.0,
                            cx,
                        ))
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .truncate()
                                .text_color(fg)
                                .child(entry.name.clone()),
                        ),
                )
                .child(div().text_xs().text_color(muted).child(text_filled(
                    "{days}d idle",
                    "闲置 {days} 天",
                    "閒置 {days} 天",
                    &[("days", entry.idle_days.to_string())],
                ))),
        );
    }

    let delete_label = text_filled(
        "Delete selected ({count})",
        "删除所选 ({count})",
        "刪除所選 ({count})",
        &[("count", selected_count.to_string())],
    );

    let modal = v_flex()
        .id("bot-idle-review-dialog")
        .w(px(440.0))
        .max_h(px(520.0))
        .rounded(px(12.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .shadow_lg()
        .p_4()
        .gap_3()
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    v_flex()
                        .gap_0p5()
                        .child(div().text_sm().font_semibold().text_color(fg).child(text(
                            "Idle Bots",
                            "闲置 Bot 清理",
                            "閒置 Bot 清理",
                        )))
                        .child(div().text_xs().text_color(muted).child(text(
                            "These Bots have been inactive for 30+ days. Choose which to remove.",
                            "以下 Bot 已超过 30 天无活动。选择要清理的 Bot。",
                            "以下 Bot 已超過 30 天無活動。選擇要清理的 Bot。",
                        ))),
                )
                .child(
                    Button::new("bot-idle-review-close")
                        .xsmall()
                        .ghost()
                        .icon(IconName::Close)
                        .tooltip(text("Close", "关闭", "關閉"))
                        .on_click(move |_, window, cx| (close_btn)(window, cx)),
                ),
        )
        .child(
            div()
                .id("bot-idle-review-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(rows),
        )
        .child(
            h_flex()
                .w_full()
                .pt_2()
                .border_t_1()
                .border_color(border)
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    Button::new("bot-idle-review-keep-all")
                        .small()
                        .ghost()
                        .disabled(state.busy)
                        .label(text("Keep all", "全部保留", "全部保留"))
                        .on_click(move |_, window, cx| (keep_all_btn)(window, cx)),
                )
                .child(
                    Button::new("bot-idle-review-delete")
                        .small()
                        .danger()
                        .disabled(state.busy || selected_ids.is_empty())
                        .label(delete_label)
                        .on_click(move |_, window, cx| {
                            (delete_btn)(selected_ids.clone(), window, cx);
                        }),
                ),
        );

    div()
        .id("bot-idle-review-backdrop")
        .absolute()
        .inset_0()
        .bg(rgba(0x00000072))
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            (close_backdrop)(window, cx);
        })
        .child(modal)
        .into_any_element()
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

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AgentSessionSafety, BotAutonomyPreset, BotExecutionPolicy, BotLookAroundConfig,
        BotMemoryConfig, BotReplyStyle, SessionToolSettings, WorkspaceId,
    };

    fn make_bot(name: &str, updated_at_ms: i64, archived: bool) -> BotRecord {
        BotRecord {
            id: BotId::new(),
            slug: name.to_lowercase(),
            name: name.to_string(),
            description: String::new(),
            template_id: None,
            avatar: BotAvatar::default(),
            reply_style: BotReplyStyle::Concise,
            soul: String::new(),
            soul_sha256: String::new(),
            paused: false,
            first_look_completed: true,
            default_runtime: None,
            autonomy_preset: BotAutonomyPreset::StandardEngineering,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: SessionToolSettings::default(),
            execution_policy: BotExecutionPolicy::DelegateCodeWork,
            allowed_project_ids: Vec::new(),
            skill_project_ids: Vec::new(),
            home_workspace_id: WorkspaceId::new(),
            home_session_id: None,
            accepted_offers: Vec::new(),
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
            created_at_ms: updated_at_ms,
            updated_at_ms,
            archived_at_ms: if archived { Some(updated_at_ms) } else { None },
        }
    }

    #[test]
    fn bot_idle_collector_filters_recent_archived_dismissed_and_working_bots() {
        let now_ms = 100 * 24 * 60 * 60 * 1_000_i64;
        let stale = make_bot(
            "Stale",
            now_ms - BOT_IDLE_THRESHOLD_MS - 5 * 86_400_000,
            false,
        );
        let recent = make_bot("Recent", now_ms - 5 * 86_400_000, false);
        let archived = make_bot("Archived", now_ms - BOT_IDLE_THRESHOLD_MS - 1_000, true);
        let dismissed_bot = make_bot("Dismissed", now_ms - BOT_IDLE_THRESHOLD_MS - 1_000, false);
        let working_bot = make_bot("Working", now_ms - BOT_IDLE_THRESHOLD_MS - 1_000, false);

        let mut dismissed = HashSet::new();
        dismissed.insert(dismissed_bot.id.clone());

        let working_status = BotStatusSnapshot {
            bot: working_bot.clone(),
            expression: BotExpressionState::Working,
            active_workers: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "local".to_string(),
            is_headless_server: false,
            quota_resume_at_ms: None,
        };

        let result = collect_idle_bots(
            &[stale.clone(), recent, archived, dismissed_bot, working_bot],
            &[working_status],
            &dismissed,
            now_ms,
        );
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].bot_id, stale.id);
        assert_eq!(result[0].idle_days, 35);
    }
}
