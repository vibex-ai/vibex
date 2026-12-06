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
        entries.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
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

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AgentSessionSafety, BotAutonomyPreset, BotExecutionPolicy, BotLookAroundConfig,
        BotMemoryConfig, BotReplyStyle, SessionToolSettings,
    };

    fn sample_bot(name: &str, paused: bool) -> BotRecord {
        BotRecord {
            id: BotId::new(),
            slug: name.to_lowercase().replace(' ', "-"),
            name: name.to_string(),
            description: "Test Bot".to_string(),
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
                approval_request_id: None,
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
}
