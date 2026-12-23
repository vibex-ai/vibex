//! Classic Contact-Sheet `Details` (`详情`) tab rendered with warm single-layer
//! `card_box` containers (`Agent & Model`, conditional `Follow-ups` / `Pending
//! watches` / `Up Next`, `Topics`, `Tag & Group`, `Today (24h)`, `Routines`
//! with Run Now + failure status + 2-step delete, `Look Around`, `Identity &
//! Behavior` with instant-apply toggles, `Ask Peer Bot`, and 2-step `Delete Bot`).

use std::{collections::HashMap, rc::Rc, sync::Arc};

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_bot::build_smart_snooze_presets;
use vibex_core::{
    BotAutonomyPreset, BotAvatarColor, BotExecutionPolicy, BotHomeSessionSummary, BotItemId,
    BotPeerMessageKind, BotReplyStyle, BotStatusSnapshot, BotSuggestionStatus, BotTodayDigest,
    BotWait, BotWaitId, BotWaitKind, ScheduledTask, ScheduledTaskBotRoutineMode, ScheduledTaskRun,
    ScheduledTaskRunStatus, ScheduledTaskStatus, ScheduledTaskTarget, VibexSessionId,
    default_bot_silhouette, unix_timestamp_ms,
};
use vibex_ui::bot_avatar::{parse_silhouette_json, to_silhouette_json};

use crate::{
    avatar::AvatarLiveClock,
    bridge::{
        BotRoutinePreset, BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot,
        PrefillComposerRequest,
    },
    carousel::avatar_preset_carousel,
    color_picker::{rainbow_color_trigger, render_color_picker_panel},
    controls::{
        badge_pill, choice_pill, direct_topic_display_title, format_message_count,
        format_schedule_label, format_session_timestamp, gradient_button,
        home_session_display_label, icon_btn, pill_button, section_header, toggle_switch,
    },
    icons,
    runtime_picker::{
        render_brand_icon, resolve_effective_selection, resolve_runtime_summary_icon,
        runtime_status_badge, summarize_runtime,
    },
    theme::{
        ALL_AVATAR_COLORS, BotPalette, SpaceTheme, autonomy_label, bot_palette, reply_style_label,
        with_alpha,
    },
};

use super::{
    BotInspectorSignals,
    primitives::{card_box, expand_list_toggle_btn, info_row, styled_input},
};

pub(crate) fn render_bot_details_tab(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let now_ms = unix_timestamp_ms();
    let pal = bot_palette(bot.avatar.tile_color, theme.dark);
    let code_family = SharedString::from(snap.appearance.code_font_family_or_default().to_string());
    let local_tz_offset_minutes = local_tz_offset_minutes_at(now_ms);
    let active_session_id = snap.active_session_id_for(&bot.id);
    let home_sessions = snap.topics_for_bot(&bot.id);

    // 1. Agent & Model card (classic screenshot hero card)
    let runtime_card = render_agent_model_card(snap, status, theme, sig);

    // 2. Conditional Follow-ups (`bot_items`) card
    let items_card_opt = super::items::render_bot_items_section(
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

    // 3. Conditional Pending watches (`bot_waits`) card
    let waits_expanded = sig.waits_expanded.get();
    let waits_card_opt = render_bot_waits_card_with_limit(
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

    // 4. Conditional Look Around `Up Next` proactive suggestions card
    let up_next_card_opt = render_up_next_card(snap, status, theme, bridge.clone());

    // 5. Topics / History card
    let history_card = render_history_topics_card(
        snap,
        status,
        active_session_id.as_ref(),
        home_sessions,
        now_ms,
        pal,
        theme,
        bridge.clone(),
        sig,
    );

    // 6. Tag & Group card (directly visible, matching classic warmth)
    let organization_card = render_tag_group_card(snap, status, theme, bridge.clone(), sig);

    // 7. Today (24h) digest card
    let today_card_opt = render_today_digest_card(snap, status, theme, bridge.clone(), sig);

    // 8. Routines card (enhanced with Run Now, failure surfacing & 2-step delete)
    let routines_card = render_routines_card(snap, status, theme, bridge.clone(), sig);

    // 9. Look Around card
    let look_around_card = render_look_around_card(snap, status, theme, bridge.clone());

    // 10. Identity & Behavior card (enhanced with instant-apply behavior toggles)
    let profile_card =
        render_identity_behavior_card(snap, status, theme, bridge.clone(), sig, avatar_clock);

    // 11. Conditional Ask Peer Bot card when >= 2 active bots exist
    let collab_card_opt = render_peer_collab_card(snap, status, theme, bridge.clone(), sig);

    // 12. Bottom centered 2-step Delete Bot footer
    let danger_footer = render_delete_bot_footer(snap, status, theme, bridge, sig);

    let mut details_col = view()
        .w_full()
        .p(px(14.0))
        .gap(px(12.0))
        .child(runtime_card);

    if let Some(items_card) = items_card_opt {
        details_col = details_col.child(items_card);
    }
    if let Some(waits_card) = waits_card_opt {
        details_col = details_col.child(waits_card);
    }
    if let Some(up_next_card) = up_next_card_opt {
        details_col = details_col.child(up_next_card);
    }

    details_col = details_col.child(history_card).child(organization_card);

    if let Some(today_card) = today_card_opt {
        details_col = details_col.child(today_card);
    }

    details_col = details_col
        .child(routines_card)
        .child(look_around_card)
        .child(profile_card);

    if let Some(collab_card) = collab_card_opt {
        details_col = details_col.child(collab_card);
    }

    details_col.child(danger_footer)
}

fn render_agent_model_card(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    sig: BotInspectorSignals,
) -> View {
    let locale = snap.locale;
    let bot = &status.bot;
    let rt_edit_open = sig.runtime_edit_open.get();
    let effective_runtime = resolve_effective_selection(
        snap.runtime_catalog.as_ref(),
        snap.active_bot_runtime
            .as_ref()
            .or(bot.default_runtime.as_ref()),
    );
    let runtime_summary = summarize_runtime(
        snap.runtime_catalog.as_ref(),
        effective_runtime.as_ref(),
        locale,
    );
    let runtime_status = runtime_status_badge(
        snap.active_bot_runtime_state.as_ref(),
        locale,
        theme,
        theme.fg_secondary,
        theme.surface_subtle,
    );

    let mut rt_header_left = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(section_header(
            locale.tr("Agent & Model", "Agent 与模型", "Agent 與模型"),
            theme,
        ));
    if let Some((status_txt, status_bg, status_fg)) = runtime_status {
        rt_header_left = rt_header_left.child(badge_pill(status_txt, status_bg, status_fg));
    }

    let mut runtime_card = card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(rt_header_left)
            .child(pill_button(
                if rt_edit_open {
                    locale.tr("Done", "收起", "收合")
                } else {
                    locale.tr("Configure", "配置", "配置")
                },
                if rt_edit_open {
                    None
                } else {
                    Some(icons::cpu())
                },
                if rt_edit_open {
                    theme.surface_active
                } else {
                    theme.surface_subtle
                },
                theme.surface_hover,
                if rt_edit_open {
                    theme.fg
                } else {
                    theme.fg_secondary
                },
                None,
                move || sig.runtime_edit_open.set(!sig.runtime_edit_open.get()),
            )),
    );

    if let Some(err) = snap
        .active_bot_runtime_state
        .as_ref()
        .and_then(|st| st.actionable_error.as_ref())
    {
        let mut msg = err.message.clone();
        if let Some(detail) = err.detail.as_deref()
            && !detail.trim().is_empty()
        {
            msg = format!("{msg} ({detail})");
        }
        runtime_card = runtime_card.child(
            view()
                .w_full()
                .px(px(9.0))
                .py(px(6.0))
                .rounded(px(9.0))
                .bg(with_alpha(theme.danger, 0.11))
                .child(text(msg).text_size(px(11.0)).text_color(theme.danger)),
        );
    }

    let runtime_icon = resolve_runtime_summary_icon(
        &runtime_summary,
        &snap.runtime_agent_icons,
        &snap.runtime_model_icons,
    );
    let mono_color = with_alpha(theme.fg, 0.88);
    let semantic_blue = hsla(217.0, 0.88, if theme.dark { 0.64 } else { 0.50 }, 1.0);
    let rt_rest_bg = theme.surface_subtle;
    let rt_hover_bg = theme.surface_hover;
    let rt_active_bg = with_alpha(theme.fg, if theme.dark { 0.12 } else { 0.07 });

    let mut runtime_trigger = button()
        .on_press(move || sig.runtime_edit_open.set(!sig.runtime_edit_open.get()))
        .w_full()
        .h(px(32.0))
        .px(px(9.0))
        .rounded(px(8.0))
        .bg(if rt_edit_open {
            rt_active_bg
        } else {
            rt_rest_bg
        })
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .hover(move |s| {
            s.bg(if rt_edit_open {
                rt_active_bg
            } else {
                rt_hover_bg
            })
        })
        .child(render_brand_icon(
            runtime_icon,
            icons::sparkles(),
            15.5,
            semantic_blue,
            mono_color,
        ))
        .child(
            text(runtime_summary.provider_model_label)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg)
                .truncate(),
        );
    if let Some(effort) = runtime_summary.effort_label {
        runtime_trigger = runtime_trigger.child(
            text(effort)
                .flex_shrink_0()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted),
        );
    }
    runtime_trigger = runtime_trigger.child(
        svg(icons::chevron_down())
            .flex_shrink_0()
            .size(px(12.0))
            .text_color(theme.fg_muted),
    );

    runtime_card
        .child(runtime_trigger)
        .child(info_row(
            locale.tr("Agent", "Agent", "Agent"),
            runtime_summary.agent_label,
            theme,
        ))
        .child(info_row(
            locale.tr("Provider", "模型供应商", "模型供應商"),
            runtime_summary.auth_source_label,
            theme,
        ))
        .child(info_row(
            locale.tr("Model", "模型", "模型"),
            runtime_summary.model_label,
            theme,
        ))
        .child(info_row(
            locale.tr("Options", "运行选项", "執行選項"),
            runtime_summary.options_summary,
            theme,
        ))
}

