//! Persistent MCP stdio transport and conservative capability probing for
//! `cua-driver`.
//!
//! `cua-driver 0.79.x` exposes a long-lived newline-delimited JSON-RPC 2.0
//! stdio server via `cua-driver mcp --legacy-mcp [--socket <path> | --direct]`.
//! Speaking to one persistent child process eliminates per-action CLI fork
//! latency and preserves driver-side session state required by `zoom`
//! coordinate translation and synthetic agent cursor controls.
//!
//! Compatibility notes verified against live `cua-driver 0.31.0` and `0.79.3`:
//!
//! * Over MCP, screenshot-bearing tools (`get_desktop_state`,
//!   `get_window_state`, `zoom`) return metadata in `structuredContent` and the
//!   encoded image bytes in `content[]` blocks with `type == "image"`. The
//!   normalizer merges image blocks back into the reply object so callers share
//!   one parser across MCP and one-shot CLI paths.
//! * `tools/list` carries the exact JSON schema for `get_window_state`, letting
//!   this client verify `tree_format` (`v0.35+`) and `since` (`v0.75+`) support
//!   directly instead of guessing from a version string.

use std::collections::HashSet;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use crate::engine::{EngineCapabilities, parse_version_triple};
use crate::error::{ComputerError, ComputerResult, codes};

/// Deadline for the initial MCP `initialize` + `tools/list` handshake.
pub(crate) const MCP_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// Maximum size of one newline-delimited JSON-RPC frame read from the
/// persistent `cua-driver` MCP child stdout (32 MiB).
pub(crate) const MAX_DRIVER_MCP_LINE_BYTES: usize = 32 * 1024 * 1024;

/// Result of parsing `cua-driver manifest` (read-only, no daemon required).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DriverManifestInfo {
    pub version: Option<String>,
    pub supports_legacy_mcp_flag: bool,
    pub supports_direct_flag: bool,
    pub wayland_native: bool,
}

