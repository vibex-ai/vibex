//! Android Live Updates, native Agent/Bot notifications, and brand/3D-avatar rasterizer.
//!
//! Aggregates active workspace and Bot sessions, pending approvals/questions,
//! multi-step plan progress, and short-lived terminal states (completed / failed)
//! into a single compact snapshot serialized to the Android host
//! (`LiveActivityController`), and bridges rich event notifications to
//! `AgentNotificationController`.
//!
//! Also provides on-demand PNG rasterization of bundled Agent brand marks and
//! live volumetric 3D Bot avatars so Android promoted notifications, status-bar
//! capsules, and regular notification cards display crisp icons without
//! duplicating vector assets in the Android resource bundle.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt::Write as _,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use base64::Engine as _;
use image::ImageEncoder as _;
use serde::Serialize;
use vibex_core::{BotAvatar, BotAvatarKind, BotExpressionState};
use vibex_mobile_ui::screens::{
    session::{
        PendingPermission, PendingQuestion, PermissionChoice, PlanStepState, PlanView, SessionState,
    },
    settings::LiveUpdatesSystemStatus,
};
use vibex_ui::bot_avatar::{
    AvatarFrame, AvatarMood, AvatarMotionState, AvatarRenderPalette, AvatarRgba,
    BotIdlePersonality, DEFAULT_AVATAR_DEPTH, GazeTarget, ProjectedEye, ProjectedRibbon,
    SliceFillRule, blend_poses, compute_pose_with_personality, gallery_presets,
    get_or_build_volume, hash_seed, loops_to_svg_path, project_bot_avatar_frame, project_frame,
    render_bot_avatar_svg, render_frame_svg, resolve_bot_silhouette,
};

/// Action identifier for one-tap "Allow once" buttons on native NSH notifications.
pub const NSH_NOTIFICATION_ACTION_ALLOW: &str = "allow";
/// Action identifier for "Deny" buttons on native NSH notifications.
pub const NSH_NOTIFICATION_ACTION_DENY: &str = "deny";
/// Pixel size of notification thumbnail icons built for `nsh_core::notifications::Notification::icon`.
const NSH_NOTIFICATION_ICON_PX: u32 = 128;

/// How long a completed turn card remains visible before auto-dismissing (2 minutes).
pub const COMPLETED_WINDOW_MS: i64 = 2 * 60_000;
/// How long a failed turn card remains visible before auto-dismissing (15 minutes).
pub const FAILED_WINDOW_MS: i64 = 15 * 60_000;
/// Number of distinct volumetric 3D keyframes cycled for active Bot notifications.
pub const BOT_AVATAR_KEYFRAME_COUNT: u32 = 6;
/// Maximum active session items included in the multi-session summary list.
const MAX_ACTIVE_ITEMS: usize = 6;
/// Maximum distinct Agent/Bot logos surfaced in multi-participant capsules and badges.
const MAX_PARTICIPANTS: usize = 3;
/// Maximum plan steps forwarded to Android `ProgressStyle`.
const MAX_PLAN_STEPS: usize = 12;
/// Maximum queued notification actions retained if the UI loop lags.
const MAX_PENDING_ACTIONS: usize = 32;

/// One step of an active session plan forwarded to Android Live Updates.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveActivityPlanStep {
    pub title: String,
    /// `"pending"`, `"running"`, `"completed"`, or `"failed"`.
    pub status: &'static str,
}

/// Multi-step plan summary for an active lead session.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveActivityPlan {
    pub done: usize,
    pub total: usize,
    /// 0-based active step index clamped inside `0..total`.
    pub current_index: usize,
    pub current_text: Option<String>,
    pub steps: Vec<LiveActivityPlanStep>,
}

/// One distinct visual participant (Agent or Bot) shown in capsules and badge clusters.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveActivityParticipant {
    /// `"agent"` or `"bot"`.
    pub kind: &'static str,
    /// Agent id (for `"agent"`) or Bot id (for `"bot"`).
    pub id: String,
    /// Formatted display name (`"Antigravity"`, `"Claude Code"`, or Bot name).
    pub name: String,
    /// Bot 3D expression wire value (`"working"`, `"needs_you"`, `"celebration"`, ...).
    pub expression: String,
    /// Avatar revision for cache busting when a Bot customizes its 3D avatar.
    pub avatar_revision: u64,
}

/// One active (waiting or running) session row for multi-session cards.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveActivityItem {
    pub session_id: String,
    pub title: String,
    pub agent_id: String,
    pub agent_name: String,
    pub project_name: String,
    pub is_bot: bool,
    pub bot_id: Option<String>,
    pub bot_expression: Option<String>,
    pub is_waiting: bool,
    pub started_at_ms: i64,
}

/// Pending approval or question metadata for quick actions on expanded cards.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveActivityApproval {
    pub session_id: String,
    pub request_id: String,
    pub title: String,
    pub summary: String,
    /// Exact provider option id to return for a single-action "Allow once", if unambiguous.
    pub allow_provider_id: Option<String>,
    pub allow_label: Option<String>,
    pub allow_once_available: bool,
    /// Exact provider option id to return for "Deny", when the provider supplied one.
    pub deny_provider_id: Option<String>,
    pub deny_label: Option<String>,
    pub deny_available: bool,
    pub is_question: bool,
}

/// Complete live-activity snapshot serialized across JNI to Android.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveActivitySnapshot {
    /// `"idle"`, `"waiting"`, `"running"`, `"completed"`, or `"failed"`.
    pub phase: &'static str,
    pub enabled: bool,
    pub lock_screen_details: bool,
    /// BCP-47 locale tag matching the mobile UI language (`"zh-CN"`, `"zh-TW"`, `"en"`, ...).
    pub locale: String,
    pub host_name: String,
    /// Stable dedup / dismissal key for the current lead card.
    pub lead_key: String,
    pub lead_session_id: Option<String>,
    pub lead_title: String,
    pub lead_agent_id: String,
    pub lead_agent_name: String,
    pub lead_project_name: String,
    pub lead_is_bot: bool,
    pub lead_bot_id: Option<String>,
    pub lead_bot_expression: Option<String>,
    pub lead_bot_avatar_revision: u64,
    pub lead_detail: String,
    pub is_heterogeneous: bool,
    pub waiting_count: usize,
    pub running_count: usize,
    pub total_active_count: usize,
    pub started_at_ms: i64,
    pub ended_at_ms: i64,
    pub expires_at_ms: i64,
    /// Coarse elapsed minutes for non-chronometer active states (0 when live clock is shown).
    pub elapsed_minutes: u32,
    pub plan: Option<LiveActivityPlan>,
    pub approval: Option<LiveActivityApproval>,
    pub participants: Vec<LiveActivityParticipant>,
    pub active_items: Vec<LiveActivityItem>,
}

impl LiveActivitySnapshot {
    /// Returns an idle snapshot that cancels any posted Live Update notification.
    pub fn idle(enabled: bool, lock_screen_details: bool, locale: String) -> Self {
        Self {
            phase: "idle",
            enabled,
            lock_screen_details,
            locale,
            ..Self::default()
        }
    }
}

/// Returns `true` when `next` represents the exact same active Live Updates
/// card as `previous` except for a coarse `elapsed_minutes` bump.
///
/// Used right after recovering from an OS process freeze / deep suspend so we
/// do not flash an inflated stale duration (e.g. `20 min`) from cached state
/// before the immediate post-freeze liveness probe and catalog refresh finish.
pub fn is_elapsed_only_change(
    previous: &LiveActivitySnapshot,
    next: &LiveActivitySnapshot,
) -> bool {
    if previous == next {
        return false;
    }
    if !matches!(next.phase, "running" | "waiting") || previous.phase != next.phase {
        return false;
    }
    let mut normalized = previous.clone();
    normalized.elapsed_minutes = next.elapsed_minutes;
    normalized == *next
}

/// Rich regular notification payload serialized across JNI to Android
/// `AgentNotificationController`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentNotificationPayload {
    pub notification_id: String,
    pub session_id: String,
    /// `"completed"`, `"failed"`, `"approval"`, `"input"`, or `"quota"`.
    pub kind: &'static str,
    pub locale: String,
    pub lock_screen_details: bool,
    pub title: String,
    pub body: String,
    pub expanded_body: String,
    pub sub_text: Option<String>,
    pub agent_id: String,
    pub agent_name: String,
    pub is_bot: bool,
    pub bot_id: Option<String>,
    pub bot_expression: String,
    pub bot_avatar_revision: u64,
    pub approval: Option<LiveActivityApproval>,
}

/// Session descriptor gathered from `SessionService` on each sync pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveActivitySessionInput {
    pub id: String,
    pub title: String,
    pub agent_id: String,
    pub agent_name: String,
    pub project_name: String,
    pub bot_id: Option<String>,
    pub bot_name: Option<String>,
    pub bot_avatar_revision: u64,
    pub bot_expression: Option<BotExpressionState>,
    pub summary_detail: Option<String>,
    pub state: SessionState,
    pub updated_at_ms: i64,
    pub pending_request_id: Option<String>,
    pub pending_is_question: bool,
    /// Per-session pending approval metadata (available for both active and
    /// cached/prefetched background sessions).
    pub pending: Option<PendingPermission>,
    /// Per-session pending question metadata (available for active and
    /// cached/prefetched background sessions).
    pub question: Option<PendingQuestion>,
    /// Per-session plan progress (available for active and cached/prefetched
    /// background sessions).
    pub plan: Option<PlanView>,
    /// Number of active background tasks / subagents running on this session.
    pub background_task_count: usize,
    /// Concise localized summary of active background tasks / subagents.
    pub background_task_detail: Option<String>,
    /// Suppresses Live Update COMPLETED / FAILED terminal cards when the latest
    /// turn was a silent Bot turn (`[[QUIET]]`, `vibex_bot_noop`) or a hidden
    /// system-continuation Bot turn.
    pub suppress_terminal_card: bool,
}

impl LiveActivitySessionInput {
    fn is_bot(&self) -> bool {
        self.bot_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty())
    }

    fn display_actor_name(&self) -> String {
        if let Some(bot_name) = self
            .bot_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            return bot_name.to_owned();
        }
        format_agent_display_name(&self.agent_id, &self.agent_name)
    }

    fn participant_key(&self) -> String {
        if let Some(bot_id) = self
            .bot_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            format!("bot:{}", bot_id.to_ascii_lowercase())
        } else {
            format!(
                "agent:{}",
                normalize_agent_key(&self.agent_id, &self.agent_name)
            )
        }
    }

    fn participant(&self, fallback_expr: &'static str) -> LiveActivityParticipant {
        if let Some(bot_id) = self
            .bot_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            let expr = self
                .bot_expression
                .map(bot_expression_wire)
                .filter(|wire| !wire.is_empty() && *wire != "idle")
                .unwrap_or(fallback_expr);
            LiveActivityParticipant {
                kind: "bot",
                id: bot_id.to_owned(),
                name: self.display_actor_name(),
                expression: expr.to_owned(),
                avatar_revision: self.bot_avatar_revision,
            }
        } else {
            LiveActivityParticipant {
                kind: "agent",
                id: self.agent_id.trim().to_owned(),
                name: self.display_actor_name(),
                expression: String::new(),
                avatar_revision: 0,
            }
        }
    }
}

