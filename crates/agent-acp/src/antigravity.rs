//! Read-only Antigravity trajectory inspection for orphaned-task wedge recovery.
//!
//! When Antigravity's `localharness_external` terminates while a background
//! command step is still running, that step remains persisted in the session's
//! SQLite trajectory database (`<GEMINI_HOME>/antigravity-acp/conversations/<id>.db`)
//! with `status = 2` (`RUNNING`). On subsequent turns after resume, the new
//! harness process treats those orphaned pre-turn rows as active background
//! tasks: after streaming a completed final `PLANNER_RESPONSE` with no tool
//! calls, it emits `STATE_WAITING_FOR_TASKS` instead of `STATE_FULLY_IDLE`.
//! `agy_acp_server`'s event processor only closes `receive_steps()` on
//! `STATE_FULLY_IDLE` or `STATE_CANCELLED`, so the JSON-RPC `session/prompt`
//! response never arrives and Vibex leaves the session stuck in `Running`.
//!
//! This module inspects the native SQLite database and compact JSONL transcript
//! strictly read-only so Vibex can recognize that exact wedge without mutating
//! third-party state and without ever cutting off a legitimately running
//! in-turn background command, subagent, or tool call.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::Value;

pub(crate) const ANTIGRAVITY_AGENT_ID: &str = "antigravity";

const GEMINI_HOME_ENV_VAR: &str = "GEMINI_HOME";
const DEFAULT_GEMINI_HOME_DIR_NAME: &str = ".gemini";
const ANTIGRAVITY_ACP_SUBDIR: &str = "antigravity-acp";
const CONVERSATIONS_SUBDIR: &str = "conversations";
const BRAIN_SUBDIR: &str = "brain";
const TRANSCRIPT_RELATIVE_PATH: &[&str] = &[".system_generated", "logs", "transcript.jsonl"];

/// SQLite `steps.step_type` for `PLANNER_RESPONSE` in Antigravity trajectories.
const ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE: i64 = 15;
/// SQLite `steps.status` values observed in Antigravity trajectories.
const ANTIGRAVITY_STEP_STATUS_RUNNING: i64 = 2;
const ANTIGRAVITY_STEP_STATUS_DONE: i64 = 3;
const ANTIGRAVITY_STEP_STATUS_CLEARED: i64 = 5;
const ANTIGRAVITY_STEP_STATUS_CANCELED: i64 = 6;
const ANTIGRAVITY_STEP_STATUS_ERROR: i64 = 7;

const MAX_SESSION_ID_LEN: usize = 128;
const SQLITE_BUSY_TIMEOUT: Duration = Duration::from_millis(100);
const TRANSCRIPT_TAIL_INITIAL_BYTES: u64 = 64 * 1024;
const TRANSCRIPT_TAIL_MAX_BYTES: u64 = 2 * 1024 * 1024;
const TRANSCRIPT_TAIL_SCAN_LINES: usize = 32;

/// Highest persisted step index observed in Antigravity's trajectory DB right
/// before a turn's `session/prompt` is dispatched.
///
/// Steps with `idx <= max_step_idx` belong to earlier turns; steps with
/// `idx > max_step_idx` belong to the active turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AntigravityTurnBaseline {
    pub max_step_idx: i64,
}

impl Default for AntigravityTurnBaseline {
    fn default() -> Self {
        Self { max_step_idx: -1 }
    }
}

/// Verified read-only evidence that an Antigravity turn finished its final
/// `PLANNER_RESPONSE` with no in-turn work remaining, while pre-turn orphaned
/// `RUNNING` steps prevent `agy_acp_server` from emitting `PromptResponse`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AntigravityOrphanedTaskSettlement {
    pub baseline_max_step_idx: i64,
    pub latest_step_idx: i64,
    pub orphaned_running_step_count: usize,
}

/// Resolves Antigravity's `<GEMINI_HOME>` directory using the same precedence
/// as `agy_acp_server`'s `paths.gemini_home()`:
/// 1. `GEMINI_HOME` in the child launch environment overlays (if non-empty)
/// 2. `GEMINI_HOME` in the host process environment (if non-empty)
/// 3. `~/.gemini`
pub(crate) fn antigravity_gemini_home(launch_env: &[(String, String)]) -> Option<PathBuf> {
    let raw = launch_env
        .iter()
        .rfind(|(key, _)| key == GEMINI_HOME_ENV_VAR)
        .map(|(_, value)| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| {
            std::env::var(GEMINI_HOME_ENV_VAR)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        });
    match raw {
        Some(value) => expand_leading_tilde(&value),
        None => user_home_directory().map(|home| home.join(DEFAULT_GEMINI_HOME_DIR_NAME)),
    }
}

