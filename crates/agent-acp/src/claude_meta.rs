//! Claude Code's `_meta.claudeCode` on ACP updates.
//!
//! `claude-agent-acp` stamps tool calls, tool updates and message chunks with a
//! nested `_meta.claudeCode` object:
//!
//! - `toolName`: the real Claude Code tool (`Bash`, `Agent`, `Monitor`, ...).
//! - `parentToolUseId`: the `Agent`/`Task` tool call of the subagent that made
//!   the report. Absent for the main conversation.
//! - `toolResponse`: the tool's structured result, or the markers of it the
//!   adapter keeps, plus heartbeat facts while a subagent runs.
//!
//! [`crate::parse_event_meta`] used to keep only flat values, so the whole
//! object was dropped. This module reads a bounded projection of it into the
//! flat event metadata every surface already carries, under the
//! `claude_*` keys below. Those keys are the contract for consumers:
//!
//! - tool snapshots and canonical tool events carry them in `meta`
//!   (`AgentEventRawExtension::meta` on the timeline);
//! - [`ClaudeCodeMeta::from_event_meta`] reads them back into a typed value;
//! - [`CLAUDE_PARENT_TOOL_USE_ID_META_KEY`] also survives the timeline's
//!   summary depth, so a collapsed or remote row can still be nested under the
//!   subagent that made it.
//!
//! Nothing here is required: an adapter that sends no `claudeCode` object, or
//! an older one that sends fewer keys, yields fewer keys and nothing else.

use std::collections::BTreeMap;

use serde_json::Value;

/// The Claude Code tool behind an ACP tool call (`Bash`, `Agent`, `Monitor`).
pub const CLAUDE_TOOL_NAME_META_KEY: &str = vibex_core::CLAUDE_TOOL_NAME_META_KEY;
/// The subagent that made this report. Parsed as the provider's
/// `parentToolUseId`; the runtime replaces it with the opaque reference the
/// launching row carries under [`CLAUDE_SUBAGENT_REF_META_KEY`] before the
/// event leaves the attachment.
pub const CLAUDE_PARENT_TOOL_USE_ID_META_KEY: &str = vibex_core::CLAUDE_PARENT_TOOL_USE_ID_META_KEY;
/// The opaque reference an `Agent`/`Task` row's subagent goes by. Written by
/// the runtime, never parsed from the namespace.
pub const CLAUDE_SUBAGENT_REF_META_KEY: &str = vibex_core::CLAUDE_SUBAGENT_REF_META_KEY;
/// The background task a command or subagent became (`backgroundTaskId`).
pub const CLAUDE_BACKGROUND_TASK_ID_META_KEY: &str = "claude_background_task_id";
/// `true` when the user, not the model, sent the command to the background.
pub const CLAUDE_BACKGROUNDED_BY_USER_META_KEY: &str = "claude_backgrounded_by_user";
/// `true` when the tool returned before its work finished (`isAsync`).
pub const CLAUDE_IS_ASYNC_META_KEY: &str = "claude_is_async";
/// `true` when the tool was interrupted.
pub const CLAUDE_INTERRUPTED_META_KEY: &str = "claude_interrupted";
/// The tool's own status (`completed`, `async_launched`, ...).
pub const CLAUDE_TOOL_STATUS_META_KEY: &str = "claude_tool_status";
/// Why a tool was denied (`hook`, `rule`, `mode`, ...).
pub const CLAUDE_DECISION_REASON_TYPE_META_KEY: &str = "claude_decision_reason_type";
/// The id of the subagent an `Agent` call ran.
pub const CLAUDE_AGENT_ID_META_KEY: &str = "claude_agent_id";
/// The subagent type (`general-purpose`, a custom agent name, ...).
pub const CLAUDE_SUBAGENT_TYPE_META_KEY: &str = vibex_core::CLAUDE_SUBAGENT_TYPE_META_KEY;
/// Tokens the subagent spent in total.
pub const CLAUDE_AGENT_TOTAL_TOKENS_META_KEY: &str = vibex_core::CLAUDE_AGENT_TOTAL_TOKENS_META_KEY;
/// How long the subagent ran, in milliseconds.
pub const CLAUDE_AGENT_DURATION_MS_META_KEY: &str = vibex_core::CLAUDE_AGENT_DURATION_MS_META_KEY;
/// How many tool calls the subagent made.
pub const CLAUDE_AGENT_TOOL_USE_COUNT_META_KEY: &str =
    vibex_core::CLAUDE_AGENT_TOOL_USE_COUNT_META_KEY;