/// Full input consumed by [`LiveActivityTracker::evaluate`].
#[derive(Clone, Debug)]
pub struct LiveActivityInput {
    pub now_ms: i64,
    pub enabled: bool,
    pub lock_screen_details: bool,
    pub notify_completed: bool,
    pub notify_failed: bool,
    pub in_foreground: bool,
    pub locale: String,
    pub host_name: String,
    pub active_session_id: Option<String>,
    pub sessions: Vec<LiveActivitySessionInput>,
    pub active_pending: Option<PendingPermission>,
    pub active_question: Option<PendingQuestion>,
    pub active_plan: Option<PlanView>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TerminalCard {
    phase: &'static str,
    lead_key: String,
    session_id: String,
    title: String,
    agent_id: String,
    agent_name: String,
    project_name: String,
    bot_id: Option<String>,
    bot_expression: Option<String>,
    bot_avatar_revision: u64,
    detail: String,
    started_at_ms: i64,
    ended_at_ms: i64,
    expires_at_ms: i64,
    plan_completed_total: Option<(usize, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TrackedActive {
    title: String,
    agent_id: String,
    agent_name: String,
    project_name: String,
    bot_id: Option<String>,
    bot_avatar_revision: u64,
    started_at_ms: i64,
    plan_completed_total: Option<(usize, usize)>,
}

/// Stateful aggregator turning Vibex session snapshots into stable Android Live
/// Update cards with monotonic chronometer anchors and terminal grace windows.
#[derive(Default)]
pub struct LiveActivityTracker {
    /// Monotonic turn start timestamp per currently active session.
    turn_started_at: BTreeMap<String, i64>,
    /// Last observed active metadata for detecting active -> completed/failed transitions.
    previous_active: BTreeMap<String, TrackedActive>,
    /// Short-lived terminal card held after the last active session finishes or fails.
    terminal: Option<TerminalCard>,
    /// Lead keys explicitly dismissed by the user so they do not re-appear.
    dismissed_keys: BTreeSet<String>,
}

impl LiveActivityTracker {
    /// Clears all tracked timers and transient cards (e.g. on disconnect).
    pub fn reset(&mut self) {
        self.turn_started_at.clear();
        self.previous_active.clear();
        self.terminal = None;
        self.dismissed_keys.clear();
    }

    /// Records that the user explicitly dismissed a terminal card by its `lead_key`.
    pub fn dismiss(&mut self, lead_key: &str) {
        let trimmed = lead_key.trim();
        if trimmed.is_empty() {
            return;
        }
        self.dismissed_keys.insert(trimmed.to_owned());
        if self
            .terminal
            .as_ref()
            .is_some_and(|card| card.lead_key == trimmed)
        {
            self.terminal = None;
        }
    }

    /// Evaluates the current session catalog into the next [`LiveActivitySnapshot`].
    pub fn evaluate(&mut self, input: &LiveActivityInput) -> LiveActivitySnapshot {
        // Always keep the floating capsule's Bot identity registry synchronized
        // with the latest session catalog, even when Live Updates notifications
        // themselves are disabled.
        sync_capsule_bot_bindings(input);

        if !input.enabled {
            self.terminal = None;
            return LiveActivitySnapshot::idle(
                false,
                input.lock_screen_details,
                input.locale.clone(),
            );
        }

        // Expire any elapsed terminal card first.
        if self
            .terminal
            .as_ref()
            .is_some_and(|card| input.now_ms >= card.expires_at_ms)
        {
            self.terminal = None;
        }

        let active_id = input.active_session_id.as_deref();
        let active_has_pending = input.active_pending.is_some();
        let active_has_question = input.active_question.is_some();

        let mut waiting: Vec<&LiveActivitySessionInput> = Vec::new();
        let mut running: Vec<&LiveActivitySessionInput> = Vec::new();
        let mut current_active_ids: BTreeSet<String> = BTreeSet::new();
        let mut failed_candidates: Vec<&LiveActivitySessionInput> = Vec::new();

        for session in &input.sessions {
            let is_active_session = active_id == Some(session.id.as_str());
            let is_waiting = session.state == SessionState::Waiting
                || session.pending_request_id.is_some()
                || session.pending.is_some()
                || session.question.is_some()
                || (is_active_session && (active_has_pending || active_has_question));
            let is_running = !is_waiting
                && (session.state == SessionState::Running
                    || (session.state == SessionState::Idle && session.background_task_count > 0));

            if is_waiting {
                current_active_ids.insert(session.id.clone());
                waiting.push(session);
            } else if is_running {
                current_active_ids.insert(session.id.clone());
                running.push(session);
            } else if session.state == SessionState::Failed {
                failed_candidates.push(session);
            }
        }

        // Detect active -> terminal transitions before updating `turn_started_at` / `previous_active`.
        let mut newly_failed: Option<TerminalCard> = None;
        let mut newly_completed: Option<TerminalCard> = None;
        for (prev_id, prev_meta) in &self.previous_active {
            if current_active_ids.contains(prev_id) {
                continue;
            }
            let current_session = input.sessions.iter().find(|s| s.id == *prev_id);
            let ended_at = input.now_ms;
            let title = current_session
                .map(|s| s.title.trim())
                .filter(|t| !t.is_empty())
                .unwrap_or(prev_meta.title.as_str())
                .to_owned();
            let detail = current_session
                .and_then(|s| s.summary_detail.as_deref())
                .map(str::trim)
                .unwrap_or("")
                .to_owned();
            let bot_id = current_session
                .and_then(|s| s.bot_id.clone())
                .or_else(|| prev_meta.bot_id.clone());
            let bot_avatar_revision = current_session
                .map(|s| s.bot_avatar_revision)
                .filter(|rev| *rev > 0)
                .unwrap_or(prev_meta.bot_avatar_revision);
            let agent_name = current_session
                .map(LiveActivitySessionInput::display_actor_name)
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| prev_meta.agent_name.clone());
            let project_name = current_session
                .map(|s| s.project_name.trim())
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| prev_meta.project_name.clone());
            let plan_completed_total = current_session
                .and_then(|s| s.plan.as_ref())
                .or_else(|| {
                    (active_id == Some(prev_id.as_str()))
                        .then_some(input.active_plan.as_ref())
                        .flatten()
                })
                .filter(|p| !p.steps.is_empty())
                .map(|p| (p.completed, p.steps.len()))
                .or(prev_meta.plan_completed_total);
            let viewing_this_in_foreground =
                input.in_foreground && active_id == Some(prev_id.as_str());

            match current_session.map(|s| s.state) {
                Some(SessionState::Failed)
                    if input.notify_failed
                        && !current_session.is_some_and(|s| s.suppress_terminal_card) =>
                {
                    let lead_key = format!("failed:{prev_id}:{ended_at}");
                    if !self.dismissed_keys.contains(&lead_key) {
                        newly_failed = Some(TerminalCard {
                            phase: "failed",
                            lead_key,
                            session_id: prev_id.clone(),
                            title,
                            agent_id: prev_meta.agent_id.clone(),
                            agent_name,
                            project_name,
                            bot_expression: bot_id.as_ref().map(|_| "needs_you".to_owned()),
                            bot_id,
                            bot_avatar_revision,
                            detail,
                            started_at_ms: prev_meta.started_at_ms,
                            ended_at_ms: ended_at,
                            expires_at_ms: ended_at.saturating_add(FAILED_WINDOW_MS),
                            plan_completed_total,
                        });
                    }
                }
                Some(SessionState::Idle)
                    if input.notify_completed
                        && !viewing_this_in_foreground
                        && !current_session.is_some_and(|s| s.suppress_terminal_card) =>
                {
                    let lead_key = format!("completed:{prev_id}:{ended_at}");
                    if !self.dismissed_keys.contains(&lead_key) {
                        newly_completed = Some(TerminalCard {
                            phase: "completed",
                            lead_key,
                            session_id: prev_id.clone(),
                            title,
                            agent_id: prev_meta.agent_id.clone(),
                            agent_name,
                            project_name,
                            bot_expression: bot_id.as_ref().map(|_| "celebration".to_owned()),
                            bot_id,
                            bot_avatar_revision,
                            detail,
                            started_at_ms: prev_meta.started_at_ms,
                            ended_at_ms: ended_at,
                            expires_at_ms: ended_at.saturating_add(COMPLETED_WINDOW_MS),
                            plan_completed_total,
                        });
                    }
                }
                _ => {}
            }
        }

        // Also surface a freshly failed session even if we didn't observe it running first
        // (e.g., rapid failure right after reconnect).
        if newly_failed.is_none()
            && current_active_ids.is_empty()
            && input.notify_failed
            && let Some(failed) = failed_candidates
                .iter()
                .filter(|s| {
                    !s.suppress_terminal_card
                        && s.updated_at_ms > 0
                        && input.now_ms.saturating_sub(s.updated_at_ms) <= FAILED_WINDOW_MS
                })
                .max_by_key(|s| s.updated_at_ms)
        {
            let lead_key = format!("failed:{}:{}", failed.id, failed.updated_at_ms);
            let already_tracked = self
                .terminal
                .as_ref()
                .is_some_and(|card| card.lead_key == lead_key);
            if !already_tracked && !self.dismissed_keys.contains(&lead_key) {
                newly_failed = Some(TerminalCard {
                    phase: "failed",
                    lead_key,
                    session_id: failed.id.clone(),
                    title: failed.title.clone(),
                    agent_id: failed.agent_id.clone(),
                    agent_name: failed.display_actor_name(),
                    project_name: failed.project_name.clone(),
                    bot_expression: failed.bot_id.as_ref().map(|_| "needs_you".to_owned()),
                    bot_id: failed.bot_id.clone(),
                    bot_avatar_revision: failed.bot_avatar_revision,
                    detail: failed.summary_detail.clone().unwrap_or_default(),
                    started_at_ms: failed.updated_at_ms,
                    ended_at_ms: failed.updated_at_ms,
                    expires_at_ms: failed.updated_at_ms.saturating_add(FAILED_WINDOW_MS),
                    plan_completed_total: None,
                });
            }
        }

        // Maintain monotonic turn_started_at for every currently active session.
        self.turn_started_at
            .retain(|id, _| current_active_ids.contains(id));
        let mut next_previous_active = BTreeMap::new();
        for session in waiting.iter().chain(running.iter()) {
            let started_at_ms = *self
                .turn_started_at
                .entry(session.id.clone())
                .or_insert_with(|| {
                    if session.updated_at_ms > 0 && session.updated_at_ms <= input.now_ms {
                        // Use server updated_at_ms only if reasonably recent (< 6h) so the
                        // live clock reflects real elapsed time on reconnect without showing
                        // absurd hours from stale metadata.
                        let age_ms = input.now_ms.saturating_sub(session.updated_at_ms);
                        if age_ms <= 6 * 60 * 60 * 1000 {
                            session.updated_at_ms
                        } else {
                            input.now_ms
                        }
                    } else {
                        input.now_ms
                    }
                });
            let plan_completed_total = session
                .plan
                .as_ref()
                .or_else(|| {
                    (active_id == Some(session.id.as_str()))
                        .then_some(input.active_plan.as_ref())
                        .flatten()
                })
                .filter(|p| !p.steps.is_empty())
                .map(|p| (p.completed, p.steps.len()));
            next_previous_active.insert(
                session.id.clone(),
                TrackedActive {
                    title: session.title.clone(),
                    agent_id: session.agent_id.clone(),
                    agent_name: session.display_actor_name(),
                    project_name: session.project_name.clone(),
                    bot_id: session.bot_id.clone(),
                    bot_avatar_revision: session.bot_avatar_revision,
                    started_at_ms,
                    plan_completed_total,
                },
            );
        }
        self.previous_active = next_previous_active;

        // If any session is actively WAITING or RUNNING, active work takes precedence over
        // transient completed/failed cards.
        if !waiting.is_empty() || !running.is_empty() {
            self.terminal = None;
            return self.build_active_snapshot(input, &waiting, &running);
        }

        // Update terminal card if a fresh transition occurred.
        if let Some(card) = newly_failed.or(newly_completed) {
            self.terminal = Some(card);
        }

        // If the user opened and is viewing a completed session in foreground, clear its transient card.
        if input.in_foreground
            && let Some(card) = &self.terminal
            && card.phase == "completed"
            && active_id == Some(card.session_id.as_str())
        {
            self.terminal = None;
        }

        if let Some(card) = &self.terminal {
            let plan = card
                .plan_completed_total
                .filter(|&(_, total)| total >= 2)
                .map(|(done, total)| LiveActivityPlan {
                    done: done.min(total),
                    total,
                    current_index: total.saturating_sub(1),
                    current_text: None,
                    steps: Vec::new(),
                });
            let lead_is_bot = card
                .bot_id
                .as_deref()
                .is_some_and(|id| !id.trim().is_empty());
            let participant = if lead_is_bot {
                LiveActivityParticipant {
                    kind: "bot",
                    id: card.bot_id.clone().unwrap_or_default(),
                    name: card.agent_name.clone(),
                    expression: card
                        .bot_expression
                        .clone()
                        .unwrap_or_else(|| "celebration".to_owned()),
                    avatar_revision: card.bot_avatar_revision,
                }
            } else {
                LiveActivityParticipant {
                    kind: "agent",
                    id: card.agent_id.clone(),
                    name: card.agent_name.clone(),
                    expression: String::new(),
                    avatar_revision: 0,
                }
            };
            return LiveActivitySnapshot {
                phase: card.phase,
                enabled: true,
                lock_screen_details: input.lock_screen_details,
                locale: input.locale.clone(),
                host_name: input.host_name.clone(),
                lead_key: card.lead_key.clone(),
                lead_session_id: Some(card.session_id.clone()),
                lead_title: card.title.clone(),
                lead_agent_id: card.agent_id.clone(),
                lead_agent_name: card.agent_name.clone(),
                lead_project_name: card.project_name.clone(),
                lead_is_bot,
                lead_bot_id: card.bot_id.clone(),
                lead_bot_expression: card.bot_expression.clone(),
                lead_bot_avatar_revision: card.bot_avatar_revision,
                lead_detail: card.detail.clone(),
                is_heterogeneous: false,
                waiting_count: 0,
                running_count: 0,
                total_active_count: 0,
                started_at_ms: card.started_at_ms,
                ended_at_ms: card.ended_at_ms,
                expires_at_ms: card.expires_at_ms,
                elapsed_minutes: 0,
                plan,
                approval: None,
                participants: vec![participant],
                active_items: Vec::new(),
            };
        }

        LiveActivitySnapshot::idle(true, input.lock_screen_details, input.locale.clone())
    }

    fn build_active_snapshot(
        &self,
        input: &LiveActivityInput,
        waiting: &[&LiveActivitySessionInput],
        running: &[&LiveActivitySessionInput],
    ) -> LiveActivitySnapshot {
        let active_id = input.active_session_id.as_deref();
        let phase = if !waiting.is_empty() {
            "waiting"
        } else {
            "running"
        };

        // Pick lead session: prefer the currently focused session if it is in the leading bucket;
        // otherwise pick the most recently updated session in the leading bucket.
        let lead_bucket = if !waiting.is_empty() {
            waiting
        } else {
            running
        };
        let lead = lead_bucket
            .iter()
            .copied()
            .find(|s| active_id == Some(s.id.as_str()))
            .or_else(|| lead_bucket.iter().copied().max_by_key(|s| s.updated_at_ms))
            .expect("lead bucket is non-empty");

        let total_active_count = waiting.len() + running.len();

        // Build ordered active sessions: lead first, then remaining waiting, then remaining running.
        let mut ordered: Vec<(&LiveActivitySessionInput, bool)> = Vec::new();
        ordered.push((lead, phase == "waiting"));
        for s in waiting {
            if s.id != lead.id {
                ordered.push((s, true));
            }
        }
        for s in running {
            if s.id != lead.id {
                ordered.push((s, false));
            }
        }

        // Collect up to 3 distinct visual participants (Agents and/or Bots) in priority order.
        let mut seen_participants: BTreeSet<String> = BTreeSet::new();
        let mut participants: Vec<LiveActivityParticipant> = Vec::new();
        for &(session, is_waiting) in &ordered {
            let key = session.participant_key();
            if key == "agent:" || !seen_participants.insert(key) {
                continue;
            }
            if participants.len() < MAX_PARTICIPANTS {
                let fallback_expr = if is_waiting { "needs_you" } else { "working" };
                participants.push(session.participant(fallback_expr));
            }
        }
        if participants.is_empty() {
            let fallback_expr = if phase == "waiting" {
                "needs_you"
            } else {
                "working"
            };
            participants.push(lead.participant(fallback_expr));
        }
        let is_heterogeneous = seen_participants.len() > 1;

        let started_at_ms = self
            .turn_started_at
            .get(&lead.id)
            .copied()
            .unwrap_or(input.now_ms);

        // Attach plan from the lead session itself (active or cached/prefetched background),
        // falling back to `input.active_plan` when the lead session is focused.
        let plan = lead
            .plan
            .as_ref()
            .or_else(|| {
                (active_id == Some(lead.id.as_str()))
                    .then_some(input.active_plan.as_ref())
                    .flatten()
            })
            .and_then(convert_plan_view);

        // Build approval / question payload when the lead session is waiting,
        // supporting both the active session and cached/prefetched background sessions.
        let approval = if phase == "waiting" {
            let lead_is_active = active_id == Some(lead.id.as_str());
            let resolved_pending = lead.pending.as_ref().or_else(|| {
                lead_is_active
                    .then_some(input.active_pending.as_ref())
                    .flatten()
            });
            let resolved_question = lead.question.as_ref().or_else(|| {
                lead_is_active
                    .then_some(input.active_question.as_ref())
                    .flatten()
            });
            build_approval_payload(lead, resolved_pending, resolved_question)
        } else {
            None
        };

        let background_detail = lead
            .background_task_detail
            .as_deref()
            .map(str::trim)
            .filter(|detail| !detail.is_empty());
        let lead_detail = if let Some(app) = &approval {
            if !app.summary.is_empty() {
                app.summary.clone()
            } else {
                app.title.clone()
            }
        } else if lead.state == SessionState::Idle
            && lead.background_task_count > 0
            && let Some(detail) = background_detail
        {
            detail.to_owned()
        } else if let Some(p) = &plan {
            p.current_text.clone().unwrap_or_default()
        } else {
            lead.summary_detail
                .as_deref()
                .map(str::trim)
                .filter(|detail| !detail.is_empty())
                .or(background_detail)
                .unwrap_or("")
                .to_owned()
        };

        let has_active_plan = plan
            .as_ref()
            .is_some_and(|p| p.total >= 2 && p.done < p.total);
        // Only compute coarse elapsed minutes when the Android card hides the live chronometer
        // (multi-session or active plan/detail), so single-session live chronometer cards never
        // trigger unnecessary minute-boundary JNI reposts.
        let shows_live_clock = phase == "running"
            && total_active_count == 1
            && !has_active_plan
            && lead_detail.is_empty();
        let elapsed_minutes = if shows_live_clock {
            0
        } else {
            (input.now_ms.saturating_sub(started_at_ms).max(0) / 60_000).min(u32::MAX as i64) as u32
        };

        let active_items = ordered
            .into_iter()
            .take(MAX_ACTIVE_ITEMS)
            .map(|(s, is_waiting)| LiveActivityItem {
                session_id: s.id.clone(),
                title: s.title.clone(),
                agent_id: s.agent_id.clone(),
                agent_name: s.display_actor_name(),
                project_name: s.project_name.clone(),
                is_bot: s.is_bot(),
                bot_id: s.bot_id.clone(),
                bot_expression: s.bot_id.as_ref().map(|_| {
                    s.bot_expression
                        .map(bot_expression_wire)
                        .filter(|w| !w.is_empty() && *w != "idle")
                        .unwrap_or(if is_waiting { "needs_you" } else { "working" })
                        .to_owned()
                }),
                is_waiting,
                started_at_ms: self
                    .turn_started_at
                    .get(&s.id)
                    .copied()
                    .unwrap_or(input.now_ms),
            })
            .collect();

        let lead_key = format!("{phase}:{}", lead.id);
        let lead_is_bot = lead.is_bot();
        let lead_bot_expression = if lead_is_bot {
            Some(
                lead.bot_expression
                    .map(bot_expression_wire)
                    .filter(|w| !w.is_empty() && *w != "idle")
                    .unwrap_or(if phase == "waiting" {
                        "needs_you"
                    } else {
                        "working"
                    })
                    .to_owned(),
            )
        } else {
            None
        };

        LiveActivitySnapshot {
            phase,
            enabled: true,
            lock_screen_details: input.lock_screen_details,
            locale: input.locale.clone(),
            host_name: input.host_name.clone(),
            lead_key,
            lead_session_id: Some(lead.id.clone()),
            lead_title: lead.title.clone(),
            lead_agent_id: lead.agent_id.clone(),
            lead_agent_name: lead.display_actor_name(),
            lead_project_name: lead.project_name.clone(),
            lead_is_bot,
            lead_bot_id: lead.bot_id.clone(),
            lead_bot_expression,
            lead_bot_avatar_revision: lead.bot_avatar_revision,
            lead_detail,
            is_heterogeneous,
            waiting_count: waiting.len(),
            running_count: running.len(),
            total_active_count,
            started_at_ms,
            ended_at_ms: 0,
            expires_at_ms: 0,
            elapsed_minutes,
            plan,
            approval,
            participants,
            active_items,
        }
    }
}

/// Formats raw Agent ids (such as `"antigravity"`, `"deepseek-harness"`,
/// `"claude-code~work"`, `"codex"`) into concise brand names for notifications
/// and Live Update cards.
pub fn format_agent_display_name(agent_id: &str, agent_name: &str) -> String {
    let preferred = if !agent_name.trim().is_empty() {
        agent_name.trim()
    } else {
        agent_id.trim()
    };
    if preferred.is_empty() {
        return String::new();
    }
    let base = preferred.split('~').next().unwrap_or(preferred).trim();
    let lower = base.to_ascii_lowercase();
    let stripped = lower
        .trim_end_matches("-harness")
        .trim_end_matches("_harness")
        .trim_end_matches(" harness")
        .trim_end_matches("-cli")
        .trim_end_matches("_cli")
        .trim_end_matches("-agent")
        .trim_end_matches("_agent")
        .trim();
    let canonical = match stripped {
        "antigravity" | "agy" => Some("Antigravity"),
        "claude" | "claude-code" | "claude_code" | "anthropic" => Some("Claude Code"),
        "codex" | "openai-codex" => Some("Codex"),
        "openai" => Some("OpenAI"),
        "gemini" => Some("Gemini"),
        "opencode" | "open-code" | "open_code" => Some("OpenCode"),
        "qwen" | "qwen-code" | "qwen_code" => Some("Qwen"),
        "copilot" | "github-copilot" | "github_copilot" => Some("Copilot"),
        "cursor" => Some("Cursor"),
        "cline" => Some("Cline"),
        "aider" => Some("Aider"),
        "kimi" => Some("Kimi"),
        "deepseek" => Some("DeepSeek"),
        "manus" => Some("Manus"),
        "windsurf" => Some("Windsurf"),
        "amp" => Some("Amp"),
        "goose" => Some("Goose"),
        "devin" => Some("Devin"),
        _ => None,
    };
    if let Some(name) = canonical {
        return name.to_owned();
    }
    // Preserve custom mixed-case display names; Title-Case raw lowercase slugs.
    if base.chars().any(char::is_uppercase) {
        return base.to_owned();
    }
    stripped
        .split(['-', '_', ' '])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Converts [`BotExpressionState`] into its wire string representation.
pub fn bot_expression_wire(expr: BotExpressionState) -> &'static str {
    match expr {
        BotExpressionState::Idle => "idle",
        BotExpressionState::Working => "working",
        BotExpressionState::NeedsYou => "needs_you",
        BotExpressionState::Waiting => "waiting",
        BotExpressionState::Paused => "paused",
        BotExpressionState::Celebration => "celebration",
    }
}

fn parse_bot_expression(raw: &str) -> BotExpressionState {
    match raw.trim().to_ascii_lowercase().as_str() {
        "working" => BotExpressionState::Working,
        "needs_you" | "needsyou" | "blocked" => BotExpressionState::NeedsYou,
        "waiting" => BotExpressionState::Waiting,
        "paused" => BotExpressionState::Paused,
        "celebration" | "celebrating" | "done" => BotExpressionState::Celebration,
        _ => BotExpressionState::Idle,
    }
}

fn normalize_agent_key(agent_id: &str, agent_name: &str) -> String {
    let raw = if !agent_id.trim().is_empty() {
        agent_id.trim()
    } else {
        agent_name.trim()
    };
    raw.split('~').next().unwrap_or(raw).to_ascii_lowercase()
}

fn convert_plan_view(plan: &PlanView) -> Option<LiveActivityPlan> {
    let total = plan.steps.len();
    if total == 0 {
        return None;
    }
    let done = plan.completed.min(total);
    let current_index = plan
        .steps
        .iter()
        .position(|step| step.state == PlanStepState::Running)
        .unwrap_or_else(|| plan.current.min(total.saturating_sub(1)));
    let current_text = plan
        .steps
        .get(current_index)
        .map(|step| step.title.trim())
        .filter(|text| !text.is_empty())
        .map(str::to_owned);
    let steps = plan
        .steps
        .iter()
        .take(MAX_PLAN_STEPS)
        .map(|step| LiveActivityPlanStep {
            title: step.title.trim().to_owned(),
            status: match step.state {
                PlanStepState::Pending => "pending",
                PlanStepState::Running => "running",
                PlanStepState::Completed => "completed",
                PlanStepState::Failed => "failed",
            },
        })
        .collect();
    Some(LiveActivityPlan {
        done,
        total,
        current_index,
        current_text,
        steps,
    })
}

/// Builds a [`LiveActivityApproval`] payload from the active session's pending
/// permission or question state (also reused by native approval notifications).
pub fn build_approval_payload_from_state(
    session_id: &str,
    pending_request_id: Option<&str>,
    pending_is_question: bool,
    is_active_session: bool,
    active_pending: Option<&PendingPermission>,
    active_question: Option<&PendingQuestion>,
) -> Option<LiveActivityApproval> {
    if is_active_session && let Some(pending) = active_pending {
        let allow_options: Vec<_> = pending
            .options
            .iter()
            .filter(|opt| opt.choice == PermissionChoice::Allow)
            .collect();
        let deny_option = pending
            .options
            .iter()
            .find(|opt| opt.choice == PermissionChoice::Deny);
        // Only expose one-tap Allow once when there is a single unambiguous Allow option.
        let single_allow = if allow_options.len() == 1 {
            allow_options.first().copied()
        } else {
            None
        };
        let summary = pending
            .details
            .iter()
            .map(|line| line.trim())
            .filter(|line| !line.is_empty())
            .take(2)
            .collect::<Vec<_>>()
            .join(" · ");
        return Some(LiveActivityApproval {
            session_id: session_id.to_owned(),
            request_id: pending.request_id.clone(),
            title: pending.title.trim().to_owned(),
            summary,
            allow_provider_id: single_allow.and_then(|opt| opt.provider_id.clone()),
            allow_label: single_allow.map(|opt| opt.label.clone()),
            allow_once_available: single_allow.is_some(),
            deny_provider_id: deny_option.and_then(|opt| opt.provider_id.clone()),
            deny_label: deny_option.map(|opt| opt.label.clone()),
            deny_available: deny_option.is_some(),
            is_question: false,
        });
    }

    if is_active_session && let Some(question) = active_question {
        let title = if question.title.trim().is_empty() {
            question.message.trim().to_owned()
        } else {
            question.title.trim().to_owned()
        };
        let summary = if question.message.trim().is_empty() || question.message.trim() == title {
            String::new()
        } else {
            question.message.trim().to_owned()
        };
        return Some(LiveActivityApproval {
            session_id: session_id.to_owned(),
            request_id: question.request_id.clone(),
            title,
            summary,
            allow_provider_id: None,
            allow_label: None,
            allow_once_available: false,
            deny_provider_id: None,
            deny_label: None,
            deny_available: false,
            is_question: true,
        });
    }

    pending_request_id.map(|request_id| LiveActivityApproval {
        session_id: session_id.to_owned(),
        request_id: request_id.to_owned(),
        title: String::new(),
        summary: String::new(),
        allow_provider_id: None,
        allow_label: None,
        allow_once_available: false,
        deny_provider_id: None,
        deny_label: None,
        deny_available: false,
        is_question: pending_is_question,
    })
}

fn build_approval_payload(
    lead: &LiveActivitySessionInput,
    pending: Option<&PendingPermission>,
    question: Option<&PendingQuestion>,
) -> Option<LiveActivityApproval> {
    build_approval_payload_from_state(
        &lead.id,
        lead.pending_request_id.as_deref(),
        lead.pending_is_question,
        pending.is_some() || question.is_some(),
        pending,
        question,
    )
}

// -----------------------------------------------------------------------------
// Brand icon & volumetric 3D Bot avatar PNG rasterization
// -----------------------------------------------------------------------------

static BOT_AVATARS: OnceLock<Mutex<BTreeMap<String, BotAvatar>>> = OnceLock::new();

/// Registers or refreshes a Bot's [`BotAvatar`] so Android can rasterize its
/// volumetric 3D keyframes over JNI without shipping full silhouette JSON on
/// every tick.
pub fn register_bot_avatar(bot_id: &str, avatar: BotAvatar) {
    let key = bot_id.trim();
    if key.is_empty() {
        return;
    }
    let store = BOT_AVATARS.get_or_init(|| Mutex::new(BTreeMap::new()));
    let mut guard = store.lock().unwrap_or_else(|error| error.into_inner());
    guard.insert(key.to_owned(), avatar);
}

fn lookup_bot_avatar(bot_id: &str) -> BotAvatar {
    let key = bot_id.trim();
    BOT_AVATARS
        .get()
        .and_then(|store| {
            store
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .get(key)
                .cloned()
        })
        .unwrap_or_default()
}

/// Rasterizes the matching Agent SVG mark from `vibex-brands` into PNG bytes.
///
/// - When `mono_white` is `true`, outputs a pure white alpha silhouette suited
///   for Android status bar icons and status-bar capsules. Marks that fill >88%
///   of the square (opaque badge tiles) return `None` so Android falls back
///   gracefully instead of rendering a solid white box.
/// - When `mono_white` is `false`, resolves `currentColor` against `dark_mode`
///   and outputs straight RGBA8 PNG bytes preserving brand colors.
pub fn render_agent_icon_png(
    agent_id: &str,
    agent_name: &str,
    size_px: u32,
    mono_white: bool,
    dark_mode: bool,
) -> Option<Vec<u8>> {
    let clamped_size = size_px.clamp(16, 256);
    let (svg_source, uses_current_color) =
        vibex_mobile_ui::ui::brand::agent_mark_svg_source(agent_id, agent_name)?;

    let resolved_svg = if mono_white {
        svg_source.replace("currentColor", "#FFFFFF")
    } else if uses_current_color {
        let ink = if dark_mode { "#F4F4F5" } else { "#18181B" };
        svg_source.replace("currentColor", ink)
    } else {
        svg_source.to_owned()
    };

    let contrast_halo = (!mono_white && uses_current_color).then_some(dark_mode);
    rasterize_svg_to_png(
        &resolved_svg,
        clamped_size,
        mono_white,
        false,
        contrast_halo,
    )
}

/// Rasterizes a Bot's volumetric 3D avatar into PNG bytes for the given state.
///
/// - When `frame_index == 0` (used by Android Live Updates and notifications),
///   renders the canonical static 3D expression pose (`reduced_motion = true`)
///   so each Bot state (`working`, `needs_you`, `waiting`, `celebration`,
///   `paused`, `idle`) displays a crisp, stable, recognizable 3D pose with its
///   full silhouette visible (`needs_you` uses an attentive full-body eager pose
///   rather than replacing the body with a `!` glyph, since the notification
///   badge already carries the corner attention indicator).
/// - When `frame_index > 0`, projects a dynamic keyframe pose for callers that
///   drive explicit multi-frame animation.
/// - When `mono_white` is `true`, renders a pure-white 3D silhouette with
///   anti-aliased transparent eye cutouts for status-bar / capsule legibility.
pub fn render_bot_avatar_png(
    bot_id: &str,
    expression: &str,
    frame_index: u32,
    size_px: u32,
    mono_white: bool,
    dark_mode: bool,
) -> Option<Vec<u8>> {
    let clamped_size = size_px.clamp(16, 256);
    let avatar = lookup_bot_avatar(bot_id);
    let expr = parse_bot_expression(expression);
    let seed = hash_seed(if bot_id.trim().is_empty() {
        "vibex-bot"
    } else {
        bot_id.trim()
    });

    if !mono_white && matches!(avatar.kind, BotAvatarKind::Emoji { .. }) {
        let svg = render_bot_avatar_svg(&avatar, expr, dark_mode, clamped_size);
        return rasterize_svg_to_png(&svg, clamped_size, false, false, None);
    }

    let (pose_expr, mood, time_secs, reduced_motion) = if frame_index == 0 {
        // Canonical static 3D pose per Bot state; keeps full 3D body visible for
        // `NeedsYou` so both the full-color badge and monochrome capsule keep the
        // Bot's silhouette recognizable alongside the amber/red corner badge.
        match expr {
            BotExpressionState::Working => {
                (BotExpressionState::Working, AvatarMood::Eager, 0.0, true)
            }
            BotExpressionState::Celebration => (
                BotExpressionState::Celebration,
                AvatarMood::Cheering,
                0.0,
                true,
            ),
            BotExpressionState::NeedsYou => {
                (BotExpressionState::Idle, AvatarMood::Eager, 0.0, true)
            }
            BotExpressionState::Waiting => {
                (BotExpressionState::Waiting, AvatarMood::Neutral, 0.0, true)
            }
            BotExpressionState::Paused => {
                (BotExpressionState::Paused, AvatarMood::Neutral, 0.0, true)
            }
            BotExpressionState::Idle => (BotExpressionState::Idle, AvatarMood::Neutral, 0.0, true),
        }
    } else {
        let idx = frame_index % BOT_AVATAR_KEYFRAME_COUNT;
        let (mood, time_secs) = match expr {
            BotExpressionState::Working => (AvatarMood::Eager, idx as f32 * 0.68 + 0.25),
            BotExpressionState::Celebration => (AvatarMood::Happy, idx as f32 * 0.60 + 0.20),
            BotExpressionState::NeedsYou | BotExpressionState::Waiting => {
                (AvatarMood::Neutral, idx as f32 * 0.55 + 0.15)
            }
            BotExpressionState::Idle | BotExpressionState::Paused => {
                (AvatarMood::Neutral, idx as f32 * 0.80 + 0.20)
            }
        };
        (expr, mood, time_secs, false)
    };

    let frame = project_bot_avatar_frame(
        &avatar,
        pose_expr,
        time_secs,
        seed,
        mood,
        None,
        dark_mode,
        reduced_motion,
    );

    if mono_white {
        let svg = render_bot_mono_cutout_svg(&frame, clamped_size);
        rasterize_svg_to_png(&svg, clamped_size, true, true, None)
    } else {
        let svg = render_frame_svg(&frame, clamped_size, false);
        rasterize_svg_to_png(&svg, clamped_size, false, false, None)
    }
}

// -----------------------------------------------------------------------------
// Compact binary 3D Bot frame projection & floating capsule Bot binding sync
// -----------------------------------------------------------------------------

/// Wire format version for compact Android Canvas Bot 3D vector frames.
const CAPSULE_BOT_FRAME_VERSION: u8 = 1;
const CAPSULE_BOT_KIND_VOLUMETRIC: u8 = 0;
const CAPSULE_BOT_KIND_EMOJI: u8 = 1;
const CAPSULE_TRANSITION_BLEND_SECS: f32 = 0.34;
const MAX_CAPSULE_TRANSITIONS: usize = 32;

/// Bot visual identity bound to a session for the Android floating capsule.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    not(all(feature = "phone-control", not(target_os = "ios"))),
    allow(dead_code, reason = "consumed by Android floating capsule bridge")
)]
pub struct CapsuleBotBinding {
    pub bot_id: String,
    pub bot_name: String,
    pub expression: String,
    pub avatar_revision: u64,
}

