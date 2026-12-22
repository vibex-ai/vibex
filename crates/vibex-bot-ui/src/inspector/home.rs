//! Work-mode `Activity` tab (`Follow-ups`, `Active Work`, `Pending watches`,
//! `Up Next`, `Routines`, `Topics`, and `Today (24h)`) rendered with flat
//! borderless sections.

use std::{collections::HashMap, rc::Rc, sync::Arc};

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_bot::{build_smart_snooze_presets, is_item_stale, partition_bot_items};
use vibex_core::{
    BotHomeSessionSummary, BotItemFilter, BotItemId, BotItemStatus, BotManagedSessionOrigin,
    BotManagedSessionState, BotRemoteDelegationKind, BotRemoteDelegationStatus, BotStatusSnapshot,
    BotSuggestionStatus, BotTodayDigest, BotWait, BotWaitId, BotWaitKind, ScheduledTaskStatus,
    VibexSessionId, WorkspaceMode, unix_timestamp_ms,
};

use crate::{
    bridge::{BotRoutinePreset, BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot},
    controls::{
        badge_pill, choice_pill, direct_topic_display_title, format_message_count,
        format_schedule_label, format_session_timestamp, gradient_button,
        home_session_display_label, icon_btn, pill_button, toggle_switch,
    },
    icons,
    theme::{BotPalette, SpaceTheme, bot_palette, with_alpha},
};

use super::{
    BotInspectorRoute, BotInspectorSignals, BotSettingsPage,
    primitives::{
        expand_list_toggle_btn, flat_section_box, flat_section_header, flat_section_static_header,
        section_hairline, styled_input,
    },
};

pub(crate) fn render_bot_activity_tab(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let now_ms = unix_timestamp_ms();
    let pal = bot_palette(bot.avatar.tile_color, theme.dark);
    let code_family = SharedString::from(snap.appearance.code_font_family_or_default().to_string());
    let local_tz_offset_minutes = local_tz_offset_minutes_at(now_ms);
    let active_session_id = snap.active_session_id_for(&bot.id);
    let home_sessions = snap.topics_for_bot(&bot.id);

    let items_expanded = sig.items_expanded.get();
    let waits_expanded = sig.waits_expanded.get();

    let items_section = render_bot_items_card_with_limit(
        status,
        &code_family,
        theme,
        &bridge,
        locale,
        now_ms,
        local_tz_offset_minutes,
        true,
        if items_expanded { None } else { Some(3) },
        Some(Rc::new(move || {
            sig.items_expanded.set(!sig.items_expanded.get())
        })),
    );

    let active_work_section =
        render_active_work_section(snap, status, pal, theme, bridge.clone(), sig);

    let waits_section = render_bot_waits_card_with_limit(
        status,
        active_session_id.as_ref(),
        home_sessions,
        snap.direct_today_digest.as_ref(),
        &code_family,
        pal,
        theme,
        &bridge,
        locale,
        now_ms,
        local_tz_offset_minutes,
        if waits_expanded { None } else { Some(3) },
        Some(Rc::new(move || {
            sig.waits_expanded.set(!sig.waits_expanded.get())
        })),
    );

    let listed_suggestions: Vec<_> = snap
        .direct_suggestions
        .iter()
        .filter(|s| s.status == BotSuggestionStatus::Listed)
        .take(4)
        .cloned()
        .collect();

    let mut sections: Vec<AnyElement> = Vec::new();

    if let Some(items_view) = items_section {
        sections.push(items_view.into_element());
    }

    if let Some(work_view) = active_work_section {
        sections.push(work_view.into_element());
    }

    if let Some(waits_view) = waits_section {
        sections.push(waits_view.into_element());
    }

    if !listed_suggestions.is_empty() {
        let mut sugg_sec = flat_section_box().child(flat_section_static_header(
            locale.tr("Up Next", "下一步建议", "下一步建議"),
            Some(listed_suggestions.len().to_string()),
            None,
            theme,
        ));
        for sugg in listed_suggestions {
            let b_start = bridge.clone();
            let b_dismiss = bridge.clone();
            let bid_start = bot.id.clone();
            let bid_dismiss = bot.id.clone();
            let sid_start = sugg.id.clone();
            let sid_dismiss = sugg.id.clone();
            sugg_sec = sugg_sec.child(
                view()
                    .w_full()
                    .px(px(6.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .gap(px(5.0))
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        text(sugg.title)
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg)
                            .truncate(),
                    )
                    .child(
                        text(sugg.detail)
                            .text_size(px(11.0))
                            .text_color(theme.fg_muted)
                            .truncate(),
                    )
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(5.0))
                            .child(pill_button(
                                locale.tr("Dismiss", "忽略", "忽略"),
                                None,
                                theme.surface_subtle,
                                theme.surface_hover,
                                theme.fg_muted,
                                None,
                                move || {
                                    b_dismiss.send(BotSpaceCommand::UpdateSuggestion {
                                        bot_id: bid_dismiss.clone(),
                                        suggestion_id: sid_dismiss.clone(),
                                        status: BotSuggestionStatus::Dismissed,
                                    })
                                },
                            ))
                            .child(pill_button(
                                locale.tr("Start", "开始", "開始"),
                                Some(icons::play()),
                                theme.primary,
                                theme.primary_hover,
                                theme.primary_fg,
                                None,
                                move || {
                                    b_start.send(BotSpaceCommand::UpdateSuggestion {
                                        bot_id: bid_start.clone(),
                                        suggestion_id: sid_start.clone(),
                                        status: BotSuggestionStatus::Started,
                                    })
                                },
                            )),
                    ),
            );
        }
        sections.push(sugg_sec.into_element());
    }

    if sections.is_empty() && snap.direct_routines.is_empty() {
        sections.push(
            view()
                .w_full()
                .px(px(6.0))
                .py(px(8.0))
                .gap(px(4.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            svg(icons::list_checks())
                                .size(px(14.0))
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            text(locale.tr("All clear", "当前暂无待处理事项", "目前暫無待處理事項"))
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg),
                        ),
                )
                .child(
                    text(locale.tr(
                        "Tasks, background workers, watches, and routines will appear here as this Bot works.",
                        "在对话中安排任务、后台开发或定时巡检后，实时动态会显示在这里。",
                        "在對話中安排任務、後台開發或定時巡檢後，即時動態會顯示在這裡。",
                    ))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted),
                )
                .into_element(),
        );
    }

    // Routines & Look Around quick section
    sections.push(
        render_routines_quick_section(snap, status, theme, bridge.clone(), sig).into_element(),
    );

    // Topics quick section (collapsible)
    sections.push(
        render_topics_quick_section(
            snap,
            status,
            active_session_id.as_ref(),
            home_sessions,
            pal,
            now_ms,
            theme,
            bridge.clone(),
            sig,
        )
        .into_element(),
    );

    // Collapsible 24-hour Today Digest
    if let Some(digest) = snap.direct_today_digest.as_ref() {
        sections.push(
            render_today_digest_section(digest, status, locale, theme, bridge, sig).into_element(),
        );
    }

    let mut col = view().w_full().px(px(12.0)).py(px(12.0)).gap(px(12.0));
    for (idx, sec) in sections.into_iter().enumerate() {
        if idx > 0 {
            col = col.child(section_hairline(theme));
        }
        col = col.child(sec);
    }
    col
}

