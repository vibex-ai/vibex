//! Bot chat header, tool-verified `First Look` checklist, inline Worker
//! progress strip, and `Needs you` action cards rendered above the active
//! timeline when a Bot session is open.

use std::rc::Rc;

use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use vibex_core::{
    BotId, BotItemId, BotStatusSnapshot, FirstLookStepStatus, VibexSessionId, WorkspaceId,
};
use vibex_ui::{
    BOT_CARD_ACCENT_STRIPE_PX, BotExpressionTone, bot_expression_label, bot_expression_tone,
};

use crate::bot_avatar::{bot_accent_color, render_bot_avatar};

/// Callbacks supplied by the desktop shell for Bot chat header and cards.
#[derive(Clone)]
pub struct BotChatActions {
    pub on_start_fresh: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_toggle_pause: Rc<dyn Fn(BotId, bool, &mut Window, &mut App)>,
    pub on_toggle_inspector: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_open_worker_session:
        Rc<dyn Fn(VibexSessionId, Option<WorkspaceId>, &mut Window, &mut App)>,
    pub on_dismiss_item: Rc<dyn Fn(BotId, BotItemId, &mut Window, &mut App)>,
    pub on_snooze_item: Rc<dyn Fn(BotId, BotItemId, &mut Window, &mut App)>,
}

