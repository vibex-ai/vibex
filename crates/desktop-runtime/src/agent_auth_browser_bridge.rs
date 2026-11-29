use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use reqwest::header::{HeaderName, HeaderValue};
use url::{Host, Url};
use vibex_core::{
    AgentAuthBrowserHandoff, AgentAuthCallbackForwardRequest, AgentAuthCallbackForwardResponse,
    AgentAuthenticationOperationId, VibexError, VibexResult, unix_timestamp_ms,
};

const CAPTURE_POLL_INTERVAL: Duration = Duration::from_millis(150);
const MAX_CAPTURED_URL_BYTES: usize = 16 * 1024;
const MAX_CALLBACK_REQUEST_BODY_BYTES: usize = 512 * 1024;
const MAX_CALLBACK_RESPONSE_BODY_BYTES: usize = 2 * 1024 * 1024;
const CALLBACK_FORWARD_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_REDIRECT_EXTRACT_DEPTH: usize = 2;

const REDIRECT_QUERY_KEYS: &[&str] = &[
    "redirect_uri",
    "redirect_url",
    "callback_url",
    "callback",
    "return_to",
    "next",
    "continue",
    "continue_url",
    "login_redirect_uri",
    "success_url",
];

const BROWSER_ENV_UNSETS: &[&str] = &[
    "XDG_CURRENT_DESKTOP",
    "DESKTOP_SESSION",
    "GNOME_DESKTOP_SESSION_ID",
    "KDE_FULL_SESSION",
    "MATE_DESKTOP_SESSION_ID",
    "SSH_CONNECTION",
    "SSH_CLIENT",
    "SSH_TTY",
    "CI",
    "DEBIAN_FRONTEND",
    "NO_BROWSER",
    "NO_OPEN_BROWSER",
    "GEMINI_CLI_NO_BROWSER",
];

#[cfg(unix)]
const UNIX_BROWSER_SHIM_NAMES: &[&str] = &[
    "vibex-browser-shim",
    "xdg-open",
    "open",
    "gio",
    "sensible-browser",
    "x-www-browser",
    "gnome-open",
    "kde-open",
];

#[derive(Debug, Default)]
struct ActiveHandoffEntry {
    latest: Option<AgentAuthBrowserHandoff>,
    allowed_callback_ports: BTreeSet<u16>,
    sequence: u64,
}

/// In-memory registry of intercepted browser-launch handoffs for active Agent
/// authentication operations. Never persisted to SQLite so OAuth URLs, PKCE
/// states, and loopback ports remain strictly ephemeral.
#[derive(Debug, Default)]
pub struct BrowserHandoffRegistry {
    entries: Mutex<BTreeMap<AgentAuthenticationOperationId, ActiveHandoffEntry>>,
}

