//! Dedicated IM-first center chat stage for the Vibex Bot Space.
//!
//! Renders three clean, independent surfaces inside Bot mode:
//! 1. Direct Bot IM conversation (minimal centered header, Bot-color user
//!    bubbles, soft Bot reply bubbles with Markdown, centered time dividers,
//!    inline structured Bot timeline events such as `Created bot`, `Messaged`,
//!    `Message from`, and `Created routine`, clickable active coding worker
//!    chips, inline Needs-You & Offer cards, and a floating rounded pill
//!    composer).
//! 2. Multi-Bot Group Room conversation (clustered header avatar, per-Bot
//!    colored sender headers with bottom-left avatars, inline `@Bot` mention
//!    chips, quick-mention strip, and floating pill composer).
//! 3. Inline `To:` multi-Bot Group creation composer.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Entity, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    v_flex,
};
use vibex_core::{
    BotExpressionState, BotId, BotItemId, BotNeedsYouEntry, BotOfferCard, BotRoomMessage,
    BotRoomRecord, BotRoomSenderKind, BotSoulDriftResolution, BotStatusSnapshot,
    BotTimelineEventKind, BotTimelineEventPayload, ProjectId, TimelineItem, TimelinePayload,
    VibexSessionId,
};

use crate::bot_avatar::{
    bot_accent_color, bot_bubble_colors, render_bot_avatar_circle, render_bot_group_avatar,
};
use crate::locale::{text, text_filled};
use crate::markdown::TextView;

/// Draft state for the inline `To:` multi-Bot Group composer.
pub struct BotNewGroupDraft {
    pub selected_bot_ids: Vec<BotId>,
    pub search_input: Entity<InputState>,
    pub title_input: Entity<InputState>,
    pub creating: bool,
    pub error: Option<String>,
}

pub struct BotSpaceDirectChatProps<'a> {
    pub title_bar_height: f32,
    pub status: &'a BotStatusSnapshot,
    pub all_statuses: &'a [BotStatusSnapshot],
    pub timeline_items: &'a [TimelineItem],
    pub needs_you: &'a [BotNeedsYouEntry],
    pub offers: &'a [BotOfferCard],
    pub composer_input: &'a Entity<TextareaState>,
    pub is_pinned: bool,
    pub inspector_open: bool,
    pub is_sending: bool,
    pub has_soul_drift: bool,
    pub error_notice: Option<&'a str>,
}

#[derive(Clone)]
pub struct BotSpaceDirectChatActions {
    pub on_toggle_pin: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_toggle_inspector: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_send_message: Rc<dyn Fn(String, &mut Window, &mut App)>,
    pub on_fresh_chat: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_resume_bot: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_resolve_soul_drift: Rc<dyn Fn(BotSoulDriftResolution, &mut Window, &mut App)>,
    pub on_select_bot: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_open_details: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_open_worker_session: Rc<dyn Fn(VibexSessionId, &mut Window, &mut App)>,
    pub on_accept_offer: Rc<dyn Fn(String, Option<ProjectId>, &mut Window, &mut App)>,
    pub on_dismiss_item: Rc<dyn Fn(BotItemId, &mut Window, &mut App)>,
    pub on_copy_text: Rc<dyn Fn(String, &mut Window, &mut App)>,
}

pub struct BotSpaceRoomChatProps<'a> {
    pub title_bar_height: f32,
    pub room: &'a BotRoomRecord,
    pub messages: &'a [BotRoomMessage],
    pub all_statuses: &'a [BotStatusSnapshot],
    pub composer_input: &'a Entity<TextareaState>,
    pub is_pinned: bool,
    pub inspector_open: bool,
    pub is_sending: bool,
    pub error_notice: Option<&'a str>,
}

#[derive(Clone)]
pub struct BotSpaceRoomChatActions {
    pub on_toggle_pin: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_toggle_inspector: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_send_message: Rc<dyn Fn(String, &mut Window, &mut App)>,
    pub on_insert_mention: Rc<dyn Fn(String, &mut Window, &mut App)>,
    pub on_select_bot: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_copy_text: Rc<dyn Fn(String, &mut Window, &mut App)>,
}

#[derive(Clone)]
pub struct BotNewGroupActions {
    pub on_close: Rc<dyn Fn(&mut Window, &mut App)>,
    pub on_toggle_bot: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    pub on_create_group: Rc<dyn Fn(&mut Window, &mut App)>,
}