#[derive(Default)]
struct CapsuleBotRegistry {
    by_session: BTreeMap<String, CapsuleBotBinding>,
    active_session_id: Option<String>,
    last_pushed: Option<CapsuleBotBinding>,
}

impl CapsuleBotRegistry {
    fn sync_from_input(&mut self, input: &LiveActivityInput) -> Option<Option<CapsuleBotBinding>> {
        let mut next_map: BTreeMap<String, CapsuleBotBinding> = BTreeMap::new();
        for session in &input.sessions {
            let Some(bot_id) = session
                .bot_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
            else {
                continue;
            };
            let expression = session
                .bot_expression
                .map(bot_expression_wire)
                .unwrap_or("idle")
                .to_owned();
            next_map.insert(
                session.id.clone(),
                CapsuleBotBinding {
                    bot_id: bot_id.to_owned(),
                    bot_name: session.display_actor_name(),
                    expression,
                    avatar_revision: session.bot_avatar_revision,
                },
            );
        }
        self.by_session = next_map;
        let current = self
            .active_session_id
            .as_deref()
            .and_then(|sid| self.by_session.get(sid))
            .cloned();
        if self.last_pushed != current {
            self.last_pushed = current.clone();
            Some(current)
        } else {
            None
        }
    }

    fn set_active_session(&mut self, session_id: &str) -> Option<CapsuleBotBinding> {
        let trimmed = session_id.trim();
        self.active_session_id = (!trimmed.is_empty()).then(|| trimmed.to_owned());
        let binding = self
            .active_session_id
            .as_deref()
            .and_then(|sid| self.by_session.get(sid))
            .cloned();
        self.last_pushed = binding.clone();
        binding
    }
}