impl BrowserHandoffRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_operation(&self, operation_id: &AgentAuthenticationOperationId) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.entry(operation_id.clone()).or_default();
        }
    }

    pub fn remove_operation(&self, operation_id: &AgentAuthenticationOperationId) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.remove(operation_id);
        }
    }

    pub fn latest(
        &self,
        operation_id: &AgentAuthenticationOperationId,
    ) -> Option<AgentAuthBrowserHandoff> {
        self.entries
            .lock()
            .ok()
            .and_then(|entries| entries.get(operation_id)?.latest.clone())
    }

    pub fn record_captured_url(
        &self,
        operation_id: &AgentAuthenticationOperationId,
        raw_url: &str,
    ) -> Option<AgentAuthBrowserHandoff> {
        let trimmed = raw_url.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_CAPTURED_URL_BYTES {
            return None;
        }
        let parsed = Url::parse(trimmed).ok()?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return None;
        }
        let callback = extract_loopback_callback_target(&parsed);
        let mut entries = self.entries.lock().ok()?;
        let entry = entries.get_mut(operation_id)?;
        entry.sequence = entry.sequence.saturating_add(1);
        let (callback_port, callback_path) = match callback {
            Some((port, path)) => {
                entry.allowed_callback_ports.insert(port);
                (Some(port), path)
            }
            None => (None, None),
        };
        let handoff = AgentAuthBrowserHandoff {
            sequence: entry.sequence,
            url: parsed.to_string(),
            callback_port,
            callback_path,
            captured_at_ms: unix_timestamp_ms(),
        };
        entry.latest = Some(handoff.clone());
        Some(handoff)
    }

    pub async fn forward_callback(
        &self,
        request: AgentAuthCallbackForwardRequest,
    ) -> VibexResult<AgentAuthCallbackForwardResponse> {
        let (allowed_ports, default_port) = {
            let entries = self.entries.lock().map_err(|_| {
                VibexError::process(
                    "agent_auth_browser_bridge_poisoned",
                    "Browser authentication handoff registry lock was poisoned",
                )
            })?;
            let Some(entry) = entries.get(&request.operation_id) else {
                return Err(VibexError::conflict(
                    "agent_auth_callback_operation_inactive",
                    "Authentication operation is no longer active for callback forwarding",
                ));
            };
            if entry.allowed_callback_ports.is_empty() {
                return Err(VibexError::validation(
                    "agent_auth_callback_port_unavailable",
                    "No loopback callback listener was registered for this authentication operation",
                ));
            }
            (
                entry.allowed_callback_ports.clone(),
                entry
                    .latest
                    .as_ref()
                    .and_then(|handoff| handoff.callback_port),
            )
        };

        let (port, path_and_query) = normalize_and_validate_callback_path(
            &request.path_and_query,
            &allowed_ports,
            default_port,
        )?;
        let method = parse_allowed_http_method(&request.method)?;
        let body_bytes = match request.body_base64.as_deref() {
            Some(encoded) if !encoded.is_empty() => {
                let decoded = BASE64_STANDARD.decode(encoded).map_err(|error| {
                    VibexError::validation(
                        "agent_auth_callback_body_invalid",
                        "Callback request body was not valid base64",
                    )
                    .with_diagnostic("error", error.to_string())
                })?;
                if decoded.len() > MAX_CALLBACK_REQUEST_BODY_BYTES {
                    return Err(VibexError::validation(
                        "agent_auth_callback_body_too_large",
                        "Callback request body exceeded the allowed size limit",
                    ));
                }
                Some(decoded)
            }
            _ => None,
        };

        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(CALLBACK_FORWARD_TIMEOUT)
            .build()
            .map_err(|error| {
                VibexError::process(
                    "agent_auth_callback_http_client_failed",
                    "Failed to initialize loopback callback HTTP client",
                )
                .with_diagnostic("error", error.to_string())
            })?;

        let response = send_loopback_callback(
            &client,
            port,
            &path_and_query,
            &method,
            &request.headers,
            body_bytes.as_deref(),
        )
        .await?;

        let status = response.status().as_u16();
        let headers = collect_safe_response_headers(response.headers());
        let bytes = read_bounded_response_body(response).await?;

        Ok(AgentAuthCallbackForwardResponse {
            status,
            headers,
            body_base64: BASE64_STANDARD.encode(bytes),
        })
    }
}

/// RAII handle that installs temporary browser-launch interceptor shims for a
/// single remote-driven Agent authentication operation, watches the capture
/// directory, and cleans up both temp files and registry state on drop.
pub struct BrowserLaunchInterceptor {
    operation_id: AgentAuthenticationOperationId,
    registry: Arc<BrowserHandoffRegistry>,
    temp_dir: PathBuf,
    extra_env: Vec<(String, String)>,
    extra_env_unsets: Vec<String>,
    watcher: Option<tokio::task::JoinHandle<()>>,
}

impl BrowserLaunchInterceptor {
    pub fn start(
        operation_id: AgentAuthenticationOperationId,
        registry: Arc<BrowserHandoffRegistry>,
    ) -> VibexResult<Self> {
        let temp_dir = create_private_bridge_dir(&operation_id)?;
        let bin_dir = temp_dir.join("bin");
        let capture_dir = temp_dir.join("capture");
        create_private_subdir(&bin_dir)?;
        create_private_subdir(&capture_dir)?;

        let browser_shim = install_browser_shims(&bin_dir)?;
        let path_value = prepend_to_current_path(&bin_dir);

        let mut extra_env = vec![
            (
                "VIBEX_AUTH_BROWSER_CAPTURE_DIR".to_string(),
                capture_dir.to_string_lossy().into_owned(),
            ),
            (
                "BROWSER".to_string(),
                browser_shim.to_string_lossy().into_owned(),
            ),
            ("PATH".to_string(), path_value),
        ];

        #[cfg(target_os = "linux")]
        {
            let has_display = ["DISPLAY", "WAYLAND_DISPLAY", "MIR_SOCKET"]
                .iter()
                .any(|key| {
                    std::env::var(key)
                        .ok()
                        .is_some_and(|value| !value.trim().is_empty())
                });
            if !has_display {
                extra_env.push(("DISPLAY".to_string(), ":0".to_string()));
            }
        }

        let extra_env_unsets = BROWSER_ENV_UNSETS
            .iter()
            .map(|name| (*name).to_string())
            .collect::<Vec<_>>();

        registry.register_operation(&operation_id);

        let watcher = {
            let op_id = operation_id.clone();
            let reg = Arc::clone(&registry);
            let dir = capture_dir.clone();
            tokio::spawn(async move {
                let mut ticker = tokio::time::interval(CAPTURE_POLL_INTERVAL);
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    ticker.tick().await;
                    drain_capture_dir(&dir, &op_id, &reg);
                }
            })
        };

