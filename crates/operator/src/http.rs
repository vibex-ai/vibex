//! Axum HTTP & Streamable MCP server for Vibex Operator Access.
//!
//! Enforces:
//! - Default-disabled / explicit opt-in (`OperatorConfig::validate()`).
//! - Query-string bearer token rejection (`400 operator_query_token_forbidden`).
//! - `Host` allowlist check (loopback-only by default; explicit `allowed_hosts`
//!   required on non-loopback binds).
//! - `Origin` header rejection unless explicitly listed in `allowed_origins`.
//! - Unified HTTP JSON envelope `{ ok, result | error: { code, message }, auditId }`.
//! - Streamable HTTP MCP (`/operator/mcp` & `/mcp`) with `Mcp-Session-Id` and
//!   live SSE event notifications that terminate immediately upon principal revocation.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch};
use vibex_core::{
    ErrorCategory, OperatorConfig, OperatorHttpEnvelope, OperatorReadTimelineAttachmentToolRequest,
    OperatorScope, VibexError, VibexResult, VibexSessionId, unix_timestamp_ms,
};
use vibex_db::event_visible_to_principal;

use crate::mcp::{
    JsonRpcResponse, McpSessionRegistry, format_mcp_event_notification, handle_mcp_message,
};
use crate::service::{OperatorCallSurface, OperatorService};

/// Maximum JSON request body accepted by Operator HTTP tool and MCP POST endpoints.
pub const MAX_OPERATOR_BODY_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone)]
struct OperatorHttpState {
    service: Arc<OperatorService>,
    mcp_sessions: Arc<McpSessionRegistry>,
}

pub struct OperatorHttpServerHandle {
    local_addr: SocketAddr,
    shutdown_tx: watch::Sender<bool>,
    join_handle: tokio::task::JoinHandle<()>,
    revocation_watcher: tokio::task::JoinHandle<()>,
}

impl OperatorHttpServerHandle {
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn endpoint_base_url(&self) -> String {
        let ip = self.local_addr.ip();
        if ip.is_unspecified() {
            format!("http://127.0.0.1:{}", self.local_addr.port())
        } else if ip.is_ipv6() {
            format!("http://[{}]:{}", ip, self.local_addr.port())
        } else {
            format!("http://{}:{}", ip, self.local_addr.port())
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown_tx.send(true);
        self.revocation_watcher.abort();
        let _ = self.join_handle.await;
    }

    pub fn abort(&self) {
        let _ = self.shutdown_tx.send(true);
        self.revocation_watcher.abort();
        self.join_handle.abort();
    }
}

fn build_operator_router_with_state(state: OperatorHttpState) -> Router {
    Router::new()
        .route("/operator/v1/health", get(handle_health))
        .route("/operator/health", get(handle_health))
        .route("/health", get(handle_health))
        .route("/operator/v1/tools", get(handle_http_list_tools))
        .route("/api/operator/v1/tools", get(handle_http_list_tools))
        .route(
            "/operator/v1/tools/{tool_name}",
            post(handle_http_tool_call),
        )
        .route(
            "/api/operator/v1/tools/{tool_name}",
            post(handle_http_tool_call),
        )
        .route(
            "/operator/v1/sessions/{session_id}/timeline/{sequence}/attachments/{attachment_index}",
            get(handle_http_download_timeline_attachment),
        )
        .route(
            "/api/operator/v1/sessions/{session_id}/timeline/{sequence}/attachments/{attachment_index}",
            get(handle_http_download_timeline_attachment),
        )
        .route(
            "/operator/mcp",
            post(handle_mcp_post)
                .get(handle_mcp_sse)
                .delete(handle_mcp_delete),
        )
        .route(
            "/mcp",
            post(handle_mcp_post)
                .get(handle_mcp_sse)
                .delete(handle_mcp_delete),
        )
        .fallback(handle_not_found)
        .layer(DefaultBodyLimit::max(MAX_OPERATOR_BODY_BYTES))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            enforce_http_request_guards,
        ))
        .with_state(state)
}

pub fn build_operator_router(service: Arc<OperatorService>) -> Router {
    let mcp_sessions = Arc::new(McpSessionRegistry::new());
    let state = OperatorHttpState {
        service,
        mcp_sessions,
    };
    build_operator_router_with_state(state)
}

