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

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::{Value, json};
use vibex_core::{
    AcpProviderConfig, AgentId, AgentUsageTokenValues, ProviderSessionConfigValue,
    VIBEX_AUTH_BROWSER_CAPTURE_DIR_ENV,
};

pub(crate) const ANTIGRAVITY_AGENT_ID: &str = "antigravity";

/// Exact Antigravity CLI version (`agentInfo.version`) whose local ACP
/// onboarding proxy omits the `/connect-websocket` upgrade route while its
/// `http://127.0.0.1` SPA disables HTTP fallback unless `useWebSocket=false`
/// is present in the query string.
pub const ANTIGRAVITY_BROKEN_ONBOARDING_WS_VERSION: &str = "1.5.32";

/// Private dotfile marker written inside `VIBEX_AUTH_BROWSER_CAPTURE_DIR` when
/// an active authentication process reports Antigravity `1.5.32`, telling the
/// remote browser handoff bridge to probe and rewrite captured onboarding URLs
/// only for that exact version.
pub const ANTIGRAVITY_1_5_32_ONBOARDING_WORKAROUND_MARKER: &str =
    ".antigravity-1.5.32-onboarding-ws-workaround";

/// Synthetic ACP mode identifier exposed for Antigravity's unified CLI ACP
/// server (`antigravity acp` / `agy acp`, 1.5.x+), backed by the process-level
/// `--dangerously-skip-permissions` flag.
pub(crate) const ANTIGRAVITY_YOLO_MODE_ID: &str = "yolo";
pub(crate) const ANTIGRAVITY_YOLO_MODE_LABEL: &str = "YOLO";
pub(crate) const ANTIGRAVITY_SKIP_PERMISSIONS_ARG: &str = "--dangerously-skip-permissions";
pub(crate) const ANTIGRAVITY_GEMINI_DIR_ARG: &str = "--gemini-dir";

/// Whether `args` already pass an explicit Antigravity `--gemini-dir`
/// (or `--gemini_dir`) flag.
pub(crate) fn args_specify_antigravity_gemini_dir(args: &[String]) -> bool {
    args.iter().any(|arg| {
        let trimmed = arg.trim();
        matches!(
            trimmed,
            "--gemini-dir" | "--gemini_dir" | "-gemini-dir" | "-gemini_dir"
        ) || trimmed.starts_with("--gemini-dir=")
            || trimmed.starts_with("--gemini_dir=")
            || trimmed.starts_with("-gemini-dir=")
            || trimmed.starts_with("-gemini_dir=")
    })
}

/// Returns the explicit `GEMINI_HOME` value configured in `launch_env`, if any.
pub(crate) fn explicit_antigravity_gemini_home(launch_env: &[(String, String)]) -> Option<&str> {
    launch_env
        .iter()
        .rfind(|(key, _)| key == GEMINI_HOME_ENV_VAR)
        .map(|(_, value)| value.trim())
        .filter(|value| !value.is_empty())
}

/// Ensures unified Antigravity CLI launches (`antigravity acp` / `agy acp`)
/// receive `--gemini-dir <GEMINI_HOME>` whenever an explicit absolute
/// `GEMINI_HOME` is present and no `--gemini-dir` flag was already supplied.
///
/// Unified CLI (`1.5.x+`) ignores `GEMINI_HOME` and falls back to `~/.gemini`,
/// which causes provider-backed API-key launches to overwrite the shared
/// `~/.gemini/antigravity-cli/cache/acp-auth-state.json`. Legacy
/// `agy_acp_server` (`<= 1.5.2`) reads `GEMINI_HOME` directly and rejects
/// `--gemini-dir`, so it is left untouched.
pub(crate) fn ensure_antigravity_gemini_dir_arg(
    config: &AcpProviderConfig,
    args: &mut Vec<String>,
    explicit_gemini_home: Option<&str>,
) {
    if !is_antigravity_unified_cli_acp(config) || args_specify_antigravity_gemini_dir(args) {
        return;
    }
    let Some(raw) = explicit_gemini_home
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return;
    };
    let Some(path) = expand_leading_tilde(raw) else {
        return;
    };
    if !path.is_absolute() {
        return;
    }
    args.push(ANTIGRAVITY_GEMINI_DIR_ARG.to_string());
    args.push(path.to_string_lossy().into_owned());
}

/// Whether `config` launches Antigravity's unified CLI ACP server
/// (`antigravity acp` / `agy acp`) rather than the legacy standalone
/// `agy_acp_server` (`<= 1.5.2`) binary.
///
/// The unified CLI (`1.5.0+`, shipped as `antigravity` in ACP Registry
/// `1.5.32+`) splits execution mode (`default` / `accept-edits` / `auto` /
/// `plan`) from tool permission policy and rejects `session/set_mode("yolo")`.
/// Instead, it exposes `--dangerously-skip-permissions` at process startup.
pub(crate) fn is_antigravity_unified_cli_acp(config: &AcpProviderConfig) -> bool {
    let command_name = Path::new(config.command.trim())
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(config.command.trim())
        .to_ascii_lowercase();
    if command_name.contains("agy_acp_server")
        || command_name.contains("antigravity_acp")
        || command_name.contains("antigravity-acp")
    {
        return false;
    }
    let normalized_stem = command_name
        .strip_suffix(".exe")
        .or_else(|| command_name.strip_suffix(".cmd"))
        .or_else(|| command_name.strip_suffix(".bat"))
        .unwrap_or(&command_name);
    matches!(normalized_stem, "agy" | "antigravity")
        || config.args.iter().any(|arg| arg.trim() == "acp")
}

/// Whether `config` identifies an Antigravity executable by command name alone
/// (safe to call without knowing the Agent id).
pub(crate) fn command_stem_is_antigravity_cli(command: &str) -> bool {
    let command_name = Path::new(command.trim())
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(command.trim())
        .to_ascii_lowercase();
    let normalized_stem = command_name
        .strip_suffix(".exe")
        .or_else(|| command_name.strip_suffix(".cmd"))
        .or_else(|| command_name.strip_suffix(".bat"))
        .unwrap_or(&command_name);
    matches!(normalized_stem, "agy" | "antigravity")
}

/// Appends the synthetic `yolo` mode to Antigravity's advertised mode list when
/// the server advertised modes (e.g. `default` / `accept-edits` / `plan`)
/// without a native `yolo` entry.
pub(crate) fn ensure_antigravity_yolo_mode(modes: &mut Vec<ProviderSessionConfigValue>) {
    if modes.is_empty()
        || modes
            .iter()
            .any(|mode| mode.value == ANTIGRAVITY_YOLO_MODE_ID)
    {
        return;
    }
    modes.push(ProviderSessionConfigValue {
        value: ANTIGRAVITY_YOLO_MODE_ID.to_string(),
        label: Some(ANTIGRAVITY_YOLO_MODE_LABEL.to_string()),
    });
}

/// Antigravity `_meta` namespace read by `agy_acp_server`'s `request_meta`.
const ANTIGRAVITY_SESSION_META_NAMESPACE: &str = "antigravity";

/// Built-in Antigravity tool disabled on every session request to work around
/// upstream `google-antigravity/antigravity-cli#1330`.
///
/// When `run_workflow` remains enabled, `agy_acp_server` omits
/// `HarnessConfig.skills_config.materialized_skills_dir`, so
/// `localharness_external` falls back to `<workspace>/skills/system/run-workflow/SKILL.md`
/// and writes an untracked file into the user's repository on every prompt.
/// Disabling `run_workflow` keeps `start_subagent`/`invoke_subagent` and all
/// standard coding tools intact while completely preventing workspace pollution.
const ANTIGRAVITY_DISABLED_BUILTIN_TOOLS: [&str; 1] = ["run_workflow"];

/// Builds the `_meta` object attached to Antigravity ACP session requests
/// (`session/new`, `session/load`, `session/resume`).
///
/// Returns `None` for any non-Antigravity agent.
pub(crate) fn session_request_meta(agent_id: &AgentId) -> Option<Value> {
    if agent_id.as_str() != ANTIGRAVITY_AGENT_ID {
        return None;
    }
    Some(json!({
        ANTIGRAVITY_SESSION_META_NAMESPACE: {
            "disabledTools": ANTIGRAVITY_DISABLED_BUILTIN_TOOLS,
        }
    }))
}

const GEMINI_HOME_ENV_VAR: &str = "GEMINI_HOME";
const DEFAULT_GEMINI_HOME_DIR_NAME: &str = ".gemini";
/// Data directory used by the unified Antigravity CLI (`antigravity acp` /
/// `agy acp`, `1.5.x+`) under `<GEMINI_HOME>`.
const ANTIGRAVITY_CLI_SUBDIR: &str = "antigravity-cli";
/// Legacy data directory used by standalone `agy_acp_server` (`<= 1.5.2`).
const ANTIGRAVITY_ACP_SUBDIR: &str = "antigravity-acp";
const ANTIGRAVITY_DATA_SUBDIRS: [&str; 2] = [ANTIGRAVITY_CLI_SUBDIR, ANTIGRAVITY_ACP_SUBDIR];
const CONVERSATIONS_SUBDIR: &str = "conversations";
const BRAIN_SUBDIR: &str = "brain";
const TRANSCRIPT_RELATIVE_PATH: &[&str] = &[".system_generated", "logs", "transcript.jsonl"];
const TRANSCRIPT_FULL_RELATIVE_PATH: &[&str] =
    &[".system_generated", "logs", "transcript_full.jsonl"];

/// SQLite `steps.step_type` values observed in Antigravity trajectories.
const ANTIGRAVITY_STEP_TYPE_USER_INPUT: i64 = 14;
const ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE: i64 = 15;
const ANTIGRAVITY_STEP_TYPE_ERROR_MESSAGE: i64 = 17;
const ANTIGRAVITY_STEP_TYPE_RUN_COMMAND: i64 = 21;
const ANTIGRAVITY_STEP_TYPE_GENERIC: i64 = 132;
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
const TRANSCRIPT_FULL_TAIL_MAX_BYTES: u64 = 16 * 1024 * 1024;
const TRANSCRIPT_TAIL_SCAN_LINES: usize = 64;
const MAX_PROMPT_ORPHANED_TASKS: usize = 5;
const MAX_ORPHANED_TASK_DESCRIPTION_CHARS: usize = 140;

/// Persisted trajectory boundaries for an active Antigravity turn.
///
/// - `process_max_step_idx` is the highest step index observed in `<id>.db`
///   before the current `agy_acp_server` / `localharness_external` attachment
///   dispatched its first turn. Only `RUNNING` steps with
///   `idx <= process_max_step_idx` are guaranteed to be orphaned from a dead
///   prior harness process; any non-terminal step with
///   `idx > process_max_step_idx` belongs to this live process (even across
///   turns) and must never be settled as an orphan.
/// - `turn_max_step_idx` is the highest step index observed right before the
///   active turn's `session/prompt` was dispatched. Steps with
///   `idx > turn_max_step_idx` belong to the active turn.
/// - `turn_max_gen_idx` is the highest `gen_metadata.idx` observed right before
///   the active turn's `session/prompt` was dispatched. Rows with
///   `idx > turn_max_gen_idx` belong to LLM calls executed during this turn and
///   serve as a read-only fallback when the turn finishes or aborts without a
///   `session/prompt` `usage` payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AntigravityTurnBaseline {
    pub process_max_step_idx: i64,
    pub turn_max_step_idx: i64,
    pub turn_max_gen_idx: i64,
}

impl Default for AntigravityTurnBaseline {
    fn default() -> Self {
        Self {
            process_max_step_idx: -1,
            turn_max_step_idx: -1,
            turn_max_gen_idx: -1,
        }
    }
}

/// Metadata for a pre-process orphaned `RUNNING` task row persisted in
/// Antigravity's trajectory DB.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AntigravityOrphanedTask {
    pub step_idx: i64,
    pub task_id: String,
    pub description: Option<String>,
}

/// Classification of a quiet Antigravity turn whose final `PLANNER_RESPONSE`
/// completed with no live in-process tasks remaining, while pre-process
/// orphaned `RUNNING` steps keep `localharness_external` in
/// `STATE_WAITING_FOR_TASKS`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AntigravityOrphanedTaskOutcome {
    /// The turn completed its final answer cleanly and is wedged solely on
    /// pre-process orphaned `RUNNING` steps.
    Completed,
    /// During the turn, the agent checked one or more orphaned pre-process
    /// tasks via `manage_task` (which Antigravity still reports as `RUNNING`),
    /// did not kill them, and yielded its turn waiting for a completion
    /// notification that will never arrive.
    WaitingOnOrphanedTasks(Vec<AntigravityOrphanedTask>),
}

/// Verified read-only evidence that an Antigravity turn finished its latest
/// `PLANNER_RESPONSE` with no live in-process work remaining, while pre-process
/// orphaned `RUNNING` steps prevent `agy_acp_server` from emitting
/// `PromptResponse`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AntigravityOrphanedTaskSettlement {
    pub baseline_max_step_idx: i64,
    pub latest_step_idx: i64,
    pub orphaned_running_step_count: usize,
    pub outcome: AntigravityOrphanedTaskOutcome,
}

/// Final reply recovered strictly read-only from Antigravity's native
/// trajectory store after `agy_acp_server` returned an early `end_turn` on a
/// transient stream/API error while `localharness_external` continued running
/// in the background.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AntigravityBackgroundContinuationResult {
    pub error_step_idx: i64,
    pub final_step_idx: i64,
    pub final_text: String,
    pub read_from_full_transcript: bool,
}

/// Read-only trajectory classification for Antigravity background continuation
/// after `agy_acp_server` returns an early `end_turn` with an error envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AntigravityBackgroundContinuationStatus {
    /// The native SQLite trajectory database is absent or unreadable, so no
    /// background continuation can be observed.
    NoTrajectory,
    /// The native SQLite trajectory database exists, but no in-turn
    /// `ERROR_MESSAGE` step with subsequent continuation steps has been
    /// observed yet.
    NoContinuation,
    /// An in-turn `ERROR_MESSAGE` step was observed and `localharness_external`
    /// has created newer steps after it (or is still running / flushing
    /// transcript output).
    InProgress {
        error_step_idx: i64,
        latest_step_idx: i64,
        active_step_count: i64,
    },
    /// Background continuation reached a subsequent `ERROR_MESSAGE` or failed /
    /// canceled `PLANNER_RESPONSE` with no live steps remaining after it.
    StalledOnError {
        error_step_idx: i64,
        latest_step_idx: i64,
    },
    /// Background continuation reached a terminal `PLANNER_RESPONSE` in
    /// `transcript.jsonl` whose `content` is marked truncated, and
    /// `transcript_full.jsonl` exists on disk but has not flushed
    /// `final_step_idx` yet. Carries the compact `transcript.jsonl` text as a
    /// graceful fallback if `transcript_full.jsonl` never receives the line.
    AwaitingFullTranscriptFlush(AntigravityBackgroundContinuationResult),
    /// Background continuation after `error_step_idx` finished cleanly at a
    /// terminal `PLANNER_RESPONSE` with no tool calls and no live steps
    /// remaining.
    Completed(AntigravityBackgroundContinuationResult),
}

/// Lightweight read-only activity metrics captured on each Antigravity
/// continuation probe so the wait state machine can distinguish active
/// high-thinking or compaction work from a silent stopped backend even before
/// a new SQLite `steps` row or final reply text is committed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AntigravityTrajectoryActivity {
    /// Highest `gen_metadata.idx` observed in the trajectory DB (`-1` if absent).
    pub max_gen_idx: i64,
    /// Number of non-terminal steps in the current turn (`idx > error_step_idx`
    /// once an in-turn error step is observed, or `idx > baseline.turn_max_step_idx`
    /// before one appears).
    pub turn_active_step_count: i64,
    pub transcript_bytes: u64,
    pub transcript_mtime_ns: u128,
    pub full_transcript_bytes: u64,
    pub full_transcript_mtime_ns: u128,
    pub db_bytes: u64,
    pub db_mtime_ns: u128,
    pub wal_bytes: u64,
    pub wal_mtime_ns: u128,
}

impl Default for AntigravityTrajectoryActivity {
    fn default() -> Self {
        Self {
            max_gen_idx: -1,
            turn_active_step_count: 0,
            transcript_bytes: 0,
            transcript_mtime_ns: 0,
            full_transcript_bytes: 0,
            full_transcript_mtime_ns: 0,
            db_bytes: 0,
            db_mtime_ns: 0,
            wal_bytes: 0,
            wal_mtime_ns: 0,
        }
    }
}

impl AntigravityTrajectoryActivity {
    /// Returns `true` when `gen_metadata` recorded at least one new LLM call
    /// since `previous`.
    pub(crate) fn has_gen_activity_since(&self, previous: &Self) -> bool {
        self.max_gen_idx > previous.max_gen_idx
    }

    /// Returns `true` when any trajectory DB, WAL, or transcript file grew or
    /// advanced its modification timestamp since `previous`.
    ///
    /// Uses monotonic `>` checks rather than `!=` so a transient missing/empty
    /// stat result (e.g. during `NoTrajectory` or WAL truncation) is never
    /// mistaken for forward writer progress.
    pub(crate) fn has_file_activity_since(&self, previous: &Self) -> bool {
        self.transcript_bytes > previous.transcript_bytes
            || self.transcript_mtime_ns > previous.transcript_mtime_ns
            || self.full_transcript_bytes > previous.full_transcript_bytes
            || self.full_transcript_mtime_ns > previous.full_transcript_mtime_ns
            || self.db_bytes > previous.db_bytes
            || self.db_mtime_ns > previous.db_mtime_ns
            || self.wal_bytes > previous.wal_bytes
            || self.wal_mtime_ns > previous.wal_mtime_ns
    }

    /// Returns `true` when either `gen_metadata` or on-disk trajectory files
    /// advanced since `previous`.
    pub(crate) fn has_progress_since(&self, previous: &Self) -> bool {
        self.has_gen_activity_since(previous) || self.has_file_activity_since(previous)
    }
}

/// Complete read-only continuation probe snapshot combining step status,
/// compaction/planner classification, error flush state, and disk/DB activity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AntigravityBackgroundContinuationSnapshot {
    pub status: AntigravityBackgroundContinuationStatus,
    /// Highest non-tool `ERROR_MESSAGE` step index observed in this turn.
    pub observed_error_step_idx: Option<i64>,
    /// Whether an in-turn non-tool `ERROR_MESSAGE` has flushed to `transcript.jsonl`.
    pub error_flushed_to_transcript: bool,
    /// Whether the latest post-error step is a compaction (`CHECKPOINT` /
    /// `*COMPACT*`) step, a non-error `PLANNER_RESPONSE` (thinking, tool call,
    /// or awaiting text), or carries explicit thinking content.
    pub latest_step_is_compaction_or_planner: bool,
    pub activity: AntigravityTrajectoryActivity,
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

/// Snapshots the trajectory baseline before dispatching an Antigravity turn
/// and identifies any uncancelled pre-process orphaned `RUNNING` tasks from
/// the immediately preceding turn that the model may still believe are alive.
pub(crate) fn prepare_antigravity_turn_guard(
    gemini_home: &Path,
    native_session_id: &str,
    cached_process_max_step_idx: Option<i64>,
) -> (AntigravityTurnBaseline, Vec<AntigravityOrphanedTask>) {
    let Some(db_path) = trajectory_db_path(gemini_home, native_session_id) else {
        let process_max_step_idx = cached_process_max_step_idx.unwrap_or(-1);
        return (
            AntigravityTurnBaseline {
                process_max_step_idx,
                turn_max_step_idx: process_max_step_idx,
                turn_max_gen_idx: -1,
            },
            Vec::new(),
        );
    };
    let Ok(conn) = open_trajectory_readonly(&db_path) else {
        let process_max_step_idx = cached_process_max_step_idx.unwrap_or(-1);
        return (
            AntigravityTurnBaseline {
                process_max_step_idx,
                turn_max_step_idx: process_max_step_idx,
                turn_max_gen_idx: -1,
            },
            Vec::new(),
        );
    };
    let turn_max_step_idx = conn
        .query_row("SELECT MAX(idx) FROM steps", [], |row| {
            row.get::<_, Option<i64>>(0)
        })
        .ok()
        .flatten()
        .unwrap_or(-1);
    let turn_max_gen_idx = conn
        .query_row("SELECT MAX(idx) FROM gen_metadata", [], |row| {
            row.get::<_, Option<i64>>(0)
        })
        .ok()
        .flatten()
        .unwrap_or(-1);
    let process_max_step_idx = cached_process_max_step_idx.unwrap_or(turn_max_step_idx);
    let baseline = AntigravityTurnBaseline {
        process_max_step_idx,
        turn_max_step_idx,
        turn_max_gen_idx,
    };
    let transcript_path = transcript_jsonl_path(gemini_home, native_session_id);
    let prompt_orphaned_tasks = detect_relevant_orphaned_tasks_for_prompt(
        &conn,
        transcript_path.as_deref(),
        native_session_id,
        baseline,
    );
    (baseline, prompt_orphaned_tasks)
}

