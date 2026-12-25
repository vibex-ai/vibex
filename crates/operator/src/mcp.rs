//! MCP (Model Context Protocol) JSON-RPC 2.0 handler + stdio client bridge.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use vibex_core::{OperatorEvent, OperatorPrincipal, OperatorPrincipalId, VibexError, VibexResult};

use crate::service::{OperatorCallSurface, OperatorService};

pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
const MAX_MCP_STDIO_REQUEST_LINE_BYTES: usize = 16 * 1024 * 1024;
const MAX_MCP_HTTP_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_HTTP_ERROR_PREVIEW_CHARS: usize = 512;
const MCP_HTTP_BRIDGE_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MCP_HTTP_BRIDGE_POST_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: Option<String>,
    #[serde(default)]
    pub id: Option<serde_json::Value>,
    pub method: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: &'static str,
    pub id: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcErrorObject>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcErrorObject {
    pub code: i64,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

impl JsonRpcResponse {
    pub fn ok(id: serde_json::Value, result: serde_json::Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(
        id: serde_json::Value,
        code: i64,
        message: impl Into<String>,
        data: Option<serde_json::Value>,
    ) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcErrorObject {
                code,
                message: message.into(),
                data,
            }),
        }
    }
}

/// Maximum number of concurrent Streamable HTTP MCP sessions tracked in memory.
pub const MAX_MCP_SESSIONS: usize = 1024;

#[derive(Debug)]
struct McpSessionEntry {
    principal_id: OperatorPrincipalId,
    last_used_seq: u64,
}

#[derive(Debug, Default)]
struct McpSessionRegistryState {
    next_seq: u64,
    entries: HashMap<String, McpSessionEntry>,
}

/// Tracks Streamable HTTP `Mcp-Session-Id` bindings to authenticated principals.
#[derive(Debug)]
pub struct McpSessionRegistry {
    capacity: usize,
    sessions: Mutex<McpSessionRegistryState>,
}

impl Default for McpSessionRegistry {
    fn default() -> Self {
        Self::with_capacity(MAX_MCP_SESSIONS)
    }
}

impl McpSessionRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            sessions: Mutex::new(McpSessionRegistryState::default()),
        }
    }

    pub fn create_session(&self, principal_id: OperatorPrincipalId) -> String {
        let session_id = format!("mcpsess_{}", uuid::Uuid::new_v4().simple());
        let mut guard = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while guard.entries.len() >= self.capacity {
            let Some(oldest_key) = guard
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used_seq)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            guard.entries.remove(&oldest_key);
        }
        guard.next_seq = guard.next_seq.wrapping_add(1);
        let seq = guard.next_seq;
        guard.entries.insert(
            session_id.clone(),
            McpSessionEntry {
                principal_id,
                last_used_seq: seq,
            },
        );
        session_id
    }

    pub fn verify_session(&self, mcp_session_id: &str, principal_id: &OperatorPrincipalId) -> bool {
        let mut guard = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let matches = guard
            .entries
            .get(mcp_session_id)
            .is_some_and(|entry| &entry.principal_id == principal_id);
        if matches {
            guard.next_seq = guard.next_seq.wrapping_add(1);
            let seq = guard.next_seq;
            if let Some(entry) = guard.entries.get_mut(mcp_session_id) {
                entry.last_used_seq = seq;
            }
        }
        matches
    }

    pub fn remove_session(&self, mcp_session_id: &str) -> bool {
        let mut guard = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.entries.remove(mcp_session_id).is_some()
    }

    pub fn revoke_principal_sessions(&self, principal_id: &OperatorPrincipalId) {
        let mut guard = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .entries
            .retain(|_, entry| &entry.principal_id != principal_id);
    }
}

pub fn format_mcp_event_notification(event: &OperatorEvent) -> serde_json::Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "method": "notifications/vibex/event",
        "params": event,
    })
}

fn build_mcp_tool_result_content(
    tool_name: &str,
    structured: &serde_json::Value,
) -> Vec<serde_json::Value> {
    if tool_name == vibex_core::tool_names::READ_TIMELINE_ATTACHMENT
        && let Ok(attachment) = serde_json::from_value::<
            vibex_core::OperatorTimelineAttachmentContent,
        >(structured.clone())
        && !attachment.truncated
        && attachment
            .mime_type
            .to_ascii_lowercase()
            .starts_with("image/")
    {
        let summary = serde_json::json!({
            "sessionId": attachment.session_id,
            "sequence": attachment.sequence,
            "attachmentIndex": attachment.attachment_index,
            "label": attachment.label,
            "mimeType": attachment.mime_type,
            "sizeBytes": attachment.size_bytes,
            "truncated": attachment.truncated,
        });
        let rendered =
            serde_json::to_string_pretty(&summary).unwrap_or_else(|_| summary.to_string());
        return vec![
            serde_json::json!({
                "type": "image",
                "data": attachment.data_base64,
                "mimeType": attachment.mime_type,
            }),
            serde_json::json!({
                "type": "text",
                "text": rendered,
            }),
        ];
    }

    let rendered =
        serde_json::to_string_pretty(structured).unwrap_or_else(|_| structured.to_string());
    vec![serde_json::json!({
        "type": "text",
        "text": rendered,
    })]
}

