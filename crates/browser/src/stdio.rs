//! The `--browser-mcp` stdio sidecar.
//!
//! Agents that cannot use HTTP MCP still need a delivery path. For those, the
//! runtime advertises a stdio server whose command is the Vibex binary with
//! `--browser-mcp`, and this module is what that flag runs.
//!
//! Two constraints shape it, both consequences of how stdio MCP works:
//!
//! 1. **The sidecar is spawned by the third-party agent CLI, not by Vibex.**
//!    There is no child handle, no supervisor, no restart, and its stderr
//!    belongs to the agent. It therefore holds no state: every message is
//!    forwarded to the runtime's loopback endpoint, where the actual browser
//!    service lives.
//! 2. **One malformed message must not kill the process.** The runtime's own
//!    delegation sidecar exits on a bad frame; that failure mode would take the
//!    whole browser tool surface down with it, so this bridge answers with a
//!    JSON-RPC error and keeps reading.

use std::io::BufReader;
use std::time::Duration;

use serde_json::{Value, json};

use crate::http::forward_to_endpoint;
use crate::mcp::{read_stdio_message, write_stdio_message};

/// Environment variable carrying the runtime MCP endpoint URL.
pub const BROWSER_MCP_ENDPOINT_ENV: &str = "VIBEX_BROWSER_MCP_ENDPOINT";
/// Environment variable carrying the session-scoped bearer token.
pub const BROWSER_MCP_TOKEN_ENV: &str = "VIBEX_BROWSER_MCP_TOKEN";

fn build_loopback_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|error| format!("failed to build the browser MCP HTTP client: {error}"))
}

fn validate_loopback_mcp_endpoint(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("the browser MCP endpoint must not be empty".to_string());
    }
    let url = reqwest::Url::parse(trimmed)
        .map_err(|error| format!("the browser MCP endpoint is not a valid URL: {error}"))?;
    if url.scheme() != "http" {
        return Err("the browser MCP endpoint must use the http:// scheme".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("the browser MCP endpoint must not include credentials".to_string());
    }
    let Some(port) = url.port() else {
        return Err("the browser MCP endpoint must specify an explicit port".to_string());
    };
    if port == 0 {
        return Err("the browser MCP endpoint must specify a non-zero port".to_string());
    }
    let is_loopback_host = match url.host_str() {
        Some(host) if host.eq_ignore_ascii_case("localhost") => true,
        Some(host) => match host
            .strip_prefix('[')
            .and_then(|value| value.strip_suffix(']'))
            .unwrap_or(host)
            .parse::<std::net::IpAddr>()
        {
            Ok(std::net::IpAddr::V4(addr)) => addr == std::net::Ipv4Addr::LOCALHOST,
            Ok(std::net::IpAddr::V6(addr)) => addr == std::net::Ipv6Addr::LOCALHOST,
            Err(_) => false,
        },
        None => false,
    };
    if !is_loopback_host {
        return Err("the browser MCP endpoint must target a loopback host".to_string());
    }
    Ok(url.to_string())
}

