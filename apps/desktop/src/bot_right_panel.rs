//! Three-tab Bot Inspector rendered in the desktop right rail when a Bot
//! session is active and the Bot inspector is open:
//! 1. `Activity` — Active worktree workers, open BotItems, pending BotWaits.
//! 2. `Memory` — `SOUL.md` drift resolution, 200-line / 24 KiB budget meter,
//!    global & topic memory preview, journal with one-click Undo, home folder.
//! 3. `Automation` — `Look around` toggle, persona/autonomy/policy summary,
//!    IM `/bots` channel commands, and always-on `vibex-server` Home guidance.

use std::rc::Rc;

use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use vibex_core::{
    BotId, BotItem, BotItemId, BotItemStatus, BotMemorySnapshot, BotSoulDriftResolution,
    BotStatusSnapshot, BotWait, BotWaitId, VibexSessionId, WorkspaceId,
};
use vibex_ui::{
    BOT_CARD_ACCENT_STRIPE_PX, bot_autonomy_label, bot_execution_policy_label,
    bot_reply_style_label,
};

use crate::bot_avatar::bot_accent_color;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BotInspectorTab {
    #[default]
    Activity,
    Memory,
    Automation,
}

/// Actions emitted by the Bot Inspector right panel.
#[derive(Clone)]
pub struct BotInspectorActions {
    pub on_select_tab: Rc<dyn Fn(BotInspectorTab, &mut Window, &mut App)>,
    pub on_close_inspector: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_open_worker_session:
        Rc<dyn Fn(VibexSessionId, Option<WorkspaceId>, &mut Window, &mut App)>,
    pub on_dismiss_item: Rc<dyn Fn(BotId, BotItemId, &mut Window, &mut App)>,
    pub on_cancel_wait: Rc<dyn Fn(BotId, BotWaitId, &mut Window, &mut App)>,
    pub on_undo_memory: Rc<dyn Fn(BotId, String, &mut Window, &mut App)>,
    pub on_resolve_soul_drift: Rc<dyn Fn(BotId, BotSoulDriftResolution, &mut Window, &mut App)>,
    pub on_toggle_look_around: Rc<dyn Fn(BotId, bool, &mut Window, &mut App)>,
    pub on_refresh_memory: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
}

pub fn render_bot_right_panel(
    status: &BotStatusSnapshot,
    memory: Option<&BotMemorySnapshot>,
    items: &[BotItem],
    waits: &[BotWait],
    active_tab: BotInspectorTab,
    actions: BotInspectorActions,
    cx: &App,
) -> AnyElement {
    let bg = cx.theme().background;
    let border = cx.theme().border;
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let bot_accent = bot_accent_color(status.bot.avatar.tile_color);

    let on_close = actions.on_close_inspector.clone();
    let tab_bar = h_flex()
        .w_full()
        .px_2p5()
        .py_2()
        .border_b_1()
        .border_color(border)
        .items_center()
        .justify_between()
        .gap_1()
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .child(tab_button(
                    "Activity",
                    BotInspectorTab::Activity,
                    active_tab,
                    actions.on_select_tab.clone(),
                ))
                .child(tab_button(
                    "Memory",
                    BotInspectorTab::Memory,
                    active_tab,
                    actions.on_select_tab.clone(),
                ))
                .child(tab_button(
                    "Automation",
                    BotInspectorTab::Automation,
                    active_tab,
                    actions.on_select_tab.clone(),
                )),
        )
        .child(
            Button::new("bot-inspector-close")
                .xsmall()
                .ghost()
                .label("Close")
                .on_click(move |_, window, cx| (on_close)(window, cx)),
        );

    let body: AnyElement = match active_tab {
        BotInspectorTab::Activity => render_activity_tab(status, items, waits, &actions, cx),
        BotInspectorTab::Memory => render_memory_tab(status, memory, &actions, cx),
        BotInspectorTab::Automation => render_automation_tab(status, &actions, cx),
    };

    v_flex()
        .id("bot-right-inspector-panel")
        .size_full()
        .bg(bg)
        .border_l_1()
        .border_color(border)
        .child(
            h_flex()
                .w_full()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(border)
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(BOT_CARD_ACCENT_STRIPE_PX))
                        .h(px(14.0))
                        .rounded_full()
                        .bg(bot_accent),
                )
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .truncate()
                        .text_color(fg)
                        .child(format!("{} Inspector", status.bot.name)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(if status.is_headless_server {
                            "Remote Home"
                        } else {
                            "Local Home"
                        }),
                ),
        )
        .child(tab_bar)
        .child(
            v_flex()
                .id("bot-right-inspector-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_3()
                .gap_3()
                .child(body),
        )
        .into_any_element()
}

