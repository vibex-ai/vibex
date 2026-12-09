//! Center IM chat stage for Direct Bot conversations, Multi-Bot Group Rooms,
//! and the inline `To:` New Group composer, rendered in Native Shell (`nsh`).

use std::{collections::HashMap, sync::Arc};

use nsh_base::{
    button, input,
    text_view::{MarkdownOptions, text_view},
};
use nsh_core::prelude::*;
use vibex_core::{
    AgentMessagePhase, BotAvatar, BotAvatarKind, BotExpressionState, BotId, BotRoomMessage,
    BotRoomRecord, BotRoomSenderKind, BotSoulDriftResolution, BotStatusSnapshot,
    BotTimelineEventKind, BotTimelineEventPayload, ProjectId, TimelineItem, TimelinePayload,
    VIBEX_USE_REACTION_CORRELATION_PREFIX,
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
    let heading = locale.tr_fmt(
        "Replying to {sender}",
        "回复 {sender}",
        "回覆 {sender}",
        &[("sender", sender)],
    );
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DirectEntryKind {
    User,
    Bot,
    System,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DirectRenderEntry {
    TimelineItem {
        orig_idx: usize,
        kind: DirectEntryKind,
        ts_ms: i64,
    },
    StreamingBot {
        text: String,
        ts_ms: i64,
    },
}

impl DirectRenderEntry {
    fn kind(&self) -> DirectEntryKind {
        match self {
            Self::TimelineItem { kind, .. } => *kind,
            Self::StreamingBot { .. } => DirectEntryKind::Bot,
        }
    }

    fn ts_ms(&self) -> i64 {
        match self {
            Self::TimelineItem { ts_ms, .. } | Self::StreamingBot { ts_ms, .. } => *ts_ms,
        }
    }
}

/// Projects raw direct-session timeline items into visible render entries,
/// coalescing incremental [`TimelinePayload::AgentMessageDelta`] chunks into a
/// live streaming Bot bubble whenever no finalized [`TimelinePayload::AgentMessage`]
/// has superseded that turn yet.
fn collect_direct_chat_entries(timeline: &[TimelineItem]) -> (Vec<DirectRenderEntry>, bool) {
    let mut entries = Vec::new();
    let mut pending_text = String::new();
    let mut pending_ts: Option<i64> = None;
    let mut pending_saw_final_answer = false;

    let flush_pending = |entries: &mut Vec<DirectRenderEntry>,
                         pending_text: &mut String,
                         pending_ts: &mut Option<i64>,
                         pending_saw_final_answer: &mut bool| {
        if !pending_text.trim().is_empty() {
            entries.push(DirectRenderEntry::StreamingBot {
                text: std::mem::take(pending_text),
                ts_ms: pending_ts.unwrap_or(0),
            });
        } else {
            pending_text.clear();
        }
        *pending_ts = None;
        *pending_saw_final_answer = false;
    };

    for (idx, item) in timeline.iter().enumerate() {
        match &item.payload {
            TimelinePayload::UserMessage(msg) => {
                if msg.text.trim().is_empty() && msg.attachments.is_empty() {
                    continue;
                }
                flush_pending(
                    &mut entries,
                    &mut pending_text,
                    &mut pending_ts,
                    &mut pending_saw_final_answer,
                );
                entries.push(DirectRenderEntry::TimelineItem {
                    orig_idx: idx,
                    kind: DirectEntryKind::User,
                    ts_ms: item.timestamp_ms,
                });
            }
            TimelinePayload::AgentMessageDelta(delta) => {
                if delta.phase == Some(AgentMessagePhase::Commentary) {
                    continue;
                }
                if delta.phase == Some(AgentMessagePhase::FinalAnswer) {
                    if !pending_saw_final_answer {
                        pending_text.clear();
                        pending_saw_final_answer = true;
                    }
                    pending_text.push_str(&delta.text_delta);
                    pending_ts.get_or_insert(item.timestamp_ms);
                } else if !pending_saw_final_answer {
                    pending_text.push_str(&delta.text_delta);
                    pending_ts.get_or_insert(item.timestamp_ms);
                }
            }
            TimelinePayload::AgentMessage(msg) => {
                if msg.text.trim().is_empty() {
                    continue;
                }
                pending_text.clear();
                pending_ts = None;
                pending_saw_final_answer = false;
                entries.push(DirectRenderEntry::TimelineItem {
                    orig_idx: idx,
                    kind: DirectEntryKind::Bot,
                    ts_ms: item.timestamp_ms,
                });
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
                entries.push(DirectRenderEntry::TimelineItem {
                    orig_idx: idx,
                    kind: DirectEntryKind::System,
                    ts_ms: item.timestamp_ms,
                });
            }
            TimelinePayload::Error(_) => {
                flush_pending(
                    &mut entries,
                    &mut pending_text,
                    &mut pending_ts,
                    &mut pending_saw_final_answer,
                );
                entries.push(DirectRenderEntry::TimelineItem {
                    orig_idx: idx,
                    kind: DirectEntryKind::System,
                    ts_ms: item.timestamp_ms,
                });
            }
            _ => continue,
        }
    }

    flush_pending(
        &mut entries,
        &mut pending_text,
        &mut pending_ts,
        &mut pending_saw_final_answer,
    );

    let has_active_streaming =
        matches!(entries.last(), Some(DirectRenderEntry::StreamingBot { .. }));
    (entries, has_active_streaming)
}

/// Collects the latest emoji reaction attached to each user message item ID
/// from hidden `SystemNotice` timeline entries tagged with
/// [`VIBEX_USE_REACTION_CORRELATION_PREFIX`]. When the Bot updates its reaction
/// on the same message, the highest `sequence` wins.
fn collect_user_message_reactions(timeline: &[TimelineItem]) -> HashMap<String, String> {
    let mut by_target: HashMap<String, (i64, String)> = HashMap::new();
    for item in timeline {
        let TimelinePayload::SystemNotice(notice) = &item.payload else {
            continue;
        };
        let Some(target_id) = item
            .provider_correlation_id
            .as_deref()
            .and_then(|corr| corr.strip_prefix(VIBEX_USE_REACTION_CORRELATION_PREFIX))
        else {
            continue;
        };
        let emoji = notice.message.trim();
        if emoji.is_empty() {
            continue;
        }
        match by_target.get(target_id) {
            Some((prev_seq, _)) if *prev_seq > item.sequence => {}
            _ => {
                by_target.insert(target_id.to_string(), (item.sequence, emoji.to_string()));
            }
        }
    }
    by_target
        .into_iter()
        .map(|(target_id, (_, emoji))| (target_id, emoji))
        .collect()
}

/// Smooth ease-out top fade veil rendered with GPUI-native multi-stop linear
/// gradients (note: `mask_linear` is not drawn on GPUI). Two overlapping
/// vertical ramps approximate a cubic ease-out scrim so scrolled messages
/// dissolve seamlessly upward without any visible edge or banding, and fade
/// out smoothly when the right inspector opens and hides the top emblem.
fn render_top_fade_glass(theme: SpaceTheme, inspector_open: Signal<bool>) -> impl IntoElement {
    view()
        .absolute()
        .top(px(0.0))
        .left(px(0.0))
        .right(px(0.0))
        .h(px(128.0))
        .z_index(1)
        .pointer_events(PointerEvents::None)
        .opacity(move || {
            if inspector_open.get() {
                0.0_f32
            } else {
                1.0_f32
            }
        })
        .transition_all()
        .duration(180.0)
        .ease_out()
        // Long, gentle ease-out tail so the lower edge melts invisibly into the canvas.
        // Note: `nsh_core::geometry::percentage(v)` takes a 0.0..=1.0 fraction (0.5 == 50%).
        .child(
            view()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .right(px(0.0))
                .h(px(128.0))
                .bg_linear_to_b()
                .gradient_from(with_alpha(theme.canvas_bg, 0.88))
                .gradient_from_position(percentage(0.0))
                .gradient_via(with_alpha(theme.canvas_bg, 0.24))
                .gradient_via_position(percentage(0.50))
                .gradient_to(with_alpha(theme.canvas_bg, 0.0))
                .gradient_to_position(percentage(1.0))
                .pointer_events(PointerEvents::None),
        )
        // Upper densification band so messages fade all the way out at y = 0.
        .child(
            view()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .right(px(0.0))
                .h(px(84.0))
                .bg_linear_to_b()
                .gradient_from(with_alpha(theme.canvas_bg, 0.92))
                .gradient_from_position(percentage(0.0))
                .gradient_via(with_alpha(theme.canvas_bg, 0.26))
                .gradient_via_position(percentage(0.45))
                .gradient_to(with_alpha(theme.canvas_bg, 0.0))
                .gradient_to_position(percentage(1.0))
                .pointer_events(PointerEvents::None),
        )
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
    let has_soul_drift = snap
        .direct_memory
        .as_ref()
        .is_some_and(|m| m.soul_drift.is_some());
    let has_active_workers = !status.active_workers.is_empty();
    let is_working = matches!(status.expression, BotExpressionState::Working) || snap.is_sending;

    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();

    // 1. Floating standalone Bot avatar above a compact name capsule pill.
    //    Clicking opens the right-side inspector; while the inspector is open,
    //    this header smoothly fades out, and fades back in once closed.
    let floating_capsule = view()
        .absolute()
        .top(px(10.0))
        .left(px(0.0))
        .right(px(0.0))
        .z_index(2)
        .flex_row()
        .justify_center()
        .pointer_events(PointerEvents::None)
        .opacity(move || {
            if inspector_open.get() {
                0.0_f32
            } else {
                1.0_f32
            }
        })
        .scale(move || {
            if inspector_open.get() {
                0.88_f32
            } else {
                1.0_f32
            }
        })
        .translate_y(move || {
            if inspector_open.get() {
                px(-10.0)
            } else {
                px(0.0)
            }
        })
        .transition_all()
        .duration(180.0)
        .ease_out()
        .child(
            button()
                .on_press(move || {
                    if !inspector_open.get() {
                        avatar_clock.trigger_happy();
                        inspector_open.set(true);
                    }
                })
                .pointer_events(move || {
                    if inspector_open.get() {
                        PointerEvents::None
                    } else {
                        PointerEvents::Auto
                    }
                })
                .flex_col()
                .items_center()
                .cursor_pointer()
                .transition_all()
                .duration(150.0)
                .ease_out()
                .hover(|s| s.scale(1.035))
                .active(|s| s.scale(0.96))
                .child(bot_avatar_live_passive(
                    bot.id.as_str(),
                    &bot.avatar,
                    status.expression,
                    56.0,
                    theme.dark,
                    false,
                    avatar_clock,
                ))
                .child(
                    view()
                        .mt(px(-6.0))
                        .z_index(1)
                        .h(px(26.0))
                        .max_w(px(240.0))
                        .px(px(13.0))
                        .rounded_full()
                        .bg(with_alpha(theme.surface_elevated, 0.96))
                        .border_1()
                        .border_color(theme.border_subtle)
                        .shadow_md()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(6.0))
                        .child(
                            text(bot.name.clone())
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(when(
                            move || is_working || has_active_workers,
                            move || {
                                view()
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(pal.accent)
                                    .animate_pulse()
                            },
                        ))
                        .child(when(
                            move || !is_working && !has_active_workers && has_soul_drift,
                            move || view().size(px(5.5)).rounded_full().bg(theme.warning),
                        )),
                ),
        );

    // 2. Optional banners (Paused / SOUL drift / Active workers) rendered inside the
    //    scrollable stream below the floating capsule clearance.
    let mut banners = view().w_full().min_w(px(0.0)).gap(px(6.0));
    let mut has_banners = false;
    if bot.paused {
        has_banners = true;
        let b_resume = bridge.clone();
        let bid = bot.id.clone();
        banners = banners.child(
            view()
                .w_full()
                .min_w(px(0.0))
                .px(px(14.0))
                .py(px(8.0))
                .rounded(px(14.0))
                .bg(with_alpha(theme.warning, 0.07))
                .border_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(locale.tr(
                        "This Bot is paused and won't run routines or background tasks.",
                        "此 Bot 已暂停，不会运行例行任务或后台工作。",
                        "此 Bot 已暫停，不會執行例行任務或背景工作。",
                    ))
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(12.0))
                    .text_color(theme.warning),
                )
                .child(view().flex_shrink_0().child(pill_button(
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
                ))),
        );
    }

    if has_soul_drift {
        has_banners = true;
        let b_disk = bridge.clone();
        let b_db = bridge.clone();
        let bid1 = bot.id.clone();
        let bid2 = bot.id.clone();
        banners = banners.child(
            view()
                .w_full()
                .min_w(px(0.0))
                .px(px(14.0))
                .py(px(8.0))
                .rounded(px(14.0))
                .bg(theme.surface_subtle)
                .border_1()
                .border_color(theme.border_subtle)
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    text(locale.tr(
                        "SOUL.md was modified on disk.",
                        "磁盘上的 SOUL.md 已被外部修改。",
                        "磁碟上的 SOUL.md 已被外部修改。",
                    ))
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(12.0))
                    .text_color(theme.fg_secondary),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex_row()
                        .flex_wrap()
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
        has_banners = true;
        let mut strip = view()
            .w_full()
            .px(px(4.0))
            .py(px(2.0))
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

    // 3. Conversation timeline stream with consecutive grouping & live delta streaming
    let (visible_entries, has_active_streaming) =
        collect_direct_chat_entries(&snap.direct_timeline);
    let user_reactions = collect_user_message_reactions(&snap.direct_timeline);

    let mut stream = view()
        .w_full()
        .min_w(px(0.0))
        .max_w(px(760.0))
        .px(px(24.0))
        .pt(px(94.0))
        .pb(px(18.0));

    if has_banners {
        stream = stream.child(view().w_full().min_w(px(0.0)).pb(px(10.0)).child(banners));
    }

    let rendered_count = visible_entries.len();
    let mut last_ts: Option<i64> = None;

    for pos in 0..visible_entries.len() {
        let entry = &visible_entries[pos];
        let kind = entry.kind();
        let ts_ms = entry.ts_ms();

        let show_time = match last_ts {
            None => kind != DirectEntryKind::System,
            Some(prev) => ts_ms.saturating_sub(prev) > 15 * 60 * 1_000,
        };

        let same_as_prev = !show_time
            && pos > 0
            && visible_entries[pos - 1].kind() == kind
            && kind != DirectEntryKind::System;
        let next_has_time_break = pos + 1 < visible_entries.len()
            && visible_entries[pos + 1].ts_ms().saturating_sub(ts_ms) > 15 * 60 * 1_000;
        let same_as_next = !next_has_time_break
            && pos + 1 < visible_entries.len()
            && visible_entries[pos + 1].kind() == kind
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

        match entry {
            DirectRenderEntry::StreamingBot {
                text: live_text, ..
            } => {
                let md_view = text_view()
                    .markdown(Some(SharedString::from(live_text.clone())))
                    .options(MarkdownOptions::default())
                    .selectable(true)
                    .min_w(px(0.0))
                    .max_w(relative(1.0))
                    .text_size(px(13.5))
                    .text_color(theme.fg);

                let mut bubble = view()
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .max_w(px(620.0))
                    .overflow_hidden()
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

                stream = stream.child(
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .pt(top_gap)
                        .flex_row()
                        .items_end()
                        .gap(px(8.0))
                        .child(bubble),
                );
            }
            DirectRenderEntry::TimelineItem { orig_idx, .. } => {
                let item = &snap.direct_timeline[*orig_idx];
                match &item.payload {
                    TimelinePayload::UserMessage(msg) => {
                        let reaction = user_reactions.get(item.id.as_str()).cloned();
                        let mut bubble = view()
                            .min_w(px(0.0))
                            .max_w(relative(1.0))
                            .overflow_hidden()
                            .px(px(14.0))
                            .py(px(9.5))
                            .rounded(px(19.0))
                            .bg(theme.user_bubble_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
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
                                    .min_w(px(0.0))
                                    .max_w(relative(1.0))
                                    .text_size(px(13.5))
                                    .line_height(px(20.5))
                                    .text_color(theme.user_bubble_fg),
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
                                        .bg(theme.surface_subtle)
                                        .child(
                                            svg(icons::file_text())
                                                .size(px(11.0))
                                                .text_color(theme.fg_secondary),
                                        )
                                        .child(
                                            text(att.label.clone())
                                                .text_size(px(11.0))
                                                .text_color(theme.fg_secondary),
                                        ),
                                );
                            }
                            bubble = bubble.child(atts);
                        }

                        let mut bubble_wrap = view()
                            .relative()
                            .flex_shrink(1.0)
                            .min_w(px(0.0))
                            .max_w(px(530.0))
                            .child(bubble);

                        let has_reaction = reaction.is_some();
                        if let Some(emoji) = reaction {
                            bubble_wrap = bubble_wrap.child(
                                view()
                                    .absolute()
                                    .bottom(px(-10.0))
                                    .right(px(8.0))
                                    .h(px(22.0))
                                    .min_w(px(22.0))
                                    .px(px(6.0))
                                    .rounded_full()
                                    .bg(theme.surface_elevated)
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .shadow_2xs()
                                    .flex_row()
                                    .items_center()
                                    .justify_center()
                                    .child(text(emoji).text_size(px(12.5))),
                            );
                        }

                        let excerpt = make_quote_excerpt(&msg.text);
                        let you_label = locale.tr("You", "你", "你").to_string();
                        let mut row = view()
                            .w_full()
                            .min_w(px(0.0))
                            .pt(top_gap)
                            .pb(if has_reaction { px(12.0) } else { px(0.0) })
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(6.0));

                        if !excerpt.is_empty() {
                            row = row.child(
                                view()
                                    .flex_shrink_0()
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
                                        move || {
                                            reply_quote
                                                .set(Some((you_label.clone(), excerpt.clone())))
                                        },
                                    )),
                            );
                        }

                        stream = stream.child(row.child(bubble_wrap));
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
                            .min_w(px(0.0))
                            .max_w(relative(1.0))
                            .text_size(px(13.5))
                            .text_color(theme.fg);

                        let mut bubble = view()
                            .flex_shrink(1.0)
                            .min_w(px(0.0))
                            .max_w(px(620.0))
                            .overflow_hidden()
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

                        let actions = view()
                            .flex_shrink_0()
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
                                move || {
                                    reply_quote
                                        .set(Some((sender_name.clone(), quote_excerpt.clone())))
                                },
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
                                .min_w(px(0.0))
                                .pt(top_gap)
                                .flex_row()
                                .items_end()
                                .gap(px(8.0))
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
                                .min_w(px(0.0))
                                .pt(px(10.0))
                                .flex_row()
                                .justify_center()
                                .child(
                                    view()
                                        .flex_shrink(1.0)
                                        .min_w(px(0.0))
                                        .max_w(relative(1.0))
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .px(px(12.0))
                                        .py(px(6.0))
                                        .rounded(px(14.0))
                                        .bg(with_alpha(theme.danger, 0.10))
                                        .child(
                                            svg(icons::alert_triangle())
                                                .size(px(13.0))
                                                .flex_shrink_0()
                                                .text_color(theme.danger),
                                        )
                                        .child(
                                            text(err.message.clone())
                                                .flex_shrink(1.0)
                                                .min_w(px(0.0))
                                                .text_size(px(12.0))
                                                .text_color(theme.danger),
                                        ),
                                ),
                        );
                    }
                    _ => {}
                }
            }
        }
    }

    // Inline Needs-You cards
    for entry in status.needs_you.iter() {
        let item_id = entry.item_id.clone();
        let b_dismiss = bridge.clone();
        let bid = bot.id.clone();
        let mut card = view()
            .flex_shrink(1.0)
            .w_full()
            .min_w(px(0.0))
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
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        text(entry.title.clone())
                            .flex_1()
                            .min_w(px(0.0))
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
                .min_w(px(0.0))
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
                .min_w(px(0.0))
                .pt(px(12.0))
                .flex_row()
                .justify_start()
                .child(
                    view()
                        .flex_shrink(1.0)
                        .w_full()
                        .min_w(px(0.0))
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

    // Animated typing indicator (shown only while waiting for first streamed token)
    if is_working && !has_active_streaming {
        stream = stream.child(
            view()
                .w_full()
                .pt(px(10.0))
                .flex_row()
                .items_center()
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

    let placeholder = locale.tr_fmt(
        "Message {name}…",
        "给 {name} 发消息…",
        "傳訊息給 {name}…",
        &[("name", bot.name.clone())],
    );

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
                                            svg(icons::cpu()).size(px(14.0)).text_color(pal.accent),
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
            .flex_shrink(1.0)
            .min_w(px(0.0))
            .max_w(relative(1.0))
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
            .child(
                svg(icons::cpu())
                    .size(px(12.5))
                    .flex_shrink_0()
                    .text_color(if rt_open {
                        pal.accent
                    } else {
                        theme.fg_secondary
                    }),
            )
            .child(
                text(runtime_summary.compact_label.clone())
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if rt_open { pal.accent } else { theme.fg })
                    .truncate(),
            );

        if runtime_summary.has_selection {
            rt_btn = rt_btn.child(
                text(format!("· {}", runtime_summary.auth_source_label))
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted)
                    .truncate(),
            );
        }

        rt_btn = rt_btn.child(
            svg(icons::chevron_down())
                .size(px(11.5))
                .flex_shrink_0()
                .text_color(theme.fg_muted),
        );

        let mut rt_bar = view()
            .w_full()
            .min_w(px(0.0))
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
            .min_w(px(0.0))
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
        .relative()
        .overflow_hidden()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .bg(theme.canvas_bg)
        .child(
            scroll()
                .w_full()
                .min_w(px(0.0))
                .flex_1()
                .min_h(px(0.0))
                .child(view().w_full().min_w(px(0.0)).items_center().child(stream)),
        )
        .child(render_top_fade_glass(theme, inspector_open))
        .child(floating_capsule)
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
    _inspector_tab: Signal<usize>,
) -> impl IntoElement {
    let locale = snap.locale;
    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();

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

    let room_streaming: Vec<&crate::bridge::BotRoomStreamingReply> = snap
        .room_streaming_replies
        .iter()
        .filter(|r| r.room_id == room.id && !r.text.trim().is_empty())
        .collect();
    let any_active = working_count > 0 || !room_streaming.is_empty();

    // Floating standalone group avatar above a compact room-name capsule pill.
    // Smoothly fades out while the right inspector is open and fades back in
    // once the inspector closes.
    let floating_capsule = view()
        .absolute()
        .top(px(10.0))
        .left(px(0.0))
        .right(px(0.0))
        .z_index(2)
        .flex_row()
        .justify_center()
        .pointer_events(PointerEvents::None)
        .opacity(move || {
            if inspector_open.get() {
                0.0_f32
            } else {
                1.0_f32
            }
        })
        .scale(move || {
            if inspector_open.get() {
                0.88_f32
            } else {
                1.0_f32
            }
        })
        .translate_y(move || {
            if inspector_open.get() {
                px(-10.0)
            } else {
                px(0.0)
            }
        })
        .transition_all()
        .duration(180.0)
        .ease_out()
        .child(
            button()
                .on_press(move || {
                    if !inspector_open.get() {
                        inspector_open.set(true);
                    }
                })
                .pointer_events(move || {
                    if inspector_open.get() {
                        PointerEvents::None
                    } else {
                        PointerEvents::Auto
                    }
                })
                .flex_col()
                .items_center()
                .cursor_pointer()
                .transition_all()
                .duration(150.0)
                .ease_out()
                .hover(|s| s.scale(1.035))
                .active(|s| s.scale(0.96))
                .child(bot_group_avatar(
                    &header_members,
                    56.0,
                    theme.canvas_bg,
                    theme.dark,
                ))
                .child(
                    view()
                        .mt(px(-6.0))
                        .z_index(1)
                        .h(px(26.0))
                        .max_w(px(260.0))
                        .px(px(13.0))
                        .rounded_full()
                        .bg(with_alpha(theme.surface_elevated, 0.96))
                        .border_1()
                        .border_color(theme.border_subtle)
                        .shadow_md()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(6.0))
                        .child(
                            text(room.title.clone())
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(when(
                            move || any_active,
                            move || {
                                view()
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(theme.primary)
                                    .animate_pulse()
                            },
                        )),
                ),
        );

    // Room message stream with consecutive sender grouping
    let mut stream = view()
        .w_full()
        .min_w(px(0.0))
        .max_w(px(760.0))
        .px(px(24.0))
        .pt(px(94.0))
        .pb(px(18.0));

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

        stream = stream.child(view().w_full().min_w(px(0.0)).pt(top_gap).child(
            render_room_message_row(
                msg,
                same_as_prev,
                same_as_next,
                &status_by_id,
                locale,
                theme,
                bridge.clone(),
                composer_text,
                reply_quote,
            ),
        ));
    }

    // Live streaming Bot replies for this room
    for streaming in &room_streaming {
        let sender_status = status_by_id.get(&streaming.bot_id).copied();
        let accent = sender_status
            .map(|s| bot_palette(s.bot.avatar.tile_color, theme.dark).accent)
            .unwrap_or(theme.primary);
        let md_view = text_view()
            .markdown(Some(SharedString::from(streaming.text.clone())))
            .options(MarkdownOptions::default())
            .selectable(true)
            .min_w(px(0.0))
            .max_w(relative(1.0))
            .text_size(px(13.5))
            .text_color(theme.fg);
        let bubble = view()
            .min_w(px(0.0))
            .max_w(relative(1.0))
            .overflow_hidden()
            .px(px(15.0))
            .py(px(10.0))
            .rounded(px(19.0))
            .rounded_bl(px(5.0))
            .bg(theme.bot_bubble_bg)
            .child(md_view);
        let col = view()
            .flex_shrink(1.0)
            .min_w(px(0.0))
            .max_w(px(620.0))
            .gap(px(3.0))
            .child(
                view()
                    .pl(px(4.0))
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        text(streaming.sender_label.clone())
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(accent),
                    )
                    .child(
                        view()
                            .size(px(5.5))
                            .rounded_full()
                            .bg(accent)
                            .animate_pulse(),
                    ),
            )
            .child(bubble);
        stream = stream.child(
            view()
                .w_full()
                .min_w(px(0.0))
                .pt(px(13.0))
                .flex_row()
                .child(col),
        );
    }

    if snap.room_messages.is_empty() && room_streaming.is_empty() {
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
            .min_w(px(0.0))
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
        .relative()
        .overflow_hidden()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .bg(theme.canvas_bg)
        .child(
            scroll()
                .w_full()
                .min_w(px(0.0))
                .flex_1()
                .min_h(px(0.0))
                .child(view().w_full().min_w(px(0.0)).items_center().child(stream)),
        )
        .child(render_top_fade_glass(theme, inspector_open))
        .child(floating_capsule)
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
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .max_w(px(530.0))
                .overflow_hidden()
                .px(px(14.0))
                .py(px(9.5))
                .rounded(px(19.0))
                .bg(theme.user_bubble_bg)
                .border_1()
                .border_color(theme.border_subtle)
                .child(
                    text(msg.text.clone())
                        .min_w(px(0.0))
                        .max_w(relative(1.0))
                        .text_size(px(13.5))
                        .line_height(px(20.5))
                        .text_color(theme.user_bubble_fg),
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
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(6.0));
            if !excerpt.is_empty() {
                row = row.child(
                    view()
                        .flex_shrink_0()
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
        BotRoomSenderKind::System => view()
            .w_full()
            .min_w(px(0.0))
            .flex_row()
            .justify_center()
            .child(
                view()
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .max_w(relative(1.0))
                    .px(px(12.0))
                    .py(px(4.0))
                    .rounded(px(14.0))
                    .bg(theme.surface_subtle)
                    .child(
                        text(msg.text.clone())
                            .flex_shrink(1.0)
                            .min_w(px(0.0))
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

            let md_view = text_view()
                .markdown(Some(SharedString::from(msg.text.clone())))
                .options(MarkdownOptions::default())
                .selectable(true)
                .min_w(px(0.0))
                .max_w(relative(1.0))
                .text_size(px(13.5))
                .text_color(theme.fg);

            let mut bubble = view()
                .min_w(px(0.0))
                .max_w(relative(1.0))
                .overflow_hidden()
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

            let mut col = view()
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .max_w(px(620.0))
                .gap(px(3.0));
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
                .flex_shrink_0()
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
                .min_w(px(0.0))
                .flex_row()
                .items_end()
                .gap(px(8.0))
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
            locale.tr_fmt(
                "Created bot {name}",
                "已创建 Bot · {name}",
                "已建立 Bot · {name}",
                &[("name", bot_name.to_string())],
            ),
            false,
        ),
        BotTimelineEventKind::MessagedBot => (
            icons::message_circle(),
            locale.tr_fmt(
                "Messaged {name}",
                "已向 {name} 发送消息",
                "已向 {name} 傳送訊息",
                &[("name", bot_name.to_string())],
            ),
            false,
        ),
        BotTimelineEventKind::MessageFromBot => (
            icons::message_circle(),
            locale.tr_fmt(
                "Message from {name}",
                "收到来自 {name} 的消息",
                "收到來自 {name} 的訊息",
                &[("name", bot_name.to_string())],
            ),
            false,
        ),
        BotTimelineEventKind::CreatedRoutine => {
            let title = event.title.as_deref().unwrap_or("Routine");
            (
                icons::clock(),
                locale.tr_fmt(
                    "Created routine · {title}",
                    "已创建例行任务 · {title}",
                    "已建立例行任務 · {title}",
                    &[("title", title.to_string())],
                ),
                true,
            )
        }
        BotTimelineEventKind::RunningRoutine => {
            let title = event.title.as_deref().unwrap_or("Routine");
            (
                icons::clock(),
                locale.tr_fmt(
                    "Running routine · {title}",
                    "正在执行例行任务 · {title}",
                    "正在執行例行任務 · {title}",
                    &[("title", title.to_string())],
                ),
                true,
            )
        }
        BotTimelineEventKind::UpdatedAvatar => (
            icons::sparkles(),
            locale.tr_fmt(
                "Updated {name}'s avatar",
                "已更新 {name} 的形象",
                "已更新 {name} 的形象",
                &[("name", bot_name.to_string())],
            ),
            true,
        ),
    };

    let target_bot_id = event.bot_id.clone();
    let b_click = bridge.clone();

    view()
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .justify_center()
        .child(
            button()
                .on_press(move || {
                    if is_routine {
                        inspector_open.set(true);
                        inspector_tab.set(0);
                    } else if let Some(bid) = &target_bot_id {
                        b_click.send(BotSpaceCommand::SelectBot(bid.clone()));
                    }
                })
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .max_w(relative(1.0))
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
                    view().flex_shrink_0().child(bot_avatar_circle(
                        &st.bot.avatar,
                        st.expression,
                        18.0,
                        theme.dark,
                        false,
                    ))
                } else {
                    view()
                        .flex_shrink_0()
                        .child(svg(icon_src).size(px(13.0)).text_color(theme.primary))
                })
                .child(
                    text(label)
                        .flex_shrink(1.0)
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                )
                .child(
                    svg(icons::chevron_right())
                        .size(px(12.0))
                        .flex_shrink_0()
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
        locale.tr_fmt(
            "Updated {name}'s avatar",
            "已更新 {name} 的形象",
            "已更新 {name} 的形象",
            &[("name", bot_name.to_string())],
        )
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
        .min_w(px(0.0))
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
                .flex_shrink(1.0)
                .min_w(px(0.0))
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
                .child(view().flex_shrink_0().child(bot_avatar_live_passive(
                    &live_key,
                    &avatar,
                    BotExpressionState::Idle,
                    56.0,
                    theme.dark,
                    false,
                    avatar_clock,
                )))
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
    use vibex_core::{
        AgentMessageDeltaPayload, AgentMessagePayload, AgentMessagePhase, TimelineItem,
        TimelineItemId, TimelineItemKind, TimelinePayload, TimelinePayloadDepth,
        TimelineRedactionState, TimelineSource, UserMessagePayload, VibexSessionId,
    };

    use super::{
        DirectEntryKind, DirectRenderEntry, collect_direct_chat_entries, compose_with_quote,
        make_quote_excerpt,
    };

    fn make_item(seq: i64, ts_ms: i64, payload: TimelinePayload) -> TimelineItem {
        let kind = match &payload {
            TimelinePayload::UserMessage(_) => TimelineItemKind::UserMessage,
            TimelinePayload::AgentMessageDelta(_) => TimelineItemKind::AgentMessageDelta,
            TimelinePayload::AgentMessage(_) => TimelineItemKind::AgentMessage,
            _ => TimelineItemKind::SystemNotice,
        };
        TimelineItem {
            id: TimelineItemId::new(),
            session_id: VibexSessionId::new(),
            sequence: seq,
            timestamp_ms: ts_ms,
            source: TimelineSource::Agent,
            kind,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: TimelinePayloadDepth::Summary,
            payload,
        }
    }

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

    #[test]
    fn direct_chat_coalesces_streaming_deltas_and_replaces_when_final_arrives() {
        let streaming_timeline = vec![
            make_item(
                1,
                1_000,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "hi".into(),
                    ..Default::default()
                }),
            ),
            make_item(
                2,
                1_100,
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "thinking...".into(),
                    chunk_index: 0,
                    phase: Some(AgentMessagePhase::Commentary),
                }),
            ),
            make_item(
                3,
                1_200,
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "Hello".into(),
                    chunk_index: 1,
                    phase: Some(AgentMessagePhase::FinalAnswer),
                }),
            ),
            make_item(
                4,
                1_250,
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: " world!".into(),
                    chunk_index: 2,
                    phase: Some(AgentMessagePhase::FinalAnswer),
                }),
            ),
        ];

        let (entries, active) = collect_direct_chat_entries(&streaming_timeline);
        assert!(active);
        assert_eq!(entries.len(), 2);
        assert_eq!(
            entries[0],
            DirectRenderEntry::TimelineItem {
                orig_idx: 0,
                kind: DirectEntryKind::User,
                ts_ms: 1_000,
            }
        );
        assert_eq!(
            entries[1],
            DirectRenderEntry::StreamingBot {
                text: "Hello world!".into(),
                ts_ms: 1_200,
            }
        );

        let mut finalized = streaming_timeline;
        finalized.push(make_item(
            5,
            1_300,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "Hello world!".into(),
                is_final: true,
            }),
        ));

        let (entries_after, active_after) = collect_direct_chat_entries(&finalized);
        assert!(!active_after);
        assert_eq!(entries_after.len(), 2);
        assert_eq!(
            entries_after[1],
            DirectRenderEntry::TimelineItem {
                orig_idx: 4,
                kind: DirectEntryKind::Bot,
                ts_ms: 1_300,
            }
        );
    }

    #[test]
    fn direct_chat_bubbles_shrink_and_wrap_within_narrow_viewport() {
        use std::cell::RefCell;
        use std::collections::HashMap;
        use std::sync::Arc;

        use nsh_core::{
            AttributedText, Core, MountItem, NodeId, Points, Size, TextEngine, TextLayout,
            element::{IntoElement, Root, component},
            geometry::Bounds,
            prelude::*,
        };
        use vibex_core::{
            AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy,
            BotExpressionState, BotId, BotLookAroundConfig, BotMemoryConfig, BotRecord,
            BotReplyStyle, BotStatusSnapshot, SessionToolSettings, WorkspaceId,
        };

        use crate::{
            avatar::use_avatar_clock,
            bridge::{BotSpaceBridge, BotSpaceSnapshot},
            runtime_picker::BotRuntimePickerSignals,
            theme::SpaceTheme,
        };

        #[derive(Default)]
        struct FixedWidthTextEngine;

        impl TextEngine for FixedWidthTextEngine {
            type Prepared = usize;

            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }

            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => {
                        let lines = (natural_w / max).ceil().max(1.0);
                        Size {
                            width: Points(max),
                            height: Points(lines * 20.0),
                        }
                    }
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(20.0),
                    },
                }
            }

            fn layout(&self, _prepared: &usize, _size: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        thread_local! {
            static FIXTURE: RefCell<Option<(BotSpaceSnapshot, BotStatusSnapshot)>> =
                const { RefCell::new(None) };
        }

        #[component]
        fn TestDirectChatRoot() -> impl IntoElement {
            let (snap, status) = FIXTURE.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .cloned()
                    .expect("test fixture initialized")
            });
            let theme = SpaceTheme::from_snapshot(&snap);
            let (bridge, _rx) = BotSpaceBridge::new(snap.clone());
            let composer_text = signal(String::new());
            let reply_quote = signal(None);
            let quick_menu_open = signal(false);
            let runtime_menu_open = signal(false);
            let runtime_picker = BotRuntimePickerSignals::new();
            let inspector_open = signal(false);
            let inspector_tab = signal(0usize);
            let avatar_clock = use_avatar_clock();

            view().size_full().child(dynamic(move || {
                view()
                    .size_full()
                    .flex_row()
                    .overflow_hidden()
                    .child(super::render_direct_chat(
                        &snap,
                        &status,
                        theme,
                        bridge.clone(),
                        composer_text,
                        reply_quote,
                        quick_menu_open,
                        runtime_menu_open,
                        runtime_picker,
                        inspector_open,
                        inspector_tab,
                        avatar_clock,
                    ))
            }))
        }

        let bot = BotRecord {
            id: BotId::new(),
            slug: "bot-12321".into(),
            name: "12321".into(),
            description: "Persistent engineering Bot".into(),
            template_id: None,
            avatar: BotAvatar::default(),
            reply_style: BotReplyStyle::default(),
            soul: String::new(),
            soul_sha256: String::new(),
            paused: false,
            first_look_completed: true,
            default_runtime: None,
            autonomy_preset: BotAutonomyPreset::default(),
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: SessionToolSettings::default(),
            execution_policy: BotExecutionPolicy::default(),
            allowed_project_ids: Vec::new(),
            skill_project_ids: Vec::new(),
            home_workspace_id: WorkspaceId::new(),
            home_session_id: None,
            accepted_offers: Vec::new(),
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            archived_at_ms: None,
        };
        let status = BotStatusSnapshot {
            bot,
            expression: BotExpressionState::Idle,
            active_workers: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "local".into(),
            is_headless_server: false,
            quota_resume_at_ms: None,
        };

        let long_user_msg = "What can you do? Please list every single capability in detail so I can try one right now.";
        let long_bot_msg = "Hello! I am 12321, a persistent engineering Bot. I can plan tasks, delegate code changes, inspect git diffs, and run background routines for your workspace.";
        let short_user_msg = "hi";

        let long_user_item = make_item(
            3,
            1_200,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: long_user_msg.into(),
                ..Default::default()
            }),
        );
        let mut reaction_item = make_item(
            4,
            1_250,
            TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                level: vibex_core::SystemNoticeLevel::Info,
                message: "🔥".into(),
            }),
        );
        reaction_item.provider_correlation_id = Some(format!(
            "{}{}",
            vibex_core::VIBEX_USE_REACTION_CORRELATION_PREFIX,
            long_user_item.id
        ));

        let mut snap = BotSpaceSnapshot::default();
        snap.statuses.push(status.clone());
        snap.direct_timeline = vec![
            make_item(
                1,
                1_000,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: short_user_msg.into(),
                    ..Default::default()
                }),
            ),
            make_item(
                2,
                1_100,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: long_bot_msg.into(),
                    is_final: true,
                }),
            ),
            long_user_item,
            reaction_item,
        ];

        FIXTURE.with(|cell| {
            *cell.borrow_mut() = Some((snap.clone(), status.clone()));
        });

        let measure_at = |viewport_w: f32| -> HashMap<String, Bounds<Points>> {
            let mut core = Core::new(
                FixedWidthTextEngine,
                Size {
                    width: Points(viewport_w),
                    height: Points(800.0),
                },
            );
            core.mount_root(&Root::new::<TestDirectChatRoot>(|| ()));
            let batch = core.commit().expect("initial layout commit");

            let mut parents: HashMap<NodeId, NodeId> = HashMap::new();
            let mut frames: HashMap<NodeId, Bounds<Points>> = HashMap::new();
            let mut texts: Vec<(NodeId, String)> = Vec::new();
            for item in batch.items {
                match item {
                    MountItem::Insert { parent, child, .. } => {
                        parents.insert(child, parent);
                    }
                    MountItem::Frame { id, frame } => {
                        frames.insert(id, frame);
                    }
                    MountItem::Text { id, text, .. } => {
                        texts.push((id, text.text.to_string()));
                    }
                    _ => {}
                }
            }

            let abs_bounds = |id: NodeId| -> Bounds<Points> {
                let mut cur = id;
                let mut x = 0.0_f32;
                let mut y = 0.0_f32;
                let size = frames.get(&id).map(|b| b.size).unwrap_or_default();
                while let Some(b) = frames.get(&cur) {
                    x += b.origin.x.0;
                    y += b.origin.y.0;
                    match parents.get(&cur).copied() {
                        Some(p) if p != cur => cur = p,
                        _ => break,
                    }
                }
                Bounds {
                    origin: nsh_core::geometry::Point {
                        x: Points(x),
                        y: Points(y),
                    },
                    size,
                }
            };

            let mut found = HashMap::new();
            for (id, txt) in texts {
                if txt == short_user_msg
                    || txt == long_user_msg
                    || txt == "🔥"
                    || txt.contains("persistent engineering Bot")
                {
                    let key = if txt == short_user_msg {
                        "short_user"
                    } else if txt == long_user_msg {
                        "long_user"
                    } else if txt == "🔥" {
                        "reaction_pill"
                    } else {
                        "long_bot"
                    };
                    let bubble_id = parents.get(&id).copied().unwrap_or(id);
                    found.insert(key.to_string(), abs_bounds(bubble_id));
                }
            }
            found
        };

        // 1. Narrow viewport (240px): every bubble and edge reaction pill must stay
        //    completely inside [0, 240] and wrap vertically rather than overflowing.
        let narrow = measure_at(240.0);
        let narrow_user = narrow.get("long_user").expect("long user bubble");
        let narrow_bot = narrow.get("long_bot").expect("long bot bubble");
        let narrow_reaction = narrow
            .get("reaction_pill")
            .expect("bot reaction pill on user message");
        assert!(
            narrow_user.origin.x.0 >= 0.0
                && narrow_user.origin.x.0 + narrow_user.size.width.0 <= 240.5,
            "narrow long user bubble overflowed viewport: {narrow_user:?}"
        );
        assert!(
            narrow_user.size.height.0 > 40.0,
            "narrow long user bubble should wrap onto multiple lines: {narrow_user:?}"
        );
        assert!(
            narrow_reaction.origin.x.0 >= narrow_user.origin.x.0
                && narrow_reaction.origin.x.0 + narrow_reaction.size.width.0 <= 240.5,
            "narrow reaction pill should stay inside viewport and anchor to user bubble: {narrow_reaction:?} vs {narrow_user:?}"
        );
        assert!(
            narrow_bot.origin.x.0 >= 0.0
                && narrow_bot.origin.x.0 + narrow_bot.size.width.0 <= 240.5,
            "narrow long bot bubble overflowed viewport: {narrow_bot:?}"
        );
        assert!(
            narrow_bot.size.height.0 > 60.0,
            "narrow long bot bubble should wrap onto multiple lines: {narrow_bot:?}"
        );

        // 2. Wide viewport (900px): short bubbles still hug content, long bubbles cap at max_w.
        let wide = measure_at(900.0);
        let wide_short = wide.get("short_user").expect("short user bubble");
        let wide_user = wide.get("long_user").expect("long user bubble");
        let wide_bot = wide.get("long_bot").expect("long bot bubble");
        let wide_reaction = wide
            .get("reaction_pill")
            .expect("bot reaction pill on wide viewport");
        assert!(
            wide_short.size.width.0 < 120.0,
            "short user bubble should hug content on wide viewport: {wide_short:?}"
        );
        assert!(
            wide_user.size.width.0 <= 530.5,
            "long user bubble should respect max_w(530): {wide_user:?}"
        );
        assert!(
            wide_bot.size.width.0 <= 620.5,
            "long bot bubble should respect max_w(620): {wide_bot:?}"
        );
        assert!(
            wide_reaction.origin.y.0 >= wide_user.origin.y.0 + wide_user.size.height.0 - 20.0,
            "reaction pill should anchor near lower edge of user bubble: {wide_reaction:?} vs {wide_user:?}"
        );
    }

    #[test]
    fn collect_user_message_reactions_picks_latest_sequence_and_ignores_unrelated_notices() {
        let user = make_item(
            1,
            1_000,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "hello".into(),
                ..Default::default()
            }),
        );
        let mut first_react = make_item(
            2,
            1_100,
            TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                level: vibex_core::SystemNoticeLevel::Info,
                message: "👀".into(),
            }),
        );
        first_react.provider_correlation_id = Some(format!(
            "{}{}",
            vibex_core::VIBEX_USE_REACTION_CORRELATION_PREFIX,
            user.id
        ));

        let mut updated_react = make_item(
            5,
            1_200,
            TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                level: vibex_core::SystemNoticeLevel::Info,
                message: " ✅ ".into(),
            }),
        );
        updated_react.provider_correlation_id = first_react.provider_correlation_id.clone();

        let unrelated = make_item(
            6,
            1_300,
            TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                level: vibex_core::SystemNoticeLevel::Info,
                message: "plain notice".into(),
            }),
        );

        let reactions = super::collect_user_message_reactions(&[
            user.clone(),
            updated_react,
            first_react,
            unrelated,
        ]);
        assert_eq!(reactions.len(), 1);
        assert_eq!(
            reactions.get(user.id.as_str()).map(String::as_str),
            Some("✅")
        );
    }

    #[test]
    fn top_fade_glass_gradients_resolve_smoothly_within_unit_range() {
        use std::sync::Arc;

        use nsh_core::{
            AttributedText, Core, MountItem, Points, Size, TextEngine, TextLayout,
            element::{IntoElement, Root, component},
            prelude::*,
        };

        use crate::{bridge::BotSpaceSnapshot, theme::SpaceTheme};

        #[derive(Default)]
        struct NoopTextEngine;

        impl TextEngine for NoopTextEngine {
            type Prepared = ();
            fn prepare(&self, _: &AttributedText) {}
            fn measure(&self, _: &(), _: Option<Points>) -> Size<Points> {
                Size::default()
            }
            fn layout(&self, _: &(), _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        #[component]
        fn TopFadeRoot() -> impl IntoElement {
            let theme = SpaceTheme::from_snapshot(&BotSpaceSnapshot::default());
            let inspector_open = signal(false);
            view()
                .relative()
                .size_full()
                .child(super::render_top_fade_glass(theme, inspector_open))
        }

        let mut core = Core::new(
            NoopTextEngine,
            Size {
                width: Points(400.0),
                height: Points(400.0),
            },
        );
        core.mount_root(&Root::new::<TopFadeRoot>(|| ()));
        let batch = core.commit().expect("top fade commit");

        let mut gradient_stops = Vec::new();
        for item in batch.items {
            if let MountItem::ViewStyle { style, .. } = item
                && let Some(effects) = style.effects.as_ref()
            {
                for grad in effects.background_images.iter() {
                    let resolved = grad.resolved_stops(Size {
                        width: Points(400.0),
                        height: Points(128.0),
                    });
                    gradient_stops.push(resolved);
                }
            }
        }

        assert_eq!(
            gradient_stops.len(),
            2,
            "expected two overlapping ease-out fade layers"
        );
        for stops in gradient_stops {
            assert!(
                stops.len() >= 3,
                "each fade layer should have at least 3 stops: {stops:?}"
            );
            let first = stops.first().unwrap();
            let last = stops.last().unwrap();
            assert!((first.1.0 - 0.0).abs() < 1e-4, "first stop must be at 0.0");
            assert!(
                (last.1.0 - 1.0).abs() < 1e-4,
                "last stop must be at 1.0 (not 100.0), got {}",
                last.1.0
            );
            assert_eq!(
                last.0.0 & 0xFF,
                0,
                "bottom edge stop must fade completely to alpha 0"
            );
            for pair in stops.windows(2) {
                assert!(
                    pair[0].1.0 >= 0.0 && pair[1].1.0 <= 1.0 && pair[0].1.0 <= pair[1].1.0,
                    "stops must be monotonic within [0.0, 1.0]: {stops:?}"
                );
                let a0 = pair[0].0.0 & 0xFF;
                let a1 = pair[1].0.0 & 0xFF;
                assert!(
                    a0 >= a1,
                    "alpha must monotonically decrease downward: {stops:?}"
                );
            }
        }
    }
}
