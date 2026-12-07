//! Bot chat header, tool-verified `First Look` checklist, inline Worker
//! progress strip, and `Needs you` action cards rendered above the active
//! timeline when a Bot session is open.

use std::rc::Rc;

use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use vibex_core::{
    BotBtwResponse, BotExpressionState, BotId, BotItemId, BotOfferCard, BotSessionKind,
    BotSessionLink, BotSnoozePreset, BotStatusSnapshot, BotSuggestedReply, FirstLookStepStatus,
    ProjectId, VibexSessionId, WorkspaceId,
};
use vibex_ui::{
    BOT_CARD_ACCENT_STRIPE_PX, BotExpressionTone, bot_expression_label_for_locale,
    bot_expression_tone, bot_snooze_preset_label_for_locale,
};

use crate::bot_avatar::{bot_accent_color, render_bot_avatar};
use crate::bot_right_panel::BotInspectorTab;
use crate::bot_today::format_quota_resume_caption;
use crate::locale::{shared_locale, text, text_filled};

/// Optional Phase 2 ephemeral & interactive overlays rendered inside Bot chat chrome.
#[derive(Default)]
pub struct BotChatExtras<'a> {
    pub snooze_presets: &'a [BotSnoozePreset],
    pub offers: &'a [BotOfferCard],
    pub active_btw: Option<&'a BotBtwResponse>,
    pub suggested_reply: Option<&'a BotSuggestedReply>,
    pub active_inspector_tab: Option<BotInspectorTab>,
    pub has_soul_drift: bool,
    pub linked_sessions: &'a [BotSessionLink],
    pub active_session_id: Option<&'a VibexSessionId>,
    pub host_offline: bool,
}

/// Callbacks supplied by the desktop shell for Bot chat header and cards.
#[derive(Clone)]
pub struct BotChatActions {
    pub on_start_fresh: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_toggle_pause: Rc<dyn Fn(BotId, bool, &mut Window, &mut App)>,
    pub on_toggle_inspector: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_open_inspector_tab: Rc<dyn Fn(BotInspectorTab, &mut Window, &mut App)>,
    pub on_select_session: Rc<dyn Fn(VibexSessionId, &mut Window, &mut App)>,
    pub on_open_worker_session:
        Rc<dyn Fn(VibexSessionId, Option<WorkspaceId>, &mut Window, &mut App)>,
    pub on_dismiss_item: Rc<dyn Fn(BotId, BotItemId, &mut Window, &mut App)>,
    pub on_snooze_item: Rc<dyn Fn(BotId, BotItemId, i64, &mut Window, &mut App)>,
    pub on_accept_offer: Rc<dyn Fn(BotId, String, Option<ProjectId>, &mut Window, &mut App)>,
    pub on_close_btw: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_fork_btw: Rc<dyn Fn(BotBtwResponse, &mut Window, &mut App)>,
    pub on_apply_suggested_reply: Rc<dyn Fn(String, &mut Window, &mut App)>,
}

/// Lock state applied to the desktop composer when a Bot is in a calm paused,
/// quota-paused, or offline state and no active turn/permission is in flight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotComposerLock {
    Paused {
        bot_id: BotId,
        bot_name: String,
    },
    QuotaPaused {
        bot_id: BotId,
        bot_name: String,
        resume_at_ms: i64,
    },
    HostOffline {
        bot_name: String,
        host_label: String,
    },
}

/// Determines whether the desktop composer should switch to a dimmed read-only
/// locked bar for the active Bot session.
///
/// Active turns (`session_running`) and pending permission prompts
/// (`pending_permission`) keep the composer unlocked so the user is never
/// blocked from responding or steering in-flight work.
pub fn evaluate_bot_composer_lock(
    status: &BotStatusSnapshot,
    host_offline: bool,
    session_running: bool,
    pending_permission: bool,
) -> Option<BotComposerLock> {
    if session_running || pending_permission {
        return None;
    }
    if host_offline {
        return Some(BotComposerLock::HostOffline {
            bot_name: status.bot.name.clone(),
            host_label: status.authority_host_label.clone(),
        });
    }
    if let Some(resume_at_ms) = status.quota_resume_at_ms {
        return Some(BotComposerLock::QuotaPaused {
            bot_id: status.bot.id.clone(),
            bot_name: status.bot.name.clone(),
            resume_at_ms,
        });
    }
    if status.bot.paused {
        return Some(BotComposerLock::Paused {
            bot_id: status.bot.id.clone(),
            bot_name: status.bot.name.clone(),
        });
    }
    None
}