pub fn render_bot_chat_chrome(
    status: &BotStatusSnapshot,
    inspector_open: bool,
    actions: BotChatActions,
    cx: &App,
) -> AnyElement {
    let bg = cx.theme().background;
    let secondary = cx.theme().secondary;
    let border = cx.theme().border;
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let warning = cx.theme().warning;
    let success = cx.theme().success;
    let accent = cx.theme().accent;

    let bot = &status.bot;
    let bot_id = bot.id.clone();
    let bot_accent = bot_accent_color(bot.avatar.tile_color);
    let expr_tone = bot_expression_tone(status.expression);
    let expr_color = match expr_tone {
        BotExpressionTone::Accent => bot_accent,
        BotExpressionTone::Warning => warning,
        BotExpressionTone::Success => success,
        BotExpressionTone::Muted | BotExpressionTone::Neutral => muted,
    };

    let is_paused = bot.paused;
    let bot_id_fresh = bot_id.clone();
    let bot_id_pause = bot_id.clone();
    let on_fresh = actions.on_start_fresh.clone();
    let on_pause = actions.on_toggle_pause.clone();
    let on_inspector = actions.on_toggle_inspector.clone();

    let host_chip = if status.is_headless_server {
        format!("Always-on Home · {}", status.authority_host_label)
    } else {
        format!("Local Home · {}", status.authority_host_label)
    };

    // 1. Calm Bot Header bar
    let header = h_flex()
        .id("bot-chat-header")
        .w_full()
        .px_4()
        .py_2p5()
        .bg(bg)
        .border_b_1()
        .border_color(border)
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_2p5()
                .child(render_bot_avatar(&bot.avatar, status.expression, 32.0, cx))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_semibold()
                                        .truncate()
                                        .text_color(fg)
                                        .child(bot.name.clone()),
                                )
                                .child(
                                    div()
                                        .px_1p5()
                                        .py(px(1.0))
                                        .rounded_full()
                                        .bg(expr_color.opacity(0.16))
                                        .text_color(expr_color)
                                        .text_xs()
                                        .font_medium()
                                        .child(bot_expression_label(status.expression)),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .truncate()
                                .text_color(muted)
                                .child(host_chip),
                        ),
                ),
        )
        .child(
            h_flex()
                .flex_none()
                .items_center()
                .gap_1p5()
                .child(
                    Button::new("bot-chat-start-fresh")
                        .xsmall()
                        .outline()
                        .label("Start fresh")
                        .on_click(move |_, window, cx| {
                            (on_fresh)(bot_id_fresh.clone(), window, cx);
                        }),
                )
                .child(
                    Button::new("bot-chat-pause-toggle")
                        .xsmall()
                        .when(is_paused, |b| b.primary())
                        .when(!is_paused, |b| b.outline())
                        .label(if is_paused { "Resume" } else { "Pause" })
                        .on_click(move |_, window, cx| {
                            (on_pause)(bot_id_pause.clone(), !is_paused, window, cx);
                        }),
                )
                .child(
                    Button::new("bot-chat-inspector-toggle")
                        .xsmall()
                        .when(inspector_open, |b| b.primary())
                        .when(!inspector_open, |b| b.ghost())
                        .label("Inspector")
                        .on_click(move |_, window, cx| {
                            (on_inspector)(window, cx);
                        }),
                ),
        );

    let mut wrapper = v_flex().w_full().flex_none().child(header);

    // 2. Tool-verified First Look checklist card (while not completed)
    if let Some(first_look) = status.first_look.as_ref().filter(|fl| !fl.completed) {
        let mut steps_col = v_flex().gap_1();
        for step in &first_look.steps {
            let (icon_name, tone) = match step.status {
                FirstLookStepStatus::Done => (IconName::Check, success),
                FirstLookStepStatus::Running => (IconName::Loader, accent),
                FirstLookStepStatus::Stopped => (IconName::CircleX, warning),
                FirstLookStepStatus::Pending => (IconName::Dash, muted),
            };
            steps_col = steps_col.child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(Icon::new(icon_name).xsmall().text_color(tone))
                    .child(div().text_xs().text_color(fg).child(step.label.clone()))
                    .when_some(step.detail.clone(), |row, detail| {
                        row.child(div().text_xs().text_color(muted).child(detail))
                    }),
            );
        }

        wrapper = wrapper.child(
            div().px_4().pt_2().child(
                h_flex()
                    .w_full()
                    .rounded(px(8.0))
                    .bg(secondary.opacity(0.6))
                    .border_1()
                    .border_color(border)
                    .overflow_hidden()
                    .child(
                        div()
                            .w(px(BOT_CARD_ACCENT_STRIPE_PX))
                            .flex_none()
                            .bg(bot_accent),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .p_2p5()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(fg)
                                    .child("First Look checklist"),
                            )
                            .child(steps_col),
                    ),
            ),
        );
    }

    // 3. Inline Active Worker progress strip
    if !status.active_workers.is_empty() {
        let mut strip = v_flex().gap_1p5();
        for worker in status.active_workers.iter().take(4) {
            let open_worker = actions.on_open_worker_session.clone();
            let child_session_id = worker.child_session_id.clone();
            let workspace_id = worker.workspace_id.clone();
            let worker_id =
                SharedString::from(format!("bot-worker-open-{}", worker.delegation_id.as_str()));
            let badge_label = if worker.human_controlled {
                "Human controlled".to_string()
            } else {
                worker.status.clone()
            };

            strip = strip.child(
                h_flex()
                    .w_full()
                    .rounded(px(7.0))
                    .bg(secondary.opacity(0.5))
                    .border_1()
                    .border_color(border)
                    .overflow_hidden()
                    .child(
                        div()
                            .w(px(BOT_CARD_ACCENT_STRIPE_PX))
                            .flex_none()
                            .bg(bot_accent),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .px_2p5()
                            .py_1p5()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_medium()
                                            .truncate()
                                            .text_color(fg)
                                            .child(worker.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(format!("Worktree worker · {badge_label}")),
                                    ),
                            )
                            .when_some(child_session_id, |row, sid| {
                                row.child(
                                    Button::new(worker_id)
                                        .xsmall()
                                        .outline()
                                        .label("Open workspace")
                                        .on_click(move |_, window, cx| {
                                            (open_worker)(
                                                sid.clone(),
                                                workspace_id.clone(),
                                                window,
                                                cx,
                                            );
                                        }),
                                )
                            }),
                    ),
            );
        }
        wrapper = wrapper.child(div().px_4().pt_2().child(strip));
    }

    // 4. Needs you action cards
    if !status.needs_you.is_empty() {
        let mut cards = v_flex().gap_1p5();
        for entry in status.needs_you.iter().take(3) {
            let on_open = actions.on_open_worker_session.clone();
            let on_dismiss = actions.on_dismiss_item.clone();
            let on_snooze = actions.on_snooze_item.clone();
            let entry_bot_id = entry.bot_id.clone();
            let item_id = entry.item_id.clone();
            let target_session = entry
                .worker_session_id
                .clone()
                .unwrap_or_else(|| entry.session_id.clone());

            cards = cards.child(
                h_flex()
                    .w_full()
                    .rounded(px(7.0))
                    .bg(warning.opacity(0.1))
                    .border_1()
                    .border_color(warning.opacity(0.32))
                    .overflow_hidden()
                    .child(
                        div()
                            .w(px(BOT_CARD_ACCENT_STRIPE_PX))
                            .flex_none()
                            .bg(warning),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .px_2p5()
                            .py_1p5()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_semibold()
                                            .truncate()
                                            .text_color(fg)
                                            .child(entry.title.clone()),
                                    )
                                    .when(!entry.detail.is_empty(), |col| {
                                        col.child(
                                            div()
                                                .text_xs()
                                                .truncate()
                                                .text_color(muted)
                                                .child(entry.detail.clone()),
                                        )
                                    }),
                            )
                            .child(
                                h_flex()
                                    .flex_none()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        Button::new(SharedString::from(format!(
                                            "bot-ny-open-{}",
                                            entry.id
                                        )))
                                        .xsmall()
                                        .primary()
                                        .label("Open")
                                        .on_click(
                                            move |_, window, cx| {
                                                (on_open)(target_session.clone(), None, window, cx);
                                            },
                                        ),
                                    )
                                    .when_some(item_id.clone(), |row, iid| {
                                        let bid = entry_bot_id.clone();
                                        let id_str = iid.as_str().to_string();
                                        row.child(
                                            Button::new(SharedString::from(format!(
                                                "bot-ny-snooze-{id_str}"
                                            )))
                                            .xsmall()
                                            .outline()
                                            .label("Snooze 1h")
                                            .on_click(move |_, window, cx| {
                                                (on_snooze)(bid.clone(), iid.clone(), window, cx);
                                            }),
                                        )
                                    })
                                    .when_some(item_id, |row, iid| {
                                        let bid = entry_bot_id.clone();
                                        let id_str = iid.as_str().to_string();
                                        row.child(
                                            Button::new(SharedString::from(format!(
                                                "bot-ny-dismiss-{id_str}"
                                            )))
                                            .xsmall()
                                            .ghost()
                                            .label("Dismiss")
                                            .on_click(move |_, window, cx| {
                                                (on_dismiss)(bid.clone(), iid.clone(), window, cx);
                                            }),
                                        )
                                    }),
                            ),
                    ),
            );
        }
        wrapper = wrapper.child(div().px_4().pt_2().pb_1().child(cards));
    }

    wrapper.into_any_element()
}
