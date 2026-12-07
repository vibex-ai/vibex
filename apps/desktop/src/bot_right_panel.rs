//! Three-tab Bot Inspector rendered in the desktop right rail when a Bot
//! session is active and the Bot inspector is open:
//! 1. `Activity` — Collapsible 24h `Today` digest, active worktree workers,
//!    filterable `Items` list with auto-collapsed `Stale (>5d)` bucket and
//!    inline detail drawer (`Snooze` / `Mark done` / `Dismiss`), `Up next`
//!    proactive suggestions, and pending check-backs.
//! 2. `Memory` — `SOUL.md` drift resolution, overnight `Tidy-up` summary
//!    banner with one-click whole-run `Undo`, 200-line / 24 KiB budget meter,
//!    global & topic memory preview, journal with one-click `Undo`, home folder.
//! 3. `Automation` — Quota-resume notice, `Look around` toggle,
//!    persona/autonomy/policy summary, IM `/bots` channel commands, always-on
//!    `vibex-server` Home guidance, and `.vibex-bot.tar.gz` bundle export.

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
    BotDreamReport, BotId, BotItem, BotItemFilter, BotItemId, BotItemStatus, BotMemorySnapshot,
    BotRoomRecord, BotSnoozePreset, BotSoulDriftResolution, BotStatusSnapshot, BotSuggestionStatus,
    BotTodayDigest, BotUpNextSuggestion, BotWait, BotWaitId, VibexSessionId, WorkspaceId,
    unix_timestamp_ms,
};
use vibex_desktop_model::{
    BotItemsPanelProjection, BotTidyUpBannerProjection, BotUpNextProjection,
};
use vibex_ui::{
    BOT_CARD_ACCENT_STRIPE_PX, bot_autonomy_label, bot_execution_policy_label,
    bot_item_filter_label, bot_reply_style_label,
};

use crate::bot_avatar::bot_accent_color;
use crate::bot_today::{
    format_quota_resume_caption, render_bot_today_card, render_smart_snooze_bar,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BotInspectorTab {
    #[default]
    Activity,
    Memory,
    Automation,
}

/// Phase 2 & Phase 3 state passed into the Bot Inspector right panel.
pub struct BotInspectorExtras<'a> {
    pub today_digest: Option<&'a BotTodayDigest>,
    pub today_collapsed: bool,
    pub items_filter: BotItemFilter,
    pub show_stale_items: bool,
    pub selected_item_detail_id: Option<&'a BotItemId>,
    pub suggestions: &'a [BotUpNextSuggestion],
    pub snooze_presets: &'a [BotSnoozePreset],
    pub export_notice: Option<&'a str>,
    pub rooms: &'a [BotRoomRecord],
    pub dream_report: Option<&'a BotDreamReport>,
}

impl Default for BotInspectorExtras<'_> {
    fn default() -> Self {
        Self {
            today_digest: None,
            today_collapsed: false,
            items_filter: BotItemFilter::All,
            show_stale_items: false,
            selected_item_detail_id: None,
            suggestions: &[],
            snooze_presets: &[],
            export_notice: None,
            rooms: &[],
            dream_report: None,
        }
    }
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
    pub on_toggle_today: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_select_items_filter: Rc<dyn Fn(BotItemFilter, &mut Window, &mut App)>,
    pub on_toggle_stale_items: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_select_item_detail: Rc<dyn Fn(Option<BotItemId>, &mut Window, &mut App)>,
    pub on_update_item_status: Rc<dyn Fn(BotId, BotItemId, BotItemStatus, &mut Window, &mut App)>,
    pub on_snooze_item_until: Rc<dyn Fn(BotId, BotItemId, i64, &mut Window, &mut App)>,
    pub on_update_suggestion: Rc<dyn Fn(BotId, String, BotSuggestionStatus, &mut Window, &mut App)>,
    pub on_export_bundle: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_run_dream: Rc<dyn Fn(BotId, bool, &mut Window, &mut App)>,
    pub on_create_room: Rc<dyn Fn(&mut Window, &mut App)>,
}