/// Starts the Operator HTTP + MCP server when `config.enabled` is true and
/// `config.validate()` passes. Returns `Ok(None)` when disabled.
pub async fn start_operator_http_server(
    service: Arc<OperatorService>,
    config: &OperatorConfig,
) -> VibexResult<Option<OperatorHttpServerHandle>> {
    config.validate()?;
    if !config.enabled {
        service.set_bound_endpoint(None);
        return Ok(None);
    }

    let bind_spec = format!("{}:{}", config.listen_host.trim(), config.listen_port);
    let listener = TcpListener::bind(&bind_spec).await.map_err(|err| {
        VibexError::process(
            "operator_bind_failed",
            format!("failed to bind operator listener on `{bind_spec}`: {err}"),
        )
    })?;
    let local_addr = listener.local_addr().map_err(|err| {
        VibexError::process(
            "operator_local_addr_failed",
            format!("failed to read operator listener address: {err}"),
        )
    })?;

    let mcp_sessions = Arc::new(McpSessionRegistry::new());
    let state = OperatorHttpState {
        service: Arc::clone(&service),
        mcp_sessions: Arc::clone(&mcp_sessions),
    };
    let router = build_operator_router_with_state(state);

    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

    let mut revocations_rx = service.subscribe_revocations();
    let sessions_for_revocation = Arc::clone(&mcp_sessions);
    let revocation_watcher = tokio::spawn(async move {
        while let Ok(principal_id) = revocations_rx.recv().await {
            sessions_for_revocation.revoke_principal_sessions(&principal_id);
        }
    });

    let endpoint_url = if local_addr.ip().is_unspecified() {
        format!("http://127.0.0.1:{}", local_addr.port())
    } else if local_addr.ip().is_ipv6() {
        format!("http://[{}]:{}", local_addr.ip(), local_addr.port())
    } else {
        format!("http://{}:{}", local_addr.ip(), local_addr.port())
    };
    service.set_bound_endpoint(Some(endpoint_url));

    let service_on_exit = Arc::clone(&service);
    let join_handle = tokio::spawn(async move {
        let serve = axum::serve(listener, router).with_graceful_shutdown(async move {
            let _ = shutdown_rx.changed().await;
        });
        if let Err(err) = serve.await {
            tracing::error!(error = %err, "operator HTTP server exited with error");
        }
        service_on_exit.set_bound_endpoint(None);
    });

    Ok(Some(OperatorHttpServerHandle {
        local_addr,
        shutdown_tx,
        join_handle,
        revocation_watcher,
    }))
}

async fn enforce_http_request_guards(
    State(state): State<OperatorHttpState>,
    request: Request,
    next: Next,
) -> Response {
    if let Some(query) = request.uri().query()
        && query_carries_secret(query)
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(OperatorHttpEnvelope::err(
                "operator_query_token_forbidden",
                "bearer tokens must be passed via Authorization header, never in query parameters",
                None,
            )),
        )
            .into_response();
    }

    let config = match state.service.db().load_config() {
        Ok(cfg) => cfg,
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(OperatorHttpEnvelope::err(err.code, err.message, None)),
            )
                .into_response();
        }
    };

    if let Err(err) = validate_host_header(request.headers(), &config) {
        return (
            StatusCode::FORBIDDEN,
            Json(OperatorHttpEnvelope::err(err.code, err.message, None)),
        )
            .into_response();
    }

    if let Err(err) = validate_origin_header(request.headers(), &config) {
        return (
            StatusCode::FORBIDDEN,
            Json(OperatorHttpEnvelope::err(err.code, err.message, None)),
        )
            .into_response();
    }

    next.run(request).await
}

fn query_carries_secret(query: &str) -> bool {
    for pair in query.split('&') {
        let key = pair.split('=').next().unwrap_or("").trim();
        if matches!(
            key.to_ascii_lowercase().as_str(),
            "token" | "access_token" | "api_key" | "apikey" | "bearer" | "secret"
        ) {
            return true;
        }
    }
    false
}