fn tab_button(
    label: &'static str,
    tab: BotInspectorTab,
    active: BotInspectorTab,
    on_select: Rc<dyn Fn(BotInspectorTab, &mut Window, &mut App)>,
) -> AnyElement {
    let selected = tab == active;
    Button::new(SharedString::from(format!("bot-inspector-tab-{label}")))
        .xsmall()
        .when(selected, |b| b.primary())
        .when(!selected, |b| b.ghost())
        .label(label)
        .on_click(move |_, window, cx| (on_select)(tab, window, cx))
        .into_any_element()
}

fn render_activity_tab(
    status: &BotStatusSnapshot,
    items: &[BotItem],
    waits: &[BotWait],
    actions: &BotInspectorActions,
    cx: &App,
) -> AnyElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let secondary = cx.theme().secondary;
    let warning = cx.theme().warning;
    let bot_accent = bot_accent_color(status.bot.avatar.tile_color);

    // Workers section
    let mut workers_col = v_flex().gap_1p5();
    if status.active_workers.is_empty() {
        workers_col = workers_col.child(
            div()
                .text_xs()
                .text_color(muted)
                .child("No active worktree workers."),
        );
    } else {
        for worker in &status.active_workers {
            let open_worker = actions.on_open_worker_session.clone();
            let sid = worker.child_session_id.clone();
            let wid = worker.workspace_id.clone();
            let btn_id =
                SharedString::from(format!("bot-insp-worker-{}", worker.delegation_id.as_str()));
            workers_col = workers_col.child(
                h_flex()
                    .w_full()
                    .p_2()
                    .rounded(px(6.0))
                    .bg(secondary.opacity(0.45))
                    .border_1()
                    .border_color(border)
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
                                    .child(worker.status.clone()),
                            ),
                    )
                    .when_some(sid, |row, child_sid| {
                        row.child(
                            Button::new(btn_id)
                                .xsmall()
                                .outline()
                                .label("Open")
                                .on_click(move |_, window, cx| {
                                    (open_worker)(child_sid.clone(), wid.clone(), window, cx);
                                }),
                        )
                    }),
            );
        }
    }

    // Open Items section
    let open_items: Vec<&BotItem> = items
        .iter()
        .filter(|item| {
            !matches!(item.status, BotItemStatus::Done | BotItemStatus::Canceled)
                && item.dismissed_at_ms.is_none()
        })
        .collect();
    let mut items_col = v_flex().gap_1p5();
    if open_items.is_empty() {
        items_col = items_col.child(
            div()
                .text_xs()
                .text_color(muted)
                .child("No open items right now."),
        );
    } else {
        for item in open_items.iter().take(12) {
            let on_dismiss = actions.on_dismiss_item.clone();
            let bid = item.bot_id.clone();
            let iid = item.id.clone();
            let badge_color = match item.status {
                BotItemStatus::NeedsYou => warning,
                BotItemStatus::Working => bot_accent,
                _ => muted,
            };
            items_col = items_col.child(
                h_flex()
                    .w_full()
                    .p_2()
                    .rounded(px(6.0))
                    .bg(secondary.opacity(0.4))
                    .border_1()
                    .border_color(border)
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
                                    .child(format!("#{} {}", item.number, item.title)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(badge_color)
                                    .child(format!("{:?}", item.status)),
                            ),
                    )
                    .child(
                        Button::new(SharedString::from(format!(
                            "bot-insp-dismiss-{}",
                            item.id.as_str()
                        )))
                        .xsmall()
                        .ghost()
                        .label("Dismiss")
                        .on_click(move |_, window, cx| {
                            (on_dismiss)(bid.clone(), iid.clone(), window, cx);
                        }),
                    ),
            );
        }
    }

    // Pending waits section
    let mut waits_col = v_flex().gap_1p5();
    if waits.is_empty() {
        waits_col = waits_col.child(
            div()
                .text_xs()
                .text_color(muted)
                .child("No scheduled check-backs."),
        );
    } else {
        for wait in waits.iter().take(8) {
            let on_cancel = actions.on_cancel_wait.clone();
            let bid = wait.bot_id.clone();
            let wid = wait.id.clone();
            waits_col = waits_col.child(
                h_flex()
                    .w_full()
                    .p_2()
                    .rounded(px(6.0))
                    .bg(secondary.opacity(0.4))
                    .border_1()
                    .border_color(border)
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
                            .child(wait.prompt.clone()),
                    )
                    .child(
                        Button::new(SharedString::from(format!(
                            "bot-insp-wait-{}",
                            wait.id.as_str()
                        )))
                        .xsmall()
                        .ghost()
                        .label("Cancel")
                        .on_click(move |_, window, cx| {
                            (on_cancel)(bid.clone(), wid.clone(), window, cx);
                        }),
                    ),
            );
        }
    }

    v_flex()
        .gap_3()
        .child(inspector_section("Active workers", workers_col, muted))
        .child(inspector_section("Open items", items_col, muted))
        .child(inspector_section("Pending check-backs", waits_col, muted))
        .into_any_element()
}