#[allow(clippy::too_many_arguments)]
pub fn render_bot_right_panel(
    status: &BotStatusSnapshot,
    memory: Option<&BotMemorySnapshot>,
    items: &[BotItem],
    waits: &[BotWait],
    active_tab: BotInspectorTab,
    extras: BotInspectorExtras<'_>,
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
        BotInspectorTab::Activity => {
            render_activity_tab(status, items, waits, &extras, &actions, cx)
        }
        BotInspectorTab::Memory => render_memory_tab(status, memory, &extras, &actions, cx),
        BotInspectorTab::Automation => render_automation_tab(status, &extras, &actions, cx),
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
    extras: &BotInspectorExtras<'_>,
    actions: &BotInspectorActions,
    cx: &App,
) -> AnyElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let secondary = cx.theme().secondary;
    let warning = cx.theme().warning;
    let success = cx.theme().success;
    let bot_accent = bot_accent_color(status.bot.avatar.tile_color);

    let mut root = v_flex().gap_3();

    // 1. Collapsible 24-hour Today digest
    if let Some(digest) = extras.today_digest {
        let on_open_worker = actions.on_open_worker_session.clone();
        let on_open_session: Rc<dyn Fn(VibexSessionId, &mut Window, &mut App)> =
            Rc::new(move |sid, window, cx| {
                (on_open_worker)(sid, None, window, cx);
            });
        root = root.child(render_bot_today_card(
            digest,
            extras.today_collapsed,
            actions.on_toggle_today.clone(),
            on_open_session,
            cx,
        ));
    }

    // 2. Active workers section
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
    root = root.child(inspector_section("Active workers", workers_col, muted));

    // 3. Filterable Items section with Stale (>5d) auto-collapse & inline detail drawer
    let now_ms = unix_timestamp_ms();
    let projection = BotItemsPanelProjection::build(
        items,
        extras.items_filter,
        extras.selected_item_detail_id,
        now_ms,
    );

    let mut filter_bar = h_flex().flex_wrap().items_center().gap_1();
    for filter in BotItemFilter::ALL {
        let selected = filter == extras.items_filter;
        let on_filter = actions.on_select_items_filter.clone();
        filter_bar = filter_bar.child(
            Button::new(SharedString::from(format!("bot-item-filter-{filter:?}")))
                .xsmall()
                .when(selected, |b| b.primary())
                .when(!selected, |b| b.ghost())
                .label(bot_item_filter_label(filter))
                .on_click(move |_, window, cx| (on_filter)(filter, window, cx)),
        );
    }

    let mut items_col = v_flex().gap_1p5().child(filter_bar);

    if let Some(selected_item) = projection.selected_item.as_ref() {
        items_col = items_col.child(render_item_detail_drawer(
            selected_item,
            extras.snooze_presets,
            actions,
            bot_accent,
            cx,
        ));
    }

    if projection.active_items.is_empty() && projection.stale_items.is_empty() {
        items_col = items_col.child(
            div()
                .text_xs()
                .text_color(muted)
                .child("No matching items."),
        );
    } else {
        for item in projection.active_items.iter().take(12) {
            items_col = items_col.child(render_item_row(
                item,
                extras.selected_item_detail_id == Some(&item.id),
                actions,
                bot_accent,
                warning,
                success,
                cx,
            ));
        }
        if !projection.stale_items.is_empty() {
            let stale_count = projection.stale_items.len();
            let on_toggle_stale = actions.on_toggle_stale_items.clone();
            let stale_label = if extras.show_stale_items {
                format!("Hide stale ({stale_count})")
            } else {
                format!("Show stale ({stale_count})")
            };
            items_col = items_col.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .pt_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("Untouched for more than 5 days"),
                    )
                    .child(
                        Button::new("bot-insp-toggle-stale")
                            .xsmall()
                            .ghost()
                            .label(stale_label)
                            .on_click(move |_, window, cx| (on_toggle_stale)(window, cx)),
                    ),
            );
            if extras.show_stale_items {
                for item in projection.stale_items.iter().take(12) {
                    items_col = items_col.child(render_item_row(
                        item,
                        extras.selected_item_detail_id == Some(&item.id),
                        actions,
                        bot_accent,
                        warning,
                        success,
                        cx,
                    ));
                }
            }
        }
    }
    root = root.child(inspector_section("Items", items_col, muted));

    // 4. Up next proactive suggestions (P2-T08)
    let up_next = BotUpNextProjection::build(extras.suggestions);
    if !up_next.listed.is_empty() {
        let mut sug_col = v_flex().gap_1p5();
        for suggestion in up_next.listed.iter().take(6) {
            let on_start = actions.on_update_suggestion.clone();
            let on_dismiss = actions.on_update_suggestion.clone();
            let bid_a = suggestion.bot_id.clone();
            let bid_b = suggestion.bot_id.clone();
            let sid_a = suggestion.id.clone();
            let sid_b = suggestion.id.clone();
            sug_col = sug_col.child(
                v_flex()
                    .w_full()
                    .p_2()
                    .rounded(px(6.0))
                    .bg(secondary.opacity(0.4))
                    .border_1()
                    .border_color(border)
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(fg)
                            .child(suggestion.title.clone()),
                    )
                    .when(!suggestion.detail.trim().is_empty(), |card| {
                        card.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(suggestion.detail.clone()),
                        )
                    })
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new(SharedString::from(format!(
                                    "bot-upnext-start-{}",
                                    suggestion.id
                                )))
                                .xsmall()
                                .primary()
                                .label("Start")
                                .on_click(
                                    move |_, window, cx| {
                                        (on_start)(
                                            bid_a.clone(),
                                            sid_a.clone(),
                                            BotSuggestionStatus::Started,
                                            window,
                                            cx,
                                        );
                                    },
                                ),
                            )
                            .child(
                                Button::new(SharedString::from(format!(
                                    "bot-upnext-dismiss-{}",
                                    suggestion.id
                                )))
                                .xsmall()
                                .ghost()
                                .label("Dismiss")
                                .on_click(
                                    move |_, window, cx| {
                                        (on_dismiss)(
                                            bid_b.clone(),
                                            sid_b.clone(),
                                            BotSuggestionStatus::Dismissed,
                                            window,
                                            cx,
                                        );
                                    },
                                ),
                            ),
                    ),
            );
        }
        root = root.child(inspector_section("Up next", sug_col, muted));
    }

    // 5. Pending waits section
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
    root = root.child(inspector_section("Pending check-backs", waits_col, muted));

    root.into_any_element()
}