pub(crate) fn snapshot_antigravity_turn_baseline(
    gemini_home: &Path,
    native_session_id: &str,
) -> AntigravityTurnBaseline {
    let Some(db_path) = trajectory_db_path(gemini_home, native_session_id) else {
        return AntigravityTurnBaseline::default();
    };
    let Ok(conn) = open_trajectory_readonly(&db_path) else {
        return AntigravityTurnBaseline::default();
    };
    let max_step_idx = conn
        .query_row("SELECT MAX(idx) FROM steps", [], |row| {
            row.get::<_, Option<i64>>(0)
        })
        .ok()
        .flatten()
        .unwrap_or(-1);
    AntigravityTurnBaseline { max_step_idx }
}

/// Checks whether the native Antigravity trajectory DB and transcript prove
/// that the current turn completed its final `PLANNER_RESPONSE` cleanly and is
/// wedged solely on pre-turn orphaned `RUNNING` steps (`idx <= baseline.max_step_idx`).
pub(crate) fn detect_antigravity_orphaned_task_completion(
    gemini_home: &Path,
    native_session_id: &str,
    baseline: AntigravityTurnBaseline,
) -> Option<AntigravityOrphanedTaskSettlement> {
    let db_path = trajectory_db_path(gemini_home, native_session_id)?;
    let transcript_path = transcript_jsonl_path(gemini_home, native_session_id)?;

    let conn = open_trajectory_readonly(&db_path).ok()?;
    let (latest_idx, latest_step_type, latest_status): (i64, i64, i64) = conn
        .query_row(
            "SELECT idx, step_type, status FROM steps ORDER BY idx DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .ok()??;

    if latest_idx <= baseline.max_step_idx
        || latest_step_type != ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE
        || latest_status != ANTIGRAVITY_STEP_STATUS_DONE
    {
        return None;
    }

    // Any non-terminal step created during this turn (running background
    // command, subagent, timer, or generating response) means the turn is
    // genuinely still in progress and must not be settled early.
    let active_in_turn_steps: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM steps WHERE idx > ?1 AND status NOT IN (?2, ?3, ?4, ?5)",
            rusqlite::params![
                baseline.max_step_idx,
                ANTIGRAVITY_STEP_STATUS_DONE,
                ANTIGRAVITY_STEP_STATUS_CLEARED,
                ANTIGRAVITY_STEP_STATUS_CANCELED,
                ANTIGRAVITY_STEP_STATUS_ERROR,
            ],
            |row| row.get(0),
        )
        .ok()?;
    if active_in_turn_steps != 0 {
        return None;
    }

    // Only intervene when at least one pre-turn orphaned RUNNING step exists
    // in the trajectory DB, which is the exact condition that causes
    // `localharness_external` to emit `STATE_WAITING_FOR_TASKS` indefinitely.
    let orphaned_running_steps: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM steps WHERE idx <= ?1 AND status = ?2",
            rusqlite::params![baseline.max_step_idx, ANTIGRAVITY_STEP_STATUS_RUNNING],
            |row| row.get(0),
        )
        .ok()?;
    if orphaned_running_steps <= 0 {
        return None;
    }

    if !transcript_confirms_final_planner_response(&transcript_path, latest_idx) {
        return None;
    }

    Some(AntigravityOrphanedTaskSettlement {
        baseline_max_step_idx: baseline.max_step_idx,
        latest_step_idx: latest_idx,
        orphaned_running_step_count: usize::try_from(orphaned_running_steps).unwrap_or(usize::MAX),
    })
}

/// Recent trajectory rows scanned when a live Antigravity `toolCallId` is a
/// reconciled permission UUID or `ChatToolCall.id` rather than `<traj>:<idx>`.
const RECENT_METADATA_SCAN_LIMIT: usize = 16;