fn render_memory_tab(
    status: &BotStatusSnapshot,
    memory: Option<&BotMemorySnapshot>,
    actions: &BotInspectorActions,
    cx: &App,
) -> AnyElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let secondary = cx.theme().secondary;
    let warning = cx.theme().warning;
    let bot_id = status.bot.id.clone();
    let on_refresh = actions.on_refresh_memory.clone();

    let Some(mem) = memory else {
        return v_flex()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("Memory snapshot not loaded yet."),
            )
            .child(
                Button::new("bot-mem-load")
                    .xsmall()
                    .outline()
                    .label("Load memory")
                    .on_click(move |_, window, cx| {
                        (on_refresh)(bot_id.clone(), window, cx);
                    }),
            )
            .into_any_element();
    };

    let mut col = v_flex().gap_3();

    // SOUL.md drift warning banner
    if mem.soul_drift.is_some() {
        let on_accept = actions.on_resolve_soul_drift.clone();
        let on_restore = actions.on_resolve_soul_drift.clone();
        let bid_a = bot_id.clone();
        let bid_b = bot_id.clone();
        col = col.child(
            v_flex()
                .p_2p5()
                .rounded(px(6.0))
                .bg(warning.opacity(0.12))
                .border_1()
                .border_color(warning.opacity(0.35))
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(fg)
                        .child("SOUL.md changed on disk"),
                )
                .child(div().text_xs().text_color(muted).child(
                    "Choose whether to accept the external file edit or restore the saved persona.",
                ))
                .child(
                    h_flex()
                        .gap_1p5()
                        .child(
                            Button::new("bot-soul-accept-disk")
                                .xsmall()
                                .primary()
                                .label("Accept disk")
                                .on_click(move |_, window, cx| {
                                    (on_accept)(
                                        bid_a.clone(),
                                        BotSoulDriftResolution::ApplyDiskToDb,
                                        window,
                                        cx,
                                    );
                                }),
                        )
                        .child(
                            Button::new("bot-soul-restore-db")
                                .xsmall()
                                .outline()
                                .label("Restore DB")
                                .on_click(move |_, window, cx| {
                                    (on_restore)(
                                        bid_b.clone(),
                                        BotSoulDriftResolution::KeepDbAndOverwriteDisk,
                                        window,
                                        cx,
                                    );
                                }),
                        ),
                ),
        );
    }

    // Memory budget summary + home path
    col = col.child(
        v_flex()
            .p_2p5()
            .rounded(px(6.0))
            .bg(secondary.opacity(0.45))
            .border_1()
            .border_color(border)
            .gap_1()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(fg)
                            .child("MEMORY.md budget"),
                    )
                    .child(div().text_xs().text_color(muted).child(format!(
                        "{}/{} lines · {}/{} KiB",
                        mem.global_lines,
                        mem.global_max_lines,
                        mem.global_bytes / 1024,
                        mem.global_max_bytes / 1024
                    ))),
            )
            .child(
                div()
                    .text_xs()
                    .truncate()
                    .text_color(muted)
                    .child(format!("Home: {}", mem.home_dir)),
            ),
    );

    // Global MEMORY.md excerpt
    let excerpt = if mem.global_markdown.trim().is_empty() {
        "No durable memories recorded yet.".to_string()
    } else {
        mem.global_markdown
            .lines()
            .take(16)
            .collect::<Vec<_>>()
            .join("\n")
    };
    col = col.child(inspector_section(
        "MEMORY.md",
        div()
            .p_2()
            .rounded(px(6.0))
            .bg(secondary.opacity(0.35))
            .border_1()
            .border_color(border)
            .text_xs()
            .text_color(fg)
            .child(excerpt),
        muted,
    ));

    // Topic files
    if !mem.topic_files.is_empty() {
        let mut topics = v_flex().gap_1();
        for topic in &mem.topic_files {
            topics = topics.child(
                h_flex()
                    .justify_between()
                    .px_2()
                    .py_1()
                    .rounded(px(5.0))
                    .bg(secondary.opacity(0.35))
                    .child(div().text_xs().text_color(fg).child(topic.title.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(format!("{} lines", topic.lines)),
                    ),
            );
        }
        col = col.child(inspector_section("Topic notes", topics, muted));
    }

    // Recent journal with Undo
    let mut journal_col = v_flex().gap_1p5();
    if mem.recent_journal.is_empty() {
        journal_col = journal_col.child(
            div()
                .text_xs()
                .text_color(muted)
                .child("No memory updates yet."),
        );
    } else {
        for entry in mem.recent_journal.iter().take(6) {
            let on_undo = actions.on_undo_memory.clone();
            let bid = entry.bot_id.clone();
            let jid = entry.id.clone();
            journal_col = journal_col.child(
                h_flex()
                    .w_full()
                    .p_2()
                    .rounded(px(6.0))
                    .bg(secondary.opacity(0.35))
                    .border_1()
                    .border_color(border)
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
                                    .truncate()
                                    .text_color(fg)
                                    .child(entry.summary.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(entry.target_file.clone()),
                            ),
                    )
                    .when(!entry.undone, |row| {
                        row.child(
                            Button::new(SharedString::from(format!("bot-mem-undo-{}", entry.id)))
                                .xsmall()
                                .ghost()
                                .label("Undo")
                                .on_click(move |_, window, cx| {
                                    (on_undo)(bid.clone(), jid.clone(), window, cx);
                                }),
                        )
                    }),
            );
        }
    }
    col = col.child(inspector_section(
        "Recent memory journal",
        journal_col,
        muted,
    ));

    col.into_any_element()
}

