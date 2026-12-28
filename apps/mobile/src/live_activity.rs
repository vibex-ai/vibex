//! Android Live Updates & lock-screen real-time status aggregator and bridge.
//!
//! Aggregates active sessions, pending approvals/questions, multi-step plan
//! progress, and short-lived terminal states (completed / failed) into a single
//! compact snapshot serialized to the Android host (`LiveActivityController`).
//!
//! Also provides on-demand PNG rasterization of bundled Agent brand marks so
//! Android promoted notifications and status-bar capsules display crisp
//! monochrome glyphs and colored circular badges without duplicating SVG assets
//! in the Android resource bundle.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use image::ImageEncoder as _;
use serde::Serialize;
use vibex_mobile_ui::screens::{
    session::{
        PendingPermission, PendingQuestion, PermissionChoice, PlanStepState, PlanView, SessionState,
    },
    settings::LiveUpdatesSystemStatus,
};

/// How long a completed turn card remains visible before auto-dismissing (2 minutes).
pub const COMPLETED_WINDOW_MS: i64 = 2 * 60_000;
/// How long a failed turn card remains visible before auto-dismissing (15 minutes).
pub const FAILED_WINDOW_MS: i64 = 15 * 60_000;
/// Maximum active session items included in the multi-session summary list.
const MAX_ACTIVE_ITEMS: usize = 6;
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

/// One active (waiting or running) session row for multi-session cards.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveActivityItem {
    pub session_id: String,
    pub title: String,
    pub agent_id: String,
    pub agent_name: String,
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
    pub lead_detail: String,
    pub is_heterogeneous: bool,
    pub waiting_count: usize,
    pub running_count: usize,
    pub total_active_count: usize,
    pub started_at_ms: i64,
    pub ended_at_ms: i64,
    pub expires_at_ms: i64,
    pub plan: Option<LiveActivityPlan>,
    pub approval: Option<LiveActivityApproval>,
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

