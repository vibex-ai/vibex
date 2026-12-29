//! Terminal UI `[Bots]` sidebar section, status-bar `Needs you` badge, and
//! keyboard-first `Needs you` approval overlay (`P2-T10`).
//!
//! Consumes the shared [`BotSidebarProjection`] and [`BotNeedsYouEntry`] types
//! from `vibex-desktop-model` and `vibex-core` so TUI stays aligned with
//! Desktop and Mobile without duplicating state logic.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
use vibex_core::{
    BotExpressionState, BotId, BotNeedsYouEntry, BotPeerLinkPreset, PeerNeedsYouActionKind,
    VibexSessionId,
};

/// Canonical localized label for each of the 4 colleague Bot Peer Link presets
/// (`不互联` / `只传话` / `先审后发` / `信任互联`) shared across TUI surfaces.
pub fn peer_link_preset_label_for_locale(
    preset: BotPeerLinkPreset,
    locale: Locale,
) -> &'static str {
    match preset {
        BotPeerLinkPreset::Off => locale.text("Off", "不互联", "不互聯"),
        BotPeerLinkPreset::RelayOnly => locale.text("Relay Only", "只传话", "只傳話"),
        BotPeerLinkPreset::ReviewBeforeSend => locale.text("Review First", "先审后发", "先審後發"),
        BotPeerLinkPreset::TrustedAuto => locale.text("Trusted Link", "信任互联", "信任互聯"),
    }
}
use vibex_desktop_model::{BotSidebarCollapsedBadge, BotSidebarProjection};
use vibex_ui::{bot_expression_label_for_locale, locale::Locale};

/// One rendered row inside the TUI `[Bots]` sidebar section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TuiBotSidebarRow {
    pub bot_id: BotId,
    pub home_session_id: Option<VibexSessionId>,
    pub glyph: &'static str,
    pub name: String,
    pub status_label: &'static str,
    pub active_workers: usize,
    pub needs_you_count: usize,
    pub selected: bool,
}

impl TuiBotSidebarRow {
    /// Formats a single compact terminal line for this Bot row.
    pub fn format_line(&self) -> String {
        let mut suffix = String::new();
        if self.needs_you_count > 0 {
            suffix.push_str(&format!(" [{}!]", self.needs_you_count));
        } else if self.active_workers > 0 {
            suffix.push_str(&format!(" [{}w]", self.active_workers));
        }
        format!("{} {}{}", self.glyph, self.name, suffix)
    }
}

/// Terminal `[Bots]` sidebar section derived from [`BotSidebarProjection`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TuiBotSidebarSection {
    pub header: String,
    pub rows: Vec<TuiBotSidebarRow>,
    pub total_needs_you: usize,
}

impl TuiBotSidebarSection {
    pub fn from_projection(projection: &BotSidebarProjection, ascii_only: bool) -> Self {
        Self::from_projection_for_locale(projection, ascii_only, Locale::En)
    }

    pub fn from_projection_for_locale(
        projection: &BotSidebarProjection,
        ascii_only: bool,
        locale: Locale,
    ) -> Self {
        let header = match projection.collapsed_badge {
            BotSidebarCollapsedBadge::NeedsYou(n) => locale.text_filled(
                "[Bots · {count} needs you]",
                "[机器人 · {count} 项待你处理]",
                "[機器人 · {count} 項待你處理]",
                &[("count", n.to_string())],
            ),
            BotSidebarCollapsedBadge::Working(n) => locale.text_filled(
                "[Bots · {count} working]",
                "[机器人 · {count} 个运行中]",
                "[機器人 · {count} 個執行中]",
                &[("count", n.to_string())],
            ),
            BotSidebarCollapsedBadge::Quiet => {
                locale.text("[Bots]", "[机器人]", "[機器人]").to_string()
            }
        };
        let rows = projection
            .entries
            .iter()
            .map(|entry| TuiBotSidebarRow {
                bot_id: entry.bot_id.clone(),
                home_session_id: entry.home_session_id.clone(),
                glyph: expression_glyph(entry.expression, ascii_only),
                name: entry.name.clone(),
                status_label: bot_expression_label_for_locale(entry.expression, locale),
                active_workers: entry.active_workers,
                needs_you_count: entry.needs_you_count,
                selected: entry.selected,
            })
            .collect();
        Self {
            header,
            rows,
            total_needs_you: projection.total_needs_you,
        }
    }
}

