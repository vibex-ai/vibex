//! Work-mode `Activity` tab (`Follow-ups`, `Active Work`, `Pending watches`,
//! `Up Next`, `Routines`, `Topics`, and `Today (24h)`) rendered with flat
//! borderless sections.

use std::{collections::HashMap, rc::Rc, sync::Arc};

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_bot::build_smart_snooze_presets;
use vibex_core::{
    BotHomeSessionSummary, BotItemId, BotManagedSessionOrigin, BotManagedSessionState,
    BotRemoteDelegationKind, BotRemoteDelegationStatus, BotStatusSnapshot, BotSuggestionStatus,
    BotTodayDigest, BotWait, BotWaitId, BotWaitKind, ScheduledTask, ScheduledTaskBotRoutineMode,
    ScheduledTaskRun, ScheduledTaskRunStatus, ScheduledTaskStatus, ScheduledTaskTarget,
    VibexSessionId, WorkspaceMode, unix_timestamp_ms,
};

use crate::{
    bridge::{
        BotRoutinePreset, BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot,
        PrefillComposerRequest,
    },
    controls::{
        badge_pill, choice_pill, direct_topic_display_title, format_message_count,
        format_schedule_label, format_session_timestamp, format_short_relative_time,
        gradient_button, home_session_display_label, icon_btn, pill_button, toggle_switch,
    },
    icons,
    inline_token::render_compact_bot_markdown,
    theme::{BotPalette, SpaceTheme, bot_palette, with_alpha},
};

