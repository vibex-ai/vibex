//! Loopback-only Streamable HTTP MCP endpoint for `vibex-phone`.
//!
//! Enforces the same localhost perimeter as `vibex-computer` and `vibex-browser`:
//! * binds strictly to `127.0.0.1:0`;
//! * validates loopback `Host` header (defeats DNS rebinding);
//! * rejects non-loopback `Origin` headers;
//! * requires `Authorization: Bearer <ptok_...>` resolved by `PhoneMcpHost`;
//! * bounds JSON request body size.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{Value, json};

use crate::error::{PhoneError, PhoneResult};
use crate::mcp::{PhoneMcpHandler, PhoneMcpHost};

pub const MAX_MCP_BODY_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone)]
struct EndpointState {
    handler: Arc<PhoneMcpHandler>,
    host: Arc<dyn PhoneMcpHost>,
}

pub struct PhoneMcpEndpoint {
    address: SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl std::fmt::Debug for PhoneMcpEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PhoneMcpEndpoint")
            .field("address", &self.address)
            .finish()
    }
}

impl PhoneMcpEndpoint {
    pub async fn start(
        handler: Arc<PhoneMcpHandler>,
        host: Arc<dyn PhoneMcpHost>,
    ) -> PhoneResult<Self> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|err| {
                PhoneError::internal(format!("failed to bind phone MCP endpoint: {err}"))
            })?;
        let address = listener.local_addr().map_err(|err| {
            PhoneError::internal(format!("failed to read phone MCP address: {err}"))
        })?;
        let router = Router::new()
            .route("/mcp", post(handle_post))
            .with_state(EndpointState { handler, host });
        let task = tokio::spawn(async move {
            if let Err(err) = axum::serve(listener, router).await {
                tracing::warn!(
                    target: "vibex_phone",
                    error = %err,
                    "phone MCP endpoint stopped"
                );
            }
        });
        Ok(Self { address, task })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.address.port())
    }

    pub fn authorization_header(token: &str) -> String {
        format!("Bearer {token}")
    }

    pub fn stop(self) {
        self.task.abort();
    }
}

async fn handle_post(
    State(state): State<EndpointState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if body.len() > MAX_MCP_BODY_BYTES {
        return json_error(StatusCode::PAYLOAD_TOO_LARGE, "phone_mcp_body_too_large");
    }
    if let Err(resp) = validate_perimeter(&headers) {
        return resp;
    }
    let Some(token) = bearer_token(&headers) else {
        return json_error(StatusCode::UNAUTHORIZED, "phone_mcp_token_missing");
    };
    let Some(session) = state.host.resolve_token(&token).await else {
        return json_error(StatusCode::UNAUTHORIZED, "phone_mcp_token_invalid");
    };
    let Ok(message) = serde_json::from_slice::<Value>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "phone_mcp_body_invalid");
    };
    match state.handler.handle_message(&session, message).await {
        Some(response) => Json(response).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

#[allow(clippy::result_large_err)]
fn validate_perimeter(headers: &HeaderMap) -> Result<(), Response> {
    let host = headers
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim().to_ascii_lowercase());
    let Some(host) = host else {
        return Err(json_error(
            StatusCode::BAD_REQUEST,
            "phone_mcp_host_missing",
        ));
    };
    let host_name = host
        .rsplit_once(':')
        .map(|(name, _)| name.to_string())
        .unwrap_or(host);
    if !matches!(
        host_name.as_str(),
        "127.0.0.1" | "localhost" | "[::1]" | "::1"
    ) {
        return Err(json_error(
            StatusCode::FORBIDDEN,
            "phone_mcp_host_not_loopback",
        ));
    }
    if let Some(origin) = headers
        .get(axum::http::header::ORIGIN)
        .and_then(|v| v.to_str().ok())
    {
        let origin = origin.to_ascii_lowercase();
        let allowed = origin.starts_with("http://127.0.0.1")
            || origin.starts_with("http://localhost")
            || origin.starts_with("http://[::1]");
        if !allowed {
            return Err(json_error(
                StatusCode::FORBIDDEN,
                "phone_mcp_origin_rejected",
            ));
        }
    }
    Ok(())
}

fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let value = headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .trim();
    let token = value
        .strip_prefix("Bearer ")
        .or_else(|| value.strip_prefix("bearer "))?
        .trim();
    (!token.is_empty()).then(|| token.to_string())
}

fn json_error(status: StatusCode, code: &str) -> Response {
    (
        status,
        Json(json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": { "code": -32000, "message": code },
        })),
    )
        .into_response()
}

/// Forwards a single JSON-RPC message to a loopback phone MCP endpoint.
pub async fn forward_to_endpoint(
    client: &reqwest::Client,
    endpoint: &str,
    token: &str,
    message: &Value,
) -> PhoneResult<Option<Value>> {
    let response = client
        .post(endpoint)
        .header(axum::http::header::AUTHORIZATION, format!("Bearer {token}"))
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .json(message)
        .timeout(Duration::from_secs(120))
        .send()
        .await
        .map_err(|err| PhoneError::internal(format!("phone MCP forward failed: {err}")))?;
    if response.status() == reqwest::StatusCode::ACCEPTED {
        return Ok(None);
    }
    if !response.status().is_success() {
        return Err(PhoneError::internal(format!(
            "phone MCP endpoint returned {}",
            response.status()
        )));
    }
    let body = response
        .json::<Value>()
        .await
        .map_err(|err| PhoneError::internal(format!("phone MCP response decode failed: {err}")))?;
    Ok(Some(body))
}