static CAPSULE_BOT_REGISTRY: OnceLock<Mutex<CapsuleBotRegistry>> = OnceLock::new();

#[derive(Clone, Copy, Debug)]
struct CapsuleAvatarTransition {
    prev: AvatarMotionState,
    curr: AvatarMotionState,
    changed_at: f32,
}

static CAPSULE_AVATAR_TRANSITIONS: OnceLock<Mutex<BTreeMap<String, CapsuleAvatarTransition>>> =
    OnceLock::new();

fn sync_capsule_bot_bindings(input: &LiveActivityInput) {
    let pending_push = {
        let store = CAPSULE_BOT_REGISTRY.get_or_init(|| Mutex::new(CapsuleBotRegistry::default()));
        let mut guard = store.lock().unwrap_or_else(|error| error.into_inner());
        guard.sync_from_input(input)
    };

    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    if let Some(binding) = pending_push {
        push_capsule_bot_binding(binding.as_ref());
    }
    #[cfg(not(all(feature = "phone-control", not(target_os = "ios"))))]
    let _ = pending_push;
}

/// Records the active floating-capsule `session_id` and resolves its Bot
/// binding (if any) from the latest session catalog.
#[cfg_attr(
    not(all(feature = "phone-control", not(target_os = "ios"))),
    allow(dead_code, reason = "called by Android floating capsule updates")
)]
pub fn set_capsule_session_binding(session_id: &str) -> Option<CapsuleBotBinding> {
    let store = CAPSULE_BOT_REGISTRY.get_or_init(|| Mutex::new(CapsuleBotRegistry::default()));
    let mut guard = store.lock().unwrap_or_else(|error| error.into_inner());
    guard.set_active_session(session_id)
}

#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
fn push_capsule_bot_binding(binding: Option<&CapsuleBotBinding>) {
    match binding {
        Some(bot) => crate::phone_control::update_capsule_bot_identity(
            &bot.bot_id,
            &bot.bot_name,
            &bot.expression,
            bot.avatar_revision,
        ),
        None => crate::phone_control::update_capsule_bot_identity("", "", "", 0),
    }
}

fn resolve_capsule_idle_personality(silhouette_id: &str) -> BotIdlePersonality {
    gallery_presets()
        .into_iter()
        .find(|preset| preset.spec.id == silhouette_id)
        .map(|preset| preset.personality)
        .unwrap_or_default()
}

fn evaluate_capsule_transition(
    key: &str,
    target: AvatarMotionState,
    now_secs: f32,
) -> (Option<AvatarMotionState>, f32) {
    let store = CAPSULE_AVATAR_TRANSITIONS.get_or_init(|| Mutex::new(BTreeMap::new()));
    let mut map = store.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(entry) = map.get_mut(key) {
        if entry.curr != target {
            entry.prev = entry.curr;
            entry.curr = target;
            entry.changed_at = now_secs;
        } else if now_secs < entry.changed_at {
            entry.prev = target;
            entry.changed_at = now_secs - CAPSULE_TRANSITION_BLEND_SECS;
        }
        let dt = (now_secs - entry.changed_at).max(0.0);
        return if entry.prev != entry.curr && dt < CAPSULE_TRANSITION_BLEND_SECS {
            (
                Some(entry.prev),
                (dt / CAPSULE_TRANSITION_BLEND_SECS).clamp(0.0, 1.0),
            )
        } else {
            (None, 1.0)
        };
    }
    if map.len() >= MAX_CAPSULE_TRANSITIONS {
        map.clear();
    }
    map.insert(
        key.to_owned(),
        CapsuleAvatarTransition {
            prev: target,
            curr: target,
            changed_at: now_secs - CAPSULE_TRANSITION_BLEND_SECS,
        },
    );
    (None, 1.0)
}

#[inline]
fn pack_argb(c: AvatarRgba) -> i32 {
    let a = (c.a.clamp(0.0, 1.0) * 255.0).round() as u32;
    (((a & 0xFF) << 24)
        | ((u32::from(c.r) & 0xFF) << 16)
        | ((u32::from(c.g) & 0xFF) << 8)
        | (u32::from(c.b) & 0xFF)) as i32
}

fn write_u16_le(out: &mut Vec<u8>, value: usize) {
    let clamped = value.min(u16::MAX as usize) as u16;
    out.extend_from_slice(&clamped.to_le_bytes());
}

