//! Right Inspector for Multi-Bot Group Rooms (`Details` | `Library` | `Members`).
//! Preserved cleanly during Phase 1 module split; upgraded to a Group Activity
//! collaboration board in Phase 4.

use std::{collections::HashMap, sync::Arc};

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{
    BotAvatar, BotExpressionState, BotId, BotRoomRecord, BotRoomReplyMode, BotStatusSnapshot,
    QualifiedBotRef,
};

use crate::{
    avatar::{bot_avatar_circle, bot_group_avatar},
    bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot},
    controls::{
        badge_pill, choice_pill, gradient_button, icon_btn, pill_button, section_header,
        segmented_tabs,
    },
    icons,
    theme::{SpaceTheme, room_reply_mode_label, with_alpha},
};

use super::{
    BotInspectorSignals,
    primitives::{card_box, info_row, styled_input},
};

/// Renders the right Inspector for a Multi-Bot Group Room.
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
    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();

    let hero_members: Vec<(BotAvatar, BotExpressionState)> = room
        .member_bot_ids
        .iter()
        .filter_map(|id| status_by_id.get(id))
        .take(3)
        .map(|s| (s.bot.avatar.clone(), s.expression))
        .collect();

    let pin_key = format!("room:{}", room.id);
    let is_pinned = snap.pinned_keys.iter().any(|k| k == &pin_key);
    let b_pin = bridge.clone();

    let hero = view()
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
        .child(bot_group_avatar(
            &hero_members,
            66.0,
            theme.inspector_bg,
            theme.dark,
        ))
        .child(
            text(room.title.clone())
                .text_size(px(16.0))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.fg)
                .truncate(),
        )
        .child(segmented_tabs(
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
        0 => {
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

            view()
                .w_full()
                .p(px(14.0))
                .gap(px(12.0))
                .child(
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
                        .child(view().w_full().flex_row().justify_end().child(
                            gradient_button(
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
                            ),
                        )),
                )
                .child({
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
                        ))
                })
                .child(card_box(theme).child(if confirming {
                    view()
                        .w_full()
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
                                    theme.surface_subtle,
                                    theme.surface_hover,
                                    theme.fg_secondary,
                                    Some(theme.border),
                                    move || sig.confirm_delete_room.set(None),
                                )),
                        )
                } else {
                    view().child(pill_button(
                        locale.tr("Delete Group", "删除群聊", "刪除群聊"),
                        Some(icons::trash()),
                        with_alpha(theme.danger, 0.08),
                        with_alpha(theme.danger, 0.16),
                        theme.danger,
                        Some(with_alpha(theme.danger, 0.22)),
                        move || sig.confirm_delete_room.set(Some(rid_arm.clone())),
                    ))
                }))
        }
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
        _ => {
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
            let mut remote_candidates: Vec<(&str, &vibex_core::DiscoverablePeerBotSummary)> =
                Vec::new();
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
