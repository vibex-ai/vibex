//! Host-signed, secret-injected HTTP proxy (`vibex.http.request`) for sandboxed
//! `nsh(js)` connector plugins.
//!
//! Security invariants:
//! - Enforces `EffectivePluginGrants` (`network.http` host + method + pathPrefix
//!   rules, or `network.hosts`) on the host side before issuing any request.
//! - Rejects non-HTTPS and loopback/private/link-local targets unless the plugin
//!   is local-dev with explicit local network ceiling enabled.
//! - Disables cross-origin redirects (`redirect::Policy::none()`) so injected
//!   Authorization headers can never leak to an unapproved redirect target.
//! - Resolves `${secret:<key>}`, `${setting:<key>}`, and `${oauth:access_token}`
//!   placeholders exclusively inside Rust on the host; plaintext secrets never
//!   enter the QuickJS sandbox and are scrubbed from error diagnostics.

use std::path::Path;
use std::time::Duration;

use reqwest::Method;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Map, Value, json};
use url::Url;
use vibex_config_switch::PluginConfigService;
use vibex_core::{PluginId, PluginOAuthContribution, is_valid_plugin_public_https_url};

use super::sandbox::EffectivePluginGrants;

const MAX_PROXY_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_PROXY_BODY_BYTES: usize = 1024 * 1024;
const DEFAULT_TIMEOUT_MS: u64 = 15_000;
const MAX_TIMEOUT_MS: u64 = 30_000;

/// Errors returned when reading an HTTP response body under a strict byte cap.
#[derive(Debug)]
pub(crate) enum BoundedBodyError {
    TooLarge { max_bytes: usize },
    Read(reqwest::Error),
}

