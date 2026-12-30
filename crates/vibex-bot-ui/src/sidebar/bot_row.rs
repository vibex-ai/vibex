//! Compact Bot & Group Room rows for single-instance and multi-instance sidebars:
//! - 34px avatars & flat ~48px row height (no selection drop shadow)
//! - Short relative timestamps (`now` / `2m` / `3h` / `Yesterday` / `3d`)
//! - Strict status slot separation (avatar badge = abnormal/attention only;
//!   working = trailing pulsing dot; paused = muted row opacity + leading pause icon)
//! - 5-tier second-line priority summary (NeedsYou -> Active Work -> Pending Wait -> Preview -> Description)
//! - Hover-only trailing overlay (`+ New topic` + fold chevron) so rows stay full-width and uniform

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    AgentSessionState, BotAvatar, BotExecutionPolicy, BotExpressionState, BotHomeSessionSummary,
    BotId, BotManagedSessionState, BotRoomRecord, BotStatusSnapshot, BotWaitKind,
};

use crate::{
    avatar::{AvatarLiveClock, bot_avatar_live_passive, bot_group_avatar},
    bridge::{
        BotRuntimeSectionSnapshot, BotSpaceBridge, BotSpaceCommand, BotSpaceLocale,
        BotSpaceSnapshot, BotSpaceViewTarget, OverlayDismissScope, SidebarHoverTarget,
    },
    controls::{format_short_relative_time, icon_btn},
    icons,
    theme::{SpaceTheme, bot_palette, contrast_fg, with_alpha},
};

use super::{
    BotDragPayload, BotSidebarSignals, BotTopicSort, SidebarContextMenuState, SidebarContextTarget,
    SidebarDropTarget, SidebarHoveredRow, bot_activity_timestamp_ms,
    drag_payload_bot_ids_for_partition,
    hover_card::{clear_hover_immediately, schedule_hover_clear, schedule_hover_preview},
    is_bot_topics_expanded, is_flat_grouped_multi_instance, render_inline_tag_pill,
    resolve_bot_row_drop_target, section_bot_activity_timestamp_ms, select_bot_range,
    toggle_bot_selection,
    topics::{
        CollapsedSubtopicStatus, collapsed_subtopics_status, render_bot_topic_sublist,
        render_mirrored_topic_sublist,
    },
};

/// Semantic visual emphasis for a Bot row's second-line status summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotSecondLineTone {
    Warning,
    Accent,
    Muted,
}

/// Resolves the 5-tier prioritized second-line status summary for a Bot row:
/// 1. `Needs you · {title}` (warning)
/// 2. Running background workers or active managed project sessions (accent)
/// 3. Soonest pending watch (`Waiting · {label}`) (muted)
/// 4. Latest sanitized chat preview (muted)
/// 5. Bot description or fallback `"Ready to chat"` (muted)
pub fn resolve_bot_second_line_summary(
    status: &BotStatusSnapshot,
    preview: Option<&str>,
    locale: BotSpaceLocale,
) -> (String, BotSecondLineTone) {
    if let Some(n) = status.needs_you.first() {
        let label = locale.tr_fmt(
            "Needs you · {title}",
            "待确认 · {title}",
            "待確認 · {title}",
            &[("title", n.title.clone())],
        );
        return (label, BotSecondLineTone::Warning);
    }

    let worker_count = status.active_workers.len();
    if worker_count > 0 {
        let label = if worker_count == 1 {
            locale
                .tr(
                    "Running 1 background task",
                    "正在运行 1 个后台任务",
                    "正在執行 1 個背景任務",
                )
                .to_string()
        } else {
            locale.tr_fmt(
                "Running {count} background tasks",
                "正在运行 {count} 个后台任务",
                "正在執行 {count} 個背景任務",
                &[("count", worker_count.to_string())],
            )
        };
        return (label, BotSecondLineTone::Accent);
    }

    let active_managed = status
        .managed_sessions
        .iter()
        .filter(|s| {
            s.custody_state == BotManagedSessionState::Controlled
                || matches!(
                    s.session_state,
                    AgentSessionState::Running | AgentSessionState::Initializing
                )
        })
        .count();
    if active_managed > 0 {
        let label = if active_managed == 1 {
            locale
                .tr(
                    "1 managed session active",
                    "1 个托管会话进行中",
                    "1 個託管會話進行中",
                )
                .to_string()
        } else {
            locale.tr_fmt(
                "{count} managed sessions active",
                "{count} 个托管会话进行中",
                "{count} 個託管會話進行中",
                &[("count", active_managed.to_string())],
            )
        };
        return (label, BotSecondLineTone::Accent);
    }

    if let Some(wait) = status.pending_waits.iter().min_by_key(|w| w.due_at_ms) {
        let wait_text = vibex_core::sanitize_bot_preview_text(&wait.prompt).unwrap_or_else(|| {
            match wait.kind {
                BotWaitKind::WatchPr => locale.tr("PR watch", "PR 监听", "PR 監聽"),
                BotWaitKind::CheckBack => locale.tr("Check back", "定时回查", "定時回查"),
                BotWaitKind::QuotaResume => locale.tr("Quota resume", "额度恢复", "額度恢復"),
                BotWaitKind::CloudAssistantHandoff => {
                    locale.tr("Cloud handoff", "云端委派", "雲端委派")
                }
            }
            .to_string()
        });
        let label = locale.tr_fmt(
            "Waiting · {title}",
            "等待中 · {title}",
            "等待中 · {title}",
            &[("title", wait_text)],
        );
        return (label, BotSecondLineTone::Muted);
    }

    let text = preview
        .and_then(vibex_core::sanitize_bot_preview_text)
        .or_else(|| {
            let trimmed = status.bot.description.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(crate::controls::resolved_bot_description(
                    &status.bot,
                    locale,
                ))
            }
        })
        .unwrap_or_else(|| {
            locale
                .tr("Ready to chat", "随时可以对话", "隨時可以對話")
                .to_string()
        });
    (text, BotSecondLineTone::Muted)
}

