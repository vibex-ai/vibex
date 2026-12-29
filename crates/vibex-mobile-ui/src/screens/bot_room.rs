//! Mobile Multi-Bot Group Chat (Bot Room) screen, stacked group avatar helper,
//! `@Bot` mention routing composer, and native Room Settings & Members sheet.

use std::rc::Rc;

use nsh_base::button;
use nsh_core::{TouchEvent, TouchPhase, element::ScrollEvent, prelude::*};

use crate::{
    copy,
    screens::{
        bot_chat::{BotAvatarRenderer, format_short_relative_time, render_bot_avatar},
        session::pager,
    },
    theme,
    ui::{
        action, compose, field, markdown,
        sheet::{bottom_sheet, sheet_body, sheet_card, sheet_header},
        surface,
    },
};

/// Callback invoked when renaming a Bot group room (`room_id, new_title`).
pub type BotRoomRenameCallback = Rc<dyn Fn(&str, &str)>;
/// Callback invoked when updating a Bot group room's reply routing mode (`room_id, mode`).
pub type BotRoomReplyModeCallback = Rc<dyn Fn(&str, BotRoomReplyModeView)>;
/// Callback invoked when updating a room member (`room_id, bot_id`).
pub type BotRoomMemberCallback = Rc<dyn Fn(&str, &str)>;
/// Callback invoked when sending a user message in a Bot group room (`room_id, text`).
pub type BotRoomSendCallback = Rc<dyn Fn(&str, &str)>;
/// Callback invoked when long-pressing a group room row in the sidebar (`row, anchor_y`).
pub type BotRoomSidebarLongPressCallback = Rc<dyn Fn(&BotRoomSidebarRowView, f32)>;

/// Controls which Bot members wake on unaddressed messages in a group room,
/// mirrored from `vibex_core::BotRoomReplyMode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BotRoomReplyModeView {
    #[default]
    DefaultBot,
    All,
    MentionsOnly,
}

impl BotRoomReplyModeView {
    pub fn label(self) -> &'static str {
        match self {
            Self::DefaultBot => copy::text("Default Bot", "智能主控", "智慧主控"),
            Self::All => copy::text("All Bots", "全员响应", "全員回應"),
            Self::MentionsOnly => copy::text("Mentions only", "仅 @ 触发", "僅 @ 觸發"),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::DefaultBot => copy::text(
                "Honors @mentions; otherwise wakes the last addressed or lead Bot",
                "优先响应 @提及，未指定时由最近发言或主控 Bot 回复",
                "優先回應 @提及，未指定時由最近發言或主控 Bot 回覆",
            ),
            Self::All => copy::text(
                "Wakes all active members; Bots with nothing to add stay quiet",
                "未指定时唤醒全部活跃成员，无补充内容的 Bot 自动保持安静",
                "未指定時喚醒全部活躍成員，無補充內容的 Bot 自動保持安靜",
            ),
            Self::MentionsOnly => copy::text(
                "Only wakes Bots explicitly addressed via @Bot or @everyone",
                "仅当消息中显式 @Bot 或 @全体 时才触发回复",
                "僅當訊息中明確 @Bot 或 @全體 時才觸發回覆",
            ),
        }
    }
}

/// One member Bot inside a multi-Bot collaboration room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotRoomMemberView {
    pub bot_id: String,
    pub name: String,
    pub avatar_svg: Option<String>,
    pub expression_label: String,
    pub is_lead: bool,
    pub is_running: bool,
    pub is_paused: bool,
    pub is_remote: bool,
    pub instance_label: Option<String>,
}

/// Sidebar entry representing one multi-Bot group room (used in Split Mode,
/// Full Bot Mode, and unified search).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotRoomSidebarRowView {
    pub room_id: String,
    pub title: String,
    pub members: Vec<BotRoomMemberView>,
    pub lead_bot_id: String,
    pub reply_mode: BotRoomReplyModeView,
    pub preview: String,
    pub streaming_label: Option<String>,
    pub updated_at_ms: i64,
    pub unread_count: usize,
    pub is_running: bool,
    pub needs_you_count: usize,
    pub active: bool,
}

/// Author role for one message in a multi-Bot room timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BotRoomSenderKindView {
    User,
    Bot,
    System,
}

/// One persisted or optimistic message in the active Bot group room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotRoomMessageView {
    pub id: String,
    pub sender_kind: BotRoomSenderKindView,
    pub sender_bot_id: Option<String>,
    pub sender_label: String,
    pub sender_avatar_svg: Option<String>,
    pub text: String,
    pub routed_bot_names: Vec<String>,
    pub created_at_ms: i64,
    pub pending: bool,
}

/// Live streaming reply emitted by a member Bot inside a group room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotRoomStreamingReplyView {
    pub room_id: String,
    pub bot_id: String,
    pub sender_label: String,
    pub avatar_svg: Option<String>,
    pub text: String,
}

/// Full view model for the currently opened multi-Bot group room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotRoomActiveView {
    pub room_id: String,
    pub title: String,
    pub lead_bot_id: String,
    pub last_addressed_bot_id: Option<String>,
    pub reply_mode: BotRoomReplyModeView,
    pub members: Vec<BotRoomMemberView>,
    pub available_to_add: Vec<BotRoomMemberView>,
    pub unreachable_labels: Vec<String>,
}

/// Host bindings for the mobile Bot Group Chat surface and its Settings sheet.
#[derive(Clone)]
pub struct BotRoomHost {
    pub active_room: Signal<Option<BotRoomActiveView>>,
    pub messages: Signal<Vec<BotRoomMessageView>>,
    pub streaming: Signal<Vec<BotRoomStreamingReplyView>>,
    pub loading: Signal<bool>,
    pub sending: Signal<bool>,
    pub error: Signal<Option<SharedString>>,
    pub settings_open: Signal<bool>,
    pub render_avatar: Option<BotAvatarRenderer>,
    pub on_send: BotRoomSendCallback,
    pub on_stop: Rc<dyn Fn(&str)>,
    pub on_refresh: Rc<dyn Fn(&str)>,
    pub on_rename: BotRoomRenameCallback,
    pub on_set_reply_mode: BotRoomReplyModeCallback,
    pub on_set_lead: BotRoomMemberCallback,
    pub on_add_member: BotRoomMemberCallback,
    pub on_remove_member: BotRoomMemberCallback,
    pub on_delete: Rc<dyn Fn(&str)>,
    pub on_open_member_bot: Rc<dyn Fn(&str)>,
    pub on_close: Rc<dyn Fn()>,
}

impl BotRoomHost {
    /// Inert placeholder host used in headless tests when no Room backend is mounted.
    pub fn inert() -> Self {
        let noop: Rc<dyn Fn()> = Rc::new(|| {});
        let noop_str: Rc<dyn Fn(&str)> = Rc::new(|_| {});
        let noop_pair: BotRoomMemberCallback = Rc::new(|_, _| {});
        let noop_mode: BotRoomReplyModeCallback = Rc::new(|_, _| {});
        Self {
            active_room: signal(None),
            messages: signal(Vec::new()),
            streaming: signal(Vec::new()),
            loading: signal(false),
            sending: signal(false),
            error: signal(None),
            settings_open: signal(false),
            render_avatar: None,
            on_send: noop_pair.clone(),
            on_stop: noop_str.clone(),
            on_refresh: noop_str.clone(),
            on_rename: noop_pair.clone(),
            on_set_reply_mode: noop_mode,
            on_set_lead: noop_pair.clone(),
            on_add_member: noop_pair.clone(),
            on_remove_member: noop_pair,
            on_delete: noop_str.clone(),
            on_open_member_bot: noop_str,
            on_close: noop,
        }
    }
}

/// Prompts with a native destructive alert before permanently deleting a Bot
/// group room. Runs under a detached owner so dismissing a menu or sheet before
/// confirming never cancels the dialog.
pub(crate) fn confirm_delete_bot_room(title: String, run: impl FnOnce() + 'static) {
    Owner::detached().run(move || {
        spawn(async move {
            let answer = nsh_base::alert_dialog()
                .title(copy::text(
                    "Delete this group chat?",
                    "删除该 Bot 群聊？",
                    "刪除該 Bot 群聊？",
                ))
                .description(copy::fill(
                    "“{title}” and its group message history will be permanently deleted. Member Bots themselves will not be deleted.",
                    "「{title}」及其群聊记录将被永久删除，群内 Bot 本体不受影响。",
                    "「{title}」及其群聊紀錄將被永久刪除，群內 Bot 本體不受影響。",
                    &[("title", title)],
                ))
                .cancel("cancel", copy::text("Cancel", "取消", "取消"))
                .destructive("delete", copy::text("Delete", "删除", "刪除"))
                .show()
                .await;
            if matches!(answer, Ok(answer) if answer.action.as_deref() == Some("delete")) {
                run();
            }
        });
    });
}

