//! Framework-neutral view-model projections for Vibex Bots across desktop,
//! mobile, and TUI clients.

use std::collections::HashSet;

use vibex_core::{
    BotAvatar, BotExpressionState, BotId, BotItem, BotItemStatus, BotMemoryJournalEntry,
    BotMemorySnapshot, BotNeedsYouEntry, BotRecord, BotSoulDrift, BotStatusSnapshot, BotWait,
    BotWaitStatus, BotWorkerSummary, VibexSessionId, WorkspaceId,
};

/// Collapsed-section priority badge for the `Bots` sidebar header:
/// 1. `NeedsYou(count)` — highest priority (blocking decisions waiting)
/// 2. `Working(count)` — active background work
/// 3. `Quiet` — all Bots idle or paused (zero visual noise)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotSidebarCollapsedBadge {
    NeedsYou(usize),
    Working(usize),
    Quiet,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BotSidebarEntry {
    pub bot_id: BotId,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub avatar: BotAvatar,
    pub expression: BotExpressionState,
    pub paused: bool,
    pub home_session_id: Option<VibexSessionId>,
    pub active_workers: usize,
    pub open_items: usize,
    pub needs_you_count: usize,
    pub unread_count: usize,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BotSidebarProjection {
    pub entries: Vec<BotSidebarEntry>,
    pub total_needs_you: usize,
    pub total_active_workers: usize,
    pub any_running: bool,
    pub all_paused: bool,
    pub collapsed_badge: BotSidebarCollapsedBadge,
}

impl BotSidebarProjection {
    pub fn build(
        bots: &[BotRecord],
        statuses: &[BotStatusSnapshot],
        selected_bot_id: Option<&BotId>,
    ) -> Self {
        let mut entries = Vec::new();
        let mut total_needs_you = 0usize;
        let mut total_active_workers = 0usize;
        let mut working_bots = 0usize;
        let mut active_bots = 0usize;

        for bot in bots {
            if bot.archived_at_ms.is_some() {
                continue;
            }
            active_bots += 1;
            let status = statuses.iter().find(|s| s.bot.id == bot.id);
            let expression = status.map(|s| s.expression).unwrap_or_else(|| {
                if bot.paused {
                    BotExpressionState::Paused
                } else {
                    BotExpressionState::Idle
                }
            });
            let active_workers = status.map(|s| s.active_workers.len()).unwrap_or(0);
            let open_items = status.map(|s| s.open_items.len()).unwrap_or(0);
            let needs_you_count = status.map(|s| s.needs_you.len()).unwrap_or(0);
            let unread_count = status.map(|s| s.unread_count).unwrap_or(0);

            total_needs_you += needs_you_count;
            total_active_workers += active_workers;
            if expression == BotExpressionState::Working {
                working_bots += 1;
            }

            entries.push(BotSidebarEntry {
                bot_id: bot.id.clone(),
                slug: bot.slug.clone(),
                name: bot.name.clone(),
                description: bot.description.clone(),
                avatar: bot.avatar.clone(),
                expression,
                paused: bot.paused,
                home_session_id: bot.home_session_id.clone(),
                active_workers,
                open_items,
                needs_you_count,
                unread_count,
                selected: selected_bot_id == Some(&bot.id),
            });
        }

        // Order: Needs you first, then Working, Waiting, Celebration, Idle, Paused; tie-break by name.
        entries.sort_by(|a, b| {
            expression_sort_rank(a.expression)
                .cmp(&expression_sort_rank(b.expression))
                .then_with(|| b.needs_you_count.cmp(&a.needs_you_count))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });

        let all_paused = active_bots > 0 && entries.iter().all(|e| e.paused);
        let collapsed_badge = if total_needs_you > 0 {
            BotSidebarCollapsedBadge::NeedsYou(total_needs_you)
        } else if working_bots > 0 || total_active_workers > 0 {
            BotSidebarCollapsedBadge::Working(working_bots.max(total_active_workers))
        } else {
            BotSidebarCollapsedBadge::Quiet
        };

        Self {
            entries,
            total_needs_you,
            total_active_workers,
            any_running: working_bots > 0 || total_active_workers > 0,
            all_paused,
            collapsed_badge,
        }
    }
}

fn expression_sort_rank(expression: BotExpressionState) -> u8 {
    match expression {
        BotExpressionState::NeedsYou => 0,
        BotExpressionState::Working => 1,
        BotExpressionState::Waiting => 2,
        BotExpressionState::Celebration => 3,
        BotExpressionState::Idle => 4,
        BotExpressionState::Paused => 5,
    }
}

/// Filters whether a project workspace row should be hidden in the main
/// Projects tree when the user enables "Hide bot worktrees" (default on).
pub fn should_hide_bot_worktree(
    workspace_id: &WorkspaceId,
    bot_owned_workspace_ids: &HashSet<WorkspaceId>,
    hide_bot_worktrees: bool,
) -> bool {
    hide_bot_worktrees && bot_owned_workspace_ids.contains(workspace_id)
}

/// Right-inspector Activity & Items projection for the currently open Bot.
#[derive(Debug, Clone, PartialEq)]
pub struct BotActivityProjection {
    pub bot_id: BotId,
    pub expression: BotExpressionState,
    pub authority_host_label: String,
    pub is_headless_server: bool,
    pub active_workers: Vec<BotWorkerSummary>,
    pub needs_you_items: Vec<BotItem>,
    pub in_progress_items: Vec<BotItem>,
    pub waiting_items: Vec<BotItem>,
    pub pending_waits: Vec<BotWait>,
}

impl BotActivityProjection {
    pub fn build(status: &BotStatusSnapshot, items: &[BotItem], waits: &[BotWait]) -> Self {
        let mut needs_you_items = Vec::new();
        let mut in_progress_items = Vec::new();
        let mut waiting_items = Vec::new();

        for item in items {
            match item.status {
                BotItemStatus::NeedsYou => needs_you_items.push(item.clone()),
                BotItemStatus::Working | BotItemStatus::Planned => {
                    in_progress_items.push(item.clone())
                }
                BotItemStatus::Waiting => waiting_items.push(item.clone()),
                BotItemStatus::Done | BotItemStatus::Canceled => {}
            }
        }

        let pending_waits = waits
            .iter()
            .filter(|w| w.status == BotWaitStatus::Pending)
            .cloned()
            .collect();

        Self {
            bot_id: status.bot.id.clone(),
            expression: status.expression,
            authority_host_label: status.authority_host_label.clone(),
            is_headless_server: status.is_headless_server,
            active_workers: status.active_workers.clone(),
            needs_you_items,
            in_progress_items,
            waiting_items,
            pending_waits,
        }
    }
}

/// Global cross-Bot `Needs you` inbox projection.
#[derive(Debug, Clone, PartialEq)]
pub struct NeedsYouInboxProjection {
    pub entries: Vec<BotNeedsYouEntry>,
    pub total_count: usize,
    pub bots_with_attention: usize,
}

impl NeedsYouInboxProjection {
    pub fn build(mut entries: Vec<BotNeedsYouEntry>) -> Self {
        entries.sort_by_key(|a| std::cmp::Reverse(a.created_at_ms));
        let mut bots = HashSet::new();
        for entry in &entries {
            bots.insert(entry.bot_id.clone());
        }
        let total_count = entries.len();
        Self {
            entries,
            total_count,
            bots_with_attention: bots.len(),
        }
    }
}

/// Memory & Persona inspector projection with budget progress and drift alerts.
#[derive(Debug, Clone, PartialEq)]
pub struct BotMemoryProjection {
    pub bot_id: BotId,
    pub memory_lines: usize,
    pub memory_max_lines: usize,
    pub memory_bytes: usize,
    pub memory_max_bytes: usize,
    pub line_fill_ratio: f32,
    pub byte_fill_ratio: f32,
    pub near_budget_limit: bool,
    pub soul_drift: Option<BotSoulDrift>,
    pub topic_names: Vec<String>,
    pub recent_journal: Vec<BotMemoryJournalEntry>,
    pub home_dir_display: String,
}

impl BotMemoryProjection {
    pub fn from_snapshot(snapshot: &BotMemorySnapshot) -> Self {
        let line_fill_ratio = (snapshot.global_lines as f32
            / snapshot.global_max_lines.max(1) as f32)
            .clamp(0.0, 1.0);
        let byte_fill_ratio = (snapshot.global_bytes as f32
            / snapshot.global_max_bytes.max(1) as f32)
            .clamp(0.0, 1.0);
        let near_budget_limit = line_fill_ratio >= 0.8 || byte_fill_ratio >= 0.8;
        let mut recent_journal = snapshot.recent_journal.clone();
        recent_journal.reverse();
        Self {
            bot_id: snapshot.bot_id.clone(),
            memory_lines: snapshot.global_lines,
            memory_max_lines: snapshot.global_max_lines,
            memory_bytes: snapshot.global_bytes,
            memory_max_bytes: snapshot.global_max_bytes,
            line_fill_ratio,
            byte_fill_ratio,
            near_budget_limit,
            soul_drift: snapshot.soul_drift.clone(),
            topic_names: snapshot
                .topic_files
                .iter()
                .map(|t| t.title.clone())
                .collect(),
            recent_journal,
            home_dir_display: snapshot.home_dir.clone(),
        }
    }
}

/// Five-day staleness threshold for auto-collapsing untouched open items (`P2-T01`).
pub const BOT_MODEL_STALE_THRESHOLD_MS: i64 = 5 * 24 * 60 * 60 * 1000;

/// Filterable Items panel projection with auto-collapsed `Stale (>5d)` bucket
/// and optional open detail drawer (`P2-T01`).
#[derive(Debug, Clone, PartialEq)]
pub struct BotItemsPanelProjection {
    pub filter: vibex_core::BotItemFilter,
    pub active_items: Vec<BotItem>,
    pub stale_items: Vec<BotItem>,
    pub stale_collapsed_by_default: bool,
    pub selected_item: Option<BotItem>,
    pub total_matching: usize,
}

impl BotItemsPanelProjection {
    pub fn build(
        items: &[BotItem],
        filter: vibex_core::BotItemFilter,
        selected_item_id: Option<&vibex_core::BotItemId>,
        now_ms: i64,
    ) -> Self {
        let mut active_items = Vec::new();
        let mut stale_items = Vec::new();
        for item in items {
            if !filter.matches(item.status) {
                continue;
            }
            let is_open = !matches!(item.status, BotItemStatus::Done | BotItemStatus::Canceled);
            let is_stale = is_open
                && now_ms.saturating_sub(item.updated_at_ms) >= BOT_MODEL_STALE_THRESHOLD_MS;
            if is_stale {
                stale_items.push(item.clone());
            } else {
                active_items.push(item.clone());
            }
        }
        active_items.sort_by_key(|a| std::cmp::Reverse(a.updated_at_ms));
        stale_items.sort_by_key(|a| std::cmp::Reverse(a.updated_at_ms));
        let total_matching = active_items.len() + stale_items.len();
        let selected_item =
            selected_item_id.and_then(|id| items.iter().find(|item| &item.id == id).cloned());
        Self {
            filter,
            active_items,
            stale_items,
            stale_collapsed_by_default: true,
            selected_item,
            total_matching,
        }
    }
}

/// Dual-section 24-hour `Today` digest projection (`P2-T02`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotTodayProjection {
    pub delivered_count: usize,
    pub blocker_count: usize,
    pub delivered: Vec<vibex_core::BotTodayEntry>,
    pub blockers: Vec<vibex_core::BotTodayEntry>,
    pub collapsed_by_default: bool,
}

