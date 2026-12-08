//! Left IM-first Bot & Group Room sidebar rendered in Native Shell (`nsh`).

use std::{collections::HashMap, sync::Arc};

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{BotAvatar, BotExpressionState, BotId, BotRoomRecord, BotStatusSnapshot};

use crate::{
    avatar::{bot_avatar_circle, bot_group_avatar},
    bridge::{
        BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot, BotSpaceViewTarget,
    },
    controls::{format_time_hm, icon_btn, pill_button, section_header, segmented_tabs},
    icons,
    theme::{SpaceTheme, bot_palette, contrast_fg, with_alpha},
};

enum SidebarEntry<'a> {
    Bot(&'a BotStatusSnapshot),
    Room(&'a BotRoomRecord),
}

impl<'a> SidebarEntry<'a> {
    fn pin_key(&self) -> String {
        match self {
            Self::Bot(s) => format!("bot:{}", s.bot.id.as_str()),
            Self::Room(r) => format!("room:{}", r.id),
        }
    }

    fn sort_ts(&self) -> i64 {
        match self {
            Self::Bot(s) => s.bot.updated_at_ms,
            Self::Room(r) => r.updated_at_ms,
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Bot(s) => &s.bot.name,
            Self::Room(r) => &r.title,
        }
    }
}

pub fn render_sidebar(
    snap: &BotSpaceSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    search_query: Signal<String>,
    filter_tab: Signal<usize>,
) -> impl IntoElement + use<> {
    let locale = snap.locale;
    let query_raw = search_query.get();
    let query = query_raw.trim().to_ascii_lowercase();
    let has_rooms = !snap.rooms.is_empty();
    let active_filter = if has_rooms {
        filter_tab.get().min(2)
    } else {
        0
    };

    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();

    let pinned_set: std::collections::HashSet<&str> =
        snap.pinned_keys.iter().map(|k| k.as_str()).collect();

    // Collect entries matching search & filter tab, sorted by recency.
    let mut entries: Vec<SidebarEntry<'_>> =
        Vec::with_capacity(snap.statuses.len() + snap.rooms.len());
    if active_filter != 2 {
        for s in &snap.statuses {
            if query.is_empty()
                || s.bot.name.to_ascii_lowercase().contains(&query)
                || s.bot.description.to_ascii_lowercase().contains(&query)
            {
                entries.push(SidebarEntry::Bot(s));
            }
        }
    }
    if active_filter != 1 {
        for r in &snap.rooms {
            if query.is_empty() || r.title.to_ascii_lowercase().contains(&query) {
                entries.push(SidebarEntry::Room(r));
            }
        }
    }
    entries.sort_by_key(|a| std::cmp::Reverse(a.sort_ts()));

    let pinned_entries: Vec<&SidebarEntry<'_>> = entries
        .iter()
        .filter(|e| pinned_set.contains(e.pin_key().as_str()))
        .collect();

    // Header: Title + New Group + New Bot + Pill Search + Optional Filter Tabs
    let b_group = bridge.clone();
    let b_create = bridge.clone();
    let is_new_group = matches!(snap.target, BotSpaceViewTarget::NewGroup);
    let is_create_bot = matches!(snap.target, BotSpaceViewTarget::CreateBot);

    let mut header = view()
        .w_full()
        .px(px(14.0))
        .pt(px(8.0))
        .pb(px(10.0))
        .gap(px(9.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(locale.tr("Bots", "Bots", "Bots"))
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg_secondary),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(icon_btn(
                            icons::users(),
                            28.0,
                            14.5,
                            if is_new_group {
                                theme.primary
                            } else {
                                theme.fg_secondary
                            },
                            theme.surface_hover,
                            Some(if is_new_group {
                                theme.surface_active
                            } else {
                                theme.surface_subtle
                            }),
                            move || b_group.send(BotSpaceCommand::OpenNewGroup),
                        ))
                        .child(pill_button(
                            locale.tr("New", "新建", "新建"),
                            Some(icons::plus()),
                            if is_create_bot {
                                theme.primary
                            } else {
                                theme.surface_subtle
                            },
                            if is_create_bot {
                                theme.primary
                            } else {
                                theme.surface_hover
                            },
                            if is_create_bot {
                                theme.primary_fg
                            } else {
                                theme.fg
                            },
                            None,
                            move || b_create.send(BotSpaceCommand::OpenCreateBot),
                        )),
                ),
        )
        .child(
            view()
                .w_full()
                .h(px(32.0))
                .px(px(10.0))
                .rounded_full()
                .bg(theme.surface_subtle)
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(
                    svg(icons::search())
                        .size(px(13.5))
                        .text_color(theme.fg_muted),
                )
                .child(
                    input()
                        .flex_1()
                        .min_w(px(0.0))
                        .value(query_raw.clone())
                        .placeholder(locale.tr(
                            "Search bots & groups…",
                            "搜索 Bot 与群聊…",
                            "搜尋 Bot 與群聊…",
                        ))
                        .placeholder_color(theme.fg_muted)
                        .caret_color(theme.primary)
                        .text_size(px(12.5))
                        .text_color(theme.fg)
                        .on_change(move |val: &str| search_query.set(val.to_string())),
                )
                .child(when(
                    move || !query_raw.is_empty(),
                    move || {
                        icon_btn(
                            icons::x_mark(),
                            20.0,
                            11.5,
                            theme.fg_muted,
                            theme.surface_hover,
                            None,
                            move || search_query.set(String::new()),
                        )
                    },
                )),
        );

    if has_rooms {
        header = header.child(segmented_tabs(
            &[
                (locale.tr("All", "全部", "全部"), 0),
                (locale.tr("Bots", "单聊", "單聊"), 1),
                (locale.tr("Groups", "群聊", "群聊"), 2),
            ],
            active_filter,
            theme,
            move |idx| filter_tab.set(idx),
        ));
    }

    // Pinned 3-column floating character grid (iMessage / Grok Bot style)
    let mut pinned_section = view().w_full().px(px(12.0)).pb(px(8.0)).gap(px(6.0));
    if !pinned_entries.is_empty() {
        pinned_section = pinned_section.child(
            view()
                .px(px(4.0))
                .child(section_header(locale.tr("Pinned", "置顶", "置頂"), theme)),
        );

        for chunk in pinned_entries.chunks(3) {
            let mut row = view().w_full().flex_row().items_start().gap(px(6.0));
            for entry in chunk {
                let is_selected = match (entry, &snap.target) {
                    (SidebarEntry::Bot(s), BotSpaceViewTarget::Bot(id)) => &s.bot.id == id,
                    (SidebarEntry::Room(r), BotSpaceViewTarget::Room(id)) => &r.id == id,
                    _ => false,
                };
                let b_sel = bridge.clone();
                let cmd = match entry {
                    SidebarEntry::Bot(s) => BotSpaceCommand::SelectBot(s.bot.id.clone()),
                    SidebarEntry::Room(r) => BotSpaceCommand::SelectRoom(r.id.clone()),
                };

                let (unread, is_working, needs_attention, ring_col, soft_tint) = match entry {
                    SidebarEntry::Bot(s) => {
                        let pal = bot_palette(s.bot.avatar.tile_color, theme.dark);
                        (
                            s.unread_count,
                            matches!(s.expression, BotExpressionState::Working)
                                || !s.active_workers.is_empty(),
                            !s.needs_you.is_empty(),
                            pal.accent,
                            pal.soft_tint,
                        )
                    }
                    SidebarEntry::Room(_) => (0, false, false, theme.primary, theme.surface_active),
                };

                let avatar_node = match entry {
                    SidebarEntry::Bot(s) => view().child(bot_avatar_circle(
                        &s.bot.avatar,
                        s.expression,
                        48.0,
                        theme.dark,
                        false,
                    )),
                    SidebarEntry::Room(r) => {
                        let members: Vec<(BotAvatar, BotExpressionState)> = r
                            .member_bot_ids
                            .iter()
                            .filter_map(|id| status_by_id.get(id))
                            .take(3)
                            .map(|s| (s.bot.avatar.clone(), s.expression))
                            .collect();
                        view().child(bot_group_avatar(
                            &members,
                            46.0,
                            theme.sidebar_bg,
                            theme.dark,
                        ))
                    }
                };

                let mut tile = button()
                    .on_press(move || b_sel.send(cmd.clone()))
                    .flex_1()
                    .min_w(px(0.0))
                    .py(px(6.0))
                    .px(px(4.0))
                    .rounded(px(14.0))
                    .items_center()
                    .gap(px(4.0))
                    .cursor_pointer()
                    .transition_all()
                    .duration(150.0)
                    .ease_out()
                    .hover(move |s| s.bg(theme.surface_hover).scale(1.03))
                    .active(|s| s.scale(0.95));

                if is_selected {
                    tile = tile.bg(soft_tint);
                }

                let mut avatar_frame = view()
                    .relative()
                    .p(px(2.0))
                    .rounded_full()
                    .border_2()
                    .border_color(if is_selected {
                        with_alpha(ring_col, 0.72)
                    } else {
                        rgba(0x00000000).into()
                    })
                    .child(avatar_node);

                if unread > 0 {
                    avatar_frame = avatar_frame.child(
                        view()
                            .absolute()
                            .top(px(0.0))
                            .right(px(0.0))
                            .min_w(px(17.0))
                            .h(px(17.0))
                            .px(px(4.0))
                            .rounded_full()
                            .bg(ring_col)
                            .border(px(1.5))
                            .border_color(theme.sidebar_bg)
                            .items_center()
                            .justify_center()
                            .child(
                                text(unread.to_string())
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(contrast_fg(ring_col)),
                            ),
                    );
                } else if is_working || needs_attention {
                    let dot_col = if needs_attention {
                        theme.warning
                    } else {
                        ring_col
                    };
                    avatar_frame = avatar_frame.child(
                        view()
                            .absolute()
                            .bottom(px(2.0))
                            .right(px(2.0))
                            .size(px(10.0))
                            .rounded_full()
                            .bg(dot_col)
                            .border(px(2.0))
                            .border_color(theme.sidebar_bg)
                            .animate_pulse(),
                    );
                }

                tile = tile.child(avatar_frame).child(
                    text(entry.name().to_string())
                        .text_size(px(11.0))
                        .font_weight(if is_selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if is_selected {
                            theme.fg
                        } else {
                            theme.fg_secondary
                        })
                        .truncate(),
                );

                row = row.child(tile);
            }
            // Keep grid balanced when fewer than 3 items in row.
            for _ in chunk.len()..3 {
                row = row.child(view().flex_1());
            }
            pinned_section = pinned_section.child(row);
        }
    }

    // Unified clean conversations list
    let mut list_col = view().w_full().px(px(10.0)).pb(px(14.0)).gap(px(2.0));
    if entries.is_empty() {
        let b_empty_create = bridge.clone();
        let b_empty_group = bridge.clone();
        list_col = list_col.child(
            view()
                .w_full()
                .py(px(32.0))
                .px(px(16.0))
                .items_center()
                .gap(px(10.0))
                .child(
                    view()
                        .size(px(44.0))
                        .rounded_full()
                        .bg(theme.surface_subtle)
                        .items_center()
                        .justify_center()
                        .child(
                            svg(if active_filter == 2 {
                                icons::users()
                            } else {
                                icons::sparkles()
                            })
                            .size(px(20.0))
                            .text_color(theme.primary),
                        ),
                )
                .child(
                    text(if !query.is_empty() {
                        locale.tr("No matches", "没有匹配结果", "沒有符合的結果")
                    } else if active_filter == 2 {
                        locale.tr("No groups yet", "还没有群聊", "還沒有群聊")
                    } else {
                        locale.tr("No Bots yet", "还没有 Bot", "還沒有 Bot")
                    })
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(when(
                    move || query.is_empty(),
                    move || {
                        if active_filter == 2 {
                            let b = b_empty_group.clone();
                            view().child(pill_button(
                                locale.tr("New Group", "新建群聊", "新建群聊"),
                                Some(icons::users()),
                                theme.primary,
                                theme.primary,
                                theme.primary_fg,
                                None,
                                move || b.send(BotSpaceCommand::OpenNewGroup),
                            ))
                        } else {
                            let b = b_empty_create.clone();
                            view().child(pill_button(
                                locale.tr(
                                    "Create your first Bot",
                                    "创建第一个 Bot",
                                    "建立第一個 Bot",
                                ),
                                Some(icons::plus()),
                                theme.primary,
                                theme.primary,
                                theme.primary_fg,
                                None,
                                move || b.send(BotSpaceCommand::OpenCreateBot),
                            ))
                        }
                    },
                )),
        );
    } else {
        for entry in &entries {
            let is_selected = match (entry, &snap.target) {
                (SidebarEntry::Bot(s), BotSpaceViewTarget::Bot(id)) => &s.bot.id == id,
                (SidebarEntry::Room(r), BotSpaceViewTarget::Room(id)) => &r.id == id,
                _ => false,
            };

            let b_select = bridge.clone();
            let select_cmd = match entry {
                SidebarEntry::Bot(s) => BotSpaceCommand::SelectBot(s.bot.id.clone()),
                SidebarEntry::Room(r) => BotSpaceCommand::SelectRoom(r.id.clone()),
            };

            let row_bg = if is_selected {
                theme.surface_card
            } else {
                theme.sidebar_bg
            };

            let (
                avatar_el,
                preview_text,
                preview_is_attention,
                unread,
                is_working,
                is_paused,
                accent_col,
            ) =
                match entry {
                    SidebarEntry::Bot(s) => {
                        let pal = bot_palette(s.bot.avatar.tile_color, theme.dark);
                        let needs_item = s.needs_you.first();
                        let (preview, is_attn) = if let Some(n) = needs_item {
                            let label = match locale {
                                BotSpaceLocale::En => format!("Needs you · {}", n.title),
                                BotSpaceLocale::ZhCn => format!("待确认 · {}", n.title),
                                BotSpaceLocale::ZhTw => format!("待確認 · {}", n.title),
                            };
                            (label, true)
                        } else {
                            let txt = snap
                                .bot_previews
                                .get(&s.bot.id)
                                .cloned()
                                .filter(|p| !p.trim().is_empty())
                                .or_else(|| {
                                    if s.bot.description.trim().is_empty() {
                                        None
                                    } else {
                                        Some(s.bot.description.clone())
                                    }
                                })
                                .unwrap_or_else(|| {
                                    locale
                                        .tr("Ready to chat", "随时可以对话", "隨時可以對話")
                                        .to_string()
                                });
                            (txt, false)
                        };
                        let working = matches!(s.expression, BotExpressionState::Working)
                            || !s.active_workers.is_empty();
                        let mut av_box = view().relative().flex_shrink_0().child(
                            bot_avatar_circle(&s.bot.avatar, s.expression, 38.0, theme.dark, false),
                        );
                        if working || is_attn || s.bot.paused {
                            let dot_color = if is_attn {
                                theme.warning
                            } else if working {
                                pal.accent
                            } else {
                                theme.fg_muted
                            };
                            let mut dot = view()
                                .absolute()
                                .bottom(px(0.0))
                                .right(px(0.0))
                                .size(px(9.5))
                                .rounded_full()
                                .bg(dot_color)
                                .border(px(1.8))
                                .border_color(row_bg);
                            if working || is_attn {
                                dot = dot.animate_pulse();
                            }
                            av_box = av_box.child(dot);
                        }
                        (
                            av_box,
                            preview,
                            is_attn,
                            s.unread_count,
                            working,
                            s.bot.paused,
                            pal.accent,
                        )
                    }
                    SidebarEntry::Room(r) => {
                        let members: Vec<(BotAvatar, BotExpressionState)> = r
                            .member_bot_ids
                            .iter()
                            .filter_map(|id| status_by_id.get(id))
                            .take(3)
                            .map(|s| (s.bot.avatar.clone(), s.expression))
                            .collect();
                        let preview = snap
                            .room_previews
                            .get(&r.id)
                            .cloned()
                            .filter(|p| !p.trim().is_empty())
                            .unwrap_or_else(|| match locale {
                                BotSpaceLocale::En => {
                                    format!("{} bots in group", r.member_bot_ids.len())
                                }
                                BotSpaceLocale::ZhCn => {
                                    format!("{} 个 Bot 群聊", r.member_bot_ids.len())
                                }
                                BotSpaceLocale::ZhTw => {
                                    format!("{} 個 Bot 群聊", r.member_bot_ids.len())
                                }
                            });
                        (
                            view()
                                .flex_shrink_0()
                                .child(bot_group_avatar(&members, 38.0, row_bg, theme.dark)),
                            preview,
                            false,
                            0usize,
                            false,
                            false,
                            theme.primary,
                        )
                    }
                };

            let ts_label = if entry.sort_ts() > 0 {
                format_time_hm(entry.sort_ts())
            } else {
                String::new()
            };
            let has_ts = !ts_label.is_empty();

            let mut row = button()
                .on_press(move || b_select.send(select_cmd.clone()))
                .w_full()
                .px(px(9.0))
                .py(px(8.0))
                .rounded(px(12.0))
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .cursor_pointer()
                .transition_all()
                .duration(130.0)
                .ease_out()
                .active(|s| s.scale(0.985));

            if is_selected {
                row = row.bg(theme.surface_card).shadow_2xs();
            } else {
                row = row.hover(move |s| s.bg(theme.surface_hover));
            }

            let title_row = view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            text(entry.name().to_string())
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(when(
                            move || is_paused,
                            move || {
                                text(locale.tr("Paused", "已暂停", "已暫停"))
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.warning)
                            },
                        )),
                )
                .child(when(
                    move || has_ts,
                    move || {
                        text(ts_label.clone())
                            .text_size(px(10.5))
                            .text_color(if is_working {
                                accent_col
                            } else {
                                theme.fg_muted
                            })
                    },
                ));

            let mut preview_row = view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    text(preview_text)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.5))
                        .font_weight(if preview_is_attention {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if preview_is_attention {
                            theme.warning
                        } else {
                            theme.fg_muted
                        })
                        .truncate(),
                );

            if unread > 0 {
                preview_row = preview_row.child(
                    view()
                        .min_w(px(17.0))
                        .h(px(17.0))
                        .px(px(5.0))
                        .rounded_full()
                        .bg(accent_col)
                        .items_center()
                        .justify_center()
                        .child(
                            text(unread.to_string())
                                .text_size(px(9.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(contrast_fg(accent_col)),
                        ),
                );
            }

            row = row.child(avatar_el).child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(2.0))
                    .child(title_row)
                    .child(preview_row),
            );

            list_col = list_col.child(row);
        }
    }

    // Footer: Host status + Idle review + Pause/Resume all
    let b_idle = bridge.clone();
    let b_pause_all = bridge;
    let idle_count = snap.idle_bots.len();
    let footer = view()
        .w_full()
        .px(px(12.0))
        .py(px(9.0))
        .border_t_1()
        .border_color(theme.border_subtle)
        .bg(theme.sidebar_bg)
        .gap(px(7.0))
        .child(when(
            move || idle_count > 0,
            move || {
                let b_open_idle = b_idle.clone();
                let label = match locale {
                    BotSpaceLocale::En => format!("{idle_count} idle bots — Review"),
                    BotSpaceLocale::ZhCn => format!("{idle_count} 个闲置 Bot · 清理"),
                    BotSpaceLocale::ZhTw => format!("{idle_count} 個閒置 Bot · 清理"),
                };
                button()
                    .on_press(move || b_open_idle.send(BotSpaceCommand::OpenIdleReview))
                    .w_full()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(9.0))
                    .bg(with_alpha(theme.warning, 0.08))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .hover(move |s| s.bg(with_alpha(theme.warning, 0.14)))
                    .child(
                        text(label)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.warning),
                    )
                    .child(
                        svg(icons::chevron_right())
                            .size(px(13.0))
                            .text_color(theme.warning),
                    )
            },
        ))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            view()
                                .size(px(6.5))
                                .rounded_full()
                                .bg(if snap.host_offline {
                                    theme.danger
                                } else if snap.all_paused {
                                    theme.warning
                                } else {
                                    theme.success
                                }),
                        )
                        .child(
                            text(snap.host_label.clone())
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                )
                .child(pill_button(
                    if snap.all_paused {
                        locale.tr("Resume", "恢复", "恢復")
                    } else {
                        locale.tr("Pause all", "全部暂停", "全部暫停")
                    },
                    Some(if snap.all_paused {
                        icons::play()
                    } else {
                        icons::pause()
                    }),
                    theme.surface_subtle,
                    theme.surface_hover,
                    if snap.all_paused {
                        theme.success
                    } else {
                        theme.fg_muted
                    },
                    None,
                    move || b_pause_all.send(BotSpaceCommand::TogglePauseAll),
                )),
        );

    view()
        .w_full()
        .h_full()
        .bg(theme.sidebar_bg)
        .child(header)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .child(pinned_section)
                .child(list_col),
        )
        .child(footer)
}