fn render_inline_pin_star(theme: SpaceTheme, online: bool) -> impl IntoElement {
    svg(icons::star(true))
        .size(px(10.5))
        .flex_shrink_0()
        .text_color(if online {
            theme.warning
        } else {
            with_alpha(theme.warning, 0.65)
        })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_bot_row(
    s: &BotStatusSnapshot,
    snap: &BotSpaceSnapshot,
    now_ms: i64,
    visible_bot_order: Arc<Vec<BotId>>,
    full_bot_order: Arc<Vec<BotId>>,
    row_drop_assign_group: Option<Option<String>>,
    valid_group_ids: &HashSet<&str>,
    multi_select_active: bool,
    selected_set: &HashSet<&BotId>,
    is_search_highlighted: bool,
    show_pin_badge: bool,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let is_renaming = signals.renaming_bot_id.get().as_ref() == Some(&s.bot.id);
    if is_renaming {
        let bid_submit = s.bot.id.clone();
        let bid_save = s.bot.id.clone();
        let desc_submit = s.bot.description.clone();
        let desc_save = s.bot.description.clone();
        let tile_color = s.bot.avatar.tile_color;
        let reply_style = s.bot.reply_style;
        let autonomy_preset = s.bot.autonomy_preset;
        let delegate_code_work =
            matches!(s.bot.execution_policy, BotExecutionPolicy::DelegateCodeWork);
        let b_submit = bridge.clone();
        let b_save = bridge;

        return view()
            .w_full()
            .px(px(9.0))
            .py(px(7.0))
            .rounded(px(12.0))
            .bg(theme.sidebar_selected_card())
            .border_1()
            .border_color(theme.primary)
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(bot_avatar_live_passive(
                s.bot.id.as_str(),
                &s.bot.avatar,
                s.expression,
                34.0,
                theme.dark,
                false,
                avatar_clock,
            ))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(26.0))
                    .px(px(7.0))
                    .rounded(px(6.0))
                    .bg(theme.sidebar_subtle_surface())
                    .justify_center()
                    .child(
                        input()
                            .w_full()
                            .min_w(px(0.0))
                            .value(move || signals.renaming_bot_draft.get())
                            .placeholder(locale.tr("Bot name", "Bot 名称", "Bot 名稱"))
                            .placeholder_color(theme.fg_muted)
                            .caret_color(theme.primary)
                            .text_size(px(12.5))
                            .text_color(theme.fg)
                            .on_change(move |v: &str| signals.renaming_bot_draft.set(v.to_string()))
                            .on_key_press(move |key: &str| {
                                if key == "Escape" {
                                    signals.renaming_bot_id.set(None);
                                }
                            })
                            .on_submit(move |v: &str| {
                                let name = v.trim().to_string();
                                if !name.is_empty() {
                                    b_submit.send(BotSpaceCommand::UpdateBotProfile {
                                        bot_id: bid_submit.clone(),
                                        name,
                                        description: desc_submit.clone(),
                                        custom_silhouette: None,
                                        tile_color,
                                        reply_style,
                                        autonomy_preset,
                                        delegate_code_work,
                                    });
                                }
                                signals.renaming_bot_id.set(None);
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
                        .renaming_bot_draft
                        .get_untracked()
                        .trim()
                        .to_string();
                    if !name.is_empty() {
                        b_save.send(BotSpaceCommand::UpdateBotProfile {
                            bot_id: bid_save.clone(),
                            name,
                            description: desc_save.clone(),
                            custom_silhouette: None,
                            tile_color,
                            reply_style,
                            autonomy_preset,
                            delegate_code_work,
                        });
                    }
                    signals.renaming_bot_id.set(None);
                },
            ))
            .child(icon_btn(
                icons::x_mark(),
                22.0,
                12.0,
                theme.fg_muted,
                theme.surface_hover,
                None,
                move || signals.renaming_bot_id.set(None),
            ));
    }

    let is_active_chat = matches!(&snap.target, BotSpaceViewTarget::Bot(id) if id == &s.bot.id);
    let is_multi_checked = selected_set.contains(&s.bot.id);
    let is_highlighted = if multi_select_active {
        is_multi_checked
    } else {
        is_active_chat
    };
    let row_bg = if multi_select_active && is_multi_checked {
        theme.sidebar_control_active()
    } else if is_active_chat {
        theme.sidebar_selected_card()
    } else if is_search_highlighted {
        theme.sidebar_hover_surface()
    } else {
        theme.sidebar_bg
    };
    let pal = bot_palette(s.bot.avatar.tile_color, theme.dark);
    let preview_raw = snap.bot_previews.get(&s.bot.id).map(String::as_str);
    let (preview_text, preview_tone) = resolve_bot_second_line_summary(s, preview_raw, locale);
    let is_working =
        matches!(s.expression, BotExpressionState::Working) || !s.active_workers.is_empty();
    let needs_attention = !s.needs_you.is_empty();
    let is_quota_limited = s.quota_resume_at_ms.is_some() && !is_working;
    let is_paused = s.bot.paused;
    let unread = s.unread_count;
    let accent_col = pal.accent;
    let tag_label = snap.bot_tags.get(&s.bot.id).cloned();

    // Avatar badge slot: strictly abnormal/attention states only (never healthy idle or working).
    let mut av_box = view()
        .relative()
        .flex_shrink_0()
        .child(bot_avatar_live_passive(
            s.bot.id.as_str(),
            &s.bot.avatar,
            s.expression,
            38.0,
            theme.dark,
            false,
            avatar_clock,
        ));
    if needs_attention || is_quota_limited {
        let mut dot = view()
            .absolute()
            .bottom(px(-0.5))
            .right(px(-0.5))
            .size(px(8.5))
            .rounded_full()
            .bg(theme.warning)
            .border(px(1.6))
            .border_color(row_bg);
        if needs_attention {
            dot = dot.animate_pulse();
        }
        av_box = av_box.child(dot);
    }

    let activity_ts_ms = bot_activity_timestamp_ms(s, snap);
    let ts_label = format_short_relative_time(activity_ts_ms, now_ms, locale);
    let has_ts = !ts_label.is_empty();
    let topics = snap.topics_for_bot(&s.bot.id);
    let active_session_id = snap.active_session_id_for(&s.bot.id);
    let expanded_bots = signals.expanded_bots.get();
    let collapsed_bots = signals.collapsed_bots.get();
    let topics_expanded = !multi_select_active
        && is_bot_topics_expanded(
            &s.bot.id,
            topics,
            active_session_id.as_ref(),
            &expanded_bots,
            &collapsed_bots,
        );
    let collapsed_status = if !topics_expanded {
        collapsed_subtopics_status(topics, true, |sid| snap.is_sending_session(sid))
    } else {
        CollapsedSubtopicStatus::None
    };

    let hover_key = SidebarHoveredRow::Bot(s.bot.id.clone());
    let hover_key_memo = hover_key.clone();
    let hover_key_enter = hover_key.clone();
    let hover_key_move = hover_key.clone();
    let hover_key_leave = hover_key;
    let row_hovered = computed(move || signals.is_row_hovered(&hover_key_memo));
    let row_height = signal(54.0_f32);
    let bot_id_press = s.bot.id.clone();
    let bot_id_down = s.bot.id.clone();
    let bot_id_hover = s.bot.id.clone();
    let bot_id_ctx = s.bot.id.clone();
    let bot_id_ctx_bg = s.bot.id.clone();
    let bot_id_ctx_border = s.bot.id.clone();
    let bot_id_drop_move = s.bot.id.clone();
    let bot_id_drop_leave = s.bot.id.clone();
    let b_hover_enter = bridge.clone();
    let b_hover_leave = bridge.clone();
    let b_hover_down = bridge.clone();
    let b_ctx = bridge.clone();
    let b_select = bridge.clone();
    let bot_name_drag = s.bot.name.clone();
    let is_cloud_assistant = s.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant;
    let flat_grouped_mode = is_flat_grouped_multi_instance(snap);
    let cloud_bot_ids: HashSet<BotId> = snap
        .statuses
        .iter()
        .filter(|st| st.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant)
        .map(|st| st.bot.id.clone())
        .collect();
    let active_target_bot_id = match &snap.target {
        BotSpaceViewTarget::Bot(id) => Some(id.clone()),
        _ => None,
    };
    let valid_bot_group_map: HashMap<BotId, String> = snap
        .bot_group_assignments
        .iter()
        .filter(|(_, gid)| valid_group_ids.contains(gid.as_str()))
        .map(|(bid, gid)| (bid.clone(), gid.clone()))
        .collect();
    let grouped_bot_ids: HashSet<BotId> = valid_bot_group_map.keys().cloned().collect();
    let existing_bot_order_move = snap.bot_order.clone();
    let drag_active_now = signals.drag_active.get();
    let is_dragging_self = drag_active_now
        && signals
            .drag_payload
            .get_untracked()
            .is_some_and(|p| p.bot_ids.iter().any(|id| id == &s.bot.id));
    let drop_after = drag_active_now
        .then(|| signals.drop_target.get())
        .flatten()
        .and_then(|target| match target {
            SidebarDropTarget::BotRow {
                target_bot_id,
                after,
                ..
            } if target_bot_id == s.bot.id => Some(after),
            _ => None,
        });

    let mut row = view()
        .on_layout(move |bounds: &Bounds<Points>| {
            let h = bounds.size.height.0;
            if h > 1.0 && (row_height.get_untracked() - h).abs() > 0.5 {
                row_height.set(h);
            }
        })
        .on_mouse_enter(move |ev: &MouseEvent| {
            if signals.drag_active.get_untracked() {
                return;
            }
            signals.set_hovered_row(hover_key_enter.clone());
            let row_center_y =
                ev.page_position.y.0 - ev.position.y.0 + row_height.get_untracked() * 0.5;
            schedule_hover_preview(
                signals,
                &b_hover_enter,
                SidebarHoverTarget::Bot(bot_id_hover.clone()),
                row_center_y,
            );
        })
        .on_mouse_move(move |ev: &MouseEvent| {
            if signals.drag_active.get_untracked() {
                if let Some(payload) = signals.drag_payload.get_untracked() {
                    if !flat_grouped_mode && payload.is_cloud_assistant != is_cloud_assistant {
                        if matches!(
                            signals.drop_target.get_untracked(),
                            Some(SidebarDropTarget::BotRow {
                                ref target_bot_id, ..
                            }) if target_bot_id == &bot_id_drop_move
                        ) {
                            signals.drop_target.set(None);
                        }
                        return;
                    }
                    let prefer_after = ev.position.y.0 >= row_height.get_untracked() * 0.5;
                    let dragged_same_group = match &row_drop_assign_group {
                        Some(target_gid) => payload
                            .bot_ids
                            .iter()
                            .all(|bid| valid_bot_group_map.get(bid) == target_gid.as_ref()),
                        None => true,
                    };
                    let next = resolve_bot_row_drop_target(
                        &full_bot_order,
                        &existing_bot_order_move,
                        &payload.bot_ids,
                        &bot_id_drop_move,
                        row_drop_assign_group.clone(),
                        dragged_same_group,
                        prefer_after,
                        true,
                    );
                    if signals.drop_target.get_untracked() != next {
                        signals.drop_target.set(next);
                    }
                }
                return;
            }
            signals.set_hovered_row(hover_key_move.clone());
        })
        .on_mouse_leave(move |_ev: &MouseEvent| {
            signals.clear_hovered_row_if(&hover_key_leave);
            schedule_hover_clear(signals, &b_hover_leave);
            if matches!(
                signals.drop_target.get_untracked(),
                Some(SidebarDropTarget::BotRow {
                    ref target_bot_id, ..
                }) if target_bot_id == &bot_id_drop_leave
            ) {
                signals.drop_target.set(None);
            }
        })
        .on_context_menu(move |ev: &ContextMenuEvent| {
            clear_hover_immediately(signals, &b_ctx);
            signals.cancel_drag();
            b_ctx.dismiss_overlays(OverlayDismissScope::Main);
            signals.filter_menu_open.set(false);
            signals.create_menu_open.set(false);
            signals.context_menu.set(Some(SidebarContextMenuState {
                target: SidebarContextTarget::Bot(bot_id_ctx.clone()),
                x: ev.page_position.x.0,
                y: ev.page_position.y.0,
                delete_armed: false,
            }));
        })
        .relative()
        .w_full()
        .px(px(9.0))
        .py(px(7.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(move || {
            let is_ctx = signals.context_menu.with(|m| {
                matches!(
                    m,
                    Some(SidebarContextMenuState {
                        target: SidebarContextTarget::Bot(id),
                        ..
                    }) if id == &bot_id_ctx_border
                )
            });
            if is_search_highlighted {
                with_alpha(theme.primary, 0.45)
            } else if is_ctx {
                with_alpha(theme.fg, 0.16)
            } else if is_highlighted {
                theme.sidebar_glass_border()
            } else {
                Hsla::transparent_black()
            }
        })
        .bg(move || {
            let is_ctx = signals.context_menu.with(|m| {
                matches!(
                    m,
                    Some(SidebarContextMenuState {
                        target: SidebarContextTarget::Bot(id),
                        ..
                    }) if id == &bot_id_ctx_bg
                )
            });
            if is_highlighted {
                row_bg
            } else if is_search_highlighted || is_ctx || row_hovered.get() {
                theme.sidebar_hover_surface()
            } else {
                Hsla::transparent_black()
            }
        })
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .transition_all()
        .duration(130.0)
        .ease_out();

    if is_dragging_self {
        row = row.opacity(0.45);
    } else if is_paused {
        row = row.opacity(0.62);
    }
    if !is_highlighted {
        row = row.hover(move |st| st.bg(theme.sidebar_hover_surface()));
    }

    let mut main_hit = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(9.0))
        .cursor_pointer()
        .active(|st| st.scale(0.99))
        .on_press_down(move |ev: &PressEvent| {
            clear_hover_immediately(signals, &b_hover_down);
            let cur_multi = signals.multi_select_mode.get_untracked();
            let cur_selected = signals.selected_bot_ids.get_untracked();
            let bot_ids = drag_payload_bot_ids_for_partition(
                &bot_id_down,
                cur_multi,
                &cur_selected,
                &cloud_bot_ids,
                !flat_grouped_mode,
            );
            let has_grouped_bot =
                !is_cloud_assistant && bot_ids.iter().any(|id| grouped_bot_ids.contains(id));
            let label = if bot_ids.len() > 1 {
                locale.tr_fmt(
                    "{count} bots",
                    "{count} 个 Bot",
                    "{count} 個 Bot",
                    &[("count", bot_ids.len().to_string())],
                )
            } else {
                bot_name_drag.clone()
            };
            signals.drag_payload.set(Some(BotDragPayload {
                bot_ids,
                label,
                start_x: ev.page_position.x.0,
                start_y: ev.page_position.y.0,
                has_grouped_bot,
                is_cloud_assistant,
            }));
            signals
                .drag_cursor
                .set((ev.page_position.x.0, ev.page_position.y.0));
        })
        .on_press(move |ev: &PressEvent| {
            clear_hover_immediately(signals, &b_select);
            if signals.suppress_next_click.get_untracked() {
                signals.suppress_next_click.set(false);
                return;
            }
            signals.close_menus();
            signals.batch_delete_armed.set(false);

            let is_shift = ev.modifiers.shift;
            let is_toggle_mod = ev.modifiers.cmd || ev.modifiers.ctrl;
            let cur_multi = signals.multi_select_mode.get_untracked();

            if is_shift {
                let anchor = signals
                    .selection_anchor
                    .get_untracked()
                    .or_else(|| active_target_bot_id.clone())
                    .unwrap_or_else(|| bot_id_press.clone());
                let range = select_bot_range(&visible_bot_order, &anchor, &bot_id_press);
                signals.multi_select_mode.set(true);
                signals.selected_bot_ids.set(range);
                signals.selection_anchor.set(Some(anchor));
            } else if is_toggle_mod || cur_multi {
                let cur_selected = signals.selected_bot_ids.get_untracked();
                let next = toggle_bot_selection(&cur_selected, &bot_id_press);
                signals.multi_select_mode.set(true);
                signals.selected_bot_ids.set(next);
                signals.selection_anchor.set(Some(bot_id_press.clone()));
            } else {
                signals.selection_anchor.set(Some(bot_id_press.clone()));
                b_select.send(BotSpaceCommand::SelectBot(bot_id_press.clone()));
            }
        });

    if multi_select_active {
        main_hit = main_hit.child(
            view()
                .flex_shrink_0()
                .size(px(17.0))
                .rounded_full()
                .bg(if is_multi_checked {
                    theme.primary
                } else {
                    theme.surface_subtle
                })
                .items_center()
                .justify_center()
                .child(when(
                    move || is_multi_checked,
                    move || {
                        svg(icons::check())
                            .size(px(10.5))
                            .text_color(theme.primary_fg)
                    },
                )),
        );
    }

    let mut name_cluster = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(
            text(s.bot.name.clone())
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );

    if show_pin_badge {
        name_cluster = name_cluster.child(render_inline_pin_star(theme, true));
    }

    if let Some(tag) = tag_label {
        name_cluster = name_cluster.child(render_inline_tag_pill(&tag, theme, true));
    }

    let title_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(name_cluster)
        .child(when(
            move || has_ts && (multi_select_active || !row_hovered.get()),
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

    let preview_color = match preview_tone {
        BotSecondLineTone::Warning => theme.warning,
        BotSecondLineTone::Accent => accent_col,
        BotSecondLineTone::Muted => theme.fg_muted,
    };
    let preview_weight = match preview_tone {
        BotSecondLineTone::Warning | BotSecondLineTone::Accent => FontWeight::MEDIUM,
        BotSecondLineTone::Muted => FontWeight::NORMAL,
    };

    let mut preview_lead = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(4.0));

    if is_paused {
        preview_lead = preview_lead.child(
            svg(icons::pause())
                .size(px(10.0))
                .flex_shrink_0()
                .text_color(theme.fg_muted),
        );
    }

    preview_lead = preview_lead.child(
        text(preview_text)
            .flex_1()
            .min_w(px(0.0))
            .text_size(px(11.5))
            .font_weight(preview_weight)
            .text_color(preview_color)
            .truncate(),
    );

    let mut preview_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(5.0))
        .child(preview_lead);

    // Working slot + unread badge in trailing preview edge (yields cleanly under the hover actions).
    if is_working || unread > 0 {
        preview_row = preview_row.child(when(
            move || multi_select_active || !row_hovered.get(),
            move || {
                let mut trailing_status = view()
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0));
                if is_working {
                    trailing_status = trailing_status.child(
                        view()
                            .flex_shrink_0()
                            .size(px(6.5))
                            .rounded_full()
                            .bg(accent_col)
                            .animate_pulse(),
                    );
                }
                if unread > 0 {
                    trailing_status = trailing_status.child(
                        view()
                            .flex_shrink_0()
                            .min_w(px(16.0))
                            .h(px(16.0))
                            .px(px(4.5))
                            .rounded_full()
                            .bg(theme.success)
                            .items_center()
                            .justify_center()
                            .child(
                                text(unread.to_string())
                                    .text_size(px(9.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(contrast_fg(theme.success)),
                            ),
                    );
                }
                trailing_status
            },
        ));
    }

    let is_cloud_bot = s.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant;
    let show_hover_new_topic = !is_cloud_bot;
    let show_hover_fold = !is_cloud_bot || topics.len() > 1;
    let hover_actions_pad = if show_hover_new_topic && show_hover_fold {
        54.0
    } else if show_hover_fold {
        28.0
    } else {
        0.0
    };

    main_hit = main_hit.child(av_box).child(
        view()
            .flex_1()
            .min_w(px(0.0))
            .pr(move || {
                if !multi_select_active && row_hovered.get() && hover_actions_pad > 0.0 {
                    px(hover_actions_pad)
                } else {
                    px(0.0)
                }
            })
            .gap(px(1.5))
            .child(title_row)
            .child(preview_row),
    );
    row = row.child(main_hit);

    if !multi_select_active && (show_hover_new_topic || show_hover_fold) {
        let bid_new_topic = s.bot.id.clone();
        let b_new_topic = bridge.clone();
        let bid_toggle = s.bot.id.clone();
        let btn_hover_bg = theme.surface_hover;
        row = row.child(when(
            move || row_hovered.get(),
            move || {
                let mut actions = view()
                    .absolute()
                    .z_index(2)
                    .right(px(8.0))
                    .top(px(0.0))
                    .bottom(px(0.0))
                    .flex_row()
                    .items_center()
                    .gap(px(2.0));

                if show_hover_new_topic {
                    let bid_new = bid_new_topic.clone();
                    let b_new = b_new_topic.clone();
                    actions = actions.child(icon_btn(
                        icons::plus(),
                        24.0,
                        12.5,
                        theme.fg_secondary,
                        btn_hover_bg,
                        None,
                        move || {
                            signals.close_menus();
                            signals.expand_bot_topics(&bid_new);
                            b_new.send(BotSpaceCommand::CreateDirectTopic {
                                bot_id: bid_new.clone(),
                                title: None,
                            });
                        },
                    ));
                }

                if show_hover_fold {
                    let bid_fold = bid_toggle.clone();
                    let mut fold_btn = button()
                        .on_press(move || {
                            signals.close_menus();
                            signals.toggle_bot_topics(&bid_fold, topics_expanded);
                        })
                        .h(px(24.0))
                        .min_w(px(24.0))
                        .px(px(4.0))
                        .rounded(px(6.0))
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(3.0))
                        .cursor_pointer()
                        .hover(move |st| st.bg(btn_hover_bg));

                    if !topics_expanded {
                        match collapsed_status {
                            CollapsedSubtopicStatus::NeedsYou => {
                                fold_btn = fold_btn.child(
                                    view()
                                        .size(px(6.0))
                                        .rounded_full()
                                        .bg(theme.warning)
                                        .animate_pulse(),
                                );
                            }
                            CollapsedSubtopicStatus::Running => {
                                fold_btn = fold_btn.child(
                                    view()
                                        .size(px(6.0))
                                        .rounded_full()
                                        .bg(accent_col)
                                        .animate_pulse(),
                                );
                            }
                            CollapsedSubtopicStatus::None => {}
                        }
                    }

                    fold_btn = fold_btn.child(
                        svg(if topics_expanded {
                            icons::chevron_down()
                        } else {
                            icons::chevron_right()
                        })
                        .size(px(12.5))
                        .text_color(theme.fg_secondary),
                    );
                    actions = actions.child(fold_btn);
                }

                actions
            },
        ));
    }

    let mut container = view().relative().w_full().gap(px(1.5)).child(row);
    if topics_expanded {
        container = container.child(render_bot_topic_sublist(
            s,
            topics,
            active_session_id.as_ref(),
            is_active_chat,
            snap,
            now_ms,
            pal.accent,
            locale,
            theme,
            bridge,
            signals,
        ));
    }
    if let Some(after) = drop_after {
        let mut line = view()
            .absolute()
            .z_index(12)
            .left(px(8.0))
            .right(px(8.0))
            .h(px(2.0))
            .rounded_full()
            .bg(theme.primary)
            .pointer_events(PointerEvents::None);
        line = if after {
            line.bottom(px(-1.0))
        } else {
            line.top(px(-1.0))
        };
        container = container.child(line);
    }
    container
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_room_row(
    r: &BotRoomRecord,
    snap: &BotSpaceSnapshot,
    now_ms: i64,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    is_search_highlighted: bool,
    show_pin_badge: bool,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
) -> impl IntoElement {
    let members: Vec<(BotAvatar, BotExpressionState)> = r
        .member_bot_ids
        .iter()
        .filter_map(|id| status_by_id.get(id))
        .take(3)
        .map(|s| (s.bot.avatar.clone(), s.expression))
        .collect();

    let is_renaming = signals.renaming_room_id.get().as_deref() == Some(r.id.as_str());
    if is_renaming {
        let rid_submit = r.id.clone();
        let rid_save = r.id.clone();
        let b_submit = bridge.clone();
        let b_save = bridge;

        return view()
            .w_full()
            .px(px(9.0))
            .py(px(7.0))
            .rounded(px(12.0))
            .bg(theme.sidebar_selected_card())
            .border_1()
            .border_color(theme.primary)
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(view().flex_shrink_0().child(bot_group_avatar(
                &members,
                34.0,
                theme.sidebar_selected_card(),
                theme.dark,
            )))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(26.0))
                    .px(px(7.0))
                    .rounded(px(6.0))
                    .bg(theme.sidebar_subtle_surface())
                    .justify_center()
                    .child(
                        input()
                            .w_full()
                            .min_w(px(0.0))
                            .value(move || signals.renaming_room_draft.get())
                            .placeholder(locale.tr("Group name", "群聊名称", "群聊名稱"))
                            .placeholder_color(theme.fg_muted)
                            .caret_color(theme.primary)
                            .text_size(px(12.5))
                            .text_color(theme.fg)
                            .on_change(move |v: &str| {
                                signals.renaming_room_draft.set(v.to_string())
                            })
                            .on_key_press(move |key: &str| {
                                if key == "Escape" {
                                    signals.renaming_room_id.set(None);
                                }
                            })
                            .on_submit(move |v: &str| {
                                let title = v.trim().to_string();
                                if !title.is_empty() {
                                    b_submit.send(BotSpaceCommand::UpdateRoom {
                                        room_id: rid_submit.clone(),
                                        title: Some(title),
                                        lead_bot_id: None,
                                        sticky_bot_id: None,
                                        member_bot_ids: None,
                                        member_refs: None,
                                        reply_mode: None,
                                    });
                                }
                                signals.renaming_room_id.set(None);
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
                    let title = signals
                        .renaming_room_draft
                        .get_untracked()
                        .trim()
                        .to_string();
                    if !title.is_empty() {
                        b_save.send(BotSpaceCommand::UpdateRoom {
                            room_id: rid_save.clone(),
                            title: Some(title),
                            lead_bot_id: None,
                            sticky_bot_id: None,
                            member_bot_ids: None,
                            member_refs: None,
                            reply_mode: None,
                        });
                    }
                    signals.renaming_room_id.set(None);
                },
            ))
            .child(icon_btn(
                icons::x_mark(),
                22.0,
                12.0,
                theme.fg_muted,
                theme.surface_hover,
                None,
                move || signals.renaming_room_id.set(None),
            ));
    }

    let is_selected = matches!(&snap.target, BotSpaceViewTarget::Room(id) if id == &r.id);
    let row_bg = if is_selected {
        theme.sidebar_selected_card()
    } else if is_search_highlighted {
        theme.sidebar_hover_surface()
    } else {
        theme.sidebar_bg
    };

    let preview_text = snap
        .room_previews
        .get(&r.id)
        .and_then(|p| vibex_core::sanitize_bot_preview_text(p))
        .unwrap_or_else(|| {
            locale.tr_fmt(
                "{count} bots in group",
                "{count} 个 Bot 群聊",
                "{count} 個 Bot 群聊",
                &[("count", r.effective_member_refs().len().to_string())],
            )
        });
    let unread = snap.room_unread_counts.get(&r.id).copied().unwrap_or(0);
    let ts_label = format_short_relative_time(r.updated_at_ms, now_ms, locale);
    let has_ts = !ts_label.is_empty();
    let room_id = r.id.clone();
    let room_id_hover = r.id.clone();
    let room_id_ctx = r.id.clone();
    let room_id_bg = r.id.clone();
    let room_id_border = r.id.clone();
    let b_hover_enter = bridge.clone();
    let b_hover_leave = bridge.clone();
    let b_ctx = bridge.clone();

    let room_row_height = signal(54.0_f32);
    let mut row = view()
        .on_layout(move |bounds: &Bounds<Points>| {
            let h = bounds.size.height.0;
            if h > 1.0 && (room_row_height.get_untracked() - h).abs() > 0.5 {
                room_row_height.set(h);
            }
        })
        .on_mouse_enter(move |ev: &MouseEvent| {
            signals.clear_hovered_row();
            let row_center_y =
                ev.page_position.y.0 - ev.position.y.0 + room_row_height.get_untracked() * 0.5;
            schedule_hover_preview(
                signals,
                &b_hover_enter,
                SidebarHoverTarget::Room(room_id_hover.clone()),
                row_center_y,
            );
        })
        .on_mouse_leave(move |_ev: &MouseEvent| {
            schedule_hover_clear(signals, &b_hover_leave);
        })
        .on_press(move |_ev: &PressEvent| {
            clear_hover_immediately(signals, &bridge);
            signals.close_menus();
            bridge.send(BotSpaceCommand::SelectRoom(room_id.clone()));
        })
        .on_context_menu(move |ev: &ContextMenuEvent| {
            clear_hover_immediately(signals, &b_ctx);
            b_ctx.dismiss_overlays(OverlayDismissScope::Main);
            signals.cancel_drag();
            signals.filter_menu_open.set(false);
            signals.create_menu_open.set(false);
            signals.context_menu.set(Some(SidebarContextMenuState {
                target: SidebarContextTarget::Room(room_id_ctx.clone()),
                x: ev.page_position.x.0,
                y: ev.page_position.y.0,
                delete_armed: false,
            }));
        })
        .w_full()
        .px(px(9.0))
        .py(px(7.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(move || {
            let is_ctx = signals.context_menu.with(|m| {
                matches!(
                    m,
                    Some(SidebarContextMenuState {
                        target: SidebarContextTarget::Room(id),
                        ..
                    }) if *id == room_id_border
                )
            });
            if is_search_highlighted {
                with_alpha(theme.primary, 0.45)
            } else if is_ctx {
                with_alpha(theme.fg, 0.16)
            } else if is_selected {
                theme.sidebar_glass_border()
            } else {
                Hsla::transparent_black()
            }
        })
        .bg(move || {
            let is_ctx = signals.context_menu.with(|m| {
                matches!(
                    m,
                    Some(SidebarContextMenuState {
                        target: SidebarContextTarget::Room(id),
                        ..
                    }) if *id == room_id_bg
                )
            });
            if is_selected {
                theme.sidebar_selected_card()
            } else if is_search_highlighted || is_ctx {
                theme.sidebar_hover_surface()
            } else {
                Hsla::transparent_black()
            }
        })
        .flex_row()
        .items_center()
        .gap(px(9.0))
        .cursor_pointer()
        .transition_all()
        .duration(130.0)
        .ease_out()
        .active(|s| s.scale(0.985));

    if !is_selected {
        row = row.hover(move |s| s.bg(theme.sidebar_hover_surface()));
    }

    let mut name_cluster = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(
            text(r.title.clone())
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );
    if show_pin_badge {
        name_cluster = name_cluster.child(render_inline_pin_star(theme, true));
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
                .min_w(px(16.0))
                .h(px(16.0))
                .px(px(4.5))
                .rounded_full()
                .bg(theme.success)
                .items_center()
                .justify_center()
                .child(
                    text(unread.to_string())
                        .text_size(px(9.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(contrast_fg(theme.success)),
                ),
        );
    }

    row.child(
        view()
            .flex_shrink_0()
            .child(bot_group_avatar(&members, 38.0, row_bg, theme.dark)),
    )
    .child(
        view()
            .flex_1()
            .min_w(px(0.0))
            .gap(px(1.5))
            .child(title_row)
            .child(preview_row),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_mirrored_bot_row(
    runtime_id: &str,
    s: &BotStatusSnapshot,
    section: &BotRuntimeSectionSnapshot,
    topic_sort: BotTopicSort,
    now_ms: i64,
    is_search_highlighted: bool,
    show_pin_badge: bool,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let pal = bot_palette(s.bot.avatar.tile_color, theme.dark);
    let preview_raw = section.bot_previews.get(&s.bot.id).map(String::as_str);
    let (preview_text, preview_tone) = resolve_bot_second_line_summary(s, preview_raw, locale);
    let is_working = section.is_online
        && (matches!(s.expression, BotExpressionState::Working) || !s.active_workers.is_empty());
    let needs_attention = !s.needs_you.is_empty();
    let is_quota_limited = s.quota_resume_at_ms.is_some() && !is_working;
    let is_paused = s.bot.paused;
    let unread = if section.is_online { s.unread_count } else { 0 };
    let accent_col = pal.accent;
    let tag_label = section.bot_tags.get(&s.bot.id).cloned();

    let mut av_box = view()
        .relative()
        .flex_shrink_0()
        .child(bot_avatar_live_passive(
            s.bot.id.as_str(),
            &s.bot.avatar,
            if section.is_online {
                s.expression
            } else {
                BotExpressionState::Idle
            },
            38.0,
            theme.dark,
            false,
            avatar_clock,
        ));
    if needs_attention || is_quota_limited || !section.is_online {
        let dot_color = if needs_attention || is_quota_limited {
            theme.warning
        } else {
            theme.fg_muted
        };
        let mut dot = view()
            .absolute()
            .bottom(px(-0.5))
            .right(px(-0.5))
            .size(px(8.5))
            .rounded_full()
            .bg(dot_color)
            .border(px(1.6))
            .border_color(theme.sidebar_bg);
        if needs_attention {
            dot = dot.animate_pulse();
        }
        av_box = av_box.child(dot);
    }

    let activity_ts_ms = section_bot_activity_timestamp_ms(s, section);
    let ts_label = format_short_relative_time(activity_ts_ms, now_ms, locale);
    let has_ts = !ts_label.is_empty();
    let topics: &[BotHomeSessionSummary] = section
        .bot_topics
        .get(&s.bot.id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let active_session_id = section
        .selected_session_by_bot
        .get(&s.bot.id)
        .or(s.bot.home_session_id.as_ref());
    let expanded_bots = signals.expanded_bots.get();
    let collapsed_bots = signals.collapsed_bots.get();
    let topics_expanded = is_bot_topics_expanded(
        &s.bot.id,
        topics,
        active_session_id,
        &expanded_bots,
        &collapsed_bots,
    );
    let collapsed_status = if !topics_expanded {
        collapsed_subtopics_status(topics, section.is_online, |_| false)
    } else {
        CollapsedSubtopicStatus::None
    };
    let hover_key = SidebarHoveredRow::MirroredBot {
        runtime_id: runtime_id.to_string(),
        bot_id: s.bot.id.clone(),
    };
    let hover_key_memo = hover_key.clone();
    let hover_key_enter = hover_key.clone();
    let hover_key_move = hover_key.clone();
    let hover_key_leave = hover_key;
    let row_hovered = computed(move || signals.is_row_hovered(&hover_key_memo));

    let mut name_cluster = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(
            text(s.bot.name.clone())
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if section.is_online {
                    theme.fg
                } else {
                    with_alpha(theme.fg, 0.72)
                })
                .truncate(),
        );
    if show_pin_badge {
        name_cluster = name_cluster.child(render_inline_pin_star(theme, section.is_online));
    }
    if let Some(tag) = tag_label {
        name_cluster = name_cluster.child(render_inline_tag_pill(&tag, theme, true));
    }

    let title_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(name_cluster)
        .child(when(
            move || has_ts && !row_hovered.get(),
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

    let preview_color = match preview_tone {
        BotSecondLineTone::Warning => theme.warning,
        BotSecondLineTone::Accent => accent_col,
        BotSecondLineTone::Muted => theme.fg_muted,
    };
    let preview_weight = match preview_tone {
        BotSecondLineTone::Warning | BotSecondLineTone::Accent => FontWeight::MEDIUM,
        BotSecondLineTone::Muted => FontWeight::NORMAL,
    };

    let mut preview_lead = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(4.0));
    if is_paused {
        preview_lead = preview_lead.child(
            svg(icons::pause())
                .size(px(10.0))
                .flex_shrink_0()
                .text_color(theme.fg_muted),
        );
    }
    preview_lead = preview_lead.child(
        text(preview_text)
            .flex_1()
            .min_w(px(0.0))
            .text_size(px(11.5))
            .font_weight(preview_weight)
            .text_color(preview_color)
            .truncate(),
    );

    let mut preview_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(5.0))
        .child(preview_lead);
    if is_working || unread > 0 {
        preview_row = preview_row.child(when(
            move || !row_hovered.get(),
            move || {
                let mut trailing_status = view()
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0));
                if is_working {
                    trailing_status = trailing_status.child(
                        view()
                            .flex_shrink_0()
                            .size(px(6.5))
                            .rounded_full()
                            .bg(accent_col)
                            .animate_pulse(),
                    );
                }
                if unread > 0 {
                    trailing_status = trailing_status.child(
                        view()
                            .flex_shrink_0()
                            .min_w(px(16.0))
                            .h(px(16.0))
                            .px(px(4.5))
                            .rounded_full()
                            .bg(theme.success)
                            .items_center()
                            .justify_center()
                            .child(
                                text(unread.to_string())
                                    .text_size(px(9.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(contrast_fg(theme.success)),
                            ),
                    );
                }
                trailing_status
            },
        ));
    }

    let rt_select = runtime_id.to_string();
    let bid_select = s.bot.id.clone();
    let b_select = bridge.clone();
    let main_hit = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(9.0))
        .cursor_pointer()
        .active(|st| st.scale(0.99))
        .on_press(move |_ev: &PressEvent| {
            signals.close_menus();
            b_select.send(BotSpaceCommand::SelectScopedBot {
                runtime_id: rt_select.clone(),
                bot_id: bid_select.clone(),
            });
        })
        .child(av_box)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .pr(move || if row_hovered.get() { px(30.0) } else { px(0.0) })
                .gap(px(1.5))
                .child(title_row)
                .child(preview_row),
        );

    let bid_toggle = s.bot.id.clone();
    let btn_hover_bg = theme.surface_hover;
    let mut row = view()
        .relative()
        .on_mouse_enter(move |_ev: &MouseEvent| signals.set_hovered_row(hover_key_enter.clone()))
        .on_mouse_move(move |_ev: &MouseEvent| signals.set_hovered_row(hover_key_move.clone()))
        .on_mouse_leave(move |_ev: &MouseEvent| signals.clear_hovered_row_if(&hover_key_leave))
        .w_full()
        .px(px(9.0))
        .py(px(7.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(if is_search_highlighted {
            with_alpha(theme.primary, 0.45)
        } else {
            Hsla::transparent_black()
        })
        .bg(move || {
            if is_search_highlighted || row_hovered.get() {
                theme.surface_hover
            } else {
                Hsla::transparent_black()
            }
        })
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .transition_all()
        .duration(130.0)
        .ease_out()
        .hover(move |st| st.bg(theme.surface_hover))
        .child(main_hit)
        .child(when(
            move || row_hovered.get(),
            move || {
                let bid_fold = bid_toggle.clone();
                let mut fold_btn = button()
                    .on_press(move || {
                        signals.close_menus();
                        signals.toggle_bot_topics(&bid_fold, topics_expanded);
                    })
                    .h(px(24.0))
                    .min_w(px(24.0))
                    .px(px(4.0))
                    .rounded(px(6.0))
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(3.0))
                    .cursor_pointer()
                    .hover(move |st| st.bg(btn_hover_bg));

                if !topics_expanded {
                    match collapsed_status {
                        CollapsedSubtopicStatus::NeedsYou => {
                            fold_btn = fold_btn.child(
                                view()
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(theme.warning)
                                    .animate_pulse(),
                            );
                        }
                        CollapsedSubtopicStatus::Running => {
                            fold_btn = fold_btn.child(
                                view()
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(accent_col)
                                    .animate_pulse(),
                            );
                        }
                        CollapsedSubtopicStatus::None => {}
                    }
                }

                fold_btn = fold_btn.child(
                    svg(if topics_expanded {
                        icons::chevron_down()
                    } else {
                        icons::chevron_right()
                    })
                    .size(px(12.5))
                    .text_color(theme.fg_secondary),
                );

                view()
                    .absolute()
                    .z_index(2)
                    .right(px(8.0))
                    .top(px(0.0))
                    .bottom(px(0.0))
                    .flex_row()
                    .items_center()
                    .child(fold_btn)
            },
        ));

    if is_paused {
        row = row.opacity(0.62);
    }

    let mut container = view().w_full().gap(px(1.5)).child(row);
    if topics_expanded && !topics.is_empty() {
        container = container.child(render_mirrored_topic_sublist(
            runtime_id,
            s,
            topics,
            active_session_id,
            topic_sort,
            section.is_online,
            now_ms,
            accent_col,
            locale,
            theme,
            bridge,
            signals,
        ));
    }

    container
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_mirrored_room_row(
    runtime_id: &str,
    r: &BotRoomRecord,
    section: &BotRuntimeSectionSnapshot,
    now_ms: i64,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    is_search_highlighted: bool,
    show_pin_badge: bool,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    signals: BotSidebarSignals,
) -> impl IntoElement {
    let preview_text = section
        .room_previews
        .get(&r.id)
        .and_then(|p| vibex_core::sanitize_bot_preview_text(p))
        .unwrap_or_else(|| {
            locale.tr_fmt(
                "{count} bots in group",
                "{count} 个 Bot 群聊",
                "{count} 個 Bot 群聊",
                &[("count", r.effective_member_refs().len().to_string())],
            )
        });
    let unread = if section.is_online {
        section.room_unread_counts.get(&r.id).copied().unwrap_or(0)
    } else {
        0
    };
    let ts_label = format_short_relative_time(r.updated_at_ms, now_ms, locale);
    let has_ts = !ts_label.is_empty();
    let members: Vec<(BotAvatar, BotExpressionState)> = r
        .member_bot_ids
        .iter()
        .filter_map(|id| status_by_id.get(id))
        .take(3)
        .map(|s| (s.bot.avatar.clone(), s.expression))
        .collect();
    let rt_select = runtime_id.to_string();
    let room_id = r.id.clone();

    let mut name_cluster = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(
            text(r.title.clone())
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if section.is_online {
                    theme.fg
                } else {
                    with_alpha(theme.fg, 0.72)
                })
                .truncate(),
        );
    if show_pin_badge {
        name_cluster = name_cluster.child(render_inline_pin_star(theme, section.is_online));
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
                .min_w(px(16.0))
                .h(px(16.0))
                .px(px(4.5))
                .rounded_full()
                .bg(theme.success)
                .items_center()
                .justify_center()
                .child(
                    text(unread.to_string())
                        .text_size(px(9.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(contrast_fg(theme.success)),
                ),
        );
    }

    view()
        .on_press(move |_ev: &PressEvent| {
            signals.close_menus();
            bridge.send(BotSpaceCommand::SelectScopedRoom {
                runtime_id: rt_select.clone(),
                room_id: room_id.clone(),
            });
        })
        .w_full()
        .px(px(9.0))
        .py(px(7.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(if is_search_highlighted {
            with_alpha(theme.primary, 0.45)
        } else {
            Hsla::transparent_black()
        })
        .bg(if is_search_highlighted {
            theme.sidebar_hover_surface()
        } else {
            Hsla::transparent_black()
        })
        .flex_row()
        .items_center()
        .gap(px(9.0))
        .cursor_pointer()
        .transition_all()
        .duration(130.0)
        .ease_out()
        .hover(move |s| s.bg(theme.sidebar_hover_surface()))
        .active(|s| s.scale(0.985))
        .child(bot_group_avatar(
            &members,
            38.0,
            theme.sidebar_bg,
            theme.dark,
        ))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(1.5))
                .child(title_row)
                .child(preview_row),
        )
}
