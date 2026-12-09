//! Center IM chat stage for Direct Bot conversations, Multi-Bot Group Rooms,
//! and the inline `To:` New Group composer, rendered in Native Shell (`nsh`).

use std::{collections::HashMap, sync::Arc};

use nsh_base::{
    button, input,
    text_view::{MarkdownOptions, text_view},
};
use nsh_core::prelude::*;
use vibex_core::{
    BotAvatar, BotAvatarKind, BotExpressionState, BotId, BotRoomMessage, BotRoomRecord,
    BotRoomSenderKind, BotSoulDriftResolution, BotStatusSnapshot, BotTimelineEventKind,
    BotTimelineEventPayload, ProjectId, TimelinePayload,
};

use crate::{
    avatar::{
        AvatarLiveClock, bot_avatar_circle, bot_avatar_live, bot_avatar_live_passive,
        bot_group_avatar,
    },
    bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot},
    controls::{badge_pill, format_time_hm, gradient_button, icon_btn, pill_button},
    icons,
    runtime_picker::{
        BotRuntimePickerSignals, RuntimePickerMode, render_runtime_config_panel,
        resolve_effective_selection, runtime_status_badge, summarize_runtime,
    },
    theme::{SpaceTheme, avatar_color_label, bot_palette, contrast_fg, species_label, with_alpha},
};

fn make_quote_excerpt(raw: &str) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    let mut chars = collapsed.chars();
    for _ in 0..108 {
        if let Some(ch) = chars.next() {
            out.push(ch);
        } else {
            return out;
        }
    }
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

fn compose_with_quote(body: &str, quote: Option<(String, String)>) -> String {
    let trimmed = body.trim();
    match quote {
        Some((sender, excerpt)) if !excerpt.trim().is_empty() => {
            if sender.trim().is_empty() {
                format!("> {}\n\n{}", excerpt.trim(), trimmed)
            } else {
                format!("> {}: {}\n\n{}", sender.trim(), excerpt.trim(), trimmed)
            }
        }
        _ => trimmed.to_string(),
    }
}

fn render_quote_preview_bar(
    quote: (String, String),
    accent: Hsla,
    soft_tint: Hsla,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    on_dismiss: impl Fn() + 'static,
) -> impl IntoElement {
    let (sender, excerpt) = quote;
    let heading = match locale {
        BotSpaceLocale::En => format!("Replying to {sender}"),
        BotSpaceLocale::ZhCn => format!("回复 {sender}"),
        BotSpaceLocale::ZhTw => format!("回覆 {sender}"),
    };
    view()
        .w_full()
        .max_w(px(760.0))
        .mb(px(6.0))
        .px(px(12.0))
        .py(px(7.0))
        .rounded(px(14.0))
        .bg(soft_tint)
        .flex_row()
        .items_center()
        .gap(px(9.0))
        .child(view().w(px(3.0)).h(px(28.0)).rounded_full().bg(accent))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(1.0))
                .child(
                    text(heading)
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(accent)
                        .truncate(),
                )
                .child(
                    text(excerpt)
                        .text_size(px(12.0))
                        .text_color(theme.fg_secondary)
                        .truncate(),
                ),
        )
        .child(icon_btn(
            icons::x_mark(),
            22.0,
            12.0,
            theme.fg_muted,
            theme.surface_hover,
            None,
            on_dismiss,
        ))
}

