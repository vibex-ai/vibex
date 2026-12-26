//! Loopback HTTP/SSE authentication reverse proxy for plugin-contributed
//! `contributes.mcpServers` (P0-1).
//!
//! When an Agent session attaches a plugin-owned HTTP/SSE MCP server,
//! `AgentManager` rewrites its upstream URL to this authority-owned loopback
//! endpoint (`http://127.0.0.1:<port>/mcp/plugin/<plugin_id>/<server_id>`)
//! authenticated with a per-runtime random bearer token.
//!
//! On every incoming request, this proxy:
//! 1. Verifies the per-runtime bearer token in constant time;
//! 2. Resolves the plugin's declared upstream URL and headers via
//!    [`PluginConfigService::resolve_plugin_mcp_http_target`], refreshing
//!    expired OAuth 2.0 access tokens and injecting Keychain secrets strictly
//!    in host memory;
//! 3. Forwards the request to the upstream HTTPS MCP endpoint with redirects
//!    disabled and relays the response back to the Agent.
//!
//! Plaintext plugin secrets and OAuth tokens therefore NEVER persist inside
//! SQLite `mcp_servers` rows or third-party Agent CLI config files.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use vibex_agent::PluginMcpProxyConfig;
use vibex_config_switch::PluginConfigService;
use vibex_core::{PluginId, VibexError, VibexResult};

const MAX_REQUEST_BYTES: usize = 4 * 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const UPSTREAM_HEADERS_TIMEOUT: Duration = Duration::from_secs(30);
const UPSTREAM_BODY_TIMEOUT: Duration = Duration::from_secs(30);
const SSE_IDLE_CHUNK_TIMEOUT: Duration = Duration::from_secs(300);
const CLIENT_READ_TIMEOUT: Duration = Duration::from_secs(15);

/// Running handle for the authority-owned loopback plugin MCP auth proxy.
pub struct PluginMcpProxyHandle {
    pub config: PluginMcpProxyConfig,
    shutdown_tx: Option<watch::Sender<bool>>,
    task: JoinHandle<()>,
}

impl PluginMcpProxyHandle {
    pub fn config(&self) -> PluginMcpProxyConfig {
        self.config.clone()
    }

    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(true);
        }
        let _ = self.task.await;
    }
}

#[derive(Clone)]
struct ProxyState {
    home_dir: PathBuf,
    db_path: PathBuf,
    bearer_token: String,
    http: reqwest::Client,
    shutdown_rx: watch::Receiver<bool>,
}

/// Spawns the loopback HTTP/SSE MCP authentication proxy on `127.0.0.1:0`.
pub async fn spawn_plugin_mcp_auth_proxy(
    home_dir: PathBuf,
    db_path: PathBuf,
) -> VibexResult<PluginMcpProxyHandle> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.map_err(|err| {
        VibexError::process(
            "plugin_mcp_proxy_bind_failed",
            format!("failed to bind plugin MCP loopback proxy: {err}"),
        )
    })?;
    let addr = listener.local_addr().map_err(|err| {
        VibexError::process(
            "plugin_mcp_proxy_addr_failed",
            format!("failed to resolve plugin MCP loopback proxy address: {err}"),
        )
    })?;

    let bearer_token = format!(
        "vbx_pmcp_{}{}",
        vibex_core::RequestId::new()
            .as_str()
            .trim_start_matches("request_"),
        vibex_core::RequestId::new()
            .as_str()
            .trim_start_matches("request_")
    );
    // Do NOT set a total request `.timeout(...)` on the shared client: long-lived
    // Streamable HTTP / SSE MCP connections stay open for minutes. Instead, enforce
    // explicit per-phase timeouts on headers, buffered non-SSE bodies, and SSE idle gaps.
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .user_agent("Vibex-Plugin-MCP-Proxy/0.2")
        .build()
        .map_err(|err| {
            VibexError::process(
                "plugin_mcp_proxy_client_failed",
                format!("failed to build plugin MCP proxy HTTP client: {err}"),
            )
        })?;

    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let state = Arc::new(ProxyState {
        home_dir,
        db_path,
        bearer_token: bearer_token.clone(),
        http,
        shutdown_rx: shutdown_rx.clone(),
    });

    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else {
                        break;
                    };
                    let state = Arc::clone(&state);
                    tokio::spawn(async move {
                        handle_proxy_connection(stream, state).await;
                    });
                }
            }
        }
    });

    Ok(PluginMcpProxyHandle {
        config: PluginMcpProxyConfig {
            base_url: format!("http://127.0.0.1:{}", addr.port()),
            bearer_token,
        },
        shutdown_tx: Some(shutdown_tx),
        task,
    })
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

