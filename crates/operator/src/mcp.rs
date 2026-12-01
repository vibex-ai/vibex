//! MCP (Model Context Protocol) JSON-RPC 2.0 handler + stdio client bridge.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use vibex_core::{OperatorEvent, OperatorPrincipal, OperatorPrincipalId, VibexError, VibexResult};

use crate::service::{OperatorCallSurface, OperatorService};

pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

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
            let args = req
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));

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
                if resp.status().as_u16() == 202 {
                    continue;
                }
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                if let Ok(json_val) = serde_json::from_str::<serde_json::Value>(&text)
                    && json_val.get("jsonrpc").is_some()
                {
                    write_json_line(&stdout, &json_val).await?;
                    continue;
                }
                if let Some(id) = parsed.get("id").cloned() {
                    let rpc_err = JsonRpcResponse::err(
                        id,
                        -32000,
                        format!("operator endpoint returned HTTP {status}: {text}"),
                        None,
                    );
                    write_json_line(&stdout, &rpc_err).await?;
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
