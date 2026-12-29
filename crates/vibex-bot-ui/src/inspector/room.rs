//! Right Inspector for Multi-Bot Group Rooms:
//! - Work mode (`Activity` | `Library`): a flat Group Collaboration Activity Board
//!   aggregating all members' `Needs you`, `Active Work`, and open `Follow-ups`
//!   with 16px member micro-avatars, member filter chips, a clickable group avatar
//!   member live-status dropdown, and 1-click deep links into any member Bot's
//!   Direct Inspector or Worker session.
//! - Room Settings drill-down (`⚙` -> sticky 46px breadcrumb): single-layer
//!   inset-grouped settings preserving 100% of Vibex's group name, reply routing,
//!   lead Bot, local + remote `@instance` federated membership, and 2-step delete.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    AgentSessionState, BotExpressionState, BotId, BotItem, BotItemId, BotItemStatus,
    BotManagedSessionState, BotManagedSessionSummary, BotNeedsYouEntry, BotRoomRecord,
    BotRoomReplyMode, BotStatusSnapshot, BotWorkerSummary, QualifiedBotRef, unix_timestamp_ms,
};
use vibex_ui::bot_avatar::GazeTarget;

use crate::{
    avatar::{
        AvatarLiveClock, GroupTroupeBehavior, bot_avatar_circle,
        bot_group_troupe_live_passive_reactive, resolve_room_sender_avatar,
        resolve_room_troupe_members_and_states,
    },
    bridge::{
        BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot, RevealInspectorRequest,
        RevealInspectorTarget,
    },
    controls::{
        badge_pill, choice_pill, format_short_relative_time, icon_btn, pill_button, segmented_tabs,
    },
    icons,
    theme::{SpaceTheme, bot_palette, room_reply_mode_label, with_alpha},
};

