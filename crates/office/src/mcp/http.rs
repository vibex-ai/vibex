//! Loopback-only Streamable HTTP MCP endpoint for `vibex-office`.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{Value, json};
use vibex_core::{VibexError, VibexResult};

use crate::mcp::{OfficeMcpHandler, OfficeMcpHost};

pub const MAX_OFFICE_MCP_BODY_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_OFFICE_MCP_FORWARD_RESPONSE_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone)]
struct EndpointState {
    handler: Arc<OfficeMcpHandler>,
    host: Arc<dyn OfficeMcpHost>,
}

pub struct OfficeMcpEndpoint {
    address: SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl std::fmt::Debug for OfficeMcpEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OfficeMcpEndpoint")
            .field("address", &self.address)
            .finish()
    }
}

impl OfficeMcpEndpoint {
    pub async fn start(
        handler: Arc<OfficeMcpHandler>,
        host: Arc<dyn OfficeMcpHost>,
    ) -> VibexResult<Self> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|err| {
                VibexError::process(
                    "office_mcp_bind_failed",
                    format!("failed to bind Office MCP loopback endpoint: {err}"),
                )
            })?;
        let address = listener.local_addr().map_err(|err| {
            VibexError::process(
                "office_mcp_addr_failed",
                format!("failed to inspect Office MCP loopback address: {err}"),
            )
        })?;
        let router = Router::new()
            .route("/mcp", post(handle_post))
            .layer(DefaultBodyLimit::max(MAX_OFFICE_MCP_BODY_BYTES))
            .with_state(EndpointState { handler, host });
        let task = tokio::spawn(async move {
            if let Err(err) = axum::serve(listener, router).await {
                tracing::warn!(
                    target: "vibex_office",
                    error = %err,
                    "Office MCP loopback endpoint stopped"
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
    if body.len() > MAX_OFFICE_MCP_BODY_BYTES {
        return json_error(StatusCode::PAYLOAD_TOO_LARGE, "office_mcp_body_too_large");
    }
    if let Err(resp) = validate_perimeter(&headers) {
        return resp;
    }
    let Some(token) = bearer_token(&headers) else {
        return json_error(StatusCode::UNAUTHORIZED, "office_mcp_token_missing");
    };
    let Some(session) = state.host.resolve_token(&token).await else {
        return json_error(StatusCode::UNAUTHORIZED, "office_mcp_token_invalid");
    };
    let Ok(message) = serde_json::from_slice::<Value>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "office_mcp_body_invalid");
    };
    match state.handler.handle_message(&session, message).await {
        Some(response) => Json(response).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

#[allow(clippy::result_large_err)]
fn validate_perimeter(headers: &HeaderMap) -> Result<(), Response> {
    let Some(host) = headers
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
    else {
        return Err(json_error(
            StatusCode::BAD_REQUEST,
            "office_mcp_host_missing",
        ));
    };
    if !is_loopback_host_authority(host) {
        return Err(json_error(
            StatusCode::FORBIDDEN,
            "office_mcp_host_not_loopback",
        ));
    }
    if let Some(origin) = headers
        .get(axum::http::header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        && !is_loopback_origin(origin)
    {
        return Err(json_error(
            StatusCode::FORBIDDEN,
            "office_mcp_origin_rejected",
        ));
    }
    Ok(())
}

fn is_valid_loopback_port(port: &str) -> bool {
    !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|value| value != 0)
}

fn is_loopback_authority(authority: &str, allow_bare_ipv6: bool) -> bool {
    let authority = authority.to_ascii_lowercase();
    if allow_bare_ipv6 && authority == "::1" {
        return true;
    }
    let (host, port) = if let Some(after_bracket) = authority.strip_prefix("[::1]") {
        match after_bracket {
            "" => ("[::1]", None),
            rest => match rest.strip_prefix(':') {
                Some(p) => ("[::1]", Some(p)),
                None => return false,
            },
        }
    } else {
        match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority.as_str(), None),
        }
    };
    let port_ok = port.is_none_or(is_valid_loopback_port);
    port_ok && matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

fn is_loopback_host_authority(authority: &str) -> bool {
    is_loopback_authority(authority.trim(), true)
}

fn is_loopback_origin(origin: &str) -> bool {
    let origin = origin.trim().to_ascii_lowercase();
    let Some(authority) = origin.strip_prefix("http://") else {
        return false;
    };
    is_loopback_authority(authority, false)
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
    (!token.is_empty()).then(|| token.to_owned())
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

pub fn build_loopback_client() -> VibexResult<reqwest::Client> {
    reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|err| {
            VibexError::process(
                "office_mcp_client_failed",
                format!("failed to build Office MCP loopback client: {err}"),
            )
        })
}

pub fn validate_loopback_forward_endpoint(endpoint: &str) -> VibexResult<reqwest::Url> {
    let trimmed = endpoint.trim();
    if trimmed.is_empty() {
        return Err(VibexError::validation(
            "office_mcp_endpoint_invalid",
            "Office MCP endpoint must not be empty",
        ));
    }
    let url = reqwest::Url::parse(trimmed).map_err(|_| {
        VibexError::validation(
            "office_mcp_endpoint_invalid",
            "Office MCP endpoint is not a valid URL",
        )
    })?;
    if url.scheme() != "http"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || !matches!(url.port(), Some(p) if p > 0)
    {
        return Err(VibexError::validation(
            "office_mcp_endpoint_invalid",
            "Office MCP endpoint must be an unauthenticated http:// loopback URL with an explicit port",
        ));
    }
    let is_loopback_host = match url.host_str() {
        Some(h) if h.eq_ignore_ascii_case("localhost") => true,
        Some(h) => h
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(h)
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback()),
        None => false,
    };
    if !is_loopback_host {
        return Err(VibexError::validation(
            "office_mcp_endpoint_invalid",
            "Office MCP endpoint must target a loopback host",
        ));
    }
    Ok(url)
}

pub async fn forward_to_endpoint(
    client: &reqwest::Client,
    endpoint: &str,
    token: &str,
    message: &Value,
) -> VibexResult<Option<Value>> {
    let url = validate_loopback_forward_endpoint(endpoint)?;
    let mut response = client
        .post(url)
        .header(
            reqwest::header::AUTHORIZATION,
            OfficeMcpEndpoint::authorization_header(token),
        )
        .json(message)
        .send()
        .await
        .map_err(|err| {
            VibexError::process(
                "office_mcp_forward_failed",
                format!("Office MCP loopback request failed: {err}"),
            )
        })?;

    if response.status() == reqwest::StatusCode::ACCEPTED {
        return Ok(None);
    }

    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|err| {
        VibexError::process(
            "office_mcp_forward_failed",
            format!("Office MCP loopback response stream failed: {err}"),
        )
    })? {
        if bytes.len().saturating_add(chunk.len()) > MAX_OFFICE_MCP_FORWARD_RESPONSE_BYTES {
            return Err(VibexError::capability(
                "office_mcp_response_too_large",
                "Office MCP loopback response exceeded 32 MiB limit",
            ));
        }
        bytes.extend_from_slice(&chunk);
    }

    let parsed = serde_json::from_slice::<Value>(&bytes).map_err(|_| {
        VibexError::process(
            "office_mcp_forward_invalid_json",
            "Office MCP loopback endpoint returned malformed JSON",
        )
    })?;
    Ok(Some(parsed))
}
