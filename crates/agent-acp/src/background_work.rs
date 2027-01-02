use std::collections::BTreeMap;

use serde_json::Value;
use vibex_core::{BACKGROUND_TASK_COLLABORATION_ACTION, CollaborationPayload, ToolCallStatus};

use crate::{CanonicalAgentEvent, NormalizedAgentEvent, stable_event_correlation_id};

pub(crate) const OPENCODE_CHILD_SESSION_UPDATES: &str = "opencode/child-session-updates";
pub(crate) const OPENCODE_CHILD_UPDATE_METHOD: &str = "opencode/session/child_update";

const MAX_ACTIVE_WORK: usize = 128;
const MAX_WORK_ID_CHARS: usize = 512;
const MAX_WORK_TEXT_CHARS: usize = 256;
const DEFAULT_RUNNING_SUMMARY: &str = "Background work is running";
const STOPPED_SUMMARY: &str = "Background work stopped with its Agent attachment";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackgroundWorkPhase {
    Started,
    Progress,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BackgroundWorkUpdate {
    id: String,
    alias_id: Option<String>,
    default_label: &'static str,
    label: Option<String>,
    summary: Option<String>,
    phase: BackgroundWorkPhase,
    marks_externally_owned: bool,
}

impl BackgroundWorkUpdate {
    fn new(
        id: String,
        alias_id: Option<String>,
        default_label: &'static str,
        label: Option<&str>,
        summary: Option<&str>,
        phase: BackgroundWorkPhase,
        marks_externally_owned: bool,
    ) -> Option<Self> {
        if !is_valid_work_id(&id) {
            return None;
        }
        let alias_id = alias_id.filter(|alias| is_valid_work_id(alias) && alias != &id);
        Some(Self {
            id,
            alias_id,
            default_label,
            label: label.and_then(|value| bounded_nonempty(value, MAX_WORK_TEXT_CHARS)),
            summary: summary.and_then(|value| bounded_nonempty(value, MAX_WORK_TEXT_CHARS)),
            phase,
            marks_externally_owned,
        })
    }
}

#[derive(Debug, Clone)]
struct ActiveWorkEntry {
    label: String,
    summary: String,
    externally_owned: bool,
}

#[derive(Debug, Default)]
pub(crate) struct BackgroundWorkRegistry {
    active: BTreeMap<String, ActiveWorkEntry>,
    aliases: BTreeMap<String, String>,
}

impl BackgroundWorkRegistry {
    fn resolve_active_key(&self, id: &str, alias_id: Option<&str>) -> Option<String> {
        if self.active.contains_key(id) {
            return Some(id.to_string());
        }
        if let Some(canonical) = self.aliases.get(id)
            && self.active.contains_key(canonical)
        {
            return Some(canonical.clone());
        }
        if let Some(alias) = alias_id {
            if self.active.contains_key(alias) {
                return Some(alias.to_string());
            }
            if let Some(canonical) = self.aliases.get(alias)
                && self.active.contains_key(canonical)
            {
                return Some(canonical.clone());
            }
        }
        None
    }

    pub(crate) fn apply(
        &mut self,
        update: BackgroundWorkUpdate,
        compatibility_identity: &str,
    ) -> Option<NormalizedAgentEvent> {
        match update.phase {
            BackgroundWorkPhase::Started | BackgroundWorkPhase::Progress => {
                if let Some(canonical) =
                    self.resolve_active_key(&update.id, update.alias_id.as_deref())
                {
                    if update.id != canonical {
                        self.aliases.insert(update.id, canonical.clone());
                    }
                    if let Some(alias) = update.alias_id
                        && alias != canonical
                    {
                        self.aliases.insert(alias, canonical.clone());
                    }
                    let entry = self.active.get_mut(&canonical)?;
                    if let Some(update_label) = update.label {
                        entry.label = update_label;
                    }
                    if let Some(update_summary) = update.summary {
                        entry.summary = update_summary;
                    }
                    entry.externally_owned |= update.marks_externally_owned;
                    return Some(background_work_event(
                        compatibility_identity,
                        &canonical,
                        entry.label.clone(),
                        entry.summary.clone(),
                        ToolCallStatus::Progress,
                    ));
                }
                if self.active.len() >= MAX_ACTIVE_WORK {
                    return None;
                }
                let canonical = update.id;
                let entry = ActiveWorkEntry {
                    label: update
                        .label
                        .unwrap_or_else(|| update.default_label.to_string()),
                    summary: update
                        .summary
                        .unwrap_or_else(|| DEFAULT_RUNNING_SUMMARY.to_string()),
                    externally_owned: update.marks_externally_owned,
                };
                if let Some(alias) = update.alias_id
                    && alias != canonical
                {
                    self.aliases.insert(alias, canonical.clone());
                }
                let event = background_work_event(
                    compatibility_identity,
                    &canonical,
                    entry.label.clone(),
                    entry.summary.clone(),
                    ToolCallStatus::Started,
                );
                self.active.insert(canonical, entry);
                Some(event)
            }
            BackgroundWorkPhase::Completed | BackgroundWorkPhase::Failed => {
                let canonical = self.resolve_active_key(&update.id, update.alias_id.as_deref())?;
                let entry = self.active.remove(&canonical)?;
                self.aliases.retain(|_, target| target != &canonical);
                let status = if update.phase == BackgroundWorkPhase::Failed {
                    ToolCallStatus::Failed
                } else {
                    ToolCallStatus::Completed
                };
                Some(background_work_event(
                    compatibility_identity,
                    &canonical,
                    entry.label,
                    update.summary.unwrap_or(entry.summary),
                    status,
                ))
            }
        }
    }

    pub(crate) fn active_count(&self) -> usize {
        self.active.len()
    }

    /// Whether a tool-call-owned entry is active for `id` (and may be closed by
    /// a later `tool_call_update`).
    pub(crate) fn tool_call_is_owned(&self, id: &str) -> bool {
        let Some(key) = prefixed_work_id("tool-call:", Some(id)) else {
            return false;
        };
        self.resolve_active_key(&key, None)
            .and_then(|canonical| self.active.get(&canonical))
            .is_some_and(|entry| !entry.externally_owned)
    }

    /// Whether `id` is tracked under any active background-work entry (including
    /// entries aliased to an async-task stream).
    pub(crate) fn tracks_tool_call(&self, id: &str) -> bool {
        let Some(key) = prefixed_work_id("tool-call:", Some(id)) else {
            return false;
        };
        self.resolve_active_key(&key, None).is_some()
    }

    pub(crate) fn stop_all(&mut self, compatibility_identity: &str) -> Vec<NormalizedAgentEvent> {
        self.aliases.clear();
        std::mem::take(&mut self.active)
            .into_iter()
            .map(|(id, entry)| {
                background_work_event(
                    compatibility_identity,
                    &id,
                    entry.label,
                    STOPPED_SUMMARY.to_string(),
                    ToolCallStatus::Failed,
                )
            })
            .collect()
    }
}

pub(crate) fn opencode_child_update(
    params: &Value,
    root_session_id: &str,
) -> Option<BackgroundWorkUpdate> {
    if params.get("rootSessionId").and_then(Value::as_str) != Some(root_session_id) {
        return None;
    }
    let phase = match params.get("status").and_then(Value::as_str)? {
        "created" => BackgroundWorkPhase::Started,
        "running" => BackgroundWorkPhase::Progress,
        "completed" => BackgroundWorkPhase::Completed,
        "failed" | "interrupted" | "cancelled" | "canceled" | "error" => {
            BackgroundWorkPhase::Failed
        }
        _ => return None,
    };
    let id = prefixed_work_id(
        "opencode-child:",
        params.get("childSessionId").and_then(Value::as_str),
    )?;
    BackgroundWorkUpdate::new(
        id,
        None,
        "Subagent",
        None,
        params
            .get("title")
            .or_else(|| params.get("description"))
            .and_then(Value::as_str),
        phase,
        true,
    )
}

pub(crate) fn acp_subagent_update(update: &Value) -> Option<BackgroundWorkUpdate> {
    let state = update.get("state")?;
    let state_name = state
        .as_str()
        .or_else(|| state.get("state").and_then(Value::as_str))?;
    let phase = match state_name {
        "running" => BackgroundWorkPhase::Started,
        "idle" | "completed" => {
            let stop_reason = state
                .get("stopReason")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if matches!(
                stop_reason,
                "cancelled" | "canceled" | "failed" | "error" | "interrupted"
            ) || state.get("error").is_some_and(|error| !error.is_null())
            {
                BackgroundWorkPhase::Failed
            } else {
                BackgroundWorkPhase::Completed
            }
        }
        "failed" | "cancelled" | "canceled" | "interrupted" | "error" => {
            BackgroundWorkPhase::Failed
        }
        _ => return None,
    };
    let id = prefixed_work_id(
        "acp-subagent:",
        update.get("sessionId").and_then(Value::as_str),
    )?;
    BackgroundWorkUpdate::new(
        id,
        None,
        "Subagent",
        update.get("title").and_then(Value::as_str),
        update.get("description").and_then(Value::as_str),
        phase,
        true,
    )
}

pub(crate) fn subagent_lifecycle(update: &Value) -> Option<BackgroundWorkUpdate> {
    if update.pointer("/_meta/dsh/event").and_then(Value::as_str) != Some("subagent/lifecycle") {
        return None;
    }
    let subagent = update.pointer("/_meta/dsh/subagent")?;
    let phase = match subagent.get("state").and_then(Value::as_str)? {
        "started" => BackgroundWorkPhase::Started,
        "finished" => {
            if matches!(
                subagent.get("stopReason").and_then(Value::as_str),
                Some("failed" | "error" | "cancelled" | "canceled" | "interrupted")
            ) {
                BackgroundWorkPhase::Failed
            } else {
                BackgroundWorkPhase::Completed
            }
        }
        _ => return None,
    };
    let id = prefixed_work_id(
        "dsh-subagent:",
        subagent.get("childSessionId").and_then(Value::as_str),
    )?;
    BackgroundWorkUpdate::new(
        id,
        None,
        "Subagent",
        subagent.get("provider").and_then(Value::as_str),
        None,
        phase,
        true,
    )
}

pub(crate) fn async_task_update(update: &Value, kind: &str) -> Option<BackgroundWorkUpdate> {
    let phase = match kind {
        "async_task_spawned" => BackgroundWorkPhase::Started,
        "async_task_progress" => BackgroundWorkPhase::Progress,
        "async_task_state_update" => match update.get("state").and_then(Value::as_str)? {
            "running" | "started" => BackgroundWorkPhase::Progress,
            "completed" => BackgroundWorkPhase::Completed,
            "failed" | "stopped" | "cancelled" | "canceled" | "interrupted" | "error" => {
                BackgroundWorkPhase::Failed
            }
            _ => return None,
        },
        _ => return None,
    };
    let id = prefixed_work_id(
        "async-task:",
        update
            .get("asyncTaskId")
            .or_else(|| update.get("taskId"))
            .and_then(Value::as_str),
    )?;
    let alias_id = prefixed_work_id(
        "tool-call:",
        update.get("toolCallId").and_then(Value::as_str),
    );
    BackgroundWorkUpdate::new(
        id,
        alias_id,
        "Background task",
        update
            .get("name")
            .or_else(|| update.get("title"))
            .and_then(Value::as_str),
        update.get("description").and_then(Value::as_str),
        phase,
        true,
    )
}

pub(crate) fn tool_call_update(
    update: &Value,
    tool_call_owned: bool,
) -> Option<BackgroundWorkUpdate> {
    let raw_output_metadata = update.pointer("/rawOutput/metadata");
    let raw_output_status = raw_output_metadata
        .and_then(|meta| meta.get("status"))
        .and_then(Value::as_str);
    let is_execute = update.get("kind").and_then(Value::as_str) == Some("execute");
    let safe_title = (!is_execute)
        .then(|| update.get("title").and_then(Value::as_str))
        .flatten();

    if let Some(child_session_id) = raw_output_metadata.and_then(|meta| {
        meta.get("sessionID")
            .or_else(|| meta.get("childSessionId"))
            .or_else(|| meta.get("sessionId"))
            .and_then(Value::as_str)
    }) {
        let phase = match raw_output_status {
            Some("running") => BackgroundWorkPhase::Progress,
            Some("completed") => BackgroundWorkPhase::Completed,
            Some("failed" | "interrupted" | "cancelled" | "canceled" | "error") => {
                BackgroundWorkPhase::Failed
            }
            _ => return None,
        };
        let id = prefixed_work_id("opencode-child:", Some(child_session_id))?;
        let summary = raw_output_metadata
            .and_then(|meta| meta.get("title").or_else(|| meta.get("description")))
            .and_then(Value::as_str);
        return BackgroundWorkUpdate::new(id, None, "Subagent", safe_title, summary, phase, true);
    }

    let tool_id = prefixed_work_id(
        "tool-call:",
        update
            .get("toolCallId")
            .or_else(|| update.get("id"))
            .and_then(Value::as_str),
    )?;
    let default_label = if is_execute {
        "Background command"
    } else {
        "Background task"
    };

    if update
        .pointer("/_meta/jetbrains/air/asyncTasks/backgrounded")
        .and_then(Value::as_bool)
        == Some(true)
    {
        let phase = match update.get("status").and_then(Value::as_str) {
            Some("failed" | "cancelled" | "canceled" | "error") => BackgroundWorkPhase::Failed,
            _ if tool_call_owned => BackgroundWorkPhase::Progress,
            _ => BackgroundWorkPhase::Started,
        };
        let async_id = prefixed_work_id(
            "async-task:",
            update
                .pointer("/_meta/jetbrains/air/asyncTasks/asyncTaskId")
                .or_else(|| update.pointer("/_meta/jetbrains/air/asyncTasks/taskId"))
                .and_then(Value::as_str),
        );
        let (id, alias_id, externally_owned) = match async_id {
            Some(async_id) => (async_id, Some(tool_id), true),
            None => (tool_id, None, false),
        };
        return BackgroundWorkUpdate::new(
            id,
            alias_id,
            default_label,
            safe_title,
            None,
            phase,
            externally_owned,
        );
    }

    let explicit_background = update.get("background").and_then(Value::as_bool) == Some(true)
        || raw_output_status == Some("running");
    if !tool_call_owned && !explicit_background {
        return None;
    }

    let phase = match raw_output_status {
        Some("running") => BackgroundWorkPhase::Progress,
        Some("completed") => BackgroundWorkPhase::Completed,
        Some("failed" | "interrupted" | "cancelled" | "canceled" | "error") => {
            BackgroundWorkPhase::Failed
        }
        _ => match update.get("status").and_then(Value::as_str) {
            Some("completed") => BackgroundWorkPhase::Completed,
            Some("failed" | "cancelled" | "canceled" | "error") => BackgroundWorkPhase::Failed,
            Some("in_progress" | "running") if tool_call_owned => BackgroundWorkPhase::Progress,
            Some("in_progress" | "running" | "pending") => BackgroundWorkPhase::Started,
            _ if tool_call_owned => BackgroundWorkPhase::Progress,
            _ => BackgroundWorkPhase::Started,
        },
    };
    BackgroundWorkUpdate::new(tool_id, None, default_label, safe_title, None, phase, false)
}

fn background_work_event(
    compatibility_identity: &str,
    id: &str,
    label: String,
    summary: String,
    status: ToolCallStatus,
) -> NormalizedAgentEvent {
    NormalizedAgentEvent {
        provider_correlation_id: stable_event_correlation_id(
            compatibility_identity,
            &format!("background-work:{id}"),
            "collaboration",
            0,
        ),
        event: CanonicalAgentEvent::Collaboration(CollaborationPayload {
            action: BACKGROUND_TASK_COLLABORATION_ACTION.to_string(),
            status,
            summary,
            agent_label: Some(label),
            delegation_id: None,
            child_session_id: None,
            raw_extension: None,
        }),
    }
}

fn prefixed_work_id(prefix: &str, raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty() || raw.chars().any(char::is_control) {
        return None;
    }
    let id = format!("{prefix}{raw}");
    is_valid_work_id(&id).then_some(id)
}

fn is_valid_work_id(id: &str) -> bool {
    let id = id.trim();
    !id.is_empty() && id.chars().count() <= MAX_WORK_ID_CHARS && !id.chars().any(char::is_control)
}

fn bounded_nonempty(value: &str, limit: usize) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let bounded = value
        .chars()
        .filter(|character| !character.is_control() || character.is_whitespace())
        .take(limit)
        .collect::<String>();
    (!bounded.trim().is_empty()).then_some(bounded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const IDENTITY: &str = "test-agent@1";

    fn collaboration(event: NormalizedAgentEvent) -> CollaborationPayload {
        let CanonicalAgentEvent::Collaboration(collaboration) = event.event else {
            panic!("expected a background-work collaboration event");
        };
        assert_eq!(collaboration.action, BACKGROUND_TASK_COLLABORATION_ACTION);
        collaboration
    }

    fn status(event: NormalizedAgentEvent) -> ToolCallStatus {
        collaboration(event).status
    }

    #[test]
    fn opencode_child_updates_are_root_scoped_and_coalesce_with_subagent_tool_output() {
        let created = json!({
            "rootSessionId": "root",
            "childSessionId": "child-1",
            "status": "created",
            "title": "Explore the workspace"
        });
        assert!(opencode_child_update(&created, "other-root").is_none());
        let mut registry = BackgroundWorkRegistry::default();
        let started = registry
            .apply(opencode_child_update(&created, "root").unwrap(), IDENTITY)
            .unwrap();
        let started_correlation = started.provider_correlation_id.clone();
        assert_eq!(status(started), ToolCallStatus::Started);
        assert_eq!(registry.active_count(), 1);

        // The spawning tool call completing with `rawOutput.metadata.status == "running"`
        // coalesces into the same child entry instead of creating a duplicate row.
        let tool_running = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-1",
            "title": "Subagent",
            "status": "completed",
            "rawOutput": { "metadata": { "sessionID": "child-1", "status": "running" } }
        });
        let progress = registry
            .apply(tool_call_update(&tool_running, false).unwrap(), IDENTITY)
            .unwrap();
        assert_eq!(progress.provider_correlation_id, started_correlation);
        assert_eq!(status(progress), ToolCallStatus::Progress);
        assert_eq!(registry.active_count(), 1);

        let running = json!({
            "rootSessionId": "root",
            "childSessionId": "child-1",
            "status": "running"
        });
        assert_eq!(
            status(
                registry
                    .apply(opencode_child_update(&running, "root").unwrap(), IDENTITY)
                    .unwrap()
            ),
            ToolCallStatus::Progress
        );
        let completed = json!({
            "rootSessionId": "root",
            "childSessionId": "child-1",
            "status": "completed"
        });
        let finished = registry
            .apply(opencode_child_update(&completed, "root").unwrap(), IDENTITY)
            .unwrap();
        assert_eq!(finished.provider_correlation_id, started_correlation);
        assert_eq!(status(finished), ToolCallStatus::Completed);
        assert_eq!(registry.active_count(), 0);

        // Duplicate terminal updates or synchronous tool calls that never ran in
        // the background produce no row.
        assert!(
            registry
                .apply(opencode_child_update(&completed, "root").unwrap(), IDENTITY)
                .is_none()
        );
        let sync_child = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-2",
            "status": "completed",
            "rawOutput": { "metadata": { "sessionID": "child-sync", "status": "completed" } }
        });
        assert!(
            registry
                .apply(tool_call_update(&sync_child, false).unwrap(), IDENTITY)
                .is_none()
        );
        assert_eq!(registry.active_count(), 0);
    }

    #[test]
    fn acp_subagent_and_background_tool_updates_share_one_lifecycle() {
        let mut registry = BackgroundWorkRegistry::default();
        let start = json!({
            "sessionUpdate": "subagent_update",
            "sessionId": "child-2",
            "title": "Research",
            "state": { "state": "running" }
        });
        let started = registry
            .apply(acp_subagent_update(&start).unwrap(), IDENTITY)
            .unwrap();
        let started_payload = collaboration(started);
        assert_eq!(started_payload.status, ToolCallStatus::Started);
        assert_eq!(started_payload.agent_label.as_deref(), Some("Research"));

        let finish = json!({
            "sessionUpdate": "subagent_update",
            "sessionId": "child-2",
            "state": { "state": "idle", "stopReason": "end_turn" }
        });
        let finished = collaboration(
            registry
                .apply(acp_subagent_update(&finish).unwrap(), IDENTITY)
                .unwrap(),
        );
        assert_eq!(finished.status, ToolCallStatus::Completed);
        assert_eq!(finished.agent_label.as_deref(), Some("Research"));

        // Unknown subagent states are ignored instead of guessed.
        let unknown = json!({
            "sessionUpdate": "subagent_update",
            "sessionId": "child-unknown",
            "state": "mystery"
        });
        assert!(acp_subagent_update(&unknown).is_none());

        // Ordinary foreground subagents or heuristic `run_in_background` calls
        // do not create synthetic background-work rows.
        let foreground = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "tool-fg",
            "subagent": true,
            "status": "pending"
        });
        assert!(tool_call_update(&foreground, false).is_none());
        let run_in_bg = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "tool-cmd",
            "status": "pending",
            "rawInput": { "command": "sleep 1", "run_in_background": true }
        });
        assert!(tool_call_update(&run_in_bg, false).is_none());

        // Explicit `background: true` tool calls track start -> progress -> complete.
        let start = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "tool-1",
            "title": "Background worker",
            "background": true,
            "status": "pending"
        });
        assert_eq!(
            status(
                registry
                    .apply(tool_call_update(&start, false).unwrap(), IDENTITY)
                    .unwrap()
            ),
            ToolCallStatus::Started
        );
        assert!(registry.tool_call_is_owned("tool-1"));
        let running = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "tool-1",
            "status": "completed",
            "rawOutput": { "metadata": { "status": "running" } }
        });
        assert_eq!(
            status(
                registry
                    .apply(
                        tool_call_update(&running, registry.tool_call_is_owned("tool-1")).unwrap(),
                        IDENTITY,
                    )
                    .unwrap()
            ),
            ToolCallStatus::Progress
        );
        let complete = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "tool-1",
            "status": "completed"
        });
        assert_eq!(
            status(
                registry
                    .apply(
                        tool_call_update(&complete, registry.tool_call_is_owned("tool-1")).unwrap(),
                        IDENTITY,
                    )
                    .unwrap()
            ),
            ToolCallStatus::Completed
        );
        assert_eq!(registry.active_count(), 0);
    }

    #[test]
    fn async_task_and_adapter_metadata_coalesce_without_exposing_commands() {
        let mut registry = BackgroundWorkRegistry::default();
        let tool_start = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "tool-2",
            "kind": "execute",
            "title": "SECRET_TOKEN=1 cargo build",
            "status": "completed",
            "_meta": {
                "jetbrains": { "air": { "asyncTasks": { "backgrounded": true } } }
            }
        });
        let started = registry
            .apply(tool_call_update(&tool_start, false).unwrap(), IDENTITY)
            .unwrap();
        let started_correlation = started.provider_correlation_id.clone();
        let started_payload = collaboration(started);
        assert_eq!(started_payload.status, ToolCallStatus::Started);
        assert_eq!(
            started_payload.agent_label.as_deref(),
            Some("Background command")
        );
        assert!(!started_payload.summary.contains("SECRET_TOKEN"));
        assert!(registry.tracks_tool_call("tool-2"));

        // `async_task_spawned` aliases the existing tool-call entry so a later
        // `async_task_state_update` without `toolCallId` closes the same row.
        let spawned = json!({
            "sessionUpdate": "async_task_spawned",
            "asyncTaskId": "terminal-1",
            "name": "Build",
            "toolCallId": "tool-2"
        });
        let adopted = registry
            .apply(
                async_task_update(&spawned, "async_task_spawned").unwrap(),
                IDENTITY,
            )
            .unwrap();
        assert_eq!(adopted.provider_correlation_id, started_correlation);
        assert_eq!(status(adopted), ToolCallStatus::Progress);
        assert!(!registry.tool_call_is_owned("tool-2"));

        // A late `tool_call_update` completing the launcher does not close the
        // externally owned async task.
        let late_tool_done = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "tool-2",
            "status": "completed"
        });
        assert!(tool_call_update(&late_tool_done, registry.tool_call_is_owned("tool-2")).is_none());
        assert_eq!(registry.active_count(), 1);

        let finish = json!({
            "sessionUpdate": "async_task_state_update",
            "asyncTaskId": "terminal-1",
            "state": "completed"
        });
        let completed = registry
            .apply(
                async_task_update(&finish, "async_task_state_update").unwrap(),
                IDENTITY,
            )
            .unwrap();
        assert_eq!(completed.provider_correlation_id, started_correlation);
        assert_eq!(status(completed), ToolCallStatus::Completed);
        assert_eq!(registry.active_count(), 0);
    }

    #[test]
    fn deepseek_lifecycle_and_stopped_work_are_terminal_and_bounded() {
        let started = json!({
            "_meta": {
                "dsh": {
                    "event": "subagent/lifecycle",
                    "subagent": { "childSessionId": "child-3", "state": "started" }
                }
            }
        });
        let mut registry = BackgroundWorkRegistry::default();
        assert_eq!(
            status(
                registry
                    .apply(subagent_lifecycle(&started).unwrap(), IDENTITY)
                    .unwrap()
            ),
            ToolCallStatus::Started
        );
        let stopped = registry.stop_all(IDENTITY);
        assert_eq!(stopped.len(), 1);
        assert_eq!(
            status(stopped.into_iter().next().unwrap()),
            ToolCallStatus::Failed
        );
        assert_eq!(registry.active_count(), 0);

        let finished = json!({
            "_meta": {
                "dsh": {
                    "event": "subagent/lifecycle",
                    "subagent": {
                        "childSessionId": "child-4",
                        "state": "finished",
                        "stopReason": "failed"
                    }
                }
            }
        });
        assert_eq!(
            subagent_lifecycle(&finished).unwrap().phase,
            BackgroundWorkPhase::Failed
        );

        let empty_child = json!({
            "rootSessionId": "root",
            "childSessionId": "   ",
            "status": "created"
        });
        assert!(opencode_child_update(&empty_child, "root").is_none());

        let overlong_id = "x".repeat(MAX_WORK_ID_CHARS + 1);
        assert!(
            BackgroundWorkUpdate::new(
                overlong_id,
                None,
                "Background task",
                None,
                None,
                BackgroundWorkPhase::Started,
                false,
            )
            .is_none()
        );
    }

    #[test]
    fn registry_rejects_new_work_at_its_bound_without_dropping_active_items() {
        let mut registry = BackgroundWorkRegistry::default();
        for index in 0..MAX_ACTIVE_WORK {
            let update = BackgroundWorkUpdate::new(
                format!("child-{index}"),
                None,
                "Subagent",
                None,
                None,
                BackgroundWorkPhase::Started,
                true,
            )
            .unwrap();
            assert!(registry.apply(update, IDENTITY).is_some());
        }
        let overflow = BackgroundWorkUpdate::new(
            "overflow".to_string(),
            None,
            "Subagent",
            None,
            None,
            BackgroundWorkPhase::Started,
            true,
        )
        .unwrap();
        assert!(registry.apply(overflow, IDENTITY).is_none());
        assert_eq!(registry.active_count(), MAX_ACTIVE_WORK);
    }
}