/// Formats a concise runtime notice warning Antigravity not to wait on
/// background tasks orphaned by an earlier harness exit.
pub(crate) fn format_antigravity_orphaned_tasks_prompt_notice(
    tasks: &[AntigravityOrphanedTask],
) -> String {
    let mut lines = Vec::with_capacity(tasks.len().min(MAX_PROMPT_ORPHANED_TASKS) + 2);
    lines.push(
        "Runtime notice: The Antigravity harness restarted before this turn. The following background task(s) from the previous process terminated when that process exited and will NEVER send a completion notification, even if `manage_task` still reports them as `RUNNING`:"
            .to_string(),
    );
    for task in tasks
        .iter()
        .rev()
        .take(MAX_PROMPT_ORPHANED_TASKS)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        match task
            .description
            .as_deref()
            .map(str::trim)
            .filter(|desc| !desc.is_empty())
        {
            Some(desc) => {
                let compact = truncate_chars(desc, MAX_ORPHANED_TASK_DESCRIPTION_CHARS);
                lines.push(format!("- `{}` ({compact})", task.task_id));
            }
            None => lines.push(format!("- `{}`", task.task_id)),
        }
    }
    lines.push(
        "Do not stop and wait for these terminated tasks. Inspect their log files if needed, cancel or ignore them, and re-run or continue any unfinished work directly."
            .to_string(),
    );
    lines.join("\n")
}

/// Checks whether the native Antigravity trajectory DB and transcript prove
/// that the current turn finished its latest `PLANNER_RESPONSE` with no live
/// in-process work remaining, while pre-process orphaned `RUNNING` steps
/// (`idx <= baseline.process_max_step_idx`) keep `localharness_external` in
/// `STATE_WAITING_FOR_TASKS`.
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

    if latest_idx <= baseline.turn_max_step_idx
        || latest_step_type != ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE
        || latest_status != ANTIGRAVITY_STEP_STATUS_DONE
    {
        return None;
    }

    // Any non-terminal step created during this live process lifetime (running
    // background command, subagent, timer, or generating response — including
    // one started in an earlier turn of the same live process) means work may
    // genuinely still be in progress and must not be settled early.
    let active_process_steps: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM steps WHERE idx > ?1 AND status NOT IN (?2, ?3, ?4, ?5)",
            rusqlite::params![
                baseline.process_max_step_idx,
                ANTIGRAVITY_STEP_STATUS_DONE,
                ANTIGRAVITY_STEP_STATUS_CLEARED,
                ANTIGRAVITY_STEP_STATUS_CANCELED,
                ANTIGRAVITY_STEP_STATUS_ERROR,
            ],
            |row| row.get(0),
        )
        .ok()?;
    if active_process_steps != 0 {
        return None;
    }

    // Only intervene when at least one pre-process orphaned RUNNING step exists
    // in the trajectory DB, which is the exact condition that causes
    // `localharness_external` to emit `STATE_WAITING_FOR_TASKS` indefinitely.
    let orphaned_tasks =
        load_orphaned_running_tasks(&conn, native_session_id, baseline.process_max_step_idx);
    if orphaned_tasks.is_empty() {
        return None;
    }

    let tail_lines = read_transcript_tail_lines(&transcript_path)?;
    if !transcript_lines_confirm_final_planner_response(&tail_lines, latest_idx) {
        return None;
    }

    let waited_tasks = detect_waited_orphaned_tasks_in_turn(
        &conn,
        &tail_lines,
        &orphaned_tasks,
        baseline.turn_max_step_idx,
        latest_idx,
    );
    let outcome = if waited_tasks.is_empty() {
        AntigravityOrphanedTaskOutcome::Completed
    } else {
        AntigravityOrphanedTaskOutcome::WaitingOnOrphanedTasks(waited_tasks)
    };

    Some(AntigravityOrphanedTaskSettlement {
        baseline_max_step_idx: baseline.turn_max_step_idx,
        latest_step_idx: latest_idx,
        orphaned_running_step_count: orphaned_tasks.len(),
        outcome,
    })
}

#[derive(Debug, Default)]
struct TranscriptStepSummary {
    step_type: Option<String>,
    status: Option<String>,
    has_thinking: bool,
}

impl TranscriptStepSummary {
    fn is_terminal_error_or_canceled(&self) -> bool {
        self.status.as_deref().is_some_and(|status| {
            matches!(
                status.to_ascii_uppercase().as_str(),
                "ERROR" | "CANCELED" | "CANCELLED"
            )
        })
    }

    fn is_terminal_planner_error_or_canceled(&self) -> bool {
        is_planner_transcript_step_type(self.step_type.as_deref())
            && self.is_terminal_error_or_canceled()
    }

    fn is_non_terminal(&self) -> bool {
        self.status.as_deref().is_some_and(|status| {
            !matches!(
                status.to_ascii_uppercase().as_str(),
                "DONE" | "CLEARED" | "CANCELED" | "CANCELLED" | "ERROR"
            )
        })
    }

    fn is_compaction_or_planner(&self) -> bool {
        if self.is_terminal_error_or_canceled() {
            return false;
        }
        is_compaction_transcript_step_type(self.step_type.as_deref())
            || is_planner_transcript_step_type(self.step_type.as_deref())
            || self.has_thinking
    }
}

fn sqlite_wal_path(db_path: &Path) -> PathBuf {
    let mut os = db_path.as_os_str().to_os_string();
    os.push("-wal");
    PathBuf::from(os)
}

fn file_activity_fingerprint(path: &Path) -> (u64, u128) {
    let Ok(meta) = std::fs::metadata(path) else {
        return (0, 0);
    };
    let len = meta.len();
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|mtime| mtime.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |dur| dur.as_nanos());
    (len, mtime_ns)
}

fn capture_file_activity(
    db_path: Option<&Path>,
    transcript_path: Option<&Path>,
    full_transcript_path: Option<&Path>,
) -> AntigravityTrajectoryActivity {
    let (transcript_bytes, transcript_mtime_ns) = transcript_path
        .map(file_activity_fingerprint)
        .unwrap_or((0, 0));
    let (full_transcript_bytes, full_transcript_mtime_ns) = full_transcript_path
        .map(file_activity_fingerprint)
        .unwrap_or((0, 0));
    let (db_bytes, db_mtime_ns) = db_path.map(file_activity_fingerprint).unwrap_or((0, 0));
    let (wal_bytes, wal_mtime_ns) = db_path
        .map(sqlite_wal_path)
        .as_deref()
        .map(file_activity_fingerprint)
        .unwrap_or((0, 0));
    AntigravityTrajectoryActivity {
        max_gen_idx: -1,
        turn_active_step_count: 0,
        transcript_bytes,
        transcript_mtime_ns,
        full_transcript_bytes,
        full_transcript_mtime_ns,
        db_bytes,
        db_mtime_ns,
        wal_bytes,
        wal_mtime_ns,
    }
}

fn is_compaction_transcript_step_type(step_type: Option<&str>) -> bool {
    step_type.is_some_and(|kind| {
        let upper = kind.to_ascii_uppercase();
        upper == "CHECKPOINT" || upper.contains("COMPACT")
    })
}

fn is_planner_transcript_step_type(step_type: Option<&str>) -> bool {
    step_type.is_some_and(|kind| kind.eq_ignore_ascii_case("PLANNER_RESPONSE"))
}

fn entry_has_non_empty_thinking(entry: &Value) -> bool {
    for key in ["thinking", "thought", "thoughts"] {
        match entry.get(key) {
            Some(Value::String(text)) if !text.trim().is_empty() => return true,
            Some(Value::Array(items)) if !items.is_empty() => return true,
            _ => {}
        }
    }
    false
}

/// Inspects Antigravity's native SQLite trajectory database and JSONL
/// transcripts strictly read-only to determine whether `localharness_external`
/// auto-continued in the background after `agy_acp_server` returned an early
/// `end_turn` error envelope (such as Google RPC 400 `INVALID_ARGUMENT`).
///
/// Historical `ERROR_MESSAGE` rows at or before `baseline.turn_max_step_idx`
/// are strictly ignored. When the final `PLANNER_RESPONSE` in `transcript.jsonl`
/// marks `"content"` in `truncated_fields`, this function reads the full
/// untruncated content for that `step_index` from sibling `transcript_full.jsonl`.
pub(crate) fn inspect_antigravity_background_continuation_snapshot(
    gemini_home: &Path,
    native_session_id: &str,
    baseline: AntigravityTurnBaseline,
) -> AntigravityBackgroundContinuationSnapshot {
    let db_path = trajectory_db_path(gemini_home, native_session_id);
    let transcript_path = transcript_jsonl_path(gemini_home, native_session_id);
    let full_transcript_path = transcript_full_jsonl_path(gemini_home, native_session_id);
    let mut activity = capture_file_activity(
        db_path.as_deref(),
        transcript_path.as_deref(),
        full_transcript_path.as_deref(),
    );

    let Some(db_path) = db_path else {
        return AntigravityBackgroundContinuationSnapshot {
            status: AntigravityBackgroundContinuationStatus::NoTrajectory,
            observed_error_step_idx: None,
            error_flushed_to_transcript: false,
            latest_step_is_compaction_or_planner: false,
            activity,
        };
    };
    let Ok(conn) = open_trajectory_readonly(&db_path) else {
        return AntigravityBackgroundContinuationSnapshot {
            status: AntigravityBackgroundContinuationStatus::NoTrajectory,
            observed_error_step_idx: None,
            error_flushed_to_transcript: false,
            latest_step_is_compaction_or_planner: false,
            activity,
        };
    };

    activity.max_gen_idx = conn
        .query_row("SELECT MAX(idx) FROM gen_metadata", [], |row| {
            row.get::<_, Option<i64>>(0)
        })
        .ok()
        .flatten()
        .unwrap_or(-1);
    activity.turn_active_step_count = conn
        .query_row(
            "SELECT COUNT(*) FROM steps WHERE idx > ?1 AND status NOT IN (?2, ?3, ?4, ?5)",
            rusqlite::params![
                baseline.turn_max_step_idx,
                ANTIGRAVITY_STEP_STATUS_DONE,
                ANTIGRAVITY_STEP_STATUS_CLEARED,
                ANTIGRAVITY_STEP_STATUS_CANCELED,
                ANTIGRAVITY_STEP_STATUS_ERROR,
            ],
            |row| row.get::<_, i64>(0),
        )
        .ok()
        .unwrap_or(0);

    let Ok(Some((latest_idx, latest_step_type, latest_status))) = conn
        .query_row(
            "SELECT idx, step_type, status FROM steps ORDER BY idx DESC LIMIT 1",
            [],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()
    else {
        return AntigravityBackgroundContinuationSnapshot {
            status: AntigravityBackgroundContinuationStatus::NoContinuation,
            observed_error_step_idx: None,
            error_flushed_to_transcript: false,
            latest_step_is_compaction_or_planner: false,
            activity,
        };
    };

    if latest_idx <= baseline.turn_max_step_idx {
        return AntigravityBackgroundContinuationSnapshot {
            status: AntigravityBackgroundContinuationStatus::NoContinuation,
            observed_error_step_idx: None,
            error_flushed_to_transcript: false,
            latest_step_is_compaction_or_planner: false,
            activity,
        };
    }

    let tail_lines = transcript_path
        .as_deref()
        .and_then(read_transcript_tail_lines);
    let mut ignored_tool_error_indices = HashSet::new();
    let mut transcript_error_indices = HashSet::new();
    let mut min_error_idx: Option<i64> = None;
    let mut max_error_idx: Option<i64> = None;
    let mut latest_transcript_by_step: HashMap<i64, TranscriptStepSummary> = HashMap::new();
    if let Some(lines) = tail_lines.as_deref() {
        for line in lines.iter().rev().take(TRANSCRIPT_TAIL_SCAN_LINES) {
            let Ok(entry) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let Some(step_idx) = entry.get("step_index").and_then(Value::as_i64) else {
                continue;
            };
            if step_idx <= baseline.turn_max_step_idx {
                continue;
            }
            let step_type = entry
                .get("type")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            let status = entry
                .get("status")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            latest_transcript_by_step
                .entry(step_idx)
                .or_insert_with(|| TranscriptStepSummary {
                    step_type: step_type.clone(),
                    status,
                    has_thinking: entry_has_non_empty_thinking(&entry),
                });
            if step_type.as_deref() == Some("ERROR_MESSAGE") {
                if is_tool_execution_error_transcript_entry(&entry) {
                    ignored_tool_error_indices.insert(step_idx);
                } else {
                    transcript_error_indices.insert(step_idx);
                    min_error_idx = Some(min_error_idx.map_or(step_idx, |cur| cur.min(step_idx)));
                    max_error_idx = Some(max_error_idx.map_or(step_idx, |cur| cur.max(step_idx)));
                }
            }
        }
    }

    if let Ok(mut stmt) =
        conn.prepare("SELECT idx FROM steps WHERE idx > ?1 AND step_type = ?2 ORDER BY idx ASC")
        && let Ok(rows) = stmt.query_map(
            rusqlite::params![
                baseline.turn_max_step_idx,
                ANTIGRAVITY_STEP_TYPE_ERROR_MESSAGE
            ],
            |row| row.get::<_, i64>(0),
        )
    {
        for step_idx in rows.flatten() {
            if ignored_tool_error_indices.contains(&step_idx) {
                continue;
            }
            min_error_idx = Some(min_error_idx.map_or(step_idx, |cur| cur.min(step_idx)));
            max_error_idx = Some(max_error_idx.map_or(step_idx, |cur| cur.max(step_idx)));
        }
    }

    let Some(error_step_idx) = max_error_idx else {
        return AntigravityBackgroundContinuationSnapshot {
            status: AntigravityBackgroundContinuationStatus::NoContinuation,
            observed_error_step_idx: None,
            error_flushed_to_transcript: false,
            latest_step_is_compaction_or_planner: false,
            activity,
        };
    };
    let first_error_step_idx = min_error_idx.unwrap_or(error_step_idx);
    let error_flushed_to_transcript = transcript_error_indices.contains(&error_step_idx);

    let transcript_latest_post_error_idx = latest_transcript_by_step
        .iter()
        .filter(|(step_idx, summary)| {
            **step_idx > error_step_idx && summary.step_type.as_deref() != Some("ERROR_MESSAGE")
        })
        .map(|(step_idx, _)| *step_idx)
        .max();
    let effective_latest_idx =
        latest_idx.max(transcript_latest_post_error_idx.unwrap_or(latest_idx));

    if effective_latest_idx <= error_step_idx {
        // Once an in-turn error step is observed, pre-error abandoned RUNNING
        // steps must not keep extending the post-error probe window.
        activity.turn_active_step_count = 0;
        let has_progress_between_errors = error_step_idx > first_error_step_idx
            && conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM steps WHERE idx > ?1 AND idx < ?2 AND step_type != ?3)",
                    rusqlite::params![
                        first_error_step_idx,
                        error_step_idx,
                        ANTIGRAVITY_STEP_TYPE_ERROR_MESSAGE
                    ],
                    |row| row.get::<_, bool>(0),
                )
                .unwrap_or(false);
        let status = if has_progress_between_errors {
            AntigravityBackgroundContinuationStatus::StalledOnError {
                error_step_idx,
                latest_step_idx: latest_idx,
            }
        } else {
            AntigravityBackgroundContinuationStatus::NoContinuation
        };
        return AntigravityBackgroundContinuationSnapshot {
            status,
            observed_error_step_idx: Some(error_step_idx),
            error_flushed_to_transcript,
            latest_step_is_compaction_or_planner: false,
            activity,
        };
    }

    let sqlite_active_step_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM steps WHERE idx > ?1 AND status NOT IN (?2, ?3, ?4, ?5)",
            rusqlite::params![
                error_step_idx,
                ANTIGRAVITY_STEP_STATUS_DONE,
                ANTIGRAVITY_STEP_STATUS_CLEARED,
                ANTIGRAVITY_STEP_STATUS_CANCELED,
                ANTIGRAVITY_STEP_STATUS_ERROR,
            ],
            |row| row.get(0),
        )
        .ok()
        .unwrap_or(1);
    let transcript_only_active_count = latest_transcript_by_step
        .iter()
        .filter(|(step_idx, summary)| {
            **step_idx > latest_idx && **step_idx > error_step_idx && summary.is_non_terminal()
        })
        .count() as i64;
    let active_step_count = sqlite_active_step_count.saturating_add(transcript_only_active_count);
    activity.turn_active_step_count = active_step_count;

    let latest_step_is_compaction_or_planner = if effective_latest_idx > latest_idx {
        latest_transcript_by_step
            .get(&effective_latest_idx)
            .is_some_and(TranscriptStepSummary::is_compaction_or_planner)
    } else {
        let sqlite_is_planner = latest_step_type == ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE
            && !matches!(
                latest_status,
                ANTIGRAVITY_STEP_STATUS_ERROR | ANTIGRAVITY_STEP_STATUS_CANCELED
            );
        sqlite_is_planner
            || latest_transcript_by_step
                .get(&latest_idx)
                .is_some_and(TranscriptStepSummary::is_compaction_or_planner)
    };

    let make_snapshot = |status| AntigravityBackgroundContinuationSnapshot {
        status,
        observed_error_step_idx: Some(error_step_idx),
        error_flushed_to_transcript,
        latest_step_is_compaction_or_planner,
        activity,
    };

    if active_step_count > 0 {
        return make_snapshot(AntigravityBackgroundContinuationStatus::InProgress {
            error_step_idx,
            latest_step_idx: effective_latest_idx,
            active_step_count,
        });
    }

    if effective_latest_idx > latest_idx {
        if latest_transcript_by_step
            .get(&effective_latest_idx)
            .is_some_and(TranscriptStepSummary::is_terminal_planner_error_or_canceled)
        {
            return make_snapshot(AntigravityBackgroundContinuationStatus::StalledOnError {
                error_step_idx,
                latest_step_idx: effective_latest_idx,
            });
        }
        return make_snapshot(AntigravityBackgroundContinuationStatus::InProgress {
            error_step_idx,
            latest_step_idx: effective_latest_idx,
            active_step_count: 0,
        });
    }

    if latest_step_type == ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE
        && matches!(
            latest_status,
            ANTIGRAVITY_STEP_STATUS_ERROR | ANTIGRAVITY_STEP_STATUS_CANCELED
        )
    {
        return make_snapshot(AntigravityBackgroundContinuationStatus::StalledOnError {
            error_step_idx,
            latest_step_idx: latest_idx,
        });
    }

    if latest_step_type != ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE
        || latest_status != ANTIGRAVITY_STEP_STATUS_DONE
    {
        return make_snapshot(AntigravityBackgroundContinuationStatus::InProgress {
            error_step_idx,
            latest_step_idx: latest_idx,
            active_step_count: 0,
        });
    }

    let Some(lines) = tail_lines.as_deref() else {
        return make_snapshot(AntigravityBackgroundContinuationStatus::InProgress {
            error_step_idx,
            latest_step_idx: latest_idx,
            active_step_count: 0,
        });
    };

    let Some(entry) = extract_final_planner_response_from_transcript_lines(lines, latest_idx)
    else {
        return make_snapshot(AntigravityBackgroundContinuationStatus::InProgress {
            error_step_idx,
            latest_step_idx: latest_idx,
            active_step_count: 0,
        });
    };

    let compact_content = entry
        .get("content")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .filter(|text| !text.trim().is_empty());

    let (final_text, read_from_full_transcript) = if entry_has_truncated_field(&entry, "content") {
        if let Some(full_content) = full_transcript_path
            .as_deref()
            .and_then(|path| {
                read_transcript_step_entry(path, latest_idx, TRANSCRIPT_FULL_TAIL_MAX_BYTES)
            })
            .and_then(|full_entry| {
                full_entry
                    .get("content")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
            })
            .filter(|text| !text.trim().is_empty())
        {
            (Some(full_content), true)
        } else if full_transcript_path.as_deref().is_some_and(Path::exists) {
            // `transcript_full.jsonl` exists on disk but has not flushed
            // `latest_idx` yet; keep polling briefly, with the compact text
            // available as a bounded-grace fallback if the full file never
            // receives this step.
            return match compact_content {
                Some(fallback_text) => make_snapshot(
                    AntigravityBackgroundContinuationStatus::AwaitingFullTranscriptFlush(
                        AntigravityBackgroundContinuationResult {
                            error_step_idx,
                            final_step_idx: latest_idx,
                            final_text: fallback_text,
                            read_from_full_transcript: false,
                        },
                    ),
                ),
                None => make_snapshot(AntigravityBackgroundContinuationStatus::InProgress {
                    error_step_idx,
                    latest_step_idx: latest_idx,
                    active_step_count: 0,
                }),
            };
        } else {
            (compact_content, false)
        }
    } else {
        (compact_content, false)
    };

    let Some(final_text) = final_text else {
        return make_snapshot(AntigravityBackgroundContinuationStatus::InProgress {
            error_step_idx,
            latest_step_idx: latest_idx,
            active_step_count: 0,
        });
    };

    make_snapshot(AntigravityBackgroundContinuationStatus::Completed(
        AntigravityBackgroundContinuationResult {
            error_step_idx,
            final_step_idx: latest_idx,
            final_text,
            read_from_full_transcript,
        },
    ))
}

