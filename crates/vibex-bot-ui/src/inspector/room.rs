//! Classic Contact-Sheet Right Inspector for Multi-Bot Group Rooms:
//! - Preserves the classic warm `card_box` visual language and 3-tab structure
//!   (`Details` | `Library` | `Members`) with minimal top-right (`⭐` + `×`).
//! - Layers targeted optimizations seamlessly: click room title for inline
//!   rename, click the 66px group avatar for a member live-status dropdown,
//!   and surface a `Collaboration Activity` card at the top of `Details`
//!   whenever members have active `Needs you`, Workers, or Follow-ups.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    AgentSessionState, BotAvatar, BotExpressionState, BotId, BotItem, BotItemId, BotItemStatus,
    BotManagedSessionState, BotManagedSessionSummary, BotNeedsYouEntry, BotRoomRecord,
    BotRoomReplyMode, BotStatusSnapshot, BotWorkerSummary, QualifiedBotRef, unix_timestamp_ms,
};

use crate::{
    avatar::{bot_avatar_circle, bot_group_avatar},
    bridge::{
        BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot, RevealInspectorRequest,
        RevealInspectorTarget,
    },
    controls::{
        badge_pill, choice_pill, format_short_relative_time, gradient_button, icon_btn,
        pill_button, section_header, segmented_tabs,
    },
    icons,
    theme::{SpaceTheme, bot_palette, room_reply_mode_label, with_alpha},
};

use super::{
    BotInspectorSignals,
    home::format_item_number_badge,
    primitives::{card_box, info_row, styled_input},
};

/// Unified `Needs you` item surfaced in a Group Room's Collaboration Activity Board.
pub(crate) enum RoomNeedsYouRow<'a> {
    Entry {
        member: &'a BotStatusSnapshot,
        entry: &'a BotNeedsYouEntry,
    },
    Item {
        member: &'a BotStatusSnapshot,
        item: &'a BotItem,
    },
}

impl<'a> RoomNeedsYouRow<'a> {
    fn member(&self) -> &'a BotStatusSnapshot {
        match self {
            Self::Entry { member, .. } | Self::Item { member, .. } => member,
        }
    }

    fn title(&self) -> &str {
        match self {
            Self::Entry { entry, .. } => &entry.title,
            Self::Item { item, .. } => &item.title,
        }
    }

    fn item_id(&self) -> Option<BotItemId> {
        match self {
            Self::Entry { entry, .. } => entry.item_id.clone(),
            Self::Item { item, .. } => Some(item.id.clone()),
        }
    }

    fn item_number(&self) -> Option<u64> {
        match self {
            Self::Entry { entry, .. } => entry.item_number,
            Self::Item { item, .. } => (item.number > 0).then_some(item.number),
        }
    }

    fn sort_ts(&self) -> i64 {
        match self {
            Self::Entry { entry, .. } => entry.created_at_ms,
            Self::Item { item, .. } => item.updated_at_ms,
        }
    }
}

/// Aggregated cross-member live collaboration snapshot for a Group Room.
pub(crate) struct RoomActivitySummary<'a> {
    pub(crate) total_needs_you: usize,
    pub(crate) total_running: usize,
    pub(crate) needs_you: Vec<RoomNeedsYouRow<'a>>,
    pub(crate) active_workers: Vec<(&'a BotStatusSnapshot, &'a BotWorkerSummary)>,
    pub(crate) active_managed: Vec<(&'a BotStatusSnapshot, &'a BotManagedSessionSummary)>,
    pub(crate) open_followups: Vec<(&'a BotStatusSnapshot, &'a BotItem)>,
}

fn is_active_managed_session(ms: &BotManagedSessionSummary) -> bool {
    ms.custody_state == BotManagedSessionState::Controlled
        || matches!(
            ms.session_state,
            AgentSessionState::Running | AgentSessionState::Initializing
        )
}

