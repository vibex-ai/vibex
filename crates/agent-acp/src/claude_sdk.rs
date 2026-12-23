//! Claude Agent SDK system messages forwarded as `_claude/sdkMessage`.
//!
//! Vibex asks `claude-agent-acp` for a filtered raw stream
//! (`claude_session::CLAUDE_RAW_SDK_SYSTEM_SUBTYPES`). This module decodes
//! those messages into typed values and keeps the one piece of state they
//! drive here: which background work Claude Code still has running, so the
//! idle sweep leaves its process alone.
//!
//! Every field is optional on the way in. A message that lacks what a variant
//! needs decodes to `None` and is ignored, so an older or newer SDK that
//! reshapes a message degrades to the behaviour Vibex had without the stream.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use serde_json::Value;

/// How long background work Claude Code reported stays held after its last
/// signal. A lost `task_notification` must not keep a process alive forever;
/// any later signal for the same work (progress, an update, a fresh
/// `background_tasks_changed`) renews it.
pub(crate) const CLAUDE_BACKGROUND_TASK_MAX_HOLD: Duration = Duration::from_secs(2 * 60 * 60);

/// Extra time a `ScheduleWakeup` stays held after the moment it fires, so the
/// turn it starts can open before the sweep looks again.
pub(crate) const CLAUDE_WAKEUP_GRACE: Duration = Duration::from_secs(2 * 60);

/// Most pieces of background work tracked per attachment.
const CLAUDE_BACKGROUND_WORK_LIMIT: usize = 64;

/// Longest text kept from one SDK message field.
const CLAUDE_SDK_TEXT_LIMIT: usize = 1_024;

/// A decoded SDK system message Vibex acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ClaudeSdkSystemMessage {
    ApiRetry(ClaudeApiRetry),
    TaskStarted(ClaudeTaskReport),
    TaskProgress(ClaudeTaskReport),
    TaskUpdated {
        task_id: String,
        status: Option<String>,
        /// The patch moved the task to (`true`) or from (`false`) the
        /// background; `None` when it did not say.
        backgrounded: Option<bool>,
        description: Option<String>,
        error: Option<String>,
    },
    TaskNotification {
        task_id: String,
        status: Option<String>,
        /// The SDK's one-line account of how the task ended.
        summary: Option<String>,
    },
    BackgroundTasksChanged(Vec<ClaudeTaskReport>),
    HookStarted(ClaudeHookReport),
    HookResponse(ClaudeHookReport),
    Notification {
        text: String,
        priority: Option<String>,
    },
}

/// `api_retry`: Claude Code is waiting to retry a model request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClaudeApiRetry {
    pub attempt: Option<u32>,
    pub max_retries: Option<u32>,
    pub retry_delay_ms: Option<u64>,
    /// The error kind and HTTP status, or the wait that timed out, for display.
    pub reason: Option<String>,
}

/// One piece of background work as a task message names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClaudeTaskReport {
    pub task_id: String,
    pub description: Option<String>,
    pub task_type: Option<String>,
    /// `true`, `false`, or unknown when the message does not say.
    pub backgrounded: Option<bool>,
    /// Always-on work Claude Code does not report as the session's own.
    pub ambient: bool,
    /// The subagent type of a `local_agent` task.
    pub subagent_type: Option<String>,
    /// A one-line status for the task's row (`task_progress.summary`).
    pub summary: Option<String>,
    /// The tool the task used last (`task_progress.last_tool_name`).
    pub last_tool_name: Option<String>,
}

/// A user hook Claude Code ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClaudeHookReport {
    pub hook_id: Option<String>,
    pub hook_name: Option<String>,
    pub hook_event: Option<String>,
    pub outcome: Option<String>,
    pub exit_code: Option<i64>,
    pub stderr: Option<String>,
    pub output: Option<String>,
}

impl ClaudeHookReport {
    /// Whether the hook failed.
    ///
    /// Exit code 2 is a hook *blocking* on purpose: Claude Code feeds its
    /// reason to the model and reports it as a notice of its own, so it is not
    /// counted as a failure here. A cancelled hook did not fail either; see
    /// [`Self::cancelled`].
    pub fn failed(&self) -> bool {
        if self.exit_code == Some(2) || self.cancelled() {
            return false;
        }
        self.outcome.as_deref() == Some("error") || self.exit_code.is_some_and(|code| code != 0)
    }

    /// Whether the hook was cancelled before it finished, such as by a stop.
    pub fn cancelled(&self) -> bool {
        self.outcome.as_deref() == Some("cancelled")
    }

    /// The hook as a reader knows it: its event and, when it has one, its name.
    pub fn label(&self) -> String {
        match (self.hook_event.as_deref(), self.hook_name.as_deref()) {
            (Some(event), Some(name)) if name != event => format!("{event} hook \"{name}\""),
            (Some(event), _) => format!("{event} hook"),
            (None, Some(name)) => format!("hook \"{name}\""),
            (None, None) => "hook".to_string(),
        }
    }

    /// The first line the hook printed to explain itself, if any.
    pub fn detail(&self) -> Option<String> {
        [self.stderr.as_deref(), self.output.as_deref()]
            .into_iter()
            .flatten()
            .flat_map(str::lines)
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(|line| bounded(line, 300))
    }
}

