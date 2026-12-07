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
    BotBtwResponse, BotId, BotItemId, BotOfferCard, BotSnoozePreset, BotStatusSnapshot,
    BotSuggestedReply, FirstLookStepStatus, ProjectId, VibexSessionId, WorkspaceId,
};
use vibex_ui::{
    BOT_CARD_ACCENT_STRIPE_PX, BotExpressionTone, bot_expression_label_for_locale,
    bot_expression_tone, bot_snooze_preset_label_for_locale,
};

use crate::bot_avatar::{bot_accent_color, render_bot_avatar};
use crate::bot_today::format_quota_resume_caption;
use crate::locale::{shared_locale, text, text_filled};

/// Optional Phase 2 ephemeral & interactive overlays rendered inside Bot chat chrome.
#[derive(Default)]
pub struct BotChatExtras<'a> {
    pub snooze_presets: &'a [BotSnoozePreset],
    pub offers: &'a [BotOfferCard],
    pub active_btw: Option<&'a BotBtwResponse>,
    pub suggested_reply: Option<&'a BotSuggestedReply>,
}

/// Callbacks supplied by the desktop shell for Bot chat header and cards.
#[derive(Clone)]
pub struct BotChatActions {
    pub on_start_fresh: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_toggle_pause: Rc<dyn Fn(BotId, bool, &mut Window, &mut App)>,
    pub on_toggle_inspector: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_open_worker_session:
        Rc<dyn Fn(VibexSessionId, Option<WorkspaceId>, &mut Window, &mut App)>,
    pub on_dismiss_item: Rc<dyn Fn(BotId, BotItemId, &mut Window, &mut App)>,
    pub on_snooze_item: Rc<dyn Fn(BotId, BotItemId, i64, &mut Window, &mut App)>,
    pub on_accept_offer: Rc<dyn Fn(BotId, String, Option<ProjectId>, &mut Window, &mut App)>,
    pub on_close_btw: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_fork_btw: Rc<dyn Fn(BotBtwResponse, &mut Window, &mut App)>,
    pub on_apply_suggested_reply: Rc<dyn Fn(String, &mut Window, &mut App)>,
}

fn localize_offer_card(offer: &BotOfferCard) -> (String, String, String) {
    match offer.kind.as_str() {
        "authorize_project" => {
            let project_name = offer
                .payload
                .get("projectName")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let title = if project_name.is_empty() {
                offer.title.clone()
            } else {
                text_filled(
                    "Authorize access to {project}",
                    "授权访问 {project}",
                    "授權存取 {project}",
                    &[("project", project_name.to_string())],
                )
            };
            let description = if project_name.is_empty() {
                offer.description.clone()
            } else {
                text_filled(
                    "Allow this Bot to delegate worktree workers inside {project}.",
                    "允许此 Bot 在 {project} 中委派工作树工作代理。",
                    "允許此 Bot 在 {project} 中委派工作樹工作代理。",
                    &[("project", project_name.to_string())],
                )
            };
            let action = if offer.accepted {
                text("Authorized", "已授权", "已授權").to_string()
            } else {
                text("Authorize project", "授权项目", "授權專案").to_string()
            };
            (title, description, action)
        }
        "bind_im_channel" => {
            let channel_label = offer
                .payload
                .get("channelLabel")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let title = if channel_label.is_empty() {
                offer.title.clone()
            } else {
                text_filled(
                    "Connect {channel}",
                    "连接 {channel}",
                    "連接 {channel}",
                    &[("channel", channel_label.to_string())],
                )
            };
            let description = if channel_label.is_empty() {
                offer.description.clone()
            } else {
                text_filled(
                    "Route chats and blocking approvals for this Bot through {channel}.",
                    "通过 {channel} 路由此 Bot 的对话和阻塞审批。",
                    "透過 {channel} 路由此 Bot 的對話與阻塞審批。",
                    &[("channel", channel_label.to_string())],
                )
            };
            let action = if offer.accepted {
                text("Connected", "已连接", "已連接").to_string()
            } else {
                text("Connect channel", "连接通道", "連接通道").to_string()
            };
            (title, description, action)
        }
        "split_specialist_bot" => {
            let suggested_name = offer
                .payload
                .get("suggestedName")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let title = if suggested_name.is_empty() {
                offer.title.clone()
            } else {
                text_filled(
                    "Create specialist Bot: {name}",
                    "创建专职 Bot：{name}",
                    "建立專職 Bot：{name}",
                    &[("name", suggested_name.to_string())],
                )
            };
            let action = if offer.accepted {
                text("Created", "已创建", "已建立").to_string()
            } else {
                text("Create Bot", "创建 Bot", "建立 Bot").to_string()
            };
            (title, offer.description.clone(), action)
        }
        _ => (
            offer.title.clone(),
            offer.description.clone(),
            offer.action_label.clone(),
        ),
    }
}