/// Extracts the human-readable description (`tool_summary`, falling back to
/// `tool_action` or JSON arguments) for an Antigravity tool call from its
/// native SQLite trajectory database.
///
/// On live `run_command` and MCP streams, `agy_acp_server` omits `toolSummary`
/// and `toolAction` from the ACP frame even though `localharness_external` has
/// already persisted `CortexStepMetadata` into `steps.metadata`.
pub(crate) fn lookup_antigravity_step_description(
    gemini_home: &Path,
    native_session_id: &str,
    raw_tool_call_id: &str,
    command_hint: Option<&str>,
) -> Option<String> {
    if let Some((trajectory_id, step_idx)) = parse_step_call_id(raw_tool_call_id)
        && let Some(db_path) = trajectory_db_path(gemini_home, trajectory_id)
        && let Ok(conn) = open_trajectory_readonly(&db_path)
        && let Ok(Some(metadata)) = conn
            .query_row(
                "SELECT metadata FROM steps WHERE idx = ?1",
                rusqlite::params![step_idx],
                |row| row.get::<_, Option<Vec<u8>>>(0),
            )
            .optional()
            .map(Option::flatten)
        && let Some(description) = decode_step_metadata(&metadata).description()
    {
        return Some(description);
    }

    let db_path = trajectory_db_path(gemini_home, native_session_id)?;
    let conn = open_trajectory_readonly(&db_path).ok()?;
    let mut stmt = conn
        .prepare("SELECT metadata FROM steps WHERE metadata IS NOT NULL ORDER BY idx DESC LIMIT ?1")
        .ok()?;
    let rows = stmt
        .query_map(
            rusqlite::params![RECENT_METADATA_SCAN_LIMIT as i64],
            |row| row.get::<_, Vec<u8>>(0),
        )
        .ok()?;

    let normalized_command = command_hint.map(str::trim).filter(|cmd| !cmd.is_empty());
    let mut command_fallback = None;
    for metadata in rows.flatten() {
        let parsed = decode_step_metadata(&metadata);
        let Some(description) = parsed.description() else {
            continue;
        };
        if parsed.tool_call_id.as_deref() == Some(raw_tool_call_id) {
            return Some(description);
        }
        if command_fallback.is_none()
            && let Some(expected_command) = normalized_command
            && parsed.matches_command(expected_command)
        {
            command_fallback = Some(description);
        }
    }
    command_fallback
}

fn parse_step_call_id(raw_tool_call_id: &str) -> Option<(&str, i64)> {
    let (trajectory_id, step_index) = raw_tool_call_id.rsplit_once(':')?;
    if !is_safe_session_id(trajectory_id) {
        return None;
    }
    let idx = step_index.parse::<i64>().ok()?;
    (idx >= 0).then_some((trajectory_id, idx))
}

#[derive(Debug, Default)]
struct DecodedStepMetadata {
    tool_summary: Option<String>,
    tool_action: Option<String>,
    tool_call_id: Option<String>,
    arguments_json: Option<String>,
}

impl DecodedStepMetadata {
    fn description(&self) -> Option<String> {
        if let Some(summary) = self
            .tool_summary
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return Some(summary.to_string());
        }
        if let Some(action) = self
            .tool_action
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return Some(action.to_string());
        }
        let args_json = self.arguments_json.as_deref()?;
        let parsed = serde_json::from_str::<Value>(args_json).ok()?;
        let object = parsed.as_object()?;
        for key in [
            "description",
            "Description",
            "toolSummary",
            "tool_summary",
            "toolAction",
            "tool_action",
        ] {
            if let Some(value) = object
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                return Some(value.to_string());
            }
        }
        None
    }

    fn matches_command(&self, expected_command: &str) -> bool {
        let Some(args_json) = self.arguments_json.as_deref() else {
            return false;
        };
        let Ok(parsed) = serde_json::from_str::<Value>(args_json) else {
            return false;
        };
        let Some(object) = parsed.as_object() else {
            return false;
        };
        ["CommandLine", "command_line", "command"]
            .iter()
            .filter_map(|key| object.get(*key).and_then(Value::as_str))
            .map(str::trim)
            .any(|candidate| candidate == expected_command)
    }
}

