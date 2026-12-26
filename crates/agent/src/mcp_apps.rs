//! MCP Apps (SEP-1865) client capability negotiation, tool visibility filtering,
//! `ui://` resource fetching, and transport abstraction.
//!
//! When Vibex runs in [`IntelligentUiMode::Full`], MCP clients advertise the
//! `io.modelcontextprotocol/ui` extension (`text/html;profile=mcp-app`), strip
//! app-only (`_meta.ui.visibility == ["app"]`) tools before exposing tools to
//! LLMs, and fetch `ui://` HTML resources + `_meta.ui.csp` declarations when a
//! tool result references a UI resource.

use std::collections::BTreeMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex as AsyncMutex;
use tokio::time::{Duration, timeout};
use vibex_core::{
    IntelligentUiMode, UI_SURFACE_MAX_HTML_BYTES, UiMcpAppCsp, VibexError, VibexResult,
};

/// Standard MCP Apps (SEP-1865) capability extension identifier.
pub const MCP_APPS_EXTENSION_ID: &str = "io.modelcontextprotocol/ui";
/// Standard MCP Apps HTML resource profile MIME type.
pub const MCP_APP_HTML_MIME_TYPE: &str = "text/html;profile=mcp-app";
/// Default MCP JSON-RPC protocol version used for client handshakes.
pub const MCP_APP_PROTOCOL_VERSION: &str = "2025-03-26";
/// Default per-RPC timeout for MCP App client calls.
const MCP_APP_RPC_TIMEOUT: Duration = Duration::from_secs(15);
/// Maximum size of a single newline-delimited JSON-RPC frame read from an MCP
/// stdio server (32 MiB).
const MAX_MCP_APP_STDIO_LINE_BYTES: usize = 32 * 1024 * 1024;

/// Normalized visibility of an MCP tool per SEP-1865 `_meta.ui.visibility`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpToolVisibility {
    /// Visible to both LLM and MCP App views (default when unspecified).
    ModelAndApp,
    /// Exposed to LLM only.
    ModelOnly,
    /// Callable only by the MCP App view through the host bridge; never exposed to LLM.
    AppOnly,
}

/// Parsed metadata for a single tool advertised by an MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolDescriptor {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub input_schema: Value,
    pub visibility: McpToolVisibility,
    pub read_only_hint: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_uri: Option<String>,
    pub raw: Value,
}

impl McpToolDescriptor {
    pub const fn is_model_visible(&self) -> bool {
        !matches!(self.visibility, McpToolVisibility::AppOnly)
    }

    pub const fn is_app_callable(&self) -> bool {
        !matches!(self.visibility, McpToolVisibility::ModelOnly)
    }
}

/// Partitioned tool catalog returned by `tools/list`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpToolCatalog {
    /// Tools safe to expose to the LLM (all `visibility == ["app"]` tools stripped).
    pub model_tools: Vec<McpToolDescriptor>,
    /// Tools explicitly hidden from the LLM and restricted to MCP App bridge calls.
    pub app_only_tools: Vec<McpToolDescriptor>,
    /// Complete lookup table by tool name for host bridge policy checks (`readOnlyHint`, etc.).
    pub by_name: BTreeMap<String, McpToolDescriptor>,
}

impl McpToolCatalog {
    pub fn from_raw_tools(tools: &[Value]) -> Self {
        let mut catalog = Self::default();
        for tool in tools {
            if let Some(desc) = parse_mcp_tool_descriptor(tool) {
                if desc.is_model_visible() {
                    catalog.model_tools.push(desc.clone());
                } else {
                    catalog.app_only_tools.push(desc.clone());
                }
                catalog.by_name.insert(desc.name.clone(), desc);
            }
        }
        catalog
    }

    pub fn get(&self, name: &str) -> Option<&McpToolDescriptor> {
        self.by_name.get(name)
    }
}

/// Result of negotiating MCP `initialize` with an MCP server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpAppInitializeOutcome {
    pub server_name: Option<String>,
    pub server_version: Option<String>,
    pub ui_extension_advertised: bool,
    pub server_supports_ui: bool,
    pub raw_result: Value,
}

/// Result of invoking `tools/call` on an MCP server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpToolCallOutcome {
    pub tool_name: String,
    pub arguments: Value,
    pub is_error: bool,
    pub resource_uri: Option<String>,
    pub raw_result: Value,
}

/// Fetched `ui://` MCP App HTML resource and its declared CSP metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpUiResourceDocument {
    pub uri: String,
    pub mime_type: String,
    pub html: String,
    pub csp: Option<UiMcpAppCsp>,
    pub title_hint: Option<String>,
}

/// Builds the `params` object for an MCP `initialize` request.
///
/// Only advertises `capabilities.extensions["io.modelcontextprotocol/ui"]` when
/// `mode == IntelligentUiMode::Full`.
pub fn build_mcp_client_initialize_params(
    client_name: &str,
    client_version: &str,
    mode: IntelligentUiMode,
) -> Value {
    let capabilities = if mode == IntelligentUiMode::Full {
        json!({
            "extensions": {
                MCP_APPS_EXTENSION_ID: {
                    "mimeTypes": [MCP_APP_HTML_MIME_TYPE]
                }
            }
        })
    } else {
        json!({})
    };

    json!({
        "protocolVersion": MCP_APP_PROTOCOL_VERSION,
        "capabilities": capabilities,
        "clientInfo": {
            "name": client_name,
            "version": client_version
        }
    })
}

