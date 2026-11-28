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
}
