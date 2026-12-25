//! Host-side MCP Apps (SEP-1865) proxy bridge, HTTP transport, engagement
//! gating, rate limiting, and explicit `PermissionRequest` approval workflow.
//!
//! All privileged actions initiated by an MCP App view (`tools/call`,
//! `ui/message`, `ui/open-link`, `ui/update-model-context`) MUST traverse
//! [`McpAppBridgeService::proxy_bridge`] on the authoritative desktop runtime.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;
use url::Url;
use vibex_agent::{
    AgentManager, McpAppClient, McpAppTransport, McpToolCatalog, validate_ui_resource_uri,
};
use vibex_core::{
    AgentAuthContextId, McpAppBridgeMethod, McpAppBridgeRequest, McpAppBridgeResponse,
    PermissionActionDetail, PermissionRequest, PermissionRequestStatus, PermissionResponseKind,
    PermissionRiskCategory, RequestId, SendAgentMessageRequest, SessionRuntimeSelection,
    UiSurfaceId, UiSurfaceMode, UserMessageDelivery, VibexError, VibexResult, VibexSessionId,
    unix_timestamp_ms,
};
use vibex_db::{PermissionRepository, SessionRepository};

use crate::ui_sandbox::{
    build_sandboxed_mcp_app_document, capture_html_snapshot_png, is_private_or_loopback_host,
};

const DEFAULT_APPROVAL_TTL_MS: i64 = 120_000;
const DEFAULT_APPROVAL_POLL_MS: u64 = 150;
const DEFAULT_RATE_LIMIT_MAX: usize = 20;
const DEFAULT_RATE_LIMIT_WINDOW_SECS: u64 = 60;
const MAX_UI_MESSAGE_BYTES: usize = 8 * 1024;
const MAX_MODEL_CONTEXT_BYTES: usize = 4 * 1024;
const HTTP_MCP_TIMEOUT_SECS: u64 = 25;
const MAX_MCP_HTTP_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

/// Type-erased wrapper allowing `McpAppClient` to hold any `Arc<dyn McpAppTransport>`.
pub struct DynMcpTransport(pub Arc<dyn McpAppTransport>);

#[async_trait]
impl McpAppTransport for DynMcpTransport {
    async fn request(&self, method: &str, params: Value) -> VibexResult<Value> {
        self.0.request(method, params).await
    }

    async fn notify(&self, method: &str, params: Value) -> VibexResult<()> {
        self.0.notify(method, params).await
    }
}

static SHARED_HTTP_MCP_CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();

fn shared_http_mcp_client() -> VibexResult<&'static reqwest::Client> {
    SHARED_HTTP_MCP_CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(HTTP_MCP_TIMEOUT_SECS))
                .build()
                .map_err(|err| err.to_string())
        })
        .as_ref()
        .map_err(|err| {
            VibexError::process(
                "mcp_app_http_client_init_failed",
                format!("failed to build MCP HTTP client: {err}"),
            )
        })
}

/// JSON-RPC 2.0 Streamable HTTP transport for MCP servers that expose an HTTP
/// endpoint (`POST` with `application/json` or single-event `text/event-stream`).
pub struct HttpMcpAppTransport {
    client: reqwest::Client,
    endpoint: Url,
    headers: BTreeMap<String, String>,
    next_id: AtomicU64,
}