fn render_up_next_card(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> Option<View> {
    let locale = snap.locale;
    let bot = &status.bot;
    let listed_suggestions: Vec<_> = snap
        .direct_suggestions
        .iter()
        .filter(|s| s.status == BotSuggestionStatus::Listed)
        .take(5)
        .cloned()
        .collect();
    if listed_suggestions.is_empty() {
        return None;
    }

    let mut sugg_card = card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .child(section_header(
                locale.tr("Up Next", "下一步建议", "下一步建議"),
                theme,
            ))
            .child(badge_pill(
                &listed_suggestions.len().to_string(),
                with_alpha(theme.primary, 0.13),
                theme.primary,
            )),
    );
    for sugg in listed_suggestions {
        let b_start = bridge.clone();
        let b_dismiss = bridge.clone();
        let bid_start = bot.id.clone();
        let bid_dismiss = bot.id.clone();
        let sid_start = sugg.id.clone();
        let sid_dismiss = sugg.id.clone();
        sugg_card = sugg_card.child(
            view()
                .w_full()
                .px(px(8.0))
                .py(px(7.0))
                .rounded(px(9.0))
                .bg(theme.surface_subtle)
                .gap(px(5.0))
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
                            theme.surface_card,
                            theme.surface_hover,
                            theme.fg_muted,
                            Some(theme.border_subtle),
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
    Some(sugg_card)
}

#[allow(clippy::too_many_arguments)]
fn render_history_topics_card(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    active_session_id: Option<&VibexSessionId>,
    home_sessions: &[BotHomeSessionSummary],
    now_ms: i64,
    pal: BotPalette,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> View {
    let locale = snap.locale;
    let bot = &status.bot;
    let history_expanded = sig.history_expanded.get();
    let visible_history_limit = if history_expanded {
        home_sessions.len()
    } else {
        4
    };

    let b_new = bridge.clone();
    let bid_new = bot.id.clone();
    let mut history_card = card_box(theme).child(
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
                    .gap(px(6.0))
                    .child(section_header(
                        locale.tr("Sessions", "历史会话", "歷史會話"),
                        theme,
                    ))
                    .child(badge_pill(
                        home_sessions.len().to_string(),
                        theme.surface_subtle,
                        theme.fg_muted,
                    )),
            )
            .child(pill_button(
                locale.tr("New session", "新建会话", "新建會話"),
                Some(icons::message_plus()),
                theme.surface_subtle,
                theme.surface_hover,
                theme.fg_secondary,
                None,
                move || {
                    b_new.send(BotSpaceCommand::CreateDirectTopic {
                        bot_id: bid_new.clone(),
                        title: None,
                    })
                },
            )),
    );

    if home_sessions.is_empty() {
        history_card = history_card.child(
            text(locale.tr("No sessions yet.", "暂无会话。", "暫無會話。"))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
        );
    } else {
        let mut list = view().w_full().gap(px(4.0));
        for summary in home_sessions.iter().take(visible_history_limit) {
            let is_current = active_session_id.is_some_and(|active| active == &summary.session_id);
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
                .gap(px(6.0))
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
            if summary.is_home && home_sessions.len() > 1 {
                title_line = title_line.child(badge_pill(
                    locale.tr("Main", "主话题", "主話題"),
                    theme.surface_subtle,
                    theme.fg_muted,
                ));
            } else if is_archived {
                title_line = title_line.child(badge_pill(
                    locale.tr("Archived", "已归档", "已封存"),
                    theme.surface_subtle,
                    theme.fg_muted,
                ));
            }
            if is_current {
                title_line = title_line.child(badge_pill(
                    locale.tr("Current", "当前", "目前"),
                    with_alpha(pal.accent, 0.16),
                    pal.accent,
                ));
            }

            let mut content_col = view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(2.0))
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
                theme.surface_subtle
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
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(10.0))
                .bg(row_bg)
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .transition_all()
                .duration(130.0)
                .hover(move |s| s.bg(row_hover));
            if !is_current {
                row_btn = row_btn.cursor_pointer().active(|s| s.scale(0.985));
            }
            row_btn = row_btn
                .child(if is_current {
                    svg(icons::check())
                        .size(px(12.5))
                        .flex_shrink_0()
                        .text_color(pal.accent)
                        .into_element()
                } else {
                    svg(icons::clock())
                        .size(px(12.0))
                        .flex_shrink_0()
                        .text_color(theme.fg_muted)
                        .into_element()
                })
                .child(content_col);
            list = list.child(row_btn);
        }
        history_card = history_card.child(list);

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
            history_card =
                history_card.child(expand_list_toggle_btn(toggle_label, theme, move || {
                    sig.history_expanded.set(!sig.history_expanded.get())
                }));
        }
    }

    history_card
}

