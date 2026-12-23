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
    },
    TaskNotification {
        task_id: String,
        status: Option<String>,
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
            })
        }
        "task_notification" => Some(ClaudeSdkSystemMessage::TaskNotification {
            task_id: text(message, "task_id")?,
            status: text(message, "status"),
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