/// Active Work section promoted from the old Computer tab: Managed Project
/// Sessions, active local Workers, and active Remote Workers.
fn render_active_work_section(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    pal: BotPalette,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> Option<View> {
    let locale = snap.locale;
    let bot = &status.bot;
    let active_remote_workers: Vec<&vibex_core::BotRemoteDelegationRecord> = snap
        .remote_delegations
        .iter()
        .filter(|d| d.delegation_kind == BotRemoteDelegationKind::Worker && !d.status.is_terminal())
        .collect();

    let total_work =
        status.managed_sessions.len() + status.active_workers.len() + active_remote_workers.len();
    if total_work == 0 {
        return None;
    }

    let collapsed = sig.section_collapsed.get().contains("activity_work");
    let open = !collapsed;
    let mut section = flat_section_box().child(flat_section_header(
        locale.tr("Active Work", "进行中的工作", "進行中的工作"),
        Some(total_work.to_string()),
        open,
        move || sig.toggle_section_collapsed("activity_work"),
        None,
        theme,
    ));

    if !open {
        return Some(section);
    }

    // 1. Background Workers (local)
    for worker in &status.active_workers {
        let child_sid = worker.child_session_id.clone();
        let b_w = bridge.clone();
        let mut dot = view()
            .size(px(6.5))
            .flex_shrink_0()
            .rounded_full()
            .bg(theme.success);
        if !crate::effective_reduce_motion() {
            dot = dot.animate_pulse();
        }
        let inner = view()
            .flex_1()
            .min_w(px(0.0))
            .flex_row()
            .items_center()
            .gap(px(7.0))
            .child(dot)
            .child(
                svg(icons::terminal())
                    .size(px(13.0))
                    .flex_shrink_0()
                    .text_color(theme.fg_muted),
            )
            .child(
                text(worker.title.clone())
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg)
                    .truncate(),
            );

        if let Some(sid) = child_sid {
            section = section.child(
                button()
                    .on_press(move || b_w.send(BotSpaceCommand::OpenWorkerSession(sid.clone())))
                    .w_full()
                    .px(px(6.0))
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .transition_colors()
                    .duration(120.0)
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(inner)
                    .child(
                        svg(icons::chevron_right())
                            .size(px(12.5))
                            .flex_shrink_0()
                            .text_color(theme.fg_muted),
                    ),
            );
        } else {
            section = section.child(
                view()
                    .w_full()
                    .px(px(6.0))
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .flex_row()
                    .items_center()
                    .child(inner),
            );
        }
    }

    // 2. Managed Project Sessions
    if !status.managed_sessions.is_empty() {
        let managed_expanded = sig.managed_expanded.get();
        let mut sorted: Vec<_> = status.managed_sessions.iter().collect();
        sorted.sort_by_key(|m| {
            let rank = match m.custody_state {
                BotManagedSessionState::Controlled => 0_u8,
                BotManagedSessionState::PausedByHuman => 1_u8,
                BotManagedSessionState::Released => 2_u8,
            };
            (rank, std::cmp::Reverse(m.updated_at_ms))
        });
        let total_managed = sorted.len();
        let visible_managed = if managed_expanded { total_managed } else { 3 };

        for managed in sorted.into_iter().take(visible_managed) {
            let sid_open = managed.session_id.clone();
            let b_open = bridge.clone();
            let is_running = managed.session_state == vibex_core::AgentSessionState::Running;
            let (state_label, state_color, dot_color) = match managed.custody_state {
                BotManagedSessionState::Controlled => (
                    locale.tr("Managed", "托管中", "託管中"),
                    pal.accent,
                    pal.accent,
                ),
                BotManagedSessionState::PausedByHuman => (
                    locale.tr("Paused by you", "已接管暂停", "已接管暫停"),
                    theme.warning,
                    theme.warning,
                ),
                BotManagedSessionState::Released => (
                    locale.tr("Released", "已释放", "已釋放"),
                    theme.fg_muted,
                    theme.fg_muted,
                ),
            };
            let origin_label = match managed.origin {
                BotManagedSessionOrigin::Created => {
                    locale.tr("Created by Bot", "Bot 新建", "Bot 新建")
                }
                BotManagedSessionOrigin::HandedOver => locale.tr("Handed over", "已移交", "已移交"),
            };

            let mut dot = view()
                .size(px(6.5))
                .flex_shrink_0()
                .rounded_full()
                .bg(dot_color);
            if managed.custody_state == BotManagedSessionState::Controlled
                && is_running
                && !crate::effective_reduce_motion()
            {
                dot = dot.animate_pulse();
            }

            let mut meta_parts = vec![
                managed.project_name.clone(),
                origin_label.to_string(),
                state_label.to_string(),
            ];
            if managed.workspace_mode == WorkspaceMode::VibexWorktree {
                meta_parts.push(
                    managed
                        .branch_name
                        .clone()
                        .unwrap_or_else(|| "worktree".to_string()),
                );
            }
            let meta_summary = meta_parts.join(" · ");

            let mut actions_row = view()
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap(px(4.0));
            match managed.custody_state {
                BotManagedSessionState::Controlled => {
                    let b_rel = bridge.clone();
                    let bid_rel = bot.id.clone();
                    let sid_rel = managed.session_id.clone();
                    actions_row = actions_row.child(pill_button(
                        locale.tr("Release", "释放托管", "釋放託管"),
                        None,
                        theme.surface_subtle,
                        theme.surface_hover,
                        theme.fg_secondary,
                        None,
                        move || {
                            b_rel.send(BotSpaceCommand::ReleaseManagedSession {
                                bot_id: bid_rel.clone(),
                                session_id: sid_rel.clone(),
                            })
                        },
                    ));
                }
                BotManagedSessionState::PausedByHuman => {
                    let b_res = bridge.clone();
                    let bid_res = bot.id.clone();
                    let sid_res = managed.session_id.clone();
                    let b_rel = bridge.clone();
                    let bid_rel = bot.id.clone();
                    let sid_rel = managed.session_id.clone();
                    actions_row = actions_row
                        .child(pill_button(
                            locale.tr("Resume", "恢复托管", "恢復託管"),
                            Some(icons::play()),
                            pal.soft_tint,
                            theme.surface_hover,
                            pal.accent,
                            None,
                            move || {
                                b_res.send(BotSpaceCommand::ResumeManagedSession {
                                    bot_id: bid_res.clone(),
                                    session_id: sid_res.clone(),
                                })
                            },
                        ))
                        .child(pill_button(
                            locale.tr("End", "结束托管", "結束託管"),
                            None,
                            theme.surface_subtle,
                            theme.surface_hover,
                            theme.fg_muted,
                            None,
                            move || {
                                b_rel.send(BotSpaceCommand::ReleaseManagedSession {
                                    bot_id: bid_rel.clone(),
                                    session_id: sid_rel.clone(),
                                })
                            },
                        ));
                }
                BotManagedSessionState::Released => {}
            }

            let mut row_wrap = view()
                .w_full()
                .px(px(6.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .gap(px(4.0))
                .hover(move |s| s.bg(theme.surface_hover))
                .child(
                    button()
                        .on_press(move || {
                            b_open.send(BotSpaceCommand::OpenWorkerSession(sid_open.clone()))
                        })
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .cursor_pointer()
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(2.0))
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(7.0))
                                        .child(dot)
                                        .child(
                                            text(managed.title.clone())
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.fg)
                                                .truncate(),
                                        ),
                                )
                                .child(
                                    text(meta_summary)
                                        .pl(px(13.5))
                                        .text_size(px(10.5))
                                        .text_color(state_color)
                                        .truncate(),
                                ),
                        )
                        .child(
                            svg(icons::chevron_right())
                                .size(px(12.5))
                                .flex_shrink_0()
                                .text_color(theme.fg_muted),
                        ),
                );

            if managed.custody_state != BotManagedSessionState::Released {
                row_wrap =
                    row_wrap.child(view().w_full().flex_row().justify_end().child(actions_row));
            }

            section = section.child(row_wrap);
        }

        if total_managed > 3 {
            let toggle_label = if managed_expanded {
                locale.tr("Show less", "收起", "收合").to_string()
            } else {
                locale.tr_fmt(
                    "Show all ({count})",
                    "展开全部（{count}）",
                    "展開全部（{count}）",
                    &[("count", total_managed.to_string())],
                )
            };
            section = section.child(expand_list_toggle_btn(toggle_label, theme, move || {
                sig.managed_expanded.set(!sig.managed_expanded.get())
            }));
        }
    }

    // 3. Active Remote Workers
    for deleg in active_remote_workers {
        let instance_label = deleg
            .instance_label
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&deleg.instance_id);
        let (status_label, dot_color, pulse) = match deleg.status {
            BotRemoteDelegationStatus::Dispatching => (
                locale.tr("Dispatching", "派发中", "派發中"),
                theme.fg_muted,
                true,
            ),
            BotRemoteDelegationStatus::Running => (
                locale.tr("Running", "运行中", "執行中"),
                theme.success,
                true,
            ),
            BotRemoteDelegationStatus::BlockedApproval => (
                locale.tr("Needs approval", "待审批", "待審批"),
                theme.warning,
                true,
            ),
            BotRemoteDelegationStatus::Disconnected => (
                locale.tr("Disconnected", "已断连", "已斷線"),
                theme.warning,
                false,
            ),
            BotRemoteDelegationStatus::Completed => (
                locale.tr("Completed", "已完成", "已完成"),
                theme.success,
                false,
            ),
            BotRemoteDelegationStatus::Failed => {
                (locale.tr("Failed", "失败", "失敗"), theme.danger, false)
            }
            BotRemoteDelegationStatus::Canceled => (
                locale.tr("Canceled", "已取消", "已取消"),
                theme.fg_muted,
                false,
            ),
        };
        let mut dot = view()
            .size(px(6.5))
            .flex_shrink_0()
            .rounded_full()
            .bg(dot_color);
        if pulse && !crate::effective_reduce_motion() {
            dot = dot.animate_pulse();
        }
        let title_text = deleg
            .title
            .clone()
            .unwrap_or_else(|| locale.tr("Remote task", "远程任务", "遠端任務").to_string());
        let subtitle = format!("@{instance_label} · {status_label}");

        let body_col = view()
            .flex_1()
            .min_w(px(0.0))
            .gap(px(2.0))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .child(dot)
                    .child(
                        text(title_text)
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg)
                            .truncate(),
                    ),
            )
            .child(
                text(subtitle)
                    .pl(px(13.5))
                    .text_size(px(10.5))
                    .text_color(theme.fg_muted)
                    .truncate(),
            );

        if let Some(remote_sid) = deleg.remote_session_id.clone() {
            let b_open = bridge.clone();
            let iid_open = deleg.instance_id.clone();
            section = section.child(
                button()
                    .on_press(move || {
                        b_open.send(BotSpaceCommand::OpenRemoteDelegation {
                            instance_id: iid_open.clone(),
                            remote_session_id: remote_sid.clone(),
                        })
                    })
                    .w_full()
                    .px(px(6.0))
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(body_col)
                    .child(
                        svg(icons::chevron_right())
                            .size(px(12.5))
                            .flex_shrink_0()
                            .text_color(theme.fg_muted),
                    ),
            );
        } else {
            section = section.child(
                view()
                    .w_full()
                    .px(px(6.0))
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .child(body_col),
            );
        }
    }

    Some(section)
}

