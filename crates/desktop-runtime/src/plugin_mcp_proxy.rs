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
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use vibex_agent::PluginMcpProxyConfig;
use vibex_config_switch::PluginConfigService;
use vibex_core::{PluginId, VibexError, VibexResult};

const MAX_REQUEST_BYTES: usize = 4 * 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(30);
const CLIENT_READ_TIMEOUT: Duration = Duration::from_secs(15);

/// Running handle for the authority-owned loopback plugin MCP auth proxy.
pub struct PluginMcpProxyHandle {
    pub config: PluginMcpProxyConfig,
    shutdown_tx: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl PluginMcpProxyHandle {
    pub fn config(&self) -> PluginMcpProxyConfig {
        self.config.clone()
    }

    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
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
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(UPSTREAM_TIMEOUT)
        .user_agent("Vibex-Plugin-MCP-Proxy/0.2")
        .build()
        .map_err(|err| {
            VibexError::process(
                "plugin_mcp_proxy_client_failed",
                format!("failed to build plugin MCP proxy HTTP client: {err}"),
            )
        })?;

    let state = Arc::new(ProxyState {
        home_dir,
        db_path,
        bearer_token: bearer_token.clone(),
        http,
    });
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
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
            }
            headers.push((name, val));
        }
    }

    let mut body = buf[(header_end + 4)..].to_vec();
    while body.len() < content_length {
        let remaining = content_length - body.len();
        let to_read = remaining.min(tmp.len());
        let read_res =
            tokio::time::timeout(CLIENT_READ_TIMEOUT, stream.read(&mut tmp[..to_read])).await;
        match read_res {
            Ok(Ok(0)) => break,
            Ok(Ok(n)) => body.extend_from_slice(&tmp[..n]),
            Ok(Err(err)) => return Err(("400 Bad Request", format!("body read failed: {err}"))),
            Err(_) => return Err(("408 Request Timeout", "request body timeout".to_owned())),
        }
    }
    body.truncate(content_length);

    Ok(ParsedHttpRequest {
        method,
        target,
        headers,
        body,
    })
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

    let mut upstream_resp = match builder.send().await {
        Ok(resp) => resp,
        Err(err) => {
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
        if matches!(name.as_str(), "mcp-session-id" | "x-request-id")
            && let Ok(val) = v.to_str()
        {
            passthrough_headers.push((k.as_str().to_owned(), val.to_owned()));
        }
    }

    let mut resp_body = Vec::new();
    while let Ok(Some(chunk)) = upstream_resp.chunk().await {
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
}
