//! Dedicated IM-first left sidebar for the Vibex Bot Space.
//!
//! Renders an independent Bot-centric navigation rail: search bar, quick
//! New Group & New Bot triggers, a 3-column Pinned Avatar Grid (large circular
//! avatars for single Bots and clustered multi-Bot Groups), a mixed Bots +
//! Groups conversation list with 1-line previews and unread badges, and a
//! compact bottom host status & Pause/Resume All footer.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use vibex_core::{BotExpressionState, BotId, BotRoomRecord, BotStatusSnapshot};

use crate::bot_avatar::{bot_accent_color, render_bot_avatar_circle, render_bot_group_avatar};
use crate::locale::{text, text_filled};

/// Active conversation target inside the dedicated Bot Space.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum BotSpaceTarget {
    /// Direct 1-on-1 conversation with a Bot.
    Bot(BotId),
    /// Multi-Bot collaboration room.
    Room(String),
    /// Inline `To:` multi-Bot Group creation composer.
    NewGroup,
}

impl BotSpaceTarget {
    pub fn pin_key(&self) -> Option<String> {
        match self {
            Self::Bot(id) => Some(format!("bot:{}", id.as_str())),
            Self::Room(id) => Some(format!("room:{id}")),
            Self::NewGroup => None,
        }
    }
}

/// One unified sidebar entry (either a single Bot or a multi-Bot Group Room).
#[derive(Clone)]
pub enum BotSpaceListEntry<'a> {
    Bot {
        status: &'a BotStatusSnapshot,
        preview: String,
        unread: usize,
        pinned: bool,
        sort_ts: i64,
    },
    Room {
        room: &'a BotRoomRecord,
        member_avatars: Vec<(vibex_core::BotAvatar, BotExpressionState)>,
        preview: String,
        pinned: bool,
        sort_ts: i64,
    },
}

impl<'a> BotSpaceListEntry<'a> {
    fn pin_key(&self) -> String {
        match self {
            Self::Bot { status, .. } => format!("bot:{}", status.bot.id.as_str()),
            Self::Room { room, .. } => format!("room:{}", room.id),
        }
    }

    fn sort_ts(&self) -> i64 {
        match self {
            Self::Bot { sort_ts, .. } | Self::Room { sort_ts, .. } => *sort_ts,
        }
    }

    fn title(&self) -> &str {
        match self {
            Self::Bot { status, .. } => status.bot.name.as_str(),
            Self::Room { room, .. } => room.title.as_str(),
        }
    }

    fn matches_query(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        let q = query.to_ascii_lowercase();
        match self {
            Self::Bot {
                status, preview, ..
            } => {
                status.bot.name.to_ascii_lowercase().contains(&q)
                    || status.bot.slug.to_ascii_lowercase().contains(&q)
                    || status.bot.description.to_ascii_lowercase().contains(&q)
                    || preview.to_ascii_lowercase().contains(&q)
            }
            Self::Room { room, preview, .. } => {
                room.title.to_ascii_lowercase().contains(&q)
                    || preview.to_ascii_lowercase().contains(&q)
            }
        }
    }
}

pub struct BotSpaceSidebarProps<'a> {
    pub title_bar_height: f32,
    pub statuses: &'a [BotStatusSnapshot],
    pub rooms: &'a [BotRoomRecord],
    pub bot_previews: &'a HashMap<BotId, String>,
    pub room_previews: &'a HashMap<String, String>,
    pub pinned_keys: &'a HashSet<String>,
    pub active_target: Option<&'a BotSpaceTarget>,
    pub search_input: &'a Entity<InputState>,
    pub host_label: &'a str,
    pub all_paused: bool,
    pub idle_bot_count: usize,
}

#[derive(Clone)]
pub struct BotSpaceSidebarActions {
    pub on_select_bot: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_select_room: Rc<dyn Fn(String, &mut Window, &mut App)>,
    pub on_toggle_pin: Rc<dyn Fn(String, &mut Window, &mut App)>,
    pub on_new_group: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_new_bot: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_toggle_pause_all: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_open_idle_review: Rc<dyn Fn(&mut Window, &mut App)>,
}