fn render_item_row(
    item: &BotItem,
    selected: bool,
    actions: &BotInspectorActions,
    bot_accent: gpui::Hsla,
    warning: gpui::Hsla,
    success: gpui::Hsla,
    cx: &App,
) -> AnyElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let secondary = cx.theme().secondary;

    let on_select = actions.on_select_item_detail.clone();
    let on_dismiss = actions.on_dismiss_item.clone();
    let bid = item.bot_id.clone();
    let iid_detail = item.id.clone();
    let iid_dismiss = item.id.clone();
    let badge_color = match item.status {
        BotItemStatus::NeedsYou => warning,
        BotItemStatus::Working => bot_accent,
        BotItemStatus::Done => success,
        _ => muted,
    };

    h_flex()
        .w_full()
        .p_2()
        .rounded(px(6.0))
        .bg(if selected {
            bot_accent.opacity(0.12)
        } else {
            secondary.opacity(0.4)
        })
        .border_1()
        .border_color(if selected {
            bot_accent.opacity(0.45)
        } else {
            border
        })
        .items_center()
        .justify_between()
        .gap_1p5()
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
            h_flex()
                .flex_none()
                .items_center()
                .gap_1()
                .child(
                    Button::new(SharedString::from(format!(
                        "bot-insp-detail-{}",
                        item.id.as_str()
                    )))
                    .xsmall()
                    .outline()
                    .label(if selected { "Hide" } else { "Details" })
                    .on_click(move |_, window, cx| {
                        let next = if selected {
                            None
                        } else {
                            Some(iid_detail.clone())
                        };
                        (on_select)(next, window, cx);
                    }),
                )
                .when(
                    !matches!(item.status, BotItemStatus::Done | BotItemStatus::Canceled),
                    |row| {
                        row.child(
                            Button::new(SharedString::from(format!(
                                "bot-insp-dismiss-{}",
                                item.id.as_str()
                            )))
                            .xsmall()
                            .ghost()
                            .label("Dismiss")
                            .on_click(move |_, window, cx| {
                                (on_dismiss)(bid.clone(), iid_dismiss.clone(), window, cx);
                            }),
                        )
                    },
                ),
        )
        .into_any_element()
}