/// Decodes the fields of `cortex.CortexStepMetadata` relevant to tool call
/// descriptions:
/// - field 4: `tool_call` (`ChatToolCall`: field 1 `id`, field 3 `arguments_json`)
/// - field 30: `tool_summary` (string)
/// - field 31: `tool_action` (string)
fn decode_step_metadata(bytes: &[u8]) -> DecodedStepMetadata {
    let mut parsed = DecodedStepMetadata::default();
    let mut cursor = 0;
    while cursor < bytes.len() {
        let Some(tag) = read_proto_varint(bytes, &mut cursor) else {
            break;
        };
        let field_number = tag >> 3;
        let wire_type = tag & 0x07;
        match wire_type {
            0 => {
                if read_proto_varint(bytes, &mut cursor).is_none() {
                    break;
                }
            }
            1 => {
                if cursor.saturating_add(8) > bytes.len() {
                    break;
                }
                cursor += 8;
            }
            2 => {
                let Some(slice) = read_proto_bytes(bytes, &mut cursor) else {
                    break;
                };
                match field_number {
                    4 => decode_chat_tool_call(slice, &mut parsed),
                    30 => {
                        if let Ok(text) = std::str::from_utf8(slice) {
                            let trimmed = text.trim();
                            if !trimmed.is_empty() {
                                parsed.tool_summary = Some(trimmed.to_string());
                            }
                        }
                    }
                    31 => {
                        if let Ok(text) = std::str::from_utf8(slice) {
                            let trimmed = text.trim();
                            if !trimmed.is_empty() {
                                parsed.tool_action = Some(trimmed.to_string());
                            }
                        }
                    }
                    _ => {}
                }
            }
            5 => {
                if cursor.saturating_add(4) > bytes.len() {
                    break;
                }
                cursor += 4;
            }
            _ => break,
        }
    }
    parsed
}

fn decode_chat_tool_call(bytes: &[u8], parsed: &mut DecodedStepMetadata) {
    let mut cursor = 0;
    while cursor < bytes.len() {
        let Some(tag) = read_proto_varint(bytes, &mut cursor) else {
            break;
        };
        let field_number = tag >> 3;
        let wire_type = tag & 0x07;
        match wire_type {
            0 => {
                if read_proto_varint(bytes, &mut cursor).is_none() {
                    break;
                }
            }
            1 => {
                if cursor.saturating_add(8) > bytes.len() {
                    break;
                }
                cursor += 8;
            }
            2 => {
                let Some(slice) = read_proto_bytes(bytes, &mut cursor) else {
                    break;
                };
                match field_number {
                    1 => {
                        if let Ok(text) = std::str::from_utf8(slice) {
                            let trimmed = text.trim();
                            if !trimmed.is_empty() {
                                parsed.tool_call_id = Some(trimmed.to_string());
                            }
                        }
                    }
                    3 => {
                        if let Ok(text) = std::str::from_utf8(slice) {
                            let trimmed = text.trim();
                            if !trimmed.is_empty() {
                                parsed.arguments_json = Some(trimmed.to_string());
                            }
                        }
                    }
                    _ => {}
                }
            }
            5 => {
                if cursor.saturating_add(4) > bytes.len() {
                    break;
                }
                cursor += 4;
            }
            _ => break,
        }
    }
}

fn read_proto_varint(bytes: &[u8], cursor: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    let mut shift = 0u32;
    while *cursor < bytes.len() && shift < 64 {
        let byte = bytes[*cursor];
        *cursor += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
        shift += 7;
    }
    None
}

fn read_proto_bytes<'a>(bytes: &'a [u8], cursor: &mut usize) -> Option<&'a [u8]> {
    let len = usize::try_from(read_proto_varint(bytes, cursor)?).ok()?;
    let end = cursor.checked_add(len)?;
    if end > bytes.len() {
        return None;
    }
    let slice = &bytes[*cursor..end];
    *cursor = end;
    Some(slice)
}

fn trajectory_db_path(gemini_home: &Path, native_session_id: &str) -> Option<PathBuf> {
    if !is_safe_session_id(native_session_id) {
        return None;
    }
    Some(
        gemini_home
            .join(ANTIGRAVITY_ACP_SUBDIR)
            .join(CONVERSATIONS_SUBDIR)
            .join(format!("{native_session_id}.db")),
    )
}

