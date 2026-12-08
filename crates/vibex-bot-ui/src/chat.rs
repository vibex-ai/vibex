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
    avatar::{AvatarLiveClock, bot_avatar_circle, bot_avatar_live, bot_group_avatar},
    bridge::{BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot},
    controls::{badge_pill, format_time_hm, gradient_button, icon_btn, pill_button},
    icons,
    theme::{SpaceTheme, avatar_color_label, bot_palette, contrast_fg, species_label, with_alpha},
};

/// Renders the Direct Bot IM conversation stage.
#[allow(clippy::too_many_arguments)]
pub fn render_direct_chat(
    snap: &BotSpaceSnapshot,
    status: &BotStatusSnapshot,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    composer_text: Signal<String>,
    inspector_open: Signal<bool>,
    inspector_tab: Signal<usize>,
    avatar_clock: AvatarLiveClock,
) -> impl IntoElement {
    let locale = snap.locale;
    let bot = &status.bot;
    let pal = bot_palette(bot.avatar.tile_color, theme.dark);
    let pin_key = format!("bot:{}", bot.id.as_str());
    let is_pinned = snap.pinned_keys.iter().any(|k| k == &pin_key);
    let has_soul_drift = snap
        .direct_memory
        .as_ref()
        .is_some_and(|m| m.soul_drift.is_some());

    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();

    // 1. Frosted-glass centered IM header
    let b_pin = bridge.clone();
    let pin_key_cmd = pin_key.clone();
    let subtitle = if bot.paused {
        locale.tr("Paused", "已暂停", "已暫停").to_string()
    } else if matches!(status.expression, BotExpressionState::Working) || snap.is_sending {
        locale.tr("Working…", "正在处理…", "正在處理…").to_string()
    } else if !bot.description.trim().is_empty() {
        bot.description.clone()
    } else {
        locale.tr("Online", "在线", "在線").to_string()
    };

    let header = view()
        .w_full()
        .h(px(62.0))
        .px(px(18.0))
        .bg(theme.glass_header_bg)
        .backdrop_blur(px(18.0))
        .border_b_1()
        .border_color(theme.border_subtle)
        .flex_row()
        .items_center()
        .justify_between()
        .child(view().w(px(72.0))) // Symmetry spacer
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(bot_avatar_live(
                    bot.id.as_str(),
                    &bot.avatar,
                    status.expression,
                    38.0,
                    theme.dark,
                    true,
                    avatar_clock,
                ))
                .child(
                    view()
                        .min_w(px(0.0))
                        .gap(px(1.0))
                        .child(
                            text(bot.name.clone())
                                .text_size(px(14.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            text(subtitle)
                                .text_size(px(11.5))
                                .text_color(if bot.paused {
                                    theme.warning
                                } else if matches!(status.expression, BotExpressionState::Working) {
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
                .w(px(72.0))
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(4.0))
                .child(icon_btn(
                    icons::star(is_pinned),
                    30.0,
                    15.0,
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
                    15.0,
                    if inspector_open.get() {
                        pal.accent
                    } else {
                        theme.fg_muted
                    },
                    theme.surface_hover,
                    if inspector_open.get() {
                        Some(pal.soft_tint)
                    } else {
                        None
                    },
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
                .bg(theme.surface_subtle)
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
                    Some(pal.accent),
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
                            Some(pal.accent),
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
                            Some(theme.border),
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

    if !status.active_workers.is_empty() {
        let mut strip = view()
            .w_full()
            .px(px(20.0))
            .py(px(7.0))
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
                        .border_1()
                        .border_color(pal.accent)
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.85))
                        .child(
                            view()
                                .size(px(6.5))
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

    // 3. Conversation timeline stream
    let mut stream = view()
        .w_full()
        .max_w(px(780.0))
        .px(px(24.0))
        .py(px(20.0))
        .gap(px(14.0));

    let mut rendered_count = 0usize;
    let mut last_ts: Option<i64> = None;

    for item in &snap.direct_timeline {
        let show_time = match last_ts {
            None => true,
            Some(prev) => item.timestamp_ms.saturating_sub(prev) > 15 * 60 * 1_000,
        };

        match &item.payload {
            TimelinePayload::UserMessage(msg) => {
                if msg.text.trim().is_empty() && msg.attachments.is_empty() {
                    continue;
                }
                if show_time {
                    stream = stream.child(render_time_divider(item.timestamp_ms, theme));
                }
                last_ts = Some(item.timestamp_ms);
                rendered_count += 1;

                let mut bubble = view()
                    .max_w(px(540.0))
                    .px(px(15.0))
                    .py(px(10.0))
                    .rounded(px(20.0))
                    .rounded_br(px(6.0))
                    .bg_linear_to_br()
                    .gradient_from(pal.bubble_from)
                    .gradient_to(pal.bubble_to)
                    .shadow_sm()
                    .gap(px(6.0));

                if !msg.text.trim().is_empty() {
                    bubble = bubble.child(
                        text(msg.text.clone())
                            .text_size(px(13.5))
                            .line_height(px(20.0))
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

                stream = stream.child(view().w_full().flex_row().justify_end().child(bubble));
            }
            TimelinePayload::AgentMessage(msg) => {
                if msg.text.trim().is_empty() {
                    continue;
                }
                if show_time {
                    stream = stream.child(render_time_divider(item.timestamp_ms, theme));
                }
                last_ts = Some(item.timestamp_ms);
                rendered_count += 1;

                let copy_txt = msg.text.clone();
                let b_copy = bridge.clone();
                let md_view = text_view()
                    .markdown(Some(SharedString::from(msg.text.clone())))
                    .options(MarkdownOptions::default())
                    .selectable(true)
                    .text_size(px(13.5))
                    .text_color(theme.fg);

                let bubble = view()
                    .max_w(px(610.0))
                    .min_w(px(64.0))
                    .px(px(16.0))
                    .py(px(11.0))
                    .rounded(px(20.0))
                    .rounded_bl(px(6.0))
                    .bg(theme.bot_bubble_bg)
                    .border_1()
                    .border_color(theme.bot_bubble_border)
                    .shadow_2xs()
                    .child(md_view);

                stream = stream.child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_end()
                        .gap(px(8.0))
                        .child(bot_avatar_circle(
                            &bot.avatar,
                            status.expression,
                            28.0,
                            theme.dark,
                            false,
                        ))
                        .child(bubble)
                        .child(icon_btn(
                            icons::copy(),
                            26.0,
                            13.0,
                            theme.fg_muted,
                            theme.surface_hover,
                            None,
                            move || b_copy.send(BotSpaceCommand::CopyText(copy_txt.clone())),
                        )),
                );
            }
            TimelinePayload::SystemNotice(notice) => {
                if let Some(event) = BotTimelineEventPayload::try_parse_from_notice(
                    item.correlation_id.as_ref().map(|c| c.as_str()),
                    &notice.message,
                ) {
                    rendered_count += 1;
                    if event.kind == BotTimelineEventKind::UpdatedAvatar {
                        stream = stream.child(render_inline_avatar_updated_card(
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
                        ));
                    } else {
                        stream = stream.child(render_inline_bot_event_pill(
                            &event,
                            &status_by_id,
                            locale,
                            theme,
                            bridge.clone(),
                            inspector_open,
                            inspector_tab,
                        ));
                    }
                }
            }
            TimelinePayload::Error(err) => {
                rendered_count += 1;
                stream = stream.child(
                    view().w_full().flex_row().justify_center().child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .px(px(12.0))
                            .py(px(6.0))
                            .rounded_full()
                            .bg(with_alpha(theme.danger, 0.10))
                            .border_1()
                            .border_color(with_alpha(theme.danger, 0.28))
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
            .border_color(pal.accent)
            .shadow_xs()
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
                Some(pal.accent),
                move || {
                    b_dismiss.send(BotSpaceCommand::DismissNeedsYou {
                        bot_id: bid.clone(),
                        item_id: iid.clone(),
                    })
                },
            )));
        }

        stream = stream.child(view().w_full().flex_row().justify_start().child(card));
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
            view().w_full().flex_row().justify_start().child(
                view()
                    .w_full()
                    .max_w(px(540.0))
                    .p(px(14.0))
                    .rounded(px(16.0))
                    .bg(theme.surface_card)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_xs()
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
    if matches!(status.expression, BotExpressionState::Working) || snap.is_sending {
        stream = stream.child(
            view()
                .w_full()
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
                        .rounded_bl(px(6.0))
                        .bg(theme.bot_bubble_bg)
                        .border_1()
                        .border_color(theme.bot_bubble_border)
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            view()
                                .size(px(6.5))
                                .rounded_full()
                                .bg(pal.accent)
                                .animate_bounce(),
                        )
                        .child(
                            view()
                                .size(px(6.5))
                                .rounded_full()
                                .bg(pal.accent)
                                .opacity(0.75)
                                .animate_pulse(),
                        )
                        .child(
                            view()
                                .size(px(6.5))
                                .rounded_full()
                                .bg(pal.accent)
                                .opacity(0.55)
                                .animate_bounce(),
                        ),
                ),
        );
    }

    // Empty state hero with 3 clickable starter prompts
    if rendered_count == 0 && status.needs_you.is_empty() && !snap.is_sending {
        let starters = [
            locale.tr(
                "Create a daily morning briefing routine for me",
                "帮我创建一个每天早上的例行简报任务",
                "幫我建立一個每天早上的例行簡報任務",
            ),
            locale.tr(
                "Create a specialist research Bot to work alongside you",
                "帮我创建一个专门做调研的 Bot 协助你",
                "幫我建立一個專門做調研的 Bot 協助你",
            ),
            locale.tr(
                "What projects and memory do you currently have access to?",
                "你目前可以访问哪些项目和记忆？",
                "你目前可以存取哪些專案和記憶？",
            ),
        ];

        let mut starter_col = view().w_full().max_w(px(460.0)).gap(px(8.0));
        for prompt_str in starters {
            let b_st = bridge.clone();
            let bid = bot.id.clone();
            let txt = prompt_str.to_string();
            starter_col = starter_col.child(
                button()
                    .on_press(move || {
                        b_st.send(BotSpaceCommand::SendDirectMessage {
                            bot_id: bid.clone(),
                            text: txt.clone(),
                        })
                    })
                    .w_full()
                    .px(px(14.0))
                    .py(px(10.0))
                    .rounded(px(14.0))
                    .bg(theme.surface_card)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .shadow_2xs()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .transition_all()
                    .duration(150.0)
                    .ease_out()
                    .hover(move |s| s.bg(theme.surface_hover).border_color(pal.accent))
                    .active(|s| s.scale(0.985))
                    .child(
                        text(prompt_str)
                            .text_size(px(12.5))
                            .text_color(theme.fg_secondary)
                            .truncate(),
                    )
                    .child(
                        svg(icons::chevron_right())
                            .size(px(14.0))
                            .text_color(pal.accent),
                    ),
            );
        }

        stream = stream.child(
            view()
                .w_full()
                .py(px(48.0))
                .items_center()
                .gap(px(14.0))
                .child(
                    view()
                        .p(px(8.0))
                        .rounded_full()
                        .bg(pal.soft_tint)
                        .child(bot_avatar_circle(
                            &bot.avatar,
                            status.expression,
                            76.0,
                            theme.dark,
                            true,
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
                .child(starter_col),
        );
    }

    // 4. Floating elevated rounded pill composer
    let b_fresh = bridge.clone();
    let bid_fresh = bot.id.clone();
    let b_send_btn = bridge.clone();
    let bid_send_btn = bot.id.clone();
    let b_send_sub = bridge.clone();
    let bid_send_sub = bot.id.clone();
    let current_text = composer_text.get();
    let can_send = !current_text.trim().is_empty() && !snap.is_sending;

    let placeholder = match locale {
        BotSpaceLocale::En => format!("Message {}…", bot.name),
        BotSpaceLocale::ZhCn => format!("给 {} 发消息…", bot.name),
        BotSpaceLocale::ZhTw => format!("傳訊息給 {}…", bot.name),
    };

    let composer = view()
        .w_full()
        .items_center()
        .px(px(24.0))
        .pb(px(18.0))
        .pt(px(8.0))
        .child(
            view()
                .w_full()
                .max_w(px(760.0))
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(26.0))
                .bg(theme.surface_elevated)
                .border_1()
                .border_color(theme.border)
                .shadow_md()
                .flex_row()
                .items_end()
                .gap(px(8.0))
                .child(icon_btn(
                    icons::plus(),
                    34.0,
                    16.0,
                    theme.fg_secondary,
                    theme.surface_hover,
                    Some(theme.surface_subtle),
                    move || b_fresh.send(BotSpaceCommand::StartFreshChat(bid_fresh.clone())),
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
                                b_send_sub.send(BotSpaceCommand::SendDirectMessage {
                                    bot_id: bid_send_sub.clone(),
                                    text: trimmed.to_string(),
                                });
                                composer_text.set(String::new());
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
                                b_send_btn.send(BotSpaceCommand::SendDirectMessage {
                                    bot_id: bid_send_btn.clone(),
                                    text: trimmed.to_string(),
                                });
                                composer_text.set(String::new());
                            }
                        })
                        .size(px(34.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg_linear_to_br()
                        .gradient_from(pal.grad_from)
                        .gradient_to(pal.grad_to)
                        .shadow_xs()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .transition_all()
                        .duration(140.0)
                        .ease_out()
                        .hover(|s| s.scale(1.06))
                        .active(|s| s.scale(0.92))
                        .disabled_style(|s| s.opacity(0.35))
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

/// Renders the Multi-Bot Group Room IM conversation stage.
pub fn render_room_chat(
    snap: &BotSpaceSnapshot,
    room: &BotRoomRecord,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    composer_text: Signal<String>,
    inspector_open: Signal<bool>,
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

    let member_sub = match locale {
        BotSpaceLocale::En => format!("{} bots", room.member_bot_ids.len()),
        BotSpaceLocale::ZhCn => format!("{} 个 Bot", room.member_bot_ids.len()),
        BotSpaceLocale::ZhTw => format!("{} 個 Bot", room.member_bot_ids.len()),
    };

    let b_pin = bridge.clone();
    let pin_key_cmd = pin_key.clone();

    let header = view()
        .w_full()
        .h(px(62.0))
        .px(px(18.0))
        .bg(theme.glass_header_bg)
        .backdrop_blur(px(18.0))
        .border_b_1()
        .border_color(theme.border_subtle)
        .flex_row()
        .items_center()
        .justify_between()
        .child(view().w(px(72.0)))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(bot_group_avatar(
                    &header_members,
                    38.0,
                    theme.canvas_bg,
                    theme.dark,
                ))
                .child(
                    view()
                        .min_w(px(0.0))
                        .gap(px(1.0))
                        .child(
                            text(room.title.clone())
                                .text_size(px(14.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            text(member_sub)
                                .text_size(px(11.5))
                                .text_color(theme.fg_muted),
                        ),
                ),
        )
        .child(
            view()
                .w(px(72.0))
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(4.0))
                .child(icon_btn(
                    icons::star(is_pinned),
                    30.0,
                    15.0,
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
                    15.0,
                    if inspector_open.get() {
                        theme.primary
                    } else {
                        theme.fg_muted
                    },
                    theme.surface_hover,
                    if inspector_open.get() {
                        Some(theme.surface_active)
                    } else {
                        None
                    },
                    move || inspector_open.set(!inspector_open.get()),
                )),
        );

    // Room message stream
    let mut stream = view()
        .w_full()
        .max_w(px(780.0))
        .px(px(24.0))
        .py(px(20.0))
        .gap(px(14.0));

    let mut last_ts: Option<i64> = None;
    for msg in &snap.room_messages {
        let show_time = match last_ts {
            None => true,
            Some(prev) => msg.created_at_ms.saturating_sub(prev) > 15 * 60 * 1_000,
        };
        if show_time {
            stream = stream.child(render_time_divider(msg.created_at_ms, theme));
        }
        last_ts = Some(msg.created_at_ms);

        stream = stream.child(render_room_message_row(
            msg,
            &status_by_id,
            theme,
            bridge.clone(),
        ));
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
                    .border_1()
                    .border_color(theme.border_subtle)
                    .cursor_pointer()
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
                    ),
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
            .border_1()
            .border_color(theme.border_subtle)
            .cursor_pointer()
            .hover(move |s| s.bg(theme.surface_hover))
            .child(
                text("@everyone")
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary),
            ),
    );

    let current_text = composer_text.get();
    let can_send = !current_text.trim().is_empty() && !snap.is_sending;
    let b_send_btn = bridge.clone();
    let rid_btn = room.id.clone();
    let b_send_sub = bridge.clone();
    let rid_sub = room.id.clone();

    let composer = view()
        .w_full()
        .items_center()
        .px(px(24.0))
        .pb(px(18.0))
        .pt(px(6.0))
        .child(mention_strip)
        .child(
            view()
                .w_full()
                .max_w(px(760.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(26.0))
                .bg(theme.surface_elevated)
                .border_1()
                .border_color(theme.border)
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
                                b_send_sub.send(BotSpaceCommand::SendRoomMessage {
                                    room_id: rid_sub.clone(),
                                    text: trimmed.to_string(),
                                });
                                composer_text.set(String::new());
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
                                b_send_btn.send(BotSpaceCommand::SendRoomMessage {
                                    room_id: rid_btn.clone(),
                                    text: trimmed.to_string(),
                                });
                                composer_text.set(String::new());
                            }
                        })
                        .size(px(34.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg_linear_to_br()
                        .gradient_from(theme.primary)
                        .gradient_to(theme.primary_hover)
                        .shadow_xs()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.scale(1.06))
                        .active(|s| s.scale(0.92))
                        .disabled_style(|s| s.opacity(0.35))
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

fn render_room_message_row(
    msg: &BotRoomMessage,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    match msg.sender_kind {
        BotRoomSenderKind::User => view().w_full().flex_row().justify_end().child(
            view()
                .max_w(px(540.0))
                .px(px(15.0))
                .py(px(10.0))
                .rounded(px(20.0))
                .rounded_br(px(6.0))
                .bg_linear_to_br()
                .gradient_from(theme.primary)
                .gradient_to(theme.primary_hover)
                .shadow_sm()
                .child(
                    text(msg.text.clone())
                        .text_size(px(13.5))
                        .line_height(px(20.0))
                        .text_color(theme.primary_fg),
                ),
        ),
        BotRoomSenderKind::System => view().w_full().flex_row().justify_center().child(
            view()
                .px(px(12.0))
                .py(px(4.0))
                .rounded_full()
                .bg(theme.surface_subtle)
                .border_1()
                .border_color(theme.border_subtle)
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
            let b_copy = bridge.clone();

            let avatar_node = if let Some(st) = sender_status {
                let b_sel = bridge.clone();
                let bid = st.bot.id.clone();
                view().child(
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
                view().size(px(30.0))
            };

            let md_view = text_view()
                .markdown(Some(SharedString::from(msg.text.clone())))
                .options(MarkdownOptions::default())
                .selectable(true)
                .text_size(px(13.5))
                .text_color(theme.fg);

            view()
                .w_full()
                .flex_row()
                .items_end()
                .gap(px(8.0))
                .child(avatar_node)
                .child(
                    view()
                        .max_w(px(600.0))
                        .gap(px(3.0))
                        .child(
                            text(msg.sender_label.clone())
                                .pl(px(4.0))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(accent),
                        )
                        .child(
                            view()
                                .px(px(16.0))
                                .py(px(11.0))
                                .rounded(px(20.0))
                                .rounded_bl(px(6.0))
                                .bg(theme.bot_bubble_bg)
                                .border_1()
                                .border_color(theme.bot_bubble_border)
                                .shadow_2xs()
                                .child(md_view),
                        ),
                )
                .child(icon_btn(
                    icons::copy(),
                    26.0,
                    13.0,
                    theme.fg_muted,
                    theme.surface_hover,
                    None,
                    move || b_copy.send(BotSpaceCommand::CopyText(copy_txt.clone())),
                ))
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
                .child(
                    view()
                        .p(px(4.0))
                        .rounded_full()
                        .bg(pal.soft_tint)
                        .flex_shrink_0()
                        .child(bot_avatar_live(
                            &live_key,
                            &avatar,
                            BotExpressionState::Idle,
                            50.0,
                            theme.dark,
                            false,
                            avatar_clock,
                        )),
                )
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