fn validate_host_header(headers: &HeaderMap, config: &OperatorConfig) -> VibexResult<()> {
    let Some(raw_host) = headers.get(axum::http::header::HOST) else {
        if config.allowed_hosts.is_empty() {
            return Ok(());
        }
        return Err(VibexError::permission(
            "operator_host_forbidden",
            "missing Host header required by allowedHosts policy",
        ));
    };
    let host_str = raw_host
        .to_str()
        .map_err(|_| {
            VibexError::permission("operator_host_forbidden", "invalid UTF-8 in Host header")
        })?
        .trim();

    if !config.allowed_hosts.is_empty() {
        let host_without_port = strip_host_port(host_str);
        let matched = config.allowed_hosts.iter().any(|allowed| {
            let trimmed = allowed.trim();
            trimmed.eq_ignore_ascii_case(host_str)
                || trimmed.eq_ignore_ascii_case(host_without_port)
        });
        if !matched {
            return Err(VibexError::permission(
                "operator_host_forbidden",
                format!("Host `{host_str}` is not permitted by operator allowedHosts"),
            ));
        }
        return Ok(());
    }

    if config.is_loopback_host() {
        let host_only = strip_host_port(host_str);
        let is_loopback = host_only == "127.0.0.1"
            || host_only == "::1"
            || host_only == "[::1]"
            || host_only.eq_ignore_ascii_case("localhost");
        if !is_loopback {
            return Err(VibexError::permission(
                "operator_host_forbidden",
                format!("non-loopback Host `{host_str}` rejected on loopback operator listener"),
            ));
        }
    }
    Ok(())
}

fn strip_host_port(host: &str) -> &str {
    if let Some(rest) = host.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            return &host[..=end + 1];
        }
        return host;
    }
    match host.rsplit_once(':') {
        Some((h, port)) if port.chars().all(|c| c.is_ascii_digit()) => h,
        _ => host,
    }
}

fn validate_origin_header(headers: &HeaderMap, config: &OperatorConfig) -> VibexResult<()> {
    let Some(raw_origin) = headers.get(axum::http::header::ORIGIN) else {
        return Ok(());
    };
    let origin_str = raw_origin
        .to_str()
        .map_err(|_| {
            VibexError::permission(
                "operator_origin_forbidden",
                "invalid UTF-8 in Origin header",
            )
        })?
        .trim();

    if config
        .allowed_origins
        .iter()
        .any(|allowed| allowed.trim().eq_ignore_ascii_case(origin_str))
    {
        return Ok(());
    }
    Err(VibexError::permission(
        "operator_origin_forbidden",
        format!("browser Origin `{origin_str}` is not permitted on operator endpoint"),
    ))
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?;
    let trimmed = raw.trim();
    if trimmed.len() > 7 && trimmed[..7].eq_ignore_ascii_case("bearer ") {
        Some(trimmed[7..].trim())
    } else {
        None
    }
}