/// Processes a single JSON-RPC 2.0 message against `OperatorService` for an
/// already-authenticated `principal`. Returns `None` for JSON-RPC notifications
/// (messages without an `id`).
pub async fn handle_mcp_message(
    service: &OperatorService,
    principal: &OperatorPrincipal,
    surface: OperatorCallSurface,
    raw_body: &serde_json::Value,
) -> (Option<JsonRpcResponse>, bool) {
    let req: JsonRpcRequest = match serde_json::from_value(raw_body.clone()) {
        Ok(parsed) => parsed,
        Err(err) => {
            return (
                Some(JsonRpcResponse::err(
                    serde_json::Value::Null,
                    -32600,
                    format!("invalid JSON-RPC request: {err}"),
                    None,
                )),
                false,
            );
        }
    };

    if req.jsonrpc.as_deref() != Some("2.0") {
        let id = req.id.unwrap_or(serde_json::Value::Null);
        return (
            Some(JsonRpcResponse::err(
                id,
                -32600,
                "jsonrpc field must be \"2.0\"",
                None,
            )),
            false,
        );
    }

    // Notifications carry no `id` and expect HTTP 202 / no response frame.
    let Some(id) = req.id else {
        return (None, false);
    };

    match req.method.as_str() {
        "initialize" => {
            let requested_version = req
                .params
                .get("protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or(MCP_PROTOCOL_VERSION);
            let negotiated = match requested_version {
                "2024-11-05" | "2025-03-26" => requested_version,
                _ => MCP_PROTOCOL_VERSION,
            };
            let result = serde_json::json!({
                "protocolVersion": negotiated,
                "capabilities": {
                    "tools": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "vibex-operator",
                    "version": env!("CARGO_PKG_VERSION"),
                }
            });
            (Some(JsonRpcResponse::ok(id, result)), true)
        }
        "ping" => (Some(JsonRpcResponse::ok(id, serde_json::json!({}))), false),
        "tools/list" => {
            let tools: Vec<serde_json::Value> = service
                .tools_for_principal(principal)
                .into_iter()
                .map(|desc| {
                    serde_json::json!({
                        "name": desc.name,
                        "description": desc.description,
                        "inputSchema": desc.input_schema,
                    })
                })
                .collect();
            (
                Some(JsonRpcResponse::ok(
                    id,
                    serde_json::json!({ "tools": tools }),
                )),
                false,
            )
        }
        "tools/call" => {
            let Some(name) = req.params.get("name").and_then(|v| v.as_str()) else {
                return (
                    Some(JsonRpcResponse::err(
                        id,
                        -32602,
                        "tools/call requires string `params.name`",
                        None,
                    )),
                    false,
                );
            };
            let args = vibex_core::normalize_mcp_tool_arguments(req.params.get("arguments"));

            let outcome = service
                .call_as_principal(surface, principal.clone(), name, args)
                .await;

            match outcome.result {
                Ok(structured) => {
                    let content = build_mcp_tool_result_content(name, &structured);
                    let payload = serde_json::json!({
                        "content": content,
                        "structuredContent": structured,
                        "isError": false,
                        "_meta": {
                            "auditId": outcome.audit_id,
                        }
                    });
                    (Some(JsonRpcResponse::ok(id, payload)), false)
                }
                Err(err) => {
                    let payload = serde_json::json!({
                        "content": [{
                            "type": "text",
                            "text": format!("{}: {}", err.code, err.message),
                        }],
                        "isError": true,
                        "_meta": {
                            "auditId": outcome.audit_id,
                            "errorCode": err.code,
                        }
                    });
                    (Some(JsonRpcResponse::ok(id, payload)), false)
                }
            }
        }
        other => (
            Some(JsonRpcResponse::err(
                id,
                -32601,
                format!("method not found: {other}"),
                None,
            )),
            false,
        ),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoundedStdioLine {
    Line,
    Oversized,
    Eof,
}

/// Reads a single newline-delimited frame from `reader` into `out`, bounded to
/// at most `max_bytes` payload bytes (excluding the trailing `\n` / `\r\n`).
///
/// If a line exceeds `max_bytes`, `out` is cleared immediately and the
/// remainder of the oversized line is drained in place through `\n` or EOF so
/// memory stays bounded and subsequent JSON-RPC frames remain aligned.
async fn read_bounded_stdio_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    out: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<BoundedStdioLine> {
    out.clear();
    let mut any_bytes = false;
    let mut oversized = false;

    loop {
        let available = match reader.fill_buf().await {
            Ok(buf) => buf,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        if available.is_empty() {
            if oversized {
                out.clear();
                return Ok(BoundedStdioLine::Oversized);
            }
            if !any_bytes {
                return Ok(BoundedStdioLine::Eof);
            }
            return Ok(BoundedStdioLine::Line);
        }

        any_bytes = true;
        let newline_pos = available.iter().position(|&b| b == b'\n');

        if oversized {
            if let Some(pos) = newline_pos {
                reader.consume(pos + 1);
                out.clear();
                return Ok(BoundedStdioLine::Oversized);
            }
            let len = available.len();
            reader.consume(len);
            continue;
        }

        match newline_pos {
            Some(pos) => {
                let slice = &available[..pos];
                let payload = slice.strip_suffix(b"\r").unwrap_or(slice);
                let fits = out
                    .len()
                    .checked_add(payload.len())
                    .is_some_and(|total| total <= max_bytes);
                if fits {
                    out.extend_from_slice(payload);
                    if slice.is_empty() && out.last() == Some(&b'\r') {
                        out.pop();
                    }
                } else {
                    out.clear();
                }
                reader.consume(pos + 1);
                return Ok(if fits {
                    BoundedStdioLine::Line
                } else {
                    BoundedStdioLine::Oversized
                });
            }
            None => {
                let len = available.len();
                if out
                    .len()
                    .checked_add(len)
                    .is_some_and(|total| total <= max_bytes)
                {
                    out.extend_from_slice(available);
                } else {
                    out.clear();
                    oversized = true;
                }
                reader.consume(len);
            }
        }
    }
}

fn build_mcp_http_bridge_client() -> VibexResult<reqwest::Client> {
    // Do NOT configure a global `.timeout(...)` on this client because
    // `sse_client = client.clone()` holds a long-lived `GET` `text/event-stream`
    // SSE stream. Apply request timeouts per-POST instead.
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(MCP_HTTP_BRIDGE_CONNECT_TIMEOUT)
        .build()
        .map_err(|err| {
            VibexError::process(
                "operator_http_client_failed",
                format!("failed to build HTTP client: {err}"),
            )
        })
}

/// Runs an in-process MCP stdio server loop (used in tests or embedded hosts).
pub async fn run_mcp_stdio_in_process(
    service: Arc<OperatorService>,
    bearer_token: String,
) -> VibexResult<()> {
    let stdin = BufReader::new(tokio::io::stdin());
    run_mcp_stdio_in_process_with_io(
        service,
        bearer_token,
        stdin,
        tokio::io::stdout(),
        MAX_MCP_STDIO_REQUEST_LINE_BYTES,
    )
    .await
}

async fn run_mcp_stdio_in_process_with_io<R, W>(
    service: Arc<OperatorService>,
    bearer_token: String,
    mut stdin: R,
    stdout: W,
    max_line_bytes: usize,
) -> VibexResult<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let stdout = Arc::new(tokio::sync::Mutex::new(stdout));
    let mut line_buf = Vec::new();

    loop {
        match read_bounded_stdio_line(&mut stdin, &mut line_buf, max_line_bytes)
            .await
            .map_err(|err| {
                VibexError::process(
                    "operator_stdio_read_failed",
                    format!("stdin read failed: {err}"),
                )
            })? {
            BoundedStdioLine::Eof => break,
            BoundedStdioLine::Oversized => {
                let resp = JsonRpcResponse::err(
                    serde_json::Value::Null,
                    -32600,
                    format!("JSON-RPC request exceeded {max_line_bytes}-byte limit"),
                    None,
                );
                write_json_line(&stdout, &resp).await?;
                continue;
            }
            BoundedStdioLine::Line => {}
        }

        let line = match std::str::from_utf8(&line_buf) {
            Ok(s) => s,
            Err(err) => {
                let resp = JsonRpcResponse::err(
                    serde_json::Value::Null,
                    -32700,
                    format!("parse error: invalid UTF-8: {err}"),
                    None,
                );
                write_json_line(&stdout, &resp).await?;
                continue;
            }
        };

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed: serde_json::Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                let resp = JsonRpcResponse::err(
                    serde_json::Value::Null,
                    -32700,
                    format!("parse error: {err}"),
                    None,
                );
                write_json_line(&stdout, &resp).await?;
                continue;
            }
        };

        let principal = match service.authenticate_bearer(&bearer_token) {
            Ok(p) => p,
            Err(err) => {
                let id = parsed.get("id").cloned().unwrap_or(serde_json::Value::Null);
                let resp = JsonRpcResponse::err(
                    id,
                    -32001,
                    err.message,
                    Some(serde_json::json!({ "code": err.code })),
                );
                write_json_line(&stdout, &resp).await?;
                continue;
            }
        };

        let (maybe_resp, _) =
            handle_mcp_message(&service, &principal, OperatorCallSurface::McpStdio, &parsed).await;
        if let Some(resp) = maybe_resp {
            write_json_line(&stdout, &resp).await?;
        }
    }
    Ok(())
}

/// Runs an MCP stdio bridge forwarding newline-delimited JSON-RPC over HTTP to
/// a running Vibex Operator endpoint (`/operator/mcp`) without acquiring the
/// runtime home lock, while also subscribing to live SSE notifications when
/// permitted.
pub async fn run_mcp_stdio_http_bridge(endpoint_base: &str, bearer_token: &str) -> VibexResult<()> {
    let stdin = BufReader::new(tokio::io::stdin());
    run_mcp_stdio_http_bridge_with_io(
        endpoint_base,
        bearer_token,
        stdin,
        tokio::io::stdout(),
        MAX_MCP_STDIO_REQUEST_LINE_BYTES,
        MCP_HTTP_BRIDGE_POST_TIMEOUT,
    )
    .await
}

async fn run_mcp_stdio_http_bridge_with_io<R, W>(
    endpoint_base: &str,
    bearer_token: &str,
    mut stdin: R,
    stdout: W,
    max_line_bytes: usize,
    post_timeout: Duration,
) -> VibexResult<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let mcp_url = format!("{}/operator/mcp", endpoint_base.trim_end_matches('/'));
    let client = build_mcp_http_bridge_client()?;

    let stdout = Arc::new(tokio::sync::Mutex::new(stdout));
    let mcp_session_id: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    // Spawn background SSE listener for live `notifications/vibex/event` frames.
    let sse_client = client.clone();
    let sse_url = mcp_url.clone();
    let sse_token = bearer_token.trim().to_string();
    let sse_stdout = Arc::clone(&stdout);
    let sse_task = tokio::spawn(async move {
        use futures_util::StreamExt;
        let Ok(resp) = sse_client
            .get(&sse_url)
            .bearer_auth(&sse_token)
            .header("Accept", "text/event-stream")
            .send()
            .await
        else {
            return;
        };
        if !resp.status().is_success() {
            return;
        }
        let mut stream = resp.bytes_stream();
        let mut decoder = SseEventStreamBuffer::new(MAX_MCP_HTTP_RESPONSE_BYTES);
        while let Some(Ok(chunk)) = stream.next().await {
            for payload in decoder.push_chunk(&chunk) {
                let _ = write_json_line(&sse_stdout, &payload).await;
            }
        }
    });

    let loop_result: VibexResult<()> = async {
        let mut line_buf = Vec::new();
        loop {
            match read_bounded_stdio_line(&mut stdin, &mut line_buf, max_line_bytes)
                .await
                .map_err(|err| {
                    VibexError::process(
                        "operator_stdio_read_failed",
                        format!("stdin read failed: {err}"),
                    )
                })? {
                BoundedStdioLine::Eof => break,
                BoundedStdioLine::Oversized => {
                    let resp = JsonRpcResponse::err(
                        serde_json::Value::Null,
                        -32600,
                        format!("JSON-RPC request exceeded {max_line_bytes}-byte limit"),
                        None,
                    );
                    write_json_line(&stdout, &resp).await?;
                    continue;
                }
                BoundedStdioLine::Line => {}
            }

            let line = match std::str::from_utf8(&line_buf) {
                Ok(s) => s,
                Err(err) => {
                    let resp = JsonRpcResponse::err(
                        serde_json::Value::Null,
                        -32700,
                        format!("parse error: invalid UTF-8: {err}"),
                        None,
                    );
                    write_json_line(&stdout, &resp).await?;
                    continue;
                }
            };

            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let parsed: serde_json::Value = match serde_json::from_str(trimmed) {
                Ok(v) => v,
                Err(err) => {
                    let resp = JsonRpcResponse::err(
                        serde_json::Value::Null,
                        -32700,
                        format!("parse error: {err}"),
                        None,
                    );
                    write_json_line(&stdout, &resp).await?;
                    continue;
                }
            };

            let mut req_builder = client
                .post(&mcp_url)
                .timeout(post_timeout)
                .bearer_auth(bearer_token.trim())
                .header("Content-Type", "application/json")
                .header("Accept", "application/json, text/event-stream");
            if let Some(sid) = mcp_session_id
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
            {
                req_builder = req_builder.header("Mcp-Session-Id", sid);
            }

            match req_builder.json(&parsed).send().await {
                Ok(resp) => {
                    if !resp.status().is_redirection()
                        && let Some(hdr) = resp
                            .headers()
                            .get("mcp-session-id")
                            .and_then(|v| v.to_str().ok())
                    {
                        *mcp_session_id.lock().unwrap_or_else(|p| p.into_inner()) =
                            Some(hdr.to_string());
                    }
                    let outbound = process_mcp_http_response(
                        resp,
                        parsed.get("id"),
                        MAX_MCP_HTTP_RESPONSE_BYTES,
                    )
                    .await;
                    for message in outbound {
                        write_json_line(&stdout, &message).await?;
                    }
                }
                Err(err) => {
                    if let Some(id) = parsed.get("id").cloned() {
                        let rpc_err = JsonRpcResponse::err(
                            id,
                            -32000,
                            format!("failed to reach operator endpoint `{mcp_url}`: {err}"),
                            None,
                        );
                        write_json_line(&stdout, &rpc_err).await?;
                    }
                }
            }
        }
        Ok(())
    }
    .await;

    sse_task.abort();
    loop_result
}