fn write_i32_le(out: &mut Vec<u8>, value: i32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn write_f32_le(out: &mut Vec<u8>, value: f32) {
    let safe = if value.is_finite() { value } else { 0.0 };
    out.extend_from_slice(&safe.to_le_bytes());
}

fn write_ribbons_v1(out: &mut Vec<u8>, ribbons: &[ProjectedRibbon]) {
    let usable: Vec<&ProjectedRibbon> = ribbons.iter().filter(|r| r.points.len() >= 2).collect();
    write_u16_le(out, usable.len());
    for ribbon in usable {
        write_f32_le(out, ribbon.stroke_width);
        write_i32_le(
            out,
            pack_argb(ribbon.start_color.with_alpha(ribbon.opacity)),
        );
        write_i32_le(out, pack_argb(ribbon.end_color.with_alpha(ribbon.opacity)));
        write_u16_le(out, ribbon.points.len());
        for pt in ribbon.points.iter().take(u16::MAX as usize) {
            write_f32_le(out, pt[0]);
            write_f32_le(out, pt[1]);
        }
    }
}

fn encode_avatar_frame_v1(frame: &AvatarFrame) -> Vec<u8> {
    let mut out = Vec::with_capacity(3072);
    out.push(CAPSULE_BOT_FRAME_VERSION);
    out.push(CAPSULE_BOT_KIND_VOLUMETRIC);

    write_ribbons_v1(&mut out, &frame.back_ribbons);

    write_u16_le(&mut out, frame.slices.len());
    for slice in frame.slices.iter().take(u16::MAX as usize) {
        let mut flags = 0u8;
        if matches!(slice.fill_rule, SliceFillRule::EvenOdd) {
            flags |= 1;
        }
        if slice.gradient.is_some() {
            flags |= 2;
        }
        out.push(flags);
        write_i32_le(&mut out, pack_argb(slice.fill));
        if let Some(grad) = slice.gradient {
            write_f32_le(&mut out, grad.center[0]);
            write_f32_le(&mut out, grad.center[1]);
            write_f32_le(&mut out, grad.radius.max(1.0));
            write_i32_le(&mut out, pack_argb(grad.inner_color));
            write_i32_le(&mut out, pack_argb(grad.mid_color));
            write_i32_le(&mut out, pack_argb(grad.outer_color));
        }
        write_u16_le(&mut out, slice.loops.len());
        for poly in slice.loops.iter().take(u16::MAX as usize) {
            write_u16_le(&mut out, poly.len());
            for pt in poly.iter().take(u16::MAX as usize) {
                write_f32_le(&mut out, pt[0]);
                write_f32_le(&mut out, pt[1]);
            }
        }
    }

    write_u16_le(&mut out, frame.eyes.len());
    for eye in frame.eyes.iter().take(u16::MAX as usize) {
        match eye {
            ProjectedEye::Filled {
                polygon,
                fill,
                catchlight,
            } => {
                out.push(0);
                write_i32_le(&mut out, pack_argb(*fill));
                if let Some((cp, cr, col)) = catchlight {
                    out.push(1);
                    write_f32_le(&mut out, cp[0]);
                    write_f32_le(&mut out, cp[1]);
                    write_f32_le(&mut out, *cr);
                    write_i32_le(&mut out, pack_argb(*col));
                } else {
                    out.push(0);
                }
                write_u16_le(&mut out, polygon.len());
                for pt in polygon.iter().take(u16::MAX as usize) {
                    write_f32_le(&mut out, pt[0]);
                    write_f32_le(&mut out, pt[1]);
                }
            }
            ProjectedEye::Stroked {
                points,
                stroke_width,
                stroke,
            } => {
                out.push(1);
                write_f32_le(&mut out, *stroke_width);
                write_i32_le(&mut out, pack_argb(*stroke));
                write_u16_le(&mut out, points.len());
                for pt in points.iter().take(u16::MAX as usize) {
                    write_f32_le(&mut out, pt[0]);
                    write_f32_le(&mut out, pt[1]);
                }
            }
        }
    }

    write_ribbons_v1(&mut out, &frame.front_ribbons);
    out
}

/// Projects one live 3D Bot frame into a compact little-endian binary vector
/// stream for direct hardware-accelerated Android `Canvas` rendering (zero
/// SVG/PNG rasterization overhead at 30fps).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub fn project_bot_avatar_frame_bytes(
    bot_id: &str,
    expression: &str,
    time_secs: f32,
    happy_boost: bool,
    gaze_x: f32,
    gaze_y: f32,
    has_gaze: bool,
    dark_mode: bool,
    reduced_motion: bool,
) -> Option<Vec<u8>> {
    let trimmed_id = bot_id.trim();
    if trimmed_id.is_empty() {
        return None;
    }
    let avatar = lookup_bot_avatar(trimmed_id);
    let palette = AvatarRenderPalette::from_bot_color(avatar.tile_color, dark_mode);

    if let BotAvatarKind::Emoji { emoji } = &avatar.kind {
        let emoji_bytes = emoji.as_bytes();
        let mut out = Vec::with_capacity(12 + emoji_bytes.len());
        out.push(CAPSULE_BOT_FRAME_VERSION);
        out.push(CAPSULE_BOT_KIND_EMOJI);
        write_i32_le(&mut out, pack_argb(palette.badge_bg));
        write_i32_le(&mut out, pack_argb(palette.badge_border));
        write_u16_le(&mut out, emoji_bytes.len());
        out.extend_from_slice(&emoji_bytes[..emoji_bytes.len().min(u16::MAX as usize)]);
        return Some(out);
    }

    let expr = parse_bot_expression(expression);
    let target_state = AvatarMotionState::from(expr);
    let spec = resolve_bot_silhouette(&avatar);
    let personality = resolve_capsule_idle_personality(&spec.id);
    let volume = get_or_build_volume(&spec, DEFAULT_AVATAR_DEPTH);
    let seed = hash_seed(trimmed_id);
    let t = if time_secs.is_finite() {
        time_secs.max(0.0)
    } else {
        0.0
    };
    let mood = if happy_boost && !reduced_motion {
        AvatarMood::Happy
    } else {
        match expr {
            BotExpressionState::Working => AvatarMood::Eager,
            BotExpressionState::Celebration => AvatarMood::Cheering,
            _ => AvatarMood::Neutral,
        }
    };
    let gaze = if has_gaze && gaze_x.is_finite() && gaze_y.is_finite() {
        Some(GazeTarget {
            x: gaze_x.clamp(-1.0, 1.0),
            y: gaze_y.clamp(-1.0, 1.0),
        })
    } else {
        None
    };

    let (prev_state, progress) = if reduced_motion {
        (None, 1.0)
    } else {
        let key = format!("{trimmed_id}:{}", spec.id);
        evaluate_capsule_transition(&key, target_state, t)
    };
    let curr_pose = compute_pose_with_personality(
        target_state,
        t,
        seed,
        mood,
        gaze,
        personality,
        reduced_motion,
    );
    let pose = if let Some(prev) = prev_state {
        let prev_pose =
            compute_pose_with_personality(prev, t, seed, mood, gaze, personality, reduced_motion);
        blend_poses(&prev_pose, &curr_pose, progress)
    } else {
        curr_pose
    };

    let frame = project_frame(&volume, &pose, palette);
    Some(encode_avatar_frame_v1(&frame))
}

fn render_bot_mono_cutout_svg(frame: &vibex_ui::bot_avatar::AvatarFrame, size_px: u32) -> String {
    let mut svg = String::with_capacity(2048);
    let _ = write!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{size_px}\" height=\"{size_px}\" viewBox=\"0 0 100 100\" fill=\"none\">"
    );
    for slice in &frame.slices {
        let d = loops_to_svg_path(&slice.loops);
        if d.is_empty() {
            continue;
        }
        let rule = match slice.fill_rule {
            SliceFillRule::NonZero => "nonzero",
            SliceFillRule::EvenOdd => "evenodd",
        };
        let _ = write!(
            svg,
            "<path d=\"{d}\" fill=\"#FFFFFF\" fill-rule=\"{rule}\"/>"
        );
    }
    // Paint expressive eyes in pure black so the raster post-pass punches them
    // cleanly out of the white silhouette's alpha channel.
    for eye in &frame.eyes {
        match eye {
            ProjectedEye::Filled { polygon, .. } => {
                if polygon.len() >= 3 {
                    svg.push_str("<path d=\"");
                    for (i, pt) in polygon.iter().enumerate() {
                        let cmd = if i == 0 { 'M' } else { 'L' };
                        let _ = write!(svg, "{cmd}{:.2} {:.2}", pt[0], pt[1]);
                    }
                    svg.push_str("Z\" fill=\"#000000\"/>");
                }
            }
            ProjectedEye::Stroked {
                points,
                stroke_width,
                ..
            } => {
                if points.len() >= 2 {
                    svg.push_str("<path d=\"");
                    for (i, pt) in points.iter().enumerate() {
                        let cmd = if i == 0 { 'M' } else { 'L' };
                        let _ = write!(svg, "{cmd}{:.2} {:.2}", pt[0], pt[1]);
                    }
                    let _ = write!(
                        svg,
                        "\" stroke=\"#000000\" stroke-width=\"{:.2}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/>",
                        (stroke_width + 0.9).max(3.4)
                    );
                }
            }
        }
    }
    svg.push_str("</svg>");
    svg
}

fn rasterize_svg_to_png(
    svg_source: &str,
    size_px: u32,
    mono_white: bool,
    punch_dark_luma: bool,
    contrast_halo_dark_mode: Option<bool>,
) -> Option<Vec<u8>> {
    let raster = nsh_core::svg::rasterize(svg_source.as_bytes(), size_px).ok()?;
    if raster.width == 0 || raster.height == 0 {
        return None;
    }

    let pixel_count = (raster.width as usize).saturating_mul(raster.height as usize);
    if raster.pixels.len() < pixel_count * 4 {
        return None;
    }

    let mut rgba = vec![0u8; pixel_count * 4];
    let (src_chunks, _) = raster.pixels.as_chunks::<4>();
    let (dst_chunks, _) = rgba.as_chunks_mut::<4>();
    if mono_white {
        let mut solid_pixels = 0usize;
        for (src, dst) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
            let a = src[3];
            if a == 0 {
                *dst = [0, 0, 0, 0];
                continue;
            }
            let out_a = if punch_dark_luma {
                let a32 = u32::from(a);
                let half = a32 / 2;
                let ur = ((u32::from(src[0]) * 255 + half) / a32).min(255);
                let ug = ((u32::from(src[1]) * 255 + half) / a32).min(255);
                let ub = ((u32::from(src[2]) * 255 + half) / a32).min(255);
                let luma = (ur + ug + ub) / 3;
                ((a32 * luma + 127) / 255).min(255) as u8
            } else {
                a
            };
            if out_a > 200 {
                solid_pixels += 1;
            }
            if out_a == 0 {
                *dst = [0, 0, 0, 0];
            } else {
                *dst = [255, 255, 255, out_a];
            }
        }
        // Reject opaque square tiles for monochrome status icons so the system
        // does not render a solid white square in the status bar pill.
        if !punch_dark_luma && pixel_count > 0 && solid_pixels * 100 / pixel_count > 88 {
            return None;
        }
    } else {
        for (src, dst) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
            let a = src[3];
            if a == 0 {
                *dst = [0, 0, 0, 0];
            } else if a == 255 {
                *dst = *src;
            } else {
                let a32 = u32::from(a);
                let half = a32 / 2;
                let unpremul = |c: u8| -> u8 { ((u32::from(c) * 255 + half) / a32).min(255) as u8 };
                *dst = [unpremul(src[0]), unpremul(src[1]), unpremul(src[2]), a];
            }
        }
        if let Some(dark_mode) = contrast_halo_dark_mode {
            apply_monochrome_contrast_halo(
                &mut rgba,
                raster.width as usize,
                raster.height as usize,
                dark_mode,
            );
        }
    }

    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            &rgba,
            raster.width,
            raster.height,
            image::ExtendedColorType::Rgba8,
        )
        .ok()?;
    Some(png)
}

/// Composites a subtle contrasting alpha-dilated halo behind monochrome themed
/// (`currentColor`) marks so they remain borderless on matching card surfaces
/// while staying legible on mismatched-polarity lock-screen wallpapers or glass.
fn apply_monochrome_contrast_halo(rgba: &mut [u8], width: usize, height: usize, dark_mode: bool) {
    if width == 0 || height == 0 || rgba.len() < width * height * 4 {
        return;
    }
    let radius = ((width.min(height) as f32) / 48.0).round().clamp(1.0, 4.0) as i32;
    let max_dist = radius as f32 + 0.5;
    let (halo_rgb, halo_strength): ([f32; 3], f32) = if dark_mode {
        ([0.0, 0.0, 0.0], 0.55)
    } else {
        ([255.0, 255.0, 255.0], 0.80)
    };

    let mut offsets: Vec<(i32, i32, f32)> = Vec::new();
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            if dx == 0 && dy == 0 {
                continue;
            }
            let dist = ((dx * dx + dy * dy) as f32).sqrt();
            if dist <= max_dist {
                let falloff = (1.0 - (dist / (max_dist + 0.5))).clamp(0.15, 1.0);
                offsets.push((dx, dy, falloff));
            }
        }
    }

    let src = rgba.to_vec();
    let w_i32 = width as i32;
    let h_i32 = height as i32;
    for y in 0..height {
        let yi = y as i32;
        for x in 0..width {
            let idx = (y * width + x) * 4;
            let fg_a = src[idx + 3] as f32 / 255.0;
            if fg_a >= 0.995 {
                continue;
            }
            let xi = x as i32;
            let mut max_neighbor = 0.0f32;
            for &(dx, dy, weight) in &offsets {
                let nx = xi + dx;
                let ny = yi + dy;
                if nx < 0 || nx >= w_i32 || ny < 0 || ny >= h_i32 {
                    continue;
                }
                let na = src[(ny as usize * width + nx as usize) * 4 + 3] as f32 / 255.0;
                let weighted = na * weight;
                if weighted > max_neighbor {
                    max_neighbor = weighted;
                }
            }
            let bg_a = (max_neighbor * halo_strength).clamp(0.0, 1.0);
            if bg_a <= 0.002 {
                continue;
            }
            let out_a = fg_a + bg_a * (1.0 - fg_a);
            if out_a <= 0.001 {
                continue;
            }
            for c in 0..3 {
                let fg_c = src[idx + c] as f32;
                let out_c = (fg_c * fg_a + halo_rgb[c] * bg_a * (1.0 - fg_a)) / out_a;
                rgba[idx + c] = out_c.round().clamp(0.0, 255.0) as u8;
            }
            rgba[idx + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

// -----------------------------------------------------------------------------
// Cross-thread queues between Android host callbacks and the Rust engine loop
// -----------------------------------------------------------------------------

/// A quick permission action dispatched from an Android Live Update notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveActivityPermissionAction {
    pub session_id: String,
    pub request_id: String,
    pub provider_option_id: Option<String>,
    pub approve: bool,
}

static OPEN_SESSION_QUEUE: OnceLock<Mutex<VecDeque<Option<String>>>> = OnceLock::new();
static PERMISSION_ACTION_QUEUE: OnceLock<Mutex<VecDeque<LiveActivityPermissionAction>>> =
    OnceLock::new();
static DISMISSED_KEYS_QUEUE: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();
static SYSTEM_STATUS: OnceLock<Mutex<LiveUpdatesSystemStatus>> = OnceLock::new();
static SYSTEM_STATUS_REVISION: AtomicU64 = AtomicU64::new(1);

/// Queues a request from Android to open the target session (or active session when empty).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn push_open_session(session_id: Option<&str>) {
    let normalized = session_id
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let slot = OPEN_SESSION_QUEUE.get_or_init(|| Mutex::new(VecDeque::new()));
    let mut guard = slot.lock().unwrap_or_else(|error| error.into_inner());
    while guard.len() >= MAX_PENDING_ACTIONS {
        guard.pop_front();
    }
    guard.push_back(normalized);
}

/// Drains pending session-open requests triggered by tapping a Live Update notification.
pub fn take_open_sessions() -> Vec<Option<String>> {
    let Some(slot) = OPEN_SESSION_QUEUE.get() else {
        return Vec::new();
    };
    let mut guard = slot.lock().unwrap_or_else(|error| error.into_inner());
    guard.drain(..).collect()
}

/// Queues an Approve / Deny action triggered from an Android Live Update notification.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn push_permission_action(
    session_id: &str,
    request_id: &str,
    provider_option_id: Option<&str>,
    approve: bool,
) {
    let session_id = session_id.trim();
    let request_id = request_id.trim();
    if session_id.is_empty() || request_id.is_empty() {
        return;
    }
    let provider_option_id = provider_option_id
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let slot = PERMISSION_ACTION_QUEUE.get_or_init(|| Mutex::new(VecDeque::new()));
    let mut guard = slot.lock().unwrap_or_else(|error| error.into_inner());
    while guard.len() >= MAX_PENDING_ACTIONS {
        guard.pop_front();
    }
    guard.push_back(LiveActivityPermissionAction {
        session_id: session_id.to_owned(),
        request_id: request_id.to_owned(),
        provider_option_id,
        approve,
    });
}

