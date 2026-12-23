//! Cross-root zero-clip Sidebar Hover Summary Card:
//! - Published from `BotSidebarRoot` after a 350ms hover dwell (cancelled
//!   immediately on drag, click, scroll, context menu, or inline rename)
//! - Rendered inside `BotMainRoot` along the left edge (`left: 8px, z_index: 35`)
//!   with pointer keepalive so users can scan full Bot/Room details and click
//!   `View` on any `Needs you` item to jump straight to that Bot + Right Inspector.

use std::{collections::HashMap, sync::Arc, time::Duration};

use futures_util::StreamExt;
use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{BotAvatar, BotExpressionState, BotId, BotRoomRecord, BotStatusSnapshot};

use crate::{
    avatar::{bot_avatar_circle, bot_group_avatar},
    bridge::{
        BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot, RevealInspectorRequest,
        RevealInspectorTarget, SidebarHoverPreview, SidebarHoverTarget,
    },
    controls::{badge_pill, pill_button},
    icons,
    theme::{SpaceTheme, bot_palette, room_reply_mode_label, with_alpha},
};

use super::BotSidebarSignals;

const HOVER_DWELL_MS: u64 = 350;
const HOVER_LEAVE_GRACE_MS: u64 = 150;

/// Schedules a 350ms delayed hover preview publication from `BotSidebarRoot`.
pub(crate) fn schedule_hover_preview(
    signals: BotSidebarSignals,
    bridge: &Arc<BotSpaceBridge>,
    target: SidebarHoverTarget,
    anchor_y_px: f32,
) {
    if signals.drag_active.get_untracked()
        || signals.runtime_drag_active.get_untracked()
        || signals.context_menu.get_untracked().is_some()
        || signals.filter_menu_open.get_untracked()
        || signals.create_menu_open.get_untracked()
        || signals.has_active_rename()
    {
        return;
    }
    let next_seq = signals.hover_seq.get_untracked().wrapping_add(1);
    signals.hover_seq.set(next_seq);
    let b = bridge.clone();
    set_timeout(Duration::from_millis(HOVER_DWELL_MS), move || {
        if signals.hover_seq.get_untracked() != next_seq {
            return;
        }
        if signals.drag_active.get_untracked()
            || signals.runtime_drag_active.get_untracked()
            || signals.context_menu.get_untracked().is_some()
            || signals.filter_menu_open.get_untracked()
            || signals.create_menu_open.get_untracked()
            || signals.has_active_rename()
        {
            return;
        }
        b.set_sidebar_hover_preview(Some(SidebarHoverPreview {
            target: target.clone(),
            anchor_y_px,
        }));
    });
}

/// Schedules a 150ms grace hide when leaving a sidebar row (gives the user
/// time to glide into the summary card on the left edge of `BotMainRoot`).
pub(crate) fn schedule_hover_clear(signals: BotSidebarSignals, bridge: &Arc<BotSpaceBridge>) {
    let next_seq = signals.hover_seq.get_untracked().wrapping_add(1);
    signals.hover_seq.set(next_seq);
    let b = bridge.clone();
    set_timeout(Duration::from_millis(HOVER_LEAVE_GRACE_MS), move || {
        if signals.hover_seq.get_untracked() == next_seq {
            b.set_sidebar_hover_preview(None);
        }
    });
}

/// Immediately clears any pending or visible sidebar hover preview (on click,
/// drag activation, scroll, or menu open).
pub(crate) fn clear_hover_immediately(signals: BotSidebarSignals, bridge: &Arc<BotSpaceBridge>) {
    let next_seq = signals.hover_seq.get_untracked().wrapping_add(1);
    signals.hover_seq.set(next_seq);
    bridge.set_sidebar_hover_preview(None);
}

/// Centers the Hover Summary Card vertically around `anchor_y_px` (the hovered
/// sidebar row's vertical midpoint in `BotMainRoot` coordinates) and clamps it
/// cleanly inside `BotMainRoot`.
pub fn clamp_hover_card_top(anchor_y_px: f32, card_height_px: f32, stage_height_px: f32) -> f32 {
    let margin = 12.0_f32;
    let max_y = (stage_height_px - card_height_px - margin).max(margin);
    (anchor_y_px - card_height_px * 0.5).clamp(margin, max_y)
}