/// Maps a [`BotExpressionState`] to a calm monochrome-friendly terminal glyph.
pub fn expression_glyph(state: BotExpressionState, ascii_only: bool) -> &'static str {
    if ascii_only {
        match state {
            BotExpressionState::Idle => "o",
            BotExpressionState::Working => "*",
            BotExpressionState::NeedsYou => "!",
            BotExpressionState::Waiting => "~",
            BotExpressionState::Paused => "=",
            BotExpressionState::Celebration => "+",
        }
    } else {
        match state {
            BotExpressionState::Idle => "○",
            BotExpressionState::Working => "●",
            BotExpressionState::NeedsYou => "!",
            BotExpressionState::Waiting => "◔",
            BotExpressionState::Paused => "‖",
            BotExpressionState::Celebration => "✦",
        }
    }
}

/// Formats the calm status-bar `Needs you` badge. Returns `None` when count is 0.
pub fn format_tui_needs_you_badge(count: usize) -> Option<String> {
    format_tui_needs_you_badge_for_locale(count, Locale::En)
}

/// Formats the calm status-bar `Needs you` badge in `locale`.
pub fn format_tui_needs_you_badge_for_locale(count: usize, locale: Locale) -> Option<String> {
    if count == 0 {
        None
    } else {
        Some(locale.text_filled(
            "Needs you: {count}",
            "待你处理：{count}",
            "待你處理：{count}",
            &[("count", count.to_string())],
        ))
    }
}

/// Intent emitted by keyboard handling inside [`TuiNeedsYouOverlayState`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TuiNeedsYouAction {
    None,
    Close,
    Approve {
        entry_id: String,
        bot_id: BotId,
    },
    Dismiss {
        entry_id: String,
        bot_id: BotId,
    },
    Open {
        bot_id: BotId,
        session_id: Option<VibexSessionId>,
    },
}

/// Keyboard-driven `Needs you` approval overlay state (`P2-T10`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TuiNeedsYouOverlayState {
    pub open: bool,
    pub entries: Vec<BotNeedsYouEntry>,
    pub selected: usize,
}

impl TuiNeedsYouOverlayState {
    pub fn open_with(&mut self, entries: Vec<BotNeedsYouEntry>) {
        self.entries = entries;
        self.selected = 0;
        self.open = true;
    }

    /// Replaces the displayed entries while preserving selection on the same
    /// entry id when still present (otherwise clamping `selected` in-bounds).
    pub fn sync_entries(&mut self, entries: Vec<BotNeedsYouEntry>) {
        let prev_id = self.selected_entry().map(|entry| entry.id.clone());
        self.entries = entries;
        if let Some(prev_id) = prev_id
            && let Some(pos) = self.entries.iter().position(|e| e.id == prev_id)
        {
            self.selected = pos;
        } else if self.entries.is_empty() {
            self.selected = 0;
        } else if self.selected >= self.entries.len() {
            self.selected = self.entries.len() - 1;
        }
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn selected_entry(&self) -> Option<&BotNeedsYouEntry> {
        self.entries.get(self.selected)
    }

    /// Handles navigation (`j`/`k`/arrows) and actions (`a` approve, `d` dismiss,
    /// `o`/`Enter` open session, `Esc`/`q` close).
    pub fn handle_key(&mut self, key: KeyEvent) -> TuiNeedsYouAction {
        if !self.open {
            return TuiNeedsYouAction::None;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.open = false;
                TuiNeedsYouAction::Close
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if !self.entries.is_empty() {
                    self.selected = (self.selected + 1) % self.entries.len();
                }
                TuiNeedsYouAction::None
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if !self.entries.is_empty() {
                    self.selected = if self.selected == 0 {
                        self.entries.len() - 1
                    } else {
                        self.selected - 1
                    };
                }
                TuiNeedsYouAction::None
            }
            KeyCode::Char('a') => self
                .selected_entry()
                .map(|entry| TuiNeedsYouAction::Approve {
                    entry_id: entry.id.clone(),
                    bot_id: entry.bot_id.clone(),
                })
                .unwrap_or(TuiNeedsYouAction::None),
            KeyCode::Char('d') => self
                .selected_entry()
                .map(|entry| TuiNeedsYouAction::Dismiss {
                    entry_id: entry.id.clone(),
                    bot_id: entry.bot_id.clone(),
                })
                .unwrap_or(TuiNeedsYouAction::None),
            KeyCode::Char('o') | KeyCode::Enter => self
                .selected_entry()
                .map(|entry| TuiNeedsYouAction::Open {
                    bot_id: entry.bot_id.clone(),
                    session_id: entry
                        .worker_session_id
                        .clone()
                        .or_else(|| Some(entry.session_id.clone())),
                })
                .unwrap_or(TuiNeedsYouAction::None),
            _ => TuiNeedsYouAction::None,
        }
    }
}

