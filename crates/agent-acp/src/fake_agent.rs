//! Offline deterministic ACP v1 scenario agent for zero-network UI development
//! and automated regression playback.
//!
//! Invoked via `vibex-desktop --fake-acp-agent` (and auto-registered as custom
//! agent `fake-agent` when `VIBEX_FAKE_AGENT=1` is set). Supports slash-command
//! UI scenarios right from the session composer:
//!
//! - `/help`        — list all available offline UI scenarios
//! - `/basic`       — default turn: thought + folded read/edit tools + summary
//! - `/stream`      — rich CJK/English Markdown, code block, and wide table
//! - `/reasoning`   — >12-line live thought trace exercising the 6-line window
//! - `/tools`       — burst of 8 heterogeneous tool calls (+1 non-zero exit)
//! - `/approval`    — interactive `session/request_permission` unified-diff card
//! - `/elicitation` — interactive `elicitation/create` multi-field form card
//! - `/plan`        — live multi-step plan progression (`in_progress` -> `done`)
//! - `/error`       — partial work followed by a failed command and turn error
//!
//! Append `delay=<ms>` (e.g. `/stream delay=0` or `/tools delay=40`) to tune
//! per-chunk streaming cadence.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, oneshot, watch};
use tokio::time::sleep;

const DEFAULT_CHUNK_DELAY_MS: u64 = 24;
const MAX_CHUNK_DELAY_MS: u64 = 2_000;

#[derive(Debug, Clone)]
struct FakeSessionState {
    cwd: PathBuf,
    mode: String,
    model: String,
    effort: String,
    turn_count: u64,
}

impl FakeSessionState {
    fn new(cwd: PathBuf) -> Self {
        Self {
            cwd,
            mode: "code".to_string(),
            model: "fake-sonnet-4.5".to_string(),
            effort: "high".to_string(),
            turn_count: 0,
        }
    }
}

struct FakeTransport<W> {
    writer: Mutex<W>,
    next_rpc_id: AtomicU64,
    pending_requests: Mutex<HashMap<String, oneshot::Sender<Result<Value, Value>>>>,
    sessions: Mutex<HashMap<String, FakeSessionState>>,
    active_cancellations: Mutex<HashMap<String, watch::Sender<bool>>>,
    session_seq: AtomicU64,
}

impl<W: AsyncWrite + Unpin + Send + 'static> FakeTransport<W> {
    fn new(writer: W) -> Arc<Self> {
        Arc::new(Self {
            writer: Mutex::new(writer),
            next_rpc_id: AtomicU64::new(1),
            pending_requests: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            active_cancellations: Mutex::new(HashMap::new()),
            session_seq: AtomicU64::new(1),
        })
    }

    async fn send_raw(&self, payload: &Value) -> Result<(), String> {
        let mut line = serde_json::to_string(payload)
            .map_err(|err| format!("failed to serialize fake ACP message: {err}"))?;
        line.push('\n');
        let mut guard = self.writer.lock().await;
        guard
            .write_all(line.as_bytes())
            .await
            .map_err(|err| format!("failed to write fake ACP message: {err}"))?;
        guard
            .flush()
            .await
            .map_err(|err| format!("failed to flush fake ACP stream: {err}"))
    }

    async fn respond_ok(&self, id: Value, result: Value) -> Result<(), String> {
        self.send_raw(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        }))
        .await
    }

    async fn respond_err(&self, id: Value, code: i64, message: &str) -> Result<(), String> {
        self.send_raw(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": code,
                "message": message,
            }
        }))
        .await
    }

    async fn send_session_update(&self, session_id: &str, update: Value) -> Result<(), String> {
        self.send_raw(&json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": update,
            }
        }))
        .await
    }

    async fn request_host(
        &self,
        method: &str,
        params: Value,
        mut cancel_rx: watch::Receiver<bool>,
    ) -> Result<Option<Value>, String> {
        let seq = self.next_rpc_id.fetch_add(1, Ordering::Relaxed);
        let rpc_id = format!("fake-host-req-{seq}");
        let (tx, rx) = oneshot::channel();
        self.pending_requests
            .lock()
            .await
            .insert(rpc_id.clone(), tx);

        if let Err(err) = self
            .send_raw(&json!({
                "jsonrpc": "2.0",
                "id": rpc_id,
                "method": method,
                "params": params,
            }))
            .await
        {
            self.pending_requests.lock().await.remove(&rpc_id);
            return Err(err);
        }

        tokio::select! {
            res = rx => {
                match res {
                    Ok(Ok(val)) => Ok(Some(val)),
                    Ok(Err(_)) | Err(_) => Ok(None),
                }
            }
            _ = cancel_rx.changed() => {
                self.pending_requests.lock().await.remove(&rpc_id);
                Ok(None)
            }
        }
    }
}

