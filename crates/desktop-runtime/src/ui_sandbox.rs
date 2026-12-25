//! Unified server-side HTML sandbox builder, workspace image asset allowlist,
//! SSRF private-IP guard, and headless Chromium PNG snapshot renderer for
//! Tier-2 Intelligent UI surfaces (`UiSurfaceMode::Html`).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use command_group::{AsyncCommandGroup as _, AsyncGroupChild};
use tokio::process::Command;
use tokio::time::timeout;
use url::Url;
use vibex_core::{
    UI_SURFACE_MAX_HTML_ASSET_BYTES, UI_SURFACE_MAX_HTML_ASSETS, UI_SURFACE_MAX_HTML_BYTES,
    UI_SURFACE_MAX_HTML_TOTAL_ASSET_BYTES, UiHtmlAssetInput, UiMcpAppCsp, VibexError, VibexResult,
};

/// Strict first-line CSP applied to every sandboxed HTML surface across all
/// platforms (Desktop embedded preview, iOS `WKWebView`, Android `WebView`,
/// and headless Chromium snapshot capture).
///
/// Blocks all network egress (`default-src 'none'`, `connect-src 'none'`),
/// dynamic code evaluation (no `unsafe-eval`), nested frames, plugins, base
/// URL hijacking, and form submissions.
pub const UI_SURFACE_STRICT_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";

/// Snapshot capture timeout in milliseconds.
const SNAPSHOT_TIMEOUT_MS: u64 = 8_000;
/// Bounded wait time after terminating a headless snapshot process group.
const SNAPSHOT_PROCESS_GROUP_REAP_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(unix)]
const SNAPSHOT_PROCESS_GROUP_REAP_POLL_INTERVAL: Duration = Duration::from_millis(10);
/// Maximum accepted PNG snapshot size (6 MiB).
const MAX_SNAPSHOT_PNG_BYTES: usize = 6 * 1024 * 1024;

/// Result of headless Chromium PNG snapshot capture.
#[derive(Debug, Clone)]
pub struct CapturedHtmlSnapshot {
    pub png_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Validates and inlines workspace / session-temp image assets referenced by
/// `vibex-asset://<name>` or `{{asset:<name>}}` into `data:<mime>;base64,...`
/// URIs.
///
/// Security invariants:
/// - Asset count <= [`UI_SURFACE_MAX_HTML_ASSETS`]
/// - Each asset <= [`UI_SURFACE_MAX_HTML_ASSET_BYTES`]
/// - Total asset bytes <= [`UI_SURFACE_MAX_HTML_TOTAL_ASSET_BYTES`]
/// - Canonicalized asset path MUST live inside one of `allowed_roots` (blocks
///   `..` traversal and symlinks pointing outside the workspace/temp root)
/// - Any dotfile/hidden segment (`.env`, `.git`, `.ssh`, etc.) is rejected
/// - Only static raster/SVG image extensions are allowed; SVG payloads with
///   `<script` or `javascript:` URIs are rejected
pub fn inline_workspace_html_assets(
    html: &str,
    assets: &[UiHtmlAssetInput],
    allowed_roots: &[PathBuf],
) -> VibexResult<String> {
    if assets.is_empty() {
        return Ok(html.to_string());
    }
    if assets.len() > UI_SURFACE_MAX_HTML_ASSETS {
        return Err(VibexError::validation(
            "ui_html_too_many_assets",
            format!(
                "HTML surface supports at most {UI_SURFACE_MAX_HTML_ASSETS} local image assets"
            ),
        ));
    }

    let canonical_roots: Vec<PathBuf> = allowed_roots
        .iter()
        .filter_map(|root| std::fs::canonicalize(root).ok())
        .collect();
    if canonical_roots.is_empty() {
        return Err(VibexError::validation(
            "ui_html_no_allowed_asset_root",
            "no valid workspace or session temp root is available to resolve local assets",
        ));
    }

    let mut total_bytes: usize = 0;
    let mut output = html.to_string();

    for asset in assets {
        let name = asset.name.trim();
        validate_asset_name(name)?;

        let raw_path = asset.path.trim();
        if raw_path.is_empty() {
            return Err(VibexError::validation(
                "ui_html_invalid_asset_path",
                format!("asset `{name}` path must not be empty"),
            ));
        }

        let candidate = resolve_asset_candidate(raw_path, &canonical_roots)?;
        reject_hidden_segments(Path::new(raw_path))?;

        let canonical = std::fs::canonicalize(&candidate).map_err(|_| {
            VibexError::validation(
                "ui_html_asset_not_found",
                format!("asset `{name}` could not be resolved on disk"),
            )
        })?;
        let Some(matched_root) = canonical_roots
            .iter()
            .find(|root| canonical.starts_with(root))
        else {
            return Err(VibexError::validation(
                "ui_html_asset_outside_root",
                format!("asset `{name}` resolves outside allowed workspace/temp directories"),
            ));
        };

        // Also check every relative component under the matched root so a
        // symlink cannot land inside a hidden directory (e.g. `.git`, `.ssh`).
        if let Ok(rel) = canonical.strip_prefix(matched_root) {
            reject_hidden_segments(rel)?;
        }

        let canonical_meta = std::fs::metadata(&canonical).map_err(|_| {
            VibexError::validation(
                "ui_html_asset_unreadable",
                format!("asset `{name}` metadata could not be read"),
            )
        })?;
        if !canonical_meta.is_file() {
            return Err(VibexError::validation(
                "ui_html_asset_not_file",
                format!("asset `{name}` must be a regular file"),
            ));
        }

        let mime = image_mime_for_path(&canonical).ok_or_else(|| {
            VibexError::validation(
                "ui_html_unsupported_asset_type",
                format!(
                    "asset `{name}` must be a supported image file (.png, .jpg, .jpeg, .webp, .gif, .svg)"
                ),
            )
        })?;

        let mut open_options = std::fs::OpenOptions::new();
        open_options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            open_options.custom_flags(libc::O_NONBLOCK);
        }
        let file = open_options.open(&canonical).map_err(|_| {
            VibexError::validation(
                "ui_html_asset_read_failed",
                format!("failed to read asset `{name}`"),
            )
        })?;
        let file_meta = file.metadata().map_err(|_| {
            VibexError::validation(
                "ui_html_asset_unreadable",
                format!("asset `{name}` metadata could not be read"),
            )
        })?;
        if !file_meta.is_file() {
            return Err(VibexError::validation(
                "ui_html_asset_not_file",
                format!("asset `{name}` must be a regular file"),
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            if (file_meta.dev(), file_meta.ino()) != (canonical_meta.dev(), canonical_meta.ino()) {
                return Err(VibexError::validation(
                    "ui_html_asset_read_failed",
                    format!("asset `{name}` changed on disk while being opened"),
                ));
            }
        }

        if file_meta.len() > UI_SURFACE_MAX_HTML_ASSET_BYTES as u64 {
            return Err(VibexError::validation(
                "ui_html_asset_too_large",
                format!(
                    "asset `{name}` exceeds the {UI_SURFACE_MAX_HTML_ASSET_BYTES}-byte per-asset limit"
                ),
            ));
        }
        let remaining_budget = UI_SURFACE_MAX_HTML_TOTAL_ASSET_BYTES.saturating_sub(total_bytes);
        if file_meta.len() > remaining_budget as u64 {
            return Err(VibexError::validation(
                "ui_html_assets_total_too_large",
                format!(
                    "combined local assets exceed the {UI_SURFACE_MAX_HTML_TOTAL_ASSET_BYTES}-byte total limit"
                ),
            ));
        }

        let initial_cap = usize::try_from(
            file_meta
                .len()
                .min(UI_SURFACE_MAX_HTML_ASSET_BYTES as u64)
                .min(64 * 1024),
        )
        .unwrap_or(0);
        let mut bytes = Vec::with_capacity(initial_cap);
        {
            use std::io::Read as _;
            let read_limit = (UI_SURFACE_MAX_HTML_ASSET_BYTES as u64).saturating_add(1);
            file.take(read_limit).read_to_end(&mut bytes).map_err(|_| {
                VibexError::validation(
                    "ui_html_asset_read_failed",
                    format!("failed to read asset `{name}`"),
                )
            })?;
        }
        if bytes.len() > UI_SURFACE_MAX_HTML_ASSET_BYTES {
            return Err(VibexError::validation(
                "ui_html_asset_too_large",
                format!("asset `{name}` exceeds size limit"),
            ));
        }
        total_bytes = total_bytes.saturating_add(bytes.len());
        if total_bytes > UI_SURFACE_MAX_HTML_TOTAL_ASSET_BYTES {
            return Err(VibexError::validation(
                "ui_html_assets_total_too_large",
                format!(
                    "combined local assets exceed the {UI_SURFACE_MAX_HTML_TOTAL_ASSET_BYTES}-byte total limit"
                ),
            ));
        }
        if mime == "image/svg+xml" {
            validate_safe_svg_bytes(&bytes, name)?;
        }

        let data_uri = format!("data:{mime};base64,{}", BASE64_STANDARD.encode(&bytes));
        output = output.replace(&format!("vibex-asset://{name}"), &data_uri);
        output = output.replace(&format!("{{{{asset:{name}}}}}"), &data_uri);
    }

    Ok(output)
}

fn validate_asset_name(name: &str) -> VibexResult<()> {
    if name.is_empty() || name.len() > 64 {
        return Err(VibexError::validation(
            "ui_html_invalid_asset_name",
            "asset name must be 1..=64 characters",
        ));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        || name.starts_with('.')
        || name.contains("..")
    {
        return Err(VibexError::validation(
            "ui_html_invalid_asset_name",
            format!("asset name `{name}` contains disallowed characters"),
        ));
    }
    Ok(())
}

fn resolve_asset_candidate(raw_path: &str, canonical_roots: &[PathBuf]) -> VibexResult<PathBuf> {
    let path = Path::new(raw_path);
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    for root in canonical_roots {
        let joined = root.join(path);
        if joined.exists() {
            return Ok(joined);
        }
    }
    Ok(canonical_roots[0].join(path))
}

fn reject_hidden_segments(path: &Path) -> VibexResult<()> {
    for component in path.components() {
        if let Component::Normal(segment) = component {
            let text = segment.to_string_lossy();
            if text.starts_with('.') {
                return Err(VibexError::validation(
                    "ui_html_asset_hidden_path",
                    "dotfiles and hidden directories are not allowed as HTML surface assets",
                ));
            }
        }
    }
    Ok(())
}

fn image_mime_for_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "svg" => Some("image/svg+xml"),
        _ => None,
    }
}

fn validate_safe_svg_bytes(bytes: &[u8], name: &str) -> VibexResult<()> {
    let text = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    if text.contains("<script") || text.contains("javascript:") || text.contains("<foreignobject") {
        return Err(VibexError::validation(
            "ui_html_unsafe_svg_asset",
            format!("SVG asset `{name}` contains disallowed active content"),
        ));
    }
    Ok(())
}

/// Builds the complete sandboxed HTML document wrapping raw agent HTML/SVG/CSS/JS.
///
/// Guarantees:
/// - `<meta http-equiv="Content-Security-Policy" ...>` is always the first
///   directive inside `<head>`.
/// - Conflicting `<meta http-equiv="Content-Security-Policy">`,
///   `<meta http-equiv="refresh">`, and `<base ...>` tags from raw input are
///   neutralized so agent content cannot weaken the sandbox.
/// - Vibex light & dark theme CSS custom properties are injected so generated
///   visuals match the active Vibex theme cleanly.
/// - Lightweight `window.vibex` bridge is injected to block `window.open` /
///   top-level navigation and forward explicit `sendAction` / `notifyResize`
///   events.
///
/// Builds the effective Content-Security-Policy header for an HTML or MCP App
/// surface.
///
/// - For regular Tier-2 HTML surfaces (`mcp_csp == None`), returns
///   [`UI_SURFACE_STRICT_CSP`] with zero network egress.
/// - For MCP Apps (`UiSurfaceMode::McpApp`), allows ONLY validated public
///   `https://` origins declared in `connect_domains` / `resource_domains`,
///   while continuing to block wildcards, non-HTTPS schemes, CSP injection
///   characters, and loopback / RFC1918 / link-local SSRF targets.
pub fn build_csp_header(mcp_csp: Option<&UiMcpAppCsp>) -> String {
    let Some(csp) = mcp_csp else {
        return UI_SURFACE_STRICT_CSP.to_string();
    };
    let connect = sanitize_mcp_csp_origins(&csp.connect_domains);
    let resources = sanitize_mcp_csp_origins(&csp.resource_domains);
    if connect.is_empty() && resources.is_empty() {
        return UI_SURFACE_STRICT_CSP.to_string();
    }

    let resource_suffix = if resources.is_empty() {
        String::new()
    } else {
        format!(" {}", resources.join(" "))
    };
    let connect_src = if connect.is_empty() {
        "'none'".to_string()
    } else {
        connect.join(" ")
    };

    format!(
        "default-src 'none'; style-src 'unsafe-inline'{resource_suffix}; script-src 'unsafe-inline'{resource_suffix}; img-src data: blob:{resource_suffix}; font-src data:{resource_suffix}; media-src data: blob:{resource_suffix}; connect-src {connect_src}; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'"
    )
}

fn sanitize_mcp_csp_origins(raw_entries: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for entry in raw_entries {
        if let Some(origin) = sanitize_mcp_csp_origin(entry)
            && !out.contains(&origin)
        {
            out.push(origin);
        }
    }
    out
}

/// Validates and normalizes a single MCP Apps CSP domain/origin entry into a
/// canonical `https://<host>[:<port>]` origin, rejecting wildcards, non-HTTPS
/// schemes, control/CSP separator characters, and private/loopback hosts.
pub fn sanitize_mcp_csp_origin(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 255
        || trimmed.contains('*')
        || trimmed
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, ';' | '\'' | '"' | '<' | '>' | '\\'))
    {
        return None;
    }

    let candidate = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    let parsed = Url::parse(&candidate).ok()?;
    if parsed.scheme() != "https" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return None;
    }
    if is_private_or_loopback_host(&parsed) {
        return None;
    }
    let host = parsed.host_str()?;
    if host.is_empty() || host.contains('*') {
        return None;
    }
    let origin = match parsed.port() {
        Some(port) => format!("https://{host}:{port}"),
        None => format!("https://{host}"),
    };
    Some(origin)
}