/// Renders a stacked overlapping multi-Bot group avatar (up to 3 members) with
/// cutout rings separating members, falling back to a group icon when empty.
pub(crate) fn render_bot_room_avatar(
    render_avatar: &Option<BotAvatarRenderer>,
    members: &[BotRoomMemberView],
    size_px: f32,
    cutout_bg: Hsla,
) -> AnyElement {
    if members.is_empty() {
        let icon_size = (size_px * 0.5).max(15.0);
        return view()
            .size(px(size_px))
            .rounded(px((size_px * 0.28).round()))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .bg(theme::tint(theme::primary()))
            .child(
                svg(icon!("group"))
                    .size(px(icon_size))
                    .text_color(theme::primary),
            )
            .into_element();
    }

    if members.len() == 1 {
        let member = &members[0];
        return render_bot_avatar(
            render_avatar,
            &member.bot_id,
            member.avatar_svg.as_deref(),
            size_px,
            false,
        );
    }

    let sub = if members.len() == 2 {
        (size_px * 0.64).round()
    } else {
        (size_px * 0.58).round()
    };
    let positions: &[(f32, f32)] = if members.len() == 2 {
        &[
            (0.0, 0.0),
            ((size_px - sub).max(0.0), (size_px - sub).max(0.0)),
        ]
    } else {
        &[
            (((size_px - sub) * 0.5).max(0.0), 0.0),
            (0.0, (size_px - sub).max(0.0)),
            ((size_px - sub).max(0.0), (size_px - sub).max(0.0)),
        ]
    };

    let mut stage = view().relative().size(px(size_px)).flex_shrink_0();
    for (member, (x, y)) in members.iter().take(positions.len()).zip(positions.iter()) {
        stage = stage.child(
            view()
                .absolute()
                .left(px(*x))
                .top(px(*y))
                .size(px(sub))
                .rounded_full()
                .overflow_hidden()
                .bg(cutout_bg)
                .border(px(1.5))
                .border_color(cutout_bg)
                .items_center()
                .justify_center()
                .child(render_bot_avatar(
                    render_avatar,
                    &member.bot_id,
                    member.avatar_svg.as_deref(),
                    (sub - 3.0).max(12.0),
                    false,
                )),
        );
    }
    stage.into_element()
}

/// Detects an in-progress `@query` token at the end of `draft` (either at the
/// start of input or immediately after whitespace) for inline Bot mention
/// autocomplete. Returns `(byte_start_of_at, lowercase_query)`.
pub(crate) fn active_mention_query(draft: &str) -> Option<(usize, String)> {
    let at_pos = draft.rfind('@')?;
    if at_pos > 0 {
        let prev_char = draft[..at_pos].chars().next_back()?;
        if !prev_char.is_whitespace() {
            return None;
        }
    }
    let after = &draft[at_pos + 1..];
    if after.chars().any(char::is_whitespace) {
        return None;
    }
    Some((at_pos, after.to_lowercase()))
}

/// Appends or replaces an `@mention` in `draft`, always leaving a trailing space
/// so the user can keep typing immediately.
pub(crate) fn apply_room_mention(draft: &str, mention_token: &str) -> String {
    if let Some((at_pos, _)) = active_mention_query(draft) {
        let mut out = draft[..at_pos].to_owned();
        out.push('@');
        out.push_str(mention_token);
        out.push(' ');
        return out;
    }
    let mut out = draft.to_owned();
    if !out.is_empty() && !out.ends_with(char::is_whitespace) {
        out.push(' ');
    }
    out.push('@');
    out.push_str(mention_token);
    out.push(' ');
    out
}

/// Computes a localized 1-line audience preview explaining which Bot(s) will
/// wake if the user sends `draft` right now.
pub(crate) fn room_draft_audience_hint(room: &BotRoomActiveView, draft: &str) -> String {
    let lower = draft.to_lowercase();
    let mentions_everyone = lower.contains("@everyone")
        || lower.contains("@all")
        || draft.contains("@全体")
        || draft.contains("@所有人")
        || draft.contains("@全體");
    if mentions_everyone {
        return copy::fill(
            "Will wake all {count} Bots",
            "将唤醒全部 {count} 位 Bot",
            "將喚醒全部 {count} 位 Bot",
            &[("count", room.members.len().to_string())],
        );
    }

    let mut matched_names: Vec<String> = Vec::new();
    for member in &room.members {
        let needle = format!("@{}", member.name.trim().to_lowercase());
        if !member.name.trim().is_empty() && lower.contains(&needle) {
            matched_names.push(member.name.clone());
        }
    }
    if !matched_names.is_empty() {
        return copy::fill(
            "Will wake: {names}",
            "将唤醒：{names}",
            "將喚醒：{names}",
            &[("names", matched_names.join("、"))],
        );
    }

    match room.reply_mode {
        BotRoomReplyModeView::All => copy::fill(
            "All active Bots ({count}) may reply",
            "全员响应：群内 {count} 位活跃 Bot 均可能回复",
            "全員回應：群內 {count} 位活躍 Bot 均可能回覆",
            &[("count", room.members.len().to_string())],
        ),
        BotRoomReplyModeView::MentionsOnly => copy::text(
            "Mentions only · tap @Bot below to address a member",
            "仅 @ 触发 · 点击下方 @Bot 或输入 @ 指定回复",
            "僅 @ 觸發 · 點擊下方 @Bot 或輸入 @ 指定回覆",
        )
        .to_owned(),
        BotRoomReplyModeView::DefaultBot => {
            let target_id = room
                .last_addressed_bot_id
                .as_deref()
                .unwrap_or(room.lead_bot_id.as_str());
            let target_name = room
                .members
                .iter()
                .find(|m| m.bot_id == target_id)
                .or_else(|| room.members.first())
                .map(|m| m.name.clone())
                .unwrap_or_else(|| "Bot".to_owned());
            copy::fill(
                "Default reply: {name}",
                "默认回复：{name}",
                "預設回覆：{name}",
                &[("name", target_name)],
            )
        }
    }
}

fn current_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