/// Mounted inside `BotMainRoot` (`lib.rs`) at `z_index: 35` so the Hover
/// Summary Card floats unclipped over the left edge of the main stage.
pub(crate) fn render_sidebar_hover_overlay(
    snapshot: Signal<BotSpaceSnapshot>,
    bridge: Arc<BotSpaceBridge>,
    main_stage_size: Signal<(f32, f32)>,
) -> impl IntoElement + use<> {
    let active_preview = signal(Option::<SidebarHoverPreview>::None);
    let card_hovered = signal(false);
    let card_leave_seq = signal(0u64);
    let measured_card_height = signal(Option::<(SidebarHoverTarget, f32)>::None);

    let mut rx = bridge.subscribe_sidebar_hover_preview();
    spawn(async move {
        while let Some(mut next) = rx.next().await {
            while let Ok(newer) = rx.try_recv() {
                next = newer;
            }
            match next {
                Some(preview) => {
                    let seq = card_leave_seq.get_untracked().wrapping_add(1);
                    card_leave_seq.set(seq);
                    active_preview.set(Some(preview));
                }
                None => {
                    // Keep the card alive if the pointer already entered it.
                    if !card_hovered.get_untracked() {
                        active_preview.set(None);
                    }
                }
            }
        }
    });

    when(
        move || active_preview.get().is_some(),
        move || {
            let b_card = bridge.clone();
            dynamic(move || {
                let Some(preview) = active_preview.get() else {
                    return view().into_element();
                };
                let snap = snapshot.get();
                let theme = SpaceTheme::from_snapshot(&snap);

                let est_height = match &preview.target {
                    SidebarHoverTarget::Bot(bot_id) => {
                        let ny_count = snap
                            .statuses
                            .iter()
                            .find(|s| &s.bot.id == bot_id)
                            .map(|s| s.needs_you.len().min(3))
                            .unwrap_or(0);
                        184.0 + (ny_count as f32) * 34.0
                    }
                    SidebarHoverTarget::Room(_) => 196.0,
                };
                let anchor_in_main_y = preview.anchor_y_px + b_card.sidebar_to_main_y_offset_px();
                let target_for_top = preview.target.clone();
                let target_for_layout = preview.target.clone();

                let content: Option<AnyElement> = match &preview.target {
                    SidebarHoverTarget::Bot(bot_id) => snap
                        .statuses
                        .iter()
                        .find(|s| &s.bot.id == bot_id)
                        .map(|status| {
                            render_bot_hover_card_body(
                                &snap,
                                status,
                                theme,
                                &b_card,
                                active_preview,
                                card_hovered,
                            )
                            .into_element()
                        }),
                    SidebarHoverTarget::Room(room_id) => {
                        snap.rooms.iter().find(|r| &r.id == room_id).map(|room| {
                            render_room_hover_card_body(
                                &snap,
                                room,
                                theme,
                                &b_card,
                                active_preview,
                                card_hovered,
                            )
                            .into_element()
                        })
                    }
                };

                let Some(body) = content else {
                    return view().into_element();
                };

                view()
                    .absolute()
                    .left(px(8.0))
                    .top(move || {
                        let stage_h = main_stage_size.get().1.max(320.0);
                        let card_h = measured_card_height
                            .get()
                            .and_then(|(t, h)| (t == target_for_top).then_some(h))
                            .unwrap_or(est_height);
                        px(clamp_hover_card_top(anchor_in_main_y, card_h, stage_h))
                    })
                    .on_layout(move |bounds: &Bounds<Points>| {
                        let h = bounds.size.height.0;
                        if h > 1.0 {
                            let changed =
                                measured_card_height
                                    .get_untracked()
                                    .is_none_or(|(t, prev)| {
                                        t != target_for_layout || (prev - h).abs() > 0.5
                                    });
                            if changed {
                                measured_card_height.set(Some((target_for_layout.clone(), h)));
                            }
                        }
                    })
                    .z_index(35)
                    .w(px(280.0))
                    .p(px(12.0))
                    .rounded(px(12.0))
                    .bg(theme.surface_elevated)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_xl()
                    .gap(px(8.0))
                    .on_mouse_enter(move |_ev: &MouseEvent| {
                        card_hovered.set(true);
                        let seq = card_leave_seq.get_untracked().wrapping_add(1);
                        card_leave_seq.set(seq);
                    })
                    .on_mouse_leave(move |_ev: &MouseEvent| {
                        card_hovered.set(false);
                        let seq = card_leave_seq.get_untracked().wrapping_add(1);
                        card_leave_seq.set(seq);
                        set_timeout(Duration::from_millis(HOVER_LEAVE_GRACE_MS), move || {
                            if card_leave_seq.get_untracked() == seq
                                && !card_hovered.get_untracked()
                            {
                                active_preview.set(None);
                            }
                        });
                    })
                    .child(body)
                    .into_element()
            })
        },
    )
}