/// Aggregates `Needs you`, `Active Work`, and open `Follow-ups` across all local
/// members of `room`, optionally filtered by a specific member or `needs_you_only`.
pub(crate) fn collect_room_activity<'a>(
    room: &BotRoomRecord,
    status_by_id: &HashMap<&BotId, &'a BotStatusSnapshot>,
    filter_member: Option<&BotId>,
    needs_you_only: bool,
) -> RoomActivitySummary<'a> {
    let mut total_needs_you = 0usize;
    let mut total_running = 0usize;
    let mut needs_you = Vec::new();
    let mut active_workers = Vec::new();
    let mut active_managed = Vec::new();
    let mut open_followups = Vec::new();

    for member_id in &room.member_bot_ids {
        let Some(&member) = status_by_id.get(member_id) else {
            continue;
        };

        let mut covered_item_ids: HashSet<&BotItemId> = HashSet::new();
        let mut member_ny_count = member.needs_you.len();
        for entry in &member.needs_you {
            if let Some(ref iid) = entry.item_id {
                covered_item_ids.insert(iid);
            }
        }
        let extra_ny_items: Vec<&BotItem> = member
            .open_items
            .iter()
            .filter(|it| it.status == BotItemStatus::NeedsYou && !covered_item_ids.contains(&it.id))
            .collect();
        member_ny_count += extra_ny_items.len();
        total_needs_you += member_ny_count;

        let member_active_managed: Vec<&BotManagedSessionSummary> = member
            .managed_sessions
            .iter()
            .filter(|ms| is_active_managed_session(ms))
            .collect();
        let member_running = member.active_workers.len() + member_active_managed.len();
        if member_running > 0 {
            total_running += member_running;
        } else if matches!(member.expression, BotExpressionState::Working) {
            total_running += 1;
        }

        if let Some(target_id) = filter_member
            && target_id != &member.bot.id
        {
            continue;
        }

        for entry in &member.needs_you {
            needs_you.push(RoomNeedsYouRow::Entry { member, entry });
        }
        for item in extra_ny_items {
            needs_you.push(RoomNeedsYouRow::Item { member, item });
        }

        if !needs_you_only {
            for worker in &member.active_workers {
                active_workers.push((member, worker));
            }
            for ms in member_active_managed {
                active_managed.push((member, ms));
            }
            for item in &member.open_items {
                if matches!(
                    item.status,
                    BotItemStatus::Working | BotItemStatus::Waiting | BotItemStatus::Planned
                ) {
                    open_followups.push((member, item));
                }
            }
        }
    }

    needs_you.sort_by_key(|row| std::cmp::Reverse(row.sort_ts()));
    active_workers.sort_by_key(|(_, w)| std::cmp::Reverse(w.updated_at_ms));
    active_managed.sort_by_key(|(_, ms)| std::cmp::Reverse(ms.updated_at_ms));
    open_followups.sort_by_key(|(_, it)| std::cmp::Reverse(it.updated_at_ms));

    RoomActivitySummary {
        total_needs_you,
        total_running,
        needs_you,
        active_workers,
        active_managed,
        open_followups,
    }
}

