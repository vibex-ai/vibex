//! In-place Item Detail drill-down view (`BotInspectorRoute::ItemDetail`) for
//! the Right Inspector:
//! - Sticky 46px breadcrumb (`← Activity / #41`) with `Prev` / `Next` stepping
//! - Title, interactive status switcher, snooze preset picker, and linked chips
//!   (validated web PR/Issue links, linked Worker/Managed sessions, source topic jump)
//! - Full summary and highlighted `Needs you` Q&A / approval prompt with quick options
//! - Pinned bottom reply input for open items to reply & wake the Bot directly

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_bot::{build_item_detail, build_smart_snooze_presets};
use vibex_core::{
    BotItem, BotItemId, BotItemStatus, BotNeedsYouEntry, BotStatusSnapshot, PermissionResponseKind,
    VibexSessionId, unix_timestamp_ms,
};

use crate::{
    bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceSnapshot},
    controls::{
        badge_pill, direct_topic_display_title, format_short_relative_time, gradient_button,
        icon_btn, pill_button, section_header,
    },
    icons,
    inline_token::render_compact_bot_markdown,
    theme::{SpaceTheme, bot_palette, with_alpha},
};

use super::{
    BotInspectorRoute, BotInspectorSignals,
    home::{
        build_localized_snooze_presets, format_item_number_badge, format_pr_ref_badge,
        format_wait_due_label_with_offset, local_tz_offset_minutes_at,
    },
    items::{
        group_bot_items_for_display, item_status_label, render_item_status_icon,
        resolve_item_reply_session_id, validated_web_url,
    },
    primitives::card_box,
};

const ALL_ITEM_STATUSES: [BotItemStatus; 6] = [
    BotItemStatus::NeedsYou,
    BotItemStatus::Working,
    BotItemStatus::Waiting,
    BotItemStatus::Planned,
    BotItemStatus::Done,
    BotItemStatus::Canceled,
];