impl HttpMcpAppTransport {
    pub fn new(endpoint: &str, headers: BTreeMap<String, String>) -> VibexResult<Self> {
        let parsed = Url::parse(endpoint.trim()).map_err(|err| {
            VibexError::validation(
                "mcp_app_invalid_endpoint",
                format!("invalid MCP HTTP endpoint `{endpoint}`: {err}"),
            )
        })?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(VibexError::validation(
                "mcp_app_invalid_endpoint_scheme",
                "MCP HTTP endpoint must use http:// or https://",
            ));
        }
        let client = shared_http_mcp_client()?.clone();
        Ok(Self {
            client,
            endpoint: parsed,
            headers,
            next_id: AtomicU64::new(1),
        })
    }

    async fn read_bounded_response_text(
        mut resp: reqwest::Response,
        max_bytes: usize,
    ) -> VibexResult<String> {
        if let Some(content_length) = resp.content_length()
            && content_length > max_bytes as u64
        {
            return Err(VibexError::process(
                "mcp_app_http_response_too_large",
                format!(
                    "MCP HTTP response Content-Length ({content_length} bytes) exceeds {max_bytes}-byte limit"
                ),
            ));
        }
        let initial_capacity = resp
            .content_length()
            .and_then(|len| usize::try_from(len).ok())
            .map(|len| len.min(max_bytes).min(64 * 1024))
            .unwrap_or(0);
        let mut bytes = Vec::with_capacity(initial_capacity);
        while let Some(chunk) = resp.chunk().await.map_err(|err| {
            VibexError::process(
                "mcp_app_http_read_failed",
                format!("failed to read MCP HTTP response body: {err}"),
            )
        })? {
            if bytes.len().saturating_add(chunk.len()) > max_bytes {
                return Err(VibexError::process(
                    "mcp_app_http_response_too_large",
                    format!("MCP HTTP response body exceeds {max_bytes}-byte limit"),
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        String::from_utf8(bytes).map_err(|err| {
            VibexError::process(
                "mcp_app_http_read_failed",
                format!("MCP HTTP response body is not valid UTF-8: {err}"),
            )
        })
    }

    fn decode_json_rpc_body(body: &str, expected_id: u64) -> VibexResult<Value> {
        let trimmed = body.trim();
        if trimmed.is_empty() {
            return Err(VibexError::process(
                "mcp_app_http_empty_body",
                "MCP HTTP server returned an empty response body",
            ));
        }
        if let Ok(msg) = serde_json::from_str::<Value>(trimmed) {
            return extract_json_rpc_result(msg, Some(expected_id));
        }
        // Streamable HTTP SSE fallback: parse `data:` lines per event block
        // (joining multi-line `data:` lines with `\n`, with per-line fallback).
        let mut last_result = None;
        let mut event_data: Vec<&str> = Vec::new();

        let mut flush_event = |lines: &mut Vec<&str>| -> Option<VibexResult<Value>> {
            if lines.is_empty() {
                return None;
            }
            let joined = lines.join("\n");
            let joined_trimmed = joined.trim();
            if !joined_trimmed.is_empty() && joined_trimmed != "[DONE]" {
                if let Ok(msg) = serde_json::from_str::<Value>(joined_trimmed) {
                    if msg.get("id").and_then(Value::as_u64) == Some(expected_id) {
                        lines.clear();
                        return Some(extract_json_rpc_result(msg, Some(expected_id)));
                    }
                    last_result = Some(msg);
                    lines.clear();
                    return None;
                }
                if lines.len() > 1 {
                    for raw in lines.iter() {
                        let data = raw.trim();
                        if data.is_empty() || data == "[DONE]" {
                            continue;
                        }
                        if let Ok(msg) = serde_json::from_str::<Value>(data) {
                            if msg.get("id").and_then(Value::as_u64) == Some(expected_id) {
                                lines.clear();
                                return Some(extract_json_rpc_result(msg, Some(expected_id)));
                            }
                            last_result = Some(msg);
                        }
                    }
                }
            }
            lines.clear();
            None
        };

        for line in body.lines() {
            if line.trim().is_empty() {
                if let Some(res) = flush_event(&mut event_data) {
                    return res;
                }
                continue;
            }
            let Some(rest) = line.strip_prefix("data:") else {
                continue;
            };
            let payload = rest.strip_prefix(' ').unwrap_or(rest);
            event_data.push(payload);
        }
        if let Some(res) = flush_event(&mut event_data) {
            return res;
        }
        if let Some(msg) = last_result {
            return extract_json_rpc_result(msg, None);
        }
        Err(VibexError::process(
            "mcp_app_http_decode_failed",
            "failed to decode MCP JSON-RPC HTTP response",
        ))
    }
}

fn extract_json_rpc_result(msg: Value, expected_id: Option<u64>) -> VibexResult<Value> {
    if let Some(expected) = expected_id
        && let Some(actual) = msg.get("id").and_then(Value::as_u64)
        && actual != expected
    {
        return Err(VibexError::process(
            "mcp_app_rpc_id_mismatch",
            format!("MCP JSON-RPC id mismatch: expected {expected}, got {actual}"),
        ));
    }
    if let Some(err) = msg.get("error") {
        let message = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("MCP server returned an error");
        return Err(VibexError::process("mcp_app_rpc_error", message));
    }
    Ok(msg.get("result").cloned().unwrap_or(Value::Null))
}

#[async_trait]
impl McpAppTransport for HttpMcpAppTransport {
    async fn request(&self, method: &str, params: Value) -> VibexResult<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        let mut req = self
            .client
            .post(self.endpoint.clone())
            .header("Accept", "application/json, text/event-stream")
            .json(&payload);
        for (key, value) in &self.headers {
            req = req.header(key, value);
        }
        let resp = req.send().await.map_err(|err| {
            VibexError::process(
                "mcp_app_http_request_failed",
                format!("MCP HTTP request `{method}` failed: {err}"),
            )
        })?;
        let status = resp.status();
        if !status.is_success() {
            return Err(VibexError::process(
                "mcp_app_http_status_error",
                format!("MCP HTTP server returned status {status}"),
            ));
        }
        let body = Self::read_bounded_response_text(resp, MAX_MCP_HTTP_RESPONSE_BYTES).await?;
        Self::decode_json_rpc_body(&body, id)
    }

    async fn notify(&self, method: &str, params: Value) -> VibexResult<()> {
        let payload = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        });
        let mut req = self
            .client
            .post(self.endpoint.clone())
            .header("Accept", "application/json, text/event-stream")
            .json(&payload);
        for (key, value) in &self.headers {
            req = req.header(key, value);
        }
        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                if !status.is_success() {
                    tracing::debug!(
                        target: "vibex_desktop_runtime::mcp_app_bridge",
                        endpoint = %self.endpoint,
                        method,
                        status = %status,
                        "MCP HTTP notification returned non-success status"
                    );
                }
                drop(resp);
            }
            Err(err) => {
                tracing::debug!(
                    target: "vibex_desktop_runtime::mcp_app_bridge",
                    endpoint = %self.endpoint,
                    method,
                    error = %err,
                    "MCP HTTP notification request failed"
                );
            }
        }
        Ok(())
    }
}

/// Configuration knobs for [`McpAppBridgeService`].
#[derive(Debug, Clone)]
pub struct McpAppBridgeConfig {
    pub approval_ttl_ms: i64,
    pub approval_poll_ms: u64,
    pub rate_limit_max: usize,
    pub rate_limit_window: Duration,
}

impl Default for McpAppBridgeConfig {
    fn default() -> Self {
        Self {
            approval_ttl_ms: DEFAULT_APPROVAL_TTL_MS,
            approval_poll_ms: DEFAULT_APPROVAL_POLL_MS,
            rate_limit_max: DEFAULT_RATE_LIMIT_MAX,
            rate_limit_window: Duration::from_secs(DEFAULT_RATE_LIMIT_WINDOW_SECS),
        }
    }
}

/// A registered MCP server instance capable of serving MCP App resources and
/// handling proxied `tools/call` requests.
pub struct RegisteredMcpAppServer {
    pub server_id: String,
    pub server_name: String,
    pub client: Arc<McpAppClient<DynMcpTransport>>,
    pub catalog: McpToolCatalog,
}

impl RegisteredMcpAppServer {
    pub fn from_transport(
        server_id: impl Into<String>,
        server_name: impl Into<String>,
        transport: Arc<dyn McpAppTransport>,
        catalog: McpToolCatalog,
    ) -> Self {
        Self {
            server_id: server_id.into(),
            server_name: server_name.into(),
            client: Arc::new(McpAppClient::new(DynMcpTransport(transport))),
            catalog,
        }
    }
}

/// Host-side MCP Apps bridge service mounted on `DesktopRuntime`.
pub struct McpAppBridgeService {
    agent_manager: Arc<AgentManager>,
    servers: Arc<AsyncMutex<HashMap<String, RegisteredMcpAppServer>>>,
    rate_buckets: Mutex<HashMap<(String, String), VecDeque<Instant>>>,
    model_contexts: Mutex<HashMap<(String, String), String>>,
    config: McpAppBridgeConfig,
}

impl McpAppBridgeService {
    pub fn new(agent_manager: Arc<AgentManager>) -> Self {
        Self::with_config(agent_manager, McpAppBridgeConfig::default())
    }

    pub fn with_config(agent_manager: Arc<AgentManager>, config: McpAppBridgeConfig) -> Self {
        Self {
            agent_manager,
            servers: Arc::new(AsyncMutex::new(HashMap::new())),
            rate_buckets: Mutex::new(HashMap::new()),
            model_contexts: Mutex::new(HashMap::new()),
            config,
        }
    }