#[cfg(test)]
pub(crate) fn inspect_antigravity_background_continuation(
    gemini_home: &Path,
    native_session_id: &str,
    baseline: AntigravityTurnBaseline,
) -> AntigravityBackgroundContinuationStatus {
    inspect_antigravity_background_continuation_snapshot(gemini_home, native_session_id, baseline)
        .status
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

/// Sums per-LLM-call token usage persisted in Antigravity's native trajectory
/// `gen_metadata` table for all rows recorded after `baseline_max_gen_idx`.
///
/// Used strictly as a read-only fallback when an Antigravity turn finishes or
/// aborts without a `session/prompt` `usage` payload (for example after
/// orphaned-task settlement, user cancellation, or transport failure).
///
/// Leaves `api_requests` as `None` to match normal Antigravity `session/prompt`
/// usage reporting so aggregate request-count completeness stays uniform.
pub(crate) fn read_antigravity_turn_usage_since(
    gemini_home: &Path,
    native_session_id: &str,
    baseline_max_gen_idx: i64,
) -> Option<AgentUsageTokenValues> {
    let db_path = trajectory_db_path(gemini_home, native_session_id)?;
    let conn = open_trajectory_readonly(&db_path).ok()?;
    let mut stmt = conn
        .prepare(
            "SELECT data FROM gen_metadata WHERE idx > ?1 AND data IS NOT NULL ORDER BY idx ASC",
        )
        .ok()?;
    let mut rows = stmt.query(rusqlite::params![baseline_max_gen_idx]).ok()?;

    let mut found_any = false;
    let mut input_tokens = 0_u64;
    let mut output_tokens = 0_u64;
    let mut cached_read_tokens = 0_u64;
    let mut cached_write_tokens = 0_u64;
    let mut thought_tokens = 0_u64;

    while let Ok(Some(row)) = rows.next() {
        let Some(blob) = row.get_ref(0).ok().and_then(|value| value.as_blob().ok()) else {
            continue;
        };
        let Some(row_usage) = decode_gen_metadata_usage(blob) else {
            continue;
        };
        found_any = true;
        input_tokens = input_tokens.saturating_add(row_usage.input_tokens);
        output_tokens = output_tokens.saturating_add(row_usage.output_tokens);
        cached_read_tokens = cached_read_tokens.saturating_add(row_usage.cached_read_tokens);
        cached_write_tokens = cached_write_tokens.saturating_add(row_usage.cached_write_tokens);
        thought_tokens = thought_tokens.saturating_add(row_usage.thought_tokens);
    }

    if !found_any {
        return None;
    }

    let total_tokens = input_tokens
        .saturating_add(output_tokens)
        .saturating_add(cached_read_tokens)
        .saturating_add(cached_write_tokens);
    if total_tokens == 0 && thought_tokens == 0 {
        return None;
    }

    let values = AgentUsageTokenValues {
        total_tokens: Some(total_tokens),
        input_tokens: Some(input_tokens),
        output_tokens: Some(output_tokens),
        cached_read_tokens: Some(cached_read_tokens),
        cached_write_tokens: (cached_write_tokens > 0).then_some(cached_write_tokens),
        thought_tokens: (thought_tokens > 0).then_some(thought_tokens),
    };
    values.validate().then_some(values)
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct DecodedGenMetadataUsage {
    input_tokens: u64,
    output_tokens: u64,
    cached_read_tokens: u64,
    cached_write_tokens: u64,
    thought_tokens: u64,
}

/// Decodes `gen_metadata.data` protobuf blobs:
/// - top-level field 1 (bytes): generation envelope
///   - inner field 4 (bytes): usage summary (appears before large prompt fields)
///     - field 2 (varint): uncached `input_tokens`
///     - field 3 (varint): `output_tokens` (includes `thought_tokens`)
///     - field 5 (varint): `cached_read_tokens`
///     - field 6 (varint): `cached_write_tokens`
///     - field 10 (varint): `thought_tokens`
///
/// Returns immediately once field 1 -> field 4 is parsed so multi-megabyte
/// trailing prompt payloads do not need to be scanned.
fn decode_gen_metadata_usage(bytes: &[u8]) -> Option<DecodedGenMetadataUsage> {
    let mut cursor = 0;
    while cursor < bytes.len() {
        let tag = read_proto_varint(bytes, &mut cursor)?;
        let field_number = tag >> 3;
        let wire_type = tag & 0x07;
        if field_number == 1 && wire_type == 2 {
            let inner = read_proto_bytes(bytes, &mut cursor)?;
            return decode_gen_metadata_inner_usage(inner);
        }
        if !skip_proto_field(bytes, &mut cursor, wire_type) {
            return None;
        }
    }
    None
}

fn decode_gen_metadata_inner_usage(bytes: &[u8]) -> Option<DecodedGenMetadataUsage> {
    let mut cursor = 0;
    while cursor < bytes.len() {
        let tag = read_proto_varint(bytes, &mut cursor)?;
        let field_number = tag >> 3;
        let wire_type = tag & 0x07;
        if field_number == 4 && wire_type == 2 {
            let usage_bytes = read_proto_bytes(bytes, &mut cursor)?;
            return decode_gen_metadata_usage_fields(usage_bytes);
        }
        if !skip_proto_field(bytes, &mut cursor, wire_type) {
            return None;
        }
    }
    None
}

fn decode_gen_metadata_usage_fields(bytes: &[u8]) -> Option<DecodedGenMetadataUsage> {
    let mut usage = DecodedGenMetadataUsage::default();
    let mut saw_any = false;
    let mut cursor = 0;
    while cursor < bytes.len() {
        let tag = read_proto_varint(bytes, &mut cursor)?;
        let field_number = tag >> 3;
        let wire_type = tag & 0x07;
        if wire_type == 0 {
            let value = read_proto_varint(bytes, &mut cursor)?;
            match field_number {
                2 => {
                    usage.input_tokens = value;
                    saw_any = true;
                }
                3 => {
                    usage.output_tokens = value;
                    saw_any = true;
                }
                5 => {
                    usage.cached_read_tokens = value;
                    saw_any = true;
                }
                6 => {
                    usage.cached_write_tokens = value;
                    saw_any = true;
                }
                10 => {
                    usage.thought_tokens = value;
                    saw_any = true;
                }
                _ => {}
            }
        } else if !skip_proto_field(bytes, &mut cursor, wire_type) {
            break;
        }
    }
    saw_any.then_some(usage)
}

fn skip_proto_field(bytes: &[u8], cursor: &mut usize, wire_type: u64) -> bool {
    match wire_type {
        0 => read_proto_varint(bytes, cursor).is_some(),
        1 => {
            if cursor.saturating_add(8) > bytes.len() {
                return false;
            }
            *cursor += 8;
            true
        }
        2 => read_proto_bytes(bytes, cursor).is_some(),
        5 => {
            if cursor.saturating_add(4) > bytes.len() {
                return false;
            }
            *cursor += 4;
            true
        }
        _ => false,
    }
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
    tool_name: Option<String>,
    arguments_json: Option<String>,
}

#[derive(Debug, Default)]
struct DecodedTaskDetails {
    task_id: Option<String>,
    command: Option<String>,
    summary: Option<String>,
}

impl DecodedTaskDetails {
    fn description(&self) -> Option<String> {
        self.summary
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .or_else(|| {
                self.command
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
            })
            .map(ToString::to_string)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ManageTaskAction {
    List,
    Status(String),
    Kill(String),
}

impl ManageTaskAction {
    fn sort_rank(&self) -> u8 {
        match self {
            Self::List => 0,
            Self::Status(_) => 1,
            Self::Kill(_) => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ManageTaskCall {
    step_idx: i64,
    action: ManageTaskAction,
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

    fn manage_task_action(&self) -> Option<ManageTaskAction> {
        if self.tool_name.as_deref() != Some("manage_task") {
            return None;
        }
        let args_json = self.arguments_json.as_deref()?;
        let parsed = serde_json::from_str::<Value>(args_json).ok()?;
        parse_manage_task_action_from_args(&parsed)
    }
}

/// Decodes the fields of `cortex.CortexStepMetadata` relevant to tool call
/// descriptions and task management inspection:
/// - field 4: `tool_call` (`ChatToolCall`: field 1 `id`, field 2 `name`, field 3 `arguments_json`)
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
                    2 => {
                        if let Ok(text) = std::str::from_utf8(slice) {
                            let trimmed = text.trim();
                            if !trimmed.is_empty() {
                                parsed.tool_name = Some(trimmed.to_string());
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

/// Decodes Antigravity's `steps.task_details` protobuf blob:
/// - field 1: `task_id` (`<session_id>/task-<idx>`)
/// - field 4: `command`
/// - field 7: `summary`
fn decode_task_details(bytes: &[u8]) -> DecodedTaskDetails {
    let mut parsed = DecodedTaskDetails::default();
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
                if let Ok(text) = std::str::from_utf8(slice) {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        match field_number {
                            1 => parsed.task_id = Some(trimmed.to_string()),
                            4 => parsed.command = Some(trimmed.to_string()),
                            7 => parsed.summary = Some(trimmed.to_string()),
                            _ => {}
                        }
                    }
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

fn steps_table_optional_columns(conn: &Connection) -> (bool, bool) {
    let Ok(mut stmt) = conn.prepare("PRAGMA table_info(steps)") else {
        return (false, false);
    };
    let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(1)) else {
        return (false, false);
    };
    let mut has_metadata = false;
    let mut has_task_details = false;
    for name in rows.flatten() {
        if name == "metadata" {
            has_metadata = true;
        } else if name == "task_details" {
            has_task_details = true;
        }
    }
    (has_metadata, has_task_details)
}

fn load_orphaned_running_tasks(
    conn: &Connection,
    native_session_id: &str,
    process_max_step_idx: i64,
) -> Vec<AntigravityOrphanedTask> {
    if process_max_step_idx < 0 {
        return Vec::new();
    }
    let (has_metadata, has_task_details) = steps_table_optional_columns(conn);
    let sql = match (has_metadata, has_task_details) {
        (true, true) => {
            "SELECT idx, metadata, task_details FROM steps WHERE idx <= ?1 AND status = ?2 ORDER BY idx ASC"
        }
        (true, false) => {
            "SELECT idx, metadata, NULL FROM steps WHERE idx <= ?1 AND status = ?2 ORDER BY idx ASC"
        }
        (false, true) => {
            "SELECT idx, NULL, task_details FROM steps WHERE idx <= ?1 AND status = ?2 ORDER BY idx ASC"
        }
        (false, false) => {
            "SELECT idx, NULL, NULL FROM steps WHERE idx <= ?1 AND status = ?2 ORDER BY idx ASC"
        }
    };
    let Ok(mut stmt) = conn.prepare(sql) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(
        rusqlite::params![process_max_step_idx, ANTIGRAVITY_STEP_STATUS_RUNNING],
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<Vec<u8>>>(1)?,
                row.get::<_, Option<Vec<u8>>>(2)?,
            ))
        },
    ) else {
        return Vec::new();
    };

    rows.flatten()
        .map(|(step_idx, metadata, task_details)| {
            let decoded_task = task_details
                .as_deref()
                .map(decode_task_details)
                .unwrap_or_default();
            let task_id = decoded_task
                .task_id
                .clone()
                .unwrap_or_else(|| format!("{native_session_id}/task-{step_idx}"));
            let description = decoded_task.description().or_else(|| {
                metadata
                    .as_deref()
                    .and_then(|bytes| decode_step_metadata(bytes).description())
            });
            AntigravityOrphanedTask {
                step_idx,
                task_id,
                description,
            }
        })
        .collect()
}

fn detect_relevant_orphaned_tasks_for_prompt(
    conn: &Connection,
    transcript_path: Option<&Path>,
    native_session_id: &str,
    baseline: AntigravityTurnBaseline,
) -> Vec<AntigravityOrphanedTask> {
    let orphaned_tasks =
        load_orphaned_running_tasks(conn, native_session_id, baseline.process_max_step_idx);
    if orphaned_tasks.is_empty() {
        return Vec::new();
    }
    let min_orphan_idx = orphaned_tasks
        .iter()
        .map(|task| task.step_idx)
        .min()
        .unwrap_or(0);
    let last_user_input_idx = conn
        .query_row(
            "SELECT MAX(idx) FROM steps WHERE idx <= ?1 AND step_type = ?2",
            rusqlite::params![baseline.turn_max_step_idx, ANTIGRAVITY_STEP_TYPE_USER_INPUT],
            |row| row.get::<_, Option<i64>>(0),
        )
        .ok()
        .flatten()
        .unwrap_or(-1);

    let tail_lines = transcript_path.and_then(read_transcript_tail_lines);
    let manage_calls = collect_manage_task_calls(
        conn,
        tail_lines.as_deref(),
        min_orphan_idx,
        baseline.turn_max_step_idx,
    );

    let mut killed_orphan_steps = HashSet::new();
    let mut recently_queried_steps = HashSet::new();
    let mut recently_listed = false;
    for call in &manage_calls {
        match &call.action {
            ManageTaskAction::Kill(task_id) => {
                for orphan in &orphaned_tasks {
                    if call.step_idx > orphan.step_idx && task_id_matches_orphan(task_id, orphan) {
                        killed_orphan_steps.insert(orphan.step_idx);
                    }
                }
            }
            ManageTaskAction::Status(task_id) if call.step_idx > last_user_input_idx => {
                for orphan in &orphaned_tasks {
                    if task_id_matches_orphan(task_id, orphan) {
                        recently_queried_steps.insert(orphan.step_idx);
                    }
                }
            }
            ManageTaskAction::List if call.step_idx > last_user_input_idx => {
                recently_listed = true;
            }
            _ => {}
        }
    }

    orphaned_tasks
        .into_iter()
        .filter(|orphan| !killed_orphan_steps.contains(&orphan.step_idx))
        .filter(|orphan| {
            orphan.step_idx > last_user_input_idx
                || recently_queried_steps.contains(&orphan.step_idx)
                || recently_listed
        })
        .collect()
}

fn detect_waited_orphaned_tasks_in_turn(
    conn: &Connection,
    tail_lines: &[String],
    orphaned_tasks: &[AntigravityOrphanedTask],
    turn_max_step_idx: i64,
    latest_step_idx: i64,
) -> Vec<AntigravityOrphanedTask> {
    let manage_calls =
        collect_manage_task_calls(conn, Some(tail_lines), turn_max_step_idx, latest_step_idx);
    if manage_calls.is_empty() {
        return Vec::new();
    }

    let mut waited_status_steps: HashMap<i64, i64> = HashMap::new();
    let mut last_list_step_idx: Option<i64> = None;
    let mut killed_any_after_list = false;

    for call in &manage_calls {
        match &call.action {
            ManageTaskAction::List => {
                last_list_step_idx = Some(call.step_idx);
                killed_any_after_list = false;
            }
            ManageTaskAction::Status(task_id) => {
                for orphan in orphaned_tasks {
                    if task_id_matches_orphan(task_id, orphan) {
                        waited_status_steps.insert(orphan.step_idx, call.step_idx);
                    }
                }
            }
            ManageTaskAction::Kill(task_id) => {
                if last_list_step_idx.is_some_and(|list_idx| call.step_idx >= list_idx) {
                    killed_any_after_list = true;
                }
                for orphan in orphaned_tasks {
                    if task_id_matches_orphan(task_id, orphan) {
                        waited_status_steps.remove(&orphan.step_idx);
                    }
                }
            }
        }
    }

    if !waited_status_steps.is_empty() {
        let still_waiting = orphaned_tasks
            .iter()
            .filter(|orphan| {
                waited_status_steps
                    .get(&orphan.step_idx)
                    .is_some_and(|&status_idx| {
                        !has_run_command_after(conn, tail_lines, status_idx, latest_step_idx)
                    })
            })
            .cloned()
            .collect::<Vec<_>>();
        if !still_waiting.is_empty() {
            return still_waiting;
        }
    }

    if let Some(list_step_idx) = last_list_step_idx
        && !killed_any_after_list
        && !has_run_command_after(conn, tail_lines, list_step_idx, latest_step_idx)
    {
        return orphaned_tasks.to_vec();
    }

    Vec::new()
}

fn collect_manage_task_calls(
    conn: &Connection,
    tail_lines: Option<&[String]>,
    after_step_idx: i64,
    through_step_idx: i64,
) -> Vec<ManageTaskCall> {
    let mut calls = Vec::new();
    let (has_metadata, _) = steps_table_optional_columns(conn);
    if has_metadata
        && let Ok(mut stmt) = conn.prepare(
            "SELECT idx, metadata FROM steps WHERE idx > ?1 AND idx <= ?2 AND step_type = ?3 AND metadata IS NOT NULL ORDER BY idx ASC",
        )
        && let Ok(rows) = stmt.query_map(
            rusqlite::params![after_step_idx, through_step_idx, ANTIGRAVITY_STEP_TYPE_GENERIC],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?)),
        )
    {
        for (step_idx, metadata) in rows.flatten() {
            if let Some(action) = decode_step_metadata(&metadata).manage_task_action() {
                calls.push(ManageTaskCall { step_idx, action });
            }
        }
    }

    if let Some(lines) = tail_lines {
        for line in lines.iter().rev().take(TRANSCRIPT_TAIL_SCAN_LINES) {
            let Ok(entry) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let Some(step_idx) = entry.get("step_index").and_then(Value::as_i64) else {
                continue;
            };
            if step_idx <= after_step_idx || step_idx > through_step_idx {
                continue;
            }
            if let Some(tool_calls) = entry.get("tool_calls").and_then(Value::as_array) {
                for tool_call in tool_calls {
                    if tool_call.get("name").and_then(Value::as_str) != Some("manage_task") {
                        continue;
                    }
                    if let Some(args) = tool_call.get("args")
                        && let Some(action) = parse_manage_task_action_from_args(args)
                    {
                        calls.push(ManageTaskCall { step_idx, action });
                    }
                }
            }
        }
    }

    calls.sort_by_key(|call| (call.step_idx, call.action.sort_rank()));
    calls
}

fn has_run_command_after(
    conn: &Connection,
    tail_lines: &[String],
    after_step_idx: i64,
    through_step_idx: i64,
) -> bool {
    if let Ok(count) = conn.query_row(
        "SELECT COUNT(*) FROM steps WHERE idx > ?1 AND idx <= ?2 AND step_type = ?3",
        rusqlite::params![
            after_step_idx,
            through_step_idx,
            ANTIGRAVITY_STEP_TYPE_RUN_COMMAND
        ],
        |row| row.get::<_, i64>(0),
    ) && count > 0
    {
        return true;
    }
    for line in tail_lines.iter().rev().take(TRANSCRIPT_TAIL_SCAN_LINES) {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(step_idx) = entry.get("step_index").and_then(Value::as_i64) else {
            continue;
        };
        if step_idx <= after_step_idx || step_idx > through_step_idx {
            continue;
        }
        if entry.get("type").and_then(Value::as_str) == Some("RUN_COMMAND") {
            return true;
        }
    }
    false
}

fn parse_manage_task_action_from_args(args: &Value) -> Option<ManageTaskAction> {
    let object = args.as_object()?;
    let action = ["Action", "action"]
        .iter()
        .find_map(|key| object.get(*key).and_then(parse_tool_arg_str))?;
    let task_id = ["TaskId", "task_id", "taskId"]
        .iter()
        .find_map(|key| object.get(*key).and_then(parse_tool_arg_str));
    match action.to_ascii_lowercase().as_str() {
        "list" => Some(ManageTaskAction::List),
        "status" => task_id.map(ManageTaskAction::Status),
        "kill" => task_id.map(ManageTaskAction::Kill),
        _ => None,
    }
}

/// Decodes string tool arguments from either standard JSON (`"status"`) or
/// Antigravity's double-encoded compact transcript form (`"\"status\""`).
fn parse_tool_arg_str(value: &Value) -> Option<String> {
    let raw = value.as_str()?.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.starts_with('"')
        && raw.ends_with('"')
        && let Ok(unquoted) = serde_json::from_str::<String>(raw)
    {
        let trimmed = unquoted.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    Some(raw.to_string())
}

fn task_id_matches_orphan(candidate: &str, orphan: &AntigravityOrphanedTask) -> bool {
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed == orphan.task_id {
        return true;
    }
    let short = format!("task-{}", orphan.step_idx);
    trimmed == short || trimmed.ends_with(&format!("/{short}"))
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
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

fn resolve_antigravity_data_file<F>(gemini_home: &Path, build_path: F) -> PathBuf
where
    F: Fn(&str) -> PathBuf,
{
    for subdir in ANTIGRAVITY_DATA_SUBDIRS {
        let candidate = gemini_home.join(build_path(subdir));
        if candidate.is_file() {
            return candidate;
        }
    }
    gemini_home.join(build_path(ANTIGRAVITY_CLI_SUBDIR))
}

fn trajectory_db_path(gemini_home: &Path, native_session_id: &str) -> Option<PathBuf> {
    if !is_safe_session_id(native_session_id) {
        return None;
    }
    Some(resolve_antigravity_data_file(gemini_home, |subdir| {
        PathBuf::from(subdir)
            .join(CONVERSATIONS_SUBDIR)
            .join(format!("{native_session_id}.db"))
    }))
}

fn transcript_jsonl_path(gemini_home: &Path, native_session_id: &str) -> Option<PathBuf> {
    if !is_safe_session_id(native_session_id) {
        return None;
    }
    Some(resolve_antigravity_data_file(gemini_home, |subdir| {
        let mut path = PathBuf::from(subdir)
            .join(BRAIN_SUBDIR)
            .join(native_session_id);
        for segment in TRANSCRIPT_RELATIVE_PATH {
            path.push(segment);
        }
        path
    }))
}

fn transcript_full_jsonl_path(gemini_home: &Path, native_session_id: &str) -> Option<PathBuf> {
    if !is_safe_session_id(native_session_id) {
        return None;
    }
    Some(resolve_antigravity_data_file(gemini_home, |subdir| {
        let mut path = PathBuf::from(subdir)
            .join(BRAIN_SUBDIR)
            .join(native_session_id);
        for segment in TRANSCRIPT_FULL_RELATIVE_PATH {
            path.push(segment);
        }
        path
    }))
}

fn open_trajectory_readonly(db_path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let _ = conn.busy_timeout(SQLITE_BUSY_TIMEOUT);
    let _ = conn.pragma_update(None, "query_only", "ON");
    Ok(conn)
}

/// Returns `true` when a transcript `ERROR_MESSAGE` entry represents an
/// ordinary in-turn tool/hook execution failure rather than an API/stream error
/// that triggers early `agy_acp_server` settlement.
fn is_tool_execution_error_transcript_entry(entry: &Value) -> bool {
    let has_error_code = !matches!(entry.get("error_code"), None | Some(Value::Null));
    if has_error_code {
        return false;
    }
    entry
        .get("content")
        .and_then(Value::as_str)
        .is_some_and(|content| {
            content.contains("Encountered error in step execution:")
                || content.contains("Error invalid tool call:")
        })
}

/// Confirms from the compact JSONL transcript tail that `expected_step_idx` is
/// a completed `PLANNER_RESPONSE` with no `tool_calls` and no later step has
/// been written after it.
fn transcript_lines_confirm_final_planner_response(
    lines: &[String],
    expected_step_idx: i64,
) -> bool {
    extract_final_planner_response_from_transcript_lines(lines, expected_step_idx).is_some()
}

/// Extracts the final completed `PLANNER_RESPONSE` JSON entry for
/// `expected_step_idx` from the compact transcript tail, confirming it has no
/// `tool_calls` and no later `step_index` has been written after it.
fn extract_final_planner_response_from_transcript_lines(
    lines: &[String],
    expected_step_idx: i64,
) -> Option<Value> {
    for line in lines.iter().rev().take(TRANSCRIPT_TAIL_SCAN_LINES) {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(step_index) = entry.get("step_index").and_then(Value::as_i64) else {
            continue;
        };
        if step_index > expected_step_idx {
            return None;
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
        if step_type == Some("PLANNER_RESPONSE") && status == Some("DONE") && !has_tool_calls {
            return Some(entry);
        }
        return None;
    }
    None
}

fn entry_has_truncated_field(entry: &Value, field_name: &str) -> bool {
    entry
        .get("truncated_fields")
        .and_then(Value::as_array)
        .is_some_and(|fields| {
            fields
                .iter()
                .filter_map(Value::as_str)
                .any(|field| field == field_name)
        })
}

/// Reads the JSONL entry for `expected_step_idx` strictly read-only from the
/// tail of a transcript file (such as `transcript_full.jsonl`), expanding the
/// tail window up to `max_bytes` so very large single-line entries are never
/// missed.
///
/// Antigravity appends transcript lines in completion order rather than strict
/// ascending `step_index` order (for example, an earlier parallel tool step may
/// flush after a higher-indexed `PLANNER_RESPONSE`), so scanning must not stop
/// early upon encountering a lower `step_index`.
fn read_transcript_step_entry(
    path: &Path,
    expected_step_idx: i64,
    max_bytes: u64,
) -> Option<Value> {
    let file = File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    read_transcript_step_entry_from_file(file, file_len, expected_step_idx, max_bytes)
}

fn read_transcript_step_entry_from_file(
    mut file: File,
    file_len: u64,
    expected_step_idx: i64,
    max_bytes: u64,
) -> Option<Value> {
    if file_len == 0 {
        return None;
    }
    let mut window = TRANSCRIPT_TAIL_INITIAL_BYTES.min(file_len).min(max_bytes);
    loop {
        let offset = file_len.saturating_sub(window);
        let to_read = file_len - offset;
        file.seek(SeekFrom::Start(offset)).ok()?;
        let mut buf = Vec::with_capacity(usize::try_from(to_read).ok()?);
        (&mut file).take(to_read).read_to_end(&mut buf).ok()?;
        let text = String::from_utf8_lossy(&buf);
        let trimmed = text.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            return None;
        }
        let complete_slice = if offset == 0 {
            Some(trimmed)
        } else {
            trimmed.split_once('\n').map(|(_, tail)| tail)
        };
        let mut scanned_lines = 0usize;
        if let Some(slice) = complete_slice {
            for line in slice
                .lines()
                .rev()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .take(TRANSCRIPT_TAIL_SCAN_LINES)
            {
                scanned_lines += 1;
                let Ok(entry) = serde_json::from_str::<Value>(line) else {
                    continue;
                };
                let Some(step_index) = entry.get("step_index").and_then(Value::as_i64) else {
                    continue;
                };
                if step_index == expected_step_idx {
                    return Some(entry);
                }
            }
        }
        if offset == 0
            || window >= file_len
            || window >= max_bytes
            || scanned_lines >= TRANSCRIPT_TAIL_SCAN_LINES
        {
            return None;
        }
        window = (window.saturating_mul(4)).min(file_len).min(max_bytes);
    }
}

fn read_transcript_tail_lines(path: &Path) -> Option<Vec<String>> {
    let file = File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    read_transcript_tail_lines_from_file(file, file_len)
}

fn read_transcript_tail_lines_from_file(mut file: File, file_len: u64) -> Option<Vec<String>> {
    if file_len == 0 {
        return None;
    }
    let mut window = TRANSCRIPT_TAIL_INITIAL_BYTES
        .min(file_len)
        .min(TRANSCRIPT_TAIL_MAX_BYTES);
    loop {
        let offset = file_len.saturating_sub(window);
        let to_read = file_len - offset;
        file.seek(SeekFrom::Start(offset)).ok()?;
        let mut buf = Vec::with_capacity(usize::try_from(to_read).ok()?);
        (&mut file).take(to_read).read_to_end(&mut buf).ok()?;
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

const ANTIGRAVITY_ONBOARDING_LOG_MARKER: &str = "Opening browser for Google sign-in:";
const ANTIGRAVITY_ONBOARDING_WS_PROBE_PATH: &str = "/connect-websocket";
const ANTIGRAVITY_ONBOARDING_POLL_INTERVAL: Duration = Duration::from_millis(150);
const ANTIGRAVITY_ONBOARDING_WATCH_TIMEOUT: Duration = Duration::from_secs(20);
const ANTIGRAVITY_ONBOARDING_WS_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const ANTIGRAVITY_ONBOARDING_LOG_READ_CHUNK_LIMIT: u64 = 256 * 1024;
const ANTIGRAVITY_ONBOARDING_MAX_PENDING_LINE_BYTES: usize = 8 * 1024;

/// Returns `true` strictly when the live ACP server is Antigravity `1.5.32`.
/// Older and future Antigravity versions and all other Agents return `false`.
pub fn is_antigravity_1_5_32_version(agent_id: &AgentId, version: Option<&str>) -> bool {
    agent_id.as_str() == ANTIGRAVITY_AGENT_ID
        && version
            .map(str::trim)
            .is_some_and(|version| version == ANTIGRAVITY_BROKEN_ONBOARDING_WS_VERSION)
}

/// Appends `&useWebSocket=false` to Antigravity `1.5.32`'s loopback HTTP
/// onboarding URL (`http://127.0.0.1:<port>/onboarding?login=true&acpOnboarding=1`).
///
/// Returns `None` for any URL that is not a loopback HTTP `/onboarding` URL
/// carrying `acpOnboarding=1`, or that already specifies `useWebSocket`.
pub fn rewrite_antigravity_1_5_32_onboarding_url(raw_url: &str) -> Option<String> {
    let mut parsed = url::Url::parse(raw_url.trim()).ok()?;
    if parsed.scheme() != "http" {
        return None;
    }
    let host = parsed.host()?;
    let is_loopback = match host {
        url::Host::Domain(domain) => domain.eq_ignore_ascii_case("localhost"),
        url::Host::Ipv4(ipv4) => ipv4.is_loopback(),
        url::Host::Ipv6(ipv6) => ipv6.is_loopback(),
    };
    if !is_loopback || parsed.port().is_none() || parsed.path() != "/onboarding" {
        return None;
    }
    let mut has_acp_onboarding = false;
    let mut has_use_web_socket = false;
    for (key, value) in parsed.query_pairs() {
        if key == "acpOnboarding" && value == "1" {
            has_acp_onboarding = true;
        }
        if key.eq_ignore_ascii_case("useWebSocket") {
            has_use_web_socket = true;
        }
    }
    if !has_acp_onboarding || has_use_web_socket {
        return None;
    }
    parsed
        .query_pairs_mut()
        .append_pair("useWebSocket", "false");
    Some(parsed.into())
}

/// Validates an Antigravity `1.5.32` loopback onboarding URL, probes
/// `/connect-websocket` on that exact loopback port, and returns the rewritten
/// `&useWebSocket=false` URL only if WebSocket upgrade is rejected (non-`101`).
pub async fn probe_and_rewrite_antigravity_1_5_32_onboarding_url(raw_url: &str) -> Option<String> {
    let rewritten = rewrite_antigravity_1_5_32_onboarding_url(raw_url)?;
    let parsed = url::Url::parse(raw_url.trim()).ok()?;
    let port = parsed.port()?;
    let host = match parsed.host()? {
        url::Host::Domain(domain) => domain.to_string(),
        url::Host::Ipv4(ipv4) => ipv4.to_string(),
        url::Host::Ipv6(ipv6) => ipv6.to_string(),
    };
    if probe_loopback_websocket_upgrade_rejected(&host, port).await {
        Some(rewritten)
    } else {
        None
    }
}

pub(crate) fn extract_antigravity_onboarding_url_from_log_line(line: &str) -> Option<String> {
    let (_, tail) = line.split_once(ANTIGRAVITY_ONBOARDING_LOG_MARKER)?;
    let candidate = tail
        .split_whitespace()
        .next()?
        .trim_end_matches([')', ']', ',', '.', ';', '"', '\'']);
    rewrite_antigravity_1_5_32_onboarding_url(candidate)?;
    Some(candidate.to_string())
}

async fn probe_loopback_websocket_upgrade_once(host: &str, port: u16) -> Option<bool> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut stream = tokio::time::timeout(
        ANTIGRAVITY_ONBOARDING_WS_PROBE_TIMEOUT,
        tokio::net::TcpStream::connect((host, port)),
    )
    .await
    .ok()?
    .ok()?;
    let host_header = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let request = format!(
        "GET {ANTIGRAVITY_ONBOARDING_WS_PROBE_PATH} HTTP/1.1\r\n\
         Host: {host_header}\r\n\
         Connection: Upgrade\r\n\
         Upgrade: websocket\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\
         \r\n"
    );
    tokio::time::timeout(
        ANTIGRAVITY_ONBOARDING_WS_PROBE_TIMEOUT,
        stream.write_all(request.as_bytes()),
    )
    .await
    .ok()?
    .ok()?;

    let mut buf = [0u8; 1024];
    let mut total = 0usize;
    while total < buf.len() {
        let n = tokio::time::timeout(
            ANTIGRAVITY_ONBOARDING_WS_PROBE_TIMEOUT,
            stream.read(&mut buf[total..]),
        )
        .await
        .ok()?
        .ok()?;
        if n == 0 {
            break;
        }
        total += n;
        if buf[..total].contains(&b'\n') {
            break;
        }
    }
    let status_line = std::str::from_utf8(&buf[..total])
        .ok()?
        .lines()
        .next()?
        .trim();
    let mut parts = status_line.split_whitespace();
    let http_version = parts.next()?;
    if !http_version.starts_with("HTTP/1.") {
        return None;
    }
    let status_code = parts.next()?.parse::<u16>().ok()?;
    Some(status_code != 101)
}

pub(crate) async fn probe_loopback_websocket_upgrade_rejected(host: &str, port: u16) -> bool {
    if let Some(rejected) = probe_loopback_websocket_upgrade_once(host, port).await {
        return rejected;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    probe_loopback_websocket_upgrade_once(host, port)
        .await
        .unwrap_or(false)
}

pub(crate) struct AntigravityOnboardingWorkaroundGuard {
    task: tokio::task::JoinHandle<()>,
}

impl Drop for AntigravityOnboardingWorkaroundGuard {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn antigravity_cli_log_dirs(launch_env: &[(String, String)]) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if !dirs.iter().any(|existing| existing == &path) {
            dirs.push(path);
        }
    };
    let env_home = launch_env
        .iter()
        .rev()
        .find(|(key, _)| {
            #[cfg(windows)]
            {
                key.eq_ignore_ascii_case("USERPROFILE") || key.eq_ignore_ascii_case("HOME")
            }
            #[cfg(not(windows))]
            {
                key == "HOME"
            }
        })
        .map(|(_, value)| value.trim())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    if let Some(home) = env_home.or_else(user_home_directory) {
        push_unique(
            home.join(DEFAULT_GEMINI_HOME_DIR_NAME)
                .join(ANTIGRAVITY_CLI_SUBDIR)
                .join("log"),
        );
    }
    if let Some(gemini_home) = antigravity_gemini_home(launch_env) {
        push_unique(gemini_home.join(ANTIGRAVITY_CLI_SUBDIR).join("log"));
    }
    dirs
}

fn is_antigravity_acp_log_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("acp-") && name.ends_with(".log"))
}

fn snapshot_antigravity_log_offsets(log_dirs: &[PathBuf]) -> HashMap<PathBuf, u64> {
    let mut offsets = HashMap::new();
    for dir in log_dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !is_antigravity_acp_log_file(&path) {
                continue;
            }
            // Open directly and seek to end instead of relying on
            // `metadata().len()`, because Windows NTFS directory metadata
            // reports `0` for files held open by an active writer.
            if let Ok(mut file) = File::open(&path)
                && let Ok(end) = file.seek(SeekFrom::End(0))
            {
                offsets.insert(path, end);
            }
        }
    }
    offsets
}

fn read_antigravity_log_append(path: &Path, offset: &mut u64) -> Option<Vec<u8>> {
    let mut file = File::open(path).ok()?;
    if file.seek(SeekFrom::Start(*offset)).is_err() {
        *offset = 0;
        file.seek(SeekFrom::Start(0)).ok()?;
    }
    let mut buf = Vec::new();
    let read_bytes = file
        .take(ANTIGRAVITY_ONBOARDING_LOG_READ_CHUNK_LIMIT)
        .read_to_end(&mut buf)
        .ok()?;
    if read_bytes == 0 {
        return None;
    }
    *offset = offset.saturating_add(read_bytes as u64);
    Some(buf)
}

static CAPTURE_FILE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);
static ONBOARDING_URL_CAPTURE_SEQ: AtomicU64 = AtomicU64::new(0);

fn rename_capture_file_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::AlreadyExists | ErrorKind::PermissionDenied
            ) && std::fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            std::fs::remove_file(to)?;
            std::fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

pub(crate) fn write_private_capture_file_atomic(
    dst_path: &Path,
    contents: &[u8],
) -> std::io::Result<()> {
    write_private_capture_file_atomic_with_counter(dst_path, contents, &CAPTURE_FILE_TMP_SEQ)
}

pub(crate) fn write_private_capture_file_atomic_with_counter(
    dst_path: &Path,
    contents: &[u8],
    tmp_seq: &AtomicU64,
) -> std::io::Result<()> {
    let Some(parent) = dst_path.parent() else {
        return Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            "capture file path has no parent directory",
        ));
    };
    if !parent.is_dir() {
        return Err(std::io::Error::new(
            ErrorKind::NotFound,
            "capture directory does not exist",
        ));
    }
    let Some(file_name) = dst_path.file_name().and_then(|name| name.to_str()) else {
        return Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            "capture file path has no valid file name",
        ));
    };
    let tmp_stem = file_name.trim_start_matches('.');
    let tmp_stem = if tmp_stem.is_empty() {
        file_name
    } else {
        tmp_stem
    };

    let pid = std::process::id();
    let mut opened = None;
    for _ in 0..64 {
        let seq = tmp_seq.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!(".{tmp_stem}.tmp.{pid}.{seq}"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&tmp_path) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if let Err(error) = file.set_permissions(std::fs::Permissions::from_mode(0o600))
                    {
                        drop(file);
                        let _ = std::fs::remove_file(&tmp_path);
                        return Err(error);
                    }
                }
                opened = Some((tmp_path, file));
                break;
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    let Some((tmp_path, mut file)) = opened else {
        return Err(std::io::Error::new(
            ErrorKind::AlreadyExists,
            "could not allocate unique temporary capture file",
        ));
    };

    let write_result = file.write_all(contents).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = write_result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(error);
    }

    if let Err(error) = rename_capture_file_replacing(&tmp_path, dst_path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(error);
    }

    Ok(())
}