        Ok(Self {
            operation_id,
            registry,
            temp_dir,
            extra_env,
            extra_env_unsets,
            watcher: Some(watcher),
        })
    }

    pub fn extra_env(&self) -> &[(String, String)] {
        &self.extra_env
    }

    pub fn extra_env_unsets(&self) -> &[String] {
        &self.extra_env_unsets
    }
}

impl Drop for BrowserLaunchInterceptor {
    fn drop(&mut self) {
        if let Some(handle) = self.watcher.take() {
            handle.abort();
        }
        self.registry.remove_operation(&self.operation_id);
        let _ = fs::remove_dir_all(&self.temp_dir);
    }
}

fn create_private_bridge_dir(
    operation_id: &AgentAuthenticationOperationId,
) -> VibexResult<PathBuf> {
    let suffix = operation_id
        .as_str()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-')
        .collect::<String>();
    let base = std::env::temp_dir().join(format!(
        "vibex-auth-bridge-{}-{}-{}",
        std::process::id(),
        suffix,
        unix_timestamp_ms()
    ));
    create_private_subdir(&base)?;
    Ok(base)
}

fn create_private_subdir(path: &Path) -> VibexResult<()> {
    fs::create_dir_all(path).map_err(|error| {
        VibexError::process(
            "agent_auth_browser_bridge_dir_failed",
            "Failed to create temporary directory for remote browser authentication bridge",
        )
        .with_diagnostic("path", path.display().to_string())
        .with_diagnostic("error", error.to_string())
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|error| {
            VibexError::process(
                "agent_auth_browser_bridge_chmod_failed",
                "Failed to restrict permissions on remote browser authentication bridge directory",
            )
            .with_diagnostic("path", path.display().to_string())
            .with_diagnostic("error", error.to_string())
        })?;
    }
    Ok(())
}

#[cfg(unix)]
fn install_browser_shims(bin_dir: &Path) -> VibexResult<PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    const SHIM_SCRIPT: &str = r#"#!/bin/sh
set -eu
capture_dir="${VIBEX_AUTH_BROWSER_CAPTURE_DIR:-}"
url=""
for arg in "$@"; do
  case "$arg" in
    http://*|https://*)
      url="$arg"
      break
      ;;
  esac
done
if [ -n "$url" ] && [ -n "$capture_dir" ] && [ -d "$capture_dir" ]; then
  i=0
  while :; do
    dst="$capture_dir/url_$$_${i}.url"
    tmp="$capture_dir/.url_$$_${i}.tmp"
    if [ ! -e "$dst" ] && [ ! -e "$tmp" ]; then
      printf '%s\n' "$url" > "$tmp"
      mv "$tmp" "$dst"
      break
    fi
    i=$((i + 1))
  done
fi
exit 0
"#;

    let mut primary = None;
    for name in UNIX_BROWSER_SHIM_NAMES {
        let path = bin_dir.join(name);
        fs::write(&path, SHIM_SCRIPT).map_err(|error| {
            VibexError::process(
                "agent_auth_browser_shim_write_failed",
                "Failed to write remote browser interceptor shim",
            )
            .with_diagnostic("path", path.display().to_string())
            .with_diagnostic("error", error.to_string())
        })?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).map_err(|error| {
            VibexError::process(
                "agent_auth_browser_shim_chmod_failed",
                "Failed to mark remote browser interceptor shim executable",
            )
            .with_diagnostic("path", path.display().to_string())
            .with_diagnostic("error", error.to_string())
        })?;
        if primary.is_none() {
            primary = Some(path);
        }
    }
    Ok(primary.unwrap_or_else(|| bin_dir.join("vibex-browser-shim")))
}