/// Renders the right Contact-Sheet Inspector for a Multi-Bot Group Room.
pub fn render_room_inspector(
    snap: &BotSpaceSnapshot,
    room: &BotRoomRecord,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement + use<> {
    sig.sync_for_room(room);

    let locale = snap.locale;
    let active_tab = sig.tab.get().min(2);
    let now_ms = unix_timestamp_ms();
    let code_family = SharedString::from(snap.appearance.code_font_family_or_default().to_string());
    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();

    let hero_members: Vec<(BotAvatar, BotExpressionState)> = room
        .member_bot_ids
        .iter()
        .filter_map(|id| status_by_id.get(id))
        .take(3)
        .map(|s| (s.bot.avatar.clone(), s.expression))
        .collect();

    let filter_member = sig.room_filter_member.get();
    let needs_you_only = sig.room_needs_you_only.get();
    let activity =
        collect_room_activity(room, &status_by_id, filter_member.as_ref(), needs_you_only);

    let pin_key = format!("room:{}", room.id);
    let is_pinned = snap.pinned_keys.iter().any(|k| k == &pin_key);
    let b_pin = bridge.clone();

    let room_name_editing = sig.room_name_editing.get();
    let title_node: AnyElement = if room_name_editing {
        let rid_submit = room.id.clone();
        let rid_save = room.id.clone();
        let b_submit = bridge.clone();
        let b_save = bridge.clone();
        view()
            .w_full()
            .max_w(px(240.0))
            .px(px(6.0))
            .py(px(3.0))
            .rounded(px(8.0))
            .bg(theme.surface_subtle)
            .border_1()
            .border_color(theme.primary)
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(
                input()
                    .flex_1()
                    .min_w(px(0.0))
                    .value(move || sig.room_title.get())
                    .placeholder(locale.tr("Group name", "群聊名称", "群聊名稱"))
                    .placeholder_color(theme.fg_muted)
                    .caret_color(theme.primary)
                    .text_size(px(14.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.fg)
                    .on_change(move |v: &str| sig.room_title.set(v.to_string()))
                    .on_key_press(move |key: &str| {
                        if key == "Escape" {
                            sig.room_name_editing.set(false);
                        }
                    })
                    .on_submit(move |v: &str| {
                        let next_title = v.trim().to_string();
                        if !next_title.is_empty() {
                            b_submit.send(BotSpaceCommand::UpdateRoom {
                                room_id: rid_submit.clone(),
                                title: Some(next_title),
                                lead_bot_id: None,
                                sticky_bot_id: None,
                                member_bot_ids: None,
                                member_refs: None,
                                reply_mode: None,
                            });
                        }
                        sig.room_name_editing.set(false);
                    }),
            )
            .child(icon_btn(
                icons::check(),
                20.0,
                11.5,
                theme.primary,
                theme.surface_hover,
                None,
                move || {
                    let next_title = sig.room_title.get_untracked().trim().to_string();
                    if !next_title.is_empty() {
                        b_save.send(BotSpaceCommand::UpdateRoom {
                            room_id: rid_save.clone(),
                            title: Some(next_title),
                            lead_bot_id: None,
                            sticky_bot_id: None,
                            member_bot_ids: None,
                            member_refs: None,
                            reply_mode: None,
                        });
                    }
                    sig.room_name_editing.set(false);
                },
            ))
            .child(icon_btn(
                icons::x_mark(),
                20.0,
                11.0,
                theme.fg_muted,
                theme.surface_hover,
                None,
                move || sig.room_name_editing.set(false),
            ))
            .into_element()
    } else {
        let initial_title = room.title.clone();
        button()
            .on_press(move || {
                sig.room_title.set(initial_title.clone());
                sig.room_name_editing.set(true);
            })
            .px(px(6.0))
            .py(px(1.5))
            .rounded(px(6.0))
            .cursor_pointer()
            .transition_colors()
            .duration(120.0)
            .hover(move |s| s.bg(theme.surface_hover))
            .child(
                text(room.title.clone())
                    .text_size(px(16.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.fg)
                    .truncate(),
            )
            .into_element()
    };

    let member_dropdown_open = sig.room_member_dropdown_open.get();
    let mut hero = view()
        .w_full()
        .relative()
        .px(px(16.0))
        .pt(px(18.0))
        .pb(px(12.0))
        .items_center()
        .gap(px(10.0))
        .border_b_1()
        .border_color(theme.border_subtle)
        .child(
            view()
                .absolute()
                .top(px(10.0))
                .right(px(38.0))
                .z_index(10)
                .flex_row()
                .items_center()
                .child(icon_btn(
                    icons::star(is_pinned),
                    26.0,
                    13.5,
                    if is_pinned {
                        theme.warning
                    } else {
                        theme.fg_muted
                    },
                    theme.surface_hover,
                    None,
                    move || b_pin.send(BotSpaceCommand::TogglePin(pin_key.clone())),
                )),
        )
        .child(
            button()
                .on_press(move || {
                    sig.room_member_dropdown_open
                        .set(!sig.room_member_dropdown_open.get_untracked());
                })
                .p(px(2.0))
                .rounded_full()
                .cursor_pointer()
                .transition_all()
                .duration(140.0)
                .hover(|s| s.scale(1.04))
                .child(bot_group_avatar(
                    &hero_members,
                    66.0,
                    theme.inspector_bg,
                    theme.dark,
                )),
        )
        .child(title_node);

    if member_dropdown_open {
        let effective_refs = room.effective_member_refs();
        let peer_online_by_id: HashMap<&str, bool> = snap
            .peer_instances
            .iter()
            .map(|p| (p.instance_id.as_str(), p.online))
            .collect();
        let mut dd = view()
            .w_full()
            .p(px(6.0))
            .rounded(px(11.0))
            .bg(theme.surface_card)
            .border_1()
            .border_color(theme.border_subtle)
            .gap(px(3.0));
        for member_ref in &effective_refs {
            if member_ref.is_local() {
                let bid = &member_ref.bot_id;
                if let Some(st) = status_by_id.get(bid) {
                    let is_working = matches!(st.expression, BotExpressionState::Working)
                        || !st.active_workers.is_empty();
                    let ny_cnt = st.needs_you.len();
                    let status_str = if st.bot.paused {
                        locale.tr("Paused", "已暂停", "已暫停").to_string()
                    } else if ny_cnt > 0 {
                        locale.tr_fmt(
                            "{count} need you",
                            "{count} 待确认",
                            "{count} 待確認",
                            &[("count", ny_cnt.to_string())],
                        )
                    } else if is_working {
                        locale.tr("Working", "处理中", "處理中").to_string()
                    } else {
                        locale.tr("Active", "在线", "在線").to_string()
                    };
                    let status_fg = if ny_cnt > 0 || st.bot.paused {
                        theme.warning
                    } else if is_working {
                        theme.success
                    } else {
                        theme.fg_muted
                    };
                    let b_open = bridge.clone();
                    let target_bid = bid.clone();
                    dd = dd.child(
                        button()
                            .on_press(move || {
                                sig.room_member_dropdown_open.set(false);
                                b_open.send(BotSpaceCommand::SelectBot(target_bid.clone()));
                            })
                            .w_full()
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(8.0))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.surface_hover))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(bot_avatar_circle(
                                        &st.bot.avatar,
                                        st.expression,
                                        22.0,
                                        theme.dark,
                                        false,
                                    ))
                                    .child(
                                        text(st.bot.name.clone())
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg)
                                            .truncate(),
                                    ),
                            )
                            .child(
                                text(status_str)
                                    .flex_shrink_0()
                                    .text_size(px(10.5))
                                    .text_color(status_fg),
                            ),
                    );
                }
            } else if let Some(inst) = member_ref.instance_id.as_deref() {
                let display_name = member_ref
                    .cached_name
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| member_ref.bot_id.as_str())
                    .to_string();
                let peer_online = peer_online_by_id.get(inst).copied().unwrap_or(false);
                dd = dd.child(
                    view()
                        .w_full()
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(8.0))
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
                                .gap(px(6.0))
                                .child(view().size(px(6.5)).rounded_full().bg(if peer_online {
                                    theme.success
                                } else {
                                    theme.fg_muted
                                }))
                                .child(
                                    text(display_name)
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg)
                                        .truncate(),
                                ),
                        )
                        .child(badge_pill(
                            &format!("@{inst}"),
                            theme.surface_subtle,
                            theme.fg_muted,
                        )),
                );
            }
        }
        hero = hero.child(dd);
    }

    hero = hero.child(segmented_tabs(
        &[
            (locale.tr("Details", "详情", "詳情"), 0),
            (locale.tr("Library", "知识库", "知識庫"), 1),
            (locale.tr("Members", "成员", "成員"), 2),
        ],
        active_tab,
        theme,
        move |idx| sig.tab.set(idx),
    ));

    let body = match active_tab {
        0 => render_room_details_tab(
            snap,
            room,
            &status_by_id,
            &activity,
            &code_family,
            now_ms,
            theme,
            bridge.clone(),
            sig,
        ),
        1 => {
            let mut lib = view().w_full().p(px(14.0)).gap(px(10.0));
            let mut card = card_box(theme).child(section_header(
                locale.tr("Member Libraries", "成员记忆库", "成員記憶庫"),
                theme,
            ));
            for bid in &room.member_bot_ids {
                if let Some(st) = status_by_id.get(bid) {
                    let b_open = bridge.clone();
                    let id = bid.clone();
                    card = card.child(
                        button()
                            .on_press(move || {
                                b_open.send(BotSpaceCommand::OpenGlobalMemory(id.clone()))
                            })
                            .w_full()
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(10.0))
                            .bg(theme.surface_subtle)
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .cursor_pointer()
                            .transition_all()
                            .duration(130.0)
                            .ease_out()
                            .hover(move |s| s.bg(theme.surface_hover))
                            .active(|s| s.scale(0.985))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(bot_avatar_circle(
                                        &st.bot.avatar,
                                        st.expression,
                                        24.0,
                                        theme.dark,
                                        false,
                                    ))
                                    .child(
                                        text(format!("{} · MEMORY.md", st.bot.name))
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg),
                                    ),
                            )
                            .child(
                                svg(icons::chevron_right())
                                    .size(px(13.0))
                                    .text_color(theme.fg_muted),
                            ),
                    );
                }
            }
            lib = lib.child(card);
            lib
        }
        _ => render_room_members_tab(snap, room, &status_by_id, theme, bridge.clone()),
    };

    view()
        .w_full()
        .min_w(px(0.0))
        .h_full()
        .bg(theme.inspector_bg)
        .border_l_1()
        .border_color(theme.border_subtle)
        .child(hero)
        .child(scroll().flex_1().min_h(px(0.0)).child(body))
}