fn render_quick_action_row(
    icon: nsh_core::element::ImageSrc,
    label: &str,
    hint: &str,
    accent: Hsla,
    theme: SpaceTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .w_full()
        .px(px(10.0))
        .py(px(7.5))
        .rounded(px(10.0))
        .flex_row()
        .items_center()
        .gap(px(9.0))
        .cursor_pointer()
        .transition_all()
        .duration(120.0)
        .ease_out()
        .hover(move |s| s.bg(theme.surface_hover))
        .active(|s| s.scale(0.99))
        .child(
            view()
                .size(px(26.0))
                .rounded(px(8.0))
                .bg(with_alpha(accent, 0.12))
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .child(svg(icon).size(px(13.5)).text_color(accent)),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(1.0))
                .child(
                    text(label.to_string())
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(
                    text(hint.to_string())
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DirectEntryKind {
    User,
    Bot,
    System,
}

/// Renders the Direct Bot IM conversation stage.
#[allow(clippy::too_many_arguments)]
pub fn render_direct_chat(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    composer_text: Signal<String>,
    reply_quote: Signal<Option<(String, String)>>,
    quick_menu_open: Signal<bool>,
    runtime_menu_open: Signal<bool>,
    runtime_picker: BotRuntimePickerSignals,
    inspector_open: Signal<bool>,
    inspector_tab: Signal<usize>,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let pal = bot_palette(bot.avatar.tile_color, theme.dark);
    let effective_runtime = resolve_effective_selection(
        snap.runtime_catalog.as_ref(),
        snap.active_bot_runtime
            .as_ref()
            .or(bot.default_runtime.as_ref()),
    );
    let pin_key = format!("bot:{}", bot.id.as_str());
    let is_pinned = snap.pinned_keys.iter().any(|k| k == &pin_key);
    let has_soul_drift = snap
        .direct_memory
        .as_ref()
        .is_some_and(|m| m.soul_drift.is_some());
    let has_active_workers = !status.active_workers.is_empty();
    let is_working = matches!(status.expression, BotExpressionState::Working) || snap.is_sending;

    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();

    // 1. Sleek 56px frosted-glass header with clickable Bot identity & quick-jump controls
    let b_pin = bridge.clone();
    let pin_key_cmd = pin_key.clone();
    let subtitle = if bot.paused {
        locale.tr("Paused", "已暂停", "已暫停").to_string()
    } else if is_working {
        locale.tr("Working…", "正在处理…", "正在處理…").to_string()
    } else if !bot.description.trim().is_empty() {
        bot.description.clone()
    } else {
        locale.tr("Online", "在线", "在線").to_string()
    };

    let insp_open = inspector_open.get();
    let insp_tab = inspector_tab.get();

    let header = view()
        .w_full()
        .h(px(56.0))
        .px(px(16.0))
        .bg(theme.glass_header_bg)
        .backdrop_blur(px(18.0))
        .border_b_1()
        .border_color(theme.border_subtle)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            button()
                .on_press(move || {
                    avatar_clock.trigger_happy();
                    if inspector_open.get() && inspector_tab.get() == 0 {
                        inspector_open.set(false);
                    } else {
                        inspector_tab.set(0);
                        inspector_open.set(true);
                    }
                })
                .flex_1()
                .min_w(px(0.0))
                .px(px(6.0))
                .py(px(4.0))
                .rounded(px(12.0))
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .cursor_pointer()
                .transition_all()
                .duration(130.0)
                .ease_out()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(bot_avatar_live_passive(
                    bot.id.as_str(),
                    &bot.avatar,
                    status.expression,
                    40.0,
                    theme.dark,
                    false,
                    avatar_clock,
                ))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(1.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    text(bot.name.clone())
                                        .text_size(px(14.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(when(
                                    move || is_working,
                                    move || {
                                        view()
                                            .size(px(6.5))
                                            .rounded_full()
                                            .bg(pal.accent)
                                            .animate_pulse()
                                    },
                                )),
                        )
                        .child(
                            text(subtitle)
                                .text_size(px(11.5))
                                .text_color(if bot.paused {
                                    theme.warning
                                } else if is_working {
                                    pal.accent
                                } else {
                                    theme.fg_muted
                                })
                                .truncate(),
                        ),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(3.0))
                // Quick-jump to Library / Memory
                .child(
                    view()
                        .relative()
                        .child(icon_btn(
                            icons::book_open(),
                            30.0,
                            14.5,
                            if insp_open && insp_tab == 1 {
                                pal.accent
                            } else {
                                theme.fg_muted
                            },
                            theme.surface_hover,
                            if insp_open && insp_tab == 1 {
                                Some(pal.soft_tint)
                            } else {
                                None
                            },
                            move || {
                                if inspector_open.get() && inspector_tab.get() == 1 {
                                    inspector_open.set(false);
                                } else {
                                    inspector_tab.set(1);
                                    inspector_open.set(true);
                                }
                            },
                        ))
                        .child(when(
                            move || has_soul_drift,
                            move || {
                                view()
                                    .absolute()
                                    .top(px(4.0))
                                    .right(px(4.0))
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(theme.warning)
                            },
                        )),
                )
                // Quick-jump to Computer / Files & Workers
                .child(
                    view()
                        .relative()
                        .child(icon_btn(
                            icons::laptop(),
                            30.0,
                            14.5,
                            if insp_open && insp_tab == 2 {
                                pal.accent
                            } else if has_active_workers {
                                theme.fg_secondary
                            } else {
                                theme.fg_muted
                            },
                            theme.surface_hover,
                            if insp_open && insp_tab == 2 {
                                Some(pal.soft_tint)
                            } else {
                                None
                            },
                            move || {
                                if inspector_open.get() && inspector_tab.get() == 2 {
                                    inspector_open.set(false);
                                } else {
                                    inspector_tab.set(2);
                                    inspector_open.set(true);
                                }
                            },
                        ))
                        .child(when(
                            move || has_active_workers,
                            move || {
                                view()
                                    .absolute()
                                    .top(px(4.0))
                                    .right(px(4.0))
                                    .size(px(6.5))
                                    .rounded_full()
                                    .bg(pal.accent)
                                    .animate_pulse()
                            },
                        )),
                )
                .child(icon_btn(
                    icons::star(is_pinned),
                    30.0,
                    14.5,
                    if is_pinned {
                        theme.warning
                    } else {
                        theme.fg_muted
                    },
                    theme.surface_hover,
                    None,
                    move || b_pin.send(BotSpaceCommand::TogglePin(pin_key_cmd.clone())),
                ))
                .child(icon_btn(
                    icons::panel_right(),
                    30.0,
                    14.5,
                    if insp_open {
                        pal.accent
                    } else {
                        theme.fg_muted
                    },
                    theme.surface_hover,
                    if insp_open { Some(pal.soft_tint) } else { None },
                    move || inspector_open.set(!inspector_open.get()),
                )),
        );

    // 2. Optional banners (Paused / SOUL drift / Active workers)
    let mut banners = view().w_full();
    if bot.paused {
        let b_resume = bridge.clone();
        let bid = bot.id.clone();
        banners = banners.child(
            view()
                .w_full()
                .px(px(20.0))
                .py(px(8.0))
                .bg(with_alpha(theme.warning, 0.07))
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(locale.tr(
                        "This Bot is paused and won't run routines or background tasks.",
                        "此 Bot 已暂停，不会运行例行任务或后台工作。",
                        "此 Bot 已暫停，不會執行例行任務或背景工作。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.warning),
                )
                .child(pill_button(
                    locale.tr("Resume", "恢复", "恢復"),
                    Some(icons::play()),
                    pal.soft_tint,
                    theme.surface_hover,
                    pal.accent,
                    None,
                    move || {
                        b_resume.send(BotSpaceCommand::SetBotPaused {
                            bot_id: bid.clone(),
                            paused: false,
                        })
                    },
                )),
        );
    }

    if has_soul_drift {
        let b_disk = bridge.clone();
        let b_db = bridge.clone();
        let bid1 = bot.id.clone();
        let bid2 = bot.id.clone();
        banners = banners.child(
            view()
                .w_full()
                .px(px(20.0))
                .py(px(8.0))
                .bg(theme.surface_subtle)
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    text(locale.tr(
                        "SOUL.md was modified on disk.",
                        "磁盘上的 SOUL.md 已被外部修改。",
                        "磁碟上的 SOUL.md 已被外部修改。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_secondary),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(pill_button(
                            locale.tr("Apply disk", "应用磁盘版本", "套用磁碟版本"),
                            None,
                            pal.soft_tint,
                            theme.surface_hover,
                            pal.accent,
                            None,
                            move || {
                                b_disk.send(BotSpaceCommand::ResolveSoulDrift {
                                    bot_id: bid1.clone(),
                                    resolution: BotSoulDriftResolution::ApplyDiskToDb,
                                })
                            },
                        ))
                        .child(pill_button(
                            locale.tr("Keep saved", "保留已存版本", "保留已存版本"),
                            None,
                            theme.surface_card,
                            theme.surface_hover,
                            theme.fg_secondary,
                            Some(theme.border_subtle),
                            move || {
                                b_db.send(BotSpaceCommand::ResolveSoulDrift {
                                    bot_id: bid2.clone(),
                                    resolution: BotSoulDriftResolution::KeepDbAndOverwriteDisk,
                                })
                            },
                        )),
                ),
        );
    }

    if has_active_workers {
        let mut strip = view()
            .w_full()
            .px(px(20.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(theme.border_subtle)
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0));
        for worker in &status.active_workers {
            if let Some(child_sid) = &worker.child_session_id {
                let b_w = bridge.clone();
                let sid = child_sid.clone();
                strip = strip.child(
                    button()
                        .on_press(move || b_w.send(BotSpaceCommand::OpenWorkerSession(sid.clone())))
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded_full()
                        .bg(pal.soft_tint)
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.85))
                        .child(
                            view()
                                .size(px(6.0))
                                .rounded_full()
                                .bg(pal.accent)
                                .animate_pulse(),
                        )
                        .child(svg(icons::terminal()).size(px(12.0)).text_color(pal.accent))
                        .child(
                            text(worker.title.clone())
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg)
                                .truncate(),
                        ),
                );
            }
        }
        banners = banners.child(strip);
    }

    // 3. Conversation timeline stream with iMessage / Grok Bot consecutive grouping
    let mut visible_items: Vec<(usize, DirectEntryKind, i64)> = Vec::new();
    for (idx, item) in snap.direct_timeline.iter().enumerate() {
        let kind = match &item.payload {
            TimelinePayload::UserMessage(msg) => {
                if msg.text.trim().is_empty() && msg.attachments.is_empty() {
                    continue;
                }
                DirectEntryKind::User
            }
            TimelinePayload::AgentMessage(msg) => {
                if msg.text.trim().is_empty() {
                    continue;
                }
                DirectEntryKind::Bot
            }
            TimelinePayload::SystemNotice(notice) => {
                if BotTimelineEventPayload::try_parse_from_notice(
                    item.correlation_id.as_ref().map(|c| c.as_str()),
                    &notice.message,
                )
                .is_none()
                {
                    continue;
                }
                DirectEntryKind::System
            }
            TimelinePayload::Error(_) => DirectEntryKind::System,
            _ => continue,
        };
        visible_items.push((idx, kind, item.timestamp_ms));
    }

    let mut stream = view().w_full().max_w(px(760.0)).px(px(24.0)).py(px(18.0));

    let rendered_count = visible_items.len();
    let mut last_ts: Option<i64> = None;

    for pos in 0..visible_items.len() {
        let (orig_idx, kind, ts_ms) = visible_items[pos];
        let item = &snap.direct_timeline[orig_idx];

        let show_time = match last_ts {
            None => kind != DirectEntryKind::System,
            Some(prev) => ts_ms.saturating_sub(prev) > 15 * 60 * 1_000,
        };

        let same_as_prev = !show_time
            && pos > 0
            && visible_items[pos - 1].1 == kind
            && kind != DirectEntryKind::System;
        let next_has_time_break = pos + 1 < visible_items.len()
            && visible_items[pos + 1].2.saturating_sub(ts_ms) > 15 * 60 * 1_000;
        let same_as_next = !next_has_time_break
            && pos + 1 < visible_items.len()
            && visible_items[pos + 1].1 == kind
            && kind != DirectEntryKind::System;

        if show_time {
            stream = stream.child(render_time_divider(ts_ms, theme));
        }
        if kind != DirectEntryKind::System {
            last_ts = Some(ts_ms);
        }

        let top_gap = if show_time || pos == 0 {
            px(4.0)
        } else if same_as_prev {
            px(3.0)
        } else {
            px(13.0)
        };

        match &item.payload {
            TimelinePayload::UserMessage(msg) => {
                let mut bubble = view()
                    .max_w(px(530.0))
                    .px(px(14.0))
                    .py(px(9.5))
                    .rounded(px(19.0))
                    .bg_linear_to_br()
                    .gradient_from(pal.bubble_from)
                    .gradient_to(pal.bubble_to)
                    .gap(px(6.0));
                if same_as_prev {
                    bubble = bubble.rounded_tr(px(7.0));
                }
                if same_as_next {
                    bubble = bubble.rounded_br(px(7.0));
                } else {
                    bubble = bubble.rounded_br(px(5.0));
                }

                if !msg.text.trim().is_empty() {
                    bubble = bubble.child(
                        text(msg.text.clone())
                            .text_size(px(13.5))
                            .line_height(px(20.5))
                            .text_color(pal.bubble_fg),
                    );
                }

                if !msg.attachments.is_empty() {
                    let mut atts = view().flex_row().flex_wrap().gap(px(5.0));
                    for att in &msg.attachments {
                        atts = atts.child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded_full()
                                .bg(rgba(0xFFFFFF26))
                                .child(
                                    svg(icons::file_text())
                                        .size(px(11.0))
                                        .text_color(pal.bubble_fg),
                                )
                                .child(
                                    text(att.label.clone())
                                        .text_size(px(11.0))
                                        .text_color(pal.bubble_fg),
                                ),
                        );
                    }
                    bubble = bubble.child(atts);
                }

                let excerpt = make_quote_excerpt(&msg.text);
                let you_label = locale.tr("You", "你", "你").to_string();
                let mut row = view()
                    .w_full()
                    .pt(top_gap)
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(6.0));

                if !excerpt.is_empty() {
                    row = row.child(
                        view()
                            .opacity(0.32)
                            .transition_all()
                            .duration(130.0)
                            .hover(|s| s.opacity(1.0))
                            .child(icon_btn(
                                icons::reply(),
                                24.0,
                                12.0,
                                theme.fg_muted,
                                theme.surface_hover,
                                None,
                                move || reply_quote.set(Some((you_label.clone(), excerpt.clone()))),
                            )),
                    );
                }

                stream = stream.child(row.child(bubble));
            }
            TimelinePayload::AgentMessage(msg) => {
                let copy_txt = msg.text.clone();
                let quote_excerpt = make_quote_excerpt(&msg.text);
                let sender_name = bot.name.clone();
                let b_copy = bridge.clone();
                let md_view = text_view()
                    .markdown(Some(SharedString::from(msg.text.clone())))
                    .options(MarkdownOptions::default())
                    .selectable(true)
                    .text_size(px(13.5))
                    .text_color(theme.fg);

                let mut bubble = view()
                    .max_w(px(600.0))
                    .min_w(px(56.0))
                    .px(px(15.0))
                    .py(px(10.0))
                    .rounded(px(19.0))
                    .bg(theme.bot_bubble_bg)
                    .child(md_view);
                if same_as_prev {
                    bubble = bubble.rounded_tl(px(7.0));
                }
                if same_as_next {
                    bubble = bubble.rounded_bl(px(7.0));
                } else {
                    bubble = bubble.rounded_bl(px(5.0));
                }

                let avatar_slot = if same_as_next {
                    view().w(px(28.0)).flex_shrink_0()
                } else {
                    view().flex_shrink_0().child(bot_avatar_circle(
                        &bot.avatar,
                        status.expression,
                        28.0,
                        theme.dark,
                        false,
                    ))
                };

                let actions = view()
                    .flex_row()
                    .items_center()
                    .gap(px(2.0))
                    .opacity(0.38)
                    .transition_all()
                    .duration(130.0)
                    .hover(|s| s.opacity(1.0))
                    .child(icon_btn(
                        icons::reply(),
                        24.0,
                        12.0,
                        theme.fg_muted,
                        theme.surface_hover,
                        None,
                        move || reply_quote.set(Some((sender_name.clone(), quote_excerpt.clone()))),
                    ))
                    .child(icon_btn(
                        icons::copy(),
                        24.0,
                        12.0,
                        theme.fg_muted,
                        theme.surface_hover,
                        None,
                        move || b_copy.send(BotSpaceCommand::CopyText(copy_txt.clone())),
                    ));

                stream = stream.child(
                    view()
                        .w_full()
                        .pt(top_gap)
                        .flex_row()
                        .items_end()
                        .gap(px(8.0))
                        .child(avatar_slot)
                        .child(bubble)
                        .child(actions),
                );
            }
            TimelinePayload::SystemNotice(notice) => {
                if let Some(event) = BotTimelineEventPayload::try_parse_from_notice(
                    item.correlation_id.as_ref().map(|c| c.as_str()),
                    &notice.message,
                ) {
                    if event.kind == BotTimelineEventKind::UpdatedAvatar {
                        stream = stream.child(view().w_full().pt(px(10.0)).child(
                            render_inline_avatar_updated_card(
                                item.id.as_str(),
                                &event,
                                &bot.id,
                                &status_by_id,
                                locale,
                                theme,
                                bridge.clone(),
                                inspector_open,
                                inspector_tab,
                                avatar_clock,
                            ),
                        ));
                    } else {
                        stream = stream.child(view().w_full().pt(px(8.0)).child(
                            render_inline_bot_event_pill(
                                &event,
                                &status_by_id,
                                locale,
                                theme,
                                bridge.clone(),
                                inspector_open,
                                inspector_tab,
                            ),
                        ));
                    }
                }
            }
            TimelinePayload::Error(err) => {
                stream = stream.child(
                    view()
                        .w_full()
                        .pt(px(10.0))
                        .flex_row()
                        .justify_center()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .px(px(12.0))
                                .py(px(6.0))
                                .rounded_full()
                                .bg(with_alpha(theme.danger, 0.10))
                                .child(
                                    svg(icons::alert_triangle())
                                        .size(px(13.0))
                                        .text_color(theme.danger),
                                )
                                .child(
                                    text(err.message.clone())
                                        .text_size(px(12.0))
                                        .text_color(theme.danger),
                                ),
                        ),
                );
            }
            _ => {}
        }
    }

    // Inline Needs-You cards
    for entry in status.needs_you.iter() {
        let item_id = entry.item_id.clone();
        let b_dismiss = bridge.clone();
        let bid = bot.id.clone();
        let mut card = view()
            .w_full()
            .max_w(px(540.0))
            .p(px(14.0))
            .rounded(px(16.0))
            .bg(theme.surface_card)
            .border_1()
            .border_color(with_alpha(pal.accent, 0.45))
            .gap(px(8.0))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        text(entry.title.clone())
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                    )
                    .child(badge_pill(
                        locale.tr("Needs you", "待确认", "待確認"),
                        pal.soft_tint,
                        pal.accent,
                    )),
            );

        if !entry.detail.trim().is_empty() {
            card = card.child(
                text(entry.detail.clone())
                    .text_size(px(12.5))
                    .text_color(theme.fg_secondary),
            );
        }

        if let Some(iid) = item_id {
            card = card.child(view().w_full().flex_row().justify_end().child(pill_button(
                locale.tr("Mark resolved", "标记已处理", "標記已處理"),
                Some(icons::check()),
                pal.soft_tint,
                theme.surface_hover,
                pal.accent,
                None,
                move || {
                    b_dismiss.send(BotSpaceCommand::DismissNeedsYou {
                        bot_id: bid.clone(),
                        item_id: iid.clone(),
                    })
                },
            )));
        }

        stream = stream.child(
            view()
                .w_full()
                .pt(px(12.0))
                .flex_row()
                .justify_start()
                .child(card),
        );
    }

    // Inline Offer cards
    for offer in snap.direct_offers.iter().filter(|o| !o.accepted) {
        let offer_id = offer.offer_id.clone();
        let grant_project_id = offer
            .payload
            .get("projectId")
            .and_then(|v| v.as_str())
            .and_then(|s| ProjectId::parse(s).ok());
        let b_accept = bridge.clone();
        let bid = bot.id.clone();

        stream = stream.child(
            view()
                .w_full()
                .pt(px(12.0))
                .flex_row()
                .justify_start()
                .child(
                    view()
                        .w_full()
                        .max_w(px(540.0))
                        .p(px(14.0))
                        .rounded(px(16.0))
                        .bg(theme.surface_card)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(3.0))
                                .child(
                                    text(offer.title.clone())
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg),
                                )
                                .child(
                                    text(offer.description.clone())
                                        .text_size(px(12.0))
                                        .text_color(theme.fg_muted),
                                ),
                        )
                        .child(gradient_button(
                            offer.action_label.clone(),
                            None,
                            pal.grad_from,
                            pal.grad_to,
                            pal.bubble_fg,
                            false,
                            move || {
                                b_accept.send(BotSpaceCommand::AcceptOffer {
                                    bot_id: bid.clone(),
                                    offer_id: offer_id.clone(),
                                    grant_project_id: grant_project_id.clone(),
                                })
                            },
                        )),
                ),
        );
    }

    // Animated typing indicator
    if is_working {
        stream = stream.child(
            view()
                .w_full()
                .pt(px(10.0))
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(bot_avatar_circle(
                    &bot.avatar,
                    status.expression,
                    28.0,
                    theme.dark,
                    false,
                ))
                .child(
                    view()
                        .px(px(14.0))
                        .py(px(10.0))
                        .rounded(px(18.0))
                        .rounded_bl(px(5.0))
                        .bg(theme.bot_bubble_bg)
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            view()
                                .size(px(6.0))
                                .rounded_full()
                                .bg(pal.accent)
                                .animate_bounce(),
                        )
                        .child(
                            view()
                                .size(px(6.0))
                                .rounded_full()
                                .bg(pal.accent)
                                .opacity(0.72)
                                .animate_pulse(),
                        )
                        .child(
                            view()
                                .size(px(6.0))
                                .rounded_full()
                                .bg(pal.accent)
                                .opacity(0.50)
                                .animate_bounce(),
                        ),
                ),
        );
    }

    // Empty state hero with live pettable floating character + Grok Bot conversational starters
    if rendered_count == 0 && status.needs_you.is_empty() && !snap.is_sending {
        let starters = [
            (
                icons::clock(),
                locale.tr(
                    "Set up a daily morning briefing routine for me",
                    "帮我创建一个每天早上的例行简报任务",
                    "幫我建立一個每天早上的例行簡報任務",
                ),
            ),
            (
                icons::sparkles(),
                locale.tr(
                    "Create a specialist research Bot to collaborate with you",
                    "帮我创建一个专门做调研的协作 Bot",
                    "幫我建立一個專門做調研的協作 Bot",
                ),
            ),
            (
                icons::book_open(),
                locale.tr(
                    "Review your current memory and suggest what we should remember",
                    "梳理一下你目前的长期记忆，看看有哪些值得沉淀",
                    "梳理一下你目前的長期記憶，看看有哪些值得沉澱",
                ),
            ),
            (
                icons::laptop(),
                locale.tr(
                    "What projects and workspace files can you access right now?",
                    "你目前可以访问哪些项目和工作区文件？",
                    "你目前可以存取哪些專案和工作區檔案？",
                ),
            ),
        ];

        let mut starter_col = view().w_full().max_w(px(472.0)).gap(px(7.0));
        for (ic, prompt_str) in starters {
            let b_st = bridge.clone();
            let bid = bot.id.clone();
            let txt = prompt_str.to_string();
            let desired_rt = effective_runtime.clone();
            starter_col = starter_col.child(
                button()
                    .on_press(move || {
                        b_st.send(BotSpaceCommand::SendDirectMessage {
                            bot_id: bid.clone(),
                            text: txt.clone(),
                            desired_runtime: desired_rt.clone(),
                        })
                    })
                    .w_full()
                    .px(px(13.0))
                    .py(px(10.0))
                    .rounded(px(14.0))
                    .bg(theme.surface_subtle)
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .cursor_pointer()
                    .transition_all()
                    .duration(140.0)
                    .ease_out()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .active(|s| s.scale(0.985))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_center()
                            .gap(px(9.0))
                            .child(svg(ic).size(px(14.0)).text_color(pal.accent))
                            .child(
                                text(prompt_str)
                                    .text_size(px(12.5))
                                    .text_color(theme.fg_secondary)
                                    .truncate(),
                            ),
                    )
                    .child(
                        svg(icons::chevron_right())
                            .size(px(13.0))
                            .text_color(theme.fg_muted),
                    ),
            );
        }

        stream = stream.child(
            view()
                .w_full()
                .py(px(44.0))
                .items_center()
                .gap(px(12.0))
                .child(
                    view()
                        .p(px(4.0))
                        .transition_all()
                        .duration(150.0)
                        .hover(|s| s.scale(1.06))
                        .child(bot_avatar_live(
                            bot.id.as_str(),
                            &bot.avatar,
                            status.expression,
                            96.0,
                            theme.dark,
                            false,
                            avatar_clock,
                        )),
                )
                .child(
                    text(bot.name.clone())
                        .text_size(px(20.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.fg),
                )
                .child(
                    text(
                        if bot.description.trim().is_empty() {
                            locale.tr(
                                "Say hi, delegate a task, or ask me to create routines and fellow Bots.",
                                "打个招呼、交办任务，或让我为你创建例行任务与协作 Bot。",
                                "打個招呼、交辦任務，或讓我為你建立例行任務與協作 Bot。",
                            )
                        } else {
                            bot.description.as_str()
                        }
                        .to_string(),
                    )
                    .text_size(px(13.0))
                    .text_color(theme.fg_muted),
                )
                .child(view().w_full().pt(px(8.0)).items_center().child(starter_col)),
        );
    }

    // 4. Floating rounded pill composer with Quick-Actions popover, Runtime selector & Quote preview
    let menu_open = quick_menu_open.get();
    let rt_open = runtime_menu_open.get();
    let active_quote = reply_quote.get();
    let b_fresh = bridge.clone();
    let bid_fresh = bot.id.clone();
    let b_send_btn = bridge.clone();
    let bid_send_btn = bot.id.clone();
    let rt_send_btn = effective_runtime.clone();
    let b_send_sub = bridge.clone();
    let bid_send_sub = bot.id.clone();
    let rt_send_sub = effective_runtime.clone();
    let current_text = composer_text.get();
    let can_send = !current_text.trim().is_empty() && !snap.is_sending;

    let runtime_summary = summarize_runtime(
        snap.runtime_catalog.as_ref(),
        effective_runtime.as_ref(),
        locale,
    );
    let runtime_status = runtime_status_badge(
        snap.active_bot_runtime_state.as_ref(),
        locale,
        theme,
        pal.accent,
        pal.soft_tint,
    );

    let placeholder = match locale {
        BotSpaceLocale::En => format!("Message {}…", bot.name),
        BotSpaceLocale::ZhCn => format!("给 {} 发消息…", bot.name),
        BotSpaceLocale::ZhTw => format!("傳訊息給 {}…", bot.name),
    };

    let mut composer = view()
        .w_full()
        .items_center()
        .px(px(24.0))
        .pb(px(18.0))
        .pt(px(6.0));

    if menu_open {
        let routine_seed = locale
            .tr(
                "Create a routine: every morning at 9:00, ",
                "帮我创建一个例行任务：每天早上 9:00 ",
                "幫我建立一個例行任務：每天早上 9:00 ",
            )
            .to_string();
        let delegate_seed = locale
            .tr(
                "Create a specialist Bot responsible for ",
                "帮我创建一个专属协作 Bot，专门负责 ",
                "幫我建立一個專屬協作 Bot，專門負責 ",
            )
            .to_string();

        composer = composer.child(
            view()
                .w_full()
                .max_w(px(760.0))
                .mb(px(8.0))
                .flex_row()
                .justify_start()
                .child(
                    view()
                        .w(px(300.0))
                        .p(px(6.0))
                        .rounded(px(16.0))
                        .bg(theme.surface_elevated)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .shadow_lg()
                        .gap(px(2.0))
                        .child(render_quick_action_row(
                            icons::clock(),
                            locale.tr("New routine prompt", "创建例行任务", "建立例行任務"),
                            locale.tr(
                                "Schedule a recurring check-in in chat",
                                "用自然语言设定定时巡检或早报",
                                "用自然語言設定定時巡檢或早報",
                            ),
                            pal.accent,
                            theme,
                            move || {
                                composer_text.set(routine_seed.clone());
                                quick_menu_open.set(false);
                            },
                        ))
                        .child(render_quick_action_row(
                            icons::sparkles(),
                            locale.tr("Spawn specialist Bot", "创建协作 Bot", "建立協作 Bot"),
                            locale.tr(
                                "Ask this Bot to spin up a teammate",
                                "让当前 Bot 帮你孵化一位专职队友",
                                "讓目前 Bot 幫你孵化一位專職隊友",
                            ),
                            pal.accent,
                            theme,
                            move || {
                                composer_text.set(delegate_seed.clone());
                                quick_menu_open.set(false);
                            },
                        ))
                        .child(render_quick_action_row(
                            icons::book_open(),
                            locale.tr("Memory & DREAM", "记忆与蒸馏", "記憶與蒸餾"),
                            locale.tr(
                                "Inspect MEMORY.md, SOUL.md & topic notes",
                                "查看长期记忆、人格文档与主题笔记",
                                "查看長期記憶、人格文件與主題筆記",
                            ),
                            pal.accent,
                            theme,
                            move || {
                                inspector_tab.set(1);
                                inspector_open.set(true);
                                quick_menu_open.set(false);
                            },
                        ))
                        .child(render_quick_action_row(
                            icons::laptop(),
                            locale.tr("Computer & workspace", "电脑与工作区", "電腦與工作區"),
                            locale.tr(
                                "Browse home files & project permissions",
                                "浏览工作区文件与代码仓库授权",
                                "瀏覽工作區檔案與程式碼倉庫授權",
                            ),
                            pal.accent,
                            theme,
                            move || {
                                inspector_tab.set(2);
                                inspector_open.set(true);
                                quick_menu_open.set(false);
                            },
                        ))
                        .child(
                            view()
                                .w_full()
                                .h(px(1.0))
                                .my(px(3.0))
                                .bg(theme.border_subtle),
                        )
                        .child(render_quick_action_row(
                            icons::message_plus(),
                            locale.tr("Start fresh chat", "开启新对话", "開啟新對話"),
                            locale.tr(
                                "Begin a clean thread while keeping memory",
                                "开启全新上下文，保留长期记忆",
                                "開啟全新上下文，保留長期記憶",
                            ),
                            theme.fg_secondary,
                            theme,
                            move || {
                                quick_menu_open.set(false);
                                reply_quote.set(None);
                                b_fresh.send(BotSpaceCommand::StartFreshChat(bid_fresh.clone()));
                            },
                        )),
                ),
        );
    }

    if rt_open {
        let b_set_rt = bridge.clone();
        let bid_set_rt = bot.id.clone();
        let b_ref_rt = bridge.clone();
        let scope_key = format!("chat:{}", bot.id.as_str());

        composer = composer.child(
            view()
                .w_full()
                .max_w(px(760.0))
                .mb(px(8.0))
                .flex_row()
                .justify_start()
                .child(
                    view()
                        .w_full()
                        .max_w(px(520.0))
                        .p(px(14.0))
                        .rounded(px(16.0))
                        .bg(theme.surface_elevated)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .shadow_lg()
                        .gap(px(10.0))
                        .child(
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
                                        .child(
                                            svg(icons::cpu())
                                                .size(px(14.0))
                                                .text_color(pal.accent),
                                        )
                                        .child(
                                            text(locale.tr(
                                                "Agent, Provider & Runtime Options",
                                                "Agent、模型供应商与运行选项",
                                                "Agent、模型供應商與執行選項",
                                            ))
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.fg),
                                        ),
                                )
                                .child(icon_btn(
                                    icons::x_mark(),
                                    24.0,
                                    13.0,
                                    theme.fg_muted,
                                    theme.surface_hover,
                                    None,
                                    move || runtime_menu_open.set(false),
                                )),
                        )
                        .child(render_runtime_config_panel(
                            snap.runtime_catalog.as_ref(),
                            effective_runtime.as_ref(),
                            &scope_key,
                            RuntimePickerMode::Live,
                            pal.accent,
                            pal.soft_tint,
                            locale,
                            theme,
                            runtime_picker,
                            move |selection| {
                                b_set_rt.send(BotSpaceCommand::SetBotRuntime {
                                    bot_id: bid_set_rt.clone(),
                                    selection,
                                });
                            },
                            move || {
                                b_ref_rt.send(BotSpaceCommand::RefreshRuntimeCatalog);
                            },
                        )),
                ),
        );
    }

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
        composer = composer.child(
            view()
                .w_full()
                .max_w(px(760.0))
                .mb(px(6.0))
                .px(px(12.0))
                .py(px(7.0))
                .rounded(px(12.0))
                .bg(with_alpha(theme.danger, 0.08))
                .border_1()
                .border_color(with_alpha(theme.danger, 0.22))
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    svg(icons::alert_triangle())
                        .size(px(13.0))
                        .text_color(theme.danger),
                )
                .child(
                    text(msg)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.5))
                        .text_color(theme.danger)
                        .truncate(),
                ),
        );
    }

    if let Some(q) = active_quote {
        composer = composer.child(render_quote_preview_bar(
            q,
            pal.accent,
            pal.soft_tint,
            locale,
            theme,
            move || reply_quote.set(None),
        ));
    }

    // Compact runtime trigger bar right above the floating input pill
    {
        let mut rt_btn = button()
            .on_press(move || {
                let next = !runtime_menu_open.get();
                if next {
                    quick_menu_open.set(false);
                }
                runtime_menu_open.set(next);
            })
            .h(px(26.0))
            .px(px(10.0))
            .rounded_full()
            .bg(if rt_open {
                pal.soft_tint
            } else {
                theme.surface_subtle
            })
            .border_1()
            .border_color(if rt_open {
                pal.accent
            } else {
                theme.border_subtle
            })
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .transition_all()
            .duration(130.0)
            .hover(move |s| s.bg(theme.surface_hover))
            .active(|s| s.scale(0.97))
            .child(svg(icons::cpu()).size(px(12.5)).text_color(if rt_open {
                pal.accent
            } else {
                theme.fg_secondary
            }))
            .child(
                text(runtime_summary.compact_label.clone())
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if rt_open { pal.accent } else { theme.fg })
                    .truncate(),
            );

        if runtime_summary.has_selection {
            rt_btn = rt_btn.child(
                text(format!("· {}", runtime_summary.auth_source_label))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted)
                    .truncate(),
            );
        }

        rt_btn = rt_btn.child(
            svg(icons::chevron_down())
                .size(px(11.5))
                .text_color(theme.fg_muted),
        );

        let mut rt_bar = view()
            .w_full()
            .max_w(px(760.0))
            .mb(px(6.0))
            .px(px(6.0))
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
                    .child(rt_btn),
            );

        if let Some((status_txt, status_bg, status_fg)) = runtime_status {
            rt_bar = rt_bar.child(badge_pill(status_txt, status_bg, status_fg));
        }

        composer = composer.child(rt_bar);
    }

    composer = composer.child(
        view()
            .w_full()
            .max_w(px(760.0))
            .px(px(10.0))
            .py(px(7.0))
            .rounded(px(26.0))
            .bg(theme.surface_elevated)
            .border_1()
            .border_color(theme.border_subtle)
            .shadow_md()
            .flex_row()
            .items_end()
            .gap(px(8.0))
            .child(icon_btn(
                if menu_open {
                    icons::x_mark()
                } else {
                    icons::plus()
                },
                34.0,
                16.0,
                if menu_open {
                    pal.accent
                } else {
                    theme.fg_secondary
                },
                theme.surface_hover,
                Some(if menu_open {
                    pal.soft_tint
                } else {
                    theme.surface_subtle
                }),
                move || {
                    let next = !quick_menu_open.get();
                    if next {
                        runtime_menu_open.set(false);
                    }
                    quick_menu_open.set(next);
                },
            ))
            .child(
                input()
                    .flex_1()
                    .min_w(px(0.0))
                    .min_h(px(34.0))
                    .max_h(px(140.0))
                    .py(px(6.0))
                    .px(px(4.0))
                    .multiline(true)
                    .submit_behavior(SubmitBehavior::Submit)
                    .value(current_text)
                    .placeholder(placeholder)
                    .placeholder_color(theme.fg_muted)
                    .caret_color(pal.accent)
                    .text_size(px(13.5))
                    .text_color(theme.fg)
                    .on_change(move |v: &str| composer_text.set(v.to_string()))
                    .on_submit(move |v: &str| {
                        let trimmed = v.trim();
                        if !trimmed.is_empty() {
                            let full_text = compose_with_quote(trimmed, reply_quote.get());
                            b_send_sub.send(BotSpaceCommand::SendDirectMessage {
                                bot_id: bid_send_sub.clone(),
                                text: full_text,
                                desired_runtime: rt_send_sub.clone(),
                            });
                            composer_text.set(String::new());
                            reply_quote.set(None);
                            quick_menu_open.set(false);
                            runtime_menu_open.set(false);
                        }
                    }),
            )
            .child(
                button()
                    .disabled(!can_send)
                    .on_press(move || {
                        let raw = composer_text.get();
                        let trimmed = raw.trim();
                        if !trimmed.is_empty() {
                            let full_text = compose_with_quote(trimmed, reply_quote.get());
                            b_send_btn.send(BotSpaceCommand::SendDirectMessage {
                                bot_id: bid_send_btn.clone(),
                                text: full_text,
                                desired_runtime: rt_send_btn.clone(),
                            });
                            composer_text.set(String::new());
                            reply_quote.set(None);
                            quick_menu_open.set(false);
                            runtime_menu_open.set(false);
                        }
                    })
                    .size(px(34.0))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg_linear_to_br()
                    .gradient_from(pal.grad_from)
                    .gradient_to(pal.grad_to)
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .transition_all()
                    .duration(140.0)
                    .ease_out()
                    .hover(|s| s.scale(1.06))
                    .active(|s| s.scale(0.92))
                    .disabled_style(|s| s.opacity(0.32))
                    .child(
                        svg(icons::arrow_up())
                            .size(px(16.0))
                            .text_color(pal.bubble_fg),
                    ),
            ),
    );

    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .bg(theme.canvas_bg)
        .child(header)
        .child(banners)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .child(view().w_full().items_center().child(stream)),
        )
        .child(composer)
}

