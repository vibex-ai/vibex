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
use vibex_core::{BotExpressionState, BotId, BotNeedsYouEntry, VibexSessionId};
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
#[derive(Debug, Clone, Default)]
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
            lines.push(Line::from(Span::styled(
                format!("{prefix}[{}] {}", entry.bot_name, entry.title),
                style,
            )));
            if !entry.detail.trim().is_empty() {
                lines.push(Line::from(Span::styled(
                    format!("    {}", entry.detail),
                    Style::default().fg(Color::DarkGray),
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
                member_count: room.member_bot_ids.len(),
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
            approval_request_id: None,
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
}