/// Full-page mobile Multi-Bot Group Chat surface rendered inside the center
/// conversation pane whenever a Bot Room is selected.
pub fn bot_room_page(
    host: BotRoomHost,
    global_needs_you_count: Signal<usize>,
    on_open_sessions: Rc<dyn Fn()>,
    on_open_needs_you: Rc<dyn Fn()>,
) -> impl IntoElement {
    let active_room = host.active_room;
    let messages = host.messages;
    let streaming = host.streaming;
    let loading = host.loading;
    let sending = host.sending;
    let error = host.error;
    let settings_open = host.settings_open;
    let render_avatar = host.render_avatar.clone();
    let draft = signal(String::new());
    let scroll_ref = element_ref();
    let at_bottom = signal(true);
    let clock_ms = signal(current_unix_ms());

    spawn(async move {
        loop {
            nsh_core::element::timer(std::time::Duration::from_secs(30)).await;
            clock_ms.set(current_unix_ms());
        }
    });

    // Smooth auto-follow to bottom when new messages or streaming chunks arrive
    // while the reader is already at the bottom.
    effect(move || {
        let _room_id = active_room.with(|r| r.as_ref().map(|v| v.room_id.clone()));
        let _msg_count = messages.with(Vec::len);
        let _stream_len: usize = streaming.with(|list| list.iter().map(|r| r.text.len()).sum());
        let _sending = sending.get();
        if at_bottom.get_untracked() {
            spawn(async move {
                nsh_core::element::timer(std::time::Duration::from_millis(16)).await;
                scroll_ref.scroll_to_end(false);
            });
        }
    });

    // Reset auto-stick whenever switching to a different room.
    effect(move || {
        let _room_id = active_room.with(|r| r.as_ref().map(|v| v.room_id.clone()));
        at_bottom.set(true);
        spawn(async move {
            nsh_core::element::timer(std::time::Duration::from_millis(32)).await;
            scroll_ref.scroll_to_end(false);
        });
    });

    let is_busy = computed(move || sending.get() || streaming.with(|list| !list.is_empty()));
    let can_send = computed(move || {
        active_room.with(Option::is_some) && draft.with(|d| !d.trim().is_empty()) && !sending.get()
    });

    let mention_candidates = computed(move || {
        let raw = draft.get();
        let Some((_, query)) = active_mention_query(&raw) else {
            return Vec::<(String, String, Option<String>, bool)>::new();
        };
        active_room.with(|room| {
            let Some(room) = room.as_ref() else {
                return Vec::new();
            };
            let mut out = Vec::new();
            let everyone_label = copy::text("everyone", "全体", "全體").to_owned();
            if query.is_empty()
                || "everyone".starts_with(&query)
                || "all".starts_with(&query)
                || everyone_label.to_lowercase().contains(&query)
            {
                out.push(("__everyone__".to_owned(), everyone_label, None, true));
            }
            for member in &room.members {
                if query.is_empty() || member.name.to_lowercase().contains(&query) {
                    out.push((
                        member.bot_id.clone(),
                        member.name.clone(),
                        member.avatar_svg.clone(),
                        false,
                    ));
                }
            }
            out
        })
    });

    let on_send_msg = host.on_send.clone();
    let on_stop_room = host.on_stop.clone();
    let on_open_member_bot = host.on_open_member_bot.clone();
    {
        let on_send_hotkey = on_send_msg.clone();
        on_key_with(
            "mod+enter",
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                over_focused: nsh_core::keymap::OverFocused::Always,
                ..Default::default()
            },
            move |_| {
                if !can_send.get_untracked() {
                    return;
                }
                let body = draft.get_untracked();
                let trimmed = body.trim();
                if trimmed.is_empty() {
                    return;
                }
                let Some(rid) =
                    active_room.with_untracked(|r| r.as_ref().map(|v| v.room_id.clone()))
                else {
                    return;
                };
                crate::motion::tick();
                draft.set(String::new());
                at_bottom.set(true);
                on_send_hotkey(&rid, trimmed);
            },
        );
    }
    let chips_touch_lock = pager::track_horizontal_scroll();
    let chips_scroll_lock = pager::track_horizontal_scroll();

    provide_context(crate::ui::reply_cards::MobileReplyCardActions {
        on_send: Some({
            let on_send_room = on_send_msg.clone();
            Rc::new(move |text: &str| {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    return;
                }
                if let Some(rid) =
                    active_room.with_untracked(|r| r.as_ref().map(|v| v.room_id.clone()))
                {
                    at_bottom.set(true);
                    on_send_room(&rid, trimmed);
                }
            })
        }),
        on_open_file: None,
    });

    view()
        .test_id("mobile-bot-room-page")
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .relative()
        .flex_col()
        .bg(theme::block_page_adaptive())
        .px_safe_area()
        .pb_keyboard()
        // 1. Floating top header
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .pt_safe_area()
                .z_index(2)
                .child(
                    view()
                        .w_full()
                        .h(px(theme::HEADER_HEIGHT + 4.0))
                        .px(px(theme::SPACING_MD))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            surface::round_button(
                                icon!("menu"),
                                copy::text("Sessions", "会话", "工作階段"),
                                move || {
                                    dismiss_keyboard();
                                    on_open_sessions();
                                },
                            )
                            .bg(theme::header_pane)
                            .shadow(theme::floating_pane_shadow()),
                        )
                        // Center tappable Group title + avatar + status caption
                        .child(
                            button()
                                .test_id("mobile-bot-room-header-title")
                                .accessibility_label(copy::text(
                                    "Group chat settings",
                                    "群聊设置与成员",
                                    "群聊設定與成員",
                                ))
                                .flex_1()
                                .min_w(px(0.0))
                                .h(px(46.0))
                                .px(px(10.0))
                                .rounded_full()
                                .bg(theme::header_pane)
                                .shadow(theme::floating_pane_shadow())
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap(px(8.0))
                                .active(|style| style.opacity(0.75))
                                .on_press(move || {
                                    dismiss_keyboard();
                                    crate::motion::tick();
                                    settings_open.set(true);
                                })
                                .child(dynamic({
                                    let render_avatar = render_avatar.clone();
                                    move || {
                                        let members = active_room.with(|r| {
                                            r.as_ref()
                                                .map(|v| v.members.clone())
                                                .unwrap_or_default()
                                        });
                                        render_bot_room_avatar(
                                            &render_avatar,
                                            &members,
                                            28.0,
                                            theme::header_pane(),
                                        )
                                    }
                                }))
                                .child(
                                    view()
                                        .min_w(px(0.0))
                                        .flex_shrink(1.0)
                                        .flex_col()
                                        .items_start()
                                        .child(
                                            text(move || {
                                                active_room.with(|r| {
                                                    r.as_ref()
                                                        .map(|v| v.title.clone())
                                                        .unwrap_or_else(|| {
                                                            copy::text(
                                                                "Group chat",
                                                                "Bot 群聊",
                                                                "Bot 群聊",
                                                            )
                                                            .to_owned()
                                                        })
                                                })
                                            })
                                            .truncate()
                                            .text_size(px(theme::font_detail()))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme::foreground),
                                        )
                                        .child(
                                            text(move || {
                                                if let Some(first_streaming) = streaming.with(|s| {
                                                    s.first().map(|r| r.sender_label.clone())
                                                }) {
                                                    return copy::fill(
                                                        "{name} is replying…",
                                                        "{name} 正在回复…",
                                                        "{name} 正在回覆…",
                                                        &[("name", first_streaming)],
                                                    );
                                                }
                                                active_room.with(|r| {
                                                    let Some(v) = r.as_ref() else {
                                                        return String::new();
                                                    };
                                                    copy::fill(
                                                        "{count} Bots · {mode}",
                                                        "{count} 位 Bot · {mode}",
                                                        "{count} 位 Bot · {mode}",
                                                        &[
                                                            ("count", v.members.len().to_string()),
                                                            (
                                                                "mode",
                                                                v.reply_mode.label().to_owned(),
                                                            ),
                                                        ],
                                                    )
                                                })
                                            })
                                            .truncate()
                                            .text_size(px(11.0))
                                            .text_color(move || {
                                                if is_busy.get() {
                                                    theme::primary()
                                                } else {
                                                    theme::text_muted()
                                                }
                                            }),
                                        ),
                                ),
                        )
                        // Right slot: Needs-you pill (optional) + Group settings trigger
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .flex_shrink_0()
                                .gap(px(theme::SPACING_XS))
                                .child(when(move || global_needs_you_count.get() > 0, {
                                    let on_open_needs_you = on_open_needs_you.clone();
                                    move || {
                                        let on_open_needs_you = on_open_needs_you.clone();
                                        surface::round_button(
                                            icon!("circle-question-mark"),
                                            copy::text("Needs you", "待你确认", "待你確認"),
                                            move || on_open_needs_you(),
                                        )
                                        .bg(theme::header_pane)
                                        .shadow(theme::floating_pane_shadow())
                                    }
                                }))
                                .child(
                                    surface::round_button(
                                        icon!("sliders-horizontal"),
                                        copy::text("Group settings", "群聊设置", "群聊設定"),
                                        move || {
                                            dismiss_keyboard();
                                            crate::motion::tick();
                                            settings_open.set(true);
                                        },
                                    )
                                    .test_id("mobile-bot-room-settings-button")
                                    .bg(theme::header_pane)
                                    .shadow(theme::floating_pane_shadow()),
                                ),
                        ),
                ),
        )
        // Optional unreachable remote peer notice
        .child(when(
            move || {
                active_room.with(|r| r.as_ref().is_some_and(|v| !v.unreachable_labels.is_empty()))
            },
            move || {
                view()
                    .w_full()
                    .flex_shrink_0()
                    .px(px(theme::SPACING_MD))
                    .pb(px(theme::SPACING_XS))
                    .child(
                        view()
                            .w_full()
                            .px(px(theme::SPACING_MD))
                            .py(px(8.0))
                            .rounded(px(theme::RADIUS_CARD))
                            .bg(theme::accent_yellow().opacity(0.14))
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                svg(icon!("triangle-alert"))
                                    .size(px(14.0))
                                    .flex_shrink_0()
                                    .text_color(theme::accent_yellow),
                            )
                            .child(
                                text(move || {
                                    let names = active_room.with(|r| {
                                        r.as_ref()
                                            .map(|v| v.unreachable_labels.join("、"))
                                            .unwrap_or_default()
                                    });
                                    copy::fill(
                                        "Offline remote members skipped: {names}",
                                        "以下远端成员暂不在线，已跳过：{names}",
                                        "以下遠端成員暫不在線，已略過：{names}",
                                        &[("names", names)],
                                    )
                                })
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(theme::font_caption()))
                                .text_color(theme::accent_yellow),
                            ),
                    )
            },
        ))
        // 2. Scrollable message transcript + streaming replies + empty hero
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .relative()
                .child(
                    scroll()
                        .test_id("mobile-bot-room-transcript")
                        .element_ref(&scroll_ref)
                        .keyboard_dismiss_mode(KeyboardDismissMode::Interactive)
                        .flex_1()
                        .size_full()
                        .on_scroll(move |ev: &ScrollEvent| {
                            let dist =
                                (ev.content_size.height.0 - ev.size.height.0 - ev.offset.y.0)
                                    .max(0.0);
                            at_bottom.set(dist <= 56.0);
                        })
                        .child(
                            view()
                                .w_full()
                                .flex_col()
                                .px(px(theme::SPACING_MD))
                                .pt(px(theme::SPACING_SM))
                                .pb(px(theme::SPACING_LG))
                                .gap(px(12.0))
                                // Loading state
                                .child(when(
                                    move || {
                                        loading.get()
                                            && messages.with(Vec::is_empty)
                                            && streaming.with(Vec::is_empty)
                                    },
                                    move || {
                                        view()
                                            .test_id("mobile-bot-room-loading")
                                            .w_full()
                                            .py(px(48.0))
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                text(copy::text(
                                                    "Loading group messages…",
                                                    "正在加载群聊消息…",
                                                    "正在載入群聊訊息…",
                                                ))
                                                .text_size(px(theme::font_caption()))
                                                .text_color(theme::text_muted),
                                            )
                                    },
                                ))
                                // Empty room hero
                                .child(when(
                                    move || {
                                        !loading.get()
                                            && messages.with(Vec::is_empty)
                                            && streaming.with(Vec::is_empty)
                                            && !sending.get()
                                    },
                                    {
                                        let render_avatar = render_avatar.clone();
                                        move || {
                                            let render_avatar = render_avatar.clone();
                                            view()
                                                .test_id("mobile-bot-room-empty-hero")
                                                .w_full()
                                                .py(px(44.0))
                                                .px(px(theme::SPACING_MD))
                                                .flex_col()
                                                .items_center()
                                                .gap(px(12.0))
                                                .child(dynamic(move || {
                                                    let members = active_room.with(|r| {
                                                        r.as_ref()
                                                            .map(|v| v.members.clone())
                                                            .unwrap_or_default()
                                                    });
                                                    render_bot_room_avatar(
                                                        &render_avatar,
                                                        &members,
                                                        72.0,
                                                        theme::block_page(),
                                                    )
                                                }))
                                                .child(
                                                    text(move || {
                                                        active_room.with(|r| {
                                                            r.as_ref()
                                                                .map(|v| v.title.clone())
                                                                .unwrap_or_default()
                                                        })
                                                    })
                                                    .text_center()
                                                    .text_size(px(theme::font_title()))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme::foreground),
                                                )
                                                .child(
                                                    text(move || {
                                                        active_room.with(|r| {
                                                            r.as_ref()
                                                                .map(|v| {
                                                                    v.reply_mode
                                                                        .description()
                                                                        .to_owned()
                                                                })
                                                                .unwrap_or_default()
                                                        })
                                                    })
                                                    .max_w(px(290.0))
                                                    .text_center()
                                                    .text_size(px(theme::font_caption()))
                                                    .text_color(theme::text_muted),
                                                )
                                        }
                                    },
                                ))
                                // Persisted & optimistic messages
                                .child(each(move || messages.get(), |msg| msg.id.clone(), {
                                    let render_avatar = render_avatar.clone();
                                    let on_open_member_bot = on_open_member_bot.clone();
                                    move |msg, _| {
                                        room_message_row(
                                            msg,
                                            clock_ms,
                                            render_avatar.clone(),
                                            draft,
                                            on_open_member_bot.clone(),
                                        )
                                    }
                                }))
                                // Live streaming Bot replies
                                .child(each(
                                    move || streaming.get(),
                                    |reply| format!("stream:{}:{}", reply.room_id, reply.bot_id),
                                    {
                                        let render_avatar = render_avatar.clone();
                                        move |reply, _| {
                                            room_streaming_row(reply, render_avatar.clone())
                                        }
                                    },
                                ))
                                // Routing / awaiting first chunk indicator
                                .child(when(
                                    move || sending.get() && streaming.with(Vec::is_empty),
                                    move || {
                                        view()
                                            .test_id("mobile-bot-room-routing-indicator")
                                            .w_full()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .px(px(4.0))
                                            .py(px(6.0))
                                            .child(
                                                view()
                                                    .size(px(8.0))
                                                    .rounded_full()
                                                    .bg(theme::accent_green),
                                            )
                                            .child(
                                                text(copy::text(
                                                    "Routing to group Bots…",
                                                    "正在唤醒群内 Bot…",
                                                    "正在喚醒群內 Bot…",
                                                ))
                                                .text_size(px(theme::font_caption()))
                                                .text_color(theme::text_muted),
                                            )
                                    },
                                )),
                        ),
                )
                // Floating scroll-to-bottom button when scrolled up
                .child(when(
                    move || !at_bottom.get(),
                    move || {
                        view()
                            .absolute()
                            .right(px(theme::SPACING_MD))
                            .bottom(px(theme::SPACING_SM))
                            .z_index(4)
                            .child(
                                surface::round_button(
                                    icon!("chevron-down"),
                                    copy::text("Scroll to bottom", "回到底部", "捲動到底部"),
                                    move || {
                                        at_bottom.set(true);
                                        scroll_ref.scroll_to_end(!crate::motion::reduce_motion());
                                    },
                                )
                                .bg(theme::header_pane)
                                .shadow(theme::floating_pane_shadow()),
                            )
                    },
                )),
        )
        // 3. Bottom Composer Dock: inline @mention popup + quick @Bot chips + audience hint + input card
        .child(
            crate::layout::centered_column(crate::layout::PROSE_MAX_WIDTH)
                .flex_shrink_0()
                .px(px(theme::SPACING_MD))
                .pt(px(4.0))
                .pb(px(theme::SPACING_SM))
                .gap(px(6.0))
                // Inline `@` mention autocomplete popup
                .child(when(move || !mention_candidates.with(Vec::is_empty), {
                    let render_avatar = render_avatar.clone();
                    move || {
                        let render_avatar = render_avatar.clone();
                        surface::card()
                            .test_id("mobile-bot-room-mention-popup")
                            .w_full()
                            .overflow_hidden()
                            .child(each(
                                move || mention_candidates.get(),
                                |(id, _, _, _)| id.clone(),
                                move |item, _| {
                                    let (bot_id, label, avatar_svg, is_everyone) =
                                        item.get_untracked();
                                    let insert_token = if is_everyone {
                                        "everyone".to_owned()
                                    } else {
                                        label.clone()
                                    };
                                    let test_id_str =
                                        format!("mobile-bot-room-mention-opt-{bot_id}");
                                    let render_avatar = render_avatar.clone();
                                    button()
                                        .test_id(&test_id_str)
                                        .w_full()
                                        .min_h(px(40.0))
                                        .px(px(theme::SPACING_MD))
                                        .flex_row()
                                        .items_center()
                                        .gap(px(8.0))
                                        .border_b_1()
                                        .border_b_color(theme::hairline)
                                        .active(|style| style.bg(theme::row_pressed_bg()))
                                        .on_press(move || {
                                            crate::motion::tick();
                                            draft.update(|text| {
                                                *text = apply_room_mention(text, &insert_token);
                                            });
                                        })
                                        .child(if is_everyone {
                                            view()
                                                .size(px(22.0))
                                                .rounded_full()
                                                .bg(theme::tint(theme::primary()))
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    svg(icon!("group"))
                                                        .size(px(12.0))
                                                        .text_color(theme::primary),
                                                )
                                                .into_element()
                                        } else {
                                            render_bot_avatar(
                                                &render_avatar,
                                                &bot_id,
                                                avatar_svg.as_deref(),
                                                22.0,
                                                false,
                                            )
                                        })
                                        .child(
                                            text(format!("@{label}"))
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .truncate()
                                                .text_size(px(theme::font_caption()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::foreground),
                                        )
                                },
                            ))
                    }
                }))
                // Quick horizontal `@Bot` mention chips bar
                .child(when(
                    move || active_room.with(|r| r.as_ref().is_some_and(|v| !v.members.is_empty())),
                    move || {
                        scroll()
                            .horizontal()
                            .scrollbar(false)
                            .fading_edge_length(|| nsh_core::FadingEdge::both(px(16.0)))
                            .w_full()
                            .on_touch(move |event: &TouchEvent| match event.phase {
                                TouchPhase::Start => chips_touch_lock.set_active(true),
                                TouchPhase::End | TouchPhase::Cancel => {
                                    chips_touch_lock.set_active(false)
                                }
                                TouchPhase::Move => {}
                            })
                            .on_scroll_drag_start(move |_: &Point<Points>| {
                                chips_scroll_lock.set_active(true)
                            })
                            .on_scroll_drag_end(move |_: &Point<Points>| {
                                chips_scroll_lock.set_active(false)
                            })
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        button()
                                            .test_id("mobile-bot-room-chip-everyone")
                                            .h(px(26.0))
                                            .px(px(10.0))
                                            .rounded_full()
                                            .bg(theme::fill)
                                            .items_center()
                                            .justify_center()
                                            .active(|style| style.opacity(0.65))
                                            .on_press(move || {
                                                crate::motion::tick();
                                                draft.update(|text| {
                                                    *text = apply_room_mention(text, "everyone");
                                                });
                                            })
                                            .child(
                                                text(copy::text("@everyone", "@全体", "@全體"))
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme::text_secondary),
                                            ),
                                    )
                                    .child(each(
                                        move || {
                                            active_room.with(|r| {
                                                r.as_ref()
                                                    .map(|v| v.members.clone())
                                                    .unwrap_or_default()
                                            })
                                        },
                                        |m| m.bot_id.clone(),
                                        move |member, _| {
                                            let (bot_id, name) = member.with_untracked(|m| {
                                                (m.bot_id.clone(), m.name.clone())
                                            });
                                            let test_id_str =
                                                format!("mobile-bot-room-chip-{bot_id}");
                                            let mention_name = name.clone();
                                            button()
                                                .test_id(&test_id_str)
                                                .h(px(26.0))
                                                .px(px(10.0))
                                                .rounded_full()
                                                .bg(theme::fill)
                                                .items_center()
                                                .justify_center()
                                                .active(|style| style.opacity(0.65))
                                                .on_press(move || {
                                                    crate::motion::tick();
                                                    draft.update(|text| {
                                                        *text =
                                                            apply_room_mention(text, &mention_name);
                                                    });
                                                })
                                                .child(
                                                    text(format!("@{name}"))
                                                        .text_size(px(12.0))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(theme::foreground),
                                                )
                                        },
                                    )),
                            )
                    },
                ))
                // Error banner (when room RPC fails)
                .child(when(
                    move || error.with(Option::is_some),
                    move || {
                        text(move || error.get().unwrap_or_default())
                            .px(px(4.0))
                            .text_size(px(theme::font_caption()))
                            .text_color(theme::accent_red)
                    },
                ))
                // Composer card
                .child(
                    compose::card()
                        .child(
                            compose::field(
                                draft,
                                move || {
                                    active_room.with(|r| {
                                        let title = r
                                            .as_ref()
                                            .map(|v| v.title.trim())
                                            .filter(|t| !t.is_empty())
                                            .unwrap_or("group");
                                        copy::fill(
                                            "Message {title}… (type @ to mention)",
                                            "在 {title} 发消息…（输入 @ 提及成员）",
                                            "在 {title} 傳訊息…（輸入 @ 提及成員）",
                                            &[("title", title.to_owned())],
                                        )
                                    })
                                },
                                |_| {},
                            )
                            .test_id("mobile-bot-room-composer-input"),
                        )
                        .child(
                            compose::controls()
                                .child(
                                    text(move || {
                                        let current = draft.get();
                                        active_room.with(|r| {
                                            r.as_ref()
                                                .map(|room| {
                                                    room_draft_audience_hint(room, &current)
                                                })
                                                .unwrap_or_default()
                                        })
                                    })
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .px(px(6.0))
                                    .text_size(px(12.0))
                                    .text_color(theme::text_muted),
                                )
                                .child(
                                    when(move || is_busy.get(), {
                                        let on_stop_room = on_stop_room.clone();
                                        move || {
                                            let on_stop_room = on_stop_room.clone();
                                            compose::send_button(
                                                icon!("square"),
                                                copy::text("Stop", "停止", "停止"),
                                                || true,
                                                move || {
                                                    crate::motion::tick();
                                                    if let Some(rid) =
                                                        active_room.with_untracked(|r| {
                                                            r.as_ref().map(|v| v.room_id.clone())
                                                        })
                                                    {
                                                        on_stop_room(&rid);
                                                    }
                                                },
                                            )
                                            .test_id("mobile-bot-room-stop")
                                        }
                                    })
                                    .otherwise({
                                        let on_send_msg = on_send_msg.clone();
                                        move || {
                                            let on_send_msg = on_send_msg.clone();
                                            compose::send_button(
                                                icon!("arrow-up"),
                                                copy::text("Send", "发送", "傳送"),
                                                move || can_send.get(),
                                                move || {
                                                    let body = draft.get_untracked();
                                                    let trimmed = body.trim();
                                                    if trimmed.is_empty() {
                                                        return;
                                                    }
                                                    let Some(rid) =
                                                        active_room.with_untracked(|r| {
                                                            r.as_ref().map(|v| v.room_id.clone())
                                                        })
                                                    else {
                                                        return;
                                                    };
                                                    crate::motion::tick();
                                                    draft.set(String::new());
                                                    at_bottom.set(true);
                                                    on_send_msg(&rid, trimmed);
                                                },
                                            )
                                            .test_id("mobile-bot-room-send")
                                        }
                                    }),
                                ),
                        ),
                ),
        )
        .child(when(
            move || keyboard_height().0 == 0.0,
            || view().h(safe_area().bottom),
        ))
        // 4. Group Settings & Members Bottom Sheet
        .child(bot_room_settings_sheet(host))
}