fn same_room_sender(a: &BotRoomMessage, b: &BotRoomMessage) -> bool {
    match (a.sender_kind, b.sender_kind) {
        (BotRoomSenderKind::User, BotRoomSenderKind::User) => true,
        (BotRoomSenderKind::Bot, BotRoomSenderKind::Bot) => a.sender_bot_id == b.sender_bot_id,
        _ => false,
    }
}

/// Renders the Multi-Bot Group Room IM conversation stage.
#[allow(clippy::too_many_arguments)]
pub fn render_room_chat(
    snap: &BotSpaceSnapshot,
    room: &BotRoomRecord,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    composer_text: Signal<String>,
    reply_quote: Signal<Option<(String, String)>>,
    inspector_open: Signal<bool>,
    inspector_tab: Signal<usize>,
) -> impl IntoElement {
    let locale = snap.locale;
    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();

    let pin_key = format!("room:{}", room.id);
    let is_pinned = snap.pinned_keys.iter().any(|k| k == &pin_key);

    let header_members: Vec<(BotAvatar, BotExpressionState)> = room
        .member_bot_ids
        .iter()
        .filter_map(|id| status_by_id.get(id))
        .take(3)
        .map(|s| (s.bot.avatar.clone(), s.expression))
        .collect();

    let working_count = room
        .member_bot_ids
        .iter()
        .filter_map(|id| status_by_id.get(id))
        .filter(|s| {
            matches!(s.expression, BotExpressionState::Working) || !s.active_workers.is_empty()
        })
        .count();

    let member_sub = if working_count > 0 {
        match locale {
            BotSpaceLocale::En => {
                format!(
                    "{} bots · {} working",
                    room.member_bot_ids.len(),
                    working_count
                )
            }
            BotSpaceLocale::ZhCn => {
                format!(
                    "{} 个 Bot · {} 位处理中",
                    room.member_bot_ids.len(),
                    working_count
                )
            }
            BotSpaceLocale::ZhTw => {
                format!(
                    "{} 個 Bot · {} 位處理中",
                    room.member_bot_ids.len(),
                    working_count
                )
            }
        }
    } else {
        match locale {
            BotSpaceLocale::En => format!("{} bots", room.member_bot_ids.len()),
            BotSpaceLocale::ZhCn => format!("{} 个 Bot", room.member_bot_ids.len()),
            BotSpaceLocale::ZhTw => format!("{} 個 Bot", room.member_bot_ids.len()),
        }
    };

    let b_pin = bridge.clone();
    let pin_key_cmd = pin_key.clone();
    let insp_open = inspector_open.get();
    let insp_tab = inspector_tab.get();

    let header = view()
        .w_full()
        .h(px(56.0))
        .px(px(16.0))
        .bg(theme.glass_header_bg)
        .backdrop_blur(px(18.0))
        .border_b_1()
        .border_color(theme.border_subtle)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            button()
                .on_press(move || {
                    if inspector_open.get() && inspector_tab.get() == 0 {
                        inspector_open.set(false);
                    } else {
                        inspector_tab.set(0);
                        inspector_open.set(true);
                    }
                })
                .flex_1()
                .min_w(px(0.0))
                .px(px(6.0))
                .py(px(4.0))
                .rounded(px(12.0))
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .cursor_pointer()
                .transition_all()
                .duration(130.0)
                .ease_out()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(bot_group_avatar(
                    &header_members,
                    36.0,
                    theme.canvas_bg,
                    theme.dark,
                ))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(1.0))
                        .child(
                            text(room.title.clone())
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            text(member_sub)
                                .text_size(px(11.5))
                                .text_color(if working_count > 0 {
                                    theme.primary
                                } else {
                                    theme.fg_muted
                                })
                                .truncate(),
                        ),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(3.0))
                .child(icon_btn(
                    icons::book_open(),
                    30.0,
                    14.5,
                    if insp_open && insp_tab == 1 {
                        theme.primary
                    } else {
                        theme.fg_muted
                    },
                    theme.surface_hover,
                    if insp_open && insp_tab == 1 {
                        Some(theme.surface_active)
                    } else {
                        None
                    },
                    move || {
                        if inspector_open.get() && inspector_tab.get() == 1 {
                            inspector_open.set(false);
                        } else {
                            inspector_tab.set(1);
                            inspector_open.set(true);
                        }
                    },
                ))
                .child(icon_btn(
                    icons::users(),
                    30.0,
                    14.5,
                    if insp_open && insp_tab == 2 {
                        theme.primary
                    } else {
                        theme.fg_muted
                    },
                    theme.surface_hover,
                    if insp_open && insp_tab == 2 {
                        Some(theme.surface_active)
                    } else {
                        None
                    },
                    move || {
                        if inspector_open.get() && inspector_tab.get() == 2 {
                            inspector_open.set(false);
                        } else {
                            inspector_tab.set(2);
                            inspector_open.set(true);
                        }
                    },
                ))
                .child(icon_btn(
                    icons::star(is_pinned),
                    30.0,
                    14.5,
                    if is_pinned {
                        theme.warning
                    } else {
                        theme.fg_muted
                    },
                    theme.surface_hover,
                    None,
                    move || b_pin.send(BotSpaceCommand::TogglePin(pin_key_cmd.clone())),
                ))
                .child(icon_btn(
                    icons::panel_right(),
                    30.0,
                    14.5,
                    if insp_open {
                        theme.primary
                    } else {
                        theme.fg_muted
                    },
                    theme.surface_hover,
                    if insp_open {
                        Some(theme.surface_active)
                    } else {
                        None
                    },
                    move || inspector_open.set(!inspector_open.get()),
                )),
        );

    // Room message stream with consecutive sender grouping
    let mut stream = view().w_full().max_w(px(760.0)).px(px(24.0)).py(px(18.0));

    let mut last_ts: Option<i64> = None;
    let total_msgs = snap.room_messages.len();
    for idx in 0..total_msgs {
        let msg = &snap.room_messages[idx];
        let show_time = match last_ts {
            None => msg.sender_kind != BotRoomSenderKind::System,
            Some(prev) => msg.created_at_ms.saturating_sub(prev) > 15 * 60 * 1_000,
        };
        if show_time {
            stream = stream.child(render_time_divider(msg.created_at_ms, theme));
        }
        if msg.sender_kind != BotRoomSenderKind::System {
            last_ts = Some(msg.created_at_ms);
        }

        let same_as_prev =
            !show_time && idx > 0 && same_room_sender(&snap.room_messages[idx - 1], msg);
        let next_has_time_break = idx + 1 < total_msgs
            && snap.room_messages[idx + 1]
                .created_at_ms
                .saturating_sub(msg.created_at_ms)
                > 15 * 60 * 1_000;
        let same_as_next = !next_has_time_break
            && idx + 1 < total_msgs
            && same_room_sender(msg, &snap.room_messages[idx + 1]);

        let top_gap = if show_time || idx == 0 {
            px(4.0)
        } else if same_as_prev {
            px(3.0)
        } else {
            px(13.0)
        };

        stream = stream.child(view().w_full().pt(top_gap).child(render_room_message_row(
            msg,
            same_as_prev,
            same_as_next,
            &status_by_id,
            locale,
            theme,
            bridge.clone(),
            composer_text,
            reply_quote,
        )));
    }

    if snap.room_messages.is_empty() {
        stream = stream.child(
            view()
                .w_full()
                .py(px(56.0))
                .items_center()
                .gap(px(12.0))
                .child(bot_group_avatar(
                    &header_members,
                    68.0,
                    theme.canvas_bg,
                    theme.dark,
                ))
                .child(
                    text(room.title.clone())
                        .text_size(px(19.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "Mention @Bot to address a specialist, or @everyone to collaborate together.",
                        "输入 @Bot 指定某位专家，或使用 @everyone 让所有成员一起协作。",
                        "輸入 @Bot 指定某位專家，或使用 @everyone 讓所有成員一起協作。",
                    ))
                    .text_size(px(13.0))
                    .text_color(theme.fg_muted),
                ),
        );
    }

    // Quick @mention pill strip above composer
    let mut mention_strip = view()
        .w_full()
        .max_w(px(760.0))
        .pb(px(6.0))
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0));

    for mid in &room.member_bot_ids {
        if let Some(st) = status_by_id.get(mid) {
            let pal = bot_palette(st.bot.avatar.tile_color, theme.dark);
            let mention_str = format!("@{} ", st.bot.name);
            let member_working = matches!(st.expression, BotExpressionState::Working)
                || !st.active_workers.is_empty();
            mention_strip = mention_strip.child(
                button()
                    .on_press(move || {
                        let mut cur = composer_text.get();
                        if !cur.is_empty() && !cur.ends_with(' ') {
                            cur.push(' ');
                        }
                        cur.push_str(&mention_str);
                        composer_text.set(cur);
                    })
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .pl(px(4.0))
                    .pr(px(9.0))
                    .py(px(3.0))
                    .rounded_full()
                    .bg(pal.soft_tint)
                    .cursor_pointer()
                    .transition_all()
                    .duration(130.0)
                    .hover(|s| s.opacity(0.85))
                    .active(|s| s.scale(0.95))
                    .child(bot_avatar_circle(
                        &st.bot.avatar,
                        st.expression,
                        18.0,
                        theme.dark,
                        false,
                    ))
                    .child(
                        text(format!("@{}", st.bot.name))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(pal.accent),
                    )
                    .child(when(
                        move || member_working,
                        move || {
                            view()
                                .size(px(5.5))
                                .rounded_full()
                                .bg(pal.accent)
                                .animate_pulse()
                        },
                    )),
            );
        }
    }
    mention_strip = mention_strip.child(
        button()
            .on_press(move || {
                let mut cur = composer_text.get();
                if !cur.is_empty() && !cur.ends_with(' ') {
                    cur.push(' ');
                }
                cur.push_str("@everyone ");
                composer_text.set(cur);
            })
            .px(px(10.0))
            .py(px(4.0))
            .rounded_full()
            .bg(theme.surface_subtle)
            .cursor_pointer()
            .hover(move |s| s.bg(theme.surface_hover))
            .child(
                text("@everyone")
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary),
            ),
    );

    let active_quote = reply_quote.get();
    let current_text = composer_text.get();
    let can_send = !current_text.trim().is_empty() && !snap.is_sending;
    let b_send_btn = bridge.clone();
    let rid_btn = room.id.clone();
    let b_send_sub = bridge.clone();
    let rid_sub = room.id.clone();

    let mut composer = view()
        .w_full()
        .items_center()
        .px(px(24.0))
        .pb(px(18.0))
        .pt(px(6.0))
        .child(mention_strip);

    if let Some(q) = active_quote {
        composer = composer.child(render_quote_preview_bar(
            q,
            theme.primary,
            theme.surface_subtle,
            locale,
            theme,
            move || reply_quote.set(None),
        ));
    }

    composer = composer.child(
        view()
            .w_full()
            .max_w(px(760.0))
            .px(px(12.0))
            .py(px(7.0))
            .rounded(px(26.0))
            .bg(theme.surface_elevated)
            .border_1()
            .border_color(theme.border_subtle)
            .shadow_md()
            .flex_row()
            .items_end()
            .gap(px(8.0))
            .child(
                input()
                    .flex_1()
                    .min_w(px(0.0))
                    .min_h(px(34.0))
                    .max_h(px(140.0))
                    .py(px(6.0))
                    .px(px(4.0))
                    .multiline(true)
                    .submit_behavior(SubmitBehavior::Submit)
                    .value(current_text)
                    .placeholder(locale.tr(
                        "Message group (use @Bot or @everyone)…",
                        "在群聊中发消息（支持 @Bot 或 @everyone）…",
                        "在群聊中傳訊息（支援 @Bot 或 @everyone）…",
                    ))
                    .placeholder_color(theme.fg_muted)
                    .caret_color(theme.primary)
                    .text_size(px(13.5))
                    .text_color(theme.fg)
                    .on_change(move |v: &str| composer_text.set(v.to_string()))
                    .on_submit(move |v: &str| {
                        let trimmed = v.trim();
                        if !trimmed.is_empty() {
                            let full_text = compose_with_quote(trimmed, reply_quote.get());
                            b_send_sub.send(BotSpaceCommand::SendRoomMessage {
                                room_id: rid_sub.clone(),
                                text: full_text,
                            });
                            composer_text.set(String::new());
                            reply_quote.set(None);
                        }
                    }),
            )
            .child(
                button()
                    .disabled(!can_send)
                    .on_press(move || {
                        let raw = composer_text.get();
                        let trimmed = raw.trim();
                        if !trimmed.is_empty() {
                            let full_text = compose_with_quote(trimmed, reply_quote.get());
                            b_send_btn.send(BotSpaceCommand::SendRoomMessage {
                                room_id: rid_btn.clone(),
                                text: full_text,
                            });
                            composer_text.set(String::new());
                            reply_quote.set(None);
                        }
                    })
                    .size(px(34.0))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg_linear_to_br()
                    .gradient_from(theme.primary)
                    .gradient_to(theme.primary_hover)
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .transition_all()
                    .duration(140.0)
                    .ease_out()
                    .hover(|s| s.scale(1.06))
                    .active(|s| s.scale(0.92))
                    .disabled_style(|s| s.opacity(0.32))
                    .child(
                        svg(icons::arrow_up())
                            .size(px(16.0))
                            .text_color(theme.primary_fg),
                    ),
            ),
    );

    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .bg(theme.canvas_bg)
        .child(header)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .child(view().w_full().items_center().child(stream)),
        )
        .child(composer)
}

