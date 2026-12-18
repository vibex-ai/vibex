//! Shared composer capabilities for Direct Bot and Group Room chats:
//! - Red circular Stop/Interrupt button & Queue-Send button when generating
//! - Staged attachment preview chips
//! - Pre-send queue tray (Send Now / Edit / Delete)
//! - Interactive `@` mention picker (Bots + Project Sessions) & `/` slash command picker
//! - Input history navigation (`Up`/`Down`)

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{BotAvatar, BotExpressionState, BotId, MessageAttachment, VibexSessionId};
use vibex_ui::inline_token::attachment_is_image;

use crate::{
    avatar::bot_avatar_circle,
    bridge::{
        BotComposerQueueItem, BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot,
    },
    controls::icon_btn,
    icons,
    inline_token::adapt_bot_color_for_surface,
    theme::{SpaceTheme, mix_hsla, with_alpha},
};

/// Active composer autocomplete mode derived from the current draft text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposerPopoverMode {
    Mention { trigger_start: usize, query: String },
    Slash { query: String },
}

/// Candidate displayed in the `@` mention picker popover.
#[derive(Debug, Clone)]
pub enum BotMentionCandidate {
    Everyone,
    Bot {
        id: BotId,
        name: String,
        slug: String,
        avatar: BotAvatar,
        is_room_member: bool,
    },
    Session {
        id: VibexSessionId,
        title: String,
        project_name: String,
    },
}

/// Built-in slash command surfaced in the `/` command picker popover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotSlashCommandKind {
    Btw,
    NewChat,
    Reset,
    Soul,
    Memory,
    TogglePause,
    Stop,
}

#[derive(Debug, Clone)]
pub struct BotSlashCommandItem {
    pub kind: BotSlashCommandKind,
    pub command: &'static str,
    pub label: &'static str,
    pub description: &'static str,
}

/// Per-stage sent-message history for `Up`/`Down` arrow recall.
#[derive(Debug, Clone, Default)]
pub struct ComposerHistoryState {
    pub entries: Vec<String>,
    pub cursor: Option<usize>,
    pub saved_draft: String,
}

impl ComposerHistoryState {
    pub fn record(&mut self, text: &str) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.entries.last().map(String::as_str) != Some(trimmed) {
            self.entries.push(trimmed.to_string());
            if self.entries.len() > 64 {
                self.entries.remove(0);
            }
        }
        self.cursor = None;
        self.saved_draft.clear();
    }

    pub fn navigate_up(&mut self, current_draft: &str) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }
        match self.cursor {
            None => {
                if !current_draft.trim().is_empty() {
                    return None;
                }
                self.saved_draft = current_draft.to_string();
                let idx = self.entries.len() - 1;
                self.cursor = Some(idx);
                self.entries.get(idx).cloned()
            }
            Some(idx) if idx > 0 => {
                let next = idx - 1;
                self.cursor = Some(next);
                self.entries.get(next).cloned()
            }
            Some(_) => None,
        }
    }

    pub fn navigate_down(&mut self) -> Option<String> {
        let idx = self.cursor?;
        if idx + 1 < self.entries.len() {
            let next = idx + 1;
            self.cursor = Some(next);
            self.entries.get(next).cloned()
        } else {
            self.cursor = None;
            Some(std::mem::take(&mut self.saved_draft))
        }
    }

    pub fn reset_cursor(&mut self) {
        self.cursor = None;
        self.saved_draft.clear();
    }
}

/// Detects an active trailing `@query` trigger at the end of `text`.
pub fn active_at_mention_query(text: &str) -> Option<(usize, &str)> {
    let at_pos = text.rfind('@')?;
    if at_pos > 0 {
        let prev = text[..at_pos].chars().next_back()?;
        if !prev.is_whitespace() && !matches!(prev, '(' | '[' | '{' | ',' | '，' | '：' | ':') {
            return None;
        }
    }
    let query = &text[at_pos + 1..];
    if query.chars().any(char::is_whitespace) || query.len() > 48 {
        return None;
    }
    Some((at_pos, query))
}