fn status_for_error(err: &VibexError) -> StatusCode {
    if err.code == "operator_rate_limited" {
        return StatusCode::TOO_MANY_REQUESTS;
    }
    if matches!(
        err.code.as_str(),
        "operator_token_missing"
            | "operator_token_invalid"
            | "operator_token_revoked"
            | "operator_token_expired"
            | "operator_principal_revoked"
            | "operator_principal_expired"
            | "operator_principal_inactive"
    ) {
        return StatusCode::UNAUTHORIZED;
    }
    match err.category {
        ErrorCategory::Validation => StatusCode::BAD_REQUEST,
        ErrorCategory::Permission => StatusCode::FORBIDDEN,
        ErrorCategory::Conflict => StatusCode::CONFLICT,
        ErrorCategory::Capability => StatusCode::NOT_IMPLEMENTED,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

async fn handle_health() -> impl IntoResponse {
    Json(serde_json::json!({
        "ok": true,
        "service": "vibex-operator",
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

async fn handle_http_list_tools(
    State(state): State<OperatorHttpState>,
    headers: HeaderMap,
) -> Response {
    let Some(token) = extract_bearer_token(&headers) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(OperatorHttpEnvelope::err(
                "operator_token_missing",
                "missing Authorization: Bearer <token> header",
                None,
            )),
        )
            .into_response();
    };
    let principal = match state.service.authenticate_bearer(token) {
        Ok(principal) => principal,
        Err(err) => {
            return (
                status_for_error(&err),
                Json(OperatorHttpEnvelope::err(err.code, err.message, None)),
            )
                .into_response();
        }
    };
    let tools = state.service.tools_for_principal(&principal);
    (
        StatusCode::OK,
        Json(OperatorHttpEnvelope::ok(
            serde_json::json!({ "tools": tools }),
            None,
        )),
    )
        .into_response()
}

async fn handle_not_found() -> impl IntoResponse {
    (
        StatusCode::NOT_FOUND,
        Json(OperatorHttpEnvelope::err(
            "operator_route_not_found",
            "operator endpoint route not found",
            None,
        )),
    )
}

async fn handle_http_tool_call(
    State(state): State<OperatorHttpState>,
    Path(tool_name): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if body.len() > MAX_OPERATOR_BODY_BYTES {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(OperatorHttpEnvelope::err(
                "operator_body_too_large",
                format!(
                    "request body exceeds maximum allowed size of {MAX_OPERATOR_BODY_BYTES} bytes"
                ),
                None,
            )),
        )
            .into_response();
    }
    let args: serde_json::Value = if body.is_empty() {
        serde_json::json!({})
    } else {
        match serde_json::from_slice(&body) {
            Ok(val) => val,
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(OperatorHttpEnvelope::err(
                        "operator_invalid_json",
                        format!("request body must be valid JSON: {err}"),
                        None,
                    )),
                )
                    .into_response();
            }
        }
    };

    let bearer = extract_bearer_token(&headers);
    let outcome = state
        .service
        .call_with_bearer(OperatorCallSurface::Http, bearer, &tool_name, args)
        .await;

    match outcome.result {
        Ok(result) => (
            StatusCode::OK,
            Json(OperatorHttpEnvelope::ok(result, Some(outcome.audit_id))),
        )
            .into_response(),
        Err(err) => (
            status_for_error(&err),
            Json(OperatorHttpEnvelope::err(
                err.code,
                err.message,
                Some(outcome.audit_id),
            )),
        )
            .into_response(),
    }
}

async fn handle_http_download_timeline_attachment(
    State(state): State<OperatorHttpState>,
    Path((session_id_raw, sequence, attachment_index)): Path<(String, u64, usize)>,
    headers: HeaderMap,
) -> Response {
    let session_id = match VibexSessionId::parse(session_id_raw) {
        Ok(id) => id,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(OperatorHttpEnvelope::err(
                    "operator_invalid_session_id",
                    format!("invalid sessionId path parameter: {err}"),
                    None,
                )),
            )
                .into_response();
        }
    };

    let bearer = extract_bearer_token(&headers);
    let (audit_id, result) = state
        .service
        .read_timeline_attachment_raw_with_bearer(
            OperatorCallSurface::Http,
            bearer,
            OperatorReadTimelineAttachmentToolRequest {
                session_id,
                sequence,
                attachment_index,
                max_bytes: None,
                include_text: false,
            },
        )
        .await;

    match result {
        Ok((meta, bytes)) => {
            let mut response = (StatusCode::OK, bytes).into_response();
            let resp_headers = response.headers_mut();
            let content_type = HeaderValue::from_str(&meta.mime_type)
                .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
            resp_headers.insert(axum::http::header::CONTENT_TYPE, content_type);
            let safe_name = sanitize_content_disposition_filename(&meta.label);
            if let Ok(disposition) =
                HeaderValue::from_str(&format!("inline; filename=\"{safe_name}\""))
            {
                resp_headers.insert(axum::http::header::CONTENT_DISPOSITION, disposition);
            }
            resp_headers.insert(
                axum::http::header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-store"),
            );
            if let Ok(audit_val) = HeaderValue::from_str(audit_id.as_str()) {
                resp_headers.insert("x-vibex-audit-id", audit_val);
            }
            resp_headers.insert(
                "x-vibex-attachment-truncated",
                HeaderValue::from_static(if meta.truncated { "true" } else { "false" }),
            );
            response
        }
        Err(err) => (
            status_for_error(&err),
            Json(OperatorHttpEnvelope::err(
                err.code,
                err.message,
                Some(audit_id),
            )),
        )
            .into_response(),
    }
}

fn sanitize_content_disposition_filename(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('_');
    if trimmed.is_empty() {
        "attachment".to_string()
    } else {
        trimmed.chars().take(96).collect()
    }
}

