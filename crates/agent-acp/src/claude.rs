//! Claude ACP extension and transcript contracts.
//!
//! Standard ACP messages remain handled by the generic runtime. Claude-only
//! `_claude/*` messages and JSONL transcript records are decoded here so they
//! can be bounded, deduplicated and routed through the same canonical event
//! pipeline without leaking provider payloads.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::fmt;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt as _;
use tokio::process::Command;
use vibex_agent::{RuntimeMetricName, RuntimeMetricResult, RuntimeObservability};
use vibex_core::ToolCallStatus;

use crate::{AgentEventInput, AgentEventInputSource};

const MAX_ID_LEN: usize = 160;
const MAX_TITLE_LEN: usize = 512;
const MAX_TEXT_LEN: usize = 8 * 1024;
const MAX_CLAUDE_TRANSCRIPT_LINE_BYTES: usize = 16 * 1024 * 1024;
const MAX_LIVE_PROMPT_FINGERPRINTS: usize = 1024;
const MAX_SEEN_EVENT_IDS: usize = 16_384;
const FINGERPRINT_DOMAIN: &[u8] = b"vibex/claude-prompt-fingerprint/v1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeExtensionEvent {
    pub native_event_id: String,
    pub tool_name: String,
    pub title: String,
    pub status: ToolCallStatus,
    pub raw_input: Option<Value>,
    pub output_summary: Option<String>,
    pub meta: BTreeMap<String, String>,
}

impl ClaudeExtensionEvent {
    pub fn into_event_input(self, compatibility_identity: &str) -> AgentEventInput {
        AgentEventInput {
            source: AgentEventInputSource::Live,
            compatibility_identity: compatibility_identity.to_string(),
            native_event_id: self.native_event_id,
            tool_name: self.tool_name,
            title: self.title,
            status: self.status,
            raw_input: self.raw_input,
            output_summary: self.output_summary,
            raw_output: None,
            content: None,
            locations: Vec::new(),
            meta: self.meta,
        }
    }
}

