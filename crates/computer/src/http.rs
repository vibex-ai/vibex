//! The loopback HTTP MCP endpoint and the stdio sidecar bridge.
//!
//! `POST /mcp` is a Streamable-HTTP MCP endpoint bound to `127.0.0.1` on an
//! ephemeral port, so an Agent that advertises HTTP MCP needs no sidecar
//! process at all. The security properties are the same ones the browser
//! endpoint relies on, and they are all load-bearing:
//!
//! * bound to `127.0.0.1` only, never `0.0.0.0`;
//! * `Host` must be a loopback authority, which defeats DNS rebinding;
//! * `Origin`, when present, must be loopback or absent;
//! * every request must carry `Authorization: Bearer <session token>`;
//! * a body size limit, because any local process can reach the port.
//!
//! The endpoint is a **localhost** surface. It is not the remote transport: a
//! client on another machine reaches computer use through the runtime's own
//! remote channel, and the frame hop for that is a separate contract with its
//! own explicit degradation.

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

use crate::error::ComputerError;
use crate::mcp::{ComputerMcpHandler, ComputerMcpHost};

/// Largest MCP request body accepted.
pub const MAX_MCP_BODY_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone)]
struct EndpointState {
    handler: Arc<ComputerMcpHandler>,
    host: Arc<dyn ComputerMcpHost>,
}

/// A running loopback MCP endpoint.
pub struct ComputerMcpEndpoint {
    address: SocketAddr,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<()>,
}

impl std::fmt::Debug for ComputerMcpEndpoint {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ComputerMcpEndpoint")
            .field("address", &self.address)
            .finish()
    }
}

impl ComputerMcpEndpoint {
    pub async fn start(
        handler: Arc<ComputerMcpHandler>,
        host: Arc<dyn ComputerMcpHost>,
    ) -> Result<Self, ComputerError> {
        Self::start_with_preferred_port(handler, host, None).await
    }

    /// Starts the loopback MCP endpoint, trying `preferred_port` first when
    /// provided so a restarted endpoint keeps existing Agent sessions
    /// connected, and falling back to an ephemeral port if that port is busy.
    pub async fn start_with_preferred_port(
        handler: Arc<ComputerMcpHandler>,
        host: Arc<dyn ComputerMcpHost>,
        preferred_port: Option<u16>,
    ) -> Result<Self, ComputerError> {
        let listener = match preferred_port.filter(|port| *port != 0) {
            Some(port) => match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
                Ok(listener) => listener,
                Err(_) => tokio::net::TcpListener::bind(("127.0.0.1", 0))
                    .await
                    .map_err(|error| {
                        ComputerError::process(
                            "computer_mcp_bind_failed",
                            "the runtime could not bind the computer MCP endpoint",
                        )
                        .with_diagnostic("error", error.to_string())
                    })?,
            },
            None => tokio::net::TcpListener::bind(("127.0.0.1", 0))
                .await
                .map_err(|error| {
                    ComputerError::process(
                        "computer_mcp_bind_failed",
                        "the runtime could not bind the computer MCP endpoint",
                    )
                    .with_diagnostic("error", error.to_string())
                })?,
        };
        let address = listener.local_addr().map_err(|error| {
            ComputerError::process(
                "computer_mcp_bind_failed",
                "the runtime could not determine the computer MCP endpoint address",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        let router = Router::new()
            .route("/mcp", post(handle_post))
            .layer(DefaultBodyLimit::max(MAX_MCP_BODY_BYTES))
            .with_state(EndpointState { handler, host });
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let server = axum::serve(listener, router).with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            });
            if let Err(error) = server.await {
                tracing::warn!(
                    target: "vibex_computer",
                    error = %error,
                    "the computer MCP endpoint stopped"
                );
            }
        });
        Ok(Self {
            address,
            shutdown: Some(shutdown_tx),
            task,
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// The URL an agent should be given.
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.address.port())
    }

    pub fn authorization_header(token: &str) -> String {
        format!("Bearer {token}")
    }

    pub fn stop(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        self.task.abort();
    }

    /// Stops the listener task and waits for its socket to be dropped so the
    /// same port can be rebound immediately.
    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if tokio::time::timeout(Duration::from_secs(2), &mut self.task)
            .await
            .is_err()
        {
            self.task.abort();
            let _ = self.task.await;
        }
    }
}