struct ParsedHttpRequest {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

async fn read_http_request(
    stream: &mut TcpStream,
) -> Result<ParsedHttpRequest, (&'static str, String)> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        let read_res = tokio::time::timeout(CLIENT_READ_TIMEOUT, stream.read(&mut tmp)).await;
        let n = match read_res {
            Ok(Ok(0)) => return Err(("400 Bad Request", "unexpected EOF".to_owned())),
            Ok(Ok(n)) => n,
            Ok(Err(err)) => return Err(("400 Bad Request", format!("read failed: {err}"))),
            Err(_) => return Err(("408 Request Timeout", "request header timeout".to_owned())),
        };
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > 64 * 1024 {
            return Err((
                "431 Request Header Fields Too Large",
                "headers too large".to_owned(),
            ));
        }
    };

    let header_text = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = header_text.split("\r\n");
    let request_line = lines
        .next()
        .ok_or(("400 Bad Request", "missing request line".to_owned()))?;
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or(("400 Bad Request", "missing method".to_owned()))?
        .to_ascii_uppercase();
    let target = parts
        .next()
        .ok_or(("400 Bad Request", "missing target".to_owned()))?
        .to_owned();

    let mut headers = Vec::new();
    let mut content_length: usize = 0;
    let mut is_chunked = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let name = k.trim().to_owned();
            let val = v.trim().to_owned();
            if name.eq_ignore_ascii_case("content-length") {
                content_length = val.parse::<usize>().unwrap_or(0);
                if content_length > MAX_REQUEST_BYTES {
                    return Err((
                        "413 Payload Too Large",
                        "request body exceeds ceiling".to_owned(),
                    ));
                }
            } else if name.eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            }
            headers.push((name, val));
        }
    }

    let body = if is_chunked {
        read_chunked_request_body(stream, buf[(header_end + 4)..].to_vec()).await?
    } else {
        let mut body = buf[(header_end + 4)..].to_vec();
        while body.len() < content_length {
            let remaining = content_length - body.len();
            let to_read = remaining.min(tmp.len());
            let read_res =
                tokio::time::timeout(CLIENT_READ_TIMEOUT, stream.read(&mut tmp[..to_read])).await;
            match read_res {
                Ok(Ok(0)) => break,
                Ok(Ok(n)) => body.extend_from_slice(&tmp[..n]),
                Ok(Err(err)) => {
                    return Err(("400 Bad Request", format!("body read failed: {err}")));
                }
                Err(_) => return Err(("408 Request Timeout", "request body timeout".to_owned())),
            }
        }
        body.truncate(content_length);
        body
    };

    Ok(ParsedHttpRequest {
        method,
        target,
        headers,
        body,
    })
}