/// Flat collapsible Routines & Look Around section in Activity tab.
fn render_routines_quick_section(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let look_enabled = bot.look_around.enabled;
    let form_open = sig.routine_form_open.get();
    let active_routine_count = snap
        .direct_routines
        .iter()
        .filter(|r| r.status == ScheduledTaskStatus::Active)
        .count();
    let total_routines = snap.direct_routines.len();
    let collapsed = sig.section_collapsed.get().contains("activity_routines");
    let open = !collapsed || form_open;

    let summary = if active_routine_count > 0 {
        Some(active_routine_count.to_string())
    } else if look_enabled {
        Some(
            locale
                .tr("Look Around on", "巡检已开启", "巡檢已開啟")
                .to_string(),
        )
    } else {
        None
    };

    let mut section = flat_section_box().child(flat_section_header(
        locale.tr("Routines", "例行任务", "例行任務"),
        summary,
        open,
        move || sig.toggle_section_collapsed("activity_routines"),
        Some(
            icon_btn(
                if form_open {
                    icons::x_mark()
                } else {
                    icons::plus()
                },
                22.0,
                12.0,
                theme.fg_muted,
                theme.surface_hover,
                None,
                move || {
                    let next = !sig.routine_form_open.get_untracked();
                    sig.routine_form_open.set(next);
                    if next {
                        sig.set_section_expanded("activity_routines");
                    }
                },
            )
            .into_element(),
        ),
        theme,
    ));

    if !open {
        return section;
    }

    // Compact Look Around row
    let b_look = bridge.clone();
    let bid_look = bot.id.clone();
    section = section.child(
        view()
            .w_full()
            .px(px(6.0))
            .py(px(5.0))
            .rounded(px(8.0))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .hover(move |s| s.bg(theme.surface_hover))
            .child(
                button()
                    .on_press(move || {
                        sig.route.set(BotInspectorRoute::SettingsSubpage(
                            BotSettingsPage::Automation,
                        ));
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .cursor_pointer()
                    .child(
                        svg(icons::eye())
                            .size(px(13.0))
                            .flex_shrink_0()
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        text(locale.tr("Look Around", "主动巡检", "主動巡檢"))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg)
                            .truncate(),
                    ),
            )
            .child(toggle_switch(
                look_enabled,
                theme.primary,
                theme,
                move || {
                    b_look.send(BotSpaceCommand::SetLookAround {
                        bot_id: bid_look.clone(),
                        enabled: !look_enabled,
                    })
                },
            )),
    );

    if form_open {
        let cur_title = sig.routine_title.get();
        let cur_prompt = sig.routine_prompt.get();
        let cur_preset = sig.routine_preset.get();
        let can_add = !cur_title.trim().is_empty() && !cur_prompt.trim().is_empty();

        let mut presets_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
        for p in BotRoutinePreset::ALL {
            presets_row = presets_row.child(choice_pill(
                p.label(locale),
                cur_preset == p,
                theme.fg,
                theme.surface_active,
                theme,
                move || sig.routine_preset.set(p),
            ));
        }

        let b_create = bridge.clone();
        let bid_create = bot.id.clone();
        let t_sub = cur_title.clone();
        let p_sub = cur_prompt.clone();

        section = section.child(
            view()
                .w_full()
                .p(px(10.0))
                .rounded(px(10.0))
                .bg(theme.surface_subtle)
                .border_1()
                .border_color(theme.border_subtle)
                .gap(px(8.0))
                .child(styled_input(
                    cur_title,
                    locale.tr(
                        "Routine name (e.g. Morning briefing)",
                        "任务名称（如：每日早报）",
                        "任務名稱（如：每日早報）",
                    ),
                    theme.fg,
                    theme,
                    false,
                    move |v| sig.routine_title.set(v),
                ))
                .child(styled_input(
                    cur_prompt,
                    locale.tr(
                        "What should this Bot do on each run?",
                        "每次运行时让 Bot 做什么？",
                        "每次執行時讓 Bot 做什麼？",
                    ),
                    theme.fg,
                    theme,
                    true,
                    move |v| sig.routine_prompt.set(v),
                ))
                .child(presets_row)
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .justify_end()
                        .child(gradient_button(
                            locale.tr("Create routine", "创建例行任务", "建立例行任務"),
                            None,
                            theme.primary,
                            theme.primary_hover,
                            theme.primary_fg,
                            !can_add,
                            move || {
                                b_create.send(BotSpaceCommand::CreateRoutine {
                                    bot_id: bid_create.clone(),
                                    title: t_sub.trim().to_string(),
                                    prompt: p_sub.trim().to_string(),
                                    preset: cur_preset,
                                });
                                sig.routine_title.set(String::new());
                                sig.routine_prompt.set(String::new());
                                sig.routine_form_open.set(false);
                            },
                        )),
                ),
        );
    }

    if total_routines == 0 && !form_open {
        section = section.child(
            view().px(px(6.0)).py(px(3.0)).child(
                text(locale.tr(
                    "No scheduled routines yet — add one here or ask in chat.",
                    "暂无定时任务，点右上角添加，或直接在对话里让 Bot 安排。",
                    "尚無定時任務，點右上角新增，或直接在對話裡讓 Bot 安排。",
                ))
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
            ),
        );
    } else {
        for r in &snap.direct_routines {
            let is_active = r.status == ScheduledTaskStatus::Active;
            let b_tog = bridge.clone();
            let b_del = bridge.clone();
            let bid_t = bot.id.clone();
            let bid_d = bot.id.clone();
            let tid_t = r.id.clone();
            let tid_d = r.id.clone();

            section = section.child(
                view()
                    .w_full()
                    .px(px(6.0))
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                svg(icons::clock())
                                    .size(px(13.0))
                                    .flex_shrink_0()
                                    .text_color(if is_active {
                                        theme.fg_muted
                                    } else {
                                        with_alpha(theme.fg_muted, 0.5)
                                    }),
                            )
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .gap(px(1.5))
                                    .child(
                                        text(r.title.clone())
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(if is_active {
                                                theme.fg
                                            } else {
                                                theme.fg_muted
                                            })
                                            .truncate(),
                                    )
                                    .child(
                                        text(format_schedule_label(&r.schedule, locale))
                                            .text_size(px(10.5))
                                            .text_color(theme.fg_muted)
                                            .truncate(),
                                    ),
                            ),
                    )
                    .child(
                        view()
                            .flex_shrink_0()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .child(toggle_switch(is_active, theme.primary, theme, move || {
                                b_tog.send(BotSpaceCommand::SetRoutinePaused {
                                    bot_id: bid_t.clone(),
                                    task_id: tid_t.clone(),
                                    paused: is_active,
                                })
                            }))
                            .child(icon_btn(
                                icons::trash(),
                                22.0,
                                12.0,
                                theme.fg_muted,
                                with_alpha(theme.danger, 0.14),
                                None,
                                move || {
                                    b_del.send(BotSpaceCommand::DeleteRoutine {
                                        bot_id: bid_d.clone(),
                                        task_id: tid_d.clone(),
                                    })
                                },
                            )),
                    ),
            );
        }
    }

    section
}