impl BotTodayProjection {
    pub fn from_digest(digest: &vibex_core::BotTodayDigest) -> Self {
        let delivered_count = digest.delivered.len();
        let blocker_count = digest.blockers.len();
        Self {
            delivered_count,
            blocker_count,
            delivered: digest.delivered.clone(),
            blockers: digest.blockers.clone(),
            collapsed_by_default: blocker_count == 0,
        }
    }
}

/// Proactive `Up next` suggestions projection (`P2-T08`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotUpNextProjection {
    pub listed: Vec<vibex_core::BotUpNextSuggestion>,
    pub started_count: usize,
    pub dismissed_count: usize,
}

impl BotUpNextProjection {
    pub fn build(suggestions: &[vibex_core::BotUpNextSuggestion]) -> Self {
        let mut listed = Vec::new();
        let mut started_count = 0usize;
        let mut dismissed_count = 0usize;
        for suggestion in suggestions {
            match suggestion.status {
                vibex_core::BotSuggestionStatus::Listed => listed.push(suggestion.clone()),
                vibex_core::BotSuggestionStatus::Started => started_count += 1,
                vibex_core::BotSuggestionStatus::Dismissed => dismissed_count += 1,
            }
        }
        listed.sort_by_key(|a| std::cmp::Reverse(a.created_at_ms));
        Self {
            listed,
            started_count,
            dismissed_count,
        }
    }
}