fn transcript_jsonl_path(gemini_home: &Path, native_session_id: &str) -> Option<PathBuf> {
    if !is_safe_session_id(native_session_id) {
        return None;
    }
    let mut path = gemini_home
        .join(ANTIGRAVITY_ACP_SUBDIR)
        .join(BRAIN_SUBDIR)
        .join(native_session_id);
    for segment in TRANSCRIPT_RELATIVE_PATH {
        path.push(segment);
    }
    Some(path)
}

fn open_trajectory_readonly(db_path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let _ = conn.busy_timeout(SQLITE_BUSY_TIMEOUT);
    Ok(conn)
}

/// Confirms from the compact JSONL transcript tail that `expected_step_idx` is
/// a completed `PLANNER_RESPONSE` with no `tool_calls` and no later step has
/// been written after it.
fn transcript_confirms_final_planner_response(
    transcript_path: &Path,
    expected_step_idx: i64,
) -> bool {
    let Some(lines) = read_transcript_tail_lines(transcript_path) else {
        return false;
    };
    let mut matched = false;
    for line in lines.iter().rev().take(TRANSCRIPT_TAIL_SCAN_LINES) {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(step_index) = entry.get("step_index").and_then(Value::as_i64) else {
            continue;
        };
        if step_index > expected_step_idx {
            return false;
        }
        if step_index != expected_step_idx {
            continue;
        }
        let step_type = entry.get("type").and_then(Value::as_str);
        let status = entry.get("status").and_then(Value::as_str);
        let has_tool_calls = match entry.get("tool_calls") {
            None | Some(Value::Null) => false,
            Some(Value::Array(calls)) => !calls.is_empty(),
            Some(_) => true,
        };
        matched =
            step_type == Some("PLANNER_RESPONSE") && status == Some("DONE") && !has_tool_calls;
        break;
    }
    matched
}

fn read_transcript_tail_lines(path: &Path) -> Option<Vec<String>> {
    let mut file = File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    if file_len == 0 {
        return None;
    }
    let mut window = TRANSCRIPT_TAIL_INITIAL_BYTES.min(file_len);
    loop {
        let offset = file_len.saturating_sub(window);
        file.seek(SeekFrom::Start(offset)).ok()?;
        let mut buf = Vec::with_capacity(usize::try_from(file_len - offset).ok()?);
        file.read_to_end(&mut buf).ok()?;
        let text = String::from_utf8_lossy(&buf);
        let trimmed = text.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            return None;
        }
        if offset == 0 {
            let lines = trimmed
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(ToString::to_string)
                .collect::<Vec<_>>();
            return (!lines.is_empty()).then_some(lines);
        }
        if let Some((_, complete_tail)) = trimmed.split_once('\n') {
            let lines = complete_tail
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(ToString::to_string)
                .collect::<Vec<_>>();
            if !lines.is_empty() {
                return Some(lines);
            }
        }
        if window >= file_len || window >= TRANSCRIPT_TAIL_MAX_BYTES {
            return None;
        }
        window = (window.saturating_mul(4))
            .min(file_len)
            .min(TRANSCRIPT_TAIL_MAX_BYTES);
    }
}

fn expand_leading_tilde(value: &str) -> Option<PathBuf> {
    if value == "~" {
        return user_home_directory();
    }
    if let Some(rest) = value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("~\\"))
    {
        return user_home_directory().map(|home| home.join(rest));
    }
    Some(PathBuf::from(value))
}

fn user_home_directory() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|home| !home.as_os_str().is_empty())
}