/// Detects an active leading `/query` slash command trigger when `text` starts
/// with `/` and contains no whitespace yet.
pub fn active_slash_command_query(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('/')?;
    if rest.chars().any(char::is_whitespace) || rest.len() > 32 {
        return None;
    }
    Some(rest)
}

/// Detects whether the current draft should show the `@` mention or `/` slash
/// command popover.
pub fn detect_composer_popover(text: &str) -> Option<ComposerPopoverMode> {
    if let Some(query) = active_slash_command_query(text) {
        return Some(ComposerPopoverMode::Slash {
            query: query.to_string(),
        });
    }
    if let Some((trigger_start, query)) = active_at_mention_query(text) {
        return Some(ComposerPopoverMode::Mention {
            trigger_start,
            query: query.to_string(),
        });
    }
    None
}

/// Filters `@` mention candidates (Bots + Project Sessions). When
/// `room_member_ids` is non-empty, `@everyone` and room member Bots appear first.
pub fn filter_mention_candidates(
    snap: &BotSpaceSnapshot,
    room_member_ids: Option<&[BotId]>,
    query: &str,
) -> Vec<BotMentionCandidate> {
    let needle = query.trim().to_lowercase();
    let mut out = Vec::new();

    if let Some(members) = room_member_ids {
        if needle.is_empty()
            || "everyone".contains(&needle)
            || "all".contains(&needle)
            || "所有人".contains(&needle)
        {
            out.push(BotMentionCandidate::Everyone);
        }
        // Room members first
        for mid in members {
            if let Some(status) = snap
                .statuses
                .iter()
                .find(|s| &s.bot.id == mid && s.bot.archived_at_ms.is_none())
                && matches_query(&needle, &[&status.bot.name, &status.bot.slug])
            {
                out.push(BotMentionCandidate::Bot {
                    id: status.bot.id.clone(),
                    name: status.bot.name.clone(),
                    slug: status.bot.slug.clone(),
                    avatar: status.bot.avatar.clone(),
                    is_room_member: true,
                });
            }
        }
    }

    // Remaining active Bots
    for status in &snap.statuses {
        if status.bot.archived_at_ms.is_some() {
            continue;
        }
        if room_member_ids.is_some_and(|m| m.contains(&status.bot.id)) {
            continue;
        }
        if matches_query(&needle, &[&status.bot.name, &status.bot.slug]) {
            out.push(BotMentionCandidate::Bot {
                id: status.bot.id.clone(),
                name: status.bot.name.clone(),
                slug: status.bot.slug.clone(),
                avatar: status.bot.avatar.clone(),
                is_room_member: false,
            });
        }
    }

    // Non-Bot Project Sessions
    for sess in &snap.mention_sessions {
        if matches_query(
            &needle,
            &[&sess.title, &sess.project_name, sess.id.as_str()],
        ) {
            out.push(BotMentionCandidate::Session {
                id: sess.id.clone(),
                title: sess.title.clone(),
                project_name: sess.project_name.clone(),
            });
        }
    }

    out.truncate(12);
    out
}