/// Renders the dimmed read-only locked composer bar when a Bot is paused,
/// quota-paused, or offline.
pub fn render_bot_locked_composer(
    lock: &BotComposerLock,
    on_resume: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    cx: &App,
) -> AnyElement {
    let border = cx.theme().border;
    let secondary = cx.theme().secondary;
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let warning = cx.theme().warning;

    let (title, detail, resume_bot_id, accent_color) = match lock {
        BotComposerLock::Paused { bot_id, bot_name } => (
            text_filled(
                "{name} is paused",
                "{name} 已暂停",
                "{name} 已暫停",
                &[("name", bot_name.clone())],
            ),
            text(
                "Resume this Bot to send messages or run scheduled work.",
                "恢复此 Bot 后即可继续发送消息或运行定时任务。",
                "恢復此 Bot 後即可繼續傳送訊息或執行排程任務。",
            )
            .to_string(),
            Some(bot_id.clone()),
            muted,
        ),
        BotComposerLock::QuotaPaused {
            bot_id,
            bot_name,
            resume_at_ms,
        } => (
            text_filled(
                "{name} paused on usage quota",
                "{name} 因配额上限暂停",
                "{name} 因配額上限暫停",
                &[("name", bot_name.clone())],
            ),
            format_quota_resume_caption(*resume_at_ms),
            Some(bot_id.clone()),
            warning,
        ),
        BotComposerLock::HostOffline {
            bot_name,
            host_label,
        } => (
            text_filled(
                "{name} is offline",
                "{name} 已离线",
                "{name} 已離線",
                &[("name", bot_name.clone())],
            ),
            text_filled(
                "Host {host} is unreachable. Reconnect to continue chatting.",
                "主机 {host} 当前不可达。重新连接后即可继续对话。",
                "主機 {host} 目前無法連線。重新連接後即可繼續對話。",
                &[("host", host_label.clone())],
            ),
            None,
            warning,
        ),
    };

    div()
        .id("bot-locked-composer-wrapper")
        .w_full()
        .px_4()
        .pb_3()
        .pt_1()
        .child(
            h_flex()
                .id("bot-locked-composer-bar")
                .w_full()
                .px_3p5()
                .py_2p5()
                .rounded(px(10.0))
                .bg(secondary.opacity(0.55))
                .border_1()
                .border_color(if matches!(lock, BotComposerLock::Paused { .. }) {
                    border
                } else {
                    warning.opacity(0.35)
                })
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_2p5()
                        .child(Icon::new(IconName::Pause).small().text_color(accent_color))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .truncate()
                                        .text_color(fg)
                                        .child(title),
                                )
                                .child(div().text_xs().truncate().text_color(muted).child(detail)),
                        ),
                )
                .when_some(resume_bot_id, |row, bot_id| {
                    let cb = on_resume.clone();
                    row.child(
                        Button::new("bot-locked-composer-resume")
                            .small()
                            .primary()
                            .icon(IconName::Play)
                            .label(text("Resume", "继续", "繼續"))
                            .on_click(move |_, window, cx| {
                                (cb)(bot_id.clone(), window, cx);
                            }),
                    )
                }),
        )
        .into_any_element()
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
    let bot_id_resume_banner = bot_id.clone();
    let on_fresh = actions.on_start_fresh.clone();
    let on_pause = actions.on_toggle_pause.clone();
    let on_resume_banner = actions.on_toggle_pause.clone();
    let on_inspector = actions.on_toggle_inspector.clone();
    let on_open_settings = actions.on_open_inspector_tab.clone();
    let on_open_activity = actions.on_open_inspector_tab.clone();
    let on_open_memory = actions.on_open_inspector_tab.clone();
    let on_open_workspace = actions.on_open_inspector_tab.clone();
    let on_open_automation = actions.on_open_inspector_tab.clone();

    let host_chip = if status.is_headless_server {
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

    let show_expression_pill = status.expression != BotExpressionState::Idle;
    let has_needs_you = !status.needs_you.is_empty();
    let active_tab = if inspector_open {
        extras.active_inspector_tab
    } else {
        None
    };

    // 1. Sleek single-row 40px Bot top bar
    let header = h_flex()
        .id("bot-chat-header")
        .w_full()
        .h(px(40.0))
        .px_3p5()
        .bg(bg)
        .border_b_1()
        .border_color(border)
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_2()
                .child(
                    h_flex()
                        .id("bot-chat-identity-trigger")
                        .items_center()
                        .gap_2()
                        .px_1p5()
                        .py_0p5()
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(secondary.opacity(0.6)))
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            (on_open_settings)(BotInspectorTab::Automation, window, cx);
                        })
                        .child(render_bot_avatar(&bot.avatar, status.expression, 24.0, cx))
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .truncate()
                                .text_color(fg)
                                .child(bot.name.clone()),
                        ),
                )
                .when(show_expression_pill, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .px_1p5()
                            .py(px(1.0))
                            .rounded_full()
                            .bg(expr_color.opacity(0.16))
                            .text_color(expr_color)
                            .text_xs()
                            .font_medium()
                            .child(bot_expression_label_for_locale(status.expression, locale)),
                    )
                })
                .child(
                    div()
                        .text_xs()
                        .truncate()
                        .text_color(muted)
                        .child(host_chip),
                ),
        )
        .child(
            h_flex()
                .flex_none()
                .items_center()
                .gap_1()
                .child(
                    Button::new("bot-chat-start-fresh")
                        .xsmall()
                        .ghost()
                        .icon(IconName::Plus)
                        .tooltip(text("Start fresh", "新开对话", "新開對話"))
                        .on_click(move |_, window, cx| {
                            (on_fresh)(bot_id_fresh.clone(), window, cx);
                        }),
                )
                .child(
                    div()
                        .relative()
                        .child(
                            Button::new("bot-chat-tab-activity")
                                .xsmall()
                                .when(active_tab == Some(BotInspectorTab::Activity), |b| {
                                    b.primary()
                                })
                                .when(active_tab != Some(BotInspectorTab::Activity), |b| b.ghost())
                                .icon(IconName::Inbox)
                                .tooltip(text("Activity", "动态", "動態"))
                                .on_click(move |_, window, cx| {
                                    (on_open_activity)(BotInspectorTab::Activity, window, cx);
                                }),
                        )
                        .when(has_needs_you, |slot| {
                            slot.child(
                                div()
                                    .absolute()
                                    .top(px(2.0))
                                    .right(px(2.0))
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(warning),
                            )
                        }),
                )
                .child(
                    div()
                        .relative()
                        .child(
                            Button::new("bot-chat-tab-memory")
                                .xsmall()
                                .when(active_tab == Some(BotInspectorTab::Memory), |b| b.primary())
                                .when(active_tab != Some(BotInspectorTab::Memory), |b| b.ghost())
                                .icon(IconName::BookOpen)
                                .tooltip(text("Memory", "记忆", "記憶"))
                                .on_click(move |_, window, cx| {
                                    (on_open_memory)(BotInspectorTab::Memory, window, cx);
                                }),
                        )
                        .when(extras.has_soul_drift, |slot| {
                            slot.child(
                                div()
                                    .absolute()
                                    .top(px(2.0))
                                    .right(px(2.0))
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(accent),
                            )
                        }),
                )
                .child(
                    Button::new("bot-chat-tab-workspace")
                        .xsmall()
                        .when(active_tab == Some(BotInspectorTab::Workspace), |b| {
                            b.primary()
                        })
                        .when(active_tab != Some(BotInspectorTab::Workspace), |b| {
                            b.ghost()
                        })
                        .icon(IconName::Folder)
                        .tooltip(text("Workspace", "工作区", "工作區"))
                        .on_click(move |_, window, cx| {
                            (on_open_workspace)(BotInspectorTab::Workspace, window, cx);
                        }),
                )
                .child(
                    Button::new("bot-chat-tab-automation")
                        .xsmall()
                        .when(active_tab == Some(BotInspectorTab::Automation), |b| {
                            b.primary()
                        })
                        .when(active_tab != Some(BotInspectorTab::Automation), |b| {
                            b.ghost()
                        })
                        .icon(IconName::Settings2)
                        .tooltip(text("Automation", "自动化", "自動化"))
                        .on_click(move |_, window, cx| {
                            (on_open_automation)(BotInspectorTab::Automation, window, cx);
                        }),
                )
                .child(
                    Button::new("bot-chat-pause-toggle")
                        .xsmall()
                        .when(is_paused, |b| b.primary())
                        .when(!is_paused, |b| b.ghost())
                        .icon(if is_paused {
                            IconName::Play
                        } else {
                            IconName::Pause
                        })
                        .tooltip(if is_paused {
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
                        .icon(Icon::default().path("icons/vibex/sidebar-right.svg"))
                        .tooltip(text("Inspector", "检查器", "檢查器"))
                        .on_click(move |_, window, cx| {
                            (on_inspector)(window, cx);
                        }),
                ),
        );

    let mut wrapper = v_flex().w_full().flex_none().child(header);

    // 1b. Optional multi-chat strip (hidden when the Bot only has a single chat)
    let visible_chats: Vec<&BotSessionLink> = extras
        .linked_sessions
        .iter()
        .filter(|link| {
            matches!(
                link.kind,
                BotSessionKind::Home | BotSessionKind::Thread | BotSessionKind::ImThread
            )
        })
        .collect();
    if visible_chats.len() >= 2 {
        let mut strip = h_flex()
            .id("bot-chat-session-strip")
            .w_full()
            .px_3p5()
            .py_1()
            .bg(secondary.opacity(0.32))
            .border_b_1()
            .border_color(border)
            .items_center()
            .gap_1()
            .overflow_x_hidden();
        for (idx, link) in visible_chats.iter().take(6).enumerate() {
            let is_active = extras.active_session_id == Some(&link.session_id);
            let on_select = actions.on_select_session.clone();
            let sid = link.session_id.clone();
            let label = if link.is_home || link.kind == BotSessionKind::Home {
                text("Home chat", "主对话", "主對話").to_string()
            } else if let Some(ext) = link.external_ref.as_deref().filter(|s| !s.is_empty()) {
                ext.to_string()
            } else {
                text_filled(
                    "Thread #{index}",
                    "线程 #{index}",
                    "執行緒 #{index}",
                    &[("index", (idx + 1).to_string())],
                )
            };
            strip = strip.child(
                Button::new(SharedString::from(format!(
                    "bot-chat-session-chip-{}",
                    link.session_id.as_str()
                )))
                .xsmall()
                .when(is_active, |b| b.primary())
                .when(!is_active, |b| b.ghost())
                .label(label)
                .on_click(move |_, window, cx| {
                    (on_select)(sid.clone(), window, cx);
                }),
            );
        }
        wrapper = wrapper.child(strip);
    }

    // 1c. Conditional calm State Banner (only when paused, quota-paused, or offline)
    if extras.host_offline || status.quota_resume_at_ms.is_some() || is_paused {
        let (banner_tone, banner_text, show_resume) = if extras.host_offline {
            (
                warning,
                text_filled(
                    "Host {host} is offline. Reconnect to resume this Bot.",
                    "主机 {host} 已离线。重新连接后可恢复此 Bot。",
                    "主機 {host} 已離線。重新連接後可恢復此 Bot。",
                    &[("host", status.authority_host_label.clone())],
                ),
                false,
            )
        } else if let Some(resume_at) = status.quota_resume_at_ms {
            (warning, format_quota_resume_caption(resume_at), true)
        } else {
            (
                muted,
                text(
                    "Bot is paused — scheduled checks and replies are on hold.",
                    "Bot 已暂停 — 定时巡检与自动回复已挂起。",
                    "Bot 已暫停 — 排程巡檢與自動回覆已掛起。",
                )
                .to_string(),
                true,
            )
        };

        wrapper = wrapper.child(
            h_flex()
                .id("bot-chat-state-banner")
                .w_full()
                .px_3p5()
                .py_1p5()
                .bg(if banner_tone == warning {
                    warning.opacity(0.10)
                } else {
                    secondary.opacity(0.55)
                })
                .border_b_1()
                .border_color(if banner_tone == warning {
                    warning.opacity(0.28)
                } else {
                    border
                })
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_2()
                        .child(Icon::new(IconName::Pause).xsmall().text_color(banner_tone))
                        .child(div().text_xs().truncate().text_color(fg).child(banner_text)),
                )
                .when(show_resume, |row| {
                    row.child(
                        Button::new("bot-state-banner-resume")
                            .xsmall()
                            .primary()
                            .icon(IconName::Play)
                            .label(text("Resume", "继续", "繼續"))
                            .on_click(move |_, window, cx| {
                                (on_resume_banner)(bot_id_resume_banner.clone(), false, window, cx);
                            }),
                    )
                }),
        );
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotExecutionPolicy, BotLookAroundConfig,
        BotMemoryConfig, BotRecord, BotReplyStyle, SessionToolSettings,
    };

    fn sample_status(paused: bool, quota_resume_at_ms: Option<i64>) -> BotStatusSnapshot {
        BotStatusSnapshot {
            bot: BotRecord {
                id: BotId::new(),
                slug: "nova".to_string(),
                name: "Nova".to_string(),
                description: String::new(),
                template_id: None,
                avatar: BotAvatar::default(),
                reply_style: BotReplyStyle::Concise,
                soul: String::new(),
                soul_sha256: String::new(),
                paused,
                first_look_completed: true,
                default_runtime: None,
                autonomy_preset: BotAutonomyPreset::StandardEngineering,
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                tools: SessionToolSettings::default(),
                execution_policy: BotExecutionPolicy::DelegateCodeWork,
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                home_workspace_id: WorkspaceId::new(),
                home_session_id: None,
                accepted_offers: Vec::new(),
                memory_config: BotMemoryConfig::default(),
                look_around: BotLookAroundConfig::default(),
                created_at_ms: 0,
                updated_at_ms: 0,
                archived_at_ms: None,
            },
            expression: BotExpressionState::Idle,
            active_workers: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "local".to_string(),
            is_headless_server: false,
            quota_resume_at_ms,
        }
    }

    #[test]
    fn bot_composer_lock_respects_active_turn_and_permission_guards() {
        let paused = sample_status(true, None);
        assert!(matches!(
            evaluate_bot_composer_lock(&paused, false, false, false),
            Some(BotComposerLock::Paused { .. })
        ));
        assert_eq!(
            evaluate_bot_composer_lock(&paused, false, true, false),
            None
        );
        assert_eq!(
            evaluate_bot_composer_lock(&paused, false, false, true),
            None
        );

        let quota = sample_status(false, Some(1_700_000_000_000));
        assert!(matches!(
            evaluate_bot_composer_lock(&quota, false, false, false),
            Some(BotComposerLock::QuotaPaused { .. })
        ));

        let active = sample_status(false, None);
        assert_eq!(
            evaluate_bot_composer_lock(&active, false, false, false),
            None
        );
        assert!(matches!(
            evaluate_bot_composer_lock(&active, true, false, false),
            Some(BotComposerLock::HostOffline { .. })
        ));
    }
}