/// Decodes one `_claude/sdkMessage` `message` object.
pub(crate) fn decode_sdk_system_message(message: &Value) -> Option<ClaudeSdkSystemMessage> {
    if message.get("type").and_then(Value::as_str) != Some("system") {
        return None;
    }
    let subtype = message.get("subtype").and_then(Value::as_str)?;
    match subtype {
        "api_retry" => Some(ClaudeSdkSystemMessage::ApiRetry(decode_api_retry(message))),
        "task_started" => task_report(message).map(ClaudeSdkSystemMessage::TaskStarted),
        "task_progress" => task_report(message).map(ClaudeSdkSystemMessage::TaskProgress),
        "task_updated" => {
            let patch = message.get("patch");
            Some(ClaudeSdkSystemMessage::TaskUpdated {
                task_id: text(message, "task_id")?,
                status: patch.and_then(|patch| text(patch, "status")),
                backgrounded: patch
                    .and_then(|patch| patch.get("is_backgrounded"))
                    .and_then(Value::as_bool),
                description: patch.and_then(|patch| text(patch, "description")),
                error: patch.and_then(|patch| text(patch, "error")),
            })
        }
        "task_notification" => Some(ClaudeSdkSystemMessage::TaskNotification {
            task_id: text(message, "task_id")?,
            status: text(message, "status"),
            summary: text(message, "summary"),
        }),
        "background_tasks_changed" => Some(ClaudeSdkSystemMessage::BackgroundTasksChanged(
            message
                .get("tasks")
                .and_then(Value::as_array)?
                .iter()
                .take(CLAUDE_BACKGROUND_WORK_LIMIT)
                .filter_map(task_report)
                .map(|mut task| {
                    task.backgrounded = Some(true);
                    task
                })
                .collect(),
        )),
        "hook_started" => Some(ClaudeSdkSystemMessage::HookStarted(hook_report(message))),
        "hook_response" => Some(ClaudeSdkSystemMessage::HookResponse(hook_report(message))),
        "notification" => Some(ClaudeSdkSystemMessage::Notification {
            text: text(message, "text")?,
            priority: text(message, "priority"),
        }),
        _ => None,
    }
}

fn decode_api_retry(message: &Value) -> ClaudeApiRetry {
    let number = |key: &str| message.get(key).and_then(Value::as_u64);
    let error = text(message, "error");
    let status = number("error_status");
    let waited = message
        .get("no_response")
        .and_then(|value| value.get("waited_ms"))
        .and_then(Value::as_u64);
    let reason = match (error, status, waited) {
        (Some(error), Some(status), _) => Some(format!("{error} (HTTP {status})")),
        (Some(error), None, _) => Some(error),
        (None, Some(status), _) => Some(format!("HTTP {status}")),
        (None, None, Some(waited)) => {
            Some(format!("no response after {}s", waited.div_ceil(1_000)))
        }
        (None, None, None) => None,
    };
    ClaudeApiRetry {
        attempt: number("attempt").and_then(|value| u32::try_from(value).ok()),
        max_retries: number("max_retries").and_then(|value| u32::try_from(value).ok()),
        retry_delay_ms: number("retry_delay_ms"),
        reason,
    }
}

fn task_report(value: &Value) -> Option<ClaudeTaskReport> {
    Some(ClaudeTaskReport {
        task_id: text(value, "task_id")?,
        description: text(value, "description"),
        task_type: text(value, "task_type"),
        backgrounded: value.get("is_backgrounded").and_then(Value::as_bool),
        ambient: value
            .get("ambient")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        subagent_type: text(value, "subagent_type"),
        summary: text(value, "summary"),
        last_tool_name: text(value, "last_tool_name"),
    })
}

fn hook_report(message: &Value) -> ClaudeHookReport {
    ClaudeHookReport {
        hook_id: text(message, "hook_id"),
        hook_name: text(message, "hook_name"),
        hook_event: text(message, "hook_event"),
        outcome: text(message, "outcome"),
        exit_code: message.get("exit_code").and_then(Value::as_i64),
        stderr: text(message, "stderr"),
        output: text(message, "output"),
    }
}

/// A status that ends a task. Claude Code reports a stopped task as `stopped`
/// or `cancelled`; both spellings of the latter are accepted.
fn task_status_is_terminal(status: &str) -> bool {
    matches!(
        status,
        "completed" | "failed" | "killed" | "stopped" | "cancelled" | "canceled"
    )
}

/// A status that says the task is still under way.
fn task_status_is_active(status: &str) -> bool {
    matches!(status, "pending" | "running" | "paused" | "in_progress")
}

fn text(value: &Value, key: &str) -> Option<String> {
    let value = value.get(key)?.as_str()?.trim();
    (!value.is_empty()).then(|| bounded(value, CLAUDE_SDK_TEXT_LIMIT))
}

fn bounded(value: &str, limit: usize) -> String {
    value.chars().take(limit).collect()
}

/// A piece of work that keeps the Claude process from being swept.
#[derive(Debug, Clone, PartialEq, Eq)]
struct HeldWork {
    /// Released at this moment unless a later signal renews it.
    until: Instant,
    /// Reported by the SDK's task lifecycle, as opposed to a scheduled wakeup.
    task: bool,
}

/// The background work Claude Code reported for one attachment.
///
/// Fed by the SDK task lifecycle (`task_*`, `background_tasks_changed`) and by
/// `ScheduleWakeup` calls. Every entry carries a deadline, so the hold is
/// bounded even when the message that would end it never arrives.
///
/// A task Claude Code runs in the foreground (`is_backgrounded: false`, such
/// as a subagent the turn waits on) is the turn's own work, not background
/// work: it is remembered so its later progress does not hold the process,
/// and is held only once an update moves it to the background.
#[derive(Debug, Default)]
pub(crate) struct ClaudeBackgroundWorkHolds {
    work: BTreeMap<String, HeldWork>,
    foreground: BTreeSet<String>,
}