#[allow(clippy::too_many_arguments)]
fn render_room_details_tab(
    snap: &BotSpaceSnapshot,
    room: &BotRoomRecord,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    activity: &RoomActivitySummary<'_>,
    code_family: &SharedString,
    now_ms: i64,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> View {
    let locale = snap.locale;
    let cur_title = sig.room_title.get();
    let save_title = cur_title.clone();
    let b_save = bridge.clone();
    let rid_save = room.id.clone();

    let lead_name = status_by_id
        .get(&room.lead_bot_id)
        .map(|s| s.bot.name.clone())
        .unwrap_or_else(|| "Bot".to_string());
    let last_spoke_name = room
        .last_addressed_bot_id
        .as_ref()
        .and_then(|id| status_by_id.get(id))
        .map(|s| s.bot.name.clone())
        .unwrap_or_else(|| "—".to_string());

    let confirming = sig.confirm_delete_room.get().as_deref() == Some(room.id.as_str());
    let b_del = bridge.clone();
    let rid_del = room.id.clone();
    let rid_arm = room.id.clone();

    let mut col = view().w_full().p(px(14.0)).gap(px(12.0));

    // Conditional live Collaboration Activity card when members have active work/items
    let has_activity = !activity.needs_you.is_empty()
        || !activity.active_workers.is_empty()
        || !activity.active_managed.is_empty()
        || !activity.open_followups.is_empty()
        || sig.room_filter_member.get().is_some()
        || sig.room_needs_you_only.get();

    if has_activity {
        col = col.child(render_room_activity_card(
            snap,
            room,
            status_by_id,
            activity,
            code_family,
            now_ms,
            theme,
            bridge.clone(),
            sig,
        ));
    }

    // Classic Group Settings card
    col = col.child(
        card_box(theme)
            .child(section_header(
                locale.tr("Group Settings", "群聊设置", "群聊設定"),
                theme,
            ))
            .child(styled_input(
                cur_title,
                locale.tr("Group name", "群聊名称", "群聊名稱"),
                theme.primary,
                theme,
                false,
                move |v| sig.room_title.set(v),
            ))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .justify_end()
                    .child(gradient_button(
                        locale.tr("Save name", "保存名称", "儲存名稱"),
                        Some(icons::check()),
                        theme.primary,
                        theme.primary_hover,
                        theme.primary_fg,
                        save_title.trim().is_empty(),
                        move || {
                            b_save.send(BotSpaceCommand::UpdateRoom {
                                room_id: rid_save.clone(),
                                title: Some(save_title.trim().to_string()),
                                lead_bot_id: None,
                                sticky_bot_id: None,
                                member_bot_ids: None,
                                member_refs: None,
                                reply_mode: None,
                            })
                        },
                    )),
            ),
    );

    // Classic Routing card (instant-apply Reply Mode)
    let mut mode_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
    for mode in [
        BotRoomReplyMode::DefaultBot,
        BotRoomReplyMode::All,
        BotRoomReplyMode::MentionsOnly,
    ] {
        let b_mode = bridge.clone();
        let rid_mode = room.id.clone();
        let active = room.reply_mode == mode;
        mode_row = mode_row.child(choice_pill(
            room_reply_mode_label(mode, locale),
            active,
            theme.fg,
            theme.surface_active,
            theme,
            move || {
                b_mode.send(BotSpaceCommand::UpdateRoom {
                    room_id: rid_mode.clone(),
                    title: None,
                    lead_bot_id: None,
                    sticky_bot_id: None,
                    member_bot_ids: None,
                    member_refs: None,
                    reply_mode: Some(mode),
                })
            },
        ));
    }
    let mode_hint = match room.reply_mode {
        BotRoomReplyMode::DefaultBot => locale.tr(
            "Replies default to the Lead Bot unless @mentioned. Bots can @Name teammates to hand off.",
            "未 @提及时固定由主责 Bot 回复；Bot 在回复中 @成员 会自动接力下一轮。",
            "未 @提及時固定由主責 Bot 回覆；Bot 在回覆中 @成員 會自動接力下一輪。",
        ),
        BotRoomReplyMode::All => locale.tr(
            "Unaddressed messages notify all members; Bots with nothing to add stay quiet automatically.",
            "未 @提及时全员收到消息，无须发言的 Bot 会自动保持静默；支持 @成员 接力。",
            "未 @提及時全員收到訊息，無須發言的 Bot 會自動保持靜默；支援 @成員 接力。",
        ),
        BotRoomReplyMode::MentionsOnly => locale.tr(
            "Only explicit @Bot or @everyone mentions wake members; unaddressed messages stay quiet.",
            "仅显式 @Bot 或 @所有人 时唤醒对应成员，未 @提及的消息保持静默。",
            "僅顯式 @Bot 或 @所有人 時喚醒對應成員，未 @提及的訊息保持静默。",
        ),
    };
    col = col.child(
        card_box(theme)
            .child(section_header(
                locale.tr("Routing", "消息路由", "訊息路由"),
                theme,
            ))
            .child(
                view()
                    .w_full()
                    .gap(px(6.0))
                    .child(
                        text(locale.tr("Reply Mode", "回复策略", "回覆策略"))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                    )
                    .child(mode_row)
                    .child(
                        text(mode_hint)
                            .text_size(px(11.0))
                            .text_color(theme.fg_muted),
                    ),
            )
            .child(info_row(
                locale.tr("Lead Bot", "主责 Bot", "主責 Bot"),
                lead_name,
                theme,
            ))
            .child(info_row(
                locale.tr("Last Spoke", "最近发言", "最近發言"),
                last_spoke_name,
                theme,
            )),
    );

    // Quiet 2-step Delete Group footer
    col.child(if confirming {
        view()
            .w_full()
            .p(px(11.0))
            .rounded(px(13.0))
            .bg(with_alpha(theme.danger, 0.10))
            .gap(px(8.0))
            .child(
                text(locale.tr(
                    "Delete this group chat?",
                    "确认删除此群聊？",
                    "確認刪除此群聊？",
                ))
                .text_size(px(12.0))
                .text_color(theme.danger),
            )
            .child(
                view()
                    .flex_row()
                    .gap(px(6.0))
                    .child(pill_button(
                        locale.tr("Confirm delete", "确认删除", "確認刪除"),
                        Some(icons::trash()),
                        theme.danger,
                        theme.danger,
                        theme.danger_fg,
                        None,
                        move || {
                            sig.confirm_delete_room.set(None);
                            b_del.send(BotSpaceCommand::DeleteRoom(rid_del.clone()));
                        },
                    ))
                    .child(pill_button(
                        locale.tr("Cancel", "取消", "取消"),
                        None,
                        theme.surface_card,
                        theme.surface_hover,
                        theme.fg_secondary,
                        Some(theme.border_subtle),
                        move || sig.confirm_delete_room.set(None),
                    )),
            )
    } else {
        view()
            .w_full()
            .pt(px(2.0))
            .pb(px(6.0))
            .items_center()
            .child(pill_button(
                locale.tr("Delete Group", "删除群聊", "刪除群聊"),
                Some(icons::trash()),
                with_alpha(theme.danger, 0.08),
                with_alpha(theme.danger, 0.16),
                theme.danger,
                None,
                move || sig.confirm_delete_room.set(Some(rid_arm.clone())),
            ))
    })
}