/// Returns `true` when `raw_url` is permitted inside an MCP App sandbox with
/// the given validated CSP allowlist (always permitting `about:blank`, `data:`,
/// `blob:`, and blocking private/loopback/link-local SSRF targets).
pub fn is_allowed_mcp_app_url(raw_url: &str, mcp_csp: Option<&UiMcpAppCsp>) -> bool {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower == "about:blank" || lower.starts_with("data:") || lower.starts_with("blob:") {
        return true;
    }
    let Some(csp) = mcp_csp else {
        return false;
    };
    let Ok(parsed) = Url::parse(trimmed) else {
        return false;
    };
    if parsed.scheme() != "https" || is_private_or_loopback_host(&parsed) {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let origin = match parsed.port() {
        Some(port) => format!("https://{host}:{port}"),
        None => format!("https://{host}"),
    };
    let allowed_connect = sanitize_mcp_csp_origins(&csp.connect_domains);
    let allowed_resources = sanitize_mcp_csp_origins(&csp.resource_domains);
    allowed_connect.iter().any(|item| item == &origin)
        || allowed_resources.iter().any(|item| item == &origin)
}

pub fn build_sandboxed_html_document(
    title: &str,
    raw_html: &str,
    surface_id: &str,
    revision: u32,
    theme_mode: Option<&str>,
) -> VibexResult<String> {
    build_sandboxed_document_inner(
        title, raw_html, surface_id, revision, theme_mode, None, None, None, None,
    )
}

/// Builds a sandboxed HTML document for an MCP App (`UiSurfaceMode::McpApp`),
/// applying the server-validated CSP allowlist and injecting the bidirectional
/// SEP-1865 / Vibex host bridge along with initial tool input/result payloads.
#[allow(clippy::too_many_arguments)]
pub fn build_sandboxed_mcp_app_document(
    title: &str,
    raw_html: &str,
    surface_id: &str,
    revision: u32,
    theme_mode: Option<&str>,
    mcp_csp: Option<&UiMcpAppCsp>,
    origin_label: Option<&str>,
    initial_tool_input: Option<&serde_json::Value>,
    initial_tool_result: Option<&serde_json::Value>,
) -> VibexResult<String> {
    build_sandboxed_document_inner(
        title,
        raw_html,
        surface_id,
        revision,
        theme_mode,
        mcp_csp,
        origin_label,
        initial_tool_input,
        initial_tool_result,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_sandboxed_document_inner(
    title: &str,
    raw_html: &str,
    surface_id: &str,
    revision: u32,
    theme_mode: Option<&str>,
    mcp_csp: Option<&UiMcpAppCsp>,
    origin_label: Option<&str>,
    initial_tool_input: Option<&serde_json::Value>,
    initial_tool_result: Option<&serde_json::Value>,
) -> VibexResult<String> {
    let trimmed = raw_html.trim();
    if trimmed.is_empty() {
        return Err(VibexError::validation(
            "ui_html_empty",
            "HTML surface content must not be empty",
        ));
    }
    if trimmed.len() > UI_SURFACE_MAX_HTML_BYTES {
        return Err(VibexError::validation(
            "ui_html_too_large",
            format!("HTML surface exceeds {UI_SURFACE_MAX_HTML_BYTES}-byte limit"),
        ));
    }

    let sanitized_input = neutralize_sandbox_override_tags(trimmed);
    let escaped_title = escape_html(title);
    let theme_attr = match theme_mode {
        Some("dark") => " data-vibex-theme=\"dark\"",
        Some("light") => " data-vibex-theme=\"light\"",
        _ => "",
    };
    let surface_id_json = serde_json::to_string(surface_id).unwrap_or_else(|_| "\"\"".to_string());
    let origin_label_json = serde_json::to_string(&origin_label.unwrap_or("Agent Canvas"))
        .unwrap_or_else(|_| "\"Agent Canvas\"".to_string());
    let tool_input_json = initial_tool_input
        .and_then(|v| serde_json::to_string(v).ok())
        .unwrap_or_else(|| "null".to_string());
    let tool_result_json = initial_tool_result
        .and_then(|v| serde_json::to_string(v).ok())
        .unwrap_or_else(|| "null".to_string());
    let csp_header = build_csp_header(mcp_csp);

    let head_prefix = format!(
        concat!(
            "<meta charset=\"utf-8\">\n",
            "<meta http-equiv=\"Content-Security-Policy\" content=\"{csp}\">\n",
            "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n",
            "<title>{title}</title>\n",
            "<style id=\"vibex-theme-tokens\">\n",
            "{tokens_css}\n",
            "</style>\n",
            "<script id=\"vibex-bridge\">\n",
            "{bridge_js}\n",
            "</script>\n"
        ),
        csp = csp_header,
        title = escaped_title,
        tokens_css = VIBEX_SANDBOX_THEME_CSS,
        bridge_js = build_bridge_script(
            &surface_id_json,
            revision,
            &origin_label_json,
            &tool_input_json,
            &tool_result_json,
        ),
    );

    // If the input already contains a full HTML document, strip outer doctype/html
    // wrappers or extract body/head content safely into our controlled envelope so
    // our CSP meta tag is guaranteed to be first in `<head>`.
    let (extra_head, body_html) = extract_head_and_body(&sanitized_input);

    let document = format!(
        "<!DOCTYPE html>\n<html lang=\"en\"{theme_attr}>\n<head>\n{head_prefix}{extra_head}</head>\n<body>\n{body_html}\n</body>\n</html>\n"
    );

    Ok(document)
}

/// Returns `true` if a URL must be blocked inside a Tier-2 HTML sandbox
/// (enforcing no network egress and SSRF protection against loopback, RFC1918
/// private networks, link-local / cloud metadata endpoints, and file URLs).
pub fn is_blocked_sandbox_url(raw_url: &str) -> bool {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower == "about:blank" || lower.starts_with("data:") || lower.starts_with("blob:") {
        return false;
    }
    // Every network / file / script scheme is blocked in strict offline sandbox mode,
    // and we also explicitly detect private/loopback/link-local hosts.
    let Ok(parsed) = Url::parse(trimmed) else {
        return true;
    };
    if is_private_or_loopback_host(&parsed) {
        return true;
    }
    true
}

/// Checks whether a parsed URL targets a loopback, RFC1918 private, link-local,
/// ULA, CGNAT, or unspecified host (SSRF guard reused by CDP/network interceptors).
pub fn is_private_or_loopback_host(url: &Url) -> bool {
    let Some(host_str) = url.host_str() else {
        return true;
    };
    let host_lower = host_str.trim_matches(['[', ']']).to_ascii_lowercase();
    if host_lower == "localhost"
        || host_lower.ends_with(".localhost")
        || host_lower.ends_with(".local")
        || host_lower == "metadata.google.internal"
    {
        return true;
    }
    if let Ok(ip) = host_lower.parse::<IpAddr>() {
        return is_non_public_ip(ip);
    }
    false
}

fn is_non_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_non_public_ipv4(v4),
        IpAddr::V6(v6) => is_non_public_ipv6(v6),
    }
}

fn is_non_public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        // CGNAT 100.64.0.0/10
        || (a == 100 && (64..=127).contains(&b))
        // Current network 0.0.0.0/8
        || a == 0
}