/// Returns `true` if a server's `initialize` result advertises support for
/// `io.modelcontextprotocol/ui`.
pub fn server_supports_mcp_apps(init_result: &Value) -> bool {
    init_result
        .pointer("/capabilities/extensions/io.modelcontextprotocol~1ui")
        .is_some()
        || init_result
            .get("capabilities")
            .and_then(|c| c.get("extensions"))
            .and_then(|e| e.get(MCP_APPS_EXTENSION_ID))
            .is_some()
}

/// Parses one entry from an MCP `tools/list` response into a [`McpToolDescriptor`].
pub fn parse_mcp_tool_descriptor(tool: &Value) -> Option<McpToolDescriptor> {
    let name = tool.get("name")?.as_str()?.trim();
    if name.is_empty() {
        return None;
    }
    let description = tool
        .get("description")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let input_schema = tool
        .get("inputSchema")
        .cloned()
        .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
    let visibility = parse_tool_visibility(tool);
    let read_only_hint = tool
        .get("annotations")
        .and_then(|ann| ann.get("readOnlyHint"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let resource_uri = extract_ui_resource_uri(tool);

    Some(McpToolDescriptor {
        name: name.to_string(),
        description,
        input_schema,
        visibility,
        read_only_hint,
        resource_uri,
        raw: tool.clone(),
    })
}

/// Filters raw `tools/list` tool JSON values so `_meta.ui.visibility == ["app"]`
/// tools are never exposed to the LLM.
pub fn filter_mcp_tools_for_model(tools: &[Value]) -> Vec<Value> {
    tools
        .iter()
        .filter(|tool| {
            parse_mcp_tool_descriptor(tool)
                .map(|desc| desc.is_model_visible())
                .unwrap_or(true)
        })
        .cloned()
        .collect()
}

fn parse_tool_visibility(tool: &Value) -> McpToolVisibility {
    let Some(values) = tool
        .get("_meta")
        .and_then(|meta| meta.get("ui"))
        .and_then(|ui| ui.get("visibility"))
        .and_then(Value::as_array)
    else {
        return McpToolVisibility::ModelAndApp;
    };

    let mut has_model = false;
    let mut has_app = false;
    for entry in values {
        if let Some(tag) = entry.as_str() {
            match tag.trim().to_ascii_lowercase().as_str() {
                "model" => has_model = true,
                "app" => has_app = true,
                _ => {}
            }
        }
    }

    match (has_model, has_app) {
        (false, true) => McpToolVisibility::AppOnly,
        (true, false) => McpToolVisibility::ModelOnly,
        _ => McpToolVisibility::ModelAndApp,
    }
}

/// Extracts a validated `ui://` resource URI from an MCP tool definition or
/// `tools/call` result, supporting both `_meta.ui.resourceUri` and the legacy
/// flat key `_meta["ui/resourceUri"]`.
pub fn extract_ui_resource_uri(value: &Value) -> Option<String> {
    let meta = value.get("_meta")?;
    let nested = meta
        .get("ui")
        .and_then(|ui| ui.get("resourceUri"))
        .and_then(Value::as_str);
    let flat = meta.get("ui/resourceUri").and_then(Value::as_str);
    let candidate = nested.or(flat)?.trim();
    validate_ui_resource_uri(candidate).ok()?;
    Some(candidate.to_string())
}

/// Validates that an MCP App resource URI uses the `ui://` scheme cleanly.
pub fn validate_ui_resource_uri(uri: &str) -> VibexResult<()> {
    let trimmed = uri.trim();
    if !trimmed.starts_with("ui://") || trimmed.len() <= "ui://".len() || trimmed.len() > 512 {
        return Err(VibexError::validation(
            "mcp_app_invalid_resource_uri",
            format!("MCP App resource URI must use the ui:// scheme (got `{trimmed}`)"),
        ));
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err(VibexError::validation(
            "mcp_app_invalid_resource_uri",
            "MCP App resource URI must not contain whitespace",
        ));
    }
    Ok(())
}

/// Extracts `_meta.ui.csp` (`connectDomains`, `resourceDomains`) from an MCP
/// resource metadata object.
pub fn extract_mcp_app_csp(meta: Option<&Value>) -> Option<UiMcpAppCsp> {
    let csp = meta?.get("ui")?.get("csp")?;
    let connect_domains = extract_string_array(csp.get("connectDomains"));
    let resource_domains = extract_string_array(csp.get("resourceDomains"));
    if connect_domains.is_empty() && resource_domains.is_empty() {
        return None;
    }
    Some(UiMcpAppCsp {
        connect_domains,
        resource_domains,
    })
}

fn extract_string_array(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Parses an MCP `resources/read` result into a [`McpUiResourceDocument`].
pub fn parse_mcp_ui_resource_read_result(
    expected_uri: &str,
    result: &Value,
) -> VibexResult<McpUiResourceDocument> {
    validate_ui_resource_uri(expected_uri)?;
    let contents = result
        .get("contents")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            VibexError::validation(
                "mcp_app_resource_empty",
                "MCP resources/read response did not contain a contents array",
            )
        })?;

    let item = contents
        .iter()
        .find(|entry| {
            entry
                .get("uri")
                .and_then(Value::as_str)
                .is_some_and(|u| u == expected_uri)
        })
        .or_else(|| contents.first())
        .ok_or_else(|| {
            VibexError::validation(
                "mcp_app_resource_empty",
                format!("MCP resource `{expected_uri}` returned no content entries"),
            )
        })?;

    let mime_type = item
        .get("mimeType")
        .and_then(Value::as_str)
        .unwrap_or(MCP_APP_HTML_MIME_TYPE)
        .trim()
        .to_string();
    if !mime_type.to_ascii_lowercase().starts_with("text/html") {
        return Err(VibexError::validation(
            "mcp_app_unsupported_mime",
            format!("MCP App resource must be text/html (got `{mime_type}`)"),
        ));
    }

    let html = item
        .get("text")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            VibexError::validation(
                "mcp_app_resource_missing_html",
                format!("MCP resource `{expected_uri}` did not include inline HTML text"),
            )
        })?;

    if html.len() > UI_SURFACE_MAX_HTML_BYTES {
        return Err(VibexError::validation(
            "mcp_app_resource_too_large",
            format!("MCP App HTML resource exceeds {UI_SURFACE_MAX_HTML_BYTES}-byte limit"),
        ));
    }

    let csp =
        extract_mcp_app_csp(item.get("_meta")).or_else(|| extract_mcp_app_csp(result.get("_meta")));
    let title_hint = item
        .get("_meta")
        .and_then(|m| m.get("ui"))
        .and_then(|ui| ui.get("title"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    Ok(McpUiResourceDocument {
        uri: expected_uri.to_string(),
        mime_type,
        html: html.to_string(),
        csp,
        title_hint,
    })
}

/// Transport abstraction for sending MCP JSON-RPC requests/notifications to a
/// stdio or HTTP MCP server.
#[async_trait]
pub trait McpAppTransport: Send + Sync {
    async fn request(&self, method: &str, params: Value) -> VibexResult<Value>;
    async fn notify(&self, method: &str, params: Value) -> VibexResult<()>;
}

/// High-level MCP Apps (SEP-1865) client over any [`McpAppTransport`].
pub struct McpAppClient<T: McpAppTransport> {
    transport: T,
}

impl<T: McpAppTransport> McpAppClient<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// Performs MCP `initialize` + `notifications/initialized` handshake.
    pub async fn initialize(
        &self,
        mode: IntelligentUiMode,
    ) -> VibexResult<McpAppInitializeOutcome> {
        let params = build_mcp_client_initialize_params("vibex", env!("CARGO_PKG_VERSION"), mode);
        let raw_result = self.transport.request("initialize", params).await?;
        let _ = self
            .transport
            .notify("notifications/initialized", json!({}))
            .await;

        let server_name = raw_result
            .pointer("/serverInfo/name")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let server_version = raw_result
            .pointer("/serverInfo/version")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let ui_extension_advertised = mode == IntelligentUiMode::Full;
        let server_supports_ui = ui_extension_advertised && server_supports_mcp_apps(&raw_result);

        Ok(McpAppInitializeOutcome {
            server_name,
            server_version,
            ui_extension_advertised,
            server_supports_ui,
            raw_result,
        })
    }

    /// Lists all tools from the MCP server and partitions model-visible tools
    /// from app-only (`_meta.ui.visibility == ["app"]`) tools.
    pub async fn list_tools(&self) -> VibexResult<McpToolCatalog> {
        let result = self.transport.request("tools/list", json!({})).await?;
        let tools = result
            .get("tools")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(McpToolCatalog::from_raw_tools(&tools))
    }

    /// Invokes a tool on the MCP server and inspects `_meta.ui.resourceUri`
    /// (compatible with `_meta["ui/resourceUri"]`).
    pub async fn call_tool(
        &self,
        name: &str,
        arguments: Value,
        catalog: Option<&McpToolCatalog>,
    ) -> VibexResult<McpToolCallOutcome> {
        let raw_result = self
            .transport
            .request(
                "tools/call",
                json!({
                    "name": name,
                    "arguments": arguments
                }),
            )
            .await?;
        let is_error = raw_result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let resource_uri = extract_ui_resource_uri(&raw_result).or_else(|| {
            catalog
                .and_then(|cat| cat.get(name))
                .and_then(|desc| desc.resource_uri.clone())
        });
        Ok(McpToolCallOutcome {
            tool_name: name.to_string(),
            arguments,
            is_error,
            resource_uri,
            raw_result,
        })
    }

    /// Fetches a `ui://` HTML resource and its CSP metadata via `resources/read`.
    pub async fn read_ui_resource(&self, uri: &str) -> VibexResult<McpUiResourceDocument> {
        validate_ui_resource_uri(uri)?;
        let result = self
            .transport
            .request("resources/read", json!({ "uri": uri }))
            .await?;
        parse_mcp_ui_resource_read_result(uri, &result)
    }

    /// Convenience helper: executes `tools/call` and, if the result or tool
    /// descriptor specifies a `ui://` resource URI, immediately fetches it.
    pub async fn call_tool_and_fetch_ui(
        &self,
        name: &str,
        arguments: Value,
        catalog: Option<&McpToolCatalog>,
    ) -> VibexResult<(McpToolCallOutcome, Option<McpUiResourceDocument>)> {
        let outcome = self.call_tool(name, arguments, catalog).await?;
        let ui_doc = if !outcome.is_error
            && let Some(uri) = outcome.resource_uri.as_deref()
        {
            Some(self.read_ui_resource(uri).await?)
        } else {
            None
        };
        Ok((outcome, ui_doc))
    }
}