/// Overnight memory `Tidy-up` summary banner with 1-click whole-run Undo (`P2-T07`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotTidyUpBannerProjection {
    pub journal_id: String,
    pub summary: String,
    pub archived_count: usize,
    pub can_undo: bool,
}

impl BotTidyUpBannerProjection {
    pub fn latest_from_journal(entries: &[BotMemoryJournalEntry]) -> Option<Self> {
        entries
            .iter()
            .rev()
            .find(|entry| entry.action == "tidy_up" && !entry.undone)
            .map(|entry| Self {
                journal_id: entry.id.clone(),
                summary: entry.summary.clone(),
                archived_count: entry.archived_lines.len(),
                can_undo: !entry.undone,
            })
    }
}

/// Projection for one multi-Bot collaboration room (`P3-T02`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotRoomProjection {
    pub room_id: String,
    pub title: String,
    pub member_names: Vec<String>,
    pub lead_bot_name: String,
    pub last_addressed_bot_name: Option<String>,
}

impl BotRoomProjection {
    pub fn build(room: &vibex_core::BotRoomRecord, bots: &[BotRecord]) -> Self {
        let name_for = |id: &BotId| {
            bots.iter()
                .find(|bot| &bot.id == id)
                .map(|bot| bot.name.clone())
                .unwrap_or_else(|| id.as_str().to_string())
        };
        Self {
            room_id: room.id.clone(),
            title: room.title.clone(),
            member_names: room.member_bot_ids.iter().map(name_for).collect(),
            lead_bot_name: name_for(&room.lead_bot_id),
            last_addressed_bot_name: room.last_addressed_bot_id.as_ref().map(name_for),
        }
    }
}