fn render_bot_hover_card_body(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: &Arc<BotSpaceBridge>,
    active_preview: Signal<Option<SidebarHoverPreview>>,
    card_hovered: Signal<bool>,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let pal = bot_palette(bot.avatar.tile_color, theme.dark);
    let is_working = matches!(status.expression, BotExpressionState::Working)
        || !status.active_workers.is_empty();
    let needs_count = status.needs_you.len();

    let (status_label, status_bg, status_fg) = if bot.paused {
        (
            locale.tr("Paused", "已暂停", "已暫停"),
            theme.surface_subtle,
            theme.fg_muted,
        )
    } else if needs_count > 0 {
        (
            locale.tr("Needs you", "待确认", "待確認"),
            with_alpha(theme.warning, 0.16),
            theme.warning,
        )
    } else if is_working {
        (
            locale.tr("Running", "运行中", "執行中"),
            pal.soft_tint,
            pal.accent,
        )
    } else {
        (
            locale.tr("Ready", "就绪", "就緒"),
            theme.surface_subtle,
            theme.fg_secondary,
        )
    };

    let host_label = status.authority_host_label.trim();
    let mut name_col = view().flex_1().min_w(px(0.0)).gap(px(2.0)).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                text(bot.name.clone())
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg)
                    .truncate(),
            )
            .child(badge_pill(status_label, status_bg, status_fg)),
    );
    if !host_label.is_empty() {
        name_col = name_col.child(
            text(host_label.to_string())
                .text_size(px(10.5))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    let header = view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(9.0))
        .child(bot_avatar_circle(
            &bot.avatar,
            status.expression,
            34.0,
            theme.dark,
            false,
        ))
        .child(name_col);

    let full_preview = snap
        .bot_previews
        .get(&bot.id)
        .and_then(|p| vibex_core::sanitize_bot_preview_text(p))
        .or_else(|| {
            let trimmed = bot.description.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        })
        .unwrap_or_else(|| {
            locale
                .tr("Ready to chat", "随时可以对话", "隨時可以對話")
                .to_string()
        });
    let clamped_preview = if full_preview.chars().count() > 140 {
        format!("{}…", full_preview.chars().take(140).collect::<String>())
    } else {
        full_preview
    };

    let mut body = view().w_full().gap(px(8.0)).child(header).child(
        text(clamped_preview)
            .text_size(px(11.5))
            .text_color(theme.fg_secondary),
    );

    if !status.active_workers.is_empty() || !status.managed_sessions.is_empty() {
        let work_count = status.active_workers.len() + status.managed_sessions.len();
        body = body.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(
                    view()
                        .size(px(6.0))
                        .rounded_full()
                        .bg(pal.accent)
                        .animate_pulse(),
                )
                .child(
                    text(locale.tr_fmt(
                        "{count} active background tasks",
                        "{count} 个后台任务进行中",
                        "{count} 個背景任務進行中",
                        &[("count", work_count.to_string())],
                    ))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(pal.accent),
                ),
        );
    }

    if !status.needs_you.is_empty() {
        let mut ny_list = view()
            .w_full()
            .pt(px(6.0))
            .border_t_1()
            .border_color(theme.border_subtle)
            .gap(px(4.0));
        for entry in status.needs_you.iter().take(3) {
            let b_view = bridge.clone();
            let bid_view = bot.id.clone();
            let target = entry
                .item_id
                .clone()
                .map(RevealInspectorTarget::Item)
                .unwrap_or(RevealInspectorTarget::Activity);
            ny_list = ny_list.child(
                view()
                    .w_full()
                    .px(px(6.0))
                    .py(px(4.5))
                    .rounded(px(7.0))
                    .bg(with_alpha(
                        theme.warning,
                        if theme.dark { 0.12 } else { 0.08 },
                    ))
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
                                svg(icons::alert_triangle())
                                    .size(px(11.0))
                                    .flex_shrink_0()
                                    .text_color(theme.warning),
                            )
                            .child(
                                text(entry.title.clone())
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg)
                                    .truncate(),
                            ),
                    )
                    .child(
                        button()
                            .on_press(move || {
                                card_hovered.set(false);
                                active_preview.set(None);
                                b_view.send(BotSpaceCommand::SelectBot(bid_view.clone()));
                                b_view.reveal_inspector(RevealInspectorRequest {
                                    bot_id: bid_view.clone(),
                                    target: target.clone(),
                                });
                            })
                            .h(px(21.0))
                            .px(px(7.0))
                            .rounded(px(5.0))
                            .bg(theme.surface_card)
                            .flex_shrink_0()
                            .flex_row()
                            .items_center()
                            .gap(px(2.5))
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.surface_hover))
                            .child(
                                text(locale.tr("View", "查看", "檢視"))
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.warning),
                            )
                            .child(
                                svg(icons::chevron_right())
                                    .size(px(10.0))
                                    .text_color(theme.warning),
                            ),
                    ),
            );
        }
        body = body.child(ny_list);
    } else {
        let b_open = bridge.clone();
        let bid_open = bot.id.clone();
        body = body.child(view().w_full().flex_row().justify_end().child(pill_button(
            locale.tr("Open inspector", "打开详情栏", "開啟詳情欄"),
            Some(icons::panel_right()),
            theme.surface_subtle,
            theme.surface_hover,
            theme.fg_secondary,
            None,
            move || {
                card_hovered.set(false);
                active_preview.set(None);
                b_open.send(BotSpaceCommand::SelectBot(bid_open.clone()));
                b_open.reveal_inspector(RevealInspectorRequest {
                    bot_id: bid_open.clone(),
                    target: RevealInspectorTarget::Activity,
                });
            },
        )));
    }

    body
}