#[allow(clippy::too_many_arguments)]
fn render_room_message_row(
    msg: &BotRoomMessage,
    same_as_prev: bool,
    same_as_next: bool,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    composer_text: Signal<String>,
    reply_quote: Signal<Option<(String, String)>>,
) -> impl IntoElement {
    match msg.sender_kind {
        BotRoomSenderKind::User => {
            let mut bubble = view()
                .max_w(px(530.0))
                .px(px(14.0))
                .py(px(9.5))
                .rounded(px(19.0))
                .bg_linear_to_br()
                .gradient_from(theme.primary)
                .gradient_to(theme.primary_hover)
                .child(
                    text(msg.text.clone())
                        .text_size(px(13.5))
                        .line_height(px(20.5))
                        .text_color(theme.primary_fg),
                );
            if same_as_prev {
                bubble = bubble.rounded_tr(px(7.0));
            }
            if same_as_next {
                bubble = bubble.rounded_br(px(7.0));
            } else {
                bubble = bubble.rounded_br(px(5.0));
            }

            let excerpt = make_quote_excerpt(&msg.text);
            let you_label = locale.tr("You", "你", "你").to_string();
            let mut row = view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(6.0));
            if !excerpt.is_empty() {
                row = row.child(
                    view()
                        .opacity(0.32)
                        .transition_all()
                        .duration(130.0)
                        .hover(|s| s.opacity(1.0))
                        .child(icon_btn(
                            icons::reply(),
                            24.0,
                            12.0,
                            theme.fg_muted,
                            theme.surface_hover,
                            None,
                            move || reply_quote.set(Some((you_label.clone(), excerpt.clone()))),
                        )),
                );
            }
            row.child(bubble)
        }
        BotRoomSenderKind::System => view().w_full().flex_row().justify_center().child(
            view()
                .px(px(12.0))
                .py(px(4.0))
                .rounded_full()
                .bg(theme.surface_subtle)
                .child(
                    text(msg.text.clone())
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                ),
        ),
        BotRoomSenderKind::Bot => {
            let sender_status = msg
                .sender_bot_id
                .as_ref()
                .and_then(|id| status_by_id.get(id))
                .copied();
            let accent = sender_status
                .map(|s| bot_palette(s.bot.avatar.tile_color, theme.dark).accent)
                .unwrap_or(theme.primary);
            let copy_txt = msg.text.clone();
            let quote_excerpt = make_quote_excerpt(&msg.text);
            let quote_sender = msg.sender_label.clone();
            let mention_target = sender_status
                .map(|s| format!("@{} ", s.bot.name))
                .unwrap_or_else(|| format!("@{} ", msg.sender_label));
            let b_copy = bridge.clone();

            let avatar_node = if same_as_next {
                view().w(px(30.0)).flex_shrink_0()
            } else if let Some(st) = sender_status {
                let b_sel = bridge.clone();
                let bid = st.bot.id.clone();
                view().flex_shrink_0().child(
                    button()
                        .on_press(move || b_sel.send(BotSpaceCommand::SelectBot(bid.clone())))
                        .cursor_pointer()
                        .child(bot_avatar_circle(
                            &st.bot.avatar,
                            st.expression,
                            30.0,
                            theme.dark,
                            false,
                        )),
                )
            } else {
                view().size(px(30.0)).flex_shrink_0()
            };

            let md_view = text_view()
                .markdown(Some(SharedString::from(msg.text.clone())))
                .options(MarkdownOptions::default())
                .selectable(true)
                .text_size(px(13.5))
                .text_color(theme.fg);

            let mut bubble = view()
                .px(px(15.0))
                .py(px(10.0))
                .rounded(px(19.0))
                .bg(theme.bot_bubble_bg)
                .child(md_view);
            if same_as_prev {
                bubble = bubble.rounded_tl(px(7.0));
            }
            if same_as_next {
                bubble = bubble.rounded_bl(px(7.0));
            } else {
                bubble = bubble.rounded_bl(px(5.0));
            }

            let mut col = view().max_w(px(600.0)).gap(px(3.0));
            if !same_as_prev {
                col = col.child(
                    button()
                        .on_press(move || {
                            let mut cur = composer_text.get();
                            if !cur.is_empty() && !cur.ends_with(' ') {
                                cur.push(' ');
                            }
                            cur.push_str(&mention_target);
                            composer_text.set(cur);
                        })
                        .pl(px(4.0))
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.8))
                        .child(
                            text(msg.sender_label.clone())
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(accent),
                        ),
                );
            }
            col = col.child(bubble);

            let actions = view()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .opacity(0.38)
                .transition_all()
                .duration(130.0)
                .hover(|s| s.opacity(1.0))
                .child(icon_btn(
                    icons::reply(),
                    24.0,
                    12.0,
                    theme.fg_muted,
                    theme.surface_hover,
                    None,
                    move || reply_quote.set(Some((quote_sender.clone(), quote_excerpt.clone()))),
                ))
                .child(icon_btn(
                    icons::copy(),
                    24.0,
                    12.0,
                    theme.fg_muted,
                    theme.surface_hover,
                    None,
                    move || b_copy.send(BotSpaceCommand::CopyText(copy_txt.clone())),
                ));

            view()
                .w_full()
                .flex_row()
                .items_end()
                .gap(px(8.0))
                .child(avatar_node)
                .child(col)
                .child(actions)
        }
    }
}