/// Renders the inline `To:` multi-Bot Group creation surface.
pub fn render_bot_new_group_composer(
    title_bar_height: f32,
    draft: &BotNewGroupDraft,
    all_statuses: &[BotStatusSnapshot],
    actions: BotNewGroupActions,
    cx: &App,
) -> AnyElement {
    let bg = cx.theme().background;
    let secondary = cx.theme().secondary;
    let border = cx.theme().border;
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let primary = cx.theme().primary;
    let danger = cx.theme().danger;

    let query = draft
        .search_input
        .read(cx)
        .value()
        .trim()
        .to_ascii_lowercase();
    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        all_statuses.iter().map(|s| (&s.bot.id, s)).collect();

    let on_close = actions.on_close.clone();
    let on_create = actions.on_create_group.clone();
    let can_create = !draft.selected_bot_ids.is_empty() && !draft.creating;

    let mut chips = h_flex().flex_wrap().items_center().gap_1p5();
    for bot_id in &draft.selected_bot_ids {
        if let Some(status) = status_by_id.get(bot_id) {
            let accent = bot_accent_color(status.bot.avatar.tile_color);
            let on_toggle = actions.on_toggle_bot.clone();
            let id_clone = bot_id.clone();
            chips = chips.child(
                h_flex()
                    .id(SharedString::from(format!(
                        "new-group-chip-{}",
                        bot_id.as_str()
                    )))
                    .items_center()
                    .gap_1()
                    .pl_1()
                    .pr_2()
                    .py(px(3.0))
                    .rounded_full()
                    .bg(accent.opacity(0.14))
                    .border_1()
                    .border_color(accent.opacity(0.32))
                    .cursor_pointer()
                    .on_click(move |_, window, cx| on_toggle(id_clone.clone(), window, cx))
                    .child(render_bot_avatar_circle(
                        &status.bot.avatar,
                        status.expression,
                        18.0,
                        cx,
                    ))
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(fg)
                            .child(status.bot.name.clone()),
                    )
                    .child(
                        Icon::new(IconName::Close)
                            .size(px(11.0))
                            .text_color(muted),
                    ),
            );
        }
    }

    let mut bot_rows = v_flex().gap_1();
    for status in all_statuses {
        let matches = query.is_empty()
            || status.bot.name.to_ascii_lowercase().contains(&query)
            || status.bot.description.to_ascii_lowercase().contains(&query);
        if !matches {
            continue;
        }
        let selected = draft.selected_bot_ids.contains(&status.bot.id);
        let on_toggle = actions.on_toggle_bot.clone();
        let id_clone = status.bot.id.clone();

        bot_rows = bot_rows.child(
            h_flex()
                .id(SharedString::from(format!(
                    "new-group-pick-{}",
                    status.bot.id.as_str()
                )))
                .w_full()
                .items_center()
                .gap_2p5()
                .px_3()
                .py_2()
                .rounded(px(12.0))
                .cursor_pointer()
                .when(selected, |el| el.bg(primary.opacity(0.08)))
                .hover(|s| s.bg(secondary.opacity(0.75)))
                .on_click(move |_, window, cx| on_toggle(id_clone.clone(), window, cx))
                .child(render_bot_avatar_circle(
                    &status.bot.avatar,
                    status.expression,
                    34.0,
                    cx,
                ))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .text_color(fg)
                                .truncate()
                                .child(status.bot.name.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .truncate()
                                .child(if status.bot.description.trim().is_empty() {
                                    text("Specialist Bot", "专属 Bot", "專屬 Bot").to_string()
                                } else {
                                    status.bot.description.clone()
                                }),
                        ),
                )
                .child(
                    div()
                        .size(px(20.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_1()
                        .border_color(if selected { primary } else { border })
                        .when(selected, |el| el.bg(primary))
                        .when(selected, |el| {
                            el.child(
                                Icon::new(IconName::Check)
                                    .size(px(12.0))
                                    .text_color(cx.theme().primary_foreground),
                            )
                        }),
                ),
        );
    }

    v_flex()
        .id("bot-space-new-group")
        .flex_1()
        .min_w_0()
        .h_full()
        .min_h_0()
        .bg(bg)
        .pt(px(title_bar_height))
        .child(
            // Centered header
            h_flex()
                .flex_none()
                .h(px(52.0))
                .px_4()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(border.opacity(0.65))
                .child(div().w(px(32.0)))
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(fg)
                        .child(text("New group chat", "新建群聊", "新建群聊")),
                )
                .child(
                    Button::new("bot-new-group-close")
                        .xsmall()
                        .ghost()
                        .compact()
                        .icon(IconName::Close)
                        .tooltip(text("Close", "关闭", "關閉"))
                        .on_click(move |_, window, cx| on_close(window, cx)),
                ),
        )
        .child(
            // `To:` chip + search bar
            v_flex()
                .flex_none()
                .w_full()
                .max_w(px(680.0))
                .mx_auto()
                .px_5()
                .pt_4()
                .pb_3()
                .gap_3()
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .rounded(px(14.0))
                        .bg(secondary.opacity(0.45))
                        .border_1()
                        .border_color(border.opacity(0.75))
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(muted)
                                .child(text("To:", "收件 Bot：", "收件 Bot：")),
                        )
                        .child(chips)
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(140.0))
                                .child(Input::new(&draft.search_input).appearance(false).small()),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&draft.title_input).small()),
                        )
                        .child(
                            Button::new("bot-new-group-create-btn")
                                .small()
                                .primary()
                                .disabled(!can_create)
                                .label(text("Create group", "创建群聊", "建立群聊"))
                                .on_click(move |_, window, cx| on_create(window, cx)),
                        ),
                )
                .when_some(draft.error.clone(), |el, err| {
                    el.child(div().text_xs().text_color(danger).child(err))
                }),
        )
        .child(
            // Scrollable picker list
            v_flex()
                .id("bot-new-group-picker-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .w_full()
                .max_w(px(680.0))
                .mx_auto()
                .px_5()
                .pb_6()
                .gap_2()
                .child(
                    div()
                        .px_1()
                        .text_xs()
                        .font_medium()
                        .text_color(muted)
                        .child(text("Add to group", "添加到群聊", "加入群聊")),
                )
                .child(bot_rows),
        )
        .into_any_element()
}