pub fn render_bot_chat_chrome(
    status: &BotStatusSnapshot,
    inspector_open: bool,
    extras: BotChatExtras<'_>,
    actions: BotChatActions,
    cx: &App,
) -> AnyElement {
    let locale = shared_locale();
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

    let host_chip = if let Some(resume_at) = status.quota_resume_at_ms {
        format_quota_resume_caption(resume_at)
    } else if status.is_headless_server {
        text_filled(
            "Always-on Home · {host}",
            "常驻主机 · {host}",
            "常駐主機 · {host}",
            &[("host", status.authority_host_label.clone())],
        )
    } else {
        text_filled(
            "Local Home · {host}",
            "本地主机 · {host}",
            "本機主機 · {host}",
            &[("host", status.authority_host_label.clone())],
        )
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
                                        .child(bot_expression_label_for_locale(
                                            status.expression,
                                            locale,
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .truncate()
                                .text_color(if status.quota_resume_at_ms.is_some() {
                                    warning
                                } else {
                                    muted
                                })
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
                        .label(text("Start fresh", "新开对话", "新開對話"))
                        .on_click(move |_, window, cx| {
                            (on_fresh)(bot_id_fresh.clone(), window, cx);
                        }),
                )
                .child(
                    Button::new("bot-chat-pause-toggle")
                        .xsmall()
                        .when(is_paused, |b| b.primary())
                        .when(!is_paused, |b| b.outline())
                        .label(if is_paused {
                            text("Resume", "继续", "繼續")
                        } else {
                            text("Pause", "暂停", "暫停")
                        })
                        .on_click(move |_, window, cx| {
                            (on_pause)(bot_id_pause.clone(), !is_paused, window, cx);
                        }),
                )
                .child(
                    Button::new("bot-chat-inspector-toggle")
                        .xsmall()
                        .when(inspector_open, |b| b.primary())
                        .when(!inspector_open, |b| b.ghost())
                        .label(text("Inspector", "检查器", "檢查器"))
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
                            .child(div().text_xs().font_semibold().text_color(fg).child(text(
                                "First Look checklist",
                                "首次巡检清单",
                                "首次巡檢清單",
                            )))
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
                text("Human controlled", "已人工接管", "已人工接管").to_string()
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
                                    .child(div().text_xs().text_color(muted).child(text_filled(
                                        "Worktree worker · {status}",
                                        "工作树工作代理 · {status}",
                                        "工作樹工作代理 · {status}",
                                        &[("status", badge_label)],
                                    ))),
                            )
                            .when_some(child_session_id, |row, sid| {
                                row.child(
                                    Button::new(worker_id)
                                        .xsmall()
                                        .outline()
                                        .label(text("Open workspace", "打开工作区", "開啟工作區"))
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

    // 4. Needs you action cards with smart local-timezone Snooze preset
    if !status.needs_you.is_empty() {
        let first_snooze = extras.snooze_presets.first().cloned();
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
            let snooze_label = first_snooze
                .as_ref()
                .map(|p| {
                    let preset_label = bot_snooze_preset_label_for_locale(&p.key, &p.label, locale);
                    text_filled(
                        "Snooze · {label}",
                        "延后 · {label}",
                        "延後 · {label}",
                        &[("label", preset_label)],
                    )
                })
                .unwrap_or_else(|| text("Snooze 1h", "延后 1 小时", "延後 1 小時").to_string());
            let snooze_until_ms = first_snooze
                .as_ref()
                .map(|p| p.until_ms)
                .unwrap_or_else(|| vibex_core::unix_timestamp_ms() + 3_600_000);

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
                                        .label(text("Open", "打开", "開啟"))
                                        .on_click(
                                            move |_, window, cx| {
                                                (on_open)(target_session.clone(), None, window, cx);
                                            },
                                        ),
                                    )
                                    .when_some(item_id.clone(), |row, iid| {
                                        let bid = entry_bot_id.clone();
                                        let id_str = iid.as_str().to_string();
                                        let lbl = snooze_label.clone();
                                        row.child(
                                            Button::new(SharedString::from(format!(
                                                "bot-ny-snooze-{id_str}"
                                            )))
                                            .xsmall()
                                            .outline()
                                            .label(lbl)
                                            .on_click(move |_, window, cx| {
                                                (on_snooze)(
                                                    bid.clone(),
                                                    iid.clone(),
                                                    snooze_until_ms,
                                                    window,
                                                    cx,
                                                );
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
                                            .label(text("Dismiss", "忽略", "忽略"))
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

    // 5. Idempotent Inline Offer Cards (P2-T03)
    if !extras.offers.is_empty() {
        let mut offers_col = v_flex().gap_1p5();
        for offer in extras.offers.iter().take(2) {
            let on_accept = actions.on_accept_offer.clone();
            let bid = bot.id.clone();
            let offer_key = offer.offer_id.clone();
            let grant_project = offer
                .payload
                .get("projectId")
                .and_then(|v| v.as_str())
                .and_then(|s| ProjectId::parse(s).ok());
            let btn_id = SharedString::from(format!("bot-offer-accept-{}", offer.offer_id));
            let (offer_title, offer_desc, offer_action) = localize_offer_card(offer);
            offers_col = offers_col.child(
                h_flex()
                    .w_full()
                    .rounded(px(7.0))
                    .bg(secondary.opacity(0.55))
                    .border_1()
                    .border_color(border)
                    .overflow_hidden()
                    .child(
                        div()
                            .w(px(BOT_CARD_ACCENT_STRIPE_PX))
                            .flex_none()
                            .bg(if offer.accepted { success } else { bot_accent }),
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
                                            .child(offer_title),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .truncate()
                                            .text_color(muted)
                                            .child(offer_desc),
                                    ),
                            )
                            .child(if offer.accepted {
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_full()
                                    .bg(success.opacity(0.14))
                                    .text_color(success)
                                    .text_xs()
                                    .font_medium()
                                    .child(offer_action)
                                    .into_any_element()
                            } else {
                                Button::new(btn_id)
                                    .xsmall()
                                    .primary()
                                    .label(offer_action)
                                    .on_click(move |_, window, cx| {
                                        (on_accept)(
                                            bid.clone(),
                                            offer_key.clone(),
                                            grant_project.clone(),
                                            window,
                                            cx,
                                        );
                                    })
                                    .into_any_element()
                            }),
                    ),
            );
        }
        wrapper = wrapper.child(div().px_4().pt_1p5().child(offers_col));
    }

    // 6. Ephemeral `/btw` side-question floating card (P2-T09)
    if let Some(btw) = extras.active_btw {
        let on_close = actions.on_close_btw.clone();
        let on_fork = actions.on_fork_btw.clone();
        let btw_clone = btw.clone();
        wrapper = wrapper.child(
            div().px_4().pt_2().child(
                v_flex()
                    .w_full()
                    .p_2p5()
                    .rounded(px(8.0))
                    .bg(secondary.opacity(0.85))
                    .border_1()
                    .border_color(bot_accent.opacity(0.45))
                    .gap_1p5()
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(bot_accent)
                                    .child(text_filled(
                                        "/btw side question · {count} msg context (not saved to main chat)",
                                        "/btw 旁白提问 · {count} 条上下文（不写入主对话）",
                                        "/btw 旁白提問 · {count} 條上下文（不寫入主對話）",
                                        &[("count", btw.context_message_count.to_string())],
                                    )),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        Button::new("bot-btw-fork-thread")
                                            .xsmall()
                                            .primary()
                                            .label(text(
                                                "Fork to thread",
                                                "转为独立线程",
                                                "轉為獨立執行緒",
                                            ))
                                            .on_click(move |_, window, cx| {
                                                (on_fork)(btw_clone.clone(), window, cx);
                                            }),
                                    )
                                    .child(
                                        Button::new("bot-btw-close")
                                            .xsmall()
                                            .ghost()
                                            .label(text("Close", "关闭", "關閉"))
                                            .on_click(move |_, window, cx| {
                                                (on_close)(window, cx);
                                            }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(fg)
                            .child(btw.question.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(btw.answer.clone()),
                    ),
            ),
        );
    }

    // 7. Restrained empty-composer `SuggestedReply` pill (P2-T09)
    if let Some(reply) = extras.suggested_reply {
        let on_apply = actions.on_apply_suggested_reply.clone();
        let reply_text = reply.text.clone();
        wrapper = wrapper.child(
            h_flex()
                .px_4()
                .pt_1p5()
                .items_center()
                .gap_2()
                .child(div().text_xs().text_color(muted).child(text(
                    "Suggested:",
                    "建议回复：",
                    "建議回覆：",
                )))
                .child(
                    Button::new("bot-suggested-reply-pill")
                        .xsmall()
                        .outline()
                        .label(reply.text.clone())
                        .on_click(move |_, window, cx| {
                            (on_apply)(reply_text.clone(), window, cx);
                        }),
                ),
        );
    }

    wrapper.into_any_element()
}