/// Parses `cua-driver manifest` JSON into conservative launch flags and
/// capabilities.
pub(crate) fn parse_manifest_info(value: &Value) -> DriverManifestInfo {
    let version = value
        .get("binary_version")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string);

    let mut supports_legacy_mcp_flag = value
        .get("mcp_invocation")
        .and_then(|inv| inv.get("args"))
        .and_then(Value::as_array)
        .is_some_and(|args| args.iter().any(|arg| arg.as_str() == Some("--legacy-mcp")));
    let mut supports_direct_flag = false;

    if let Some(subcommands) = value.get("subcommands").and_then(Value::as_array)
        && let Some(mcp) = subcommands
            .iter()
            .find(|cmd| cmd.get("name").and_then(Value::as_str) == Some("mcp"))
        && let Some(args) = mcp.get("args").and_then(Value::as_array)
    {
        for arg in args {
            match arg.get("name").and_then(Value::as_str) {
                Some("--legacy-mcp") => supports_legacy_mcp_flag = true,
                Some("--direct") => supports_direct_flag = true,
                _ => {}
            }
        }
    }

    let wayland_native = value
        .get("features")
        .and_then(|features| features.get("wayland_native"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    DriverManifestInfo {
        version,
        supports_legacy_mcp_flag,
        supports_direct_flag,
        wayland_native,
    }
}

/// Derives [`EngineCapabilities`] from MCP `tools/list`, server version, and
/// optional manifest flags.
pub(crate) fn capabilities_from_mcp_tools(
    server_version: Option<String>,
    manifest: Option<&DriverManifestInfo>,
    tools: &[Value],
    persistent_transport: bool,
) -> EngineCapabilities {
    let mut names = HashSet::new();
    let mut schema_has_tree_format = false;
    let mut schema_has_since = false;

    for tool in tools {
        let Some(name) = tool.get("name").and_then(Value::as_str) else {
            continue;
        };
        names.insert(name);
        if name == "get_window_state"
            && let Some(props) = tool
                .get("inputSchema")
                .or_else(|| tool.get("input_schema"))
                .and_then(|schema| schema.get("properties"))
                .and_then(Value::as_object)
        {
            schema_has_tree_format = props.contains_key("tree_format");
            schema_has_since = props.contains_key("since");
        }
    }

    let driver_version = server_version.or_else(|| manifest.and_then(|info| info.version.clone()));
    let parsed_version = driver_version.as_deref().and_then(parse_version_triple);

    EngineCapabilities {
        driver_version,
        persistent_transport,
        tree_format: schema_has_tree_format
            || (tools.is_empty() && parsed_version.is_some_and(|v| v >= (0, 35, 0))),
        diff_observation: schema_has_since
            || (tools.is_empty() && parsed_version.is_some_and(|v| v >= (0, 75, 0))),
        drag: names.contains("drag"),
        zoom_region: names.contains("zoom"),
        agent_cursor: names.contains("move_cursor") && names.contains("set_agent_cursor_enabled"),
        agent_cursor_badge: names.contains("set_agent_cursor_badge"),
        verify_state: names.contains("verify_state"),
        run_steps: names.contains("run_steps"),
        wayland_native: manifest.is_some_and(|info| info.wayland_native),
    }
}

/// Derives conservative capabilities from a plain tool-name list and optional
/// manifest when MCP `tools/list` has not run.
pub(crate) fn capabilities_from_tool_names(
    tool_names: &[String],
    manifest: Option<&DriverManifestInfo>,
    version_fallback: Option<String>,
) -> EngineCapabilities {
    let names: HashSet<&str> = tool_names.iter().map(String::as_str).collect();
    let driver_version = manifest
        .and_then(|info| info.version.clone())
        .or(version_fallback);
    let parsed_version = driver_version.as_deref().and_then(parse_version_triple);
    EngineCapabilities {
        driver_version,
        persistent_transport: false,
        tree_format: parsed_version.is_some_and(|v| v >= (0, 35, 0)),
        diff_observation: parsed_version.is_some_and(|v| v >= (0, 75, 0)),
        drag: names.contains("drag"),
        zoom_region: names.contains("zoom"),
        agent_cursor: names.contains("move_cursor") && names.contains("set_agent_cursor_enabled"),
        agent_cursor_badge: names.contains("set_agent_cursor_badge"),
        verify_state: names.contains("verify_state"),
        run_steps: names.contains("run_steps"),
        wayland_native: manifest.is_some_and(|info| info.wayland_native),
    }
}

/// Normalized result of one MCP `tools/call` invocation.
#[derive(Debug, Clone)]
pub(crate) enum McpToolOutcome {
    /// Successful tool output (or partial document accepted by the caller),
    /// with any MCP `content[type="image"]` block merged into the object.
    Ok(Value),
    /// Driver reported an error (`isError: true` or JSON-RPC error object).
    Refused {
        structured: Option<Value>,
        text: String,
    },
}

/// Normalizes a raw JSON-RPC 2.0 `tools/call` response from `cua-driver mcp`.
pub(crate) fn normalize_mcp_tool_response(response: &Value) -> McpToolOutcome {
    if let Some(error) = response.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("MCP tool call returned an error")
            .to_string();
        let structured = error.get("data").cloned().or_else(|| Some(error.clone()));
        return McpToolOutcome::Refused {
            structured,
            text: message,
        };
    }

    let Some(result) = response.get("result") else {
        return McpToolOutcome::Refused {
            structured: None,
            text: "MCP response contained neither result nor error".to_string(),
        };
    };

    let is_error = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let mut text_parts = Vec::new();
    let mut first_image: Option<(String, String)> = None;
    if let Some(items) = result.get("content").and_then(Value::as_array) {
        for item in items {
            match item.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(text) = item.get("text").and_then(Value::as_str)
                        && !text.trim().is_empty()
                    {
                        text_parts.push(text.to_string());
                    }
                }
                Some("image") if first_image.is_none() => {
                    if let Some(data) = item.get("data").and_then(Value::as_str)
                        && !data.is_empty()
                    {
                        let mime = item
                            .get("mimeType")
                            .or_else(|| item.get("mime_type"))
                            .and_then(Value::as_str)
                            .unwrap_or("image/png")
                            .to_string();
                        first_image = Some((data.to_string(), mime));
                    }
                }
                _ => {}
            }
        }
    }
    let joined_text = text_parts.join("\n");

    let structured = result
        .get("structuredContent")
        .filter(|value| !value.is_null())
        .cloned()
        .or_else(|| {
            let trimmed = joined_text.trim();
            if trimmed.starts_with('{') || trimmed.starts_with('[') {
                serde_json::from_str::<Value>(trimmed).ok()
            } else {
                None
            }
        });

    if is_error {
        return McpToolOutcome::Refused {
            structured,
            text: joined_text,
        };
    }

    let mut payload = match structured {
        Some(value) => value,
        None if first_image.is_some() => json!({}),
        None => json!({ "detail": joined_text }),
    };

    if let (Some((data, mime)), Some(object)) = (first_image, payload.as_object_mut()) {
        let already_has_image = object.contains_key("screenshot_png_b64")
            || object.contains_key("png_base64")
            || object.contains_key("screenshot_base64")
            || object.contains_key("screenshot")
            || object.contains_key("image");
        if !already_has_image {
            object.insert("screenshot_png_b64".to_string(), Value::String(data));
            object
                .entry("screenshot_mime_type".to_string())
                .or_insert_with(|| Value::String(mime));
        }
    }

    McpToolOutcome::Ok(payload)
}