use super::{
    BotInspectorRoute, BotInspectorSignals, BotSettingsPage,
    primitives::{
        card_box, card_section_header, card_section_static_header, expand_list_toggle_btn,
        styled_input,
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

    let items_section = super::items::render_bot_items_section(
        snap,
        status,
        &code_family,
        pal,
        theme,
        &bridge,
        sig,
        now_ms,
        local_tz_offset_minutes,
        true,
    );

    let active_work_section =
        render_active_work_section(snap, status, pal, theme, bridge.clone(), sig);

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

    // Unified Automation & Watches section (Look Around + Routines + Pending Watches)
    sections.push(
        render_automation_and_watches_section(
            snap,
            status,
            active_session_id.as_ref(),
            home_sessions,
            &code_family,
            pal,
            now_ms,
            local_tz_offset_minutes,
            theme,
            bridge.clone(),
            sig,
        )
        .into_element(),
    );

    if !listed_suggestions.is_empty() {
        let mut sugg_sec = card_box(theme).child(card_section_static_header(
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

    if sections.len() <= 1
        && snap.direct_routines.is_empty()
        && status.pending_waits.is_empty()
        && !bot.look_around.enabled
    {
        sections.insert(
            0,
            card_box(theme)
                .gap(px(5.0))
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
                            text(locale.tr(
                                "All clear",
                                "当前暂无待处理事项",
                                "目前暫無待處理事項",
                            ))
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

    // Isolated Colleague Visits drawer (`来访记录`) — strictly separated from main chat history
    if !snap.peer_inbound_collaborations.is_empty() {
        sections.push(
            render_colleague_visits_section(snap, now_ms, locale, theme, bridge.clone(), sig)
                .into_element(),
        );
    }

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

    let mut col = view().w_full().p(px(14.0)).gap(px(12.0));
    for sec in sections {
        col = col.child(sec);
    }
    col
}

/// Renders the dedicated collapsible `来访记录` (`Colleague Visits`) audit drawer
/// inside the Bot Right Inspector Activity tab so external colleague `PeerConsult`
/// interactions remain cleanly separated from the Bot's main chat history.
fn render_colleague_visits_section(
    snap: &BotSpaceSnapshot,
    now_ms: i64,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let collapsed = sig.section_collapsed.get().contains("colleague_visits");
    let expanded_ids = sig.expanded_visit_ids.get();
    let count = snap.peer_inbound_collaborations.len();
    let header_title = locale.tr_fmt(
        "Bot Link Visits ({count})",
        "来访记录（{count}）",
        "來訪紀錄（{count}）",
        &[("count", count.to_string())],
    );

    let mut sec = card_box(theme).gap(px(8.0)).child(
        button()
            .on_press(move || sig.toggle_section_collapsed("colleague_visits"))
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        svg(icons::link_chain())
                            .size(px(12.5))
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        text(header_title)
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                    ),
            )
            .child(
                svg(if collapsed {
                    icons::chevron_right()
                } else {
                    icons::chevron_down()
                })
                .size(px(12.0))
                .text_color(theme.fg_muted),
            ),
    );

    if !collapsed {
        let mut visits: Vec<&vibex_core::BotPeerInboundCollaborationRecord> =
            snap.peer_inbound_collaborations.iter().collect();
        visits.sort_by_key(|v| std::cmp::Reverse(v.updated_at_ms));
        for visit in visits.into_iter().take(12) {
            let (status_lbl, tone) =
                crate::colleague_link::inbound_visit_status_label(visit.phase, locale);
            let (bg, fg) = crate::colleague_link::phase_tone_colors(tone, theme);
            let peer_name = snap
                .peer_instances
                .iter()
                .find(|p| p.instance_id == visit.origin_instance_id)
                .and_then(|p| crate::colleague_link::readable_peer_label(Some(&p.display_name)))
                .or_else(|| {
                    let dev_id = visit.origin_instance_id.strip_prefix("peer:device:")?;
                    snap.inbound_peer_links
                        .iter()
                        .find(|l| l.device_id.as_str() == dev_id)
                        .and_then(|l| {
                            crate::colleague_link::readable_peer_label(Some(&l.display_name))
                        })
                })
                .or_else(|| {
                    crate::colleague_link::readable_peer_label(Some(&visit.origin_instance_id))
                })
                .or_else(|| {
                    crate::colleague_link::readable_peer_label(Some(&visit.origin_bot_name))
                })
                .unwrap_or_else(|| locale.tr("Peer Bot", "互联 Bot", "互聯 Bot").to_string());
            let visit_title = crate::colleague_link::sanitize_peer_needs_you_text(&visit.title);
            let rel_time = format_short_relative_time(visit.updated_at_ms, now_ms, locale);
            let is_open = expanded_ids.contains(&visit.id);
            let vid_toggle = visit.id.clone();

            let mut row = view()
                .w_full()
                .p(px(8.0))
                .rounded(px(9.0))
                .bg(theme.surface_subtle)
                .gap(px(5.0))
                .child(
                    button()
                        .on_press(move || {
                            sig.expanded_visit_ids.update(|set| {
                                if !set.remove(&vid_toggle) {
                                    set.insert(vid_toggle.clone());
                                }
                            });
                        })
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(1.5))
                                .child(
                                    text(if visit_title.is_empty() {
                                        peer_name.clone()
                                    } else {
                                        visit_title
                                    })
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg)
                                    .truncate(),
                                )
                                .child(
                                    text(format!("{peer_name} · {rel_time}"))
                                        .text_size(px(10.5))
                                        .text_color(theme.fg_muted)
                                        .truncate(),
                                ),
                        )
                        .child(badge_pill(status_lbl, bg, fg)),
                );

            if is_open {
                let b_visit_q = bridge.clone();
                let b_visit_r = bridge.clone();
                let reply_text = visit
                    .final_reply
                    .clone()
                    .or_else(|| visit.draft_reply.clone())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let reply_prefix = if visit.final_reply.is_some() {
                    locale.tr("Sent reply", "已发回复", "已發回覆")
                } else {
                    locale.tr("Held draft", "待审草稿", "待審草稿")
                };
                let mut detail_col = view()
                    .w_full()
                    .pt(px(5.0))
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .gap(px(5.0))
                    .child(
                        view()
                            .w_full()
                            .gap(px(2.0))
                            .child(
                                text(locale.tr("Question", "来访提问", "來訪提問"))
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg_muted),
                            )
                            .child(render_compact_bot_markdown(
                                &visit.request_body,
                                11.5,
                                17.5,
                                theme.fg_secondary,
                                b_visit_q,
                            )),
                    );
                if let Some(reply_md) = reply_text {
                    detail_col = detail_col.child(
                        view()
                            .w_full()
                            .gap(px(2.0))
                            .child(
                                text(reply_prefix)
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg_muted),
                            )
                            .child(render_compact_bot_markdown(
                                &reply_md, 11.5, 17.5, theme.fg, b_visit_r,
                            )),
                    );
                }
                row = row.child(detail_col);
            }
            sec = sec.child(row);
        }
    }
    sec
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
    let mut section = card_box(theme).child(card_section_header(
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

/// Display priority for unified `Automation & Watches` rows:
/// Failed/Error > Running > Active / Due Soon > Paused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum AutomationRowPriority {
    Failed = 0,
    Running = 1,
    DueSoon = 2,
    Paused = 3,
}

/// Classifies a scheduled routine into its display priority bucket using its
/// latest run status and active/paused state.
pub(crate) fn classify_routine_priority(
    task: &ScheduledTask,
    latest_run: Option<&ScheduledTaskRun>,
) -> AutomationRowPriority {
    if let Some(run) = latest_run {
        match run.status {
            ScheduledTaskRunStatus::Failed => return AutomationRowPriority::Failed,
            ScheduledTaskRunStatus::Running => return AutomationRowPriority::Running,
            _ => {}
        }
    }
    if task.status == ScheduledTaskStatus::Active {
        AutomationRowPriority::DueSoon
    } else {
        AutomationRowPriority::Paused
    }
}

/// Returns true when a `ScheduledTask` is the system-managed Look Around routine.
pub(crate) fn is_look_around_task(task: &ScheduledTask) -> bool {
    matches!(
        task.target,
        ScheduledTaskTarget::BotRoutine {
            mode: ScheduledTaskBotRoutineMode::LookAround,
            ..
        }
    )
}

/// Sorts routines by `Failed > Running > Due soonest > Paused`.
pub(crate) fn sort_routines_for_display<'a>(
    routines: &'a [ScheduledTask],
    runs: &HashMap<vibex_core::ScheduledTaskId, ScheduledTaskRun>,
) -> Vec<&'a ScheduledTask> {
    let mut ordered: Vec<&'a ScheduledTask> = routines.iter().collect();
    ordered.sort_by(|a, b| {
        let pa = classify_routine_priority(a, runs.get(&a.id));
        let pb = classify_routine_priority(b, runs.get(&b.id));
        pa.cmp(&pb)
            .then_with(|| {
                a.next_run_at_ms
                    .unwrap_or(i64::MAX)
                    .cmp(&b.next_run_at_ms.unwrap_or(i64::MAX))
            })
            .then_with(|| {
                a.title
                    .to_ascii_lowercase()
                    .cmp(&b.title.to_ascii_lowercase())
            })
            .then_with(|| a.id.as_str().cmp(b.id.as_str()))
    });
    ordered
}