async fn write_json_line<W: AsyncWrite + Unpin, T: Serialize>(
    stdout: &Arc<tokio::sync::Mutex<W>>,
    payload: &T,
) -> VibexResult<()> {
    let encoded = serde_json::to_string(payload).map_err(|err| {
        VibexError::process(
            "operator_stdio_encode_failed",
            format!("failed to serialize MCP stdio response: {err}"),
        )
    })?;
    let mut guard = stdout.lock().await;
    guard
        .write_all(encoded.as_bytes())
        .await
        .map_err(|err| VibexError::process("operator_stdio_write_failed", err.to_string()))?;
    guard
        .write_all(b"\n")
        .await
        .map_err(|err| VibexError::process("operator_stdio_write_failed", err.to_string()))?;
    guard
        .flush()
        .await
        .map_err(|err| VibexError::process("operator_stdio_write_failed", err.to_string()))?;
    Ok(())
}

/// Bounded, chunk-safe streaming SSE byte frame decoder.
///
/// Accumulates raw bytes so multi-byte UTF-8 characters split across network
/// packets are never dropped, recognizes both LF and CRLF blank-line event
/// boundaries, joins multi-line `data:` fields with `\n`, ignores comment lines
/// (`:`), and caps buffered memory at `max_bytes` by discarding oversized
/// un-delimited frames until the next blank-line boundary.
#[derive(Debug)]
struct SseEventStreamBuffer {
    buffer: Vec<u8>,
    max_bytes: usize,
    discarding_oversized: bool,
    discard_tail: [u8; 3],
    discard_tail_len: usize,
}