/// Projects `BotStatusSnapshot` records into unified `BotNeedsYouEntry` rows
/// for the TUI `Needs you` overlay and status-bar badge.
///
/// Merges direct `needs_you` entries (items and permission requests) with
/// unaccepted `pending_offers` (such as M6 Forge CI/release/write approvals),
/// skipping locally dismissed offer IDs, deduplicating by `(bot_id, id)`, and
/// sorting newest-first.
pub fn collect_needs_you_entries_from_statuses(
    statuses: &[vibex_core::BotStatusSnapshot],
    dismissed_offer_ids: &std::collections::HashSet<String>,
) -> Vec<BotNeedsYouEntry> {
    let mut seen: std::collections::HashSet<(String, String)> = std::collections::HashSet::new();
    let mut entries: Vec<BotNeedsYouEntry> = Vec::new();

    for status in statuses {
        for entry in &status.needs_you {
            let key = (entry.bot_id.as_str().to_string(), entry.id.clone());
            if seen.insert(key) {
                entries.push(entry.clone());
            }
        }
        for offer in &status.pending_offers {
            if offer.accepted
                || offer.dismissed
                || status.bot.accepted_offers.contains(&offer.offer_id)
                || dismissed_offer_ids.contains(&offer.offer_id)
            {
                continue;
            }
            let entry_id = format!("offer:{}", offer.offer_id);
            let key = (status.bot.id.as_str().to_string(), entry_id.clone());
            if !seen.insert(key) {
                continue;
            }
            let session_id = status
                .bot
                .home_session_id
                .clone()
                .or_else(|| {
                    status
                        .active_workers
                        .iter()
                        .find_map(|worker| worker.child_session_id.clone())
                })
                .unwrap_or_else(VibexSessionId::new);
            let detail = if offer.description.trim().is_empty() {
                offer.action_label.clone()
            } else if offer.action_label.trim().is_empty() {
                offer.description.clone()
            } else {
                format!("[{}] {}", offer.action_label, offer.description)
            };
            entries.push(BotNeedsYouEntry {
                id: entry_id,
                bot_id: status.bot.id.clone(),
                bot_name: status.bot.name.clone(),
                item_id: None,
                item_number: None,
                session_id,
                worker_session_id: None,
                title: offer.title.clone(),
                detail,
                question_detail: None,
                linked_pr_url: None,
                options: Vec::new(),
                approval_request_id: None,
                source_instance_id: None,
                source_instance_label: None,
                peer_collaboration_id: None,
                peer_action_kind: None,
                peer_recipient_label: None,
                peer_reply_draft: None,
                peer_redaction_warning: None,
                cloud_action: None,
                unread: true,
                created_at_ms: status.bot.updated_at_ms,
            });
        }
    }

    entries.sort_by(|a, b| {
        b.created_at_ms
            .cmp(&a.created_at_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    entries
}

/// Renders the `Needs you` approval overlay in a centered modal rectangle.
pub fn render_tui_needs_you_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &TuiNeedsYouOverlayState,
) {
    render_tui_needs_you_overlay_for_locale(frame, area, state, Locale::En);
}

/// Renders the `Needs you` approval overlay in `locale`.
pub fn render_tui_needs_you_overlay_for_locale(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &TuiNeedsYouOverlayState,
    locale: Locale,
) {
    if !state.open {
        return;
    }
    let width = area.width.saturating_sub(8).clamp(32, 78);
    let height = area.height.saturating_sub(6).clamp(8, 22);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    let modal_area = Rect::new(x, y, width, height);

    frame.render_widget(Clear, modal_area);

    let mut lines: Vec<Line<'static>> = Vec::new();
    if state.entries.is_empty() {
        lines.push(Line::from(locale.text(
            "All quiet. No Bots need a decision right now.",
            "目前一切顺利，没有需要确认的事项。",
            "目前一切順利，沒有需要確認的事項。",
        )));
    } else {
        for (idx, entry) in state.entries.iter().enumerate() {
            let is_selected = idx == state.selected;
            let prefix = if is_selected { "> " } else { "  " };
            let style = if is_selected {
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let instance_suffix = entry
                .source_instance_label
                .as_deref()
                .or(entry.source_instance_id.as_deref())
                .map(|label| format!(" @{label}"))
                .unwrap_or_default();
            lines.push(Line::from(Span::styled(
                format!(
                    "{prefix}[{}{instance_suffix}] {}",
                    entry.bot_name, entry.title
                ),
                style,
            )));
            if entry.peer_collaboration_id.is_some() {
                let recipient = entry
                    .peer_recipient_label
                    .as_deref()
                    .or(entry.source_instance_label.as_deref())
                    .or(entry.source_instance_id.as_deref())
                    .unwrap_or("Peer Bot");
                let action_tag = match entry
                    .peer_action_kind
                    .unwrap_or(PeerNeedsYouActionKind::AnswerColleagueQuestion)
                {
                    PeerNeedsYouActionKind::ReviewOutboundDraft => {
                        locale.text("Review draft", "先审后发", "先審後發")
                    }
                    PeerNeedsYouActionKind::AnswerColleagueQuestion => {
                        locale.text("Bot Link ask", "互联来问", "互聯來問")
                    }
                    PeerNeedsYouActionKind::ApproveConsensus => {
                        locale.text("Approve consensus", "共识确认", "共識確認")
                    }
                    PeerNeedsYouActionKind::ClaimHandoffTask => {
                        locale.text("Task handoff", "任务交接", "任務交接")
                    }
                };
                lines.push(Line::from(Span::styled(
                    locale.text_filled(
                        "    [{kind}] From {name} · Reply will be sent to {name}",
                        "    [{kind}] 来自 {name} · 回复将发给 {name}",
                        "    [{kind}] 來自 {name} · 回覆將發給 {name}",
                        &[
                            ("kind", action_tag.to_string()),
                            ("name", recipient.to_string()),
                        ],
                    ),
                    Style::default().fg(Color::Yellow),
                )));
                if let Some(warning) = entry
                    .peer_redaction_warning
                    .as_deref()
                    .filter(|w| !w.trim().is_empty())
                {
                    lines.push(Line::from(Span::styled(
                        format!("    [!] {warning}"),
                        Style::default().fg(Color::Red),
                    )));
                }
                if let Some(draft) = entry
                    .peer_reply_draft
                    .as_deref()
                    .filter(|d| !d.trim().is_empty())
                {
                    lines.push(Line::from(Span::styled(
                        format!(
                            "    {}: {draft}",
                            locale.text("Draft", "待发草稿", "待發草稿")
                        ),
                        Style::default().fg(Color::Cyan),
                    )));
                }
            }
            if let Some(ref cloud) = entry.cloud_action {
                let header_line = match cloud.kind {
                    vibex_core::CloudAssistantNeedsYouKind::ApproveHandoffSend => locale
                        .text_filled(
                            "    [Cloud Handoff] Will send to {name} (external cloud service)",
                            "    [云端委派] 将发给 {name}（外部云端服务）",
                            "    [雲端委派] 將傳送給 {name}（外部雲端服務）",
                            &[("name", cloud.cloud_bot_name.clone())],
                        ),
                    vibex_core::CloudAssistantNeedsYouKind::ApproveCloudAction => {
                        if cloud.once_only {
                            locale.text_filled(
                                "    [Cloud Approval] From {name} · External account · Single-use only",
                                "    [云端审批] 来自 {name} · 外部账号执行 · 仅限本次生效",
                                "    [雲端審批] 來自 {name} · 外部帳號執行 · 僅限本次生效",
                                &[("name", cloud.cloud_bot_name.clone())],
                            )
                        } else {
                            locale.text_filled(
                                "    [Cloud Approval] From {name} · Acts on external account",
                                "    [云端审批] 来自 {name} · 将在外部账号中执行",
                                "    [雲端審批] 來自 {name} · 將在外部帳號中執行",
                                &[("name", cloud.cloud_bot_name.clone())],
                            )
                        }
                    }
                    vibex_core::CloudAssistantNeedsYouKind::ExternalAppRequired => locale
                        .text_filled(
                            "    [External App] Complete this confirmation in {service}",
                            "    [原应用处理] 请前往 {service} 完成此确认",
                            "    [原應用處理] 請前往 {service} 完成此確認",
                            &[("service", cloud.connector_display_name.clone())],
                        ),
                };
                lines.push(Line::from(Span::styled(
                    header_line,
                    Style::default().fg(Color::Yellow),
                )));
                if cloud.redaction_warning {
                    lines.push(Line::from(Span::styled(
                        format!(
                            "    [!] {}",
                            locale.text(
                                "Potential secret detected & masked; inspect before sending.",
                                "检测到疑似密钥并已自动遮蔽，请检查后再发送。",
                                "偵測到疑似金鑰並已自動遮蔽，請檢查後再傳送。",
                            )
                        ),
                        Style::default().fg(Color::Red),
                    )));
                }
                if let Some(draft) = cloud
                    .outbound_draft
                    .as_deref()
                    .filter(|d| !d.trim().is_empty())
                {
                    let preview: String = draft.trim().chars().take(160).collect();
                    lines.push(Line::from(Span::styled(
                        format!(
                            "    {}: {preview}",
                            locale.text("Outbound", "发送内容", "傳送內容")
                        ),
                        Style::default().fg(Color::Cyan),
                    )));
                }
                if let Some(url) = cloud
                    .external_url
                    .as_deref()
                    .filter(|u| !u.trim().is_empty())
                {
                    lines.push(Line::from(Span::styled(
                        format!("    URL: {url}"),
                        Style::default().fg(Color::Cyan),
                    )));
                }
            }
            if !entry.detail.trim().is_empty() {
                lines.push(Line::from(Span::styled(
                    format!("    {}", entry.detail),
                    Style::default().fg(Color::DarkGray),
                )));
            }
            if !entry.options.is_empty() {
                let prefix_label = locale.text("Options: ", "选项：", "選項：");
                lines.push(Line::from(Span::styled(
                    format!("    {prefix_label}{}", entry.options.join(" | ")),
                    Style::default().fg(Color::Cyan),
                )));
            }
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        locale.text(
            "Keys: j/k move  a approve  d dismiss  o open  Esc close",
            "快捷键：j/k 移动  a 批准  d 忽略  o 打开  Esc 关闭",
            "快捷鍵：j/k 移動  a 批准  d 忽略  o 開啟  Esc 關閉",
        ),
        Style::default().fg(Color::DarkGray),
    )));

    let title = locale.text_filled(
        " Needs you ({count}) ",
        " 待你处理（{count}） ",
        " 待你處理（{count}） ",
        &[("count", state.entries.len().to_string())],
    );
    let paragraph = Paragraph::new(lines)
        .wrap(Wrap { trim: true })
        .block(Block::default().borders(Borders::ALL).title(title));
    frame.render_widget(paragraph, modal_area);
}

/// One multi-Bot collaboration room row formatted for the TUI (`P3-T02`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TuiBotRoomRow {
    pub room_id: String,
    pub title: String,
    pub member_count: usize,
    pub lead_name: String,
    pub last_addressed_name: Option<String>,
}

impl TuiBotRoomRow {
    pub fn format_line(&self) -> String {
        self.format_line_for_locale(Locale::En)
    }

    pub fn format_line_for_locale(&self, locale: Locale) -> String {
        match &self.last_addressed_name {
            Some(last) => locale.text_filled(
                "# {title} ({count} bots · lead {lead} · sticky @{last})",
                "# {title}（{count} 个 Bot · 主控 {lead} · 粘性 @{last}）",
                "# {title}（{count} 個 Bot · 主控 {lead} · 黏性 @{last}）",
                &[
                    ("title", self.title.clone()),
                    ("count", self.member_count.to_string()),
                    ("lead", self.lead_name.clone()),
                    ("last", last.clone()),
                ],
            ),
            None => locale.text_filled(
                "# {title} ({count} bots · lead {lead})",
                "# {title}（{count} 个 Bot · 主控 {lead}）",
                "# {title}（{count} 個 Bot · 主控 {lead}）",
                &[
                    ("title", self.title.clone()),
                    ("count", self.member_count.to_string()),
                    ("lead", self.lead_name.clone()),
                ],
            ),
        }
    }
}

/// Multi-Bot collaboration rooms list rendered in the TUI (`P3-T02`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TuiBotRoomsSection {
    pub header: String,
    pub rows: Vec<TuiBotRoomRow>,
}