/// Seconds a running tool has been going, from the adapter's heartbeat.
pub const CLAUDE_ELAPSED_SECONDS_META_KEY: &str = "claude_elapsed_seconds";
/// The adapter's own classification of an update (`informational`, ...).
pub const CLAUDE_UPDATE_KIND_META_KEY: &str = "claude_update_kind";

/// Every key this module writes. [`crate::parse_event_meta`] and the canonical
/// event metadata keep exactly these from the `claudeCode` namespace.
pub const CLAUDE_EVENT_META_KEYS: [&str; 16] = [
    CLAUDE_TOOL_NAME_META_KEY,
    CLAUDE_PARENT_TOOL_USE_ID_META_KEY,
    CLAUDE_SUBAGENT_REF_META_KEY,
    CLAUDE_BACKGROUND_TASK_ID_META_KEY,
    CLAUDE_BACKGROUNDED_BY_USER_META_KEY,
    CLAUDE_IS_ASYNC_META_KEY,
    CLAUDE_INTERRUPTED_META_KEY,
    CLAUDE_TOOL_STATUS_META_KEY,
    CLAUDE_DECISION_REASON_TYPE_META_KEY,
    CLAUDE_AGENT_ID_META_KEY,
    CLAUDE_SUBAGENT_TYPE_META_KEY,
    CLAUDE_AGENT_TOTAL_TOKENS_META_KEY,
    CLAUDE_AGENT_DURATION_MS_META_KEY,
    CLAUDE_AGENT_TOOL_USE_COUNT_META_KEY,
    CLAUDE_ELAPSED_SECONDS_META_KEY,
    CLAUDE_UPDATE_KIND_META_KEY,
];

/// Longest identifier or label kept from the namespace.
const CLAUDE_META_TEXT_LIMIT: usize = 160;

/// Whether `key` is one of the keys this module writes.
pub fn is_claude_event_meta_key(key: &str) -> bool {
    CLAUDE_EVENT_META_KEYS.contains(&key)
}

/// A subagent's totals from the `Agent` tool's result.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClaudeAgentTotals {
    pub total_tokens: Option<u64>,
    pub duration_ms: Option<u64>,
    pub tool_use_count: Option<u64>,
}

impl ClaudeAgentTotals {
    fn is_empty(&self) -> bool {
        self.total_tokens.is_none() && self.duration_ms.is_none() && self.tool_use_count.is_none()
    }
}

/// The bounded, typed projection of one `_meta.claudeCode` object.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClaudeCodeMeta {
    pub tool_name: Option<String>,
    pub parent_tool_use_id: Option<String>,
    pub background_task_id: Option<String>,
    pub backgrounded_by_user: Option<bool>,
    pub is_async: Option<bool>,
    pub interrupted: Option<bool>,
    pub tool_status: Option<String>,
    pub decision_reason_type: Option<String>,
    pub agent_id: Option<String>,
    pub subagent_type: Option<String>,
    pub agent_totals: ClaudeAgentTotals,
    pub elapsed_seconds: Option<u64>,
    pub update_kind: Option<String>,
}

impl ClaudeCodeMeta {
    /// Reads the `claudeCode` namespace of an update's `_meta` object.
    pub fn from_update_meta(meta: &Value) -> Option<Self> {
        meta.get("claudeCode").map(Self::from_namespace)
    }

    /// Reads one `claudeCode` object.
    pub fn from_namespace(namespace: &Value) -> Self {
        let mut parsed = Self {
            tool_name: bounded_string(namespace.get("toolName")),
            parent_tool_use_id: bounded_string(namespace.get("parentToolUseId")),
            update_kind: bounded_string(namespace.get("kind")),
            ..Self::default()
        };
        let Some(response) = namespace
            .get("toolResponse")
            .filter(|value| value.is_object())
        else {
            return parsed;
        };
        parsed.background_task_id = bounded_string(response.get("backgroundTaskId"));
        parsed.backgrounded_by_user = response.get("backgroundedByUser").and_then(Value::as_bool);
        parsed.is_async = response.get("isAsync").and_then(Value::as_bool);
        parsed.interrupted = response.get("interrupted").and_then(Value::as_bool);
        parsed.tool_status = bounded_string(response.get("status"));
        parsed.decision_reason_type = bounded_string(response.get("decisionReasonType"));
        parsed.agent_id = bounded_string(response.get("agentId"));
        parsed.subagent_type = bounded_string(
            response
                .get("subagentType")
                .or_else(|| response.get("agentType")),
        );
        parsed.agent_totals = ClaudeAgentTotals {
            total_tokens: response.get("totalTokens").and_then(Value::as_u64),
            duration_ms: response.get("totalDurationMs").and_then(Value::as_u64),
            tool_use_count: response.get("totalToolUseCount").and_then(Value::as_u64),
        };
        // Whole seconds; a negative, infinite or non-numeric value is no
        // reading rather than zero.
        parsed.elapsed_seconds = response.get("elapsedTimeSeconds").and_then(|value| {
            value.as_u64().or_else(|| {
                value
                    .as_f64()
                    .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
                    .map(|seconds| seconds as u64)
            })
        });
        parsed
    }

    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    /// Whether this report says the tool's work went on in the background.
    pub fn started_background_work(&self) -> bool {
        self.background_task_id.is_some()
            || self.is_async == Some(true)
            || self.tool_status.as_deref() == Some("async_launched")
    }