impl SseEventStreamBuffer {
    fn new(max_bytes: usize) -> Self {
        Self {
            buffer: Vec::new(),
            max_bytes,
            discarding_oversized: false,
            discard_tail: [0; 3],
            discard_tail_len: 0,
        }
    }

    #[cfg(test)]
    fn buffered_len(&self) -> usize {
        self.buffer.len()
    }

    fn push_chunk(&mut self, mut chunk: &[u8]) -> Vec<serde_json::Value> {
        let mut emitted = Vec::new();
        while !chunk.is_empty() {
            if self.discarding_oversized {
                let mut probe = [0u8; 6];
                probe[..self.discard_tail_len]
                    .copy_from_slice(&self.discard_tail[..self.discard_tail_len]);
                let chunk_prefix = chunk.len().min(3);
                probe[self.discard_tail_len..self.discard_tail_len + chunk_prefix]
                    .copy_from_slice(&chunk[..chunk_prefix]);
                let probe_len = self.discard_tail_len + chunk_prefix;
                if let Some((pos, delim_len)) = find_sse_event_boundary(&probe[..probe_len]) {
                    let consumed = (pos + delim_len).saturating_sub(self.discard_tail_len);
                    chunk = &chunk[consumed..];
                    self.discarding_oversized = false;
                    self.discard_tail_len = 0;
                    continue;
                }
                if let Some((pos, delim_len)) = find_sse_event_boundary(chunk) {
                    chunk = &chunk[pos + delim_len..];
                    self.discarding_oversized = false;
                    self.discard_tail_len = 0;
                    continue;
                }
                self.update_discard_tail(chunk);
                break;
            }

            let take = self
                .max_bytes
                .saturating_sub(self.buffer.len())
                .min(chunk.len());
            if take > 0 {
                self.buffer.extend_from_slice(&chunk[..take]);
                chunk = &chunk[take..];
            }
            self.drain_complete_events(&mut emitted);
            if !chunk.is_empty() && self.buffer.len() >= self.max_bytes {
                self.enter_discard_mode();
            }
        }
        emitted
    }

    fn drain_complete_events(&mut self, emitted: &mut Vec<serde_json::Value>) {
        while let Some((idx, delim_len)) = find_sse_event_boundary(&self.buffer) {
            if let Some(payload) = parse_sse_event_block(&self.buffer[..idx]) {
                emitted.push(payload);
            }
            self.buffer.drain(..idx + delim_len);
        }
    }

    fn enter_discard_mode(&mut self) {
        let keep = self.buffer.len().min(self.discard_tail.len());
        let start = self.buffer.len() - keep;
        self.discard_tail[..keep].copy_from_slice(&self.buffer[start..]);
        self.discard_tail_len = keep;
        self.buffer.clear();
        self.discarding_oversized = true;
    }

    fn update_discard_tail(&mut self, chunk: &[u8]) {
        if chunk.len() >= self.discard_tail.len() {
            let start = chunk.len() - self.discard_tail.len();
            self.discard_tail.copy_from_slice(&chunk[start..]);
            self.discard_tail_len = self.discard_tail.len();
        } else if !chunk.is_empty() {
            let mut combined = [0u8; 6];
            combined[..self.discard_tail_len]
                .copy_from_slice(&self.discard_tail[..self.discard_tail_len]);
            combined[self.discard_tail_len..self.discard_tail_len + chunk.len()]
                .copy_from_slice(chunk);
            let total = self.discard_tail_len + chunk.len();
            let keep = total.min(self.discard_tail.len());
            self.discard_tail[..keep].copy_from_slice(&combined[total - keep..total]);
            self.discard_tail_len = keep;
        }
    }
}

fn find_sse_event_boundary(bytes: &[u8]) -> Option<(usize, usize)> {
    let mut i = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        if rest.starts_with(b"\r\n\r\n") {
            return Some((i, 4));
        }
        if rest.starts_with(b"\r\n\n") || rest.starts_with(b"\n\r\n") {
            return Some((i, 3));
        }
        if rest.starts_with(b"\n\n") {
            return Some((i, 2));
        }
        i += 1;
    }
    None
}

fn parse_sse_event_block(block: &[u8]) -> Option<serde_json::Value> {
    let text = String::from_utf8_lossy(block);
    let mut data_lines = Vec::new();
    for line in text.lines() {
        if line.starts_with(':') {
            continue;
        }
        let Some(rest) = line.strip_prefix("data:") else {
            continue;
        };
        let value = rest.strip_prefix(' ').unwrap_or(rest);
        data_lines.push(value);
    }
    if data_lines.is_empty() {
        return None;
    }
    let payload = data_lines.join("\n");
    let trimmed = payload.trim();
    if trimmed.is_empty() {
        return None;
    }
    serde_json::from_str::<serde_json::Value>(trimmed).ok()
}

#[derive(Debug, PartialEq, Eq)]
enum BoundedHttpReadError {
    TooLarge { limit_bytes: usize },
    ReadFailed(String),
}