fn render_tag_group_card(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> View {
    let locale = snap.locale;
    let bot = &status.bot;
    let current_tag = snap.bot_tags.get(&bot.id).map(String::as_str).unwrap_or("");
    let tag_draft_val = sig.tag_draft.get();
    let tag_dirty = tag_draft_val.trim() != current_tag.trim();
    let has_any_tag_text = !current_tag.trim().is_empty() || !tag_draft_val.trim().is_empty();
    let current_group_id = snap.bot_group_assignments.get(&bot.id).map(String::as_str);

    let b_tag_submit = bridge.clone();
    let bid_tag_submit = bot.id.clone();
    let b_tag_save = bridge.clone();
    let bid_tag_save = bot.id.clone();
    let b_tag_clear = bridge.clone();
    let bid_tag_clear = bot.id.clone();

    let mut tag_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h(px(30.0))
                .px(px(8.0))
                .rounded(px(9.0))
                .bg(theme.input_bg)
                .border_1()
                .border_color(if tag_dirty {
                    theme.border_strong
                } else {
                    theme.border
                })
                .transition_colors()
                .duration(130.0)
                .ease_out()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(svg(icons::tag()).size(px(12.0)).text_color(theme.fg_muted))
                .child(
                    input()
                        .flex_1()
                        .min_w(px(0.0))
                        .value(tag_draft_val.clone())
                        .placeholder(locale.tr(
                            "Short tag (e.g. Research, Coding)",
                            "简短标签（如：调研、代码）",
                            "簡短標籤（如：調研、程式）",
                        ))
                        .text_size(px(12.0))
                        .text_color(theme.fg)
                        .placeholder_color(theme.fg_muted)
                        .selection_color(with_alpha(theme.fg, 0.16))
                        .on_change(move |v: &str| sig.tag_draft.set(v.to_string()))
                        .on_submit(move |v: &str| {
                            let trimmed = v.trim().to_string();
                            sig.tag_synced_value.set(trimmed.clone());
                            sig.tag_draft.set(trimmed.clone());
                            b_tag_submit.send(BotSpaceCommand::SetBotTag {
                                bot_id: bid_tag_submit.clone(),
                                tag: (!trimmed.is_empty()).then_some(trimmed),
                            });
                        }),
                ),
        );

    if tag_dirty {
        let save_val = tag_draft_val.trim().to_string();
        tag_row = tag_row.child(icon_btn(
            icons::check(),
            28.0,
            13.0,
            theme.fg,
            theme.surface_hover,
            None,
            move || {
                sig.tag_synced_value.set(save_val.clone());
                sig.tag_draft.set(save_val.clone());
                b_tag_save.send(BotSpaceCommand::SetBotTag {
                    bot_id: bid_tag_save.clone(),
                    tag: (!save_val.is_empty()).then_some(save_val.clone()),
                });
            },
        ));
    }
    if has_any_tag_text {
        tag_row = tag_row.child(icon_btn(
            icons::x_mark(),
            28.0,
            12.0,
            theme.fg_muted,
            theme.surface_hover,
            None,
            move || {
                sig.tag_synced_value.set(String::new());
                sig.tag_draft.set(String::new());
                b_tag_clear.send(BotSpaceCommand::SetBotTag {
                    bot_id: bid_tag_clear.clone(),
                    tag: None,
                });
            },
        ));
    }

    let mut group_pills = view().w_full().flex_row().flex_wrap().gap(px(5.0));
    {
        let b_ungroup = bridge.clone();
        let bid_ungroup = bot.id.clone();
        group_pills = group_pills.child(choice_pill(
            locale.tr("Ungrouped", "未分组", "未分組"),
            current_group_id.is_none(),
            theme.fg,
            theme.surface_active,
            theme,
            move || {
                b_ungroup.send(BotSpaceCommand::AssignBotGroup {
                    bot_id: bid_ungroup.clone(),
                    group_id: None,
                });
            },
        ));
    }
    for group in &snap.custom_groups {
        let selected = current_group_id == Some(group.id.as_str());
        let b_assign = bridge.clone();
        let bid_assign = bot.id.clone();
        let gid = group.id.clone();
        group_pills = group_pills.child(choice_pill(
            &group.name,
            selected,
            theme.fg,
            theme.surface_active,
            theme,
            move || {
                b_assign.send(BotSpaceCommand::AssignBotGroup {
                    bot_id: bid_assign.clone(),
                    group_id: Some(gid.clone()),
                });
            },
        ));
    }

    let new_grp_open = sig.new_group_open.get();
    let mut organization_card = card_box(theme)
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(section_header(
                    locale.tr("Tag & Group", "标签与分组", "標籤與分組"),
                    theme,
                ))
                .child(pill_button(
                    if new_grp_open {
                        locale.tr("Cancel", "取消", "取消")
                    } else {
                        locale.tr("New group", "新建分组", "新建分組")
                    },
                    if new_grp_open {
                        None
                    } else {
                        Some(icons::folder_plus())
                    },
                    theme.surface_subtle,
                    theme.surface_hover,
                    if new_grp_open {
                        theme.fg_muted
                    } else {
                        theme.fg_secondary
                    },
                    None,
                    move || {
                        let next = !sig.new_group_open.get();
                        sig.new_group_open.set(next);
                        if !next {
                            sig.new_group_draft.set(String::new());
                        }
                    },
                )),
        )
        .child(tag_row)
        .child(
            view()
                .w_full()
                .gap(px(5.0))
                .child(
                    text(locale.tr("Sidebar group", "侧边栏分组", "側邊欄分組"))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted),
                )
                .child(group_pills),
        );

    if new_grp_open {
        let draft_grp = sig.new_group_draft.get();
        let can_create_grp = !draft_grp.trim().is_empty();
        let b_create_sub = bridge.clone();
        let b_create_btn = bridge;
        let draft_for_btn = draft_grp.clone();
        organization_card = organization_card.child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(8.0))
                        .bg(theme.input_bg)
                        .border_1()
                        .border_color(theme.border_strong)
                        .flex_row()
                        .items_center()
                        .child(
                            input()
                                .flex_1()
                                .min_w(px(0.0))
                                .value(draft_grp)
                                .placeholder(locale.tr(
                                    "Group name (e.g. Productivity)",
                                    "分组名称（如：生产力）",
                                    "分組名稱（如：生產力）",
                                ))
                                .text_size(px(11.5))
                                .text_color(theme.fg)
                                .placeholder_color(theme.fg_muted)
                                .on_change(move |v: &str| sig.new_group_draft.set(v.to_string()))
                                .on_submit(move |v: &str| {
                                    let trimmed = v.trim().to_string();
                                    if !trimmed.is_empty() {
                                        b_create_sub.send(BotSpaceCommand::CreateBotGroup {
                                            name: trimmed,
                                        });
                                        sig.new_group_draft.set(String::new());
                                        sig.new_group_open.set(false);
                                    }
                                }),
                        ),
                )
                .child(icon_btn(
                    icons::check(),
                    26.0,
                    12.5,
                    if can_create_grp {
                        theme.fg
                    } else {
                        theme.fg_muted
                    },
                    theme.surface_hover,
                    None,
                    move || {
                        let trimmed = draft_for_btn.trim().to_string();
                        if !trimmed.is_empty() {
                            b_create_btn.send(BotSpaceCommand::CreateBotGroup { name: trimmed });
                            sig.new_group_draft.set(String::new());
                            sig.new_group_open.set(false);
                        }
                    },
                )),
        );
    }

    organization_card
}