fn render_item_detail_drawer(
    item: &BotItem,
    snooze_presets: &[BotSnoozePreset],
    actions: &BotInspectorActions,
    bot_accent: gpui::Hsla,
    cx: &App,
) -> AnyElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let secondary = cx.theme().secondary;

    let on_close = actions.on_select_item_detail.clone();
    let on_done = actions.on_update_item_status.clone();
    let on_dismiss = actions.on_dismiss_item.clone();
    let bid_done = item.bot_id.clone();
    let iid_done = item.id.clone();
    let bid_dismiss = item.bot_id.clone();
    let iid_dismiss = item.id.clone();

    let mut drawer = v_flex()
        .w_full()
        .p_2p5()
        .rounded(px(7.0))
        .bg(secondary.opacity(0.6))
        .border_1()
        .border_color(bot_accent.opacity(0.4))
        .gap_2()
        .child(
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
                        .font_semibold()
                        .text_color(fg)
                        .child(format!("#{} {}", item.number, item.title)),
                )
                .child(
                    Button::new("bot-item-drawer-close")
                        .xsmall()
                        .ghost()
                        .label("Close")
                        .on_click(move |_, window, cx| (on_close)(None, window, cx)),
                ),
        );

    if let Some(summary) = item.summary.as_deref().filter(|s| !s.trim().is_empty()) {
        drawer = drawer.child(div().text_xs().text_color(muted).child(summary.to_string()));
    }

    if !item.linked_pr_refs.is_empty() {
        let prs = item
            .linked_pr_refs
            .iter()
            .map(|pr| format!("{}#{}", pr.repo, pr.number))
            .collect::<Vec<_>>()
            .join(", ");
        drawer = drawer.child(
            div()
                .text_xs()
                .text_color(muted)
                .child(format!("Linked PRs: {prs}")),
        );
    }

    if !item.linked_delegation_ids.is_empty() {
        drawer = drawer.child(div().text_xs().text_color(muted).child(format!(
            "Linked workers: {}",
            item.linked_delegation_ids.len()
        )));
    }

    if !matches!(item.status, BotItemStatus::Done | BotItemStatus::Canceled)
        && !snooze_presets.is_empty()
    {
        drawer = drawer.child(render_smart_snooze_bar(
            item.bot_id.clone(),
            item.id.clone(),
            snooze_presets,
            actions.on_snooze_item_until.clone(),
            cx,
        ));
    }

    let mut action_row = h_flex().items_center().gap_1p5();
    if item.status != BotItemStatus::Done {
        action_row = action_row.child(
            Button::new(SharedString::from(format!(
                "bot-item-drawer-done-{}",
                item.id.as_str()
            )))
            .xsmall()
            .primary()
            .label("Mark done")
            .on_click(move |_, window, cx| {
                (on_done)(
                    bid_done.clone(),
                    iid_done.clone(),
                    BotItemStatus::Done,
                    window,
                    cx,
                );
            }),
        );
    }
    if !matches!(item.status, BotItemStatus::Done | BotItemStatus::Canceled) {
        action_row = action_row.child(
            Button::new(SharedString::from(format!(
                "bot-item-drawer-dismiss-{}",
                item.id.as_str()
            )))
            .xsmall()
            .outline()
            .label("Dismiss")
            .on_click(move |_, window, cx| {
                (on_dismiss)(bid_dismiss.clone(), iid_dismiss.clone(), window, cx);
            }),
        );
    }
    drawer = drawer.child(action_row);

    drawer.into_any_element()
}