/// Renders the inline `To:` New Group composer directly inside the center canvas.
pub fn render_new_group_composer(
    snap: &BotSpaceSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    selected_ids: Signal<Vec<BotId>>,
    filter_query: Signal<String>,
    group_title: Signal<String>,
) -> impl IntoElement {
    let locale = snap.locale;
    let selected = selected_ids.get();
    let query_raw = filter_query.get();
    let query = query_raw.trim().to_ascii_lowercase();
    let title_raw = group_title.get();

    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();

    let b_close = bridge.clone();
    let b_create = bridge.clone();
    let can_create = !selected.is_empty();

    // Selected chips row
    let mut chips = view().flex_row().flex_wrap().items_center().gap(px(6.0));
    for bid in &selected {
        if let Some(st) = status_by_id.get(bid) {
            let pal = bot_palette(st.bot.avatar.tile_color, theme.dark);
            let rm_id = bid.clone();
            chips = chips.child(
                button()
                    .on_press(move || {
                        let mut next = selected_ids.get();
                        next.retain(|id| id != &rm_id);
                        selected_ids.set(next);
                    })
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .pl(px(4.0))
                    .pr(px(8.0))
                    .py(px(3.0))
                    .rounded_full()
                    .bg(pal.soft_tint)
                    .border_1()
                    .border_color(pal.accent)
                    .cursor_pointer()
                    .child(bot_avatar_circle(
                        &st.bot.avatar,
                        st.expression,
                        20.0,
                        theme.dark,
                        false,
                    ))
                    .child(
                        text(st.bot.name.clone())
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                    )
                    .child(
                        svg(icons::x_mark())
                            .size(px(11.0))
                            .text_color(theme.fg_muted),
                    ),
            );
        }
    }

    // Selectable bot rows
    let mut picker_list = view().w_full().gap(px(4.0));
    for st in &snap.statuses {
        if !query.is_empty()
            && !st.bot.name.to_ascii_lowercase().contains(&query)
            && !st.bot.description.to_ascii_lowercase().contains(&query)
        {
            continue;
        }
        let is_sel = selected.contains(&st.bot.id);
        let pal = bot_palette(st.bot.avatar.tile_color, theme.dark);
        let toggle_id = st.bot.id.clone();

        picker_list = picker_list.child(
            button()
                .on_press(move || {
                    let mut next = selected_ids.get();
                    if let Some(pos) = next.iter().position(|id| id == &toggle_id) {
                        next.remove(pos);
                    } else {
                        next.push(toggle_id.clone());
                    }
                    selected_ids.set(next);
                })
                .w_full()
                .px(px(12.0))
                .py(px(9.0))
                .rounded(px(13.0))
                .bg(if is_sel {
                    pal.soft_tint
                } else {
                    theme.surface_card
                })
                .border_1()
                .border_color(if is_sel {
                    pal.accent
                } else {
                    theme.border_subtle
                })
                .flex_row()
                .items_center()
                .gap(px(11.0))
                .cursor_pointer()
                .transition_all()
                .duration(140.0)
                .ease_out()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(bot_avatar_circle(
                    &st.bot.avatar,
                    st.expression,
                    36.0,
                    theme.dark,
                    false,
                ))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            text(st.bot.name.clone())
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            text(
                                if st.bot.description.trim().is_empty() {
                                    locale.tr("Specialist Bot", "专属 Bot", "專屬 Bot")
                                } else {
                                    st.bot.description.as_str()
                                }
                                .to_string(),
                            )
                            .text_size(px(12.0))
                            .text_color(theme.fg_muted)
                            .truncate(),
                        ),
                )
                .child(
                    view()
                        .size(px(22.0))
                        .rounded_full()
                        .bg(if is_sel {
                            pal.accent
                        } else {
                            theme.surface_subtle
                        })
                        .border_1()
                        .border_color(if is_sel { pal.accent } else { theme.border })
                        .items_center()
                        .justify_center()
                        .child(when(
                            move || is_sel,
                            move || {
                                svg(icons::check())
                                    .size(px(12.0))
                                    .text_color(contrast_fg(pal.accent))
                            },
                        )),
                ),
        );
    }

    let selected_for_create = selected.clone();
    let title_for_create = title_raw.clone();

    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .bg(theme.canvas_bg)
        .child(
            view()
                .w_full()
                .h(px(62.0))
                .px(px(22.0))
                .bg(theme.glass_header_bg)
                .backdrop_blur(px(18.0))
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(locale.tr("New Group Chat", "新建群聊", "新建群聊"))
                        .text_size(px(15.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.fg),
                )
                .child(icon_btn(
                    icons::x_mark(),
                    30.0,
                    15.0,
                    theme.fg_muted,
                    theme.surface_hover,
                    None,
                    move || b_close.send(BotSpaceCommand::CloseSubView),
                )),
        )
        .child(
            scroll().flex_1().min_h(px(0.0)).child(
                view()
                    .w_full()
                    .max_w(px(620.0))
                    .px(px(24.0))
                    .py(px(22.0))
                    .gap(px(16.0))
                    .child(
                        view()
                            .w_full()
                            .p(px(12.0))
                            .rounded(px(16.0))
                            .bg(theme.surface_card)
                            .border_1()
                            .border_color(theme.border)
                            .gap(px(10.0))
                            .child(
                                view()
                                    .w_full()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        text(locale.tr("To:", "成员：", "成員："))
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.fg_muted),
                                    )
                                    .child(
                                        input()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .value(query_raw)
                                            .placeholder(locale.tr(
                                                "Filter bots to add…",
                                                "筛选要加入群聊的 Bot…",
                                                "篩選要加入群聊的 Bot…",
                                            ))
                                            .placeholder_color(theme.fg_muted)
                                            .caret_color(theme.primary)
                                            .text_size(px(13.0))
                                            .text_color(theme.fg)
                                            .on_change(move |v: &str| {
                                                filter_query.set(v.to_string())
                                            }),
                                    ),
                            )
                            .child(chips),
                    )
                    .child(
                        view()
                            .w_full()
                            .h(px(38.0))
                            .px(px(12.0))
                            .rounded(px(12.0))
                            .bg(theme.input_bg)
                            .border_1()
                            .border_color(theme.border)
                            .justify_center()
                            .child(
                                input()
                                    .w_full()
                                    .value(title_raw)
                                    .placeholder(locale.tr(
                                        "Optional group name (auto-named from members if blank)",
                                        "群聊名称（留空则按成员自动命名）",
                                        "群聊名稱（留空則依成員自動命名）",
                                    ))
                                    .placeholder_color(theme.fg_muted)
                                    .caret_color(theme.primary)
                                    .text_size(px(13.0))
                                    .text_color(theme.fg)
                                    .on_change(move |v: &str| group_title.set(v.to_string())),
                            ),
                    )
                    .child(picker_list)
                    .child(view().w_full().flex_row().justify_end().pt(px(6.0)).child(
                        gradient_button(
                            locale.tr("Create Group", "创建群聊", "建立群聊"),
                            Some(icons::users()),
                            theme.primary,
                            theme.primary_hover,
                            theme.primary_fg,
                            !can_create,
                            move || {
                                let lead = selected_for_create.first().cloned();
                                b_create.send(BotSpaceCommand::CreateRoom {
                                    title: title_for_create.trim().to_string(),
                                    member_bot_ids: selected_for_create.clone(),
                                    lead_bot_id: lead,
                                });
                                selected_ids.set(Vec::new());
                                filter_query.set(String::new());
                                group_title.set(String::new());
                            },
                        ),
                    )),
            ),
        )
}