impl ClaudeBackgroundWorkHolds {
    /// Applies one SDK message. Returns `true` when it changed the held work.
    pub fn apply(&mut self, message: &ClaudeSdkSystemMessage, now: Instant) -> bool {
        match message {
            ClaudeSdkSystemMessage::TaskStarted(task)
            | ClaudeSdkSystemMessage::TaskProgress(task) => {
                if task.ambient {
                    return false;
                }
                match task.backgrounded {
                    Some(false) => self.move_to_foreground(&task.task_id),
                    Some(true) => self.move_to_background(&task.task_id, now),
                    // Progress rarely restates where the task runs, so a task
                    // known to be in the foreground stays there.
                    None if self.foreground.contains(&task.task_id) => false,
                    None => self.hold_task(&task.task_id, now),
                }
            }
            ClaudeSdkSystemMessage::TaskUpdated {
                task_id,
                status,
                backgrounded,
                ..
            } => {
                let status = status.as_deref();
                if status.is_some_and(task_status_is_terminal) {
                    self.foreground.remove(task_id);
                    return self.release(task_id);
                }
                match backgrounded {
                    Some(false) => self.move_to_foreground(task_id),
                    Some(true) => self.move_to_background(task_id, now),
                    None if self.foreground.contains(task_id) => false,
                    None if status.is_some_and(task_status_is_active) => {
                        self.hold_task(task_id, now)
                    }
                    // No status, or one this build does not know: renew a
                    // task already held, never start holding a new one.
                    None => self.renew(task_id, now),
                }
            }
            ClaudeSdkSystemMessage::TaskNotification { task_id, .. } => {
                self.foreground.remove(task_id);
                self.release(task_id)
            }
            ClaudeSdkSystemMessage::BackgroundTasksChanged(tasks) => {
                // A level signal: the list replaces every task held before.
                let before = self.work.len();
                self.work.retain(|_, held| !held.task);
                for task in tasks.iter().filter(|task| !task.ambient) {
                    self.move_to_background(&task.task_id, now);
                }
                before != self.work.len() || !tasks.is_empty()
            }
            _ => false,
        }
    }

    /// Holds the process until a scheduled wakeup has fired.
    pub fn hold_wakeup(&mut self, id: &str, fires_in: Duration, now: Instant) {
        let fires_in = fires_in.min(CLAUDE_BACKGROUND_TASK_MAX_HOLD);
        self.insert(
            format!("wakeup:{id}"),
            HeldWork {
                until: now + fires_in + CLAUDE_WAKEUP_GRACE,
                task: false,
            },
        );
    }

    /// Releases a scheduled wakeup whose call failed or was cancelled.
    pub fn release_wakeup(&mut self, id: &str) -> bool {
        self.work.remove(&format!("wakeup:{id}")).is_some()
    }

    /// Whether any work still holds the process. Expired work is released here.
    pub fn holds(&mut self, now: Instant) -> bool {
        self.work.retain(|_, held| held.until > now);
        !self.work.is_empty()
    }

    /// How many background tasks Claude Code reported running.
    pub fn task_count(&self, now: Instant) -> usize {
        self.work
            .values()
            .filter(|held| held.task && held.until > now)
            .count()
    }

    pub fn clear(&mut self) {
        self.work.clear();
        self.foreground.clear();
    }

    /// The task runs in the foreground: it no longer holds the process.
    fn move_to_foreground(&mut self, task_id: &str) -> bool {
        if !self.foreground.contains(task_id)
            && self.foreground.len() >= CLAUDE_BACKGROUND_WORK_LIMIT
        {
            self.foreground.pop_first();
        }
        self.foreground.insert(task_id.to_string());
        self.release(task_id)
    }

    /// The task runs in the background: it holds the process.
    fn move_to_background(&mut self, task_id: &str, now: Instant) -> bool {
        self.foreground.remove(task_id);
        self.hold_task(task_id, now)
    }

    /// Lets go of everything but the tasks named in `keep`.
    pub fn retain_tasks<'a>(&mut self, keep: impl IntoIterator<Item = &'a str>) {
        let keep = keep.into_iter().collect::<std::collections::BTreeSet<_>>();
        self.work
            .retain(|id, held| held.task && keep.contains(id.as_str()));
    }

    fn hold_task(&mut self, task_id: &str, now: Instant) -> bool {
        self.insert(
            task_id.to_string(),
            HeldWork {
                until: now + CLAUDE_BACKGROUND_TASK_MAX_HOLD,
                task: true,
            },
        )
    }

    fn renew(&mut self, task_id: &str, now: Instant) -> bool {
        match self.work.get_mut(task_id) {
            Some(held) => {
                held.until = now + CLAUDE_BACKGROUND_TASK_MAX_HOLD;
                true
            }
            None => false,
        }
    }

    fn release(&mut self, task_id: &str) -> bool {
        self.work.remove(task_id).is_some()
    }

    fn insert(&mut self, id: String, held: HeldWork) -> bool {
        if !self.work.contains_key(&id) && self.work.len() >= CLAUDE_BACKGROUND_WORK_LIMIT {
            // Make room by dropping the entry closest to its own release.
            if let Some(oldest) = self
                .work
                .iter()
                .min_by_key(|(_, held)| held.until)
                .map(|(id, _)| id.clone())
            {
                self.work.remove(&oldest);
            }
        }
        self.work.insert(id, held).is_none()
    }
}

/// Shortest gap between two progress rows of one background task.
///
/// Every row is a durable timeline item, and a monitor or a long subagent can
/// report progress many times a minute. The newest progress is what the task
/// list shows, so a row is only written when its text changed and this much
/// time has passed since the task's last row.
pub(crate) const CLAUDE_TASK_PROGRESS_INTERVAL: Duration = Duration::from_secs(30);