/// Renders the dedicated IM-first Direct Bot Chat column.
pub fn render_bot_space_direct_chat(
    props: BotSpaceDirectChatProps<'_>,
    actions: BotSpaceDirectChatActions,
    cx: &App,
) -> AnyElement {
    let bg = cx.theme().background;
    let secondary = cx.theme().secondary;
    let border = cx.theme().border;
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let warning = cx.theme().warning;
    let danger = cx.theme().danger;
    let success = cx.theme().success;
    let is_dark = cx.theme().is_dark();

    let bot = &props.status.bot;
    let (user_bubble_bg, user_bubble_fg) = bot_bubble_colors(bot.avatar.tile_color, is_dark);
    let accent = bot_accent_color(bot.avatar.tile_color);
    let is_working = matches!(props.status.expression, BotExpressionState::Working);

    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        props.all_statuses.iter().map(|s| (&s.bot.id, s)).collect();

    let on_toggle_pin = actions.on_toggle_pin.clone();
    let on_toggle_inspector = actions.on_toggle_inspector.clone();
    let on_resume = actions.on_resume_bot.clone();
    let on_fresh = actions.on_fresh_chat.clone();

    let mut root = v_flex()
        .id("bot-space-direct-chat")
        .flex_1()
        .min_w_0()
        .h_full()
        .min_h_0()
        .bg(bg)
        .pt(px(props.title_bar_height));

    // 1. Minimal Centered Header (Avatar + Name pill centered; Pin & Inspector toggle on right).
    root = root.child(
        h_flex()
            .flex_none()
            .h(px(52.0))
            .px_4()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(border.opacity(0.6))
            .child(div().w(px(64.0)))
            .child(
                h_flex()
                    .id("bot-direct-header-pill")
                    .items_center()
                    .gap_2()
                    .px_2p5()
                    .py_1()
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|s| s.bg(secondary.opacity(0.65)))
                    .on_click({
                        let on_toggle_inspector = on_toggle_inspector.clone();
                        move |_, window, cx| on_toggle_inspector(window, cx)
                    })
                    .child(
                        div()
                            .relative()
                            .child(render_bot_avatar_circle(
                                &bot.avatar,
                                props.status.expression,
                                28.0,
                                cx,
                            ))
                            .when(is_working, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .bottom_0()
                                        .right_0()
                                        .size(px(8.0))
                                        .rounded_full()
                                        .bg(success)
                                        .border_1()
                                        .border_color(bg),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(fg)
                            .child(bot.name.clone()),
                    )
                    .when(bot.paused, |el| {
                        el.child(
                            div()
                                .px_1p5()
                                .py(px(1.0))
                                .rounded_full()
                                .bg(warning.opacity(0.16))
                                .text_color(warning)
                                .text_size(px(10.0))
                                .child(text("Paused", "已暂停", "已暫停")),
                        )
                    }),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new("bot-chat-pin-toggle")
                            .xsmall()
                            .ghost()
                            .compact()
                            .icon(if props.is_pinned {
                                IconName::StarFill
                            } else {
                                IconName::Star
                            })
                            .tooltip(if props.is_pinned {
                                text("Unpin", "取消置顶", "取消置頂")
                            } else {
                                text("Pin to top", "置顶", "置頂")
                            })
                            .on_click(move |_, window, cx| on_toggle_pin(window, cx)),
                    )
                    .child(
                        Button::new("bot-chat-inspector-toggle")
                            .xsmall()
                            .ghost()
                            .compact()
                            .icon(IconName::PanelRightClose)
                            .tooltip(if props.inspector_open {
                                text("Hide details", "收起详情", "收起詳情")
                            } else {
                                text("Show details", "打开详情", "開啟詳情")
                            })
                            .on_click(move |_, window, cx| on_toggle_inspector(window, cx)),
                    ),
            ),
    );

    // Optional single-line notice ONLY when SOUL drift is detected.
    if props.has_soul_drift {
        let on_keep = actions.on_resolve_soul_drift.clone();
        let on_restore = actions.on_resolve_soul_drift.clone();
        root = root.child(
            h_flex()
                .flex_none()
                .items_center()
                .justify_center()
                .gap_3()
                .px_4()
                .py_1p5()
                .bg(warning.opacity(0.09))
                .border_b_1()
                .border_color(warning.opacity(0.22))
                .child(
                    div()
                        .text_xs()
                        .text_color(fg)
                        .child(text(
                            "SOUL.md was modified on disk.",
                            "SOUL.md 已在本地被修改。",
                            "SOUL.md 已在本地被修改。",
                        )),
                )
                .child(
                    Button::new("bot-drift-keep")
                        .xsmall()
                        .outline()
                        .label(text("Keep changes", "保留修改", "保留修改"))
                        .on_click(move |_, window, cx| {
                            on_keep(BotSoulDriftResolution::ApplyDiskToDb, window, cx)
                        }),
                )
                .child(
                    Button::new("bot-drift-restore")
                        .xsmall()
                        .ghost()
                        .label(text("Restore", "恢复", "恢復"))
                        .on_click(move |_, window, cx| {
                            on_restore(BotSoulDriftResolution::KeepDbAndOverwriteDisk, window, cx)
                        }),
                ),
        );
    }

    // 2. Scrollable IM Message Stream.
    let mut stream = v_flex()
        .id("bot-space-direct-stream")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .w_full()
        .px_6()
        .py_5();

    let mut column = v_flex()
        .w_full()
        .max_w(px(740.0))
        .mx_auto()
        .gap_3();

    // Render active coding worker chips cleanly inline at top when running.
    if !props.status.active_workers.is_empty() {
        let mut workers_row = h_flex().flex_wrap().items_center().justify_center().gap_2();
        for worker in &props.status.active_workers {
            let on_open_worker = actions.on_open_worker_session.clone();
            let sid = worker.child_session_id.clone();
            workers_row = workers_row.child(
                h_flex()
                    .id(SharedString::from(format!(
                        "bot-worker-chip-{}",
                        worker.delegation_id
                    )))
                    .items_center()
                    .gap_1p5()
                    .px_2p5()
                    .py_1()
                    .rounded_full()
                    .bg(secondary.opacity(0.75))
                    .border_1()
                    .border_color(border.opacity(0.8))
                    .when_some(sid, |el, session_id| {
                        el.cursor_pointer()
                            .hover(|s| s.bg(secondary))
                            .on_click(move |_, window, cx| {
                                on_open_worker(session_id.clone(), window, cx)
                            })
                    })
                    .child(div().size(px(6.0)).rounded_full().bg(success))
                    .child(
                        Icon::new(IconName::SquareTerminal)
                            .size(px(12.0))
                            .text_color(muted),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(fg)
                            .child(worker.title.clone()),
                    ),
            );
        }
        column = column.child(workers_row);
    }

    // Render timeline items as IM bubbles & inline structured Bot events.
    let mut rendered_messages = 0usize;
    let mut last_ts: Option<i64> = None;

    for (idx, item) in props.timeline_items.iter().enumerate() {
        let maybe_divider = match last_ts {
            None => true,
            Some(prev) => item.timestamp_ms.saturating_sub(prev) > 15 * 60 * 1_000,
        };

        match &item.payload {
            TimelinePayload::UserMessage(msg) => {
                if msg.text.trim().is_empty() && msg.attachments.is_empty() {
                    continue;
                }
                if maybe_divider {
                    column = column.child(render_time_divider(item.timestamp_ms, muted));
                }
                last_ts = Some(item.timestamp_ms);
                rendered_messages += 1;

                let mut bubble = v_flex()
                    .max_w(px(540.0))
                    .px_4()
                    .py_2p5()
                    .rounded(px(18.0))
                    .bg(user_bubble_bg)
                    .text_color(user_bubble_fg)
                    .gap_1p5();

                if !msg.text.trim().is_empty() {
                    bubble = bubble.child(
                        div()
                            .text_sm()
                            .whitespace_normal()
                            .child(msg.text.clone()),
                    );
                }
                if !msg.attachments.is_empty() {
                    let mut att_row = h_flex().flex_wrap().gap_1();
                    for att in &msg.attachments {
                        att_row = att_row.child(
                            h_flex()
                                .items_center()
                                .gap_1()
                                .px_2()
                                .py(px(2.0))
                                .rounded_full()
                                .bg(user_bubble_fg.opacity(0.14))
                                .child(
                                    Icon::new(IconName::File)
                                        .size(px(11.0))
                                        .text_color(user_bubble_fg),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(user_bubble_fg)
                                        .child(att.label.clone()),
                                ),
                        );
                    }
                    bubble = bubble.child(att_row);
                }

                column = column.child(h_flex().w_full().justify_end().child(bubble));
            }
            TimelinePayload::AgentMessage(msg) => {
                if msg.text.trim().is_empty() {
                    continue;
                }
                if maybe_divider {
                    column = column.child(render_time_divider(item.timestamp_ms, muted));
                }
                last_ts = Some(item.timestamp_ms);
                rendered_messages += 1;

                let copy_text = msg.text.clone();
                let on_copy = actions.on_copy_text.clone();
                let md_id = SharedString::from(format!("bot-md-{}-{}", item.sequence, idx));

                let bubble = v_flex()
                    .max_w(px(600.0))
                    .min_w(px(64.0))
                    .px_4()
                    .py_2p5()
                    .rounded(px(18.0))
                    .bg(secondary.opacity(if is_dark { 0.55 } else { 0.72 }))
                    .text_color(fg)
                    .gap_1()
                    .child(
                        div().w_full().min_w_0().text_sm().child(
                            TextView::markdown(md_id, msg.text.clone()).selectable(true),
                        ),
                    );

                let copy_btn = Button::new(SharedString::from(format!("bot-copy-{}", item.sequence)))
                    .xsmall()
                    .ghost()
                    .compact()
                    .icon(IconName::Copy)
                    .tooltip(text("Copy", "复制", "複製"))
                    .on_click(move |_, window, cx| on_copy(copy_text.clone(), window, cx));

                column = column.child(
                    h_flex()
                        .w_full()
                        .items_end()
                        .gap_2()
                        .child(bubble)
                        .child(copy_btn),
                );
            }
            TimelinePayload::SystemNotice(notice) => {
                if let Some(event) = BotTimelineEventPayload::try_parse_from_notice(
                    item.correlation_id.as_ref().map(|c| c.as_str()),
                    &notice.message,
                ) {
                    rendered_messages += 1;
                    column = column.child(render_inline_bot_event_pill(
                        &event,
                        &status_by_id,
                        actions.on_select_bot.clone(),
                        actions.on_open_details.clone(),
                        cx,
                    ));
                }
            }
            TimelinePayload::Error(err) => {
                rendered_messages += 1;
                column = column.child(
                    h_flex().w_full().justify_center().child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .px_3()
                            .py_1p5()
                            .rounded(px(12.0))
                            .bg(danger.opacity(0.10))
                            .border_1()
                            .border_color(danger.opacity(0.28))
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .size(px(13.0))
                                    .text_color(danger),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(danger)
                                    .child(err.message.clone()),
                            ),
                    ),
                );
            }
            _ => {}
        }
    }

    // Inline Needs-You decision cards.
    for entry in props
        .needs_you
        .iter()
        .filter(|e| e.bot_id == bot.id)
    {
        let item_id = entry.item_id.clone();
        let on_dismiss = actions.on_dismiss_item.clone();
        column = column.child(
            h_flex().w_full().justify_start().child(
                v_flex()
                    .w_full()
                    .max_w(px(520.0))
                    .p_3p5()
                    .rounded(px(16.0))
                    .bg(secondary.opacity(0.65))
                    .border_1()
                    .border_color(accent.opacity(0.35))
                    .gap_2()
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(fg)
                                    .child(entry.title.clone()),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded_full()
                                    .bg(accent.opacity(0.15))
                                    .text_color(accent)
                                    .text_size(px(10.0))
                                    .child(text("Needs you", "待确认", "待確認")),
                            ),
                    )
                    .when(!entry.detail.trim().is_empty(), |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .whitespace_normal()
                                .child(entry.detail.clone()),
                        )
                    })
                    .when_some(item_id, |el, iid| {
                        el.child(
                            h_flex().justify_end().child(
                                Button::new(SharedString::from(format!(
                                    "bot-needs-you-dismiss-{}",
                                    entry.id
                                )))
                                .xsmall()
                                .outline()
                                .label(text("Mark resolved", "标记已处理", "標記已處理"))
                                .on_click(move |_, window, cx| on_dismiss(iid.clone(), window, cx)),
                            ),
                        )
                    }),
            ),
        );
    }

    // Inline idempotent Offer cards (e.g., Authorize Repository).
    for offer in props.offers.iter().filter(|o| !o.accepted) {
        let offer_id = offer.offer_id.clone();
        let grant_project_id = offer
            .payload
            .get("projectId")
            .and_then(|v| v.as_str())
            .and_then(|s| ProjectId::parse(s).ok());
        let on_accept = actions.on_accept_offer.clone();
        column = column.child(
            h_flex().w_full().justify_start().child(
                h_flex()
                    .w_full()
                    .max_w(px(520.0))
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .p_3()
                    .rounded(px(16.0))
                    .bg(secondary.opacity(0.55))
                    .border_1()
                    .border_color(border.opacity(0.8))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .text_color(fg)
                                    .child(offer.title.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .whitespace_normal()
                                    .child(offer.description.clone()),
                            ),
                    )
                    .child(
                        Button::new(SharedString::from(format!("bot-offer-{}", offer.offer_id)))
                            .xsmall()
                            .primary()
                            .label(offer.action_label.clone())
                            .on_click(move |_, window, cx| {
                                on_accept(offer_id.clone(), grant_project_id.clone(), window, cx)
                            }),
                    ),
            ),
        );
    }

    // Subtle thinking bubble when Bot is actively generating.
    if is_working || props.is_sending {
        column = column.child(
            h_flex().w_full().justify_start().child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .px_3p5()
                    .py_2()
                    .rounded(px(18.0))
                    .bg(secondary.opacity(0.6))
                    .child(
                        Icon::new(IconName::Loader)
                            .size(px(13.0))
                            .text_color(accent),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(text("Thinking", "正在思考", "正在思考")),
                    ),
            ),
        );
    }

    // Friendly empty state with centered mascot + quick starter prompts.
    if rendered_messages == 0 && !is_working && !props.is_sending {
        let starters = [
            text(
                "Create a daily morning briefing routine at 09:00",
                "帮我创建一个每天早上 9 点的日报例程",
                "幫我建立一個每天早上 9 點的日報例程",
            ),
            text(
                "Create a specialist Bot to manage my tasks and notes",
                "创建一个专门帮我整理任务和笔记的子 Bot",
                "建立一個專門幫我整理任務和筆記的子 Bot",
            ),
            text(
                "What can you help me automate on this machine?",
                "在这台电脑上你能帮我自动化处理哪些事情？",
                "在這台電腦上你能幫我自動化處理哪些事情？",
            ),
        ];

        let mut starter_col = v_flex().w_full().max_w(px(460.0)).gap_2().pt_3();
        for (idx, prompt) in starters.iter().enumerate() {
            let prompt_str = prompt.to_string();
            let on_send = actions.on_send_message.clone();
            starter_col = starter_col.child(
                h_flex()
                    .id(SharedString::from(format!("bot-starter-{idx}")))
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_3p5()
                    .py_2p5()
                    .rounded(px(14.0))
                    .bg(secondary.opacity(0.45))
                    .border_1()
                    .border_color(border.opacity(0.75))
                    .cursor_pointer()
                    .hover(|s| s.bg(secondary.opacity(0.85)))
                    .on_click(move |_, window, cx| on_send(prompt_str.clone(), window, cx))
                    .child(
                        div()
                            .text_xs()
                            .text_color(fg)
                            .child(prompt.to_string()),
                    )
                    .child(
                        Icon::new(IconName::ArrowUp)
                            .size(px(12.0))
                            .text_color(muted),
                    ),
            );
        }

        column = column.child(
            v_flex()
                .w_full()
                .items_center()
                .justify_center()
                .py_12()
                .gap_2p5()
                .child(render_bot_avatar_circle(
                    &bot.avatar,
                    props.status.expression,
                    68.0,
                    cx,
                ))
                .child(
                    div()
                        .text_lg()
                        .font_semibold()
                        .text_color(fg)
                        .child(bot.name.clone()),
                )
                .when(!bot.description.trim().is_empty(), |el| {
                    el.child(
                        div()
                            .max_w(px(420.0))
                            .text_center()
                            .text_xs()
                            .text_color(muted)
                            .whitespace_normal()
                            .child(bot.description.clone()),
                    )
                })
                .child(starter_col),
        );
    }

    stream = stream.child(column);
    root = root.child(stream);

    // 3. Floating Rounded Pill Composer.
    let draft_text = props.composer_input.read(cx).value().to_string();
    let can_send = !draft_text.trim().is_empty() && !props.is_sending;
    let on_send_btn = actions.on_send_message.clone();

    let mut composer_wrap = v_flex()
        .flex_none()
        .w_full()
        .max_w(px(740.0))
        .mx_auto()
        .px_6()
        .pb_5()
        .pt_2()
        .gap_1p5();

    if let Some(err) = props.error_notice {
        composer_wrap = composer_wrap.child(
            div()
                .px_3()
                .text_xs()
                .text_color(danger)
                .child(err.to_string()),
        );
    }

    let pill = if bot.paused {
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .px_4()
            .py_2p5()
            .rounded(px(24.0))
            .bg(secondary.opacity(0.65))
            .border_1()
            .border_color(border.opacity(0.85))
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(text_filled(
                        "{name} is paused. Resume to continue chatting.",
                        "{name} 已暂停，恢复后即可继续对话。",
                        "{name} 已暫停，恢復後即可繼續對話。",
                        &[("name", bot.name.clone())],
                    )),
            )
            .child(
                Button::new("bot-composer-resume")
                    .small()
                    .primary()
                    .icon(IconName::Play)
                    .label(text("Resume", "恢复", "恢復"))
                    .on_click(move |_, window, cx| on_resume(window, cx)),
            )
    } else {
        h_flex()
            .w_full()
            .items_end()
            .gap_2()
            .pl_3()
            .pr_2()
            .py_1p5()
            .rounded(px(24.0))
            .bg(secondary.opacity(if is_dark { 0.45 } else { 0.55 }))
            .border_1()
            .border_color(border.opacity(0.85))
            .child(
                Button::new("bot-composer-fresh-chat")
                    .xsmall()
                    .ghost()
                    .compact()
                    .icon(IconName::Plus)
                    .tooltip(text("Start fresh chat", "开启新对话", "開啟新對話"))
                    .on_click(move |_, window, cx| on_fresh(window, cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .py_0p5()
                    .child(Textarea::new(props.composer_input).appearance(false)),
            )
            .child(
                div()
                    .id("bot-composer-send-pill")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(32.0))
                    .rounded_full()
                    .bg(if can_send {
                        user_bubble_bg
                    } else {
                        border.opacity(0.55)
                    })
                    .when(can_send, |el| {
                        let send_text = draft_text.clone();
                        el.cursor_pointer()
                            .hover(|s| s.opacity(0.9))
                            .on_click(move |_, window, cx| {
                                on_send_btn(send_text.clone(), window, cx)
                            })
                    })
                    .child(
                        Icon::new(IconName::ArrowUp)
                            .size(px(15.0))
                            .text_color(if can_send { user_bubble_fg } else { muted }),
                    ),
            )
    };

    composer_wrap = composer_wrap.child(pill);
    root.child(composer_wrap).into_any_element()
}