#[allow(clippy::too_many_arguments)]
fn render_room_activity_card(
    snap: &BotSpaceSnapshot,
    room: &BotRoomRecord,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    activity: &RoomActivitySummary<'_>,
    code_family: &SharedString,
    now_ms: i64,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> View {
    let locale = snap.locale;
    let filter_member = sig.room_filter_member.get();
    let needs_you_only = sig.room_needs_you_only.get();

    let mut header_left = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(section_header(
            locale.tr("Team Activity", "协作动态", "協作動態"),
            theme,
        ));
    if activity.total_needs_you > 0 {
        header_left = header_left.child(badge_pill(
            locale.tr_fmt(
                "{count} need you",
                "{count} 待确认",
                "{count} 待確認",
                &[("count", activity.total_needs_you.to_string())],
            ),
            with_alpha(theme.warning, 0.14),
            theme.warning,
        ));
    } else if activity.total_running > 0 {
        header_left = header_left.child(badge_pill(
            locale.tr_fmt(
                "{count} running",
                "{count} 运行中",
                "{count} 執行中",
                &[("count", activity.total_running.to_string())],
            ),
            with_alpha(theme.success, 0.13),
            theme.success,
        ));
    }

    let mut card = card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(header_left)
            .child(choice_pill(
                locale.tr("Needs you", "仅看待确认", "僅看待確認"),
                needs_you_only,
                theme.warning,
                with_alpha(theme.warning, 0.15),
                theme,
                move || {
                    sig.room_needs_you_only
                        .set(!sig.room_needs_you_only.get_untracked())
                },
            )),
    );

    // Compact member filter strip when >= 2 local members
    if room.member_bot_ids.len() >= 2 {
        let mut filter_row = view().w_full().flex_row().flex_wrap().gap(px(4.0));
        filter_row = filter_row.child(choice_pill(
            locale.tr("All", "全部", "全部"),
            filter_member.is_none(),
            theme.fg,
            theme.surface_active,
            theme,
            move || sig.room_filter_member.set(None),
        ));
        for bid in &room.member_bot_ids {
            if let Some(st) = status_by_id.get(bid) {
                let selected = filter_member.as_ref() == Some(bid);
                let bid_click = bid.clone();
                filter_row = filter_row.child(choice_pill(
                    &st.bot.name,
                    selected,
                    theme.fg,
                    theme.surface_active,
                    theme,
                    move || sig.room_filter_member.set(Some(bid_click.clone())),
                ));
            }
        }
        card = card.child(filter_row);
    }

    for row in activity.needs_you.iter().take(5) {
        let member = row.member();
        let b_jump = bridge.clone();
        let bid_jump = member.bot.id.clone();
        let item_id = row.item_id();
        let num_badge = row.item_number().and_then(format_item_number_badge);
        let rel = format_short_relative_time(row.sort_ts(), now_ms, locale);

        let mut btn = button()
            .on_press(move || {
                b_jump.send(BotSpaceCommand::SelectBot(bid_jump.clone()));
                b_jump.reveal_inspector(RevealInspectorRequest {
                    bot_id: bid_jump.clone(),
                    target: item_id
                        .clone()
                        .map(RevealInspectorTarget::Item)
                        .unwrap_or(RevealInspectorTarget::Activity),
                });
            })
            .w_full()
            .px(px(8.0))
            .py(px(6.0))
            .rounded(px(9.0))
            .bg(with_alpha(theme.warning, 0.10))
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .hover(move |s| s.bg(with_alpha(theme.warning, 0.17)))
            .child(bot_avatar_circle(
                &member.bot.avatar,
                member.expression,
                16.0,
                theme.dark,
                false,
            ));

        if let Some(num) = num_badge {
            btn = btn.child(
                text(num)
                    .font_family(code_family.clone())
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.warning),
            );
        }

        btn = btn.child(
            text(row.title().to_string())
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg)
                .truncate(),
        );

        if !rel.is_empty() {
            btn = btn.child(
                text(rel)
                    .flex_shrink_0()
                    .text_size(px(10.0))
                    .text_color(theme.fg_muted),
            );
        }
        card = card.child(btn);
    }

    for (member, worker) in activity.active_workers.iter().take(4) {
        let pal = bot_palette(member.bot.avatar.tile_color, theme.dark);
        let b_w = bridge.clone();
        let child_sid = worker.child_session_id.clone();
        let bid_fallback = member.bot.id.clone();

        card = card.child(
            button()
                .on_press(move || {
                    if let Some(sid) = child_sid.clone() {
                        b_w.send(BotSpaceCommand::OpenWorkerSession(sid));
                    } else {
                        b_w.send(BotSpaceCommand::SelectBot(bid_fallback.clone()));
                    }
                })
                .w_full()
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(9.0))
                .bg(theme.surface_subtle)
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(bot_avatar_circle(
                    &member.bot.avatar,
                    member.expression,
                    16.0,
                    theme.dark,
                    false,
                ))
                .child(
                    view()
                        .size(px(6.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(pal.accent)
                        .animate_pulse(),
                )
                .child(
                    text(worker.title.clone())
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.5))
                        .text_color(theme.fg)
                        .truncate(),
                ),
        );
    }

    for (member, item) in activity.open_followups.iter().take(4) {
        let b_it = bridge.clone();
        let bid_it = member.bot.id.clone();
        let iid = item.id.clone();
        let num = format_item_number_badge(item.number);

        let mut btn = button()
            .on_press(move || {
                b_it.send(BotSpaceCommand::SelectBot(bid_it.clone()));
                b_it.reveal_inspector(RevealInspectorRequest {
                    bot_id: bid_it.clone(),
                    target: RevealInspectorTarget::Item(iid.clone()),
                });
            })
            .w_full()
            .px(px(8.0))
            .py(px(5.5))
            .rounded(px(9.0))
            .bg(theme.surface_subtle)
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .hover(move |s| s.bg(theme.surface_hover))
            .child(bot_avatar_circle(
                &member.bot.avatar,
                member.expression,
                16.0,
                theme.dark,
                false,
            ));
        if let Some(n) = num {
            btn = btn.child(
                text(n)
                    .font_family(code_family.clone())
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(theme.fg_muted),
            );
        }
        btn = btn.child(
            text(item.title.clone())
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .text_color(theme.fg_secondary)
                .truncate(),
        );
        card = card.child(btn);
    }

    card
}