/// What the background task list should show for one task now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClaudeTaskRowUpdate {
    pub task_id: String,
    pub phase: ClaudeTaskRowPhase,
    /// What kind of work it is: "Background command", "Monitor", ...
    pub label: String,
    /// The task's description, with its newest progress after a dot.
    pub summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClaudeTaskRowPhase {
    Started,
    Progress,
    Completed,
    Failed,
}

#[derive(Debug, Clone)]
struct ClaudeTaskEntry {
    description: Option<String>,
    task_type: Option<String>,
    subagent_type: Option<String>,
    /// Shown in the task list: the work runs in the background.
    shown: bool,
    progress: Option<String>,
    last_row_at: Instant,
}

impl ClaudeTaskEntry {
    fn label(&self) -> String {
        let base = match self.task_type.as_deref() {
            Some("local_bash") => "Background command",
            Some("monitor" | "monitor_mcp") => "Monitor",
            Some("local_agent") => "Background agent",
            Some("remote_agent") => "Remote agent",
            Some("local_workflow") => "Workflow",
            Some("mcp_task") => "MCP task",
            _ => "Background task",
        };
        match self.subagent_type.as_deref() {
            Some(kind) if self.task_type.as_deref() == Some("local_agent") => {
                format!("{base} · {kind}")
            }
            _ => base.to_string(),
        }
    }

    fn summary(&self, task_id: &str, extra: Option<&str>) -> String {
        let description = self.description.as_deref().unwrap_or(task_id);
        match extra.map(str::trim).filter(|extra| !extra.is_empty()) {
            Some(extra) if extra != description => {
                bounded(&format!("{description} · {extra}"), 300)
            }
            _ => bounded(description, 300),
        }
    }
}

/// The background work Claude Code reported, as the rows of a task list.
///
/// Claude Code reports every task over the SDK stream, foreground subagents
/// included. Only work that runs in the background becomes a row: a
/// foreground subagent already has its own card under the `Agent` call.
#[derive(Debug, Default)]
pub(crate) struct ClaudeBackgroundTaskBoard {
    tasks: BTreeMap<String, ClaudeTaskEntry>,
}

impl ClaudeBackgroundTaskBoard {
    /// Applies one SDK message and returns the rows it changes.
    pub fn apply(
        &mut self,
        message: &ClaudeSdkSystemMessage,
        now: Instant,
    ) -> Vec<ClaudeTaskRowUpdate> {
        match message {
            ClaudeSdkSystemMessage::TaskStarted(task) => {
                if task.ambient {
                    return Vec::new();
                }
                let shown = runs_in_background(task);
                let mut rows = self.make_room(&task.task_id);
                let entry = self.entry(&task.task_id, now);
                entry.description = task.description.clone().or(entry.description.take());
                entry.task_type = task.task_type.clone().or(entry.task_type.take());
                entry.subagent_type = task.subagent_type.clone().or(entry.subagent_type.take());
                rows.extend(self.show(&task.task_id, shown, now));
                rows
            }
            ClaudeSdkSystemMessage::TaskProgress(task) => {
                if task.ambient {
                    return Vec::new();
                }
                let progress = task.summary.clone().or_else(|| {
                    task.last_tool_name
                        .as_ref()
                        .map(|tool| format!("Running {tool}"))
                });
                let Some(entry) = self.tasks.get_mut(&task.task_id) else {
                    return Vec::new();
                };
                if task.description.is_some() {
                    entry.description = task.description.clone();
                }
                // `progress` is what the list last showed: a report held back
                // by the pacing is not shown, so a later report with the same
                // text still is.
                if !entry.shown
                    || progress.is_none()
                    || progress == entry.progress
                    || now.saturating_duration_since(entry.last_row_at)
                        < CLAUDE_TASK_PROGRESS_INTERVAL
                {
                    return Vec::new();
                }
                entry.progress = progress;
                entry.last_row_at = now;
                vec![ClaudeTaskRowUpdate {
                    task_id: task.task_id.clone(),
                    phase: ClaudeTaskRowPhase::Progress,
                    label: entry.label(),
                    summary: entry.summary(&task.task_id, entry.progress.as_deref()),
                }]
            }
            ClaudeSdkSystemMessage::TaskUpdated {
                task_id,
                status,
                backgrounded,
                description,
                error,
            } => {
                if let Some(entry) = self.tasks.get_mut(task_id)
                    && description.is_some()
                {
                    entry.description = description.clone();
                }
                match status.as_deref() {
                    Some("completed") => self.end(task_id, ClaudeTaskRowPhase::Completed, None),
                    // Every other end state the holds recognise ends the row too,
                    // so a stopped or cancelled task never stays listed as running.
                    Some(status) if task_status_is_terminal(status) => {
                        self.end(task_id, ClaudeTaskRowPhase::Failed, error.as_deref())
                    }
                    _ if *backgrounded == Some(true) && self.tasks.contains_key(task_id) => {
                        self.show(task_id, true, now)
                    }
                    _ => Vec::new(),
                }
            }
            ClaudeSdkSystemMessage::TaskNotification {
                task_id,
                status,
                summary,
            } => {
                let phase = match status.as_deref() {
                    Some(status) if status != "completed" && task_status_is_terminal(status) => {
                        ClaudeTaskRowPhase::Failed
                    }
                    _ => ClaudeTaskRowPhase::Completed,
                };
                self.end(task_id, phase, summary.as_deref())
            }
            ClaudeSdkSystemMessage::BackgroundTasksChanged(tasks) => {
                // A level signal: every listed task runs in the background now,
                // and a shown task missing from the list has ended.
                let listed = tasks
                    .iter()
                    .filter(|task| !task.ambient)
                    .map(|task| task.task_id.clone())
                    .collect::<std::collections::BTreeSet<_>>();
                let ended = self
                    .tasks
                    .iter()
                    .filter(|(id, entry)| entry.shown && !listed.contains(*id))
                    .map(|(id, _)| id.clone())
                    .collect::<Vec<_>>();
                let mut rows = Vec::new();
                for id in ended {
                    rows.extend(self.end(&id, ClaudeTaskRowPhase::Completed, None));
                }
                for task in tasks.iter().filter(|task| !task.ambient) {
                    rows.extend(self.make_room(&task.task_id));
                    let entry = self.entry(&task.task_id, now);
                    if entry.description.is_none() {
                        entry.description = task.description.clone();
                    }
                    if entry.task_type.is_none() {
                        entry.task_type = task.task_type.clone();
                    }
                    if entry.subagent_type.is_none() {
                        entry.subagent_type = task.subagent_type.clone();
                    }
                    rows.extend(self.show(&task.task_id, true, now));
                }
                rows
            }
            _ => Vec::new(),
        }
    }