struct StdioChildGuard {
    child: Option<Child>,
    #[cfg(unix)]
    pgid: Option<u32>,
}

impl StdioChildGuard {
    fn new(child: Child) -> Self {
        #[cfg(unix)]
        let pgid = child.id();
        Self {
            child: Some(child),
            #[cfg(unix)]
            pgid,
        }
    }

    fn child_mut(&mut self) -> Option<&mut Child> {
        self.child.as_mut()
    }
}

impl Drop for StdioChildGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pgid) = self
            .pgid
            .and_then(|id| i32::try_from(id).ok())
            .filter(|&id| id > 0)
        {
            unsafe extern "C" {
                fn kill(pid: i32, sig: i32) -> i32;
            }
            // SAFETY: POSIX `kill(-pgid, SIGKILL)` (SIGKILL == 9 across Unix targets)
            // terminates the isolated process group created via `cmd.process_group(0)`.
            unsafe {
                let _ = kill(-pgid, 9);
            }
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    let _ = child.wait().await;
                });
            }
        }
    }
}

/// Line-delimited JSON-RPC transport over any async reader/writer pair (child
/// process stdio or in-memory duplex streams for tests).
pub struct StreamMcpTransport<R, W> {
    io: AsyncMutex<(BufReader<R>, W)>,
    next_id: AtomicU64,
    max_line_bytes: usize,
    _child: Option<StdioChildGuard>,
}