async fn handle_post(
    State(state): State<EndpointState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if body.len() > MAX_MCP_BODY_BYTES {
        return json_error(StatusCode::PAYLOAD_TOO_LARGE, "computer_mcp_body_too_large");
    }
    if let Err(response) = validate_perimeter(&headers) {
        return response;
    }
    let Some(token) = bearer_token(&headers) else {
        return json_error(StatusCode::UNAUTHORIZED, "computer_mcp_token_missing");
    };
    let Some(session) = state.host.resolve_token(&token).await else {
        return json_error(StatusCode::UNAUTHORIZED, "computer_mcp_token_invalid");
    };
    let Ok(message) = serde_json::from_slice::<Value>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "computer_mcp_body_invalid");
    };
    match state.handler.handle_message(&session, message).await {
        Some(response) => Json(response).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

/// Rejects a request whose host header is not a loopback authority.
#[allow(clippy::result_large_err)]
fn validate_perimeter(headers: &HeaderMap) -> Result<(), Response> {
    let host = headers
        .get(axum::http::header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.trim().to_ascii_lowercase());
    let Some(host) = host else {
        return Err(json_error(
            StatusCode::BAD_REQUEST,
            "computer_mcp_host_missing",
        ));
    };
    let host_name = host
        .rsplit_once(':')
        .map(|(name, _)| name.to_string())
        .unwrap_or_else(|| host.clone());
    let loopback = matches!(
        host_name.as_str(),
        "127.0.0.1" | "localhost" | "[::1]" | "::1"
    );
    if !loopback {
        return Err(json_error(
            StatusCode::FORBIDDEN,
            "computer_mcp_host_not_loopback",
        ));
    }
    if let Some(origin) = headers
        .get(axum::http::header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        && !is_loopback_origin(origin)
    {
        return Err(json_error(
            StatusCode::FORBIDDEN,
            "computer_mcp_origin_rejected",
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
    let port_ok = port.is_none_or(|p| {
        !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok()
    });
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
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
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

/// Forwards one JSON-RPC message to a runtime MCP endpoint over HTTP.
///
/// This is what the stdio sidecar and the CLI path do for each message. Both
/// hold no state, which matters because the sidecar is spawned and owned by a
/// third-party agent CLI: the runtime cannot supervise it, restart it, or see
/// its stderr.
pub async fn forward_to_endpoint(
    client: &reqwest::Client,
    endpoint: &str,
    token: &str,
    message: &Value,
) -> Result<Option<Value>, ComputerError> {
    let response = client
        .post(endpoint)
        .header(axum::http::header::AUTHORIZATION, format!("Bearer {token}"))
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .json(message)
        .timeout(Duration::from_secs(120))
        .send()
        .await
        .map_err(|error| {
            ComputerError::process(
                "computer_mcp_forward_failed",
                "the computer MCP client could not reach the runtime endpoint",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    if response.status() == reqwest::StatusCode::ACCEPTED {
        return Ok(None);
    }
    if !response.status().is_success() {
        return Err(ComputerError::process(
            "computer_mcp_forward_rejected",
            format!(
                "the runtime computer MCP endpoint answered {}",
                response.status()
            ),
        ));
    }
    let value: Value = response.json().await.map_err(|error| {
        ComputerError::process(
            "computer_mcp_forward_invalid",
            "the runtime computer MCP endpoint returned an unreadable response",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    Ok(Some(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (key, value) in pairs {
            map.insert(
                axum::http::HeaderName::from_bytes(key.as_bytes()).unwrap(),
                axum::http::HeaderValue::from_str(value).unwrap(),
            );
        }
        map
    }

    #[test]
    fn loopback_hosts_are_accepted_and_others_rejected() {
        for host in ["127.0.0.1:8080", "localhost:1", "[::1]:9", "127.0.0.1"] {
            assert!(validate_perimeter(&headers(&[("host", host)])).is_ok());
        }
        assert!(validate_perimeter(&headers(&[("host", "evil.test:8080")])).is_err());
        assert!(validate_perimeter(&headers(&[])).is_err());
    }

    #[test]
    fn loopback_origin_accepts_only_exact_loopback_authorities() {
        for origin in [
            "http://127.0.0.1",
            "http://127.0.0.1:4321",
            "http://localhost",
            "http://localhost:3000",
            "HTTP://LOCALHOST:3000",
            "http://[::1]",
            "http://[::1]:8080",
        ] {
            assert!(is_loopback_origin(origin), "{origin} should be accepted");
        }
        for origin in [
            "http://localhost.attacker.com",
            "http://localhost.evil.com:3000",
            "http://127.0.0.1.evil.tld",
            "http://[::1].evil.com",
            "http://localhost:notaport",
            "http://localhost:",
            "http://[::1]:",
            "http://localhost/path",
            "http://localhost:3000/path",
            "http://localhost@evil.com",
            "http://127.0.0.1:99999",
            "https://localhost",
            "https://127.0.0.1:3000",
        ] {
            assert!(!is_loopback_origin(origin), "{origin} should be rejected");
        }
    }

    #[test]
    fn non_loopback_origins_are_rejected() {
        for origin in [
            "https://evil.test",
            "http://localhost.attacker.com",
            "http://127.0.0.1.evil.tld",
            "http://[::1].evil.com",
            "http://localhost:3000/path",
        ] {
            let response =
                validate_perimeter(&headers(&[("host", "127.0.0.1:8080"), ("origin", origin)]))
                    .expect_err("spoofed or non-loopback origin must be rejected");
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
        }
        assert!(
            validate_perimeter(&headers(&[
                ("host", "127.0.0.1:8080"),
                ("origin", "http://127.0.0.1:9999"),
            ]))
            .is_ok()
        );
    }

    #[tokio::test]
    async fn endpoint_enforces_origin_and_max_mcp_body_limit() {
        struct AcceptingHost;

        #[async_trait::async_trait]
        impl ComputerMcpHost for AcceptingHost {
            async fn resolve_token(&self, token: &str) -> Option<crate::mcp::ComputerMcpSession> {
                (token == "valid-token").then(|| crate::mcp::ComputerMcpSession {
                    session_id: vibex_core::ComputerSessionId::new(),
                    agent_session_id: None,
                    workspace_id: None,
                    tier: vibex_core::ComputerToolTier::Structured,
                    agent_label: "test".to_string(),
                })
            }

            async fn request_permission(
                &self,
                _session: &crate::mcp::ComputerMcpSession,
                _request: &crate::service::ComputerApprovalRequest,
            ) -> crate::mcp::ComputerPermissionDecision {
                crate::mcp::ComputerPermissionDecision::Deny
            }
        }

        let service = crate::service::ComputerService::new(
            crate::service::ComputerServiceConfig::new(std::env::temp_dir()),
        );
        let host: Arc<dyn ComputerMcpHost> = Arc::new(AcceptingHost);
        let handler = Arc::new(ComputerMcpHandler::new(service));
        let endpoint = ComputerMcpEndpoint::start(handler, host)
            .await
            .expect("bind computer MCP endpoint");
        let client = reqwest::Client::new();

        // A payload above Axum's 2 MiB default limit but within MAX_MCP_BODY_BYTES must succeed.
        let large_pad = "a".repeat(2 * 1024 * 1024 + 64 * 1024);
        let large_notification = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
            "params": { "pad": large_pad },
        }))
        .expect("serialize notification");
        assert!(large_notification.len() > 2 * 1024 * 1024);
        assert!(large_notification.len() <= MAX_MCP_BODY_BYTES);

        let accepted = client
            .post(endpoint.url())
            .header(
                axum::http::header::AUTHORIZATION,
                ComputerMcpEndpoint::authorization_header("valid-token"),
            )
            .header(axum::http::header::ORIGIN, "http://localhost:3000")
            .body(large_notification)
            .send()
            .await
            .expect("send large payload");
        assert_eq!(accepted.status(), reqwest::StatusCode::ACCEPTED);

        // Payloads exceeding MAX_MCP_BODY_BYTES must be rejected with 413.
        let oversized = client
            .post(endpoint.url())
            .header(
                axum::http::header::AUTHORIZATION,
                ComputerMcpEndpoint::authorization_header("valid-token"),
            )
            .body(vec![b' '; MAX_MCP_BODY_BYTES + 1])
            .send()
            .await
            .expect("send oversized payload");
        assert_eq!(oversized.status(), reqwest::StatusCode::PAYLOAD_TOO_LARGE);

        // Prefix-spoofed Origin headers must be rejected with 403.
        let spoofed = client
            .post(endpoint.url())
            .header(
                axum::http::header::AUTHORIZATION,
                ComputerMcpEndpoint::authorization_header("valid-token"),
            )
            .header(axum::http::header::ORIGIN, "http://127.0.0.1.evil.tld")
            .body(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
            .send()
            .await
            .expect("send spoofed origin");
        assert_eq!(spoofed.status(), reqwest::StatusCode::FORBIDDEN);

        endpoint.shutdown().await;
    }

    #[test]
    fn bearer_tokens_are_parsed() {
        assert_eq!(
            bearer_token(&headers(&[("authorization", "Bearer abc")])),
            Some("abc".to_string())
        );
        assert_eq!(
            bearer_token(&headers(&[("authorization", "Bearer  ")])),
            None
        );
        assert_eq!(bearer_token(&headers(&[])), None);
    }

    #[tokio::test]
    async fn shutdown_releases_port_for_preferred_rebind() {
        struct NoopHost;

        #[async_trait::async_trait]
        impl ComputerMcpHost for NoopHost {
            async fn resolve_token(&self, _token: &str) -> Option<crate::mcp::ComputerMcpSession> {
                None
            }

            async fn request_permission(
                &self,
                _session: &crate::mcp::ComputerMcpSession,
                _request: &crate::service::ComputerApprovalRequest,
            ) -> crate::mcp::ComputerPermissionDecision {
                crate::mcp::ComputerPermissionDecision::Deny
            }
        }

        let service = crate::service::ComputerService::new(
            crate::service::ComputerServiceConfig::new(std::env::temp_dir()),
        );
        let host: Arc<dyn ComputerMcpHost> = Arc::new(NoopHost);
        let handler = Arc::new(ComputerMcpHandler::new(service));
        let first = ComputerMcpEndpoint::start(Arc::clone(&handler), Arc::clone(&host))
            .await
            .expect("first bind");
        let port = first.address().port();
        first.shutdown().await;

        let second = ComputerMcpEndpoint::start_with_preferred_port(handler, host, Some(port))
            .await
            .expect("second bind");
        assert_eq!(second.address().port(), port);
        second.shutdown().await;
    }
}