    /// The tasks the list shows running.
    pub fn shown_task_ids(&self) -> impl Iterator<Item = &str> {
        self.tasks
            .iter()
            .filter(|(_, entry)| entry.shown)
            .map(|(id, _)| id.as_str())
    }

    /// How many rows the task list shows running.
    #[cfg(test)]
    pub fn running_count(&self) -> usize {
        self.tasks.values().filter(|entry| entry.shown).count()
    }

    /// Ends every listed task as stopped and forgets the rest: the session's
    /// turn or process went away, and with it whatever the list knew.
    pub fn drain_stopped(&mut self) -> Vec<ClaudeTaskRowUpdate> {
        std::mem::take(&mut self.tasks)
            .into_iter()
            .filter(|(_, entry)| entry.shown)
            .map(|(task_id, entry)| ClaudeTaskRowUpdate {
                phase: ClaudeTaskRowPhase::Failed,
                label: entry.label(),
                summary: entry.summary(&task_id, Some("stopped")),
                task_id,
            })
            .collect()
    }

    /// Makes room for `task_id` when the board is full.
    ///
    /// A task the list does not show goes first, the one that reported longest
    /// ago; only when every entry is shown does a shown one go, and its row is
    /// ended as stopped rather than left running with nothing to end it.
    fn make_room(&mut self, task_id: &str) -> Vec<ClaudeTaskRowUpdate> {
        if self.tasks.contains_key(task_id) || self.tasks.len() < CLAUDE_BACKGROUND_WORK_LIMIT {
            return Vec::new();
        }
        let Some((oldest, shown)) = self
            .tasks
            .iter()
            .min_by_key(|(_, entry)| (entry.shown, entry.last_row_at))
            .map(|(id, entry)| (id.clone(), entry.shown))
        else {
            return Vec::new();
        };
        let Some(entry) = self.tasks.remove(&oldest) else {
            return Vec::new();
        };
        if !shown {
            return Vec::new();
        }
        vec![ClaudeTaskRowUpdate {
            phase: ClaudeTaskRowPhase::Failed,
            label: entry.label(),
            summary: entry.summary(&oldest, Some("stopped")),
            task_id: oldest,
        }]
    }

    fn entry(&mut self, task_id: &str, now: Instant) -> &mut ClaudeTaskEntry {
        self.tasks
            .entry(task_id.to_string())
            .or_insert_with(|| ClaudeTaskEntry {
                description: None,
                task_type: None,
                subagent_type: None,
                shown: false,
                progress: None,
                last_row_at: now,
            })
    }

    fn show(&mut self, task_id: &str, shown: bool, now: Instant) -> Vec<ClaudeTaskRowUpdate> {
        let Some(entry) = self.tasks.get_mut(task_id) else {
            return Vec::new();
        };
        if !shown || entry.shown {
            return Vec::new();
        }
        entry.shown = true;
        entry.last_row_at = now;
        vec![ClaudeTaskRowUpdate {
            task_id: task_id.to_string(),
            phase: ClaudeTaskRowPhase::Started,
            label: entry.label(),
            summary: entry.summary(task_id, None),
        }]
    }

    fn end(
        &mut self,
        task_id: &str,
        phase: ClaudeTaskRowPhase,
        outcome: Option<&str>,
    ) -> Vec<ClaudeTaskRowUpdate> {
        let Some(entry) = self.tasks.remove(task_id) else {
            return Vec::new();
        };
        if !entry.shown {
            return Vec::new();
        }
        vec![ClaudeTaskRowUpdate {
            task_id: task_id.to_string(),
            phase,
            label: entry.label(),
            summary: entry.summary(task_id, outcome),
        }]
    }
}