/// Runs the stdio bridge until stdin closes.
///
/// Returns `Err` only for a fatal setup problem; per-message failures are
/// reported to the client and the loop continues.
pub fn run_browser_mcp_stdio() -> Result<(), String> {
    let endpoint = std::env::var(BROWSER_MCP_ENDPOINT_ENV)
        .map_err(|_| format!("{BROWSER_MCP_ENDPOINT_ENV} is not set"))?;
    let token = std::env::var(BROWSER_MCP_TOKEN_ENV)
        .map_err(|_| format!("{BROWSER_MCP_TOKEN_ENV} is not set"))?;
    if endpoint.trim().is_empty() || token.trim().is_empty() {
        return Err("the browser MCP endpoint and token must not be empty".to_string());
    }
    let endpoint = validate_loopback_mcp_endpoint(&endpoint)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("failed to start the browser MCP runtime: {error}"))?;
    let client = build_loopback_client()?;

    let stdin = std::io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let stdout = std::io::stdout();
    let mut writer = stdout.lock();

    loop {
        let message = match read_stdio_message(&mut reader) {
            Ok(Some(message)) => message,
            Ok(None) => return Ok(()),
            Err(error) => {
                // A read error is the one case where the transport itself is
                // broken; there is nothing left to answer on.
                return Err(format!("failed to read a browser MCP message: {error}"));
            }
        };
        let value: Value = match serde_json::from_slice(&message) {
            Ok(value) => value,
            Err(error) => {
                // Keep serving: a single bad frame is the client's problem, not
                // a reason to take the tool surface down.
                let _ = write_stdio_message(
                    &mut writer,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32700, "message": format!("parse error: {error}") },
                    }),
                );
                continue;
            }
        };
        let is_notification = value.get("id").is_none();
        let response = runtime.block_on(forward_to_endpoint(&client, &endpoint, &token, &value));
        match response {
            Ok(Some(response)) => {
                if let Err(error) = write_stdio_message(&mut writer, &response) {
                    return Err(format!("failed to write a browser MCP response: {error}"));
                }
            }
            Ok(None) => {
                // Notifications are acknowledged by the endpoint with 202 and
                // produce no reply.
                let _ = is_notification;
            }
            Err(error) => {
                if is_notification {
                    continue;
                }
                let id = value.get("id").cloned().unwrap_or(Value::Null);
                let _ = write_stdio_message(
                    &mut writer,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32000, "message": error.message },
                    }),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_variable_names_are_stable() {
        assert_eq!(BROWSER_MCP_ENDPOINT_ENV, "VIBEX_BROWSER_MCP_ENDPOINT");
        assert_eq!(BROWSER_MCP_TOKEN_ENV, "VIBEX_BROWSER_MCP_TOKEN");
    }

    #[test]
    fn loopback_http_client_disables_proxy() {
        assert!(build_loopback_client().is_ok());
        let prod_source = include_str!("stdio.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap_or_default();
        assert!(prod_source.contains(".no_proxy()"));
        assert!(prod_source.contains(".connect_timeout(Duration::from_secs(10))"));
        assert!(prod_source.contains(".redirect(reqwest::redirect::Policy::none())"));
    }

    #[test]
    fn validate_loopback_mcp_endpoint_enforces_strict_http_loopback() {
        for valid in [
            "http://127.0.0.1:4321/mcp",
            "http://localhost:4321/mcp",
            "http://[::1]:4321/mcp",
            "  http://LOCALHOST:4321/mcp  ",
        ] {
            assert!(
                validate_loopback_mcp_endpoint(valid).is_ok(),
                "{valid} should be accepted"
            );
        }
        for invalid in [
            "",
            "http://evil.example:4321/mcp",
            "https://evil.example/mcp",
            "https://127.0.0.1:4321/mcp",
            "http://127.0.0.1.evil.com:4321/mcp",
            "http://user:pass@127.0.0.1:4321/mcp",
            "http://user@127.0.0.1:4321/mcp",
            "http://localhost/mcp",
            "http://127.0.0.1:0/mcp",
            "http://[::1]:0/mcp",
            "http://127.0.0.2:4321/mcp",
        ] {
            assert!(
                validate_loopback_mcp_endpoint(invalid).is_err(),
                "{invalid} should be rejected"
            );
        }
    }

    #[tokio::test]
    async fn loopback_http_client_does_not_follow_redirects() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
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

        let client = build_loopback_client().expect("build loopback client");
        let err = forward_to_endpoint(
            &client,
            &format!("http://{redirect_addr}/mcp"),
            "btok_secret",
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }),
        )
        .await
        .expect_err("302 redirect must not be followed");
        assert_eq!(err.code, "browser_mcp_forward_rejected");

        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            target_hits.load(Ordering::SeqCst),
            0,
            "redirect target must receive 0 requests"
        );

        redirect_task.abort();
        target_task.abort();
    }

    #[test]
    fn a_parse_error_produces_a_json_rpc_error_frame() {
        let mut buffer = Vec::new();
        write_stdio_message(
            &mut buffer,
            &json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": "parse error" },
            }),
        )
        .unwrap();
        let text = String::from_utf8(buffer).unwrap();
        assert!(text.ends_with('\n'));
        let parsed: Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(parsed["error"]["code"], -32700);
    }

    #[test]
    fn the_bridge_reads_both_framings() {
        // Newline-delimited.
        let mut reader = BufReader::new(std::io::Cursor::new(b"{\"id\":1}\n".to_vec()));
        assert!(read_stdio_message(&mut reader).unwrap().is_some());
        // Content-Length.
        let payload = b"{\"id\":2}";
        let framed: Vec<u8> = format!("Content-Length: {}\r\n\r\n", payload.len())
            .into_bytes()
            .into_iter()
            .chain(payload.iter().copied())
            .collect();
        let mut reader = BufReader::new(std::io::Cursor::new(framed));
        assert!(read_stdio_message(&mut reader).unwrap().is_some());
    }
}