use super::{
    BotInspectorSignals,
    home::format_item_number_badge,
    primitives::{
        breadcrumb_bar, card_box, card_section_static_header, info_row, inset_divider, inset_group,
        styled_input,
    },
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

/// Renders the right Inspector for a Multi-Bot Group Room.
pub fn render_room_inspector(
    snap: &BotSpaceSnapshot,
    room: &BotRoomRecord,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement + use<> {
    sig.sync_for_room(room);

    if sig.room_settings_open.get() {
        return render_room_settings_view(snap, room, theme, bridge, sig).into_element();
    }

    let locale = snap.locale;
    let effective_refs = room.effective_member_refs();
    let has_shared_checklist_tab = !snap.room_shared_items.is_empty()
        || effective_refs.iter().any(|r| r.instance_id.is_some());
    let max_tab = if has_shared_checklist_tab { 2 } else { 1 };
    let active_tab = sig.tab.get().min(max_tab);
    let now_ms = unix_timestamp_ms();
    let code_family = SharedString::from(snap.appearance.code_font_family_or_default().to_string());
    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();
    let total_member_count = effective_refs.len();

    let (hero_troupe_members, hero_troupe_states) =
        resolve_room_troupe_members_and_states(snap, room, false);
    let all_local_paused = !room.member_bot_ids.is_empty()
        && !room.has_remote_members()
        && room
            .member_bot_ids
            .iter()
            .filter_map(|id| status_by_id.get(id))
            .all(|s| s.bot.paused || matches!(s.expression, BotExpressionState::Paused));
    let has_streaming = snap
        .room_streaming_replies
        .iter()
        .any(|r| r.room_id == room.id)
        || snap.is_sending_room(&room.id);

    let filter_member = sig.room_filter_member.get();
    let needs_you_only = sig.room_needs_you_only.get();
    let activity =
        collect_room_activity(room, &status_by_id, filter_member.as_ref(), needs_you_only);

    let (status_line_text, status_line_color) =
        if activity.total_needs_you > 0 && activity.total_running > 0 {
            (
                locale.tr_fmt(
                    "{ny} need you · {run} running",
                    "{ny} 待确认 · {run} 运行中",
                    "{ny} 待確認 · {run} 執行中",
                    &[
                        ("ny", activity.total_needs_you.to_string()),
                        ("run", activity.total_running.to_string()),
                    ],
                ),
                theme.warning,
            )
        } else if activity.total_needs_you > 0 {
            (
                locale.tr_fmt(
                    "{ny} need you · {members} members",
                    "{ny} 待确认 · {members} 位成员",
                    "{ny} 待確認 · {members} 位成員",
                    &[
                        ("ny", activity.total_needs_you.to_string()),
                        ("members", total_member_count.to_string()),
                    ],
                ),
                theme.warning,
            )
        } else if activity.total_running > 0 {
            (
                locale.tr_fmt(
                    "{run} running · {members} members",
                    "{run} 运行中 · {members} 位成员",
                    "{run} 執行中 · {members} 位成員",
                    &[
                        ("run", activity.total_running.to_string()),
                        ("members", total_member_count.to_string()),
                    ],
                ),
                theme.primary,
            )
        } else {
            (
                locale.tr_fmt(
                    "{members} members · {mode}",
                    "{members} 位成员 · {mode}",
                    "{members} 位成員 · {mode}",
                    &[
                        ("members", total_member_count.to_string()),
                        (
                            "mode",
                            room_reply_mode_label(room.reply_mode, locale).to_string(),
                        ),
                    ],
                ),
                theme.fg_muted,
            )
        };

    let pin_key = format!("room:{}", room.id);
    let is_pinned = snap.pinned_keys.iter().any(|k| k == &pin_key);
    let b_pin = bridge.clone();
    let dropdown_open = sig.room_member_dropdown_open.get();
    let name_editing = sig.room_name_editing.get();

    let is_room_busy = activity.total_running > 0 || has_streaming;
    let hero_dot_color = if is_room_busy {
        theme.success
    } else if activity.total_needs_you > 0 {
        theme.warning
    } else if all_local_paused {
        theme.fg_muted
    } else {
        theme.success
    };
    let mut hero_status_dot = view()
        .size(px(6.5))
        .flex_shrink_0()
        .rounded_full()
        .bg(hero_dot_color);
    if is_room_busy && !crate::effective_reduce_motion() {
        hero_status_dot = hero_status_dot.animate_pulse();
    }

    let title_pill: AnyElement = if name_editing {
        let rid_submit = room.id.clone();
        let rid_save = room.id.clone();
        let b_submit = bridge.clone();
        let b_save = bridge.clone();
        view()
            .mt(px(-6.0))
            .z_index(1)
            .w_full()
            .max_w(px(236.0))
            .h(px(30.0))
            .px(px(10.0))
            .rounded_full()
            .bg(with_alpha(theme.surface_elevated, 0.96))
            .border_1()
            .border_color(theme.primary)
            .shadow_md()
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
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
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
        let title_hovered = signal(false);
        button()
            .on_press(move || {
                sig.room_title.set(initial_title.clone());
                sig.room_name_editing.set(true);
            })
            .on_mouse_enter(move |_ev: &MouseEvent| title_hovered.set(true))
            .on_mouse_leave(move |_ev: &MouseEvent| title_hovered.set(false))
            .mt(px(-6.0))
            .z_index(1)
            .h(px(28.0))
            .max_w(px(252.0))
            .px(px(13.0))
            .rounded_full()
            .bg(with_alpha(theme.surface_elevated, 0.96))
            .shadow_md()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .cursor_pointer()
            .transition_colors()
            .duration(120.0)
            .hover(move |s| s.bg(theme.surface_hover))
            .child(
                text(room.title.clone())
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg)
                    .truncate(),
            )
            .child(when(
                move || title_hovered.get(),
                move || {
                    svg(icons::edit_pencil())
                        .size(px(10.5))
                        .flex_shrink_0()
                        .text_color(theme.fg_muted)
                },
            ))
            .child(hero_status_dot)
            .into_element()
    };

    let hero_hover_gaze = signal(Option::<GazeTarget>::None);
    let troupe_height = if sig.is_narrow() { 60.0 } else { 68.0 };
    let troupe_states = hero_troupe_states;

    let mut hero = view()
        .w_full()
        .relative()
        .px(px(16.0))
        .pt(px(16.0))
        .pb(px(12.0))
        .items_center()
        .gap(px(8.0))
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
                .gap(px(2.0))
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
                ))
                .child(icon_btn(
                    icons::settings(),
                    26.0,
                    13.5,
                    theme.fg_muted,
                    theme.surface_hover,
                    None,
                    move || {
                        sig.room_member_dropdown_open.set(false);
                        sig.room_name_editing.set(false);
                        sig.room_settings_open.set(true);
                    },
                )),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .items_center()
                .child(
                    button()
                        .on_press(move || {
                            avatar_clock.trigger_happy();
                            sig.room_member_dropdown_open.set(!dropdown_open);
                        })
                        .on_mouse_move(move |ev: &MouseEvent| {
                            let gx = ((ev.position.x.0 - 76.0) / 76.0).clamp(-0.72, 0.72);
                            let gy = ((ev.position.y.0 - 34.0) / 46.0).clamp(-0.42, 0.56);
                            hero_hover_gaze.set(Some(GazeTarget { x: gx, y: gy }));
                        })
                        .on_mouse_leave(move |_ev: &MouseEvent| {
                            hero_hover_gaze.set(None);
                        })
                        .px(px(6.0))
                        .pt(px(2.0))
                        .rounded(px(14.0))
                        .cursor_pointer()
                        .transition_all()
                        .duration(140.0)
                        .ease_out()
                        .hover(|s| s.scale(1.03))
                        .active(|s| s.scale(0.97))
                        .child(bot_group_troupe_live_passive_reactive(
                            &format!("inspector:{}", room.id),
                            &hero_troupe_members,
                            move || GroupTroupeBehavior {
                                member_states: troupe_states.clone(),
                                shared_gaze: hero_hover_gaze.get(),
                            },
                            troupe_height,
                            theme.dark,
                            avatar_clock,
                        )),
                )
                .child(title_pill)
                .child(
                    button()
                        .on_press(move || {
                            sig.room_member_dropdown_open.set(!dropdown_open);
                        })
                        .mt(px(5.0))
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded_full()
                        .bg(if dropdown_open {
                            theme.surface_active
                        } else {
                            Hsla::transparent_black()
                        })
                        .hover(move |s| s.bg(theme.surface_hover))
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(4.0))
                        .cursor_pointer()
                        .child(
                            text(status_line_text)
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(status_line_color)
                                .truncate(),
                        )
                        .child(
                            svg(if dropdown_open {
                                icons::chevron_up()
                            } else {
                                icons::chevron_down()
                            })
                            .size(px(10.0))
                            .flex_shrink_0()
                            .text_color(theme.fg_muted),
                        ),
                ),
        );

    if dropdown_open {
        hero = hero.child(render_member_status_dropdown(
            snap,
            room,
            &status_by_id,
            locale,
            theme,
            bridge.clone(),
            sig,
        ));
    }

    if has_shared_checklist_tab {
        hero = hero.child(segmented_tabs(
            &[
                (locale.tr("Activity", "协作动态", "協作動態"), 0),
                (locale.tr("Shared Checklist", "协作清单", "協作清單"), 1),
                (locale.tr("Library", "成员知识库", "成員知識庫"), 2),
            ],
            active_tab,
            theme,
            move |idx| sig.tab.set(idx),
        ));
    } else {
        hero = hero.child(segmented_tabs(
            &[
                (locale.tr("Activity", "协作动态", "協作動態"), 0),
                (locale.tr("Library", "成员知识库", "成員知識庫"), 1),
            ],
            active_tab,
            theme,
            move |idx| sig.tab.set(idx),
        ));
    }

    let body = match (has_shared_checklist_tab, active_tab) {
        (_, 0) => render_room_activity_tab(
            room,
            &status_by_id,
            &activity,
            filter_member.as_ref(),
            needs_you_only,
            now_ms,
            &code_family,
            locale,
            theme,
            bridge,
            sig,
        )
        .into_element(),
        (true, 1) => {
            render_room_shared_checklist_tab(snap, room, &status_by_id, locale, theme, bridge, sig)
                .into_element()
        }
        _ => render_room_library_tab(room, &status_by_id, locale, theme, bridge).into_element(),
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
        .into_element()
}

