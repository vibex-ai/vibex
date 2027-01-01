//! Shared composer capabilities for Direct Bot and Group Room chats:
//! - Red circular Stop/Interrupt button & Queue-Send button when generating
//! - Staged attachment preview chips
//! - Pre-send queue tray (Send Now / Edit / Delete)
//! - Interactive `@` mention picker (Bots + Project Sessions) & `/` slash command picker
//! - Input history navigation (`Up`/`Down`)

use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet, VecDeque},
    io::Read as _,
    ops::Range,
    rc::Rc,
    sync::{Arc, Mutex, OnceLock},
};

use nsh_base::{button, tooltip};
use nsh_core::prelude::*;
use vibex_core::{BotAvatar, BotExpressionState, BotId, MessageAttachment, VibexSessionId};
use vibex_ui::inline_token::{
    InlineTokenKind, KnownInlineEntity, attachment_is_image, classify_attachment,
};

use crate::{
    avatar::bot_avatar_circle,
    bridge::{
        BotComposerQueueItem, BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot,
    },
    icons,
    inline_token::{
        BotTokenVisual, QUEUE_ITEM_LINE_HEIGHT_PX, QUEUE_ITEM_MAX_LINES, QUEUE_ITEM_TEXT_SIZE_PX,
        UserMessageInlineSegment, adapt_bot_color_for_surface, attachment_preview_image_src,
        attachment_preview_local_path, queue_item_has_inline_tokens,
        render_queue_item_inline_content_with_tokens, semantic_token_color,
        trim_message_preserving_inline_offsets, user_message_inline_segments,
        utf16_offset_to_byte_index,
    },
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
    ColleagueBot {
        instance_id: String,
        instance_label: String,
        bot_id: BotId,
        bot_name: String,
        online: bool,
    },
    CloudAssistant {
        bot_id: BotId,
        name: String,
        slug: String,
        service_name: String,
        ready: bool,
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

    // Remaining active local Bots
    for status in &snap.statuses {
        if status.bot.archived_at_ms.is_some()
            || status.bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant
        {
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

    // Connected Cloud Assistants (`Cloud Assistants` dedicated mention group)
    for status in &snap.statuses {
        if status.bot.archived_at_ms.is_some()
            || status.bot.backing_kind != vibex_core::BotBackingKind::CloudAssistant
        {
            continue;
        }
        let account = crate::cloud_assistant::account_for_bot(snap, &status.bot.id);
        let service_name = account
            .map(|a| a.connector_display_name.clone())
            .unwrap_or_else(|| "Cloud".to_string());
        let ready = account.is_some_and(|a| a.connection_state.accepts_dispatch());
        if matches_query(
            &needle,
            &[&status.bot.name, &status.bot.slug, &service_name],
        ) {
            out.push(BotMentionCandidate::CloudAssistant {
                bot_id: status.bot.id.clone(),
                name: status.bot.name.clone(),
                slug: status.bot.slug.clone(),
                service_name,
                ready,
            });
        }
    }

    // Discoverable Colleague Bots (`Linked Colleagues` quiet second group)
    for peer in &snap.peer_instances {
        if peer.trust_tier != vibex_core::PeerTrustTier::RestrictedPeer {
            continue;
        }
        if let Some(peer_bots) = snap.remote_peer_bots.get(&peer.instance_id) {
            for rbot in peer_bots {
                if matches_query(
                    &needle,
                    &[
                        &rbot.name,
                        &rbot.slug,
                        &peer.display_name,
                        &peer.instance_id,
                    ],
                ) {
                    out.push(BotMentionCandidate::ColleagueBot {
                        instance_id: peer.instance_id.clone(),
                        instance_label: peer.display_name.clone(),
                        bot_id: rbot.bot_id.clone(),
                        bot_name: rbot.name.clone(),
                        online: peer.online,
                    });
                }
            }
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

/// Filters built-in slash commands applicable to a connected Cloud Assistant
/// direct chat (`/pause`/`/resume`, plus `/stop` when a turn is in flight and
/// the connector supports cancellation). Excludes local-only `/btw`, `/new`,
/// `/reset`, `/soul`, and `/memory`.
pub fn filter_cloud_slash_commands(
    is_paused: bool,
    is_generating: bool,
    can_cancel: bool,
    query: &str,
    locale: BotSpaceLocale,
) -> Vec<BotSlashCommandItem> {
    let needle = query.trim().to_lowercase();
    let mut items = vec![BotSlashCommandItem {
        kind: BotSlashCommandKind::TogglePause,
        command: if is_paused { "/resume" } else { "/pause" },
        label: if is_paused {
            locale.tr("Resume sync", "恢复同步", "恢復同步")
        } else {
            locale.tr("Pause sync", "暂停同步", "暫停同步")
        },
        description: if is_paused {
            locale.tr(
                "Resume syncing and messaging with this Cloud Assistant",
                "恢复该云端助手的同步与对话",
                "恢復該雲端助手的同步與對話",
            )
        } else {
            locale.tr(
                "Temporarily pause syncing with this Cloud Assistant",
                "暂时暂停该云端助手的同步",
                "暫時暫停該雲端助手的同步",
            )
        },
    }];
    if is_generating && can_cancel {
        items.push(BotSlashCommandItem {
            kind: BotSlashCommandKind::Stop,
            command: "/stop",
            label: locale.tr("Stop generation", "终止当前回复", "終止目前回覆"),
            description: locale.tr(
                "Cancel the active cloud turn immediately",
                "立即中止云端正在生成中的回复",
                "立即中止雲端正在生成中的回覆",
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
        BotMentionCandidate::ColleagueBot { bot_name, .. } => format!("@{bot_name} "),
        BotMentionCandidate::CloudAssistant { name, .. } => format!("@{name} "),
        BotMentionCandidate::Session { id, .. } => format!("vibex://session/{} ", id.as_str()),
    };
    format!("{prefix}{inserted}")
}

/// Renders the trailing send / queue-send / red-stop action cluster inside the
/// composer pill.
pub fn render_composer_action_buttons(
    key_prefix: String,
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
    let send_key = format!("{key_prefix}:send");

    let mut row = view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(5.0));

    if is_generating {
        if has_draft {
            let send_hover = crate::animated_icon::BotIconHover::new(send_key.clone());
            let send_enter_hover = send_hover.clone();
            let send_leave_hover = send_hover.clone();
            row = row.child(
                button()
                    .on_press(on_send)
                    .on_mouse_enter(move |_ev: &MouseEvent| send_enter_hover.enter())
                    .on_mouse_leave(move |_ev: &MouseEvent| send_leave_hover.leave())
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
                    .child(crate::animated_icon::bot_animated_icon(
                        crate::animated_icon::BotAnimatedIconKind::ArrowUp,
                        send_hover,
                        15.0,
                        theme.canvas_bg,
                    )),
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
        let send_hover = crate::animated_icon::BotIconHover::new(send_key);
        let send_enter_hover = send_hover.clone();
        let send_leave_hover = send_hover.clone();
        row = row.child(
            button()
                .disabled(!has_draft)
                .on_press(on_send)
                .on_mouse_enter(move |_ev: &MouseEvent| send_enter_hover.enter())
                .on_mouse_leave(move |_ev: &MouseEvent| send_leave_hover.leave())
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
                .child(crate::animated_icon::bot_animated_icon(
                    crate::animated_icon::BotAnimatedIconKind::ArrowUp,
                    send_hover,
                    15.0,
                    if has_draft {
                        theme.canvas_bg
                    } else {
                        disabled_ink
                    },
                )),
        );
    }

    row
}

/// Prefix shared by non-breaking ASCII inline attachment markers inside the
/// Bot composer text buffer (`vbx_<hex6>_<dots>_`).
const INLINE_ATTACHMENT_MARKER_PREFIX: &str = "vbx_";
/// Minimum painted width (pt) of an inline attachment chip.
pub const INLINE_ATTACHMENT_MIN_PILL_WIDTH: f32 = 72.0;
/// Maximum painted width (pt) of an inline attachment chip before truncating its label.
pub const INLINE_ATTACHMENT_MAX_PILL_WIDTH: f32 = 260.0;
/// Non-label horizontal chrome inside an inline attachment chip:
/// `px(7.0) * 2 + border(2.0) + icon(13.0) + gap(5.5) + breathing(4.0)`.
const INLINE_ATTACHMENT_PILL_CHROME_WIDTH: f32 = 38.5;
/// Horizontal bleed (pt) kept around the inline attachment overlay viewport so
/// column-0 / right-edge 1px chip borders are never clipped by `overflow_hidden`.
pub const INLINE_ATTACHMENT_OVERLAY_BLEED_X: f32 = 2.0;
/// Hover preview card maximum dimensions matching project-session composer tooltips.
const COMPOSER_IMAGE_HOVER_PREVIEW_MAX_WIDTH: f32 = 384.0;
const COMPOSER_IMAGE_HOVER_PREVIEW_MAX_HEIGHT: f32 = 288.0;
pub(crate) const COMPOSER_IMAGE_HOVER_PREVIEW_PADDING: f32 = 6.0;
const COMPOSER_IMAGE_HOVER_FALLBACK_WIDTH: f32 = 240.0;
const COMPOSER_IMAGE_HOVER_FALLBACK_HEIGHT: f32 = 160.0;
const IMAGE_DIM_CACHE_LIMIT: usize = 64;

/// Binding between a staged [`MessageAttachment`] and its non-breaking inline
/// marker token inside the Bot composer text buffer (e.g. `vbx_3a9f1c_......._`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerInlineBinding {
    pub attachment_key: String,
    pub placeholder: String,
    pub attachment: MessageAttachment,
}

/// Result of reconciling host staged attachments against the composer text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerInlineSyncResult {
    pub next_text: String,
    pub next_caret_utf16: u32,
    pub inserted_new: bool,
}

/// Result of inspecting a user edit inside the composer text buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerTextEditSync {
    pub next_text: String,
    pub removed_attachment_keys: Vec<String>,
    pub next_caret_utf16: Option<u32>,
}

/// Laid-out inline attachment pill positioned over the composer `input()` content box.
#[derive(Debug, Clone, PartialEq)]
pub struct InlineAttachmentOverlayItem {
    pub binding_index: usize,
    pub attachment_key: String,
    pub attachment: MessageAttachment,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub selected: bool,
}

/// Stable identity key for a [`MessageAttachment`] within a composer scope.
pub fn composer_attachment_key(attachment: &MessageAttachment) -> String {
    if let Some(uri) = attachment
        .uri
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        uri.to_string()
    } else {
        format!("label:{}", attachment.label.trim())
    }
}

fn fnv1a_32(input: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in input.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

fn marker_key_tag(key: &str, collision: usize) -> String {
    let h = if collision == 0 {
        fnv1a_32(key)
    } else {
        fnv1a_32(&format!("{key}#{collision}"))
    };
    format!("{:06x}", h & 0x00ff_ffff)
}

fn is_cjk_char(c: char) -> bool {
    matches!(
        c as u32,
        0x1100..=0x11FF
            | 0x2E80..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF
            | 0x20000..=0x3FFFF
    )
}

/// Mirrors `nsh-platform-gpui/src/text_input/layout.rs::may_break_after` so
/// overlay wrap computation matches `input()` line breaks identically.
fn input_may_break_after(a: char, b: Option<char>) -> bool {
    let Some(b) = b else {
        return false;
    };
    if a.is_whitespace() {
        return !b.is_whitespace();
    }
    if b.is_whitespace() {
        return false;
    }
    if is_cjk_char(a) || is_cjk_char(b) {
        return true;
    }
    matches!(a, '-' | '/' | '\u{2010}' | '\u{2013}') && b.is_alphanumeric()
}

fn composer_attachment_display_label(
    attachment: &MessageAttachment,
    locale: Option<BotSpaceLocale>,
) -> String {
    if let Some(quote) = vibex_core::parse_ui_surface_quote_attachment(attachment)
        && !quote.title.trim().is_empty()
    {
        return quote.title;
    }
    let cleaned: String = attachment
        .label
        .trim()
        .chars()
        .map(|ch| match ch {
            '\n' | '\r' => ' ',
            other => other,
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        match locale {
            Some(loc) => {
                if attachment_is_image(attachment) {
                    loc.tr("Image", "图片", "圖片").to_string()
                } else {
                    loc.tr("Attachment", "附件", "附件").to_string()
                }
            }
            None => {
                if attachment_is_image(attachment) {
                    "Image".to_string()
                } else {
                    "Attachment".to_string()
                }
            }
        }
    } else {
        trimmed.to_string()
    }
}

fn estimate_input_text_width(text: &str) -> f32 {
    text.chars()
        .map(|c| match c {
            '.' => 3.6,
            '_' => 6.8,
            ' ' => 4.0,
            ch if is_cjk_char(ch) => 13.5,
            _ => 7.4,
        })
        .sum()
}

fn estimate_label_text_width(text: &str) -> f32 {
    text.chars()
        .map(|c| match c {
            '.' | 'i' | 'l' | '1' => 4.2,
            ' ' => 4.0,
            ch if is_cjk_char(ch) => 13.8,
            _ => 7.8,
        })
        .sum()
}

fn legacy_placeholder_base(attachment: &MessageAttachment) -> String {
    let cleaned: String = attachment
        .label
        .trim()
        .chars()
        .map(|ch| match ch {
            '[' => '(',
            ']' => ')',
            '\n' | '\r' => ' ',
            other => other,
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        if attachment_is_image(attachment) {
            "Image".to_string()
        } else {
            "Attachment".to_string()
        }
    } else {
        trimmed.to_string()
    }
}

fn find_vbx_marker_with_prefix<'a>(
    text: &'a str,
    prefix: &str,
    used: &HashSet<&str>,
) -> Option<&'a str> {
    for (start, _) in text.match_indices(prefix) {
        let rest = &text[start + prefix.len()..];
        let dot_count = rest.bytes().take_while(|&b| b == b'.').count();
        if dot_count == 0 {
            continue;
        }
        if rest.as_bytes().get(dot_count) == Some(&b'_') {
            let end = start + prefix.len() + dot_count + 1;
            let candidate = &text[start..end];
            if !used.contains(candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn padded_placeholder_range(text: &str, range: Range<usize>) -> Range<usize> {
    let bytes = text.as_bytes();
    let start = range
        .start
        .checked_sub(1)
        .filter(|s| bytes.get(*s) == Some(&b' '))
        .unwrap_or(range.start);
    let end = if bytes.get(range.end) == Some(&b' ') {
        range.end + 1
    } else {
        range.end
    };
    start..end
}

fn remove_byte_range_collapsing_space_with_caret(
    text: &str,
    range: Range<usize>,
) -> (String, usize) {
    if range.start >= range.end || range.end > text.len() {
        return (text.to_string(), range.start.min(text.len()));
    }
    let padded = padded_placeholder_range(text, range);
    let before = &text[..padded.start];
    let after = &text[padded.end..];
    let mut out = String::with_capacity(before.len() + after.len() + 1);
    out.push_str(before);
    let prev_non_ws = before
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace());
    let next_non_ws = after.chars().next().is_some_and(|c| !c.is_whitespace());
    if prev_non_ws && next_non_ws {
        out.push(' ');
    }
    let caret_byte = out.len();
    out.push_str(after);
    (out, caret_byte)
}

fn remove_byte_range_collapsing_space(text: &str, range: Range<usize>) -> String {
    remove_byte_range_collapsing_space_with_caret(text, range).0
}

fn insert_placeholder_at_byte(text: &str, byte_idx: usize, placeholder: &str) -> (String, usize) {
    let clamped = byte_idx.min(text.len());
    let before = &text[..clamped];
    let after = &text[clamped..];
    let needs_leading_space = before
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace());
    let needs_trailing_space = !after.chars().next().is_some_and(char::is_whitespace);

    let mut out = String::with_capacity(text.len() + placeholder.len() + 2);
    out.push_str(before);
    if needs_leading_space {
        out.push(' ');
    }
    out.push_str(placeholder);
    if needs_trailing_space {
        out.push(' ');
    }
    let caret_byte = out.len();
    out.push_str(after);
    (out, caret_byte)
}

/// Computes the byte range of the damaged remnant of `old_range` in `next_text`
/// after a user edit mutated `prev_text` into `next_text`.
fn damaged_placeholder_remnant_range(
    prev_text: &str,
    next_text: &str,
    old_range: Range<usize>,
) -> Option<Range<usize>> {
    let prev_bytes = prev_text.as_bytes();
    let next_bytes = next_text.as_bytes();
    let min_len = prev_bytes.len().min(next_bytes.len());

    let mut prefix = 0usize;
    while prefix < min_len && prev_bytes[prefix] == next_bytes[prefix] {
        prefix += 1;
    }
    while prefix > 0 && !prev_text.is_char_boundary(prefix) {
        prefix -= 1;
    }

    let max_suffix = min_len.saturating_sub(prefix);
    let mut suffix = 0usize;
    while suffix < max_suffix
        && prev_bytes[prev_bytes.len() - 1 - suffix] == next_bytes[next_bytes.len() - 1 - suffix]
    {
        suffix += 1;
    }
    while suffix > 0
        && (!prev_text.is_char_boundary(prev_text.len() - suffix)
            || !next_text.is_char_boundary(next_text.len() - suffix))
    {
        suffix -= 1;
    }

    let prev_edit_end = prev_text.len() - suffix;
    let next_edit_end = next_text.len() - suffix;

    let rem_start = if old_range.start <= prefix {
        old_range.start
    } else if old_range.start >= prev_edit_end {
        next_edit_end + (old_range.start - prev_edit_end)
    } else {
        prefix
    };

    let rem_end = if old_range.end <= prefix {
        old_range.end
    } else if old_range.end >= prev_edit_end {
        next_edit_end + (old_range.end - prev_edit_end)
    } else {
        next_edit_end
    };

    let rem_start = rem_start.min(next_text.len());
    let rem_end = rem_end.min(next_text.len());
    if rem_start < rem_end
        && next_text.is_char_boundary(rem_start)
        && next_text.is_char_boundary(rem_end)
    {
        Some(rem_start..rem_end)
    } else {
        None
    }
}

/// Pure two-way synchronization state between inline attachment markers in
/// the Bot composer text input (`composer_text`) and the host's staged
/// `composer_attachments` list.
#[derive(Debug, Clone, Default)]
pub struct BotComposerInlineAttachmentState {
    scope_key: Option<String>,
    bindings: Vec<ComposerInlineBinding>,
    pending_removed_keys: HashSet<String>,
    revision: u64,
}

impl BotComposerInlineAttachmentState {
    pub fn bindings(&self) -> &[ComposerInlineBinding] {
        &self.bindings
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn clear(&mut self) {
        if !self.bindings.is_empty() || !self.pending_removed_keys.is_empty() {
            self.bindings.clear();
            self.pending_removed_keys.clear();
            self.revision = self.revision.saturating_add(1);
        }
    }

    fn allocate_marker_with(
        &self,
        key: &str,
        attachment: &MessageAttachment,
        current_text: &str,
        max_pill_width: f32,
        measure_input: &impl Fn(&str) -> f32,
        measure_label: &impl Fn(&str) -> f32,
    ) -> String {
        let label = composer_attachment_display_label(attachment, None);
        let max_w = max_pill_width.clamp(
            INLINE_ATTACHMENT_MIN_PILL_WIDTH,
            INLINE_ATTACHMENT_MAX_PILL_WIDTH,
        );
        let desired_pill_w = (INLINE_ATTACHMENT_PILL_CHROME_WIDTH + measure_label(&label))
            .clamp(INLINE_ATTACHMENT_MIN_PILL_WIDTH, max_w);
        // The painted chip extends 1px past each side of the underlying marker.
        let target_marker_w = (desired_pill_w - 2.0).max(24.0);
        let max_marker_w = (max_w - 2.0).max(24.0);

        let mut collision = 0usize;
        let prefix = loop {
            let tag = marker_key_tag(key, collision);
            let candidate_prefix = format!("{INLINE_ATTACHMENT_MARKER_PREFIX}{tag}_");
            let used_by_binding = self
                .bindings
                .iter()
                .any(|b| b.placeholder.starts_with(&candidate_prefix));
            if !used_by_binding && !current_text.contains(&candidate_prefix) {
                break candidate_prefix;
            }
            collision += 1;
        };

        let make = |dots: usize| {
            let mut s = String::with_capacity(prefix.len() + dots + 1);
            s.push_str(&prefix);
            for _ in 0..dots {
                s.push('.');
            }
            s.push('_');
            s
        };

        // Binary-search dot count so the marker reserves the pill's exact visual width.
        let mut lo = 1usize;
        let mut hi = 96usize;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let cand = make(mid);
            if measure_input(&cand) >= target_marker_w {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        let mut dots = lo;
        while dots > 1 && measure_input(&make(dots)) > max_marker_w + 0.5 {
            dots -= 1;
        }
        make(dots)
    }

    fn find_existing_placeholder_for(
        &self,
        key: &str,
        attachment: &MessageAttachment,
        current_text: &str,
    ) -> Option<String> {
        let used: HashSet<&str> = self
            .bindings
            .iter()
            .map(|b| b.placeholder.as_str())
            .collect();
        for collision in 0..8 {
            let tag = marker_key_tag(key, collision);
            let prefix = format!("{INLINE_ATTACHMENT_MARKER_PREFIX}{tag}_");
            if let Some(found) = find_vbx_marker_with_prefix(current_text, &prefix, &used) {
                return Some(found.to_string());
            }
        }
        // Fallback for any in-flight legacy `[label]` placeholder from a draft.
        let base = legacy_placeholder_base(attachment);
        for suffix in 1..=32 {
            let cand = if suffix <= 1 {
                format!("[{base}]")
            } else {
                format!("[{base} #{suffix}]")
            };
            if !used.contains(cand.as_str()) && current_text.contains(&cand) {
                return Some(cand);
            }
        }
        None
    }

    /// Reconciles the host's staged `host_attachments` for `scope_key` against
    /// `current_text` and the current caret position (`caret_utf16`) using
    /// estimated character widths (useful in pure unit tests).
    pub fn sync_from_host_attachments(
        &mut self,
        scope_key: &str,
        current_text: &str,
        caret_utf16: u32,
        host_attachments: &[MessageAttachment],
    ) -> Option<ComposerInlineSyncResult> {
        self.sync_from_host_attachments_with(
            scope_key,
            current_text,
            caret_utf16,
            host_attachments,
            INLINE_ATTACHMENT_MAX_PILL_WIDTH,
            estimate_input_text_width,
            estimate_label_text_width,
        )
    }

    /// Reconciles the host's staged `host_attachments` for `scope_key` against
    /// `current_text` and the current caret position (`caret_utf16`), sizing
    /// newly inserted non-breaking markers against the live text measurer.
    ///
    /// - On scope switch: re-attaches bindings to any markers already saved
    ///   inside the scope's draft without duplicating them.
    /// - Removes markers whose staged attachment was cleared by the host.
    /// - Inserts non-breaking inline markers at `caret_utf16` (or
    ///   `inline_text_offset`) for newly staged attachments.
    /// - Suppresses keys in `pending_removed_keys` until the host confirms their
    ///   removal so streaming snapshots cannot resurrect deleted markers.
    #[allow(clippy::too_many_arguments)]
    pub fn sync_from_host_attachments_with(
        &mut self,
        scope_key: &str,
        current_text: &str,
        caret_utf16: u32,
        host_attachments: &[MessageAttachment],
        max_pill_width: f32,
        measure_input: impl Fn(&str) -> f32,
        measure_label: impl Fn(&str) -> f32,
    ) -> Option<ComposerInlineSyncResult> {
        let mut bindings_changed = false;
        let scope_changed = self.scope_key.as_deref() != Some(scope_key);
        if scope_changed {
            self.scope_key = Some(scope_key.to_string());
            if !self.bindings.is_empty() {
                bindings_changed = true;
            }
            self.bindings.clear();
            self.pending_removed_keys.clear();
        }

        let host_keys: HashSet<String> = host_attachments
            .iter()
            .map(composer_attachment_key)
            .collect();
        self.pending_removed_keys
            .retain(|key| host_keys.contains(key));

        let mut text = current_text.to_string();
        let mut mutated = false;
        let mut inserted_new = false;

        // 1. Remove bindings whose host attachment no longer exists.
        let mut stale_placeholders = Vec::new();
        self.bindings.retain(|binding| {
            if host_keys.contains(&binding.attachment_key) {
                true
            } else {
                stale_placeholders.push(binding.placeholder.clone());
                bindings_changed = true;
                false
            }
        });
        for placeholder in stale_placeholders {
            if let Some(start) = text.find(&placeholder) {
                text = remove_byte_range_collapsing_space(&text, start..start + placeholder.len());
                mutated = true;
            }
        }

        // 2. Refresh metadata for existing bindings and collect newly staged attachments.
        let mut new_attachments = Vec::new();
        for att in host_attachments {
            let key = composer_attachment_key(att);
            if self.pending_removed_keys.contains(&key) {
                continue;
            }
            if let Some(existing) = self.bindings.iter_mut().find(|b| b.attachment_key == key) {
                if existing.attachment != *att {
                    existing.attachment = att.clone();
                    bindings_changed = true;
                }
            } else if let Some(found_placeholder) =
                self.find_existing_placeholder_for(&key, att, &text)
            {
                // Re-bind to marker already present in restored/switched draft.
                self.bindings.push(ComposerInlineBinding {
                    attachment_key: key,
                    placeholder: found_placeholder,
                    attachment: att.clone(),
                });
                bindings_changed = true;
            } else {
                new_attachments.push((key, att.clone()));
            }
        }

        let mut caret_byte = utf16_offset_to_byte_index(&text, caret_utf16 as usize);

        // 3. Insert inline markers for newly staged attachments.
        for (key, att) in new_attachments {
            let placeholder = self.allocate_marker_with(
                &key,
                &att,
                &text,
                max_pill_width,
                &measure_input,
                &measure_label,
            );
            let insert_byte = if let Some(offset) = att.inline_text_offset {
                utf16_offset_to_byte_index(&text, offset as usize)
            } else {
                caret_byte
            };
            let (next_text, next_caret_byte) =
                insert_placeholder_at_byte(&text, insert_byte, &placeholder);
            text = next_text;
            caret_byte = next_caret_byte;
            mutated = true;
            inserted_new = true;
            bindings_changed = true;
            self.bindings.push(ComposerInlineBinding {
                attachment_key: key,
                placeholder,
                attachment: att,
            });
        }

        if bindings_changed {
            self.revision = self.revision.saturating_add(1);
        }

        if mutated {
            let next_caret_utf16 =
                u32::try_from(text[..caret_byte.min(text.len())].encode_utf16().count())
                    .unwrap_or(u32::MAX);
            Some(ComposerInlineSyncResult {
                next_text: text,
                next_caret_utf16,
                inserted_new,
            })
        } else {
            None
        }
    }

    /// Reconciles a live user text edit (`prev_text -> next_text`). If any bound
    /// inline marker was partially deleted or modified, atomically strips its
    /// damaged remnant, restores the caret to the deletion site, and returns
    /// the removed attachment key(s) so the caller can dispatch
    /// [`BotSpaceCommand::RemoveComposerAttachment`].
    pub fn on_user_text_edit(&mut self, prev_text: &str, next_text: &str) -> ComposerTextEditSync {
        if self.bindings.is_empty() || prev_text == next_text {
            return ComposerTextEditSync {
                next_text: next_text.to_string(),
                removed_attachment_keys: Vec::new(),
                next_caret_utf16: None,
            };
        }

        let mut cleaned_text = next_text.to_string();
        let mut removed_keys = Vec::new();
        let mut damaged_remnants: Vec<Range<usize>> = Vec::new();

        self.bindings.retain(|binding| {
            if next_text.contains(&binding.placeholder) {
                return true;
            }
            removed_keys.push(binding.attachment_key.clone());
            self.pending_removed_keys
                .insert(binding.attachment_key.clone());
            if let Some(old_start) = prev_text.find(&binding.placeholder) {
                let old_range = old_start..old_start + binding.placeholder.len();
                if let Some(remnant) =
                    damaged_placeholder_remnant_range(prev_text, next_text, old_range)
                {
                    damaged_remnants.push(remnant);
                }
            }
            false
        });

        // Remove damaged remnants from back to front so earlier byte ranges remain valid.
        damaged_remnants.sort_by_key(|a| std::cmp::Reverse(a.start));
        let mut caret_byte: Option<usize> = None;
        for range in damaged_remnants {
            if range.end <= cleaned_text.len() {
                let (next, pos) =
                    remove_byte_range_collapsing_space_with_caret(&cleaned_text, range);
                cleaned_text = next;
                caret_byte = Some(pos);
            }
        }

        if !removed_keys.is_empty() {
            self.revision = self.revision.saturating_add(1);
        }

        let next_caret_utf16 = caret_byte.map(|b| {
            u32::try_from(
                cleaned_text[..b.min(cleaned_text.len())]
                    .encode_utf16()
                    .count(),
            )
            .unwrap_or(u32::MAX)
        });

        ComposerTextEditSync {
            next_text: cleaned_text,
            removed_attachment_keys: removed_keys,
            next_caret_utf16,
        }
    }

    /// Snaps a collapsed caret out of any inline attachment marker (so `Left`
    /// and `Right` jump atomically across the pill) and expands partial range
    /// selections to cover any overlapped marker whole.
    pub fn snap_selection_around_placeholders(
        &self,
        text: &str,
        prev: (u32, u32),
        next: (u32, u32),
    ) -> Option<(u32, u32)> {
        if self.bindings.is_empty() || text.is_empty() {
            return None;
        }
        let mut ranges: Vec<(u32, u32)> = Vec::with_capacity(self.bindings.len());
        for binding in &self.bindings {
            if let Some(start) = text.find(&binding.placeholder) {
                let end = start + binding.placeholder.len();
                let u_start =
                    u32::try_from(text[..start].encode_utf16().count()).unwrap_or(u32::MAX);
                let u_end = u32::try_from(text[..end].encode_utf16().count()).unwrap_or(u32::MAX);
                if u_start < u_end {
                    ranges.push((u_start, u_end));
                }
            }
        }
        if ranges.is_empty() {
            return None;
        }

        if next.0 == next.1 {
            let caret = next.1;
            for &(start, end) in &ranges {
                if caret > start && caret < end {
                    let target = if prev.0 == prev.1 && prev.1 >= end {
                        start
                    } else if prev.0 == prev.1 && prev.1 <= start {
                        end
                    } else if prev.0 == prev.1 && caret < prev.1 {
                        start
                    } else if prev.0 == prev.1 && caret > prev.1 {
                        end
                    } else if caret - start <= end - caret {
                        start
                    } else {
                        end
                    };
                    return Some((target, target));
                }
            }
            return None;
        }

        let orig_lo = next.0.min(next.1);
        let orig_hi = next.0.max(next.1);
        let (mut lo, mut hi) = (orig_lo, orig_hi);
        for &(start, end) in &ranges {
            if lo < end && hi > start {
                lo = lo.min(start);
                hi = hi.max(end);
            }
        }
        if lo != orig_lo || hi != orig_hi {
            if next.0 <= next.1 {
                Some((lo, hi))
            } else {
                Some((hi, lo))
            }
        } else {
            None
        }
    }

    /// Removes the staged attachment at `index`, stripping its inline marker
    /// from `current_text`.
    pub fn remove_attachment_by_index(
        &mut self,
        current_text: &str,
        host_attachments: &[MessageAttachment],
        index: usize,
    ) -> Option<String> {
        let target = host_attachments.get(index)?;
        let key = composer_attachment_key(target);
        self.pending_removed_keys.insert(key.clone());
        let pos = self.bindings.iter().position(|b| b.attachment_key == key)?;
        let removed = self.bindings.remove(pos);
        self.revision = self.revision.saturating_add(1);
        if let Some(start) = current_text.find(&removed.placeholder) {
            Some(remove_byte_range_collapsing_space(
                current_text,
                start..start + removed.placeholder.len(),
            ))
        } else {
            None
        }
    }

    /// Strips all inline markers from `raw_text` and stamps exact UTF-16
    /// `inline_text_offset` positions onto each [`MessageAttachment`], matching
    /// project-session `composer_submission_payload`.
    pub fn resolve_submission(
        &mut self,
        raw_text: &str,
        host_attachments: &[MessageAttachment],
    ) -> (String, Vec<MessageAttachment>) {
        let mut positioned: Vec<(Range<usize>, String, MessageAttachment)> = Vec::new();
        let mut used_keys: HashSet<String> = HashSet::new();

        for binding in &self.bindings {
            if let Some(start) = raw_text.find(&binding.placeholder) {
                let raw_range = start..start + binding.placeholder.len();
                let att = host_attachments
                    .iter()
                    .find(|a| composer_attachment_key(a) == binding.attachment_key)
                    .cloned()
                    .unwrap_or_else(|| binding.attachment.clone());
                positioned.push((raw_range, binding.attachment_key.clone(), att));
            }
        }
        positioned.sort_by_key(|(range, _, _)| range.start);

        let mut text = String::with_capacity(raw_text.len());
        let mut attachments = Vec::with_capacity(host_attachments.len());
        let mut cursor = 0usize;

        for idx in 0..positioned.len() {
            let (raw_range, key, mut att) = positioned[idx].clone();
            if raw_range.start < cursor {
                continue;
            }
            let padded = padded_placeholder_range(raw_text, raw_range);
            let padded_start = padded.start.max(cursor);
            let padded_end = padded.end;

            text.push_str(&raw_text[cursor..padded_start]);
            let inline_offset = u32::try_from(text.encode_utf16().count()).unwrap_or(u32::MAX);
            att.inline_text_offset = Some(inline_offset);
            attachments.push(att);
            used_keys.insert(key);

            let next_is_adjacent_placeholder =
                positioned.get(idx + 1).is_some_and(|(next_raw, _, _)| {
                    next_raw.start >= padded_end
                        && raw_text[padded_end..next_raw.start].trim().is_empty()
                });
            let prev_non_ws = text.chars().next_back().is_some_and(|c| !c.is_whitespace());
            let next_non_ws = raw_text[padded_end..]
                .chars()
                .next()
                .is_some_and(|c| !c.is_whitespace());
            if !next_is_adjacent_placeholder && prev_non_ws && next_non_ws {
                text.push(' ');
            }
            cursor = padded_end;
        }
        text.push_str(&raw_text[cursor..]);

        for att in host_attachments {
            let key = composer_attachment_key(att);
            if !self.pending_removed_keys.contains(&key) && !used_keys.contains(&key) {
                let mut cloned = att.clone();
                cloned.inline_text_offset = None;
                attachments.push(cloned);
            }
        }

        let trimmed = trim_message_preserving_inline_offsets(&text, &mut attachments);
        self.clear();
        (trimmed, attachments)
    }

    /// Rehydrates a queued or rejected message back into composer draft text
    /// with inline markers restored at their exact `inline_text_offset`
    /// positions and pre-populates `bindings` so the async host
    /// `RestoreComposerAttachments` round-trip will not duplicate markers.
    pub fn rehydrate_from_queued_message(
        &mut self,
        scope_key: &str,
        text: &str,
        attachments: &[MessageAttachment],
    ) -> String {
        self.rehydrate_from_queued_message_with(
            scope_key,
            text,
            attachments,
            INLINE_ATTACHMENT_MAX_PILL_WIDTH,
            estimate_input_text_width,
            estimate_label_text_width,
        )
    }

    /// Rehydrates a queued message using live text measurement for exact
    /// marker widths.
    pub fn rehydrate_from_queued_message_with(
        &mut self,
        scope_key: &str,
        text: &str,
        attachments: &[MessageAttachment],
        max_pill_width: f32,
        measure_input: impl Fn(&str) -> f32,
        measure_label: impl Fn(&str) -> f32,
    ) -> String {
        self.scope_key = Some(scope_key.to_string());
        self.bindings.clear();
        self.pending_removed_keys.clear();
        self.revision = self.revision.saturating_add(1);

        if attachments.is_empty() {
            return text.to_string();
        }

        let segments = user_message_inline_segments(text, attachments);
        let mut out = String::with_capacity(text.len() + attachments.len() * 28);
        for (seg_idx, segment) in segments.iter().enumerate() {
            match segment {
                UserMessageInlineSegment::Text(value) => {
                    out.push_str(value);
                }
                UserMessageInlineSegment::Attachment(att) => {
                    if out
                        .chars()
                        .next_back()
                        .is_some_and(|ch| !ch.is_whitespace())
                    {
                        out.push(' ');
                    }
                    let key = composer_attachment_key(att);
                    let placeholder = self.allocate_marker_with(
                        &key,
                        att,
                        &out,
                        max_pill_width,
                        &measure_input,
                        &measure_label,
                    );
                    out.push_str(&placeholder);
                    self.bindings.push(ComposerInlineBinding {
                        attachment_key: key,
                        placeholder,
                        attachment: att.clone(),
                    });
                    let next_needs_space =
                        segments.get(seg_idx + 1).is_some_and(|next| match next {
                            UserMessageInlineSegment::Text(v) => {
                                v.chars().next().is_some_and(|ch| !ch.is_whitespace())
                            }
                            UserMessageInlineSegment::Attachment(_) => true,
                        });
                    if next_needs_space {
                        out.push(' ');
                    }
                }
            }
        }
        out
    }
}

/// Computes the byte start offset of each wrapped visual line in `para` at
/// `wrap_width`, matching `nsh-platform-gpui/src/text_input/layout.rs::wrap`.
fn wrap_paragraph_byte_starts(
    para: &str,
    wrap_width: f32,
    measure: &impl Fn(&str) -> f32,
) -> Vec<usize> {
    if para.is_empty() || wrap_width <= 1.0 {
        return vec![0];
    }
    let visible_all = para.trim_end_matches(|c: char| c.is_whitespace());
    if visible_all.is_empty() || measure(visible_all) <= wrap_width + 0.01 {
        return vec![0];
    }

    // Partition into indivisible break runs between consecutive `input_may_break_after` boundaries.
    let mut run_bounds: Vec<(usize, usize)> = Vec::new();
    let mut run_start = 0usize;
    let mut iter = para.char_indices().peekable();
    while let Some((idx, ch)) = iter.next() {
        let next_ch = iter.peek().map(|&(_, c)| c);
        let char_end = idx + ch.len_utf8();
        if input_may_break_after(ch, next_ch) {
            run_bounds.push((run_start, char_end));
            run_start = char_end;
        }
    }
    if run_start < para.len() {
        run_bounds.push((run_start, para.len()));
    }

    let mut starts = vec![0usize];
    let mut line_start = 0usize;
    let mut line_start_x = 0.0_f32;

    for (r_start, r_end) in run_bounds {
        let run_slice = &para[r_start..r_end];
        let trimmed = run_slice.trim_end_matches(|c: char| c.is_whitespace());
        let visible_end = r_start + trimmed.len();
        if visible_end == r_start {
            // Pure whitespace hangs past the right edge without triggering a wrap.
            continue;
        }
        let vis_x = measure(&para[..visible_end]);
        if r_start > line_start && vis_x - line_start_x > wrap_width + 0.01 {
            starts.push(r_start);
            line_start = r_start;
            line_start_x = measure(&para[..r_start]);
        }
        // Only if a single indivisible run still overflows `wrap_width` do we break mid-run.
        if vis_x - line_start_x > wrap_width + 0.01 {
            for (rel_idx, ch) in para[r_start..visible_end].char_indices() {
                let abs_start = r_start + rel_idx;
                let abs_end = abs_start + ch.len_utf8();
                if abs_start > line_start
                    && measure(&para[..abs_end]) - line_start_x > wrap_width + 0.01
                {
                    starts.push(abs_start);
                    line_start = abs_start;
                    line_start_x = measure(&para[..abs_start]);
                }
            }
        }
    }

    starts
}

/// Computes the exact pixel rects of visible inline attachment pills inside
/// the Bot composer `input()` content box, accounting for multiline wrapping,
/// active IME composition, vertical scroll offset, and selection highlights.
#[allow(clippy::too_many_arguments)]
pub fn layout_inline_composer_attachments(
    raw_text: &str,
    composing_text: &str,
    caret_utf16: u32,
    selection_utf16: (u32, u32),
    bindings: &[ComposerInlineBinding],
    content_width: f32,
    content_height: f32,
    scroll_y: f32,
    line_height: f32,
    measure: impl Fn(&str) -> f32,
) -> Vec<InlineAttachmentOverlayItem> {
    if bindings.is_empty() || content_width <= 1.0 || line_height <= 1.0 {
        return Vec::new();
    }

    let sel_lo = selection_utf16.0.min(selection_utf16.1);
    let sel_hi = selection_utf16.0.max(selection_utf16.1);
    let has_selection = sel_lo < sel_hi;

    struct MarkerEntry<'a> {
        binding_index: usize,
        binding: &'a ComposerInlineBinding,
        disp_start: usize,
        disp_end: usize,
        selected: bool,
    }

    let caret_byte = if composing_text.is_empty() {
        0
    } else {
        utf16_offset_to_byte_index(raw_text, caret_utf16 as usize)
    };
    let display_text: Cow<'_, str> = if composing_text.is_empty() {
        Cow::Borrowed(raw_text)
    } else {
        let mut s = String::with_capacity(raw_text.len() + composing_text.len());
        s.push_str(&raw_text[..caret_byte]);
        s.push_str(composing_text);
        s.push_str(&raw_text[caret_byte..]);
        Cow::Owned(s)
    };

    let mut markers: Vec<MarkerEntry<'_>> = Vec::with_capacity(bindings.len());
    for (binding_index, binding) in bindings.iter().enumerate() {
        let Some(raw_start) = raw_text.find(&binding.placeholder) else {
            continue;
        };
        let raw_end = raw_start + binding.placeholder.len();
        let selected = if has_selection {
            let u_start =
                u32::try_from(raw_text[..raw_start].encode_utf16().count()).unwrap_or(u32::MAX);
            let u_end =
                u32::try_from(raw_text[..raw_end].encode_utf16().count()).unwrap_or(u32::MAX);
            sel_lo < u_end && sel_hi > u_start
        } else {
            false
        };
        let shift = if !composing_text.is_empty() && raw_start >= caret_byte {
            composing_text.len()
        } else {
            0
        };
        markers.push(MarkerEntry {
            binding_index,
            binding,
            disp_start: raw_start + shift,
            disp_end: raw_end + shift,
            selected,
        });
    }
    if markers.is_empty() {
        return Vec::new();
    }
    markers.sort_by_key(|m| m.disp_start);

    let mut items = Vec::with_capacity(markers.len());
    let mut para_byte_start = 0usize;
    let mut y = 0.0_f32;

    for para in display_text.split('\n') {
        let para_byte_end = para_byte_start + para.len();
        let line_starts = wrap_paragraph_byte_starts(para, content_width, &measure);
        let para_markers = markers
            .iter()
            .filter(|m| m.disp_start >= para_byte_start && m.disp_end <= para_byte_end);

        for m in para_markers {
            let local_start = m.disp_start - para_byte_start;
            let local_end = m.disp_end - para_byte_start;
            let line_idx = line_starts
                .partition_point(|&s| s <= local_start)
                .saturating_sub(1);
            let line_start_byte = line_starts[line_idx];
            let line_start_x = if line_start_byte == 0 {
                0.0
            } else {
                measure(&para[..line_start_byte])
            };
            let x0 = (measure(&para[..local_start]) - line_start_x).max(0.0);
            let x1 = (measure(&para[..local_end]) - line_start_x).max(x0);
            let chip_y = y + (line_idx as f32) * line_height - scroll_y;
            let visible =
                content_height <= 1.0 || (chip_y + line_height > 0.0 && chip_y < content_height);
            if visible {
                let width = (x1 - x0).max(24.0).min((content_width - x0).max(24.0));
                items.push(InlineAttachmentOverlayItem {
                    binding_index: m.binding_index,
                    attachment_key: m.binding.attachment_key.clone(),
                    attachment: m.binding.attachment.clone(),
                    x: x0,
                    y: chip_y,
                    width,
                    height: line_height,
                    selected: m.selected,
                });
            }
        }

        y += (line_starts.len() as f32) * line_height;
        para_byte_start = para_byte_end + 1;
    }

    items
}

fn opaque_composer_chip_color(base_bg: Hsla, accent: Hsla, tint: f32) -> Hsla {
    let base = with_alpha(base_bg, 1.0);
    let accent = with_alpha(accent, 1.0);
    with_alpha(mix_hsla(base, accent, tint), 1.0)
}

struct ImageDimensionCache {
    capacity: usize,
    entries: HashMap<String, Option<(u32, u32)>>,
    order: VecDeque<String>,
}

impl ImageDimensionCache {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: HashMap::with_capacity(capacity),
            order: VecDeque::with_capacity(capacity),
        }
    }

    fn touch(&mut self, path: &str) {
        if self.order.back().map(String::as_str) == Some(path) {
            return;
        }
        if let Some(pos) = self.order.iter().position(|entry| entry == path)
            && let Some(key) = self.order.remove(pos)
        {
            self.order.push_back(key);
        }
    }

    fn get(&mut self, path: &str) -> Option<Option<(u32, u32)>> {
        let dims = *self.entries.get(path)?;
        self.touch(path);
        Some(dims)
    }

    fn insert(&mut self, path: String, dims: Option<(u32, u32)>) {
        if self.capacity == 0 {
            return;
        }
        if self.entries.contains_key(&path) {
            self.entries.insert(path.clone(), dims);
            self.touch(&path);
            return;
        }
        while self.entries.len() >= self.capacity {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.entries.remove(&oldest);
        }
        self.order.push_back(path.clone());
        self.entries.insert(path, dims);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    fn contains_key(&self, path: &str) -> bool {
        self.entries.contains_key(path)
    }
}

fn read_local_image_dimensions(path: &str) -> Option<(u32, u32)> {
    std::fs::File::open(path).ok().and_then(|file| {
        let mut buf = Vec::with_capacity(4096);
        let _ = file.take(65_536).read_to_end(&mut buf);
        nsh_core::picker::image_size(&buf).and_then(|sz| {
            let w = sz.width.0.max(0) as u32;
            let h = sz.height.0.max(0) as u32;
            (w > 0 && h > 0).then_some((w, h))
        })
    })
}

fn cached_local_image_dimensions_in(
    cache: &Mutex<ImageDimensionCache>,
    path: &str,
) -> Option<(u32, u32)> {
    {
        let mut guard = cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(cached) = guard.get(path) {
            return cached;
        }
    }
    let dims = read_local_image_dimensions(path);
    cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(path.to_string(), dims);
    dims
}

pub(crate) fn cached_local_image_dimensions(path: &str) -> Option<(u32, u32)> {
    static CACHE: OnceLock<Mutex<ImageDimensionCache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(ImageDimensionCache::new(IMAGE_DIM_CACHE_LIMIT)));
    cached_local_image_dimensions_in(cache, path)
}

pub(crate) fn hover_preview_image_box_size(attachment: &MessageAttachment) -> (f32, f32) {
    let max_w = COMPOSER_IMAGE_HOVER_PREVIEW_MAX_WIDTH - COMPOSER_IMAGE_HOVER_PREVIEW_PADDING * 2.0;
    let max_h =
        COMPOSER_IMAGE_HOVER_PREVIEW_MAX_HEIGHT - COMPOSER_IMAGE_HOVER_PREVIEW_PADDING * 2.0;
    let Some(local_path) = attachment_preview_local_path(attachment) else {
        return (
            COMPOSER_IMAGE_HOVER_FALLBACK_WIDTH,
            COMPOSER_IMAGE_HOVER_FALLBACK_HEIGHT,
        );
    };
    let Some((nw, nh)) = cached_local_image_dimensions(&local_path) else {
        return (
            COMPOSER_IMAGE_HOVER_FALLBACK_WIDTH,
            COMPOSER_IMAGE_HOVER_FALLBACK_HEIGHT,
        );
    };
    let nw = nw as f32;
    let nh = nh as f32;
    let scale = (max_w / nw).min(max_h / nh).min(1.0);
    (
        (nw * scale).round().max(32.0),
        (nh * scale).round().max(32.0),
    )
}

/// Renders opaque inline attachment pills positioned directly over their
/// non-breaking markers inside the Bot composer `input()`, aligned 1:1 with the
/// desktop project-session composer (opaque tinted pill, semantic icon + clean
/// label, hover image preview tooltip, and click-to-preview lightbox/file open).
#[allow(clippy::too_many_arguments)]
pub fn render_inline_composer_attachments_overlay(
    scope_key: &str,
    items: &[InlineAttachmentOverlayItem],
    host_attachments: &[MessageAttachment],
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    font_size_px: f32,
    bridge: Arc<BotSpaceBridge>,
) -> impl IntoElement {
    let mut layer = view()
        .w_full()
        .h_full()
        .relative()
        .pointer_events(PointerEvents::BoxNone);

    for item in items {
        let kind = classify_attachment(&item.attachment);
        let is_img = kind == InlineTokenKind::Image;
        let accent = semantic_token_color(kind, theme.dark);
        let label = composer_attachment_display_label(&item.attachment, Some(locale));
        let (chip_bg, chip_border, chip_hover_bg, chip_hover_border, fg) = if item.selected {
            (
                opaque_composer_chip_color(theme.input_bg, theme.primary, 0.28),
                opaque_composer_chip_color(theme.input_bg, theme.primary, 0.72),
                opaque_composer_chip_color(theme.input_bg, theme.primary, 0.34),
                opaque_composer_chip_color(theme.input_bg, theme.primary, 0.84),
                theme.fg,
            )
        } else {
            (
                opaque_composer_chip_color(theme.input_bg, accent, 0.14),
                opaque_composer_chip_color(theme.input_bg, accent, 0.34),
                opaque_composer_chip_color(theme.input_bg, accent, 0.22),
                opaque_composer_chip_color(theme.input_bg, accent, 0.55),
                accent,
            )
        };

        let host_idx = host_attachments
            .iter()
            .position(|a| composer_attachment_key(a) == item.attachment_key);
        let b_click = bridge.clone();
        let sk_click = scope_key.to_string();
        let att_click = item.attachment.clone();

        let icon_src = match kind {
            InlineTokenKind::Image => icons::image_frame(),
            InlineTokenKind::UiSurface => icons::layers(),
            _ => icons::file_text(),
        };

        let mut pill = button()
            .on_press(move || {
                if let Some(idx) = host_idx {
                    b_click.send(BotSpaceCommand::PreviewComposerAttachment {
                        scope_key: sk_click.clone(),
                        index: idx,
                    });
                } else {
                    b_click.send(BotSpaceCommand::PreviewAttachment(att_click.clone()));
                }
            })
            .absolute()
            .left(px(INLINE_ATTACHMENT_OVERLAY_BLEED_X + item.x - 1.0))
            .top(px(item.y + 0.5))
            .w(px(item.width + 2.0))
            .h(px((item.height - 1.0).max(16.0)))
            .min_w(px(0.0))
            .flex_row()
            .items_center()
            .gap(px(5.5))
            .px(px(7.0))
            .overflow_hidden()
            .rounded(px(6.0))
            .border_1()
            .bg(chip_bg)
            .border_color(chip_border)
            .cursor_pointer()
            .hover(move |s| s.bg(chip_hover_bg).border_color(chip_hover_border))
            .child(svg(icon_src).size(px(13.0)).flex_shrink_0().text_color(fg))
            .child(
                text(label.clone())
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(font_size_px))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg)
                    .truncate(),
            );

        if is_img && let Some(src) = attachment_preview_image_src(&item.attachment) {
            let (preview_w, preview_h) = hover_preview_image_box_size(&item.attachment);
            pill = pill.tooltip(
                tooltip()
                    .placement(Placement::Top)
                    .align(Align::Start)
                    .delay(180.0)
                    .offset(Points(8.0))
                    .margin(Points(12.0))
                    .p(px(COMPOSER_IMAGE_HOVER_PREVIEW_PADDING))
                    .rounded(px(12.0))
                    .bg(theme.surface_elevated)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_xl()
                    .child(
                        view()
                            .rounded(px(9.0))
                            .overflow_hidden()
                            .bg(theme.surface_subtle)
                            .child(
                                image(src)
                                    .w(px(preview_w))
                                    .h(px(preview_h))
                                    .object_fit(ResizeMode::Contain),
                            ),
                    ),
            );
        } else {
            let hint_text = format!(
                "{}: {label}",
                if is_img {
                    locale.tr("Preview image", "预览图片", "預覽圖片")
                } else {
                    locale.tr("Open attachment", "打开附件", "開啟附件")
                }
            );
            pill = pill.tooltip(
                tooltip()
                    .placement(Placement::Top)
                    .align(Align::Start)
                    .delay(250.0)
                    .offset(Points(6.0))
                    .margin(Points(12.0))
                    .px(px(8.0))
                    .py(px(4.5))
                    .rounded(px(8.0))
                    .bg(theme.surface_elevated)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_md()
                    .child(
                        text(hint_text)
                            .text_size(px(11.5))
                            .text_color(theme.fg_secondary),
                    ),
            );
        }

        layer = layer.child(pill);
    }

    layer
}

/// Renders the docked pre-send queue tray above the composer pill with inline
/// image/attachment placeholder chips, inline `@Bot`/`@file` tokens, Send Now,
/// Edit, and Delete controls.
#[allow(clippy::too_many_arguments)]
pub fn render_composer_queue_tray(
    scope_key: &str,
    items: &[BotComposerQueueItem],
    known: &[KnownInlineEntity],
    bots: &[BotTokenVisual],
    paused: bool,
    steering_queue_id: Option<u64>,
    content_max_w: Length,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    bridge: Arc<BotSpaceBridge>,
    on_edit: impl Fn(BotComposerQueueItem) + Clone + 'static,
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
        let b_del = bridge.clone();
        let sk_now = scope_key.to_string();
        let sk_del = scope_key.to_string();
        let edit_cb = on_edit.clone();
        let edit_item = item.clone();
        let row_bg = if is_steering_this_item {
            theme.surface_hover
        } else {
            theme.surface_subtle
        };

        let row_body: AnyElement =
            if item.attachments.is_empty() && !queue_item_has_inline_tokens(&item.text, known) {
                text(item.text.trim().to_string())
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(QUEUE_ITEM_TEXT_SIZE_PX))
                    .line_height(px(QUEUE_ITEM_LINE_HEIGHT_PX))
                    .text_color(theme.fg)
                    .number_of_lines(QUEUE_ITEM_MAX_LINES)
                    .text_overflow(nsh_core::EllipsizeMode::Tail)
                    .into_element()
            } else {
                render_queue_item_inline_content_with_tokens(
                    &item.text,
                    &item.attachments,
                    known,
                    bots,
                    row_bg,
                    locale,
                    theme,
                    bridge.clone(),
                )
                .into_element()
            };

        let mut row = view()
            .w_full()
            .min_w(px(0.0))
            .px(px(10.0))
            .py(px(7.0))
            .rounded(px(10.0))
            .bg(row_bg)
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(row_body);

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
            .tooltip(
                tooltip()
                    .placement(Placement::Top)
                    .delay(250.0)
                    .offset(Points(6.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(8.0))
                    .bg(theme.surface_elevated)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_md()
                    .child(
                        text(locale.tr("Send now", "立即发送", "立即傳送"))
                            .text_size(px(11.5))
                            .text_color(theme.fg_secondary),
                    ),
            )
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
                edit_cb(edit_item.clone());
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
            .tooltip(
                tooltip()
                    .placement(Placement::Top)
                    .delay(250.0)
                    .offset(Points(6.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(8.0))
                    .bg(theme.surface_elevated)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_md()
                    .child(
                        text(locale.tr("Edit queued message", "编辑排队消息", "編輯排隊訊息"))
                            .text_size(px(11.5))
                            .text_color(theme.fg_secondary),
                    ),
            )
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
            .tooltip(
                tooltip()
                    .placement(Placement::Top)
                    .delay(250.0)
                    .offset(Points(6.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(8.0))
                    .bg(theme.surface_elevated)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_md()
                    .child(
                        text(locale.tr("Delete queued message", "删除排队消息", "刪除排隊訊息"))
                            .text_size(px(11.5))
                            .text_color(theme.fg_secondary),
                    ),
            )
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

const POPOVER_LIST_MAX_HEIGHT_PX: f32 = 240.0;
const POPOVER_ROW_GAP_PX: f32 = 2.0;
const POPOVER_REVEAL_MARGIN_PX: f32 = 4.0;
const MENTION_ROW_ESTIMATED_HEIGHT_PX: f32 = 34.0;
const MENTION_SECTION_HEADER_ESTIMATED_HEIGHT_PX: f32 = 23.0;
const SLASH_ROW_ESTIMATED_HEIGHT_PX: f32 = 44.0;

/// Computes the vertical scroll offset needed to keep `[row_top, row_top + row_height]`
/// completely visible inside `[current_scroll_y, current_scroll_y + viewport_height]`
/// (with a small breathing margin), or returns `None` when already fully visible.
pub(crate) fn compute_popover_reveal_scroll_y(
    row_top: f32,
    row_height: f32,
    current_scroll_y: f32,
    viewport_height: f32,
    max_scroll_y: f32,
) -> Option<f32> {
    let vh = if viewport_height > 1.0 {
        viewport_height
    } else {
        POPOVER_LIST_MAX_HEIGHT_PX
    };
    let max_y = max_scroll_y.max(0.0);
    let cur_y = current_scroll_y.clamp(0.0, max_y);
    let margin = POPOVER_REVEAL_MARGIN_PX.min((vh - row_height).max(0.0) * 0.5);
    let row_bottom = row_top + row_height;
    let top_visible = cur_y + margin;
    let bottom_visible = cur_y + vh - margin;

    let target = if row_top < top_visible {
        (row_top - margin).clamp(0.0, max_y)
    } else if row_bottom > bottom_visible {
        (row_bottom + margin - vh).clamp(0.0, max_y)
    } else {
        return None;
    };

    if (target - current_scroll_y).abs() > 0.5 {
        Some(target)
    } else {
        None
    }
}

fn compute_popover_row_geometry(
    heights: &[f32],
    target_idx: usize,
    section_header_before_idx: Option<usize>,
    section_header_height: f32,
) -> (f32, f32, f32) {
    if heights.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let clamped = target_idx.min(heights.len() - 1);
    let mut y = 0.0_f32;
    let mut child_count = 0usize;
    let mut target_top = 0.0_f32;
    let mut target_h = heights[clamped];
    for (idx, &h) in heights.iter().enumerate() {
        if section_header_before_idx == Some(idx) {
            if child_count > 0 {
                y += POPOVER_ROW_GAP_PX;
            }
            y += section_header_height;
            child_count += 1;
        }
        if child_count > 0 {
            y += POPOVER_ROW_GAP_PX;
        }
        if idx == clamped {
            target_top = y;
            target_h = h;
        }
        y += h;
        child_count += 1;
    }
    (target_top, target_h, y)
}

#[derive(Clone)]
struct PopoverRowMeasure {
    row_heights: Rc<RefCell<Vec<f32>>>,
    section_header_before_idx: Option<usize>,
    section_header_height: Rc<Cell<f32>>,
    layout_rev: Signal<u64>,
}

impl PopoverRowMeasure {
    fn new(
        row_count: usize,
        estimated_row_height: f32,
        section_header_before_idx: Option<usize>,
        estimated_header_height: f32,
    ) -> Self {
        Self {
            row_heights: Rc::new(RefCell::new(vec![estimated_row_height; row_count])),
            section_header_before_idx,
            section_header_height: Rc::new(Cell::new(estimated_header_height)),
            layout_rev: signal(0u64),
        }
    }

    fn record_row_height(&self, idx: usize, height: f32) {
        if height <= 1.0 {
            return;
        }
        let mut heights = self.row_heights.borrow_mut();
        if let Some(slot) = heights.get_mut(idx)
            && (*slot - height).abs() > 0.5
        {
            *slot = height;
            drop(heights);
            self.layout_rev.update(|rev| *rev = rev.wrapping_add(1));
        }
    }

    fn record_section_header_height(&self, height: f32) {
        if height <= 1.0 {
            return;
        }
        if (self.section_header_height.get() - height).abs() > 0.5 {
            self.section_header_height.set(height);
            self.layout_rev.update(|rev| *rev = rev.wrapping_add(1));
        }
    }

    fn row_geometry(&self, target_idx: usize) -> (f32, f32, f32) {
        compute_popover_row_geometry(
            &self.row_heights.borrow(),
            target_idx,
            self.section_header_before_idx,
            self.section_header_height.get(),
        )
    }
}

fn bind_popover_autoscroll(
    scroll_ref: ElementRef,
    selected_idx: Signal<usize>,
    row_count: usize,
    measure: PopoverRowMeasure,
) {
    if row_count == 0 {
        return;
    }
    let last_idx = row_count - 1;
    let scroll_y = Rc::new(Cell::new(0.0_f32));
    let viewport_h = Rc::new(Cell::new(POPOVER_LIST_MAX_HEIGHT_PX));
    let content_h = Rc::new(Cell::new(0.0_f32));
    let scroll_ready = Rc::new(Cell::new(false));

    let reveal = {
        let scroll_y = scroll_y.clone();
        let viewport_h = viewport_h.clone();
        let content_h = content_h.clone();
        let measure = measure.clone();
        Rc::new(move |idx: usize| {
            let clamped = idx.min(last_idx);
            let (row_top, row_height, measured_content_h) = measure.row_geometry(clamped);
            let reveal_top = if clamped == 0 { 0.0 } else { row_top };
            let reveal_height = (row_top + row_height) - reveal_top;
            let vh = viewport_h.get();
            let ch = content_h.get().max(measured_content_h);
            let max_scroll_y = (ch - vh).max(0.0);
            let cur_y = scroll_y.get();
            if let Some(next_y) =
                compute_popover_reveal_scroll_y(reveal_top, reveal_height, cur_y, vh, max_scroll_y)
            {
                scroll_y.set(next_y);
                scroll_ref.scroll_to(Point::new(px(0.0), px(next_y)), false);
            }
        })
    };

    let watch_scroll_y = scroll_y.clone();
    let watch_viewport_h = viewport_h.clone();
    let watch_content_h = content_h.clone();
    let watch_ready = scroll_ready.clone();
    let watch_reveal = reveal.clone();
    watch_scroll(
        move || scroll_ref.node(),
        move |event: &ScrollEvent| {
            watch_scroll_y.set(event.offset.y.0);
            let vh = event.size.height.0;
            let ch = event.content_size.height.0;
            let mut geometry_changed = false;
            if vh > 1.0 && (watch_viewport_h.get() - vh).abs() > 0.5 {
                watch_viewport_h.set(vh);
                geometry_changed = true;
            }
            if ch > 1.0 && (watch_content_h.get() - ch).abs() > 0.5 {
                watch_content_h.set(ch);
                geometry_changed = true;
            }
            let first_ready = !watch_ready.replace(true);
            if first_ready || geometry_changed {
                watch_reveal(selected_idx.get_untracked());
            }
        },
    );

    effect(move || {
        let idx = selected_idx.get();
        let _ = measure.layout_rev.get();
        if !scroll_ready.get() {
            return;
        }
        reveal(idx);
    });
}

/// Renders the floating `@` mention autocomplete card above the composer.
pub fn render_mention_popover_card(
    candidates: &[BotMentionCandidate],
    selected_idx: Signal<usize>,
    content_max_w: Length,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    on_pick: impl Fn(BotMentionCandidate) + Clone + 'static,
) -> impl IntoElement {
    let section_header_before_idx = candidates
        .iter()
        .position(|cand| matches!(cand, BotMentionCandidate::ColleagueBot { .. }));
    let measure = PopoverRowMeasure::new(
        candidates.len(),
        MENTION_ROW_ESTIMATED_HEIGHT_PX,
        section_header_before_idx,
        MENTION_SECTION_HEADER_ESTIMATED_HEIGHT_PX,
    );
    let scroll_ref = element_ref();
    bind_popover_autoscroll(scroll_ref, selected_idx, candidates.len(), measure.clone());

    let last_idx = candidates.len().saturating_sub(1);
    let active_bg = theme.surface_active;
    let inactive_bg = with_alpha(theme.surface_hover, 0.0);

    let mut rows = view().w_full().gap(px(POPOVER_ROW_GAP_PX));
    let mut rendered_cloud_header = false;
    let mut rendered_colleague_header = false;
    for (idx, cand) in candidates.iter().enumerate() {
        if matches!(cand, BotMentionCandidate::CloudAssistant { .. }) && !rendered_cloud_header {
            rendered_cloud_header = true;
            let header_measure = measure.clone();
            rows = rows.child(
                view()
                    .w_full()
                    .px(px(8.0))
                    .pt(px(5.0))
                    .pb(px(2.0))
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .on_layout(move |bounds: &Bounds<Points>| {
                        header_measure.record_section_header_height(bounds.size.height.0);
                    })
                    .child(
                        text(locale.tr("Cloud Assistants", "云端助手", "雲端助手"))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted),
                    ),
            );
        }
        if matches!(cand, BotMentionCandidate::ColleagueBot { .. }) && !rendered_colleague_header {
            rendered_colleague_header = true;
            let header_measure = measure.clone();
            rows = rows.child(
                view()
                    .w_full()
                    .px(px(8.0))
                    .pt(px(5.0))
                    .pb(px(2.0))
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .on_layout(move |bounds: &Bounds<Points>| {
                        header_measure.record_section_header_height(bounds.size.height.0);
                    })
                    .child(
                        text(locale.tr("Linked Bots", "互联 Bot", "互聯 Bot"))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted),
                    ),
            );
        }
        let pick_fn = on_pick.clone();
        let cand_clone = cand.clone();
        let row_measure = measure.clone();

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
            BotMentionCandidate::CloudAssistant {
                name,
                service_name,
                ready,
                ..
            } => {
                let status_label = if *ready {
                    service_name.clone()
                } else {
                    locale
                        .tr("Attention needed", "需检查", "需檢查")
                        .to_string()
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
                            .rounded_full()
                            .bg(theme.surface_subtle)
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .child(svg(icons::cloud()).size(px(12.0)).text_color(theme.primary)),
                    )
                    .child(
                        text(format!("@{name}"))
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg)
                            .truncate(),
                    )
                    .child(
                        text(status_label)
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(if *ready {
                                theme.fg_muted
                            } else {
                                theme.warning
                            }),
                    )
                    .into_element()
            }
            BotMentionCandidate::ColleagueBot {
                instance_label,
                bot_name,
                online,
                ..
            } => {
                let status_label = if *online {
                    locale.tr("Online", "在线", "在線")
                } else {
                    locale.tr("Offline", "离线", "離線")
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
                            .rounded_full()
                            .bg(theme.surface_subtle)
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .child(
                                svg(icons::link_chain())
                                    .size(px(11.5))
                                    .text_color(theme.primary),
                            ),
                    )
                    .child(
                        text(format!("@{instance_label} · {bot_name}"))
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg)
                            .truncate(),
                    )
                    .child(
                        view()
                            .flex_shrink_0()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .child(view().size(px(5.5)).rounded_full().bg(if *online {
                                theme.success
                            } else {
                                theme.fg_muted
                            }))
                            .child(
                                text(status_label)
                                    .text_size(px(10.5))
                                    .text_color(theme.fg_muted),
                            ),
                    )
                    .into_element()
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
                .bg(move || {
                    if selected_idx.get().min(last_idx) == idx {
                        active_bg
                    } else {
                        inactive_bg
                    }
                })
                .hover(move |s| s.bg(theme.surface_hover))
                .on_layout(move |bounds: &Bounds<Points>| {
                    row_measure.record_row_height(idx, bounds.size.height.0);
                })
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
                .child(
                    scroll()
                        .element_ref(&scroll_ref)
                        .max_h(px(POPOVER_LIST_MAX_HEIGHT_PX))
                        .child(rows),
                ),
        )
}

/// Renders the floating `/` slash command picker card above the composer.
pub fn render_slash_popover_card(
    items: &[BotSlashCommandItem],
    selected_idx: Signal<usize>,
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

    let measure = PopoverRowMeasure::new(items.len(), SLASH_ROW_ESTIMATED_HEIGHT_PX, None, 0.0);
    let scroll_ref = element_ref();
    bind_popover_autoscroll(scroll_ref, selected_idx, items.len(), measure.clone());

    let last_idx = items.len().saturating_sub(1);
    let active_bg = theme.surface_active;
    let inactive_bg = with_alpha(theme.surface_hover, 0.0);

    let mut rows = view().w_full().gap(px(POPOVER_ROW_GAP_PX));
    for (idx, item) in items.iter().enumerate() {
        let pick_fn = on_pick.clone();
        let kind = item.kind.clone();
        let row_measure = measure.clone();

        rows = rows.child(
            button()
                .on_press(move || pick_fn(kind.clone()))
                .w_full()
                .px(px(9.0))
                .py(px(6.5))
                .rounded(px(9.0))
                .bg(move || {
                    if selected_idx.get().min(last_idx) == idx {
                        active_bg
                    } else {
                        inactive_bg
                    }
                })
                .hover(move |s| s.bg(theme.surface_hover))
                .on_layout(move |bounds: &Bounds<Points>| {
                    row_measure.record_row_height(idx, bounds.size.height.0);
                })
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
                .child(
                    scroll()
                        .element_ref(&scroll_ref)
                        .max_h(px(POPOVER_LIST_MAX_HEIGHT_PX))
                        .child(rows),
                ),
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

    fn sample_image_attachment(label: &str, uri: &str) -> MessageAttachment {
        MessageAttachment {
            label: label.into(),
            uri: Some(uri.into()),
            mime_type: Some("image/png".into()),
            inline_text_offset: None,
        }
    }

    fn assert_non_breaking_vbx_marker(marker: &str) {
        assert!(
            marker.starts_with(INLINE_ATTACHMENT_MARKER_PREFIX) && marker.ends_with('_'),
            "expected vbx marker, got `{marker}`"
        );
        let chars: Vec<char> = marker.chars().collect();
        for pair in chars.windows(2) {
            assert!(
                !input_may_break_after(pair[0], Some(pair[1])),
                "marker `{marker}` must not contain any line-break opportunity between {:?} and {:?}",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn inline_attachments_stage_deduplicate_and_insert_at_utf16_caret() {
        let mut state = BotComposerInlineAttachmentState::default();
        let img1 = sample_image_attachment("粘贴的图片.png", "file:///tmp/pasted-1.png");
        let img2 = sample_image_attachment("粘贴的图片.png", "file:///tmp/pasted-2.png");

        // "看图🎨这里" -> "看图🎨" has 2 + 2 = 4 UTF-16 code units.
        let initial = "看图🎨这里";
        let res1 = state
            .sync_from_host_attachments("direct:s1", initial, 4, std::slice::from_ref(&img1))
            .expect("first image should insert non-breaking marker");
        assert!(res1.inserted_new);
        let m1 = state.bindings()[0].placeholder.clone();
        assert_non_breaking_vbx_marker(&m1);
        assert_eq!(res1.next_text, format!("看图🎨 {m1} 这里"));

        // Staging a second image with the same filename allocates a distinct non-breaking marker.
        let res2 = state
            .sync_from_host_attachments(
                "direct:s1",
                &res1.next_text,
                res1.next_caret_utf16,
                &[img1.clone(), img2.clone()],
            )
            .expect("second image should insert distinct marker");
        assert!(res2.inserted_new);
        let m2 = state.bindings()[1].placeholder.clone();
        assert_non_breaking_vbx_marker(&m2);
        assert_ne!(m1, m2);
        assert_eq!(res2.next_text, format!("看图🎨 {m1} {m2} 这里"));

        // Resolving submission strips both markers and records exact UTF-16 offsets.
        let (clean, submitted) = state.resolve_submission(&res2.next_text, &[img1, img2]);
        assert_eq!(clean, "看图🎨 这里");
        assert_eq!(submitted.len(), 2);
        assert_eq!(submitted[0].inline_text_offset, Some(4));
        let second_off = submitted[1].inline_text_offset.unwrap();
        assert!(second_off >= 4 && second_off <= clean.encode_utf16().count() as u32);
    }

    #[test]
    fn inline_attachment_backspace_removes_remnant_restores_caret_and_suppresses_resurrection() {
        let mut state = BotComposerInlineAttachmentState::default();
        let img = sample_image_attachment("粘贴的图片.png", "file:///tmp/pasted-1.png");
        let res = state
            .sync_from_host_attachments("direct:s1", "hello world", 5, std::slice::from_ref(&img))
            .unwrap();
        let marker = state.bindings()[0].placeholder.clone();
        assert_eq!(res.next_text, format!("hello {marker} world"));

        // Simulate user hitting Backspace on the closing `_` of the marker.
        let damaged = format!("hello {} world", &marker[..marker.len() - 1]);
        let edit = state.on_user_text_edit(&res.next_text, &damaged);
        assert_eq!(edit.next_text, "hello world");
        assert_eq!(
            edit.removed_attachment_keys,
            vec!["file:///tmp/pasted-1.png"]
        );
        assert_eq!(edit.next_caret_utf16, Some(6));

        // Stale host snapshot that still contains `img` must NOT resurrect it.
        assert!(
            state
                .sync_from_host_attachments(
                    "direct:s1",
                    &edit.next_text,
                    6,
                    std::slice::from_ref(&img)
                )
                .is_none()
        );

        // Once host confirms removal (empty list), re-staging the same URI later works again.
        assert!(
            state
                .sync_from_host_attachments("direct:s1", &edit.next_text, 6, &[])
                .is_none()
        );
        let re_added = state
            .sync_from_host_attachments("direct:s1", &edit.next_text, 6, std::slice::from_ref(&img))
            .expect("re-staging after host confirms removal should insert again");
        let m_new = state.bindings()[0].placeholder.clone();
        assert_eq!(re_added.next_text, format!("hello {m_new} world"));
    }

    #[test]
    fn inline_attachment_remove_by_index_strips_marker() {
        let mut state = BotComposerInlineAttachmentState::default();
        let img = sample_image_attachment("screen.png", "file:///tmp/screen.png");
        let res = state
            .sync_from_host_attachments("room:r1", "before after", 6, std::slice::from_ref(&img))
            .unwrap();
        let marker = state.bindings()[0].placeholder.clone();
        assert_eq!(res.next_text, format!("before {marker} after"));

        let updated = state
            .remove_attachment_by_index(&res.next_text, std::slice::from_ref(&img), 0)
            .expect("removing attachment should strip marker");
        assert_eq!(updated, "before after");
        assert!(
            state
                .sync_from_host_attachments("room:r1", &updated, 6, std::slice::from_ref(&img))
                .is_none()
        );
    }

    #[test]
    fn inline_attachment_rehydrate_from_queued_message_avoids_duplicate_on_host_sync() {
        let mut state = BotComposerInlineAttachmentState::default();
        let mut img = sample_image_attachment("粘贴的图片.png", "file:///tmp/q.png");
        img.inline_text_offset = Some(3);

        let restored = state.rehydrate_from_queued_message(
            "direct:s1",
            "请看看这里",
            std::slice::from_ref(&img),
        );
        let marker = state.bindings()[0].placeholder.clone();
        assert_non_breaking_vbx_marker(&marker);
        assert_eq!(restored, format!("请看看 {marker} 这里"));

        // When host completes RestoreComposerAttachments, sync must not duplicate.
        assert!(
            state
                .sync_from_host_attachments("direct:s1", &restored, 15, std::slice::from_ref(&img))
                .is_none()
        );

        // Re-submitting preserves exact inline offset 3.
        let (clean, submitted) = state.resolve_submission(&restored, &[img]);
        assert_eq!(clean, "请看看 这里");
        assert_eq!(submitted.len(), 1);
        assert_eq!(submitted[0].inline_text_offset, Some(3));
    }

    #[test]
    fn inline_attachment_scope_switch_rebinds_existing_marker_without_duplicating() {
        let mut state = BotComposerInlineAttachmentState::default();
        let img = sample_image_attachment("shot.png", "file:///tmp/shot.png");

        let seeded = state
            .sync_from_host_attachments("direct:a", "check please", 5, std::slice::from_ref(&img))
            .unwrap();
        let saved_marker = state.bindings()[0].placeholder.clone();

        // Switch away to scope B and back to scope A with the saved draft.
        assert!(
            state
                .sync_from_host_attachments("direct:b", "", 0, &[])
                .is_none()
        );
        assert!(state.bindings().is_empty());

        let rev_before = state.revision();
        assert!(
            state
                .sync_from_host_attachments(
                    "direct:a",
                    &seeded.next_text,
                    0,
                    std::slice::from_ref(&img),
                )
                .is_none()
        );
        assert_eq!(state.bindings().len(), 1);
        assert_eq!(state.bindings()[0].placeholder, saved_marker);
        assert!(
            state.revision() > rev_before,
            "rebinding on scope switch must bump revision so overlay repaints"
        );
    }

    #[test]
    fn inline_attachment_snaps_atomic_caret_and_expands_partial_selection() {
        let mut state = BotComposerInlineAttachmentState::default();
        let img = sample_image_attachment("粘贴的图片.png", "file:///tmp/snap.png");
        let res = state
            .sync_from_host_attachments("direct:s1", "ab cd", 2, std::slice::from_ref(&img))
            .unwrap();
        let marker = state.bindings()[0].placeholder.clone();
        // Text: "ab {marker} cd" -> marker UTF-16 range is 3..(3 + marker.len())
        let m_start = 3u32;
        let m_end = m_start + marker.len() as u32;

        // Pressing Left from right edge jumps atomically to left edge.
        assert_eq!(
            state.snap_selection_around_placeholders(
                &res.next_text,
                (m_end, m_end),
                (m_end - 1, m_end - 1)
            ),
            Some((m_start, m_start))
        );
        // Pressing Right from left edge jumps atomically to right edge.
        assert_eq!(
            state.snap_selection_around_placeholders(
                &res.next_text,
                (m_start, m_start),
                (m_start + 1, m_start + 1)
            ),
            Some((m_end, m_end))
        );
        // Partial selection overlapping the marker expands to cover the whole marker (forward & reverse).
        assert_eq!(
            state.snap_selection_around_placeholders(&res.next_text, (1, 1), (1, m_start + 2)),
            Some((1, m_end))
        );
        assert_eq!(
            state.snap_selection_around_placeholders(
                &res.next_text,
                (m_end + 2, m_end + 2),
                (m_end + 2, m_end - 2)
            ),
            Some((m_end + 2, m_start))
        );
        // Outside the marker: no snap.
        assert_eq!(
            state.snap_selection_around_placeholders(&res.next_text, (0, 0), (1, 1)),
            None
        );
    }

    #[test]
    fn inline_attachment_overlay_layout_tracks_wrapping_scroll_ime_and_selection() {
        let mut state = BotComposerInlineAttachmentState::default();
        let img = sample_image_attachment("粘贴的图片.png", "file:///tmp/layout.png");
        // Fixed 10pt per char measurer for deterministic geometry assertions.
        let mono = |s: &str| s.chars().count() as f32 * 10.0;
        let res = state
            .sync_from_host_attachments_with(
                "direct:s1",
                "这是图片",
                0,
                std::slice::from_ref(&img),
                240.0,
                mono,
                mono,
            )
            .unwrap();
        let marker = state.bindings()[0].placeholder.clone();
        let expected_w = mono(&marker);
        assert!(
            (100.0..=240.0).contains(&expected_w),
            "marker width {expected_w} should reserve pill width"
        );

        // 1. Flush at column 0 on line 0 (`{marker} 这是图片`).
        let items = layout_inline_composer_attachments(
            &res.next_text,
            "",
            0,
            (0, 0),
            state.bindings(),
            400.0,
            80.0,
            0.0,
            21.6,
            mono,
        );
        assert_eq!(items.len(), 1);
        assert!((items[0].x - 0.0).abs() < 0.01);
        assert!((items[0].y - 0.0).abs() < 0.01);
        assert!((items[0].width - expected_w).abs() < 0.01);
        assert!((items[0].height - 21.6).abs() < 0.01);
        assert!(!items[0].selected);

        // 2. When preceded by text that leaves too little room, the marker wraps intact onto line 1 at x = 0.
        let wrapped_text = format!("hello world {marker} tail");
        let wrap_w = expected_w + 40.0;
        let wrapped_items = layout_inline_composer_attachments(
            &wrapped_text,
            "",
            0,
            (0, wrapped_text.encode_utf16().count() as u32),
            state.bindings(),
            wrap_w,
            80.0,
            0.0,
            21.6,
            mono,
        );
        assert_eq!(wrapped_items.len(), 1);
        assert!(
            (wrapped_items[0].x - 0.0).abs() < 0.01,
            "wrapped marker must start at x=0 on the next line, got {}",
            wrapped_items[0].x
        );
        assert!((wrapped_items[0].y - 21.6).abs() < 0.01);
        assert!(
            wrapped_items[0].selected,
            "Select All must mark inline pill selected"
        );

        // 3. IME composition before the marker shifts it right by the composition width.
        let ime_items = layout_inline_composer_attachments(
            &res.next_text,
            "abc",
            0,
            (0, 0),
            state.bindings(),
            400.0,
            80.0,
            0.0,
            21.6,
            mono,
        );
        assert_eq!(ime_items.len(), 1);
        assert!((ime_items[0].x - 30.0).abs() < 0.01);

        // 4. Vertical scroll shifts y upward and clips pills scrolled above the viewport.
        let scrolled_out = layout_inline_composer_attachments(
            &res.next_text,
            "",
            0,
            (0, 0),
            state.bindings(),
            400.0,
            80.0,
            30.0,
            21.6,
            mono,
        );
        assert!(
            scrolled_out.is_empty(),
            "chip scrolled completely above viewport must hide"
        );
    }

    #[test]
    fn colleague_bots_surface_in_at_mentions_and_insert_bot_name() {
        let mut snap = BotSpaceSnapshot::default();
        snap.peer_instances.push(vibex_core::PeerInstanceSummary {
            instance_id: "colleague-wang".to_string(),
            server_id: "srv-wang".to_string(),
            display_name: "老王".to_string(),
            transport_kind: vibex_core::PeerTransportKind::Direct,
            trust_tier: vibex_core::PeerTrustTier::RestrictedPeer,
            default_peer_link_preset: vibex_core::BotPeerLinkPreset::ReviewBeforeSend,
            confirm_before_autonomous_ask: true,
            online: true,
            capabilities: Vec::new(),
            last_seen_at_ms: None,
        });
        snap.remote_peer_bots.insert(
            "colleague-wang".to_string(),
            vec![vibex_core::DiscoverablePeerBotSummary {
                bot_id: BotId::parse("bot_wang_be").unwrap(),
                slug: "backend-helper".to_string(),
                name: "后端助手".to_string(),
                description: "Backend API owner".to_string(),
                avatar: None,
                avatar_id: None,
                avatar_color: None,
                paused: false,
                autonomy_preset: vibex_core::BotAutonomyPreset::default(),
                execution_policy: vibex_core::BotExecutionPolicy::default(),
            }],
        );

        let hits = filter_mention_candidates(&snap, None, "老王");
        assert_eq!(hits.len(), 1);
        match &hits[0] {
            BotMentionCandidate::ColleagueBot {
                instance_label,
                bot_name,
                online,
                ..
            } => {
                assert_eq!(instance_label, "老王");
                assert_eq!(bot_name, "后端助手");
                assert!(*online);
            }
            other => panic!("expected ColleagueBot, got {other:?}"),
        }
        let inserted = apply_mention_insertion("帮我问下 @老王", 13, &hits[0]);
        assert_eq!(inserted, "帮我问下 @后端助手 ");
    }

    #[test]
    fn popover_reveal_scroll_keeps_selected_row_in_viewport() {
        // 12 rows of 34px + 2px gap => content_h = 12 * 34 + 11 * 2 = 430px, viewport = 240px.
        let heights = vec![34.0; 12];
        let vh = 240.0;
        let (top0, h0, content_h) = compute_popover_row_geometry(&heights, 0, None, 0.0);
        assert!((content_h - 430.0).abs() < 0.01);
        let max_y = content_h - vh;

        // Visible rows near the top require no scroll.
        assert_eq!(
            compute_popover_reveal_scroll_y(top0, h0, 0.0, vh, max_y),
            None
        );
        let (top5, h5, _) = compute_popover_row_geometry(&heights, 5, None, 0.0);
        assert_eq!(
            compute_popover_reveal_scroll_y(top5, h5, 0.0, vh, max_y),
            None
        );

        // Moving to row 6 (bottom = 250 > 240 - 4) scrolls down to keep it fully visible.
        let (top6, h6, _) = compute_popover_row_geometry(&heights, 6, None, 0.0);
        let scroll_after_6 = compute_popover_reveal_scroll_y(top6, h6, 0.0, vh, max_y)
            .expect("row 6 should scroll into view");
        assert!(
            top6 >= scroll_after_6 && top6 + h6 <= scroll_after_6 + vh,
            "row 6 [{top6}, {}] must lie inside [{scroll_after_6}, {}]",
            top6 + h6,
            scroll_after_6 + vh
        );

        // Moving to the last row (index 11) scrolls to the bottom clamp.
        let (top11, h11, _) = compute_popover_row_geometry(&heights, 11, None, 0.0);
        let scroll_after_11 =
            compute_popover_reveal_scroll_y(top11, h11, scroll_after_6, vh, max_y)
                .expect("row 11 should scroll into view");
        assert!((scroll_after_11 - max_y).abs() < 0.01);

        // Wrapping back to row 0 scrolls back to top.
        assert_eq!(
            compute_popover_reveal_scroll_y(top0, h0, scroll_after_11, vh, max_y),
            Some(0.0)
        );

        // Linked Bots section header shifts following rows accurately.
        let (top6_hdr, _, content_hdr) = compute_popover_row_geometry(&heights, 6, Some(6), 23.0);
        assert!((top6_hdr - (top6 + 23.0 + POPOVER_ROW_GAP_PX)).abs() < 0.01);
        assert!((content_hdr - (content_h + 23.0 + POPOVER_ROW_GAP_PX)).abs() < 0.01);
    }

    #[test]
    fn mention_popover_card_emits_scroll_to_on_keyboard_navigation() {
        use nsh_core::{
            AttributedText, Command, Core, EventKind, EventPayload, MountItem, NodeId, TextEngine,
            TextLayout,
            element::{JsEvent, Root},
            geometry::{Points, Size},
        };

        #[derive(Default)]
        struct SimpleTextEngine;

        impl TextEngine for SimpleTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => Size {
                        width: Points(max),
                        height: Points((natural_w / max).ceil().max(1.0) * 20.0),
                    },
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(20.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        #[component]
        fn MentionPopoverStage() -> impl IntoElement {
            let sel = signal(0usize);
            let cands: Vec<BotMentionCandidate> = (0..12)
                .map(|i| BotMentionCandidate::Session {
                    id: VibexSessionId::parse(format!("session_{i}")).unwrap(),
                    title: format!("Session {i}"),
                    project_name: "vibex".into(),
                })
                .collect();
            let theme = SpaceTheme::from_snapshot(&BotSpaceSnapshot::default());
            view()
                .flex_col()
                .child(
                    view()
                        .flex_row()
                        .child(button().on_press(move || sel.set(9)).child(text("sel-9")))
                        .child(button().on_press(move || sel.set(0)).child(text("sel-0"))),
                )
                .child(render_mention_popover_card(
                    &cands,
                    sel,
                    px(500.0).into(),
                    BotSpaceLocale::ZhCn,
                    theme,
                    |_| {},
                ))
        }

        #[derive(Default)]
        struct StageTree {
            parents: HashMap<NodeId, NodeId>,
            texts: HashMap<NodeId, String>,
            pressable: HashSet<NodeId>,
            scroll_targets: Vec<f32>,
        }

        impl StageTree {
            fn pump(&mut self, core: &mut Core<SimpleTextEngine>) {
                for _ in 0..8 {
                    let mut events = Vec::new();
                    core.take_events(&mut events);
                    let mut had_layout = false;
                    for ev in events {
                        if let JsEvent::LayoutListener {
                            host,
                            id,
                            listener,
                            frame,
                        } = ev
                        {
                            core.component_layout(host, id, &listener, frame);
                            had_layout = true;
                        }
                    }
                    let Some(batch) = core.commit() else {
                        if !had_layout {
                            break;
                        }
                        continue;
                    };
                    for item in batch.items {
                        match item {
                            MountItem::Insert { parent, child, .. } => {
                                self.parents.insert(child, parent);
                            }
                            MountItem::Remove { id } => {
                                self.parents.remove(&id);
                            }
                            MountItem::Delete { id } => {
                                self.parents.remove(&id);
                                self.texts.remove(&id);
                                self.pressable.remove(&id);
                            }
                            MountItem::Text { id, text, .. } => {
                                self.texts.insert(id, text.text.to_string());
                            }
                            MountItem::Events { id, events } => {
                                if events.contains(EventKind::Press) {
                                    self.pressable.insert(id);
                                } else {
                                    self.pressable.remove(&id);
                                }
                            }
                            MountItem::Command {
                                command: Command::ScrollTo { y, animated, .. },
                                ..
                            } if !animated => {
                                self.scroll_targets.push(y.0);
                            }
                            _ => {}
                        }
                    }
                }
            }

            fn pressable_ancestor(&self, needle: &str) -> NodeId {
                let text_id = self
                    .texts
                    .iter()
                    .find(|(_, t)| t.as_str() == needle)
                    .map(|(&id, _)| id)
                    .unwrap_or_else(|| panic!("missing button label {needle}"));
                let mut cur = Some(text_id);
                while let Some(id) = cur {
                    if self.pressable.contains(&id) {
                        return id;
                    }
                    cur = self.parents.get(&id).copied();
                }
                panic!("missing pressable ancestor for {needle}");
            }
        }

        let mut core = Core::new(
            SimpleTextEngine,
            Size {
                width: Points(600.0),
                height: Points(400.0),
            },
        );
        core.mount_root(&Root::new::<MentionPopoverStage>(|| ()));
        let mut tree = StageTree::default();
        tree.pump(&mut core);
        assert!(
            tree.scroll_targets.is_empty(),
            "row 0 is already visible at top; unexpected initial scrolls: {:?}",
            tree.scroll_targets
        );

        // Move selection down past the 240px viewport to row 9.
        let btn_9 = tree.pressable_ancestor("sel-9");
        core.component_event(btn_9, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);
        assert!(
            tree.scroll_targets.iter().any(|&y| y > 60.0),
            "selecting row 9 must scroll list down into view, got {:?}",
            tree.scroll_targets
        );

        // Wrap selection back to row 0 -> must scroll back to top (0.0).
        tree.scroll_targets.clear();
        let btn_0 = tree.pressable_ancestor("sel-0");
        core.component_event(btn_0, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);
        assert!(
            tree.scroll_targets.iter().any(|&y| y <= 0.5),
            "wrapping to row 0 must scroll back to top, got {:?}",
            tree.scroll_targets
        );
    }

    #[test]
    fn image_dimension_cache_evicts_least_recently_used_incrementally() {
        let mut cache = ImageDimensionCache::new(IMAGE_DIM_CACHE_LIMIT);
        for i in 0..IMAGE_DIM_CACHE_LIMIT {
            cache.insert(format!("/img/{i}.png"), Some((100 + i as u32, 80)));
        }
        assert_eq!(cache.len(), IMAGE_DIM_CACHE_LIMIT);

        // Refresh entry 0 so entry 1 becomes the least recently used entry.
        assert_eq!(cache.get("/img/0.png"), Some(Some((100, 80))));

        // Inserting the (IMAGE_DIM_CACHE_LIMIT + 1)-th entry evicts only entry 1.
        cache.insert(
            format!("/img/{IMAGE_DIM_CACHE_LIMIT}.png"),
            Some((999, 777)),
        );
        assert_eq!(cache.len(), IMAGE_DIM_CACHE_LIMIT);
        assert!(
            cache.contains_key("/img/0.png"),
            "hot entry 0 must survive overflow eviction"
        );
        assert!(
            !cache.contains_key("/img/1.png"),
            "least recently used entry 1 must be evicted"
        );
        assert!(cache.contains_key("/img/2.png"));
        assert!(cache.contains_key(&format!("/img/{IMAGE_DIM_CACHE_LIMIT}.png")));

        // Updating an existing key refreshes recency without evicting another entry.
        cache.insert("/img/2.png".to_string(), Some((320, 240)));
        assert_eq!(cache.len(), IMAGE_DIM_CACHE_LIMIT);
        assert_eq!(cache.order.len(), IMAGE_DIM_CACHE_LIMIT);
        assert_eq!(cache.get("/img/2.png"), Some(Some((320, 240))));

        // End-to-end check on `cached_local_image_dimensions` across IMAGE_DIM_CACHE_LIMIT + 1 lookups.
        const TINY_PNG_1X1: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, b'I', b'D', b'A', b'T', 0x08,
            0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D,
            0xB0, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
        ];
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let hot_path = std::env::temp_dir().join(format!(
            "vibex-bot-ui-lru-hot-{}-{unique}.png",
            std::process::id()
        ));
        std::fs::write(&hot_path, TINY_PNG_1X1).expect("write tiny png");
        let hot_str = hot_path.to_string_lossy().into_owned();
        assert_eq!(cached_local_image_dimensions(&hot_str), Some((1, 1)));

        for i in 0..(IMAGE_DIM_CACHE_LIMIT - 1) {
            let missing = format!("/nonexistent/vibex-lru-{unique}/{i}.png");
            assert_eq!(cached_local_image_dimensions(&missing), None);
        }
        // Touch hot_str again so it is most-recently-used right before exceeding the cap.
        assert_eq!(cached_local_image_dimensions(&hot_str), Some((1, 1)));
        let overflow_missing = format!("/nonexistent/vibex-lru-{unique}/overflow.png");
        assert_eq!(cached_local_image_dimensions(&overflow_missing), None);

        // Delete the file from disk: a cache hit proves LRU retained it instead of full-wiping.
        let _ = std::fs::remove_file(&hot_path);
        assert_eq!(
            cached_local_image_dimensions(&hot_str),
            Some((1, 1)),
            "hot cached image dimensions must remain cached after exceeding IMAGE_DIM_CACHE_LIMIT"
        );
    }

    #[test]
    fn image_dimension_cache_recovers_after_mutex_poisoning() {
        const TINY_PNG_1X1: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, b'I', b'D', b'A', b'T', 0x08,
            0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D,
            0xB0, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
        ];
        let cache = Mutex::new(ImageDimensionCache::new(IMAGE_DIM_CACHE_LIMIT));
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = cache.lock().unwrap();
            panic!("poison image dimension cache");
        }));
        assert!(cache.is_poisoned());

        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "vibex-bot-ui-poison-cache-{}-{unique}.png",
            std::process::id()
        ));
        std::fs::write(&path, TINY_PNG_1X1).expect("write tiny png");
        let path_str = path.to_string_lossy().into_owned();

        assert_eq!(
            cached_local_image_dimensions_in(&cache, &path_str),
            Some((1, 1))
        );
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            cached_local_image_dimensions_in(&cache, &path_str),
            Some((1, 1)),
            "poisoned image dimension cache must recover and serve cached entries"
        );
    }

    #[test]
    fn cloud_slash_commands_only_include_supported_controls() {
        let idle = filter_cloud_slash_commands(false, false, true, "", BotSpaceLocale::En);
        let cmds: Vec<&str> = idle.iter().map(|i| i.command).collect();
        assert_eq!(cmds, vec!["/pause"]);

        let paused_busy = filter_cloud_slash_commands(true, true, true, "", BotSpaceLocale::ZhCn);
        let cmds_busy: Vec<&str> = paused_busy.iter().map(|i| i.command).collect();
        assert_eq!(cmds_busy, vec!["/resume", "/stop"]);

        let no_cancel = filter_cloud_slash_commands(false, true, false, "", BotSpaceLocale::En);
        let cmds_no_cancel: Vec<&str> = no_cancel.iter().map(|i| i.command).collect();
        assert_eq!(cmds_no_cancel, vec!["/pause"]);

        // Local-only slash commands never match for Cloud Assistants.
        for unsupported in ["btw", "new", "reset", "soul", "memory"] {
            assert!(
                filter_cloud_slash_commands(false, true, true, unsupported, BotSpaceLocale::En)
                    .is_empty(),
                "cloud slash picker must exclude /{unsupported}"
            );
        }
    }
}