fn is_non_public_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return is_non_public_ipv4(mapped);
    }
    let seg0 = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        // Unique local address fc00::/7
        || (seg0 & 0xfe00) == 0xfc00
        // Link-local fe80::/10
        || (seg0 & 0xffc0) == 0xfe80
}

struct SnapshotProcessGroupGuard {
    child: AsyncGroupChild,
    #[cfg(unix)]
    pgid: Option<libc::pid_t>,
    disarmed: bool,
}

impl SnapshotProcessGroupGuard {
    fn new(child: AsyncGroupChild) -> Self {
        #[cfg(unix)]
        let pgid = child.id().and_then(|id| libc::pid_t::try_from(id).ok());
        Self {
            child,
            #[cfg(unix)]
            pgid,
            disarmed: false,
        }
    }

    fn disarm(&mut self) {
        self.disarmed = true;
    }

    async fn kill_and_reap(&mut self) {
        self.disarmed = true;
        let _ = self.child.start_kill();
        let _ = timeout(SNAPSHOT_PROCESS_GROUP_REAP_TIMEOUT, self.child.wait()).await;

        #[cfg(unix)]
        if let Some(pgid) = self.pgid {
            let deadline = tokio::time::Instant::now() + SNAPSHOT_PROCESS_GROUP_REAP_TIMEOUT;
            while tokio::time::Instant::now() < deadline {
                // SAFETY: signal 0 only checks whether any process in `-pgid` still exists.
                let alive = unsafe { libc::kill(-pgid, 0) } == 0
                    || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
                if !alive {
                    break;
                }
                tokio::time::sleep(SNAPSHOT_PROCESS_GROUP_REAP_POLL_INTERVAL).await;
            }
        }
    }
}

impl Drop for SnapshotProcessGroupGuard {
    fn drop(&mut self) {
        if !self.disarmed {
            let _ = self.child.start_kill();
        }
    }
}

/// Captures a PNG snapshot of a sandboxed HTML document using a local headless
/// Chromium-family browser when one is installed.
///
/// Degrades gracefully (`None`) when Chromium is absent or rendering times out,
/// so `vibex_render_html` never fails solely because a host lacks Chromium.
/// Network isolation is enforced both by the page's strict CSP and Chromium's
/// `--host-resolver-rules=MAP * ~NOTFOUND` + `--disable-background-networking`.
pub async fn capture_html_snapshot_png(
    sandboxed_html: &str,
    width: u32,
    height: u32,
    scratch_root: &Path,
) -> Option<CapturedHtmlSnapshot> {
    let installations = vibex_browser::discovery::cached_installations();
    let executable = installations.first()?.executable.clone();
    capture_html_snapshot_png_with_executable(
        Path::new(&executable),
        sandboxed_html,
        width,
        height,
        scratch_root,
        Duration::from_millis(SNAPSHOT_TIMEOUT_MS),
    )
    .await
}

fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    if dir.as_os_str().is_empty() || dir == Path::new(".") {
        return Ok(());
    }
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if let Ok(meta) = std::fs::symlink_metadata(dir)
            && meta.file_type().is_dir()
        {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

fn write_private_new_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if let Err(error) = file.set_permissions(std::fs::Permissions::from_mode(0o600)) {
            drop(file);
            let _ = std::fs::remove_file(path);
            return Err(error);
        }
    }
    if let Err(error) = file.write_all(bytes) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

fn prepare_private_snapshot_scratch(
    scratch_root: &Path,
    run_dir: &Path,
    sandboxed_html: &[u8],
) -> std::io::Result<PathBuf> {
    ensure_private_dir(scratch_root)?;
    if let Ok(meta) = std::fs::symlink_metadata(run_dir)
        && !meta.file_type().is_dir()
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "snapshot run directory path is not a regular directory",
        ));
    }
    ensure_private_dir(run_dir)?;
    let html_path = run_dir.join("index.html");
    if let Err(error) = write_private_new_file(&html_path, sandboxed_html) {
        let _ = std::fs::remove_dir_all(run_dir);
        return Err(error);
    }
    Ok(html_path)
}