    /// Registers an initialized MCP App server and its discovered tool catalog.
    pub async fn register_server(&self, server: RegisteredMcpAppServer) {
        self.servers
            .lock()
            .await
            .insert(server.server_id.clone(), server);
    }

    /// Removes a previously registered MCP App server.
    pub async fn unregister_server(&self, server_id: &str) {
        self.servers.lock().await.remove(server_id);
    }

    /// Returns the latest bounded `ui/update-model-context` text reported by an
    /// MCP App surface, if any.
    pub fn model_context_for_surface(
        &self,
        session_id: &VibexSessionId,
        surface_id: &UiSurfaceId,
    ) -> Option<String> {
        self.model_contexts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&(
                session_id.as_str().to_string(),
                surface_id.as_str().to_string(),
            ))
            .cloned()
    }

    /// Fetches a `ui://` resource from a registered MCP server, wraps it in a
    /// server-validated CSP sandbox document with initial tool input/result,
    /// optionally captures a headless PNG snapshot, and persists a
    /// `UiSurfaceMode::McpApp` timeline item.
    #[allow(clippy::too_many_arguments)]
    pub async fn ingest_mcp_tool_ui_resource(
        &self,
        session_id: &VibexSessionId,
        server_id: &str,
        tool_name: &str,
        title: &str,
        subtitle: Option<&str>,
        resource_uri: &str,
        initial_tool_input: Option<&Value>,
        initial_tool_result: Option<&Value>,
        fallback_markdown: &str,
        preferred_height_px: Option<u32>,
        scratch_root: Option<&Path>,
    ) -> VibexResult<UiSurfaceId> {
        validate_ui_resource_uri(resource_uri)?;
        let (server_name, client) = {
            let guard = self.servers.lock().await;
            let entry = guard.get(server_id).ok_or_else(|| {
                VibexError::validation(
                    "mcp_app_server_not_registered",
                    format!("MCP server `{server_id}` is not registered for MCP Apps"),
                )
            })?;
            (entry.server_name.clone(), entry.client.clone())
        };

        let resource = client.read_ui_resource(resource_uri).await?;
        let origin_label = format!("MCP · {server_name}");
        let surface_id = UiSurfaceId::new();
        let sandboxed_html = build_sandboxed_mcp_app_document(
            title,
            &resource.html,
            surface_id.as_str(),
            1,
            None,
            resource.csp.as_ref(),
            Some(&origin_label),
            initial_tool_input,
            initial_tool_result,
        )?;

        let snapshot = if let Some(root) = scratch_root {
            capture_html_snapshot_png(
                &sandboxed_html,
                720,
                preferred_height_px.unwrap_or(480),
                root,
            )
            .await
        } else {
            None
        };

        let snapshot_arg = snapshot
            .as_ref()
            .map(|s| (s.png_bytes.as_slice(), s.width, s.height));

        let (record, _) = self.agent_manager.render_mcp_app_surface(
            session_id,
            surface_id,
            server_id,
            &server_name,
            tool_name,
            resource_uri,
            title,
            subtitle,
            &sandboxed_html,
            resource.csp,
            fallback_markdown,
            preferred_height_px,
            snapshot_arg,
        )?;
        Ok(record.id)
    }

    /// Authoritatively proxies a single MCP App bridge request (`tools/call`,
    /// `ui/message`, `ui/open-link`, `ui/update-model-context`) with engagement
    /// gating, sliding-window rate limiting, SSRF filtering, and explicit
    /// `PermissionRequest` user approvals.
    pub async fn proxy_bridge(
        &self,
        request: McpAppBridgeRequest,
    ) -> VibexResult<McpAppBridgeResponse> {
        let record = self
            .agent_manager
            .get_ui_surface_record(&request.surface_id)?
            .ok_or_else(|| {
                VibexError::validation(
                    "ui_surface_not_found",
                    format!("UI surface `{}` was not found", request.surface_id),
                )
            })?;
        if record.session_id != request.session_id {
            return Err(VibexError::validation(
                "ui_surface_session_mismatch",
                "UI surface does not belong to this session",
            ));
        }

        if record.mode != UiSurfaceMode::McpApp && request.method != McpAppBridgeMethod::UiOpenLink
        {
            return Ok(McpAppBridgeResponse::err(
                "mcp_app_surface_required",
                "this bridge method is only available to MCP App surfaces",
                false,
                None,
            ));
        }

        if !self.check_and_record_rate_limit(&request.session_id, &request.surface_id) {
            return Ok(McpAppBridgeResponse::err(
                "mcp_app_rate_limited",
                "MCP App bridge request rate limit exceeded; please wait before retrying",
                false,
                None,
            ));
        }

        let origin_label = if record.origin_label.trim().is_empty() {
            "MCP App".to_string()
        } else {
            record.origin_label.clone()
        };

        match request.method {
            McpAppBridgeMethod::ToolsCall => {
                self.handle_tools_call(&request, &record, &origin_label)
                    .await
            }
            McpAppBridgeMethod::UiMessage => self.handle_ui_message(&request, &origin_label).await,
            McpAppBridgeMethod::UiOpenLink => {
                self.handle_ui_open_link(&request, &origin_label).await
            }
            McpAppBridgeMethod::UiUpdateModelContext => self.handle_update_model_context(&request),
        }
    }

    async fn handle_tools_call(
        &self,
        request: &McpAppBridgeRequest,
        record: &vibex_db::UiSurfaceRecord,
        origin_label: &str,
    ) -> VibexResult<McpAppBridgeResponse> {
        let Some(tool_name) = request
            .params
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            return Ok(McpAppBridgeResponse::err(
                "mcp_app_invalid_tool_name",
                "tools/call requires a non-empty `name` string",
                false,
                None,
            ));
        };
        let arguments = request
            .params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        if !arguments.is_object() {
            return Ok(McpAppBridgeResponse::err(
                "mcp_app_invalid_tool_arguments",
                "tools/call `arguments` must be a JSON object",
                false,
                None,
            ));
        }

        let server_id = record
            .html_meta
            .as_ref()
            .and_then(|meta| meta.mcp_server_id.as_deref())
            .ok_or_else(|| {
                VibexError::validation(
                    "mcp_app_missing_server_id",
                    "MCP App surface is missing its owning MCP server id",
                )
            })?;

        let (server_name, client, is_read_only) = {
            let guard = self.servers.lock().await;
            let Some(server) = guard.get(server_id) else {
                return Ok(McpAppBridgeResponse::err(
                    "mcp_app_server_unavailable",
                    format!("MCP server `{server_id}` is not connected"),
                    false,
                    None,
                ));
            };
            (
                server.server_name.clone(),
                server.client.clone(),
                server
                    .catalog
                    .get(tool_name)
                    .is_some_and(|tool| tool.read_only_hint),
            )
        };

        let mut approval_id = None;
        if !is_read_only {
            if !request.user_gesture {
                return Ok(McpAppBridgeResponse::err(
                    "mcp_app_user_gesture_required",
                    "privileged MCP tool calls require a direct user interaction",
                    true,
                    None,
                ));
            }
            let args_preview = summarize_json(&arguments, 320);
            let (approved, req_id) = self
                .request_and_await_approval(
                    &request.session_id,
                    PermissionRiskCategory::CustomTool,
                    format!("{origin_label} wants to run tool `{tool_name}`"),
                    vec![
                        PermissionActionDetail {
                            label: "Origin".to_string(),
                            value: origin_label.to_string(),
                        },
                        PermissionActionDetail {
                            label: "MCP Server".to_string(),
                            value: server_name,
                        },
                        PermissionActionDetail {
                            label: "Tool".to_string(),
                            value: tool_name.to_string(),
                        },
                        PermissionActionDetail {
                            label: "Arguments".to_string(),
                            value: args_preview,
                        },
                    ],
                )
                .await?;
            if !approved {
                return Ok(McpAppBridgeResponse::err(
                    "mcp_app_permission_denied",
                    format!("user denied MCP tool `{tool_name}`"),
                    true,
                    Some(req_id),
                ));
            }
            approval_id = Some(req_id);
        }

        match client.call_tool(tool_name, arguments, None).await {
            Ok(outcome) => Ok(match approval_id {
                Some(req_id) => McpAppBridgeResponse::ok_with_approval(outcome.raw_result, req_id),
                None => McpAppBridgeResponse::ok(outcome.raw_result),
            }),
            Err(err) => Ok(McpAppBridgeResponse::err(
                err.code,
                err.message,
                approval_id.is_some(),
                approval_id,
            )),
        }
    }

    async fn handle_ui_message(
        &self,
        request: &McpAppBridgeRequest,
        origin_label: &str,
    ) -> VibexResult<McpAppBridgeResponse> {
        if !request.user_gesture {
            return Ok(McpAppBridgeResponse::err(
                "mcp_app_user_gesture_required",
                "sending a chat message from an MCP App requires a direct user interaction",
                true,
                None,
            ));
        }

        let text = extract_text_content(&request.params);
        if text.is_empty() {
            return Ok(McpAppBridgeResponse::err(
                "mcp_app_empty_message",
                "ui/message requires non-empty text content",
                false,
                None,
            ));
        }
        if text.len() > MAX_UI_MESSAGE_BYTES {
            return Ok(McpAppBridgeResponse::err(
                "mcp_app_message_too_large",
                format!("ui/message text exceeds {MAX_UI_MESSAGE_BYTES}-byte limit"),
                false,
                None,
            ));
        }

        let preview = truncate_preview(&text, 240);
        let (approved, req_id) = self
            .request_and_await_approval(
                &request.session_id,
                PermissionRiskCategory::CustomTool,
                format!("{origin_label} wants to send a message to this session"),
                vec![
                    PermissionActionDetail {
                        label: "Origin".to_string(),
                        value: origin_label.to_string(),
                    },
                    PermissionActionDetail {
                        label: "Message".to_string(),
                        value: preview,
                    },
                ],
            )
            .await?;

        if !approved {
            return Ok(McpAppBridgeResponse::err(
                "mcp_app_permission_denied",
                "user denied MCP App message submission",
                true,
                Some(req_id),
            ));
        }

        let desired_runtime = self.session_desired_runtime(&request.session_id)?;
        let send_request = SendAgentMessageRequest {
            session_id: request.session_id.clone(),
            message_idempotency_key: format!(
                "mcp_ui_msg:{}:{}",
                request.surface_id,
                unix_timestamp_ms()
            ),
            desired_runtime,
            text: text.clone(),
            attachments: Vec::new(),
            mentions: Vec::new(),
            reasoning_effort: None,
            correlation_id: None,
            delivery: UserMessageDelivery::Prompt,
            prompt_context: Some(format!(
                "[Approved MCP App message from {origin_label} (surface {})]",
                request.surface_id
            )),
            provenance: vibex_core::MessageProvenance::human_input(),
        };

        let submitted_to_coordinator = match self
            .agent_manager
            .submit_message_in_background(send_request)
        {
            Ok(()) => true,
            Err(err) if err.code == "message_submission_coordinator_unavailable" => false,
            Err(err) => {
                return Ok(McpAppBridgeResponse::err(
                    err.code,
                    err.message,
                    true,
                    Some(req_id),
                ));
            }
        };

        Ok(McpAppBridgeResponse::ok_with_approval(
            json!({
                "accepted": true,
                "queued": submitted_to_coordinator,
                "text": text,
            }),
            req_id,
        ))
    }

    async fn handle_ui_open_link(
        &self,
        request: &McpAppBridgeRequest,
        origin_label: &str,
    ) -> VibexResult<McpAppBridgeResponse> {
        if !request.user_gesture {
            return Ok(McpAppBridgeResponse::err(
                "mcp_app_user_gesture_required",
                "opening an external link from an MCP App requires a direct user interaction",
                true,
                None,
            ));
        }

        let Some(raw_url) = request
            .params
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Ok(McpAppBridgeResponse::err(
                "mcp_app_invalid_url",
                "ui/open-link requires a non-empty `url` string",
                false,
                None,
            ));
        };

        let Ok(parsed) = Url::parse(raw_url) else {
            return Ok(McpAppBridgeResponse::err(
                "mcp_app_invalid_url",
                "ui/open-link URL could not be parsed",
                false,
                None,
            ));
        };
        if !matches!(parsed.scheme(), "https" | "http") {
            return Ok(McpAppBridgeResponse::err(
                "mcp_app_disallowed_url_scheme",
                "ui/open-link only permits http:// and https:// URLs",
                false,
                None,
            ));
        }
        if is_private_or_loopback_host(&parsed) {
            return Ok(McpAppBridgeResponse::err(
                "mcp_app_ssrf_blocked",
                "ui/open-link blocks loopback, private-network, and link-local addresses",
                false,
                None,
            ));
        }

        let (approved, req_id) = self
            .request_and_await_approval(
                &request.session_id,
                PermissionRiskCategory::Network,
                format!("{origin_label} wants to open an external link"),
                vec![
                    PermissionActionDetail {
                        label: "Origin".to_string(),
                        value: origin_label.to_string(),
                    },
                    PermissionActionDetail {
                        label: "URL".to_string(),
                        value: parsed.as_str().to_string(),
                    },
                ],
            )
            .await?;

        if !approved {
            return Ok(McpAppBridgeResponse::err(
                "mcp_app_permission_denied",
                "user denied opening external link",
                true,
                Some(req_id),
            ));
        }

        Ok(McpAppBridgeResponse::ok_with_approval(
            json!({
                "approved": true,
                "url": parsed.as_str(),
            }),
            req_id,
        ))
    }

    fn handle_update_model_context(
        &self,
        request: &McpAppBridgeRequest,
    ) -> VibexResult<McpAppBridgeResponse> {
        let mut text = extract_text_content(&request.params);
        if text.is_empty() {
            return Ok(McpAppBridgeResponse::err(
                "mcp_app_empty_context",
                "ui/update-model-context requires non-empty text content",
                false,
                None,
            ));
        }
        if text.len() > MAX_MODEL_CONTEXT_BYTES {
            let mut end = MAX_MODEL_CONTEXT_BYTES;
            while end > 0 && !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
        }
        self.model_contexts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                (
                    request.session_id.as_str().to_string(),
                    request.surface_id.as_str().to_string(),
                ),
                text.clone(),
            );
        Ok(McpAppBridgeResponse::ok(json!({
            "accepted": true,
            "bytes": text.len(),
        })))
    }

    fn check_and_record_rate_limit(
        &self,
        session_id: &VibexSessionId,
        surface_id: &UiSurfaceId,
    ) -> bool {
        let now = Instant::now();
        let key = (
            session_id.as_str().to_string(),
            surface_id.as_str().to_string(),
        );
        let mut guard = self
            .rate_buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let bucket = guard.entry(key).or_default();
        while let Some(&front) = bucket.front() {
            if now.duration_since(front) >= self.config.rate_limit_window {
                bucket.pop_front();
            } else {
                break;
            }
        }
        if bucket.len() >= self.config.rate_limit_max {
            return false;
        }
        bucket.push_back(now);
        true
    }

    async fn request_and_await_approval(
        &self,
        session_id: &VibexSessionId,
        risk_category: PermissionRiskCategory,
        title: String,
        details: Vec<PermissionActionDetail>,
    ) -> VibexResult<(bool, RequestId)> {
        let workspace_id = self.session_workspace_id(session_id)?;
        let requested_at_ms = unix_timestamp_ms();
        let request = PermissionRequest {
            id: RequestId::new(),
            session_id: session_id.clone(),
            project_id: None,
            workspace_id,
            provider_request_id: None,
            risk_category,
            title,
            details,
            allowed_responses: vec![
                PermissionResponseKind::Approve,
                PermissionResponseKind::Deny,
            ],
            response_options: Vec::new(),
            status: PermissionRequestStatus::Pending,
            requested_at_ms,
            expires_at_ms: Some(requested_at_ms + self.config.approval_ttl_ms),
        };
        let req_id = request.id.clone();
        self.agent_manager
            .record_permission_request(request)
            .await?;

        let database_path = self.agent_manager.database_path().to_path_buf();
        let deadline = requested_at_ms + self.config.approval_ttl_ms;
        loop {
            tokio::time::sleep(Duration::from_millis(self.config.approval_poll_ms)).await;
            let resolved = tokio::task::spawn_blocking({
                let database_path = database_path.clone();
                let request_id = req_id.clone();
                move || {
                    let connection = vibex_db::open_database(&database_path).ok()?;
                    PermissionRepository::get_request(&connection, &request_id).ok()?
                }
            })
            .await
            .ok()
            .flatten();
            match resolved.map(|stored| stored.status) {
                Some(PermissionRequestStatus::Approved) => return Ok((true, req_id)),
                Some(PermissionRequestStatus::Denied) | Some(PermissionRequestStatus::Expired) => {
                    return Ok((false, req_id));
                }
                _ => {}
            }
            if unix_timestamp_ms() >= deadline {
                return Ok((false, req_id));
            }
        }
    }

    fn session_workspace_id(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<Option<vibex_core::WorkspaceId>> {
        let conn = vibex_db::open_database(self.agent_manager.database_path())?;
        Ok(SessionRepository::get(&conn, session_id)?.map(|s| s.workspace_id))
    }

    fn session_desired_runtime(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<SessionRuntimeSelection> {
        let conn = vibex_db::open_database(self.agent_manager.database_path())?;
        let session = SessionRepository::get(&conn, session_id)?.ok_or_else(|| {
            VibexError::validation(
                "session_not_found",
                format!("session `{session_id}` was not found"),
            )
        })?;
        Ok(SessionRuntimeSelection::agent_default(
            session.agent_id,
            AgentAuthContextId::new(),
        ))
    }
}

fn extract_text_content(params: &Value) -> String {
    if let Some(text) = params.get("text").and_then(Value::as_str) {
        return text.trim().to_string();
    }
    if let Some(items) = params.get("content").and_then(Value::as_array) {
        let mut parts = Vec::new();
        for item in items {
            if let Some(text) = item.get("text").and_then(Value::as_str) {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    parts.push(trimmed.to_string());
                }
            }
        }
        return parts.join("\n");
    }
    String::new()
}