fn room_message_row(
    msg: ReadSignal<BotRoomMessageView>,
    clock_ms: Signal<i64>,
    render_avatar: Option<BotAvatarRenderer>,
    draft: Signal<String>,
    on_open_member_bot: Rc<dyn Fn(&str)>,
) -> impl IntoElement {
    let snapshot = msg.get_untracked();
    match snapshot.sender_kind {
        BotRoomSenderKindView::System => view()
            .w_full()
            .py(px(4.0))
            .items_center()
            .justify_center()
            .child(
                view()
                    .max_w(relative(0.88))
                    .rounded_full()
                    .bg(theme::fill)
                    .px(px(theme::SPACING_MD))
                    .py(px(5.0))
                    .child(
                        text(snapshot.text)
                            .text_center()
                            .text_size(px(theme::font_micro()))
                            .text_color(theme::text_muted),
                    ),
            )
            .into_element(),
        BotRoomSenderKindView::User => {
            let msg_id = snapshot.id.clone();
            let routed = snapshot.routed_bot_names.clone();
            let has_routed = !routed.is_empty();
            view()
                .test_id(&format!("mobile-bot-room-msg-{msg_id}"))
                .w_full()
                .flex_col()
                .items_end()
                .gap(px(3.0))
                .child(
                    view()
                        .max_w(relative(0.84))
                        .rounded(px(theme::RADIUS_CARD))
                        .bg(theme::bubble)
                        .px(px(14.0))
                        .py(px(10.0))
                        .child(
                            text(move || msg.with(|m| m.text.clone()))
                                .text_size(px(theme::font_body()))
                                .line_height(theme::line_height_for(theme::font_body()))
                                .text_color(theme::foreground),
                        ),
                )
                .child(when(
                    move || msg.with(|m| m.pending) || has_routed,
                    move || {
                        let routed = routed.clone();
                        text(move || {
                            if msg.with(|m| m.pending) {
                                copy::text("Sending…", "发送中…", "傳送中…").to_owned()
                            } else {
                                copy::fill(
                                    "Routed to {names}",
                                    "已路由给 {names}",
                                    "已路由給 {names}",
                                    &[("names", routed.join("、"))],
                                )
                            }
                        })
                        .px(px(4.0))
                        .text_size(px(11.0))
                        .text_color(theme::text_muted)
                    },
                ))
                .into_element()
        }
        BotRoomSenderKindView::Bot => {
            let msg_id = snapshot.id.clone();
            let bot_id = snapshot.sender_bot_id.clone().unwrap_or_default();
            let sender_label = snapshot.sender_label.clone();
            let mention_name = sender_label.clone();
            let tap_bot_id = bot_id.clone();
            let avatar_svg = snapshot.sender_avatar_svg.clone();
            let created_at_ms = snapshot.created_at_ms;
            let body = snapshot.text.clone();
            view()
                .test_id(&format!("mobile-bot-room-msg-{msg_id}"))
                .w_full()
                .flex_col()
                .items_start()
                .gap(px(4.0))
                // Sender Bot identity header (avatar + name + time + quick @mention)
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            button()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .active(|style| style.opacity(0.7))
                                .on_press(move || {
                                    if !tap_bot_id.is_empty() {
                                        crate::motion::tick();
                                        on_open_member_bot(&tap_bot_id);
                                    }
                                })
                                .child(render_bot_avatar(
                                    &render_avatar,
                                    &bot_id,
                                    avatar_svg.as_deref(),
                                    22.0,
                                    false,
                                ))
                                .child(
                                    text(sender_label)
                                        .text_size(px(theme::font_caption()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::foreground),
                                )
                                .child(when(
                                    move || created_at_ms > 0,
                                    move || {
                                        text(move || {
                                            format_short_relative_time(
                                                created_at_ms,
                                                clock_ms.get(),
                                            )
                                        })
                                        .text_size(px(11.0))
                                        .text_color(theme::text_muted)
                                    },
                                )),
                        )
                        .child(
                            button()
                                .h(px(22.0))
                                .px(px(7.0))
                                .rounded_full()
                                .bg(theme::fill)
                                .items_center()
                                .justify_center()
                                .active(|style| style.opacity(0.65))
                                .on_press(move || {
                                    crate::motion::tick();
                                    draft.update(|text| {
                                        *text = apply_room_mention(text, &mention_name);
                                    });
                                })
                                .child(
                                    text("@")
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::text_secondary),
                                ),
                        ),
                )
                // Wide Bot reply card rendered with native Markdown
                .child(
                    view()
                        .w_full()
                        .max_w(relative(0.96))
                        .rounded(px(theme::RADIUS_CARD))
                        .bg(theme::block_surface)
                        .px(px(14.0))
                        .py(px(10.0))
                        .child(markdown::static_block(
                            body,
                            theme::font_body(),
                            theme::foreground,
                        )),
                )
                .into_element()
        }
    }
}