fn render_today_digest_card(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> Option<View> {
    let digest = snap.direct_today_digest.as_ref()?;
    let locale = snap.locale;
    let bot = &status.bot;
    let b_ref = bridge;
    let bid_ref = bot.id.clone();
    let today_expanded = sig.today_expanded.get();

    let total_entries = digest.blockers.len() + digest.delivered.len();
    let visible_limit = if today_expanded { total_entries } else { 4 };

    let mut today_card = card_box(theme)
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(section_header(
                    locale.tr("Today (24h)", "今日进展 (24h)", "今日進展 (24h)"),
                    theme,
                ))
                .child(pill_button(
                    locale.tr("Refresh", "刷新", "重新整理"),
                    None,
                    theme.surface_subtle,
                    theme.surface_hover,
                    theme.fg_secondary,
                    Some(theme.border),
                    move || b_ref.send(BotSpaceCommand::RefreshTodayDigest(bid_ref.clone())),
                )),
        )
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

    for entry in digest
        .blockers
        .iter()
        .chain(digest.delivered.iter())
        .take(visible_limit)
    {
        let dot_color = if entry.is_blocker {
            theme.warning
        } else {
            theme.success
        };
        today_card = today_card.child(
            view()
                .w_full()
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(8.0))
                .bg(theme.surface_subtle)
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(view().size(px(6.0)).rounded_full().bg(dot_color))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(1.0))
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

    if total_entries > 4 {
        let toggle_label = if today_expanded {
            locale.tr("Show less", "收起", "收合").to_string()
        } else {
            locale.tr_fmt(
                "Show all ({count})",
                "展开全部（{count}）",
                "展開全部（{count}）",
                &[("count", total_entries.to_string())],
            )
        };
        today_card = today_card.child(expand_list_toggle_btn(toggle_label, theme, move || {
            sig.today_expanded.set(!sig.today_expanded.get())
        }));
    }

    Some(today_card)
}

/// Priority tier used when ordering Bot routines (Failed > Active > Paused).
pub(crate) fn classify_routine_priority(
    task: &ScheduledTask,
    latest_run: Option<&ScheduledTaskRun>,
) -> u8 {
    let last_failed =
        latest_run.is_some_and(|r| matches!(r.status, ScheduledTaskRunStatus::Failed));
    if last_failed {
        0
    } else if task.status == ScheduledTaskStatus::Active {
        1
    } else {
        2
    }
}

/// Returns true if `task` is the Bot's internal Look Around system routine.
pub(crate) fn is_look_around_task(task: &ScheduledTask) -> bool {
    matches!(
        task.target,
        ScheduledTaskTarget::BotRoutine {
            mode: ScheduledTaskBotRoutineMode::LookAround,
            ..
        }
    )
}

/// Orders user-facing Bot routines deterministically:
/// Failed last run first, then Active, then Paused, newest updated first.
pub(crate) fn sort_routines_for_display<'a>(
    routines: &'a [ScheduledTask],
    latest_runs: &HashMap<vibex_core::ScheduledTaskId, ScheduledTaskRun>,
) -> Vec<&'a ScheduledTask> {
    let mut rows: Vec<&ScheduledTask> = routines
        .iter()
        .filter(|r| !is_look_around_task(r))
        .collect();
    rows.sort_by(|a, b| {
        let pa = classify_routine_priority(a, latest_runs.get(&a.id));
        let pb = classify_routine_priority(b, latest_runs.get(&b.id));
        pa.cmp(&pb)
            .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
            .then_with(|| a.title.cmp(&b.title))
    });
    rows
}