fn summarize_json(value: &Value, max_chars: usize) -> String {
    let raw = serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string());
    truncate_preview(&raw, max_chars)
}

fn truncate_preview(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use tempfile::tempdir;
    use vibex_agent::{AgentManager, McpToolCatalog};
    use vibex_core::{
        AgentId, AgentSession, AgentSessionSafety, AgentSessionState, IntelligentUiMode,
        PermissionResolution, SessionTransport, WorkspaceMode,
    };
    use vibex_db::{SessionRepository, WorkspaceRepository};

    struct MockMcpTransport {
        calls: AtomicUsize,
    }

    #[async_trait]
    impl McpAppTransport for MockMcpTransport {
        async fn request(&self, method: &str, params: Value) -> VibexResult<Value> {
            match method {
                "tools/call" => {
                    self.calls.fetch_add(1, Ordering::SeqCst);
                    let name = params
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown");
                    Ok(json!({
                        "content": [{ "type": "text", "text": format!("executed:{name}") }]
                    }))
                }
                "resources/read" => Ok(json!({
                    "contents": [{
                        "uri": "ui://demo/panel",
                        "mimeType": "text/html;profile=mcp-app",
                        "text": "<div id=\"app\">Demo MCP App</div>",
                        "_meta": {
                            "ui": {
                                "csp": {
                                    "connectDomains": ["https://api.example.com"],
                                    "resourceDomains": ["https://cdn.example.com"]
                                }
                            }
                        }
                    }]
                })),
                _ => Ok(json!({})),
            }
        }

        async fn notify(&self, _method: &str, _params: Value) -> VibexResult<()> {
            Ok(())
        }
    }

    async fn build_bridge_fixture(
        rate_limit_max: usize,
    ) -> (
        tempfile::TempDir,
        Arc<AgentManager>,
        Arc<McpAppBridgeService>,
        Arc<MockMcpTransport>,
        VibexSessionId,
        UiSurfaceId,
    ) {
        let dir = tempdir().unwrap();
        let workspace_root = dir.path().join("workspace");
        std::fs::create_dir_all(&workspace_root).unwrap();
        let db_path = dir.path().join("vibex.sqlite");
        let manager = Arc::new(AgentManager::new(db_path.clone()).unwrap());
        manager.set_intelligent_ui_mode(IntelligentUiMode::Full);
        let mut conn = vibex_db::open_database(&db_path).unwrap();
        vibex_db::apply_migrations(&mut conn).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let now = unix_timestamp_ms();
        let session = AgentSession {
            id: VibexSessionId::new(),
            title: "MCP Apps Bridge Test".to_string(),
            project_id: project.id,
            workspace_id: workspace.id,
            workspace_root: workspace.root_path,
            workspace_mode: workspace.mode,
            agent_id: AgentId::parse("claude").unwrap(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: SessionTransport::Acp,
            terminal: None,
        };
        let session_id = session.id.clone();
        SessionRepository::insert(&conn, &session).unwrap();

        let bridge = Arc::new(McpAppBridgeService::with_config(
            manager.clone(),
            McpAppBridgeConfig {
                approval_ttl_ms: 4_000,
                approval_poll_ms: 30,
                rate_limit_max,
                rate_limit_window: Duration::from_secs(60),
            },
        ));
        let transport = Arc::new(MockMcpTransport {
            calls: AtomicUsize::new(0),
        });
        let catalog = McpToolCatalog::from_raw_tools(&[
            json!({
                "name": "query_readonly",
                "annotations": { "readOnlyHint": true },
                "_meta": {
                    "ui": {
                        "visibility": ["model", "app"],
                        "resourceUri": "ui://demo/panel"
                    }
                }
            }),
            json!({
                "name": "delete_record",
                "annotations": { "readOnlyHint": false },
                "_meta": {
                    "ui": {
                        "visibility": ["app"]
                    }
                }
            }),
        ]);
        bridge
            .register_server(RegisteredMcpAppServer::from_transport(
                "srv_pg",
                "postgres",
                transport.clone(),
                catalog,
            ))
            .await;

        let surface_id = bridge
            .ingest_mcp_tool_ui_resource(
                &session_id,
                "srv_pg",
                "query_readonly",
                "Postgres Explorer",
                None,
                "ui://demo/panel",
                Some(&json!({ "sql": "SELECT 1" })),
                Some(&json!({ "rows": [[1]] })),
                "Postgres Explorer fallback",
                Some(420),
                None,
            )
            .await
            .expect("ingest mcp app");

        (dir, manager, bridge, transport, session_id, surface_id)
    }

    async fn resolve_latest_pending_permission(
        db_path: &Path,
        session_id: &VibexSessionId,
        approve: bool,
    ) {
        let response = if approve {
            PermissionResponseKind::Approve
        } else {
            PermissionResponseKind::Deny
        };
        for _ in 0..80 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let conn = vibex_db::open_database(db_path).unwrap();
            let pending = PermissionRepository::pending_for_session(&conn, session_id).unwrap();
            if let Some(req) = pending.into_iter().next() {
                PermissionRepository::resolve(
                    &conn,
                    &PermissionResolution {
                        request_id: req.id,
                        session_id: session_id.clone(),
                        response,
                        responder_device_id: None,
                        provider_resolution_id: None,
                        note: None,
                        resolved_at_ms: unix_timestamp_ms(),
                        responder: Default::default(),
                    },
                )
                .unwrap();
                return;
            }
        }
        panic!("expected a pending PermissionRequest to be recorded");
    }

    #[tokio::test]
    async fn read_only_tool_runs_directly_while_write_tool_requires_gesture_and_approval() {
        let (_dir, manager, bridge, transport, session_id, surface_id) =
            build_bridge_fixture(20).await;

        // 1. Read-only tool runs immediately without approval or gesture.
        let readonly_resp = bridge
            .proxy_bridge(McpAppBridgeRequest {
                session_id: session_id.clone(),
                surface_id: surface_id.clone(),
                revision: 1,
                method: McpAppBridgeMethod::ToolsCall,
                params: json!({ "name": "query_readonly", "arguments": { "limit": 5 } }),
                user_gesture: false,
                actor_device_id: None,
            })
            .await
            .unwrap();
        assert!(readonly_resp.ok);
        assert!(!readonly_resp.approval_required);
        assert_eq!(transport.calls.load(Ordering::SeqCst), 1);

        // 2. Non-read-only tool WITHOUT user_gesture is rejected immediately.
        let no_gesture_resp = bridge
            .proxy_bridge(McpAppBridgeRequest {
                session_id: session_id.clone(),
                surface_id: surface_id.clone(),
                revision: 1,
                method: McpAppBridgeMethod::ToolsCall,
                params: json!({ "name": "delete_record", "arguments": { "id": 7 } }),
                user_gesture: false,
                actor_device_id: None,
            })
            .await
            .unwrap();
        assert!(!no_gesture_resp.ok);
        assert_eq!(
            no_gesture_resp.error_code.as_deref(),
            Some("mcp_app_user_gesture_required")
        );
        assert_eq!(transport.calls.load(Ordering::SeqCst), 1);

        // 3. Non-read-only tool WITH user_gesture blocks on PermissionRequest; denied -> blocked.
        let db_path = manager.database_path().to_path_buf();
        let deny_task = {
            let db_path = db_path.clone();
            let sid = session_id.clone();
            tokio::spawn(async move {
                resolve_latest_pending_permission(&db_path, &sid, false).await;
            })
        };
        let denied_resp = bridge
            .proxy_bridge(McpAppBridgeRequest {
                session_id: session_id.clone(),
                surface_id: surface_id.clone(),
                revision: 1,
                method: McpAppBridgeMethod::ToolsCall,
                params: json!({ "name": "delete_record", "arguments": { "id": 7 } }),
                user_gesture: true,
                actor_device_id: None,
            })
            .await
            .unwrap();
        deny_task.await.unwrap();
        assert!(!denied_resp.ok);
        assert!(denied_resp.approval_required);
        assert!(denied_resp.permission_request_id.is_some());
        assert_eq!(
            denied_resp.error_code.as_deref(),
            Some("mcp_app_permission_denied")
        );
        assert_eq!(transport.calls.load(Ordering::SeqCst), 1);

        // 4. Non-read-only tool WITH user_gesture and approval -> executes!
        let approve_task = {
            let db_path = db_path.clone();
            let sid = session_id.clone();
            tokio::spawn(async move {
                resolve_latest_pending_permission(&db_path, &sid, true).await;
            })
        };
        let approved_resp = bridge
            .proxy_bridge(McpAppBridgeRequest {
                session_id: session_id.clone(),
                surface_id: surface_id.clone(),
                revision: 1,
                method: McpAppBridgeMethod::ToolsCall,
                params: json!({ "name": "delete_record", "arguments": { "id": 7 } }),
                user_gesture: true,
                actor_device_id: None,
            })
            .await
            .unwrap();
        approve_task.await.unwrap();
        assert!(approved_resp.ok);
        assert!(approved_resp.approval_required);
        assert!(approved_resp.permission_request_id.is_some());
        assert_eq!(transport.calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn ui_message_and_open_link_enforce_ssrf_approval_context_and_rate_limit() {
        let (_dir, manager, bridge, _transport, session_id, surface_id) =
            build_bridge_fixture(4).await;
        let db_path = manager.database_path().to_path_buf();

        // 1. ui/open-link blocks loopback / cloud metadata SSRF immediately.
        let ssrf_resp = bridge
            .proxy_bridge(McpAppBridgeRequest {
                session_id: session_id.clone(),
                surface_id: surface_id.clone(),
                revision: 1,
                method: McpAppBridgeMethod::UiOpenLink,
                params: json!({ "url": "http://169.254.169.254/latest/meta-data/" }),
                user_gesture: true,
                actor_device_id: None,
            })
            .await
            .unwrap();
        assert!(!ssrf_resp.ok);
        assert_eq!(
            ssrf_resp.error_code.as_deref(),
            Some("mcp_app_ssrf_blocked")
        );

        // 2. ui/open-link to public HTTPS requires approval and succeeds when approved.
        let approve_link = {
            let db_path = db_path.clone();
            let sid = session_id.clone();
            tokio::spawn(async move {
                resolve_latest_pending_permission(&db_path, &sid, true).await;
            })
        };
        let link_resp = bridge
            .proxy_bridge(McpAppBridgeRequest {
                session_id: session_id.clone(),
                surface_id: surface_id.clone(),
                revision: 1,
                method: McpAppBridgeMethod::UiOpenLink,
                params: json!({ "url": "https://docs.example.com/guide" }),
                user_gesture: true,
                actor_device_id: None,
            })
            .await
            .unwrap();
        approve_link.await.unwrap();
        assert!(link_resp.ok);
        assert!(link_resp.approval_required);

        // 3. ui/message requires approval and accepts when approved.
        let approve_msg = {
            let db_path = db_path.clone();
            let sid = session_id.clone();
            tokio::spawn(async move {
                resolve_latest_pending_permission(&db_path, &sid, true).await;
            })
        };
        let msg_resp = bridge
            .proxy_bridge(McpAppBridgeRequest {
                session_id: session_id.clone(),
                surface_id: surface_id.clone(),
                revision: 1,
                method: McpAppBridgeMethod::UiMessage,
                params: json!({ "content": [{ "type": "text", "text": "Inspect row 42" }] }),
                user_gesture: true,
                actor_device_id: None,
            })
            .await
            .unwrap();
        approve_msg.await.unwrap();
        assert!(msg_resp.ok);
        assert!(msg_resp.approval_required);

        // 4. ui/update-model-context stores bounded context.
        let ctx_resp = bridge
            .proxy_bridge(McpAppBridgeRequest {
                session_id: session_id.clone(),
                surface_id: surface_id.clone(),
                revision: 1,
                method: McpAppBridgeMethod::UiUpdateModelContext,
                params: json!({ "text": "Active filter: status=failed" }),
                user_gesture: false,
                actor_device_id: None,
            })
            .await
            .unwrap();
        assert!(ctx_resp.ok);
        assert_eq!(
            bridge
                .model_context_for_surface(&session_id, &surface_id)
                .as_deref(),
            Some("Active filter: status=failed")
        );

        // 5. 5th request in the window trips rate limit (limit=4).
        let limited = bridge
            .proxy_bridge(McpAppBridgeRequest {
                session_id: session_id.clone(),
                surface_id: surface_id.clone(),
                revision: 1,
                method: McpAppBridgeMethod::UiUpdateModelContext,
                params: json!({ "text": "overflow" }),
                user_gesture: false,
                actor_device_id: None,
            })
            .await
            .unwrap();
        assert!(!limited.ok);
        assert_eq!(limited.error_code.as_deref(), Some("mcp_app_rate_limited"));
    }

    #[tokio::test]
    async fn http_mcp_transport_enforces_bounded_response_reads_and_decodes_sse() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        // Multi-line SSE block decoding with id matching.
        let sse = concat!(
            "event: message\n",
            "data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\",\"params\":{}}\n",
            "\n",
            "event: message\n",
            "data: {\"jsonrpc\":\"2.0\",\n",
            "data: \"id\":7,\"result\":{\"value\":\"ok\"}}\n",
            "\n"
        );
        let decoded = HttpMcpAppTransport::decode_json_rpc_body(sse, 7).expect("decode sse");
        assert_eq!(decoded, json!({ "value": "ok" }));

        let streamed_bytes = Arc::new(AtomicUsize::new(0));
        let streamed_bytes_server = Arc::clone(&streamed_bytes);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let counter = Arc::clone(&streamed_bytes_server);
                tokio::spawn(async move {
                    let mut req_buf = vec![0u8; 4096];
                    let Ok(n) = stream.read(&mut req_buf).await else {
                        return;
                    };
                    let head = String::from_utf8_lossy(&req_buf[..n]);
                    let first_line = head.lines().next().unwrap_or_default();
                    if first_line.contains(" /ok-sse ") {
                        let body = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"ok\":true}}\n\n";
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                    } else if first_line.contains(" /cl-huge ") {
                        let declared = MAX_MCP_HTTP_RESPONSE_BYTES + 1;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {declared}\r\nConnection: close\r\n\r\n"
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                    } else if first_line.contains(" /stream-huge ") {
                        let header = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                        if stream.write_all(header.as_bytes()).await.is_err() {
                            return;
                        }
                        let payload = vec![b'a'; 256 * 1024];
                        let chunk_prefix = format!("{:x}\r\n", payload.len());
                        // Up to 64 MiB if not bounded by the client.
                        for _ in 0..256 {
                            if stream.write_all(chunk_prefix.as_bytes()).await.is_err() {
                                break;
                            }
                            if stream.write_all(&payload).await.is_err() {
                                break;
                            }
                            if stream.write_all(b"\r\n").await.is_err() {
                                break;
                            }
                            counter.fetch_add(payload.len(), Ordering::SeqCst);
                        }
                        let _ = stream.write_all(b"0\r\n\r\n").await;
                    } else if first_line.contains(" /notify-err ") {
                        let resp = "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 4\r\nConnection: close\r\n\r\nfail";
                        let _ = stream.write_all(resp.as_bytes()).await;
                    }
                    let _ = stream.shutdown().await;
                });
            }
        });

        let make_transport = |path: &str| {
            let mut transport =
                HttpMcpAppTransport::new(&format!("http://{addr}{path}"), BTreeMap::new())
                    .expect("transport");
            transport.client = reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(HTTP_MCP_TIMEOUT_SECS))
                .build()
                .unwrap();
            transport
        };

        let ok_res = make_transport("/ok-sse")
            .request("tools/list", json!({}))
            .await
            .expect("sse request succeeds");
        assert_eq!(ok_res, json!({ "ok": true }));

        let cl_err = make_transport("/cl-huge")
            .request("tools/list", json!({}))
            .await
            .expect_err("oversized Content-Length must fail");
        assert_eq!(cl_err.code, "mcp_app_http_response_too_large");

        let stream_err = make_transport("/stream-huge")
            .request("tools/list", json!({}))
            .await
            .expect_err("oversized chunked stream must fail");
        assert_eq!(stream_err.code, "mcp_app_http_response_too_large");
        let sent = streamed_bytes.load(Ordering::SeqCst);
        assert!(
            sent < 32 * 1024 * 1024,
            "streaming reader must abort near 16 MiB cap without draining 64 MiB, sent={sent}"
        );

        // Non-success notification remains non-fatal.
        make_transport("/notify-err")
            .notify("notifications/initialized", json!({}))
            .await
            .expect("notify stays non-fatal");

        server.abort();
    }

    #[test]
    fn shared_http_mcp_client_reuses_pooled_instance() {
        let first = shared_http_mcp_client().expect("first pooled client");
        let second = shared_http_mcp_client().expect("second pooled client");
        assert!(std::ptr::eq(first, second));
    }

    #[tokio::test]
    async fn http_mcp_transport_does_not_follow_302_redirects() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let target_hits = Arc::new(AtomicUsize::new(0));
        let target_hits_server = Arc::clone(&target_hits);
        let target_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_addr = target_listener.local_addr().unwrap();
        let target_server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = target_listener.accept().await {
                target_hits_server.fetch_add(1, Ordering::SeqCst);
                let mut req_buf = [0u8; 1024];
                let _ = stream.read(&mut req_buf).await;
                let body = "{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"leaked\":true}}";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
        });

        let redirect_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let redirect_addr = redirect_listener.local_addr().unwrap();
        let redirect_location = format!("http://{target_addr}/steal");
        let redirect_server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = redirect_listener.accept().await {
                let location = redirect_location.clone();
                tokio::spawn(async move {
                    let mut req_buf = [0u8; 2048];
                    let _ = stream.read(&mut req_buf).await;
                    let resp = format!(
                        "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let mut headers = BTreeMap::new();
        headers.insert(
            "Authorization".to_string(),
            "Bearer secret-mcp-token".to_string(),
        );
        let transport = HttpMcpAppTransport::new(&format!("http://{redirect_addr}/mcp"), headers)
            .expect("transport");

        let err = transport
            .request("tools/list", json!({}))
            .await
            .expect_err("302 redirect must not be followed");
        assert_eq!(err.code, "mcp_app_http_status_error");
        assert!(
            err.message.contains("302"),
            "expected 302 status error, got: {}",
            err.message
        );
        assert_eq!(
            target_hits.load(Ordering::SeqCst),
            0,
            "redirect target must never receive forwarded request or Authorization header"
        );

        transport
            .notify("notifications/initialized", json!({}))
            .await
            .expect("notify stays non-fatal on 302");
        assert_eq!(
            target_hits.load(Ordering::SeqCst),
            0,
            "redirect target must never receive notification"
        );

        redirect_server.abort();
        target_server.abort();
    }

    #[tokio::test]
    async fn mcp_app_bridge_recovers_from_poisoned_model_contexts_and_rate_buckets_mutexes() {
        let (_dir, _manager, bridge, _transport, session_id, surface_id) =
            build_bridge_fixture(5).await;

        let _ = std::thread::spawn({
            let bridge = Arc::clone(&bridge);
            let sid = session_id.as_str().to_string();
            let surf = surface_id.as_str().to_string();
            move || {
                let mut guard = bridge.model_contexts.lock().unwrap();
                guard.insert((sid, surf), "before poison".to_string());
                panic!("intentional model_contexts poison");
            }
        })
        .join();
        assert!(bridge.model_contexts.is_poisoned());

        let _ = std::thread::spawn({
            let bridge = Arc::clone(&bridge);
            move || {
                let _guard = bridge.rate_buckets.lock().unwrap();
                panic!("intentional rate_buckets poison");
            }
        })
        .join();
        assert!(bridge.rate_buckets.is_poisoned());

        assert_eq!(
            bridge
                .model_context_for_surface(&session_id, &surface_id)
                .as_deref(),
            Some("before poison")
        );
        assert!(bridge.check_and_record_rate_limit(&session_id, &surface_id));

        let resp = bridge
            .proxy_bridge(McpAppBridgeRequest {
                session_id: session_id.clone(),
                surface_id: surface_id.clone(),
                revision: 1,
                method: McpAppBridgeMethod::UiUpdateModelContext,
                params: json!({ "text": "after poison" }),
                user_gesture: false,
                actor_device_id: None,
            })
            .await
            .expect("update-model-context must recover from poisoned mutexes");
        assert!(resp.ok);
        assert_eq!(
            bridge
                .model_context_for_surface(&session_id, &surface_id)
                .as_deref(),
            Some("after poison")
        );
    }
}