/// Flat collapsible Topics section in Activity tab.
#[allow(clippy::too_many_arguments)]
fn render_topics_quick_section(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    active_session_id: Option<&VibexSessionId>,
    home_sessions: &[BotHomeSessionSummary],
    pal: BotPalette,
    now_ms: i64,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let collapsed = sig.section_collapsed.get().contains("activity_topics");
    let open = !collapsed;
    let history_expanded = sig.history_expanded.get();
    let visible_limit = if history_expanded {
        home_sessions.len()
    } else {
        4
    };

    let b_new = bridge.clone();
    let bid_new = bot.id.clone();

    let mut section = flat_section_box().child(flat_section_header(
        locale.tr("Topics", "话题列表", "話題列表"),
        Some(home_sessions.len().to_string()),
        open,
        move || sig.toggle_section_collapsed("activity_topics"),
        Some(
            icon_btn(
                icons::message_plus(),
                22.0,
                12.0,
                theme.fg_muted,
                theme.surface_hover,
                None,
                move || {
                    b_new.send(BotSpaceCommand::CreateDirectTopic {
                        bot_id: bid_new.clone(),
                        title: None,
                    })
                },
            )
            .into_element(),
        ),
        theme,
    ));

    if !open {
        return section;
    }

    if home_sessions.is_empty() {
        section = section.child(
            view().px(px(6.0)).py(px(3.0)).child(
                text(locale.tr("No topics yet.", "暂无话题。", "暫無話題。"))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
            ),
        );
    } else {
        for summary in home_sessions.iter().take(visible_limit) {
            let is_current = active_session_id
                .as_ref()
                .is_some_and(|active| *active == &summary.session_id);
            let is_archived = summary.archived_at_ms.is_some();
            let primary_label = direct_topic_display_title(summary, &bot.name, locale);
            let (_, secondary_preview) = home_session_display_label(summary, &bot.name, locale);
            let ts_label = format_session_timestamp(summary.updated_at_ms, now_ms, locale);
            let msg_label = format_message_count(summary.message_count, locale);
            let meta_line = format!("{ts_label} · {msg_label}");

            let mut title_line = view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(
                    text(primary_label)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .font_weight(if is_current {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if is_archived {
                            theme.fg_muted
                        } else {
                            theme.fg
                        })
                        .truncate(),
                );
            if summary.is_home {
                title_line = title_line.child(
                    text(locale.tr("Main", "主话题", "主話題"))
                        .flex_shrink_0()
                        .text_size(px(10.0))
                        .text_color(theme.fg_muted),
                );
            } else if is_archived {
                title_line = title_line.child(
                    text(locale.tr("Archived", "已归档", "已封存"))
                        .flex_shrink_0()
                        .text_size(px(10.0))
                        .text_color(theme.fg_muted),
                );
            }

            let mut content_col = view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(1.5))
                .child(title_line);
            if let Some(preview) = secondary_preview {
                content_col = content_col.child(
                    text(preview)
                        .w_full()
                        .text_size(px(11.0))
                        .text_color(theme.fg_secondary)
                        .truncate(),
                );
            }
            content_col = content_col.child(
                text(meta_line)
                    .w_full()
                    .text_size(px(10.5))
                    .text_color(theme.fg_muted)
                    .truncate(),
            );

            let b_switch = bridge.clone();
            let bid_switch = bot.id.clone();
            let sid_switch = summary.session_id.clone();
            let row_bg = if is_current {
                pal.soft_tint
            } else {
                Hsla::transparent_black()
            };
            let row_hover = if is_current {
                pal.soft_tint
            } else {
                theme.surface_hover
            };
            let mut row_btn = button()
                .on_press(move || {
                    if !is_current {
                        b_switch.send(BotSpaceCommand::SelectBotTopic {
                            bot_id: bid_switch.clone(),
                            session_id: sid_switch.clone(),
                        });
                    }
                })
                .w_full()
                .min_w(px(0.0))
                .px(px(6.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .bg(row_bg)
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .transition_colors()
                .duration(120.0)
                .hover(move |s| s.bg(row_hover));
            if !is_current {
                row_btn = row_btn.cursor_pointer();
            }
            row_btn = row_btn
                .child(if is_current {
                    svg(icons::check())
                        .size(px(12.5))
                        .flex_shrink_0()
                        .text_color(pal.accent)
                        .into_element()
                } else {
                    svg(icons::message_circle())
                        .size(px(12.0))
                        .flex_shrink_0()
                        .text_color(theme.fg_muted)
                        .into_element()
                })
                .child(content_col);
            section = section.child(row_btn);
        }

        if home_sessions.len() > 4 {
            let toggle_label = if history_expanded {
                locale.tr("Show less", "收起", "收合").to_string()
            } else {
                locale.tr_fmt(
                    "Show all ({count})",
                    "展开全部（{count}）",
                    "展開全部（{count}）",
                    &[("count", home_sessions.len().to_string())],
                )
            };
            section = section.child(expand_list_toggle_btn(toggle_label, theme, move || {
                sig.history_expanded.set(!sig.history_expanded.get())
            }));
        }
    }

    section
}

fn render_today_digest_section(
    digest: &BotTodayDigest,
    status: &BotStatusSnapshot,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let today_open = sig.today_expanded.get();
    let bid_ref = status.bot.id.clone();
    let summary = format!(
        "{} {} · {} {}",
        digest.delivered.len(),
        locale.tr("done", "已交付", "已交付"),
        digest.blockers.len(),
        locale.tr("blocked", "待处理", "待處理")
    );

    let mut section = flat_section_box().child(flat_section_header(
        locale.tr("Today (24h)", "今日进展", "今日進展"),
        Some(summary),
        today_open,
        move || sig.today_expanded.set(!sig.today_expanded.get()),
        Some(
            icon_btn(
                icons::refresh_cw(),
                22.0,
                11.5,
                theme.fg_muted,
                theme.surface_hover,
                None,
                move || bridge.send(BotSpaceCommand::RefreshTodayDigest(bid_ref.clone())),
            )
            .into_element(),
        ),
        theme,
    ));

    if today_open {
        if digest.blockers.is_empty() && digest.delivered.is_empty() {
            section = section.child(
                view().px(px(6.0)).py(px(3.0)).child(
                    text(locale.tr(
                        "No deliveries or blockers recorded in the last 24 hours.",
                        "过去 24 小时暂无交付或阻塞记录。",
                        "過去 24 小時暫無交付或阻塞記錄。",
                    ))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted),
                ),
            );
        } else {
            for entry in digest
                .blockers
                .iter()
                .chain(digest.delivered.iter())
                .take(6)
            {
                let dot_color = if entry.is_blocker {
                    theme.warning
                } else {
                    theme.success
                };
                section = section.child(
                    view()
                        .w_full()
                        .px(px(6.0))
                        .py(px(5.0))
                        .rounded(px(8.0))
                        .flex_row()
                        .items_center()
                        .gap(px(7.0))
                        .hover(move |s| s.bg(theme.surface_hover))
                        .child(
                            view()
                                .size(px(6.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(dot_color),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(1.5))
                                .child(
                                    text(entry.title.clone())
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(
                                    text(entry.summary.clone())
                                        .text_size(px(10.5))
                                        .text_color(theme.fg_muted)
                                        .truncate(),
                                ),
                        ),
                );
            }
        }
    }

    section
}

// ---------------------------------------------------------------------------
// Follow-ups (`bot_items`) and Pending watches (`bot_waits`) flat sections
// ---------------------------------------------------------------------------

/// Returns the local timezone offset in minutes east of UTC at `now_ms`.
pub(crate) fn local_tz_offset_minutes_at(now_ms: i64) -> i32 {
    let local_dt = chrono::DateTime::from_timestamp_millis(now_ms)
        .map(|utc| utc.with_timezone(&chrono::Local))
        .unwrap_or_else(chrono::Local::now);
    local_dt.offset().local_minus_utc() / 60
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LocalizedSnoozePreset {
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) until_ms: i64,
}

fn localize_snooze_preset_label(key: &str, fallback: &str, locale: BotSpaceLocale) -> String {
    vibex_ui::bot::bot_snooze_preset_label_for_locale(key, fallback, locale.shared())
}

/// Builds smart Snooze presets for an explicit timezone offset (minutes east of UTC)
/// with localized labels for deterministic rendering and unit testing.
pub(crate) fn build_localized_snooze_presets(
    now_ms: i64,
    tz_offset_minutes: i32,
    locale: BotSpaceLocale,
) -> Vec<LocalizedSnoozePreset> {
    build_smart_snooze_presets(now_ms, tz_offset_minutes)
        .into_iter()
        .map(|preset| LocalizedSnoozePreset {
            label: localize_snooze_preset_label(&preset.key, &preset.label, locale),
            key: preset.key,
            until_ms: preset.until_ms,
        })
        .collect()
}

/// Snooze quick buttons are only meaningful on items currently waiting on user input.
pub(crate) fn should_show_item_snooze_actions(status: BotItemStatus) -> bool {
    matches!(status, BotItemStatus::NeedsYou)
}

pub(crate) fn format_item_number_badge(number: u64) -> Option<String> {
    (number > 0).then(|| format!("#{number}"))
}

pub(crate) fn format_pr_ref_badge(number: u64) -> String {
    format!("PR #{number}")
}

fn item_number_chip(
    label: String,
    code_family: SharedString,
    theme: SpaceTheme,
) -> impl IntoElement {
    view()
        .px(px(4.5))
        .py(px(1.0))
        .rounded(px(4.0))
        .bg(theme.surface_subtle)
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(
            text(label)
                .font_family(code_family)
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted),
        )
}

pub(crate) fn build_item_number_index(
    status: &BotStatusSnapshot,
    digest: Option<&BotTodayDigest>,
) -> HashMap<BotItemId, u64> {
    let mut index = HashMap::new();
    for item in &status.open_items {
        if item.number > 0 {
            index.insert(item.id.clone(), item.number);
        }
    }
    for entry in &status.needs_you {
        if let (Some(id), Some(number)) = (&entry.item_id, entry.item_number)
            && number > 0
        {
            index.entry(id.clone()).or_insert(number);
        }
    }
    if let Some(digest) = digest {
        for entry in digest.blockers.iter().chain(digest.delivered.iter()) {
            if let (Some(id), Some(number)) = (&entry.item_id, entry.item_number)
                && number > 0
            {
                index.entry(id.clone()).or_insert(number);
            }
        }
    }
    index
}

fn resolve_wait_topic_label(
    session_id: &VibexSessionId,
    home_session_id: Option<&VibexSessionId>,
    topics: &[BotHomeSessionSummary],
    bot_name: &str,
    locale: BotSpaceLocale,
) -> String {
    if let Some(summary) = topics.iter().find(|topic| &topic.session_id == session_id) {
        return direct_topic_display_title(summary, bot_name, locale);
    }
    if home_session_id.is_some_and(|home| home == session_id) {
        return locale.tr("Main", "主话题", "主話題").to_string();
    }
    locale.tr("Topic", "话题", "話題").to_string()
}

pub(crate) fn format_wait_due_label_with_offset(
    due_at_ms: i64,
    now_ms: i64,
    tz_offset_minutes: i32,
    locale: BotSpaceLocale,
) -> String {
    use chrono::{Datelike as _, Duration, FixedOffset, TimeZone as _, Utc};

    let delta_ms = due_at_ms.saturating_sub(now_ms);
    if delta_ms <= 0 {
        return locale.tr("Due now", "即将触发", "即將觸發").to_string();
    }
    if delta_ms < 60_000 {
        return locale.tr("In <1m", "1 分钟内", "1 分鐘內").to_string();
    }

    let clamped_offset_secs = tz_offset_minutes.clamp(-14 * 60, 14 * 60) * 60;
    let offset = FixedOffset::east_opt(clamped_offset_secs)
        .unwrap_or_else(|| FixedOffset::east_opt(0).expect("UTC offset valid"));
    let due_local = Utc
        .timestamp_millis_opt(due_at_ms)
        .single()
        .map(|dt| dt.with_timezone(&offset));
    let now_local = Utc
        .timestamp_millis_opt(now_ms)
        .single()
        .map(|dt| dt.with_timezone(&offset));
    let time_hm = due_local
        .map(|dt| dt.format("%H:%M").to_string())
        .unwrap_or_else(|| "--:--".to_string());

    if delta_ms < 3_600_000 {
        let minutes = (delta_ms / 60_000).max(1);
        return locale.tr_fmt(
            "In {minutes}m · {time}",
            "{minutes} 分钟后 · {time}",
            "{minutes} 分鐘後 · {time}",
            &[("minutes", minutes.to_string()), ("time", time_hm)],
        );
    }

    if delta_ms < 86_400_000 {
        let hours = delta_ms / 3_600_000;
        let rem_minutes = (delta_ms % 3_600_000) / 60_000;
        if rem_minutes == 0 {
            return locale.tr_fmt(
                "In {hours}h · {time}",
                "{hours} 小时后 · {time}",
                "{hours} 小時後 · {time}",
                &[("hours", hours.to_string()), ("time", time_hm)],
            );
        }
        return locale.tr_fmt(
            "In {hours}h {minutes}m · {time}",
            "{hours} 小时 {minutes} 分后 · {time}",
            "{hours} 小時 {minutes} 分後 · {time}",
            &[
                ("hours", hours.to_string()),
                ("minutes", rem_minutes.to_string()),
                ("time", time_hm),
            ],
        );
    }

    if let (Some(due_dt), Some(now_dt)) = (due_local, now_local) {
        let due_date = due_dt.date_naive();
        let now_date = now_dt.date_naive();
        if due_date == now_date + Duration::days(1) {
            return locale.tr_fmt(
                "Tomorrow {time}",
                "明天 {time}",
                "明天 {time}",
                &[("time", time_hm)],
            );
        }
        if due_date.year() == now_date.year() {
            return due_dt.format("%m-%d %H:%M").to_string();
        }
        return due_dt.format("%Y-%m-%d %H:%M").to_string();
    }

    time_hm
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BotWaitDisplayRow {
    pub(crate) wait_id: BotWaitId,
    pub(crate) session_id: VibexSessionId,
    pub(crate) kind: BotWaitKind,
    pub(crate) prompt: String,
    pub(crate) due_label: String,
    pub(crate) is_due_now: bool,
    pub(crate) topic_label: String,
    pub(crate) is_current_topic: bool,
    pub(crate) can_jump_to_topic: bool,
    pub(crate) linked_item_number: Option<u64>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_wait_display_rows(
    waits: &[BotWait],
    active_session_id: Option<&VibexSessionId>,
    home_session_id: Option<&VibexSessionId>,
    topics: &[BotHomeSessionSummary],
    bot_name: &str,
    item_numbers: &HashMap<BotItemId, u64>,
    now_ms: i64,
    tz_offset_minutes: i32,
    locale: BotSpaceLocale,
) -> Vec<BotWaitDisplayRow> {
    let mut ordered: Vec<&BotWait> = waits.iter().collect();
    ordered.sort_by(|a, b| {
        let a_current = active_session_id.is_some_and(|sid| sid == &a.session_id);
        let b_current = active_session_id.is_some_and(|sid| sid == &b.session_id);
        b_current
            .cmp(&a_current)
            .then_with(|| a.due_at_ms.cmp(&b.due_at_ms))
            .then_with(|| a.created_at_ms.cmp(&b.created_at_ms))
            .then_with(|| a.id.as_str().cmp(b.id.as_str()))
    });

    ordered
        .into_iter()
        .map(|wait| {
            let is_current_topic = active_session_id.is_some_and(|sid| sid == &wait.session_id);
            let is_navigable_topic = home_session_id == Some(&wait.session_id)
                || topics
                    .iter()
                    .any(|topic| topic.session_id == wait.session_id);
            let can_jump_to_topic = !is_current_topic && is_navigable_topic;
            let topic_label = resolve_wait_topic_label(
                &wait.session_id,
                home_session_id,
                topics,
                bot_name,
                locale,
            );
            let linked_item_number = wait
                .item_id
                .as_ref()
                .and_then(|id| item_numbers.get(id).copied());
            let due_label = format_wait_due_label_with_offset(
                wait.due_at_ms,
                now_ms,
                tz_offset_minutes,
                locale,
            );
            BotWaitDisplayRow {
                wait_id: wait.id.clone(),
                session_id: wait.session_id.clone(),
                kind: wait.kind,
                prompt: wait.prompt.clone(),
                due_label,
                is_due_now: wait.due_at_ms <= now_ms,
                topic_label,
                is_current_topic,
                can_jump_to_topic,
                linked_item_number,
            }
        })
        .collect()
}

/// Renders the flat Follow-ups (`bot_items`) section. Returns `None` when empty.
#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_bot_items_card(
    status: &BotStatusSnapshot,
    code_family: &SharedString,
    theme: SpaceTheme,
    bridge: &Arc<BotSpaceBridge>,
    locale: BotSpaceLocale,
    now_ms: i64,
    tz_offset_minutes: i32,
    recompute_snooze_on_press: bool,
) -> Option<View> {
    render_bot_items_card_with_limit(
        status,
        code_family,
        theme,
        bridge,
        locale,
        now_ms,
        tz_offset_minutes,
        recompute_snooze_on_press,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_bot_items_card_with_limit(
    status: &BotStatusSnapshot,
    code_family: &SharedString,
    theme: SpaceTheme,
    bridge: &Arc<BotSpaceBridge>,
    locale: BotSpaceLocale,
    now_ms: i64,
    tz_offset_minutes: i32,
    recompute_snooze_on_press: bool,
    display_limit: Option<usize>,
    on_toggle_expand: Option<Rc<dyn Fn()>>,
) -> Option<View> {
    if status.open_items.is_empty() {
        return None;
    }

    let bot_id = &status.bot.id;
    let partitioned = partition_bot_items(&status.open_items, BotItemFilter::All, now_ms);
    let snooze_presets = build_localized_snooze_presets(now_ms, tz_offset_minutes, locale);
    let total_count = status.open_items.len();
    let needs_you_count = status
        .open_items
        .iter()
        .filter(|item| item.status == BotItemStatus::NeedsYou)
        .count();

    let trailing_badges = if needs_you_count > 0 {
        Some(
            badge_pill(
                locale.tr_fmt(
                    "{count} need you",
                    "{count} 待确认",
                    "{count} 待確認",
                    &[("count", needs_you_count.to_string())],
                ),
                with_alpha(theme.warning, 0.14),
                theme.warning,
            )
            .into_element(),
        )
    } else {
        None
    };

    let mut section = flat_section_box().child(flat_section_static_header(
        locale.tr("Follow-ups", "跟进事项", "跟進事項"),
        Some(total_count.to_string()),
        trailing_badges,
        theme,
    ));

    let ordered_items: Vec<_> = partitioned
        .active
        .into_iter()
        .chain(partitioned.stale)
        .collect();
    let max_items = display_limit.unwrap_or(8).min(ordered_items.len());
    for item in ordered_items.iter().take(max_items) {
        let stale = is_item_stale(item, now_ms);
        let snoozed = item.snoozed_until_ms.is_some_and(|until| until > now_ms);
        let (status_label, status_bg, status_fg) = match item.status {
            BotItemStatus::NeedsYou => (
                locale.tr("Needs you", "待确认", "待確認"),
                with_alpha(theme.warning, 0.15),
                theme.warning,
            ),
            BotItemStatus::Working => (
                locale.tr("Working", "进行中", "進行中"),
                with_alpha(theme.primary, 0.11),
                theme.primary,
            ),
            BotItemStatus::Waiting => (
                locale.tr("Waiting", "等待中", "等待中"),
                theme.surface_subtle,
                theme.fg_secondary,
            ),
            BotItemStatus::Planned => (
                locale.tr("Planned", "已计划", "已規劃"),
                theme.surface_subtle,
                theme.fg_secondary,
            ),
            BotItemStatus::Done => (
                locale.tr("Done", "已完成", "已完成"),
                with_alpha(theme.success, 0.14),
                theme.success,
            ),
            BotItemStatus::Canceled => (
                locale.tr("Canceled", "已取消", "已取消"),
                theme.surface_subtle,
                theme.fg_muted,
            ),
        };

        let mut title_row = view().w_full().flex_row().items_center().gap(px(5.0));
        if let Some(num_label) = format_item_number_badge(item.number) {
            title_row = title_row.child(item_number_chip(num_label, code_family.clone(), theme));
        }
        title_row = title_row.child(
            text(item.title.clone())
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg)
                .truncate(),
        );

        let b_done = bridge.clone();
        let bid_done = bot_id.clone();
        let iid_done = item.id.clone();
        let b_cancel = bridge.clone();
        let bid_cancel = bot_id.clone();
        let iid_cancel = item.id.clone();

        let mut meta_badges = view()
            .flex_1()
            .min_w(px(0.0))
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(4.0))
            .child(badge_pill(status_label, status_bg, status_fg));
        for pr in item
            .linked_pr_refs
            .iter()
            .filter(|pr| pr.number > 0)
            .take(3)
        {
            let pr_label = format_pr_ref_badge(pr.number);
            if let Some(url) = pr
                .url
                .as_deref()
                .map(str::trim)
                .filter(|u| {
                    !u.is_empty()
                        && matches!(
                            vibex_ui::markdown::markdown_link_kind(u),
                            vibex_ui::markdown::MarkdownLinkKind::Web
                        )
                })
                .map(ToOwned::to_owned)
            {
                let b_pr = bridge.clone();
                meta_badges = meta_badges.child(
                    button()
                        .on_press(move || {
                            b_pr.send(BotSpaceCommand::OpenExternalUrl(url.clone()));
                        })
                        .px(px(6.5))
                        .py(px(1.5))
                        .rounded_full()
                        .bg(with_alpha(theme.primary, 0.11))
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .transition_colors()
                        .duration(120.0)
                        .hover(move |s| s.bg(with_alpha(theme.primary, 0.20)))
                        .child(
                            text(pr_label)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.primary),
                        ),
                );
            } else {
                meta_badges = meta_badges.child(badge_pill(
                    pr_label,
                    with_alpha(theme.primary, 0.11),
                    theme.primary,
                ));
            }
        }
        if stale {
            meta_badges = meta_badges.child(badge_pill(
                locale.tr("Stale >5d", "已滞留 >5天", "已滯留 >5天"),
                with_alpha(theme.warning, 0.15),
                theme.warning,
            ));
        }
        if snoozed {
            meta_badges = meta_badges.child(badge_pill(
                locale.tr("Snoozed", "已延后", "已延後"),
                theme.surface_subtle,
                theme.fg_muted,
            ));
        }

        let compact_actions = view()
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .gap(px(3.0))
            .child(icon_btn(
                icons::check(),
                22.0,
                12.0,
                theme.success,
                with_alpha(theme.success, 0.16),
                None,
                move || {
                    b_done.send(BotSpaceCommand::UpdateItemStatus {
                        bot_id: bid_done.clone(),
                        item_id: iid_done.clone(),
                        status: BotItemStatus::Done,
                    })
                },
            ))
            .child(icon_btn(
                icons::x_mark(),
                22.0,
                11.5,
                theme.fg_muted,
                with_alpha(theme.danger, 0.14),
                None,
                move || {
                    b_cancel.send(BotSpaceCommand::UpdateItemStatus {
                        bot_id: bid_cancel.clone(),
                        item_id: iid_cancel.clone(),
                        status: BotItemStatus::Canceled,
                    })
                },
            ));

        let meta_and_actions = view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(meta_badges)
            .child(compact_actions);

        let mut row_box = view()
            .w_full()
            .px(px(6.0))
            .py(px(6.5))
            .rounded(px(8.0))
            .gap(px(5.0))
            .hover(move |s| s.bg(theme.surface_hover))
            .child(title_row)
            .child(meta_and_actions);

        if should_show_item_snooze_actions(item.status) && !snooze_presets.is_empty() {
            let mut snooze_row = view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(4.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(3.0))
                        .pr(px(2.0))
                        .child(
                            svg(icons::clock())
                                .size(px(10.5))
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            text(locale.tr("Snooze", "稍后提醒", "稍後提醒"))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_muted),
                        ),
                );
            for preset in snooze_presets.iter().take(2) {
                let b_snz = bridge.clone();
                let bid_snz = bot_id.clone();
                let iid_snz = item.id.clone();
                let preset_key = preset.key.clone();
                let until_ms = preset.until_ms;
                snooze_row = snooze_row.child(pill_button(
                    preset.label.clone(),
                    None,
                    theme.surface_subtle,
                    theme.surface_hover,
                    theme.fg_secondary,
                    None,
                    move || {
                        let effective_until_ms = if recompute_snooze_on_press {
                            let press_now_ms = unix_timestamp_ms();
                            let press_tz = local_tz_offset_minutes_at(press_now_ms);
                            build_smart_snooze_presets(press_now_ms, press_tz)
                                .into_iter()
                                .find(|p| p.key == preset_key)
                                .map(|p| p.until_ms)
                                .unwrap_or_else(|| until_ms.max(press_now_ms + 3 * 3_600_000))
                        } else {
                            until_ms
                        };
                        b_snz.send(BotSpaceCommand::SnoozeItem {
                            bot_id: bid_snz.clone(),
                            item_id: iid_snz.clone(),
                            until_ms: effective_until_ms,
                        })
                    },
                ));
            }
            row_box = row_box.child(snooze_row);
        }

        section = section.child(row_box);
    }

    if let Some(on_toggle) = on_toggle_expand
        && ordered_items.len() > 3
    {
        let is_collapsed = display_limit.is_some_and(|limit| ordered_items.len() > limit);
        let toggle_label = if is_collapsed {
            locale.tr_fmt(
                "Show all ({count})",
                "展开全部（{count}）",
                "展開全部（{count}）",
                &[("count", ordered_items.len().to_string())],
            )
        } else {
            locale.tr("Show less", "收起", "收合").to_string()
        };
        section = section.child(expand_list_toggle_btn(toggle_label, theme, move || {
            on_toggle()
        }));
    }

    Some(section)
}