/// Filters built-in Bot slash commands for the `/` picker.
pub fn filter_slash_commands(
    is_direct: bool,
    is_paused: bool,
    is_generating: bool,
    query: &str,
    locale: BotSpaceLocale,
) -> Vec<BotSlashCommandItem> {
    let needle = query.trim().to_lowercase();
    let mut items = Vec::new();
    if is_direct {
        items.push(BotSlashCommandItem {
            kind: BotSlashCommandKind::Btw,
            command: "/btw",
            label: locale.tr("Quick side question", "临时插问", "臨時插問"),
            description: locale.tr(
                "Ask a quick side question without altering the main thread",
                "不打断主线上下文快速提问",
                "不打斷主線上下文快速提問",
            ),
        });
        items.push(BotSlashCommandItem {
            kind: BotSlashCommandKind::NewChat,
            command: "/new",
            label: locale.tr("New topic", "新建话题", "新建話題"),
            description: locale.tr(
                "Start a parallel direct topic while keeping your other topics active",
                "开启新的并行直接话题，其余话题保持活跃",
                "開啟新的並行直接話題，其餘話題保持活躍",
            ),
        });
        if !is_generating {
            items.push(BotSlashCommandItem {
                kind: BotSlashCommandKind::Reset,
                command: "/reset",
                label: locale.tr("Reset context", "重置上下文", "重設上下文"),
                description: locale.tr(
                    "Start a fresh session on your next message (keeps history and memory)",
                    "下条消息起使用全新上下文（保留聊天记录与记忆）",
                    "下則訊息起使用全新上下文（保留聊天紀錄與記憶）",
                ),
            });
        }
        items.push(BotSlashCommandItem {
            kind: BotSlashCommandKind::Soul,
            command: "/soul",
            label: locale.tr(
                "Open SOUL.md",
                "打开人格文档 SOUL.md",
                "開啟人格文件 SOUL.md",
            ),
            description: locale.tr(
                "Read or edit this Bot's SOUL.md in the right inspector",
                "在右侧边栏阅读或编辑 SOUL.md",
                "在右側邊欄閱讀或編輯 SOUL.md",
            ),
        });
        items.push(BotSlashCommandItem {
            kind: BotSlashCommandKind::Memory,
            command: "/memory",
            label: locale.tr(
                "Open MEMORY.md",
                "打开记忆文档 MEMORY.md",
                "開啟記憶文件 MEMORY.md",
            ),
            description: locale.tr(
                "Read or edit this Bot's MEMORY.md in the right inspector",
                "在右侧边栏阅读或编辑 MEMORY.md",
                "在右側邊欄閱讀或編輯 MEMORY.md",
            ),
        });
        items.push(BotSlashCommandItem {
            kind: BotSlashCommandKind::TogglePause,
            command: if is_paused { "/resume" } else { "/pause" },
            label: if is_paused {
                locale.tr("Resume Bot", "恢复运行", "恢復執行")
            } else {
                locale.tr("Pause Bot", "暂停运行", "暫停執行")
            },
            description: if is_paused {
                locale.tr(
                    "Resume this Bot's autonomous routines and replies",
                    "恢复该 Bot 的自动响应与例行任务",
                    "恢復該 Bot 的自動回覆與例行任務",
                )
            } else {
                locale.tr(
                    "Temporarily pause this Bot",
                    "暂时挂起该 Bot 的自动响应",
                    "暫時掛起該 Bot 的自動回覆",
                )
            },
        });
    }
    if is_generating {
        items.push(BotSlashCommandItem {
            kind: BotSlashCommandKind::Stop,
            command: "/stop",
            label: locale.tr("Stop generation", "终止当前回复", "終止目前回覆"),
            description: locale.tr(
                "Interrupt the active turn immediately",
                "立即中止正在生成中的回复",
                "立即中止正在生成中的回覆",
            ),
        });
    }

    items
        .into_iter()
        .filter(|item| {
            needle.is_empty()
                || item.command.trim_start_matches('/').contains(&needle)
                || item.label.to_lowercase().contains(&needle)
        })
        .collect()
}

fn matches_query(needle: &str, haystacks: &[&str]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystacks.iter().any(|h| h.to_lowercase().contains(needle))
}

/// Inserts a chosen `@` mention candidate replacing `text[trigger_start..]`.
pub fn apply_mention_insertion(
    text: &str,
    trigger_start: usize,
    candidate: &BotMentionCandidate,
) -> String {
    let prefix = text.get(..trigger_start).unwrap_or(text);
    let inserted = match candidate {
        BotMentionCandidate::Everyone => "@everyone ".to_string(),
        BotMentionCandidate::Bot { name, .. } => format!("@{name} "),
        BotMentionCandidate::Session { id, .. } => format!("vibex://session/{} ", id.as_str()),
    };
    format!("{prefix}{inserted}")
}