/// Renders the dedicated Multi-Bot Group Room Chat column.
pub fn render_bot_space_room_chat(
    props: BotSpaceRoomChatProps<'_>,
    actions: BotSpaceRoomChatActions,
    cx: &App,
) -> AnyElement {
    let bg = cx.theme().background;
    let secondary = cx.theme().secondary;
    let border = cx.theme().border;
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let danger = cx.theme().danger;
    let is_dark = cx.theme().is_dark();

    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        props.all_statuses.iter().map(|s| (&s.bot.id, s)).collect();

    let member_statuses: Vec<&BotStatusSnapshot> = props
        .room
        .member_bot_ids
        .iter()
        .filter_map(|id| status_by_id.get(id).copied())
        .collect();
    let member_avatars: Vec<(vibex_core::BotAvatar, BotExpressionState)> = member_statuses
        .iter()
        .map(|s| (s.bot.avatar.clone(), s.expression))
        .collect();

    let lead_color = status_by_id
        .get(&props.room.lead_bot_id)
        .map(|s| s.bot.avatar.tile_color)
        .unwrap_or(vibex_core::BotAvatarColor::Indigo);
    let (user_bubble_bg, user_bubble_fg) = bot_bubble_colors(lead_color, is_dark);

    let on_toggle_pin = actions.on_toggle_pin.clone();
    let on_toggle_inspector = actions.on_toggle_inspector.clone();

    let mut root = v_flex()
        .id("bot-space-room-chat")
        .flex_1()
        .min_w_0()
        .h_full()
        .min_h_0()
        .bg(bg)
        .pt(px(props.title_bar_height));

    // 1. Minimal Centered Group Header.
    let member_count = props.room.member_bot_ids.len().to_string();
    root = root.child(
        h_flex()
            .flex_none()
            .h(px(52.0))
            .px_4()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(border.opacity(0.6))
            .child(div().w(px(64.0)))
            .child(
                h_flex()
                    .id("bot-room-header-pill")
                    .items_center()
                    .gap_2()
                    .px_2p5()
                    .py_1()
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|s| s.bg(secondary.opacity(0.65)))
                    .on_click({
                        let on_toggle_inspector = on_toggle_inspector.clone();
                        move |_, window, cx| on_toggle_inspector(window, cx)
                    })
                    .child(render_bot_group_avatar(&member_avatars, 28.0, cx))
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(fg)
                            .child(props.room.title.clone()),
                    )
                    .child(
                        div()
                            .px_1p5()
                            .py(px(1.0))
                            .rounded_full()
                            .bg(secondary)
                            .text_xs()
                            .text_color(muted)
                            .child(member_count),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new("bot-room-pin-toggle")
                            .xsmall()
                            .ghost()
                            .compact()
                            .icon(if props.is_pinned {
                                IconName::StarFill
                            } else {
                                IconName::Star
                            })
                            .tooltip(if props.is_pinned {
                                text("Unpin", "取消置顶", "取消置頂")
                            } else {
                                text("Pin to top", "置顶", "置頂")
                            })
                            .on_click(move |_, window, cx| on_toggle_pin(window, cx)),
                    )
                    .child(
                        Button::new("bot-room-inspector-toggle")
                            .xsmall()
                            .ghost()
                            .compact()
                            .icon(IconName::PanelRightClose)
                            .tooltip(if props.inspector_open {
                                text("Hide details", "收起详情", "收起詳情")
                            } else {
                                text("Show details", "打开详情", "開啟詳情")
                            })
                            .on_click(move |_, window, cx| on_toggle_inspector(window, cx)),
                    ),
            ),
    );

    // 2. Scrollable Multi-Bot Group Message Stream.
    let mut column = v_flex()
        .w_full()
        .max_w(px(740.0))
        .mx_auto()
        .gap_3();

    let mut last_ts: Option<i64> = None;
    for (idx, msg) in props.messages.iter().enumerate() {
        let show_divider = match last_ts {
            None => true,
            Some(prev) => msg.created_at_ms.saturating_sub(prev) > 15 * 60 * 1_000,
        };
        if show_divider {
            column = column.child(render_time_divider(msg.created_at_ms, muted));
        }
        last_ts = Some(msg.created_at_ms);

        match msg.sender_kind {
            BotRoomSenderKind::User => {
                // Highlight `@BotName` mentions cleanly if present.
                let mut routed_chips = h_flex().flex_wrap().gap_1().justify_end();
                for target_id in &msg.routed_bot_ids {
                    if let Some(s) = status_by_id.get(target_id) {
                        let on_select = actions.on_select_bot.clone();
                        let tid = target_id.clone();
                        routed_chips = routed_chips.child(
                            h_flex()
                                .id(SharedString::from(format!(
                                    "room-msg-chip-{}-{}",
                                    msg.id,
                                    tid.as_str()
                                )))
                                .items_center()
                                .gap_1()
                                .pl_1()
                                .pr_1p5()
                                .py(px(1.0))
                                .rounded_full()
                                .bg(user_bubble_fg.opacity(0.16))
                                .cursor_pointer()
                                .on_click(move |_, window, cx| {
                                    on_select(tid.clone(), window, cx)
                                })
                                .child(render_bot_avatar_circle(
                                    &s.bot.avatar,
                                    s.expression,
                                    14.0,
                                    cx,
                                ))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(user_bubble_fg)
                                        .child(format!("@{}", s.bot.name)),
                                ),
                        );
                    }
                }

                column = column.child(
                    h_flex().w_full().justify_end().child(
                        v_flex()
                            .max_w(px(540.0))
                            .px_4()
                            .py_2p5()
                            .rounded(px(18.0))
                            .bg(user_bubble_bg)
                            .text_color(user_bubble_fg)
                            .gap_1p5()
                            .when(!msg.routed_bot_ids.is_empty(), |el| el.child(routed_chips))
                            .child(
                                div()
                                    .text_sm()
                                    .whitespace_normal()
                                    .child(msg.text.clone()),
                            ),
                    ),
                );
            }
            BotRoomSenderKind::Bot => {
                let sender_status = msg
                    .sender_bot_id
                    .as_ref()
                    .and_then(|id| status_by_id.get(id).copied());
                let name_color = sender_status
                    .map(|s| bot_accent_color(s.bot.avatar.tile_color))
                    .unwrap_or(cx.theme().primary);
                let avatar_el = sender_status.map(|s| {
                    render_bot_avatar_circle(&s.bot.avatar, s.expression, 24.0, cx)
                });
                let copy_text = msg.text.clone();
                let on_copy = actions.on_copy_text.clone();
                let md_id = SharedString::from(format!("room-md-{}-{idx}", msg.id));

                column = column.child(
                    h_flex()
                        .w_full()
                        .items_end()
                        .gap_2()
                        .when_some(avatar_el, |el, avatar| {
                            let on_select = actions.on_select_bot.clone();
                            let bid = msg.sender_bot_id.clone();
                            el.child(
                                div()
                                    .id(SharedString::from(format!("room-bot-av-{}", msg.id)))
                                    .flex_none()
                                    .cursor_pointer()
                                    .on_click(move |_, window, cx| {
                                        if let Some(id) = bid.clone() {
                                            on_select(id, window, cx);
                                        }
                                    })
                                    .child(avatar),
                            )
                        })
                        .child(
                            v_flex()
                                .max_w(px(580.0))
                                .gap_1()
                                .child(
                                    div()
                                        .pl_2()
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(name_color)
                                        .child(msg.sender_label.clone()),
                                )
                                .child(
                                    v_flex()
                                        .px_4()
                                        .py_2p5()
                                        .rounded(px(18.0))
                                        .bg(secondary.opacity(if is_dark { 0.55 } else { 0.72 }))
                                        .text_color(fg)
                                        .child(
                                            div().w_full().min_w_0().text_sm().child(
                                                TextView::markdown(md_id, msg.text.clone())
                                                    .selectable(true),
                                            ),
                                        ),
                                ),
                        )
                        .child(
                            Button::new(SharedString::from(format!("room-copy-{}", msg.id)))
                                .xsmall()
                                .ghost()
                                .compact()
                                .icon(IconName::Copy)
                                .tooltip(text("Copy", "复制", "複製"))
                                .on_click(move |_, window, cx| {
                                    on_copy(copy_text.clone(), window, cx)
                                }),
                        ),
                );
            }
            BotRoomSenderKind::System => {
                column = column.child(
                    h_flex().w_full().justify_center().child(
                        div()
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .bg(secondary.opacity(0.6))
                            .text_xs()
                            .text_color(muted)
                            .child(msg.text.clone()),
                    ),
                );
            }
        }
    }

    if props.messages.is_empty() {
        column = column.child(
            v_flex()
                .w_full()
                .items_center()
                .justify_center()
                .py_12()
                .gap_2p5()
                .child(render_bot_group_avatar(&member_avatars, 68.0, cx))
                .child(
                    div()
                        .text_lg()
                        .font_semibold()
                        .text_color(fg)
                        .child(props.room.title.clone()),
                )
                .child(
                    div()
                        .max_w(px(420.0))
                        .text_center()
                        .text_xs()
                        .text_color(muted)
                        .whitespace_normal()
                        .child(text(
                            "Mention any Bot with @Name to address them directly, or send a message to continue with the lead Bot.",
                            "使用 @Bot名 可直接指定某位成员回复，或直接发送消息由主负责 Bot 响应。",
                            "使用 @Bot名 可直接指定某位成員回覆，或直接發送訊息由主負責 Bot 回應。",
                        )),
                ),
        );
    }

    root = root.child(
        v_flex()
            .id("bot-space-room-stream")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .w_full()
            .px_6()
            .py_5()
            .child(column),
    );

    // 3. Quick @mention strip + Floating Rounded Pill Composer.
    let mut mention_bar = h_flex().flex_wrap().items_center().gap_1p5().px_1();
    for s in &member_statuses {
        let accent = bot_accent_color(s.bot.avatar.tile_color);
        let on_mention = actions.on_insert_mention.clone();
        let mention_token = format!("@{} ", s.bot.slug);
        mention_bar = mention_bar.child(
            h_flex()
                .id(SharedString::from(format!(
                    "room-quick-mention-{}",
                    s.bot.id.as_str()
                )))
                .items_center()
                .gap_1()
                .pl_1()
                .pr_2()
                .py(px(2.0))
                .rounded_full()
                .bg(accent.opacity(0.11))
                .border_1()
                .border_color(accent.opacity(0.24))
                .cursor_pointer()
                .hover(|st| st.bg(accent.opacity(0.2)))
                .on_click(move |_, window, cx| on_mention(mention_token.clone(), window, cx))
                .child(render_bot_avatar_circle(&s.bot.avatar, s.expression, 16.0, cx))
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(fg)
                        .child(format!("@{}", s.bot.name)),
                ),
        );
    }
    if member_statuses.len() > 1 {
        let on_mention = actions.on_insert_mention.clone();
        mention_bar = mention_bar.child(
            h_flex()
                .id("room-quick-mention-everyone")
                .items_center()
                .px_2()
                .py(px(2.0))
                .rounded_full()
                .bg(secondary.opacity(0.75))
                .border_1()
                .border_color(border.opacity(0.7))
                .cursor_pointer()
                .hover(|st| st.bg(secondary))
                .on_click(move |_, window, cx| on_mention("@everyone ".to_string(), window, cx))
                .child(div().text_xs().text_color(muted).child("@everyone")),
        );
    }

    let draft_text = props.composer_input.read(cx).value().to_string();
    let can_send = !draft_text.trim().is_empty() && !props.is_sending;
    let on_send_btn = actions.on_send_message.clone();

    let mut composer_wrap = v_flex()
        .flex_none()
        .w_full()
        .max_w(px(740.0))
        .mx_auto()
        .px_6()
        .pb_5()
        .pt_2()
        .gap_2()
        .child(mention_bar);

    if let Some(err) = props.error_notice {
        composer_wrap = composer_wrap.child(
            div()
                .px_3()
                .text_xs()
                .text_color(danger)
                .child(err.to_string()),
        );
    }

    composer_wrap = composer_wrap.child(
        h_flex()
            .w_full()
            .items_end()
            .gap_2()
            .pl_4()
            .pr_2()
            .py_1p5()
            .rounded(px(24.0))
            .bg(secondary.opacity(if is_dark { 0.45 } else { 0.55 }))
            .border_1()
            .border_color(border.opacity(0.85))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .py_0p5()
                    .child(Textarea::new(props.composer_input).appearance(false)),
            )
            .child(
                div()
                    .id("bot-room-send-pill")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(32.0))
                    .rounded_full()
                    .bg(if can_send {
                        user_bubble_bg
                    } else {
                        border.opacity(0.55)
                    })
                    .when(can_send, |el| {
                        let send_text = draft_text.clone();
                        el.cursor_pointer()
                            .hover(|s| s.opacity(0.9))
                            .on_click(move |_, window, cx| {
                                on_send_btn(send_text.clone(), window, cx)
                            })
                    })
                    .child(
                        Icon::new(IconName::ArrowUp)
                            .size(px(15.0))
                            .text_color(if can_send { user_bubble_fg } else { muted }),
                    ),
            ),
    );

    root.child(composer_wrap).into_any_element()
}