/// Renders the in-place Item Detail view when `sig.route` is
/// [`BotInspectorRoute::ItemDetail`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_bot_item_detail_view(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    item_id: &BotItemId,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    sig: BotInspectorSignals,
    now_ms: i64,
    tz_offset_minutes: i32,
    recompute_snooze_on_press: bool,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let pal = bot_palette(bot.avatar.tile_color, theme.dark);
    let code_family = SharedString::from(snap.appearance.code_font_family_or_default().to_string());

    let grouped = group_bot_items_for_display(status, &snap.direct_closed_items, "", false, now_ms);
    let item: Option<&BotItem> = status
        .open_items
        .iter()
        .find(|i| &i.id == item_id)
        .or_else(|| snap.direct_closed_items.iter().find(|i| &i.id == item_id));

    let cur_pos = grouped.ordered_item_ids.iter().position(|id| id == item_id);
    let prev_id = cur_pos
        .and_then(|pos| pos.checked_sub(1))
        .and_then(|idx| grouped.ordered_item_ids.get(idx))
        .cloned();
    let next_id = cur_pos
        .and_then(|pos| grouped.ordered_item_ids.get(pos + 1))
        .cloned();

    let number_label = item
        .and_then(|i| format_item_number_badge(i.number))
        .unwrap_or_else(|| locale.tr("Item", "事项", "事項").to_string());

    // Sticky 46px breadcrumb bar (`← Activity / #41`) + Prev / Next stepping
    let mut header_bar = view()
        .w_full()
        .h(px(46.0))
        .pl(px(10.0))
        .pr(px(40.0))
        .flex_shrink_0()
        .border_b_1()
        .border_color(theme.border_subtle)
        .bg(theme.inspector_bg)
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
                .gap(px(4.0))
                .child(
                    button()
                        .on_press(move || {
                            sig.item_detail_status_menu_open.set(false);
                            sig.item_detail_snooze_menu_open.set(false);
                            sig.route.set(BotInspectorRoute::WorkTabs);
                        })
                        .h(px(26.0))
                        .px(px(6.0))
                        .rounded(px(7.0))
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.surface_hover))
                        .child(
                            svg(icons::chevron_left())
                                .size(px(13.0))
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            text(locale.tr("Activity", "动态", "動態"))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_secondary),
                        ),
                )
                .child(
                    text("/")
                        .text_size(px(11.5))
                        .text_color(with_alpha(theme.fg_muted, 0.6)),
                )
                .child(
                    text(number_label)
                        .font_family(code_family.clone())
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .truncate(),
                ),
        );

    let mut stepper = view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(2.0));
    if let Some(pid) = prev_id {
        stepper = stepper.child(icon_btn(
            icons::chevron_up(),
            22.0,
            12.0,
            theme.fg_secondary,
            theme.surface_hover,
            None,
            move || {
                sig.item_detail_status_menu_open.set(false);
                sig.item_detail_snooze_menu_open.set(false);
                sig.item_detail_reply_draft.set(String::new());
                sig.route.set(BotInspectorRoute::ItemDetail(pid.clone()));
            },
        ));
    } else {
        stepper = stepper.child(
            view()
                .size(px(22.0))
                .items_center()
                .justify_center()
                .opacity(0.32)
                .child(
                    svg(icons::chevron_up())
                        .size(px(12.0))
                        .text_color(theme.fg_muted),
                ),
        );
    }
    if let Some(nid) = next_id {
        stepper = stepper.child(icon_btn(
            icons::chevron_down(),
            22.0,
            12.0,
            theme.fg_secondary,
            theme.surface_hover,
            None,
            move || {
                sig.item_detail_status_menu_open.set(false);
                sig.item_detail_snooze_menu_open.set(false);
                sig.item_detail_reply_draft.set(String::new());
                sig.route.set(BotInspectorRoute::ItemDetail(nid.clone()));
            },
        ));
    } else {
        stepper = stepper.child(
            view()
                .size(px(22.0))
                .items_center()
                .justify_center()
                .opacity(0.32)
                .child(
                    svg(icons::chevron_down())
                        .size(px(12.0))
                        .text_color(theme.fg_muted),
                ),
        );
    }
    header_bar = header_bar.child(stepper);

    let Some(item) = item else {
        return view()
            .relative()
            .w_full()
            .h_full()
            .bg(theme.inspector_bg)
            .border_l_1()
            .border_color(theme.border_subtle)
            .child(header_bar)
            .child(
                view()
                    .flex_1()
                    .px(px(16.0))
                    .py(px(28.0))
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        text(locale.tr(
                            "This item is no longer open.",
                            "该事项已不存在或已归档。",
                            "該事項已不存在或已封存。",
                        ))
                        .text_size(px(12.5))
                        .text_color(theme.fg_muted),
                    )
                    .child(pill_button(
                        locale.tr("Back to Activity", "返回动态", "返回動態"),
                        Some(icons::chevron_left()),
                        theme.surface_subtle,
                        theme.surface_hover,
                        theme.fg,
                        None,
                        move || sig.route.set(BotInspectorRoute::WorkTabs),
                    )),
            );
    };

    let detail = build_item_detail(item, now_ms);
    let linked_needs_you: Option<&BotNeedsYouEntry> = status
        .needs_you
        .iter()
        .find(|e| e.item_id.as_ref() == Some(&item.id));
    let active_session_id = snap.active_session_id_for(&bot.id);
    let reply_session_id = resolve_item_reply_session_id(
        item,
        linked_needs_you,
        active_session_id.as_ref(),
        bot.home_session_id.as_ref(),
    );
    let snooze_presets = build_localized_snooze_presets(now_ms, tz_offset_minutes, locale);
    let status_menu_open = sig.item_detail_status_menu_open.get();
    let snooze_menu_open = sig.item_detail_snooze_menu_open.get();

    let mut body = view().w_full().px(px(14.0)).py(px(14.0)).gap(px(12.0));

    // 1. Title + subtle metadata line
    let updated_rel = format_short_relative_time(item.updated_at_ms, now_ms, locale);
    let mut meta_line = view().flex_row().flex_wrap().items_center().gap(px(6.0));
    if !updated_rel.is_empty() {
        meta_line = meta_line.child(
            text(locale.tr_fmt(
                "Updated {time}",
                "更新于 {time}",
                "更新於 {time}",
                &[("time", updated_rel)],
            ))
            .text_size(px(11.0))
            .text_color(theme.fg_muted),
        );
    }
    if detail.is_stale {
        meta_line = meta_line.child(badge_pill(
            locale.tr("Stale >5d", "已滞留 >5天", "已滯留 >5天"),
            with_alpha(theme.warning, 0.15),
            theme.warning,
        ));
    }
    if let Some(until_ms) = item.snoozed_until_ms.filter(|&u| u > now_ms) {
        let snooze_lbl =
            format_wait_due_label_with_offset(until_ms, now_ms, tz_offset_minutes, locale);
        meta_line = meta_line.child(badge_pill(
            locale.tr_fmt(
                "Snoozed · {time}",
                "延后至 · {time}",
                "延後至 · {time}",
                &[("time", snooze_lbl)],
            ),
            theme.surface_subtle,
            theme.fg_secondary,
        ));
    }

    let reveal_hl = sig.reveal_highlight_active.get();
    let mut title_block = view()
        .w_full()
        .gap(px(5.0))
        .rounded(px(9.0))
        .transition_colors()
        .duration(240.0)
        .border_1()
        .border_color(if reveal_hl {
            with_alpha(pal.accent, 0.38)
        } else {
            Hsla::transparent_black()
        })
        .bg(if reveal_hl {
            with_alpha(pal.accent, if theme.dark { 0.14 } else { 0.09 })
        } else {
            Hsla::transparent_black()
        });
    if reveal_hl {
        title_block = title_block.px(px(8.0)).py(px(6.0));
    }

    body = body.child(
        title_block
            .child(
                text(item.title.clone())
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
            )
            .child(meta_line),
    );

    // 2. Status selector + Snooze + Quick Complete action bar
    let mut action_bar = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(
            button()
                .on_press(move || {
                    sig.item_detail_snooze_menu_open.set(false);
                    sig.item_detail_status_menu_open
                        .set(!sig.item_detail_status_menu_open.get_untracked());
                })
                .h(px(28.0))
                .px(px(9.0))
                .rounded(px(8.0))
                .bg(if status_menu_open {
                    theme.surface_active
                } else {
                    theme.surface_subtle
                })
                .border_1()
                .border_color(if status_menu_open {
                    with_alpha(theme.primary, 0.35)
                } else {
                    theme.border_subtle
                })
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(render_item_status_icon(item.status, pal, theme))
                .child(
                    text(item_status_label(item.status, locale))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                )
                .child(
                    svg(if status_menu_open {
                        icons::chevron_up()
                    } else {
                        icons::chevron_down()
                    })
                    .size(px(11.0))
                    .text_color(theme.fg_muted),
                ),
        );

    if item.status.is_open() {
        action_bar = action_bar.child(pill_button(
            locale.tr("Snooze", "稍后提醒", "稍後提醒"),
            Some(icons::clock()),
            if snooze_menu_open {
                theme.surface_active
            } else {
                theme.surface_subtle
            },
            theme.surface_hover,
            if snooze_menu_open {
                theme.primary
            } else {
                theme.fg_secondary
            },
            None,
            move || {
                sig.item_detail_status_menu_open.set(false);
                sig.item_detail_snooze_menu_open
                    .set(!sig.item_detail_snooze_menu_open.get_untracked());
            },
        ));

        let b_done = bridge.clone();
        let bid_done = bot.id.clone();
        let iid_done = item.id.clone();
        action_bar = action_bar.child(pill_button(
            locale.tr("Done", "完成", "完成"),
            Some(icons::check()),
            with_alpha(theme.success, 0.14),
            with_alpha(theme.success, 0.24),
            theme.success,
            None,
            move || {
                b_done.send(BotSpaceCommand::UpdateItemStatus {
                    bot_id: bid_done.clone(),
                    item_id: iid_done.clone(),
                    status: BotItemStatus::Done,
                });
            },
        ));
    }
    body = body.child(action_bar);

    // Inline status picker dropdown
    if status_menu_open {
        let mut picker = view()
            .w_full()
            .p(px(5.0))
            .rounded(px(9.0))
            .bg(theme.surface_elevated)
            .border_1()
            .border_color(theme.border_subtle)
            .gap(px(2.0));
        for candidate in ALL_ITEM_STATUSES {
            let is_cur = candidate == item.status;
            let b_st = bridge.clone();
            let bid_st = bot.id.clone();
            let iid_st = item.id.clone();
            picker = picker.child(
                button()
                    .on_press(move || {
                        sig.item_detail_status_menu_open.set(false);
                        if !is_cur {
                            b_st.send(BotSpaceCommand::UpdateItemStatus {
                                bot_id: bid_st.clone(),
                                item_id: iid_st.clone(),
                                status: candidate,
                            });
                        }
                    })
                    .w_full()
                    .h(px(28.0))
                    .px(px(7.0))
                    .rounded(px(6.0))
                    .bg(if is_cur {
                        theme.surface_active
                    } else {
                        Hsla::transparent_black()
                    })
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(render_item_status_icon(candidate, pal, theme))
                            .child(
                                text(item_status_label(candidate, locale))
                                    .text_size(px(12.0))
                                    .font_weight(if is_cur {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(theme.fg),
                            ),
                    )
                    .child(when(
                        move || is_cur,
                        move || svg(icons::check()).size(px(12.0)).text_color(theme.primary),
                    )),
            );
        }
        body = body.child(picker);
    }

    // Inline snooze preset picker
    if snooze_menu_open && item.status.is_open() {
        let mut strip = view()
            .w_full()
            .p(px(7.0))
            .rounded(px(9.0))
            .bg(theme.surface_elevated)
            .border_1()
            .border_color(theme.border_subtle)
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(5.0));
        for preset in &snooze_presets {
            let b_snz = bridge.clone();
            let bid_snz = bot.id.clone();
            let iid_snz = item.id.clone();
            let preset_key = preset.key.clone();
            let until_ms = preset.until_ms;
            strip = strip.child(pill_button(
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
                    sig.item_detail_snooze_menu_open.set(false);
                    b_snz.send(BotSpaceCommand::SnoozeItem {
                        bot_id: bid_snz.clone(),
                        item_id: iid_snz.clone(),
                        until_ms: effective_until_ms,
                    });
                },
            ));
        }
        body = body.child(strip);
    }

    // 3. Linked resources: PRs, Issues, Workers / Managed sessions, Source topic
    let mut link_chips: Vec<AnyElement> = Vec::new();
    for pr in item.linked_pr_refs.iter().filter(|pr| pr.number > 0) {
        let label = format_pr_ref_badge(pr.number);
        if let Some(url) = validated_web_url(pr.url.as_deref()) {
            let b_pr = bridge.clone();
            link_chips.push(
                pill_button(
                    label,
                    Some(icons::external_link()),
                    with_alpha(theme.primary, 0.12),
                    with_alpha(theme.primary, 0.22),
                    theme.primary,
                    None,
                    move || b_pr.send(BotSpaceCommand::OpenExternalUrl(url.clone())),
                )
                .into_element(),
            );
        } else {
            link_chips.push(
                badge_pill(label, with_alpha(theme.primary, 0.11), theme.primary).into_element(),
            );
        }
    }
    for issue in item.linked_issue_refs.iter().filter(|iss| iss.number > 0) {
        let label = format!("Issue #{}", issue.number);
        if let Some(url) = validated_web_url(issue.url.as_deref()) {
            let b_iss = bridge.clone();
            link_chips.push(
                pill_button(
                    label,
                    Some(icons::external_link()),
                    theme.surface_subtle,
                    theme.surface_hover,
                    theme.fg_secondary,
                    None,
                    move || b_iss.send(BotSpaceCommand::OpenExternalUrl(url.clone())),
                )
                .into_element(),
            );
        } else {
            link_chips
                .push(badge_pill(label, theme.surface_subtle, theme.fg_secondary).into_element());
        }
    }
    // Linked active workers
    for worker in status.active_workers.iter().filter(|w| {
        w.item_id.as_ref() == Some(&item.id)
            || item.linked_delegation_ids.contains(&w.delegation_id)
    }) {
        if let Some(sid) = worker.child_session_id.clone() {
            let b_w = bridge.clone();
            link_chips.push(
                pill_button(
                    worker.title.clone(),
                    Some(icons::terminal()),
                    theme.surface_subtle,
                    theme.surface_hover,
                    theme.fg_secondary,
                    None,
                    move || b_w.send(BotSpaceCommand::OpenWorkerSession(sid.clone())),
                )
                .into_element(),
            );
        }
    }
    // Linked managed sessions
    for managed in status
        .managed_sessions
        .iter()
        .filter(|m| m.item_id.as_ref() == Some(&item.id))
    {
        let sid = managed.session_id.clone();
        let b_m = bridge.clone();
        link_chips.push(
            pill_button(
                managed.title.clone(),
                Some(icons::git_branch()),
                theme.surface_subtle,
                theme.surface_hover,
                theme.fg_secondary,
                None,
                move || b_m.send(BotSpaceCommand::OpenWorkerSession(sid.clone())),
            )
            .into_element(),
        );
    }
    // Source/asking topic jump chip (prefer active live NeedsYou/asking topic over archived or origin)
    let topics = snap.topics_for_bot(&bot.id);
    let is_active_topic_or_home = |sid: &VibexSessionId| {
        topics
            .iter()
            .find(|t| &t.session_id == sid)
            .is_some_and(|t| t.archived_at_ms.is_none())
            || (bot.home_session_id.as_ref() == Some(sid)
                && !topics
                    .iter()
                    .any(|t| &t.session_id == sid && t.archived_at_ms.is_some()))
    };
    if let Some(topic_sid) = linked_needs_you
        .map(|e| &e.session_id)
        .filter(|sid| is_active_topic_or_home(sid))
        .or_else(|| {
            item.question
                .as_ref()
                .and_then(|q| q.session_id.as_ref())
                .filter(|sid| is_active_topic_or_home(sid))
        })
        .or_else(|| {
            item.origin_session_id
                .as_ref()
                .filter(|sid| is_active_topic_or_home(sid))
        })
        .or_else(|| item.question.as_ref().and_then(|q| q.session_id.as_ref()))
        .or(item.origin_session_id.as_ref())
    {
        let topic_label = topics
            .iter()
            .find(|t| &t.session_id == topic_sid)
            .map(|t| direct_topic_display_title(t, &bot.name, locale))
            .or_else(|| {
                (bot.home_session_id.as_ref() == Some(topic_sid))
                    .then(|| locale.tr("Main", "主话题", "主話題").to_string())
            });
        if let Some(lbl) = topic_label {
            let b_top = bridge.clone();
            let bid_top = bot.id.clone();
            let sid_top = topic_sid.clone();
            link_chips.push(
                pill_button(
                    locale.tr_fmt(
                        "Topic · {name}",
                        "来源话题 · {name}",
                        "來源話題 · {name}",
                        &[("name", lbl)],
                    ),
                    Some(icons::message_circle()),
                    theme.surface_subtle,
                    theme.surface_hover,
                    theme.fg_secondary,
                    None,
                    move || {
                        b_top.send(BotSpaceCommand::SelectBotTopic {
                            bot_id: bid_top.clone(),
                            session_id: sid_top.clone(),
                        });
                    },
                )
                .into_element(),
            );
        }
    }

    if !link_chips.is_empty() {
        let mut chip_row = view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(5.0));
        for chip in link_chips {
            chip_row = chip_row.child(chip);
        }
        body = body.child(chip_row);
    }

    // 4. Highlighted Needs You Q&A / Approval / Cloud Assistant / Colleague Peer Decision card
    if let Some(cloud_entry) = linked_needs_you
        && let Some(ref cloud_payload) = cloud_entry.cloud_action
    {
        body = body.child(crate::cloud_assistant::render_cloud_needs_you_card(
            cloud_entry,
            cloud_payload,
            locale,
            theme,
            bridge.clone(),
        ));
    } else if let Some(peer_entry) = linked_needs_you
        && let Some(collab_id) = peer_entry.peer_collaboration_id.clone()
    {
        let recipient = crate::colleague_link::readable_peer_recipient_label(
            peer_entry.peer_recipient_label.as_deref(),
            peer_entry.source_instance_label.as_deref(),
            peer_entry.source_instance_id.as_deref(),
            locale,
        );
        let action_kind = peer_entry
            .peer_action_kind
            .unwrap_or(vibex_core::PeerNeedsYouActionKind::AnswerColleagueQuestion);
        let inbound_record = snap
            .peer_inbound_collaborations
            .iter()
            .find(|r| r.id == collab_id);
        let initial_draft = peer_entry
            .peer_reply_draft
            .clone()
            .or_else(|| inbound_record.and_then(|r| r.draft_reply.clone()))
            .unwrap_or_default();
        if !sig
            .peer_reply_drafts
            .with_untracked(|m| m.contains_key(&collab_id))
        {
            sig.peer_reply_drafts.update(|m| {
                m.insert(collab_id.clone(), initial_draft.clone());
            });
        }

        let context_banner = locale.tr_fmt(
            "From {name} · Reply is sent only after you confirm",
            "来自 {name} · 仅在你确认后发给对方",
            "來自 {name} · 僅在你確認後發給對方",
            &[("name", recipient.clone())],
        );

        let mut peer_card = view()
            .w_full()
            .p(px(11.0))
            .rounded(px(11.0))
            .bg(with_alpha(
                theme.warning,
                if theme.dark { 0.13 } else { 0.08 },
            ))
            .border_1()
            .border_color(with_alpha(theme.warning, 0.30))
            .gap(px(8.0))
            .child(
                view()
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
                            .gap(px(5.0))
                            .child(
                                svg(icons::link_chain())
                                    .size(px(12.5))
                                    .flex_shrink_0()
                                    .text_color(theme.warning),
                            )
                            .child(
                                text(context_banner)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.warning)
                                    .truncate(),
                            ),
                    )
                    .child(badge_pill(
                        crate::colleague_link::peer_needs_you_kind_label(action_kind, locale),
                        theme.surface_card,
                        theme.fg_secondary,
                    )),
            );

        if let Some(warning) = peer_entry
            .peer_redaction_warning
            .as_deref()
            .filter(|w| !w.trim().is_empty())
        {
            peer_card = peer_card.child(
                view()
                    .w_full()
                    .p(px(8.0))
                    .rounded(px(8.0))
                    .bg(with_alpha(theme.danger, 0.12))
                    .border_1()
                    .border_color(with_alpha(theme.danger, 0.30))
                    .flex_row()
                    .items_start()
                    .gap(px(6.0))
                    .child(
                        svg(icons::shield_alert())
                            .size(px(12.5))
                            .mt(px(1.5))
                            .flex_shrink_0()
                            .text_color(theme.danger),
                    )
                    .child(
                        text(format!(
                            "{} ({})",
                            locale.tr(
                                "Possible secret detected; masked and held for your review.",
                                "检测到疑似密钥或令牌，已自动遮蔽并转为人工审发。",
                                "偵測到疑似金鑰或權杖，已自動遮蔽並轉為人工審發。",
                            ),
                            warning
                        ))
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.0))
                        .text_color(theme.danger),
                    ),
            );
        }

        if let Some(prompt) = item
            .question
            .as_ref()
            .map(|q| crate::colleague_link::sanitize_peer_needs_you_text(&q.prompt))
            .filter(|s| !s.is_empty())
        {
            peer_card = peer_card.child(render_compact_bot_markdown(
                &prompt,
                12.5,
                18.5,
                theme.fg,
                bridge.clone(),
            ));
        }

        match action_kind {
            vibex_core::PeerNeedsYouActionKind::ReviewOutboundDraft
            | vibex_core::PeerNeedsYouActionKind::AnswerColleagueQuestion => {
                if action_kind == vibex_core::PeerNeedsYouActionKind::ReviewOutboundDraft {
                    let cid_preview = collab_id.clone();
                    let b_preview = bridge.clone();
                    peer_card = peer_card.child(dynamic(move || {
                        let draft = sig
                            .peer_reply_drafts
                            .with(|m| m.get(&cid_preview).cloned().unwrap_or_default());
                        if draft.trim().is_empty() {
                            return view().into_element();
                        }
                        view()
                            .w_full()
                            .min_w(px(0.0))
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(8.0))
                            .bg(theme.surface_card)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .child(scroll().w_full().min_w(px(0.0)).max_h(px(180.0)).child(
                                render_compact_bot_markdown(
                                    &draft,
                                    12.0,
                                    18.5,
                                    theme.fg,
                                    b_preview.clone(),
                                ),
                            ))
                            .into_element()
                    }));
                }

                let cid_val = collab_id.clone();
                let cid_chg = collab_id.clone();
                let cid_sub = collab_id.clone();
                let b_sub = bridge.clone();
                let bid_sub = bot.id.clone();

                peer_card = peer_card
                    .child(
                        view()
                            .w_full()
                            .px(px(9.0))
                            .py(px(7.0))
                            .rounded(px(8.0))
                            .bg(theme.surface_card)
                            .border_1()
                            .border_color(theme.border)
                            .child(
                                input()
                                    .w_full()
                                    .min_w(px(0.0))
                                    .min_h(px(54.0))
                                    .max_h(px(160.0))
                                    .multiline(true)
                                    .submit_behavior(|| SubmitBehavior::Newline)
                                    .value(move || {
                                        sig.peer_reply_drafts
                                            .with(|m| m.get(&cid_val).cloned().unwrap_or_default())
                                    })
                                    .placeholder(locale.tr_fmt(
                                        "Write reply to {name}",
                                        "填写回复内容并发送给 {name}",
                                        "填寫回覆內容並傳送給 {name}",
                                        &[("name", recipient.clone())],
                                    ))
                                    .placeholder_color(theme.fg_muted)
                                    .caret_color(theme.primary)
                                    .text_size(px(12.0))
                                    .text_color(theme.fg)
                                    .on_change(move |v: &str| {
                                        sig.peer_reply_drafts.update(|m| {
                                            m.insert(cid_chg.clone(), v.to_string());
                                        });
                                    })
                                    .on_submit(move |v: &str| {
                                        let reply = v.trim().to_string();
                                        if !reply.is_empty() {
                                            b_sub.send(
                                                BotSpaceCommand::ResolvePeerInboundCollaboration {
                                                    bot_id: bid_sub.clone(),
                                                    collaboration_id: cid_sub.clone(),
                                                    action:
                                                        vibex_core::ResolvePeerInboundAction::SendReply {
                                                            text: reply,
                                                        },
                                                },
                                            );
                                        }
                                    }),
                            ),
                    )
                    .child(
                        text(locale.tr(
                            "Enter for newline · Cmd/Ctrl + Enter to send",
                            "Enter 换行 · Cmd/Ctrl + Enter 发送",
                            "Enter 換行 · Cmd/Ctrl + Enter 傳送",
                        ))
                        .text_size(px(10.0))
                        .text_color(theme.fg_muted),
                    );

                let b_send = bridge.clone();
                let bid_send = bot.id.clone();
                let cid_send = collab_id.clone();
                let b_keep = bridge.clone();
                let bid_keep = bot.id.clone();
                let cid_keep = collab_id.clone();
                let b_dec = bridge.clone();
                let bid_dec = bot.id.clone();
                let cid_dec = collab_id.clone();
                let send_lbl = locale.tr_fmt(
                    "Send to {name}",
                    "发给 {name}",
                    "發給 {name}",
                    &[("name", recipient.clone())],
                );

                peer_card = peer_card.child(
                    view()
                        .w_full()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .child(pill_button(
                            send_lbl,
                            Some(icons::check()),
                            theme.primary,
                            theme.primary_hover,
                            theme.primary_fg,
                            None,
                            move || {
                                let reply = sig
                                    .peer_reply_drafts
                                    .with_untracked(|m| {
                                        m.get(&cid_send).cloned().unwrap_or_default()
                                    })
                                    .trim()
                                    .to_string();
                                if !reply.is_empty() {
                                    b_send.send(BotSpaceCommand::ResolvePeerInboundCollaboration {
                                        bot_id: bid_send.clone(),
                                        collaboration_id: cid_send.clone(),
                                        action: vibex_core::ResolvePeerInboundAction::SendReply {
                                            text: reply,
                                        },
                                    });
                                }
                            },
                        ))
                        .child(pill_button(
                            locale.tr("Keep for my Bot only", "仅告知我的 Bot", "僅告知我的 Bot"),
                            None,
                            theme.surface_card,
                            theme.surface_hover,
                            theme.fg,
                            None,
                            move || {
                                let note = sig
                                    .peer_reply_drafts
                                    .with_untracked(|m| {
                                        m.get(&cid_keep).cloned().unwrap_or_default()
                                    })
                                    .trim()
                                    .to_string();
                                b_keep.send(BotSpaceCommand::ResolvePeerInboundCollaboration {
                                    bot_id: bid_keep.clone(),
                                    collaboration_id: cid_keep.clone(),
                                    action:
                                        vibex_core::ResolvePeerInboundAction::KeepInternalOnly {
                                            note: if note.is_empty() {
                                                "Kept internal by owner.".to_string()
                                            } else {
                                                note
                                            },
                                        },
                                });
                            },
                        ))
                        .child(pill_button(
                            locale.tr("Decline", "婉拒", "婉拒"),
                            None,
                            theme.surface_card,
                            theme.surface_hover,
                            theme.fg_secondary,
                            None,
                            move || {
                                b_dec.send(BotSpaceCommand::ResolvePeerInboundCollaboration {
                                    bot_id: bid_dec.clone(),
                                    collaboration_id: cid_dec.clone(),
                                    action: vibex_core::ResolvePeerInboundAction::Decline {
                                        polite_note: None,
                                    },
                                });
                            },
                        )),
                );
            }
            vibex_core::PeerNeedsYouActionKind::ApproveConsensus => {
                if let Some(prop) = inbound_record.and_then(|r| r.consensus.as_ref()) {
                    let mut prop_box = view()
                        .w_full()
                        .p(px(9.0))
                        .rounded(px(8.0))
                        .bg(theme.surface_card)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .gap(px(5.0))
                        .child(render_compact_bot_markdown(
                            &prop.summary,
                            12.0,
                            18.5,
                            theme.fg,
                            bridge.clone(),
                        ));
                    if !prop.responder_actions.is_empty() {
                        prop_box = prop_box.child(
                            text(format!(
                                "{}: {}",
                                locale.tr("Your side", "我方拟执行", "我方擬執行"),
                                prop.responder_actions.join(" · ")
                            ))
                            .text_size(px(11.0))
                            .text_color(theme.fg_secondary),
                        );
                    }
                    if !prop.initiator_actions.is_empty() {
                        prop_box = prop_box.child(
                            text(format!(
                                "{}: {}",
                                locale.tr_fmt(
                                    "{name}'s side",
                                    "{name} 拟执行",
                                    "{name} 擬執行",
                                    &[("name", recipient.clone())],
                                ),
                                prop.initiator_actions.join(" · ")
                            ))
                            .text_size(px(11.0))
                            .text_color(theme.fg_secondary),
                        );
                    }
                    peer_card = peer_card.child(prop_box);
                }

                let edit_open = sig
                    .peer_consensus_edit_open
                    .with(|set| set.contains(&collab_id));
                if edit_open {
                    let cid_fb_val = collab_id.clone();
                    let cid_fb_chg = collab_id.clone();
                    let cid_fb_sub = collab_id.clone();
                    let cid_fb_btn = collab_id.clone();
                    let b_fb_sub = bridge.clone();
                    let bid_fb_sub = bot.id.clone();
                    let b_fb_btn = bridge.clone();
                    let bid_fb_btn = bot.id.clone();
                    peer_card = peer_card.child(
                        view()
                            .w_full()
                            .gap(px(6.0))
                            .child(
                                view()
                                    .w_full()
                                    .px(px(9.0))
                                    .py(px(6.0))
                                    .rounded(px(8.0))
                                    .bg(theme.surface_card)
                                    .border_1()
                                    .border_color(theme.border)
                                    .child(
                                        input()
                                            .w_full()
                                            .min_w(px(0.0))
                                            .min_h(px(40.0))
                                            .multiline(true)
                                            .submit_behavior(|| SubmitBehavior::Newline)
                                            .value(move || {
                                                sig.peer_consensus_feedback.with(|m| {
                                                    m.get(&cid_fb_val)
                                                        .cloned()
                                                        .unwrap_or_default()
                                                })
                                            })
                                            .placeholder(locale.tr(
                                                "Describe what should be revised before approving",
                                                "填写退回修改意见，发回双方继续对齐",
                                                "填寫退回修改意見，發回雙方繼續對齊",
                                            ))
                                            .placeholder_color(theme.fg_muted)
                                            .caret_color(theme.primary)
                                            .text_size(px(12.0))
                                            .text_color(theme.fg)
                                            .on_change(move |v: &str| {
                                                sig.peer_consensus_feedback.update(|m| {
                                                    m.insert(cid_fb_chg.clone(), v.to_string());
                                                });
                                            })
                                            .on_submit(move |v: &str| {
                                                let fb = v.trim().to_string();
                                                if !fb.is_empty() {
                                                    b_fb_sub.send(
                                                        BotSpaceCommand::ResolvePeerInboundCollaboration {
                                                            bot_id: bid_fb_sub.clone(),
                                                            collaboration_id: cid_fb_sub.clone(),
                                                            action: vibex_core::ResolvePeerInboundAction::RequestConsensusChanges {
                                                                feedback: fb,
                                                            },
                                                        },
                                                    );
                                                }
                                            }),
                                    ),
                            )
                            .child(
                                view()
                                    .w_full()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.0))
                                    .child(
                                        text(locale.tr(
                                            "Enter for newline · Cmd/Ctrl + Enter to return",
                                            "Enter 换行 · Cmd/Ctrl + Enter 退回",
                                            "Enter 換行 · Cmd/Ctrl + Enter 退回",
                                        ))
                                        .text_size(px(10.0))
                                        .text_color(theme.fg_muted),
                                    )
                                    .child(pill_button(
                                        locale.tr("Send revision", "发送修改意见", "傳送修改意見"),
                                        None,
                                        theme.primary,
                                        theme.primary_hover,
                                        theme.primary_fg,
                                        None,
                                        move || {
                                            let fb = sig
                                                .peer_consensus_feedback
                                                .with_untracked(|m| {
                                                    m.get(&cid_fb_btn)
                                                        .cloned()
                                                        .unwrap_or_default()
                                                })
                                                .trim()
                                                .to_string();
                                            if !fb.is_empty() {
                                                b_fb_btn.send(
                                                    BotSpaceCommand::ResolvePeerInboundCollaboration {
                                                        bot_id: bid_fb_btn.clone(),
                                                        collaboration_id: cid_fb_btn.clone(),
                                                        action: vibex_core::ResolvePeerInboundAction::RequestConsensusChanges {
                                                            feedback: fb,
                                                        },
                                                    },
                                                );
                                            }
                                        },
                                    )),
                            ),
                    );
                }

                let b_ok = bridge.clone();
                let bid_ok = bot.id.clone();
                let cid_ok = collab_id.clone();
                let b_plan = bridge.clone();
                let bid_plan = bot.id.clone();
                let cid_plan = collab_id.clone();
                let cid_toggle = collab_id.clone();
                let b_dec = bridge.clone();
                let bid_dec = bot.id.clone();
                let cid_dec = collab_id.clone();
                peer_card = peer_card.child(
                    view()
                        .w_full()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .child(pill_button(
                            locale.tr("Approve & start", "同意并开工", "同意並開工"),
                            Some(icons::check()),
                            theme.primary,
                            theme.primary_hover,
                            theme.primary_fg,
                            None,
                            move || {
                                b_ok.send(BotSpaceCommand::ResolvePeerInboundCollaboration {
                                    bot_id: bid_ok.clone(),
                                    collaboration_id: cid_ok.clone(),
                                    action: vibex_core::ResolvePeerInboundAction::ApproveConsensus,
                                });
                            },
                        ))
                        .child(pill_button(
                            locale.tr("Approve plan only", "仅同意方案", "僅同意方案"),
                            None,
                            theme.surface_card,
                            theme.surface_hover,
                            theme.fg,
                            None,
                            move || {
                                b_plan.send(BotSpaceCommand::ResolvePeerInboundCollaboration {
                                    bot_id: bid_plan.clone(),
                                    collaboration_id: cid_plan.clone(),
                                    action:
                                        vibex_core::ResolvePeerInboundAction::ApproveConsensusPlanOnly,
                                });
                            },
                        ))
                        .child(pill_button(
                            locale.tr("Request changes", "退回修改", "退回修改"),
                            None,
                            theme.surface_card,
                            theme.surface_hover,
                            theme.fg,
                            None,
                            move || {
                                sig.peer_consensus_edit_open.update(|set| {
                                    if !set.remove(&cid_toggle) {
                                        set.insert(cid_toggle.clone());
                                    }
                                });
                            },
                        ))
                        .child(pill_button(
                            locale.tr("Decline", "婉拒", "婉拒"),
                            None,
                            theme.surface_card,
                            theme.surface_hover,
                            theme.fg_secondary,
                            None,
                            move || {
                                b_dec.send(BotSpaceCommand::ResolvePeerInboundCollaboration {
                                    bot_id: bid_dec.clone(),
                                    collaboration_id: cid_dec.clone(),
                                    action: vibex_core::ResolvePeerInboundAction::Decline {
                                        polite_note: None,
                                    },
                                });
                            },
                        )),
                );
            }
            vibex_core::PeerNeedsYouActionKind::ClaimHandoffTask => {
                peer_card = peer_card.child(
                    text(locale.tr(
                        "Claiming runs locally under your Bot's authority only. Linked peers never gain local file access.",
                        "接下后仅由你本机的 Bot 在你的权限内执行，不会向对方开放本地文件访问。",
                        "接下後僅由你本機的 Bot 在你的權限內執行，不會向對方開放本機檔案存取。",
                    ))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted),
                );
                if !snap.projects.is_empty() {
                    let selected_proj = sig
                        .peer_handoff_projects
                        .with(|m| m.get(&collab_id).cloned().flatten());
                    let mut proj_chips = view().flex_row().flex_wrap().items_center().gap(px(4.0));
                    {
                        let cid_def = collab_id.clone();
                        proj_chips = proj_chips.child(crate::controls::choice_pill(
                            locale.tr("Default workspace", "默认工作区", "預設工作區"),
                            selected_proj.is_none(),
                            theme.primary,
                            with_alpha(theme.primary, 0.14),
                            theme,
                            move || {
                                sig.peer_handoff_projects.update(|m| {
                                    m.insert(cid_def.clone(), None);
                                });
                            },
                        ));
                    }
                    for project in &snap.projects {
                        let pid = project.id.clone();
                        let cid_p = collab_id.clone();
                        let is_picked = selected_proj.as_ref() == Some(&pid);
                        proj_chips = proj_chips.child(crate::controls::choice_pill(
                            project.name.clone(),
                            is_picked,
                            theme.primary,
                            with_alpha(theme.primary, 0.14),
                            theme,
                            move || {
                                sig.peer_handoff_projects.update(|m| {
                                    m.insert(cid_p.clone(), Some(pid.clone()));
                                });
                            },
                        ));
                    }
                    peer_card = peer_card.child(
                        view()
                            .w_full()
                            .gap(px(4.0))
                            .child(
                                text(locale.tr(
                                    "Target local project (optional)",
                                    "目标本地项目（可选）",
                                    "目標本機專案（可選）",
                                ))
                                .text_size(px(10.5))
                                .text_color(theme.fg_muted),
                            )
                            .child(proj_chips),
                    );
                }
                let b_run = bridge.clone();
                let bid_run = bot.id.clone();
                let cid_run = collab_id.clone();
                let b_queue = bridge.clone();
                let bid_queue = bot.id.clone();
                let cid_queue = collab_id.clone();
                let b_dec = bridge.clone();
                let bid_dec = bot.id.clone();
                let cid_dec = collab_id.clone();
                peer_card = peer_card.child(
                    view()
                        .w_full()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .child(pill_button(
                            locale.tr(
                                "Claim & run with my Bot",
                                "接下并交给我的 Bot",
                                "接下並交給我的 Bot",
                            ),
                            Some(icons::play()),
                            theme.primary,
                            theme.primary_hover,
                            theme.primary_fg,
                            None,
                            move || {
                                let target_project_id = sig
                                    .peer_handoff_projects
                                    .with_untracked(|m| m.get(&cid_run).cloned().flatten());
                                b_run.send(BotSpaceCommand::ResolvePeerInboundCollaboration {
                                    bot_id: bid_run.clone(),
                                    collaboration_id: cid_run.clone(),
                                    action: vibex_core::ResolvePeerInboundAction::ClaimHandoff {
                                        run_immediately: true,
                                        target_project_id,
                                    },
                                });
                            },
                        ))
                        .child(pill_button(
                            locale.tr("Save to backlog", "先收进待办", "先收進待辦"),
                            None,
                            theme.surface_card,
                            theme.surface_hover,
                            theme.fg,
                            None,
                            move || {
                                let target_project_id = sig
                                    .peer_handoff_projects
                                    .with_untracked(|m| m.get(&cid_queue).cloned().flatten());
                                b_queue.send(BotSpaceCommand::ResolvePeerInboundCollaboration {
                                    bot_id: bid_queue.clone(),
                                    collaboration_id: cid_queue.clone(),
                                    action: vibex_core::ResolvePeerInboundAction::ClaimHandoff {
                                        run_immediately: false,
                                        target_project_id,
                                    },
                                });
                            },
                        ))
                        .child(pill_button(
                            locale.tr("Decline", "婉拒", "婉拒"),
                            None,
                            theme.surface_card,
                            theme.surface_hover,
                            theme.fg_secondary,
                            None,
                            move || {
                                b_dec.send(BotSpaceCommand::ResolvePeerInboundCollaboration {
                                    bot_id: bid_dec.clone(),
                                    collaboration_id: cid_dec.clone(),
                                    action: vibex_core::ResolvePeerInboundAction::Decline {
                                        polite_note: None,
                                    },
                                });
                            },
                        )),
                );
            }
        }

        body = body.child(peer_card);
    } else {
        // 4. Standard Highlighted Needs You Q&A / Approval card
        let question_prompt = item
            .question
            .as_ref()
            .map(|q| q.prompt.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                linked_needs_you
                    .and_then(|e| e.question_detail.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
            });
        let question_detail = item
            .question
            .as_ref()
            .and_then(|q| q.detail.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| {
                linked_needs_you
                    .map(|e| e.detail.trim())
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
            });
        let quick_options: Vec<String> = item
            .question
            .as_ref()
            .filter(|q| !q.options.is_empty())
            .map(|q| q.options.clone())
            .or_else(|| {
                linked_needs_you
                    .filter(|e| !e.options.is_empty())
                    .map(|e| e.options.clone())
            })
            .unwrap_or_default();
        let approval_request_id = item
            .question
            .as_ref()
            .and_then(|q| q.approval_request_id.clone())
            .or_else(|| linked_needs_you.and_then(|e| e.approval_request_id.clone()));

        if question_prompt.is_some() || !quick_options.is_empty() || approval_request_id.is_some() {
            let mut qa_card = view()
                .w_full()
                .p(px(10.0))
                .rounded(px(10.0))
                .bg(with_alpha(
                    theme.warning,
                    if theme.dark { 0.13 } else { 0.08 },
                ))
                .border_1()
                .border_color(with_alpha(theme.warning, 0.28))
                .gap(px(6.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            svg(icons::alert_triangle())
                                .size(px(12.5))
                                .text_color(theme.warning),
                        )
                        .child(
                            text(locale.tr(
                                "Waiting on your decision",
                                "等待你的确认",
                                "等待你的確認",
                            ))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.warning),
                        ),
                );

            if let Some(prompt) = question_prompt {
                qa_card = qa_card.child(render_compact_bot_markdown(
                    &prompt,
                    12.5,
                    18.5,
                    theme.fg,
                    bridge.clone(),
                ));
            }
            if let Some(detail_txt) = question_detail {
                qa_card = qa_card.child(render_compact_bot_markdown(
                    &detail_txt,
                    11.5,
                    17.5,
                    theme.fg_secondary,
                    bridge.clone(),
                ));
            }

            if let Some(req_id) = approval_request_id
                && let Some(sid) = reply_session_id.clone()
            {
                let is_remote = linked_needs_you.is_some_and(|e| e.source_instance_id.is_some());
                let b_deny = bridge.clone();
                let bid_deny = bot.id.clone();
                let sid_deny = sid.clone();
                let rid_deny = req_id.clone();
                let b_allow = bridge.clone();
                let bid_allow = bot.id.clone();
                let sid_allow = sid;
                let rid_allow = req_id;
                qa_card = qa_card.child(
                    view()
                        .w_full()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(5.0))
                        .child(pill_button(
                            locale.tr("Deny", "拒绝", "拒絕"),
                            None,
                            theme.surface_card,
                            theme.surface_hover,
                            theme.fg_secondary,
                            None,
                            move || {
                                if is_remote {
                                    b_deny.send(BotSpaceCommand::ResolveRemoteApproval {
                                        bot_id: bid_deny.clone(),
                                        local_approval_id: rid_deny.clone(),
                                        response: PermissionResponseKind::Deny,
                                    });
                                } else {
                                    b_deny.send(BotSpaceCommand::ResolvePermission {
                                        bot_id: bid_deny.clone(),
                                        session_id: sid_deny.clone(),
                                        request_id: rid_deny.clone(),
                                        response: PermissionResponseKind::Deny,
                                    });
                                }
                            },
                        ))
                        .child(gradient_button(
                            locale.tr("Allow", "允许执行", "允許執行"),
                            Some(icons::check()),
                            pal.grad_from,
                            pal.grad_to,
                            pal.bubble_fg,
                            false,
                            move || {
                                if is_remote {
                                    b_allow.send(BotSpaceCommand::ResolveRemoteApproval {
                                        bot_id: bid_allow.clone(),
                                        local_approval_id: rid_allow.clone(),
                                        response: PermissionResponseKind::Approve,
                                    });
                                } else {
                                    b_allow.send(BotSpaceCommand::ResolvePermission {
                                        bot_id: bid_allow.clone(),
                                        session_id: sid_allow.clone(),
                                        request_id: rid_allow.clone(),
                                        response: PermissionResponseKind::Approve,
                                    });
                                }
                            },
                        )),
                );
            } else if !quick_options.is_empty()
                && let Some(sid) = reply_session_id.clone()
            {
                let mut opts_row = view()
                    .w_full()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.0));
                for (idx, opt) in quick_options.iter().enumerate() {
                    let b_opt = bridge.clone();
                    let bid_opt = bot.id.clone();
                    let iid_opt = item.id.clone();
                    let sid_opt = sid.clone();
                    let title_opt = item.title.clone();
                    let reply_opt = opt.clone();
                    let is_recommended = idx == 0;
                    opts_row = opts_row.child(pill_button(
                        opt.clone(),
                        None,
                        if is_recommended {
                            pal.soft_tint
                        } else {
                            theme.surface_card
                        },
                        theme.surface_hover,
                        if is_recommended {
                            pal.accent
                        } else {
                            theme.fg_secondary
                        },
                        None,
                        move || {
                            b_opt.send(BotSpaceCommand::ReplyNeedsYouItem {
                                bot_id: bid_opt.clone(),
                                item_id: iid_opt.clone(),
                                session_id: sid_opt.clone(),
                                item_title: title_opt.clone(),
                                reply_text: reply_opt.clone(),
                            });
                        },
                    ));
                }
                qa_card = qa_card.child(opts_row);
            }

            body = body.child(qa_card);
        }
    }

    // 5. Full summary & context card
    let summary_body: AnyElement = if let Some(summary_txt) = item
        .summary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        render_compact_bot_markdown(summary_txt, 12.0, 18.5, theme.fg_secondary, bridge.clone())
            .into_element()
    } else {
        text(locale.tr(
            "No additional summary recorded yet.",
            "暂无补充摘要。",
            "尚無補充摘要。",
        ))
        .text_size(px(12.0))
        .text_color(theme.fg_muted)
        .into_element()
    };
    body = body.child(
        card_box(theme)
            .child(section_header(
                locale.tr("Summary", "摘要与上下文", "摘要與上下文"),
                theme,
            ))
            .child(summary_body),
    );

    // 6. Pinned bottom reply bar for open items
    let mut root = view()
        .relative()
        .w_full()
        .h_full()
        .bg(theme.inspector_bg)
        .border_l_1()
        .border_color(theme.border_subtle)
        .child(header_bar)
        .child(scroll().flex_1().min_h(px(0.0)).child(body));

    if item.status.is_open()
        && let Some(sid_reply) = reply_session_id
    {
        let placeholder = locale.tr_fmt(
            "Reply about #{number}",
            "回复关于 #{number}",
            "回覆關於 #{number}",
            &[("number", item.number.to_string())],
        );
        let b_submit = bridge.clone();
        let bid_submit = bot.id.clone();
        let iid_submit = item.id.clone();
        let sid_submit = sid_reply.clone();
        let title_submit = item.title.clone();

        let b_send = bridge;
        let bid_send = bot.id.clone();
        let iid_send = item.id.clone();
        let sid_send = sid_reply;
        let title_send = item.title.clone();

        root = root.child(
            view()
                .w_full()
                .flex_shrink_0()
                .px(px(12.0))
                .py(px(10.0))
                .border_t_1()
                .border_color(theme.border_subtle)
                .bg(theme.inspector_bg)
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(32.0))
                        .px(px(10.0))
                        .rounded(px(9.0))
                        .bg(theme.surface_subtle)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .justify_center()
                        .child(
                            input()
                                .w_full()
                                .min_w(px(0.0))
                                .value(move || sig.item_detail_reply_draft.get())
                                .placeholder(placeholder)
                                .placeholder_color(theme.fg_muted)
                                .caret_color(theme.primary)
                                .text_size(px(12.0))
                                .text_color(theme.fg)
                                .on_change(move |v: &str| {
                                    sig.item_detail_reply_draft.set(v.to_string())
                                })
                                .on_submit(move |v: &str| {
                                    let reply_text = v.trim().to_string();
                                    if !reply_text.is_empty() {
                                        sig.item_detail_reply_draft.set(String::new());
                                        b_submit.send(BotSpaceCommand::ReplyNeedsYouItem {
                                            bot_id: bid_submit.clone(),
                                            item_id: iid_submit.clone(),
                                            session_id: sid_submit.clone(),
                                            item_title: title_submit.clone(),
                                            reply_text,
                                        });
                                    }
                                }),
                        ),
                )
                .child(icon_btn(
                    icons::arrow_up(),
                    28.0,
                    13.5,
                    theme.primary_fg,
                    theme.primary_hover,
                    Some(theme.primary),
                    move || {
                        let reply_text = sig
                            .item_detail_reply_draft
                            .get_untracked()
                            .trim()
                            .to_string();
                        if !reply_text.is_empty() {
                            sig.item_detail_reply_draft.set(String::new());
                            b_send.send(BotSpaceCommand::ReplyNeedsYouItem {
                                bot_id: bid_send.clone(),
                                item_id: iid_send.clone(),
                                session_id: sid_send.clone(),
                                item_title: title_send.clone(),
                                reply_text,
                            });
                        }
                    },
                )),
        );
    }

    root
}