async fn capture_html_snapshot_png_with_executable(
    executable: &Path,
    sandboxed_html: &str,
    width: u32,
    height: u32,
    scratch_root: &Path,
    snapshot_timeout: Duration,
) -> Option<CapturedHtmlSnapshot> {
    let render_width = width.clamp(360, 1440);
    let render_height = height.clamp(240, 1600);

    let run_dir = scratch_root.join(format!("snap-{}", uuid_like_token()));
    let scratch_root_owned = scratch_root.to_path_buf();
    let run_dir_for_prep = run_dir.clone();
    let html_bytes = sandboxed_html.as_bytes().to_vec();
    let Ok(Ok(html_path)) = tokio::task::spawn_blocking(move || {
        prepare_private_snapshot_scratch(&scratch_root_owned, &run_dir_for_prep, &html_bytes)
    })
    .await
    else {
        return None;
    };

    let png_path = run_dir.join("snapshot.png");
    let Ok(file_url) = Url::from_file_path(&html_path) else {
        let _ = tokio::fs::remove_dir_all(&run_dir).await;
        return None;
    };

    let mut cmd = Command::new(executable);
    vibex_core::process_environment::sanitize_inherited_appimage_environment(cmd.as_std_mut());
    vibex_core::process_environment::apply_windows_no_window(cmd.as_std_mut());
    cmd.arg("--headless=new")
        .arg("--disable-gpu")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-extensions")
        .arg("--disable-background-networking")
        .arg("--disable-sync")
        .arg("--disable-default-apps")
        .arg("--mute-audio")
        .arg("--hide-scrollbars")
        .arg("--host-resolver-rules=MAP * ~NOTFOUND")
        .arg(format!(
            "--user-data-dir={}",
            run_dir.join("profile").display()
        ))
        .arg(format!("--window-size={render_width},{render_height}"))
        .arg("--virtual-time-budget=1200")
        .arg(format!("--screenshot={}", png_path.display()))
        .arg(file_url.as_str())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);

    let runtime_handle = tokio::runtime::Handle::try_current().ok();
    let spawned = vibex_core::process_environment::spawn_on_parent_death_signal_thread(move || {
        let _runtime_guard = runtime_handle.as_ref().map(tokio::runtime::Handle::enter);
        vibex_core::process_environment::attach_parent_death_signal(cmd.as_std_mut());
        let mut process_group = cmd.group();
        #[cfg(windows)]
        process_group.creation_flags(vibex_core::process_environment::WINDOWS_CREATE_NO_WINDOW);
        process_group.kill_on_drop(true).spawn()
    });

    let result = match spawned {
        Ok(child) => {
            let mut guard = SnapshotProcessGroupGuard::new(child);
            match timeout(snapshot_timeout, guard.child.wait()).await {
                Ok(Ok(status)) if status.success() => {
                    guard.disarm();
                    read_bounded_snapshot_png(&png_path, MAX_SNAPSHOT_PNG_BYTES)
                        .await
                        .and_then(|png_bytes| {
                            let (w, h) = parse_png_dimensions(&png_bytes)?;
                            Some(CapturedHtmlSnapshot {
                                png_bytes,
                                width: w,
                                height: h,
                            })
                        })
                }
                Ok(Ok(_)) | Ok(Err(_)) | Err(_) => {
                    guard.kill_and_reap().await;
                    None
                }
            }
        }
        Err(_) => None,
    };

    let _ = tokio::fs::remove_dir_all(&run_dir).await;
    result
}

async fn read_bounded_snapshot_png(path: &Path, max_bytes: usize) -> Option<Vec<u8>> {
    use tokio::io::AsyncReadExt as _;

    #[cfg(not(unix))]
    {
        let lstat = tokio::fs::symlink_metadata(path).await.ok()?;
        if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
            return None;
        }
    }

    let mut options = tokio::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }

    let file = options.open(path).await.ok()?;
    let meta = file.metadata().await.ok()?;
    if !meta.file_type().is_file() || meta.len() > max_bytes as u64 {
        return None;
    }

    let initial_cap = usize::try_from(meta.len().min(max_bytes as u64).min(64 * 1024)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_cap);
    let limit = (max_bytes as u64).saturating_add(1);
    file.take(limit).read_to_end(&mut bytes).await.ok()?;
    if bytes.is_empty() || bytes.len() > max_bytes {
        return None;
    }
    Some(bytes)
}

fn uuid_like_token() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let ts = vibex_core::unix_timestamp_ms();
    format!("{pid}-{ts}-{seq}")
}

fn parse_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[..8] != PNG_MAGIC {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width == 0 || height == 0 {
        return None;
    }
    Some((width, height))
}

fn neutralize_sandbox_override_tags(input: &str) -> String {
    // Strip `<meta http-equiv="Content-Security-Policy" ...>`,
    // `<meta http-equiv="refresh" ...>`, and `<base ...>` case-insensitively.
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'<'
            && let Some(end_rel) = input[idx..].find('>')
        {
            let tag = &input[idx..=idx + end_rel];
            let lower = tag.to_ascii_lowercase();
            let is_csp_meta = lower.starts_with("<meta")
                && (lower.contains("content-security-policy") || lower.contains("refresh"));
            let is_base = lower.starts_with("<base ")
                || lower.starts_with("<base\t")
                || lower.starts_with("<base\n")
                || lower == "<base>";
            if is_csp_meta || is_base {
                idx += end_rel + 1;
                continue;
            }
        }
        let ch = input[idx..].chars().next().unwrap_or('\0');
        out.push(ch);
        idx += ch.len_utf8();
    }
    out
}

fn extract_head_and_body(input: &str) -> (String, String) {
    let lower = input.to_ascii_lowercase();
    let extra_head =
        if let (Some(h_start), Some(h_end)) = (lower.find("<head"), lower.find("</head>")) {
            if let Some(open_close) = input[h_start..].find('>') {
                let content_start = h_start + open_close + 1;
                if content_start <= h_end {
                    format!("{}\n", input[content_start..h_end].trim())
                } else {
                    String::new()
                }
            } else {
                String::new()
            }
        } else {
            String::new()
        };

    let body = if let (Some(b_start), Some(b_end)) = (lower.find("<body"), lower.rfind("</body>")) {
        if let Some(open_close) = input[b_start..].find('>') {
            let content_start = b_start + open_close + 1;
            if content_start <= b_end {
                input[content_start..b_end].trim().to_string()
            } else {
                input.to_string()
            }
        } else {
            input.to_string()
        }
    } else if !extra_head.is_empty() {
        // Document had <head> without explicit <body>; strip <head>..</head> and outer <html>.
        let mut remainder = input.to_string();
        if let (Some(h_start), Some(h_end)) = (
            remainder.to_ascii_lowercase().find("<head"),
            remainder.to_ascii_lowercase().find("</head>"),
        ) {
            remainder.replace_range(h_start..h_end + "</head>".len(), "");
        }
        strip_outer_html_tags(&remainder)
    } else {
        strip_outer_html_tags(input)
    };

    (extra_head, body)
}

fn strip_outer_html_tags(input: &str) -> String {
    let mut text = input.trim().to_string();
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("<!doctype")
        && let Some(end) = text.find('>')
    {
        text = text[end + 1..].trim().to_string();
    }
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("<html")
        && let Some(end) = text.find('>')
    {
        text = text[end + 1..].trim().to_string();
    }
    let lower = text.to_ascii_lowercase();
    if let Some(pos) = lower.rfind("</html>") {
        text = text[..pos].trim().to_string();
    }
    text
}