fn render_time_divider(ts_ms: i64, theme: SpaceTheme) -> impl IntoElement {
    view()
        .w_full()
        .flex_row()
        .justify_center()
        .py(px(4.0))
        .child(
            text(format_time_hm(ts_ms))
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted),
        )
}

fn render_inline_bot_event_pill(
    event: &BotTimelineEventPayload,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    inspector_open: Signal<bool>,
    inspector_tab: Signal<usize>,
) -> impl IntoElement {
    let target_status = event
        .bot_id
        .as_ref()
        .and_then(|id| status_by_id.get(id))
        .copied();
    let bot_name = event
        .bot_name
        .as_deref()
        .or_else(|| target_status.map(|s| s.bot.name.as_str()))
        .unwrap_or("Bot");

    let (icon_src, label, is_routine) = match event.kind {
        BotTimelineEventKind::CreatedBot => (
            icons::sparkles(),
            match locale {
                BotSpaceLocale::En => format!("Created bot {bot_name}"),
                BotSpaceLocale::ZhCn => format!("已创建 Bot · {bot_name}"),
                BotSpaceLocale::ZhTw => format!("已建立 Bot · {bot_name}"),
            },
            false,
        ),
        BotTimelineEventKind::MessagedBot => (
            icons::message_circle(),
            match locale {
                BotSpaceLocale::En => format!("Messaged {bot_name}"),
                BotSpaceLocale::ZhCn => format!("已向 {bot_name} 发送消息"),
                BotSpaceLocale::ZhTw => format!("已向 {bot_name} 傳送訊息"),
            },
            false,
        ),
        BotTimelineEventKind::MessageFromBot => (
            icons::message_circle(),
            match locale {
                BotSpaceLocale::En => format!("Message from {bot_name}"),
                BotSpaceLocale::ZhCn => format!("收到来自 {bot_name} 的消息"),
                BotSpaceLocale::ZhTw => format!("收到來自 {bot_name} 的訊息"),
            },
            false,
        ),
        BotTimelineEventKind::CreatedRoutine => {
            let title = event.title.as_deref().unwrap_or("Routine");
            (
                icons::clock(),
                match locale {
                    BotSpaceLocale::En => format!("Created routine · {title}"),
                    BotSpaceLocale::ZhCn => format!("已创建例行任务 · {title}"),
                    BotSpaceLocale::ZhTw => format!("已建立例行任務 · {title}"),
                },
                true,
            )
        }
        BotTimelineEventKind::RunningRoutine => {
            let title = event.title.as_deref().unwrap_or("Routine");
            (
                icons::clock(),
                match locale {
                    BotSpaceLocale::En => format!("Running routine · {title}"),
                    BotSpaceLocale::ZhCn => format!("正在执行例行任务 · {title}"),
                    BotSpaceLocale::ZhTw => format!("正在執行例行任務 · {title}"),
                },
                true,
            )
        }
        BotTimelineEventKind::UpdatedAvatar => (
            icons::sparkles(),
            match locale {
                BotSpaceLocale::En => format!("Updated {bot_name}'s avatar"),
                BotSpaceLocale::ZhCn => format!("已更新 {bot_name} 的形象"),
                BotSpaceLocale::ZhTw => format!("已更新 {bot_name} 的形象"),
            },
            true,
        ),
    };

    let target_bot_id = event.bot_id.clone();
    let b_click = bridge.clone();

    view().w_full().flex_row().justify_center().child(
        button()
            .on_press(move || {
                if is_routine {
                    inspector_open.set(true);
                    inspector_tab.set(0);
                } else if let Some(bid) = &target_bot_id {
                    b_click.send(BotSpaceCommand::SelectBot(bid.clone()));
                }
            })
            .flex_row()
            .items_center()
            .gap(px(7.0))
            .px(px(12.0))
            .py(px(5.0))
            .rounded_full()
            .bg(theme.surface_card)
            .border_1()
            .border_color(theme.border_subtle)
            .shadow_2xs()
            .cursor_pointer()
            .transition_all()
            .duration(140.0)
            .ease_out()
            .hover(move |s| s.bg(theme.surface_hover))
            .child(if let Some(st) = target_status {
                view().child(bot_avatar_circle(
                    &st.bot.avatar,
                    st.expression,
                    18.0,
                    theme.dark,
                    false,
                ))
            } else {
                view().child(svg(icon_src).size(px(13.0)).text_color(theme.primary))
            })
            .child(
                text(label)
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary),
            )
            .child(
                svg(icons::chevron_right())
                    .size(px(12.0))
                    .text_color(theme.fg_muted),
            ),
    )
}