async fn read_bounded_http_text(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<String, BoundedHttpReadError> {
    if let Some(content_length) = resp.content_length()
        && content_length > max_bytes as u64
    {
        return Err(BoundedHttpReadError::TooLarge {
            limit_bytes: max_bytes,
        });
    }
    let initial_capacity = resp
        .content_length()
        .and_then(|len| usize::try_from(len).ok())
        .map(|len| len.min(max_bytes).min(64 * 1024))
        .unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_capacity);
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|err| BoundedHttpReadError::ReadFailed(err.to_string()))?
    {
        if bytes.len().saturating_add(chunk.len()) > max_bytes {
            return Err(BoundedHttpReadError::TooLarge {
                limit_bytes: max_bytes,
            });
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes)
        .map_err(|err| BoundedHttpReadError::ReadFailed(format!("invalid UTF-8: {err}")))
}

fn truncate_error_preview(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn flush_sse_event_data(event_data: &mut Vec<&str>, out: &mut Vec<serde_json::Value>) {
    if event_data.is_empty() {
        return;
    }
    let joined = event_data.join("\n");
    let trimmed = joined.trim();
    if !trimmed.is_empty() && trimmed != "[DONE]" {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
            if val.get("jsonrpc").is_some() {
                out.push(val);
            }
        } else if event_data.len() > 1 {
            for raw in event_data.iter() {
                let data = raw.trim();
                if data.is_empty() || data == "[DONE]" {
                    continue;
                }
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(data)
                    && val.get("jsonrpc").is_some()
                {
                    out.push(val);
                }
            }
        }
    }
    event_data.clear();
}

fn parse_sse_json_rpc_messages(body: &str) -> Vec<serde_json::Value> {
    let mut messages = Vec::new();
    let mut event_data: Vec<&str> = Vec::new();
    for line in body.lines() {
        if line.trim().is_empty() {
            flush_sse_event_data(&mut event_data, &mut messages);
            continue;
        }
        let Some(rest) = line.strip_prefix("data:") else {
            continue;
        };
        let payload = rest.strip_prefix(' ').unwrap_or(rest);
        event_data.push(payload);
    }
    flush_sse_event_data(&mut event_data, &mut messages);
    messages
}

fn decode_mcp_http_response(
    status: reqwest::StatusCode,
    content_type: Option<&str>,
    body: &str,
    expected_id: Option<&serde_json::Value>,
) -> Result<Vec<serde_json::Value>, String> {
    let is_sse = content_type
        .map(|ct| ct.to_ascii_lowercase().contains("text/event-stream"))
        .unwrap_or(false);
    let trimmed = body.trim();
    let mut messages = Vec::new();

    if is_sse {
        messages = parse_sse_json_rpc_messages(body);
        if messages.is_empty()
            && !trimmed.is_empty()
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed)
            && val.get("jsonrpc").is_some()
        {
            messages.push(val);
        }
    } else {
        if !trimmed.is_empty()
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed)
            && val.get("jsonrpc").is_some()
        {
            messages.push(val);
        }
        if messages.is_empty() && !trimmed.is_empty() {
            messages = parse_sse_json_rpc_messages(body);
        }
    }

    if !status.is_success() {
        let error_envelope = expected_id
            .and_then(|req_id| {
                messages
                    .iter()
                    .find(|msg| msg.get("id") == Some(req_id) && msg.get("error").is_some())
            })
            .or_else(|| messages.iter().find(|msg| msg.get("error").is_some()))
            .cloned();
        if let Some(envelope) = error_envelope {
            return Ok(vec![envelope]);
        }
        let preview = truncate_error_preview(trimmed, MAX_HTTP_ERROR_PREVIEW_CHARS);
        return Err(format!(
            "operator endpoint returned HTTP {status}: {preview}"
        ));
    }

    if messages.is_empty() {
        if expected_id.is_some() {
            let preview = truncate_error_preview(trimmed, MAX_HTTP_ERROR_PREVIEW_CHARS);
            return Err(format!(
                "operator endpoint returned HTTP {status}: {preview}"
            ));
        }
        return Ok(Vec::new());
    }

    let mut notifications = Vec::new();
    let mut responses = Vec::new();
    for msg in messages {
        if msg.get("id").is_none() {
            notifications.push(msg);
        } else {
            responses.push(msg);
        }
    }

    if let Some(req_id) = expected_id {
        let selected = responses
            .iter()
            .find(|msg| msg.get("id") == Some(req_id))
            .or_else(|| responses.last())
            .cloned();
        if let Some(response) = selected {
            notifications.push(response);
            return Ok(notifications);
        }
        let preview = truncate_error_preview(trimmed, MAX_HTTP_ERROR_PREVIEW_CHARS);
        return Err(format!(
            "operator endpoint returned HTTP {status} without a JSON-RPC response: {preview}"
        ));
    }

    notifications.extend(responses);
    Ok(notifications)
}