/// Drains pending quick-approval actions from Android notifications.
pub fn take_permission_actions() -> Vec<LiveActivityPermissionAction> {
    let Some(slot) = PERMISSION_ACTION_QUEUE.get() else {
        return Vec::new();
    };
    let mut guard = slot.lock().unwrap_or_else(|error| error.into_inner());
    guard.drain(..).collect()
}

/// Records that the user swiped away or tapped "Got it" on a Live Update card.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn push_dismissed(lead_key: &str) {
    let key = lead_key.trim();
    if key.is_empty() {
        return;
    }
    let slot = DISMISSED_KEYS_QUEUE.get_or_init(|| Mutex::new(VecDeque::new()));
    let mut guard = slot.lock().unwrap_or_else(|error| error.into_inner());
    while guard.len() >= MAX_PENDING_ACTIONS {
        guard.pop_front();
    }
    guard.push_back(key.to_owned());
}

/// Drains user-dismissed card keys.
pub fn take_dismissed() -> Vec<String> {
    let Some(slot) = DISMISSED_KEYS_QUEUE.get() else {
        return Vec::new();
    };
    let mut guard = slot.lock().unwrap_or_else(|error| error.into_inner());
    guard.drain(..).collect()
}

/// Updates the cached Android system capability/permission status from JSON.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn update_system_status_json(raw_json: &str) {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(raw_json) else {
        return;
    };
    let next = LiveUpdatesSystemStatus {
        sdk_int: value
            .get("sdkInt")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0) as u32,
        supports_promoted: value
            .get("supportsPromoted")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        notifications_granted: value
            .get("notificationsGranted")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true),
        promoted_granted: value
            .get("promotedGranted")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        battery_unrestricted: value
            .get("batteryUnrestricted")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true),
        oem_brand: value
            .get("oemBrand")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("standard")
            .to_owned(),
        rom_badge: value
            .get("romBadge")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_owned(),
    };
    let slot = SYSTEM_STATUS.get_or_init(|| Mutex::new(LiveUpdatesSystemStatus::default()));
    let mut guard = slot.lock().unwrap_or_else(|error| error.into_inner());
    if *guard != next {
        *guard = next;
        SYSTEM_STATUS_REVISION.fetch_add(1, Ordering::Relaxed);
    }
}

/// Returns the latest cached Android Live Updates system capability snapshot.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn system_status() -> LiveUpdatesSystemStatus {
    SYSTEM_STATUS
        .get()
        .map(|slot| {
            slot.lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone()
        })
        .unwrap_or_default()
}

/// Monotonic revision bumped whenever [`system_status`] changes.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn system_status_revision() -> u64 {
    SYSTEM_STATUS_REVISION.load(Ordering::Relaxed)
}

/// Pushes a serialized [`LiveActivitySnapshot`] to the Android host over JNI.
/// No-op on non-Android targets.
pub fn push_snapshot(snapshot: &LiveActivitySnapshot) {
    #[cfg(target_os = "android")]
    {
        if let Ok(json) = serde_json::to_string(snapshot) {
            android_jni::update_live_activity(&json);
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = snapshot;
    }
}

/// Builds a rich `nsh_core::notifications::Notification` from an
/// [`AgentNotificationPayload`] for iOS and other platforms using NSH's native
/// notification center.
///
/// Attaches quick Allow / Deny action buttons for unambiguous pending
/// approvals and a rasterized Bot 3D avatar or Agent brand icon thumbnail when
/// available.
pub fn build_nsh_notification(
    payload: &AgentNotificationPayload,
    dark_mode: bool,
) -> nsh_core::notifications::Notification {
    let mut notification = nsh_core::notifications::Notification::new(
        payload.notification_id.clone(),
        payload.title.clone(),
        payload.body.clone(),
    );

    if let Some(approval) = &payload.approval
        && !approval.is_question
    {
        if approval.allow_once_available {
            let label = approval
                .allow_label
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    localized_notification_action_label(
                        &payload.locale,
                        "Allow once",
                        "允许一次",
                        "允許一次",
                    )
                });
            notification = notification.action(NSH_NOTIFICATION_ACTION_ALLOW, label);
        }
        if approval.deny_available {
            let label = approval
                .deny_label
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    localized_notification_action_label(&payload.locale, "Deny", "拒绝", "拒絕")
                });
            notification = notification.action(NSH_NOTIFICATION_ACTION_DENY, label);
        }
    }

    let icon_png = if payload.is_bot {
        render_bot_avatar_png(
            payload.bot_id.as_deref().unwrap_or(""),
            &payload.bot_expression,
            0,
            NSH_NOTIFICATION_ICON_PX,
            false,
            dark_mode,
        )
    } else {
        render_agent_icon_png(
            &payload.agent_id,
            &payload.agent_name,
            NSH_NOTIFICATION_ICON_PX,
            false,
            dark_mode,
        )
    };
    if let Some(png) = icon_png
        && !png.is_empty()
    {
        let encoded = base64::engine::general_purpose::STANDARD.encode(png);
        notification = notification.icon(format!("data:image/png;base64,{encoded}"));
    }

    notification
}

fn localized_notification_action_label<'a>(
    locale: &str,
    en: &'a str,
    zh_cn: &'a str,
    zh_tw: &'a str,
) -> &'a str {
    let lower = locale.trim().to_ascii_lowercase();
    if !lower.starts_with("zh") {
        return en;
    }
    if lower.contains("hant")
        || lower.contains("-tw")
        || lower.contains("_tw")
        || lower.contains("-hk")
        || lower.contains("_hk")
        || lower.contains("-mo")
        || lower.contains("_mo")
    {
        zh_tw
    } else {
        zh_cn
    }
}

/// Dispatches a rich native Android Agent/Bot notification over JNI.
///
/// Returns `true` when Android handled the notification directly; callers on
/// other platforms (or before JNI attach) fall back to `nsh_core::notifications`.
pub fn push_agent_notification(payload: &AgentNotificationPayload) -> bool {
    #[cfg(target_os = "android")]
    {
        if let Ok(json) = serde_json::to_string(payload) {
            return android_jni::show_agent_notification(&json);
        }
        false
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = payload;
        false
    }
}