async fn handle_mcp_post(
    State(state): State<OperatorHttpState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let Some(token) = extract_bearer_token(&headers) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(JsonRpcResponse::err(
                serde_json::Value::Null,
                -32001,
                "missing Authorization: Bearer <operator-token> header",
                None,
            )),
        )
            .into_response();
    };
    let principal = match state.service.authenticate_bearer(token) {
        Ok(p) => p,
        Err(err) => {
            return (
                status_for_error(&err),
                Json(JsonRpcResponse::err(
                    serde_json::Value::Null,
                    -32001,
                    err.message,
                    Some(serde_json::json!({ "code": err.code })),
                )),
            )
                .into_response();
        }
    };

    if body.len() > MAX_OPERATOR_BODY_BYTES {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(JsonRpcResponse::err(
                serde_json::Value::Null,
                -32600,
                format!(
                    "request body exceeds maximum allowed size of {MAX_OPERATOR_BODY_BYTES} bytes"
                ),
                None,
            )),
        )
            .into_response();
    }

    let parsed: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(JsonRpcResponse::err(
                    serde_json::Value::Null,
                    -32700,
                    format!("parse error: {err}"),
                    None,
                )),
            )
                .into_response();
        }
    };

    let incoming_mcp_session = headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let is_init = parsed.get("method").and_then(|m| m.as_str()) == Some("initialize");
    if !is_init
        && let Some(sess_id) = incoming_mcp_session
        && !state
            .mcp_sessions
            .verify_session(sess_id, &principal.principal_id)
    {
        return (
            StatusCode::NOT_FOUND,
            Json(JsonRpcResponse::err(
                parsed.get("id").cloned().unwrap_or(serde_json::Value::Null),
                -32002,
                "unknown or revoked Mcp-Session-Id",
                None,
            )),
        )
            .into_response();
    }

    let (maybe_resp, create_session) = handle_mcp_message(
        &state.service,
        &principal,
        OperatorCallSurface::McpHttp,
        &parsed,
    )
    .await;

    let Some(rpc_resp) = maybe_resp else {
        return StatusCode::ACCEPTED.into_response();
    };

    let mut response = (StatusCode::OK, Json(rpc_resp)).into_response();
    if create_session {
        let sess_id = state
            .mcp_sessions
            .create_session(principal.principal_id.clone());
        if let Ok(val) = HeaderValue::from_str(&sess_id) {
            response.headers_mut().insert("mcp-session-id", val);
        }
    } else if let Some(sess_id) = incoming_mcp_session
        && let Ok(val) = HeaderValue::from_str(sess_id)
    {
        response.headers_mut().insert("mcp-session-id", val);
    }
    response
}

async fn handle_mcp_delete(State(state): State<OperatorHttpState>, headers: HeaderMap) -> Response {
    let Some(token) = extract_bearer_token(&headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Ok(principal) = state.service.authenticate_bearer(token) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Some(sess_id) = headers.get("mcp-session-id").and_then(|v| v.to_str().ok())
        && state
            .mcp_sessions
            .verify_session(sess_id.trim(), &principal.principal_id)
    {
        state.mcp_sessions.remove_session(sess_id.trim());
        return StatusCode::NO_CONTENT.into_response();
    }
    StatusCode::NOT_FOUND.into_response()
}

async fn handle_mcp_sse(State(state): State<OperatorHttpState>, headers: HeaderMap) -> Response {
    let Some(token) = extract_bearer_token(&headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let principal = match state.service.authenticate_bearer(token) {
        Ok(p) => p,
        Err(err) => return status_for_error(&err).into_response(),
    };
    if !principal.has_scope(OperatorScope::EventsRead) {
        return (
            StatusCode::FORBIDDEN,
            Json(OperatorHttpEnvelope::err(
                "operator_scope_denied",
                "SSE event stream requires `events.read` scope",
                None,
            )),
        )
            .into_response();
    }

    let events_rx = state.service.subscribe_events();
    let revocations_rx = state.service.subscribe_revocations();
    let principal_id = principal.principal_id.clone();

    let stream = futures_util::stream::unfold(
        (events_rx, revocations_rx, principal, principal_id),
        |(mut ev_rx, mut rev_rx, principal_snapshot, pid)| async move {
            loop {
                if !principal_snapshot.is_usable_at(unix_timestamp_ms()) {
                    return None;
                }
                tokio::select! {
                    rev = rev_rx.recv() => {
                        match rev {
                            Ok(revoked_id) if revoked_id == pid => return None,
                            Ok(_) => continue,
                            Err(broadcast::error::RecvError::Lagged(_)) => return None,
                            Err(broadcast::error::RecvError::Closed) => return None,
                        }
                    }
                    ev = ev_rx.recv() => {
                        match ev {
                            Ok(event) => {
                                if !event_visible_to_principal(&event, &principal_snapshot) {
                                    continue;
                                }
                                let notif = format_mcp_event_notification(&event);
                                let Ok(data) = serde_json::to_string(&notif) else {
                                    continue;
                                };
                                let sse_event = Event::default()
                                    .event("message")
                                    .id(event.seq.to_string())
                                    .data(data);
                                return Some((Ok::<Event, Infallible>(sse_event), (ev_rx, rev_rx, principal_snapshot, pid)));
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(broadcast::error::RecvError::Closed) => return None,
                        }
                    }
                }
            }
        },
    );

    Sse::new(stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("ping"),
        )
        .into_response()
}
