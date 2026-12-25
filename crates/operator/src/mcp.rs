//! MCP (Model Context Protocol) JSON-RPC 2.0 handler + stdio client bridge.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use vibex_core::{OperatorEvent, OperatorPrincipal, OperatorPrincipalId, VibexError, VibexResult};

use crate::service::{OperatorCallSurface, OperatorService};

pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
const MAX_MCP_HTTP_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_HTTP_ERROR_PREVIEW_CHARS: usize = 512;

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

/// Tracks Streamable HTTP `Mcp-Session-Id` bindings to authenticated principals.
#[derive(Debug, Default)]
pub struct McpSessionRegistry {
    sessions: Mutex<HashMap<String, OperatorPrincipalId>>,
}

impl McpSessionRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create_session(&self, principal_id: OperatorPrincipalId) -> String {
        let session_id = format!("mcpsess_{}", uuid::Uuid::new_v4().simple());
        let mut guard = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.insert(session_id.clone(), principal_id);
        session_id
    }

    pub fn verify_session(&self, mcp_session_id: &str, principal_id: &OperatorPrincipalId) -> bool {
        let guard = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.get(mcp_session_id) == Some(principal_id)
    }

    pub fn remove_session(&self, mcp_session_id: &str) -> bool {
        let mut guard = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.remove(mcp_session_id).is_some()
    }

    pub fn revoke_principal_sessions(&self, principal_id: &OperatorPrincipalId) {
        let mut guard = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.retain(|_, owner| owner != principal_id);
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

/// Runs an in-process MCP stdio server loop (used in tests or embedded hosts).
pub async fn run_mcp_stdio_in_process(
    service: Arc<OperatorService>,
    bearer_token: String,
) -> VibexResult<()> {
    let stdin = BufReader::new(tokio::io::stdin());
    let mut lines = stdin.lines();
    let stdout = Arc::new(tokio::sync::Mutex::new(tokio::io::stdout()));

    while let Some(line) = lines.next_line().await.map_err(|err| {
        VibexError::process(
            "operator_stdio_read_failed",
            format!("stdin read failed: {err}"),
        )
    })? {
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
    let mcp_url = format!("{}/operator/mcp", endpoint_base.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .map_err(|err| {
            VibexError::process(
                "operator_http_client_failed",
                format!("failed to build HTTP client: {err}"),
            )
        })?;

    let stdout = Arc::new(tokio::sync::Mutex::new(tokio::io::stdout()));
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
        let mut buffer = String::new();
        while let Some(Ok(chunk)) = stream.next().await {
            let Ok(text) = std::str::from_utf8(&chunk) else {
                continue;
            };
            buffer.push_str(text);
            while let Some(idx) = buffer.find("\n\n") {
                let block = buffer[..idx].to_string();
                buffer.drain(..idx + 2);
                for line in block.lines() {
                    if let Some(data) = line.strip_prefix("data:") {
                        let payload = data.trim();
                        if !payload.is_empty()
                            && serde_json::from_str::<serde_json::Value>(payload).is_ok()
                        {
                            let mut out = sse_stdout.lock().await;
                            let _ = out.write_all(payload.as_bytes()).await;
                            let _ = out.write_all(b"\n").await;
                            let _ = out.flush().await;
                        }
                    }
                }
            }
        }
    });

    let stdin = BufReader::new(tokio::io::stdin());
    let mut lines = stdin.lines();

    while let Some(line) = lines.next_line().await.map_err(|err| {
        VibexError::process(
            "operator_stdio_read_failed",
            format!("stdin read failed: {err}"),
        )
    })? {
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
                if let Some(hdr) = resp
                    .headers()
                    .get("mcp-session-id")
                    .and_then(|v| v.to_str().ok())
                {
                    *mcp_session_id.lock().unwrap_or_else(|p| p.into_inner()) =
                        Some(hdr.to_string());
                }
                let outbound =
                    process_mcp_http_response(resp, parsed.get("id"), MAX_MCP_HTTP_RESPONSE_BYTES)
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

    sse_task.abort();
    Ok(())
}

async fn write_json_line<T: Serialize>(
    stdout: &Arc<tokio::sync::Mutex<tokio::io::Stdout>>,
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
}