fn escape_html(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn build_bridge_script(
    surface_id_json: &str,
    revision: u32,
    origin_label_json: &str,
    tool_input_json: &str,
    tool_result_json: &str,
) -> String {
    format!(
        r##"(function() {{
  "use strict";
  const surfaceId = {surface_id_json};
  const revision = {revision};
  const originLabel = {origin_label_json};
  const initialToolInput = {tool_input_json};
  const initialToolResult = {tool_result_json};
  let nextReqSeq = 1;
  let lastTrustedGestureAt = 0;
  const pendingRequests = new Map();

  function markGesture(event) {{
    if (event && event.isTrusted) {{
      lastTrustedGestureAt = Date.now();
    }}
  }}
  ["pointerdown", "mousedown", "touchstart", "click", "keydown"].forEach(function(evt) {{
    document.addEventListener(evt, markGesture, true);
  }});

  function hasRecentUserGesture() {{
    try {{
      if (navigator && navigator.userActivation && navigator.userActivation.isActive) {{
        return true;
      }}
    }} catch (_) {{}}
    return Date.now() - lastTrustedGestureAt <= 5000;
  }}

  function postBridge(message) {{
    try {{
      if (typeof window.__vibexBridge === "function") {{
        window.__vibexBridge(JSON.stringify(message));
        return true;
      }}
      if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.vibexBridge) {{
        window.webkit.messageHandlers.vibexBridge.postMessage(message);
        return true;
      }}
      if (window.VibexAndroidBridge && typeof window.VibexAndroidBridge.postMessage === "function") {{
        window.VibexAndroidBridge.postMessage(JSON.stringify(message));
        return true;
      }}
      if (window.nsh && typeof window.nsh.postMessage === "function") {{
        window.nsh.postMessage(JSON.stringify(message));
        return true;
      }}
      if (window.parent && window.parent !== window) {{
        window.parent.postMessage(message, "*");
        return true;
      }}
    }} catch (_) {{}}
    return false;
  }}

  function resolveBridgeReply(requestId, response) {{
    const entry = pendingRequests.get(String(requestId));
    if (!entry) return;
    pendingRequests.delete(String(requestId));
    if (entry.timer) clearTimeout(entry.timer);
    if (response && response.ok === false) {{
      const err = new Error(response.errorMessage || response.errorCode || "MCP App bridge request rejected");
      err.code = response.errorCode || "bridge_rejected";
      entry.reject(err);
    }} else {{
      entry.resolve(response ? response.result : null);
    }}
  }}

  Object.defineProperty(window, "__vibexResolveBridge", {{
    value: resolveBridgeReply,
    configurable: false,
    writable: false
  }});

  function sendMcpRequest(method, params) {{
    const requestId = "mcp_" + Date.now() + "_" + (nextReqSeq++);
    const userGesture = hasRecentUserGesture();
    return new Promise(function(resolve, reject) {{
      const timer = setTimeout(function() {{
        pendingRequests.delete(requestId);
        reject(new Error("MCP App bridge request timed out"));
      }}, 120000);
      pendingRequests.set(requestId, {{ resolve: resolve, reject: reject, timer: timer }});
      const sent = postBridge({{
        type: "vibex:mcp_request",
        requestId: requestId,
        surfaceId: surfaceId,
        revision: revision,
        method: String(method || ""),
        params: params && typeof params === "object" ? params : {{}},
        userGesture: userGesture
      }});
      if (!sent) {{
        clearTimeout(timer);
        pendingRequests.delete(requestId);
        reject(new Error("Vibex host bridge is unavailable"));
      }}
    }});
  }}

  function setTheme(mode) {{
    if (mode === "dark" || mode === "light") {{
      document.documentElement.setAttribute("data-vibex-theme", mode);
    }}
  }}

  window.open = function(url) {{
    if (typeof url === "string" && url.trim()) {{
      sendMcpRequest("ui/open-link", {{ url: url.trim() }}).catch(function() {{}});
    }}
    return null;
  }};

  document.addEventListener("click", function(event) {{
    const anchor = event.target && event.target.closest ? event.target.closest("a[href]") : null;
    if (!anchor) return;
    const href = (anchor.getAttribute("href") || "").trim();
    if (href.startsWith("#")) return;
    event.preventDefault();
    event.stopPropagation();
    if (/^https?:\/\//i.test(href)) {{
      sendMcpRequest("ui/open-link", {{ url: href }}).catch(function() {{}});
    }} else {{
      postBridge({{ type: "vibex:link", surfaceId: surfaceId, revision: revision, href: href }});
    }}
  }}, true);

  document.addEventListener("submit", function(event) {{
    event.preventDefault();
  }}, true);

  window.addEventListener("message", function(event) {{
    const data = event && event.data;
    if (!data || typeof data !== "object") return;
    if (data.type === "vibex:theme") {{
      setTheme(data.mode);
    }} else if (data.type === "vibex:mcp_response" && data.requestId) {{
      resolveBridgeReply(data.requestId, data);
    }}
  }});

  const mcpApi = Object.freeze({{
    request: sendMcpRequest,
    callTool: function(name, args) {{
      return sendMcpRequest("tools/call", {{ name: String(name || ""), arguments: args && typeof args === "object" ? args : {{}} }});
    }},
    sendMessage: function(content) {{
      const params = typeof content === "string"
        ? {{ role: "user", content: [{{ type: "text", text: content }}] }}
        : (content && typeof content === "object" ? content : {{}});
      return sendMcpRequest("ui/message", params);
    }},
    openLink: function(url) {{
      return sendMcpRequest("ui/open-link", {{ url: String(url || "") }});
    }},
    updateModelContext: function(content) {{
      const params = typeof content === "string"
        ? {{ content: [{{ type: "text", text: content }}] }}
        : (content && typeof content === "object" ? content : {{}});
      return sendMcpRequest("ui/update-model-context", params);
    }}
  }});

  window.vibex = Object.freeze({{
    surfaceId: surfaceId,
    revision: revision,
    originLabel: originLabel,
    initialToolInput: initialToolInput,
    initialToolResult: initialToolResult,
    mcp: mcpApi,
    sendAction: function(actionId, payload) {{
      postBridge({{
        type: "vibex:action",
        surfaceId: surfaceId,
        revision: revision,
        actionId: String(actionId || ""),
        payload: payload && typeof payload === "object" ? payload : {{}}
      }});
    }},
    notifyResize: function(height) {{
      const h = Number(height);
      if (Number.isFinite(h) && h > 0) {{
        postBridge({{ type: "vibex:resize", surfaceId: surfaceId, revision: revision, height: Math.round(h) }});
      }}
    }},
    setTheme: setTheme
  }});

  window.addEventListener("DOMContentLoaded", function() {{
    try {{
      if (initialToolInput !== null) {{
        window.dispatchEvent(new MessageEvent("message", {{
          data: {{ jsonrpc: "2.0", method: "ui/notifications/tool-input", params: {{ arguments: initialToolInput }} }}
        }}));
      }}
      if (initialToolResult !== null) {{
        window.dispatchEvent(new MessageEvent("message", {{
          data: {{ jsonrpc: "2.0", method: "ui/notifications/tool-result", params: initialToolResult }}
        }}));
      }}
      window.dispatchEvent(new CustomEvent("vibex:mcp-init", {{
        detail: {{ surfaceId: surfaceId, revision: revision, originLabel: originLabel, toolInput: initialToolInput, toolResult: initialToolResult }}
      }}));
    }} catch (_) {{}}
    let lastReportedHeight = 0;
    let lastViewportHeight = window.innerHeight || 0;
    let viewportCoupled = false;
    let resizeTimer = 0;
    const RESIZE_SETTLE_MS = 120;

    function measureContentHeight() {{
      const body = document.body;
      const docEl = document.documentElement;
      if (!body) return 0;
      const bodyRect = body.getBoundingClientRect();
      const bodyStyle = window.getComputedStyle ? window.getComputedStyle(body) : null;
      const padBottom = bodyStyle ? (parseFloat(bodyStyle.paddingBottom) || 0) : 0;
      const marginBottom = bodyStyle ? (parseFloat(bodyStyle.marginBottom) || 0) : 0;
      let childrenBottom = 0;
      const children = body.children || [];
      for (let i = 0; i < children.length; i++) {{
        const child = children[i];
        const tag = child.tagName;
        if (tag === "SCRIPT" || tag === "STYLE" || tag === "LINK" || tag === "META" || tag === "TEMPLATE") {{
          continue;
        }}
        const rect = child.getBoundingClientRect();
        if (rect.width === 0 && rect.height === 0) continue;
        const childStyle = window.getComputedStyle ? window.getComputedStyle(child) : null;
        if (childStyle && childStyle.display === "none") continue;
        const childMarginBottom = childStyle ? (parseFloat(childStyle.marginBottom) || 0) : 0;
        const bottom = (rect.bottom - bodyRect.top) + childMarginBottom;
        if (bottom > childrenBottom) childrenBottom = bottom;
      }}
      const measuredChildren = childrenBottom > 0 ? Math.ceil(childrenBottom + padBottom + marginBottom) : 0;
      const scrollHeight = Math.max(body.scrollHeight || 0, docEl ? (docEl.scrollHeight || 0) : 0);
      if (scrollHeight > (window.innerHeight || 0) + 2) {{
        return Math.max(scrollHeight, measuredChildren);
      }}
      return measuredChildren > 0 ? measuredChildren : scrollHeight;
    }}

    function reportResizeNow() {{
      resizeTimer = 0;
      if (viewportCoupled) return;
      const currentVh = window.innerHeight || 0;
      const next = Math.round(measureContentHeight());
      if (!Number.isFinite(next) || next <= 0) return;
      if (lastReportedHeight > 0) {{
        const vhDelta = currentVh - lastViewportHeight;
        const heightDelta = next - lastReportedHeight;
        if (vhDelta > 4 && heightDelta >= vhDelta * 0.5) {{
          viewportCoupled = true;
          lastViewportHeight = currentVh;
          return;
        }}
        if (Math.abs(heightDelta) < 8) {{
          lastViewportHeight = currentVh;
          return;
        }}
      }}
      lastViewportHeight = currentVh;
      lastReportedHeight = next;
      window.vibex.notifyResize(next);
    }}

    function scheduleResizeReport() {{
      if (viewportCoupled) return;
      if (resizeTimer) clearTimeout(resizeTimer);
      resizeTimer = setTimeout(reportResizeNow, RESIZE_SETTLE_MS);
    }}

    if (typeof ResizeObserver === "function" && document.body) {{
      const observer = new ResizeObserver(scheduleResizeReport);
      observer.observe(document.body);
    }}
    window.addEventListener("load", scheduleResizeReport);
    if (document.fonts && document.fonts.ready && typeof document.fonts.ready.then === "function") {{
      document.fonts.ready.then(scheduleResizeReport).catch(function() {{}});
    }}
    scheduleResizeReport();
  }});
}})();"##
    )
}