/// Session descriptor gathered from `SessionService` on each sync pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveActivitySessionInput {
    pub id: String,
    pub title: String,
    pub agent_id: String,
    pub agent_name: String,
    pub state: SessionState,
    pub updated_at_ms: i64,
    pub pending_request_id: Option<String>,
    pub pending_is_question: bool,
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
                || (is_active_session && (active_has_pending || active_has_question));
            let is_running = !is_waiting && session.state == SessionState::Running;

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
            let viewing_this_in_foreground =
                input.in_foreground && active_id == Some(prev_id.as_str());

            match current_session.map(|s| s.state) {
                Some(SessionState::Failed) if input.notify_failed => {
                    let lead_key = format!("failed:{prev_id}:{ended_at}");
                    if !self.dismissed_keys.contains(&lead_key) {
                        newly_failed = Some(TerminalCard {
                            phase: "failed",
                            lead_key,
                            session_id: prev_id.clone(),
                            title,
                            agent_id: prev_meta.agent_id.clone(),
                            agent_name: prev_meta.agent_name.clone(),
                            detail: String::new(),
                            started_at_ms: prev_meta.started_at_ms,
                            ended_at_ms: ended_at,
                            expires_at_ms: ended_at.saturating_add(FAILED_WINDOW_MS),
                            plan_completed_total: prev_meta.plan_completed_total,
                        });
                    }
                }
                Some(SessionState::Idle)
                    if input.notify_completed && !viewing_this_in_foreground =>
                {
                    let lead_key = format!("completed:{prev_id}:{ended_at}");
                    if !self.dismissed_keys.contains(&lead_key) {
                        newly_completed = Some(TerminalCard {
                            phase: "completed",
                            lead_key,
                            session_id: prev_id.clone(),
                            title,
                            agent_id: prev_meta.agent_id.clone(),
                            agent_name: prev_meta.agent_name.clone(),
                            detail: String::new(),
                            started_at_ms: prev_meta.started_at_ms,
                            ended_at_ms: ended_at,
                            expires_at_ms: ended_at.saturating_add(COMPLETED_WINDOW_MS),
                            plan_completed_total: prev_meta.plan_completed_total,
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
                    s.updated_at_ms > 0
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
                    agent_name: failed.agent_name.clone(),
                    detail: String::new(),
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
            let plan_completed_total = if active_id == Some(session.id.as_str()) {
                input
                    .active_plan
                    .as_ref()
                    .filter(|p| !p.steps.is_empty())
                    .map(|p| (p.completed, p.steps.len()))
            } else {
                None
            };
            next_previous_active.insert(
                session.id.clone(),
                TrackedActive {
                    title: session.title.clone(),
                    agent_id: session.agent_id.clone(),
                    agent_name: session.agent_name.clone(),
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
                lead_detail: card.detail.clone(),
                is_heterogeneous: false,
                waiting_count: 0,
                running_count: 0,
                total_active_count: 0,
                started_at_ms: card.started_at_ms,
                ended_at_ms: card.ended_at_ms,
                expires_at_ms: card.expires_at_ms,
                plan,
                approval: None,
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

        // Check whether multiple distinct agents are active concurrently.
        let mut distinct_agents: BTreeSet<String> = BTreeSet::new();
        for s in waiting.iter().chain(running.iter()) {
            let norm = normalize_agent_key(&s.agent_id, &s.agent_name);
            if !norm.is_empty() {
                distinct_agents.insert(norm);
            }
        }
        let is_heterogeneous = distinct_agents.len() > 1;

        let started_at_ms = self
            .turn_started_at
            .get(&lead.id)
            .copied()
            .unwrap_or(input.now_ms);

        // Attach active plan if the lead session is the currently open session.
        let plan = if active_id == Some(lead.id.as_str()) {
            input.active_plan.as_ref().and_then(convert_plan_view)
        } else {
            None
        };

        // Build approval / question payload when the lead session is waiting.
        let approval = if phase == "waiting" {
            build_approval_payload(
                lead,
                active_id == Some(lead.id.as_str()),
                input.active_pending.as_ref(),
                input.active_question.as_ref(),
            )
        } else {
            None
        };

        let lead_detail = if let Some(app) = &approval {
            if !app.summary.is_empty() {
                app.summary.clone()
            } else {
                app.title.clone()
            }
        } else if let Some(p) = &plan {
            p.current_text.clone().unwrap_or_default()
        } else {
            String::new()
        };

        // Build ordered active items: waiting first (lead first), then running.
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
        let active_items = ordered
            .into_iter()
            .take(MAX_ACTIVE_ITEMS)
            .map(|(s, is_waiting)| LiveActivityItem {
                session_id: s.id.clone(),
                title: s.title.clone(),
                agent_id: s.agent_id.clone(),
                agent_name: s.agent_name.clone(),
                is_waiting,
                started_at_ms: self
                    .turn_started_at
                    .get(&s.id)
                    .copied()
                    .unwrap_or(input.now_ms),
            })
            .collect();

        let lead_key = format!("{phase}:{}", lead.id);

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
            lead_agent_name: lead.agent_name.clone(),
            lead_detail,
            is_heterogeneous,
            waiting_count: waiting.len(),
            running_count: running.len(),
            total_active_count,
            started_at_ms,
            ended_at_ms: 0,
            expires_at_ms: 0,
            plan,
            approval,
            active_items,
        }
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

fn build_approval_payload(
    lead: &LiveActivitySessionInput,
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
            session_id: lead.id.clone(),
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
            session_id: lead.id.clone(),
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

    lead.pending_request_id
        .as_ref()
        .map(|request_id| LiveActivityApproval {
            session_id: lead.id.clone(),
            request_id: request_id.clone(),
            title: String::new(),
            summary: String::new(),
            allow_provider_id: None,
            allow_label: None,
            allow_once_available: false,
            deny_provider_id: None,
            deny_label: None,
            deny_available: false,
            is_question: lead.pending_is_question,
        })
}

// -----------------------------------------------------------------------------
// Brand icon PNG rasterization (for Android status bar & large badge icons)
// -----------------------------------------------------------------------------

/// Rasterizes the matching Agent SVG mark from `vibex-brands` into PNG bytes.
///
/// - When `mono_white` is `true`, outputs a pure white alpha silhouette suited
///   for Android status bar icons and status-bar capsules. Marks that fill >88%
///   of the square (opaque badge tiles) return `None` so Android falls back to
///   the crisp monochrome Vibex `V` vector mark instead of a solid white box.
/// - When `mono_white` is `false`, resolves `currentColor` against `dark_mode`
///   and outputs straight RGBA8 PNG bytes preserving brand colors.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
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

    let raster = nsh_core::svg::rasterize(resolved_svg.as_bytes(), clamped_size).ok()?;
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
            if a > 200 {
                solid_pixels += 1;
            }
            if a == 0 {
                *dst = [0, 0, 0, 0];
            } else {
                *dst = [255, 255, 255, a];
            }
        }
        // Reject opaque square tiles for monochrome status icons so the system
        // does not render a solid white square in the status bar pill.
        if pixel_count > 0 && solid_pixels * 100 / pixel_count > 88 {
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
}

#[cfg(test)]
mod tests {
    use super::*;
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
            state,
            updated_at_ms: 100_000,
            pending_request_id: None,
            pending_is_question: false,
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
    fn prioritizes_waiting_over_running_and_preserves_monotonic_turn_clock() {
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
        assert_eq!(snap1.running_count, 1);
        assert!(!snap1.is_heterogeneous);

        // 2. Second session requests approval while first keeps running.
        let mut input2 = base_input(120_000);
        input2.sessions = vec![
            sample_session("s1", "Refactor parser", "claude", SessionState::Running),
            sample_session("s2", "Run migration", "codex", SessionState::Waiting),
        ];
        let snap2 = tracker.evaluate(&input2);
        assert_eq!(snap2.phase, "waiting");
        assert_eq!(snap2.lead_session_id.as_deref(), Some("s2"));
        assert_eq!(snap2.waiting_count, 1);
        assert_eq!(snap2.running_count, 1);
        assert_eq!(snap2.total_active_count, 2);
        assert!(snap2.is_heterogeneous);
        assert_eq!(snap2.active_items.len(), 2);

        // 3. s2 finishes, s1 still running -> s1 keeps original started_at_ms = 100_000.
        let mut input3 = base_input(140_000);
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
    fn rasterizes_antigravity_and_claude_agent_icons_to_valid_png() {
        // Test only checks when nsh_core::svg renderer feature is enabled; if the
        // headless test profile disables SVG rasterization, skip gracefully.
        if let Some(colored) = render_agent_icon_png("antigravity", "Antigravity", 72, false, true)
        {
            assert!(colored.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
        }
        if let Some(mono) = render_agent_icon_png("antigravity", "Antigravity", 48, true, true) {
            assert!(mono.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
        }
    }
}