/// Renders the flat Pending watches (`bot_waits`) section. Returns `None` when empty.
#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_bot_waits_card(
    status: &BotStatusSnapshot,
    active_session_id: Option<&VibexSessionId>,
    home_sessions: &[BotHomeSessionSummary],
    digest: Option<&BotTodayDigest>,
    code_family: &SharedString,
    pal: BotPalette,
    theme: SpaceTheme,
    bridge: &Arc<BotSpaceBridge>,
    locale: BotSpaceLocale,
    now_ms: i64,
    tz_offset_minutes: i32,
) -> Option<View> {
    render_bot_waits_card_with_limit(
        status,
        active_session_id,
        home_sessions,
        digest,
        code_family,
        pal,
        theme,
        bridge,
        locale,
        now_ms,
        tz_offset_minutes,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_bot_waits_card_with_limit(
    status: &BotStatusSnapshot,
    active_session_id: Option<&VibexSessionId>,
    home_sessions: &[BotHomeSessionSummary],
    digest: Option<&BotTodayDigest>,
    code_family: &SharedString,
    pal: BotPalette,
    theme: SpaceTheme,
    bridge: &Arc<BotSpaceBridge>,
    locale: BotSpaceLocale,
    now_ms: i64,
    tz_offset_minutes: i32,
    display_limit: Option<usize>,
    on_toggle_expand: Option<Rc<dyn Fn()>>,
) -> Option<View> {
    if status.pending_waits.is_empty() {
        return None;
    }

    let bot_id = &status.bot.id;
    let item_numbers = build_item_number_index(status, digest);
    let rows = build_wait_display_rows(
        &status.pending_waits,
        active_session_id,
        status.bot.home_session_id.as_ref(),
        home_sessions,
        &status.bot.name,
        &item_numbers,
        now_ms,
        tz_offset_minutes,
        locale,
    );
    let total_waits = rows.len();
    let max_waits = display_limit.unwrap_or(6).min(total_waits);

    let mut section = flat_section_box().child(flat_section_static_header(
        locale.tr("Pending watches", "挂起监听", "掛起監聽"),
        Some(status.pending_waits.len().to_string()),
        None,
        theme,
    ));

    for row in rows.into_iter().take(max_waits) {
        let kind_label = match row.kind {
            BotWaitKind::CheckBack => locale.tr("Check back", "定时回查", "定時回查"),
            BotWaitKind::WatchPr => locale.tr("PR watch", "PR 监听", "PR 監聽"),
            BotWaitKind::QuotaResume => locale.tr("Quota resume", "配额恢复", "配額恢復"),
        };

        let mut meta_badges = view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(4.0))
            .child(badge_pill(
                kind_label,
                with_alpha(theme.primary, 0.11),
                theme.primary,
            ));

        if let Some(item_num) = row.linked_item_number.and_then(format_item_number_badge) {
            meta_badges = meta_badges.child(item_number_chip(item_num, code_family.clone(), theme));
        }

        if row.is_current_topic {
            meta_badges = meta_badges.child(
                view()
                    .max_w(px(140.0))
                    .overflow_hidden()
                    .px(px(6.5))
                    .py(px(1.5))
                    .rounded_full()
                    .bg(pal.soft_tint)
                    .flex_row()
                    .items_center()
                    .gap(px(3.5))
                    .child(
                        svg(icons::message_circle())
                            .size(px(10.0))
                            .flex_shrink_0()
                            .text_color(pal.accent),
                    )
                    .child(
                        text(row.topic_label)
                            .min_w(px(0.0))
                            .flex_shrink(1.0)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(pal.accent)
                            .truncate(),
                    ),
            );
        } else if row.can_jump_to_topic {
            let b_topic = bridge.clone();
            let bid_topic = bot_id.clone();
            let sid_topic = row.session_id.clone();
            meta_badges = meta_badges.child(
                button()
                    .on_press(move || {
                        b_topic.send(BotSpaceCommand::SelectBotTopic {
                            bot_id: bid_topic.clone(),
                            session_id: sid_topic.clone(),
                        });
                    })
                    .max_w(px(140.0))
                    .overflow_hidden()
                    .px(px(6.5))
                    .py(px(1.5))
                    .rounded_full()
                    .bg(theme.surface_subtle)
                    .flex_row()
                    .items_center()
                    .gap(px(3.5))
                    .cursor_pointer()
                    .transition_colors()
                    .duration(120.0)
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        svg(icons::message_circle())
                            .size(px(10.0))
                            .flex_shrink_0()
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        text(row.topic_label)
                            .min_w(px(0.0))
                            .flex_shrink(1.0)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_secondary)
                            .truncate(),
                    ),
            );
        } else {
            meta_badges = meta_badges.child(
                view()
                    .max_w(px(140.0))
                    .overflow_hidden()
                    .px(px(6.5))
                    .py(px(1.5))
                    .rounded_full()
                    .bg(theme.surface_subtle)
                    .flex_row()
                    .items_center()
                    .gap(px(3.5))
                    .child(
                        svg(icons::message_circle())
                            .size(px(10.0))
                            .flex_shrink_0()
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        text(row.topic_label)
                            .min_w(px(0.0))
                            .flex_shrink(1.0)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted)
                            .truncate(),
                    ),
            );
        }

        let due_color = if row.is_due_now {
            theme.warning
        } else {
            theme.fg_muted
        };
        let due_row = view()
            .w_full()
            .min_w(px(0.0))
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(
                svg(icons::clock())
                    .size(px(10.5))
                    .flex_shrink_0()
                    .text_color(due_color),
            )
            .child(
                text(row.due_label)
                    .min_w(px(0.0))
                    .flex_shrink(1.0)
                    .text_size(px(10.5))
                    .text_color(due_color)
                    .truncate(),
            );

        let b_cw = bridge.clone();
        let bid_cw = bot_id.clone();
        let wid_cw = row.wait_id.clone();

        section = section.child(
            view()
                .w_full()
                .px(px(6.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .flex_row()
                .items_start()
                .justify_between()
                .gap(px(6.0))
                .hover(move |s| s.bg(theme.surface_hover))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(3.5))
                        .child(meta_badges)
                        .child(
                            text(row.prompt)
                                .text_size(px(11.5))
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(due_row),
                )
                .child(icon_btn(
                    icons::x_mark(),
                    22.0,
                    12.0,
                    theme.fg_muted,
                    with_alpha(theme.danger, 0.14),
                    None,
                    move || {
                        b_cw.send(BotSpaceCommand::CancelWait {
                            bot_id: bid_cw.clone(),
                            wait_id: wid_cw.clone(),
                        })
                    },
                )),
        );
    }

    if let Some(on_toggle) = on_toggle_expand
        && total_waits > 3
    {
        let is_collapsed = display_limit.is_some_and(|limit| total_waits > limit);
        let toggle_label = if is_collapsed {
            locale.tr_fmt(
                "Show all ({count})",
                "展开全部（{count}）",
                "展開全部（{count}）",
                &[("count", total_waits.to_string())],
            )
        } else {
            locale.tr("Show less", "收起", "收合").to_string()
        };
        section = section.child(expand_list_toggle_btn(toggle_label, theme, move || {
            on_toggle()
        }));
    }

    Some(section)
}