async fn read_chunked_request_body(
    stream: &mut TcpStream,
    mut raw: Vec<u8>,
) -> Result<Vec<u8>, (&'static str, String)> {
    let mut decoded = Vec::new();
    let mut tmp = [0u8; 4096];
    let mut cursor = 0usize;

    loop {
        let line_end = loop {
            if let Some(rel) = raw[cursor..].windows(2).position(|w| w == b"\r\n") {
                break cursor + rel;
            }
            let read_res = tokio::time::timeout(CLIENT_READ_TIMEOUT, stream.read(&mut tmp)).await;
            match read_res {
                Ok(Ok(0)) => {
                    return Err(("400 Bad Request", "truncated chunked request".to_owned()));
                }
                Ok(Ok(n)) => raw.extend_from_slice(&tmp[..n]),
                Ok(Err(err)) => {
                    return Err(("400 Bad Request", format!("body read failed: {err}")));
                }
                Err(_) => return Err(("408 Request Timeout", "request body timeout".to_owned())),
            }
            if raw.len() > MAX_REQUEST_BYTES + 64 * 1024 {
                return Err((
                    "413 Payload Too Large",
                    "chunked request body exceeds ceiling".to_owned(),
                ));
            }
        };

        let size_line = String::from_utf8_lossy(&raw[cursor..line_end]);
        let size_hex = size_line.split(';').next().unwrap_or_default().trim();
        let chunk_len = usize::from_str_radix(size_hex, 16)
            .map_err(|_| ("400 Bad Request", "invalid chunk size".to_owned()))?;
        cursor = line_end + 2;
        if chunk_len == 0 {
            break;
        }
        if decoded.len().saturating_add(chunk_len) > MAX_REQUEST_BYTES {
            return Err((
                "413 Payload Too Large",
                "request body exceeds ceiling".to_owned(),
            ));
        }

        let needed = cursor + chunk_len + 2;
        while raw.len() < needed {
            let read_res = tokio::time::timeout(CLIENT_READ_TIMEOUT, stream.read(&mut tmp)).await;
            match read_res {
                Ok(Ok(0)) => return Err(("400 Bad Request", "truncated chunk data".to_owned())),
                Ok(Ok(n)) => raw.extend_from_slice(&tmp[..n]),
                Ok(Err(err)) => {
                    return Err(("400 Bad Request", format!("body read failed: {err}")));
                }
                Err(_) => return Err(("408 Request Timeout", "request body timeout".to_owned())),
            }
        }
        decoded.extend_from_slice(&raw[cursor..(cursor + chunk_len)]);
        cursor += chunk_len + 2;
    }

    Ok(decoded)
}

async fn write_http_response(
    stream: &mut TcpStream,
    status_line: &str,
    content_type: &str,
    extra_headers: &[(String, String)],
    body: &[u8],
) {
    let mut head = format!(
        "HTTP/1.1 {status_line}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        if !k.chars().any(char::is_control) && !v.chars().any(char::is_control) {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body).await;
    let _ = stream.shutdown().await;
}

/// Streams an upstream SSE (`text/event-stream`) or chunked MCP response
/// directly to the Agent client without buffering, flushing each chunk as it
/// arrives and terminating cleanly on EOF, client disconnect, idle timeout, or
/// runtime shutdown.
async fn relay_streaming_response(
    stream: &mut TcpStream,
    status_line: &str,
    content_type: &str,
    extra_headers: &[(String, String)],
    mut upstream_resp: reqwest::Response,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut head = format!(
        "HTTP/1.1 {status_line}\r\nContent-Type: {content_type}\r\nCache-Control: no-cache\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n"
    );
    for (k, v) in extra_headers {
        if !k.eq_ignore_ascii_case("cache-control")
            && !k.chars().any(char::is_control)
            && !v.chars().any(char::is_control)
        {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
    }
    head.push_str("\r\n");
    if stream.write_all(head.as_bytes()).await.is_err() || stream.flush().await.is_err() {
        return;
    }

    loop {
        let next_chunk = tokio::select! {
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    break;
                }
                continue;
            }
            chunk_res = tokio::time::timeout(SSE_IDLE_CHUNK_TIMEOUT, upstream_resp.chunk()) => {
                match chunk_res {
                    Ok(Ok(Some(bytes))) => bytes,
                    Ok(Ok(None)) => {
                        let _ = stream.write_all(b"0\r\n\r\n").await;
                        let _ = stream.flush().await;
                        break;
                    }
                    Ok(Err(_)) | Err(_) => break,
                }
            }
        };
        if next_chunk.is_empty() {
            continue;
        }
        let prefix = format!("{:x}\r\n", next_chunk.len());
        if stream.write_all(prefix.as_bytes()).await.is_err()
            || stream.write_all(&next_chunk).await.is_err()
            || stream.write_all(b"\r\n").await.is_err()
            || stream.flush().await.is_err()
        {
            break;
        }
    }
    let _ = stream.shutdown().await;
}