fn render_routines_card(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> View {
    let locale = snap.locale;
    let bot = &status.bot;
    let form_open = sig.routine_form_open.get();
    let sorted_routines =
        sort_routines_for_display(&snap.direct_routines, &snap.direct_routine_runs);
    let active_routine_count = sorted_routines
        .iter()
        .filter(|r| r.status == ScheduledTaskStatus::Active)
        .count();

    let mut routines_card = card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(section_header(
                        locale.tr("Routines", "例行任务", "例行任務"),
                        theme,
                    ))
                    .child(when(
                        move || active_routine_count > 0,
                        move || {
                            badge_pill(
                                active_routine_count.to_string(),
                                theme.surface_subtle,
                                theme.fg_muted,
                            )
                        },
                    )),
            )
            .child(pill_button(
                if form_open {
                    locale.tr("Cancel", "取消", "取消")
                } else {
                    locale.tr("Add", "添加", "新增")
                },
                if form_open { None } else { Some(icons::plus()) },
                theme.surface_subtle,
                theme.surface_hover,
                if form_open {
                    theme.fg_muted
                } else {
                    theme.fg_secondary
                },
                None,
                move || sig.routine_form_open.set(!sig.routine_form_open.get()),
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

        let b_chat_sched = bridge.clone();
        let bid_chat_sched = bot.id.clone();
        let prefill_text = locale
            .tr(
                "Please schedule a recurring routine for me: ",
                "请帮我安排一个例行定时任务：",
                "請幫我安排一個例行定時任務：",
            )
            .to_string();

        routines_card = routines_card.child(
            view()
                .w_full()
                .p(px(10.0))
                .rounded(px(11.0))
                .bg(theme.surface_subtle)
                .gap(px(7.0))
                .child(styled_input(
                    cur_title,
                    locale.tr("Routine name", "任务名称", "任務名稱"),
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
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(pill_button(
                            locale.tr("Schedule in chat", "在对话中安排", "在對話中安排"),
                            Some(icons::message_circle()),
                            theme.surface_card,
                            theme.surface_hover,
                            theme.fg_secondary,
                            Some(theme.border_subtle),
                            move || {
                                sig.routine_form_open.set(false);
                                b_chat_sched.prefill_composer(PrefillComposerRequest {
                                    bot_id: bid_chat_sched.clone(),
                                    draft: prefill_text.clone(),
                                });
                            },
                        ))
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

    if sorted_routines.is_empty() && !form_open {
        routines_card = routines_card.child(
            text(locale.tr(
                "No routines yet. Add one here or ask this Bot in chat.",
                "暂无例行任务。可在此添加，或在对话中直接让 Bot 创建。",
                "尚無例行任務。可在此新增，或在對話中直接讓 Bot 建立。",
            ))
            .text_size(px(11.5))
            .text_color(theme.fg_muted),
        );
    } else {
        let armed_delete_id = sig.routine_delete_armed.get();
        for r in sorted_routines {
            let is_active = r.status == ScheduledTaskStatus::Active;
            let latest_run = snap.direct_routine_runs.get(&r.id);
            let last_failed =
                latest_run.is_some_and(|run| matches!(run.status, ScheduledTaskRunStatus::Failed));
            let is_delete_armed = armed_delete_id.as_ref() == Some(&r.id);

            let b_run = bridge.clone();
            let b_tog = bridge.clone();
            let b_del = bridge.clone();
            let bid_r = bot.id.clone();
            let bid_t = bot.id.clone();
            let bid_d = bot.id.clone();
            let tid_r = r.id.clone();
            let tid_t = r.id.clone();
            let tid_d = r.id.clone();
            let tid_arm = r.id.clone();

            let mut title_row = view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(
                    text(r.title.clone())
                        .flex_shrink(1.0)
                        .min_w(px(0.0))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if is_active { theme.fg } else { theme.fg_muted })
                        .truncate(),
                );
            if last_failed {
                title_row = title_row.child(badge_pill(
                    locale.tr("Failed", "上次失败", "上次失敗"),
                    with_alpha(theme.danger, 0.14),
                    theme.danger,
                ));
            }

            let mut info_col = view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(2.0))
                .child(title_row)
                .child(
                    text(format_schedule_label(&r.schedule, locale))
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted)
                        .truncate(),
                );
            if last_failed
                && let Some(err) = latest_run
                    .and_then(|run| run.error_message.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                info_col = info_col.child(
                    text(err.to_string())
                        .text_size(px(10.5))
                        .text_color(theme.danger)
                        .truncate(),
                );
            }

            let mut row_box = view()
                .w_full()
                .p(px(9.0))
                .rounded(px(11.0))
                .bg(theme.surface_subtle)
                .gap(px(6.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(info_col)
                        .child(
                            view()
                                .flex_shrink_0()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .child(icon_btn(
                                    icons::play(),
                                    24.0,
                                    11.5,
                                    theme.fg_secondary,
                                    theme.surface_hover,
                                    None,
                                    move || {
                                        sig.routine_delete_armed.set(None);
                                        b_run.send(BotSpaceCommand::RunRoutineNow {
                                            bot_id: bid_r.clone(),
                                            task_id: tid_r.clone(),
                                        });
                                    },
                                ))
                                .child(toggle_switch(is_active, theme.primary, theme, move || {
                                    sig.routine_delete_armed.set(None);
                                    b_tog.send(BotSpaceCommand::SetRoutinePaused {
                                        bot_id: bid_t.clone(),
                                        task_id: tid_t.clone(),
                                        paused: is_active,
                                    })
                                }))
                                .child(icon_btn(
                                    icons::trash(),
                                    24.0,
                                    12.5,
                                    if is_delete_armed {
                                        theme.danger
                                    } else {
                                        theme.fg_muted
                                    },
                                    with_alpha(theme.danger, 0.14),
                                    None,
                                    move || {
                                        if sig.routine_delete_armed.get_untracked().as_ref()
                                            == Some(&tid_arm)
                                        {
                                            sig.routine_delete_armed.set(None);
                                        } else {
                                            sig.routine_delete_armed.set(Some(tid_arm.clone()));
                                        }
                                    },
                                )),
                        ),
                );

            if is_delete_armed {
                row_box = row_box.child(
                    view()
                        .w_full()
                        .pt(px(4.0))
                        .border_t_1()
                        .border_color(theme.border_subtle)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            text(locale.tr(
                                "Delete this routine?",
                                "确认删除此例行任务？",
                                "確認刪除此例行任務？",
                            ))
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(11.0))
                            .text_color(theme.danger)
                            .truncate(),
                        )
                        .child(
                            view()
                                .flex_shrink_0()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .child(pill_button(
                                    locale.tr("Cancel", "取消", "取消"),
                                    None,
                                    theme.surface_card,
                                    theme.surface_hover,
                                    theme.fg_secondary,
                                    Some(theme.border_subtle),
                                    move || sig.routine_delete_armed.set(None),
                                ))
                                .child(pill_button(
                                    locale.tr("Delete", "删除", "刪除"),
                                    None,
                                    theme.danger,
                                    theme.danger,
                                    theme.danger_fg,
                                    None,
                                    move || {
                                        sig.routine_delete_armed.set(None);
                                        b_del.send(BotSpaceCommand::DeleteRoutine {
                                            bot_id: bid_d.clone(),
                                            task_id: tid_d.clone(),
                                        });
                                    },
                                )),
                        ),
                );
            }

            routines_card = routines_card.child(row_box);
        }
    }

    routines_card
}

fn render_look_around_card(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> View {
    let locale = snap.locale;
    let bot = &status.bot;
    let look_enabled = bot.look_around.enabled;
    let b_look = bridge;
    let bid_look = bot.id.clone();

    card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(3.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                svg(icons::eye())
                                    .size(px(14.0))
                                    .text_color(theme.fg_secondary),
                            )
                            .child(
                                text(locale.tr("Look Around", "主动巡检", "主動巡檢"))
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg),
                            ),
                    )
                    .child(
                        text(locale.tr(
                            "Periodically checks workspace signals and surfaces highlights.",
                            "定期巡视工作区动态并主动汇报重点。",
                            "定期巡視工作區動態並主動回報重點。",
                        ))
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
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
    )
}