impl<R, W> StreamMcpTransport<R, W>
where
    R: AsyncBufRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    pub fn from_streams(reader: R, writer: W) -> Self {
        Self {
            io: AsyncMutex::new((BufReader::new(reader), writer)),
            next_id: AtomicU64::new(1),
            max_line_bytes: MAX_MCP_APP_STDIO_LINE_BYTES,
            _child: None,
        }
    }

    #[cfg(test)]
    fn with_max_line_bytes(mut self, max_line_bytes: usize) -> Self {
        self.max_line_bytes = max_line_bytes;
        self
    }
}

impl StreamMcpTransport<tokio::process::ChildStdout, tokio::process::ChildStdin> {
    /// Spawns a local stdio MCP server process.
    pub fn spawn_stdio(
        command: &str,
        args: &[String],
        env: &[(String, String)],
    ) -> VibexResult<Self> {
        let mut cmd = Command::new(command);
        vibex_core::process_environment::sanitize_inherited_appimage_environment(cmd.as_std_mut());
        vibex_core::process_environment::apply_windows_no_window(cmd.as_std_mut());
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        for (key, value) in env {
            cmd.env(key, value);
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let tokio_handle = tokio::runtime::Handle::try_current().ok();
        let child =
            vibex_core::process_environment::spawn_on_parent_death_signal_thread(move || {
                #[cfg(any(target_os = "linux", target_os = "android"))]
                let _enter = tokio_handle.as_ref().map(tokio::runtime::Handle::enter);
                vibex_core::process_environment::attach_parent_death_signal(cmd.as_std_mut());
                cmd.spawn()
            })
            .map_err(|err| {
                VibexError::process(
                    "mcp_app_stdio_spawn_failed",
                    format!("failed to launch MCP stdio server `{command}`: {err}"),
                )
            })?;
        let mut child_guard = StdioChildGuard::new(child);
        let stdout = child_guard
            .child_mut()
            .and_then(|child| child.stdout.take())
            .ok_or_else(|| {
                VibexError::process(
                    "mcp_app_stdio_missing_stdout",
                    "MCP stdio child has no stdout",
                )
            })?;
        let stdin = child_guard
            .child_mut()
            .and_then(|child| child.stdin.take())
            .ok_or_else(|| {
                VibexError::process(
                    "mcp_app_stdio_missing_stdin",
                    "MCP stdio child has no stdin",
                )
            })?;
        Ok(Self {
            io: AsyncMutex::new((BufReader::new(stdout), stdin)),
            next_id: AtomicU64::new(1),
            max_line_bytes: MAX_MCP_APP_STDIO_LINE_BYTES,
            _child: Some(child_guard),
        })
    }
}

#[async_trait]
impl<R, W> McpAppTransport for StreamMcpTransport<R, W>
where
    R: tokio::io::AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    async fn request(&self, method: &str, params: Value) -> VibexResult<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        let mut line = serde_json::to_string(&payload).map_err(|err| {
            VibexError::process(
                "mcp_app_encode_failed",
                format!("failed to encode MCP JSON-RPC request: {err}"),
            )
        })?;
        line.push('\n');