/// Unified flat collapsible `Automation & Watches` section merging Look Around,
/// scheduled Routines (with Run now & 2-step delete), and Pending Watches.
/// Failing routines stay visible even when the section is collapsed.
#[allow(clippy::too_many_arguments)]
fn render_automation_and_watches_section(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    active_session_id: Option<&VibexSessionId>,
    home_sessions: &[BotHomeSessionSummary],
    code_family: &SharedString,
    pal: BotPalette,
    now_ms: i64,
    tz_offset_minutes: i32,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let is_narrow = sig.is_narrow();
    let look_enabled = bot.look_around.enabled;
    let form_open = sig.routine_form_open.get();
    let add_menu_open = sig.routine_add_menu_open.get();

    let sorted_routines =
        sort_routines_for_display(&snap.direct_routines, &snap.direct_routine_runs);
    let has_look_around_task = sorted_routines.iter().any(|t| is_look_around_task(t));

    let failed_routines: Vec<&ScheduledTask> = sorted_routines
        .iter()
        .copied()
        .filter(|r| {
            classify_routine_priority(r, snap.direct_routine_runs.get(&r.id))
                == AutomationRowPriority::Failed
        })
        .collect();
    let active_routine_count = sorted_routines
        .iter()
        .filter(|r| r.status == ScheduledTaskStatus::Active)
        .count();
    let wait_count = status.pending_waits.len();
    let active_total =
        active_routine_count + wait_count + usize::from(look_enabled && !has_look_around_task);

    let collapsed = sig.section_collapsed.get().contains("activity_routines");
    let open = !collapsed || form_open || add_menu_open;

    let summary = if !failed_routines.is_empty() {
        Some(locale.tr_fmt(
            "{failed} failed · {active} active",
            "{failed} 异常 · {active} 运行中",
            "{failed} 異常 · {active} 啟用",
            &[
                ("failed", failed_routines.len().to_string()),
                ("active", active_total.to_string()),
            ],
        ))
    } else if active_total > 0 {
        Some(active_total.to_string())
    } else {
        None
    };

    let mut section = card_box(theme).child(card_section_header(
        locale.tr("Automation & Watches", "自动化与监听", "自動化與監聽"),
        summary,
        open,
        move || {
            sig.routine_add_menu_open.set(false);
            sig.toggle_section_collapsed("activity_routines");
        },
        Some(
            icon_btn(
                if form_open || add_menu_open {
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
                    if sig.routine_form_open.get_untracked() {
                        sig.routine_form_open.set(false);
                        sig.routine_add_menu_open.set(false);
                    } else {
                        let next = !sig.routine_add_menu_open.get_untracked();
                        sig.routine_add_menu_open.set(next);
                        if next {
                            sig.set_section_expanded("activity_routines");
                        }
                    }
                },
            )
            .into_element(),
        ),
        theme,
    ));

    // Even when collapsed, surface failed routines so broken automation never goes unnoticed.
    if !open {
        for failed_task in failed_routines {
            section = section.child(render_automation_routine_row(
                failed_task,
                snap.direct_routine_runs.get(&failed_task.id),
                &bot.id,
                now_ms,
                tz_offset_minutes,
                is_narrow,
                pal,
                locale,
                theme,
                bridge.clone(),
                sig,
            ));
        }
        return section;
    }

    // Dual-path `+` strip: Schedule in chat vs Quick add form
    if add_menu_open && !form_open {
        let b_chat = bridge.clone();
        let bid_chat = bot.id.clone();
        let starter_draft = locale
            .tr(
                "Help me set up a recurring task: ",
                "帮我设置一个定时任务：",
                "幫我設定一個定時任務：",
            )
            .to_string();
        section = section.child(
            view()
                .w_full()
                .p(px(6.0))
                .rounded(px(9.0))
                .bg(theme.surface_subtle)
                .border_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(5.0))
                .child(pill_button(
                    locale.tr("Schedule in chat", "在对话中安排", "在對話中安排"),
                    Some(icons::message_circle()),
                    theme.surface_card,
                    theme.surface_hover,
                    theme.primary,
                    Some(with_alpha(theme.primary, 0.25)),
                    move || {
                        sig.routine_add_menu_open.set(false);
                        b_chat.prefill_composer(PrefillComposerRequest {
                            bot_id: bid_chat.clone(),
                            draft: starter_draft.clone(),
                        });
                    },
                ))
                .child(pill_button(
                    locale.tr("Quick add form", "快速添加表单", "快速新增表單"),
                    Some(icons::plus()),
                    theme.surface_card,
                    theme.surface_hover,
                    theme.fg_secondary,
                    Some(theme.border_subtle),
                    move || {
                        sig.routine_add_menu_open.set(false);
                        sig.routine_form_open.set(true);
                    },
                )),
        );
    }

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

    // 1. Failed & Running routines first (strictly highest priority)
    for task in sorted_routines.iter().copied().filter(|t| {
        matches!(
            classify_routine_priority(t, snap.direct_routine_runs.get(&t.id)),
            AutomationRowPriority::Failed | AutomationRowPriority::Running
        )
    }) {
        section = section.child(render_automation_routine_row(
            task,
            snap.direct_routine_runs.get(&task.id),
            &bot.id,
            now_ms,
            tz_offset_minutes,
            is_narrow,
            pal,
            locale,
            theme,
            bridge.clone(),
            sig,
        ));
    }

    // 2. Pending Watches (PR watch / Check back / Quota resume)
    if !status.pending_waits.is_empty() {
        let item_numbers = build_item_number_index(status, snap.direct_today_digest.as_ref());
        let wait_rows = build_wait_display_rows(
            &status.pending_waits,
            active_session_id,
            bot.home_session_id.as_ref(),
            home_sessions,
            &bot.name,
            &item_numbers,
            now_ms,
            tz_offset_minutes,
            locale,
        );
        let waits_expanded = sig.waits_expanded.get();
        let max_waits = if waits_expanded {
            wait_rows.len()
        } else {
            3.min(wait_rows.len())
        };
        for row in wait_rows.iter().take(max_waits) {
            section = section.child(render_compact_wait_row(
                row,
                &bot.id,
                code_family,
                pal,
                is_narrow,
                locale,
                theme,
                bridge.clone(),
            ));
        }
        if wait_rows.len() > 3 {
            let total_w = wait_rows.len();
            let toggle_label = if waits_expanded {
                locale.tr("Show less", "收起", "收合").to_string()
            } else {
                locale.tr_fmt(
                    "Show all watches ({count})",
                    "展开全部监听（{count}）",
                    "展開全部監聽（{count}）",
                    &[("count", total_w.to_string())],
                )
            };
            section = section.child(expand_list_toggle_btn(toggle_label, theme, move || {
                sig.waits_expanded.set(!sig.waits_expanded.get())
            }));
        }
    }

    // 3. Active (DueSoon) & Paused routines
    for task in sorted_routines.iter().copied().filter(|t| {
        matches!(
            classify_routine_priority(t, snap.direct_routine_runs.get(&t.id)),
            AutomationRowPriority::DueSoon | AutomationRowPriority::Paused
        )
    }) {
        section = section.child(render_automation_routine_row(
            task,
            snap.direct_routine_runs.get(&task.id),
            &bot.id,
            now_ms,
            tz_offset_minutes,
            is_narrow,
            pal,
            locale,
            theme,
            bridge.clone(),
            sig,
        ));
    }

    // 3b. Phase 3 §4: Scheduled routine Cloud Assistant delegations & daily quota summary
    let since_24h = now_ms.saturating_sub(24 * 60 * 60 * 1000);
    let routine_grants: Vec<_> = snap
        .cloud_assistant_grants
        .iter()
        .filter(|g| g.source_bot_id == bot.id && g.allow_in_routines)
        .collect();
    let routine_handoffs: Vec<_> = snap
        .cloud_assistant_handoffs
        .iter()
        .filter(|h| {
            h.source_bot_id.as_ref() == Some(&bot.id)
                && h.source_origin == vibex_core::CloudAssistantHandoffOrigin::RoutineRun
        })
        .collect();
    if !routine_grants.is_empty() || !routine_handoffs.is_empty() {
        let used_today = routine_handoffs
            .iter()
            .filter(|h| {
                h.created_at_ms >= since_24h
                    && h.phase != vibex_core::CloudAssistantHandoffPhase::Declined
            })
            .count();
        let total_cap: u32 = routine_grants
            .iter()
            .map(|g| g.max_routine_runs_day.clamp(1, 20))
            .sum();
        let mut cloud_routine_box = view()
            .w_full()
            .p(px(8.0))
            .rounded(px(9.0))
            .bg(theme.surface_subtle)
            .border_1()
            .border_color(theme.border_subtle)
            .gap(px(5.0))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .child(svg(icons::cloud()).size(px(12.0)).text_color(theme.primary))
                            .child(
                                text(locale.tr(
                                    "Routine cloud handoffs",
                                    "定时任务云端委派",
                                    "定時任務雲端委派",
                                ))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg_secondary),
                            ),
                    )
                    .child(if total_cap > 0 {
                        text(locale.tr_fmt(
                            "Today: {used} / {cap}",
                            "今日：{used} / {cap}",
                            "今日：{used} / {cap}",
                            &[
                                ("used", used_today.to_string()),
                                ("cap", total_cap.to_string()),
                            ],
                        ))
                        .text_size(px(10.5))
                        .text_color(if used_today >= total_cap as usize {
                            theme.warning
                        } else {
                            theme.fg_muted
                        })
                    } else {
                        text(locale.tr_fmt(
                            "{count} total",
                            "共 {count} 次",
                            "共 {count} 次",
                            &[("count", routine_handoffs.len().to_string())],
                        ))
                        .text_size(px(10.5))
                        .text_color(theme.fg_muted)
                    }),
            );

        for handoff in routine_handoffs.iter().take(3) {
            let (phase_label, phase_color) = match handoff.phase {
                vibex_core::CloudAssistantHandoffPhase::Completed => {
                    (locale.tr("Completed", "已完成", "已完成"), theme.success)
                }
                vibex_core::CloudAssistantHandoffPhase::Running
                | vibex_core::CloudAssistantHandoffPhase::Dispatching => {
                    (locale.tr("Working", "处理中", "處理中"), theme.primary)
                }
                vibex_core::CloudAssistantHandoffPhase::AwaitingConsent
                | vibex_core::CloudAssistantHandoffPhase::AwaitingApproval => {
                    (locale.tr("Needs you", "待确认", "待確認"), theme.warning)
                }
                vibex_core::CloudAssistantHandoffPhase::Failed => {
                    (locale.tr("Failed", "失败", "失敗"), theme.danger)
                }
                _ => (locale.tr("Closed", "已结束", "已結束"), theme.fg_muted),
            };
            let summary_line = handoff
                .failure_message
                .as_deref()
                .or(handoff.result_summary.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let mut row = view()
                .w_full()
                .px(px(6.0))
                .py(px(4.5))
                .rounded(px(7.0))
                .bg(theme.surface_card)
                .gap(px(2.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            text(handoff.title.clone())
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(badge_pill(
                            phase_label,
                            with_alpha(phase_color, 0.14),
                            phase_color,
                        )),
                );
            if let Some(detail) = summary_line {
                row = row.child(
                    text(detail.to_string())
                        .text_size(px(10.5))
                        .text_color(if handoff.failure_message.is_some() {
                            theme.danger
                        } else {
                            theme.fg_muted
                        })
                        .truncate(),
                );
            }
            cloud_routine_box = cloud_routine_box.child(row);
        }

        section = section.child(cloud_routine_box);
    }

    // 4. Standalone Look Around toggle row if no LookAround ScheduledTask row exists yet
    if !has_look_around_task {
        let b_look = bridge;
        let bid_look = bot.id.clone();
        section = section.child(
            view()
                .w_full()
                .h(px(30.0))
                .px(px(6.0))
                .rounded(px(7.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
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
                        .child(svg(icons::eye()).size(px(12.5)).flex_shrink_0().text_color(
                            if look_enabled {
                                pal.accent
                            } else {
                                theme.fg_muted
                            },
                        ))
                        .child(
                            text(locale.tr("Look Around", "主动巡检", "主動巡檢"))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if look_enabled {
                                    theme.fg
                                } else {
                                    theme.fg_muted
                                })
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
    }

    section
}

#[allow(clippy::too_many_arguments)]
fn render_automation_routine_row(
    task: &ScheduledTask,
    latest_run: Option<&ScheduledTaskRun>,
    bot_id: &vibex_core::BotId,
    now_ms: i64,
    tz_offset_minutes: i32,
    is_narrow: bool,
    pal: BotPalette,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> impl IntoElement {
    let priority = classify_routine_priority(task, latest_run);
    let is_look = is_look_around_task(task);
    let is_active = task.status == ScheduledTaskStatus::Active;
    let menu_open = sig.routine_menu_open.get().as_ref() == Some(&task.id);
    let delete_armed = sig.routine_delete_armed.get().as_ref() == Some(&task.id);
    let hovered = signal(false);

    let (lead_icon, lead_color, pulse) = match priority {
        AutomationRowPriority::Failed => (icons::alert_triangle(), theme.danger, false),
        AutomationRowPriority::Running => (
            if is_look { icons::eye() } else { icons::zap() },
            pal.accent,
            true,
        ),
        AutomationRowPriority::DueSoon => (
            if is_look {
                icons::eye()
            } else {
                icons::clock()
            },
            theme.fg_muted,
            false,
        ),
        AutomationRowPriority::Paused => (
            if is_look {
                icons::eye()
            } else {
                icons::pause()
            },
            with_alpha(theme.fg_muted, 0.55),
            false,
        ),
    };

    let display_title = if is_look {
        locale.tr("Look Around", "主动巡检", "主動巡檢").to_string()
    } else {
        task.title.clone()
    };

    let trailing_label = match priority {
        AutomationRowPriority::Failed => locale.tr("Failed", "失败", "失敗").to_string(),
        AutomationRowPriority::Running => locale.tr("Running", "运行中", "執行中").to_string(),
        AutomationRowPriority::Paused => locale.tr("Paused", "已暂停", "已暫停").to_string(),
        AutomationRowPriority::DueSoon => task
            .next_run_at_ms
            .map(|due| format_wait_due_label_with_offset(due, now_ms, tz_offset_minutes, locale))
            .unwrap_or_else(|| format_schedule_label(&task.schedule, locale)),
    };
    let trailing_color = match priority {
        AutomationRowPriority::Failed => theme.danger,
        AutomationRowPriority::Running => pal.accent,
        AutomationRowPriority::DueSoon | AutomationRowPriority::Paused => theme.fg_muted,
    };

    let mut icon_el = svg(lead_icon)
        .size(px(12.5))
        .flex_shrink_0()
        .text_color(lead_color);
    if pulse && !crate::effective_reduce_motion() {
        icon_el = icon_el.animate_pulse();
    }

    let b_tog = bridge.clone();
    let bid_tog = bot_id.clone();
    let tid_tog = task.id.clone();
    let tid_more = task.id.clone();
    let tid_more_check = task.id.clone();

    let mut main_row = view()
        .w_full()
        .min_h(px(30.0))
        .px(px(6.0))
        .py(px(4.0))
        .rounded(px(7.0))
        .bg(if priority == AutomationRowPriority::Failed {
            with_alpha(theme.danger, if theme.dark { 0.11 } else { 0.07 })
        } else if menu_open {
            theme.surface_hover
        } else {
            Hsla::transparent_black()
        })
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .on_mouse_enter(move |_ev: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_ev: &MouseEvent| hovered.set(false))
        .hover(move |s| {
            s.bg(if priority == AutomationRowPriority::Failed {
                with_alpha(theme.danger, if theme.dark { 0.16 } else { 0.11 })
            } else {
                theme.surface_hover
            })
        })
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(icon_el)
                .child(
                    text(display_title)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .font_weight(if is_active || priority == AutomationRowPriority::Failed {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if priority == AutomationRowPriority::Failed {
                            theme.danger
                        } else if is_active {
                            theme.fg
                        } else {
                            theme.fg_muted
                        })
                        .truncate(),
                ),
        );

    let show_hover_actions = computed(move || hovered.get() || menu_open);
    main_row = main_row.child(dynamic(move || {
        if show_hover_actions.get() {
            let b_p = b_tog.clone();
            let bid_p = bid_tog.clone();
            let tid_p = tid_tog.clone();
            let tid_m = tid_more.clone();
            let tid_mc = tid_more_check.clone();
            view()
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .child(icon_btn(
                    if is_active {
                        icons::pause()
                    } else {
                        icons::play()
                    },
                    22.0,
                    11.5,
                    theme.fg_secondary,
                    theme.surface_active,
                    None,
                    move || {
                        if is_look {
                            b_p.send(BotSpaceCommand::SetLookAround {
                                bot_id: bid_p.clone(),
                                enabled: !is_active,
                            });
                        } else {
                            b_p.send(BotSpaceCommand::SetRoutinePaused {
                                bot_id: bid_p.clone(),
                                task_id: tid_p.clone(),
                                paused: is_active,
                            });
                        }
                    },
                ))
                .child(icon_btn(
                    icons::more_horizontal(),
                    22.0,
                    12.0,
                    theme.fg_secondary,
                    theme.surface_active,
                    None,
                    move || {
                        let currently_open =
                            sig.routine_menu_open.get_untracked().as_ref() == Some(&tid_mc);
                        sig.routine_delete_armed.set(None);
                        if currently_open {
                            sig.routine_menu_open.set(None);
                        } else {
                            sig.routine_menu_open.set(Some(tid_m.clone()));
                        }
                    },
                ))
                .into_element()
        } else if !is_narrow {
            text(trailing_label.clone())
                .flex_shrink_0()
                .max_w(px(110.0))
                .text_size(px(10.5))
                .font_weight(if priority == AutomationRowPriority::Failed {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(trailing_color)
                .truncate()
                .into_element()
        } else {
            view().into_element()
        }
    }));

    let mut wrapper = view().w_full().gap(px(3.0)).child(main_row);

    // Inline error detail for failed runs
    if priority == AutomationRowPriority::Failed
        && let Some(err_msg) = latest_run
            .and_then(|r| r.error_message.as_deref().or(r.error_code.as_deref()))
            .filter(|s| !s.trim().is_empty())
    {
        wrapper = wrapper.child(
            text(err_msg.to_string())
                .pl(px(25.0))
                .pr(px(6.0))
                .text_size(px(10.5))
                .text_color(theme.danger)
                .truncate(),
        );
    }

    // Inline `⋯` action bar: Run now + (Configure for LookAround | 2-step Delete routine)
    if menu_open {
        let b_run = bridge.clone();
        let bid_run = bot_id.clone();
        let tid_run = task.id.clone();

        let mut bar = view()
            .w_full()
            .pl(px(22.0))
            .pr(px(4.0))
            .py(px(3.0))
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(5.0))
            .child(pill_button(
                locale.tr("Run now", "立即运行", "立即執行"),
                Some(icons::play()),
                pal.soft_tint,
                theme.surface_hover,
                pal.accent,
                None,
                move || {
                    sig.routine_menu_open.set(None);
                    sig.routine_delete_armed.set(None);
                    b_run.send(BotSpaceCommand::RunRoutineNow {
                        bot_id: bid_run.clone(),
                        task_id: tid_run.clone(),
                    });
                },
            ));

        if is_look {
            bar = bar.child(pill_button(
                locale.tr("Configure", "配置规则", "設定規則"),
                Some(icons::settings()),
                theme.surface_subtle,
                theme.surface_hover,
                theme.fg_secondary,
                None,
                move || {
                    sig.routine_menu_open.set(None);
                    sig.route.set(BotInspectorRoute::SettingsSubpage(
                        BotSettingsPage::Automation,
                    ));
                },
            ));
        } else if delete_armed {
            let b_del = bridge;
            let bid_del = bot_id.clone();
            let tid_del = task.id.clone();
            bar = bar
                .child(pill_button(
                    locale.tr(
                        "Confirm delete routine",
                        "确认删除例行任务",
                        "確認刪除例行任務",
                    ),
                    Some(icons::trash()),
                    theme.danger,
                    theme.danger,
                    theme.danger_fg,
                    None,
                    move || {
                        sig.routine_menu_open.set(None);
                        sig.routine_delete_armed.set(None);
                        b_del.send(BotSpaceCommand::DeleteRoutine {
                            bot_id: bid_del.clone(),
                            task_id: tid_del.clone(),
                        });
                    },
                ))
                .child(pill_button(
                    locale.tr("Cancel", "取消", "取消"),
                    None,
                    theme.surface_subtle,
                    theme.surface_hover,
                    theme.fg_secondary,
                    None,
                    move || sig.routine_delete_armed.set(None),
                ));
        } else {
            let tid_arm = task.id.clone();
            bar = bar.child(pill_button(
                locale.tr("Delete routine", "删除例行任务", "刪除例行任務"),
                Some(icons::trash()),
                with_alpha(theme.danger, 0.08),
                with_alpha(theme.danger, 0.16),
                theme.danger,
                None,
                move || sig.routine_delete_armed.set(Some(tid_arm.clone())),
            ));
        }

        wrapper = wrapper.child(bar);
    }

    wrapper
}

#[allow(clippy::too_many_arguments)]
fn render_compact_wait_row(
    row: &BotWaitDisplayRow,
    bot_id: &vibex_core::BotId,
    code_family: &SharedString,
    pal: BotPalette,
    is_narrow: bool,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    let hovered = signal(false);
    let kind_icon = match row.kind {
        BotWaitKind::WatchPr => icons::git_branch(),
        BotWaitKind::CheckBack => icons::clock(),
        BotWaitKind::QuotaResume => icons::zap(),
        BotWaitKind::CloudAssistantHandoff => icons::cloud(),
    };
    let icon_color = if row.is_due_now {
        theme.warning
    } else {
        theme.primary
    };
    let due_color = if row.is_due_now {
        theme.warning
    } else {
        theme.fg_muted
    };
    let due_label = row.due_label.clone();

    let b_cancel = bridge.clone();
    let bid_cancel = bot_id.clone();
    let wid_cancel = row.wait_id.clone();

    let top_line = view()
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
                .gap(px(7.0))
                .child(
                    svg(kind_icon)
                        .size(px(12.5))
                        .flex_shrink_0()
                        .text_color(icon_color),
                )
                .child(
                    text(row.prompt.clone())
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                ),
        )
        .child(dynamic(move || {
            if hovered.get() {
                let b_c = b_cancel.clone();
                let bid_c = bid_cancel.clone();
                let wid_c = wid_cancel.clone();
                button()
                    .on_press(move || {
                        b_c.send(BotSpaceCommand::CancelWait {
                            bot_id: bid_c.clone(),
                            wait_id: wid_c.clone(),
                        })
                    })
                    .h(px(21.0))
                    .px(px(6.5))
                    .rounded(px(5.0))
                    .bg(with_alpha(theme.danger, 0.10))
                    .hover(move |s| s.bg(with_alpha(theme.danger, 0.18)))
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(
                        text(locale.tr("Cancel watch", "取消监听", "取消監聽"))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.danger),
                    )
                    .into_element()
            } else if !is_narrow {
                text(due_label.clone())
                    .flex_shrink_0()
                    .max_w(px(110.0))
                    .text_size(px(10.5))
                    .text_color(due_color)
                    .truncate()
                    .into_element()
            } else {
                view().into_element()
            }
        }));

    let mut sub_chips = view()
        .w_full()
        .pl(px(19.5))
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(4.0));
    let mut has_sub_chip = false;
    if let Some(item_num) = row.linked_item_number.and_then(format_item_number_badge) {
        has_sub_chip = true;
        sub_chips = sub_chips.child(item_number_chip(item_num, code_family.clone(), theme));
    }
    if row.can_jump_to_topic {
        has_sub_chip = true;
        let b_topic = bridge;
        let bid_topic = bot_id.clone();
        let sid_topic = row.session_id.clone();
        sub_chips = sub_chips.child(
            button()
                .on_press(move || {
                    b_topic.send(BotSpaceCommand::SelectBotTopic {
                        bot_id: bid_topic.clone(),
                        session_id: sid_topic.clone(),
                    });
                })
                .px(px(6.0))
                .py(px(1.5))
                .rounded_full()
                .bg(theme.surface_subtle)
                .hover(move |s| s.bg(theme.surface_hover))
                .flex_row()
                .items_center()
                .gap(px(3.0))
                .cursor_pointer()
                .child(
                    svg(icons::message_circle())
                        .size(px(9.5))
                        .text_color(theme.fg_muted),
                )
                .child(
                    text(row.topic_label.clone())
                        .text_size(px(10.0))
                        .text_color(theme.fg_secondary)
                        .truncate(),
                ),
        );
    } else if row.is_current_topic {
        has_sub_chip = true;
        sub_chips = sub_chips.child(
            view()
                .px(px(6.0))
                .py(px(1.5))
                .rounded_full()
                .bg(pal.soft_tint)
                .child(
                    text(row.topic_label.clone())
                        .text_size(px(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(pal.accent)
                        .truncate(),
                ),
        );
    }

    let mut row_box = view()
        .w_full()
        .px(px(6.0))
        .py(px(4.5))
        .rounded(px(7.0))
        .gap(px(3.0))
        .on_mouse_enter(move |_ev: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_ev: &MouseEvent| hovered.set(false))
        .hover(move |s| s.bg(theme.surface_hover))
        .child(top_line);
    if has_sub_chip && !is_narrow {
        row_box = row_box.child(sub_chips);
    }
    row_box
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

    let mut section = card_box(theme).child(card_section_header(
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

    let mut section = card_box(theme)
        .child(card_section_header(
            locale.tr("Today (24h)", "今日进展 (24h)", "今日進展 (24h)"),
            None,
            today_open,
            move || sig.today_expanded.set(!sig.today_expanded.get()),
            Some(
                pill_button(
                    locale.tr("Refresh", "刷新", "重新整理"),
                    None,
                    theme.surface_subtle,
                    theme.surface_hover,
                    theme.fg_secondary,
                    Some(theme.border_subtle),
                    move || bridge.send(BotSpaceCommand::RefreshTodayDigest(bid_ref.clone())),
                )
                .into_element(),
            ),
            theme,
        ))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(badge_pill(
                    &format!(
                        "{} {}",
                        digest.delivered.len(),
                        locale.tr("delivered", "已交付", "已交付")
                    ),
                    with_alpha(theme.success, 0.14),
                    theme.success,
                ))
                .child(badge_pill(
                    &format!(
                        "{} {}",
                        digest.blockers.len(),
                        locale.tr("blockers", "阻塞项", "阻塞項")
                    ),
                    if digest.blockers.is_empty() {
                        theme.surface_subtle
                    } else {
                        with_alpha(theme.warning, 0.14)
                    },
                    if digest.blockers.is_empty() {
                        theme.fg_muted
                    } else {
                        theme.warning
                    },
                )),
        );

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

#[cfg_attr(not(test), allow(dead_code))]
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

    let mut section = card_box(theme).child(card_section_static_header(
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
            BotWaitKind::CloudAssistantHandoff => {
                locale.tr("Cloud handoff", "云端委派", "雲端委派")
            }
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