fn render_room_shared_checklist_tab(
    snap: &BotSpaceSnapshot,
    room: &BotRoomRecord,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let mut col = view().w_full().p(px(14.0)).gap(px(10.0));

    // Quick-add input row for Host-anchored shared checklist items
    let rid_submit = room.id.clone();
    let rid_btn = room.id.clone();
    let lead_bot_submit = room.lead_bot_id.clone();
    let lead_bot_btn = room.lead_bot_id.clone();
    let b_submit = bridge.clone();
    let b_btn = bridge.clone();

    col = col.child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(30.0))
                    .px(px(9.0))
                    .rounded(px(8.0))
                    .bg(theme.surface_subtle)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .justify_center()
                    .child(
                        input()
                            .w_full()
                            .min_w(px(0.0))
                            .value(move || sig.room_checklist_title.get())
                            .placeholder(locale.tr(
                                "Add shared checklist item",
                                "添加协作清单任务",
                                "新增協作清單任務",
                            ))
                            .placeholder_color(theme.fg_muted)
                            .caret_color(theme.primary)
                            .text_size(px(11.5))
                            .text_color(theme.fg)
                            .on_change(move |v: &str| sig.room_checklist_title.set(v.to_string()))
                            .on_submit(move |v: &str| {
                                let title = v.trim().to_string();
                                if !title.is_empty() {
                                    sig.room_checklist_title.set(String::new());
                                    b_submit.send(BotSpaceCommand::UpsertBotRoomSharedItem {
                                        room_id: rid_submit.clone(),
                                        request: vibex_core::UpsertBotRoomSharedItemRequest {
                                            id: None,
                                            room_id: rid_submit.clone(),
                                            title,
                                            assignee_instance_id: None,
                                            assignee_bot_id: Some(lead_bot_submit.clone()),
                                            assignee_label: None,
                                            status: vibex_core::BotRoomSharedItemStatus::Open,
                                            linked_pr_url: None,
                                        },
                                    });
                                }
                            }),
                    ),
            )
            .child(pill_button(
                locale.tr("Add", "添加", "新增"),
                Some(icons::plus()),
                theme.surface_subtle,
                theme.surface_hover,
                theme.fg,
                None,
                move || {
                    let title = sig.room_checklist_title.get_untracked().trim().to_string();
                    if !title.is_empty() {
                        sig.room_checklist_title.set(String::new());
                        b_btn.send(BotSpaceCommand::UpsertBotRoomSharedItem {
                            room_id: rid_btn.clone(),
                            request: vibex_core::UpsertBotRoomSharedItemRequest {
                                id: None,
                                room_id: rid_btn.clone(),
                                title,
                                assignee_instance_id: None,
                                assignee_bot_id: Some(lead_bot_btn.clone()),
                                assignee_label: None,
                                status: vibex_core::BotRoomSharedItemStatus::Open,
                                linked_pr_url: None,
                            },
                        });
                    }
                },
            )),
    );

    if snap.room_shared_items.is_empty() {
        return col.child(
            card_box(theme).gap(px(4.0)).child(
                text(locale.tr(
                    "No shared checklist items yet. Items converged from Bot Link collaboration or added above will sync here.",
                    "暂无协作清单任务。Bot 互联达成共识的行动项或手动添加的任务都会同步显示在这里。",
                    "暫無協作清單任務。Bot 互聯達成共識的行動項或手動新增的任務都會同步顯示在這裡。",
                ))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
            ),
        );
    }

    for item in &snap.room_shared_items {
        let (status_lbl, badge_bg, badge_fg) = match item.status {
            vibex_core::BotRoomSharedItemStatus::Open => (
                locale.tr("Unclaimed", "待认领", "待認領"),
                theme.surface_subtle,
                theme.fg_secondary,
            ),
            vibex_core::BotRoomSharedItemStatus::Claimed => (
                locale.tr("Working", "进行中", "進行中"),
                with_alpha(theme.primary, 0.13),
                theme.primary,
            ),
            vibex_core::BotRoomSharedItemStatus::AwaitingOwner => (
                locale.tr("Needs owner", "待本人确认", "待本人確認"),
                with_alpha(theme.warning, 0.15),
                theme.warning,
            ),
            vibex_core::BotRoomSharedItemStatus::Done => (
                locale.tr("Done", "已完成", "已完成"),
                with_alpha(theme.success, 0.14),
                theme.success,
            ),
            vibex_core::BotRoomSharedItemStatus::Declined => (
                locale.tr("Declined", "已婉拒", "已婉拒"),
                theme.surface_subtle,
                theme.fg_muted,
            ),
        };
        let assignee_bot_name = item
            .assignee_label
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                item.assignee_bot_id.as_ref().and_then(|bid| {
                    status_by_id
                        .get(bid)
                        .map(|s| s.bot.name.clone())
                        .or_else(|| {
                            item.assignee_instance_id.as_deref().and_then(|iid| {
                                snap.remote_peer_bots
                                    .get(iid)
                                    .and_then(|bots| bots.iter().find(|b| &b.bot_id == bid))
                                    .map(|b| b.name.clone())
                            })
                        })
                })
            })
            .or_else(|| {
                item.assignee_bot_id
                    .as_ref()
                    .map(|b| b.as_str().to_string())
            })
            .unwrap_or_else(|| locale.tr("Unassigned", "未指派", "未指派").to_string());
        let assignee_label = match item.assignee_instance_id.as_deref() {
            Some(iid) => {
                let peer_name = snap
                    .peer_instances
                    .iter()
                    .find(|p| p.instance_id == iid)
                    .map(|p| p.display_name.as_str())
                    .unwrap_or(iid);
                format!("{peer_name} · {assignee_bot_name}")
            }
            None => assignee_bot_name,
        };

        let next_status = match item.status {
            vibex_core::BotRoomSharedItemStatus::Open => Some((
                vibex_core::BotRoomSharedItemStatus::Claimed,
                locale.tr("Claim", "认领", "認領"),
            )),
            vibex_core::BotRoomSharedItemStatus::Claimed
            | vibex_core::BotRoomSharedItemStatus::AwaitingOwner => Some((
                vibex_core::BotRoomSharedItemStatus::Done,
                locale.tr("Mark done", "标记完成", "標記完成"),
            )),
            _ => None,
        };

        let mut card = card_box(theme).gap(px(6.0)).child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    text(item.title.clone())
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(badge_pill(status_lbl, badge_bg, badge_fg)),
        );

        card = card.child(
            text(assignee_label)
                .text_size(px(11.0))
                .text_color(theme.fg_muted)
                .truncate(),
        );

        let mut actions = view().flex_row().flex_wrap().items_center().gap(px(5.0));
        if let Some(pr_url) = item
            .linked_pr_url
            .as_deref()
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        {
            let b_url = bridge.clone();
            let u_owned = pr_url.to_string();
            actions = actions.child(pill_button(
                locale.tr("Open PR", "查看 PR", "檢視 PR"),
                Some(icons::external_link()),
                with_alpha(theme.primary, 0.12),
                with_alpha(theme.primary, 0.22),
                theme.primary,
                None,
                move || b_url.send(BotSpaceCommand::OpenExternalUrl(u_owned.clone())),
            ));
        }
        if let Some((target_status, btn_label)) = next_status {
            let b_upd = bridge.clone();
            let req = vibex_core::UpsertBotRoomSharedItemRequest {
                id: Some(item.id.clone()),
                room_id: room.id.clone(),
                title: item.title.clone(),
                assignee_instance_id: item.assignee_instance_id.clone(),
                assignee_bot_id: item.assignee_bot_id.clone(),
                assignee_label: item.assignee_label.clone(),
                status: target_status,
                linked_pr_url: item.linked_pr_url.clone(),
            };
            let rid = room.id.clone();
            actions = actions.child(pill_button(
                btn_label,
                Some(icons::check()),
                theme.surface_subtle,
                theme.surface_hover,
                theme.fg,
                None,
                move || {
                    b_upd.send(BotSpaceCommand::UpsertBotRoomSharedItem {
                        room_id: rid.clone(),
                        request: req.clone(),
                    });
                },
            ));
        }
        {
            let b_del = bridge.clone();
            let rid = room.id.clone();
            let iid = item.id.clone();
            actions = actions.child(pill_button(
                locale.tr("Remove", "移除", "移除"),
                None,
                theme.surface_subtle,
                theme.surface_hover,
                theme.fg_muted,
                None,
                move || {
                    b_del.send(BotSpaceCommand::DeleteBotRoomSharedItem {
                        room_id: rid.clone(),
                        item_id: iid.clone(),
                    });
                },
            ));
        }

        card = card.child(actions);
        col = col.child(card);
    }

    col
}