fn render_identity_behavior_card(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
    avatar_clock: AvatarLiveClock,
) -> View {
    let locale = snap.locale;
    let bot = &status.bot;
    let edit_open = sig.profile_edit_open.get();

    let mut profile_card = card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .child(section_header(
                locale.tr("Identity & Behavior", "形象与行为", "形象與行為"),
                theme,
            ))
            .child(pill_button(
                if edit_open {
                    locale.tr("Done", "收起", "收合")
                } else {
                    locale.tr("Customize", "自定义", "自訂")
                },
                if edit_open {
                    None
                } else {
                    Some(icons::sliders())
                },
                if edit_open {
                    theme.surface_active
                } else {
                    theme.surface_subtle
                },
                theme.surface_hover,
                if edit_open {
                    theme.fg
                } else {
                    theme.fg_secondary
                },
                None,
                move || sig.profile_edit_open.set(!sig.profile_edit_open.get()),
            )),
    );

    if !edit_open {
        let delegate_label = if matches!(bot.execution_policy, BotExecutionPolicy::DelegateCodeWork)
        {
            locale.tr("Enabled", "已开启", "已開啟").to_string()
        } else {
            locale.tr("Off", "已关闭", "已關閉").to_string()
        };
        profile_card = profile_card
            .child(info_row(
                locale.tr("Reply style", "回复风格", "回覆風格"),
                reply_style_label(bot.reply_style, locale).to_string(),
                theme,
            ))
            .child(info_row(
                locale.tr("Autonomy", "自治级别", "自治級別"),
                autonomy_label(bot.autonomy_preset, locale).to_string(),
                theme,
            ))
            .child(info_row(
                locale.tr("Code workers", "代码委派", "程式碼委派"),
                delegate_label,
                theme,
            ));
    } else {
        let cur_name = sig.profile_name.get();
        let cur_desc = sig.profile_desc.get();
        let cur_custom = sig.profile_custom_silhouette.get();
        let cur_json_open = sig.profile_json_open.get();
        let cur_json_text = sig.profile_json_text.get();
        let cur_json_err = sig.profile_json_error.get();
        let cur_color = sig.profile_color.get();
        let cur_color_picker_open = sig.profile_color_picker_open.get();
        let cur_reply = sig.profile_reply.get();
        let cur_autonomy = sig.profile_autonomy.get();
        let cur_delegate = sig.profile_delegate.get();

        let mut color_row = view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(7.0));
        for c in ALL_AVATAR_COLORS {
            let p = bot_palette(c, theme.dark);
            let is_sel = cur_color == c;
            color_row = color_row.child(
                button()
                    .on_press(move || sig.profile_color.set(c))
                    .size(px(24.0))
                    .rounded_full()
                    .bg_linear_to_br()
                    .gradient_from(p.grad_from)
                    .gradient_to(p.grad_to)
                    .border_2()
                    .border_color(if is_sel {
                        theme.fg
                    } else if c == BotAvatarColor::Monochrome {
                        with_alpha(theme.fg, 0.22)
                    } else {
                        Hsla::transparent_black()
                    })
                    .cursor_pointer()
                    .transition_all()
                    .duration(130.0)
                    .hover(|s| s.scale(1.12))
                    .active(|s| s.scale(0.92)),
            );
        }
        color_row = color_row.child(rainbow_color_trigger(
            cur_color,
            cur_color_picker_open,
            theme,
            24.0,
            18.0,
            move || {
                let next = !sig.profile_color_picker_open.with_untracked(|v| *v);
                sig.profile_color_picker_open.set(next);
            },
        ));

        let mut color_section = view().w_full().gap(px(8.0)).child(color_row);
        if cur_color_picker_open {
            color_section = color_section.child(render_color_picker_panel(
                cur_color,
                sig.color_picker,
                locale,
                theme,
                move |picked| sig.profile_color.set(picked),
                move || sig.profile_color_picker_open.set(false),
            ));
        }

        let selected_preset_id = cur_custom.as_ref().map(|c| c.id.clone());
        let preset_carousel = avatar_preset_carousel(
            selected_preset_id,
            cur_color,
            locale,
            theme,
            avatar_clock,
            sig.carousel,
            true,
            move |preset| {
                sig.profile_custom_silhouette.set(Some(preset.spec.clone()));
                sig.profile_color.set(preset.default_color);
                sig.profile_json_error.set(None);
                if sig.profile_json_open.with_untracked(|v| *v) {
                    sig.profile_json_text.set(to_silhouette_json(&preset.spec));
                }
            },
        );

        let template_source = cur_custom.clone().unwrap_or_else(default_bot_silhouette);
        let template_json = to_silhouette_json(&template_source);
        let custom_silhouette_section = {
            let mut wrap = view().w_full().gap(px(6.0));
            wrap = wrap.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(locale.tr("Custom Silhouette", "自定义剪影", "自訂剪影"))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted),
                    )
                    .child(pill_button(
                        if cur_json_open {
                            locale.tr("Hide JSON", "收起", "收合")
                        } else {
                            locale.tr("JSON", "自定义 JSON", "自訂 JSON")
                        },
                        None,
                        theme.surface_subtle,
                        theme.surface_hover,
                        theme.fg_secondary,
                        None,
                        move || {
                            let next_open = !sig.profile_json_open.get();
                            if next_open && sig.profile_json_text.get().trim().is_empty() {
                                sig.profile_json_text.set(template_json.clone());
                            }
                            sig.profile_json_open.set(next_open);
                        },
                    )),
            );

            if cur_json_open {
                let mut panel = view()
                    .w_full()
                    .p(px(8.0))
                    .rounded(px(10.0))
                    .bg(theme.surface_subtle)
                    .gap(px(6.0))
                    .child(styled_input(
                        cur_json_text,
                        "{ \"version\": 1, \"id\": \"custom-bot\" }",
                        theme.fg,
                        theme,
                        true,
                        move |raw| {
                            sig.profile_json_text.set(raw.clone());
                            if raw.trim().is_empty() {
                                sig.profile_json_error.set(None);
                                sig.profile_custom_silhouette.set(None);
                            } else {
                                match parse_silhouette_json(&raw) {
                                    Ok(valid) => {
                                        sig.profile_custom_silhouette.set(Some(valid.spec));
                                        sig.profile_json_error.set(None);
                                    }
                                    Err(errs) => {
                                        sig.profile_json_error.set(errs.into_iter().next());
                                    }
                                }
                            }
                        },
                    ));
                if let Some(err) = cur_json_err {
                    panel = panel.child(text(err).text_size(px(10.5)).text_color(theme.danger));
                } else if let Some(spec) = &cur_custom {
                    panel = panel.child(
                        text(format!(
                            "{}: {}",
                            locale.tr("Active", "已生效", "已生效"),
                            spec.name
                        ))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.success),
                    );
                }
                wrap = wrap.child(panel);
            }

            wrap
        };

        // Instant-apply behavior controls (reply style, autonomy, code delegation)
        let mut reply_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
        for rs in [
            BotReplyStyle::Concise,
            BotReplyStyle::WarmDetailed,
            BotReplyStyle::BulletPoints,
            BotReplyStyle::ChattyBurst,
        ] {
            let b_rs = bridge.clone();
            let bid_rs = bot.id.clone();
            let fallback_name = bot.name.clone();
            reply_row = reply_row.child(choice_pill(
                reply_style_label(rs, locale),
                cur_reply == rs,
                theme.fg,
                theme.surface_active,
                theme,
                move || {
                    sig.profile_reply.set(rs);
                    let draft_name = sig.profile_name.get_untracked();
                    let name = if draft_name.trim().is_empty() {
                        fallback_name.clone()
                    } else {
                        draft_name.trim().to_string()
                    };
                    b_rs.send(BotSpaceCommand::UpdateBotProfile {
                        bot_id: bid_rs.clone(),
                        name,
                        description: sig.profile_desc.get_untracked().trim().to_string(),
                        custom_silhouette: sig.profile_custom_silhouette.get_untracked(),
                        tile_color: sig.profile_color.get_untracked(),
                        reply_style: rs,
                        autonomy_preset: sig.profile_autonomy.get_untracked(),
                        delegate_code_work: sig.profile_delegate.get_untracked(),
                    });
                },
            ));
        }

        let mut autonomy_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
        for au in [
            BotAutonomyPreset::Cautious,
            BotAutonomyPreset::StandardEngineering,
            BotAutonomyPreset::HighAutonomy,
        ] {
            let b_au = bridge.clone();
            let bid_au = bot.id.clone();
            let fallback_name = bot.name.clone();
            autonomy_row = autonomy_row.child(choice_pill(
                autonomy_label(au, locale),
                cur_autonomy == au,
                theme.fg,
                theme.surface_active,
                theme,
                move || {
                    sig.profile_autonomy.set(au);
                    let draft_name = sig.profile_name.get_untracked();
                    let name = if draft_name.trim().is_empty() {
                        fallback_name.clone()
                    } else {
                        draft_name.trim().to_string()
                    };
                    b_au.send(BotSpaceCommand::UpdateBotProfile {
                        bot_id: bid_au.clone(),
                        name,
                        description: sig.profile_desc.get_untracked().trim().to_string(),
                        custom_silhouette: sig.profile_custom_silhouette.get_untracked(),
                        tile_color: sig.profile_color.get_untracked(),
                        reply_style: sig.profile_reply.get_untracked(),
                        autonomy_preset: au,
                        delegate_code_work: sig.profile_delegate.get_untracked(),
                    });
                },
            ));
        }

        let b_delg = bridge.clone();
        let bid_delg = bot.id.clone();
        let fallback_name_delg = bot.name.clone();

        let b_save = bridge;
        let bid_save = bot.id.clone();
        let save_name = cur_name.clone();
        let save_desc = cur_desc.clone();
        let save_custom = cur_custom.clone();

        profile_card = profile_card
            .child(styled_input(
                cur_name,
                locale.tr("Bot name", "Bot 名称", "Bot 名稱"),
                theme.fg,
                theme,
                false,
                move |v| sig.profile_name.set(v),
            ))
            .child(styled_input(
                cur_desc,
                locale.tr("Short role description", "简短职责描述", "簡短職責描述"),
                theme.fg,
                theme,
                false,
                move |v| sig.profile_desc.set(v),
            ))
            .child(preset_carousel)
            .child(color_section)
            .child(custom_silhouette_section)
            .child(
                view()
                    .w_full()
                    .gap(px(5.0))
                    .child(
                        text(locale.tr("Reply style", "回复风格", "回覆風格"))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted),
                    )
                    .child(reply_row),
            )
            .child(
                view()
                    .w_full()
                    .gap(px(5.0))
                    .child(
                        text(locale.tr("Autonomy", "自治级别", "自治級別"))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted),
                    )
                    .child(autonomy_row),
            )
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(locale.tr("Delegate code work", "委派代码任务", "委派程式碼任務"))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_secondary),
                    )
                    .child(toggle_switch(
                        cur_delegate,
                        theme.primary,
                        theme,
                        move || {
                            let next = !cur_delegate;
                            sig.profile_delegate.set(next);
                            let draft_name = sig.profile_name.get_untracked();
                            let name = if draft_name.trim().is_empty() {
                                fallback_name_delg.clone()
                            } else {
                                draft_name.trim().to_string()
                            };
                            b_delg.send(BotSpaceCommand::UpdateBotProfile {
                                bot_id: bid_delg.clone(),
                                name,
                                description: sig.profile_desc.get_untracked().trim().to_string(),
                                custom_silhouette: sig.profile_custom_silhouette.get_untracked(),
                                tile_color: sig.profile_color.get_untracked(),
                                reply_style: sig.profile_reply.get_untracked(),
                                autonomy_preset: sig.profile_autonomy.get_untracked(),
                                delegate_code_work: next,
                            });
                        },
                    )),
            )
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .justify_end()
                    .pt(px(4.0))
                    .child(gradient_button(
                        locale.tr("Save", "保存修改", "儲存變更"),
                        Some(icons::check()),
                        theme.primary,
                        theme.primary_hover,
                        theme.primary_fg,
                        save_name.trim().is_empty(),
                        move || {
                            b_save.send(BotSpaceCommand::UpdateBotProfile {
                                bot_id: bid_save.clone(),
                                name: save_name.trim().to_string(),
                                description: save_desc.trim().to_string(),
                                custom_silhouette: save_custom.clone(),
                                tile_color: cur_color,
                                reply_style: cur_reply,
                                autonomy_preset: cur_autonomy,
                                delegate_code_work: cur_delegate,
                            });
                            sig.profile_color_picker_open.set(false);
                            sig.profile_edit_open.set(false);
                        },
                    )),
            );
    }

    profile_card
}

