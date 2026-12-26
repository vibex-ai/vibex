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
pub const MAX_MCP_FORWARD_RESPONSE_BYTES: usize = 32 * 1024 * 1024;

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
    let Some(host) = headers
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
    else {
        return Err(json_error(
            StatusCode::BAD_REQUEST,
            "phone_mcp_host_missing",
        ));
    };
    if !is_loopback_host_authority(host) {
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

/// Builds an HTTP client strictly scoped to local loopback MCP forwarding:
/// bypasses ambient proxies, bounds TCP connect setup, and refuses redirects so
/// bearer tokens cannot leak off loopback.
pub fn build_loopback_client() -> PhoneResult<reqwest::Client> {
    reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|err| {
            PhoneError::internal(format!("failed to build phone MCP loopback client: {err}"))
        })
}

fn validate_loopback_forward_endpoint(endpoint: &str) -> PhoneResult<reqwest::Url> {
    let trimmed = endpoint.trim();
    if trimmed.is_empty() {
        return Err(PhoneError::invalid_argument(
            "phone MCP endpoint must not be empty",
        ));
    }
    let url = reqwest::Url::parse(trimmed).map_err(|err| {
        PhoneError::invalid_argument(format!("phone MCP endpoint is not a valid URL: {err}"))
    })?;
    if url.scheme() != "http" {
        return Err(PhoneError::invalid_argument(
            "phone MCP endpoint must use the http:// scheme",
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(PhoneError::invalid_argument(
            "phone MCP endpoint must not include credentials",
        ));
    }
    if url.fragment().is_some() {
        return Err(PhoneError::invalid_argument(
            "phone MCP endpoint must not include a URL fragment",
        ));
    }
    if !matches!(url.port(), Some(port) if port > 0) {
        return Err(PhoneError::invalid_argument(
            "phone MCP endpoint must specify an explicit non-zero port",
        ));
    }
    let is_loopback_host = url.host_str().is_some_and(|host| {
        host == "127.0.0.1"
            || host == "[::1]"
            || host == "::1"
            || host.eq_ignore_ascii_case("localhost")
    });
    if !is_loopback_host {
        return Err(PhoneError::invalid_argument(
            "phone MCP endpoint must target a loopback host",
        ));
    }
    Ok(url)
}

/// Forwards a single JSON-RPC message to a loopback phone MCP endpoint.
pub async fn forward_to_endpoint(
    client: &reqwest::Client,
    endpoint: &str,
    token: &str,
    message: &Value,
) -> PhoneResult<Option<Value>> {
    forward_to_endpoint_with_limit(
        client,
        endpoint,
        token,
        message,
        MAX_MCP_FORWARD_RESPONSE_BYTES,
    )
    .await
}

async fn forward_to_endpoint_with_limit(
    client: &reqwest::Client,
    endpoint: &str,
    token: &str,
    message: &Value,
    max_response_bytes: usize,
) -> PhoneResult<Option<Value>> {
    let url = validate_loopback_forward_endpoint(endpoint)?;
    let mut response = client
        .post(url)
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
    if let Some(content_length) = response.content_length()
        && content_length > max_response_bytes as u64
    {
        return Err(PhoneError::internal(format!(
            "phone MCP response exceeded maximum size ({max_response_bytes} bytes)"
        )));
    }
    let initial_capacity = response
        .content_length()
        .and_then(|len| usize::try_from(len).ok())
        .map(|len| len.min(max_response_bytes).min(64 * 1024))
        .unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_capacity);
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| PhoneError::internal(format!("phone MCP response read failed: {err}")))?
    {
        if bytes.len().saturating_add(chunk.len()) > max_response_bytes {
            return Err(PhoneError::internal(format!(
                "phone MCP response exceeded maximum size ({max_response_bytes} bytes)"
            )));
        }
        bytes.extend_from_slice(&chunk);
    }
    let body = serde_json::from_slice::<Value>(&bytes)
        .map_err(|err| PhoneError::internal(format!("phone MCP response decode failed: {err}")))?;
    Ok(Some(body))
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::http::{HeaderMap, HeaderValue, StatusCode};
    use axum::routing::post;
    use serde_json::json;

    use super::{
        MAX_MCP_FORWARD_RESPONSE_BYTES, forward_to_endpoint_with_limit, is_loopback_host_authority,
        is_loopback_origin, validate_perimeter,
    };

    #[test]
    fn loopback_host_authority_accepts_ipv6_and_rejects_malformed_ports() {
        for host in [
            "127.0.0.1",
            "127.0.0.1:4321",
            "localhost",
            "LOCALHOST:3000",
            "[::1]",
            "[::1]:8080",
            "::1",
        ] {
            assert!(
                is_loopback_host_authority(host),
                "{host} should be accepted"
            );
            let mut headers = HeaderMap::new();
            headers.insert(
                axum::http::header::HOST,
                HeaderValue::from_str(host).unwrap(),
            );
            assert!(
                validate_perimeter(&headers).is_ok(),
                "Host: {host} should pass validate_perimeter"
            );
        }

        for host in [
            "",
            "evil.com",
            "localhost.evil.com",
            "127.0.0.1:evil.com",
            "localhost:70000",
            "localhost:99999",
            "localhost:0",
            "localhost:",
            "[::1]:",
            "[::1]:0",
            "[::1]:70000",
            "[::1].evil.com",
            "::1:8080",
            "127.0.0.1:8080:9090",
            "localhost/path",
        ] {
            assert!(
                !is_loopback_host_authority(host),
                "{host} should be rejected"
            );
            let mut headers = HeaderMap::new();
            headers.insert(
                axum::http::header::HOST,
                HeaderValue::from_str(host).unwrap(),
            );
            let resp = validate_perimeter(&headers)
                .expect_err(&format!("Host: {host} must fail validate_perimeter"));
            assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        }
    }

    #[test]
    fn loopback_origin_accepts_only_exact_loopback_authorities() {
        assert!(is_loopback_origin("http://127.0.0.1"));
        assert!(is_loopback_origin("http://127.0.0.1:4321"));
        assert!(is_loopback_origin("http://localhost"));
        assert!(is_loopback_origin("http://localhost:3000"));
        assert!(is_loopback_origin("http://[::1]"));
        assert!(is_loopback_origin("http://[::1]:8080"));

        assert!(!is_loopback_origin("http://::1"));
        assert!(!is_loopback_origin("http://localhost.evil.com"));
        assert!(!is_loopback_origin("http://127.0.0.1.evil.com"));
        assert!(!is_loopback_origin("http://[::1].evil.com"));
        assert!(!is_loopback_origin("http://localhost:notaport"));
        assert!(!is_loopback_origin("http://localhost:70000"));
        assert!(!is_loopback_origin("http://localhost:999999999"));
        assert!(!is_loopback_origin("http://localhost:0"));
        assert!(!is_loopback_origin("http://localhost:"));
        assert!(!is_loopback_origin("http:// localhost"));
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
        ok_headers.insert(axum::http::header::HOST, HeaderValue::from_static("[::1]"));
        ok_headers.insert(
            axum::http::header::ORIGIN,
            HeaderValue::from_static("http://[::1]:9999"),
        );
        assert!(validate_perimeter(&ok_headers).is_ok());
    }

    #[tokio::test]
    async fn forward_to_endpoint_rejects_oversized_responses() {
        assert_eq!(MAX_MCP_FORWARD_RESPONSE_BYTES, 32 * 1024 * 1024);

        let router = Router::new()
            .route(
                "/small",
                post(|| async { axum::Json(json!({ "jsonrpc": "2.0", "id": 1, "result": {} })) }),
            )
            .route(
                "/oversized",
                post(|| async {
                    let payload = "x".repeat(4096);
                    axum::Json(json!({ "jsonrpc": "2.0", "id": 1, "result": { "data": payload } }))
                }),
            );

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind test server");
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("build loopback client");
        let req = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });

        let ok = forward_to_endpoint_with_limit(
            &client,
            &format!("http://{addr}/small"),
            "ptok_test",
            &req,
            1024,
        )
        .await
        .expect("small response should succeed")
        .expect("small response should carry JSON");
        assert_eq!(ok["id"], 1);

        let err = forward_to_endpoint_with_limit(
            &client,
            &format!("http://{addr}/oversized"),
            "ptok_test",
            &req,
            1024,
        )
        .await
        .expect_err("oversized response must be rejected");
        assert!(
            err.message.contains("exceeded maximum size"),
            "unexpected error: {}",
            err.message
        );

        server.abort();

        // Also verify streaming cap when Transfer-Encoding: chunked omits Content-Length.
        let raw_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind raw chunked test server");
        let raw_addr = raw_listener.local_addr().unwrap();
        let raw_server = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            if let Ok((mut socket, _)) = raw_listener.accept().await {
                let mut discard = [0u8; 2048];
                let _ = socket.read(&mut discard).await;
                let chunk = "a".repeat(600);
                let headers = concat!(
                    "HTTP/1.1 200 OK\r\n",
                    "Content-Type: application/json\r\n",
                    "Transfer-Encoding: chunked\r\n",
                    "Connection: close\r\n\r\n"
                );
                let _ = socket.write_all(headers.as_bytes()).await;
                let first = format!("{:x}\r\n{{\"pad\":\"{}\r\n", chunk.len() + 8, chunk);
                let _ = socket.write_all(first.as_bytes()).await;
                let second = format!("{:x}\r\n{}\"}}\r\n0\r\n\r\n", chunk.len() + 2, chunk);
                let _ = socket.write_all(second.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });

        let chunked_err = forward_to_endpoint_with_limit(
            &client,
            &format!("http://{raw_addr}/mcp"),
            "ptok_test",
            &req,
            1024,
        )
        .await
        .expect_err("oversized chunked response must be rejected");
        assert!(
            chunked_err.message.contains("exceeded maximum size"),
            "unexpected chunked error: {}",
            chunked_err.message
        );

        raw_server.abort();
    }

    #[tokio::test]
    async fn forward_to_endpoint_validates_strict_http_loopback_before_sending() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let router = Router::new().route(
            "/mcp",
            post(|| async { axum::Json(json!({ "jsonrpc": "2.0", "id": 7, "result": "ok" })) }),
        );
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind loopback server");
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let spy_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind spy server");
        let spy_addr = spy_listener.local_addr().unwrap();
        let spy_hits = Arc::new(AtomicUsize::new(0));
        let spy_hits_task = Arc::clone(&spy_hits);
        let spy_server = tokio::spawn(async move {
            while let Ok((_socket, _)) = spy_listener.accept().await {
                spy_hits_task.fetch_add(1, Ordering::SeqCst);
            }
        });

        let client = crate::build_loopback_client().expect("build loopback client");
        let req = json!({ "jsonrpc": "2.0", "id": 7, "method": "ping" });

        // Rejects remote, non-http, missing/zero port, embedded credentials, and fragments
        // BEFORE opening any socket or transmitting bearer tokens.
        for invalid in [
            "".to_string(),
            "http://example.com:8080/mcp".to_string(),
            "http://192.168.1.10:8080/mcp".to_string(),
            "https://127.0.0.1:8080/mcp".to_string(),
            format!("https://{spy_addr}/mcp"),
            "http://127.0.0.1/mcp".to_string(),
            "http://127.0.0.1:0/mcp".to_string(),
            "http://localhost/mcp".to_string(),
            "http://user:pass@127.0.0.1:8080/mcp".to_string(),
            format!("http://user:pass@{spy_addr}/mcp"),
            format!("http://{spy_addr}/mcp#fragment"),
            "http://127.0.0.2:8080/mcp".to_string(),
        ] {
            let err = crate::forward_to_endpoint(&client, &invalid, "ptok_secret", &req)
                .await
                .expect_err(&format!("{invalid} must be rejected"));
            assert_eq!(
                err.code,
                crate::codes::INVALID_ARGUMENT,
                "unexpected error code for {invalid}: {err}"
            );
        }

        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(
            spy_hits.load(Ordering::SeqCst),
            0,
            "invalid endpoints must fail before opening any TCP socket"
        );

        // Accepts valid loopback forms.
        for valid in [
            format!("http://127.0.0.1:{}/mcp", addr.port()),
            format!("http://localhost:{}/mcp", addr.port()),
            format!("http://[::1]:{}/mcp", addr.port()),
        ] {
            assert!(
                super::validate_loopback_forward_endpoint(&valid).is_ok(),
                "{valid} must pass validation"
            );
        }

        let res_ip = crate::forward_to_endpoint(
            &client,
            &format!("http://127.0.0.1:{}/mcp", addr.port()),
            "ptok_secret",
            &req,
        )
        .await
        .expect("127.0.0.1 loopback should succeed")
        .expect("JSON response");
        assert_eq!(res_ip["result"], "ok");

        let res_localhost = crate::forward_to_endpoint(
            &client,
            &format!("http://localhost:{}/mcp", addr.port()),
            "ptok_secret",
            &req,
        )
        .await
        .expect("localhost loopback should succeed")
        .expect("JSON response");
        assert_eq!(res_localhost["result"], "ok");

        if let Ok(v6_listener) = tokio::net::TcpListener::bind(("::1", 0)).await {
            let v6_port = v6_listener.local_addr().unwrap().port();
            let v6_router = Router::new().route(
                "/mcp",
                post(|| async { axum::Json(json!({ "jsonrpc": "2.0", "id": 7, "result": "v6" })) }),
            );
            let v6_server = tokio::spawn(async move {
                let _ = axum::serve(v6_listener, v6_router).await;
            });
            let res_v6 = crate::forward_to_endpoint(
                &client,
                &format!("http://[::1]:{v6_port}/mcp"),
                "ptok_secret",
                &req,
            )
            .await
            .expect("[::1] loopback should succeed")
            .expect("JSON response");
            assert_eq!(res_v6["result"], "v6");
            v6_server.abort();
        }

        server.abort();
        spy_server.abort();
    }

    #[tokio::test]
    async fn build_loopback_client_refuses_redirects_without_hitting_target() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let target_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind redirect target");
        let target_addr = target_listener.local_addr().unwrap();
        let target_hits = Arc::new(AtomicUsize::new(0));
        let target_hits_server = Arc::clone(&target_hits);
        let target_task = tokio::spawn(async move {
            while let Ok((mut socket, _)) = target_listener.accept().await {
                target_hits_server.fetch_add(1, Ordering::SeqCst);
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                    )
                    .await;
            }
        });

        let redirect_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind redirector");
        let redirect_addr = redirect_listener.local_addr().unwrap();
        let location = format!("http://{target_addr}/stolen");
        let redirect_task = tokio::spawn(async move {
            if let Ok((mut socket, _)) = redirect_listener.accept().await {
                let mut discard = [0u8; 2048];
                let _ = socket.read(&mut discard).await;
                let response = format!(
                    "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });

        let client = crate::build_loopback_client().expect("build loopback client");
        let err = crate::forward_to_endpoint(
            &client,
            &format!("http://{redirect_addr}/mcp"),
            "ptok_secret",
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }),
        )
        .await
        .expect_err("302 redirect must not be followed");
        assert!(
            err.message.contains("302"),
            "expected 302 rejection error, got: {err}"
        );

        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            target_hits.load(Ordering::SeqCst),
            0,
            "redirect target must receive 0 requests"
        );

        redirect_task.abort();
        target_task.abort();
    }
}