async fn handle_proxy_connection(mut stream: TcpStream, state: Arc<ProxyState>) {
    let req = match read_http_request(&mut stream).await {
        Ok(req) => req,
        Err((status, msg)) => {
            write_http_response(&mut stream, status, "text/plain", &[], msg.as_bytes()).await;
            return;
        }
    };

    // 1. Constant-time bearer check.
    let expected_auth = format!("Bearer {}", state.bearer_token);
    let provided_auth = req
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
        .map(|(_, v)| v.as_str())
        .unwrap_or_default();
    if !constant_time_eq(provided_auth.as_bytes(), expected_auth.as_bytes()) {
        write_http_response(
            &mut stream,
            "401 Unauthorized",
            "application/json",
            &[],
            br#"{"error":"unauthorized"}"#,
        )
        .await;
        return;
    }

    // 2. Parse `/mcp/plugin/<plugin_id>/<server_id>[?query]`.
    let (path_only, query_opt) = match req.target.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (req.target.as_str(), None),
    };
    let Some(rest) = path_only.strip_prefix("/mcp/plugin/") else {
        write_http_response(
            &mut stream,
            "404 Not Found",
            "application/json",
            &[],
            br#"{"error":"not_found"}"#,
        )
        .await;
        return;
    };
    let Some((plugin_id_raw, server_id)) = rest.split_once('/') else {
        write_http_response(
            &mut stream,
            "404 Not Found",
            "application/json",
            &[],
            br#"{"error":"invalid_target"}"#,
        )
        .await;
        return;
    };
    let Ok(plugin_id) = PluginId::parse(plugin_id_raw) else {
        write_http_response(
            &mut stream,
            "400 Bad Request",
            "application/json",
            &[],
            br#"{"error":"invalid_plugin_id"}"#,
        )
        .await;
        return;
    };
    let server_id_owned = server_id.to_owned();

    // 3. Resolve live upstream URL + freshly refreshed OAuth / Keychain headers.
    let home_dir = state.home_dir.clone();
    let db_path = state.db_path.clone();
    let resolve_res = tokio::task::spawn_blocking(move || {
        let svc = PluginConfigService::new(home_dir, db_path);
        svc.resolve_plugin_mcp_http_target(&plugin_id, &server_id_owned)
    })
    .await;

    let (upstream_base, auth_headers) = match resolve_res {
        Ok(Ok(pair)) => pair,
        Ok(Err(err)) => {
            let body = serde_json::json!({ "error": err.code, "message": err.message }).to_string();
            write_http_response(
                &mut stream,
                "502 Bad Gateway",
                "application/json",
                &[],
                body.as_bytes(),
            )
            .await;
            return;
        }
        Err(_) => {
            write_http_response(
                &mut stream,
                "500 Internal Server Error",
                "application/json",
                &[],
                br#"{"error":"proxy_worker_failed"}"#,
            )
            .await;
            return;
        }
    };

    let upstream_url = match query_opt {
        Some(q) if !q.is_empty() => {
            if upstream_base.contains('?') {
                format!("{upstream_base}&{q}")
            } else {
                format!("{upstream_base}?{q}")
            }
        }
        _ => upstream_base,
    };

    let Ok(method) = reqwest::Method::from_bytes(req.method.as_bytes()) else {
        write_http_response(
            &mut stream,
            "405 Method Not Allowed",
            "application/json",
            &[],
            br#"{"error":"unsupported_method"}"#,
        )
        .await;
        return;
    };

    let mut builder = state.http.request(method, &upstream_url);
    for (k, v) in &req.headers {
        let lower = k.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "host" | "authorization" | "connection" | "content-length" | "transfer-encoding"
        ) {
            continue;
        }
        if let (Ok(name), Ok(val)) = (
            reqwest::header::HeaderName::from_bytes(k.as_bytes()),
            reqwest::header::HeaderValue::from_str(v),
        ) {
            builder = builder.header(name, val);
        }
    }
    // Host-injected secret / OAuth headers always override client-supplied ones.
    for (k, v) in &auth_headers {
        if let (Ok(name), Ok(val)) = (
            reqwest::header::HeaderName::from_bytes(k.as_bytes()),
            reqwest::header::HeaderValue::from_str(v),
        ) {
            builder = builder.header(name, val);
        }
    }
    if !req.body.is_empty() {
        builder = builder.body(req.body);
    }

    let mut upstream_resp =
        match tokio::time::timeout(UPSTREAM_HEADERS_TIMEOUT, builder.send()).await {
            Ok(Ok(resp)) => resp,
            Ok(Err(err)) => {
                let body = serde_json::json!({
                    "error": "upstream_unreachable",
                    "message": err.to_string(),
                })
                .to_string();
                write_http_response(
                    &mut stream,
                    "502 Bad Gateway",
                    "application/json",
                    &[],
                    body.as_bytes(),
                )
                .await;
                return;
            }
            Err(_) => {
                write_http_response(
                    &mut stream,
                    "504 Gateway Timeout",
                    "application/json",
                    &[],
                    br#"{"error":"upstream_headers_timeout"}"#,
                )
                .await;
                return;
            }
        };

    let status_code = upstream_resp.status();
    let status_line = format!(
        "{} {}",
        status_code.as_u16(),
        status_code.canonical_reason().unwrap_or("OK")
    );
    let content_type = upstream_resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_owned();
    let mut passthrough_headers = Vec::new();
    for (k, v) in upstream_resp.headers() {
        let name = k.as_str().to_ascii_lowercase();
        if matches!(
            name.as_str(),
            "mcp-session-id" | "x-request-id" | "mcp-protocol-version" | "cache-control"
        ) && let Ok(val) = v.to_str()
        {
            passthrough_headers.push((k.as_str().to_owned(), val.to_owned()));
        }
    }

    if content_type
        .to_ascii_lowercase()
        .starts_with("text/event-stream")
    {
        relay_streaming_response(
            &mut stream,
            &status_line,
            &content_type,
            &passthrough_headers,
            upstream_resp,
            state.shutdown_rx.clone(),
        )
        .await;
        return;
    }

    let mut resp_body = Vec::new();
    let body_deadline = tokio::time::Instant::now() + UPSTREAM_BODY_TIMEOUT;
    loop {
        let remaining = body_deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            write_http_response(
                &mut stream,
                "504 Gateway Timeout",
                "application/json",
                &[],
                br#"{"error":"upstream_body_timeout"}"#,
            )
            .await;
            return;
        }
        match tokio::time::timeout(remaining, upstream_resp.chunk()).await {
            Ok(Ok(Some(chunk))) => {
                if resp_body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
                    write_http_response(
                        &mut stream,
                        "502 Bad Gateway",
                        "application/json",
                        &[],
                        br#"{"error":"upstream_response_too_large"}"#,
                    )
                    .await;
                    return;
                }
                resp_body.extend_from_slice(&chunk);
            }
            Ok(Ok(None)) => break,
            Ok(Err(err)) => {
                let body = serde_json::json!({
                    "error": "upstream_read_failed",
                    "message": err.to_string(),
                })
                .to_string();
                write_http_response(
                    &mut stream,
                    "502 Bad Gateway",
                    "application/json",
                    &[],
                    body.as_bytes(),
                )
                .await;
                return;
            }
            Err(_) => {
                write_http_response(
                    &mut stream,
                    "504 Gateway Timeout",
                    "application/json",
                    &[],
                    br#"{"error":"upstream_body_timeout"}"#,
                )
                .await;
                return;
            }
        }
    }

    write_http_response(
        &mut stream,
        &status_line,
        &content_type,
        &passthrough_headers,
        &resp_body,
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_eq_compares_safely() {
        assert!(constant_time_eq(b"secret123", b"secret123"));
        assert!(!constant_time_eq(b"secret123", b"secret124"));
        assert!(!constant_time_eq(b"short", b"longer"));
    }

    #[tokio::test]
    async fn relay_streaming_response_forwards_sse_chunks_incrementally() {
        let upstream_listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind upstream");
        let upstream_addr = upstream_listener.local_addr().expect("upstream addr");
        let (release_second_tx, release_second_rx) = tokio::sync::oneshot::channel::<()>();

        let upstream_task = tokio::spawn(async move {
            let (mut sock, _) = upstream_listener.accept().await.expect("accept upstream");
            let mut req_buf = [0u8; 1024];
            let _ = sock.read(&mut req_buf).await;
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
            sock.write_all(head.as_bytes()).await.expect("write head");
            let ev1 = b"event: message\ndata: {\"step\":1}\n\n";
            sock.write_all(format!("{:x}\r\n", ev1.len()).as_bytes())
                .await
                .unwrap();
            sock.write_all(ev1).await.unwrap();
            sock.write_all(b"\r\n").await.unwrap();
            sock.flush().await.unwrap();

            // Wait until the downstream client proves it received event #1 before closing.
            let _ = release_second_rx.await;
            let ev2 = b"event: message\ndata: {\"step\":2}\n\n";
            sock.write_all(format!("{:x}\r\n", ev2.len()).as_bytes())
                .await
                .unwrap();
            sock.write_all(ev2).await.unwrap();
            sock.write_all(b"\r\n0\r\n\r\n").await.unwrap();
            sock.flush().await.unwrap();
        });

        let relay_listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind relay");
        let relay_addr = relay_listener.local_addr().expect("relay addr");
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);

        let relay_task = tokio::spawn(async move {
            let (mut client_stream, _) = relay_listener.accept().await.expect("accept relay");
            let http = reqwest::Client::new();
            let resp = http
                .get(format!("http://{upstream_addr}/sse"))
                .send()
                .await
                .expect("upstream sse connect");
            relay_streaming_response(
                &mut client_stream,
                "200 OK",
                "text/event-stream",
                &[("mcp-session-id".to_owned(), "sess-42".to_owned())],
                resp,
                shutdown_rx,
            )
            .await;
        });

        let mut client = TcpStream::connect(relay_addr).await.expect("connect relay");
        let mut received = Vec::new();
        let mut buf = [0u8; 1024];
        loop {
            let n = tokio::time::timeout(Duration::from_secs(3), client.read(&mut buf))
                .await
                .expect("first SSE event must arrive before upstream closes")
                .expect("read relay");
            assert!(n > 0);
            received.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&received);
            if text.contains("\"step\":1") {
                assert!(text.contains("Transfer-Encoding: chunked"));
                assert!(text.contains("mcp-session-id: sess-42"));
                break;
            }
        }
        // Only after proving incremental delivery of step 1 do we release step 2.
        let _ = release_second_tx.send(());
        let mut rest = Vec::new();
        client.read_to_end(&mut rest).await.expect("read remaining");
        let rest_text = String::from_utf8_lossy(&rest);
        assert!(rest_text.contains("\"step\":2"));

        upstream_task.await.expect("upstream task");
        relay_task.await.expect("relay task");
    }
}