fn render_member_status_dropdown(
    snap: &BotSpaceSnapshot,
    room: &BotRoomRecord,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let effective_refs = room.effective_member_refs();
    let peer_online_by_id: HashMap<&str, bool> = snap
        .peer_instances
        .iter()
        .map(|p| (p.instance_id.as_str(), p.online))
        .collect();

    let mut panel = view()
        .w_full()
        .p(px(6.0))
        .rounded(px(10.0))
        .bg(theme.surface_subtle)
        .border_1()
        .border_color(theme.border_subtle)
        .gap(px(2.0));

    for member_ref in &effective_refs {
        if member_ref.is_local() {
            let Some(st) = status_by_id.get(&member_ref.bot_id) else {
                continue;
            };
            let is_lead = room.lead_bot_id == member_ref.bot_id;
            let is_working = matches!(st.expression, BotExpressionState::Working)
                || !st.active_workers.is_empty()
                || st.managed_sessions.iter().any(is_active_managed_session);
            let pal = bot_palette(st.bot.avatar.tile_color, theme.dark);
            let (state_label, state_color) = if st.bot.paused {
                (locale.tr("Paused", "已暂停", "已暫停"), theme.fg_muted)
            } else if !st.needs_you.is_empty() {
                (locale.tr("Needs you", "待确认", "待確認"), theme.warning)
            } else if is_working {
                (locale.tr("Running", "运行中", "執行中"), pal.accent)
            } else {
                (locale.tr("Ready", "就绪", "就緒"), theme.fg_muted)
            };

            let b_dm = bridge.clone();
            let bid_dm = st.bot.id.clone();
            let mut row = button()
                .on_press(move || {
                    sig.room_member_dropdown_open.set(false);
                    b_dm.send(BotSpaceCommand::SelectBot(bid_dm.clone()));
                })
                .w_full()
                .h(px(30.0))
                .px(px(6.0))
                .rounded(px(7.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(theme.surface_hover));

            let mut left = view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(bot_avatar_circle(
                    &st.bot.avatar,
                    st.expression,
                    20.0,
                    theme.dark,
                    false,
                ))
                .child(
                    text(st.bot.name.clone())
                        .flex_shrink(1.0)
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                );
            if is_lead {
                left = left.child(badge_pill(
                    locale.tr("Lead", "主责", "主責"),
                    with_alpha(theme.primary, 0.14),
                    theme.primary,
                ));
            }

            row = row.child(left).child(
                text(state_label)
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(state_color),
            );
            panel = panel.child(row);
        } else if let Some(inst) = member_ref.instance_id.as_deref() {
            let display_name = member_ref
                .cached_name
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| member_ref.bot_id.as_str())
                .to_string();
            let peer_online = peer_online_by_id.get(inst).copied().unwrap_or(false);
            let remote_avatar = resolve_room_sender_avatar(
                snap,
                Some(&member_ref.bot_id),
                Some(inst),
                &display_name,
            );
            let remote_expr = if peer_online {
                BotExpressionState::Idle
            } else {
                BotExpressionState::Paused
            };
            panel = panel.child(
                view()
                    .w_full()
                    .h(px(30.0))
                    .px(px(6.0))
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
                            .child(bot_avatar_circle(
                                &remote_avatar,
                                remote_expr,
                                20.0,
                                theme.dark,
                                false,
                            ))
                            .child(
                                text(display_name)
                                    .flex_shrink(1.0)
                                    .min_w(px(0.0))
                                    .text_size(px(12.0))
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(badge_pill(
                                &format!("@{inst}"),
                                theme.surface_card,
                                theme.fg_muted,
                            )),
                    )
                    .child(
                        text(if peer_online {
                            locale.tr("Online", "在线", "在線")
                        } else {
                            locale.tr("Offline", "离线", "離線")
                        })
                        .flex_shrink_0()
                        .text_size(px(10.5))
                        .text_color(if peer_online {
                            theme.success
                        } else {
                            theme.fg_muted
                        }),
                    ),
            );
        }
    }

    panel = panel.child(
        view()
            .w_full()
            .pt(px(3.0))
            .border_t_1()
            .border_color(theme.border_subtle)
            .child(
                button()
                    .on_press(move || {
                        sig.room_member_dropdown_open.set(false);
                        sig.room_settings_open.set(true);
                    })
                    .w_full()
                    .h(px(26.0))
                    .px(px(6.0))
                    .rounded(px(6.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        text(locale.tr(
                            "Manage members & routing",
                            "管理成员与路由",
                            "管理成員與路由",
                        ))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                    )
                    .child(
                        svg(icons::chevron_right())
                            .size(px(11.5))
                            .text_color(theme.fg_muted),
                    ),
            ),
    );

    panel
}

#[allow(clippy::too_many_arguments)]
fn render_room_activity_tab(
    room: &BotRoomRecord,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    activity: &RoomActivitySummary<'_>,
    filter_member: Option<&BotId>,
    needs_you_only: bool,
    now_ms: i64,
    code_family: &SharedString,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let mut container = view().w_full().px(px(14.0)).py(px(12.0)).gap(px(12.0));

    // Member micro-avatar filter bar + Needs-you quick pill
    let mut filter_bar = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(4.5));

    let all_active = filter_member.is_none();
    filter_bar = filter_bar.child(
        button()
            .on_press(move || sig.room_filter_member.set(None))
            .h(px(24.0))
            .px(px(8.0))
            .rounded_full()
            .bg(if all_active {
                theme.surface_active
            } else {
                theme.surface_subtle
            })
            .border_1()
            .border_color(if all_active {
                with_alpha(theme.primary, 0.35)
            } else {
                Hsla::transparent_black()
            })
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(theme.surface_hover))
            .child(
                text(locale.tr("All", "全部", "全部"))
                    .text_size(px(11.0))
                    .font_weight(if all_active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if all_active {
                        theme.fg
                    } else {
                        theme.fg_secondary
                    }),
            ),
    );

    for member_id in &room.member_bot_ids {
        let Some(st) = status_by_id.get(member_id) else {
            continue;
        };
        let is_active = filter_member == Some(&st.bot.id);
        let bid_pick = st.bot.id.clone();
        filter_bar = filter_bar.child(
            button()
                .on_press(move || {
                    if is_active {
                        sig.room_filter_member.set(None);
                    } else {
                        sig.room_filter_member.set(Some(bid_pick.clone()));
                    }
                })
                .h(px(24.0))
                .pl(px(4.0))
                .pr(px(8.0))
                .rounded_full()
                .bg(if is_active {
                    theme.surface_active
                } else {
                    theme.surface_subtle
                })
                .border_1()
                .border_color(if is_active {
                    with_alpha(theme.primary, 0.35)
                } else {
                    Hsla::transparent_black()
                })
                .flex_row()
                .items_center()
                .gap(px(4.5))
                .cursor_pointer()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(bot_avatar_circle(
                    &st.bot.avatar,
                    st.expression,
                    16.0,
                    theme.dark,
                    false,
                ))
                .child(
                    text(st.bot.name.clone())
                        .max_w(px(72.0))
                        .text_size(px(11.0))
                        .font_weight(if is_active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if is_active {
                            theme.fg
                        } else {
                            theme.fg_secondary
                        })
                        .truncate(),
                ),
        );
    }

    let ny_label = if activity.total_needs_you > 0 {
        format!(
            "{} · {}",
            locale.tr("Needs you", "待办", "待辦"),
            activity.total_needs_you
        )
    } else {
        locale.tr("Needs you", "待办", "待辦").to_string()
    };
    filter_bar = filter_bar.child(
        button()
            .on_press(move || sig.room_needs_you_only.set(!needs_you_only))
            .h(px(24.0))
            .px(px(8.0))
            .rounded_full()
            .bg(if needs_you_only {
                with_alpha(theme.warning, if theme.dark { 0.22 } else { 0.16 })
            } else {
                theme.surface_subtle
            })
            .border_1()
            .border_color(if needs_you_only {
                with_alpha(theme.warning, 0.45)
            } else {
                Hsla::transparent_black()
            })
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .cursor_pointer()
            .hover(move |s| s.bg(theme.surface_hover))
            .child(view().size(px(5.5)).rounded_full().bg(
                if activity.total_needs_you > 0 || needs_you_only {
                    theme.warning
                } else {
                    theme.fg_muted
                },
            ))
            .child(
                text(ny_label)
                    .text_size(px(11.0))
                    .font_weight(if needs_you_only {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if needs_you_only || activity.total_needs_you > 0 {
                        theme.warning
                    } else {
                        theme.fg_secondary
                    }),
            ),
    );

    container = container.child(filter_bar);

    let mut rendered_sections = 0usize;

    // 1. Needs you
    if !activity.needs_you.is_empty() {
        rendered_sections += 1;
        let mut sec = card_box(theme).child(card_section_static_header(
            locale.tr("Needs you", "待确认", "待確認"),
            Some(activity.needs_you.len().to_string()),
            None,
            theme,
        ));

        for row in &activity.needs_you {
            let member = row.member();
            let b_click = bridge.clone();
            let bid_click = member.bot.id.clone();
            let reveal_target = row
                .item_id()
                .map(RevealInspectorTarget::Item)
                .unwrap_or(RevealInspectorTarget::Activity);
            let num_badge = row.item_number().and_then(format_item_number_badge);

            let mut item_btn = button()
                .on_press(move || {
                    b_click.send(BotSpaceCommand::SelectBot(bid_click.clone()));
                    b_click.reveal_inspector(RevealInspectorRequest {
                        bot_id: bid_click.clone(),
                        target: reveal_target.clone(),
                    });
                })
                .w_full()
                .min_h(px(32.0))
                .px(px(7.0))
                .py(px(5.0))
                .rounded(px(8.0))
                .bg(with_alpha(
                    theme.warning,
                    if theme.dark { 0.11 } else { 0.08 },
                ))
                .hover(move |s| {
                    s.bg(with_alpha(
                        theme.warning,
                        if theme.dark { 0.18 } else { 0.13 },
                    ))
                })
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .child(bot_avatar_circle(
                    &member.bot.avatar,
                    member.expression,
                    16.0,
                    theme.dark,
                    false,
                ));

            if let Some(badge) = num_badge {
                item_btn = item_btn.child(
                    text(badge)
                        .font_family(code_family.clone())
                        .flex_shrink_0()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.warning),
                );
            }

            item_btn = item_btn
                .child(
                    text(row.title().to_string())
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(
                    svg(icons::chevron_right())
                        .size(px(12.0))
                        .flex_shrink_0()
                        .text_color(theme.warning),
                );

            sec = sec.child(item_btn);
        }
        container = container.child(sec);
    }

    // 2. Active Work (workers + active managed project sessions)
    if !needs_you_only
        && (!activity.active_workers.is_empty() || !activity.active_managed.is_empty())
    {
        rendered_sections += 1;
        let active_count = activity.active_workers.len() + activity.active_managed.len();
        let mut sec = card_box(theme).child(card_section_static_header(
            locale.tr("Active Work", "进行中任务", "進行中任務"),
            Some(active_count.to_string()),
            None,
            theme,
        ));

        for (member, worker) in &activity.active_workers {
            let pal = bot_palette(member.bot.avatar.tile_color, theme.dark);
            let title = if worker.title.trim().is_empty() {
                locale
                    .tr("Background worker", "后台任务", "背景任務")
                    .to_string()
            } else {
                worker.title.clone()
            };
            let ts = format_short_relative_time(worker.updated_at_ms, now_ms, locale);
            let b_open = bridge.clone();
            let child_sid = worker.child_session_id.clone();
            let bid_fb = member.bot.id.clone();
            let icon_color = if worker.needs_attention {
                theme.warning
            } else {
                pal.accent
            };

            let mut w_btn = button()
                .on_press(move || {
                    if let Some(sid) = &child_sid {
                        b_open.send(BotSpaceCommand::OpenWorkerSession(sid.clone()));
                    } else {
                        b_open.send(BotSpaceCommand::SelectBot(bid_fb.clone()));
                        b_open.reveal_inspector(RevealInspectorRequest {
                            bot_id: bid_fb.clone(),
                            target: RevealInspectorTarget::Activity,
                        });
                    }
                })
                .w_full()
                .min_h(px(30.0))
                .px(px(6.0))
                .py(px(4.0))
                .rounded(px(7.0))
                .hover(move |s| s.bg(theme.surface_hover))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .child(bot_avatar_circle(
                    &member.bot.avatar,
                    member.expression,
                    16.0,
                    theme.dark,
                    false,
                ))
                .child(
                    svg(icons::cpu())
                        .size(px(11.5))
                        .flex_shrink_0()
                        .text_color(icon_color)
                        .animate_pulse(),
                )
                .child(
                    text(title)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .text_color(theme.fg)
                        .truncate(),
                );
            if !sig.is_narrow() && !ts.is_empty() {
                w_btn = w_btn.child(
                    text(ts)
                        .flex_shrink_0()
                        .text_size(px(10.5))
                        .text_color(theme.fg_muted),
                );
            }
            sec = sec.child(w_btn);
        }

        for (member, ms) in &activity.active_managed {
            let pal = bot_palette(member.bot.avatar.tile_color, theme.dark);
            let title = if ms.title.trim().is_empty() {
                ms.project_name.clone()
            } else {
                ms.title.clone()
            };
            let ts = format_short_relative_time(ms.updated_at_ms, now_ms, locale);
            let b_open = bridge.clone();
            let sid = ms.session_id.clone();
            let is_running = matches!(
                ms.session_state,
                AgentSessionState::Running | AgentSessionState::Initializing
            );
            let icon_color = if ms.needs_attention {
                theme.warning
            } else if is_running {
                pal.accent
            } else {
                theme.fg_muted
            };

            let mut m_btn = button()
                .on_press(move || b_open.send(BotSpaceCommand::OpenWorkerSession(sid.clone())))
                .w_full()
                .min_h(px(30.0))
                .px(px(6.0))
                .py(px(4.0))
                .rounded(px(7.0))
                .hover(move |s| s.bg(theme.surface_hover))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .child(bot_avatar_circle(
                    &member.bot.avatar,
                    member.expression,
                    16.0,
                    theme.dark,
                    false,
                ))
                .child(
                    svg(icons::terminal())
                        .size(px(11.5))
                        .flex_shrink_0()
                        .text_color(icon_color),
                )
                .child(
                    text(title)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .text_color(theme.fg)
                        .truncate(),
                );
            if !sig.is_narrow() && !ts.is_empty() {
                m_btn = m_btn.child(
                    text(ts)
                        .flex_shrink_0()
                        .text_size(px(10.5))
                        .text_color(theme.fg_muted),
                );
            }
            sec = sec.child(m_btn);
        }

        container = container.child(sec);
    }

    // 3. Open Follow-ups across members
    if !needs_you_only && !activity.open_followups.is_empty() {
        rendered_sections += 1;
        let mut sec = card_box(theme).child(card_section_static_header(
            locale.tr("Follow-ups", "成员待办", "成員待辦"),
            Some(activity.open_followups.len().to_string()),
            None,
            theme,
        ));

        for (member, item) in &activity.open_followups {
            let pal = bot_palette(member.bot.avatar.tile_color, theme.dark);
            let b_click = bridge.clone();
            let bid_click = member.bot.id.clone();
            let iid_click = item.id.clone();
            let num_badge = format_item_number_badge(item.number);
            let ts = format_short_relative_time(item.updated_at_ms, now_ms, locale);
            let dot_color = match item.status {
                BotItemStatus::Working => pal.accent,
                BotItemStatus::Waiting => theme.warning,
                _ => with_alpha(theme.fg_muted, 0.55),
            };

            let mut f_btn = button()
                .on_press(move || {
                    b_click.send(BotSpaceCommand::SelectBot(bid_click.clone()));
                    b_click.reveal_inspector(RevealInspectorRequest {
                        bot_id: bid_click.clone(),
                        target: RevealInspectorTarget::Item(iid_click.clone()),
                    });
                })
                .w_full()
                .min_h(px(30.0))
                .px(px(6.0))
                .py(px(4.0))
                .rounded(px(7.0))
                .hover(move |s| s.bg(theme.surface_hover))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .child(bot_avatar_circle(
                    &member.bot.avatar,
                    member.expression,
                    16.0,
                    theme.dark,
                    false,
                ))
                .child(
                    view()
                        .size(px(5.5))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(dot_color),
                );

            if let Some(badge) = num_badge {
                f_btn = f_btn.child(
                    text(badge)
                        .font_family(code_family.clone())
                        .flex_shrink_0()
                        .text_size(px(10.5))
                        .text_color(theme.fg_muted),
                );
            }

            f_btn = f_btn.child(
                text(item.title.clone())
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(12.0))
                    .text_color(theme.fg)
                    .truncate(),
            );
            if !sig.is_narrow() && !ts.is_empty() {
                f_btn = f_btn.child(
                    text(ts)
                        .flex_shrink_0()
                        .text_size(px(10.5))
                        .text_color(theme.fg_muted),
                );
            }
            sec = sec.child(f_btn);
        }

        container = container.child(sec);
    }

    // Quiet empty state
    if rendered_sections == 0 {
        let has_filters = filter_member.is_some() || needs_you_only;
        let mut empty = view()
            .w_full()
            .py(px(28.0))
            .px(px(12.0))
            .items_center()
            .gap(px(8.0))
            .child(
                text(if has_filters {
                    locale.tr(
                        "No matching activity",
                        "暂无符合筛选条件的动态",
                        "尚無符合篩選條件的動態",
                    )
                } else {
                    locale.tr(
                        "All quiet in this group",
                        "群内暂无进行中的协作动态",
                        "群內尚無進行中的協作動態",
                    )
                })
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            );
        if has_filters {
            empty = empty.child(pill_button(
                locale.tr("Reset filters", "重置筛选", "重設篩選"),
                None,
                theme.surface_subtle,
                theme.surface_hover,
                theme.primary,
                None,
                move || {
                    sig.room_filter_member.set(None);
                    sig.room_needs_you_only.set(false);
                },
            ));
        }
        container = container.child(empty);
    }

    container
}