fn render_room_members_tab(
    snap: &BotSpaceSnapshot,
    room: &BotRoomRecord,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> View {
    let locale = snap.locale;
    let mut members_card = card_box(theme).child(section_header(
        locale.tr("Group Members", "群聊成员", "群聊成員"),
        theme,
    ));

    let effective_refs = room.effective_member_refs();
    let total_members = effective_refs.len();
    let can_remove = total_members > 1;
    let peer_online_by_id: HashMap<&str, bool> = snap
        .peer_instances
        .iter()
        .map(|p| (p.instance_id.as_str(), p.online))
        .collect();

    for member_ref in &effective_refs {
        if member_ref.is_local() {
            let bid = &member_ref.bot_id;
            if let Some(st) = status_by_id.get(bid) {
                let is_lead = &room.lead_bot_id == bid;
                let b_dm = bridge.clone();
                let bid_dm = bid.clone();
                let b_lead = bridge.clone();
                let rid_lead = room.id.clone();
                let bid_lead = bid.clone();

                let b_rm = bridge.clone();
                let rid_rm = room.id.clone();
                let mut next_refs = effective_refs.clone();
                let remove_key = member_ref.key();
                next_refs.retain(|r| r.key() != remove_key);

                members_card = members_card.child(
                    view()
                        .w_full()
                        .py(px(3.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            button()
                                .on_press(move || {
                                    b_dm.send(BotSpaceCommand::SelectBot(bid_dm.clone()))
                                })
                                .flex_1()
                                .min_w(px(0.0))
                                .px(px(5.0))
                                .py(px(4.0))
                                .rounded(px(9.0))
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .cursor_pointer()
                                .transition_all()
                                .duration(130.0)
                                .ease_out()
                                .hover(move |s| s.bg(theme.surface_hover))
                                .active(|s| s.scale(0.985))
                                .child(bot_avatar_circle(
                                    &st.bot.avatar,
                                    st.expression,
                                    28.0,
                                    theme.dark,
                                    false,
                                ))
                                .child(
                                    text(st.bot.name.clone())
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg)
                                        .truncate(),
                                ),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .child(if is_lead {
                                    view().child(badge_pill(
                                        locale.tr("Lead", "主责", "主責"),
                                        with_alpha(theme.primary, 0.14),
                                        theme.primary,
                                    ))
                                } else {
                                    view().child(pill_button(
                                        locale.tr("Make Lead", "设为主责", "設為主責"),
                                        None,
                                        theme.surface_subtle,
                                        theme.surface_hover,
                                        theme.fg_muted,
                                        None,
                                        move || {
                                            b_lead.send(BotSpaceCommand::UpdateRoom {
                                                room_id: rid_lead.clone(),
                                                title: None,
                                                lead_bot_id: Some(bid_lead.clone()),
                                                sticky_bot_id: None,
                                                member_bot_ids: None,
                                                member_refs: None,
                                                reply_mode: None,
                                            })
                                        },
                                    ))
                                })
                                .child(when(
                                    move || can_remove,
                                    move || {
                                        let b = b_rm.clone();
                                        let rid = rid_rm.clone();
                                        let nr = next_refs.clone();
                                        icon_btn(
                                            icons::x_mark(),
                                            22.0,
                                            12.0,
                                            theme.fg_muted,
                                            with_alpha(theme.danger, 0.14),
                                            None,
                                            move || {
                                                b.send(BotSpaceCommand::UpdateRoom {
                                                    room_id: rid.clone(),
                                                    title: None,
                                                    lead_bot_id: None,
                                                    sticky_bot_id: None,
                                                    member_bot_ids: None,
                                                    member_refs: Some(nr.clone()),
                                                    reply_mode: None,
                                                })
                                            },
                                        )
                                    },
                                )),
                        ),
                );
            }
        } else if let Some(inst) = member_ref.instance_id.as_deref() {
            let display_name = member_ref
                .cached_name
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| member_ref.bot_id.as_str())
                .to_string();
            let peer_online = peer_online_by_id.get(inst).copied().unwrap_or(false);
            let b_rm = bridge.clone();
            let rid_rm = room.id.clone();
            let mut next_refs = effective_refs.clone();
            let remove_key = member_ref.key();
            next_refs.retain(|r| r.key() != remove_key);

            members_card = members_card.child(
                view()
                    .w_full()
                    .py(px(4.0))
                    .px(px(5.0))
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
                            .gap(px(8.0))
                            .child(view().size(px(7.0)).rounded_full().bg(if peer_online {
                                theme.success
                            } else {
                                theme.fg_muted
                            }))
                            .child(
                                text(display_name)
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(badge_pill(
                                &format!("@{inst}"),
                                theme.surface_subtle,
                                theme.fg_muted,
                            )),
                    )
                    .child(when(
                        move || can_remove,
                        move || {
                            let b = b_rm.clone();
                            let rid = rid_rm.clone();
                            let nr = next_refs.clone();
                            icon_btn(
                                icons::x_mark(),
                                22.0,
                                12.0,
                                theme.fg_muted,
                                with_alpha(theme.danger, 0.14),
                                None,
                                move || {
                                    b.send(BotSpaceCommand::UpdateRoom {
                                        room_id: rid.clone(),
                                        title: None,
                                        lead_bot_id: None,
                                        sticky_bot_id: None,
                                        member_bot_ids: None,
                                        member_refs: Some(nr.clone()),
                                        reply_mode: None,
                                    })
                                },
                            )
                        },
                    )),
            );
        }
    }

    let mut add_card = card_box(theme).child(section_header(
        locale.tr("Add Bot", "添加成员", "新增成員"),
        theme,
    ));
    let non_members: Vec<&BotStatusSnapshot> = snap
        .statuses
        .iter()
        .filter(|s| {
            !effective_refs
                .iter()
                .any(|r| r.is_local() && r.bot_id == s.bot.id)
        })
        .collect();
    let mut remote_candidates: Vec<(&str, &vibex_core::DiscoverablePeerBotSummary)> = Vec::new();
    for peer in &snap.peer_instances {
        if let Some(peer_bots) = snap.remote_peer_bots.get(&peer.instance_id) {
            for pb in peer_bots {
                let already_in = effective_refs.iter().any(|r| {
                    r.instance_id.as_deref() == Some(peer.instance_id.as_str())
                        && r.bot_id == pb.bot_id
                });
                if !already_in {
                    remote_candidates.push((peer.instance_id.as_str(), pb));
                }
            }
        }
    }
    if non_members.is_empty() && remote_candidates.is_empty() {
        add_card = add_card.child(
            text(locale.tr(
                "All Bots are already in this group.",
                "所有 Bot 都已加入该群聊。",
                "所有 Bot 都已加入該群聊。",
            ))
            .text_size(px(11.5))
            .text_color(theme.fg_muted),
        );
    } else {
        for st in non_members {
            let b_add = bridge.clone();
            let rid_add = room.id.clone();
            let mut next_refs = effective_refs.clone();
            next_refs.push(QualifiedBotRef {
                instance_id: None,
                bot_id: st.bot.id.clone(),
                cached_name: Some(st.bot.name.clone()),
            });
            add_card = add_card.child(
                view()
                    .w_full()
                    .py(px(4.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(bot_avatar_circle(
                                &st.bot.avatar,
                                st.expression,
                                26.0,
                                theme.dark,
                                false,
                            ))
                            .child(
                                text(st.bot.name.clone())
                                    .text_size(px(12.5))
                                    .text_color(theme.fg),
                            ),
                    )
                    .child(pill_button(
                        locale.tr("Add", "添加", "新增"),
                        Some(icons::plus()),
                        theme.surface_subtle,
                        theme.surface_hover,
                        theme.primary,
                        Some(theme.border_subtle),
                        move || {
                            b_add.send(BotSpaceCommand::UpdateRoom {
                                room_id: rid_add.clone(),
                                title: None,
                                lead_bot_id: None,
                                sticky_bot_id: None,
                                member_bot_ids: None,
                                member_refs: Some(next_refs.clone()),
                                reply_mode: None,
                            })
                        },
                    )),
            );
        }
        for (inst_id, pb) in remote_candidates {
            let b_add = bridge.clone();
            let rid_add = room.id.clone();
            let mut next_refs = effective_refs.clone();
            next_refs.push(QualifiedBotRef::remote(
                inst_id.to_string(),
                pb.bot_id.clone(),
                Some(pb.name.clone()),
            ));
            add_card = add_card.child(
                view()
                    .w_full()
                    .py(px(4.0))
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
                                text(pb.name.clone())
                                    .text_size(px(12.5))
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(badge_pill(
                                &format!("@{inst_id}"),
                                theme.surface_subtle,
                                theme.fg_muted,
                            )),
                    )
                    .child(pill_button(
                        locale.tr("Add", "添加", "新增"),
                        Some(icons::plus()),
                        theme.surface_subtle,
                        theme.surface_hover,
                        theme.primary,
                        Some(theme.border_subtle),
                        move || {
                            b_add.send(BotSpaceCommand::UpdateRoom {
                                room_id: rid_add.clone(),
                                title: None,
                                lead_bot_id: None,
                                sticky_bot_id: None,
                                member_bot_ids: None,
                                member_refs: Some(next_refs.clone()),
                                reply_mode: None,
                            })
                        },
                    )),
            );
        }
    }

    view()
        .w_full()
        .p(px(14.0))
        .gap(px(12.0))
        .child(members_card)
        .child(add_card)
}