fn room_streaming_row(
    reply: ReadSignal<BotRoomStreamingReplyView>,
    render_avatar: Option<BotAvatarRenderer>,
) -> impl IntoElement {
    let (bot_id, sender_label, avatar_svg) = reply.with_untracked(|r| {
        (
            r.bot_id.clone(),
            r.sender_label.clone(),
            r.avatar_svg.clone(),
        )
    });
    let test_id_str = format!("mobile-bot-room-streaming-{bot_id}");
    view()
        .test_id(&test_id_str)
        .w_full()
        .flex_col()
        .items_start()
        .gap(px(4.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(render_bot_avatar(
                    &render_avatar,
                    &bot_id,
                    avatar_svg.as_deref(),
                    22.0,
                    false,
                ))
                .child(
                    text(sender_label)
                        .text_size(px(theme::font_caption()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground),
                )
                .child(view().size(px(7.0)).rounded_full().bg(theme::accent_green))
                .child(
                    text(copy::text("Replying…", "正在回复…", "正在回覆…"))
                        .text_size(px(11.0))
                        .text_color(theme::primary),
                ),
        )
        .child(
            view()
                .w_full()
                .max_w(relative(0.96))
                .rounded(px(theme::RADIUS_CARD))
                .bg(theme::block_surface)
                .px(px(14.0))
                .py(px(10.0))
                .child(markdown::reactive_streaming_block(
                    move || reply.with(|r| r.text.clone()),
                    theme::font_body(),
                    theme::foreground,
                )),
        )
}

/// Native bottom sheet for renaming a Bot group room, switching its reply
/// routing mode, setting the lead Bot, adding/removing member Bots, and
/// deleting the room.
pub fn bot_room_settings_sheet(host: BotRoomHost) -> impl IntoElement {
    let open = host.settings_open;
    let active_room = host.active_room;
    let render_avatar = host.render_avatar.clone();
    let on_rename = host.on_rename.clone();
    let on_set_reply_mode = host.on_set_reply_mode.clone();
    let on_set_lead = host.on_set_lead.clone();
    let on_add_member = host.on_add_member.clone();
    let on_remove_member = host.on_remove_member.clone();
    let on_delete = host.on_delete.clone();
    let on_open_member_bot = host.on_open_member_bot.clone();

    let title_draft = signal(String::new());
    effect(move || {
        if open.get() {
            let current =
                active_room.with(|r| r.as_ref().map(|v| v.title.clone()).unwrap_or_default());
            title_draft.set(current);
        }
    });

    bottom_sheet(
        move || open.get() && active_room.with(Option::is_some),
        move || open.set(false),
        view()
            .test_id("mobile-bot-room-settings-sheet")
            .w_full()
            .max_h(move || px(window().height.0 * 0.82))
            .min_h(px(0.0))
            .flex_col()
            .child(sheet_header(
                copy::text("Group settings", "群聊设置", "群聊設定"),
                move || open.set(false),
            ))
            .child(
                scroll().flex_shrink(1.0).min_h(px(0.0)).w_full().child(
                    sheet_body()
                        .gap(px(theme::SPACING_MD))
                        // 1. Group Name
                        .child(
                            view()
                                .w_full()
                                .flex_col()
                                .gap(px(theme::SPACING_XS))
                                .child(surface::group_label(copy::text(
                                    "Group name",
                                    "群聊名称",
                                    "群聊名稱",
                                )))
                                .child(
                                    sheet_card()
                                        .p(px(theme::SPACING_SM))
                                        .flex_row()
                                        .items_center()
                                        .gap(px(theme::SPACING_SM))
                                        .child(
                                            view().flex_1().min_w(px(0.0)).child(
                                                field::text_field_well(
                                                    title_draft,
                                                    copy::text("Group name", "群聊名称", "群聊名稱"),
                                                )
                                                .test_id("mobile-bot-room-rename-input"),
                                            ),
                                        )
                                        .child(
                                            action::tonal(
                                                copy::text("Save", "保存", "儲存"),
                                                {
                                                    let on_rename = on_rename.clone();
                                                    move || {
                                                        let next = title_draft
                                                            .get_untracked()
                                                            .trim()
                                                            .to_owned();
                                                        if next.is_empty() {
                                                            return;
                                                        }
                                                        if let Some(rid) = active_room
                                                            .with_untracked(|r| {
                                                                r.as_ref().map(|v| v.room_id.clone())
                                                            })
                                                        {
                                                            dismiss_keyboard();
                                                            crate::motion::tick();
                                                            on_rename(&rid, &next);
                                                        }
                                                    }
                                                },
                                            )
                                            .test_id("mobile-bot-room-rename-save")
                                            .h(px(36.0)),
                                        ),
                                ),
                        )
                        // 2. Reply Routing Mode
                        .child(
                            view()
                                .w_full()
                                .flex_col()
                                .gap(px(theme::SPACING_XS))
                                .child(surface::group_label(copy::text(
                                    "Reply routing",
                                    "回复触发策略",
                                    "回覆觸發策略",
                                )))
                                .child({
                                    let mode_row = |test_id_str: &'static str,
                                                    mode: BotRoomReplyModeView| {
                                        let on_set_reply_mode = on_set_reply_mode.clone();
                                        surface::row_captioned(
                                            icon!("message-square"),
                                            mode.label(),
                                            mode.description(),
                                            move || {
                                                if let Some(rid) = active_room.with_untracked(|r| {
                                                    r.as_ref().map(|v| v.room_id.clone())
                                                }) {
                                                    crate::motion::tick();
                                                    on_set_reply_mode(&rid, mode);
                                                }
                                            },
                                        )
                                        .test_id(test_id_str)
                                        .child(when(
                                            move || {
                                                active_room.with(|r| {
                                                    r.as_ref()
                                                        .is_some_and(|v| v.reply_mode == mode)
                                                })
                                            },
                                            || {
                                                svg(icon!("check"))
                                                    .size(px(16.0))
                                                    .flex_shrink_0()
                                                    .text_color(theme::primary)
                                            },
                                        ))
                                    };
                                    sheet_card()
                                        .child(mode_row(
                                            "mobile-bot-room-mode-default",
                                            BotRoomReplyModeView::DefaultBot,
                                        ))
                                        .child(surface::row_divider())
                                        .child(mode_row(
                                            "mobile-bot-room-mode-all",
                                            BotRoomReplyModeView::All,
                                        ))
                                        .child(surface::row_divider())
                                        .child(mode_row(
                                            "mobile-bot-room-mode-mentions",
                                            BotRoomReplyModeView::MentionsOnly,
                                        ))
                                }),
                        )
                        // 3. Current Members
                        .child(
                            view()
                                .w_full()
                                .flex_col()
                                .gap(px(theme::SPACING_XS))
                                .child(surface::group_label(copy::text(
                                    "Members",
                                    "群成员",
                                    "群成員",
                                )))
                                .child(sheet_card().child(each(
                                    move || {
                                        active_room.with(|r| {
                                            r.as_ref()
                                                .map(|v| v.members.clone())
                                                .unwrap_or_default()
                                        })
                                    },
                                    |m| m.bot_id.clone(),
                                    {
                                        let render_avatar = render_avatar.clone();
                                        let on_set_lead = on_set_lead.clone();
                                        let on_remove_member = on_remove_member.clone();
                                        let on_open_member_bot = on_open_member_bot.clone();
                                        move |member: ReadSignal<BotRoomMemberView>, _| {
                                            let m = member.get_untracked();
                                            let bot_id = m.bot_id.clone();
                                            let lead_bot_id = bot_id.clone();
                                            let open_bot_id = bot_id.clone();
                                            let remove_bot_id = bot_id.clone();
                                            let is_remote = m.is_remote;
                                            let on_set_lead = on_set_lead.clone();
                                            let on_remove_member = on_remove_member.clone();
                                            let on_open_member_bot = on_open_member_bot.clone();
                                            let render_avatar = render_avatar.clone();
                                            view()
                                                .w_full()
                                                .min_h(px(54.0))
                                                .px(px(surface::ROW_INSET))
                                                .py(px(8.0))
                                                .border_b_1()
                                                .border_b_color(theme::hairline)
                                                .flex_row()
                                                .items_center()
                                                .gap(px(10.0))
                                                .child(render_bot_avatar(
                                                    &render_avatar,
                                                    &bot_id,
                                                    m.avatar_svg.as_deref(),
                                                    32.0,
                                                    false,
                                                ))
                                                .child(
                                                    view()
                                                        .flex_1()
                                                        .min_w(px(0.0))
                                                        .flex_col()
                                                        .gap(px(2.0))
                                                        .child(
                                                            view()
                                                                .flex_row()
                                                                .items_center()
                                                                .gap(px(6.0))
                                                                .child(
                                                                    text(m.name.clone())
                                                                        .truncate()
                                                                        .text_size(px(
                                                                            theme::font_detail(),
                                                                        ))
                                                                        .font_weight(
                                                                            FontWeight::MEDIUM,
                                                                        )
                                                                        .text_color(
                                                                            theme::foreground,
                                                                        ),
                                                                )
                                                                .child(when(
                                                                    move || {
                                                                        member.with(|cur| cur.is_lead)
                                                                    },
                                                                    || {
                                                                        view()
                                                                            .px(px(6.0))
                                                                            .py(px(1.0))
                                                                            .rounded_full()
                                                                            .bg(theme::tint(
                                                                                theme::primary(),
                                                                            ))
                                                                            .child(
                                                                                text(copy::text(
                                                                                    "Lead",
                                                                                    "主控",
                                                                                    "主控",
                                                                                ))
                                                                                .text_size(px(10.0))
                                                                                .font_weight(
                                                                                    FontWeight::SEMIBOLD,
                                                                                )
                                                                                .text_color(
                                                                                    theme::primary,
                                                                                ),
                                                                            )
                                                                    },
                                                                )),
                                                        )
                                                        .child(
                                                            text(move || {
                                                                member.with(|cur| {
                                                                    if let Some(inst) =
                                                                        &cur.instance_label
                                                                    {
                                                                        format!(
                                                                            "@{} · {}",
                                                                            inst,
                                                                            cur.expression_label
                                                                        )
                                                                    } else {
                                                                        cur.expression_label.clone()
                                                                    }
                                                                })
                                                            })
                                                            .truncate()
                                                            .text_size(px(11.0))
                                                            .text_color(theme::text_muted),
                                                        ),
                                                )
                                                .child(
                                                    view()
                                                        .flex_shrink_0()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(4.0))
                                                        .child(when(
                                                            move || {
                                                                !is_remote
                                                                    && !member
                                                                        .with(|cur| cur.is_lead)
                                                            },
                                                            {
                                                                let on_set_lead =
                                                                    on_set_lead.clone();
                                                                let lead_bot_id =
                                                                    lead_bot_id.clone();
                                                                move || {
                                                                    let on_set_lead =
                                                                        on_set_lead.clone();
                                                                    let lead_bot_id =
                                                                        lead_bot_id.clone();
                                                                    let tid = format!(
                                                                        "mobile-bot-room-set-lead-{lead_bot_id}"
                                                                    );
                                                                    button()
                                                                        .test_id(&tid)
                                                                        .h(px(28.0))
                                                                        .px(px(8.0))
                                                                        .rounded(px(8.0))
                                                                        .bg(theme::fill)
                                                                        .items_center()
                                                                        .justify_center()
                                                                        .active(|s| s.opacity(0.65))
                                                                        .on_press(move || {
                                                                            if let Some(rid) =
                                                                                active_room
                                                                                    .with_untracked(
                                                                                        |r| {
                                                                                            r.as_ref().map(|v| {
                                                                                                v.room_id.clone()
                                                                                            })
                                                                                        },
                                                                                    )
                                                                            {
                                                                                crate::motion::tick();
                                                                                on_set_lead(
                                                                                    &rid,
                                                                                    &lead_bot_id,
                                                                                );
                                                                            }
                                                                        })
                                                                        .child(
                                                                            text(copy::text(
                                                                                "Set lead",
                                                                                "设主控",
                                                                                "設主控",
                                                                            ))
                                                                            .text_size(px(11.0))
                                                                            .font_weight(
                                                                                FontWeight::MEDIUM,
                                                                            )
                                                                            .text_color(
                                                                                theme::text_secondary,
                                                                            ),
                                                                        )
                                                                }
                                                            },
                                                        ))
                                                        .child(when(
                                                            move || !is_remote,
                                                            {
                                                                let on_open =
                                                                    on_open_member_bot.clone();
                                                                let open_bot_id =
                                                                    open_bot_id.clone();
                                                                move || {
                                                                    let on_open = on_open.clone();
                                                                    let open_bot_id =
                                                                        open_bot_id.clone();
                                                                    let tid = format!(
                                                                        "mobile-bot-room-open-member-{open_bot_id}"
                                                                    );
                                                                    button()
                                                                        .test_id(&tid)
                                                                        .size(px(28.0))
                                                                        .rounded(px(8.0))
                                                                        .bg(theme::fill)
                                                                        .items_center()
                                                                        .justify_center()
                                                                        .active(|s| s.opacity(0.65))
                                                                        .accessibility_label(
                                                                            copy::text(
                                                                                "Open direct chat",
                                                                                "打开私聊",
                                                                                "開啟私聊",
                                                                            ),
                                                                        )
                                                                        .on_press(move || {
                                                                            crate::motion::tick();
                                                                            open.set(false);
                                                                            on_open(&open_bot_id);
                                                                        })
                                                                        .child(
                                                                            svg(icon!(
                                                                                "message-square"
                                                                            ))
                                                                            .size(px(13.0))
                                                                            .text_color(
                                                                                theme::text_secondary,
                                                                            ),
                                                                        )
                                                                }
                                                            },
                                                        ))
                                                        .child(when(
                                                            move || {
                                                                active_room.with(|r| {
                                                                    r.as_ref().is_some_and(|v| {
                                                                        v.members.len() > 1
                                                                    })
                                                                })
                                                            },
                                                            {
                                                                let on_remove =
                                                                    on_remove_member.clone();
                                                                let remove_bot_id =
                                                                    remove_bot_id.clone();
                                                                move || {
                                                                    let on_remove =
                                                                        on_remove.clone();
                                                                    let remove_bot_id =
                                                                        remove_bot_id.clone();
                                                                    let tid = format!(
                                                                        "mobile-bot-room-remove-member-{remove_bot_id}"
                                                                    );
                                                                    button()
                                                                        .test_id(&tid)
                                                                        .size(px(28.0))
                                                                        .rounded(px(8.0))
                                                                        .bg(theme::fill)
                                                                        .items_center()
                                                                        .justify_center()
                                                                        .active(|s| s.opacity(0.65))
                                                                        .accessibility_label(
                                                                            copy::text(
                                                                                "Remove member",
                                                                                "移出成员",
                                                                                "移出成員",
                                                                            ),
                                                                        )
                                                                        .on_press(move || {
                                                                            if let Some(rid) =
                                                                                active_room
                                                                                    .with_untracked(
                                                                                        |r| {
                                                                                            r.as_ref().map(|v| {
                                                                                                v.room_id.clone()
                                                                                            })
                                                                                        },
                                                                                    )
                                                                            {
                                                                                crate::motion::tick();
                                                                                on_remove(
                                                                                    &rid,
                                                                                    &remove_bot_id,
                                                                                );
                                                                            }
                                                                        })
                                                                        .child(
                                                                            svg(icon!("x"))
                                                                                .size(px(13.0))
                                                                                .text_color(
                                                                                    theme::accent_red,
                                                                                ),
                                                                        )
                                                                }
                                                            },
                                                        )),
                                                )
                                        }
                                    },
                                ))),
                        )
                        // 4. Add Members (when other Bots exist outside this room)
                        .child(when(
                            move || {
                                active_room.with(|r| {
                                    r.as_ref()
                                        .is_some_and(|v| !v.available_to_add.is_empty())
                                })
                            },
                            {
                                let render_avatar = render_avatar.clone();
                                let on_add_member = on_add_member.clone();
                                move || {
                                    let render_avatar = render_avatar.clone();
                                    let on_add_member = on_add_member.clone();
                                    view()
                                        .w_full()
                                        .flex_col()
                                        .gap(px(theme::SPACING_XS))
                                        .child(surface::group_label(copy::text(
                                            "Add Bots",
                                            "添加 Bot 进群",
                                            "新增 Bot 進群",
                                        )))
                                        .child(
                                            view()
                                                .w_full()
                                                .flex_row()
                                                .flex_wrap()
                                                .gap(px(8.0))
                                                .child(each(
                                                    move || {
                                                        active_room.with(|r| {
                                                            r.as_ref()
                                                                .map(|v| v.available_to_add.clone())
                                                                .unwrap_or_default()
                                                        })
                                                    },
                                                    |m| m.bot_id.clone(),
                                                    move |candidate, _| {
                                                        let c = candidate.get_untracked();
                                                        let add_id = c.bot_id.clone();
                                                        let tid = format!(
                                                            "mobile-bot-room-add-member-{add_id}"
                                                        );
                                                        let on_add = on_add_member.clone();
                                                        let render_avatar = render_avatar.clone();
                                                        button()
                                                            .test_id(&tid)
                                                            .h(px(34.0))
                                                            .pl(px(6.0))
                                                            .pr(px(12.0))
                                                            .rounded_full()
                                                            .bg(theme::fill)
                                                            .flex_row()
                                                            .items_center()
                                                            .gap(px(6.0))
                                                            .active(|s| s.opacity(0.68))
                                                            .on_press(move || {
                                                                if let Some(rid) = active_room
                                                                    .with_untracked(|r| {
                                                                        r.as_ref().map(|v| {
                                                                            v.room_id.clone()
                                                                        })
                                                                    })
                                                                {
                                                                    crate::motion::tick();
                                                                    on_add(&rid, &add_id);
                                                                }
                                                            })
                                                            .child(render_bot_avatar(
                                                                &render_avatar,
                                                                &c.bot_id,
                                                                c.avatar_svg.as_deref(),
                                                                22.0,
                                                                false,
                                                            ))
                                                            .child(
                                                                text(c.name)
                                                                    .text_size(px(
                                                                        theme::font_caption(),
                                                                    ))
                                                                    .font_weight(FontWeight::MEDIUM)
                                                                    .text_color(theme::foreground),
                                                            )
                                                            .child(
                                                                svg(icon!("plus"))
                                                                    .size(px(12.0))
                                                                    .text_color(theme::primary),
                                                            )
                                                    },
                                                )),
                                        )
                                }
                            },
                        ))
                        // 5. Delete Group Room
                        .child(
                            button()
                                .test_id("mobile-bot-room-delete")
                                .w_full()
                                .h(px(44.0))
                                .rounded(px(theme::RADIUS_CARD))
                                .bg(theme::accent_red().opacity(0.12))
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap(px(8.0))
                                .active(|style| style.opacity(0.7))
                                .on_press(move || {
                                    let Some((rid, title)) = active_room.with_untracked(|r| {
                                        r.as_ref().map(|v| (v.room_id.clone(), v.title.clone()))
                                    }) else {
                                        return;
                                    };
                                    crate::motion::tick();
                                    let on_delete = on_delete.clone();
                                    confirm_delete_bot_room(title, move || {
                                        open.set(false);
                                        on_delete(&rid);
                                    });
                                })
                                .child(
                                    svg(icon!("trash-2"))
                                        .size(px(15.0))
                                        .text_color(theme::accent_red),
                                )
                                .child(
                                    text(copy::text("Delete group chat", "删除群聊", "刪除群聊"))
                                        .text_size(px(theme::font_detail()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::accent_red),
                                ),
                        ),
                ),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_room(mode: BotRoomReplyModeView) -> BotRoomActiveView {
        BotRoomActiveView {
            room_id: "room-1".to_owned(),
            title: "Release Crew".to_owned(),
            lead_bot_id: "bot-nova".to_owned(),
            last_addressed_bot_id: Some("bot-echo".to_owned()),
            reply_mode: mode,
            members: vec![
                BotRoomMemberView {
                    bot_id: "bot-nova".to_owned(),
                    name: "Nova".to_owned(),
                    avatar_svg: None,
                    expression_label: "Idle".to_owned(),
                    is_lead: true,
                    is_running: false,
                    is_paused: false,
                    is_remote: false,
                    instance_label: None,
                },
                BotRoomMemberView {
                    bot_id: "bot-echo".to_owned(),
                    name: "Echo".to_owned(),
                    avatar_svg: None,
                    expression_label: "Working".to_owned(),
                    is_lead: false,
                    is_running: true,
                    is_paused: false,
                    is_remote: false,
                    instance_label: None,
                },
            ],
            available_to_add: Vec::new(),
            unreachable_labels: Vec::new(),
        }
    }

    #[test]
    fn active_mention_query_and_apply_handle_typing_and_chip_insertion() {
        assert_eq!(active_mention_query(""), None);
        assert_eq!(active_mention_query("hello"), None);
        assert_eq!(active_mention_query("foo@bar"), None);
        assert_eq!(active_mention_query("@"), Some((0, String::new())));
        assert_eq!(active_mention_query("@No"), Some((0, "no".to_owned())));
        assert_eq!(active_mention_query("hey @Ec"), Some((4, "ec".to_owned())));
        assert_eq!(active_mention_query("hey @Echo check"), None);

        assert_eq!(apply_room_mention("hey @Ec", "Echo"), "hey @Echo ");
        assert_eq!(
            apply_room_mention("check logs", "Nova"),
            "check logs @Nova "
        );
        assert_eq!(apply_room_mention("", "everyone"), "@everyone ");
    }

    #[test]
    fn room_draft_audience_hint_reflects_mentions_and_reply_modes() {
        let prev = copy::preference();
        copy::set_preference(copy::LanguagePreference::English);

        let room_default = sample_room(BotRoomReplyModeView::DefaultBot);
        assert_eq!(
            room_draft_audience_hint(&room_default, "status?"),
            "Default reply: Echo"
        );
        assert_eq!(
            room_draft_audience_hint(&room_default, "@Nova please verify"),
            "Will wake: Nova"
        );
        assert_eq!(
            room_draft_audience_hint(&room_default, "@everyone standup"),
            "Will wake all 2 Bots"
        );

        let room_all = sample_room(BotRoomReplyModeView::All);
        assert_eq!(
            room_draft_audience_hint(&room_all, "thoughts?"),
            "All active Bots (2) may reply"
        );

        let room_mentions = sample_room(BotRoomReplyModeView::MentionsOnly);
        assert!(room_draft_audience_hint(&room_mentions, "hello").contains("Mentions only"));

        copy::set_preference(prev);
    }
}