fn render_inline_bot_event_pill(
    event: &BotTimelineEventPayload,
    status_by_id: &HashMap<&BotId, &BotStatusSnapshot>,
    on_select_bot: Rc<dyn Fn(BotId, &mut Window, &mut App)>,
    on_open_details: Rc<dyn Fn(&mut Window, &mut App)>,
    cx: &App,
) -> AnyElement {
    let secondary = cx.theme().secondary;
    let border = cx.theme().border;
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;

    let bot_status = event
        .bot_id
        .as_ref()
        .and_then(|id| status_by_id.get(id).copied());

    let (prefix_label, icon_opt) = match event.kind {
        BotTimelineEventKind::CreatedBot => (
            text("Created bot", "创建了 Bot", "建立了 Bot"),
            None,
        ),
        BotTimelineEventKind::MessagedBot => (
            text("Messaged", "已通知", "已通知"),
            None,
        ),
        BotTimelineEventKind::MessageFromBot => (
            text("Message from", "收到来自", "收到來自"),
            None,
        ),
        BotTimelineEventKind::CreatedRoutine => (
            text("Created routine", "创建了例程", "建立了例程"),
            Some(IconName::RefreshCw),
        ),
        BotTimelineEventKind::RunningRoutine => (
            text("Running routine", "正在执行例程", "正在執行例程"),
            Some(IconName::RefreshCw),
        ),
    };

    let target_label = match event.kind {
        BotTimelineEventKind::CreatedRoutine | BotTimelineEventKind::RunningRoutine => event
            .title
            .clone()
            .unwrap_or_else(|| text("Routine", "例程", "例程").to_string()),
        _ => event
            .bot_name
            .clone()
            .or_else(|| bot_status.map(|s| s.bot.name.clone()))
            .unwrap_or_else(|| "Bot".to_string()),
    };

    let is_routine = matches!(
        event.kind,
        BotTimelineEventKind::CreatedRoutine | BotTimelineEventKind::RunningRoutine
    );
    let target_bot_id = event.bot_id.clone();

    let mut pill = h_flex()
        .id(SharedString::from(format!(
            "bot-event-pill-{:?}-{}",
            event.kind, target_label
        )))
        .items_center()
        .gap_1p5()
        .px_3()
        .py_1()
        .rounded_full()
        .bg(secondary.opacity(0.55))
        .border_1()
        .border_color(border.opacity(0.75))
        .cursor_pointer()
        .hover(|s| s.bg(secondary.opacity(0.9)))
        .on_click(move |_, window, cx| {
            if is_routine {
                on_open_details(window, cx);
            } else if let Some(bid) = target_bot_id.clone() {
                on_select_bot(bid, window, cx);
            }
        })
        .when_some(icon_opt, |el, icon| {
            el.child(Icon::new(icon).size(px(12.0)).text_color(muted))
        })
        .child(div().text_xs().text_color(muted).child(prefix_label));

    if !is_routine
        && let Some(status) = bot_status
    {
        pill = pill.child(render_bot_avatar_circle(
            &status.bot.avatar,
            status.expression,
            18.0,
            cx,
        ));
    }

    pill = pill.child(
        div()
            .text_xs()
            .font_medium()
            .text_color(fg)
            .child(target_label),
    );

    if let Some(detail) = event.detail.as_deref().filter(|s| !s.trim().is_empty()) {
        let short: String = detail.chars().take(54).collect();
        pill = pill.child(
            div()
                .text_xs()
                .text_color(muted)
                .child(format!("· {short}")),
        );
    }

    h_flex().w_full().justify_center().py_0p5().child(pill).into_any_element()
}

fn render_time_divider(timestamp_ms: i64, muted: gpui::Hsla) -> AnyElement {
    let label = format_short_time(timestamp_ms);
    h_flex()
        .w_full()
        .justify_center()
        .py_1()
        .child(
            div()
                .text_size(px(11.0))
                .text_color(muted.opacity(0.78))
                .child(label),
        )
        .into_any_element()
}

fn format_short_time(timestamp_ms: i64) -> String {
    let secs = timestamp_ms.div_euclid(1_000);
    let day_secs = secs.rem_euclid(86_400);
    let hour = day_secs / 3_600;
    let minute = (day_secs % 3_600) / 60;
    format!("{hour:02}:{minute:02} UTC")
}