/// Long-lived stdio JSON-RPC client speaking to one `cua-driver mcp` child.
pub(crate) struct PersistentMcpClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: AtomicU64,
    capabilities: EngineCapabilities,
}

impl std::fmt::Debug for PersistentMcpClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PersistentMcpClient")
            .field("pid", &self.child.id())
            .field("capabilities", &self.capabilities)
            .finish()
    }
}

impl PersistentMcpClient {
    /// Spawns `command` (already configured with `mcp` args and environment),
    /// completes the JSON-RPC `initialize` + `tools/list` handshake, and
    /// returns the ready client.
    pub(crate) async fn spawn(
        mut command: Command,
        manifest: Option<&DriverManifestInfo>,
        handshake_timeout: Duration,
    ) -> ComputerResult<Self> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);

        #[cfg(any(target_os = "linux", target_os = "android"))]
        let tokio_handle = tokio::runtime::Handle::try_current().ok();
        let mut child =
            vibex_core::process_environment::spawn_on_parent_death_signal_thread(move || {
                #[cfg(any(target_os = "linux", target_os = "android"))]
                let _enter = tokio_handle.as_ref().map(tokio::runtime::Handle::enter);
                vibex_core::process_environment::attach_parent_death_signal(command.as_std_mut());
                command.spawn()
            })
            .map_err(|error| {
                ComputerError::process(
                    codes::ENGINE_MISSING,
                    "the desktop driver MCP transport could not be started",
                )
                .with_diagnostic("error", error.to_string())
            })?;

        let stdin = child.stdin.take().ok_or_else(|| {
            ComputerError::process(
                codes::HELPER_FAILED,
                "the desktop driver MCP transport had no stdin pipe",
            )
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            ComputerError::process(
                codes::HELPER_FAILED,
                "the desktop driver MCP transport had no stdout pipe",
            )
        })?;

        let mut client = Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            next_id: AtomicU64::new(1),
            capabilities: EngineCapabilities {
                persistent_transport: true,
                ..EngineCapabilities::default()
            },
        };

        let init_response = client
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": {
                        "name": "vibex-computer",
                        "version": env!("CARGO_PKG_VERSION"),
                    }
                }),
                handshake_timeout,
            )
            .await?;

        if init_response.get("error").is_some() || init_response.get("result").is_none() {
            return Err(ComputerError::process(
                codes::HELPER_FAILED,
                "the desktop driver rejected the MCP initialize handshake",
            ));
        }

        let server_version = init_response
            .get("result")
            .and_then(|res| res.get("serverInfo"))
            .and_then(|info| info.get("version"))
            .and_then(Value::as_str)
            .map(str::to_string);

        client
            .notify("notifications/initialized", json!({}))
            .await?;

        let tools = match client
            .request("tools/list", json!({}), handshake_timeout)
            .await
        {
            Ok(reply) => reply
                .get("result")
                .and_then(|res| res.get("tools"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            Err(_) => Vec::new(),
        };

        client.capabilities = capabilities_from_mcp_tools(server_version, manifest, &tools, true);

        Ok(client)
    }

    pub(crate) fn capabilities(&self) -> &EngineCapabilities {
        &self.capabilities
    }

    pub(crate) fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Invokes one MCP tool on this persistent connection.
    pub(crate) async fn call_tool(
        &mut self,
        tool: &str,
        arguments: &Value,
        timeout: Duration,
    ) -> ComputerResult<McpToolOutcome> {
        let response = self
            .request(
                "tools/call",
                json!({
                    "name": tool,
                    "arguments": arguments,
                }),
                timeout,
            )
            .await?;
        Ok(normalize_mcp_tool_response(&response))
    }

    /// Shuts down the child cleanly by closing stdin and killing if it lingers.
    pub(crate) async fn shutdown(mut self) {
        let _ = self.stdin.shutdown().await;
        drop(self.stdin);
        if tokio::time::timeout(Duration::from_secs(2), self.child.wait())
            .await
            .is_err()
        {
            let _ = self.child.kill().await;
        }
    }

    async fn notify(&mut self, method: &str, params: Value) -> ComputerResult<()> {
        let frame = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        let mut line = serde_json::to_string(&frame).map_err(|error| {
            ComputerError::validation(
                "computer_driver_request_invalid",
                "could not encode MCP notification",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|error| {
                ComputerError::process(
                    codes::HELPER_FAILED,
                    "could not write to the desktop driver MCP transport",
                )
                .with_diagnostic("error", error.to_string())
            })?;
        self.stdin.flush().await.map_err(|error| {
            ComputerError::process(
                codes::HELPER_FAILED,
                "could not flush the desktop driver MCP transport",
            )
            .with_diagnostic("error", error.to_string())
        })
    }

    async fn request(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> ComputerResult<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let frame = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let mut line = serde_json::to_string(&frame).map_err(|error| {
            ComputerError::validation(
                "computer_driver_request_invalid",
                "could not encode MCP request",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|error| {
                ComputerError::process(
                    codes::HELPER_FAILED,
                    "could not write request to the desktop driver MCP transport",
                )
                .with_diagnostic("error", error.to_string())
            })?;
        self.stdin.flush().await.map_err(|error| {
            ComputerError::process(
                codes::HELPER_FAILED,
                "could not flush request to the desktop driver MCP transport",
            )
            .with_diagnostic("error", error.to_string())
        })?;

        let read_reply = async {
            let mut buf = Vec::new();
            loop {
                buf.clear();
                let read = match read_bounded_json_line(
                    &mut self.stdout,
                    &mut buf,
                    MAX_DRIVER_MCP_LINE_BYTES,
                )
                .await
                {
                    Ok(read) => read,
                    Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
                        return Err(ComputerError::process(
                            codes::HELPER_FAILED,
                            "desktop driver MCP reply exceeded maximum frame size",
                        )
                        .with_diagnostic("max_bytes", MAX_DRIVER_MCP_LINE_BYTES.to_string()));
                    }
                    Err(error) => {
                        return Err(ComputerError::process(
                            codes::HELPER_FAILED,
                            "could not read reply from the desktop driver MCP transport",
                        )
                        .with_diagnostic("error", error.to_string()));
                    }
                };
                if read == 0 {
                    return Err(ComputerError::process(
                        codes::HELPER_FAILED,
                        "the desktop driver MCP transport closed before answering",
                    ));
                }
                let Ok(text) = std::str::from_utf8(&buf) else {
                    continue;
                };
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
                    // Ignore any non-JSON banner lines printed before JSON-RPC frames.
                    continue;
                };
                if value.get("id").and_then(Value::as_u64) == Some(id) {
                    return Ok(value);
                }
            }
        };

        tokio::time::timeout(timeout, read_reply)
            .await
            .map_err(|_| {
                ComputerError::process(
                    "computer_driver_timeout",
                    "the desktop driver did not answer before its deadline",
                )
                .with_diagnostic("method", method)
            })?
    }
}

async fn read_bounded_json_line<R>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<usize>
where
    R: AsyncBufRead + Unpin,
{
    let mut total_read = 0usize;
    loop {
        let available = match reader.fill_buf().await {
            Ok(available) => available,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            return Ok(total_read);
        }
        let (to_take, found_newline) = match available.iter().position(|&byte| byte == b'\n') {
            Some(pos) => (pos + 1, true),
            None => (available.len(), false),
        };
        let remaining = max_bytes.saturating_sub(total_read);
        if to_take > remaining {
            reader.consume(remaining);
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "desktop driver MCP reply exceeded maximum frame size",
            ));
        }
        buf.extend_from_slice(&available[..to_take]);
        reader.consume(to_take);
        total_read += to_take;
        if found_newline {
            return Ok(total_read);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_parser_extracts_version_flags_and_wayland_feature() {
        let manifest = json!({
            "binary_version": "0.79.3",
            "features": { "wayland_native": true },
            "mcp_invocation": { "args": ["mcp", "--legacy-mcp"] },
            "subcommands": [{
                "name": "mcp",
                "args": [
                    { "name": "--socket" },
                    { "name": "--direct" },
                    { "name": "--legacy-mcp" }
                ]
            }]
        });
        let info = parse_manifest_info(&manifest);
        assert_eq!(info.version.as_deref(), Some("0.79.3"));
        assert!(info.supports_legacy_mcp_flag);
        assert!(info.supports_direct_flag);
        assert!(info.wayland_native);
    }

    #[test]
    fn mcp_tools_list_detects_exact_079_schema_capabilities() {
        let tools = vec![
            json!({
                "name": "get_window_state",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "pid": { "type": "integer" },
                        "tree_format": { "type": "string" },
                        "since": { "type": "string" }
                    }
                }
            }),
            json!({ "name": "drag" }),
            json!({ "name": "zoom" }),
            json!({ "name": "move_cursor" }),
            json!({ "name": "set_agent_cursor_enabled" }),
            json!({ "name": "set_agent_cursor_badge" }),
            json!({ "name": "verify_state" }),
            json!({ "name": "run_steps" }),
        ];
        let caps = capabilities_from_mcp_tools(Some("0.79.3".to_string()), None, &tools, true);
        assert!(caps.meets_live_copilot_floor());
        assert!(caps.persistent_transport);
        assert!(caps.tree_format);
        assert!(caps.diff_observation);
        assert!(caps.drag);
        assert!(caps.zoom_region);
        assert!(caps.agent_cursor);
        assert!(caps.agent_cursor_badge);
        assert!(caps.verify_state);
        assert!(caps.run_steps);

        // Older 0.31.0 schema omits `tree_format` and `since`.
        let legacy_tools = vec![json!({
            "name": "get_window_state",
            "inputSchema": {
                "type": "object",
                "properties": { "pid": { "type": "integer" } }
            }
        })];
        let legacy_caps =
            capabilities_from_mcp_tools(Some("0.31.0".to_string()), None, &legacy_tools, true);
        assert!(!legacy_caps.meets_live_copilot_floor());
        assert!(!legacy_caps.tree_format);
        assert!(!legacy_caps.diff_observation);
    }

    #[test]
    fn mcp_normalizer_merges_image_content_into_structured_content() {
        let response = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "result": {
                "content": [
                    { "type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png" },
                    { "type": "text", "text": "Desktop screenshot 320x180" }
                ],
                "structuredContent": {
                    "screenshot_width": 320,
                    "screenshot_height": 180,
                    "frame_scale": 2.0
                }
            }
        });
        let McpToolOutcome::Ok(payload) = normalize_mcp_tool_response(&response) else {
            panic!("expected Ok payload");
        };
        assert_eq!(payload["screenshot_png_b64"], "iVBORw0KGgo=");
        assert_eq!(payload["screenshot_mime_type"], "image/png");
        assert_eq!(payload["screenshot_width"], 320);
        assert_eq!(payload["frame_scale"], 2.0);
    }

    #[test]
    fn mcp_normalizer_preserves_structured_refusals_on_is_error() {
        let response = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "result": {
                "isError": true,
                "content": [{ "type": "text", "text": "background delivery unavailable" }],
                "structuredContent": {
                    "code": "background_unavailable",
                    "detail": "window is occluded"
                }
            }
        });
        let McpToolOutcome::Refused { structured, text } = normalize_mcp_tool_response(&response)
        else {
            panic!("expected Refused outcome");
        };
        assert_eq!(structured.unwrap()["code"], "background_unavailable");
        assert!(text.contains("background delivery unavailable"));
    }

    #[tokio::test]
    async fn bounded_json_line_reads_normal_frames_and_rejects_oversized_lines() {
        assert_eq!(MAX_DRIVER_MCP_LINE_BYTES, 32 * 1024 * 1024);

        let stream = b"{\"jsonrpc\":\"2.0\",\"id\":1}\n{\"jsonrpc\":\"2.0\",\"id\":2}\n";
        let mut reader = BufReader::with_capacity(8, &stream[..]);
        let mut buf = Vec::new();

        let n1 = read_bounded_json_line(&mut reader, &mut buf, 128)
            .await
            .expect("first line should succeed");
        assert_eq!(n1, 25);
        assert_eq!(buf, b"{\"jsonrpc\":\"2.0\",\"id\":1}\n");

        buf.clear();
        let n2 = read_bounded_json_line(&mut reader, &mut buf, 128)
            .await
            .expect("second line should succeed");
        assert_eq!(n2, 25);
        assert_eq!(buf, b"{\"jsonrpc\":\"2.0\",\"id\":2}\n");

        buf.clear();
        let n3 = read_bounded_json_line(&mut reader, &mut buf, 128)
            .await
            .expect("EOF should return Ok(0)");
        assert_eq!(n3, 0);

        // Exact boundary fits; one byte over fails with InvalidData without exceeding the cap.
        let exact = b"abcd\n";
        let mut exact_reader = BufReader::new(&exact[..]);
        buf.clear();
        assert_eq!(
            read_bounded_json_line(&mut exact_reader, &mut buf, 5)
                .await
                .expect("exact limit should succeed"),
            5
        );

        let oversized_no_newline = vec![b'x'; 256];
        let mut oversized_reader = BufReader::with_capacity(16, &oversized_no_newline[..]);
        buf.clear();
        let err = read_bounded_json_line(&mut oversized_reader, &mut buf, 64)
            .await
            .expect_err("oversized line must fail");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(buf.len() <= 64, "buffer grew past cap: {} bytes", buf.len());
    }
}
