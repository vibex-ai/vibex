//! Collapsible 24-hour `Today` digest card, smart local-timezone `Snooze`
//! preset bar, and quota-resume caption formatter (`P2-T02`, `P2-T06`).

use std::rc::Rc;

use chrono::{DateTime, Local, TimeZone as _};
use gpui::{
    AnyElement, App, IntoElement, ParentElement as _, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use vibex_core::{BotId, BotItemId, BotSnoozePreset, BotTodayDigest, VibexSessionId};

/// Formats a UTC millisecond timestamp into a calm local-time `Resumes at HH:MM`
/// caption for quota-paused Bots (`P2-T06`).
pub fn format_quota_resume_caption(resume_at_ms: i64) -> String {
    if let Some(utc) = DateTime::from_timestamp_millis(resume_at_ms) {
        let local = utc.with_timezone(&Local);
        return format!("Quota paused · Resumes at {}", local.format("%H:%M"));
    }
    "Quota paused · Auto-resume scheduled".to_string()
}

/// Computes the 3 smart local-timezone Snooze presets for the current local
/// clock (`Today 18:00` or `In 3 hours`, `Tomorrow 09:00`, `Next Monday 09:00`).
pub fn current_local_snooze_presets(now_ms: i64) -> Vec<BotSnoozePreset> {
    let offset_secs = Local::now().offset().local_minus_utc();
    vibex_bot::build_smart_snooze_presets(now_ms, offset_secs)
}

/// Renders the compact smart local-timezone `Snooze` preset strip for an item.
pub fn render_smart_snooze_bar(
    bot_id: BotId,
    item_id: BotItemId,
    presets: &[BotSnoozePreset],
    on_snooze_until: Rc<dyn Fn(BotId, BotItemId, i64, &mut Window, &mut App)>,
    cx: &App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let mut row = h_flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .child(div().text_xs().text_color(muted).child("Snooze:"));

    for preset in presets {
        let bid = bot_id.clone();
        let iid = item_id.clone();
        let until_ms = preset.until_ms;
        let on_snooze = on_snooze_until.clone();
        let btn_id = SharedString::from(format!("bot-snooze-{}-{}", item_id.as_str(), preset.key));
        row = row.child(
            Button::new(btn_id)
                .xsmall()
                .outline()
                .label(preset.label.clone())
                .on_click(move |_, window, cx| {
                    (on_snooze)(bid.clone(), iid.clone(), until_ms, window, cx);
                }),
        );
    }

    row.into_any_element()
}

/// Renders the collapsible dual-section `Today` 24-hour digest (`Delivered` vs
/// `Needs you / Blockers`) inside the Bot Inspector or home overview.
pub fn render_bot_today_card(
    digest: &BotTodayDigest,
    collapsed: bool,
    on_toggle: Rc<dyn Fn(&mut Window, &mut App)>,
    on_open_session: Rc<dyn Fn(VibexSessionId, &mut Window, &mut App)>,
    cx: &App,
) -> AnyElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let secondary = cx.theme().secondary;
    let success = cx.theme().success;
    let warning = cx.theme().warning;

    let delivered_count = digest.delivered.len();
    let blocker_count = digest.blockers.len();

    let header = h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            h_flex()
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(fg)
                        .child("Today (24h)"),
                )
                .child(
                    div()
                        .px_1p5()
                        .py(px(1.0))
                        .rounded_full()
                        .bg(success.opacity(0.14))
                        .text_color(success)
                        .text_xs()
                        .child(format!("{delivered_count} delivered")),
                )
                .when(blocker_count > 0, |row| {
                    row.child(
                        div()
                            .px_1p5()
                            .py(px(1.0))
                            .rounded_full()
                            .bg(warning.opacity(0.16))
                            .text_color(warning)
                            .text_xs()
                            .child(format!("{blocker_count} needs you")),
                    )
                }),
        )
        .child(
            Button::new("bot-today-toggle")
                .xsmall()
                .ghost()
                .label(if collapsed { "Show" } else { "Hide" })
                .on_click(move |_, window, cx| (on_toggle)(window, cx)),
        );

    let mut card = v_flex()
        .w_full()
        .p_2p5()
        .rounded(px(7.0))
        .bg(secondary.opacity(0.42))
        .border_1()
        .border_color(border)
        .gap_2()
        .child(header);

    if !collapsed {
        // Section A: Needs you / Blockers
        if !digest.blockers.is_empty() {
            let mut blockers_col = v_flex().gap_1().child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(warning)
                    .child("Blockers"),
            );
            for entry in digest.blockers.iter().take(5) {
                let on_open = on_open_session.clone();
                let sid = entry.session_id.clone();
                blockers_col = blockers_col.child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_1p5()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .truncate()
                                .text_color(fg)
                                .child(entry.title.clone()),
                        )
                        .when_some(sid, |row, session_id| {
                            row.child(
                                Button::new(SharedString::from(format!(
                                    "bot-today-blk-{}",
                                    entry.id
                                )))
                                .xsmall()
                                .outline()
                                .label("Open")
                                .on_click(
                                    move |_, window, cx| {
                                        (on_open)(session_id.clone(), window, cx);
                                    },
                                ),
                            )
                        }),
                );
            }
            card = card.child(blockers_col);
        }

        // Section B: Delivered
        let mut delivered_col = v_flex().gap_1().child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(success)
                .child("Delivered"),
        );
        if digest.delivered.is_empty() {
            delivered_col = delivered_col.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("No completed deliveries in the past 24 hours."),
            );
        } else {
            for entry in digest.delivered.iter().take(6) {
                let ts_label = Local
                    .timestamp_millis_opt(entry.timestamp_ms)
                    .single()
                    .map(|dt| dt.format("%H:%M").to_string())
                    .unwrap_or_default();
                delivered_col = delivered_col.child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .truncate()
                                .text_color(fg)
                                .child(entry.title.clone()),
                        )
                        .child(div().text_xs().text_color(muted).child(ts_label)),
                );
            }
        }
        card = card.child(delivered_col);
    }

    card.into_any_element()
}