fn render_room_library_tab(
    room: &BotRoomRecord,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    let mut sec = card_box(theme).child(card_section_static_header(
        locale.tr("Member Libraries", "成员知识库", "成員知識庫"),
        Some(room.member_bot_ids.len().to_string()),
        None,
        theme,
    ));

    for bid in &room.member_bot_ids {
        let Some(st) = status_by_id.get(bid) else {
            continue;
        };
        let b_mem = bridge.clone();
        let id_mem = bid.clone();
        let b_soul = bridge.clone();
        let id_soul = bid.clone();

        sec = sec.child(
            view()
                .w_full()
                .px(px(6.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .hover(move |s| s.bg(theme.surface_hover))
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
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg)
                                .truncate(),
                        ),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            button()
                                .on_press(move || {
                                    b_mem.send(BotSpaceCommand::OpenGlobalMemory(id_mem.clone()))
                                })
                                .h(px(22.0))
                                .px(px(7.0))
                                .rounded(px(6.0))
                                .bg(theme.surface_subtle)
                                .hover(move |s| s.bg(theme.surface_active))
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .child(
                                    text("MEMORY.md")
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg_secondary),
                                ),
                        )
                        .child(
                            button()
                                .on_press(move || {
                                    b_soul.send(BotSpaceCommand::OpenSoulDoc(id_soul.clone()))
                                })
                                .h(px(22.0))
                                .px(px(7.0))
                                .rounded(px(6.0))
                                .bg(theme.surface_subtle)
                                .hover(move |s| s.bg(theme.surface_active))
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .child(
                                    text("SOUL.md")
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg_secondary),
                                ),
                        ),
                ),
        );
    }

    view().w_full().px(px(14.0)).py(px(12.0)).child(sec)
}