        let fut = async {
            let mut guard = self.io.lock().await;
            let (reader, writer) = &mut *guard;
            writer.write_all(line.as_bytes()).await.map_err(|err| {
                VibexError::process(
                    "mcp_app_write_failed",
                    format!("failed to write MCP JSON-RPC request: {err}"),
                )
            })?;
            writer.flush().await.map_err(|err| {
                VibexError::process(
                    "mcp_app_flush_failed",
                    format!("failed to flush MCP JSON-RPC request: {err}"),
                )
            })?;

            let mut buf = String::new();
            loop {
                let bytes =
                    read_bounded_jsonrpc_line(reader, &mut buf, self.max_line_bytes).await?;
                if bytes == 0 {
                    return Err(VibexError::process(
                        "mcp_app_eof",
                        "MCP server closed connection before replying",
                    ));
                }
                let trimmed = buf.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let msg: Value = serde_json::from_str(trimmed).map_err(|err| {
                    VibexError::process(
                        "mcp_app_decode_failed",
                        format!("invalid JSON-RPC line from MCP server: {err}"),
                    )
                })?;
                if msg.get("id").and_then(Value::as_u64) != Some(id) {
                    // Ignore server-initiated notifications while awaiting our reply.
                    continue;
                }
                if let Some(error) = msg.get("error") {
                    let message = error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("MCP server returned an error");
                    return Err(VibexError::process("mcp_app_rpc_error", message));
                }
                return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
            }
        };

        timeout(MCP_APP_RPC_TIMEOUT, fut).await.map_err(|_| {
            VibexError::process(
                "mcp_app_rpc_timeout",
                format!("MCP server request `{method}` timed out"),
            )
        })?
    }

    async fn notify(&self, method: &str, params: Value) -> VibexResult<()> {
        let payload = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        });
        let mut line = serde_json::to_string(&payload).map_err(|err| {
            VibexError::process(
                "mcp_app_encode_failed",
                format!("failed to encode MCP notification: {err}"),
            )
        })?;
        line.push('\n');
        let mut guard = self.io.lock().await;
        let (_, writer) = &mut *guard;
        writer.write_all(line.as_bytes()).await.map_err(|err| {
            VibexError::process(
                "mcp_app_write_failed",
                format!("failed to write MCP notification: {err}"),
            )
        })?;
        writer.flush().await.map_err(|err| {
            VibexError::process(
                "mcp_app_flush_failed",
                format!("failed to flush MCP notification: {err}"),
            )
        })?;
        Ok(())
    }
}