fn render_peer_collab_card(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> Option<View> {
    let locale = snap.locale;
    let bot = &status.bot;
    let peer_bots: Vec<_> = snap
        .statuses
        .iter()
        .filter(|s| s.bot.id != bot.id && s.bot.archived_at_ms.is_none())
        .map(|s| (s.bot.id.clone(), s.bot.name.clone()))
        .collect();
    if peer_bots.is_empty() {
        return None;
    }

    let collab_open = sig.collab_open.get();
    let peer_names_preview = peer_bots
        .iter()
        .take(2)
        .map(|(_, name)| name.as_str())
        .collect::<Vec<_>>()
        .join(" · ");
    let mut collab_card = card_box(theme).child(
        button()
            .on_press(move || sig.collab_open.set(!sig.collab_open.get()))
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .cursor_pointer()
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        svg(icons::users())
                            .size(px(13.0))
                            .text_color(theme.fg_muted),
                    )
                    .child(section_header(
                        locale.tr("Ask Peer Bot", "协同其他 Bot", "協同其他 Bot"),
                        theme,
                    )),
            )
            .child(
                view()
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        text(peer_names_preview)
                            .text_size(px(11.5))
                            .text_color(theme.fg_secondary)
                            .truncate(),
                    )
                    .child(
                        svg(if collab_open {
                            icons::chevron_up()
                        } else {
                            icons::chevron_down()
                        })
                        .size(px(12.0))
                        .text_color(theme.fg_muted),
                    ),
            ),
    );

    if collab_open {
        let selected_peer = sig
            .peer_target_bot
            .get()
            .filter(|id| peer_bots.iter().any(|(pid, _)| pid == id))
            .unwrap_or_else(|| peer_bots[0].0.clone());
        let current_kind = sig.peer_kind.get();
        let peer_msg_val = sig.peer_message.get();

        let mut peer_picker = view().w_full().flex_row().flex_wrap().gap(px(5.0));
        for (pid, pname) in &peer_bots {
            let active = *pid == selected_peer;
            let pid_click = pid.clone();
            peer_picker = peer_picker.child(pill_button(
                pname.as_str(),
                None,
                if active {
                    with_alpha(theme.primary, 0.16)
                } else {
                    theme.surface_subtle
                },
                theme.surface_hover,
                if active {
                    theme.primary
                } else {
                    theme.fg_secondary
                },
                Some(if active { theme.primary } else { theme.border }),
                move || sig.peer_target_bot.set(Some(pid_click.clone())),
            ));
        }

        let b_collab = bridge;
        let from_id = bot.id.clone();
        let to_id = selected_peer.clone();
        let msg_submit = peer_msg_val.clone();

        collab_card = collab_card
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(peer_picker)
                    .child(
                        view()
                            .flex_shrink_0()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .child(pill_button(
                                locale.tr("Consult", "咨询", "諮詢"),
                                None,
                                if current_kind == BotPeerMessageKind::Consult {
                                    with_alpha(theme.primary, 0.15)
                                } else {
                                    theme.surface_subtle
                                },
                                theme.surface_hover,
                                if current_kind == BotPeerMessageKind::Consult {
                                    theme.primary
                                } else {
                                    theme.fg_muted
                                },
                                None,
                                move || sig.peer_kind.set(BotPeerMessageKind::Consult),
                            ))
                            .child(pill_button(
                                locale.tr("Handoff", "转交", "轉交"),
                                None,
                                if current_kind == BotPeerMessageKind::Handoff {
                                    with_alpha(theme.primary, 0.15)
                                } else {
                                    theme.surface_subtle
                                },
                                theme.surface_hover,
                                if current_kind == BotPeerMessageKind::Handoff {
                                    theme.primary
                                } else {
                                    theme.fg_muted
                                },
                                None,
                                move || sig.peer_kind.set(BotPeerMessageKind::Handoff),
                            )),
                    ),
            )
            .child(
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
                            .px(px(8.0))
                            .rounded(px(9.0))
                            .bg(theme.input_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .justify_center()
                            .child(
                                input()
                                    .w_full()
                                    .value(peer_msg_val)
                                    .placeholder(locale.tr(
                                        "Ask or hand off a task",
                                        "输入要请对方协助或转交的内容",
                                        "輸入要請對方協助或轉交的內容",
                                    ))
                                    .placeholder_color(theme.fg_muted)
                                    .caret_color(theme.primary)
                                    .text_size(px(11.5))
                                    .text_color(theme.fg)
                                    .on_change(move |v: &str| sig.peer_message.set(v.to_string())),
                            ),
                    )
                    .child(pill_button(
                        locale.tr("Send", "发送", "發送"),
                        Some(icons::arrow_up()),
                        theme.primary,
                        theme.primary_hover,
                        theme.primary_fg,
                        None,
                        move || {
                            let body = msg_submit.trim().to_string();
                            if !body.is_empty() {
                                b_collab.send(BotSpaceCommand::CollaborateWithBot {
                                    from_bot_id: from_id.clone(),
                                    to_bot_id: to_id.clone(),
                                    kind: current_kind,
                                    message: body,
                                });
                                sig.peer_message.set(String::new());
                            }
                        },
                    )),
            );
    }

    Some(collab_card)
}