    /// Writes the projection into flat event metadata, at most `limit` keys in
    /// total. Attribution goes first, so a crowded map keeps the parent.
    pub fn write_event_meta(&self, meta: &mut BTreeMap<String, String>, limit: usize) {
        let entries = [
            (
                CLAUDE_PARENT_TOOL_USE_ID_META_KEY,
                self.parent_tool_use_id.clone(),
            ),
            (CLAUDE_TOOL_NAME_META_KEY, self.tool_name.clone()),
            (
                CLAUDE_BACKGROUND_TASK_ID_META_KEY,
                self.background_task_id.clone(),
            ),
            (CLAUDE_TOOL_STATUS_META_KEY, self.tool_status.clone()),
            (CLAUDE_AGENT_ID_META_KEY, self.agent_id.clone()),
            (CLAUDE_SUBAGENT_TYPE_META_KEY, self.subagent_type.clone()),
            (
                CLAUDE_AGENT_TOTAL_TOKENS_META_KEY,
                self.agent_totals
                    .total_tokens
                    .map(|value| value.to_string()),
            ),
            (
                CLAUDE_AGENT_DURATION_MS_META_KEY,
                self.agent_totals.duration_ms.map(|value| value.to_string()),
            ),
            (
                CLAUDE_AGENT_TOOL_USE_COUNT_META_KEY,
                self.agent_totals
                    .tool_use_count
                    .map(|value| value.to_string()),
            ),
            (
                CLAUDE_BACKGROUNDED_BY_USER_META_KEY,
                self.backgrounded_by_user.map(|value| value.to_string()),
            ),
            (
                CLAUDE_IS_ASYNC_META_KEY,
                self.is_async.map(|value| value.to_string()),
            ),
            (
                CLAUDE_INTERRUPTED_META_KEY,
                self.interrupted.map(|value| value.to_string()),
            ),
            (
                CLAUDE_DECISION_REASON_TYPE_META_KEY,
                self.decision_reason_type.clone(),
            ),
            (
                CLAUDE_ELAPSED_SECONDS_META_KEY,
                self.elapsed_seconds.map(|value| value.to_string()),
            ),
            (CLAUDE_UPDATE_KIND_META_KEY, self.update_kind.clone()),
        ];
        for (key, value) in entries {
            let Some(value) = value else {
                continue;
            };
            if meta.len() >= limit && !meta.contains_key(key) {
                break;
            }
            meta.insert(key.to_string(), value);
        }
    }

    /// Reads the projection back from flat event metadata.
    pub fn from_event_meta(meta: &BTreeMap<String, String>) -> Self {
        let text = |key: &str| meta.get(key).cloned();
        let flag = |key: &str| meta.get(key).and_then(|value| value.parse::<bool>().ok());
        let number = |key: &str| meta.get(key).and_then(|value| value.parse::<u64>().ok());
        Self {
            tool_name: text(CLAUDE_TOOL_NAME_META_KEY),
            parent_tool_use_id: text(CLAUDE_PARENT_TOOL_USE_ID_META_KEY),
            background_task_id: text(CLAUDE_BACKGROUND_TASK_ID_META_KEY),
            backgrounded_by_user: flag(CLAUDE_BACKGROUNDED_BY_USER_META_KEY),
            is_async: flag(CLAUDE_IS_ASYNC_META_KEY),
            interrupted: flag(CLAUDE_INTERRUPTED_META_KEY),
            tool_status: text(CLAUDE_TOOL_STATUS_META_KEY),
            decision_reason_type: text(CLAUDE_DECISION_REASON_TYPE_META_KEY),
            agent_id: text(CLAUDE_AGENT_ID_META_KEY),
            subagent_type: text(CLAUDE_SUBAGENT_TYPE_META_KEY),
            agent_totals: ClaudeAgentTotals {
                total_tokens: number(CLAUDE_AGENT_TOTAL_TOKENS_META_KEY),
                duration_ms: number(CLAUDE_AGENT_DURATION_MS_META_KEY),
                tool_use_count: number(CLAUDE_AGENT_TOOL_USE_COUNT_META_KEY),
            },
            elapsed_seconds: number(CLAUDE_ELAPSED_SECONDS_META_KEY),
            update_kind: text(CLAUDE_UPDATE_KIND_META_KEY),
        }
    }