/// Renders the trailing send / queue-send / red-stop action cluster inside the
/// composer pill.
pub fn render_composer_action_buttons(
    theme: SpaceTheme,
    is_generating: bool,
    has_draft: bool,
    on_send: impl Fn() + 'static,
    on_stop: impl Fn() + 'static,
) -> impl IntoElement {
    let disabled_fill = mix_hsla(theme.fg, theme.input_bg, 0.62);
    let disabled_ink = with_alpha(theme.fg, 0.50);
    let hover_fill = mix_hsla(theme.fg, theme.canvas_bg, 0.12);
    let active_fill = mix_hsla(theme.fg, theme.canvas_bg, 0.20);

    let stop_bg = with_alpha(theme.danger, if theme.dark { 0.20 } else { 0.14 });
    let stop_hover_bg = with_alpha(theme.danger, if theme.dark { 0.30 } else { 0.22 });

    let mut row = view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(5.0));

    if is_generating {
        if has_draft {
            row = row.child(
                button()
                    .on_press(on_send)
                    .size(px(30.0))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(theme.fg)
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .transition_all()
                    .duration(140.0)
                    .ease_out()
                    .hover(move |s| s.bg(hover_fill).scale(1.04))
                    .active(move |s| s.bg(active_fill).scale(0.93))
                    .child(
                        svg(icons::arrow_up())
                            .size(px(15.0))
                            .text_color(theme.canvas_bg),
                    ),
            );
        }
        row = row.child(
            button()
                .on_press(on_stop)
                .size(px(30.0))
                .flex_shrink_0()
                .rounded_full()
                .bg(stop_bg)
                .border_1()
                .border_color(with_alpha(theme.danger, 0.32))
                .items_center()
                .justify_center()
                .cursor_pointer()
                .transition_all()
                .duration(140.0)
                .ease_out()
                .hover(move |s| s.bg(stop_hover_bg).scale(1.04))
                .active(|s| s.scale(0.93))
                .child(
                    svg(icons::stop_square())
                        .size(px(13.5))
                        .text_color(theme.danger),
                ),
        );
    } else {
        row = row.child(
            button()
                .disabled(!has_draft)
                .on_press(on_send)
                .size(px(30.0))
                .flex_shrink_0()
                .rounded_full()
                .bg(if has_draft { theme.fg } else { disabled_fill })
                .items_center()
                .justify_center()
                .cursor_pointer()
                .transition_all()
                .duration(140.0)
                .ease_out()
                .hover(move |s| {
                    if has_draft {
                        s.bg(hover_fill).scale(1.04)
                    } else {
                        s
                    }
                })
                .active(move |s| {
                    if has_draft {
                        s.bg(active_fill).scale(0.93)
                    } else {
                        s
                    }
                })
                .child(
                    svg(icons::arrow_up())
                        .size(px(15.0))
                        .text_color(if has_draft {
                            theme.canvas_bg
                        } else {
                            disabled_ink
                        }),
                ),
        );
    }

    row
}

/// Renders staged attachment chips inside the composer pill (with preview click
/// and `×` remove button).
pub fn render_staged_attachments_strip(
    scope_key: &str,
    attachments: &[MessageAttachment],
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    let mut row = view()
        .w_full()
        .min_w(px(0.0))
        .pb(px(4.0))
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0));

    for (idx, att) in attachments.iter().enumerate() {
        let is_img = attachment_is_image(att);
        let accent: Hsla = if is_img {
            if theme.dark {
                rgb(0x4ADE80).into()
            } else {
                rgb(0x16A34A).into()
            }
        } else if theme.dark {
            rgb(0x22D3EE).into()
        } else {
            rgb(0x0891B2).into()
        };
        let b_prev = bridge.clone();
        let b_rem = bridge.clone();
        let sk_prev = scope_key.to_string();
        let sk_rem = scope_key.to_string();

        row = row.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .pl(px(8.0))
                .pr(px(4.0))
                .py(px(3.0))
                .max_w(px(220.0))
                .rounded(px(8.0))
                .bg(with_alpha(accent, 0.12))
                .border_1()
                .border_color(with_alpha(accent, 0.24))
                .child(
                    button()
                        .on_press(move || {
                            b_prev.send(BotSpaceCommand::PreviewComposerAttachment {
                                scope_key: sk_prev.clone(),
                                index: idx,
                            });
                        })
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .cursor_pointer()
                        .child(
                            svg(if is_img {
                                icons::image_frame()
                            } else {
                                icons::file_text()
                            })
                            .size(px(12.5))
                            .flex_shrink_0()
                            .text_color(accent),
                        )
                        .child(
                            text(att.label.clone())
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(accent)
                                .truncate(),
                        ),
                )
                .child(icon_btn(
                    icons::x_mark(),
                    18.0,
                    10.5,
                    with_alpha(accent, 0.8),
                    with_alpha(accent, 0.16),
                    None,
                    move || {
                        b_rem.send(BotSpaceCommand::RemoveComposerAttachment {
                            scope_key: sk_rem.clone(),
                            index: idx,
                        });
                    },
                )),
        );
    }

    row
}