#[allow(clippy::too_many_arguments)]
fn render_inline_avatar_updated_card(
    item_id: &str,
    event: &BotTimelineEventPayload,
    current_bot_id: &BotId,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    inspector_open: Signal<bool>,
    inspector_tab: Signal<usize>,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let target_status = event
        .bot_id
        .as_ref()
        .and_then(|id| status_by_id.get(id))
        .copied();
    let is_self = event.bot_id.as_ref().is_none_or(|id| id == current_bot_id);
    let bot_name = event
        .bot_name
        .as_deref()
        .or_else(|| target_status.map(|s| s.bot.name.as_str()))
        .unwrap_or("Bot");

    let avatar = event
        .avatar
        .clone()
        .or_else(|| target_status.map(|s| s.bot.avatar.clone()))
        .unwrap_or_default();
    let pal = bot_palette(avatar.tile_color, theme.dark);
    let live_key = format!("timeline-avatar:{item_id}:v{}", avatar.revision);

    let heading = if is_self {
        locale
            .tr("Updated avatar", "已更新形象", "已更新形象")
            .to_string()
    } else {
        match locale {
            BotSpaceLocale::En => format!("Updated {bot_name}'s avatar"),
            BotSpaceLocale::ZhCn => format!("已更新 {bot_name} 的形象"),
            BotSpaceLocale::ZhTw => format!("已更新 {bot_name} 的形象"),
        }
    };

    let (shape_title, kind_badge) = match &avatar.kind {
        BotAvatarKind::Silhouette { spec } => (
            spec.name.clone(),
            locale.tr("3D Silhouette", "3D 轮廓", "3D 輪廓"),
        ),
        BotAvatarKind::Mascot { species } => (
            species_label(*species, locale).to_string(),
            locale.tr("Mascot", "内置形象", "內建形象"),
        ),
        BotAvatarKind::Emoji { emoji } => (emoji.clone(), locale.tr("Emoji", "表情", "表情")),
        BotAvatarKind::CustomImage { .. } => (
            event.title.clone().unwrap_or_else(|| {
                locale
                    .tr("Custom image", "自定义图片", "自訂圖片")
                    .to_string()
            }),
            locale.tr("Image", "图片", "圖片"),
        ),
    };

    let color_label = avatar_color_label(avatar.tile_color, locale);
    let rev_label = format!("v{}", avatar.revision);
    let peer_bot_id = (!is_self).then(|| event.bot_id.clone()).flatten();
    let b_click = bridge.clone();

    view()
        .w_full()
        .flex_row()
        .justify_center()
        .py(px(2.0))
        .child(
            button()
                .on_press(move || {
                    avatar_clock.trigger_happy();
                    if let Some(bid) = &peer_bot_id {
                        b_click.send(BotSpaceCommand::SelectBot(bid.clone()));
                    }
                    inspector_open.set(true);
                    inspector_tab.set(0);
                })
                .max_w(px(368.0))
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .px(px(12.0))
                .py(px(9.0))
                .rounded(px(16.0))
                .bg(theme.surface_card)
                .border_1()
                .border_color(with_alpha(pal.accent, 0.28))
                .shadow_2xs()
                .cursor_pointer()
                .transition_all()
                .duration(140.0)
                .ease_out()
                .hover(move |s| s.bg(theme.surface_hover))
                .child(bot_avatar_live_passive(
                    &live_key,
                    &avatar,
                    BotExpressionState::Idle,
                    56.0,
                    theme.dark,
                    false,
                    avatar_clock,
                ))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(3.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(svg(icons::sparkles()).size(px(12.0)).text_color(pal.accent))
                                .child(
                                    text(heading)
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg_muted),
                                ),
                        )
                        .child(
                            text(shape_title)
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.0))
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(view().size(px(8.0)).rounded_full().bg(pal.accent))
                                        .child(
                                            text(color_label)
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.fg_secondary),
                                        ),
                                )
                                .child(badge_pill(kind_badge, pal.soft_tint, pal.accent))
                                .child(
                                    text(rev_label)
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg_muted),
                                ),
                        ),
                )
                .child(
                    svg(icons::chevron_right())
                        .size(px(14.0))
                        .text_color(theme.fg_muted),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::{compose_with_quote, make_quote_excerpt};

    #[test]
    fn quote_excerpt_collapses_whitespace_and_truncates_unicode_safely() {
        assert_eq!(make_quote_excerpt("  hello\n\tworld  "), "hello world");
        let long_cjk = "你好世界".repeat(40);
        let excerpt = make_quote_excerpt(&long_cjk);
        assert!(excerpt.ends_with('…'));
        assert_eq!(excerpt.chars().count(), 109);
    }

    #[test]
    fn compose_with_quote_formats_sender_and_falls_back_cleanly() {
        assert_eq!(
            compose_with_quote("  sounds good ", Some(("Grok".into(), "Ship it".into()))),
            "> Grok: Ship it\n\nsounds good"
        );
        assert_eq!(
            compose_with_quote("plain reply", Some(("Grok".into(), "   ".into()))),
            "plain reply"
        );
        assert_eq!(compose_with_quote("  hi  ", None), "hi");
    }
}