/// Cancels any posted regular Android notifications belonging to `session_id`.
pub fn cancel_session_notifications(session_id: &str) {
    #[cfg(target_os = "android")]
    {
        let trimmed = session_id.trim();
        if !trimmed.is_empty() {
            android_jni::cancel_agent_notifications_for_session(trimmed);
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = session_id;
    }
}

#[cfg(target_os = "android")]
pub mod android_jni {
    use std::sync::{Mutex, OnceLock};

    use jni::{
        JavaVM, jni_sig, jni_str,
        objects::{Global, JClass, JValue},
    };

    struct JniHandle {
        vm: JavaVM,
        native_host_class: Global<JClass<'static>>,
    }

    static JNI_HANDLE: OnceLock<Mutex<Option<JniHandle>>> = OnceLock::new();

    fn slot() -> &'static Mutex<Option<JniHandle>> {
        JNI_HANDLE.get_or_init(|| Mutex::new(None))
    }

    pub fn attach(vm: JavaVM, native_host_class: Global<JClass<'static>>) {
        *slot().lock().unwrap_or_else(|error| error.into_inner()) = Some(JniHandle {
            vm,
            native_host_class,
        });
    }

    pub fn update_live_activity(payload_json: &str) {
        let guard = slot().lock().unwrap_or_else(|error| error.into_inner());
        let Some(handle) = guard.as_ref() else {
            return;
        };
        let result: jni::errors::Result<()> = handle.vm.attach_current_thread(|env| {
            let j_payload = env.new_string(payload_json)?;
            env.call_static_method(
                &handle.native_host_class,
                jni_str!("updateLiveActivity"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&j_payload)],
            )?;
            Ok(())
        });
        if let Err(err) = result {
            log::debug!("JNI updateLiveActivity skipped: {err}");
        }
    }

    pub fn show_agent_notification(payload_json: &str) -> bool {
        let guard = slot().lock().unwrap_or_else(|error| error.into_inner());
        let Some(handle) = guard.as_ref() else {
            return false;
        };
        let result: jni::errors::Result<()> = handle.vm.attach_current_thread(|env| {
            let j_payload = env.new_string(payload_json)?;
            env.call_static_method(
                &handle.native_host_class,
                jni_str!("showAgentNotification"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&j_payload)],
            )?;
            Ok(())
        });
        match result {
            Ok(()) => true,
            Err(err) => {
                log::debug!("JNI showAgentNotification skipped: {err}");
                false
            }
        }
    }

    pub fn cancel_agent_notifications_for_session(session_id: &str) {
        let guard = slot().lock().unwrap_or_else(|error| error.into_inner());
        let Some(handle) = guard.as_ref() else {
            return;
        };
        let result: jni::errors::Result<()> = handle.vm.attach_current_thread(|env| {
            let j_sid = env.new_string(session_id)?;
            env.call_static_method(
                &handle.native_host_class,
                jni_str!("cancelAgentNotificationsForSession"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&j_sid)],
            )?;
            Ok(())
        });
        if let Err(err) = result {
            log::debug!("JNI cancelAgentNotificationsForSession skipped: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::BotAvatarColor;
    use vibex_mobile_ui::screens::session::{PermissionOption, PlanStepView};

    fn sample_session(
        id: &str,
        title: &str,
        agent_id: &str,
        state: SessionState,
    ) -> LiveActivitySessionInput {
        LiveActivitySessionInput {
            id: id.to_owned(),
            title: title.to_owned(),
            agent_id: agent_id.to_owned(),
            agent_name: agent_id.to_owned(),
            project_name: "vibex".to_owned(),
            bot_id: None,
            bot_name: None,
            bot_avatar_revision: 0,
            bot_expression: None,
            summary_detail: None,
            state,
            updated_at_ms: 100_000,
            pending_request_id: None,
            pending_is_question: false,
            pending: None,
            question: None,
            plan: None,
            background_task_count: 0,
            background_task_detail: None,
            suppress_terminal_card: false,
        }
    }

    fn base_input(now_ms: i64) -> LiveActivityInput {
        LiveActivityInput {
            now_ms,
            enabled: true,
            lock_screen_details: true,
            notify_completed: true,
            notify_failed: true,
            in_foreground: false,
            locale: "zh-CN".to_owned(),
            host_name: "dev".to_owned(),
            active_session_id: Some("s1".to_owned()),
            sessions: Vec::new(),
            active_pending: None,
            active_question: None,
            active_plan: None,
        }
    }

    #[test]
    fn formats_agent_display_names_consistently() {
        assert_eq!(
            format_agent_display_name("antigravity", "antigravity"),
            "Antigravity"
        );
        assert_eq!(
            format_agent_display_name("deepseek-harness", "deepseek-harness"),
            "DeepSeek"
        );
        assert_eq!(
            format_agent_display_name("claude-code~work", ""),
            "Claude Code"
        );
        assert_eq!(format_agent_display_name("codex", "codex"), "Codex");
        assert_eq!(format_agent_display_name("opencode", ""), "OpenCode");
        assert_eq!(
            format_agent_display_name("custom_runner", ""),
            "Custom Runner"
        );
        assert_eq!(format_agent_display_name("my-bot", "AlphaBot"), "AlphaBot");
    }

    #[test]
    fn prioritizes_waiting_over_running_and_collects_up_to_three_distinct_participants() {
        let mut tracker = LiveActivityTracker::default();

        // 1. Session starts running at t=105_000 (server updated_at_ms=100_000).
        let mut input = base_input(105_000);
        input.sessions = vec![sample_session(
            "s1",
            "Refactor parser",
            "claude",
            SessionState::Running,
        )];
        let snap1 = tracker.evaluate(&input);
        assert_eq!(snap1.phase, "running");
        assert_eq!(snap1.started_at_ms, 100_000);
        assert_eq!(snap1.lead_title, "Refactor parser");
        assert_eq!(snap1.lead_agent_name, "Claude Code");
        assert_eq!(snap1.running_count, 1);
        assert!(!snap1.is_heterogeneous);
        assert_eq!(snap1.participants.len(), 1);
        assert_eq!(snap1.participants[0].kind, "agent");
        assert_eq!(snap1.participants[0].name, "Claude Code");

        // 2. Four distinct agents active concurrently -> participants deduplicated & capped at 3, waiting lead first.
        let mut input2 = base_input(220_000);
        input2.sessions = vec![
            sample_session("s1", "Refactor parser", "claude", SessionState::Running),
            sample_session("s2", "Run migration", "codex", SessionState::Waiting),
            sample_session("s3", "Fix layout", "antigravity", SessionState::Running),
            sample_session("s4", "Check docs", "gemini", SessionState::Running),
        ];
        let snap2 = tracker.evaluate(&input2);
        assert_eq!(snap2.phase, "waiting");
        assert_eq!(snap2.lead_session_id.as_deref(), Some("s2"));
        assert_eq!(snap2.waiting_count, 1);
        assert_eq!(snap2.running_count, 3);
        assert_eq!(snap2.total_active_count, 4);
        assert!(snap2.is_heterogeneous);
        assert_eq!(snap2.participants.len(), 3);
        assert_eq!(snap2.participants[0].id, "codex");
        assert_eq!(snap2.active_items.len(), 4);

        // 3. s2 finishes, s1 still running -> s1 keeps original started_at_ms = 100_000.
        let mut input3 = base_input(240_000);
        input3.sessions = vec![
            sample_session("s1", "Refactor parser", "claude", SessionState::Running),
            sample_session("s2", "Run migration", "codex", SessionState::Idle),
        ];
        let snap3 = tracker.evaluate(&input3);
        assert_eq!(snap3.phase, "running");
        assert_eq!(snap3.lead_session_id.as_deref(), Some("s1"));
        assert_eq!(snap3.started_at_ms, 100_000);
    }

    #[test]
    fn bot_sessions_surface_bot_identity_and_3d_expression_phases() {
        let mut tracker = LiveActivityTracker::default();
        let mut bot_session =
            sample_session("s_bot", "Daily Digest", "claude", SessionState::Running);
        bot_session.bot_id = Some("bot_alpha".to_owned());
        bot_session.bot_name = Some("Nova".to_owned());
        bot_session.bot_avatar_revision = 7;
        bot_session.bot_expression = Some(BotExpressionState::Working);

        let mut running = base_input(200_000);
        running.active_session_id = Some("other".to_owned());
        running.sessions = vec![bot_session.clone()];
        let snap_run = tracker.evaluate(&running);
        assert!(snap_run.lead_is_bot);
        assert_eq!(snap_run.lead_bot_id.as_deref(), Some("bot_alpha"));
        assert_eq!(snap_run.lead_agent_name, "Nova");
        assert_eq!(snap_run.lead_bot_expression.as_deref(), Some("working"));
        assert_eq!(snap_run.participants.len(), 1);
        assert_eq!(snap_run.participants[0].kind, "bot");
        assert_eq!(snap_run.participants[0].id, "bot_alpha");
        assert_eq!(snap_run.participants[0].avatar_revision, 7);

        // Transition to Idle -> completed card celebrates with 3D celebration expression.
        bot_session.state = SessionState::Idle;
        bot_session.summary_detail = Some("Updated 3 release items".to_owned());
        let mut done = base_input(265_000);
        done.active_session_id = Some("other".to_owned());
        done.sessions = vec![bot_session];
        let snap_done = tracker.evaluate(&done);
        assert_eq!(snap_done.phase, "completed");
        assert!(snap_done.lead_is_bot);
        assert_eq!(
            snap_done.lead_bot_expression.as_deref(),
            Some("celebration")
        );
        assert_eq!(snap_done.lead_detail, "Updated 3 release items");
    }

    #[test]
    fn transitions_to_completed_window_in_background_and_respects_dismissal() {
        let mut tracker = LiveActivityTracker::default();

        let mut running = base_input(200_000);
        running.sessions = vec![sample_session(
            "s1",
            "Build APK",
            "antigravity",
            SessionState::Running,
        )];
        running.active_plan = Some(PlanView {
            title: "Plan".to_owned(),
            steps: vec![
                PlanStepView {
                    title: "Step A".to_owned(),
                    state: PlanStepState::Completed,
                },
                PlanStepView {
                    title: "Step B".to_owned(),
                    state: PlanStepState::Running,
                },
            ],
            completed: 1,
            current: 1,
        });
        let s_run = tracker.evaluate(&running);
        assert_eq!(s_run.phase, "running");
        assert_eq!(s_run.plan.as_ref().map(|p| (p.done, p.total)), Some((1, 2)));

        // Transitions to idle while backgrounded -> enters 2-minute completed window.
        let mut done = base_input(250_000);
        done.sessions = vec![sample_session(
            "s1",
            "Build APK",
            "antigravity",
            SessionState::Idle,
        )];
        let s_done = tracker.evaluate(&done);
        assert_eq!(s_done.phase, "completed");
        assert_eq!(s_done.ended_at_ms, 250_000);
        assert_eq!(s_done.expires_at_ms, 250_000 + COMPLETED_WINDOW_MS);

        // User dismisses card -> immediately becomes idle and does not come back.
        tracker.dismiss(&s_done.lead_key);
        let s_after_dismiss = tracker.evaluate(&base_input(260_000));
        assert_eq!(s_after_dismiss.phase, "idle");
    }

    #[test]
    fn suppresses_completed_card_when_user_watches_session_in_foreground() {
        let mut tracker = LiveActivityTracker::default();
        let mut running = base_input(200_000);
        running.in_foreground = true;
        running.sessions = vec![sample_session(
            "s1",
            "Watch live",
            "claude",
            SessionState::Running,
        )];
        assert_eq!(tracker.evaluate(&running).phase, "running");

        let mut done = base_input(230_000);
        done.in_foreground = true;
        done.sessions = vec![sample_session(
            "s1",
            "Watch live",
            "claude",
            SessionState::Idle,
        )];
        assert_eq!(tracker.evaluate(&done).phase, "idle");
    }

    #[test]
    fn exposes_allow_once_only_when_unambiguous() {
        let mut tracker = LiveActivityTracker::default();
        let mut input = base_input(300_000);
        input.sessions = vec![sample_session(
            "s1",
            "Edit file",
            "claude",
            SessionState::Waiting,
        )];
        input.active_pending = Some(PendingPermission {
            request_id: "req_1".to_owned(),
            title: "Run cargo test".to_owned(),
            details: vec!["command: cargo test".to_owned()],
            options: vec![
                PermissionOption {
                    id: "allow".to_owned(),
                    label: "Allow once".to_owned(),
                    choice: PermissionChoice::Allow,
                    provider_id: Some("opt_allow".to_owned()),
                },
                PermissionOption {
                    id: "deny".to_owned(),
                    label: "Deny".to_owned(),
                    choice: PermissionChoice::Deny,
                    provider_id: Some("opt_deny".to_owned()),
                },
            ],
        });
        let snap = tracker.evaluate(&input);
        let approval = snap.approval.expect("approval payload");
        assert!(approval.allow_once_available);
        assert_eq!(approval.allow_provider_id.as_deref(), Some("opt_allow"));
        assert!(approval.deny_available);
        assert_eq!(approval.deny_provider_id.as_deref(), Some("opt_deny"));

        // Two distinct Allow options -> withhold quick Allow once so user chooses in app.
        input
            .active_pending
            .as_mut()
            .unwrap()
            .options
            .push(PermissionOption {
                id: "allow2".to_owned(),
                label: "Allow edit".to_owned(),
                choice: PermissionChoice::Allow,
                provider_id: Some("opt_allow_2".to_owned()),
            });
        let snap2 = tracker.evaluate(&input);
        let approval2 = snap2.approval.expect("approval payload");
        assert!(!approval2.allow_once_available);
        assert!(approval2.deny_available);
    }

    #[test]
    fn disabled_setting_returns_idle() {
        let mut tracker = LiveActivityTracker::default();
        let mut input = base_input(400_000);
        input.enabled = false;
        input.sessions = vec![sample_session(
            "s1",
            "Work",
            "claude",
            SessionState::Running,
        )];
        let snap = tracker.evaluate(&input);
        assert_eq!(snap.phase, "idle");
        assert!(!snap.enabled);
    }

    #[test]
    fn rasterizes_agent_icons_and_bot_3d_avatars_to_valid_png() {
        if let Some(colored) = render_agent_icon_png("antigravity", "Antigravity", 72, false, true)
        {
            assert!(colored.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
        }
        if let Some(mono) = render_agent_icon_png("antigravity", "Antigravity", 48, true, true) {
            assert!(mono.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
        }

        register_bot_avatar(
            "bot_test_3d",
            BotAvatar {
                tile_color: BotAvatarColor::Teal,
                ..BotAvatar::default()
            },
        );
        let working_3d = render_bot_avatar_png("bot_test_3d", "working", 0, 128, false, true);
        let needs_you_3d = render_bot_avatar_png("bot_test_3d", "needs_you", 0, 128, false, true);
        let celebration_3d =
            render_bot_avatar_png("bot_test_3d", "celebration", 0, 128, false, true);
        if let (Some(w), Some(n), Some(c)) = (working_3d, needs_you_3d, celebration_3d) {
            assert!(w.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
            assert!(n.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
            assert!(c.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
            assert_ne!(w, n, "working and needs_you static poses should differ");
            assert_ne!(w, c, "working and celebration static poses should differ");
        }
        for expr in [
            "working",
            "needs_you",
            "waiting",
            "celebration",
            "paused",
            "idle",
        ] {
            if let Some(bot_mono) = render_bot_avatar_png("bot_test_3d", expr, 0, 64, true, true) {
                assert!(
                    bot_mono.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]),
                    "mono cutout PNG for {expr} should be valid"
                );
            }
        }
    }

    #[test]
    fn elapsed_only_change_detects_stale_minute_ticks_without_blocking_real_updates() {
        let mut tracker = LiveActivityTracker::default();
        let mut input = base_input(200_000);
        input.sessions = vec![
            sample_session("s1", "Session A", "antigravity", SessionState::Running),
            sample_session("s2", "Session B", "deepseek-harness", SessionState::Running),
        ];
        let snap1 = tracker.evaluate(&input);
        assert_eq!(snap1.elapsed_minutes, 1);

        // Same cached sessions 10 minutes later after OS freeze -> elapsed-only change.
        let mut stale = input.clone();
        stale.now_ms = 800_000;
        let snap_stale = tracker.evaluate(&stale);
        assert_eq!(snap_stale.elapsed_minutes, 11);
        assert!(is_elapsed_only_change(&snap1, &snap_stale));

        // Identical snapshot is not a change.
        assert!(!is_elapsed_only_change(&snap1, &snap1));

        // Real desktop update (s1 finished -> only s2 running) is NOT elapsed-only.
        let mut fresh = stale.clone();
        fresh.sessions = vec![
            sample_session("s1", "Session A", "antigravity", SessionState::Idle),
            sample_session("s2", "Session B", "deepseek-harness", SessionState::Running),
        ];
        let snap_fresh = tracker.evaluate(&fresh);
        assert!(!is_elapsed_only_change(&snap1, &snap_fresh));
    }

    #[test]
    fn parses_battery_unrestricted_from_system_status_json() {
        update_system_status_json(
            r#"{"sdkInt":36,"supportsPromoted":true,"notificationsGranted":true,"promotedGranted":true,"batteryUnrestricted":false,"oemBrand":"color_os","romBadge":"ColorOS 16"}"#,
        );
        let status = system_status();
        assert_eq!(status.sdk_int, 36);
        assert!(status.supports_promoted);
        assert!(status.promoted_granted);
        assert!(!status.battery_unrestricted);
        assert_eq!(status.oem_brand, "color_os");
        assert_eq!(status.rom_badge, "ColorOS 16");
    }

    #[test]
    fn projects_compact_binary_3d_bot_frames_for_capsule_canvas() {
        register_bot_avatar(
            "bot_capsule_3d",
            BotAvatar {
                tile_color: BotAvatarColor::Coral,
                ..BotAvatar::default()
            },
        );

        let f0 = project_bot_avatar_frame_bytes(
            "bot_capsule_3d",
            "working",
            0.0,
            false,
            0.0,
            0.0,
            false,
            true,
            false,
        )
        .expect("working frame 0");
        assert_eq!(f0[0], CAPSULE_BOT_FRAME_VERSION);
        assert_eq!(f0[1], CAPSULE_BOT_KIND_VOLUMETRIC);
        assert!(f0.len() > 64);

        let f1 = project_bot_avatar_frame_bytes(
            "bot_capsule_3d",
            "working",
            0.45,
            false,
            0.5,
            -0.25,
            true,
            true,
            false,
        )
        .expect("working frame 1");
        assert_ne!(f0, f1, "advancing time and gaze should project a new frame");

        // NeedsYou animates the bouncing exclamation state mark via radial-gradient slices.
        let blocked = project_bot_avatar_frame_bytes(
            "bot_capsule_3d",
            "needs_you",
            0.85,
            false,
            0.0,
            0.0,
            false,
            true,
            false,
        )
        .expect("needs_you frame");
        assert_eq!(blocked[0], CAPSULE_BOT_FRAME_VERSION);
        assert_eq!(blocked[1], CAPSULE_BOT_KIND_VOLUMETRIC);
        assert!(blocked.len() > 32);

        // Emoji bots serialize as compact kind=1 payloads carrying UTF-8 emoji text.
        register_bot_avatar(
            "bot_capsule_emoji",
            BotAvatar {
                kind: BotAvatarKind::Emoji {
                    emoji: "🤖".to_owned(),
                },
                tile_color: BotAvatarColor::Teal,
                ..BotAvatar::default()
            },
        );
        let emoji_frame = project_bot_avatar_frame_bytes(
            "bot_capsule_emoji",
            "idle",
            0.2,
            false,
            0.0,
            0.0,
            false,
            true,
            false,
        )
        .expect("emoji frame");
        assert_eq!(emoji_frame[0], CAPSULE_BOT_FRAME_VERSION);
        assert_eq!(emoji_frame[1], CAPSULE_BOT_KIND_EMOJI);
        let text_len = u16::from_le_bytes([emoji_frame[10], emoji_frame[11]]) as usize;
        assert_eq!(&emoji_frame[12..12 + text_len], "🤖".as_bytes());
    }

    #[test]
    fn tracks_capsule_bot_bindings_even_when_live_updates_disabled() {
        let mut registry = CapsuleBotRegistry::default();
        let mut bot_session = sample_session("s_cap_bot", "Nova", "claude", SessionState::Idle);
        bot_session.bot_id = Some("bot_nova_cap".to_owned());
        bot_session.bot_name = Some("Nova".to_owned());
        bot_session.bot_avatar_revision = 9;
        bot_session.bot_expression = Some(BotExpressionState::Idle);

        let mut input = base_input(500_000);
        input.enabled = false;
        input.sessions = vec![
            bot_session.clone(),
            sample_session("s_cap_agent", "Fix bug", "codex", SessionState::Running),
        ];

        // Selecting active session before catalog populates, then syncing catalog emits binding.
        assert!(registry.set_active_session("s_cap_bot").is_none());
        let pushed = registry
            .sync_from_input(&input)
            .expect("binding should emit once catalog loads")
            .expect("bot binding present");
        assert_eq!(pushed.bot_id, "bot_nova_cap");
        assert_eq!(pushed.bot_name, "Nova");
        assert_eq!(pushed.avatar_revision, 9);

        // Repeat sync with identical state is deduplicated.
        assert!(registry.sync_from_input(&input).is_none());

        // Switching to a non-Bot session or disconnecting clears the binding.
        assert!(registry.set_active_session("s_cap_agent").is_none());
        assert!(registry.set_active_session("").is_none());
    }

    #[test]
    fn background_session_exposes_per_session_approval_and_plan_progress() {
        let mut tracker = LiveActivityTracker::default();
        let mut bg = sample_session("s_bg", "Deploy server", "codex", SessionState::Waiting);
        bg.pending = Some(PendingPermission {
            request_id: "req_bg_1".to_owned(),
            title: "Run terminal command".to_owned(),
            details: vec!["cargo build --release".to_owned()],
            options: vec![
                PermissionOption {
                    id: "allow".to_owned(),
                    label: "Allow once".to_owned(),
                    choice: PermissionChoice::Allow,
                    provider_id: Some("opt_bg_allow".to_owned()),
                },
                PermissionOption {
                    id: "deny".to_owned(),
                    label: "Deny".to_owned(),
                    choice: PermissionChoice::Deny,
                    provider_id: Some("opt_bg_deny".to_owned()),
                },
            ],
        });
        bg.plan = Some(PlanView {
            title: "Deploy".to_owned(),
            steps: vec![
                PlanStepView {
                    title: "Build".to_owned(),
                    state: PlanStepState::Completed,
                },
                PlanStepView {
                    title: "Push".to_owned(),
                    state: PlanStepState::Running,
                },
            ],
            completed: 1,
            current: 1,
        });

        // User is viewing a different session (`s_other`), yet the background
        // session's approval metadata, quick actions, and plan still surface.
        let mut input = base_input(500_000);
        input.active_session_id = Some("s_other".to_owned());
        input.sessions = vec![
            sample_session("s_other", "Idle chat", "claude", SessionState::Idle),
            bg,
        ];
        let snap = tracker.evaluate(&input);
        assert_eq!(snap.phase, "waiting");
        assert_eq!(snap.lead_session_id.as_deref(), Some("s_bg"));
        assert_eq!(snap.lead_detail, "cargo build --release");
        let approval = snap.approval.expect("background approval payload");
        assert_eq!(approval.request_id, "req_bg_1");
        assert_eq!(approval.title, "Run terminal command");
        assert!(approval.allow_once_available);
        assert_eq!(approval.allow_provider_id.as_deref(), Some("opt_bg_allow"));
        assert!(approval.deny_available);
        assert_eq!(snap.plan.as_ref().map(|p| (p.done, p.total)), Some((1, 2)));
    }

    #[test]
    fn silent_bot_turn_suppresses_completed_and_failed_live_activity_cards() {
        let mut tracker = LiveActivityTracker::default();
        let mut running_bot =
            sample_session("bot_home", "仓库管家", "codex", SessionState::Running);
        running_bot.bot_id = Some("bot_1".to_owned());
        running_bot.bot_name = Some("仓库管家".to_owned());

        let mut start_input = base_input(100_000);
        start_input.active_session_id = Some("other".to_owned());
        start_input.sessions = vec![running_bot.clone()];
        let snap_running = tracker.evaluate(&start_input);
        assert_eq!(snap_running.phase, "running");

        // Transitioning to Idle with `suppress_terminal_card = true` (e.g., [[QUIET]] / vibex_bot_noop)
        // clears Live Updates instead of posting a bogus COMPLETED card.
        let mut quiet_idle = running_bot.clone();
        quiet_idle.state = SessionState::Idle;
        quiet_idle.suppress_terminal_card = true;
        let mut done_input = base_input(105_000);
        done_input.active_session_id = Some("other".to_owned());
        done_input.sessions = vec![quiet_idle];
        let snap_done = tracker.evaluate(&done_input);
        assert_eq!(snap_done.phase, "idle");
        assert_eq!(snap_done.lead_session_id, None);

        // Same for suppressed hidden-system failure transitions.
        let mut start_fail = base_input(200_000);
        start_fail.active_session_id = Some("other".to_owned());
        start_fail.sessions = vec![running_bot.clone()];
        assert_eq!(tracker.evaluate(&start_fail).phase, "running");

        let mut hidden_failed = running_bot;
        hidden_failed.state = SessionState::Failed;
        hidden_failed.updated_at_ms = 205_000;
        hidden_failed.suppress_terminal_card = true;
        let mut fail_input = base_input(205_000);
        fail_input.active_session_id = Some("other".to_owned());
        fail_input.sessions = vec![hidden_failed];
        let snap_failed = tracker.evaluate(&fail_input);
        assert_eq!(snap_failed.phase, "idle");
        assert_eq!(snap_failed.lead_session_id, None);
    }

    #[test]
    fn monochrome_themed_mark_adds_soft_contrast_halo_for_light_mode() {
        let mut rgba = vec![0u8; 16 * 16 * 4];
        // Paint a dark monochrome 4x4 square in the center (as in light mode).
        for y in 6..10 {
            for x in 6..10 {
                let idx = (y * 16 + x) * 4;
                rgba[idx] = 0x18;
                rgba[idx + 1] = 0x18;
                rgba[idx + 2] = 0x1B;
                rgba[idx + 3] = 0xFF;
            }
        }
        apply_monochrome_contrast_halo(&mut rgba, 16, 16, false);
        // Center pixel stays untouched dark ink.
        let center = (7 * 16 + 7) * 4;
        assert_eq!(&rgba[center..center + 4], &[0x18, 0x18, 0x1B, 0xFF]);
        // Adjacent neighbor gets a light contrast halo.
        let neighbor = (5 * 16 + 7) * 4;
        assert_eq!(rgba[neighbor], 255);
        assert_eq!(rgba[neighbor + 1], 255);
        assert_eq!(rgba[neighbor + 2], 255);
        assert!(rgba[neighbor + 3] > 0);
    }

    #[test]
    fn build_nsh_notification_attaches_approval_actions_and_agent_icon() {
        let payload = AgentNotificationPayload {
            notification_id: "notif:approval:1".to_owned(),
            session_id: "sess_1".to_owned(),
            kind: "approval",
            locale: "zh-CN".to_owned(),
            lock_screen_details: true,
            title: "需你批准 · Fix tests".to_owned(),
            body: "Run cargo test".to_owned(),
            expanded_body: "Run cargo test".to_owned(),
            sub_text: None,
            agent_id: "claude".to_owned(),
            agent_name: "Claude Code".to_owned(),
            is_bot: false,
            bot_id: None,
            bot_expression: String::new(),
            bot_avatar_revision: 0,
            approval: Some(LiveActivityApproval {
                session_id: "sess_1".to_owned(),
                request_id: "req_1".to_owned(),
                title: "Run cargo test".to_owned(),
                summary: String::new(),
                allow_provider_id: Some("allow_once".to_owned()),
                allow_label: None,
                allow_once_available: true,
                deny_provider_id: Some("deny".to_owned()),
                deny_label: Some("Reject".to_owned()),
                deny_available: true,
                is_question: false,
            }),
        };

        let notif = build_nsh_notification(&payload, true);
        assert_eq!(notif.id, "notif:approval:1");
        assert_eq!(notif.actions.len(), 2);
        assert_eq!(notif.actions[0].id, NSH_NOTIFICATION_ACTION_ALLOW);
        assert_eq!(notif.actions[0].label, "允许一次");
        assert_eq!(notif.actions[1].id, NSH_NOTIFICATION_ACTION_DENY);
        assert_eq!(notif.actions[1].label, "Reject");
        let icon = notif.icon.as_ref().expect("agent icon attached");
        assert!(icon.uri.starts_with("data:image/png;"));
        assert!(
            icon.data
                .as_ref()
                .is_some_and(|data| data.bytes().starts_with(b"\x89PNG\r\n\x1a\n"))
        );
    }

    #[test]
    fn build_nsh_notification_skips_actions_for_questions_and_renders_bot_icon() {
        let payload = AgentNotificationPayload {
            notification_id: "notif:bot:2".to_owned(),
            session_id: "sess_bot".to_owned(),
            kind: "input",
            locale: "en".to_owned(),
            lock_screen_details: true,
            title: "Reply needed · Helper".to_owned(),
            body: "Which branch?".to_owned(),
            expanded_body: "Which branch?".to_owned(),
            sub_text: None,
            agent_id: String::new(),
            agent_name: "Helper".to_owned(),
            is_bot: true,
            bot_id: Some("bot_helper".to_owned()),
            bot_expression: "needs_you".to_owned(),
            bot_avatar_revision: 1,
            approval: Some(LiveActivityApproval {
                session_id: "sess_bot".to_owned(),
                request_id: "q_1".to_owned(),
                title: "Which branch?".to_owned(),
                summary: String::new(),
                allow_provider_id: None,
                allow_label: None,
                allow_once_available: true,
                deny_provider_id: None,
                deny_label: None,
                deny_available: true,
                is_question: true,
            }),
        };

        let notif = build_nsh_notification(&payload, false);
        assert!(notif.actions.is_empty());
        let icon = notif.icon.as_ref().expect("bot icon attached");
        assert!(icon.uri.starts_with("data:image/png;"));
        assert!(
            icon.data
                .as_ref()
                .is_some_and(|data| data.bytes().starts_with(b"\x89PNG\r\n\x1a\n"))
        );
    }

    #[test]
    fn idle_session_with_active_background_tasks_stays_running_on_live_activity_until_finished() {
        let mut tracker = LiveActivityTracker::default();

        // 1. Main turn starts running.
        let mut input = base_input(105_000);
        input.sessions = vec![sample_session(
            "s1",
            "Refactor ACP",
            "opencode",
            SessionState::Running,
        )];
        let snap1 = tracker.evaluate(&input);
        assert_eq!(snap1.phase, "running");
        assert_eq!(snap1.running_count, 1);
        let started_anchor = snap1.started_at_ms;

        // 2. Main turn ends (`Idle`) while two background subagents continue running.
        let mut bg = sample_session("s1", "Refactor ACP", "opencode", SessionState::Idle);
        bg.background_task_count = 2;
        bg.background_task_detail = Some("2 个后台任务 · Review diff".to_owned());
        bg.plan = Some(PlanView {
            title: "Plan".to_owned(),
            steps: vec![PlanStepView {
                title: "Initial step".to_owned(),
                state: PlanStepState::Completed,
            }],
            completed: 1,
            current: 0,
        });
        let mut input2 = base_input(120_000);
        input2.sessions = vec![bg];
        let snap2 = tracker.evaluate(&input2);
        assert_eq!(snap2.phase, "running");
        assert_eq!(snap2.running_count, 1);
        assert_eq!(snap2.started_at_ms, started_anchor);
        assert_eq!(snap2.lead_detail, "2 个后台任务 · Review diff");

        // 3. Once the last background subagent completes, transition to the completed card.
        let mut done = sample_session("s1", "Refactor ACP", "opencode", SessionState::Idle);
        done.summary_detail = Some("All subagents finished".to_owned());
        let mut input3 = base_input(150_000);
        input3.sessions = vec![done];
        let snap3 = tracker.evaluate(&input3);
        assert_eq!(snap3.phase, "completed");
        assert_eq!(snap3.lead_detail, "All subagents finished");
    }

    #[test]
    fn failed_session_is_not_masked_by_background_task_count() {
        let mut tracker = LiveActivityTracker::default();
        let mut failed = sample_session("s1", "Broken run", "codex", SessionState::Failed);
        failed.background_task_count = 1;
        failed.background_task_detail = Some("后台工作：Subagent".to_owned());
        failed.summary_detail = Some("Process exited".to_owned());
        let mut input = base_input(105_000);
        input.sessions = vec![failed];

        let snap = tracker.evaluate(&input);
        assert_eq!(snap.phase, "failed");
        assert_eq!(snap.lead_detail, "Process exited");
    }
}