fn is_safe_session_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_SESSION_ID_LEN
        && !value.contains("..")
        && !value.contains(['/', '\\', ':', '\0'])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;

    fn create_test_trajectory(
        gemini_home: &Path,
        session_id: &str,
        steps: &[(i64, i64, i64)],
        transcript_lines: &[&str],
    ) {
        let db_path = trajectory_db_path(gemini_home, session_id).unwrap();
        std::fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE steps (
                 idx INTEGER PRIMARY KEY,
                 step_type INTEGER NOT NULL DEFAULT 0,
                 status INTEGER NOT NULL DEFAULT 0
             );",
        )
        .unwrap();
        for &(idx, step_type, status) in steps {
            conn.execute(
                "INSERT INTO steps (idx, step_type, status) VALUES (?1, ?2, ?3)",
                rusqlite::params![idx, step_type, status],
            )
            .unwrap();
        }
        let transcript_path = transcript_jsonl_path(gemini_home, session_id).unwrap();
        std::fs::create_dir_all(transcript_path.parent().unwrap()).unwrap();
        let mut file = File::create(&transcript_path).unwrap();
        for line in transcript_lines {
            writeln!(file, "{line}").unwrap();
        }
    }

    #[test]
    fn gemini_home_prefers_last_launch_env_override_and_rejects_traversal() {
        let overlays = vec![
            ("GEMINI_HOME".to_string(), "/first/home".to_string()),
            ("GEMINI_HOME".to_string(), "/second/home".to_string()),
        ];
        assert_eq!(
            antigravity_gemini_home(&overlays),
            Some(PathBuf::from("/second/home"))
        );
        assert!(trajectory_db_path(Path::new("/tmp/g"), "../escape").is_none());
        assert!(transcript_jsonl_path(Path::new("/tmp/g"), "a/b").is_none());
    }

    #[test]
    fn detects_completed_turn_wedged_on_pre_turn_orphaned_running_steps() {
        let dir = TempDir::new().unwrap();
        let session_id = "c16c9bdf-4395-48d7-b375-1e6b758c39e3";
        create_test_trajectory(
            dir.path(),
            session_id,
            &[
                (961, 21, ANTIGRAVITY_STEP_STATUS_RUNNING),
                (988, 21, ANTIGRAVITY_STEP_STATUS_RUNNING),
                (989, 15, ANTIGRAVITY_STEP_STATUS_DONE),
            ],
            &[r#"{"step_index":989,"type":"PLANNER_RESPONSE","status":"DONE"}"#],
        );

        let baseline = snapshot_antigravity_turn_baseline(dir.path(), session_id);
        assert_eq!(baseline.max_step_idx, 989);
        assert_eq!(
            detect_antigravity_orphaned_task_completion(dir.path(), session_id, baseline),
            None
        );

        // Append the completed turn's steps while pre-turn 961 & 988 remain RUNNING.
        let db_path = trajectory_db_path(dir.path(), session_id).unwrap();
        let conn = Connection::open(&db_path).unwrap();
        for (idx, step_type, status) in [
            (990, 1, ANTIGRAVITY_STEP_STATUS_DONE),
            (1002, 21, ANTIGRAVITY_STEP_STATUS_DONE),
            (1010, 21, ANTIGRAVITY_STEP_STATUS_DONE),
            (1027, 15, ANTIGRAVITY_STEP_STATUS_DONE),
        ] {
            conn.execute(
                "INSERT INTO steps (idx, step_type, status) VALUES (?1, ?2, ?3)",
                rusqlite::params![idx, step_type, status],
            )
            .unwrap();
        }
        let transcript_path = transcript_jsonl_path(dir.path(), session_id).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&transcript_path)
            .unwrap();
        writeln!(
            file,
            r#"{{"step_index":1027,"type":"PLANNER_RESPONSE","status":"DONE","content":"All done."}}"#
        )
        .unwrap();

        assert_eq!(
            detect_antigravity_orphaned_task_completion(dir.path(), session_id, baseline),
            Some(AntigravityOrphanedTaskSettlement {
                baseline_max_step_idx: 989,
                latest_step_idx: 1027,
                orphaned_running_step_count: 2,
            })
        );
    }

    #[test]
    fn refuses_to_settle_while_in_turn_background_task_is_still_running() {
        let dir = TempDir::new().unwrap();
        let session_id = "active-bg-task-session";
        create_test_trajectory(
            dir.path(),
            session_id,
            &[
                (961, 21, ANTIGRAVITY_STEP_STATUS_RUNNING),
                (989, 15, ANTIGRAVITY_STEP_STATUS_DONE),
                (1010, 21, ANTIGRAVITY_STEP_STATUS_RUNNING),
                (1011, 15, ANTIGRAVITY_STEP_STATUS_DONE),
            ],
            &[
                r#"{"step_index":1010,"type":"RUN_COMMAND","status":"RUNNING"}"#,
                r#"{"step_index":1011,"type":"PLANNER_RESPONSE","status":"DONE","content":"Waiting for clippy."}"#,
            ],
        );

        let baseline = AntigravityTurnBaseline { max_step_idx: 989 };
        assert_eq!(
            detect_antigravity_orphaned_task_completion(dir.path(), session_id, baseline),
            None
        );
    }

    #[test]
    fn refuses_to_settle_when_in_turn_step_is_generating_or_has_tool_calls_or_no_orphans() {
        let dir = TempDir::new().unwrap();

        // Case 1: in-turn step has status = 8 (generating / waiting for tools).
        create_test_trajectory(
            dir.path(),
            "status-8-session",
            &[
                (10, 21, ANTIGRAVITY_STEP_STATUS_RUNNING),
                (11, 15, ANTIGRAVITY_STEP_STATUS_DONE),
                (12, 15, 8),
                (13, 15, ANTIGRAVITY_STEP_STATUS_DONE),
            ],
            &[r#"{"step_index":13,"type":"PLANNER_RESPONSE","status":"DONE"}"#],
        );
        assert_eq!(
            detect_antigravity_orphaned_task_completion(
                dir.path(),
                "status-8-session",
                AntigravityTurnBaseline { max_step_idx: 11 },
            ),
            None
        );

        // Case 2: latest PLANNER_RESPONSE carries tool_calls.
        create_test_trajectory(
            dir.path(),
            "tool-calls-session",
            &[
                (10, 21, ANTIGRAVITY_STEP_STATUS_RUNNING),
                (11, 15, ANTIGRAVITY_STEP_STATUS_DONE),
                (12, 15, ANTIGRAVITY_STEP_STATUS_DONE),
            ],
            &[
                r#"{"step_index":12,"type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[{"name":"run_command"}]}"#,
            ],
        );
        assert_eq!(
            detect_antigravity_orphaned_task_completion(
                dir.path(),
                "tool-calls-session",
                AntigravityTurnBaseline { max_step_idx: 11 },
            ),
            None
        );

        // Case 3: no pre-turn orphaned RUNNING step exists.
        create_test_trajectory(
            dir.path(),
            "healthy-session",
            &[
                (10, 21, ANTIGRAVITY_STEP_STATUS_DONE),
                (11, 15, ANTIGRAVITY_STEP_STATUS_DONE),
                (12, 15, ANTIGRAVITY_STEP_STATUS_DONE),
            ],
            &[r#"{"step_index":12,"type":"PLANNER_RESPONSE","status":"DONE"}"#],
        );
        assert_eq!(
            detect_antigravity_orphaned_task_completion(
                dir.path(),
                "healthy-session",
                AntigravityTurnBaseline { max_step_idx: 11 },
            ),
            None
        );
    }

    #[test]
    fn reads_large_transcript_tail_without_missing_final_step() {
        let dir = TempDir::new().unwrap();
        let session_id = "large-transcript-session";
        create_test_trajectory(
            dir.path(),
            session_id,
            &[
                (1, 21, ANTIGRAVITY_STEP_STATUS_RUNNING),
                (2, 15, ANTIGRAVITY_STEP_STATUS_DONE),
                (500, 15, ANTIGRAVITY_STEP_STATUS_DONE),
            ],
            &[],
        );
        let transcript_path = transcript_jsonl_path(dir.path(), session_id).unwrap();
        let mut file = File::create(&transcript_path).unwrap();
        let filler = "x".repeat(2048);
        for idx in 3..500 {
            writeln!(
                file,
                r#"{{"step_index":{idx},"type":"RUN_COMMAND","status":"DONE","content":"{filler}"}}"#
            )
            .unwrap();
        }
        writeln!(
            file,
            r#"{{"step_index":500,"type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[]}}"#
        )
        .unwrap();

        assert_eq!(
            detect_antigravity_orphaned_task_completion(
                dir.path(),
                session_id,
                AntigravityTurnBaseline { max_step_idx: 2 },
            ),
            Some(AntigravityOrphanedTaskSettlement {
                baseline_max_step_idx: 2,
                latest_step_idx: 500,
                orphaned_running_step_count: 1,
            })
        );
    }

    fn encode_proto_varint(buf: &mut Vec<u8>, mut value: u64) {
        loop {
            let mut byte = (value & 0x7f) as u8;
            value >>= 7;
            if value != 0 {
                byte |= 0x80;
            }
            buf.push(byte);
            if value == 0 {
                break;
            }
        }
    }

    fn encode_proto_bytes_field(buf: &mut Vec<u8>, field_number: u64, payload: &[u8]) {
        encode_proto_varint(buf, (field_number << 3) | 2);
        encode_proto_varint(buf, payload.len() as u64);
        buf.extend_from_slice(payload);
    }

    fn encode_step_metadata(
        tool_call_id: Option<&str>,
        arguments_json: Option<&str>,
        tool_summary: Option<&str>,
        tool_action: Option<&str>,
    ) -> Vec<u8> {
        let mut buf = Vec::new();
        if tool_call_id.is_some() || arguments_json.is_some() {
            let mut tc = Vec::new();
            if let Some(id) = tool_call_id {
                encode_proto_bytes_field(&mut tc, 1, id.as_bytes());
            }
            if let Some(args) = arguments_json {
                encode_proto_bytes_field(&mut tc, 3, args.as_bytes());
            }
            encode_proto_bytes_field(&mut buf, 4, &tc);
        }
        if let Some(summary) = tool_summary {
            encode_proto_bytes_field(&mut buf, 30, summary.as_bytes());
        }
        if let Some(action) = tool_action {
            encode_proto_bytes_field(&mut buf, 31, action.as_bytes());
        }
        buf
    }

    #[test]
    fn lookup_step_description_reads_step_index_tool_call_id_and_command_fallback() {
        let dir = TempDir::new().unwrap();
        let session_id = "96b7449b-4c6c-426d-9771-04b3f163888a";
        let db_path = trajectory_db_path(dir.path(), session_id).unwrap();
        std::fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE steps (
                 idx INTEGER PRIMARY KEY,
                 step_type INTEGER NOT NULL DEFAULT 0,
                 status INTEGER NOT NULL DEFAULT 0,
                 metadata BLOB
             );",
        )
        .unwrap();

        let meta_summary = encode_step_metadata(
            Some("call_100"),
            Some(r#"{"CommandLine":"git status --short","toolSummary":"Check repo status"}"#),
            Some("Check repo status before pull"),
            Some("Checking repository status before pull"),
        );
        let meta_action_only = encode_step_metadata(
            Some("call_101"),
            Some(r#"{"CommandLine":"git fetch origin"}"#),
            None,
            Some("Fetching origin commits"),
        );
        let meta_json_only = encode_step_metadata(
            Some("call_102"),
            Some(r#"{"CommandLine":"cargo test","toolSummary":"Run workspace tests"}"#),
            None,
            None,
        );
        for (idx, meta) in [
            (42i64, meta_summary),
            (43i64, meta_action_only),
            (44i64, meta_json_only),
        ] {
            conn.execute(
                "INSERT INTO steps (idx, step_type, status, metadata) VALUES (?1, 21, 2, ?2)",
                rusqlite::params![idx, meta],
            )
            .unwrap();
        }

        // Direct `<trajectory>:<step_index>` lookup prefers `tool_summary`.
        assert_eq!(
            lookup_antigravity_step_description(
                dir.path(),
                session_id,
                &format!("{session_id}:42"),
                None,
            )
            .as_deref(),
            Some("Check repo status before pull")
        );
        // Falls back to `tool_action` when `tool_summary` is empty.
        assert_eq!(
            lookup_antigravity_step_description(
                dir.path(),
                session_id,
                &format!("{session_id}:43"),
                None,
            )
            .as_deref(),
            Some("Fetching origin commits")
        );
        // Falls back to `arguments_json` when protobuf summary/action fields are absent.
        assert_eq!(
            lookup_antigravity_step_description(
                dir.path(),
                session_id,
                &format!("{session_id}:44"),
                None,
            )
            .as_deref(),
            Some("Run workspace tests")
        );
        // Matches by `ChatToolCall.id` when ACP sent the raw call id.
        assert_eq!(
            lookup_antigravity_step_description(dir.path(), session_id, "call_100", None)
                .as_deref(),
            Some("Check repo status before pull")
        );
        // Matches by `command_hint` when ACP sent a reconciled permission UUID.
        assert_eq!(
            lookup_antigravity_step_description(
                dir.path(),
                session_id,
                "permission-uuid-deadbeef",
                Some("git fetch origin"),
            )
            .as_deref(),
            Some("Fetching origin commits")
        );
        // Malformed protobuf bytes fail closed without panicking.
        assert_eq!(
            decode_step_metadata(&[0xff, 0xff, 0xff]).description(),
            None
        );
    }
}
