//! Left IM-first Bot & Group Room sidebar rendered in Native Shell (`nsh`).

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{BotAvatar, BotExpressionState, BotId, BotRoomRecord, BotStatusSnapshot};

use crate::{
    avatar::{AvatarLiveClock, bot_avatar_live_passive, bot_group_avatar},
    bridge::{
        BotSidebarGroup, BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot,
        BotSpaceViewTarget,
    },
    controls::{format_time_hm, icon_btn, pill_button, segmented_tabs},
    icons,
    theme::{SpaceTheme, bot_palette, contrast_fg, with_alpha},
};

/// Persistent UI state owned by [`crate::BotSidebarRoot`] so search, filters,
/// and inline group create/rename inputs stay intact across snapshot updates.
#[derive(Clone, Copy)]
pub struct BotSidebarSignals {
    pub search_query: Signal<String>,
    pub filter_tab: Signal<usize>,
    pub new_group_open: Signal<bool>,
    pub new_group_draft: Signal<String>,
    pub renaming_group_id: Signal<Option<String>>,
    pub renaming_group_draft: Signal<String>,
}

impl Default for BotSidebarSignals {
    fn default() -> Self {
        Self::new()
    }
}

impl BotSidebarSignals {
    pub fn new() -> Self {
        Self {
            search_query: signal(String::new()),
            filter_tab: signal(0usize),
            new_group_open: signal(false),
            new_group_draft: signal(String::new()),
            renaming_group_id: signal(None),
            renaming_group_draft: signal(String::new()),
        }
    }
}

enum FavoriteEntry<'a> {
    Bot(&'a BotStatusSnapshot),
    Room(&'a BotRoomRecord),
}

impl<'a> FavoriteEntry<'a> {
    fn name(&self) -> &str {
        match self {
            Self::Bot(s) => &s.bot.name,
            Self::Room(r) => &r.title,
        }
    }
}

fn render_inline_tag_pill(tag: &str, theme: SpaceTheme, compact: bool) -> impl IntoElement {
    view()
        .flex_shrink_0()
        .max_w(px(if compact { 82.0 } else { 96.0 }))
        .px(px(if compact { 5.5 } else { 6.0 }))
        .py(px(if compact { 1.0 } else { 1.5 }))
        .rounded(px(5.0))
        .bg(theme.surface_subtle)
        .border_1()
        .border_color(theme.border_subtle)
        .child(
            text(tag.to_string())
                .text_size(px(if compact { 10.0 } else { 10.5 }))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted)
                .truncate(),
        )
}

fn render_section_label(label: &str, theme: SpaceTheme) -> impl IntoElement {
    view().w_full().px(px(8.0)).pt(px(8.0)).pb(px(3.0)).child(
        text(label.to_string())
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg_muted),
    )
}