impl TuiBotRoomsSection {
    pub fn from_rooms(rooms: &[vibex_core::BotRoomRecord], bots: &[vibex_core::BotRecord]) -> Self {
        Self::from_rooms_for_locale(rooms, bots, Locale::En)
    }

    pub fn from_rooms_for_locale(
        rooms: &[vibex_core::BotRoomRecord],
        bots: &[vibex_core::BotRecord],
        locale: Locale,
    ) -> Self {
        let name_for = |id: &BotId| -> String {
            bots.iter()
                .find(|bot| &bot.id == id)
                .map(|bot| bot.name.clone())
                .unwrap_or_else(|| id.as_str().to_string())
        };
        let rows = rooms
            .iter()
            .map(|room| TuiBotRoomRow {
                room_id: room.id.clone(),
                title: room.title.clone(),
                member_count: room.effective_member_refs().len(),
                lead_name: name_for(&room.lead_bot_id),
                last_addressed_name: room.last_addressed_bot_id.as_ref().map(name_for),
            })
            .collect::<Vec<_>>();
        let header = if rows.is_empty() {
            locale
                .text(
                    "[Bot Rooms · none]",
                    "[Bot 房间 · 暂无]",
                    "[Bot 房間 · 暫無]",
                )
                .to_string()
        } else {
            locale.text_filled(
                "[Bot Rooms · {count}]",
                "[Bot 房间 · {count}]",
                "[Bot 房間 · {count}]",
                &[("count", rows.len().to_string())],
            )
        };
        Self { header, rows }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use vibex_core::{
        AgentSessionSafety, BotAutonomyPreset, BotAvatar, BotAvatarColor, BotAvatarKind,
        BotExecutionPolicy, BotLookAroundConfig, BotMemoryConfig, BotRecord, BotReplyStyle,
        BotStatusSnapshot, SessionToolSettings, WorkspaceId,
    };

    fn sample_bot(name: &str, paused: bool) -> BotRecord {
        BotRecord {
            id: BotId::new(),
            slug: name.to_lowercase(),
            name: name.to_string(),
            description: "TUI test bot".to_string(),
            backing_kind: Default::default(),
            cloud_assistant_account_id: None,
            template_id: None,
            avatar: BotAvatar {
                kind: BotAvatarKind::default(),
                tile_color: BotAvatarColor::Indigo,
                outfit: None,
                revision: 1,
            },
            reply_style: BotReplyStyle::Concise,
            soul: String::new(),
            soul_sha256: String::new(),
            paused,
            first_look_completed: true,
            default_runtime: None,
            autonomy_preset: BotAutonomyPreset::Cautious,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: SessionToolSettings::default(),
            execution_policy: BotExecutionPolicy::DelegateCodeWork,
            allowed_project_ids: Vec::new(),
            skill_project_ids: Vec::new(),
            home_workspace_id: WorkspaceId::new(),
            home_session_id: Some(VibexSessionId::new()),
            accepted_offers: Vec::new(),
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
            peer_link_preset: Default::default(),
            created_at_ms: 1,
            updated_at_ms: 1,
            archived_at_ms: None,
        }
    }

    fn sample_needs_you(bot: &BotRecord, id: &str, title: &str) -> BotNeedsYouEntry {
        BotNeedsYouEntry {
            id: id.to_string(),
            bot_id: bot.id.clone(),
            bot_name: bot.name.clone(),
            item_id: None,
            item_number: None,
            session_id: bot.home_session_id.clone().unwrap_or_default(),
            worker_session_id: None,
            title: title.to_string(),
            detail: "Waiting on owner decision.".to_string(),
            question_detail: None,
            linked_pr_url: None,
            options: Vec::new(),
            approval_request_id: None,
            source_instance_id: None,
            source_instance_label: None,
            peer_collaboration_id: None,
            peer_action_kind: None,
            peer_recipient_label: None,
            peer_reply_draft: None,
            peer_redaction_warning: None,
            cloud_action: None,
            unread: true,
            created_at_ms: 100,
        }
    }

    #[test]
    fn tui_bot_sidebar_section_and_badge_reflect_needs_you() {
        let bot = sample_bot("Nova", false);
        let entry = sample_needs_you(&bot, "ny-1", "Approve release");
        let status = BotStatusSnapshot {
            bot: bot.clone(),
            expression: BotExpressionState::NeedsYou,
            active_workers: Vec::new(),
            open_items: Vec::new(),
            needs_you: vec![entry],
            pending_waits: Vec::new(),
            first_look: None,
            unread_count: 1,
            authority_host_label: "local".to_string(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        };
        let proj = BotSidebarProjection::build(&[bot], &[status], None);
        let section = TuiBotSidebarSection::from_projection(&proj, true);

        assert_eq!(section.header, "[Bots · 1 needs you]");
        assert_eq!(section.rows.len(), 1);
        assert_eq!(section.rows[0].format_line(), "! Nova [1!]");
        assert_eq!(
            format_tui_needs_you_badge(section.total_needs_you),
            Some("Needs you: 1".to_string())
        );
        assert_eq!(format_tui_needs_you_badge(0), None);
    }

    #[test]
    fn tui_needs_you_overlay_handles_navigation_and_actions() {
        let bot = sample_bot("Atlas", false);
        let e1 = sample_needs_you(&bot, "ny-1", "Approve deploy");
        let e2 = sample_needs_you(&bot, "ny-2", "Review PR comment");
        let mut overlay = TuiNeedsYouOverlayState::default();
        overlay.open_with(vec![e1.clone(), e2.clone()]);

        // Move down to second entry
        assert_eq!(
            overlay.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)),
            TuiNeedsYouAction::None
        );
        assert_eq!(overlay.selected, 1);

        // Approve selected entry
        assert_eq!(
            overlay.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)),
            TuiNeedsYouAction::Approve {
                entry_id: "ny-2".to_string(),
                bot_id: bot.id.clone(),
            }
        );

        // Move back up and dismiss
        let _ = overlay.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
        assert_eq!(
            overlay.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE)),
            TuiNeedsYouAction::Dismiss {
                entry_id: "ny-1".to_string(),
                bot_id: bot.id.clone(),
            }
        );

        // Open selected session
        assert_eq!(
            overlay.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE)),
            TuiNeedsYouAction::Open {
                bot_id: bot.id.clone(),
                session_id: bot.home_session_id.clone(),
            }
        );

        // Esc closes overlay
        assert_eq!(
            overlay.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            TuiNeedsYouAction::Close
        );
        assert!(!overlay.open);
    }

    #[test]
    fn tui_bot_rooms_section_formats_sticky_route() {
        let lead = sample_bot("Nova", false);
        let peer = sample_bot("Atlas", false);
        let room = vibex_core::BotRoomRecord {
            id: "room-1".to_string(),
            title: "Release Room".to_string(),
            group_id: Some(vibex_core::SessionGroupId::new()),
            member_bot_ids: vec![lead.id.clone(), peer.id.clone()],
            member_refs: Vec::new(),
            lead_bot_id: lead.id.clone(),
            reply_mode: vibex_core::BotRoomReplyMode::DefaultBot,
            last_addressed_bot_id: Some(peer.id.clone()),
            created_at_ms: 1,
            updated_at_ms: 2,
        };
        let section = TuiBotRoomsSection::from_rooms(&[room], &[lead, peer]);
        assert_eq!(section.header, "[Bot Rooms · 1]");
        assert_eq!(
            section.rows[0].format_line(),
            "# Release Room (2 bots · lead Nova · sticky @Atlas)"
        );
    }

    #[test]
    fn tui_bot_views_support_all_shipped_locales() {
        let lead = sample_bot("Nova", false);
        let peer = sample_bot("Atlas", false);
        let entry = sample_needs_you(&lead, "ny-1", "Approve release");
        let status = BotStatusSnapshot {
            bot: lead.clone(),
            expression: BotExpressionState::NeedsYou,
            active_workers: Vec::new(),
            open_items: Vec::new(),
            needs_you: vec![entry],
            pending_waits: Vec::new(),
            first_look: None,
            unread_count: 1,
            authority_host_label: "local".to_string(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        };
        let proj = BotSidebarProjection::build(std::slice::from_ref(&lead), &[status], None);
        let room = vibex_core::BotRoomRecord {
            id: "room-1".to_string(),
            title: "Release Room".to_string(),
            group_id: Some(vibex_core::SessionGroupId::new()),
            member_bot_ids: vec![lead.id.clone(), peer.id.clone()],
            member_refs: Vec::new(),
            lead_bot_id: lead.id.clone(),
            reply_mode: vibex_core::BotRoomReplyMode::DefaultBot,
            last_addressed_bot_id: Some(peer.id.clone()),
            created_at_ms: 1,
            updated_at_ms: 2,
        };

        for locale in [
            Locale::ZhCn,
            Locale::ZhTw,
            Locale::Ja,
            Locale::Ko,
            Locale::De,
            Locale::Fr,
            Locale::Es,
            Locale::PtBr,
            Locale::Ru,
        ] {
            let sidebar = TuiBotSidebarSection::from_projection_for_locale(&proj, true, locale);
            assert_ne!(sidebar.header, "[Bots · 1 needs you]", "{locale:?}");
            assert!(sidebar.header.contains('1'));

            let badge = format_tui_needs_you_badge_for_locale(3, locale)
                .expect("badge present when count > 0");
            assert_ne!(badge, "Needs you: 3", "{locale:?}");
            assert!(badge.contains('3'));

            let rooms = TuiBotRoomsSection::from_rooms_for_locale(
                std::slice::from_ref(&room),
                &[lead.clone(), peer.clone()],
                locale,
            );
            assert_ne!(rooms.header, "[Bot Rooms · 1]", "{locale:?}");
            let line = rooms.rows[0].format_line_for_locale(locale);
            assert_ne!(
                line, "# Release Room (2 bots · lead Nova · sticky @Atlas)",
                "{locale:?}"
            );
            assert!(
                line.contains("Release Room") && line.contains("Nova") && line.contains("Atlas")
            );
        }
    }

    #[test]
    fn collect_needs_you_merges_direct_entries_and_pending_offers() {
        let mut bot = sample_bot("Steward", false);
        bot.updated_at_ms = 200;
        let direct = sample_needs_you(&bot, "item:1", "Approve PR comment");
        let status = BotStatusSnapshot {
            bot: bot.clone(),
            expression: BotExpressionState::NeedsYou,
            active_workers: Vec::new(),
            managed_sessions: Vec::new(),
            needs_you: vec![direct],
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 1,
            first_look: None,
            authority_host_label: "local".to_string(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: vec![
                vibex_core::BotOfferCard {
                    offer_id: "offer-dispatch-1".to_string(),
                    kind: "forge_dispatch_workflow".to_string(),
                    title: "Run deploy.yml on main".to_string(),
                    description: "Workflow dispatch requires owner approval".to_string(),
                    action_label: "Run Workflow".to_string(),
                    payload: serde_json::json!({}),
                    accepted: false,
                    dismissed: false,
                    created_at_ms: 0,
                    session_id: None,
                },
                vibex_core::BotOfferCard {
                    offer_id: "offer-accepted".to_string(),
                    kind: "forge_write_approval".to_string(),
                    title: "Already accepted".to_string(),
                    description: "Should be skipped".to_string(),
                    action_label: "Approve".to_string(),
                    payload: serde_json::json!({}),
                    accepted: true,
                    dismissed: false,
                    created_at_ms: 0,
                    session_id: None,
                },
                vibex_core::BotOfferCard {
                    offer_id: "offer-dismissed".to_string(),
                    kind: "forge_cancel_ci_run".to_string(),
                    title: "Locally dismissed".to_string(),
                    description: "Should be skipped".to_string(),
                    action_label: "Cancel".to_string(),
                    payload: serde_json::json!({}),
                    accepted: false,
                    dismissed: false,
                    created_at_ms: 0,
                    session_id: None,
                },
            ],
        };

        let mut dismissed = std::collections::HashSet::new();
        dismissed.insert("offer-dismissed".to_string());

        let merged = collect_needs_you_entries_from_statuses(&[status], &dismissed);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].id, "offer:offer-dispatch-1");
        assert_eq!(merged[0].title, "Run deploy.yml on main");
        assert!(merged[0].detail.contains("Run Workflow"));
        assert_eq!(merged[1].id, "item:1");

        let mut overlay = TuiNeedsYouOverlayState::default();
        overlay.open_with(merged.clone());
        overlay.selected = 1; // "item:1"
        overlay.sync_entries(vec![merged[1].clone()]);
        assert_eq!(overlay.selected, 0);
        assert_eq!(
            overlay.selected_entry().map(|e| e.id.as_str()),
            Some("item:1")
        );
    }

    #[test]
    fn tui_peer_link_presets_and_needs_you_overlay_render_anti_mis_send_context() {
        assert_eq!(
            peer_link_preset_label_for_locale(BotPeerLinkPreset::Off, Locale::ZhCn),
            "不互联"
        );
        assert_eq!(
            peer_link_preset_label_for_locale(BotPeerLinkPreset::RelayOnly, Locale::ZhCn),
            "只传话"
        );
        assert_eq!(
            peer_link_preset_label_for_locale(BotPeerLinkPreset::ReviewBeforeSend, Locale::ZhCn),
            "先审后发"
        );
        assert_eq!(
            peer_link_preset_label_for_locale(BotPeerLinkPreset::TrustedAuto, Locale::ZhCn),
            "信任互联"
        );

        let bot = sample_bot("BobHelper", false);
        let mut entry = sample_needs_you(&bot, "peer-1", "Auth v2 schema");
        entry.peer_collaboration_id = Some("collab-42".to_string());
        entry.peer_action_kind = Some(PeerNeedsYouActionKind::ReviewOutboundDraft);
        entry.peer_recipient_label = Some("Alice".to_string());
        entry.peer_reply_draft = Some("Schema v2 is frozen.".to_string());
        entry.peer_redaction_warning = Some("Possible secret masked".to_string());

        let mut overlay = TuiNeedsYouOverlayState::default();
        overlay.open_with(vec![entry]);

        let backend = ratatui::backend::TestBackend::new(80, 20);
        let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| {
                render_tui_needs_you_overlay_for_locale(frame, frame.area(), &overlay, Locale::En);
            })
            .expect("draw overlay");
        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(rendered.contains("From Alice"));
        assert!(rendered.contains("Reply will be sent to Alice"));
        assert!(rendered.contains("Possible secret masked"));
        assert!(rendered.contains("Schema v2 is frozen."));
    }
}