fn render_automation_tab(
    status: &BotStatusSnapshot,
    actions: &BotInspectorActions,
    cx: &App,
) -> AnyElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let secondary = cx.theme().secondary;

    let bot = &status.bot;
    let look_enabled = bot.look_around.enabled;
    let bid = bot.id.clone();
    let on_toggle_look = actions.on_toggle_look_around.clone();

    let look_card = h_flex()
        .w_full()
        .p_2p5()
        .rounded(px(6.0))
        .bg(secondary.opacity(0.45))
        .border_1()
        .border_color(border)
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
                        .text_color(fg)
                        .child("Look around routine"),
                )
                .child(div().text_xs().text_color(muted).child(format!(
                    "Every {}m · silent when quiet",
                    bot.look_around.interval_minutes
                ))),
        )
        .child(
            Button::new("bot-look-around-toggle")
                .xsmall()
                .when(look_enabled, |b| b.primary())
                .when(!look_enabled, |b| b.outline())
                .label(if look_enabled { "Enabled" } else { "Disabled" })
                .on_click(move |_, window, cx| {
                    (on_toggle_look)(bid.clone(), !look_enabled, window, cx);
                }),
        );

    let config_card = v_flex()
        .p_2p5()
        .rounded(px(6.0))
        .bg(secondary.opacity(0.35))
        .border_1()
        .border_color(border)
        .gap_1()
        .child(kv_row(
            "Reply style",
            bot_reply_style_label(bot.reply_style),
            fg,
            muted,
        ))
        .child(kv_row(
            "Autonomy",
            bot_autonomy_label(bot.autonomy_preset),
            fg,
            muted,
        ))
        .child(kv_row(
            "Execution",
            bot_execution_policy_label(bot.execution_policy.clone()),
            fg,
            muted,
        ))
        .child(kv_row(
            "Projects",
            &format!("{} allowed", bot.allowed_project_ids.len()),
            fg,
            muted,
        ));

    let channels_card = v_flex()
        .p_2p5()
        .rounded(px(6.0))
        .bg(secondary.opacity(0.35))
        .border_1()
        .border_color(border)
        .gap_1()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(fg)
                .child("IM channel commands"),
        )
        .child(div().text_xs().text_color(muted).child(
            "Use /bots, /fresh, or /pause in any bound Telegram, Slack, Discord, or Feishu chat.",
        ));

    let home_card = v_flex()
        .p_2p5()
        .rounded(px(6.0))
        .bg(secondary.opacity(0.35))
        .border_1()
        .border_color(border)
        .gap_1()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(fg)
                .child("Always-on Home"),
        )
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(if status.is_headless_server {
                    format!(
                        "Connected to headless vibex-server ({}). Scheduled routines stay online 24/7.",
                        status.authority_host_label
                    )
                } else {
                    "Running on local Desktop Home. Deploy vibex-server on a VPS or Mac mini to keep Bots online when this laptop sleeps.".to_string()
                }),
        );

    v_flex()
        .gap_3()
        .child(inspector_section("Proactive routine", look_card, muted))
        .child(inspector_section("Behavior & policy", config_card, muted))
        .child(inspector_section("Channels", channels_card, muted))
        .child(inspector_section("Authority host", home_card, muted))
        .into_any_element()
}

fn inspector_section(title: &str, body: impl IntoElement, muted: gpui::Hsla) -> AnyElement {
    v_flex()
        .gap_1p5()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(muted)
                .child(title.to_string()),
        )
        .child(body)
        .into_any_element()
}

fn kv_row(key: &str, value: &str, fg: gpui::Hsla, muted: gpui::Hsla) -> AnyElement {
    h_flex()
        .w_full()
        .justify_between()
        .gap_2()
        .child(div().text_xs().text_color(muted).child(key.to_string()))
        .child(
            div()
                .text_xs()
                .truncate()
                .text_color(fg)
                .child(value.to_string()),
        )
        .into_any_element()
}
