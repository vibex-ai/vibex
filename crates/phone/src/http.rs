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
use axum::extract::{DefaultBodyLimit, State};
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
            .layer(DefaultBodyLimit::max(MAX_MCP_BODY_BYTES))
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
        && !is_loopback_origin(origin)
    {
        return Err(json_error(
            StatusCode::FORBIDDEN,
            "phone_mcp_origin_rejected",
        ));
    }
    Ok(())
}

fn is_loopback_origin(origin: &str) -> bool {
    let origin = origin.trim().to_ascii_lowercase();
    let Some(authority) = origin.strip_prefix("http://") else {
        return false;
    };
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
            None => (authority, None),
        }
    };
    let port_ok = port.is_none_or(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    port_ok && matches!(host, "127.0.0.1" | "localhost" | "[::1]")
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

#[cfg(test)]
mod tests {
    use axum::http::{HeaderMap, HeaderValue, StatusCode};

    use super::{is_loopback_origin, validate_perimeter};

    #[test]
    fn loopback_origin_accepts_only_exact_loopback_authorities() {
        assert!(is_loopback_origin("http://127.0.0.1"));
        assert!(is_loopback_origin("http://127.0.0.1:4321"));
        assert!(is_loopback_origin("http://localhost"));
        assert!(is_loopback_origin("http://localhost:3000"));
        assert!(is_loopback_origin("http://[::1]"));
        assert!(is_loopback_origin("http://[::1]:8080"));

        assert!(!is_loopback_origin("http://localhost.evil.com"));
        assert!(!is_loopback_origin("http://127.0.0.1.evil.com"));
        assert!(!is_loopback_origin("http://[::1].evil.com"));
        assert!(!is_loopback_origin("http://localhost:notaport"));
        assert!(!is_loopback_origin("http://localhost:"));
        assert!(!is_loopback_origin("https://localhost"));
    }

    #[test]
    fn perimeter_rejects_spoofed_origin_and_non_loopback_host() {
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::HOST,
            HeaderValue::from_static("127.0.0.1:9999"),
        );
        headers.insert(
            axum::http::header::ORIGIN,
            HeaderValue::from_static("http://localhost.evil.com"),
        );
        let resp = validate_perimeter(&headers).expect_err("spoofed origin must fail");
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        let mut ok_headers = HeaderMap::new();
        ok_headers.insert(
            axum::http::header::HOST,
            HeaderValue::from_static("127.0.0.1:9999"),
        );
        ok_headers.insert(
            axum::http::header::ORIGIN,
            HeaderValue::from_static("http://localhost:9999"),
        );
        assert!(validate_perimeter(&ok_headers).is_ok());
    }
}