fn render_memory_tab(
    status: &BotStatusSnapshot,
    memory: Option<&BotMemorySnapshot>,
    extras: &BotInspectorExtras<'_>,
    actions: &BotInspectorActions,
    cx: &App,
) -> AnyElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let secondary = cx.theme().secondary;
    let warning = cx.theme().warning;
    let accent = cx.theme().accent;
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

    // Cross-session DREAM distillation card (P3-T02)
    {
        let on_scan = actions.on_run_dream.clone();
        let on_apply = actions.on_run_dream.clone();
        let bid_scan = bot_id.clone();
        let bid_apply = bot_id.clone();
        let mut dream_card = v_flex()
            .p_2p5()
            .rounded(px(6.0))
            .bg(secondary.opacity(0.4))
            .border_1()
            .border_color(border)
            .gap_1p5()
            .child(
                h_flex()
                    .w_full()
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
                                    .child("Cross-session DREAM"),
                            )
                            .child(div().text_xs().text_color(muted).child(
                                "Distills recurring human preferences across 2–20 sessions.",
                            )),
                    )
                    .child(
                        Button::new("bot-dream-scan")
                            .xsmall()
                            .outline()
                            .label("Scan DREAM")
                            .on_click(move |_, window, cx| {
                                (on_scan)(bid_scan.clone(), false, window, cx);
                            }),
                    ),
            );
        if let Some(report) = extras.dream_report {
            dream_card = dream_card.child(div().text_xs().text_color(muted).child(format!(
                "Scanned {} human sessions (excluded {} routines) · {} candidates · {} applied",
                report.scanned_session_count,
                report.excluded_non_human_count,
                report.candidates.len(),
                report.applied_count
            )));
            for cand in report.candidates.iter().take(4) {
                let pct = (cand.confidence * 100.0).round() as u32;
                let topic_label = cand.topic.as_deref().unwrap_or("global");
                let has_evidence = !cand.evidence_excerpt.trim().is_empty();
                let evidence = cand.evidence_excerpt.clone();
                dream_card = dream_card.child(
                    v_flex()
                        .px_2()
                        .py_1()
                        .rounded(px(5.0))
                        .bg(secondary.opacity(0.35))
                        .gap_0p5()
                        .child(
                            div()
                                .text_xs()
                                .text_color(fg)
                                .child(format!("[{topic_label} · {pct}%] {}", cand.fact)),
                        )
                        .when(has_evidence, |card| {
                            card.child(
                                div()
                                    .text_xs()
                                    .truncate()
                                    .text_color(muted)
                                    .child(format!("Evidence: \"{evidence}\"")),
                            )
                        }),
                );
            }
            if !report.candidates.is_empty() && report.applied_count == 0 {
                dream_card = dream_card.child(
                    Button::new("bot-dream-apply")
                        .xsmall()
                        .primary()
                        .label("Apply to memory")
                        .on_click(move |_, window, cx| {
                            (on_apply)(bid_apply.clone(), true, window, cx);
                        }),
                );
            }
        }
        col = col.child(dream_card);
    }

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

    // Overnight Tidy-up summary banner with 1-click whole-run Undo (P2-T07)
    if let Some(tidy) = BotTidyUpBannerProjection::latest_from_journal(&mem.recent_journal) {
        let on_undo = actions.on_undo_memory.clone();
        let bid_u = bot_id.clone();
        let jid_u = tidy.journal_id.clone();
        col = col.child(
            h_flex()
                .w_full()
                .p_2p5()
                .rounded(px(6.0))
                .bg(accent.opacity(0.1))
                .border_1()
                .border_color(accent.opacity(0.32))
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(fg)
                                .child("Overnight memory tidy-up"),
                        )
                        .child(div().text_xs().text_color(muted).child(format!(
                            "{} ({} archived)",
                            tidy.summary, tidy.archived_count
                        ))),
                )
                .when(tidy.can_undo, |row| {
                    row.child(
                        Button::new("bot-tidyup-undo")
                            .xsmall()
                            .outline()
                            .label("Undo")
                            .on_click(move |_, window, cx| {
                                (on_undo)(bid_u.clone(), jid_u.clone(), window, cx);
                            }),
                    )
                }),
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
    extras: &BotInspectorExtras<'_>,
    actions: &BotInspectorActions,
    cx: &App,
) -> AnyElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let secondary = cx.theme().secondary;
    let warning = cx.theme().warning;

    let bot = &status.bot;
    let look_enabled = bot.look_around.enabled;
    let bid_look = bot.id.clone();
    let bid_export = bot.id.clone();
    let on_toggle_look = actions.on_toggle_look_around.clone();
    let on_export = actions.on_export_bundle.clone();
    let on_create_room = actions.on_create_room.clone();

    let mut root = v_flex().gap_3();

    if let Some(resume_at) = status.quota_resume_at_ms {
        root = root.child(
            v_flex()
                .p_2p5()
                .rounded(px(6.0))
                .bg(warning.opacity(0.12))
                .border_1()
                .border_color(warning.opacity(0.35))
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(fg)
                        .child(format_quota_resume_caption(resume_at)),
                )
                .child(div().text_xs().text_color(muted).child(
                    "Bot routines and queued workers are paused until the provider quota window resets.",
                )),
        );
    }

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
                    (on_toggle_look)(bid_look.clone(), !look_enabled, window, cx);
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
            "Use /bots, /fresh, /pause, or /btw in any bound Telegram, Slack, Discord, or Feishu chat.",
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

    let bundle_card = v_flex()
        .p_2p5()
        .rounded(px(6.0))
        .bg(secondary.opacity(0.35))
        .border_1()
        .border_color(border)
        .gap_1p5()
        .child(
            h_flex()
                .w_full()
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
                                .child("Portable Bot bundle"),
                        )
                        .child(div().text_xs().text_color(muted).child(
                            "Exports persona, scrubbed memory, and avatar to .vibex-bot.tar.gz.",
                        )),
                )
                .child(
                    Button::new("bot-export-bundle")
                        .xsmall()
                        .outline()
                        .label("Export Bot")
                        .on_click(move |_, window, cx| {
                            (on_export)(bid_export.clone(), window, cx);
                        }),
                ),
        )
        .when_some(extras.export_notice, |card, notice| {
            card.child(div().text_xs().text_color(muted).child(notice.to_string()))
        });

    let mut rooms_card = v_flex()
        .p_2p5()
        .rounded(px(6.0))
        .bg(secondary.opacity(0.35))
        .border_1()
        .border_color(border)
        .gap_1p5()
        .child(
            h_flex()
                .w_full()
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
                                .child("Multi-Bot rooms"),
                        )
                        .child(div().text_xs().text_color(muted).child(
                            "Sticky routing, mention dedup, and single-entry @everyone funnel.",
                        )),
                )
                .child(
                    Button::new("bot-room-create")
                        .xsmall()
                        .outline()
                        .label("Create Room")
                        .on_click(move |_, window, cx| {
                            (on_create_room)(window, cx);
                        }),
                ),
        );

    if extras.rooms.is_empty() {
        rooms_card = rooms_card.child(
            div()
                .text_xs()
                .text_color(muted)
                .child("No collaboration rooms created yet."),
        );
    } else {
        for room in extras.rooms.iter().take(6) {
            let sticky_label = room
                .last_addressed_bot_id
                .as_ref()
                .map(|id| format!("sticky {}", id.as_str()))
                .unwrap_or_else(|| "no sticky target".to_string());
            rooms_card = rooms_card.child(
                h_flex()
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded(px(5.0))
                    .bg(secondary.opacity(0.35))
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
                            .child(room.title.clone()),
                    )
                    .child(div().text_xs().text_color(muted).child(format!(
                        "{} bots · {sticky_label}",
                        room.member_bot_ids.len()
                    ))),
            );
        }
    }

    root.child(inspector_section("Proactive routine", look_card, muted))
        .child(inspector_section("Behavior & policy", config_card, muted))
        .child(inspector_section("Bot Rooms", rooms_card, muted))
        .child(inspector_section("Channels", channels_card, muted))
        .child(inspector_section("Authority host", home_card, muted))
        .child(inspector_section("Migration", bundle_card, muted))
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