fn write_captured_onboarding_url(capture_dir: &Path, url: &str) {
    write_captured_onboarding_url_at_stamp(capture_dir, url, vibex_core::unix_timestamp_ms());
}

fn write_captured_onboarding_url_at_stamp(capture_dir: &Path, url: &str, stamp: i64) {
    if !capture_dir.is_dir() {
        return;
    }
    let pid = std::process::id();
    let seq = ONBOARDING_URL_CAPTURE_SEQ.fetch_add(1, Ordering::Relaxed);
    let dst_path = capture_dir.join(format!("agy_onboarding_{pid}_{stamp}_{seq}.url"));
    let payload = format!("{url}\n");
    let _ = write_private_capture_file_atomic(&dst_path, payload.as_bytes());
}

fn validated_external_browser_url(url: &str) -> Option<&str> {
    let url = url.trim();
    if !(url.starts_with("https://") || url.starts_with("http://"))
        || url.chars().any(char::is_control)
    {
        return None;
    }
    Some(url)
}

fn configure_system_browser_open_command(
    program: &str,
    args: &[&str],
    url: &str,
) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    crate::process_environment::sanitize_inherited_appimage_environment(&mut command);
    vibex_core::process_environment::apply_windows_no_window(&mut command);
    command
        .args(args)
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    command
}