#[allow(clippy::too_many_arguments)]
fn render_favorite_tile(
    entry: &FavoriteEntry<'_>,
    snap: &BotSpaceSnapshot,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    avatar_clock: AvatarLiveClock,
    single_hero: bool,
) -> impl IntoElement {
    let is_selected = match (entry, &snap.target) {
        (FavoriteEntry::Bot(s), BotSpaceViewTarget::Bot(id)) => &s.bot.id == id,
        (FavoriteEntry::Room(r), BotSpaceViewTarget::Room(id)) => &r.id == id,
        _ => false,
    };
    let cmd = match entry {
        FavoriteEntry::Bot(s) => BotSpaceCommand::SelectBot(s.bot.id.clone()),
        FavoriteEntry::Room(r) => BotSpaceCommand::SelectRoom(r.id.clone()),
    };

    let (unread, is_working, needs_attention, ring_col, soft_tint, tag_label) = match entry {
        FavoriteEntry::Bot(s) => {
            let pal = bot_palette(s.bot.avatar.tile_color, theme.dark);
            (
                s.unread_count,
                matches!(s.expression, BotExpressionState::Working) || !s.active_workers.is_empty(),
                !s.needs_you.is_empty(),
                pal.accent,
                pal.soft_tint,
                snap.bot_tags.get(&s.bot.id).cloned(),
            )
        }
        FavoriteEntry::Room(r) => (
            snap.room_unread_counts.get(&r.id).copied().unwrap_or(0),
            false,
            false,
            theme.primary,
            theme.surface_active,
            None,
        ),
    };

    let tile_bg = if is_selected {
        soft_tint
    } else {
        theme.sidebar_bg
    };

    let bot_av_size = if single_hero { 58.0 } else { 48.0 };
    let room_av_size = if single_hero { 52.0 } else { 44.0 };

    let avatar_node = match entry {
        FavoriteEntry::Bot(s) => view().child(bot_avatar_live_passive(
            s.bot.id.as_str(),
            &s.bot.avatar,
            s.expression,
            bot_av_size,
            theme.dark,
            false,
            avatar_clock,
        )),
        FavoriteEntry::Room(r) => {
            let members: Vec<(BotAvatar, BotExpressionState)> = r
                .member_bot_ids
                .iter()
                .filter_map(|id| status_by_id.get(id))
                .take(3)
                .map(|s| (s.bot.avatar.clone(), s.expression))
                .collect();
            view().child(bot_group_avatar(
                &members,
                room_av_size,
                tile_bg,
                theme.dark,
            ))
        }
    };

    let mut avatar_frame = view().relative().child(avatar_node);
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
                .bg(theme.success)
                .border(px(1.5))
                .border_color(tile_bg)
                .items_center()
                .justify_center()
                .child(
                    text(unread.to_string())
                        .text_size(px(9.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(contrast_fg(theme.success)),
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
                .border_color(tile_bg)
                .animate_pulse(),
        );
    }

    let mut tile = button()
        .on_press(move || bridge.send(cmd.clone()))
        .px(px(if single_hero { 18.0 } else { 6.0 }))
        .py(px(if single_hero { 10.0 } else { 7.0 }))
        .rounded(px(16.0))
        .items_center()
        .gap(px(4.0))
        .cursor_pointer()
        .transition_all()
        .duration(150.0)
        .ease_out()
        .hover(move |s| s.bg(theme.surface_hover).scale(1.03))
        .active(|s| s.scale(0.96));

    if !single_hero {
        tile = tile.w(px(80.0)).min_w(px(0.0));
    }

    if is_selected {
        tile = tile.bg(soft_tint);
    }

    tile = tile.child(avatar_frame).child(
        text(entry.name().to_string())
            .max_w(px(if single_hero { 180.0 } else { 74.0 }))
            .text_size(px(if single_hero { 13.0 } else { 11.5 }))
            .font_weight(if is_selected || single_hero {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(if is_selected || single_hero {
                theme.fg
            } else {
                theme.fg_secondary
            })
            .truncate(),
    );

    if let Some(tag) = tag_label {
        tile = tile.child(render_inline_tag_pill(&tag, theme, !single_hero));
    }

    tile
}

#[allow(clippy::too_many_arguments)]
fn render_bot_row(
    s: &BotStatusSnapshot,
    snap: &BotSpaceSnapshot,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let is_selected = matches!(&snap.target, BotSpaceViewTarget::Bot(id) if id == &s.bot.id);
    let row_bg = if is_selected {
        theme.surface_card
    } else {
        theme.sidebar_bg
    };
    let pal = bot_palette(s.bot.avatar.tile_color, theme.dark);
    let needs_item = s.needs_you.first();
    let (preview_text, preview_is_attention) = if let Some(n) = needs_item {
        let label = locale.tr_fmt(
            "Needs you · {title}",
            "待确认 · {title}",
            "待確認 · {title}",
            &[("title", n.title.clone())],
        );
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
    let is_working =
        matches!(s.expression, BotExpressionState::Working) || !s.active_workers.is_empty();
    let is_paused = s.bot.paused;
    let unread = s.unread_count;
    let accent_col = pal.accent;
    let tag_label = snap.bot_tags.get(&s.bot.id).cloned();

    let mut av_box = view()
        .relative()
        .flex_shrink_0()
        .child(bot_avatar_live_passive(
            s.bot.id.as_str(),
            &s.bot.avatar,
            s.expression,
            40.0,
            theme.dark,
            false,
            avatar_clock,
        ));
    if is_working || preview_is_attention || is_paused {
        let dot_color = if preview_is_attention {
            theme.warning
        } else if is_working {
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
        if is_working || preview_is_attention {
            dot = dot.animate_pulse();
        }
        av_box = av_box.child(dot);
    }

    let activity_ts_ms = snap
        .bot_last_activity_ms
        .get(&s.bot.id)
        .copied()
        .unwrap_or(s.bot.updated_at_ms);
    let ts_label = if activity_ts_ms > 0 {
        format_time_hm(activity_ts_ms)
    } else {
        String::new()
    };
    let has_ts = !ts_label.is_empty();
    let bot_id = s.bot.id.clone();

    let mut row = button()
        .on_press(move || bridge.send(BotSpaceCommand::SelectBot(bot_id.clone())))
        .w_full()
        .px(px(9.0))
        .py(px(7.5))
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

    let mut name_cluster = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(5.5))
        .child(
            text(s.bot.name.clone())
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );

    if let Some(tag) = tag_label {
        name_cluster = name_cluster.child(render_inline_tag_pill(&tag, theme, false));
    }

    if is_paused {
        name_cluster = name_cluster.child(
            text(locale.tr("Paused", "已暂停", "已暫停"))
                .flex_shrink_0()
                .text_size(px(10.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.warning),
        );
    }

    let title_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(name_cluster)
        .child(when(
            move || has_ts,
            move || {
                text(ts_label.clone())
                    .flex_shrink_0()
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
                .flex_shrink_0()
                .min_w(px(17.0))
                .h(px(17.0))
                .px(px(5.0))
                .rounded_full()
                .bg(theme.success)
                .items_center()
                .justify_center()
                .child(
                    text(unread.to_string())
                        .text_size(px(9.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(contrast_fg(theme.success)),
                ),
        );
    }

    row.child(av_box).child(
        view()
            .flex_1()
            .min_w(px(0.0))
            .gap(px(2.0))
            .child(title_row)
            .child(preview_row),
    )
}

#[allow(clippy::too_many_arguments)]
fn render_room_row(
    r: &BotRoomRecord,
    snap: &BotSpaceSnapshot,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    let is_selected = matches!(&snap.target, BotSpaceViewTarget::Room(id) if id == &r.id);
    let row_bg = if is_selected {
        theme.surface_card
    } else {
        theme.sidebar_bg
    };

    let members: Vec<(BotAvatar, BotExpressionState)> = r
        .member_bot_ids
        .iter()
        .filter_map(|id| status_by_id.get(id))
        .take(3)
        .map(|s| (s.bot.avatar.clone(), s.expression))
        .collect();

    let preview_text = snap
        .room_previews
        .get(&r.id)
        .cloned()
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| {
            locale.tr_fmt(
                "{count} bots in group",
                "{count} 个 Bot 群聊",
                "{count} 個 Bot 群聊",
                &[("count", r.member_bot_ids.len().to_string())],
            )
        });
    let unread = snap.room_unread_counts.get(&r.id).copied().unwrap_or(0);
    let ts_label = if r.updated_at_ms > 0 {
        format_time_hm(r.updated_at_ms)
    } else {
        String::new()
    };
    let has_ts = !ts_label.is_empty();
    let room_id = r.id.clone();

    let mut row = button()
        .on_press(move || bridge.send(BotSpaceCommand::SelectRoom(room_id.clone())))
        .w_full()
        .px(px(9.0))
        .py(px(7.5))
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
            text(r.title.clone())
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        )
        .child(when(
            move || has_ts,
            move || {
                text(ts_label.clone())
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(theme.fg_muted)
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
                .text_color(theme.fg_muted)
                .truncate(),
        );

    if unread > 0 {
        preview_row = preview_row.child(
            view()
                .flex_shrink_0()
                .min_w(px(17.0))
                .h(px(17.0))
                .px(px(5.0))
                .rounded_full()
                .bg(theme.success)
                .items_center()
                .justify_center()
                .child(
                    text(unread.to_string())
                        .text_size(px(9.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(contrast_fg(theme.success)),
                ),
        );
    }

    row.child(
        view()
            .flex_shrink_0()
            .child(bot_group_avatar(&members, 40.0, row_bg, theme.dark)),
    )
    .child(
        view()
            .flex_1()
            .min_w(px(0.0))
            .gap(px(2.0))
            .child(title_row)
            .child(preview_row),
    )
}

#[allow(clippy::too_many_arguments)]
fn render_custom_group_header(
    group: &BotSidebarGroup,
    bot_count: usize,
    is_expanded: bool,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
) -> impl IntoElement {
    let renaming_this = signals.renaming_group_id.get().as_deref() == Some(group.id.as_str());

    if renaming_this {
        let gid_submit = group.id.clone();
        let gid_save = group.id.clone();
        let b_submit = bridge.clone();
        let b_save = bridge;
        let draft = signals.renaming_group_draft.get();
        return view()
            .w_full()
            .px(px(6.0))
            .pt(px(8.0))
            .pb(px(4.0))
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(26.0))
                    .px(px(8.0))
                    .rounded(px(7.0))
                    .bg(theme.surface_subtle)
                    .border_1()
                    .border_color(theme.primary)
                    .justify_center()
                    .child(
                        input()
                            .w_full()
                            .min_w(px(0.0))
                            .value(draft)
                            .placeholder(locale.tr("Group name…", "分组名称…", "分組名稱…"))
                            .placeholder_color(theme.fg_muted)
                            .caret_color(theme.primary)
                            .text_size(px(11.5))
                            .text_color(theme.fg)
                            .on_change(move |v: &str| {
                                signals.renaming_group_draft.set(v.to_string())
                            })
                            .on_submit(move |v: &str| {
                                let name = v.trim().to_string();
                                if !name.is_empty() {
                                    b_submit.send(BotSpaceCommand::RenameBotGroup {
                                        group_id: gid_submit.clone(),
                                        name,
                                    });
                                }
                                signals.renaming_group_id.set(None);
                            }),
                    ),
            )
            .child(icon_btn(
                icons::check(),
                22.0,
                12.0,
                theme.primary,
                theme.surface_hover,
                None,
                move || {
                    let name = signals
                        .renaming_group_draft
                        .get_untracked()
                        .trim()
                        .to_string();
                    if !name.is_empty() {
                        b_save.send(BotSpaceCommand::RenameBotGroup {
                            group_id: gid_save.clone(),
                            name,
                        });
                    }
                    signals.renaming_group_id.set(None);
                },
            ))
            .child(icon_btn(
                icons::x_mark(),
                22.0,
                12.0,
                theme.fg_muted,
                theme.surface_hover,
                None,
                move || signals.renaming_group_id.set(None),
            ));
    }

    let gid_toggle = group.id.clone();
    let gid_rename = group.id.clone();
    let gname_rename = group.name.clone();
    let gid_delete = group.id.clone();
    let b_toggle = bridge.clone();
    let b_delete = bridge;

    let label = if !is_expanded && bot_count > 0 {
        format!("{} · {bot_count}", group.name)
    } else {
        group.name.clone()
    };

    view()
        .w_full()
        .px(px(4.0))
        .pt(px(9.0))
        .pb(px(3.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(4.0))
        .child(
            button()
                .on_press(move || {
                    b_toggle.send(BotSpaceCommand::ToggleBotGroupCollapsed {
                        group_id: gid_toggle.clone(),
                    });
                })
                .flex_1()
                .min_w(px(0.0))
                .px(px(4.0))
                .py(px(2.0))
                .rounded(px(6.0))
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .cursor_pointer()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(
                    svg(if is_expanded {
                        icons::chevron_down()
                    } else {
                        icons::chevron_right()
                    })
                    .size(px(11.0))
                    .flex_shrink_0()
                    .text_color(theme.fg_muted),
                )
                .child(
                    text(label)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        )
        .child(
            view()
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .child(icon_btn(
                    icons::edit_pencil(),
                    20.0,
                    11.0,
                    theme.fg_muted,
                    theme.surface_hover,
                    None,
                    move || {
                        signals.renaming_group_draft.set(gname_rename.clone());
                        signals.renaming_group_id.set(Some(gid_rename.clone()));
                    },
                ))
                .child(icon_btn(
                    icons::trash(),
                    20.0,
                    11.0,
                    theme.fg_muted,
                    with_alpha(theme.danger, 0.12),
                    None,
                    move || {
                        b_delete.send(BotSpaceCommand::DeleteBotGroup {
                            group_id: gid_delete.clone(),
                        });
                    },
                )),
        )
}

pub fn render_sidebar(
    snap: &BotSpaceSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement + use<> {
    let locale = snap.locale;
    let query_raw = signals.search_query.get();
    let query = query_raw.trim().to_ascii_lowercase();
    let has_rooms = !snap.rooms.is_empty();
    let active_filter = if has_rooms {
        signals.filter_tab.get().min(2)
    } else {
        0
    };

    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();
    let room_by_id: HashMap<&str, &BotRoomRecord> =
        snap.rooms.iter().map(|r| (r.id.as_str(), r)).collect();

    // Filter Bots by query (matching name, tag, and description)
    let mut matching_bots: Vec<&BotStatusSnapshot> = if active_filter == 2 {
        Vec::new()
    } else {
        snap.statuses
            .iter()
            .filter(|s| {
                if query.is_empty() {
                    return true;
                }
                let tag_hit = snap
                    .bot_tags
                    .get(&s.bot.id)
                    .is_some_and(|tag| tag.to_ascii_lowercase().contains(&query));
                s.bot.name.to_ascii_lowercase().contains(&query)
                    || s.bot.description.to_ascii_lowercase().contains(&query)
                    || tag_hit
            })
            .collect()
    };
    matching_bots.sort_by_key(|s| std::cmp::Reverse(s.bot.updated_at_ms));

    // Filter Group Rooms by query
    let mut matching_rooms: Vec<&BotRoomRecord> = if active_filter == 1 {
        Vec::new()
    } else {
        snap.rooms
            .iter()
            .filter(|r| query.is_empty() || r.title.to_ascii_lowercase().contains(&query))
            .collect()
    };
    matching_rooms.sort_by_key(|r| std::cmp::Reverse(r.updated_at_ms));

    let matching_bot_ids: HashSet<&BotId> = matching_bots.iter().map(|s| &s.bot.id).collect();
    let matching_room_ids: HashSet<&str> = matching_rooms.iter().map(|r| r.id.as_str()).collect();

    // Ordered Favorites showcase (preserves user's pin order)
    let mut favorite_entries: Vec<FavoriteEntry<'_>> = Vec::new();
    for key in &snap.pinned_keys {
        if let Some(raw_bid) = key.strip_prefix("bot:") {
            if let Some(status) = snap
                .statuses
                .iter()
                .find(|s| s.bot.id.as_str() == raw_bid)
                .filter(|s| matching_bot_ids.contains(&s.bot.id))
            {
                favorite_entries.push(FavoriteEntry::Bot(status));
            }
        } else if let Some(raw_rid) = key.strip_prefix("room:")
            && let Some(room) = room_by_id
                .get(raw_rid)
                .copied()
                .filter(|r| matching_room_ids.contains(r.id.as_str()))
        {
            favorite_entries.push(FavoriteEntry::Room(room));
        }
    }

    // Header: Title + New Bot Group + New Group Chat + New Bot + Search + Optional Inline Group Creator + Filter Tabs
    let b_group_chat = bridge.clone();
    let b_create = bridge.clone();
    let is_new_group_chat = matches!(snap.target, BotSpaceViewTarget::NewGroup);
    let is_create_bot = matches!(snap.target, BotSpaceViewTarget::CreateBot);
    let new_group_open = signals.new_group_open.get();

    let mut header = view()
        .w_full()
        .px(px(14.0))
        .pt(px(8.0))
        .pb(px(9.0))
        .gap(px(8.0))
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
                            icons::folder_plus(),
                            28.0,
                            14.0,
                            if new_group_open {
                                theme.primary
                            } else {
                                theme.fg_secondary
                            },
                            theme.surface_hover,
                            Some(if new_group_open {
                                theme.surface_active
                            } else {
                                theme.surface_subtle
                            }),
                            move || {
                                let next = !signals.new_group_open.get();
                                signals.new_group_open.set(next);
                                if !next {
                                    signals.new_group_draft.set(String::new());
                                }
                            },
                        ))
                        .child(icon_btn(
                            icons::users(),
                            28.0,
                            14.5,
                            if is_new_group_chat {
                                theme.primary
                            } else {
                                theme.fg_secondary
                            },
                            theme.surface_hover,
                            Some(if is_new_group_chat {
                                theme.surface_active
                            } else {
                                theme.surface_subtle
                            }),
                            move || b_group_chat.send(BotSpaceCommand::OpenNewGroup),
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
                            "Search bots, tags & groups…",
                            "搜索 Bot、标签与群聊…",
                            "搜尋 Bot、標籤與群聊…",
                        ))
                        .placeholder_color(theme.fg_muted)
                        .caret_color(theme.primary)
                        .text_size(px(12.5))
                        .text_color(theme.fg)
                        .on_change(move |val: &str| signals.search_query.set(val.to_string())),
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
                            move || signals.search_query.set(String::new()),
                        )
                    },
                )),
        );

    if new_group_open {
        let draft = signals.new_group_draft.get();
        let b_add_submit = bridge.clone();
        let b_add_btn = bridge.clone();
        header = header.child(
            view()
                .w_full()
                .h(px(30.0))
                .px(px(8.0))
                .rounded(px(9.0))
                .bg(theme.surface_subtle)
                .border_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(
                    svg(icons::folder())
                        .size(px(12.5))
                        .flex_shrink_0()
                        .text_color(theme.primary),
                )
                .child(
                    input()
                        .flex_1()
                        .min_w(px(0.0))
                        .value(draft)
                        .placeholder(locale.tr("New group name…", "新建分组名称…", "新建分組名稱…"))
                        .placeholder_color(theme.fg_muted)
                        .caret_color(theme.primary)
                        .text_size(px(12.0))
                        .text_color(theme.fg)
                        .on_change(move |val: &str| signals.new_group_draft.set(val.to_string()))
                        .on_submit(move |val: &str| {
                            let name = val.trim().to_string();
                            if !name.is_empty() {
                                b_add_submit.send(BotSpaceCommand::CreateBotGroup { name });
                                signals.new_group_draft.set(String::new());
                                signals.new_group_open.set(false);
                            }
                        }),
                )
                .child(icon_btn(
                    icons::check(),
                    22.0,
                    12.5,
                    theme.primary,
                    theme.surface_hover,
                    None,
                    move || {
                        let name = signals.new_group_draft.get_untracked().trim().to_string();
                        if !name.is_empty() {
                            b_add_btn.send(BotSpaceCommand::CreateBotGroup { name });
                            signals.new_group_draft.set(String::new());
                            signals.new_group_open.set(false);
                        }
                    },
                ))
                .child(icon_btn(
                    icons::x_mark(),
                    22.0,
                    12.0,
                    theme.fg_muted,
                    theme.surface_hover,
                    None,
                    move || {
                        signals.new_group_draft.set(String::new());
                        signals.new_group_open.set(false);
                    },
                )),
        );
    }

    if has_rooms {
        header = header.child(segmented_tabs(
            &[
                (locale.tr("All", "全部", "全部"), 0),
                (locale.tr("Bots", "单聊", "單聊"), 1),
                (locale.tr("Groups", "群聊", "群聊"), 2),
            ],
            active_filter,
            theme,
            move |idx| signals.filter_tab.set(idx),
        ));
    }

    // Centered top Favorites showcase
    let mut favorites_section = view().w_full().px(px(12.0));
    if !favorite_entries.is_empty() {
        favorites_section = favorites_section.pt(px(2.0)).pb(px(10.0)).gap(px(6.0));
        if favorite_entries.len() == 1 {
            favorites_section = favorites_section.items_center().child(render_favorite_tile(
                &favorite_entries[0],
                snap,
                &status_by_id,
                theme,
                bridge.clone(),
                avatar_clock,
                true,
            ));
        } else {
            for chunk in favorite_entries.chunks(3) {
                let mut row = view()
                    .w_full()
                    .flex_row()
                    .items_start()
                    .justify_center()
                    .gap(px(6.0));
                for entry in chunk {
                    row = row.child(render_favorite_tile(
                        entry,
                        snap,
                        &status_by_id,
                        theme,
                        bridge.clone(),
                        avatar_clock,
                        false,
                    ));
                }
                favorites_section = favorites_section.child(row);
            }
        }
    }

    // Grouped sections list: Group Chats -> User Custom Bot Groups -> Ungrouped Bots
    let mut list_col = view().w_full().px(px(10.0)).pb(px(14.0)).gap(px(2.0));
    let has_any_visible = !matching_bots.is_empty()
        || !matching_rooms.is_empty()
        || (query.is_empty() && active_filter != 2 && !snap.custom_groups.is_empty());

    if !has_any_visible {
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
        // 1. Multi-Bot Group Chats section
        if !matching_rooms.is_empty() {
            list_col = list_col.child(render_section_label(
                locale.tr("Groups", "群聊", "群聊"),
                theme,
            ));
            for r in &matching_rooms {
                list_col = list_col.child(render_room_row(
                    r,
                    snap,
                    &status_by_id,
                    locale,
                    theme,
                    bridge.clone(),
                ));
            }
        }

        // 2. Custom Bot Groups & Ungrouped Bots
        if active_filter != 2 {
            let valid_group_ids: HashSet<&str> =
                snap.custom_groups.iter().map(|g| g.id.as_str()).collect();
            let mut bots_by_group: HashMap<&str, Vec<&BotStatusSnapshot>> = HashMap::new();
            let mut ungrouped_bots: Vec<&BotStatusSnapshot> = Vec::new();

            for s in &matching_bots {
                if let Some(gid) = snap
                    .bot_group_assignments
                    .get(&s.bot.id)
                    .map(|g| g.as_str())
                    .filter(|gid| valid_group_ids.contains(gid))
                {
                    bots_by_group.entry(gid).or_default().push(s);
                } else {
                    ungrouped_bots.push(s);
                }
            }

            let mut rendered_custom_groups = 0usize;
            for group in &snap.custom_groups {
                let members = bots_by_group
                    .get(group.id.as_str())
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                if !query.is_empty() && members.is_empty() {
                    continue;
                }
                rendered_custom_groups += 1;
                let is_expanded = !group.collapsed || !query.is_empty();
                list_col = list_col.child(render_custom_group_header(
                    group,
                    members.len(),
                    is_expanded,
                    locale,
                    theme,
                    bridge.clone(),
                    signals,
                ));
                if is_expanded {
                    if members.is_empty() {
                        list_col = list_col.child(
                            view().w_full().px(px(14.0)).py(px(6.0)).child(
                                text(locale.tr(
                                    "Assign Bots in Bot Details",
                                    "可在 Bot 详情中分配至此分组",
                                    "可在 Bot 詳情中分配至此分組",
                                ))
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                            ),
                        );
                    } else {
                        for s in members {
                            list_col = list_col.child(render_bot_row(
                                s,
                                snap,
                                locale,
                                theme,
                                bridge.clone(),
                                avatar_clock,
                            ));
                        }
                    }
                }
            }

            if !ungrouped_bots.is_empty() {
                if rendered_custom_groups > 0 {
                    list_col = list_col.child(render_section_label(
                        locale.tr("Other Bots", "其他 Bot", "其他 Bot"),
                        theme,
                    ));
                } else if !matching_rooms.is_empty() {
                    list_col = list_col.child(render_section_label(
                        locale.tr("Bots", "Bots", "Bots"),
                        theme,
                    ));
                }
                for s in &ungrouped_bots {
                    list_col = list_col.child(render_bot_row(
                        s,
                        snap,
                        locale,
                        theme,
                        bridge.clone(),
                        avatar_clock,
                    ));
                }
            }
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
                let label = locale.tr_fmt(
                    "{count} idle bots — Review",
                    "{count} 个闲置 Bot · 清理",
                    "{count} 個閒置 Bot · 清理",
                    &[("count", idle_count.to_string())],
                );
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
                .child(favorites_section)
                .child(list_col),
        )
        .child(footer)
}