/// Whether a task Claude Code started runs in the background.
///
/// The SDK says so when it knows (`is_backgrounded`). Without the flag, a
/// subagent or workflow is taken to run in the foreground, where its own card
/// shows it, and any other task (a command, a monitor) in the background,
/// since only backgrounded commands become tasks.
fn runs_in_background(task: &ClaudeTaskReport) -> bool {
    task.backgrounded.unwrap_or(!matches!(
        task.task_type.as_deref(),
        Some("local_agent" | "local_workflow")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn decode(message: Value) -> ClaudeSdkSystemMessage {
        decode_sdk_system_message(&message).expect("the message decodes")
    }

    #[test]
    fn api_retry_reads_the_sdk_field_names() {
        let ClaudeSdkSystemMessage::ApiRetry(retry) = decode(json!({
            "type": "system",
            "subtype": "api_retry",
            "attempt": 3,
            "max_retries": 10,
            "retry_delay_ms": 8_000,
            "error_status": 529,
            "error": "overloaded"
        })) else {
            panic!("an api_retry message");
        };
        assert_eq!(retry.attempt, Some(3));
        assert_eq!(retry.max_retries, Some(10));
        assert_eq!(retry.retry_delay_ms, Some(8_000));
        assert_eq!(retry.reason.as_deref(), Some("overloaded (HTTP 529)"));
    }

    #[test]
    fn api_retry_names_a_request_that_got_no_response() {
        let ClaudeSdkSystemMessage::ApiRetry(retry) = decode(json!({
            "type": "system",
            "subtype": "api_retry",
            "attempt": 1,
            "max_retries": 10,
            "retry_delay_ms": 500,
            "error_status": null,
            "no_response": { "waited_ms": 59_500, "retry_wait_ms": 500 }
        })) else {
            panic!("an api_retry message");
        };
        assert_eq!(retry.reason.as_deref(), Some("no response after 60s"));
    }

    #[test]
    fn non_system_and_unknown_messages_are_ignored() {
        assert!(decode_sdk_system_message(&json!({ "type": "assistant" })).is_none());
        assert!(
            decode_sdk_system_message(&json!({ "type": "system", "subtype": "status" })).is_none()
        );
        assert!(
            decode_sdk_system_message(&json!({ "type": "system", "subtype": "task_started" }))
                .is_none(),
            "a task message without a task id is unusable"
        );
    }

    #[test]
    fn task_lifecycle_holds_until_the_task_reports_its_end() {
        let now = Instant::now();
        let mut holds = ClaudeBackgroundWorkHolds::default();
        assert!(holds.apply(
            &decode(json!({
                "type": "system",
                "subtype": "task_started",
                "task_id": "t1",
                "description": "npm run dev",
                "task_type": "local_bash",
                "is_backgrounded": true
            })),
            now
        ));
        assert!(holds.holds(now));
        assert_eq!(holds.task_count(now), 1);
        holds.apply(
            &decode(json!({
                "type": "system",
                "subtype": "task_notification",
                "task_id": "t1",
                "status": "completed",
                "output_file": "/tmp/out",
                "summary": "done"
            })),
            now,
        );
        assert!(!holds.holds(now));
    }

    #[test]
    fn a_terminal_update_releases_and_a_running_one_renews() {
        let now = Instant::now();
        let mut holds = ClaudeBackgroundWorkHolds::default();
        let started = decode(json!({
            "type": "system", "subtype": "task_started", "task_id": "t1", "description": "d"
        }));
        holds.apply(&started, now);
        let later = now + CLAUDE_BACKGROUND_TASK_MAX_HOLD - Duration::from_secs(1);
        holds.apply(
            &decode(json!({
                "type": "system", "subtype": "task_updated", "task_id": "t1",
                "patch": { "status": "running" }
            })),
            later,
        );
        assert!(holds.holds(now + CLAUDE_BACKGROUND_TASK_MAX_HOLD));
        holds.apply(
            &decode(json!({
                "type": "system", "subtype": "task_updated", "task_id": "t1",
                "patch": { "status": "killed" }
            })),
            later,
        );
        assert!(!holds.holds(later));
    }

    #[test]
    fn every_terminal_status_releases_and_an_unknown_one_never_starts_a_hold() {
        let now = Instant::now();
        let update = |status: &str| {
            decode(json!({
                "type": "system", "subtype": "task_updated", "task_id": "t1",
                "patch": { "status": status }
            }))
        };
        for terminal in [
            "completed",
            "failed",
            "killed",
            "stopped",
            "cancelled",
            "canceled",
        ] {
            let mut holds = ClaudeBackgroundWorkHolds::default();
            holds.apply(
                &decode(json!({
                    "type": "system", "subtype": "task_started", "task_id": "t1",
                    "description": "d"
                })),
                now,
            );
            holds.apply(&update(terminal), now);
            assert!(!holds.holds(now), "{terminal} ends the task");
        }

        for active in ["pending", "running", "paused", "in_progress"] {
            let mut holds = ClaudeBackgroundWorkHolds::default();
            holds.apply(&update(active), now);
            assert!(holds.holds(now), "{active} is work under way");
        }

        let mut holds = ClaudeBackgroundWorkHolds::default();
        holds.apply(&update("something_new"), now);
        assert!(!holds.holds(now), "an unknown status starts no hold");
    }

    #[test]
    fn a_foreground_task_is_held_only_once_it_moves_to_the_background() {
        let now = Instant::now();
        let mut holds = ClaudeBackgroundWorkHolds::default();
        holds.apply(
            &decode(json!({
                "type": "system", "subtype": "task_started", "task_id": "a1",
                "description": "review", "task_type": "local_agent", "is_backgrounded": false
            })),
            now,
        );
        holds.apply(
            &decode(json!({
                "type": "system", "subtype": "task_progress", "task_id": "a1",
                "description": "review", "last_tool_name": "Read"
            })),
            now,
        );
        holds.apply(
            &decode(json!({
                "type": "system", "subtype": "task_updated", "task_id": "a1",
                "patch": { "status": "running" }
            })),
            now,
        );
        assert!(!holds.holds(now), "foreground work is the turn's own");
        assert_eq!(holds.task_count(now), 0);

        let ClaudeSdkSystemMessage::TaskUpdated { backgrounded, .. } = decode(json!({
            "type": "system", "subtype": "task_updated", "task_id": "a1",
            "patch": { "is_backgrounded": true }
        })) else {
            panic!("a task update");
        };
        assert_eq!(backgrounded, Some(true));
        holds.apply(
            &decode(json!({
                "type": "system", "subtype": "task_updated", "task_id": "a1",
                "patch": { "is_backgrounded": true }
            })),
            now,
        );
        assert_eq!(holds.task_count(now), 1, "backgrounded mid-run, it holds");

        holds.apply(
            &decode(json!({
                "type": "system", "subtype": "task_updated", "task_id": "a1",
                "patch": { "is_backgrounded": false }
            })),
            now,
        );
        assert!(
            !holds.holds(now),
            "brought back to the foreground, it releases"
        );
    }

    #[test]
    fn background_tasks_changed_replaces_the_task_list_but_keeps_wakeups() {
        let now = Instant::now();
        let mut holds = ClaudeBackgroundWorkHolds::default();
        holds.apply(
            &decode(json!({
                "type": "system", "subtype": "task_started", "task_id": "gone", "description": "d"
            })),
            now,
        );
        holds.hold_wakeup("toolu_wake", Duration::from_secs(600), now);
        holds.apply(
            &decode(json!({
                "type": "system",
                "subtype": "background_tasks_changed",
                "tasks": [
                    { "task_id": "kept", "task_type": "monitor", "description": "watch logs" },
                    { "task_id": "ambient", "task_type": "x", "description": "y", "ambient": true }
                ]
            })),
            now,
        );
        assert_eq!(holds.task_count(now), 1);
        assert!(holds.holds(now));
        holds.apply(
            &decode(json!({
                "type": "system", "subtype": "background_tasks_changed", "tasks": []
            })),
            now,
        );
        assert_eq!(holds.task_count(now), 0);
        assert!(holds.holds(now), "the wakeup still holds");
        assert!(!holds.holds(now + Duration::from_secs(600) + CLAUDE_WAKEUP_GRACE));
    }

    #[test]
    fn a_silent_task_is_released_after_the_bound() {
        let now = Instant::now();
        let mut holds = ClaudeBackgroundWorkHolds::default();
        holds.apply(
            &decode(json!({
                "type": "system", "subtype": "task_started", "task_id": "t1", "description": "d"
            })),
            now,
        );
        assert!(!holds.holds(now + CLAUDE_BACKGROUND_TASK_MAX_HOLD));
    }

    fn row_phases(rows: &[ClaudeTaskRowUpdate]) -> Vec<(String, ClaudeTaskRowPhase)> {
        rows.iter()
            .map(|row| (row.task_id.clone(), row.phase))
            .collect()
    }

    #[test]
    fn the_board_lists_background_work_and_skips_foreground_subagents() {
        let now = Instant::now();
        let mut board = ClaudeBackgroundTaskBoard::default();
        let started = board.apply(
            &decode(json!({
                "type": "system", "subtype": "task_started", "task_id": "b1",
                "description": "npm run dev", "task_type": "local_bash", "is_backgrounded": true
            })),
            now,
        );
        assert_eq!(started.len(), 1);
        assert_eq!(started[0].phase, ClaudeTaskRowPhase::Started);
        assert_eq!(started[0].label, "Background command");
        assert_eq!(started[0].summary, "npm run dev");

        let foreground = board.apply(
            &decode(json!({
                "type": "system", "subtype": "task_started", "task_id": "a1",
                "description": "Explore the protocol", "task_type": "local_agent",
                "subagent_type": "Explore"
            })),
            now,
        );
        assert!(
            foreground.is_empty(),
            "a foreground subagent has its own card"
        );

        // The user sends the subagent to the background: now it is listed.
        let moved = board.apply(
            &decode(json!({
                "type": "system", "subtype": "task_updated", "task_id": "a1",
                "patch": { "is_backgrounded": true }
            })),
            now,
        );
        assert_eq!(moved.len(), 1);
        assert_eq!(moved[0].label, "Background agent · Explore");
        assert_eq!(board.running_count(), 2);

        let ended = board.apply(
            &decode(json!({
                "type": "system", "subtype": "task_notification", "task_id": "b1",
                "status": "failed", "output_file": "/tmp/b1", "summary": "exit 1"
            })),
            now,
        );
        assert_eq!(ended[0].phase, ClaudeTaskRowPhase::Failed);
        assert_eq!(ended[0].summary, "npm run dev · exit 1");
        assert_eq!(board.running_count(), 1);
    }

    #[test]
    fn progress_rows_are_paced_and_only_written_when_the_text_changes() {
        let now = Instant::now();
        let mut board = ClaudeBackgroundTaskBoard::default();
        board.apply(
            &decode(json!({
                "type": "system", "subtype": "task_started", "task_id": "m1",
                "description": "watch logs", "task_type": "monitor", "is_backgrounded": true
            })),
            now,
        );
        let progress = |summary: &str| {
            decode(json!({
                "type": "system", "subtype": "task_progress", "task_id": "m1",
                "description": "watch logs", "summary": summary,
                "usage": { "total_tokens": 0, "tool_uses": 0, "duration_ms": 0 }
            }))
        };
        assert!(
            board.apply(&progress("3 errors"), now).is_empty(),
            "too soon"
        );
        // The report held back was never shown, so it is still news.
        let later = now + CLAUDE_TASK_PROGRESS_INTERVAL;
        let rows = board.apply(&progress("3 errors"), later);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].summary, "watch logs · 3 errors");
        let later = later + CLAUDE_TASK_PROGRESS_INTERVAL;
        assert!(
            board.apply(&progress("3 errors"), later).is_empty(),
            "the text did not change"
        );
        let rows = board.apply(&progress("4 errors"), later);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].phase, ClaudeTaskRowPhase::Progress);
        assert_eq!(rows[0].summary, "watch logs · 4 errors");
    }

    /// A task the adapter reports as stopped or cancelled leaves the list, the
    /// same statuses that release the process hold.
    #[test]
    fn a_stopped_or_cancelled_task_ends_its_row() {
        for status in ["stopped", "cancelled", "canceled", "killed", "failed"] {
            let now = Instant::now();
            let mut board = ClaudeBackgroundTaskBoard::default();
            board.apply(
                &decode(json!({
                    "type": "system", "subtype": "task_started", "task_id": "t1",
                    "description": "build", "task_type": "local_bash", "is_backgrounded": true
                })),
                now,
            );
            let rows = board.apply(
                &decode(json!({
                    "type": "system", "subtype": "task_updated", "task_id": "t1",
                    "patch": { "status": status }
                })),
                now,
            );
            assert_eq!(rows.len(), 1, "{status} ends the row");
            assert_eq!(rows[0].phase, ClaudeTaskRowPhase::Failed, "{status}");
        }
    }

    /// A full board forgets a task it does not show before one it does, and a
    /// shown task it must forget ends as stopped.
    #[test]
    fn a_full_board_forgets_unlisted_tasks_first_and_ends_a_listed_one() {
        let now = Instant::now();
        let mut board = ClaudeBackgroundTaskBoard::default();
        let start = |board: &mut ClaudeBackgroundTaskBoard, id: &str, background: bool| {
            board.apply(
                &decode(json!({
                    "type": "system", "subtype": "task_started", "task_id": id,
                    "description": id, "task_type": "local_agent",
                    "is_backgrounded": background
                })),
                now,
            )
        };
        assert_eq!(start(&mut board, "hidden", false).len(), 0);
        for index in 1..CLAUDE_BACKGROUND_WORK_LIMIT {
            assert_eq!(
                start(&mut board, &format!("shown-{index:02}"), true).len(),
                1
            );
        }
        let rows = start(&mut board, "newest", true);
        assert_eq!(
            row_phases(&rows),
            vec![("newest".to_string(), ClaudeTaskRowPhase::Started)],
            "the unlisted task made room without a row"
        );
        assert_eq!(board.running_count(), CLAUDE_BACKGROUND_WORK_LIMIT);

        let rows = start(&mut board, "one-more", true);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].phase, ClaudeTaskRowPhase::Failed);
        assert!(
            rows[0].summary.ends_with("stopped"),
            "{:?}",
            rows[0].summary
        );
        assert_eq!(
            (rows[1].task_id.as_str(), rows[1].phase),
            ("one-more", ClaudeTaskRowPhase::Started)
        );
        assert_eq!(board.running_count(), CLAUDE_BACKGROUND_WORK_LIMIT);
    }

    /// An interrupted turn keeps the hold on each task the list still shows
    /// and lets go of the rest.
    #[test]
    fn holds_can_keep_only_the_listed_tasks() {
        let now = Instant::now();
        let mut holds = ClaudeBackgroundWorkHolds::default();
        for id in ["listed", "foreground"] {
            holds.apply(
                &decode(json!({
                    "type": "system", "subtype": "task_started", "task_id": id,
                    "description": id, "task_type": "local_bash"
                })),
                now,
            );
        }
        holds.hold_wakeup("loop", Duration::from_secs(60), now);
        holds.retain_tasks(["listed"]);
        assert_eq!(holds.task_count(now), 1);
        holds.retain_tasks(std::iter::empty());
        assert!(!holds.holds(now));
    }

    #[test]
    fn the_level_signal_lists_new_tasks_and_ends_missing_ones() {
        let now = Instant::now();
        let mut board = ClaudeBackgroundTaskBoard::default();
        let rows = board.apply(
            &decode(json!({
                "type": "system", "subtype": "background_tasks_changed",
                "tasks": [
                    { "task_id": "k1", "task_type": "monitor", "description": "watch" },
                    { "task_id": "amb", "task_type": "x", "description": "y", "ambient": true }
                ]
            })),
            now,
        );
        assert_eq!(
            row_phases(&rows),
            vec![("k1".to_string(), ClaudeTaskRowPhase::Started)]
        );
        let rows = board.apply(
            &decode(json!({
                "type": "system", "subtype": "background_tasks_changed", "tasks": []
            })),
            now,
        );
        assert_eq!(
            row_phases(&rows),
            vec![("k1".to_string(), ClaudeTaskRowPhase::Completed)]
        );
        assert_eq!(board.running_count(), 0);
    }

    #[test]
    fn hook_reports_name_the_hook_and_its_failure() {
        let ClaudeSdkSystemMessage::HookResponse(hook) = decode(json!({
            "type": "system",
            "subtype": "hook_response",
            "hook_id": "h1",
            "hook_name": "lint",
            "hook_event": "PostToolUse",
            "output": "",
            "stdout": "",
            "stderr": "\n  eslint: 3 problems\nmore",
            "exit_code": 1,
            "outcome": "error"
        })) else {
            panic!("a hook response");
        };
        assert!(hook.failed());
        assert_eq!(hook.label(), "PostToolUse hook \"lint\"");
        assert_eq!(hook.detail().as_deref(), Some("eslint: 3 problems"));

        let ClaudeSdkSystemMessage::HookResponse(blocking) = decode(json!({
            "type": "system", "subtype": "hook_response", "hook_id": "h2",
            "hook_name": "Stop", "hook_event": "Stop", "output": "", "stdout": "",
            "stderr": "tests failed", "exit_code": 2, "outcome": "error"
        })) else {
            panic!("a hook response");
        };
        assert!(
            !blocking.failed(),
            "exit 2 is a deliberate block that Claude Code reports itself"
        );
        assert_eq!(blocking.label(), "Stop hook");

        let ClaudeSdkSystemMessage::HookResponse(cancelled) = decode(json!({
            "type": "system", "subtype": "hook_response", "hook_id": "h3",
            "hook_name": "lint", "hook_event": "PostToolUse", "output": "", "stdout": "",
            "stderr": "", "exit_code": 1, "outcome": "cancelled"
        })) else {
            panic!("a hook response");
        };
        assert!(cancelled.cancelled());
        assert!(!cancelled.failed(), "a cancelled hook is not a failed one");
    }
}