    /// The subagent totals, when the result carried any.
    pub fn agent_totals(&self) -> Option<&ClaudeAgentTotals> {
        (!self.agent_totals.is_empty()).then_some(&self.agent_totals)
    }
}

fn bounded_string(value: Option<&Value>) -> Option<String> {
    let value = value?.as_str()?.trim();
    if value.is_empty() {
        return None;
    }
    Some(value.chars().take(CLAUDE_META_TEXT_LIMIT).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_attribution_and_background_markers() {
        let meta = ClaudeCodeMeta::from_update_meta(&json!({
            "claudeCode": {
                "toolName": "Bash",
                "parentToolUseId": "toolu_parent",
                "toolResponse": {
                    "stdout": "a very long output the projection must not keep",
                    "backgroundTaskId": "bash_7",
                    "backgroundedByUser": true,
                    "interrupted": false
                }
            }
        }))
        .expect("the namespace is present");
        assert_eq!(meta.tool_name.as_deref(), Some("Bash"));
        assert_eq!(meta.parent_tool_use_id.as_deref(), Some("toolu_parent"));
        assert_eq!(meta.background_task_id.as_deref(), Some("bash_7"));
        assert_eq!(meta.backgrounded_by_user, Some(true));
        assert_eq!(meta.interrupted, Some(false));
        assert!(meta.started_background_work());

        let mut flat = BTreeMap::new();
        meta.write_event_meta(&mut flat, 16);
        assert!(
            flat.values()
                .all(|value| !value.contains("very long output"))
        );
        assert_eq!(ClaudeCodeMeta::from_event_meta(&flat), meta);
    }

    #[test]
    fn reads_subagent_totals_and_async_launch() {
        let finished = ClaudeCodeMeta::from_namespace(&json!({
            "toolName": "Agent",
            "toolResponse": {
                "status": "completed",
                "agentId": "agent_1",
                "agentType": "general-purpose",
                "totalTokens": 12_345,
                "totalDurationMs": 6_000,
                "totalToolUseCount": 7
            }
        }));
        let totals = finished.agent_totals().expect("totals are present");
        assert_eq!(totals.total_tokens, Some(12_345));
        assert_eq!(totals.tool_use_count, Some(7));
        assert_eq!(finished.subagent_type.as_deref(), Some("general-purpose"));
        assert!(!finished.started_background_work());

        let launched = ClaudeCodeMeta::from_namespace(&json!({
            "toolName": "Agent",
            "toolResponse": { "status": "async_launched", "agentId": "agent_2" }
        }));
        assert!(launched.started_background_work());
    }

    #[test]
    fn elapsed_time_is_whole_non_negative_seconds() {
        let elapsed = |value: Value| {
            ClaudeCodeMeta::from_namespace(&json!({
                "toolName": "Bash",
                "toolResponse": { "elapsedTimeSeconds": value }
            }))
            .elapsed_seconds
        };
        assert_eq!(elapsed(json!(12)), Some(12));
        assert_eq!(elapsed(json!(12.7)), Some(12));
        assert_eq!(elapsed(json!(-3.5)), None);
        assert_eq!(elapsed(json!(-3)), None);
        assert_eq!(elapsed(json!("12")), None);
    }

    #[test]
    fn a_full_map_keeps_the_parent_first() {
        let meta = ClaudeCodeMeta::from_namespace(&json!({
            "toolName": "Read",
            "parentToolUseId": "toolu_parent"
        }));
        let mut flat = BTreeMap::from([("status".to_string(), "x".to_string())]);
        meta.write_event_meta(&mut flat, 2);
        assert_eq!(flat.len(), 2);
        assert_eq!(
            flat.get(CLAUDE_PARENT_TOOL_USE_ID_META_KEY)
                .map(String::as_str),
            Some("toolu_parent")
        );
    }

    #[test]
    fn missing_or_malformed_namespaces_yield_nothing() {
        assert!(ClaudeCodeMeta::from_update_meta(&json!({ "other": 1 })).is_none());
        let empty = ClaudeCodeMeta::from_namespace(&json!("not an object"));
        assert!(empty.is_empty());
        let mut flat = BTreeMap::new();
        empty.write_event_meta(&mut flat, 16);
        assert!(flat.is_empty());
    }
}