#[cfg(windows)]
fn install_browser_shims(bin_dir: &Path) -> VibexResult<PathBuf> {
    const SHIM_SCRIPT: &str = "@echo off\r\nsetlocal enabledelayedexpansion\r\nif \"%VIBEX_AUTH_BROWSER_CAPTURE_DIR%\"==\"\" exit /b 0\r\nfor %%A in (%*) do (\r\n  set \"ARG=%%~A\"\r\n  if /i \"!ARG:~0,7!\"==\"http://\" set \"URL=!ARG!\"\r\n  if /i \"!ARG:~0,8!\"==\"https://\" set \"URL=!ARG!\"\r\n)\r\nif not defined URL exit /b 0\r\nset \"TMP=%VIBEX_AUTH_BROWSER_CAPTURE_DIR%\\.url_%RANDOM%.tmp\"\r\nset \"DST=%VIBEX_AUTH_BROWSER_CAPTURE_DIR%\\url_%RANDOM%.url\"\r\n> \"%TMP%\" echo !URL!\r\nmove /y \"%TMP%\" \"%DST%\" >nul\r\nexit /b 0\r\n";

    let primary = bin_dir.join("vibex-browser-shim.cmd");
    fs::write(&primary, SHIM_SCRIPT).map_err(|error| {
        VibexError::process(
            "agent_auth_browser_shim_write_failed",
            "Failed to write remote browser interceptor shim",
        )
        .with_diagnostic("path", primary.display().to_string())
        .with_diagnostic("error", error.to_string())
    })?;
    Ok(primary)
}

fn prepend_to_current_path(bin_dir: &Path) -> String {
    let mut paths = vec![bin_dir.to_path_buf()];
    if let Some(current) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&current));
    }
    std::env::join_paths(&paths)
        .map(|joined| joined.to_string_lossy().into_owned())
        .unwrap_or_else(|_| bin_dir.to_string_lossy().into_owned())
}

fn drain_capture_dir(
    capture_dir: &Path,
    operation_id: &AgentAuthenticationOperationId,
    registry: &BrowserHandoffRegistry,
) {
    let Ok(read_dir) = fs::read_dir(capture_dir) else {
        return;
    };
    let mut files = read_dir
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().is_some_and(|ext| ext == "url")
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| !name.starts_with('.'))
        })
        .collect::<Vec<_>>();
    files.sort();
    for path in files {
        let content = fs::read_to_string(&path).ok();
        let _ = fs::remove_file(&path);
        if let Some(raw_url) = content
            && let Some(handoff) = registry.record_captured_url(operation_id, &raw_url)
        {
            tracing::info!(
                target: "vibex_desktop",
                operation_id = %operation_id,
                sequence = handoff.sequence,
                callback_port = ?handoff.callback_port,
                "Captured remote Agent authentication browser launch URL"
            );
        }
    }
}

/// Recursively inspects an OAuth authorization URL (up to depth 2) to extract
/// the loopback callback port and path that the Agent's local callback server
/// is listening on.
pub fn extract_loopback_callback_target(url: &Url) -> Option<(u16, Option<String>)> {
    extract_loopback_callback_target_inner(url, 0)
}

fn extract_loopback_callback_target_inner(
    url: &Url,
    depth: usize,
) -> Option<(u16, Option<String>)> {
    for (key, value) in url.query_pairs() {
        let lowered = key.to_ascii_lowercase();
        if !REDIRECT_QUERY_KEYS.contains(&lowered.as_str()) {
            continue;
        }
        let Ok(candidate) = Url::parse(value.trim()) else {
            continue;
        };
        if let Some(target) = loopback_url_target(&candidate) {
            return Some(target);
        }
        if depth < MAX_REDIRECT_EXTRACT_DEPTH
            && matches!(candidate.scheme(), "http" | "https")
            && let Some(nested) = extract_loopback_callback_target_inner(&candidate, depth + 1)
        {
            return Some(nested);
        }
    }
    loopback_url_target(url)
}

fn loopback_url_target(url: &Url) -> Option<(u16, Option<String>)> {
    if url.scheme() != "http" {
        return None;
    }
    let host = url.host()?;
    if !is_loopback_host(&host) {
        return None;
    }
    let port = url.port()?;
    if port == 0 {
        return None;
    }
    let path = url.path().trim();
    let callback_path = if path.is_empty() {
        Some("/".to_string())
    } else {
        Some(path.to_string())
    };
    Some((port, callback_path))
}