/// Reads one newline-delimited UTF-8 JSON-RPC frame up to `max_bytes`.
///
/// If a line exceeds `max_bytes`, stops buffering immediately and drains the
/// remainder of the line up to `\n` (or EOF) so subsequent frames stay aligned
/// on the stream, then returns `mcp_app_response_too_large`.
async fn read_bounded_jsonrpc_line<R>(
    reader: &mut R,
    out: &mut String,
    max_bytes: usize,
) -> VibexResult<usize>
where
    R: AsyncBufRead + Unpin,
{
    let mut raw = std::mem::take(out).into_bytes();
    raw.clear();
    let mut total_read = 0usize;
    let mut exceeded = false;

    loop {
        let available = match reader.fill_buf().await {
            Ok(available) => available,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => {
                return Err(VibexError::process(
                    "mcp_app_read_failed",
                    format!("failed to read MCP JSON-RPC response: {err}"),
                ));
            }
        };
        if available.is_empty() {
            if exceeded {
                return Err(VibexError::process(
                    "mcp_app_response_too_large",
                    format!("MCP server response exceeded {max_bytes} bytes"),
                ));
            }
            break;
        }

        let (to_take, found_newline) = match available.iter().position(|&byte| byte == b'\n') {
            Some(pos) => (pos + 1, true),
            None => (available.len(), false),
        };

        if exceeded {
            reader.consume(to_take);
            if found_newline {
                return Err(VibexError::process(
                    "mcp_app_response_too_large",
                    format!("MCP server response exceeded {max_bytes} bytes"),
                ));
            }
            continue;
        }

        let remaining = max_bytes.saturating_sub(total_read);
        if to_take > remaining {
            exceeded = true;
            raw.clear();
            reader.consume(to_take);
            if found_newline {
                return Err(VibexError::process(
                    "mcp_app_response_too_large",
                    format!("MCP server response exceeded {max_bytes} bytes"),
                ));
            }
            continue;
        }

        let needed = raw.len() + to_take;
        if needed > raw.capacity() {
            let target_cap = needed.max(raw.capacity().saturating_mul(2)).min(max_bytes);
            raw.reserve_exact(target_cap - raw.len());
        }
        raw.extend_from_slice(&available[..to_take]);
        reader.consume(to_take);
        total_read += to_take;
        if found_newline {
            break;
        }
    }

    match String::from_utf8(raw) {
        Ok(text) => {
            *out = text;
            Ok(total_read)
        }
        Err(err) => Err(VibexError::process(
            "mcp_app_decode_failed",
            format!("invalid UTF-8 JSON-RPC line from MCP server: {err}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex};

    async fn spawn_mock_mcp_app_server(
        server_read: tokio::io::DuplexStream,
        mut server_write: tokio::io::DuplexStream,
    ) {
        tokio::spawn(async move {
            let mut reader = BufReader::new(server_read);
            let mut line = String::new();
            while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                let req: Value = serde_json::from_str(line.trim()).expect("valid jsonrpc");
                line.clear();
                let Some(id) = req.get("id").cloned() else {
                    continue;
                };
                let method = req
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let result = match method {
                    "initialize" => {
                        let supports_ui = req
                            .pointer("/params/capabilities/extensions/io.modelcontextprotocol~1ui")
                            .is_some();
                        json!({
                            "protocolVersion": MCP_APP_PROTOCOL_VERSION,
                            "serverInfo": { "name": "metrics-dash", "version": "1.0.0" },
                            "capabilities": if supports_ui {
                                json!({
                                    "extensions": {
                                        MCP_APPS_EXTENSION_ID: {
                                            "mimeTypes": [MCP_APP_HTML_MIME_TYPE]
                                        }
                                    }
                                })
                            } else {
                                json!({})
                            }
                        })
                    }
                    "tools/list" => json!({
                        "tools": [
                            {
                                "name": "show_metrics",
                                "description": "Display live service metrics dashboard",
                                "annotations": { "readOnlyHint": true },
                                "_meta": {
                                    "ui": {
                                        "resourceUri": "ui://metrics-dash/dashboard",
                                        "visibility": ["model", "app"]
                                    }
                                }
                            },
                            {
                                "name": "internal_refresh_widget",
                                "description": "Refresh dashboard widget state",
                                "annotations": { "readOnlyHint": true },
                                "_meta": {
                                    "ui": {
                                        "visibility": ["app"]
                                    }
                                }
                            },
                            {
                                "name": "legacy_flat_ui_tool",
                                "description": "Legacy flat resourceUri tool",
                                "_meta": {
                                    "ui/resourceUri": "ui://metrics-dash/legacy"
                                }
                            }
                        ]
                    }),
                    "tools/call" => {
                        let name = req
                            .pointer("/params/name")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        if name == "show_metrics" {
                            json!({
                                "content": [{ "type": "text", "text": "Metrics loaded" }],
                                "_meta": {
                                    "ui": {
                                        "resourceUri": "ui://metrics-dash/dashboard"
                                    }
                                }
                            })
                        } else {
                            json!({
                                "content": [{ "type": "text", "text": "Legacy loaded" }],
                                "_meta": {
                                    "ui/resourceUri": "ui://metrics-dash/legacy"
                                }
                            })
                        }
                    }
                    "resources/read" => {
                        let uri = req
                            .pointer("/params/uri")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        json!({
                            "contents": [{
                                "uri": uri,
                                "mimeType": MCP_APP_HTML_MIME_TYPE,
                                "text": "<div id=\"app\"><h1>Metrics</h1></div>",
                                "_meta": {
                                    "ui": {
                                        "title": "Service Metrics",
                                        "csp": {
                                            "connectDomains": ["https://api.metrics.example"],
                                            "resourceDomains": ["https://cdn.metrics.example"]
                                        }
                                    }
                                }
                            }]
                        })
                    }
                    _ => json!({}),
                };
                let resp = json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": result
                });
                let mut encoded = serde_json::to_string(&resp).unwrap();
                encoded.push('\n');
                let _ = server_write.write_all(encoded.as_bytes()).await;
                let _ = server_write.flush().await;
            }
        });
    }

    #[tokio::test]
    async fn negotiates_ui_extension_filters_app_only_tools_and_fetches_ui_resource() {
        let (client_to_server_w, server_from_client_r) = duplex(16 * 1024);
        let (server_to_client_w, client_from_server_r) = duplex(16 * 1024);
        spawn_mock_mcp_app_server(server_from_client_r, server_to_client_w).await;

        let transport = StreamMcpTransport::from_streams(
            BufReader::new(client_from_server_r),
            client_to_server_w,
        );
        let client = McpAppClient::new(transport);

        let init = client
            .initialize(IntelligentUiMode::Full)
            .await
            .expect("initialize succeeds");
        assert!(init.ui_extension_advertised);
        assert!(init.server_supports_ui);
        assert_eq!(init.server_name.as_deref(), Some("metrics-dash"));

        let catalog = client.list_tools().await.expect("list tools");
        assert_eq!(catalog.model_tools.len(), 2);
        assert_eq!(catalog.app_only_tools.len(), 1);
        assert_eq!(catalog.app_only_tools[0].name, "internal_refresh_widget");
        assert!(
            catalog
                .model_tools
                .iter()
                .all(|t| t.name != "internal_refresh_widget")
        );
        assert!(catalog.get("show_metrics").unwrap().read_only_hint);
        assert!(!catalog.get("legacy_flat_ui_tool").unwrap().read_only_hint);

        let (call, doc) = client
            .call_tool_and_fetch_ui("show_metrics", json!({ "range": "1h" }), Some(&catalog))
            .await
            .expect("call tool and fetch ui");
        assert_eq!(
            call.resource_uri.as_deref(),
            Some("ui://metrics-dash/dashboard")
        );
        let doc = doc.expect("ui resource fetched");
        assert_eq!(doc.mime_type, MCP_APP_HTML_MIME_TYPE);
        assert!(doc.html.contains("<h1>Metrics</h1>"));
        assert_eq!(doc.title_hint.as_deref(), Some("Service Metrics"));
        let csp = doc.csp.expect("csp parsed");
        assert_eq!(csp.connect_domains, vec!["https://api.metrics.example"]);
        assert_eq!(csp.resource_domains, vec!["https://cdn.metrics.example"]);

        // Legacy flat `ui/resourceUri` is also supported.
        let (legacy_call, legacy_doc) = client
            .call_tool_and_fetch_ui("legacy_flat_ui_tool", json!({}), Some(&catalog))
            .await
            .expect("legacy tool call");
        assert_eq!(
            legacy_call.resource_uri.as_deref(),
            Some("ui://metrics-dash/legacy")
        );
        assert!(legacy_doc.is_some());
    }

    #[tokio::test]
    async fn native_only_mode_does_not_negotiate_mcp_apps_extension() {
        let (client_to_server_w, server_from_client_r) = duplex(8 * 1024);
        let (server_to_client_w, client_from_server_r) = duplex(8 * 1024);
        spawn_mock_mcp_app_server(server_from_client_r, server_to_client_w).await;

        let transport = StreamMcpTransport::from_streams(
            BufReader::new(client_from_server_r),
            client_to_server_w,
        );
        let client = McpAppClient::new(transport);

        let init = client
            .initialize(IntelligentUiMode::NativeOnly)
            .await
            .expect("initialize succeeds");
        assert!(!init.ui_extension_advertised);
        assert!(!init.server_supports_ui);
    }

    #[test]
    fn spawn_stdio_applies_windows_no_window_and_linux_pdeathsig_contract() {
        let source = include_str!("mcp_apps.rs");
        let body = source
            .split("pub fn spawn_stdio(")
            .nth(1)
            .and_then(|rest| rest.split("\n#[async_trait]").next())
            .expect("spawn_stdio body");
        assert!(body.contains("apply_windows_no_window"));
        assert!(body.contains("spawn_on_parent_death_signal_thread"));
        assert!(body.contains("attach_parent_death_signal"));
    }

    #[tokio::test]
    async fn read_bounded_jsonrpc_line_caps_growth_drains_oversized_and_handles_eof_and_utf8() {
        assert_eq!(MAX_MCP_APP_STDIO_LINE_BYTES, 32 * 1024 * 1024);

        // Normal lines + clean EOF + exact boundary fit.
        let mut stream = Vec::new();
        stream.extend_from_slice(b"{\"id\":1}\n");
        stream.extend_from_slice(&[b'a'; 128]);
        stream.push(b'\n');
        stream.extend_from_slice(b"{\"id\":2}\n");

        let mut reader = BufReader::with_capacity(16, &stream[..]);
        let mut line = String::new();

        let n1 = read_bounded_jsonrpc_line(&mut reader, &mut line, 32)
            .await
            .expect("first line fits");
        assert_eq!(n1, 9);
        assert_eq!(line, "{\"id\":1}\n");

        // Second line (129 bytes > 32) errors without growing past cap and drains through '\n'.
        let err = read_bounded_jsonrpc_line(&mut reader, &mut line, 32)
            .await
            .expect_err("oversized line must fail");
        assert_eq!(err.code, "mcp_app_response_too_large");
        assert!(line.is_empty());
        assert!(line.capacity() <= 32);

        // Next line immediately after the drained oversized line reads cleanly.
        let n2 = read_bounded_jsonrpc_line(&mut reader, &mut line, 32)
            .await
            .expect("subsequent line after drained oversized frame succeeds");
        assert_eq!(n2, 9);
        assert_eq!(line, "{\"id\":2}\n");

        // Clean EOF returns Ok(0).
        let eof = read_bounded_jsonrpc_line(&mut reader, &mut line, 32)
            .await
            .expect("clean EOF returns Ok(0)");
        assert_eq!(eof, 0);

        // Exact limit fits; oversized line terminated only by EOF still returns too_large.
        let exact = b"abcd\n";
        let mut exact_reader = BufReader::new(&exact[..]);
        assert_eq!(
            read_bounded_jsonrpc_line(&mut exact_reader, &mut line, 5)
                .await
                .expect("exact boundary fits"),
            5
        );
        assert_eq!(line, "abcd\n");

        let oversized_eof = [b'x'; 200];
        let mut eof_reader = BufReader::with_capacity(16, &oversized_eof[..]);
        let err = read_bounded_jsonrpc_line(&mut eof_reader, &mut line, 32)
            .await
            .expect_err("oversized line hitting EOF must fail");
        assert_eq!(err.code, "mcp_app_response_too_large");

        // Invalid UTF-8 line returns mcp_app_decode_failed.
        let bad_utf8 = b"\xff\xfe\xfd\n";
        let mut utf8_reader = BufReader::new(&bad_utf8[..]);
        let err = read_bounded_jsonrpc_line(&mut utf8_reader, &mut line, 32)
            .await
            .expect_err("invalid UTF-8 must fail");
        assert_eq!(err.code, "mcp_app_decode_failed");
    }

    #[tokio::test]
    async fn stream_transport_drains_oversized_response_and_recovers_for_subsequent_request() {
        let (client_to_server_w, server_from_client_r) = duplex(16 * 1024);
        let (server_to_client_w, client_from_server_r) = duplex(16 * 1024);

        tokio::spawn(async move {
            let mut reader = BufReader::new(server_from_client_r);
            let mut writer = server_to_client_w;
            let mut req_line = String::new();
            while reader.read_line(&mut req_line).await.unwrap_or(0) > 0 {
                let req: Value = serde_json::from_str(req_line.trim()).expect("valid request");
                req_line.clear();
                let id = req.get("id").and_then(Value::as_u64).unwrap();
                let method = req.get("method").and_then(Value::as_str).unwrap_or("");
                let resp = if method == "oversized/reply" {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "blob": "x".repeat(4096) }
                    })
                } else if method == "oversized/notification" {
                    let notif = json!({
                        "jsonrpc": "2.0",
                        "method": "notifications/message",
                        "params": { "blob": "y".repeat(4096) }
                    });
                    let mut notif_line = serde_json::to_string(&notif).unwrap();
                    notif_line.push('\n');
                    let _ = writer.write_all(notif_line.as_bytes()).await;
                    let _ = writer.flush().await;
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "after_notification": true }
                    })
                } else {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "ok": true, "id": id }
                    })
                };
                let mut encoded = serde_json::to_string(&resp).unwrap();
                encoded.push('\n');
                let _ = writer.write_all(encoded.as_bytes()).await;
                let _ = writer.flush().await;
            }
        });

        let transport = StreamMcpTransport::from_streams(
            BufReader::with_capacity(64, client_from_server_r),
            client_to_server_w,
        )
        .with_max_line_bytes(256);

        // Request 1 receives an oversized response (> 256 bytes); it must fail cleanly and drain to '\n'.
        let err = transport
            .request("oversized/reply", json!({}))
            .await
            .expect_err("oversized response must fail");
        assert_eq!(err.code, "mcp_app_response_too_large");

        // Request 2 on the same stream must still succeed because framing remained synchronized.
        let ok = transport
            .request("ping", json!({}))
            .await
            .expect("subsequent valid frame must succeed after draining oversized reply");
        assert_eq!(ok["ok"], json!(true));
        assert_eq!(ok["id"], json!(2));

        // Request 3 encounters an oversized notification before its reply; returns too_large cleanly.
        let notif_err = transport
            .request("oversized/notification", json!({}))
            .await
            .expect_err("oversized notification line must fail cleanly");
        assert_eq!(notif_err.code, "mcp_app_response_too_large");

        // Request 4 skips the leftover id=3 reply and receives its own id=4 reply cleanly.
        let recovered = transport
            .request("ping", json!({}))
            .await
            .expect("transport recovers after oversized notification");
        assert_eq!(recovered["ok"], json!(true));
        assert_eq!(recovered["id"], json!(4));
    }

    #[cfg(unix)]
    fn unix_pid_exists(pid: i32) -> bool {
        unsafe extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        // SAFETY: signal 0 only probes PID existence without sending a signal.
        unsafe { kill(pid, 0) == 0 }
    }

    #[cfg(unix)]
    fn unix_pid_is_gone_or_zombie(pid: i32) -> bool {
        let gone = !unix_pid_exists(pid);
        #[cfg(target_os = "linux")]
        {
            gone || std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .ok()
                .and_then(|stat| {
                    stat.rsplit_once(')')
                        .map(|(_, after_comm)| after_comm.trim_start().starts_with('Z'))
                })
                .unwrap_or(false)
        }
        #[cfg(not(target_os = "linux"))]
        {
            gone
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn drop_stdio_transport_terminates_and_reaps_child_and_background_grandchild() {
        let script = concat!(
            "read _req\n",
            "sleep 30 &\n",
            "gc=$!\n",
            "printf '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"childPid\":%s,\"grandchildPid\":%s}}\\n' \"$$\" \"$gc\"\n",
            "wait\n",
        );
        let transport = StreamMcpTransport::spawn_stdio(
            "/bin/sh",
            &["-c".to_string(), script.to_string()],
            &[],
        )
        .expect("spawn stdio MCP script");

        let reply = transport
            .request("ping", json!({}))
            .await
            .expect("receive child and grandchild PIDs");
        let child_pid = reply["childPid"]
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .expect("childPid");
        let grandchild_pid = reply["grandchildPid"]
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .expect("grandchildPid");
        assert!(child_pid > 0 && grandchild_pid > 0);
        assert!(unix_pid_exists(child_pid), "child should be alive");
        assert!(
            unix_pid_exists(grandchild_pid),
            "grandchild should be alive"
        );

        drop(transport);

        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        let mut child_reaped = false;
        let mut grandchild_gone = false;
        while tokio::time::Instant::now() < deadline {
            // A zombie child still answers `kill(pid, 0) == 0`; `!unix_pid_exists`
            // confirms the spawned async `child.wait().await` reaped it.
            child_reaped = !unix_pid_exists(child_pid);
            grandchild_gone = unix_pid_is_gone_or_zombie(grandchild_pid);
            if child_reaped && grandchild_gone {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            child_reaped,
            "MCP stdio child {child_pid} was not terminated and reaped on drop"
        );
        assert!(
            grandchild_gone,
            "MCP stdio grandchild {grandchild_pid} survived transport drop"
        );
    }
}