fn rpc_id_key(id: &Value) -> Option<String> {
    match id {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn build_config_options(state: &FakeSessionState) -> Value {
    json!([
        {
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": state.model,
            "options": [
                { "value": "fake-sonnet-4.5", "name": "Fake Sonnet 4.5 (Fast UI)" },
                { "value": "fake-gpt-5", "name": "Fake GPT-5 (Reasoning)" },
                { "value": "fake-gemini-pro", "name": "Fake Gemini Pro (Long Context)" }
            ]
        },
        {
            "id": "mode",
            "name": "Mode",
            "category": "mode",
            "type": "select",
            "currentValue": state.mode,
            "options": [
                { "value": "code", "name": "Code" },
                { "value": "architect", "name": "Architect" },
                { "value": "ask", "name": "Ask" }
            ]
        },
        {
            "id": "effort",
            "name": "Reasoning Effort",
            "category": "thought_level",
            "type": "select",
            "currentValue": state.effort,
            "options": [
                { "value": "low", "name": "Low" },
                { "value": "medium", "name": "Medium" },
                { "value": "high", "name": "High" }
            ]
        }
    ])
}

fn build_session_open_result(session_id: &str, state: &FakeSessionState) -> Value {
    json!({
        "sessionId": session_id,
        "modes": {
            "currentModeId": state.mode,
            "availableModes": [
                { "id": "code", "name": "Code", "description": "Read, edit, and verify workspace files" },
                { "id": "architect", "name": "Architect", "description": "Plan changes before touching files" },
                { "id": "ask", "name": "Ask", "description": "Read-only answers and explanations" }
            ]
        },
        "models": {
            "currentModelId": state.model,
            "availableModels": [
                { "modelId": "fake-sonnet-4.5", "name": "Fake Sonnet 4.5 (Fast UI)" },
                { "modelId": "fake-gpt-5", "name": "Fake GPT-5 (Reasoning)" },
                { "modelId": "fake-gemini-pro", "name": "Fake Gemini Pro (Long Context)" }
            ]
        },
        "configOptions": build_config_options(state),
    })
}

fn available_commands_payload() -> Value {
    json!({
        "sessionUpdate": "available_commands_update",
        "availableCommands": [
            { "name": "help", "description": "List all offline Fake Agent UI test scenarios" },
            { "name": "basic", "description": "Thought + folded read/edit tool calls + diff summary" },
            { "name": "stream", "description": "Long CJK/English Markdown, code block, and wide table" },
            { "name": "reasoning", "description": "14-line live reasoning stream for window/fold testing" },
            { "name": "tools", "description": "Burst of 8 tool calls including a failing command" },
            { "name": "approval", "description": "Interactive unified-diff permission request card" },
            { "name": "elicitation", "description": "Interactive multi-field structured question card" },
            { "name": "plan", "description": "Multi-step live plan progression" },
            { "name": "office-proposal", "description": "Office MCP co-authoring proposal card & lossless verification" },
            { "name": "error", "description": "Simulated command failure and turn error recovery" }
        ]
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedScenario {
    pub kind: ScenarioKind,
    pub delay_ms: u64,
    pub prompt_text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScenarioKind {
    Help,
    Basic,
    Stream,
    Reasoning,
    Tools,
    Approval,
    Elicitation,
    Plan,
    OfficeProposal,
    Error,
}

pub fn parse_scenario(raw_prompt: &str) -> ParsedScenario {
    let trimmed = raw_prompt.trim();
    let mut delay_ms = DEFAULT_CHUNK_DELAY_MS;
    for token in trimmed.split_whitespace() {
        if let Some(raw_ms) = token.strip_prefix("delay=")
            && let Ok(parsed) = raw_ms.parse::<u64>()
        {
            delay_ms = parsed.min(MAX_CHUNK_DELAY_MS);
        }
    }

    let first = trimmed.split_whitespace().next().unwrap_or("");
    let kind = match first {
        "/help" => ScenarioKind::Help,
        "/basic" => ScenarioKind::Basic,
        "/stream" => ScenarioKind::Stream,
        "/reasoning" => ScenarioKind::Reasoning,
        "/tools" => ScenarioKind::Tools,
        "/approval" => ScenarioKind::Approval,
        "/elicitation" => ScenarioKind::Elicitation,
        "/plan" => ScenarioKind::Plan,
        "/office-proposal" => ScenarioKind::OfficeProposal,
        "/error" => ScenarioKind::Error,
        _ => ScenarioKind::Basic,
    };

    ParsedScenario {
        kind,
        delay_ms,
        prompt_text: trimmed.to_string(),
    }
}

fn extract_prompt_text(params: &Value) -> String {
    let Some(blocks) = params.get("prompt").and_then(Value::as_array) else {
        return String::new();
    };
    let mut parts = Vec::new();
    for block in blocks {
        if let Some(text) = block.get("text").and_then(Value::as_str) {
            parts.push(text);
        }
    }
    parts.join("\n")
}

async fn sleep_cancellable(delay_ms: u64, cancel_rx: &mut watch::Receiver<bool>) -> bool {
    if *cancel_rx.borrow() {
        return false;
    }
    if delay_ms == 0 {
        tokio::task::yield_now().await;
        return !*cancel_rx.borrow();
    }
    tokio::select! {
        _ = sleep(Duration::from_millis(delay_ms)) => !*cancel_rx.borrow(),
        changed = cancel_rx.changed() => !(changed.is_ok() && *cancel_rx.borrow()),
    }
}

async fn stream_chunks<W: AsyncWrite + Unpin + Send + 'static>(
    transport: &FakeTransport<W>,
    session_id: &str,
    update_kind: &str,
    message_id: &str,
    text: &str,
    delay_ms: u64,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<bool, String> {
    let chars: Vec<char> = text.chars().collect();
    for chunk in chars.chunks(18) {
        if *cancel_rx.borrow() {
            return Ok(false);
        }
        let piece: String = chunk.iter().collect();
        transport
            .send_session_update(
                session_id,
                json!({
                    "sessionUpdate": update_kind,
                    "messageId": message_id,
                    "content": {
                        "type": "text",
                        "text": piece,
                    }
                }),
            )
            .await?;
        if !sleep_cancellable(delay_ms, cancel_rx).await {
            return Ok(false);
        }
    }
    Ok(true)
}

async fn emit_usage<W: AsyncWrite + Unpin + Send + 'static>(
    transport: &FakeTransport<W>,
    session_id: &str,
    turn_number: u64,
) -> Result<(), String> {
    let used = (turn_number * 4_200).min(180_000);
    transport
        .send_session_update(
            session_id,
            json!({
                "sessionUpdate": "usage_update",
                "used": used,
                "size": 200_000,
                "cost": {
                    "amount": (used as f64) * 0.000_003,
                    "currency": "USD"
                }
            }),
        )
        .await
}

async fn run_prompt_turn<W: AsyncWrite + Unpin + Send + 'static>(
    transport: Arc<FakeTransport<W>>,
    rpc_id: Value,
    session_id: String,
    cwd: PathBuf,
    turn_number: u64,
    scenario: ParsedScenario,
    mut cancel_rx: watch::Receiver<bool>,
) -> Result<(), String> {
    let msg_id = format!("fake-msg-{turn_number}");
    let thought_id = format!("fake-thought-{turn_number}");
    let d = scenario.delay_ms;

    let completed = match scenario.kind {
        ScenarioKind::Help => {
            let help_md = "### Vibex Offline Fake Agent Scenarios\n\n\
Use these deterministic slash commands to exercise every desktop UI state with zero network latency:\n\n\
| Command | UI Surface Exercised |\n\
| --- | --- |\n\
| `/basic` | Live reasoning + folded file read/edit activity trail + diff preview |\n\
| `/stream` | Long CJK/English Markdown, syntax-highlighted Rust block, and wide horizontal table |\n\
| `/reasoning` | 14-line thought trace testing the 6-line live window and disclosure animation |\n\
| `/tools` | Burst of 8 heterogeneous tool calls (including a non-zero exit code) |\n\
| `/approval` | Interactive unified-diff Permission Card (`Allow` / `Session` / `Deny`) |\n\
| `/elicitation` | Interactive multi-field Elicitation Form (choice, count, boolean, tags) |\n\
| `/plan` | Live 4-step plan progression (`pending` -> `in_progress` -> `completed`) |\n\
| `/office-proposal` | Office MCP `office_propose` + `office_verify` lossless review card |\n\
| `/error` | Partial progress followed by a failed command and actionable error state |\n\n\
Tip: append `delay=0` for instant snapshots or `delay=50` to inspect streaming animations.";
            stream_chunks(
                &transport,
                &session_id,
                "agent_message_chunk",
                &msg_id,
                help_md,
                d,
                &mut cancel_rx,
            )
            .await?
        }
        ScenarioKind::Basic => {
            let thought = "Inspecting theme tokens and verifying desktop contrast invariants before applying the minimal patch.";
            if !stream_chunks(
                &transport,
                &session_id,
                "agent_thought_chunk",
                &thought_id,
                thought,
                d,
                &mut cancel_rx,
            )
            .await?
            {
                false
            } else {
                for (idx, rel) in [
                    "crates/vibex-ui/theme/tokens.json",
                    "scripts/generate-tokens.mjs",
                    "apps/desktop/src/theme.rs",
                ]
                .iter()
                .enumerate()
                {
                    let full = cwd.join(rel);
                    let call_id = format!("fake-read-{turn_number}-{idx}");
                    transport
                        .send_session_update(
                            &session_id,
                            json!({
                                "sessionUpdate": "tool_call",
                                "toolCallId": call_id,
                                "title": format!("Read {rel}"),
                                "kind": "read",
                                "status": "completed",
                                "locations": [{ "path": full }],
                                "rawInput": { "path": full }
                            }),
                        )
                        .await?;
                    if !sleep_cancellable(d, &mut cancel_rx).await {
                        return finish_turn(&transport, rpc_id, &session_id, true).await;
                    }
                }

                let edit_path = cwd.join("scripts/generate-tokens.mjs");
                transport
                    .send_session_update(
                        &session_id,
                        json!({
                            "sessionUpdate": "tool_call",
                            "toolCallId": format!("fake-edit-{turn_number}"),
                            "title": "Edit scripts/generate-tokens.mjs",
                            "kind": "edit",
                            "status": "completed",
                            "locations": [{ "path": edit_path }],
                            "content": [{
                                "type": "diff",
                                "path": edit_path,
                                "oldText": "const tokens = parseTokens(entry.semanticColors);\n",
                                "newText": "const tokens = parseTokens(entry.semanticColors);\nvalidateThemeContrast(id, tokens, syntaxHighlight);\n"
                            }]
                        }),
                    )
                    .await?;

                let reply = "Verified all **36 built-in themes** against the WCAG 2.x AA contrast matrix (`4.5:1` for text roles and `3.0:1` for status markers) and wired `validateThemeContrast` into `scripts/generate-tokens.mjs`.";
                stream_chunks(
                    &transport,
                    &session_id,
                    "agent_message_chunk",
                    &msg_id,
                    reply,
                    d,
                    &mut cancel_rx,
                )
                .await?
            }
        }
        ScenarioKind::Stream => {
            let rich = "## 桌面渲染流水线与可读性基线\n\n\
在长时间高密度编码会话中，主阅读流需要在**中英文混排**、`inline_code` 着色胶囊、代码块以及超宽横向表格之间保持稳定的对齐脊线。\n\n\
```rust\n\
pub fn verify_contrast(fg: Hsla, bg: Hsla) -> bool {\n\
    let ratio = wcag_contrast_ratio(fg, bg);\n\
    ratio >= 4.5\n\
}\n\
```\n\n\
| Surface Module | Primary Owner | Frame Budget | Scroll Isolation | Light/Dark Contrast | Verification Gate |\n\
| --- | --- | --- | --- | --- | --- |\n\
| Timeline Turn Stream | `apps/desktop` | `<= 4.0 ms` | Single vertical scroll | `>= 4.5:1` WCAG AA | `Fake Agent /stream` |\n\
| Inline Diff Preview | `gpui-component` | `<= 2.5 ms` | Bounded dual-axis stop | Semantic status ink | `gpui::test` wheel |\n\
| Terminal Character Grid | `TerminalSurface` | `<= 1.2 ms` | Single shaped canvas | Theme palette synced | Cell-origin snap |\n\n\
> 提示：将鼠标移入上方宽表格滚动滚轮时，表格应横向平滑滚动且不带动外层对话时间线。";
            stream_chunks(
                &transport,
                &session_id,
                "agent_message_chunk",
                &msg_id,
                rich,
                d,
                &mut cancel_rx,
            )
            .await?
        }
        ScenarioKind::Reasoning => {
            let long_thought = (1..=14)
                .map(|i| {
                    format!(
                        "Step {i:02}: evaluating layout bounds, scroll anchor stability, and token contrast across light and dark palettes."
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            if !stream_chunks(
                &transport,
                &session_id,
                "agent_thought_chunk",
                &thought_id,
                &long_thought,
                d,
                &mut cancel_rx,
            )
            .await?
            {
                false
            } else {
                stream_chunks(
                    &transport,
                    &session_id,
                    "agent_message_chunk",
                    &msg_id,
                    "Completed 14-step reasoning verification. Expand or collapse the process header above to inspect disclosure motion.",
                    d,
                    &mut cancel_rx,
                )
                .await?
            }
        }
        ScenarioKind::Tools => {
            let specs = [
                ("read", "Read Cargo.toml", "completed", None),
                (
                    "search",
                    "Search `semantic_color` in apps/desktop/src",
                    "completed",
                    None,
                ),
                (
                    "read",
                    "Read crates/vibex-ui/src/theme_files.rs",
                    "completed",
                    None,
                ),
                (
                    "read",
                    "Read crates/vibex-ui/src/wallpaper.rs",
                    "completed",
                    None,
                ),
                (
                    "edit",
                    "Edit scripts/lint-desktop-ui.mjs",
                    "completed",
                    None,
                ),
                (
                    "execute",
                    "node scripts/lint-desktop-ui.mjs --self-test",
                    "completed",
                    Some("Desktop UI static guard self-test passed\n"),
                ),
                (
                    "execute",
                    "node scripts/generate-tokens.mjs --check",
                    "failed",
                    Some(
                        "error: themes.ayu-light: sidebar-primary-foreground contrast 2.91:1 (< 4.5:1)\n",
                    ),
                ),
                (
                    "edit",
                    "Edit crates/vibex-ui/theme/tokens.json",
                    "completed",
                    None,
                ),
            ];
            for (idx, (kind, title, status, output)) in specs.iter().enumerate() {
                let mut update = json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": format!("fake-burst-{turn_number}-{idx}"),
                    "title": title,
                    "kind": kind,
                    "status": status,
                });
                if let Some(out) = output {
                    update["content"] = json!([{
                        "type": "content",
                        "content": { "type": "text", "text": out }
                    }]);
                }
                transport.send_session_update(&session_id, update).await?;
                if !sleep_cancellable(d, &mut cancel_rx).await {
                    return finish_turn(&transport, rpc_id, &session_id, true).await;
                }
            }
            stream_chunks(
                &transport,
                &session_id,
                "agent_message_chunk",
                &msg_id,
                "Executed 8 tool operations (including 1 intermediate check failure and recovery).",
                d,
                &mut cancel_rx,
            )
            .await?
        }
        ScenarioKind::Approval => {
            let target_path = cwd.join("apps/desktop/Cargo.toml");
            let tool_call_id = format!("fake-perm-edit-{turn_number}");
            let tool_call = json!({
                "toolCallId": tool_call_id,
                "title": "Enable inspector driver feature in apps/desktop/Cargo.toml",
                "kind": "edit",
                "status": "pending",
                "locations": [{ "path": target_path }],
                "content": [{
                    "type": "diff",
                    "path": target_path,
                    "oldText": "[features]\ndefault = []\ne2e-test-support = []\n",
                    "newText": "[features]\ndefault = []\ndriver = [\"gpui/inspector\", \"gpui-base/inspector\", \"gpui-component/inspector\"]\ne2e-test-support = []\n"
                }]
            });
            let response = transport
                .request_host(
                    "session/request_permission",
                    json!({
                        "sessionId": session_id,
                        "toolCall": tool_call,
                        "options": [
                            { "optionId": "allow-once", "name": "Allow once", "kind": "allow_once" },
                            { "optionId": "allow-always", "name": "Allow for session", "kind": "allow_always" },
                            { "optionId": "reject-once", "name": "Deny", "kind": "reject_once" }
                        ]
                    }),
                    cancel_rx.clone(),
                )
                .await?;

            if *cancel_rx.borrow() {
                false
            } else {
                let chosen = response
                    .as_ref()
                    .and_then(|v| v.get("outcome"))
                    .and_then(|o| o.get("optionId").or_else(|| o.get("outcome")))
                    .and_then(Value::as_str)
                    .unwrap_or("cancelled");
                let approved = chosen.starts_with("allow");
                transport
                    .send_session_update(
                        &session_id,
                        json!({
                            "sessionUpdate": "tool_call_update",
                            "toolCallId": tool_call_id,
                            "status": if approved { "completed" } else { "failed" }
                        }),
                    )
                    .await?;
                let summary = format!(
                    "Permission card resolved with **`{chosen}`** ({}).",
                    if approved {
                        "patch applied"
                    } else {
                        "change skipped"
                    }
                );
                stream_chunks(
                    &transport,
                    &session_id,
                    "agent_message_chunk",
                    &msg_id,
                    &summary,
                    d,
                    &mut cancel_rx,
                )
                .await?
            }
        }
        ScenarioKind::Elicitation => {
            let response = transport
                .request_host(
                    "elicitation/create",
                    json!({
                        "sessionId": session_id,
                        "toolCallId": format!("fake-elicit-{turn_number}"),
                        "mode": "form",
                        "message": "Configure UI verification run parameters",
                        "requestedSchema": {
                            "type": "object",
                            "title": "Desktop UI Check Profile",
                            "description": "Select appearance coverage and viewport density.",
                            "required": ["appearance"],
                            "properties": {
                                "appearance": {
                                    "type": "string",
                                    "title": "Appearance coverage",
                                    "oneOf": [
                                        { "const": "both", "title": "Light & Dark", "description": "Capture paired theme screenshots" },
                                        { "const": "dark_only", "title": "Dark only", "description": "Fast single-pass check" }
                                    ],
                                    "default": "both"
                                },
                                "viewportCols": {
                                    "type": "integer",
                                    "title": "Split panes",
                                    "minimum": 1,
                                    "maximum": 4,
                                    "default": 2
                                },
                                "verifyContrast": {
                                    "type": "boolean",
                                    "title": "Enforce WCAG 4.5:1 contrast gate",
                                    "default": true
                                },
                                "surfaces": {
                                    "type": "array",
                                    "title": "Target surfaces",
                                    "items": {
                                        "type": "string",
                                        "enum": ["timeline", "composer", "sidebar", "right-rail"]
                                    }
                                }
                            }
                        }
                    }),
                    cancel_rx.clone(),
                )
                .await?;

            if *cancel_rx.borrow() {
                false
            } else {
                let rendered = response
                    .map(|v| serde_json::to_string_pretty(&v).unwrap_or_default())
                    .unwrap_or_else(|| "cancelled".to_string());
                let summary = format!("Elicitation card returned:\n```json\n{rendered}\n```");
                stream_chunks(
                    &transport,
                    &session_id,
                    "agent_message_chunk",
                    &msg_id,
                    &summary,
                    d,
                    &mut cancel_rx,
                )
                .await?
            }
        }
        ScenarioKind::Plan => {
            let steps = [
                "Audit 36 built-in themes for WCAG contrast",
                "Enforce zero raw colors via lint-desktop-ui.mjs",
                "Replay UI edge states with offline Fake Agent",
                "Capture Light & Dark verification snapshots",
            ];
            for active_idx in 0..=steps.len() {
                let entries: Vec<Value> = steps
                    .iter()
                    .enumerate()
                    .map(|(idx, title)| {
                        let status = if idx < active_idx {
                            "completed"
                        } else if idx == active_idx {
                            "in_progress"
                        } else {
                            "pending"
                        };
                        json!({
                            "content": title,
                            "priority": "medium",
                            "status": status,
                        })
                    })
                    .collect();
                transport
                    .send_session_update(
                        &session_id,
                        json!({
                            "sessionUpdate": "plan",
                            "entries": entries,
                        }),
                    )
                    .await?;
                if !sleep_cancellable(d.saturating_mul(3).max(20), &mut cancel_rx).await {
                    return finish_turn(&transport, rpc_id, &session_id, true).await;
                }
            }
            stream_chunks(
                &transport,
                &session_id,
                "agent_message_chunk",
                &msg_id,
                "All 4 plan steps transitioned cleanly from `pending` -> `in_progress` -> `completed`.",
                d,
                &mut cancel_rx,
            )
            .await?
        }
        ScenarioKind::OfficeProposal => {
            let thought = "Opening `contracts/MSA_v3.docx` and `finance/Q4_Report.xlsx` via the built-in Office MCP server, staging non-destructive proposals, and auditing untouched OPC package parts.";
            if !stream_chunks(
                &transport,
                &session_id,
                "agent_thought_chunk",
                &thought_id,
                thought,
                d,
                &mut cancel_rx,
            )
            .await?
            {
                false
            } else {
                for (idx, (title, detail)) in [
                    (
                        "office_open · contracts/MSA_v3.docx",
                        "Opened editable DOCX session (`doc_version: 9f4c21a0-1`, 18 paragraphs, 2 tables).",
                    ),
                    (
                        "office_propose · Liability cap & renewal notice",
                        "Staged 3 attributed hunks (`#para:401`, `#para:409`, `#Summary!B2:E5`) without modifying disk.",
                    ),
                    (
                        "office_verify · Lossless OPC round-trip census",
                        "Verified 24/24 untouched ZIP parts remain byte-for-byte identical.",
                    ),
                ]
                .into_iter()
                .enumerate()
                {
                    let call_id = format!("fake-office-tool-{turn_number}-{idx}");
                    transport
                        .send_session_update(
                            &session_id,
                            json!({
                                "sessionUpdate": "tool_call",
                                "toolCallId": call_id,
                                "title": title,
                                "kind": "edit",
                                "status": "completed",
                                "content": [{
                                    "type": "content",
                                    "content": { "type": "text", "text": detail }
                                }]
                            }),
                        )
                        .await?;
                    if !sleep_cancellable(d.saturating_mul(2), &mut cancel_rx).await {
                        return finish_turn(&transport, rpc_id, &session_id, true).await;
                    }
                }
                let card_md = "I have staged **3 proposed changes** across `@contracts/MSA_v3.docx#para:401` and `@finance/Q4_Report.xlsx#Summary!B2:E5` for your review:\n\n\
```vibex-card status\n\
title: 3 proposed changes · Lossless structure verified\n\
caption: Staged via Office MCP (non-destructive; open Review Drawer to Accept, Keep as tracked changes, or Reject)\n\
| Item | Status | Detail |\n\
| --- | --- | --- |\n\
| `@contracts/MSA_v3.docx#para:401` | Pending | Cap aggregate liability at 12 months of fees paid |\n\
| `@contracts/MSA_v3.docx#para:409` | Pending | Extend non-renewal notice window from 30 to 60 days |\n\
| `@finance/Q4_Report.xlsx#Summary!E5` | Verified | Recalculated `=SUM(B5:D5)` (`$1,240,000` -> `$1,385,000`, 24/24 untouched parts identical) |\n\
```\n";
                stream_chunks(
                    &transport,
                    &session_id,
                    "agent_message_chunk",
                    &msg_id,
                    card_md,
                    d,
                    &mut cancel_rx,
                )
                .await?
            }
        }
        ScenarioKind::Error => {
            transport
                .send_session_update(
                    &session_id,
                    json!({
                        "sessionUpdate": "tool_call",
                        "toolCallId": format!("fake-err-cmd-{turn_number}"),
                        "title": "cargo clippy -p vibex-desktop -- -D warnings",
                        "kind": "execute",
                        "status": "failed",
                        "content": [{
                            "type": "content",
                            "content": {
                                "type": "text",
                                "text": "error: simulated diagnostic failure from Fake Agent (/error scenario)\n  --> apps/desktop/src/sample.rs:42:9\n"
                            }
                        }]
                    }),
                )
                .await?;
            transport
                .respond_err(
                    rpc_id,
                    -32000,
                    "Simulated Fake Agent turn failure (/error): verify error banner and retry affordance",
                )
                .await?;
            transport
                .active_cancellations
                .lock()
                .await
                .remove(&session_id);
            return Ok(());
        }
    };

    if completed {
        emit_usage(&transport, &session_id, turn_number).await?;
    }
    finish_turn(&transport, rpc_id, &session_id, !completed).await
}

async fn finish_turn<W: AsyncWrite + Unpin + Send + 'static>(
    transport: &FakeTransport<W>,
    rpc_id: Value,
    session_id: &str,
    cancelled: bool,
) -> Result<(), String> {
    transport
        .active_cancellations
        .lock()
        .await
        .remove(session_id);
    transport
        .respond_ok(
            rpc_id,
            json!({
                "stopReason": if cancelled { "cancelled" } else { "end_turn" }
            }),
        )
        .await
}

/// Serves the offline Fake ACP Agent over arbitrary async reader/writer streams.
pub async fn serve_fake_acp_stream<R, W>(reader: R, writer: W) -> Result<(), String>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let transport = FakeTransport::new(writer);
    let mut lines = reader.lines();

    while let Some(line) = lines
        .next_line()
        .await
        .map_err(|err| format!("failed reading fake ACP input stream: {err}"))?
    {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(trimmed) {
            Ok(val) => val,
            Err(_) => continue,
        };

        let method = msg.get("method").and_then(Value::as_str);
        let id = msg.get("id").cloned();

        // Inbound response to a reverse request (`session/request_permission` / `elicitation/create`)
        if method.is_none() {
            if let Some(id_val) = id
                && let Some(key) = rpc_id_key(&id_val)
                && let Some(sender) = transport.pending_requests.lock().await.remove(&key)
            {
                if let Some(err) = msg.get("error") {
                    let _ = sender.send(Err(err.clone()));
                } else {
                    let _ = sender.send(Ok(msg.get("result").cloned().unwrap_or(Value::Null)));
                }
            }
            continue;
        }

        let method = method.unwrap_or_default();
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

        match method {
            "initialize" => {
                if let Some(rpc_id) = id {
                    transport
                        .respond_ok(
                            rpc_id,
                            json!({
                                "protocolVersion": 1,
                                "agentInfo": {
                                    "name": "Vibex Fake Agent",
                                    "title": "Fake Agent (Dev)",
                                    "version": env!("CARGO_PKG_VERSION"),
                                },
                                "agentCapabilities": {
                                    "loadSession": true,
                                    "promptCapabilities": {
                                        "image": true,
                                        "embeddedContext": true,
                                    }
                                }
                            }),
                        )
                        .await?;
                }
            }
            "authenticate" | "logout" => {
                if let Some(rpc_id) = id {
                    transport.respond_ok(rpc_id, json!({})).await?;
                }
            }
            "quota/status" => {
                if let Some(rpc_id) = id {
                    transport
                        .respond_ok(
                            rpc_id,
                            json!({
                                "windows": [
                                    { "id": "five_hour", "label": "5-hour window", "utilization": 0.28 },
                                    { "id": "seven_day", "label": "7-day window", "utilization": 0.42 }
                                ]
                            }),
                        )
                        .await?;
                }
            }
            "session/new" | "session/load" | "session/resume" => {
                let cwd = params
                    .get("cwd")
                    .and_then(Value::as_str)
                    .map(PathBuf::from)
                    .unwrap_or_else(|| {
                        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
                    });
                let session_id = params
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        let n = transport.session_seq.fetch_add(1, Ordering::Relaxed);
                        format!("fake-session-{n}")
                    });
                let state = {
                    let mut sessions = transport.sessions.lock().await;
                    sessions
                        .entry(session_id.clone())
                        .or_insert_with(|| FakeSessionState::new(cwd))
                        .clone()
                };
                if let Some(rpc_id) = id {
                    transport
                        .respond_ok(rpc_id, build_session_open_result(&session_id, &state))
                        .await?;
                }
                transport
                    .send_session_update(&session_id, available_commands_payload())
                    .await?;
            }
            "session/set_mode" => {
                let session_id = params
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or("fake-session-1")
                    .to_string();
                let mode_id = params
                    .get("modeId")
                    .and_then(Value::as_str)
                    .unwrap_or("code")
                    .to_string();
                {
                    let mut sessions = transport.sessions.lock().await;
                    if let Some(state) = sessions.get_mut(&session_id) {
                        state.mode = mode_id.clone();
                    }
                }
                if let Some(rpc_id) = id {
                    transport.respond_ok(rpc_id, json!({})).await?;
                }
                transport
                    .send_session_update(
                        &session_id,
                        json!({
                            "sessionUpdate": "current_mode_update",
                            "currentModeId": mode_id,
                        }),
                    )
                    .await?;
            }
            "session/set_model" => {
                let session_id = params
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or("fake-session-1")
                    .to_string();
                let model_id = params
                    .get("modelId")
                    .and_then(Value::as_str)
                    .unwrap_or("fake-sonnet-4.5")
                    .to_string();
                let updated = {
                    let mut sessions = transport.sessions.lock().await;
                    let entry = sessions
                        .entry(session_id.clone())
                        .or_insert_with(|| FakeSessionState::new(PathBuf::from(".")));
                    entry.model = model_id;
                    entry.clone()
                };
                if let Some(rpc_id) = id {
                    transport.respond_ok(rpc_id, json!({})).await?;
                }
                transport
                    .send_session_update(
                        &session_id,
                        json!({
                            "sessionUpdate": "config_option_update",
                            "configOptions": build_config_options(&updated),
                        }),
                    )
                    .await?;
            }
            "session/set_config_option" => {
                let session_id = params
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or("fake-session-1")
                    .to_string();
                let config_id = params
                    .get("configId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let value = params
                    .get("value")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let updated = {
                    let mut sessions = transport.sessions.lock().await;
                    let entry = sessions
                        .entry(session_id.clone())
                        .or_insert_with(|| FakeSessionState::new(PathBuf::from(".")));
                    match config_id {
                        "model" if !value.is_empty() => entry.model = value,
                        "mode" if !value.is_empty() => entry.mode = value,
                        "effort" if !value.is_empty() => entry.effort = value,
                        _ => {}
                    }
                    entry.clone()
                };
                if let Some(rpc_id) = id {
                    transport
                        .respond_ok(
                            rpc_id,
                            json!({
                                "configOptions": build_config_options(&updated),
                            }),
                        )
                        .await?;
                }
            }
            "session/cancel" => {
                if let Some(session_id) = params.get("sessionId").and_then(Value::as_str)
                    && let Some(cancel_tx) =
                        transport.active_cancellations.lock().await.get(session_id)
                {
                    let _ = cancel_tx.send(true);
                }
                if let Some(rpc_id) = id {
                    transport.respond_ok(rpc_id, json!({})).await?;
                }
            }
            "session/prompt" => {
                let Some(rpc_id) = id else {
                    continue;
                };
                let session_id = params
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or("fake-session-1")
                    .to_string();
                let (cwd, turn_number) = {
                    let mut sessions = transport.sessions.lock().await;
                    let entry = sessions
                        .entry(session_id.clone())
                        .or_insert_with(|| FakeSessionState::new(PathBuf::from(".")));
                    entry.turn_count += 1;
                    (entry.cwd.clone(), entry.turn_count)
                };
                let prompt_text = extract_prompt_text(&params);
                let scenario = parse_scenario(&prompt_text);
                let (cancel_tx, cancel_rx) = watch::channel(false);
                if let Some(prev) = transport
                    .active_cancellations
                    .lock()
                    .await
                    .insert(session_id.clone(), cancel_tx)
                {
                    let _ = prev.send(true);
                }
                let task_transport = transport.clone();
                tokio::spawn(async move {
                    let _ = run_prompt_turn(
                        task_transport,
                        rpc_id,
                        session_id,
                        cwd,
                        turn_number,
                        scenario,
                        cancel_rx,
                    )
                    .await;
                });
            }
            _ => {
                if let Some(rpc_id) = id {
                    transport
                        .respond_err(rpc_id, -32601, &format!("Method not found: {method}"))
                        .await?;
                }
            }
        }
    }

    Ok(())
}

/// Runs the offline Fake ACP Agent on process standard input/output.
pub fn run_fake_acp_agent_stdio() -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|err| format!("failed to build fake ACP tokio runtime: {err}"))?;
    runtime.block_on(async {
        let stdin = BufReader::new(tokio::io::stdin());
        let stdout = tokio::io::stdout();
        serve_fake_acp_stream(stdin, stdout).await
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_slash_scenarios_and_delay_overrides() {
        assert_eq!(
            parse_scenario("/approval delay=0"),
            ParsedScenario {
                kind: ScenarioKind::Approval,
                delay_ms: 0,
                prompt_text: "/approval delay=0".to_string(),
            }
        );
        assert_eq!(parse_scenario("hello world").kind, ScenarioKind::Basic);
        assert_eq!(
            parse_scenario("/office-proposal delay=0").kind,
            ScenarioKind::OfficeProposal
        );
        assert_eq!(
            parse_scenario("/elicitation delay=5000").delay_ms,
            MAX_CHUNK_DELAY_MS
        );
    }

    #[tokio::test]
    async fn fake_acp_agent_completes_initialize_new_and_approval_round_trip() {
        let (client_to_agent, agent_input) = tokio::io::duplex(64 * 1024);
        let (agent_output, agent_to_client) = tokio::io::duplex(64 * 1024);

        let server = tokio::spawn(async move {
            serve_fake_acp_stream(BufReader::new(agent_input), agent_output)
                .await
                .expect("fake ACP server should exit cleanly");
        });

        let mut writer = client_to_agent;
        let mut reader = BufReader::new(agent_to_client).lines();

        async fn send_line<W: AsyncWrite + Unpin>(w: &mut W, value: Value) {
            let mut line = serde_json::to_string(&value).unwrap();
            line.push('\n');
            w.write_all(line.as_bytes()).await.unwrap();
            w.flush().await.unwrap();
        }

        // 1. initialize
        send_line(
            &mut writer,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": 1 } }),
        )
        .await;
        let init_resp: Value =
            serde_json::from_str(&reader.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(init_resp["result"]["protocolVersion"], 1);

        // 2. session/new -> response + available_commands_update
        send_line(
            &mut writer,
            json!({ "jsonrpc": "2.0", "id": 2, "method": "session/new", "params": { "cwd": ".", "mcpServers": [] } }),
        )
        .await;
        let new_resp: Value =
            serde_json::from_str(&reader.next_line().await.unwrap().unwrap()).unwrap();
        let sid = new_resp["result"]["sessionId"]
            .as_str()
            .unwrap()
            .to_string();
        let cmds_notif: Value =
            serde_json::from_str(&reader.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(
            cmds_notif["params"]["update"]["sessionUpdate"],
            "available_commands_update"
        );

        // 3. session/prompt with `/approval delay=0` -> receives reverse `session/request_permission`
        send_line(
            &mut writer,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "session/prompt",
                "params": {
                    "sessionId": sid,
                    "prompt": [{ "type": "text", "text": "/approval delay=0" }]
                }
            }),
        )
        .await;

        let mut finished = false;
        while let Some(raw) = reader.next_line().await.unwrap() {
            let msg: Value = serde_json::from_str(&raw).unwrap();
            if msg.get("method").and_then(Value::as_str) == Some("session/request_permission") {
                let req_id = msg["id"].clone();
                send_line(
                    &mut writer,
                    json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": { "outcome": { "outcome": "selected", "optionId": "allow-once" } }
                    }),
                )
                .await;
            } else if msg.get("id") == Some(&json!(3)) {
                assert_eq!(msg["result"]["stopReason"], "end_turn");
                finished = true;
                break;
            }
        }
        assert!(finished);
        drop(writer);
        server.await.unwrap();
    }
}