fn render_delete_bot_footer(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
) -> View {
    let locale = snap.locale;
    let bot = &status.bot;
    let confirming_del = sig.confirm_delete_bot.get().as_ref() == Some(&bot.id);
    let b_del = bridge;
    let bid_del = bot.id.clone();
    let bid_arm = bot.id.clone();

    if confirming_del {
        view()
            .w_full()
            .p(px(11.0))
            .rounded(px(13.0))
            .bg(with_alpha(theme.danger, 0.10))
            .gap(px(8.0))
            .child(
                text(locale.tr(
                    "Permanently delete this Bot and its memory?",
                    "确认永久删除此 Bot 及其记忆？",
                    "確認永久刪除此 Bot 及其記憶？",
                ))
                .text_size(px(11.5))
                .text_color(theme.danger),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(pill_button(
                        locale.tr("Confirm delete", "确认删除", "確認刪除"),
                        Some(icons::trash()),
                        theme.danger,
                        theme.danger,
                        theme.danger_fg,
                        None,
                        move || {
                            sig.confirm_delete_bot.set(None);
                            b_del.send(BotSpaceCommand::DeleteBot(bid_del.clone()));
                        },
                    ))
                    .child(pill_button(
                        locale.tr("Cancel", "取消", "取消"),
                        None,
                        theme.surface_card,
                        theme.surface_hover,
                        theme.fg_secondary,
                        Some(theme.border_subtle),
                        move || sig.confirm_delete_bot.set(None),
                    )),
            )
    } else {
        view()
            .w_full()
            .pt(px(2.0))
            .pb(px(6.0))
            .items_center()
            .child(pill_button(
                locale.tr("Delete Bot", "删除 Bot", "刪除 Bot"),
                Some(icons::trash()),
                with_alpha(theme.danger, 0.08),
                with_alpha(theme.danger, 0.16),
                theme.danger,
                None,
                move || sig.confirm_delete_bot.set(Some(bid_arm.clone())),
            ))
    }
}

pub(crate) fn local_tz_offset_minutes_at(now_ms: i64) -> i32 {
    use chrono::{Local, TimeZone as _};
    Local
        .timestamp_millis_opt(now_ms)
        .single()
        .map(|dt| dt.offset().local_minus_utc() / 60)
        .unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LocalizedSnoozePreset {
    pub key: String,
    pub label: String,
    pub until_ms: i64,
}

fn localize_snooze_preset_label(key: &str, fallback: &str, locale: BotSpaceLocale) -> String {
    vibex_ui::bot::bot_snooze_preset_label_for_locale(key, fallback, locale.shared())
}

pub(crate) fn build_localized_snooze_presets(
    now_ms: i64,
    tz_offset_minutes: i32,
    locale: BotSpaceLocale,
) -> Vec<LocalizedSnoozePreset> {
    build_smart_snooze_presets(now_ms, tz_offset_minutes)
        .into_iter()
        .map(|p| LocalizedSnoozePreset {
            label: localize_snooze_preset_label(&p.key, &p.label, locale),
            key: p.key,
            until_ms: p.until_ms,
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
    label: impl Into<String>,
    code_family: SharedString,
    theme: SpaceTheme,
) -> impl IntoElement {
    view()
        .flex_shrink_0()
        .px(px(5.5))
        .py(px(1.5))
        .rounded_full()
        .bg(theme.surface_card)
        .border_1()
        .border_color(theme.border_subtle)
        .child(
            text(label.into())
                .font_family(code_family)
                .text_size(px(10.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg_secondary),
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
        if let (Some(item_id), Some(num)) = (&entry.item_id, entry.item_number)
            && num > 0
        {
            index.entry(item_id.clone()).or_insert(num);
        }
    }
    if let Some(d) = digest {
        for entry in d.blockers.iter().chain(d.delivered.iter()) {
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
    if let Some(summary) = topics.iter().find(|s| &s.session_id == session_id) {
        return direct_topic_display_title(summary, bot_name, locale);
    }
    if home_session_id == Some(session_id) {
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

pub(crate) struct BotWaitDisplayRow {
    pub wait_id: BotWaitId,
    pub session_id: VibexSessionId,
    pub kind: BotWaitKind,
    pub prompt: String,
    pub due_label: String,
    pub is_due_now: bool,
    pub topic_label: String,
    pub is_current_topic: bool,
    pub can_jump_to_topic: bool,
    pub linked_item_number: Option<u64>,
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

/// Renders the Pending watches (`bot_waits`) card inside `card_box`. Returns `None` when empty.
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

    let mut card = card_box(theme).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(section_header(
                        locale.tr("Pending watches", "挂起监听", "掛起監聽"),
                        theme,
                    ))
                    .child(badge_pill(
                        status.pending_waits.len().to_string(),
                        theme.surface_subtle,
                        theme.fg_muted,
                    )),
            ),
    );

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
                    .bg(theme.surface_card)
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
                    .bg(theme.surface_card)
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

        card = card.child(
            view()
                .w_full()
                .px(px(9.0))
                .py(px(7.5))
                .rounded(px(10.0))
                .bg(theme.surface_subtle)
                .flex_row()
                .items_start()
                .justify_between()
                .gap(px(6.0))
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
        card = card.child(expand_list_toggle_btn(toggle_label, theme, move || {
            on_toggle()
        }));
    }

    Some(card)
}