/// Decodes only versioned Claude extensions. Unknown `_claude/*` methods are
/// deliberately ignored so an adapter upgrade cannot break standard ACP.
pub fn decode_claude_extension(method: &str, params: &Value) -> Option<ClaudeExtensionEvent> {
    let kind = method.strip_prefix("_claude/")?;
    let kind = kind.to_ascii_lowercase();
    let event_kind = match kind.as_str() {
        "background_task" | "background_agent" | "task_notification" | "background_shell"
        | "task_update" => kind,
        _ => return None,
    };
    let native_event_id = bounded_id(
        first_string(params, &["taskId", "task_id", "eventId", "event_id", "id"])
            .unwrap_or_else(|| stable_extension_id(method, params)),
    );
    let title = bounded_text(
        first_string(params, &["title", "name", "description", "message"])
            .unwrap_or_else(|| event_kind.replace('_', " ")),
        MAX_TITLE_LEN,
    );
    let state = first_string(params, &["status", "state", "phase"])
        .unwrap_or_else(|| "started".to_string())
        .to_ascii_lowercase();
    let status = match state.as_str() {
        "completed" | "complete" | "done" | "settled" | "success" => ToolCallStatus::Completed,
        "failed" | "error" | "cancelled" | "canceled" => ToolCallStatus::Failed,
        "progress" | "running" | "in_progress" => ToolCallStatus::Progress,
        _ => ToolCallStatus::Started,
    };
    let output_summary = first_string(params, &["output", "result", "summary", "message"])
        .map(|value| bounded_text(value, MAX_TEXT_LEN));
    let mut meta = BTreeMap::new();
    meta.insert("kind".to_string(), event_kind.clone());
    if let Some(agent) = first_string(params, &["agent", "agentName", "agent_name"]) {
        meta.insert("agent".to_string(), bounded_text(agent, MAX_TITLE_LEN));
    }
    Some(ClaudeExtensionEvent {
        native_event_id,
        tool_name: format!("claude_{event_kind}"),
        title,
        status,
        raw_input: Some(params.clone()),
        output_summary,
        meta,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaudeTranscriptEventKind {
    Prompt,
    AgentMessage,
    Thinking,
    ToolCall,
    BackgroundTask,
    BackgroundShell,
    TaskNotification,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ClaudeTranscriptEvent {
    pub native_event_id: String,
    pub session_id: Option<String>,
    pub kind: ClaudeTranscriptEventKind,
    pub text: Option<String>,
    pub prompt_fingerprint: Option<String>,
    pub tool_name: Option<String>,
    pub status: ToolCallStatus,
    pub raw: Value,
}

pub fn claude_transcript_event_input(
    event: &ClaudeTranscriptEvent,
    compatibility_identity: &str,
) -> AgentEventInput {
    let (tool_name, title) = match event.kind {
        ClaudeTranscriptEventKind::BackgroundTask => {
            ("claude_background_task", "Claude background task")
        }
        ClaudeTranscriptEventKind::BackgroundShell => {
            ("claude_background_shell", "Claude background shell")
        }
        ClaudeTranscriptEventKind::TaskNotification => {
            ("claude_task_notification", "Claude task notification")
        }
        ClaudeTranscriptEventKind::ToolCall => (
            event.tool_name.as_deref().unwrap_or("claude_tool"),
            "Claude tool call",
        ),
        ClaudeTranscriptEventKind::Prompt => ("claude_prompt", "Claude prompt"),
        ClaudeTranscriptEventKind::AgentMessage => ("claude_message", "Claude message"),
        ClaudeTranscriptEventKind::Thinking => ("claude_thinking", "Claude thinking"),
    };
    let mut meta = BTreeMap::new();
    meta.insert("kind".to_string(), tool_name.to_string());
    AgentEventInput {
        source: AgentEventInputSource::Transcript,
        compatibility_identity: compatibility_identity.to_string(),
        native_event_id: event.native_event_id.clone(),
        tool_name: tool_name.to_string(),
        title: title.to_string(),
        status: event.status,
        raw_input: Some(event.raw.clone()),
        output_summary: event.text.clone(),
        raw_output: None,
        content: None,
        locations: Vec::new(),
        meta,
    }
}

impl fmt::Debug for ClaudeTranscriptEvent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClaudeTranscriptEvent")
            .field("native_event_id", &"<redacted>")
            .field(
                "session_id",
                &self.session_id.as_ref().map(|_| "<redacted>"),
            )
            .field("kind", &self.kind)
            .field("has_text", &self.text.is_some())
            .field("prompt_fingerprint", &self.prompt_fingerprint)
            .field("tool_name", &self.tool_name)
            .field("status", &self.status)
            .finish()
    }
}

/// Parses one Claude JSONL transcript line. Unsupported records return `None`;
/// malformed JSON is an error so a watcher can record a bounded diagnostic and
/// continue with the next line.
pub fn parse_claude_transcript_line(line: &str) -> Result<Option<ClaudeTranscriptEvent>, String> {
    let value: Value = serde_json::from_str(line).map_err(|_| "malformed_json".to_string())?;
    let object = value
        .as_object()
        .ok_or_else(|| "transcript_record_not_object".to_string())?;
    let record_type = object
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let native_event_id = bounded_id(
        first_string(&value, &["uuid", "id", "eventId"])
            .unwrap_or_else(|| stable_extension_id(record_type, &value)),
    );
    let session_id = first_string(&value, &["sessionId", "session_id"]);
    let message = value.get("message").unwrap_or(&value);
    let content = message.get("content").unwrap_or(message);
    let text = transcript_text(content).map(|text| bounded_text(text, MAX_TEXT_LEN));
    let prompt_fingerprint = (record_type == "user")
        .then(|| text.as_deref().map(claude_prompt_fingerprint))
        .flatten();
    let kind = match record_type {
        "user" => ClaudeTranscriptEventKind::Prompt,
        "assistant" | "result" => {
            if contains_content_type(content, "thinking") {
                ClaudeTranscriptEventKind::Thinking
            } else if contains_content_type(content, "tool_use") {
                ClaudeTranscriptEventKind::ToolCall
            } else {
                ClaudeTranscriptEventKind::AgentMessage
            }
        }
        "background_task" | "background_agent" | "task_update" => {
            ClaudeTranscriptEventKind::BackgroundTask
        }
        "background_shell" => ClaudeTranscriptEventKind::BackgroundShell,
        "task_notification" => ClaudeTranscriptEventKind::TaskNotification,
        _ => return Ok(None),
    };
    let status = transcript_status(&value);
    let tool_name = content
        .as_array()
        .and_then(|blocks| {
            blocks.iter().find_map(|block| {
                (block.get("type").and_then(Value::as_str) == Some("tool_use"))
                    .then(|| first_string(block, &["name", "toolName", "tool_name"]))
                    .flatten()
            })
        })
        .map(|name| bounded_text(name, MAX_TITLE_LEN));
    Ok(Some(ClaudeTranscriptEvent {
        native_event_id,
        session_id,
        kind,
        text,
        prompt_fingerprint,
        tool_name,
        status,
        raw: value,
    }))
}

/// Root of Claude's own state directory for a launch.
///
/// `CLAUDE_CONFIG_DIR` from the launch environment wins, because that is the
/// directory the agent process itself will use; otherwise Claude defaults to
/// `~/.claude`.
pub fn claude_config_home(launch_env: &[(String, String)]) -> Option<PathBuf> {
    launch_env
        .iter()
        .find(|(key, _)| key == "CLAUDE_CONFIG_DIR")
        .map(|(_, value)| value.trim())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| user_home_directory().map(|home| home.join(".claude")))
}

/// Locate `<native_session_id>.jsonl` under any project directory.
///
/// Claude offers no forward `cwd -> project directory` encoding, so discovery
/// is by session-id filename across the project directories. The session id
/// becomes a path component, so anything that could traverse out of the
/// transcript root is rejected outright rather than sanitized.
pub fn find_claude_transcript(config_home: &Path, native_session_id: &str) -> Option<PathBuf> {
    if !is_safe_transcript_id(native_session_id) {
        return None;
    }
    let file_name = format!("{native_session_id}.jsonl");
    for entry in std::fs::read_dir(config_home.join("projects"))
        .ok()?
        .flatten()
    {
        let candidate = entry.path().join(&file_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn user_home_directory() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|home| !home.as_os_str().is_empty())
}

fn is_safe_transcript_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_ID_LEN
        && !value.contains("..")
        && !value.contains(['/', '\\', ':', '\0'])
}

pub fn claude_prompt_fingerprint(text: &str) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut hasher = Sha256::new();
    hasher.update(FINGERPRINT_DOMAIN);
    hasher.update((normalized.len() as u64).to_be_bytes());
    hasher.update(normalized.as_bytes());
    let digest = hasher.finalize();
    format!(
        "claude_prompt_{}",
        digest[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    )
}

#[derive(Debug)]
struct BoundedFifoSet {
    entries: HashSet<String>,
    order: VecDeque<String>,
    capacity: usize,
}

impl BoundedFifoSet {
    fn new(capacity: usize) -> Self {
        Self {
            entries: HashSet::new(),
            order: VecDeque::new(),
            capacity,
        }
    }

    fn contains(&self, value: &str) -> bool {
        self.entries.contains(value)
    }

    fn insert(&mut self, value: String) -> bool {
        if self.capacity == 0 {
            return true;
        }
        if self.entries.contains(&value) {
            return false;
        }
        while self.entries.len() >= self.capacity {
            if let Some(evicted) = self.order.pop_front() {
                self.entries.remove(&evicted);
            } else {
                break;
            }
        }
        self.order.push_back(value.clone());
        self.entries.insert(value)
    }
}

#[derive(Debug)]
pub struct ClaudeTranscriptDeduper {
    seen_event_ids: BoundedFifoSet,
    live_prompt_fingerprints: BoundedFifoSet,
}

impl Default for ClaudeTranscriptDeduper {
    fn default() -> Self {
        Self {
            seen_event_ids: BoundedFifoSet::new(MAX_SEEN_EVENT_IDS),
            live_prompt_fingerprints: BoundedFifoSet::new(MAX_LIVE_PROMPT_FINGERPRINTS),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoundedTranscriptLine {
    Eof,
    Partial,
    Complete,
    OversizedComplete,
    OversizedPartial,
}

fn drain_until_newline<R: BufRead>(reader: &mut R) -> std::io::Result<bool> {
    loop {
        let chunk = match reader.fill_buf() {
            Ok(chunk) => chunk,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if chunk.is_empty() {
            return Ok(false);
        }
        if let Some(pos) = chunk.iter().position(|&byte| byte == b'\n') {
            reader.consume(pos + 1);
            return Ok(true);
        }
        let len = chunk.len();
        reader.consume(len);
    }
}

fn read_bounded_transcript_line<R: BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<BoundedTranscriptLine> {
    buf.clear();
    let mut saw_any = false;
    loop {
        let chunk = match reader.fill_buf() {
            Ok(chunk) => chunk,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if chunk.is_empty() {
            return Ok(if saw_any {
                BoundedTranscriptLine::Partial
            } else {
                BoundedTranscriptLine::Eof
            });
        }
        saw_any = true;
        let (consume_len, found_newline) = match chunk.iter().position(|&byte| byte == b'\n') {
            Some(pos) => (pos + 1, true),
            None => (chunk.len(), false),
        };
        if buf.len().saturating_add(consume_len) > max_bytes {
            buf.clear();
            buf.shrink_to_fit();
            reader.consume(consume_len);
            if found_newline {
                return Ok(BoundedTranscriptLine::OversizedComplete);
            }
            let ended = drain_until_newline(reader)?;
            return Ok(if ended {
                BoundedTranscriptLine::OversizedComplete
            } else {
                BoundedTranscriptLine::OversizedPartial
            });
        }
        buf.extend_from_slice(&chunk[..consume_len]);
        reader.consume(consume_len);
        if found_newline {
            return Ok(BoundedTranscriptLine::Complete);
        }
    }
}

/// Incremental, read-only JSONL tail reader used by Claude background/task
/// compensation. The file offset is local watcher state; records are still
/// fenced by the caller's binding and activation generation.
#[derive(Debug)]
pub struct ClaudeTranscriptTailWatcher {
    path: PathBuf,
    offset: u64,
    skipping_oversized_line: bool,
    deduper: ClaudeTranscriptDeduper,
    observability: Option<Arc<RuntimeObservability>>,
}

impl ClaudeTranscriptTailWatcher {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            offset: 0,
            skipping_oversized_line: false,
            deduper: ClaudeTranscriptDeduper::default(),
            observability: None,
        }
    }

    pub fn with_observability(
        path: impl Into<PathBuf>,
        observability: Arc<RuntimeObservability>,
    ) -> Self {
        Self {
            path: path.into(),
            offset: 0,
            skipping_oversized_line: false,
            deduper: ClaudeTranscriptDeduper::default(),
            observability: Some(observability),
        }
    }

    pub fn relocate(&mut self, path: impl Into<PathBuf>) {
        self.path = path.into();
        self.offset = 0;
        self.skipping_oversized_line = false;
        self.deduper = ClaudeTranscriptDeduper::default();
    }

    pub fn observe_live_prompt(&mut self, text: &str) {
        self.deduper.observe_live_prompt(text);
    }

    pub fn poll(&mut self) -> Result<Vec<ClaudeTranscriptEvent>, String> {
        self.poll_with_line_limit(MAX_CLAUDE_TRANSCRIPT_LINE_BYTES)
    }

    fn poll_with_line_limit(
        &mut self,
        max_line_bytes: usize,
    ) -> Result<Vec<ClaudeTranscriptEvent>, String> {
        let mut file = File::open(&self.path).map_err(|_| "transcript_open_failed".to_string())?;
        let metadata = file
            .metadata()
            .map_err(|_| "transcript_metadata_failed".to_string())?;
        let length = metadata.len();
        if length < self.offset {
            self.offset = 0;
            self.skipping_oversized_line = false;
            self.deduper = ClaudeTranscriptDeduper::default();
        }
        file.seek(SeekFrom::Start(self.offset))
            .map_err(|_| "transcript_seek_failed".to_string())?;
        let mut reader = BufReader::new(file);
        let mut line_buf = Vec::new();
        let mut events = Vec::new();
        loop {
            if self.skipping_oversized_line {
                let ended = drain_until_newline(&mut reader)
                    .map_err(|_| "transcript_read_failed".to_string())?;
                self.offset = reader
                    .stream_position()
                    .map_err(|_| "transcript_position_failed".to_string())?;
                if ended {
                    self.skipping_oversized_line = false;
                    continue;
                }
                break;
            }
            let before = reader
                .stream_position()
                .map_err(|_| "transcript_position_failed".to_string())?;
            match read_bounded_transcript_line(&mut reader, &mut line_buf, max_line_bytes)
                .map_err(|_| "transcript_read_failed".to_string())?
            {
                BoundedTranscriptLine::Eof | BoundedTranscriptLine::Partial => {
                    // Keep a partial final line for the next poll.
                    self.offset = before;
                    break;
                }
                BoundedTranscriptLine::OversizedComplete => {
                    self.offset = reader
                        .stream_position()
                        .map_err(|_| "transcript_position_failed".to_string())?;
                    continue;
                }
                BoundedTranscriptLine::OversizedPartial => {
                    self.offset = reader
                        .stream_position()
                        .map_err(|_| "transcript_position_failed".to_string())?;
                    self.skipping_oversized_line = true;
                    break;
                }
                BoundedTranscriptLine::Complete => {
                    self.offset = reader
                        .stream_position()
                        .map_err(|_| "transcript_position_failed".to_string())?;
                    let line = std::str::from_utf8(&line_buf)
                        .map_err(|_| "transcript_read_failed".to_string())?;
                    if let Some(event) = parse_claude_transcript_line(line.trim_end())?
                        && self.deduper.should_emit(&event)
                    {
                        events.push(event);
                    }
                }
            }
        }
        if !events.is_empty()
            && let Some(observability) = self.observability.as_ref()
            && let Ok(modified) = metadata.modified()
            && let Ok(lag) = modified.elapsed()
        {
            observability.observe_duration(
                RuntimeMetricName::TranscriptWatcherLag,
                None,
                RuntimeMetricResult::Success,
                lag,
            );
        }
        Ok(events)
    }
}

impl ClaudeTranscriptDeduper {
    pub fn observe_live_prompt(&mut self, text: &str) {
        self.live_prompt_fingerprints
            .insert(claude_prompt_fingerprint(text));
    }

    /// Returns false when a transcript record is a duplicate of a live prompt
    /// or a record already observed by this watcher.
    pub fn should_emit(&mut self, event: &ClaudeTranscriptEvent) -> bool {
        if event.kind == ClaudeTranscriptEventKind::Prompt
            && event
                .prompt_fingerprint
                .as_ref()
                .is_some_and(|fingerprint| self.live_prompt_fingerprints.contains(fingerprint))
        {
            return false;
        }
        self.seen_event_ids.insert(event.native_event_id.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ClaudeWorkKey {
    pub binding_id: String,
    pub activation_generation: i64,
}

#[derive(Debug, Default)]
pub struct ClaudeBackgroundWorkRegistry {
    active: BTreeMap<ClaudeWorkKey, BTreeSet<String>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeAcpSmokeResult {
    pub command: String,
    pub workspace_path: PathBuf,
    pub prompt: String,
    pub version_output: Option<String>,
    pub started: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum ClaudeAcpSmokeError {
    #[error("Claude ACP smoke workspace failed: {0}")]
    Workspace(String),
    #[error("Claude ACP adapter is unavailable: {0}")]
    AdapterUnavailable(String),
}

const CLAUDE_VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const CLAUDE_VERSION_PROBE_MAX_STDOUT_BYTES: usize = 64 * 1024;

async fn read_bounded_probe_stdout(
    mut stdout: tokio::process::ChildStdout,
    limit: usize,
) -> std::io::Result<Vec<u8>> {
    let mut captured = Vec::new();
    (&mut stdout)
        .take(limit as u64)
        .read_to_end(&mut captured)
        .await?;
    let _ = tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await;
    Ok(captured)
}

async fn probe_claude_acp_version(
    command: &str,
    timeout: Duration,
) -> Result<Option<String>, ClaudeAcpSmokeError> {
    let mut version_command = Command::new(command);
    version_command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    crate::process_environment::sanitize_inherited_appimage_environment(
        version_command.as_std_mut(),
    );
    let mut child = crate::process_environment::spawn_acp_tokio_command(version_command)
        .map_err(|error| ClaudeAcpSmokeError::AdapterUnavailable(error.to_string()))?;
    let stdout = child.stdout.take();
    let outcome = tokio::time::timeout(timeout, async {
        let stdout_fut = async {
            match stdout {
                Some(stdout) => {
                    read_bounded_probe_stdout(stdout, CLAUDE_VERSION_PROBE_MAX_STDOUT_BYTES).await
                }
                None => Ok(Vec::new()),
            }
        };
        tokio::join!(child.wait(), stdout_fut)
    })
    .await;

    let (status_result, stdout_result) = match outcome {
        Ok(results) => results,
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(ClaudeAcpSmokeError::AdapterUnavailable(format!(
                "adapter version probe timed out after {}ms",
                timeout.as_millis()
            )));
        }
    };

    let status = status_result
        .map_err(|error| ClaudeAcpSmokeError::AdapterUnavailable(error.to_string()))?;
    if !status.success() {
        return Err(ClaudeAcpSmokeError::AdapterUnavailable(
            "adapter version probe returned a failure status".to_string(),
        ));
    }
    let stdout_bytes = stdout_result
        .map_err(|error| ClaudeAcpSmokeError::AdapterUnavailable(error.to_string()))?;
    Ok(String::from_utf8(stdout_bytes)
        .ok()
        .map(|value| bounded_text(value, MAX_TITLE_LEN)))
}

/// Explicit real-adapter smoke entry point. It is intentionally never called
/// by default tests; the command only probes the configured adapter binary and
/// leaves credentials and transcript files untouched.
pub async fn run_claude_agent_acp_smoke(
    prompt: Option<String>,
) -> Result<ClaudeAcpSmokeResult, ClaudeAcpSmokeError> {
    let workspace_path = crate::resolve_agent_smoke_workspace("claude-acp", "direct")
        .map_err(|error| ClaudeAcpSmokeError::Workspace(error.to_string()))?;
    let command = std::env::var("VIBEX_CLAUDE_ACP_COMMAND")
        .unwrap_or_else(|_| "claude-agent-acp".to_string());
    let version_output = probe_claude_acp_version(&command, CLAUDE_VERSION_PROBE_TIMEOUT).await?;
    Ok(ClaudeAcpSmokeResult {
        command,
        workspace_path,
        prompt: prompt.unwrap_or_else(|| "Reply with a Claude ACP smoke marker.".to_string()),
        version_output,
        started: true,
    })
}

impl ClaudeBackgroundWorkRegistry {
    pub fn begin(&mut self, key: ClaudeWorkKey, work_id: impl Into<String>) {
        self.active.entry(key).or_default().insert(work_id.into());
    }

    pub fn finish(&mut self, key: &ClaudeWorkKey, work_id: &str) {
        if let Some(work) = self.active.get_mut(key) {
            work.remove(work_id);
            if work.is_empty() {
                self.active.remove(key);
            }
        }
    }

    pub fn reposition(&mut self, from: &ClaudeWorkKey, to: ClaudeWorkKey) {
        if let Some(work) = self.active.remove(from) {
            self.active.entry(to).or_default().extend(work);
        }
    }

    pub fn has_active(&self, key: &ClaudeWorkKey) -> bool {
        self.active.get(key).is_some_and(|work| !work.is_empty())
    }

    pub fn active_count(&self, key: &ClaudeWorkKey) -> usize {
        self.active.get(key).map(BTreeSet::len).unwrap_or_default()
    }

    pub fn can_idle_sweep(&self, key: &ClaudeWorkKey) -> bool {
        !self.has_active(key)
    }
}

fn transcript_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Array(blocks) => blocks.iter().find_map(|block| {
            if matches!(
                block.get("type").and_then(Value::as_str),
                Some("text") | Some("thinking")
            ) {
                block
                    .get("text")
                    .or_else(|| block.get("thinking"))
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
            } else {
                None
            }
        }),
        _ => None,
    }
}

fn contains_content_type(value: &Value, expected: &str) -> bool {
    value.as_array().is_some_and(|blocks| {
        blocks
            .iter()
            .any(|block| block.get("type").and_then(Value::as_str) == Some(expected))
    })
}

fn transcript_status(value: &Value) -> ToolCallStatus {
    match first_string(value, &["status", "state", "phase"])
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "completed" | "complete" | "done" | "settled" => ToolCallStatus::Completed,
        "failed" | "error" | "cancelled" | "canceled" => ToolCallStatus::Failed,
        "running" | "in_progress" | "progress" => ToolCallStatus::Progress,
        _ => ToolCallStatus::Started,
    }
}

fn first_string(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        value
            .get(*key)
            .and_then(Value::as_str)
            .map(ToString::to_string)
    })
}

fn stable_extension_id(method: &str, params: &Value) -> String {
    let mut hasher = Sha256::new();
    hasher.update(method.as_bytes());
    hasher.update(params.to_string().as_bytes());
    let digest = hasher.finalize();
    format!(
        "claude_ext_{}",
        digest[..12]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    )
}

fn bounded_id(value: String) -> String {
    bounded_text(value, MAX_ID_LEN)
}

fn bounded_text(value: String, limit: usize) -> String {
    let value = value.trim();
    if value.len() <= limit {
        return value.to_string();
    }
    let mut end = limit;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_home_prefers_the_launch_environment_over_the_default() {
        let overlays = vec![(
            "CLAUDE_CONFIG_DIR".to_string(),
            "/tmp/managed-claude".to_string(),
        )];
        assert_eq!(
            claude_config_home(&overlays),
            Some(PathBuf::from("/tmp/managed-claude"))
        );
        // An empty override is not a directory; fall back rather than tail
        // the process root.
        let empty = vec![("CLAUDE_CONFIG_DIR".to_string(), "   ".to_string())];
        assert_ne!(claude_config_home(&empty), Some(PathBuf::from("   ")));
    }

    #[test]
    fn transcript_discovery_scans_project_directories_and_rejects_traversal() {
        let temp = tempfile::TempDir::new().unwrap();
        let home = temp.path();
        let project = home.join("projects").join("-home-user-repo");
        std::fs::create_dir_all(&project).unwrap();
        let transcript = project.join("session-abc.jsonl");
        std::fs::write(&transcript, "").unwrap();

        // Claude has no forward cwd -> project-directory encoding, so the
        // session id is discovered by filename across project directories.
        assert_eq!(
            find_claude_transcript(home, "session-abc"),
            Some(transcript)
        );
        assert_eq!(find_claude_transcript(home, "session-missing"), None);

        // The id becomes a path component, so traversal shapes are refused
        // outright instead of sanitized.
        for unsafe_id in ["", "../session-abc", "nested/session-abc", "a\0b"] {
            assert_eq!(
                find_claude_transcript(home, unsafe_id),
                None,
                "{unsafe_id:?} must be rejected"
            );
        }
    }

    #[test]
    fn extension_decoder_is_versioned_and_bounded() {
        let event = decode_claude_extension(
            "_claude/background_task",
            &serde_json::json!({
                "taskId": "task-1",
                "title": "Index repository",
                "status": "running",
                "prompt": "secret prompt must remain bounded"
            }),
        )
        .unwrap();
        assert_eq!(event.tool_name, "claude_background_task");
        assert_eq!(event.status, ToolCallStatus::Progress);
        assert!(decode_claude_extension("_claude/unknown", &Value::Null).is_none());
        let input = event.into_event_input("claude-code-acp@1");
        assert_eq!(input.source, AgentEventInputSource::Live);
        assert_eq!(input.compatibility_identity, "claude-code-acp@1");
    }

    #[test]
    fn transcript_parser_and_deduper_drop_live_prompt_duplicate() {
        let line = r#"{"type":"user","sessionId":"native-1","uuid":"event-1","message":{"content":"  fix   the bug "}}"#;
        let event = parse_claude_transcript_line(line).unwrap().unwrap();
        assert_eq!(event.kind, ClaudeTranscriptEventKind::Prompt);
        assert_eq!(
            event.prompt_fingerprint.as_deref(),
            Some(claude_prompt_fingerprint("fix the bug").as_str())
        );
        let mut deduper = ClaudeTranscriptDeduper::default();
        deduper.observe_live_prompt("fix the bug");
        assert!(!deduper.should_emit(&event));
        assert!(!format!("{event:?}").contains("native-1"));
    }

    #[test]
    fn background_work_is_fenced_and_repositionable() {
        let old = ClaudeWorkKey {
            binding_id: "binding-1".to_string(),
            activation_generation: 1,
        };
        let new = ClaudeWorkKey {
            binding_id: "binding-1".to_string(),
            activation_generation: 2,
        };
        let mut registry = ClaudeBackgroundWorkRegistry::default();
        registry.begin(old.clone(), "task-1");
        registry.begin(old.clone(), "task-2");
        assert_eq!(registry.active_count(&old), 2);
        assert!(!registry.can_idle_sweep(&old));
        registry.reposition(&old, new.clone());
        assert_eq!(registry.active_count(&new), 2);
        assert!(!registry.can_idle_sweep(&new));
        assert!(registry.can_idle_sweep(&old));
        registry.finish(&new, "task-1");
        assert_eq!(registry.active_count(&new), 1);
        registry.finish(&new, "task-2");
        assert!(registry.can_idle_sweep(&new));
    }

    #[test]
    fn transcript_events_share_the_canonical_input_contract() {
        let event = parse_claude_transcript_line(
            r#"{"type":"assistant","uuid":"assistant-1","message":{"content":[{"type":"tool_use","name":"Bash"}]}}"#,
        )
        .unwrap()
        .unwrap();
        let input = claude_transcript_event_input(&event, "claude-code-acp@1");
        assert_eq!(input.source, AgentEventInputSource::Transcript);
        assert_eq!(input.compatibility_identity, "claude-code-acp@1");
        assert!(input.raw_input.is_some());
    }

    #[test]
    fn transcript_tail_watcher_reads_complete_lines_and_relocates() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.jsonl");
        std::fs::write(
            &path,
            "{\"type\":\"user\",\"uuid\":\"u1\",\"message\":{\"content\":\"hello\"}}\n",
        )
        .unwrap();
        let mut watcher = ClaudeTranscriptTailWatcher::new(&path);
        assert_eq!(watcher.poll().unwrap().len(), 1);
        assert!(watcher.poll().unwrap().is_empty());
        let other = directory.path().join("resumed.jsonl");
        std::fs::write(
            &other,
            "{\"type\":\"assistant\",\"uuid\":\"a1\",\"message\":{\"content\":\"done\"}}\n",
        )
        .unwrap();
        watcher.relocate(&other);
        assert_eq!(watcher.poll().unwrap().len(), 1);
    }

    #[test]
    fn transcript_tail_watcher_skips_oversized_lines_and_preserves_partial_holdback() {
        use std::io::Write as _;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("bounded.jsonl");
        let mut watcher = ClaudeTranscriptTailWatcher::new(&path);

        // 1. Write a >16 MiB line followed by a normal line and a partial line.
        {
            let mut file = File::create(&path).unwrap();
            let chunk = vec![b'x'; 64 * 1024];
            for _ in 0..((MAX_CLAUDE_TRANSCRIPT_LINE_BYTES / chunk.len()) + 1) {
                file.write_all(&chunk).unwrap();
            }
            file.write_all(b"\n").unwrap();
            file.write_all(
                br#"{"type":"assistant","uuid":"after-huge","message":{"content":"ok"}}"#,
            )
            .unwrap();
            file.write_all(b"\n").unwrap();
            // Partial normal line without trailing newline must be held back.
            file.write_all(br#"{"type":"user","uuid":"partial-1","message":{"content":"hi"}}"#)
                .unwrap();
            file.flush().unwrap();
        }

        let first = watcher.poll().unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].native_event_id, "after-huge");

        // Completing the partial line emits it on the next poll.
        {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            file.write_all(b"\n").unwrap();
            file.flush().unwrap();
        }
        let second = watcher.poll().unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].native_event_id, "partial-1");

        // 2. Oversized partial line (no newline yet at EOF) skips safely across
        // polls and resumes streaming once terminated by `\n`.
        let split_path = directory.path().join("split-oversized.jsonl");
        let mut split_watcher = ClaudeTranscriptTailWatcher::new(&split_path);
        std::fs::write(&split_path, vec![b'a'; 200]).unwrap();
        assert!(split_watcher.poll_with_line_limit(128).unwrap().is_empty());
        assert!(split_watcher.skipping_oversized_line);

        {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&split_path)
                .unwrap();
            file.write_all(b"still-oversized\n").unwrap();
            file.write_all(
                br#"{"type":"assistant","uuid":"after-split","message":{"content":"resumed"}}"#,
            )
            .unwrap();
            file.write_all(b"\n").unwrap();
            file.flush().unwrap();
        }
        let resumed = split_watcher.poll_with_line_limit(128).unwrap();
        assert!(!split_watcher.skipping_oversized_line);
        assert_eq!(resumed.len(), 1);
        assert_eq!(resumed[0].native_event_id, "after-split");

        // 3. Truncating the file resets offset, skipping state, and deduper.
        std::fs::write(
            &split_path,
            "{\"type\":\"assistant\",\"uuid\":\"after-split\",\"message\":{\"content\":\"replayed\"}}\n",
        )
        .unwrap();
        let truncated = split_watcher.poll_with_line_limit(128).unwrap();
        assert_eq!(truncated.len(), 1);
        assert_eq!(truncated[0].native_event_id, "after-split");
    }

    #[test]
    fn transcript_deduper_caps_sets_with_fifo_eviction() {
        let mut deduper = ClaudeTranscriptDeduper::default();

        // Fill live_prompt_fingerprints to capacity.
        for idx in 0..MAX_LIVE_PROMPT_FINGERPRINTS {
            deduper.observe_live_prompt(&format!("prompt-{idx}"));
        }
        // Re-observing an existing prompt must not evict older entries.
        deduper.observe_live_prompt("prompt-0");
        assert_eq!(
            deduper.live_prompt_fingerprints.entries.len(),
            MAX_LIVE_PROMPT_FINGERPRINTS
        );
        assert_eq!(
            deduper.live_prompt_fingerprints.order.len(),
            MAX_LIVE_PROMPT_FINGERPRINTS
        );

        // One more distinct prompt evicts prompt-0 (FIFO) while retaining prompt-1.
        deduper.observe_live_prompt("prompt-overflow");
        assert_eq!(
            deduper.live_prompt_fingerprints.entries.len(),
            MAX_LIVE_PROMPT_FINGERPRINTS
        );
        assert!(
            !deduper
                .live_prompt_fingerprints
                .contains(&claude_prompt_fingerprint("prompt-0"))
        );
        assert!(
            deduper
                .live_prompt_fingerprints
                .contains(&claude_prompt_fingerprint("prompt-1"))
        );
        assert!(
            deduper
                .live_prompt_fingerprints
                .contains(&claude_prompt_fingerprint("prompt-overflow"))
        );

        // Fill seen_event_ids to capacity and verify FIFO eviction.
        let make_event = |id: &str| ClaudeTranscriptEvent {
            native_event_id: id.to_string(),
            session_id: None,
            kind: ClaudeTranscriptEventKind::AgentMessage,
            text: None,
            prompt_fingerprint: None,
            tool_name: None,
            status: ToolCallStatus::Completed,
            raw: Value::Null,
        };
        for idx in 0..MAX_SEEN_EVENT_IDS {
            assert!(deduper.should_emit(&make_event(&format!("ev-{idx}"))));
        }
        assert!(!deduper.should_emit(&make_event("ev-0")));
        assert!(deduper.should_emit(&make_event("ev-overflow")));
        assert_eq!(deduper.seen_event_ids.entries.len(), MAX_SEEN_EVENT_IDS);
        assert_eq!(deduper.seen_event_ids.order.len(), MAX_SEEN_EVENT_IDS);
        // ev-0 was evicted (FIFO) and can be seen again; ev-1 is still deduplicated.
        assert!(!deduper.should_emit(&make_event("ev-1")));
        assert!(deduper.should_emit(&make_event("ev-0")));
    }

    #[tokio::test]
    async fn claude_version_probe_reports_missing_binary() {
        let dir = tempfile::TempDir::new().unwrap();
        let missing = dir.path().join("does-not-exist-claude-agent-acp");
        let err = probe_claude_acp_version(missing.to_str().unwrap(), Duration::from_secs(2))
            .await
            .unwrap_err();
        assert!(matches!(err, ClaudeAcpSmokeError::AdapterUnavailable(_)));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn claude_version_probe_handles_success_failure_and_timeout() {
        use std::os::unix::fs::PermissionsExt as _;
        use std::time::Instant;

        fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
            let path = dir.join(name);
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        }

        let dir = tempfile::TempDir::new().unwrap();

        // Successful `--version` probe.
        let ok_script = write_script(
            dir.path(),
            "claude-ok.sh",
            "#!/bin/sh\nif [ \"$1\" != \"--version\" ]; then exit 2; fi\nprintf 'claude-agent-acp 2.3.4\\n'\n",
        );
        let version = probe_claude_acp_version(ok_script.to_str().unwrap(), Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(version.as_deref(), Some("claude-agent-acp 2.3.4"));

        // Non-zero exit status fails with `AdapterUnavailable`.
        let fail_script = write_script(dir.path(), "claude-fail.sh", "#!/bin/sh\nexit 1\n");
        let fail_err =
            probe_claude_acp_version(fail_script.to_str().unwrap(), Duration::from_secs(5))
                .await
                .unwrap_err();
        assert!(matches!(
            fail_err,
            ClaudeAcpSmokeError::AdapterUnavailable(_)
        ));

        // Hanging probe times out quickly and kills/reaps the child.
        let pid_file = dir.path().join("hang.pid");
        let hang_script = write_script(
            dir.path(),
            "claude-hang.sh",
            &format!(
                "#!/bin/sh\necho $$ > \"{}\"\nexec sleep 30\n",
                pid_file.display()
            ),
        );
        let started = Instant::now();
        let timeout_err =
            probe_claude_acp_version(hang_script.to_str().unwrap(), Duration::from_millis(250))
                .await
                .unwrap_err();
        match timeout_err {
            ClaudeAcpSmokeError::AdapterUnavailable(msg) => {
                assert!(
                    msg.contains("timed out"),
                    "expected timeout diagnostic in error message, got: {msg}"
                );
            }
            other => panic!("expected AdapterUnavailable on timeout, got: {other:?}"),
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "hanging version probe should time out promptly, elapsed={:?}",
            started.elapsed()
        );
        if let Ok(raw_pid) = std::fs::read_to_string(&pid_file)
            && let Ok(pid) = raw_pid.trim().parse::<libc::pid_t>()
        {
            // SAFETY: signal 0 only checks process existence.
            let alive = unsafe { libc::kill(pid, 0) } == 0;
            assert!(!alive, "timed-out probe child pid {pid} must be killed");
        }
    }
}