fn render_room_hover_card_body(
    snap: &BotSpaceSnapshot,
    room: &BotRoomRecord,
    theme: SpaceTheme,
    bridge: &Arc<BotSpaceBridge>,
    active_preview: Signal<Option<SidebarHoverPreview>>,
    card_hovered: Signal<bool>,
) -> impl IntoElement {
    let locale = snap.locale;
    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();
    let members: Vec<(BotAvatar, BotExpressionState)> = room
        .member_bot_ids
        .iter()
        .filter_map(|id| status_by_id.get(id))
        .take(3)
        .map(|s| (s.bot.avatar.clone(), s.expression))
        .collect();

    let header = view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(9.0))
        .child(bot_group_avatar(
            &members,
            34.0,
            theme.surface_elevated,
            theme.dark,
        ))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(2.0))
                .child(
                    text(room.title.clone())
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(
                    text(room_reply_mode_label(room.reply_mode, locale))
                        .text_size(px(10.5))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        );

    let mut members_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(4.0));
    for mref in room.effective_member_refs().iter().take(6) {
        if mref.is_local()
            && let Some(st) = status_by_id.get(&mref.bot_id)
        {
            members_row = members_row.child(
                view()
                    .px(px(6.0))
                    .py(px(2.5))
                    .rounded_full()
                    .bg(theme.surface_subtle)
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(bot_avatar_circle(
                        &st.bot.avatar,
                        st.expression,
                        16.0,
                        theme.dark,
                        false,
                    ))
                    .child(
                        text(st.bot.name.clone())
                            .text_size(px(10.5))
                            .text_color(theme.fg_secondary)
                            .truncate(),
                    ),
            );
        } else if let Some(name) = mref.cached_name.as_deref().filter(|s| !s.trim().is_empty()) {
            members_row =
                members_row.child(badge_pill(name, theme.surface_subtle, theme.fg_secondary));
        }
    }

    let preview = snap
        .room_previews
        .get(&room.id)
        .and_then(|p| vibex_core::sanitize_bot_preview_text(p))
        .unwrap_or_else(|| {
            locale.tr_fmt(
                "{count} bots in group",
                "{count} 个 Bot 群聊",
                "{count} 個 Bot 群聊",
                &[("count", room.effective_member_refs().len().to_string())],
            )
        });
    let clamped = if preview.chars().count() > 140 {
        format!("{}…", preview.chars().take(140).collect::<String>())
    } else {
        preview
    };

    let b_open = bridge.clone();
    let rid_open = room.id.clone();
    view()
        .w_full()
        .gap(px(8.0))
        .child(header)
        .child(members_row)
        .child(
            text(clamped)
                .text_size(px(11.5))
                .text_color(theme.fg_secondary),
        )
        .child(view().w_full().flex_row().justify_end().child(pill_button(
            locale.tr("Open group", "打开群聊", "開啟群聊"),
            Some(icons::message_circle()),
            theme.surface_subtle,
            theme.surface_hover,
            theme.fg_secondary,
            None,
            move || {
                card_hovered.set(false);
                active_preview.set(None);
                b_open.send(BotSpaceCommand::SelectRoom(rid_open.clone()));
            },
        )))
}