/// Reads a `reqwest::Response` body in streaming chunks while strictly
/// enforcing `max_bytes`.
///
/// Rejects responses upfront if `Content-Length` exceeds `max_bytes`, and
/// streams via `response.chunk().await` aborting immediately as soon as
/// `buf.len() + chunk.len() > max_bytes` without ever buffering past the cap.
pub(crate) async fn read_bounded_response_bytes(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, BoundedBodyError> {
    if let Some(content_length) = response.content_length()
        && content_length > max_bytes as u64
    {
        return Err(BoundedBodyError::TooLarge { max_bytes });
    }
    let initial_cap = response
        .content_length()
        .and_then(|len| usize::try_from(len).ok())
        .map_or(0, |len| len.min(max_bytes).min(64 * 1024));
    let mut buf = Vec::with_capacity(initial_cap);
    while let Some(chunk) = response.chunk().await.map_err(BoundedBodyError::Read)? {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(BoundedBodyError::TooLarge { max_bytes });
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

/// Reads a `reqwest::Response` body as UTF-8 text (lossy) under a strict
/// streaming byte cap.
pub(crate) async fn read_bounded_response_text(
    response: reqwest::Response,
    max_bytes: usize,
) -> Result<String, BoundedBodyError> {
    let bytes = read_bounded_response_bytes(response, max_bytes).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

async fn read_proxy_response_bytes(
    response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    read_bounded_response_bytes(response, max_bytes)
        .await
        .map_err(|err| match err {
            BoundedBodyError::TooLarge { max_bytes } => {
                format!("network/response_too_large: response exceeded {max_bytes} bytes")
            }
            BoundedBodyError::Read(read_err) => {
                format!("network/read_body_failed: {read_err}")
            }
        })
}

/// Matches `host` against an exact host or leading-wildcard pattern (`*.example.com`).
///
/// Security guards:
/// - Bare `*` and TLD-only wildcards such as `*.com` (suffix without `.`) are rejected.
/// - `*.example.com` matches `api.example.com` and `a.b.example.com`, but NEVER
///   matches bare `example.com` or suffix-spoofed `evilexample.com`.
pub fn host_matches_pattern(pattern: &str, host: &str) -> bool {
    let pat = pattern.trim().trim_end_matches('.').to_ascii_lowercase();
    let target = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if pat.is_empty() || target.is_empty() {
        return false;
    }
    if let Some(suffix) = pat.strip_prefix("*.") {
        if suffix.is_empty() || !suffix.contains('.') || suffix.contains('*') {
            return false;
        }
        return target.len() > suffix.len() + 1
            && target.ends_with(suffix)
            && target.as_bytes()[target.len() - suffix.len() - 1] == b'.';
    }
    if pat.contains('*') {
        return false;
    }
    pat == target
}

/// Checks whether `(host, method, path)` is permitted by `grants`.
pub fn is_http_request_allowed(
    grants: &EffectivePluginGrants,
    host: &str,
    method: &str,
    path: &str,
) -> bool {
    let host_lc = host.trim().to_ascii_lowercase();
    let method_uc = method.trim().to_ascii_uppercase();
    if grants
        .allowed_http_hosts
        .iter()
        .any(|allowed| host_matches_pattern(allowed, &host_lc))
    {
        return true;
    }
    for rule in &grants.allowed_http_rules {
        if !host_matches_pattern(&rule.host, &host_lc) {
            continue;
        }
        let method_ok = rule.methods.is_empty()
            || rule
                .methods
                .iter()
                .any(|m| m.eq_ignore_ascii_case(&method_uc));
        if !method_ok {
            continue;
        }
        let path_ok = rule.path_prefixes.is_empty()
            || rule
                .path_prefixes
                .iter()
                .any(|prefix| path.starts_with(prefix.as_str()));
        if path_ok {
            return true;
        }
    }
    false
}

/// Executes a capability-gated, secret-injected HTTP request on behalf of a
/// plugin and returns a structured `{ status, ok, headers, body, json }` JSON
/// object.
pub async fn execute_plugin_http_request(
    home_dir: Option<&Path>,
    plugin_id: &PluginId,
    grants: &EffectivePluginGrants,
    oauth: Option<&PluginOAuthContribution>,
    params: &Value,
) -> Result<Value, String> {
    let raw_url = params
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "validation/missing_url: `url` string is required".to_owned())?;

    if !is_valid_plugin_public_https_url(raw_url) {
        return Err(
            "permission/plugin_network_denied: `url` must be a public https:// URL without credentials or private/loopback host"
                .to_owned(),
        );
    }

    let parsed = Url::parse(raw_url)
        .map_err(|err| format!("validation/invalid_url: failed to parse url: {err}"))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| "validation/invalid_url: URL has no host".to_owned())?;
    let method_str = params
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("GET")
        .trim()
        .to_ascii_uppercase();
    let method = Method::from_bytes(method_str.as_bytes()).map_err(|_| {
        format!("validation/invalid_method: unsupported HTTP method `{method_str}`")
    })?;

    if !is_http_request_allowed(grants, host, &method_str, parsed.path()) {
        return Err(format!(
            "permission/plugin_network_denied: `{method_str} {host}{}` is not allowed by approved network capabilities",
            parsed.path()
        ));
    }

    let uses_oauth = params
        .get("headers")
        .and_then(Value::as_object)
        .is_some_and(|headers| {
            headers
                .values()
                .filter_map(Value::as_str)
                .any(|v| v.contains("${oauth:"))
        });
    if uses_oauth && let (Some(dir), Some(oauth_cfg)) = (home_dir, oauth) {
        super::oauth::ensure_fresh_plugin_oauth_access_token(dir, plugin_id, oauth_cfg).await?;
    }

    let service = home_dir.map(|dir| PluginConfigService::new(dir, dir.join("vibex.db")));

    // Collect resolved secret snippets so any accidental echo in errors can be scrubbed.
    let mut resolved_secrets: Vec<String> = Vec::new();
    let mut header_map = HeaderMap::new();
    if let Some(headers_obj) = params.get("headers").and_then(Value::as_object) {
        for (raw_name, raw_val) in headers_obj {
            let Some(val_tmpl) = raw_val.as_str() else {
                continue;
            };
            let resolved = if val_tmpl.contains("${") {
                if let Some(svc) = &service {
                    let expanded = svc
                        .resolve_plugin_template_string(plugin_id, val_tmpl)
                        .unwrap_or_default();
                    if val_tmpl.contains("${secret:") || val_tmpl.contains("${oauth:") {
                        if expanded.trim().is_empty()
                            || expanded.trim() == "Bearer"
                            || expanded.trim().ends_with("Bearer")
                        {
                            return Err(format!(
                                "auth/missing_credential: required credential for header `{raw_name}` is not configured"
                            ));
                        }
                        resolved_secrets.push(expanded.clone());
                    }
                    expanded
                } else {
                    return Err(
                        "auth/missing_credential: host secret store is unavailable".to_owned()
                    );
                }
            } else {
                val_tmpl.to_owned()
            };

            if resolved.chars().any(char::is_control) {
                return Err(format!(
                    "validation/invalid_header: header `{raw_name}` contains control characters"
                ));
            }
            let name = HeaderName::from_bytes(raw_name.trim().as_bytes()).map_err(|_| {
                format!("validation/invalid_header: invalid header name `{raw_name}`")
            })?;
            let value = HeaderValue::from_str(&resolved).map_err(|_| {
                format!("validation/invalid_header: invalid value for header `{raw_name}`")
            })?;
            header_map.insert(name, value);
        }
    }

    let body_bytes: Option<Vec<u8>> = match params.get("body") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            if s.len() > MAX_PROXY_BODY_BYTES {
                return Err(format!(
                    "validation/body_too_large: request body exceeds {MAX_PROXY_BODY_BYTES} bytes"
                ));
            }
            Some(s.as_bytes().to_vec())
        }
        Some(other) => {
            let bytes = serde_json::to_vec(other)
                .map_err(|err| format!("validation/invalid_body: {err}"))?;
            if bytes.len() > MAX_PROXY_BODY_BYTES {
                return Err(format!(
                    "validation/body_too_large: request body exceeds {MAX_PROXY_BODY_BYTES} bytes"
                ));
            }
            if !header_map.contains_key(reqwest::header::CONTENT_TYPE) {
                header_map.insert(
                    reqwest::header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                );
            }
            Some(bytes)
        }
    };

    let timeout_ms = params
        .get("timeoutMs")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_TIMEOUT_MS)
        .clamp(1_000, MAX_TIMEOUT_MS);

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_millis(timeout_ms))
        .user_agent("Vibex-Plugin-Proxy/0.2")
        .build()
        .map_err(|err| format!("network/client_init_failed: {err}"))?;

    let mut req_builder = client.request(method, parsed).headers(header_map);
    if let Some(body) = body_bytes {
        req_builder = req_builder.body(body);
    }

    let resp = req_builder.send().await.map_err(|err| {
        let mut msg = format!("network/request_failed: {err}");
        for secret in &resolved_secrets {
            if secret.len() >= 6 {
                msg = msg.replace(secret, "[REDACTED]");
            }
        }
        msg
    })?;

    let status = resp.status().as_u16();
    let ok = resp.status().is_success();
    let mut resp_headers = Map::new();
    for (k, v) in resp.headers() {
        let name = k.as_str().to_ascii_lowercase();
        if matches!(name.as_str(), "set-cookie" | "authorization") {
            continue;
        }
        if let Ok(s) = v.to_str() {
            resp_headers.insert(name, Value::String(s.to_owned()));
        }
    }

    let bytes = read_proxy_response_bytes(resp, MAX_PROXY_RESPONSE_BYTES).await?;

    let text = String::from_utf8_lossy(&bytes).into_owned();
    let parsed_json = serde_json::from_str::<Value>(&text).ok();

    Ok(json!({
        "status": status,
        "ok": ok,
        "headers": Value::Object(resp_headers),
        "body": text,
        "json": parsed_json,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use vibex_core::PluginHttpRule;

    #[test]
    fn host_matches_pattern_handles_exact_and_safe_wildcards() {
        assert!(host_matches_pattern("api.github.com", "API.GITHUB.COM"));
        assert!(host_matches_pattern("*.github.com", "api.github.com"));
        assert!(host_matches_pattern(
            "*.github.com",
            "uploads.api.github.com"
        ));

        // Must NOT match bare domain, suffix spoof, or TLD/broad wildcards.
        assert!(!host_matches_pattern("*.github.com", "github.com"));
        assert!(!host_matches_pattern("*.github.com", "evilgithub.com"));
        assert!(!host_matches_pattern("*.com", "api.com"));
        assert!(!host_matches_pattern("*", "api.github.com"));
        assert!(!host_matches_pattern("api.*.com", "api.github.com"));
    }

    #[test]
    fn is_http_request_allowed_respects_wildcard_rules_methods_and_prefixes() {
        let grants = EffectivePluginGrants {
            clipboard: false,
            notifications: false,
            max_windows: 0,
            allowed_host_rpcs: BTreeSet::new(),
            allowed_http_hosts: vec!["*.linear.app".to_owned()],
            allowed_http_rules: vec![PluginHttpRule {
                host: "*.github.com".to_owned(),
                methods: vec!["GET".to_owned(), "POST".to_owned()],
                path_prefixes: vec!["/repos/".to_owned()],
            }],
            allowed_sockets: Vec::new(),
            allowed_open_url_schemes: Vec::new(),
            has_own_mcp_servers: false,
            granted_keys: BTreeSet::new(),
        };

        assert!(is_http_request_allowed(
            &grants,
            "api.linear.app",
            "POST",
            "/graphql"
        ));
        assert!(!is_http_request_allowed(
            &grants,
            "linear.app",
            "POST",
            "/graphql"
        ));
        assert!(is_http_request_allowed(
            &grants,
            "api.github.com",
            "GET",
            "/repos/vibex/vibex"
        ));
        assert!(!is_http_request_allowed(
            &grants,
            "api.github.com",
            "DELETE",
            "/repos/vibex/vibex"
        ));
        assert!(!is_http_request_allowed(
            &grants,
            "api.github.com",
            "GET",
            "/user"
        ));
    }

    async fn spawn_raw_http_server<F, Fut>(handler: F) -> String
    where
        F: FnOnce(tokio::net::TcpStream) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local test listener");
        let addr = listener.local_addr().expect("listener addr");
        tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                handler(stream).await;
            }
        });
        format!("http://{addr}/")
    }

    async fn write_chunk(stream: &mut tokio::net::TcpStream, data: &[u8]) -> std::io::Result<()> {
        use tokio::io::AsyncWriteExt as _;
        let header = format!("{:x}\r\n", data.len());
        stream.write_all(header.as_bytes()).await?;
        stream.write_all(data).await?;
        stream.write_all(b"\r\n").await?;
        stream.flush().await
    }

    #[tokio::test]
    async fn bounded_proxy_reader_aborts_oversized_chunked_stream_immediately() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let hold = std::sync::Arc::new(tokio::sync::Notify::new());
        let hold_server = hold.clone();
        let url = spawn_raw_http_server(move |mut stream| async move {
            let mut req_buf = [0u8; 1024];
            let _ = stream.read(&mut req_buf).await;
            let _ = stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: text/plain\r\n\r\n",
                )
                .await;
            // Stream past the 2 MiB proxy cap in 16 KiB chunks and NEVER send
            // the terminating `0\r\n\r\n` chunk; a buffering reader would hang
            // waiting for EOF, whereas the streaming reader must abort immediately.
            let chunk = vec![b'a'; 16 * 1024];
            let chunks_needed = (MAX_PROXY_RESPONSE_BYTES / chunk.len()) + 2;
            for _ in 0..chunks_needed {
                if write_chunk(&mut stream, &chunk).await.is_err() {
                    break;
                }
            }
            hold_server.notified().await;
        })
        .await;

        let client = reqwest::Client::new();
        let resp = client
            .get(&url)
            .send()
            .await
            .expect("connect to test server");
        assert_eq!(resp.content_length(), None);

        let err = tokio::time::timeout(
            Duration::from_secs(3),
            read_proxy_response_bytes(resp, MAX_PROXY_RESPONSE_BYTES),
        )
        .await
        .expect("streaming cap must abort before server closes stream")
        .expect_err("oversized chunked response must be rejected");
        hold.notify_one();
        assert!(
            err.starts_with("network/response_too_large:"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn bounded_proxy_reader_rejects_oversized_content_length_upfront() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let hold = std::sync::Arc::new(tokio::sync::Notify::new());
        let hold_server = hold.clone();
        let oversized_len = MAX_PROXY_RESPONSE_BYTES + 1;
        let url = spawn_raw_http_server(move |mut stream| async move {
            let mut req_buf = [0u8; 1024];
            let _ = stream.read(&mut req_buf).await;
            let headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {oversized_len}\r\nContent-Type: text/plain\r\n\r\n"
            );
            let _ = stream.write_all(headers.as_bytes()).await;
            let _ = stream.flush().await;
            // Send zero body bytes and hold open: upfront Content-Length check must fail immediately.
            hold_server.notified().await;
        })
        .await;

        let client = reqwest::Client::new();
        let resp = client
            .get(&url)
            .send()
            .await
            .expect("connect to test server");
        let err = tokio::time::timeout(
            Duration::from_secs(2),
            read_proxy_response_bytes(resp, MAX_PROXY_RESPONSE_BYTES),
        )
        .await
        .expect("upfront Content-Length check must abort immediately")
        .expect_err("oversized Content-Length must be rejected");
        hold.notify_one();
        assert!(
            err.starts_with("network/response_too_large:"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn bounded_proxy_reader_allows_exact_cap_and_rejects_one_byte_over() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let cap = 4096usize;
        let url_exact = spawn_raw_http_server(move |mut stream| async move {
            let mut req_buf = [0u8; 1024];
            let _ = stream.read(&mut req_buf).await;
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
                .await;
            let _ = write_chunk(&mut stream, &[b'x'; 2048]).await;
            let _ = write_chunk(&mut stream, &[b'y'; 2048]).await;
            let _ = stream.write_all(b"0\r\n\r\n").await;
            let _ = stream.flush().await;
        })
        .await;

        let client = reqwest::Client::new();
        let resp = client.get(&url_exact).send().await.expect("exact response");
        let bytes = read_proxy_response_bytes(resp, cap)
            .await
            .expect("exact cap should succeed");
        assert_eq!(bytes.len(), cap);

        let url_over = spawn_raw_http_server(move |mut stream| async move {
            let mut req_buf = [0u8; 1024];
            let _ = stream.read(&mut req_buf).await;
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
                .await;
            let _ = write_chunk(&mut stream, &[b'x'; 2048]).await;
            let _ = write_chunk(&mut stream, &[b'y'; 2049]).await;
            let _ = stream.write_all(b"0\r\n\r\n").await;
            let _ = stream.flush().await;
        })
        .await;

        let resp_over = client.get(&url_over).send().await.expect("over response");
        let err = read_proxy_response_bytes(resp_over, cap)
            .await
            .expect_err("cap + 1 must fail");
        assert!(
            err.starts_with("network/response_too_large:"),
            "unexpected error: {err}"
        );
    }
}