pub fn render_bot_space_sidebar(
    props: BotSpaceSidebarProps<'_>,
    actions: BotSpaceSidebarActions,
    cx: &App,
) -> AnyElement {
    let sidebar_bg = cx.theme().sidebar;
    let border = cx.theme().sidebar_border;
    let fg = cx.theme().sidebar_foreground;
    let muted = cx.theme().muted_foreground;
    let accent_bg = cx.theme().sidebar_accent;
    let primary = cx.theme().primary;
    let success = cx.theme().success;
    let warning = cx.theme().warning;

    let query = props.search_input.read(cx).value().trim().to_string();
    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        props.statuses.iter().map(|s| (&s.bot.id, s)).collect();

    let mut entries: Vec<BotSpaceListEntry<'_>> = Vec::new();
    for status in props.statuses {
        let key = format!("bot:{}", status.bot.id.as_str());
        let preview = props
            .bot_previews
            .get(&status.bot.id)
            .cloned()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                if !status.bot.description.trim().is_empty() {
                    status.bot.description.clone()
                } else if status.bot.paused {
                    text("Paused", "已暂停", "已暫停").to_string()
                } else {
                    text("Ready to chat", "随时可以开始对话", "隨時可以開始對話").to_string()
                }
            });
        entries.push(BotSpaceListEntry::Bot {
            status,
            preview,
            unread: status.unread_count.max(status.needs_you.len()),
            pinned: props.pinned_keys.contains(&key),
            sort_ts: status.bot.updated_at_ms,
        });
    }
    for room in props.rooms {
        let key = format!("room:{}", room.id);
        let member_avatars: Vec<(vibex_core::BotAvatar, BotExpressionState)> = room
            .member_bot_ids
            .iter()
            .filter_map(|id| {
                status_by_id
                    .get(id)
                    .map(|s| (s.bot.avatar.clone(), s.expression))
            })
            .collect();
        let preview = props
            .room_previews
            .get(&room.id)
            .cloned()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                let names: Vec<&str> = room
                    .member_bot_ids
                    .iter()
                    .filter_map(|id| status_by_id.get(id).map(|s| s.bot.name.as_str()))
                    .take(3)
                    .collect();
                if names.is_empty() {
                    text("Group chat", "群聊", "群聊").to_string()
                } else {
                    names.join(", ")
                }
            });
        entries.push(BotSpaceListEntry::Room {
            room,
            member_avatars,
            preview,
            pinned: props.pinned_keys.contains(&key),
            sort_ts: room.updated_at_ms,
        });
    }

    entries.sort_by(|a, b| {
        b.sort_ts()
            .cmp(&a.sort_ts())
            .then_with(|| a.title().cmp(b.title()))
    });

    let filtered: Vec<&BotSpaceListEntry<'_>> = entries
        .iter()
        .filter(|entry| entry.matches_query(&query))
        .collect();

    // Pinned grid: explicitly pinned entries when search is empty.
    let pinned_entries: Vec<&BotSpaceListEntry<'_>> = if query.is_empty() {
        entries
            .iter()
            .filter(|e| match e {
                BotSpaceListEntry::Bot { pinned, .. }
                | BotSpaceListEntry::Room { pinned, .. } => *pinned,
            })
            .collect()
    } else {
        Vec::new()
    };

    let on_new_group = actions.on_new_group.clone();
    let on_new_bot = actions.on_new_bot.clone();
    let on_toggle_pause_all = actions.on_toggle_pause_all.clone();
    let on_open_idle_review = actions.on_open_idle_review.clone();

    let mut root = v_flex()
        .id("bot-space-sidebar")
        .w(px(284.0))
        .flex_none()
        .h_full()
        .min_h_0()
        .bg(sidebar_bg)
        .border_r_1()
        .border_color(border.opacity(0.8))
        .pt(px(props.title_bar_height));

    // Top search + Quick Actions row (`+` New Group, `+ Bot` New Bot).
    root = root.child(
        v_flex()
            .flex_none()
            .px_3()
            .pt_2()
            .pb_2p5()
            .gap_2()
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_1p5()
                    .child(
                        div()
                            .text_base()
                            .font_semibold()
                            .text_color(fg)
                            .child(text("Bots", "Bots", "Bots")),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new("bot-space-new-group")
                                    .xsmall()
                                    .ghost()
                                    .compact()
                                    .icon(IconName::Plus)
                                    .tooltip(text(
                                        "New group chat",
                                        "新建多 Bot 群聊",
                                        "新建多 Bot 群聊",
                                    ))
                                    .on_click(move |_, window, cx| on_new_group(window, cx)),
                            )
                            .child(
                                Button::new("bot-space-new-bot")
                                    .xsmall()
                                    .outline()
                                    .compact()
                                    .icon(IconName::Bot)
                                    .label(text("New Bot", "新建 Bot", "新增 Bot"))
                                    .on_click(move |_, window, cx| on_new_bot(window, cx)),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .px_2p5()
                    .h(px(32.0))
                    .rounded(px(10.0))
                    .bg(cx.theme().background.opacity(0.75))
                    .border_1()
                    .border_color(border.opacity(0.75))
                    .child(
                        Icon::new(IconName::Search)
                            .size(px(13.0))
                            .text_color(muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(props.search_input).appearance(false).small()),
                    ),
            ),
    );

    // Scrollable middle body: Pinned Avatar Grid + Mixed Conversation List.
    let mut scroll_body = v_flex()
        .id("bot-space-sidebar-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px_2p5()
        .pb_3()
        .gap_3();

    if !pinned_entries.is_empty() {
        let mut grid = v_flex().gap_2().pt_1();
        for chunk in pinned_entries.chunks(3) {
            let mut row = h_flex().w_full().items_start().gap_1p5();
            for entry in chunk {
                let is_active = match (entry, props.active_target) {
                    (
                        BotSpaceListEntry::Bot { status, .. },
                        Some(BotSpaceTarget::Bot(active_id)),
                    ) => &status.bot.id == active_id,
                    (
                        BotSpaceListEntry::Room { room, .. },
                        Some(BotSpaceTarget::Room(active_room)),
                    ) => &room.id == active_room,
                    _ => false,
                };
                let (avatar_el, title, unread, ring_color) = match entry {
                    BotSpaceListEntry::Bot { status, unread, .. } => (
                        render_bot_avatar_circle(&status.bot.avatar, status.expression, 52.0, cx),
                        status.bot.name.clone(),
                        *unread,
                        bot_accent_color(status.bot.avatar.tile_color),
                    ),
                    BotSpaceListEntry::Room {
                        room,
                        member_avatars,
                        ..
                    } => (
                        render_bot_group_avatar(member_avatars, 52.0, cx),
                        room.title.clone(),
                        0,
                        primary,
                    ),
                };

                let on_select_bot = actions.on_select_bot.clone();
                let on_select_room = actions.on_select_room.clone();
                let target_clone = match entry {
                    BotSpaceListEntry::Bot { status, .. } => {
                        BotSpaceTarget::Bot(status.bot.id.clone())
                    }
                    BotSpaceListEntry::Room { room, .. } => BotSpaceTarget::Room(room.id.clone()),
                };

                let tile = v_flex()
                    .id(SharedString::from(format!("bot-pin-{}", entry.pin_key())))
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_1()
                    .py_1p5()
                    .px_1()
                    .rounded(px(12.0))
                    .cursor_pointer()
                    .when(is_active, |el| el.bg(accent_bg.opacity(0.9)))
                    .hover(|s| s.bg(accent_bg.opacity(0.55)))
                    .on_click(move |_, window, cx| match &target_clone {
                        BotSpaceTarget::Bot(id) => on_select_bot(id.clone(), window, cx),
                        BotSpaceTarget::Room(id) => on_select_room(id.clone(), window, cx),
                        BotSpaceTarget::NewGroup => {}
                    })
                    .child(
                        div()
                            .relative()
                            .p(px(2.0))
                            .rounded_full()
                            .border_2()
                            .border_color(if is_active {
                                ring_color
                            } else {
                                gpui::transparent_black()
                            })
                            .child(avatar_el)
                            .when(unread > 0, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .top(px(1.0))
                                        .right(px(1.0))
                                        .size(px(10.0))
                                        .rounded_full()
                                        .bg(primary)
                                        .border_2()
                                        .border_color(sidebar_bg),
                                )
                            }),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_center()
                            .text_xs()
                            .font_medium()
                            .truncate()
                            .text_color(if is_active { fg } else { fg.opacity(0.85) })
                            .child(title),
                    );
                row = row.child(tile);
            }
            // Pad incomplete rows so pinned avatars keep balanced 3-column rhythm.
            for _ in chunk.len()..3 {
                row = row.child(div().flex_1());
            }
            grid = grid.child(row);
        }
        scroll_body = scroll_body.child(grid).child(
            div()
                .mx_1p5()
                .h(px(1.0))
                .bg(border.opacity(0.65)),
        );
    }

    // Mixed conversation list (all Direct Bots & Multi-Bot Group Rooms).
    let mut list = v_flex().gap_1();
    if filtered.is_empty() {
        list = list.child(
            v_flex()
                .items_center()
                .justify_center()
                .py_8()
                .px_3()
                .gap_2()
                .child(
                    Icon::new(IconName::Bot)
                        .size(px(22.0))
                        .text_color(muted.opacity(0.7)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_center()
                        .text_color(muted)
                        .child(if query.is_empty() {
                            text(
                                "No Bots yet. Create your first Bot to get started.",
                                "还没有 Bot，点击右上角创建你的第一个 Bot。",
                                "還沒有 Bot，點擊右上角建立你的第一個 Bot。",
                            )
                        } else {
                            text(
                                "No matching Bots or groups",
                                "没有匹配的 Bot 或群聊",
                                "沒有符合的 Bot 或群聊",
                            )
                        }),
                ),
        );
    } else {
        for entry in filtered {
            let key = entry.pin_key();
            let is_active = match (entry, props.active_target) {
                (
                    BotSpaceListEntry::Bot { status, .. },
                    Some(BotSpaceTarget::Bot(active_id)),
                ) => &status.bot.id == active_id,
                (
                    BotSpaceListEntry::Room { room, .. },
                    Some(BotSpaceTarget::Room(active_room)),
                ) => &room.id == active_room,
                _ => false,
            };

            let (avatar_el, title, preview, unread, pinned, is_paused, is_working) = match entry {
                BotSpaceListEntry::Bot {
                    status,
                    preview,
                    unread,
                    pinned,
                    ..
                } => (
                    render_bot_avatar_circle(&status.bot.avatar, status.expression, 38.0, cx),
                    status.bot.name.clone(),
                    preview.clone(),
                    *unread,
                    *pinned,
                    status.bot.paused,
                    matches!(status.expression, BotExpressionState::Working),
                ),
                BotSpaceListEntry::Room {
                    room,
                    member_avatars,
                    preview,
                    pinned,
                    ..
                } => (
                    render_bot_group_avatar(member_avatars, 38.0, cx),
                    room.title.clone(),
                    preview.clone(),
                    0,
                    *pinned,
                    false,
                    false,
                ),
            };

            let on_select_bot = actions.on_select_bot.clone();
            let on_select_room = actions.on_select_room.clone();
            let on_toggle_pin = actions.on_toggle_pin.clone();
            let target_clone = match entry {
                BotSpaceListEntry::Bot { status, .. } => BotSpaceTarget::Bot(status.bot.id.clone()),
                BotSpaceListEntry::Room { room, .. } => BotSpaceTarget::Room(room.id.clone()),
            };
            let pin_key_for_click = key.clone();

            let row = h_flex()
                .id(SharedString::from(format!("bot-list-{key}")))
                .group(SharedString::from(format!("bot-list-grp-{key}")))
                .w_full()
                .items_center()
                .gap_2p5()
                .px_2p5()
                .py_2()
                .rounded(px(12.0))
                .cursor_pointer()
                .when(is_active, |el| el.bg(accent_bg))
                .hover(|s| s.bg(accent_bg.opacity(0.65)))
                .on_click(move |_, window, cx| match &target_clone {
                    BotSpaceTarget::Bot(id) => on_select_bot(id.clone(), window, cx),
                    BotSpaceTarget::Room(id) => on_select_room(id.clone(), window, cx),
                    BotSpaceTarget::NewGroup => {}
                })
                .child(
                    div()
                        .relative()
                        .flex_none()
                        .child(avatar_el)
                        .when(is_working, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .bottom_0()
                                    .right_0()
                                    .size(px(10.0))
                                    .rounded_full()
                                    .bg(success)
                                    .border_2()
                                    .border_color(sidebar_bg),
                            )
                        }),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .min_w_0()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_sm()
                                        .font_medium()
                                        .text_color(fg)
                                        .child(title),
                                )
                                .when(is_paused, |el| {
                                    el.child(
                                        div()
                                            .flex_none()
                                            .px_1p5()
                                            .py(px(1.0))
                                            .rounded(px(4.0))
                                            .bg(warning.opacity(0.14))
                                            .text_color(warning)
                                            .text_size(px(10.0))
                                            .child(text("Paused", "暂停", "暫停")),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(muted)
                                .child(preview),
                        ),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .when(unread > 0, |el| {
                            el.child(
                                div()
                                    .size(px(8.0))
                                    .rounded_full()
                                    .bg(primary),
                            )
                        })
                        .child(
                            div()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    Button::new(SharedString::from(format!("bot-pin-btn-{key}")))
                                        .xsmall()
                                        .ghost()
                                        .compact()
                                        .icon(if pinned {
                                            IconName::StarFill
                                        } else {
                                            IconName::Star
                                        })
                                        .tooltip(if pinned {
                                            text("Unpin", "取消置顶", "取消置頂")
                                        } else {
                                            text("Pin to top", "置顶", "置頂")
                                        })
                                        .on_click(move |_, window, cx| {
                                            on_toggle_pin(pin_key_for_click.clone(), window, cx)
                                        }),
                                ),
                        ),
                );
            list = list.child(row);
        }
    }

    scroll_body = scroll_body.child(list);
    root = root.child(scroll_body);

    // Clean bottom host status & Pause/Resume All footer.
    let has_bots = !props.statuses.is_empty();
    let footer = h_flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap_2()
        .px_3()
        .py_2()
        .border_t_1()
        .border_color(border.opacity(0.75))
        .child(
            h_flex()
                .items_center()
                .gap_1p5()
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .size(px(7.0))
                        .rounded_full()
                        .flex_none()
                        .bg(if props.all_paused { warning } else { success }),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(muted)
                        .child(props.host_label.to_string()),
                ),
        )
        .child(
            h_flex()
                .flex_none()
                .items_center()
                .gap_1()
                .when(props.idle_bot_count > 0, |el| {
                    let count = props.idle_bot_count.to_string();
                    el.child(
                        Button::new("bot-space-idle-review")
                            .xsmall()
                            .ghost()
                            .compact()
                            .label(text_filled(
                                "{n} idle",
                                "{n} 个闲置",
                                "{n} 個閒置",
                                &[("n", count)],
                            ))
                            .on_click(move |_, window, cx| on_open_idle_review(window, cx)),
                    )
                })
                .when(has_bots, |el| {
                    el.child(
                        Button::new("bot-space-toggle-pause-all")
                            .xsmall()
                            .ghost()
                            .compact()
                            .icon(if props.all_paused {
                                IconName::Play
                            } else {
                                IconName::Pause
                            })
                            .label(if props.all_paused {
                                text("Resume all", "全部恢复", "全部恢復")
                            } else {
                                text("Pause all", "全部暂停", "全部暫停")
                            })
                            .on_click(move |_, window, cx| on_toggle_pause_all(window, cx)),
                    )
                }),
        );

    root.child(footer).into_any_element()
}