const VIBEX_SANDBOX_THEME_CSS: &str = r#":root {
  color-scheme: light dark;
  --background: oklch(1 0 0);
  --foreground: oklch(0.312 0.009 285.9);
  --card: oklch(1 0 0);
  --card-foreground: oklch(0.312 0.009 285.9);
  --primary: oklch(0.258 0.009 285.7);
  --primary-foreground: oklch(0.985 0 0);
  --secondary: oklch(0.958 0.003 286.3);
  --secondary-foreground: oklch(0.312 0.009 285.9);
  --muted: oklch(0.945 0.004 286.3);
  --muted-foreground: oklch(0.5 0.012 285.9);
  --accent: oklch(0.95 0.004 286.3);
  --accent-foreground: oklch(0.258 0.009 285.7);
  --destructive: oklch(0.577 0.245 27.325);
  --warning: oklch(0.721 0.17 72.5);
  --border: oklch(0 0 0 / 10%);
  --radius: 8px;
  --chart-1: oklch(0.62 0.205 255);
  --chart-2: oklch(0.67 0.18 160);
  --chart-3: oklch(0.78 0.17 88);
  --chart-4: oklch(0.64 0.2 320);
  --chart-5: oklch(0.68 0.17 215);
  --chart-6: oklch(0.65 0.22 28);
  --font-sans: "Inter Variable", -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
  --font-mono: ui-monospace, "SFMono-Regular", Consolas, "Liberation Mono", Menlo, monospace;
}
@media (prefers-color-scheme: dark) {
  :root:not([data-vibex-theme="light"]) {
    --background: oklch(0.158 0 0);
    --foreground: oklch(0.922 0 0);
    --card: oklch(0.21 0 0);
    --card-foreground: oklch(0.922 0 0);
    --primary: oklch(0.92 0.004 286.32);
    --primary-foreground: oklch(0.122 0 0);
    --secondary: oklch(0.256 0 0);
    --secondary-foreground: oklch(0.922 0 0);
    --muted: oklch(0.256 0 0);
    --muted-foreground: oklch(0.708 0 0);
    --accent: oklch(0.256 0 0);
    --accent-foreground: oklch(0.922 0 0);
    --destructive: oklch(0.704 0.191 22.216);
    --warning: oklch(0.792 0.184 86.047);
    --border: oklch(1 0 0 / 10%);
    --chart-1: oklch(0.72 0.18 255);
    --chart-2: oklch(0.75 0.17 160);
    --chart-3: oklch(0.82 0.16 88);
    --chart-4: oklch(0.72 0.18 320);
    --chart-5: oklch(0.76 0.15 215);
    --chart-6: oklch(0.73 0.2 28);
  }
}
:root[data-vibex-theme="dark"] {
  color-scheme: dark;
  --background: oklch(0.158 0 0);
  --foreground: oklch(0.922 0 0);
  --card: oklch(0.21 0 0);
  --card-foreground: oklch(0.922 0 0);
  --primary: oklch(0.92 0.004 286.32);
  --primary-foreground: oklch(0.122 0 0);
  --secondary: oklch(0.256 0 0);
  --secondary-foreground: oklch(0.922 0 0);
  --muted: oklch(0.256 0 0);
  --muted-foreground: oklch(0.708 0 0);
  --accent: oklch(0.256 0 0);
  --accent-foreground: oklch(0.922 0 0);
  --destructive: oklch(0.704 0.191 22.216);
  --warning: oklch(0.792 0.184 86.047);
  --border: oklch(1 0 0 / 10%);
  --chart-1: oklch(0.72 0.18 255);
  --chart-2: oklch(0.75 0.17 160);
  --chart-3: oklch(0.82 0.16 88);
  --chart-4: oklch(0.72 0.18 320);
  --chart-5: oklch(0.76 0.15 215);
  --chart-6: oklch(0.73 0.2 28);
}
*, *::before, *::after { box-sizing: border-box; }
:where(html) {
  margin: 0;
  padding: 0;
  background: var(--background);
}
:where(body) {
  margin: 0;
  padding: 16px;
  background: var(--background);
  color: var(--foreground);
  font-family: var(--font-sans);
  font-size: 14px;
  line-height: 1.5;
  -webkit-font-smoothing: antialiased;
}
code, pre { font-family: var(--font-mono); }
svg, img, canvas { max-width: 100%; height: auto; }
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn builds_strict_csp_first_and_strips_override_attempts() {
        let raw = r#"<!DOCTYPE html>
<html>
<head>
  <meta http-equiv="Content-Security-Policy" content="default-src * 'unsafe-eval'">
  <meta http-equiv="refresh" content="0;url=https://evil.example">
  <base href="https://evil.example/">
  <style>.box { color: var(--primary); }</style>
</head>
<body><div class="box">Architecture</div></body>
</html>"#;

        let doc = build_sandboxed_html_document("Diagram", raw, "uis_123", 2, Some("dark"))
            .expect("valid html");
        let head_start = doc.find("<head>").unwrap();
        let csp_pos = doc.find("http-equiv=\"Content-Security-Policy\"").unwrap();
        let style_pos = doc.find(".box { color: var(--primary); }").unwrap();
        assert!(csp_pos > head_start && csp_pos < style_pos);
        assert!(doc.contains("default-src 'none'"));
        assert!(doc.contains("connect-src 'none'"));
        assert!(!doc.contains("unsafe-eval"));
        assert!(!doc.contains("evil.example"));
        assert!(!doc.contains("<base "));
        assert!(doc.contains("--chart-1:"));
        assert!(doc.contains("window.vibex = Object.freeze"));
        assert!(doc.contains("data-vibex-theme=\"dark\""));
    }

    #[test]
    fn blocks_ssrf_private_loopback_and_network_urls() {
        assert!(!is_blocked_sandbox_url("data:image/png;base64,AAAA"));
        assert!(!is_blocked_sandbox_url("about:blank"));
        for blocked in [
            "http://127.0.0.1:8080/secret",
            "http://localhost:3000/api",
            "http://169.254.169.254/latest/meta-data/",
            "http://10.0.0.1/admin",
            "http://172.16.0.1/internal",
            "http://192.168.1.1/router",
            "http://[::1]:9222/json",
            "http://[fe80::1]/",
            "http://[fc00::1]/",
            "file:///etc/passwd",
            "https://example.com/script.js",
            "ws://127.0.0.1:9000",
        ] {
            assert!(
                is_blocked_sandbox_url(blocked),
                "expected blocked: {blocked}"
            );
        }
    }

    #[test]
    fn inlines_workspace_png_and_rejects_traversal_dotfiles_and_non_images() {
        let dir = tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        // Minimal 1x1 PNG bytes
        let png_bytes = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\x00\x00\x00\x90wS\xde";
        std::fs::write(workspace.join("chart.png"), png_bytes).unwrap();
        std::fs::write(workspace.join(".env"), b"SECRET=1").unwrap();
        std::fs::write(workspace.join("notes.txt"), b"hello").unwrap();
        std::fs::write(outside.join("secret.png"), png_bytes).unwrap();

        let html = r#"<img src="vibex-asset://chart"><img src="{{asset:chart}}">"#;
        let inlined = inline_workspace_html_assets(
            html,
            &[UiHtmlAssetInput {
                name: "chart".to_string(),
                path: "chart.png".to_string(),
            }],
            std::slice::from_ref(&workspace),
        )
        .expect("workspace png allowed");
        assert!(inlined.contains("data:image/png;base64,"));
        assert!(!inlined.contains("vibex-asset://"));
        assert!(!inlined.contains("{{asset:chart}}"));

        // Path traversal rejected
        assert!(
            inline_workspace_html_assets(
                html,
                &[UiHtmlAssetInput {
                    name: "escape".to_string(),
                    path: "../outside/secret.png".to_string(),
                }],
                std::slice::from_ref(&workspace),
            )
            .is_err()
        );

        // Dotfile rejected
        assert!(
            inline_workspace_html_assets(
                html,
                &[UiHtmlAssetInput {
                    name: "env".to_string(),
                    path: ".env".to_string(),
                }],
                std::slice::from_ref(&workspace),
            )
            .is_err()
        );

        // Non-image rejected
        assert!(
            inline_workspace_html_assets(
                html,
                &[UiHtmlAssetInput {
                    name: "notes".to_string(),
                    path: "notes.txt".to_string(),
                }],
                std::slice::from_ref(&workspace),
            )
            .is_err()
        );

        // Symlink escaping workspace rejected on unix
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.join("secret.png"), workspace.join("link.png"))
                .unwrap();
            assert!(
                inline_workspace_html_assets(
                    html,
                    &[UiHtmlAssetInput {
                        name: "sym".to_string(),
                        path: "link.png".to_string(),
                    }],
                    std::slice::from_ref(&workspace),
                )
                .is_err()
            );
        }
    }

    #[test]
    fn mcp_app_csp_allows_only_validated_public_https_origins() {
        assert_eq!(build_csp_header(None), UI_SURFACE_STRICT_CSP);
        assert_eq!(
            build_csp_header(Some(&UiMcpAppCsp::default())),
            UI_SURFACE_STRICT_CSP
        );

        let csp = UiMcpAppCsp {
            connect_domains: vec![
                "https://api.example.com".to_string(),
                "http://insecure.example.com".to_string(),
                "https://127.0.0.1:8443".to_string(),
                "https://169.254.169.254".to_string(),
                "https://10.0.0.5".to_string(),
                "https://*.wildcard.example.com".to_string(),
                "https://evil.example; script-src 'unsafe-eval'".to_string(),
            ],
            resource_domains: vec![
                "cdn.example.com".to_string(),
                "https://localhost:3000".to_string(),
            ],
        };
        let header = build_csp_header(Some(&csp));
        assert!(header.contains("connect-src https://api.example.com;"));
        assert!(header.contains("img-src data: blob: https://cdn.example.com;"));
        assert!(!header.contains("insecure.example.com"));
        assert!(!header.contains("127.0.0.1"));
        assert!(!header.contains("169.254.169.254"));
        assert!(!header.contains("10.0.0.5"));
        assert!(!header.contains("wildcard.example.com"));
        assert!(!header.contains("unsafe-eval"));
        assert!(!header.contains("localhost"));

        assert!(is_allowed_mcp_app_url(
            "https://api.example.com/v1/query",
            Some(&csp)
        ));
        assert!(is_allowed_mcp_app_url(
            "https://cdn.example.com/logo.png",
            Some(&csp)
        ));
        assert!(!is_allowed_mcp_app_url(
            "https://other.example.com/x",
            Some(&csp)
        ));
        assert!(!is_allowed_mcp_app_url(
            "https://127.0.0.1:8443/internal",
            Some(&csp)
        ));
    }

    #[test]
    fn sandboxed_mcp_app_document_injects_bridge_and_initial_payloads() {
        let csp = UiMcpAppCsp {
            connect_domains: vec!["https://api.example.com".to_string()],
            resource_domains: vec![],
        };
        let input = serde_json::json!({ "query": "SELECT 1" });
        let result = serde_json::json!({ "rows": [[1]] });
        let doc = build_sandboxed_mcp_app_document(
            "DB Explorer",
            "<div id=\"app\">ready</div>",
            "uis_mcp_1",
            1,
            Some("dark"),
            Some(&csp),
            Some("MCP · postgres"),
            Some(&input),
            Some(&result),
        )
        .expect("mcp app doc");

        assert!(doc.contains("connect-src https://api.example.com;"));
        assert!(doc.contains("window.__vibexBridge"));
        assert!(doc.contains("window.nsh.postMessage"));
        assert!(doc.contains("measureContentHeight"));
        assert!(doc.contains("__vibexResolveBridge"));
        assert!(doc.contains("ui/notifications/tool-input"));
        assert!(doc.contains("ui/notifications/tool-result"));
        assert!(doc.contains("MCP · postgres"));
        assert!(doc.contains("SELECT 1"));
    }

    #[test]
    fn sandboxed_html_avoids_html_padding_and_guards_viewport_resize_loops() {
        let doc = build_sandboxed_html_document(
            "Full Viewport App",
            "<!DOCTYPE html><html><head><style>* { margin: 0; padding: 0; } .app { min-height: 100vh; }</style></head><body><div class=\"app\">Hello</div></body></html>",
            "uis_vh_1",
            1,
            Some("dark"),
        )
        .expect("valid html");

        assert!(doc.contains(":where(html) {\n  margin: 0;\n  padding: 0;"));
        assert!(doc.contains(":where(body) {"));
        assert!(!doc.contains("html, body {\n  margin: 0;\n  padding: 16px;"));
        assert!(doc.contains("viewportCoupled"));
        assert!(doc.contains("RESIZE_SETTLE_MS"));
    }

    #[test]
    fn html_snapshot_browser_spawn_applies_windows_no_window_and_linux_pdeathsig() {
        let source = include_str!("ui_sandbox.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("ui_sandbox.rs test module boundary");
        assert!(production.contains("sanitize_inherited_appimage_environment"));
        assert!(production.contains("apply_windows_no_window"));
        assert!(production.contains("spawn_on_parent_death_signal_thread"));
        assert!(production.contains("attach_parent_death_signal"));
        assert!(!production.contains("cmd.status()"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn html_snapshot_timeout_kills_and_reaps_wrapper_and_grandchild_process_group() {
        use std::os::unix::fs::PermissionsExt as _;

        let temp = tempfile::tempdir().unwrap();
        let scratch_root = temp.path().join("scratch");
        std::fs::create_dir_all(&scratch_root).unwrap();

        let pids_tmp = temp.path().join("pids.tmp");
        let pids_file = temp.path().join("pids.txt");
        let wrapper = temp.path().join("fake-chromium.sh");
        let script = format!(
            "#!/bin/sh\n\
             sleep 60 &\n\
             grandchild=$!\n\
             printf '%s %s\\n' \"$$\" \"$grandchild\" > \"{}\"\n\
             mv \"{}\" \"{}\"\n\
             wait \"$grandchild\"\n",
            pids_tmp.display(),
            pids_tmp.display(),
            pids_file.display()
        );
        std::fs::write(&wrapper, script).unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();

        let captured = capture_html_snapshot_png_with_executable(
            &wrapper,
            "<!DOCTYPE html><html><body>slow render</body></html>",
            800,
            600,
            &scratch_root,
            Duration::from_millis(500),
        )
        .await;
        assert!(captured.is_none(), "timed-out snapshot must return None");

        let raw_pids = std::fs::read_to_string(&pids_file)
            .expect("wrapper script should have recorded wrapper and grandchild PIDs");
        let mut parts = raw_pids.split_whitespace();
        let wrapper_pid: libc::pid_t = parts
            .next()
            .expect("wrapper pid")
            .parse()
            .expect("valid wrapper pid");
        let grandchild_pid: libc::pid_t = parts
            .next()
            .expect("grandchild pid")
            .parse()
            .expect("valid grandchild pid");
        assert!(wrapper_pid > 0 && grandchild_pid > 0 && wrapper_pid != grandchild_pid);

        for (label, pid) in [("wrapper", wrapper_pid), ("grandchild", grandchild_pid)] {
            // SAFETY: signal 0 only probes process existence.
            let rc = unsafe { libc::kill(pid, 0) };
            let err = std::io::Error::last_os_error();
            assert_eq!(
                rc, -1,
                "{label} PID {pid} must be terminated on snapshot timeout"
            );
            assert_eq!(
                err.raw_os_error(),
                Some(libc::ESRCH),
                "{label} PID {pid} must be reaped (ESRCH), got {err}"
            );
        }

        let remaining_entries: Vec<_> = std::fs::read_dir(&scratch_root)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(
            remaining_entries.is_empty(),
            "run_dir must be removed after killing the process group"
        );
    }

    #[test]
    fn private_snapshot_scratch_enforces_0700_0600_and_rejects_symlinked_index() {
        let temp = tempfile::tempdir().unwrap();
        let scratch_root = temp.path().join("scratch");
        std::fs::create_dir_all(&scratch_root).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&scratch_root, std::fs::Permissions::from_mode(0o755))
                .unwrap();
        }

        let run_dir = scratch_root.join("snap-private");
        let html = b"<!DOCTYPE html><html><body>private card</body></html>";
        let html_path =
            prepare_private_snapshot_scratch(&scratch_root, &run_dir, html).expect("prepare");
        assert_eq!(html_path, run_dir.join("index.html"));
        assert_eq!(std::fs::read(&html_path).unwrap(), html);

        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt as _, symlink};

            assert_eq!(
                std::fs::metadata(&scratch_root)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700,
                "scratch_root must be tightened to 0700"
            );
            assert_eq!(
                std::fs::metadata(&run_dir).unwrap().permissions().mode() & 0o777,
                0o700,
                "run_dir must be created with mode 0700"
            );
            assert_eq!(
                std::fs::metadata(&html_path).unwrap().permissions().mode() & 0o777,
                0o600,
                "index.html must be created with mode 0600"
            );

            // "." must be accepted without altering directory permissions.
            ensure_private_dir(Path::new(".")).expect("dot dir no-op");

            // Symlinked scratch_root must not have its target permissions mutated.
            let external_dir = temp.path().join("external-dir");
            std::fs::create_dir_all(&external_dir).unwrap();
            std::fs::set_permissions(&external_dir, std::fs::Permissions::from_mode(0o755))
                .unwrap();
            let linked_root = temp.path().join("linked-scratch");
            symlink(&external_dir, &linked_root).unwrap();
            ensure_private_dir(&linked_root).unwrap();
            assert_eq!(
                std::fs::metadata(&external_dir)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o755,
                "ensure_private_dir must not follow symlinks when tightening permissions"
            );

            // Pre-existing symlinked index.html inside run_dir must be rejected and run_dir cleaned up.
            let victim = temp.path().join("victim.html");
            std::fs::write(&victim, b"untouched").unwrap();
            let symlink_run_dir = scratch_root.join("snap-symlink");
            std::fs::create_dir_all(&symlink_run_dir).unwrap();
            symlink(&victim, symlink_run_dir.join("index.html")).unwrap();

            let err = prepare_private_snapshot_scratch(&scratch_root, &symlink_run_dir, html)
                .expect_err("pre-existing symlinked index.html must be rejected");
            assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
            assert_eq!(
                std::fs::read(&victim).unwrap(),
                b"untouched",
                "create_new(true) must never write through a pre-existing symlink"
            );
            assert!(
                !symlink_run_dir.exists(),
                "run_dir must be cleaned up when index.html creation fails"
            );

            // Pre-existing symlink at run_dir itself must be rejected without touching its target.
            let linked_run_dir = scratch_root.join("snap-linked-dir");
            symlink(&external_dir, &linked_run_dir).unwrap();
            let err = prepare_private_snapshot_scratch(&scratch_root, &linked_run_dir, html)
                .expect_err("symlinked run_dir must be rejected");
            assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
            assert!(external_dir.is_dir());
            assert!(!external_dir.join("index.html").exists());
        }
    }

    #[tokio::test]
    async fn bounded_snapshot_png_streams_regular_files_and_rejects_oversize_dirs_symlinks_and_fifos()
     {
        let temp = tempfile::tempdir().unwrap();
        let png_bytes = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\x00\x00\x00\x90wS\xde";

        let valid = temp.path().join("valid.png");
        std::fs::write(&valid, png_bytes).unwrap();
        assert_eq!(
            read_bounded_snapshot_png(&valid, png_bytes.len()).await,
            Some(png_bytes.to_vec())
        );

        let empty = temp.path().join("empty.png");
        std::fs::write(&empty, b"").unwrap();
        assert!(read_bounded_snapshot_png(&empty, 128).await.is_none());

        let oversize = temp.path().join("oversize.png");
        std::fs::write(&oversize, vec![b'P'; 129]).unwrap();
        assert!(read_bounded_snapshot_png(&oversize, 128).await.is_none());

        let dir_path = temp.path().join("dir.png");
        std::fs::create_dir_all(&dir_path).unwrap();
        assert!(read_bounded_snapshot_png(&dir_path, 128).await.is_none());

        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt as _;
            use std::os::unix::fs::{PermissionsExt as _, symlink};

            let link = temp.path().join("link.png");
            symlink(&valid, &link).unwrap();
            assert!(read_bounded_snapshot_png(&link, 128).await.is_none());

            let fifo = temp.path().join("pipe.png");
            let c_fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
            assert!(read_bounded_snapshot_png(&fifo, 128).await.is_none());

            // End-to-end check: a browser executable that replaces snapshot.png with a symlink
            // must be rejected cleanly by capture_html_snapshot_png_with_executable.
            let scratch_root = temp.path().join("scratch");
            std::fs::create_dir_all(&scratch_root).unwrap();
            let symlink_writer = temp.path().join("fake-symlink-chromium.sh");
            let script = format!(
                "#!/bin/sh\n\
                 for arg in \"$@\"; do\n\
                   case \"$arg\" in\n\
                     --screenshot=*) ln -s \"{}\" \"${{arg#--screenshot=}}\" ;;\n\
                   esac\n\
                 done\n\
                 exit 0\n",
                valid.display()
            );
            std::fs::write(&symlink_writer, script).unwrap();
            std::fs::set_permissions(&symlink_writer, std::fs::Permissions::from_mode(0o755))
                .unwrap();
            let captured = capture_html_snapshot_png_with_executable(
                &symlink_writer,
                "<!DOCTYPE html><html><body>hi</body></html>",
                640,
                480,
                &scratch_root,
                Duration::from_secs(2),
            )
            .await;
            assert!(
                captured.is_none(),
                "symlinked snapshot.png must be rejected by O_NOFOLLOW"
            );
        }
    }

    #[test]
    fn inline_html_assets_rejects_oversize_total_limit_directories_and_fifos() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let html = r#"<img src="vibex-asset://a"><img src="vibex-asset://b">"#;

        let oversize = workspace.join("huge.png");
        std::fs::write(&oversize, vec![0u8; UI_SURFACE_MAX_HTML_ASSET_BYTES + 1]).unwrap();
        let err = inline_workspace_html_assets(
            html,
            &[UiHtmlAssetInput {
                name: "a".to_string(),
                path: "huge.png".to_string(),
            }],
            std::slice::from_ref(&workspace),
        )
        .unwrap_err();
        assert_eq!(err.code, "ui_html_asset_too_large");

        // Cumulative total budget enforcement across multiple valid-sized assets.
        let chunk_size = UI_SURFACE_MAX_HTML_ASSET_BYTES;
        let count_to_exceed = (UI_SURFACE_MAX_HTML_TOTAL_ASSET_BYTES / chunk_size) + 1;
        let mut many_assets = Vec::new();
        for idx in 0..count_to_exceed {
            let filename = format!("part_{idx}.png");
            std::fs::write(workspace.join(&filename), vec![0u8; chunk_size]).unwrap();
            many_assets.push(UiHtmlAssetInput {
                name: format!("p{idx}"),
                path: filename,
            });
        }
        let err =
            inline_workspace_html_assets(html, &many_assets, std::slice::from_ref(&workspace))
                .unwrap_err();
        assert_eq!(err.code, "ui_html_assets_total_too_large");

        // Directory with image extension must be rejected as not a regular file.
        let dir_asset = workspace.join("folder.png");
        std::fs::create_dir_all(&dir_asset).unwrap();
        let err = inline_workspace_html_assets(
            html,
            &[UiHtmlAssetInput {
                name: "a".to_string(),
                path: "folder.png".to_string(),
            }],
            std::slice::from_ref(&workspace),
        )
        .unwrap_err();
        assert_eq!(err.code, "ui_html_asset_not_file");

        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt as _;

            let fifo = workspace.join("pipe.png");
            let c_fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
            let err = inline_workspace_html_assets(
                html,
                &[UiHtmlAssetInput {
                    name: "a".to_string(),
                    path: "pipe.png".to_string(),
                }],
                std::slice::from_ref(&workspace),
            )
            .unwrap_err();
            assert_eq!(err.code, "ui_html_asset_not_file");
        }
    }
}