/// Projection for a cross-session `DREAM` distillation report (`P3-T02`).
#[derive(Debug, Clone, PartialEq)]
pub struct BotDreamProjection {
    pub scanned_session_count: usize,
    pub excluded_non_human_count: usize,
    pub applied_count: usize,
    pub candidates: Vec<vibex_core::BotDreamCandidate>,
}

impl BotDreamProjection {
    pub fn from_report(report: &vibex_core::BotDreamReport) -> Self {
        Self {
            scanned_session_count: report.scanned_session_count,
            excluded_non_human_count: report.excluded_non_human_count,
            applied_count: report.applied_count,
            candidates: report.candidates.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AgentSessionSafety, BotAutonomyPreset, BotExecutionPolicy, BotItemFilter, BotItemId,
        BotLookAroundConfig, BotMemoryConfig, BotReplyStyle, BotSuggestionStatus,
        BotUpNextSuggestion, SessionToolSettings,
    };

    fn sample_bot(name: &str, paused: bool) -> BotRecord {
        BotRecord {
            id: BotId::new(),
            slug: name.to_lowercase().replace(' ', "-"),
            name: name.to_string(),
            description: "Test Bot".to_string(),
            backing_kind: Default::default(),
            cloud_assistant_account_id: None,
            template_id: None,
            avatar: BotAvatar::default(),
            reply_style: BotReplyStyle::Concise,
            soul: "# Test".to_string(),
            soul_sha256: "deadbeef".to_string(),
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

    fn status_for(
        bot: &BotRecord,
        expression: BotExpressionState,
        needs_you_count: usize,
    ) -> BotStatusSnapshot {
        let needs_you = (0..needs_you_count)
            .map(|idx| BotNeedsYouEntry {
                id: format!("ny-{idx}"),
                bot_id: bot.id.clone(),
                bot_name: bot.name.clone(),
                item_id: None,
                item_number: None,
                session_id: VibexSessionId::new(),
                worker_session_id: None,
                title: format!("Question {idx}"),
                detail: "Need input".to_string(),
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
                created_at_ms: idx as i64,
            })
            .collect();
        BotStatusSnapshot {
            bot: bot.clone(),
            expression,
            active_workers: Vec::new(),
            needs_you,
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: needs_you_count,
            first_look: None,
            authority_host_label: "Local Desktop".to_string(),
            is_headless_server: false,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
            managed_sessions: Vec::new(),
        }
    }

    #[test]
    fn sidebar_projection_orders_needs_you_before_working_and_idle() {
        let idle = sample_bot("Alpha Idle", false);
        let working = sample_bot("Beta Working", false);
        let needs = sample_bot("Gamma Needs", false);
        let paused = sample_bot("Delta Paused", true);

        let statuses = vec![
            status_for(&idle, BotExpressionState::Idle, 0),
            status_for(&working, BotExpressionState::Working, 0),
            status_for(&needs, BotExpressionState::NeedsYou, 2),
            status_for(&paused, BotExpressionState::Paused, 0),
        ];
        let proj = BotSidebarProjection::build(
            &[idle.clone(), working.clone(), needs.clone(), paused.clone()],
            &statuses,
            Some(&working.id),
        );

        assert_eq!(proj.entries[0].bot_id, needs.id);
        assert_eq!(proj.entries[1].bot_id, working.id);
        assert!(proj.entries[1].selected);
        assert_eq!(proj.entries[2].bot_id, idle.id);
        assert_eq!(proj.entries[3].bot_id, paused.id);
        assert_eq!(proj.collapsed_badge, BotSidebarCollapsedBadge::NeedsYou(2));
        assert!(!proj.all_paused);
    }

    #[test]
    fn collapsed_badge_is_quiet_when_all_idle_or_paused() {
        let idle = sample_bot("Quiet Bot", false);
        let statuses = vec![status_for(&idle, BotExpressionState::Idle, 0)];
        let proj = BotSidebarProjection::build(&[idle], &statuses, None);
        assert_eq!(proj.collapsed_badge, BotSidebarCollapsedBadge::Quiet);
    }

    #[test]
    fn bot_worktree_filter_respects_toggle() {
        let ws = WorkspaceId::new();
        let set = HashSet::from([ws.clone()]);
        assert!(should_hide_bot_worktree(&ws, &set, true));
        assert!(!should_hide_bot_worktree(&ws, &set, false));
    }

    #[test]
    fn items_panel_projection_separates_stale_and_filters_status() {
        let bot_id = BotId::new();
        let now = 20 * 24 * 60 * 60 * 1000i64;
        let fresh = BotItem {
            id: BotItemId::new(),
            bot_id: bot_id.clone(),
            number: 1,
            title: "Fresh item".to_string(),
            summary: None,
            status: BotItemStatus::Working,
            origin_session_id: None,
            linked_delegation_ids: Vec::new(),
            linked_pr_refs: Vec::new(),
            linked_issue_refs: Vec::new(),
            question: None,
            snoozed_until_ms: None,
            dismissed_at_ms: None,
            created_at_ms: now - 1000,
            updated_at_ms: now - 1000,
        };
        let stale = BotItem {
            id: BotItemId::new(),
            bot_id: bot_id.clone(),
            number: 2,
            title: "Stale item".to_string(),
            summary: None,
            status: BotItemStatus::Planned,
            origin_session_id: None,
            linked_delegation_ids: Vec::new(),
            linked_pr_refs: Vec::new(),
            linked_issue_refs: Vec::new(),
            question: None,
            snoozed_until_ms: None,
            dismissed_at_ms: None,
            created_at_ms: now - BOT_MODEL_STALE_THRESHOLD_MS - 10_000,
            updated_at_ms: now - BOT_MODEL_STALE_THRESHOLD_MS - 10_000,
        };
        let proj = BotItemsPanelProjection::build(
            &[fresh.clone(), stale.clone()],
            BotItemFilter::All,
            Some(&fresh.id),
            now,
        );
        assert_eq!(proj.active_items.len(), 1);
        assert_eq!(proj.stale_items.len(), 1);
        assert!(proj.stale_collapsed_by_default);
        assert_eq!(proj.selected_item.as_ref().map(|i| &i.id), Some(&fresh.id));
    }

    #[test]
    fn up_next_projection_lists_only_listed_suggestions() {
        let bot_id = BotId::new();
        let suggestions = vec![
            BotUpNextSuggestion {
                id: "s1".to_string(),
                bot_id: bot_id.clone(),
                title: "Listed".to_string(),
                detail: "d1".to_string(),
                project_id: None,
                orphan_workspace_id: None,
                status: BotSuggestionStatus::Listed,
                created_at_ms: 10,
                updated_at_ms: 10,
            },
            BotUpNextSuggestion {
                id: "s2".to_string(),
                bot_id,
                title: "Dismissed".to_string(),
                detail: "d2".to_string(),
                project_id: None,
                orphan_workspace_id: None,
                status: BotSuggestionStatus::Dismissed,
                created_at_ms: 20,
                updated_at_ms: 20,
            },
        ];
        let proj = BotUpNextProjection::build(&suggestions);
        assert_eq!(proj.listed.len(), 1);
        assert_eq!(proj.dismissed_count, 1);
    }

    #[test]
    fn phase3_room_and_dream_projections_resolve_names_and_counts() {
        let lead = sample_bot("Nova", false);
        let peer = sample_bot("Atlas", false);
        let room = vibex_core::BotRoomRecord {
            id: "room-1".to_string(),
            title: "Release War Room".to_string(),
            group_id: Some(vibex_core::SessionGroupId::new()),
            member_bot_ids: vec![lead.id.clone(), peer.id.clone()],
            member_refs: Vec::new(),
            lead_bot_id: lead.id.clone(),
            reply_mode: vibex_core::BotRoomReplyMode::DefaultBot,
            last_addressed_bot_id: Some(peer.id.clone()),
            created_at_ms: 100,
            updated_at_ms: 200,
        };
        let room_proj = BotRoomProjection::build(&room, &[lead.clone(), peer.clone()]);
        assert_eq!(room_proj.lead_bot_name, "Nova");
        assert_eq!(room_proj.last_addressed_bot_name.as_deref(), Some("Atlas"));
        assert_eq!(room_proj.member_names, vec!["Nova", "Atlas"]);

        let report = vibex_core::BotDreamReport {
            bot_id: lead.id,
            scanned_session_count: 4,
            excluded_non_human_count: 2,
            candidates: vec![vibex_core::BotDreamCandidate {
                id: "dream-1".to_string(),
                topic: Some("workflow".to_string()),
                fact: "Always run tests before merging".to_string(),
                confidence: 0.85,
                source_session_ids: vec![VibexSessionId::new(), VibexSessionId::new()],
                evidence_excerpt: "Always run tests before merging".to_string(),
                replaces_hint: None,
            }],
            applied_count: 1,
            generated_at_ms: 300,
        };
        let dream_proj = BotDreamProjection::from_report(&report);
        assert_eq!(dream_proj.scanned_session_count, 4);
        assert_eq!(dream_proj.excluded_non_human_count, 2);
        assert_eq!(dream_proj.applied_count, 1);
        assert_eq!(dream_proj.candidates.len(), 1);
    }
}