/// Renders the docked pre-send queue tray above the composer pill with Send Now,
/// Edit, and Delete controls.
#[allow(clippy::too_many_arguments)]
pub fn render_composer_queue_tray(
    scope_key: &str,
    items: &[BotComposerQueueItem],
    paused: bool,
    steering_queue_id: Option<u64>,
    content_max_w: Length,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    composer_text: Signal<String>,
) -> impl IntoElement {
    let header_title = locale.tr_fmt(
        "Queued · {count}",
        "待发送队列 · {count}",
        "待傳送佇列 · {count}",
        &[("count", items.len().to_string())],
    );
    let steering_in_flight = steering_queue_id.is_some();

    let mut list = view().w_full().gap(px(4.0));
    for item in items {
        let qid = item.id;
        let is_steering_this_item = steering_queue_id == Some(qid);
        let b_now = bridge.clone();
        let b_edit = bridge.clone();
        let b_del = bridge.clone();
        let sk_now = scope_key.to_string();
        let sk_edit = scope_key.to_string();
        let sk_del = scope_key.to_string();
        let edit_text = item.text.clone();
        let edit_atts = item.attachments.clone();

        let preview_text = if item.text.trim().is_empty() {
            locale.tr_fmt(
                "{count} attachment(s)",
                "{count} 个附件",
                "{count} 個附件",
                &[("count", item.attachments.len().to_string())],
            )
        } else {
            item.text.replace('\n', " ")
        };

        let mut row = view()
            .w_full()
            .min_w(px(0.0))
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(10.0))
            .bg(if is_steering_this_item {
                theme.surface_hover
            } else {
                theme.surface_subtle
            })
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(
                text(preview_text)
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(12.0))
                    .text_color(theme.fg_secondary)
                    .truncate(),
            );

        if !item.attachments.is_empty() && !item.text.trim().is_empty() {
            row = row.child(
                view()
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .gap(px(3.0))
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded_full()
                    .bg(theme.surface_hover)
                    .child(
                        svg(icons::paperclip())
                            .size(px(10.5))
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        text(item.attachments.len().to_string())
                            .text_size(px(10.5))
                            .text_color(theme.fg_muted),
                    ),
            );
        }

        let send_now_btn = button()
            .disabled(steering_in_flight)
            .on_press(move || {
                b_now.send(BotSpaceCommand::SendQueuedMessageNow {
                    scope_key: sk_now.clone(),
                    queue_id: qid,
                });
            })
            .size(px(22.0))
            .flex_shrink_0()
            .rounded_full()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .transition_all()
            .duration(140.0)
            .ease_out()
            .hover(move |s| s.bg(theme.surface_hover))
            .active(|s| s.scale(0.92).opacity(0.8))
            .disabled_style(|s| s.opacity(0.42))
            .child(
                svg(icons::arrow_up())
                    .size(px(12.0))
                    .text_color(if steering_in_flight {
                        theme.fg_muted
                    } else {
                        theme.primary
                    }),
            );

        let edit_btn = button()
            .disabled(is_steering_this_item)
            .on_press(move || {
                composer_text.set(edit_text.clone());
                if !edit_atts.is_empty() {
                    b_edit.send(BotSpaceCommand::RestoreComposerAttachments {
                        scope_key: sk_edit.clone(),
                        attachments: edit_atts.clone(),
                    });
                }
                b_edit.send(BotSpaceCommand::RemoveQueuedMessage {
                    scope_key: sk_edit.clone(),
                    queue_id: qid,
                });
            })
            .size(px(22.0))
            .flex_shrink_0()
            .rounded_full()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .transition_all()
            .duration(140.0)
            .ease_out()
            .hover(move |s| s.bg(theme.surface_hover))
            .active(|s| s.scale(0.92).opacity(0.8))
            .disabled_style(|s| s.opacity(0.35))
            .child(
                svg(icons::edit_pencil())
                    .size(px(11.5))
                    .text_color(theme.fg_muted),
            );

        let del_hover_bg = with_alpha(theme.danger, 0.14);
        let delete_btn = button()
            .disabled(is_steering_this_item)
            .on_press(move || {
                b_del.send(BotSpaceCommand::RemoveQueuedMessage {
                    scope_key: sk_del.clone(),
                    queue_id: qid,
                });
            })
            .size(px(22.0))
            .flex_shrink_0()
            .rounded_full()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .transition_all()
            .duration(140.0)
            .ease_out()
            .hover(move |s| s.bg(del_hover_bg))
            .active(|s| s.scale(0.92).opacity(0.8))
            .disabled_style(|s| s.opacity(0.35))
            .child(
                svg(icons::trash())
                    .size(px(11.5))
                    .text_color(theme.fg_muted),
            );

        row = row.child(
            view()
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .child(send_now_btn)
                .child(edit_btn)
                .child(delete_btn),
        );

        list = list.child(row);
    }

    let mut header = view()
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
                    svg(icons::clock())
                        .size(px(12.0))
                        .text_color(theme.fg_muted),
                )
                .child(
                    text(header_title)
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted),
                ),
        );

    if steering_in_flight {
        header = header.child(
            text(locale.tr("Sending now…", "正在立即发送…", "正在立即傳送…"))
                .text_size(px(10.5))
                .text_color(theme.primary),
        );
    } else if paused {
        header = header.child(
            text(locale.tr(
                "Paused after Stop · click ↑ to send",
                "已暂停自动发送 · 点击 ↑ 立即发送",
                "已暫停自動傳送 · 點擊 ↑ 立即傳送",
            ))
            .text_size(px(10.5))
            .text_color(theme.warning),
        );
    }

    view()
        .w_full()
        .max_w(content_max_w)
        .mb(px(6.0))
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(14.0))
        .bg(theme.surface_card)
        .border_1()
        .border_color(theme.border_subtle)
        .gap(px(6.0))
        .child(header)
        .child(list)
}