async fn process_mcp_http_response(
    resp: reqwest::Response,
    expected_id: Option<&serde_json::Value>,
    max_bytes: usize,
) -> Vec<serde_json::Value> {
    let status = resp.status();
    if status.as_u16() == 202 {
        return Vec::new();
    }
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    let text = match read_bounded_http_text(resp, max_bytes).await {
        Ok(text) => text,
        Err(BoundedHttpReadError::TooLarge { limit_bytes }) => {
            return expected_id
                .cloned()
                .map(|id| {
                    serde_json::to_value(JsonRpcResponse::err(
                        id,
                        -32000,
                        format!("operator endpoint response exceeded {limit_bytes}-byte limit"),
                        None,
                    ))
                    .expect("JsonRpcResponse serialization is infallible")
                })
                .into_iter()
                .collect();
        }
        Err(BoundedHttpReadError::ReadFailed(err)) => {
            return expected_id
                .cloned()
                .map(|id| {
                    serde_json::to_value(JsonRpcResponse::err(
                        id,
                        -32000,
                        format!("failed to read operator endpoint response (HTTP {status}): {err}"),
                        None,
                    ))
                    .expect("JsonRpcResponse serialization is infallible")
                })
                .into_iter()
                .collect();
        }
    };

    match decode_mcp_http_response(status, content_type.as_deref(), &text, expected_id) {
        Ok(messages) => messages,
        Err(message) => expected_id
            .cloned()
            .map(|id| {
                serde_json::to_value(JsonRpcResponse::err(id, -32000, message, None))
                    .expect("JsonRpcResponse serialization is infallible")
            })
            .into_iter()
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    async fn spawn_mock_mcp_server(router: axum::Router) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind mock mcp server");
        let addr = listener.local_addr().expect("mock addr");
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn decode_mcp_http_response_handles_sse_multiline_notifications_and_error_truncation() {
        let sse = concat!(
            ": keep-alive\n",
            "event: message\n",
            "data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\",\"params\":{\"progress\":50}}\n",
            "\n",
            "event: message\n",
            "data: {\"jsonrpc\":\"2.0\",\n",
            "data: \"id\":42,\"result\":{\"tools\":[]}}\n",
            "\n",
            "data: [DONE]\n",
            "\n"
        );
        let id = serde_json::json!(42);
        let decoded = decode_mcp_http_response(
            reqwest::StatusCode::OK,
            Some("text/event-stream; charset=utf-8"),
            sse,
            Some(&id),
        )
        .expect("sse response must decode");
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0]["method"], "notifications/progress");
        assert_eq!(decoded[1]["id"], 42);
        assert_eq!(decoded[1]["result"], serde_json::json!({ "tools": [] }));

        // Non-2xx with a valid JSON-RPC error envelope is preserved instead of wrapped.
        let rpc_err_body =
            r#"{"jsonrpc":"2.0","id":42,"error":{"code":-32001,"message":"unauthorized"}}"#;
        let err_env = decode_mcp_http_response(
            reqwest::StatusCode::UNAUTHORIZED,
            Some("application/json"),
            rpc_err_body,
            Some(&id),
        )
        .expect("json-rpc error envelope should pass through");
        assert_eq!(err_env.len(), 1);
        assert_eq!(err_env[0]["error"]["code"], -32001);

        // Non-2xx without a JSON-RPC error envelope returns an error with truncated preview.
        let huge_html = "x".repeat(4096);
        let err_msg = decode_mcp_http_response(
            reqwest::StatusCode::BAD_GATEWAY,
            Some("text/html"),
            &huge_html,
            Some(&id),
        )
        .expect_err("non-2xx HTML should produce HTTP error");
        assert!(err_msg.contains("502"));
        assert!(err_msg.ends_with('…'));
        assert!(
            err_msg.chars().count() <= MAX_HTTP_ERROR_PREVIEW_CHARS + 64,
            "error message must truncate long body previews, got {} chars",
            err_msg.chars().count()
        );
    }

    #[tokio::test]
    async fn process_mcp_http_response_decodes_sse_and_bounds_streaming_reads() {
        use axum::body::Body;
        use axum::http::{StatusCode, header};
        use axum::response::IntoResponse;
        use axum::routing::post;

        let streamed_bytes = Arc::new(AtomicUsize::new(0));
        let streamed_bytes_handler = Arc::clone(&streamed_bytes);

        let router = axum::Router::new()
            .route(
                "/sse",
                post(|| async {
                    let body = concat!(
                        "event: message\n",
                        "data: {\"jsonrpc\":\"2.0\",\"id\":7,\n",
                        "data: \"result\":{\"ok\":true}}\n\n"
                    );
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        body,
                    )
                        .into_response()
                }),
            )
            .route(
                "/cl-too-large",
                post(|| async {
                    let limit = 1024_usize;
                    (
                        StatusCode::OK,
                        [
                            (header::CONTENT_TYPE, "application/json".to_string()),
                            (header::CONTENT_LENGTH, (limit + 100).to_string()),
                        ],
                        vec![b'a'; limit + 100],
                    )
                        .into_response()
                }),
            )
            .route(
                "/stream-too-large",
                post(move || {
                    let counter = Arc::clone(&streamed_bytes_handler);
                    async move {
                        let chunk = vec![b'b'; 256 * 1024];
                        let stream = futures_util::stream::unfold(0_usize, move |sent| {
                            let counter = Arc::clone(&counter);
                            let chunk = chunk.clone();
                            async move {
                                // Up to 64 MiB if not aborted by the bounded reader.
                                if sent >= 256 {
                                    return None;
                                }
                                counter.fetch_add(chunk.len(), Ordering::SeqCst);
                                Some((Ok::<_, std::io::Error>(chunk), sent + 1))
                            }
                        });
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "text/event-stream")],
                            Body::from_stream(stream),
                        )
                            .into_response()
                    }
                }),
            );

        let (base, server) = spawn_mock_mcp_server(router).await;
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let req_id = serde_json::json!(7);

        let sse_resp = client.post(format!("{base}/sse")).send().await.unwrap();
        let sse_msgs =
            process_mcp_http_response(sse_resp, Some(&req_id), MAX_MCP_HTTP_RESPONSE_BYTES).await;
        assert_eq!(sse_msgs.len(), 1);
        assert_eq!(sse_msgs[0]["id"], 7);
        assert_eq!(sse_msgs[0]["result"]["ok"], true);

        let cl_resp = client
            .post(format!("{base}/cl-too-large"))
            .send()
            .await
            .unwrap();
        let cl_msgs = process_mcp_http_response(cl_resp, Some(&req_id), 1024).await;
        assert_eq!(cl_msgs.len(), 1);
        assert_eq!(cl_msgs[0]["error"]["code"], -32000);
        assert!(
            cl_msgs[0]["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains("1024-byte limit")
        );

        let stream_resp = client
            .post(format!("{base}/stream-too-large"))
            .send()
            .await
            .unwrap();
        let stream_msgs = process_mcp_http_response(stream_resp, Some(&req_id), 32 * 1024).await;
        assert_eq!(stream_msgs.len(), 1);
        assert_eq!(stream_msgs[0]["error"]["code"], -32000);
        assert!(
            stream_msgs[0]["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains("32768-byte limit")
        );
        let produced = streamed_bytes.load(Ordering::SeqCst);
        assert!(
            produced < 16 * 1024 * 1024,
            "streaming read must stop early once cap is exceeded without draining 64 MiB, produced={produced}"
        );

        server.abort();
    }

    #[test]
    fn sse_event_stream_buffer_decodes_split_utf8_crlf_and_multiline_data() {
        let mut decoder = SseEventStreamBuffer::new(MAX_MCP_HTTP_RESPONSE_BYTES);

        // 1. Multi-byte UTF-8 (3-byte CJK + 4-byte emoji) split mid-codepoint across chunks.
        let utf8_frame =
            "data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/vibex/event\",\"params\":{\"text\":\"你好🚀世界\"}}\n\n"
                .as_bytes();
        let cjk_offset = utf8_frame
            .windows("你好".len())
            .position(|w| w == "你好".as_bytes())
            .expect("utf8 bytes present");
        let split1 = cjk_offset + 1; // inside first CJK char
        let split2 = cjk_offset + "你好".len() + 2; // inside 4-byte emoji

        assert!(decoder.push_chunk(&utf8_frame[..split1]).is_empty());
        assert!(decoder.push_chunk(&utf8_frame[split1..split2]).is_empty());
        let events = decoder.push_chunk(&utf8_frame[split2..]);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["params"]["text"], "你好🚀世界");
        assert_eq!(decoder.buffered_len(), 0);

        // 2. CRLF boundaries, comment lines, non-data fields, and multi-line data joining,
        // delivered 1 byte at a time so even \r\n\r\n splits across chunks.
        let crlf_multiline = concat!(
            ": keep-alive\r\n",
            "\r\n",
            "event: message\r\n",
            "id: 99\r\n",
            "data: {\"jsonrpc\":\"2.0\",\r\n",
            "data:  \"method\":\"notifications/vibex/event\",\r\n",
            "data:\"params\":{\"ok\":true}}\r\n",
            "\r\n",
            "data: [DONE]\r\n",
            "\r\n"
        );
        let mut collected = Vec::new();
        for byte in crlf_multiline.as_bytes() {
            collected.extend(decoder.push_chunk(std::slice::from_ref(byte)));
        }
        assert_eq!(collected.len(), 1);
        assert_eq!(collected[0]["method"], "notifications/vibex/event");
        assert_eq!(collected[0]["params"]["ok"], true);
        assert_eq!(decoder.buffered_len(), 0);
    }

    #[test]
    fn sse_event_stream_buffer_caps_memory_and_recovers_after_oversized_frame() {
        let cap = 64;
        let mut decoder = SseEventStreamBuffer::new(cap);

        // Feed oversized frame across multiple chunks without a delimiter.
        for _ in 0..8 {
            let chunk = vec![b'x'; 30];
            assert!(decoder.push_chunk(&chunk).is_empty());
            assert!(
                decoder.buffered_len() <= cap,
                "buffered len {} exceeded cap {}",
                decoder.buffered_len(),
                cap
            );
        }

        // Split the closing CRLF delimiter of the oversized frame across chunks,
        // then immediately send a valid event.
        assert!(decoder.push_chunk(b"\r\n\r").is_empty());
        assert!(decoder.buffered_len() <= cap);
        let valid_after = b"\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"recovered\"}\r\n\r\n";
        let events = decoder.push_chunk(valid_after);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["method"], "recovered");
        assert_eq!(decoder.buffered_len(), 0);

        // Also test a single oversized chunk containing garbage + LF delimiter + valid event.
        let mut combined = vec![b'y'; cap * 3];
        combined.extend_from_slice(b"\n\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"after_lf\"}\n\n");
        let events = decoder.push_chunk(&combined);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["method"], "after_lf");
        assert!(decoder.buffered_len() <= cap);
    }

    #[tokio::test]
    async fn read_bounded_stdio_line_drains_oversized_lines_and_preserves_subsequent_frames() {
        let cap = 64;
        let frame1 = br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let frame2 = br#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
        let mut raw = Vec::new();
        raw.extend_from_slice(frame1);
        raw.push(b'\n');
        // 256 KiB oversized line without newlines until the terminator.
        raw.extend(std::iter::repeat_n(b'x', 256 * 1024));
        raw.push(b'\n');
        // Valid CRLF-delimited frame immediately following oversized line.
        raw.extend_from_slice(frame2);
        raw.extend_from_slice(b"\r\n");
        // Blank line.
        raw.push(b'\n');
        // Oversized line terminated by EOF without '\n'.
        raw.extend(std::iter::repeat_n(b'z', 1024));

        // Use a small 16-byte BufReader to force many fill_buf chunks and split CRLF.
        let mut reader = BufReader::with_capacity(16, &raw[..]);
        let mut buf = Vec::new();

        assert_eq!(
            read_bounded_stdio_line(&mut reader, &mut buf, cap)
                .await
                .unwrap(),
            BoundedStdioLine::Line
        );
        assert_eq!(buf, frame1);

        assert_eq!(
            read_bounded_stdio_line(&mut reader, &mut buf, cap)
                .await
                .unwrap(),
            BoundedStdioLine::Oversized
        );
        assert!(buf.is_empty());
        assert!(
            buf.capacity() <= cap * 2,
            "oversized line must be drained without growing buffer past bound, capacity={}",
            buf.capacity()
        );

        assert_eq!(
            read_bounded_stdio_line(&mut reader, &mut buf, cap)
                .await
                .unwrap(),
            BoundedStdioLine::Line
        );
        assert_eq!(buf, frame2);

        assert_eq!(
            read_bounded_stdio_line(&mut reader, &mut buf, cap)
                .await
                .unwrap(),
            BoundedStdioLine::Line
        );
        assert!(buf.is_empty());

        assert_eq!(
            read_bounded_stdio_line(&mut reader, &mut buf, cap)
                .await
                .unwrap(),
            BoundedStdioLine::Oversized
        );
        assert!(buf.is_empty());

        assert_eq!(
            read_bounded_stdio_line(&mut reader, &mut buf, cap)
                .await
                .unwrap(),
            BoundedStdioLine::Eof
        );

        // Trailing valid line at EOF without '\n'.
        let trailing = br#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#;
        let mut trailing_reader = BufReader::with_capacity(8, &trailing[..]);
        assert_eq!(
            read_bounded_stdio_line(&mut trailing_reader, &mut buf, cap)
                .await
                .unwrap(),
            BoundedStdioLine::Line
        );
        assert_eq!(buf, trailing);
        assert_eq!(
            read_bounded_stdio_line(&mut trailing_reader, &mut buf, cap)
                .await
                .unwrap(),
            BoundedStdioLine::Eof
        );
    }

    #[tokio::test]
    async fn mcp_http_bridge_disables_redirects_bounds_stdin_and_keeps_sse_alive() {
        use axum::body::Body;
        use axum::http::{StatusCode, header};
        use axum::response::IntoResponse;
        use axum::routing::post;

        // 1. Verify bridge HTTP client refuses redirects (protecting bearer token) on both POST & SSE GET.
        let leak_hits = Arc::new(AtomicUsize::new(0));
        let leak_hits_handler = Arc::clone(&leak_hits);
        let redirect_router = axum::Router::new()
            .route(
                "/operator/mcp",
                post(|| async {
                    (
                        StatusCode::TEMPORARY_REDIRECT,
                        [(header::LOCATION, "/leak")],
                    )
                        .into_response()
                })
                .get(|| async {
                    (StatusCode::FOUND, [(header::LOCATION, "/leak")]).into_response()
                }),
            )
            .route(
                "/leak",
                post({
                    let hits = Arc::clone(&leak_hits_handler);
                    move || async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        StatusCode::OK
                    }
                })
                .get({
                    let hits = Arc::clone(&leak_hits_handler);
                    move || async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        StatusCode::OK
                    }
                }),
            );
        let (redirect_base, redirect_server) = spawn_mock_mcp_server(redirect_router).await;

        let client = build_mcp_http_bridge_client().expect("bridge client builds");
        let resp = client
            .post(format!("{redirect_base}/operator/mcp"))
            .bearer_auth("top-secret-token")
            .send()
            .await
            .expect("no-redirect POST should return 307 response directly");
        assert_eq!(resp.status(), reqwest::StatusCode::TEMPORARY_REDIRECT);
        assert_eq!(
            leak_hits.load(Ordering::SeqCst),
            0,
            "bridge HTTP client must never follow redirects"
        );

        let redirect_input = b"{\"jsonrpc\":\"2.0\",\"id\":10,\"method\":\"ping\"}\n";
        let (redirect_out_w, mut redirect_out_r) = tokio::io::duplex(16 * 1024);
        run_mcp_stdio_http_bridge_with_io(
            &redirect_base,
            "top-secret-token",
            BufReader::new(&redirect_input[..]),
            redirect_out_w,
            1024,
            Duration::from_secs(5),
        )
        .await
        .expect("bridge loop completes on EOF");
        let mut redirect_out = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut redirect_out_r, &mut redirect_out)
            .await
            .unwrap();
        // Wait briefly so any background SSE task attempt settles.
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            leak_hits.load(Ordering::SeqCst),
            0,
            "neither bridge POST nor SSE GET may follow redirects"
        );
        let redirect_lines: Vec<serde_json::Value> = String::from_utf8(redirect_out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(redirect_lines.len(), 1);
        assert_eq!(redirect_lines[0]["id"], 10);
        assert_eq!(redirect_lines[0]["error"]["code"], -32000);
        redirect_server.abort();

        // 2. Verify oversized & invalid UTF-8 lines emit JSON-RPC errors and subsequent valid frames
        // still succeed, while POST timeout does not cut off a long-lived SSE stream.
        let live_router = axum::Router::new().route(
            "/operator/mcp",
            post(|axum::Json(body): axum::Json<serde_json::Value>| async move {
                let method = body
                    .get("method")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                let id = body.get("id").cloned().unwrap_or(serde_json::Value::Null);
                if method == "slow" {
                    tokio::time::sleep(Duration::from_millis(600)).await;
                }
                axum::Json(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "method": method }
                }))
            })
            .get(|| async {
                let stream = futures_util::stream::once(async {
                    tokio::time::sleep(Duration::from_millis(350)).await;
                    Ok::<_, std::io::Error>(
                        b"data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/vibex/event\",\"params\":{\"live\":true}}\n\n"
                            .to_vec(),
                    )
                });
                (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/event-stream")],
                    Body::from_stream(stream),
                )
                    .into_response()
            }),
        );
        let (live_base, live_server) = spawn_mock_mcp_server(live_router).await;

        let (mut stdin_w, stdin_r) = tokio::io::duplex(16 * 1024);
        let (stdout_w, stdout_r) = tokio::io::duplex(16 * 1024);

        let bridge_handle = tokio::spawn(async move {
            run_mcp_stdio_http_bridge_with_io(
                &live_base,
                "test-token",
                BufReader::with_capacity(32, stdin_r),
                stdout_w,
                128,
                Duration::from_millis(200),
            )
            .await
        });

        // Oversized request (> 128 bytes) -> -32600 error, drained cleanly.
        let mut oversized = vec![b'a'; 512];
        oversized.push(b'\n');
        stdin_w.write_all(&oversized).await.unwrap();
        // Invalid UTF-8 line -> -32700 parse error.
        stdin_w.write_all(b"\xff\xfe\n").await.unwrap();
        // Slow POST exceeds 200ms per-POST timeout -> -32000 error.
        stdin_w
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"slow\"}\n")
            .await
            .unwrap();
        // Wait past 350ms so SSE GET delivers its event (> 200ms post_timeout!).
        tokio::time::sleep(Duration::from_millis(450)).await;
        // Valid ping request still succeeds after oversized + invalid UTF-8 + slow timeout.
        stdin_w
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n")
            .await
            .unwrap();
        drop(stdin_w);

        bridge_handle
            .await
            .expect("bridge task join")
            .expect("bridge exits cleanly on EOF");

        let mut raw_out = Vec::new();
        let mut out_reader = stdout_r;
        tokio::io::AsyncReadExt::read_to_end(&mut out_reader, &mut raw_out)
            .await
            .unwrap();
        let frames: Vec<serde_json::Value> = String::from_utf8(raw_out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();

        assert!(
            frames.iter().any(|f| f["error"]["code"] == -32600
                && f["error"]["message"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("128-byte limit")),
            "expected -32600 oversized line error in {frames:?}"
        );
        assert!(
            frames.iter().any(|f| f["error"]["code"] == -32700),
            "expected -32700 invalid UTF-8 parse error in {frames:?}"
        );
        assert!(
            frames
                .iter()
                .any(|f| f["id"] == 1 && f["error"]["code"] == -32000),
            "expected -32000 per-POST timeout error for id=1 in {frames:?}"
        );
        assert!(
            frames
                .iter()
                .any(|f| f["method"] == "notifications/vibex/event" && f["params"]["live"] == true),
            "expected live SSE event past post_timeout in {frames:?}"
        );
        assert!(
            frames
                .iter()
                .any(|f| f["id"] == 2 && f["result"]["method"] == "ping"),
            "expected valid ping response for id=2 in {frames:?}"
        );

        live_server.abort();
    }

    #[test]
    fn mcp_session_registry_enforces_lru_capacity_and_preserves_active_sessions() {
        assert_eq!(MAX_MCP_SESSIONS, 1024);
        let registry = McpSessionRegistry::with_capacity(3);
        let principal_a = OperatorPrincipalId::new();
        let principal_b = OperatorPrincipalId::new();

        let s1 = registry.create_session(principal_a.clone());
        let s2 = registry.create_session(principal_a.clone());
        let s3 = registry.create_session(principal_a.clone());

        // Touch s1 with its owner so s2 becomes the least-recently-used entry.
        assert!(registry.verify_session(&s1, &principal_a));
        // A mismatched principal must not refresh s2's recency.
        assert!(!registry.verify_session(&s2, &principal_b));

        // Creating a 4th session evicts LRU s2 while keeping active s1, s3, and new s4.
        let s4 = registry.create_session(principal_b.clone());
        assert!(!registry.verify_session(&s2, &principal_a));
        assert!(registry.verify_session(&s1, &principal_a));
        assert!(registry.verify_session(&s3, &principal_a));
        assert!(registry.verify_session(&s4, &principal_b));
        assert_eq!(registry.sessions.lock().unwrap().entries.len(), 3);
    }
}