#[cfg(unix)]
fn spawn_detached_browser_opener_reaper(
    mut child: std::process::Child,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("vibex-oauth-open-reaper".into())
        .spawn(move || {
            let _ = child.wait();
        })
}

#[cfg(unix)]
fn reap_detached_browser_opener(child: std::process::Child) {
    let _ = spawn_detached_browser_opener_reaper(child);
}

#[cfg(not(unix))]
#[allow(dead_code)]
fn reap_detached_browser_opener(_child: std::process::Child) {}

fn open_external_url_in_system_browser(url: &str) {
    let Some(url) = validated_external_browser_url(url) else {
        return;
    };
    #[cfg(target_os = "macos")]
    {
        if let Ok(child) = configure_system_browser_open_command("open", &[], url).spawn() {
            reap_detached_browser_opener(child);
        }
    }
    #[cfg(target_os = "windows")]
    {
        let _ = configure_system_browser_open_command(
            "rundll32.exe",
            &["url.dll,FileProtocolHandler"],
            url,
        )
        .spawn();
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        for (program, args) in [
            ("xdg-open", &[][..]),
            ("gio", &["open"][..]),
            ("kde-open", &[][..]),
            ("gnome-open", &[][..]),
        ] {
            match configure_system_browser_open_command(program, args, url).spawn() {
                Ok(child) => {
                    reap_detached_browser_opener(child);
                    break;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => break,
            }
        }
    }
}

/// Starts a strictly version-scoped workaround for Antigravity `1.5.32`'s
/// broken onboarding WebSocket route during Google OAuth authentication.
///
/// Returns `None` immediately for any other Agent or any other Antigravity
/// version (older or newer), or for non-OAuth methods.
pub(crate) fn spawn_antigravity_1_5_32_onboarding_workaround(
    agent_id: &AgentId,
    agent_version: Option<&str>,
    method_id: &str,
    launch_env: &[(String, String)],
) -> Option<AntigravityOnboardingWorkaroundGuard> {
    if !is_antigravity_1_5_32_version(agent_id, agent_version)
        || !matches!(method_id, "oauth-personal" | "oauth-business")
    {
        return None;
    }
    let capture_dir = launch_env
        .iter()
        .rev()
        .find(|(key, _)| key == VIBEX_AUTH_BROWSER_CAPTURE_DIR_ENV)
        .map(|(_, value)| value.trim())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    if let Some(dir) = capture_dir.as_ref()
        && dir.is_dir()
    {
        let _ = write_private_capture_file_atomic(
            &dir.join(ANTIGRAVITY_1_5_32_ONBOARDING_WORKAROUND_MARKER),
            b"1",
        );
    }
    let log_dirs = antigravity_cli_log_dirs(launch_env);
    if log_dirs.is_empty() {
        return None;
    }
    let mut offsets = snapshot_antigravity_log_offsets(&log_dirs);
    let task = tokio::spawn(async move {
        let mut pending_lines: HashMap<PathBuf, String> = HashMap::new();
        let deadline = tokio::time::Instant::now() + ANTIGRAVITY_ONBOARDING_WATCH_TIMEOUT;
        let mut ticker = tokio::time::interval(ANTIGRAVITY_ONBOARDING_POLL_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        while tokio::time::Instant::now() < deadline {
            ticker.tick().await;
            let mut candidate_files = Vec::new();
            for dir in &log_dirs {
                let Ok(entries) = std::fs::read_dir(dir) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let path = entry.path();
                    if is_antigravity_acp_log_file(&path) {
                        candidate_files.push(path);
                    }
                }
            }
            candidate_files.sort();
            for path in candidate_files {
                let offset = offsets.entry(path.clone()).or_insert(0);
                let Some(chunk) = read_antigravity_log_append(&path, offset) else {
                    continue;
                };
                let pending = pending_lines.entry(path).or_default();
                pending.push_str(&String::from_utf8_lossy(&chunk));
                while let Some(newline_idx) = pending.find('\n') {
                    let line = pending[..newline_idx].trim_end_matches('\r').to_string();
                    pending.drain(..=newline_idx);
                    if let Some(raw_url) = extract_antigravity_onboarding_url_from_log_line(&line) {
                        if let Some(rewritten_url) =
                            probe_and_rewrite_antigravity_1_5_32_onboarding_url(&raw_url).await
                        {
                            tracing::info!(
                                target: "vibex_agent_acp",
                                agent_version = ANTIGRAVITY_BROKEN_ONBOARDING_WS_VERSION,
                                remote_handoff = capture_dir.is_some(),
                                "Applied Antigravity 1.5.32 onboarding useWebSocket=false workaround"
                            );
                            if let Some(dir) = capture_dir.as_ref() {
                                write_captured_onboarding_url(dir, &rewritten_url);
                            } else {
                                open_external_url_in_system_browser(&rewritten_url);
                            }
                        }
                        return;
                    }
                }
                if pending.len() > ANTIGRAVITY_ONBOARDING_MAX_PENDING_LINE_BYTES {
                    let mut trim_at = pending.len() - ANTIGRAVITY_ONBOARDING_MAX_PENDING_LINE_BYTES;
                    while trim_at < pending.len() && !pending.is_char_boundary(trim_at) {
                        trim_at += 1;
                    }
                    pending.drain(..trim_at);
                }
            }
        }
    });
    Some(AntigravityOnboardingWorkaroundGuard { task })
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

    fn baseline_at(max_step_idx: i64) -> AntigravityTurnBaseline {
        AntigravityTurnBaseline {
            process_max_step_idx: max_step_idx,
            turn_max_step_idx: max_step_idx,
            turn_max_gen_idx: -1,
        }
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

        let (baseline, prompt_orphans) =
            prepare_antigravity_turn_guard(dir.path(), session_id, None);
        assert_eq!(baseline, baseline_at(989));
        assert_eq!(prompt_orphans.len(), 2);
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
                outcome: AntigravityOrphanedTaskOutcome::Completed,
            })
        );
    }

    #[test]
    fn refuses_to_settle_while_in_turn_or_same_process_background_task_is_still_running() {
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

        // Case 1: active background step started in the current turn.
        let baseline = baseline_at(989);
        assert_eq!(
            detect_antigravity_orphaned_task_completion(dir.path(), session_id, baseline),
            None
        );

        // Case 2: active background step (1010) started in Turn 1 of the same
        // live process (process_max_step_idx = 989) is still running on Turn 2
        // (turn_max_step_idx = 1011). It must not be treated as an orphan.
        let db_path = trajectory_db_path(dir.path(), session_id).unwrap();
        let conn = Connection::open(&db_path).unwrap();
        conn.execute(
            "INSERT INTO steps (idx, step_type, status) VALUES (1012, 14, 3), (1013, 15, 3)",
            [],
        )
        .unwrap();
        let transcript_path = transcript_jsonl_path(dir.path(), session_id).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&transcript_path)
            .unwrap();
        writeln!(
            file,
            r#"{{"step_index":1013,"type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[]}}"#
        )
        .unwrap();
        let (turn2_baseline, prompt_orphans) =
            prepare_antigravity_turn_guard(dir.path(), session_id, Some(989));
        assert_eq!(
            turn2_baseline,
            AntigravityTurnBaseline {
                process_max_step_idx: 989,
                turn_max_step_idx: 1013,
                turn_max_gen_idx: -1,
            }
        );
        // Step 1010 belongs to this live process so it must not be reported as dead.
        assert!(prompt_orphans.iter().all(|task| task.step_idx != 1010));
        assert_eq!(
            detect_antigravity_orphaned_task_completion(
                dir.path(),
                session_id,
                AntigravityTurnBaseline {
                    process_max_step_idx: 989,
                    turn_max_step_idx: 1011,
                    turn_max_gen_idx: -1,
                },
            ),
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
                baseline_at(11),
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
                baseline_at(11),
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
                baseline_at(11),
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
            detect_antigravity_orphaned_task_completion(dir.path(), session_id, baseline_at(2)),
            Some(AntigravityOrphanedTaskSettlement {
                baseline_max_step_idx: 2,
                latest_step_idx: 500,
                orphaned_running_step_count: 1,
                outcome: AntigravityOrphanedTaskOutcome::Completed,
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

    fn encode_step_metadata_with_tool_name(
        tool_call_id: Option<&str>,
        tool_name: Option<&str>,
        arguments_json: Option<&str>,
        tool_summary: Option<&str>,
        tool_action: Option<&str>,
    ) -> Vec<u8> {
        let mut buf = Vec::new();
        if tool_call_id.is_some() || tool_name.is_some() || arguments_json.is_some() {
            let mut tc = Vec::new();
            if let Some(id) = tool_call_id {
                encode_proto_bytes_field(&mut tc, 1, id.as_bytes());
            }
            if let Some(name) = tool_name {
                encode_proto_bytes_field(&mut tc, 2, name.as_bytes());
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

    fn encode_step_metadata(
        tool_call_id: Option<&str>,
        arguments_json: Option<&str>,
        tool_summary: Option<&str>,
        tool_action: Option<&str>,
    ) -> Vec<u8> {
        encode_step_metadata_with_tool_name(
            tool_call_id,
            None,
            arguments_json,
            tool_summary,
            tool_action,
        )
    }

    fn encode_task_details(
        task_id: Option<&str>,
        command: Option<&str>,
        summary: Option<&str>,
    ) -> Vec<u8> {
        let mut buf = Vec::new();
        if let Some(id) = task_id {
            encode_proto_bytes_field(&mut buf, 1, id.as_bytes());
        }
        if let Some(cmd) = command {
            encode_proto_bytes_field(&mut buf, 4, cmd.as_bytes());
        }
        if let Some(desc) = summary {
            encode_proto_bytes_field(&mut buf, 7, desc.as_bytes());
        }
        buf
    }

    #[test]
    fn decodes_task_details_and_formats_prompt_notice() {
        let blob = encode_task_details(
            Some("sess-1/task-257"),
            Some("cargo test -p vibex-desktop-runtime"),
            Some("Run desktop runtime test suite"),
        );
        let decoded = decode_task_details(&blob);
        assert_eq!(decoded.task_id.as_deref(), Some("sess-1/task-257"));
        assert_eq!(
            decoded.command.as_deref(),
            Some("cargo test -p vibex-desktop-runtime")
        );
        assert_eq!(
            decoded.description().as_deref(),
            Some("Run desktop runtime test suite")
        );

        let notice = format_antigravity_orphaned_tasks_prompt_notice(&[AntigravityOrphanedTask {
            step_idx: 257,
            task_id: "sess-1/task-257".to_string(),
            description: decoded.description(),
        }]);
        assert!(notice.contains("sess-1/task-257"));
        assert!(notice.contains("Run desktop runtime test suite"));
        assert!(notice.contains("NEVER send a completion notification"));
    }

    #[test]
    fn prepare_turn_guard_filters_killed_and_unrelated_ancient_orphans() {
        let dir = TempDir::new().unwrap();
        let session_id = "02328f5d-dc19-400f-8bdc-89e6f132f84e";
        let db_path = trajectory_db_path(dir.path(), session_id).unwrap();
        std::fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE steps (
                 idx INTEGER PRIMARY KEY,
                 step_type INTEGER NOT NULL DEFAULT 0,
                 status INTEGER NOT NULL DEFAULT 0,
                 metadata BLOB,
                 task_details BLOB
             );",
        )
        .unwrap();

        let ancient_td = encode_task_details(
            Some(&format!("{session_id}/task-10")),
            Some("cargo check"),
            Some("Ancient unreferenced check"),
        );
        let killed_td = encode_task_details(
            Some(&format!("{session_id}/task-20")),
            Some("cargo build"),
            Some("Killed orphan build"),
        );
        let recent_td = encode_task_details(
            Some(&format!("{session_id}/task-257")),
            Some("cargo test -p vibex-desktop-runtime"),
            Some("Running desktop runtime tests"),
        );
        let kill_meta = encode_step_metadata_with_tool_name(
            Some("call_kill"),
            Some("manage_task"),
            Some(&format!(
                r#"{{"Action":"kill","TaskId":"{session_id}/task-20"}}"#
            )),
            None,
            None,
        );

        // Turn 1: ancient orphan (10) and killed orphan (20).
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, task_details) VALUES (5, 14, 3, NULL)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, task_details) VALUES (10, 21, 2, ?1)",
            rusqlite::params![ancient_td],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, task_details) VALUES (20, 21, 2, ?1)",
            rusqlite::params![killed_td],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, metadata) VALUES (21, 132, 3, ?1)",
            rusqlite::params![kill_meta],
        )
        .unwrap();
        // Turn 2: recent orphan (257) started in the immediately preceding turn.
        conn.execute(
            "INSERT INTO steps (idx, step_type, status) VALUES (250, 14, 3)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, task_details) VALUES (257, 21, 2, ?1)",
            rusqlite::params![recent_td],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO steps (idx, step_type, status) VALUES (260, 15, 3)",
            [],
        )
        .unwrap();

        let (baseline, prompt_orphans) =
            prepare_antigravity_turn_guard(dir.path(), session_id, None);
        assert_eq!(baseline, baseline_at(260));
        assert_eq!(
            prompt_orphans,
            vec![AntigravityOrphanedTask {
                step_idx: 257,
                task_id: format!("{session_id}/task-257"),
                description: Some("Running desktop runtime tests".to_string()),
            }]
        );

        // If a later turn (after USER_INPUT 264) queries task-257 via
        // manage_task(status) and yields, the next turn still surfaces task-257
        // as relevant (while still excluding ancient 10 and killed 20).
        let status_meta = encode_step_metadata_with_tool_name(
            Some("call_status"),
            Some("manage_task"),
            Some(&format!(
                r#"{{"Action":"status","TaskId":"{session_id}/task-257"}}"#
            )),
            None,
            None,
        );
        conn.execute(
            "INSERT INTO steps (idx, step_type, status) VALUES (264, 14, 3)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, metadata) VALUES (265, 132, 3, ?1)",
            rusqlite::params![status_meta],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO steps (idx, step_type, status) VALUES (266, 15, 3)",
            [],
        )
        .unwrap();

        let (_baseline2, prompt_orphans2) =
            prepare_antigravity_turn_guard(dir.path(), session_id, None);
        assert_eq!(
            prompt_orphans2,
            vec![AntigravityOrphanedTask {
                step_idx: 257,
                task_id: format!("{session_id}/task-257"),
                description: Some("Running desktop runtime tests".to_string()),
            }]
        );
    }

    #[test]
    fn classifies_waiting_on_orphaned_task_via_sqlite_metadata_and_double_quoted_transcript() {
        let dir = TempDir::new().unwrap();
        let session_id = "02328f5d-dc19-400f-8bdc-89e6f132f84e";
        let db_path = trajectory_db_path(dir.path(), session_id).unwrap();
        std::fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE steps (
                 idx INTEGER PRIMARY KEY,
                 step_type INTEGER NOT NULL DEFAULT 0,
                 status INTEGER NOT NULL DEFAULT 0,
                 metadata BLOB,
                 task_details BLOB
             );",
        )
        .unwrap();

        let orphan_td = encode_task_details(
            Some(&format!("{session_id}/task-257")),
            Some("cargo test -p vibex-desktop-runtime"),
            Some("Run desktop runtime tests"),
        );
        let status_meta = encode_step_metadata_with_tool_name(
            Some("call_status"),
            Some("manage_task"),
            Some(&format!(
                r#"{{"Action":"status","TaskId":"{session_id}/task-257"}}"#
            )),
            None,
            None,
        );
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, task_details) VALUES (257, 21, 2, ?1)",
            rusqlite::params![orphan_td],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO steps (idx, step_type, status) VALUES (263, 15, 3)",
            [],
        )
        .unwrap();
        // Current turn: USER_INPUT (264), manage_task(status, 257) (265), PLANNER_RESPONSE (266)
        conn.execute(
            "INSERT INTO steps (idx, step_type, status) VALUES (264, 14, 3)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, metadata) VALUES (265, 132, 3, ?1)",
            rusqlite::params![status_meta],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO steps (idx, step_type, status) VALUES (266, 15, 3)",
            [],
        )
        .unwrap();

        let transcript_path = transcript_jsonl_path(dir.path(), session_id).unwrap();
        std::fs::create_dir_all(transcript_path.parent().unwrap()).unwrap();
        std::fs::write(
            &transcript_path,
            format!(
                "{{\"step_index\":264,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"tool_calls\":[{{\"name\":\"manage_task\",\"args\":{{\"Action\":\"\\\"status\\\"\",\"TaskId\":\"\\\"{session_id}/task-257\\\"\"}}}}]}}\n\
                 {{\"step_index\":266,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"content\":\"Waiting for it to complete before committing.\"}}\n"
            ),
        )
        .unwrap();

        // Case 1: SQLite metadata + transcript both confirm manage_task(status, 257).
        let settlement =
            detect_antigravity_orphaned_task_completion(dir.path(), session_id, baseline_at(263))
                .expect("should detect waiting on orphaned task");
        assert_eq!(
            settlement.outcome,
            AntigravityOrphanedTaskOutcome::WaitingOnOrphanedTasks(vec![AntigravityOrphanedTask {
                step_idx: 257,
                task_id: format!("{session_id}/task-257"),
                description: Some("Run desktop runtime tests".to_string()),
            }])
        );

        // Case 2: Transcript-only detection (minimal steps schema without metadata)
        // must still decode Antigravity's double-quoted JSON args.
        conn.execute("UPDATE steps SET metadata = NULL WHERE idx = 265", [])
            .unwrap();
        let settlement_transcript_only =
            detect_antigravity_orphaned_task_completion(dir.path(), session_id, baseline_at(263))
                .expect("transcript double-quoted args should still detect orphan wait");
        assert_eq!(
            settlement_transcript_only.outcome,
            AntigravityOrphanedTaskOutcome::WaitingOnOrphanedTasks(vec![AntigravityOrphanedTask {
                step_idx: 257,
                task_id: format!("{session_id}/task-257"),
                description: Some("Run desktop runtime tests".to_string()),
            }])
        );

        // Case 3: If the agent subsequently kills the orphaned task, the turn
        // is classified as Completed.
        let kill_meta = encode_step_metadata_with_tool_name(
            Some("call_kill"),
            Some("manage_task"),
            Some(&format!(
                r#"{{"Action":"kill","TaskId":"{session_id}/task-257"}}"#
            )),
            None,
            None,
        );
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, metadata) VALUES (267, 132, 3, ?1)",
            rusqlite::params![kill_meta],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO steps (idx, step_type, status) VALUES (268, 15, 3)",
            [],
        )
        .unwrap();
        {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&transcript_path)
                .unwrap();
            writeln!(
                file,
                r#"{{"step_index":268,"type":"PLANNER_RESPONSE","status":"DONE","content":"Killed stale task and finished."}}"#
            )
            .unwrap();
        }
        let settled_after_kill =
            detect_antigravity_orphaned_task_completion(dir.path(), session_id, baseline_at(263))
                .expect("should settle as completed after killing orphan");
        assert_eq!(
            settled_after_kill.outcome,
            AntigravityOrphanedTaskOutcome::Completed
        );
    }

    #[test]
    fn classifies_manage_task_list_wait_vs_recovered_run_command() {
        let dir = TempDir::new().unwrap();
        let session_id = "ff890a23-adb1-446c-afc1-6d1e5c66609e";
        create_test_trajectory(
            dir.path(),
            session_id,
            &[
                (50, 21, ANTIGRAVITY_STEP_STATUS_RUNNING),
                (51, 15, ANTIGRAVITY_STEP_STATUS_DONE),
                (52, 14, ANTIGRAVITY_STEP_STATUS_DONE),
                (53, 132, ANTIGRAVITY_STEP_STATUS_DONE),
                (54, 15, ANTIGRAVITY_STEP_STATUS_DONE),
            ],
            &[
                r#"{"step_index":52,"type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[{"name":"manage_task","args":{"Action":"\"list\""}}]}"#,
                r#"{"step_index":54,"type":"PLANNER_RESPONSE","status":"DONE","content":"Background build is still running."}"#,
            ],
        );

        let waiting =
            detect_antigravity_orphaned_task_completion(dir.path(), session_id, baseline_at(51))
                .expect("manage_task(list) followed by idle reply must be flagged as waiting");
        assert_eq!(
            waiting.outcome,
            AntigravityOrphanedTaskOutcome::WaitingOnOrphanedTasks(vec![AntigravityOrphanedTask {
                step_idx: 50,
                task_id: format!("{session_id}/task-50"),
                description: None,
            }])
        );

        // If the agent instead ignored the dead orphan after listing and ran a
        // new command to finish the work, classify the turn as Completed.
        let db_path = trajectory_db_path(dir.path(), session_id).unwrap();
        let conn = Connection::open(&db_path).unwrap();
        conn.execute(
            "INSERT INTO steps (idx, step_type, status) VALUES (55, 21, 3), (56, 15, 3)",
            [],
        )
        .unwrap();
        let transcript_path = transcript_jsonl_path(dir.path(), session_id).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&transcript_path)
            .unwrap();
        writeln!(
            file,
            r#"{{"step_index":56,"type":"PLANNER_RESPONSE","status":"DONE","content":"Re-ran tests and committed."}}"#
        )
        .unwrap();

        let completed =
            detect_antigravity_orphaned_task_completion(dir.path(), session_id, baseline_at(51))
                .expect("turn that ran a new command after manage_task(list) should complete");
        assert_eq!(completed.outcome, AntigravityOrphanedTaskOutcome::Completed);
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

    #[test]
    fn antigravity_session_request_meta_disables_run_workflow_only_for_antigravity() {
        let antigravity = AgentId::parse(ANTIGRAVITY_AGENT_ID).unwrap();
        assert_eq!(
            session_request_meta(&antigravity),
            Some(json!({
                "antigravity": {
                    "disabledTools": ["run_workflow"],
                }
            }))
        );

        let claude = AgentId::parse("claude").unwrap();
        let codex = AgentId::parse("codex").unwrap();
        assert_eq!(session_request_meta(&claude), None);
        assert_eq!(session_request_meta(&codex), None);
    }

    fn encode_proto_varint_field(buf: &mut Vec<u8>, field_number: u64, value: u64) {
        encode_proto_varint(buf, field_number << 3);
        encode_proto_varint(buf, value);
    }

    fn encode_gen_metadata_blob(
        input_tokens: u64,
        output_tokens: u64,
        cached_read_tokens: u64,
        cached_write_tokens: u64,
        thought_tokens: u64,
    ) -> Vec<u8> {
        let mut usage = Vec::new();
        if input_tokens > 0 {
            encode_proto_varint_field(&mut usage, 2, input_tokens);
        }
        if output_tokens > 0 {
            encode_proto_varint_field(&mut usage, 3, output_tokens);
        }
        if cached_read_tokens > 0 {
            encode_proto_varint_field(&mut usage, 5, cached_read_tokens);
        }
        if cached_write_tokens > 0 {
            encode_proto_varint_field(&mut usage, 6, cached_write_tokens);
        }
        if thought_tokens > 0 {
            encode_proto_varint_field(&mut usage, 10, thought_tokens);
        }

        let mut inner = Vec::new();
        encode_proto_bytes_field(&mut inner, 1, b"model-placeholder");
        encode_proto_bytes_field(&mut inner, 4, &usage);
        // Trailing large payload after field 4 should be ignored without error.
        encode_proto_bytes_field(&mut inner, 16, &[0xab; 256]);

        let mut outer = Vec::new();
        encode_proto_bytes_field(&mut outer, 1, &inner);
        outer
    }

    #[test]
    fn reads_antigravity_turn_usage_from_gen_metadata_after_baseline() {
        let dir = TempDir::new().unwrap();
        let session_id = "c9f30e21-8b42-4d3e-9a4b-6f5d2c1b0a9e";
        let db_path = trajectory_db_path(dir.path(), session_id).unwrap();
        std::fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE steps (
                 idx INTEGER PRIMARY KEY,
                 step_type INTEGER NOT NULL DEFAULT 0,
                 status INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE gen_metadata (
                 idx INTEGER PRIMARY KEY,
                 data BLOB,
                 size INTEGER
             );",
        )
        .unwrap();

        // Pre-turn rows that must be excluded by the baseline.
        let prior_blob = encode_gen_metadata_blob(90_000, 4_000, 500_000, 0, 1_500);
        conn.execute(
            "INSERT INTO steps (idx, step_type, status) VALUES (1, 15, 3)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO gen_metadata (idx, data, size) VALUES (0, ?1, ?2)",
            rusqlite::params![prior_blob, prior_blob.len() as i64],
        )
        .unwrap();

        let (baseline, _) = prepare_antigravity_turn_guard(dir.path(), session_id, None);
        assert_eq!(baseline.turn_max_step_idx, 1);
        assert_eq!(baseline.turn_max_gen_idx, 0);
        assert_eq!(
            read_antigravity_turn_usage_since(dir.path(), session_id, baseline.turn_max_gen_idx),
            None
        );

        // Two in-turn LLM calls plus one empty/malformed row.
        let call_1 = encode_gen_metadata_blob(12_000, 1_500, 200_000, 0, 800);
        let call_2 = encode_gen_metadata_blob(8_000, 900, 210_000, 1_000, 400);
        conn.execute(
            "INSERT INTO gen_metadata (idx, data, size) VALUES (1, ?1, ?2)",
            rusqlite::params![call_1, call_1.len() as i64],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO gen_metadata (idx, data, size) VALUES (2, ?1, 3)",
            rusqlite::params![vec![0xff_u8, 0xff, 0xff]],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO gen_metadata (idx, data, size) VALUES (3, ?1, ?2)",
            rusqlite::params![call_2, call_2.len() as i64],
        )
        .unwrap();

        let usage =
            read_antigravity_turn_usage_since(dir.path(), session_id, baseline.turn_max_gen_idx)
                .expect("should sum in-turn gen_metadata usage");
        assert_eq!(usage.input_tokens, Some(20_000));
        assert_eq!(usage.output_tokens, Some(2_400));
        assert_eq!(usage.cached_read_tokens, Some(410_000));
        assert_eq!(usage.cached_write_tokens, Some(1_000));
        assert_eq!(usage.thought_tokens, Some(1_200));
        assert_eq!(usage.total_tokens, Some(433_400));
    }

    #[test]
    fn gen_metadata_usage_reader_handles_missing_table_gracefully() {
        let dir = TempDir::new().unwrap();
        let session_id = "missing-gen-metadata-session";
        create_test_trajectory(
            dir.path(),
            session_id,
            &[(1, 15, ANTIGRAVITY_STEP_STATUS_DONE)],
            &[],
        );

        let (baseline, _) = prepare_antigravity_turn_guard(dir.path(), session_id, None);
        assert_eq!(baseline.turn_max_gen_idx, -1);
        assert_eq!(
            read_antigravity_turn_usage_since(dir.path(), session_id, baseline.turn_max_gen_idx),
            None
        );
    }

    #[test]
    fn background_continuation_tracks_progress_checkpoint_and_falls_back_to_full_transcript() {
        let dir = TempDir::new().unwrap();
        let session_id = "20a08959-65b7-40ae-b0f4-4613f6a59447";
        create_test_trajectory(
            dir.path(),
            session_id,
            &[
                (
                    1320,
                    ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    1321,
                    ANTIGRAVITY_STEP_TYPE_USER_INPUT,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    1322,
                    ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE,
                    ANTIGRAVITY_STEP_STATUS_ERROR,
                ),
                (
                    1323,
                    ANTIGRAVITY_STEP_TYPE_ERROR_MESSAGE,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
            ],
            &[
                r#"{"step_index":1320,"type":"PLANNER_RESPONSE","status":"DONE","content":"Previous turn."}"#,
                r#"{"step_index":1323,"type":"ERROR_MESSAGE","status":"DONE","error_code":400,"content":"Error: The stream was interrupted. Please continue the task you were working on."}"#,
            ],
        );

        let baseline = baseline_at(1320);
        // Before any step > 1323 appears, no continuation is active.
        assert_eq!(
            inspect_antigravity_background_continuation(dir.path(), session_id, baseline),
            AntigravityBackgroundContinuationStatus::NoContinuation
        );

        let db_path = trajectory_db_path(dir.path(), session_id).unwrap();
        let conn = Connection::open(&db_path).unwrap();
        let transcript_path = transcript_jsonl_path(dir.path(), session_id).unwrap();
        let full_transcript_path = transcript_full_jsonl_path(dir.path(), session_id).unwrap();

        // Step 1324 starts running after the 400 ERROR_MESSAGE.
        conn.execute(
            "INSERT INTO steps (idx, step_type, status) VALUES (1324, 15, 2)",
            [],
        )
        .unwrap();
        assert_eq!(
            inspect_antigravity_background_continuation(dir.path(), session_id, baseline),
            AntigravityBackgroundContinuationStatus::InProgress {
                error_step_idx: 1323,
                latest_step_idx: 1324,
                active_step_count: 1,
            }
        );

        // Step 1324 finishes with a tool call, followed by a running command and CHECKPOINT compaction.
        conn.execute("UPDATE steps SET status = 3 WHERE idx = 1324", [])
            .unwrap();
        conn.execute(
            "INSERT INTO steps (idx, step_type, status) VALUES (1325, 21, 3), (1326, 99, 3)",
            [],
        )
        .unwrap();
        {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&transcript_path)
                .unwrap();
            writeln!(
                file,
                r#"{{"step_index":1324,"type":"PLANNER_RESPONSE","status":"DONE","tool_calls":[{{"name":"run_command"}}]}}"#
            )
            .unwrap();
            writeln!(
                file,
                r#"{{"step_index":1326,"type":"CHECKPOINT","status":"DONE","content":"Compacted history."}}"#
            )
            .unwrap();
        }
        assert_eq!(
            inspect_antigravity_background_continuation(dir.path(), session_id, baseline),
            AntigravityBackgroundContinuationStatus::InProgress {
                error_step_idx: 1323,
                latest_step_idx: 1326,
                active_step_count: 0,
            }
        );

        // Step 1363 completes in SQLite and transcript.jsonl with `truncated_fields: ["content"]`.
        // When transcript_full.jsonl exists but has not flushed step 1363 yet, keep waiting.
        let full_reply = format!(
            "Complete recovered answer after compaction.\n{}",
            "section-detail ".repeat(6000)
        );
        conn.execute(
            "INSERT INTO steps (idx, step_type, status) VALUES (1363, 15, 3)",
            [],
        )
        .unwrap();
        {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&transcript_path)
                .unwrap();
            writeln!(
                file,
                r#"{{"step_index":1363,"type":"PLANNER_RESPONSE","status":"DONE","content":"Complete recovered answer... [truncated]","truncated_fields":["content"]}}"#
            )
            .unwrap();
        }
        std::fs::write(
            &full_transcript_path,
            format!(
                "{{\"step_index\":1326,\"type\":\"CHECKPOINT\",\"status\":\"DONE\",\"content\":\"{}\"}}\n",
                "x".repeat(70_000)
            ),
        )
        .unwrap();
        assert_eq!(
            inspect_antigravity_background_continuation(dir.path(), session_id, baseline),
            AntigravityBackgroundContinuationStatus::AwaitingFullTranscriptFlush(
                AntigravityBackgroundContinuationResult {
                    error_step_idx: 1323,
                    final_step_idx: 1363,
                    final_text: "Complete recovered answer... [truncated]".to_string(),
                    read_from_full_transcript: false,
                }
            )
        );

        // Once transcript_full.jsonl flushes step 1363 (even > 64 KiB line, and even
        // when a lower-indexed parallel tool step flushes after it at EOF), recover
        // the exact full text.
        {
            let mut full_file = std::fs::OpenOptions::new()
                .append(true)
                .open(&full_transcript_path)
                .unwrap();
            let full_line = serde_json::json!({
                "step_index": 1363,
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "content": full_reply,
            });
            writeln!(full_file, "{full_line}").unwrap();
            let trailing_lower_step = serde_json::json!({
                "step_index": 1360,
                "type": "VIEW_FILE",
                "status": "DONE",
                "content": "late parallel step flushed after 1363",
            });
            writeln!(full_file, "{trailing_lower_step}").unwrap();
        }
        assert_eq!(
            inspect_antigravity_background_continuation(dir.path(), session_id, baseline),
            AntigravityBackgroundContinuationStatus::Completed(
                AntigravityBackgroundContinuationResult {
                    error_step_idx: 1323,
                    final_step_idx: 1363,
                    final_text: full_reply,
                    read_from_full_transcript: true,
                }
            )
        );
    }

    #[test]
    fn background_continuation_returns_no_continuation_without_steps_after_error() {
        let dir = TempDir::new().unwrap();
        let session_id = "no-continuation-after-400";
        create_test_trajectory(
            dir.path(),
            session_id,
            &[
                (
                    10,
                    ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    11,
                    ANTIGRAVITY_STEP_TYPE_USER_INPUT,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    12,
                    ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE,
                    ANTIGRAVITY_STEP_STATUS_ERROR,
                ),
                (
                    13,
                    ANTIGRAVITY_STEP_TYPE_ERROR_MESSAGE,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
            ],
            &[
                r#"{"step_index":13,"type":"ERROR_MESSAGE","status":"DONE","error_code":400,"content":"Request contains an invalid argument."}"#,
            ],
        );

        assert_eq!(
            inspect_antigravity_background_continuation(dir.path(), session_id, baseline_at(10)),
            AntigravityBackgroundContinuationStatus::NoContinuation
        );
        assert_eq!(
            inspect_antigravity_background_continuation(
                dir.path(),
                "missing-trajectory-db",
                baseline_at(10)
            ),
            AntigravityBackgroundContinuationStatus::NoTrajectory
        );
    }

    #[test]
    fn background_continuation_ignores_historical_error_message_before_baseline() {
        let dir = TempDir::new().unwrap();
        let session_id = "historical-error-ignored";
        create_test_trajectory(
            dir.path(),
            session_id,
            &[
                (
                    50,
                    ANTIGRAVITY_STEP_TYPE_ERROR_MESSAGE,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    51,
                    ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    52,
                    ANTIGRAVITY_STEP_TYPE_USER_INPUT,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    53,
                    ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
            ],
            &[
                r#"{"step_index":50,"type":"ERROR_MESSAGE","status":"DONE","error_code":400}"#,
                r#"{"step_index":51,"type":"PLANNER_RESPONSE","status":"DONE","content":"Old turn reply."}"#,
                r#"{"step_index":53,"type":"PLANNER_RESPONSE","status":"DONE","content":"Should not be recovered from old error."}"#,
            ],
        );

        assert_eq!(
            inspect_antigravity_background_continuation(dir.path(), session_id, baseline_at(51)),
            AntigravityBackgroundContinuationStatus::NoContinuation
        );
    }

    #[test]
    fn background_continuation_detects_stalled_error_after_progress_without_false_failing_tool_error()
     {
        let dir = TempDir::new().unwrap();
        let session_id = "continuation-stalled-on-second-error";
        create_test_trajectory(
            dir.path(),
            session_id,
            &[
                (
                    100,
                    ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    101,
                    ANTIGRAVITY_STEP_TYPE_USER_INPUT,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    102,
                    ANTIGRAVITY_STEP_TYPE_ERROR_MESSAGE,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    103,
                    ANTIGRAVITY_STEP_TYPE_RUN_COMMAND,
                    ANTIGRAVITY_STEP_STATUS_ERROR,
                ),
            ],
            &[
                r#"{"step_index":102,"type":"ERROR_MESSAGE","status":"DONE","error_code":400}"#,
                r#"{"step_index":103,"type":"RUN_COMMAND","status":"ERROR"}"#,
            ],
        );
        // A failed RUN_COMMAND tool call is normal execution, not a stalled cascade.
        assert_eq!(
            inspect_antigravity_background_continuation(dir.path(), session_id, baseline_at(100)),
            AntigravityBackgroundContinuationStatus::InProgress {
                error_step_idx: 102,
                latest_step_idx: 103,
                active_step_count: 0,
            }
        );

        let db_path = trajectory_db_path(dir.path(), session_id).unwrap();
        let conn = Connection::open(&db_path).unwrap();
        // A failed PLANNER_RESPONSE after the error signals a stalled continuation.
        conn.execute(
            "INSERT INTO steps (idx, step_type, status) VALUES (104, 15, 7)",
            [],
        )
        .unwrap();
        assert_eq!(
            inspect_antigravity_background_continuation(dir.path(), session_id, baseline_at(100)),
            AntigravityBackgroundContinuationStatus::StalledOnError {
                error_step_idx: 102,
                latest_step_idx: 104,
            }
        );

        // A second ERROR_MESSAGE step after earlier continuation progress also stalls.
        conn.execute(
            "INSERT INTO steps (idx, step_type, status) VALUES (105, 17, 3)",
            [],
        )
        .unwrap();
        assert_eq!(
            inspect_antigravity_background_continuation(dir.path(), session_id, baseline_at(100)),
            AntigravityBackgroundContinuationStatus::StalledOnError {
                error_step_idx: 105,
                latest_step_idx: 105,
            }
        );
    }

    #[test]
    fn background_continuation_ignores_in_turn_tool_error_and_consecutive_error_bursts() {
        // 1. An earlier in-turn tool/hook ERROR_MESSAGE followed by a later API 400
        //    must classify as NoContinuation (not StalledOnError).
        let dir = TempDir::new().unwrap();
        let session_id = "tool-error-before-400";
        create_test_trajectory(
            dir.path(),
            session_id,
            &[
                (
                    200,
                    ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    201,
                    ANTIGRAVITY_STEP_TYPE_USER_INPUT,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    202,
                    ANTIGRAVITY_STEP_TYPE_ERROR_MESSAGE,
                    ANTIGRAVITY_STEP_STATUS_ERROR,
                ),
                (
                    203,
                    ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE,
                    ANTIGRAVITY_STEP_STATUS_ERROR,
                ),
                (
                    204,
                    ANTIGRAVITY_STEP_TYPE_ERROR_MESSAGE,
                    ANTIGRAVITY_STEP_STATUS_ERROR,
                ),
            ],
            &[
                r#"{"step_index":202,"type":"ERROR_MESSAGE","status":"ERROR","content":"Encountered error in step execution: pre-tool hook rejected path"}"#,
                r#"{"step_index":204,"type":"ERROR_MESSAGE","status":"ERROR","error_code":400,"content":"Request contains an invalid argument."}"#,
            ],
        );
        assert_eq!(
            inspect_antigravity_background_continuation(dir.path(), session_id, baseline_at(200)),
            AntigravityBackgroundContinuationStatus::NoContinuation
        );

        // 2. Consecutive transient 502 ERROR_MESSAGE rows with no intervening
        //    non-error step must classify as NoContinuation (not StalledOnError).
        let burst_session_id = "consecutive-502-burst";
        create_test_trajectory(
            dir.path(),
            burst_session_id,
            &[
                (
                    300,
                    ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    301,
                    ANTIGRAVITY_STEP_TYPE_USER_INPUT,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    302,
                    ANTIGRAVITY_STEP_TYPE_ERROR_MESSAGE,
                    ANTIGRAVITY_STEP_STATUS_ERROR,
                ),
                (
                    303,
                    ANTIGRAVITY_STEP_TYPE_ERROR_MESSAGE,
                    ANTIGRAVITY_STEP_STATUS_ERROR,
                ),
                (
                    304,
                    ANTIGRAVITY_STEP_TYPE_ERROR_MESSAGE,
                    ANTIGRAVITY_STEP_STATUS_ERROR,
                ),
            ],
            &[
                r#"{"step_index":302,"type":"ERROR_MESSAGE","status":"ERROR","error_code":502,"content":"Bad Gateway"}"#,
                r#"{"step_index":303,"type":"ERROR_MESSAGE","status":"ERROR","error_code":502,"content":"Bad Gateway"}"#,
                r#"{"step_index":304,"type":"ERROR_MESSAGE","status":"ERROR","error_code":502,"content":"Bad Gateway"}"#,
            ],
        );
        assert_eq!(
            inspect_antigravity_background_continuation(
                dir.path(),
                burst_session_id,
                baseline_at(300)
            ),
            AntigravityBackgroundContinuationStatus::NoContinuation
        );

        // 3. Verify open_trajectory_readonly enforces PRAGMA query_only = ON.
        let db_path = trajectory_db_path(dir.path(), session_id).unwrap();
        let conn = open_trajectory_readonly(&db_path).unwrap();
        let query_only: i64 = conn
            .pragma_query_value(None, "query_only", |row| row.get(0))
            .unwrap();
        assert_eq!(query_only, 1);
    }

    #[test]
    fn background_continuation_snapshot_classifies_compaction_thinking_and_transcript_ahead_steps()
    {
        let dir = TempDir::new().unwrap();
        let session_id = "compaction-thinking-snapshot";
        create_test_trajectory(
            dir.path(),
            session_id,
            &[
                (
                    10,
                    ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    11,
                    ANTIGRAVITY_STEP_TYPE_USER_INPUT,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    12,
                    ANTIGRAVITY_STEP_TYPE_ERROR_MESSAGE,
                    ANTIGRAVITY_STEP_STATUS_ERROR,
                ),
            ],
            &[
                r#"{"step_index":12,"type":"ERROR_MESSAGE","status":"ERROR","error_code":400,"content":"Request contains an invalid argument."}"#,
            ],
        );

        let baseline = baseline_at(10);
        let initial =
            inspect_antigravity_background_continuation_snapshot(dir.path(), session_id, baseline);
        assert_eq!(
            initial.status,
            AntigravityBackgroundContinuationStatus::NoContinuation
        );
        assert_eq!(initial.observed_error_step_idx, Some(12));
        assert!(initial.error_flushed_to_transcript);
        assert!(!initial.latest_step_is_compaction_or_planner);

        // 1. Transcript flushes a RUNNING high-thinking PLANNER_RESPONSE before
        //    SQLite commits step 13 -> must be detected as active InProgress.
        let transcript_path = transcript_jsonl_path(dir.path(), session_id).unwrap();
        {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&transcript_path)
                .unwrap();
            writeln!(
                file,
                r#"{{"step_index":13,"type":"PLANNER_RESPONSE","status":"RUNNING","thinking":"Deep reasoning over compacted context..."}}"#
            )
            .unwrap();
        }
        let transcript_ahead =
            inspect_antigravity_background_continuation_snapshot(dir.path(), session_id, baseline);
        assert_eq!(
            transcript_ahead.status,
            AntigravityBackgroundContinuationStatus::InProgress {
                error_step_idx: 12,
                latest_step_idx: 13,
                active_step_count: 1,
            }
        );
        assert!(transcript_ahead.latest_step_is_compaction_or_planner);
        assert!(
            transcript_ahead
                .activity
                .has_file_activity_since(&initial.activity)
        );

        // 2. SQLite commits step 13 as a completed CHECKPOINT (compaction) with
        //    zero active steps -> must classify as compaction/planner continuation.
        let db_path = trajectory_db_path(dir.path(), session_id).unwrap();
        let conn = Connection::open(&db_path).unwrap();
        conn.execute(
            "INSERT INTO steps (idx, step_type, status) VALUES (13, 99, 3)",
            [],
        )
        .unwrap();
        {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&transcript_path)
                .unwrap();
            writeln!(
                file,
                r#"{{"step_index":13,"type":"CHECKPOINT","status":"DONE","content":"Compacted history."}}"#
            )
            .unwrap();
        }
        let checkpoint_done =
            inspect_antigravity_background_continuation_snapshot(dir.path(), session_id, baseline);
        assert_eq!(
            checkpoint_done.status,
            AntigravityBackgroundContinuationStatus::InProgress {
                error_step_idx: 12,
                latest_step_idx: 13,
                active_step_count: 0,
            }
        );
        assert!(checkpoint_done.latest_step_is_compaction_or_planner);

        // 3. Thinking-only PLANNER_RESPONSE (DONE with empty content) remains
        //    InProgress and classified as compaction/planner.
        conn.execute(
            "INSERT INTO steps (idx, step_type, status) VALUES (14, 15, 3)",
            [],
        )
        .unwrap();
        {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&transcript_path)
                .unwrap();
            writeln!(
                file,
                r#"{{"step_index":14,"type":"PLANNER_RESPONSE","status":"DONE","thinking":"Still planning","content":""}}"#
            )
            .unwrap();
        }
        let thinking_only =
            inspect_antigravity_background_continuation_snapshot(dir.path(), session_id, baseline);
        assert_eq!(
            thinking_only.status,
            AntigravityBackgroundContinuationStatus::InProgress {
                error_step_idx: 12,
                latest_step_idx: 14,
                active_step_count: 0,
            }
        );
        assert!(thinking_only.latest_step_is_compaction_or_planner);

        // 4. Plain DONE RUN_COMMAND step does NOT set compaction/planner flag.
        conn.execute(
            "INSERT INTO steps (idx, step_type, status) VALUES (15, 21, 3)",
            [],
        )
        .unwrap();
        {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&transcript_path)
                .unwrap();
            writeln!(
                file,
                r#"{{"step_index":15,"type":"RUN_COMMAND","status":"DONE","content":"ok"}}"#
            )
            .unwrap();
        }
        let plain_tool =
            inspect_antigravity_background_continuation_snapshot(dir.path(), session_id, baseline);
        assert_eq!(
            plain_tool.status,
            AntigravityBackgroundContinuationStatus::InProgress {
                error_step_idx: 12,
                latest_step_idx: 15,
                active_step_count: 0,
            }
        );
        assert!(!plain_tool.latest_step_is_compaction_or_planner);
    }

    #[test]
    fn background_continuation_snapshot_tracks_gen_metadata_and_quiet_stability() {
        let dir = TempDir::new().unwrap();
        let session_id = "gen-metadata-activity";
        create_test_trajectory(
            dir.path(),
            session_id,
            &[
                (
                    1,
                    ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    2,
                    ANTIGRAVITY_STEP_TYPE_USER_INPUT,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    3,
                    ANTIGRAVITY_STEP_TYPE_ERROR_MESSAGE,
                    ANTIGRAVITY_STEP_STATUS_ERROR,
                ),
            ],
            &[
                r#"{"step_index":3,"type":"ERROR_MESSAGE","status":"ERROR","error_code":400,"content":"Request contains an invalid argument."}"#,
            ],
        );

        let db_path = trajectory_db_path(dir.path(), session_id).unwrap();
        let conn = Connection::open(&db_path).unwrap();
        conn.execute(
            "CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB)",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO gen_metadata (idx, data) VALUES (7, X'00')", [])
            .unwrap();

        let baseline = baseline_at(1);
        let first =
            inspect_antigravity_background_continuation_snapshot(dir.path(), session_id, baseline);
        let second =
            inspect_antigravity_background_continuation_snapshot(dir.path(), session_id, baseline);
        assert_eq!(first.activity.max_gen_idx, 7);
        assert!(
            !second.activity.has_progress_since(&first.activity),
            "reading a quiet stopped trajectory must not synthesize fake progress"
        );

        // A new gen_metadata row (e.g. compaction or retry LLM call) advances activity.
        conn.execute("INSERT INTO gen_metadata (idx, data) VALUES (8, X'01')", [])
            .unwrap();
        let third =
            inspect_antigravity_background_continuation_snapshot(dir.path(), session_id, baseline);
        assert_eq!(third.activity.max_gen_idx, 8);
        assert!(third.activity.has_gen_activity_since(&second.activity));
        assert!(third.activity.has_progress_since(&second.activity));
    }

    #[test]
    fn background_continuation_snapshot_classifies_transcript_ahead_terminal_planner_error_as_stalled()
     {
        let dir = TempDir::new().unwrap();
        let session_id = "transcript-ahead-terminal-planner-error";
        create_test_trajectory(
            dir.path(),
            session_id,
            &[
                (
                    10,
                    ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    11,
                    ANTIGRAVITY_STEP_TYPE_USER_INPUT,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    12,
                    ANTIGRAVITY_STEP_TYPE_ERROR_MESSAGE,
                    ANTIGRAVITY_STEP_STATUS_ERROR,
                ),
            ],
            &[
                r#"{"step_index":12,"type":"ERROR_MESSAGE","status":"ERROR","error_code":400,"content":"Request contains an invalid argument."}"#,
            ],
        );

        let baseline = baseline_at(10);
        let transcript_path = transcript_jsonl_path(dir.path(), session_id).unwrap();

        // Transcript-ahead failed PLANNER_RESPONSE must map to StalledOnError,
        // not InProgress.
        {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&transcript_path)
                .unwrap();
            writeln!(
                file,
                r#"{{"step_index":13,"type":"PLANNER_RESPONSE","status":"ERROR","content":""}}"#
            )
            .unwrap();
        }
        let planner_error =
            inspect_antigravity_background_continuation_snapshot(dir.path(), session_id, baseline);
        assert_eq!(
            planner_error.status,
            AntigravityBackgroundContinuationStatus::StalledOnError {
                error_step_idx: 12,
                latest_step_idx: 13,
            }
        );
        assert!(!planner_error.latest_step_is_compaction_or_planner);

        // Transcript-ahead canceled PLANNER_RESPONSE also maps to StalledOnError.
        {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&transcript_path)
                .unwrap();
            writeln!(
                file,
                r#"{{"step_index":14,"type":"PLANNER_RESPONSE","status":"CANCELED","content":""}}"#
            )
            .unwrap();
        }
        let planner_canceled =
            inspect_antigravity_background_continuation_snapshot(dir.path(), session_id, baseline);
        assert_eq!(
            planner_canceled.status,
            AntigravityBackgroundContinuationStatus::StalledOnError {
                error_step_idx: 12,
                latest_step_idx: 14,
            }
        );

        // A failed tool step (RUN_COMMAND ERROR) ahead of SQLite remains
        // InProgress because the planner may recover from tool failures.
        {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&transcript_path)
                .unwrap();
            writeln!(
                file,
                r#"{{"step_index":15,"type":"RUN_COMMAND","status":"ERROR","content":"exit 1"}}"#
            )
            .unwrap();
        }
        let tool_error =
            inspect_antigravity_background_continuation_snapshot(dir.path(), session_id, baseline);
        assert_eq!(
            tool_error.status,
            AntigravityBackgroundContinuationStatus::InProgress {
                error_step_idx: 12,
                latest_step_idx: 15,
                active_step_count: 0,
            }
        );
    }

    #[test]
    fn background_continuation_snapshot_scopes_active_steps_and_error_flush_to_latest_error() {
        let dir = TempDir::new().unwrap();
        let session_id = "scoped-active-steps-and-second-error";
        create_test_trajectory(
            dir.path(),
            session_id,
            &[
                (
                    10,
                    ANTIGRAVITY_STEP_TYPE_PLANNER_RESPONSE,
                    ANTIGRAVITY_STEP_STATUS_DONE,
                ),
                (
                    11,
                    ANTIGRAVITY_STEP_TYPE_RUN_COMMAND,
                    ANTIGRAVITY_STEP_STATUS_RUNNING,
                ),
                (
                    12,
                    ANTIGRAVITY_STEP_TYPE_ERROR_MESSAGE,
                    ANTIGRAVITY_STEP_STATUS_ERROR,
                ),
            ],
            &[
                r#"{"step_index":12,"type":"ERROR_MESSAGE","status":"ERROR","error_code":400,"content":"Request contains an invalid argument."}"#,
            ],
        );

        let baseline = baseline_at(10);
        let first_error =
            inspect_antigravity_background_continuation_snapshot(dir.path(), session_id, baseline);
        assert_eq!(
            first_error.status,
            AntigravityBackgroundContinuationStatus::NoContinuation
        );
        assert_eq!(first_error.observed_error_step_idx, Some(12));
        assert!(first_error.error_flushed_to_transcript);
        assert_eq!(
            first_error.activity.turn_active_step_count, 0,
            "pre-error RUNNING step 11 must not count as post-error active work"
        );

        // A second ERROR_MESSAGE lands in SQLite (step 13) before flushing to
        // transcript.jsonl -> error_flushed_to_transcript must be false for step 13
        // even though earlier step 12 is already present in transcript.jsonl.
        let db_path = trajectory_db_path(dir.path(), session_id).unwrap();
        let conn = Connection::open(&db_path).unwrap();
        conn.execute(
            "INSERT INTO steps (idx, step_type, status) VALUES (13, 17, 7)",
            [],
        )
        .unwrap();
        let second_error_sqlite_only =
            inspect_antigravity_background_continuation_snapshot(dir.path(), session_id, baseline);
        assert_eq!(second_error_sqlite_only.observed_error_step_idx, Some(13));
        assert!(
            !second_error_sqlite_only.error_flushed_to_transcript,
            "earlier error step 12 in transcript must not mark newer error step 13 as flushed"
        );
        assert_eq!(second_error_sqlite_only.activity.turn_active_step_count, 0);

        // Once step 13 itself flushes to transcript.jsonl, error_flushed_to_transcript becomes true.
        let transcript_path = transcript_jsonl_path(dir.path(), session_id).unwrap();
        {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&transcript_path)
                .unwrap();
            writeln!(
                file,
                r#"{{"step_index":13,"type":"ERROR_MESSAGE","status":"ERROR","error_code":400,"content":"Request contains an invalid argument."}}"#
            )
            .unwrap();
        }
        let second_error_flushed =
            inspect_antigravity_background_continuation_snapshot(dir.path(), session_id, baseline);
        assert_eq!(second_error_flushed.observed_error_step_idx, Some(13));
        assert!(second_error_flushed.error_flushed_to_transcript);
    }

    #[test]
    fn antigravity_unified_cli_detection_and_dual_data_dir_resolution() {
        let mut config = AcpProviderConfig {
            command: "/home/dev/.vibex/acp-agents/agents/antigravity/1.5.32-hash/antigravity"
                .to_string(),
            args: vec!["acp".to_string()],
            env: Vec::new(),
            cwd_template: None,
            process_strategy: vibex_core::AcpProcessStrategy::default(),
            terminal_tools: true,
            terminal_auth: false,
            models: Vec::new(),
            modes: Vec::new(),
            features: Vec::new(),
            disabled_tools: Vec::new(),
        };
        assert!(is_antigravity_unified_cli_acp(&config));
        assert!(command_stem_is_antigravity_cli(&config.command));

        config.command = "/usr/bin/agy".to_string();
        assert!(is_antigravity_unified_cli_acp(&config));
        assert!(command_stem_is_antigravity_cli(&config.command));

        config.command =
            "/home/dev/.vibex/acp-agents/agents/antigravity/1.5.2-hash/agy_acp_server.par"
                .to_string();
        config.args = vec!["--uid=".to_string()];
        assert!(!is_antigravity_unified_cli_acp(&config));
        assert!(!command_stem_is_antigravity_cli(&config.command));

        config.command = "antigravity-acp".to_string();
        config.args.clear();
        assert!(!is_antigravity_unified_cli_acp(&config));

        let dir = tempfile::tempdir().unwrap();
        let cli_db = dir
            .path()
            .join(ANTIGRAVITY_CLI_SUBDIR)
            .join(CONVERSATIONS_SUBDIR)
            .join("cli-session.db");
        let acp_db = dir
            .path()
            .join(ANTIGRAVITY_ACP_SUBDIR)
            .join(CONVERSATIONS_SUBDIR)
            .join("legacy-session.db");
        std::fs::create_dir_all(cli_db.parent().unwrap()).unwrap();
        std::fs::create_dir_all(acp_db.parent().unwrap()).unwrap();
        std::fs::write(&cli_db, b"").unwrap();
        std::fs::write(&acp_db, b"").unwrap();

        assert_eq!(trajectory_db_path(dir.path(), "cli-session"), Some(cli_db));
        assert_eq!(
            trajectory_db_path(dir.path(), "legacy-session"),
            Some(acp_db)
        );
    }

    #[test]
    fn ensure_antigravity_gemini_dir_arg_only_applies_to_unified_cli_with_absolute_path() {
        let isolated_dir = tempfile::tempdir().unwrap();
        let isolated_path = isolated_dir.path().to_string_lossy().into_owned();

        let unified_config = AcpProviderConfig {
            command: "/home/dev/.vibex/acp-agents/agents/antigravity/1.6.2-hash/antigravity"
                .to_string(),
            args: vec!["acp".to_string(), "--process-per-session".to_string()],
            env: Vec::new(),
            cwd_template: None,
            process_strategy: vibex_core::AcpProcessStrategy::default(),
            terminal_tools: true,
            terminal_auth: false,
            models: Vec::new(),
            modes: Vec::new(),
            features: Vec::new(),
            disabled_tools: Vec::new(),
        };

        let mut unified_args = unified_config.args.clone();
        ensure_antigravity_gemini_dir_arg(&unified_config, &mut unified_args, Some(&isolated_path));
        assert_eq!(
            unified_args,
            vec![
                "acp".to_string(),
                "--process-per-session".to_string(),
                "--gemini-dir".to_string(),
                isolated_path.clone(),
            ]
        );

        // Idempotent when already specified (via --gemini-dir or --gemini_dir=).
        ensure_antigravity_gemini_dir_arg(&unified_config, &mut unified_args, Some(&isolated_path));
        assert_eq!(unified_args.len(), 4);

        let mut underscore_args = vec!["acp".to_string(), "--gemini_dir=/custom/dir".to_string()];
        ensure_antigravity_gemini_dir_arg(
            &unified_config,
            &mut underscore_args,
            Some(&isolated_path),
        );
        assert_eq!(
            underscore_args,
            vec!["acp".to_string(), "--gemini_dir=/custom/dir".to_string()]
        );

        // Relative paths are ignored because unified CLI rejects non-absolute --gemini-dir.
        let mut relative_args = vec!["acp".to_string()];
        ensure_antigravity_gemini_dir_arg(&unified_config, &mut relative_args, Some(".gemini"));
        assert_eq!(relative_args, vec!["acp".to_string()]);

        // Legacy standalone agy_acp_server does not accept --gemini-dir.
        let legacy_config = AcpProviderConfig {
            command: "/home/dev/.vibex/acp-agents/agents/antigravity/1.5.2-hash/agy_acp_server.par"
                .to_string(),
            args: vec!["--uid=".to_string()],
            ..unified_config
        };
        let mut legacy_args = legacy_config.args.clone();
        ensure_antigravity_gemini_dir_arg(&legacy_config, &mut legacy_args, Some(&isolated_path));
        assert_eq!(legacy_args, vec!["--uid=".to_string()]);
    }

    #[test]
    fn antigravity_1_5_32_version_gate_and_url_rewriting_are_strictly_scoped() {
        let agy = AgentId::parse("antigravity").unwrap();
        let codex = AgentId::parse("codex").unwrap();

        assert!(is_antigravity_1_5_32_version(&agy, Some("1.5.32")));
        assert!(is_antigravity_1_5_32_version(&agy, Some(" 1.5.32 ")));
        assert!(!is_antigravity_1_5_32_version(&agy, Some("1.5.2")));
        assert!(!is_antigravity_1_5_32_version(&agy, Some("1.5.31")));
        assert!(!is_antigravity_1_5_32_version(&agy, Some("1.5.33")));
        assert!(!is_antigravity_1_5_32_version(&agy, Some("1.6.1")));
        assert!(!is_antigravity_1_5_32_version(&agy, None));
        assert!(!is_antigravity_1_5_32_version(&codex, Some("1.5.32")));

        assert_eq!(
            rewrite_antigravity_1_5_32_onboarding_url(
                "http://127.0.0.1:57659/onboarding?login=true&acpOnboarding=1"
            )
            .as_deref(),
            Some("http://127.0.0.1:57659/onboarding?login=true&acpOnboarding=1&useWebSocket=false")
        );
        assert_eq!(
            rewrite_antigravity_1_5_32_onboarding_url(
                "http://localhost:58907/onboarding?login=true&acpOnboarding=1"
            )
            .as_deref(),
            Some("http://localhost:58907/onboarding?login=true&acpOnboarding=1&useWebSocket=false")
        );
        assert_eq!(
            rewrite_antigravity_1_5_32_onboarding_url(
                "http://127.0.0.1:57659/onboarding?login=true&acpOnboarding=1&useWebSocket=false"
            ),
            None
        );
        assert_eq!(
            rewrite_antigravity_1_5_32_onboarding_url(
                "http://127.0.0.1:57659/onboarding?login=true&acpOnboarding=1&usewebsocket=true"
            ),
            None
        );
        assert_eq!(
            rewrite_antigravity_1_5_32_onboarding_url(
                "https://127.0.0.1:57659/onboarding?login=true&acpOnboarding=1"
            ),
            None
        );
        assert_eq!(
            rewrite_antigravity_1_5_32_onboarding_url(
                "http://example.com:57659/onboarding?login=true&acpOnboarding=1"
            ),
            None
        );
        assert_eq!(
            rewrite_antigravity_1_5_32_onboarding_url(
                "http://127.0.0.1:57659/callback?acpOnboarding=1"
            ),
            None
        );
        assert_eq!(
            rewrite_antigravity_1_5_32_onboarding_url(
                "http://127.0.0.1:57659/onboarding?login=true"
            ),
            None
        );

        let log_line = "I1221 15:05:10.300000 1234 manager.go:1220] Opening browser for Google sign-in: http://127.0.0.1:57659/onboarding?login=true&acpOnboarding=1";
        assert_eq!(
            extract_antigravity_onboarding_url_from_log_line(log_line).as_deref(),
            Some("http://127.0.0.1:57659/onboarding?login=true&acpOnboarding=1")
        );
    }

    #[tokio::test]
    async fn antigravity_1_5_32_onboarding_ws_probe_distinguishes_200_and_101() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        async fn spawn_mock_ws_server(
            response: &'static str,
        ) -> (u16, tokio::task::JoinHandle<()>) {
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
                .await
                .unwrap();
            let port = listener.local_addr().unwrap().port();
            let handle = tokio::spawn(async move {
                if let Ok((mut stream, _)) = listener.accept().await {
                    let mut req_buf = [0u8; 512];
                    let _ = stream.read(&mut req_buf).await;
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.shutdown().await;
                }
            });
            (port, handle)
        }

        let (broken_port, broken_handle) = spawn_mock_ws_server(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 2\r\n\r\n{}",
        )
        .await;
        assert!(probe_loopback_websocket_upgrade_rejected("127.0.0.1", broken_port).await);
        let _ = broken_handle.await;

        let (working_port, working_handle) = spawn_mock_ws_server(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
        )
        .await;
        assert!(!probe_loopback_websocket_upgrade_rejected("127.0.0.1", working_port).await);
        let _ = working_handle.await;
    }

    #[tokio::test]
    async fn antigravity_1_5_32_onboarding_watcher_rewrites_and_skips_other_versions() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let agy = AgentId::parse("antigravity").unwrap();
        let home_dir = tempfile::tempdir().unwrap();
        let capture_dir = tempfile::tempdir().unwrap();
        let gemini_home = home_dir.path().join(".gemini");
        let log_dir = gemini_home.join(ANTIGRAVITY_CLI_SUBDIR).join("log");
        std::fs::create_dir_all(&log_dir).unwrap();

        let launch_env = vec![
            (
                "HOME".to_string(),
                home_dir.path().to_string_lossy().into_owned(),
            ),
            (
                "USERPROFILE".to_string(),
                home_dir.path().to_string_lossy().into_owned(),
            ),
            (
                GEMINI_HOME_ENV_VAR.to_string(),
                gemini_home.to_string_lossy().into_owned(),
            ),
            (
                VIBEX_AUTH_BROWSER_CAPTURE_DIR_ENV.to_string(),
                capture_dir.path().to_string_lossy().into_owned(),
            ),
        ];

        // Future version or non-OAuth method must never activate the workaround.
        assert!(
            spawn_antigravity_1_5_32_onboarding_workaround(
                &agy,
                Some("1.5.33"),
                "oauth-personal",
                &launch_env
            )
            .is_none()
        );
        assert!(
            spawn_antigravity_1_5_32_onboarding_workaround(
                &agy,
                Some("1.5.32"),
                "gemini-api-key",
                &launch_env
            )
            .is_none()
        );
        assert!(
            !capture_dir
                .path()
                .join(ANTIGRAVITY_1_5_32_ONBOARDING_WORKAROUND_MARKER)
                .exists()
        );

        // Pre-existing log line before authenticate must be ignored.
        let stale_log = log_dir.join("acp-worker-old.log");
        std::fs::write(
            &stale_log,
            "I1221 15:00:00.000000 1 manager.go:1220] Opening browser for Google sign-in: http://127.0.0.1:1/onboarding?login=true&acpOnboarding=1\n",
        )
        .unwrap();

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut req_buf = [0u8; 512];
                let _ = stream.read(&mut req_buf).await;
                let _ = stream
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n")
                    .await;
                let _ = stream.shutdown().await;
            }
        });

        let _guard = spawn_antigravity_1_5_32_onboarding_workaround(
            &agy,
            Some("1.5.32"),
            "oauth-personal",
            &launch_env,
        )
        .expect("1.5.32 OAuth should activate workaround");
        assert!(
            capture_dir
                .path()
                .join(ANTIGRAVITY_1_5_32_ONBOARDING_WORKAROUND_MARKER)
                .is_file()
        );

        let worker_log = log_dir.join("acp-worker-live.log");
        std::fs::write(
            &worker_log,
            format!(
                "I1221 15:05:10.300000 1234 manager.go:1220] Opening browser for Google sign-in: http://127.0.0.1:{port}/onboarding?login=true&acpOnboarding=1\n"
            ),
        )
        .unwrap();

        let captured = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Ok(entries) = std::fs::read_dir(capture_dir.path()) {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        if path.extension().is_some_and(|ext| ext == "url")
                            && let Ok(content) = std::fs::read_to_string(&path)
                        {
                            return content.trim().to_string();
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("watcher should write rewritten onboarding URL to capture dir");

        assert_eq!(
            captured,
            format!(
                "http://127.0.0.1:{port}/onboarding?login=true&acpOnboarding=1&useWebSocket=false"
            )
        );
        let _ = server.await;
    }

    #[test]
    fn external_browser_url_validation_allows_http_https_and_rejects_malformed_urls() {
        assert_eq!(
            validated_external_browser_url("https://accounts.google.com/o/oauth2/auth?x=1"),
            Some("https://accounts.google.com/o/oauth2/auth?x=1")
        );
        assert_eq!(
            validated_external_browser_url(
                "  http://127.0.0.1:57659/onboarding?useWebSocket=false  "
            ),
            Some("http://127.0.0.1:57659/onboarding?useWebSocket=false")
        );

        for rejected in [
            "",
            "   ",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "ftp://example.com/file",
            "/usr/bin/calc",
            "--remote-debugging-port=9222",
            "https://accounts.google.com/auth\n--flag",
            "https://accounts.google.com/auth\r--flag",
            "https://accounts.google.com/auth\t--flag",
            "https://accounts.google.com/auth\0null",
            "https://accounts.google.com/auth\x1b[31m",
            "\x07https://accounts.google.com/auth",
        ] {
            assert_eq!(
                validated_external_browser_url(rejected),
                None,
                "expected URL to be rejected: {rejected:?}"
            );
        }
    }

    #[test]
    fn configure_system_browser_open_command_sets_args_and_wires_process_hygiene() {
        let cmd = configure_system_browser_open_command(
            "gio",
            &["open"],
            "https://accounts.google.com/o/oauth2",
        );
        assert_eq!(cmd.get_program(), "gio");
        let args: Vec<&str> = cmd.get_args().map(|arg| arg.to_str().unwrap()).collect();
        assert_eq!(args, vec!["open", "https://accounts.google.com/o/oauth2"]);

        let source = include_str!("antigravity.rs");
        let production = source
            .split("\n#[cfg(test)]\nmod tests")
            .next()
            .unwrap_or(source);
        let fn_body = production
            .split("fn configure_system_browser_open_command(")
            .nth(1)
            .and_then(|rest| rest.split("\n#[cfg(unix)]").next())
            .expect("configure_system_browser_open_command body");
        assert!(
            fn_body.contains(
                "crate::process_environment::sanitize_inherited_appimage_environment(&mut command)"
            ),
            "browser opener command must sanitize inherited AppImage environment"
        );
        assert!(
            fn_body
                .contains("vibex_core::process_environment::apply_windows_no_window(&mut command)"),
            "browser opener command must suppress console windows on Windows"
        );
        assert!(
            fn_body.contains(".stdin(std::process::Stdio::null())")
                && fn_body.contains(".stdout(std::process::Stdio::null())")
                && fn_body.contains(".stderr(std::process::Stdio::null())"),
            "browser opener command must redirect stdio to Stdio::null()"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "invoked as a child process by browser opener AppImage sanitization test"]
    fn browser_opener_appimage_sanitization_helper() {
        use std::collections::BTreeMap;
        use std::ffi::{OsStr, OsString};

        if std::env::var_os("VIBEX_TEST_BROWSER_OPENER_APPIMAGE").is_none() {
            return;
        }
        let command = configure_system_browser_open_command(
            "xdg-open",
            &[],
            "https://accounts.google.com/o/oauth2",
        );
        let envs: BTreeMap<OsString, Option<OsString>> = command
            .get_envs()
            .map(|(key, value)| (key.to_os_string(), value.map(OsStr::to_os_string)))
            .collect();
        assert_eq!(
            envs.get(OsStr::new("LD_LIBRARY_PATH")),
            Some(&Some(OsString::from("/opt/host/lib")))
        );
        assert_eq!(envs.get(OsStr::new("QT_PLUGIN_PATH")), Some(&None));
        assert_eq!(
            envs.get(OsStr::new("XDG_DATA_DIRS")),
            Some(&Some(OsString::from("/usr/share")))
        );
        assert_eq!(envs.get(OsStr::new("APPDIR")), Some(&None));
        assert_eq!(envs.get(OsStr::new("APPIMAGE")), Some(&None));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn configure_system_browser_open_command_strips_appimage_env_and_nulls_stdio() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "antigravity::tests::browser_opener_appimage_sanitization_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_TEST_BROWSER_OPENER_APPIMAGE", "1")
            .env("APPDIR", "/tmp/.mount_vibex-test")
            .env("APPIMAGE", "/opt/Vibex.AppImage")
            .env(
                "LD_LIBRARY_PATH",
                "/tmp/.mount_vibex-test/usr/lib:/opt/host/lib",
            )
            .env("QT_PLUGIN_PATH", "/tmp/.mount_vibex-test/usr/plugins")
            .env(
                "XDG_DATA_DIRS",
                "/tmp/.mount_vibex-test/usr/share:/usr/share",
            )
            .output()
            .expect("spawn browser opener AppImage test helper");
        assert!(
            output.status.success(),
            "AppImage sanitization helper failed: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );

        let dir = TempDir::new().unwrap();
        let report_path = dir.path().join("stdio.txt");
        let report_str = report_path.to_str().unwrap();
        let mut command = configure_system_browser_open_command(
            "/bin/sh",
            &[
                "-c",
                "exec 3<&0 4>&1 5>&2; printf '%s|%s|%s|%s' \"$(readlink /proc/self/fd/3)\" \"$(readlink /proc/self/fd/4)\" \"$(readlink /proc/self/fd/5)\" \"$2\" > \"$1\"",
                "_",
                report_str,
            ],
            "https://accounts.google.com/oauth",
        );
        let status = command.status().expect("spawn stdio probe");
        assert!(status.success());
        assert_eq!(
            std::fs::read_to_string(&report_path).unwrap(),
            "/dev/null|/dev/null|/dev/null|https://accounts.google.com/oauth"
        );
    }

    #[cfg(unix)]
    #[test]
    fn detached_browser_opener_reaper_prevents_zombies_on_unix() {
        let mut command = configure_system_browser_open_command(
            "/bin/sh",
            &["-c", "exit 0", "_"],
            "https://accounts.google.com/oauth",
        );
        let child = command.spawn().expect("spawn short-lived opener stub");
        let pid = child.id();

        let reaper = spawn_detached_browser_opener_reaper(child).expect("spawn reaper thread");
        reaper.join().expect("reaper thread completed cleanly");

        // SAFETY: `waitpid` with `WNOHANG` after `reaper.join()` checks that our
        // process no longer holds an unreaped zombie for `pid`; `ECHILD` proves
        // the background reaper thread already waited on it.
        let mut status: libc::c_int = 0;
        let wait_result = unsafe { libc::waitpid(pid as libc::pid_t, &mut status, libc::WNOHANG) };
        assert_eq!(
            wait_result, -1,
            "detached opener child pid {pid} must be reaped without leaving a zombie"
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD),
            "expected ECHILD proving reaper thread already waited on child pid {pid}"
        );
    }

    #[test]
    fn captured_onboarding_urls_and_marker_are_distinct_and_private() {
        let dir = TempDir::new().unwrap();
        let stamp = 1_700_000_000_000i64;
        let first_url = "http://127.0.0.1:57659/onboarding?state=first&useWebSocket=false";
        let second_url = "http://127.0.0.1:57659/onboarding?state=second&useWebSocket=false";

        write_captured_onboarding_url_at_stamp(dir.path(), first_url, stamp);
        write_captured_onboarding_url_at_stamp(dir.path(), second_url, stamp);

        let marker_path = dir
            .path()
            .join(ANTIGRAVITY_1_5_32_ONBOARDING_WORKAROUND_MARKER);
        write_private_capture_file_atomic(&marker_path, b"1").unwrap();

        let mut url_entries: Vec<(String, String)> = Vec::new();
        for entry in std::fs::read_dir(dir.path()).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(
                !name.contains(".tmp."),
                "unexpected temporary file left in capture dir: {name}"
            );
            if name.starts_with("agy_onboarding_") && name.ends_with(".url") {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    let mode = std::fs::metadata(entry.path())
                        .unwrap()
                        .permissions()
                        .mode()
                        & 0o777;
                    assert_eq!(mode, 0o600, "captured OAuth URL {name} must be 0600");
                }
                let content = std::fs::read_to_string(entry.path())
                    .unwrap()
                    .trim()
                    .to_string();
                url_entries.push((name, content));
            }
        }

        assert_eq!(
            url_entries.len(),
            2,
            "same-millisecond onboarding captures must not collide: {url_entries:?}"
        );
        let urls: HashSet<&str> = url_entries.iter().map(|(_, url)| url.as_str()).collect();
        assert!(urls.contains(first_url));
        assert!(urls.contains(second_url));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let marker_mode = std::fs::metadata(&marker_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(marker_mode, 0o600, "onboarding marker must be 0600");
        }
        assert_eq!(std::fs::read(&marker_path).unwrap(), b"1");
    }

    #[cfg(unix)]
    #[test]
    fn captured_file_atomic_write_refuses_symlink_traversal() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let temp = TempDir::new().unwrap();
        let capture_dir = temp.path().join("capture");
        std::fs::create_dir_all(&capture_dir).unwrap();
        let victim = temp.path().join("victim.txt");
        std::fs::write(&victim, b"secret-untouched").unwrap();

        let dst_path = capture_dir.join("agy_onboarding_target.url");
        let pid = std::process::id();
        let planted_tmp = capture_dir.join(format!(".agy_onboarding_target.url.tmp.{pid}.0"));
        symlink(&victim, &planted_tmp).unwrap();

        let counter = AtomicU64::new(0);
        write_private_capture_file_atomic_with_counter(
            &dst_path,
            b"https://accounts.google.com/o/oauth2/auth?state=abc\n",
            &counter,
        )
        .unwrap();

        assert_eq!(std::fs::read(&victim).unwrap(), b"secret-untouched");
        assert_eq!(
            std::fs::read_to_string(&dst_path).unwrap(),
            "https://accounts.google.com/o/oauth2/auth?state=abc\n"
        );
        assert_eq!(
            std::fs::metadata(&dst_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(counter.load(Ordering::Relaxed) >= 2);

        // Replacing a symlink at the destination path must swap the directory
        // entry atomically without modifying the symlink target.
        let victim2 = temp.path().join("victim2.txt");
        std::fs::write(&victim2, b"still-untouched").unwrap();
        let dst_link = capture_dir.join("agy_onboarding_link.url");
        symlink(&victim2, &dst_link).unwrap();
        write_private_capture_file_atomic(&dst_link, b"https://example.com/auth\n").unwrap();
        assert_eq!(std::fs::read(&victim2).unwrap(), b"still-untouched");
        assert!(
            !std::fs::symlink_metadata(&dst_link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::metadata(&dst_link).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn captured_file_atomic_write_cleans_up_temp_file_on_rename_error() {
        let dir = TempDir::new().unwrap();
        let blocked_dst = dir.path().join("agy_onboarding_blocked.url");
        std::fs::create_dir_all(&blocked_dst).unwrap();

        let err = write_private_capture_file_atomic(&blocked_dst, b"https://example.com/auth\n")
            .unwrap_err();
        assert_ne!(err.kind(), ErrorKind::NotFound);

        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(
            leftovers.is_empty(),
            "rename error must clean up temporary sibling files: {leftovers:?}"
        );
    }

    #[test]
    fn transcript_tail_readers_bound_reads_when_file_grows_after_metadata() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("transcript.jsonl");
        let initial = "{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\"}\n{\"step_index\":2,\"type\":\"PLANNER_RESPONSE\"}\n";
        std::fs::write(&path, initial).unwrap();

        let snapshot_file_tail = File::open(&path).unwrap();
        let snapshot_file_step = File::open(&path).unwrap();
        let snapshot_file_missing_step = File::open(&path).unwrap();
        let recorded_len = snapshot_file_tail.metadata().unwrap().len();

        // Simulate an active Antigravity process streaming a huge newly
        // appended line after `metadata().len()` was sampled.
        let mut appender = OpenOptions::new().append(true).open(&path).unwrap();
        let appended = format!(
            "{{\"step_index\":99,\"payload\":\"{}\"}}\n",
            "z".repeat(256 * 1024)
        );
        appender.write_all(appended.as_bytes()).unwrap();
        appender.flush().unwrap();

        let lines = read_transcript_tail_lines_from_file(snapshot_file_tail, recorded_len)
            .expect("tail lines within recorded file_len");
        assert_eq!(
            lines,
            vec![
                "{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\"}".to_string(),
                "{\"step_index\":2,\"type\":\"PLANNER_RESPONSE\"}".to_string(),
            ],
            "read_transcript_tail_lines must never read newly appended bytes past file_len"
        );

        let found = read_transcript_step_entry_from_file(
            snapshot_file_step,
            recorded_len,
            2,
            TRANSCRIPT_FULL_TAIL_MAX_BYTES,
        )
        .expect("step 2 within recorded file_len must be found");
        assert_eq!(found["step_index"], 2);

        let not_seen = read_transcript_step_entry_from_file(
            snapshot_file_missing_step,
            recorded_len,
            99,
            TRANSCRIPT_FULL_TAIL_MAX_BYTES,
        );
        assert!(
            not_seen.is_none(),
            "read_transcript_step_entry must not read step 99 appended past file_len"
        );
    }
}