/// Renders the floating `@` mention autocomplete card above the composer.
pub fn render_mention_popover_card(
    candidates: &[BotMentionCandidate],
    selected_idx: usize,
    content_max_w: Length,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    on_pick: impl Fn(BotMentionCandidate) + Clone + 'static,
) -> impl IntoElement {
    let mut rows = view().w_full().gap(px(2.0));
    for (idx, cand) in candidates.iter().enumerate() {
        let is_selected = idx == selected_idx;
        let pick_fn = on_pick.clone();
        let cand_clone = cand.clone();

        let row_bg = if is_selected {
            theme.surface_active
        } else {
            with_alpha(theme.surface_hover, 0.0)
        };

        let content: AnyElement = match cand {
            BotMentionCandidate::Everyone => view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    view()
                        .size(px(22.0))
                        .rounded_full()
                        .bg(theme.surface_subtle)
                        .items_center()
                        .justify_center()
                        .child(
                            svg(icons::users())
                                .size(px(12.5))
                                .text_color(theme.fg_secondary),
                        ),
                )
                .child(
                    text("@everyone")
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                )
                .child(
                    text(locale.tr("All group members", "唤醒群内全员", "喚醒群內全員"))
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted)
                        .truncate(),
                )
                .into_element(),
            BotMentionCandidate::Bot {
                name,
                avatar,
                is_room_member,
                ..
            } => {
                let bot_color = adapt_bot_color_for_surface(avatar.tile_color, theme.dark);
                let mut inner = view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(bot_avatar_circle(
                        avatar,
                        BotExpressionState::Idle,
                        22.0,
                        theme.dark,
                        false,
                    ))
                    .child(
                        text(format!("@{name}"))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bot_color)
                            .truncate(),
                    );
                inner = inner.child(
                    text(if *is_room_member {
                        locale.tr("Member", "群成员", "群成員")
                    } else {
                        "Bot"
                    })
                    .text_size(px(10.5))
                    .text_color(theme.fg_muted),
                );
                inner.into_element()
            }
            BotMentionCandidate::Session {
                title,
                project_name,
                ..
            } => {
                let session_color: Hsla = if theme.dark {
                    rgb(0xC084FC).into()
                } else {
                    rgb(0x7C3AED).into()
                };
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        view()
                            .size(px(22.0))
                            .rounded(px(6.0))
                            .bg(with_alpha(session_color, 0.14))
                            .items_center()
                            .justify_center()
                            .child(
                                svg(icons::message_circle())
                                    .size(px(12.5))
                                    .text_color(session_color),
                            ),
                    )
                    .child(
                        text(title.clone())
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg)
                            .truncate(),
                    )
                    .child(
                        text(project_name.clone())
                            .flex_shrink_0()
                            .text_size(px(10.5))
                            .text_color(session_color),
                    )
                    .into_element()
            }
        };

        rows = rows.child(
            button()
                .on_press(move || pick_fn(cand_clone.clone()))
                .w_full()
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(9.0))
                .bg(row_bg)
                .hover(move |s| s.bg(theme.surface_hover))
                .flex_row()
                .items_center()
                .cursor_pointer()
                .child(content),
        );
    }

    view()
        .w_full()
        .max_w(content_max_w)
        .flex_row()
        .justify_start()
        .child(
            view()
                .w(px(340.0))
                .max_h(px(280.0))
                .p(px(6.0))
                .rounded(px(14.0))
                .bg(theme.surface_elevated)
                .border_1()
                .border_color(theme.border)
                .shadow_xl()
                .on_press(|| {})
                .child(
                    view()
                        .px(px(8.0))
                        .pb(px(4.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr(
                                "Mention Bot or Session",
                                "引用 Bot 或项目会话",
                                "引用 Bot 或專案工作階段",
                            ))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted),
                        )
                        .child(
                            text("↑↓ · Enter / Tab")
                                .text_size(px(10.0))
                                .text_color(theme.fg_muted),
                        ),
                )
                .child(scroll().max_h(px(240.0)).child(rows)),
        )
}