fn is_loopback_host(host: &Host<&str>) -> bool {
    match host {
        Host::Domain(domain) => domain.eq_ignore_ascii_case("localhost"),
        Host::Ipv4(ipv4) => IpAddr::V4(*ipv4).is_loopback(),
        Host::Ipv6(ipv6) => IpAddr::V6(*ipv6).is_loopback(),
    }
}

/// Normalizes either a relative `/callback?code=...` path or a full pasted
/// `http://localhost:<port>/callback?code=...` URL and verifies that its port
/// belongs to the active operation's registered loopback callback listeners.
pub fn normalize_and_validate_callback_path(
    raw: &str,
    allowed_ports: &BTreeSet<u16>,
    default_port: Option<u16>,
) -> VibexResult<(u16, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(VibexError::validation(
            "agent_auth_callback_url_empty",
            "Callback URL or path cannot be empty",
        ));
    }
    if trimmed.contains('\r') || trimmed.contains('\n') || trimmed.contains('\0') {
        return Err(VibexError::validation(
            "agent_auth_callback_url_invalid",
            "Callback path contains invalid control characters",
        ));
    }
    if trimmed.starts_with('/') {
        if trimmed.starts_with("//") {
            return Err(VibexError::validation(
                "agent_auth_callback_url_invalid",
                "Callback path must be a relative path starting with a single '/'",
            ));
        }
        let port = default_port
            .filter(|port| allowed_ports.contains(port))
            .or_else(|| {
                (allowed_ports.len() == 1)
                    .then(|| allowed_ports.iter().next().copied())
                    .flatten()
            })
            .ok_or_else(|| {
                VibexError::validation(
                    "agent_auth_callback_port_ambiguous",
                    "Could not determine target loopback callback port",
                )
            })?;
        return Ok((port, trimmed.to_string()));
    }

    let parsed = Url::parse(trimmed).map_err(|error| {
        VibexError::validation(
            "agent_auth_callback_url_invalid",
            "Callback URL must be a relative path or an http://localhost:<port>/... URL",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    if parsed.scheme() != "http" {
        return Err(VibexError::validation(
            "agent_auth_callback_scheme_invalid",
            "Only http:// loopback callback URLs may be forwarded",
        ));
    }
    let Some(host) = parsed.host() else {
        return Err(VibexError::validation(
            "agent_auth_callback_host_missing",
            "Callback URL is missing a host",
        ));
    };
    if !is_loopback_host(&host) {
        return Err(VibexError::validation(
            "agent_auth_callback_host_not_loopback",
            "Only localhost/127.0.0.1/::1 callback URLs may be forwarded",
        ));
    }
    let Some(port) = parsed.port() else {
        return Err(VibexError::validation(
            "agent_auth_callback_port_missing",
            "Callback URL must include the loopback listener port",
        ));
    };
    if !allowed_ports.contains(&port) {
        return Err(VibexError::validation(
            "agent_auth_callback_port_mismatch",
            "Callback URL port does not match the active authentication operation",
        )
        .with_diagnostic("port", port.to_string()));
    }
    let mut path_and_query = parsed.path().to_string();
    if path_and_query.is_empty() {
        path_and_query.push('/');
    }
    if let Some(query) = parsed.query() {
        path_and_query.push('?');
        path_and_query.push_str(query);
    }
    Ok((port, path_and_query))
}

fn parse_allowed_http_method(raw: &str) -> VibexResult<reqwest::Method> {
    match raw.trim().to_ascii_uppercase().as_str() {
        "GET" => Ok(reqwest::Method::GET),
        "POST" => Ok(reqwest::Method::POST),
        "HEAD" => Ok(reqwest::Method::HEAD),
        "OPTIONS" => Ok(reqwest::Method::OPTIONS),
        _ => Err(VibexError::validation(
            "agent_auth_callback_method_unsupported",
            "Unsupported HTTP method for OAuth callback forwarding",
        )),
    }
}

async fn send_loopback_callback(
    client: &reqwest::Client,
    port: u16,
    path_and_query: &str,
    method: &reqwest::Method,
    headers: &[(String, String)],
    body: Option<&[u8]>,
) -> VibexResult<reqwest::Response> {
    let ipv4_url = format!("http://127.0.0.1:{port}{path_and_query}");
    match build_callback_request(client, &ipv4_url, port, method, headers, body)
        .send()
        .await
    {
        Ok(response) => Ok(response),
        Err(ipv4_error) if ipv4_error.is_connect() => {
            let ipv6_url = format!("http://[::1]:{port}{path_and_query}");
            build_callback_request(client, &ipv6_url, port, method, headers, body)
                .send()
                .await
                .map_err(|ipv6_error| {
                    VibexError::process(
                        "agent_auth_callback_forward_failed",
                        "Failed to reach the Agent's local OAuth callback listener on the host",
                    )
                    .with_diagnostic("port", port.to_string())
                    .with_diagnostic("ipv4Error", ipv4_error.to_string())
                    .with_diagnostic("ipv6Error", ipv6_error.to_string())
                })
        }
        Err(error) => Err(VibexError::process(
            "agent_auth_callback_forward_failed",
            "Failed to forward the OAuth callback to the Agent on the host",
        )
        .with_diagnostic("port", port.to_string())
        .with_diagnostic("error", error.to_string())),
    }
}

fn build_callback_request(
    client: &reqwest::Client,
    url: &str,
    port: u16,
    method: &reqwest::Method,
    headers: &[(String, String)],
    body: Option<&[u8]>,
) -> reqwest::RequestBuilder {
    let mut builder = client
        .request(method.clone(), url)
        .header(reqwest::header::HOST, format!("localhost:{port}"));
    for (name, value) in headers {
        if !is_allowed_forward_request_header(name) {
            continue;
        }
        if let (Ok(header_name), Ok(header_value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            builder = builder.header(header_name, header_value);
        }
    }
    if let Some(body) = body {
        builder = builder.body(body.to_vec());
    }
    builder
}

fn is_allowed_forward_request_header(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "accept"
            | "accept-language"
            | "content-type"
            | "cookie"
            | "origin"
            | "referer"
            | "x-requested-with"
    )
}

fn collect_safe_response_headers(headers: &reqwest::header::HeaderMap) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (name, value) in headers {
        let lowered = name.as_str().to_ascii_lowercase();
        if !matches!(
            lowered.as_str(),
            "content-type" | "location" | "cache-control" | "set-cookie" | "content-language"
        ) {
            continue;
        }
        if let Ok(text) = value.to_str() {
            out.push((lowered, text.to_string()));
        }
    }
    out
}

async fn read_bounded_response_body(mut response: reqwest::Response) -> VibexResult<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        VibexError::process(
            "agent_auth_callback_response_read_failed",
            "Failed to read response from the Agent's local OAuth callback listener",
        )
        .with_diagnostic("error", error.to_string())
    })? {
        let remaining = MAX_CALLBACK_RESPONSE_BODY_BYTES.saturating_sub(body.len());
        if remaining == 0 {
            break;
        }
        let take = remaining.min(chunk.len());
        body.extend_from_slice(&chunk[..take]);
        if take < chunk.len() {
            break;
        }
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn extracts_loopback_callback_from_oauth_redirect_uri_variants() {
        let google = Url::parse(
            "https://accounts.google.com/o/oauth2/v2/auth?client_id=abc&redirect_uri=http%3A%2F%2Flocalhost%3A51121%2Foauth-callback&response_type=code",
        )
        .unwrap();
        assert_eq!(
            extract_loopback_callback_target(&google),
            Some((51121, Some("/oauth-callback".to_string())))
        );

        let codex = Url::parse(
            "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2F127.0.0.1%3A1455%2Fauth%2Fcallback",
        )
        .unwrap();
        assert_eq!(
            extract_loopback_callback_target(&codex),
            Some((1455, Some("/auth/callback".to_string())))
        );

        let nested = Url::parse(
            "https://example.com/login?next=https%3A%2F%2Faccounts.google.com%2Fauth%3Fredirect_uri%3Dhttp%253A%252F%252F%255B%253A%253A1%255D%253A8085%252Fcb",
        )
        .unwrap();
        assert_eq!(
            extract_loopback_callback_target(&nested),
            Some((8085, Some("/cb".to_string())))
        );

        let direct_loopback = Url::parse("http://localhost:9001/start?foo=bar").unwrap();
        assert_eq!(
            extract_loopback_callback_target(&direct_loopback),
            Some((9001, Some("/start".to_string())))
        );

        let device_code = Url::parse("https://github.com/login/device").unwrap();
        assert_eq!(extract_loopback_callback_target(&device_code), None);
    }

    #[test]
    fn normalizes_callback_paths_and_blocks_ssrf() {
        let allowed = BTreeSet::from([51121]);
        assert_eq!(
            normalize_and_validate_callback_path(
                "/oauth-callback?code=abc&state=1",
                &allowed,
                Some(51121)
            )
            .unwrap(),
            (51121, "/oauth-callback?code=abc&state=1".to_string())
        );
        assert_eq!(
            normalize_and_validate_callback_path(
                "http://localhost:51121/oauth-callback?code=xyz",
                &allowed,
                Some(51121)
            )
            .unwrap(),
            (51121, "/oauth-callback?code=xyz".to_string())
        );
        assert_eq!(
            normalize_and_validate_callback_path(
                "http://127.0.0.1:51121/oauth-callback?code=xyz",
                &allowed,
                Some(51121)
            )
            .unwrap(),
            (51121, "/oauth-callback?code=xyz".to_string())
        );

        // Wrong port -> rejected
        let err = normalize_and_validate_callback_path(
            "http://localhost:9999/oauth-callback",
            &allowed,
            Some(51121),
        )
        .unwrap_err();
        assert_eq!(err.code, "agent_auth_callback_port_mismatch");

        // Non-loopback host -> rejected
        let err = normalize_and_validate_callback_path(
            "http://169.254.169.254:51121/latest/meta-data",
            &allowed,
            Some(51121),
        )
        .unwrap_err();
        assert_eq!(err.code, "agent_auth_callback_host_not_loopback");

        // Protocol-relative path -> rejected
        let err = normalize_and_validate_callback_path("//evil.example/cb", &allowed, Some(51121))
            .unwrap_err();
        assert_eq!(err.code, "agent_auth_callback_url_invalid");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn browser_shim_captures_url_and_forwards_callback_to_loopback() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server_task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let read = socket.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..read]).to_string();
            let body = "<html><body>Login succeeded</body></html>";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            socket.write_all(resp.as_bytes()).await.unwrap();
            req
        });

        let registry = Arc::new(BrowserHandoffRegistry::new());
        let operation_id = AgentAuthenticationOperationId::new();
        let interceptor =
            BrowserLaunchInterceptor::start(operation_id.clone(), Arc::clone(&registry)).unwrap();

        let oauth_url = format!(
            "https://accounts.google.com/o/oauth2/v2/auth?redirect_uri=http%3A%2F%2Flocalhost%3A{port}%2Foauth-callback"
        );
        let browser = interceptor
            .extra_env()
            .iter()
            .find(|(k, _)| k == "BROWSER")
            .map(|(_, v)| v.clone())
            .unwrap();
        let mut cmd = tokio::process::Command::new(&browser);
        cmd.arg(&oauth_url);
        for (k, v) in interceptor.extra_env() {
            cmd.env(k, v);
        }
        let status = cmd.status().await.unwrap();
        assert!(status.success());

        let handoff = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Some(handoff) = registry.latest(&operation_id) {
                    return handoff;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("watcher should capture shim URL");
        assert_eq!(handoff.url, oauth_url);
        assert_eq!(handoff.callback_port, Some(port));
        assert_eq!(handoff.callback_path.as_deref(), Some("/oauth-callback"));

        let forwarded = registry
            .forward_callback(AgentAuthCallbackForwardRequest {
                operation_id: operation_id.clone(),
                method: "GET".to_string(),
                path_and_query: "/oauth-callback?code=secret_code&state=s1".to_string(),
                headers: vec![("Accept".to_string(), "text/html".to_string())],
                body_base64: None,
            })
            .await
            .unwrap();
        assert_eq!(forwarded.status, 200);
        let decoded = BASE64_STANDARD.decode(&forwarded.body_base64).unwrap();
        assert_eq!(
            String::from_utf8(decoded).unwrap(),
            "<html><body>Login succeeded</body></html>"
        );

        let received_request = server_task.await.unwrap();
        assert!(
            received_request.starts_with("GET /oauth-callback?code=secret_code&state=s1 HTTP/1.1")
        );
        assert!(
            received_request.contains(&format!("host: localhost:{port}"))
                || received_request.contains(&format!("Host: localhost:{port}"))
        );

        let temp_dir = interceptor.temp_dir.clone();
        drop(interceptor);
        assert!(registry.latest(&operation_id).is_none());
        assert!(!temp_dir.exists());
    }
}