/// Room Settings drill-down view preserving 100% of Vibex's Group Name,
/// Reply Routing, Lead Bot, Local + Remote `@instance` Membership, and Delete.
fn render_room_settings_view(
    snap: &BotSpaceSnapshot,
    room: &BotRoomRecord,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();
    let effective_refs = room.effective_member_refs();
    let total_members = effective_refs.len();
    let can_remove = total_members > 1;
    let peer_online_by_id: HashMap<&str, bool> = snap
        .peer_instances
        .iter()
        .map(|p| (p.instance_id.as_str(), p.online))
        .collect();

    let header = breadcrumb_bar(
        &room.title,
        locale.tr("Settings", "设置", "設定"),
        None,
        theme,
        move || sig.room_settings_open.set(false),
        move || sig.room_settings_open.set(false),
        || {},
    );

    // 1. Routing (plus compact inline Group Name row — no bulky separate Save Name card)
    let cur_title = sig.room_title.get();
    let title_dirty = !cur_title.trim().is_empty() && cur_title.trim() != room.title.trim();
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
            "未 @提及時全員收到訊息，無須發言的 Bot 會自動保持静默；支援 @成員 接力。",
        ),
        BotRoomReplyMode::MentionsOnly => locale.tr(
            "Only explicit @Bot or @everyone mentions wake members; unaddressed messages stay quiet.",
            "仅显式 @Bot 或 @所有人 时唤醒对应成员，未 @提及的消息保持静默。",
            "僅顯式 @Bot 或 @所有人 時喚醒對應成員，未 @提及的訊息保持静默。",
        ),
    };

    let mut name_row = view()
        .w_full()
        .p(px(12.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(view().flex_1().min_w(px(0.0)).child(styled_input(
            cur_title,
            locale.tr("Group name", "群聊名称", "群聊名稱"),
            theme.primary,
            theme,
            false,
            move |v| sig.room_title.set(v),
        )));
    if title_dirty {
        name_row = name_row.child(icon_btn(
            icons::check(),
            26.0,
            13.0,
            theme.primary,
            theme.surface_hover,
            None,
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
        ));
    }

    let routing_group = inset_group(
        Some(locale.tr("Routing", "消息路由", "訊息路由")),
        Some(mode_hint),
        view()
            .child(name_row)
            .child(inset_divider(false, theme))
            .child(
                view()
                    .w_full()
                    .p(px(12.0))
                    .gap(px(6.0))
                    .child(
                        text(locale.tr("Reply Mode", "回复策略", "回覆策略"))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                    )
                    .child(mode_row),
            )
            .child(inset_divider(false, theme))
            .child(view().w_full().px(px(12.0)).py(px(9.0)).child(info_row(
                locale.tr("Lead Bot", "主责 Bot", "主責 Bot"),
                lead_name,
                theme,
            )))
            .child(inset_divider(false, theme))
            .child(view().w_full().px(px(12.0)).py(px(9.0)).child(info_row(
                locale.tr("Last Spoke", "最近发言", "最近發言"),
                last_spoke_name,
                theme,
            ))),
        theme,
    );

    // 3. Group Members (local + remote federated)
    let mut members_rows = view().w_full();
    let mut rendered_member_rows = 0usize;
    for member_ref in &effective_refs {
        if member_ref.is_local() {
            let bid = &member_ref.bot_id;
            let Some(st) = status_by_id.get(bid) else {
                continue;
            };
            if rendered_member_rows > 0 {
                members_rows = members_rows.child(inset_divider(false, theme));
            }
            rendered_member_rows += 1;

            let is_lead = &room.lead_bot_id == bid;
            let is_cloud_member = st.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant;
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

            members_rows = members_rows.child(
                view()
                    .w_full()
                    .px(px(10.0))
                    .py(px(6.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        button()
                            .on_press(move || {
                                sig.room_settings_open.set(false);
                                b_dm.send(BotSpaceCommand::SelectBot(bid_dm.clone()));
                            })
                            .flex_1()
                            .min_w(px(0.0))
                            .px(px(4.0))
                            .py(px(3.0))
                            .rounded(px(7.0))
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.surface_hover))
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
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg)
                                    .truncate(),
                            ),
                    )
                    .child(
                        view()
                            .flex_shrink_0()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .child(if is_lead {
                                view().child(badge_pill(
                                    locale.tr("Lead", "主责", "主責"),
                                    with_alpha(theme.primary, 0.14),
                                    theme.primary,
                                ))
                            } else if is_cloud_member {
                                view().child(badge_pill(
                                    locale.tr("@mention only", "仅 @ 响应", "僅 @ 回應"),
                                    with_alpha(theme.primary, 0.10),
                                    theme.fg_muted,
                                ))
                            } else {
                                view().child(pill_button(
                                    locale.tr("Make Lead", "设为主责", "設為主責"),
                                    None,
                                    theme.surface_card,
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
        } else if let Some(inst) = member_ref.instance_id.as_deref() {
            if rendered_member_rows > 0 {
                members_rows = members_rows.child(inset_divider(false, theme));
            }
            rendered_member_rows += 1;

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

            members_rows = members_rows.child(
                view()
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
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
                                theme.surface_card,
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
    let members_group = inset_group(
        Some(locale.tr("Group Members", "群聊成员", "群聊成員")),
        None,
        members_rows,
        theme,
    );

    // 4. Add Bot (local + discoverable remote peer Bots)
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

    let mut add_rows = view().w_full();
    if non_members.is_empty() && remote_candidates.is_empty() {
        add_rows = add_rows.child(
            view().w_full().px(px(12.0)).py(px(10.0)).child(
                text(locale.tr(
                    "All Bots are already in this group.",
                    "所有 Bot 都已加入该群聊。",
                    "所有 Bot 都已加入該群聊。",
                ))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
            ),
        );
    } else {
        let mut add_idx = 0usize;
        for st in non_members {
            if add_idx > 0 {
                add_rows = add_rows.child(inset_divider(false, theme));
            }
            add_idx += 1;
            let b_add = bridge.clone();
            let rid_add = room.id.clone();
            let mut next_refs = effective_refs.clone();
            next_refs.push(QualifiedBotRef {
                instance_id: None,
                bot_id: st.bot.id.clone(),
                cached_name: Some(st.bot.name.clone()),
            });
            let is_cloud_candidate =
                st.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant;
            add_rows = add_rows.child(
                view()
                    .w_full()
                    .px(px(12.0))
                    .py(px(7.0))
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
                            .gap(px(8.0))
                            .child(bot_avatar_circle(
                                &st.bot.avatar,
                                st.expression,
                                24.0,
                                theme.dark,
                                false,
                            ))
                            .child(
                                text(st.bot.name.clone())
                                    .text_size(px(12.5))
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(when(
                                move || is_cloud_candidate,
                                move || {
                                    badge_pill(
                                        locale.tr("Cloud · @mention", "云端 · 仅 @", "雲端 · 僅 @"),
                                        with_alpha(theme.primary, 0.12),
                                        theme.primary,
                                    )
                                },
                            )),
                    )
                    .child(pill_button(
                        locale.tr("Add", "添加", "新增"),
                        Some(icons::plus()),
                        theme.surface_card,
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
            if add_idx > 0 {
                add_rows = add_rows.child(inset_divider(false, theme));
            }
            add_idx += 1;
            let b_add = bridge.clone();
            let rid_add = room.id.clone();
            let mut next_refs = effective_refs.clone();
            next_refs.push(QualifiedBotRef::remote(
                inst_id.to_string(),
                pb.bot_id.clone(),
                Some(pb.name.clone()),
            ));
            add_rows = add_rows.child(
                view()
                    .w_full()
                    .px(px(12.0))
                    .py(px(7.0))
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
                            .child(
                                text(pb.name.clone())
                                    .text_size(px(12.5))
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(badge_pill(
                                &format!("@{inst_id}"),
                                theme.surface_card,
                                theme.fg_muted,
                            )),
                    )
                    .child(pill_button(
                        locale.tr("Add", "添加", "新增"),
                        Some(icons::plus()),
                        theme.surface_card,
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
    let add_group = inset_group(
        Some(locale.tr("Add Bot", "添加成员", "新增成員")),
        None,
        add_rows,
        theme,
    );

    // 5. Quiet 2-step Delete Group
    let confirming = sig.confirm_delete_room.get().as_deref() == Some(room.id.as_str());
    let b_del = bridge;
    let rid_del = room.id.clone();
    let rid_arm = room.id.clone();
    let delete_block = if confirming {
        inset_group(
            None,
            None,
            view()
                .w_full()
                .p(px(12.0))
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
                                sig.room_settings_open.set(false);
                                b_del.send(BotSpaceCommand::DeleteRoom(rid_del.clone()));
                            },
                        ))
                        .child(pill_button(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            theme.surface_card,
                            theme.surface_hover,
                            theme.fg_secondary,
                            Some(theme.border),
                            move || sig.confirm_delete_room.set(None),
                        )),
                ),
            theme,
        )
    } else {
        inset_group(
            None,
            None,
            view().w_full().p(px(10.0)).child(pill_button(
                locale.tr("Delete Group", "删除群聊", "刪除群聊"),
                Some(icons::trash()),
                with_alpha(theme.danger, 0.08),
                with_alpha(theme.danger, 0.16),
                theme.danger,
                Some(with_alpha(theme.danger, 0.22)),
                move || sig.confirm_delete_room.set(Some(rid_arm.clone())),
            )),
            theme,
        )
    };

    let settings_body = view()
        .w_full()
        .p(px(14.0))
        .gap(px(14.0))
        .child(routing_group)
        .child(members_group)
        .child(add_group)
        .child(delete_block);

    view()
        .w_full()
        .min_w(px(0.0))
        .h_full()
        .bg(theme.inspector_bg)
        .border_l_1()
        .border_color(theme.border_subtle)
        .child(header)
        .child(scroll().flex_1().min_h(px(0.0)).child(settings_body))
}