/// Renders the floating `/` slash command picker card above the composer.
pub fn render_slash_popover_card(
    items: &[BotSlashCommandItem],
    selected_idx: usize,
    content_max_w: Length,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    on_pick: impl Fn(BotSlashCommandKind) + Clone + 'static,
) -> impl IntoElement {
    let cmd_accent: Hsla = if theme.dark {
        rgb(0xFBBF24).into()
    } else {
        rgb(0xD97706).into()
    };

    let mut rows = view().w_full().gap(px(2.0));
    for (idx, item) in items.iter().enumerate() {
        let is_selected = idx == selected_idx;
        let pick_fn = on_pick.clone();
        let kind = item.kind.clone();
        let row_bg = if is_selected {
            theme.surface_active
        } else {
            with_alpha(theme.surface_hover, 0.0)
        };

        rows = rows.child(
            button()
                .on_press(move || pick_fn(kind.clone()))
                .w_full()
                .px(px(9.0))
                .py(px(6.5))
                .rounded(px(9.0))
                .bg(row_bg)
                .hover(move |s| s.bg(theme.surface_hover))
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .cursor_pointer()
                .child(
                    text(item.command)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(12.5))
                        .text_color(cmd_accent)
                        .w(px(68.0))
                        .flex_shrink_0(),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(1.0))
                        .child(
                            text(item.label)
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            text(item.description)
                                .text_size(px(10.5))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                ),
        );
    }

    view()
        .w_full()
        .max_w(content_max_w)
        .flex_row()
        .justify_start()
        .child(
            view()
                .w(px(340.0))
                .p(px(6.0))
                .rounded(px(14.0))
                .bg(theme.surface_elevated)
                .border_1()
                .border_color(theme.border)
                .shadow_xl()
                .on_press(|| {})
                .child(
                    view()
                        .px(px(8.0))
                        .pb(px(4.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr("Bot commands", "Bot 快捷命令", "Bot 快捷命令"))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            text("↑↓ · Enter / Tab")
                                .text_size(px(10.0))
                                .text_color(theme.fg_muted),
                        ),
                )
                .child(rows),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::BotMentionSessionChoice;
    use vibex_core::AgentSessionState;

    #[test]
    fn active_at_mention_query_detects_trailing_trigger() {
        assert_eq!(active_at_mention_query("@"), Some((0, "")));
        assert_eq!(active_at_mention_query("hello @小猫"), Some((6, "小猫")));
        assert_eq!(active_at_mention_query("hello @小猫 "), None);
        assert_eq!(active_at_mention_query("foo@bar.com"), None);
    }

    #[test]
    fn active_slash_command_query_only_triggers_at_start() {
        assert_eq!(active_slash_command_query("/"), Some(""));
        assert_eq!(active_slash_command_query("/bt"), Some("bt"));
        assert_eq!(active_slash_command_query("/btw hello"), None);
        assert_eq!(active_slash_command_query("say /btw"), None);
    }

    #[test]
    fn mention_insertion_replaces_trigger_cleanly() {
        let sess = BotMentionCandidate::Session {
            id: VibexSessionId::parse("session_99").unwrap(),
            title: "Build".into(),
            project_name: "vibex".into(),
        };
        assert_eq!(
            apply_mention_insertion("please check @bui", 13, &sess),
            "please check vibex://session/session_99 "
        );
    }

    #[test]
    fn composer_history_cycles_up_and_down_preserving_draft() {
        let mut h = ComposerHistoryState::default();
        h.record("first");
        h.record("second");
        assert_eq!(h.navigate_up("typing"), None);
        assert_eq!(h.navigate_up(""), Some("second".into()));
        assert_eq!(h.navigate_up("second"), Some("first".into()));
        assert_eq!(h.navigate_up("first"), None);
        assert_eq!(h.navigate_down(), Some("second".into()));
        assert_eq!(h.navigate_down(), Some(String::new()));
    }

    #[test]
    fn filter_mention_candidates_includes_sessions() {
        let mut snap = BotSpaceSnapshot::default();
        snap.mention_sessions.push(BotMentionSessionChoice {
            id: VibexSessionId::parse("session_1").unwrap(),
            title: "Fix login".into(),
            project_name: "web".into(),
            state: AgentSessionState::Idle,
            updated_at_ms: 100,
        });
        let hits = filter_mention_candidates(&snap, None, "login");
        assert_eq!(hits.len(), 1);
        assert!(matches!(hits[0], BotMentionCandidate::Session { .. }));
    }

    #[test]
    fn filter_slash_commands_shows_reset_only_in_idle_direct_chats() {
        let idle_direct = filter_slash_commands(true, false, false, "", BotSpaceLocale::En);
        assert!(
            idle_direct
                .iter()
                .any(|item| item.kind == BotSlashCommandKind::Reset && item.command == "/reset"),
            "idle direct chat should expose /reset"
        );
        let filtered_zh = filter_slash_commands(true, false, false, "res", BotSpaceLocale::ZhCn);
        assert_eq!(filtered_zh.len(), 1);
        assert_eq!(filtered_zh[0].kind, BotSlashCommandKind::Reset);
        assert_eq!(filtered_zh[0].label, "重置上下文");

        let busy_direct = filter_slash_commands(true, false, true, "", BotSpaceLocale::En);
        assert!(
            !busy_direct
                .iter()
                .any(|item| item.kind == BotSlashCommandKind::Reset),
            "generating direct chat must hide /reset"
        );
        assert!(
            busy_direct
                .iter()
                .any(|item| item.kind == BotSlashCommandKind::Stop),
            "generating direct chat should still expose /stop"
        );

        let idle_room = filter_slash_commands(false, false, false, "", BotSpaceLocale::En);
        assert!(
            !idle_room
                .iter()
                .any(|item| item.kind == BotSlashCommandKind::Reset),
            "group room must not expose /reset"
        );
        let busy_room = filter_slash_commands(false, false, true, "", BotSpaceLocale::En);
        assert!(
            !busy_room
                .iter()
                .any(|item| item.kind == BotSlashCommandKind::Reset),
            "generating group room must not expose /reset"
        );
    }
}
