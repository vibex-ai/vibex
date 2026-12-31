//! Plugin-contributed Cloud Assistant connector bridge (`vibex-plugin.v1`).
//!
//! Bridges declarative `contributes.cloudAssistants[]` entries from installed
//! Vibex plugins onto the runtime [`CloudAssistantConnector`] trait using either:
//! - Layer 2 (`plugin_tool`): sandboxed JS plugin tools via `VibexUseService`
//! - Layer 3 (`mcp_server`): plugin-declared HTTP/SSE or isolated stdio MCP
//!   servers invoked strictly outside user project workspaces.
//!
//! Security invariants enforced on every call:
//! 1. Live plugin lifecycle check before every remote call (`DisabledByAdvisory`
//!    immediately blocks execution and transitions accounts).
//! 2. OAuth tokens are refreshed and resolved strictly on the host via
//!    `PluginConfigService`; refresh tokens are never handed to plugin code.
//! 3. External URLs (`externalUrl`, HTTP attachment sources, HTTP MCP endpoints)
//!    are validated against SSRF via [`validate_public_https_url`].
//! 4. `stdio` MCP connectors run inside an isolated per-account directory under
//!    `<vibex_home>/cloud-assistants/<account_id>/` — never a project workspace.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use futures_util::StreamExt as _;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::lookup_host;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex as AsyncMutex;
use url::Url;
use vibex_bot::{is_public_ip, validate_public_https_url};
use vibex_config_switch::{PluginConfigService, canonical_plugin_tool_name};
use vibex_core::{
    CLOUD_ASSISTANT_MAX_ATTACHMENT_BYTES, CloudAssistantAccountId, CloudAssistantApprovalOption,
    CloudAssistantApprovalOptionKind, CloudAssistantAuthKind, CloudAssistantCapabilities,
    CloudAssistantConnectorId, CloudAssistantConnectorSummary, CloudAssistantPollProfile,
    CloudAssistantSubtask, CloudAssistantSubtaskStatus, CloudAssistantSubtaskStep, ErrorCategory,
    InstalledPlugin, PluginCloudAssistantContribution, PluginCloudAssistantExecutionKind, PluginId,
    PluginLifecycleState, PluginManifest, PluginMcpServerContribution, VibexError, VibexResult,
};

use super::{
    CloudApprovalDecision, CloudAssistantConnector, CloudAttachment, CloudConnectorContext,
    CloudConnectorError, CloudConversationRead, CloudNormalizedMessage, CloudNormalizedMessageKind,
    CloudOutboundMessage, CloudPendingApproval, CloudRemoteAccountInfo, CloudRemoteConversation,
    CloudSendReceipt,
};
use crate::vibex_use::VibexUseService;

const PLUGIN_CALL_TIMEOUT: Duration = Duration::from_secs(30);
const PLUGIN_SLOW_CALL_TIMEOUT: Duration = Duration::from_secs(90);
const ATTACHMENT_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_ATTACHMENT_REDIRECTS: usize = 5;
const MAX_MCP_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MIN_TURN_POLL_MS: u64 = 150;
const MIN_IDLE_POLL_MS: u64 = 5_000;
const MIN_LONG_TURN_THRESHOLD_MS: u64 = 10_000;

struct WarmStdioMcp {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
}

type StdioMcpSlot = Arc<AsyncMutex<Option<WarmStdioMcp>>>;

/// Runtime adapter turning a single `contributes.cloudAssistants[]` entry from
/// an installed Vibex plugin into a [`CloudAssistantConnector`].
pub struct PluginCloudAssistantBridge {
    home_dir: PathBuf,
    db_path: PathBuf,
    plugin_id: PluginId,
    plugin_slug: String,
    plugin_version: String,
    connector_id: CloudAssistantConnectorId,
    contribution: PluginCloudAssistantContribution,
    description: String,
    description_locales: BTreeMap<String, String>,
    icon_data_uri: Option<String>,
    icon_light_data_uri: Option<String>,
    icon_dark_data_uri: Option<String>,
    allowed_hosts: Vec<String>,
    vibex_use: Weak<VibexUseService>,
    http: reqwest::Client,
    attachment_http: reqwest::Client,
    stdio_pool: StdMutex<HashMap<CloudAssistantAccountId, StdioMcpSlot>>,
}

impl PluginCloudAssistantBridge {
    pub fn new(
        home_dir: PathBuf,
        db_path: PathBuf,
        plugin: &InstalledPlugin,
        contribution: PluginCloudAssistantContribution,
        vibex_use: Weak<VibexUseService>,
    ) -> VibexResult<Self> {
        let connector_id = contribution.connector_id(&plugin.plugin_id)?;
        let allowed_hosts = extract_allowed_hosts(&plugin.manifest, &contribution);
        let description = if !plugin.manifest.description.trim().is_empty() {
            plugin.manifest.description.clone()
        } else {
            contribution.description.clone()
        };
        let description_locales = plugin.manifest.description_locales.clone();
        let plugin_svc = PluginConfigService::new(home_dir.clone(), db_path.clone());
        let loaded_icon = plugin_svc.load_installed_plugin_icon_with_fallback(
            &plugin.plugin_id,
            contribution.icon.as_deref(),
        );
        let icon_data_uri = loaded_icon
            .as_ref()
            .and_then(|icon| encode_icon_data_uri(icon.mime.as_deref(), &icon.bytes));
        let icon_light_data_uri = loaded_icon
            .as_ref()
            .and_then(|icon| encode_icon_data_uri(icon.light_mime.as_deref(), &icon.light_bytes));
        let icon_dark_data_uri = loaded_icon
            .as_ref()
            .and_then(|icon| encode_icon_data_uri(icon.dark_mime.as_deref(), &icon.dark_bytes));
        let http = reqwest::Client::builder()
            .timeout(PLUGIN_CALL_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("vibex-cloud-assistant-plugin/0.2")
            .build()
            .map_err(|err| {
                VibexError::process(
                    "cloud_assistant_http_client_failed",
                    format!("failed to construct plugin connector HTTP client: {err}"),
                )
            })?;
        let attachment_http = reqwest::Client::builder()
            .timeout(ATTACHMENT_DOWNLOAD_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("vibex-cloud-assistant-attachment/0.2")
            .build()
            .map_err(|err| {
                VibexError::process(
                    "cloud_assistant_http_client_failed",
                    format!("failed to construct attachment download HTTP client: {err}"),
                )
            })?;
        Ok(Self {
            home_dir,
            db_path,
            plugin_id: plugin.plugin_id.clone(),
            plugin_slug: plugin.slug.clone(),
            plugin_version: plugin.installed_version.clone(),
            connector_id,
            contribution,
            description,
            description_locales,
            icon_data_uri,
            icon_light_data_uri,
            icon_dark_data_uri,
            allowed_hosts,
            vibex_use,
            http,
            attachment_http,
            stdio_pool: StdMutex::new(HashMap::new()),
        })
    }

    pub fn plugin_id(&self) -> &PluginId {
        &self.plugin_id
    }

    pub fn plugin_version(&self) -> &str {
        &self.plugin_version
    }

    fn plugin_service(&self) -> PluginConfigService {
        PluginConfigService::new(self.home_dir.clone(), self.db_path.clone())
    }

    fn ensure_plugin_ready_and_refresh_auth(&self) -> Result<InstalledPlugin, CloudConnectorError> {
        let svc = self.plugin_service();
        let detail = svc.get_plugin_detail(&self.plugin_id).map_err(|err| {
            if err.code == "plugin_not_found" {
                CloudConnectorError::SignedOut(
                    "Connector plugin is no longer installed".to_string(),
                )
            } else {
                CloudConnectorError::Unreachable(format!(
                    "Failed to inspect connector plugin state: {}",
                    err.message
                ))
            }
        })?;

        let plugin = detail.plugin;
        match plugin.lifecycle_state {
            PluginLifecycleState::Enabled => {}
            PluginLifecycleState::DisabledByAdvisory => {
                let reason = detail
                    .advisories
                    .iter()
                    .find(|adv| !adv.reason.trim().is_empty())
                    .map(|adv| adv.reason.trim().to_string())
                    .or_else(|| plugin.last_error_message.clone())
                    .unwrap_or_else(|| {
                        "Connector plugin was disabled by a security advisory".to_string()
                    });
                return Err(CloudConnectorError::DisabledByAdvisory(reason));
            }
            PluginLifecycleState::Disabled => {
                return Err(CloudConnectorError::Refused(
                    "Connector plugin is disabled. Enable it in Settings → Plugins to resume."
                        .to_string(),
                ));
            }
            PluginLifecycleState::PendingApproval => {
                return Err(CloudConnectorError::Refused(
                    "Connector plugin is waiting for permission approval in Settings → Plugins."
                        .to_string(),
                ));
            }
            PluginLifecycleState::Incompatible | PluginLifecycleState::Error => {
                return Err(CloudConnectorError::Refused(
                    plugin
                        .last_error_message
                        .unwrap_or_else(|| "Connector plugin is currently unavailable".to_string()),
                ));
            }
        }

        // Refresh host-managed OAuth access tokens before invoking plugin code.
        if matches!(
            self.contribution.auth.kind,
            CloudAssistantAuthKind::OAuthPkce | CloudAssistantAuthKind::OAuthDevice
        ) {
            let status = svc.plugin_oauth_status(&self.plugin_id).map_err(|err| {
                CloudConnectorError::Unreachable(format!(
                    "Failed to read plugin OAuth status: {}",
                    err.message
                ))
            })?;
            if !status.connected {
                return Err(CloudConnectorError::SignedOut(
                    "Sign in with this connector's OAuth account before continuing.".to_string(),
                ));
            }
            if let Some(oauth_cfg) = plugin.manifest.contributes.oauth.as_ref()
                && let Err(err) =
                    svc.ensure_fresh_plugin_oauth_access_token_sync(&self.plugin_id, oauth_cfg)
            {
                if err.code == "auth_token_expired" || err.category == ErrorCategory::Permission {
                    return Err(CloudConnectorError::SignedOut(err.message));
                }
                return Err(CloudConnectorError::Unreachable(err.message));
            }
        }

        Ok(plugin)
    }

    async fn invoke_tool(
        &self,
        ctx: &CloudConnectorContext,
        tool_name: &str,
        mut args: Value,
        is_send: bool,
    ) -> Result<Value, CloudConnectorError> {
        let plugin = self.ensure_plugin_ready_and_refresh_auth()?;
        if let Some(obj) = args.as_object_mut() {
            obj.insert(
                "accountId".to_string(),
                Value::String(ctx.account_id.as_str().to_string()),
            );
            let meta_val = serde_json::from_str::<Value>(&ctx.meta_json)
                .unwrap_or_else(|_| Value::Object(serde_json::Map::new()));
            obj.insert("meta".to_string(), meta_val);
            if self.contribution.auth.kind == CloudAssistantAuthKind::ApiKey
                && let Some(key) = ctx.api_key.as_deref()
            {
                obj.insert("apiKey".to_string(), Value::String(key.to_string()));
            }
        }

        let raw_result = match self.contribution.execution.runtime {
            PluginCloudAssistantExecutionKind::PluginTool => {
                self.invoke_plugin_tool(tool_name, args, is_send).await?
            }
            PluginCloudAssistantExecutionKind::McpServer => {
                self.invoke_mcp_server(&plugin, ctx, tool_name, args, is_send)
                    .await?
            }
        };

        unwrap_tool_payload(raw_result, is_send)
    }

    async fn invoke_plugin_tool(
        &self,
        tool_name: &str,
        args: Value,
        is_send: bool,
    ) -> Result<Value, CloudConnectorError> {
        let vibex_use = self.vibex_use.upgrade().ok_or_else(|| {
            if is_send {
                CloudConnectorError::UnknownOutcome(
                    "Plugin tool runtime is unavailable".to_string(),
                )
            } else {
                CloudConnectorError::Unreachable("Plugin tool runtime is unavailable".to_string())
            }
        })?;
        let tool_runtime = vibex_use.plugin_tool_runtime().ok_or_else(|| {
            if is_send {
                CloudConnectorError::UnknownOutcome(
                    "Plugin sandbox runtime has not finished starting".to_string(),
                )
            } else {
                CloudConnectorError::Unreachable(
                    "Plugin sandbox runtime has not finished starting".to_string(),
                )
            }
        })?;

        let canonical_name = canonical_plugin_tool_name(&self.plugin_slug, tool_name);
        match tokio::time::timeout(
            PLUGIN_CALL_TIMEOUT,
            tool_runtime.invoke_tool(&canonical_name, args),
        )
        .await
        {
            Ok(Ok(Some(value))) => Ok(value),
            Ok(Ok(None)) => Err(CloudConnectorError::Unsupported(format!(
                "Plugin connector tool `{tool_name}` is not registered in the plugin runtime"
            ))),
            Ok(Err(err)) => Err(classify_vibex_error(err, is_send)),
            Err(_) => {
                let msg = format!(
                    "Plugin connector tool `{tool_name}` timed out after {}s",
                    PLUGIN_CALL_TIMEOUT.as_secs()
                );
                if is_send {
                    Err(CloudConnectorError::UnknownOutcome(msg))
                } else {
                    Err(CloudConnectorError::Unreachable(msg))
                }
            }
        }
    }

    async fn invoke_mcp_server(
        &self,
        plugin: &InstalledPlugin,
        ctx: &CloudConnectorContext,
        tool_name: &str,
        args: Value,
        is_send: bool,
    ) -> Result<Value, CloudConnectorError> {
        let server_id = self
            .contribution
            .execution
            .mcp_server_id
            .as_deref()
            .ok_or_else(|| {
                CloudConnectorError::Refused(
                    "Plugin connector manifest is missing execution.mcpServerId".to_string(),
                )
            })?;
        let server = plugin
            .manifest
            .contributes
            .mcp_servers
            .iter()
            .find(|s| s.id == server_id)
            .ok_or_else(|| {
                CloudConnectorError::Refused(format!(
                    "MCP server `{server_id}` is not declared by plugin `{}`",
                    self.plugin_id
                ))
            })?;

        match server.transport.trim().to_ascii_lowercase().as_str() {
            "http" | "sse" | "streamable_http" => {
                self.invoke_mcp_http(server_id, tool_name, args, is_send)
                    .await
            }
            "stdio" => {
                self.invoke_mcp_stdio(server, ctx, tool_name, args, is_send)
                    .await
            }
            other => Err(CloudConnectorError::Unsupported(format!(
                "Unsupported MCP server transport `{other}` for Cloud Assistant connector"
            ))),
        }
    }

    async fn invoke_mcp_http(
        &self,
        server_id: &str,
        tool_name: &str,
        args: Value,
        is_send: bool,
    ) -> Result<Value, CloudConnectorError> {
        let svc = self.plugin_service();
        let (url, resolved_headers) = svc
            .resolve_plugin_mcp_http_target(&self.plugin_id, server_id)
            .map_err(|err| classify_vibex_error(err, is_send))?;

        validate_mcp_endpoint_url(&url)?;

        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(
            ACCEPT,
            HeaderValue::from_static("application/json, text/event-stream"),
        );
        for (name, val) in resolved_headers {
            if let (Ok(h_name), Ok(h_val)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(&val),
            ) {
                headers.insert(h_name, h_val);
            }
        }

        let rpc_body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": tool_name,
                "arguments": args,
            }
        });

        let response = self
            .http
            .post(&url)
            .headers(headers)
            .json(&rpc_body)
            .send()
            .await
            .map_err(|err| {
                let msg = format!("MCP connector request failed: {err}");
                if is_send {
                    CloudConnectorError::UnknownOutcome(msg)
                } else {
                    CloudConnectorError::Unreachable(msg)
                }
            })?;

        let status = response.status();
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_ascii_lowercase();

        let bytes = read_bounded_response(response, MAX_MCP_RESPONSE_BYTES).await?;
        let text = String::from_utf8_lossy(&bytes);

        if status.as_u16() == 401 || status.as_u16() == 403 {
            return Err(CloudConnectorError::SignedOut(
                "Connector credentials were rejected by the remote MCP server".to_string(),
            ));
        }
        if status.as_u16() == 429 {
            return Err(CloudConnectorError::RateLimited(
                "Remote MCP server rate-limited this request".to_string(),
            ));
        }
        if status.as_u16() == 404 {
            return Err(CloudConnectorError::NotFound(
                "Remote MCP resource was not found".to_string(),
            ));
        }
        if !status.is_success() {
            let msg = format!("Remote MCP server returned HTTP {}", status.as_u16());
            return if is_send && status.is_server_error() {
                Err(CloudConnectorError::UnknownOutcome(msg))
            } else if status.is_server_error() {
                Err(CloudConnectorError::Unreachable(msg))
            } else {
                Err(CloudConnectorError::Refused(msg))
            };
        }

        let rpc_value = if content_type.contains("text/event-stream") {
            parse_sse_jsonrpc_frame(&text)?
        } else {
            serde_json::from_str::<Value>(text.trim()).map_err(|err| {
                CloudConnectorError::Unreachable(format!(
                    "Invalid JSON-RPC response from MCP server: {err}"
                ))
            })?
        };
        extract_jsonrpc_result(rpc_value)
    }

    fn stdio_slot(&self, account_id: &CloudAssistantAccountId) -> StdioMcpSlot {
        let mut guard = self
            .stdio_pool
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(
            guard
                .entry(account_id.clone())
                .or_insert_with(|| Arc::new(AsyncMutex::new(None))),
        )
    }

    async fn spawn_stdio_mcp(
        &self,
        server: &PluginMcpServerContribution,
        ctx: &CloudConnectorContext,
        is_send: bool,
    ) -> Result<WarmStdioMcp, CloudConnectorError> {
        let raw_command = server
            .command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                CloudConnectorError::Refused(format!(
                    "stdio MCP server `{}` is missing a command",
                    server.id
                ))
            })?;

        let svc = self.plugin_service();
        let resolved_env = svc
            .resolve_plugin_mcp_stdio_env(&self.plugin_id, &server.id)
            .map_err(|err| classify_vibex_error(err, is_send))?;
        let install_dir = svc
            .resolve_plugin_install_dir(&self.plugin_id)
            .ok()
            .flatten();

        // Strict isolation: stdio Cloud Assistant connectors run in a dedicated
        // per-account data dir under `<vibex_home>/cloud-assistants/<account_id>/`,
        // NEVER inside any local user project workspace.
        let isolated_dir = self
            .home_dir
            .join("cloud-assistants")
            .join(ctx.account_id.as_str());
        std::fs::create_dir_all(&isolated_dir).map_err(|err| {
            CloudConnectorError::Unreachable(format!(
                "Failed to prepare isolated connector directory: {err}"
            ))
        })?;

        let command_path = resolve_stdio_command(raw_command, install_dir.as_deref());
        let resolved_args =
            resolve_stdio_args(&server.args, install_dir.as_deref(), &isolated_dir)?;

        let mut cmd = Command::new(&command_path);
        cmd.args(&resolved_args)
            .current_dir(&isolated_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .env("VIBEX_CLOUD_ACCOUNT_ID", ctx.account_id.as_str())
            .env("VIBEX_CLOUD_ACCOUNT_DIR", &isolated_dir);
        if let Some(ref dir) = install_dir {
            cmd.env("VIBEX_PLUGIN_DIR", dir);
        }
        for (k, v) in resolved_env {
            cmd.env(k, v);
        }

        let mut child = cmd.spawn().map_err(|err| {
            CloudConnectorError::Unreachable(format!(
                "Failed to spawn stdio MCP connector `{}`: {err}",
                server.id
            ))
        })?;

        let mut stdin = child.stdin.take().ok_or_else(|| {
            CloudConnectorError::Unreachable("Failed to open stdio MCP stdin".to_string())
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            CloudConnectorError::Unreachable("Failed to open stdio MCP stdout".to_string())
        })?;
        let mut reader = BufReader::new(stdout);

        let init_msg = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "vibex-cloud-assistant", "version": env!("CARGO_PKG_VERSION") }
            }
        });
        let initialized_note = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
            "params": {}
        });

        let init_line = format!("{init_msg}\n");
        stdin.write_all(init_line.as_bytes()).await.map_err(|err| {
            CloudConnectorError::Unreachable(format!(
                "Failed to initialize stdio MCP connector `{}`: {err}",
                server.id
            ))
        })?;
        let _ = stdin.flush().await;

        let _ = tokio::time::timeout(
            PLUGIN_CALL_TIMEOUT,
            read_stdio_jsonrpc_response(&mut reader, 1),
        )
        .await
        .map_err(|_| {
            CloudConnectorError::Unreachable(format!(
                "stdio MCP connector `{}` timed out during initialize",
                server.id
            ))
        })??;

        let note_line = format!("{initialized_note}\n");
        stdin.write_all(note_line.as_bytes()).await.map_err(|err| {
            CloudConnectorError::Unreachable(format!(
                "Failed to finalize stdio MCP connector `{}` initialization: {err}",
                server.id
            ))
        })?;
        let _ = stdin.flush().await;

        Ok(WarmStdioMcp {
            child,
            stdin,
            stdout: reader,
            next_id: 2,
        })
    }

    async fn invoke_mcp_stdio(
        &self,
        server: &PluginMcpServerContribution,
        ctx: &CloudConnectorContext,
        tool_name: &str,
        args: Value,
        is_send: bool,
    ) -> Result<Value, CloudConnectorError> {
        let slot = self.stdio_slot(&ctx.account_id);
        let mut guard = slot.lock().await;

        // Reap any previously exited process before sending a new call.
        if let Some(existing) = guard.as_mut()
            && matches!(existing.child.try_wait(), Ok(Some(_)) | Err(_))
        {
            *guard = None;
        }

        let is_slow_op = is_send
            || tool_name == self.contribution.execution.verify_account_tool
            || self
                .contribution
                .execution
                .download_attachment_tool
                .as_deref()
                == Some(tool_name);
        let timeout = if is_slow_op {
            PLUGIN_SLOW_CALL_TIMEOUT
        } else {
            PLUGIN_CALL_TIMEOUT
        };

        // Allow at most one automatic respawn when a warm idle worker closed
        // before receiving our request (never retry after writing a send_message).
        for attempt in 0..2 {
            if guard.is_none() {
                *guard = Some(self.spawn_stdio_mcp(server, ctx, is_send).await?);
            }
            let proc = guard.as_mut().expect("warm stdio mcp initialized");
            let req_id = proc.next_id;
            proc.next_id = proc.next_id.saturating_add(1);

            let call_msg = json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "method": "tools/call",
                "params": {
                    "name": tool_name,
                    "arguments": args
                }
            });
            let payload_line = format!("{call_msg}\n");
            if let Err(err) = proc.stdin.write_all(payload_line.as_bytes()).await {
                if let Some(mut dead) = guard.take() {
                    let _ = dead.child.kill().await;
                }
                if attempt == 0 {
                    continue;
                }
                let msg = format!("Failed to write to stdio MCP connector: {err}");
                return Err(if is_send {
                    CloudConnectorError::UnknownOutcome(msg)
                } else {
                    CloudConnectorError::Unreachable(msg)
                });
            }
            let _ = proc.stdin.flush().await;

            match tokio::time::timeout(
                timeout,
                read_stdio_jsonrpc_response(&mut proc.stdout, req_id),
            )
            .await
            {
                Ok(Ok(val)) => return Ok(val),
                Ok(Err(err)) => {
                    let should_reset = matches!(
                        err,
                        CloudConnectorError::Unreachable(_)
                            | CloudConnectorError::UnknownOutcome(_)
                    );
                    if should_reset && let Some(mut dead) = guard.take() {
                        let _ = dead.child.kill().await;
                    }
                    if should_reset && !is_send && attempt == 0 {
                        continue;
                    }
                    if is_send && let CloudConnectorError::Unreachable(msg) = err {
                        return Err(CloudConnectorError::UnknownOutcome(msg));
                    }
                    return Err(err);
                }
                Err(_) => {
                    if let Some(mut dead) = guard.take() {
                        let _ = dead.child.kill().await;
                    }
                    let msg = format!(
                        "stdio MCP connector `{}` timed out after {}s",
                        server.id,
                        timeout.as_secs()
                    );
                    return Err(if is_send {
                        CloudConnectorError::UnknownOutcome(msg)
                    } else {
                        CloudConnectorError::Unreachable(msg)
                    });
                }
            }
        }

        Err(CloudConnectorError::Unreachable(format!(
            "stdio MCP connector `{}` could not be reached",
            server.id
        )))
    }

    async fn fetch_public_https_attachment(
        &self,
        source: &str,
        cap: usize,
    ) -> Result<Vec<u8>, CloudConnectorError> {
        let mut current = validate_and_resolve_public_url(source).await?;
        for hop in 0..=MAX_ATTACHMENT_REDIRECTS {
            let resp = self
                .attachment_http
                .get(current.clone())
                .send()
                .await
                .map_err(|e| CloudConnectorError::Unreachable(e.to_string()))?;

            if matches!(resp.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                if hop == MAX_ATTACHMENT_REDIRECTS {
                    return Err(CloudConnectorError::Refused(
                        "Attachment download exceeded redirect limit".to_string(),
                    ));
                }
                let loc = resp
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(|| {
                        CloudConnectorError::Refused("Redirect missing Location header".to_string())
                    })?;
                let next = current.join(loc).map_err(|e| {
                    CloudConnectorError::SsrfBlocked(format!("invalid redirect URL: {e}"))
                })?;
                current = validate_and_resolve_public_url(next.as_str()).await?;
                continue;
            }

            if !resp.status().is_success() {
                return Err(CloudConnectorError::Unreachable(format!(
                    "Attachment download failed with HTTP {}",
                    resp.status().as_u16()
                )));
            }
            if let Some(len) = resp.content_length()
                && len as usize > cap
            {
                return Err(CloudConnectorError::Refused(format!(
                    "Attachment exceeds {cap} byte limit"
                )));
            }

            let mut buf = Vec::new();
            let mut stream = resp.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let bytes = chunk.map_err(|e| CloudConnectorError::Unreachable(e.to_string()))?;
                if buf.len().saturating_add(bytes.len()) > cap {
                    return Err(CloudConnectorError::Refused(format!(
                        "Attachment exceeds {cap} byte limit"
                    )));
                }
                buf.extend_from_slice(&bytes);
            }
            return Ok(buf);
        }
        Err(CloudConnectorError::Refused(
            "Attachment download exceeded redirect limit".to_string(),
        ))
    }
}

#[async_trait]
impl CloudAssistantConnector for PluginCloudAssistantBridge {
    fn summary(&self) -> CloudAssistantConnectorSummary {
        let oauth_connected = if matches!(
            self.contribution.auth.kind,
            CloudAssistantAuthKind::OAuthPkce | CloudAssistantAuthKind::OAuthDevice
        ) {
            self.plugin_service()
                .plugin_oauth_status(&self.plugin_id)
                .map(|s| s.connected)
                .unwrap_or(false)
        } else {
            false
        };

        CloudAssistantConnectorSummary {
            connector_id: self.connector_id.clone(),
            display_name: self.contribution.display_name.clone(),
            description: self.description.clone(),
            description_locales: self.description_locales.clone(),
            auth_kind: self.contribution.auth.kind,
            capabilities: self.capabilities(),
            account_help_url: self.contribution.auth.account_help_url.clone(),
            service_home_url: self.contribution.auth.service_home_url.clone(),
            is_builtin: false,
            plugin_id: Some(self.plugin_id.as_str().to_string()),
            allowed_hosts: self.allowed_hosts.clone(),
            oauth_connected,
            icon_data_uri: self.icon_data_uri.clone(),
            icon_light_data_uri: self.icon_light_data_uri.clone(),
            icon_dark_data_uri: self.icon_dark_data_uri.clone(),
        }
    }

    fn capabilities(&self) -> CloudAssistantCapabilities {
        let mut caps = self.contribution.capabilities;
        let exec = &self.contribution.execution;
        // Clamp declared capabilities to match actually wired optional tools.
        if exec
            .list_conversations_tool
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
        {
            caps.list_conversations = false;
        }
        if exec
            .cancel_turn_tool
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
        {
            caps.cancel_turn = false;
        }
        if exec
            .resolve_approval_tool
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
        {
            caps.approvals = false;
        }
        if exec
            .check_asleep_tool
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
        {
            caps.asleep_check = false;
        }
        if exec
            .download_attachment_tool
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            caps.attachment_download = true;
        }
        caps
    }

    fn poll_profile(&self) -> CloudAssistantPollProfile {
        let raw = self.contribution.poll_profile;
        CloudAssistantPollProfile {
            turn_poll_ms: raw.turn_poll_ms.max(MIN_TURN_POLL_MS),
            idle_poll_ms: raw.idle_poll_ms.max(MIN_IDLE_POLL_MS),
            long_turn_threshold_ms: raw.long_turn_threshold_ms.max(MIN_LONG_TURN_THRESHOLD_MS),
        }
    }

    async fn verify_account(
        &self,
        ctx: &CloudConnectorContext,
    ) -> Result<CloudRemoteAccountInfo, CloudConnectorError> {
        let val = self
            .invoke_tool(
                ctx,
                &self.contribution.execution.verify_account_tool,
                json!({}),
                false,
            )
            .await?;
        let remote_account_id = first_non_empty_str(
            &val,
            &["remoteAccountId", "remote_account_id", "accountId", "id"],
        )
        .ok_or_else(|| {
            CloudConnectorError::Refused(
                "Connector verifyAccount response is missing remoteAccountId".to_string(),
            )
        })?;
        let display_name = first_non_empty_str(&val, &["displayName", "display_name", "name"]);
        let email = first_non_empty_str(&val, &["email", "accountEmail", "account_email"]);
        Ok(CloudRemoteAccountInfo {
            remote_account_id,
            display_name,
            email,
        })
    }

    async fn list_conversations(
        &self,
        ctx: &CloudConnectorContext,
    ) -> Result<Vec<CloudRemoteConversation>, CloudConnectorError> {
        let Some(tool) = self
            .contribution
            .execution
            .list_conversations_tool
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Ok(Vec::new());
        };
        let val = self.invoke_tool(ctx, tool, json!({}), false).await?;
        let list = val
            .as_array()
            .or_else(|| val.get("conversations").and_then(Value::as_array))
            .or_else(|| val.get("items").and_then(Value::as_array))
            .cloned()
            .unwrap_or_default();
        let mut out = Vec::with_capacity(list.len());
        for item in list {
            let Some(remote_conversation_id) = first_non_empty_str(
                &item,
                &["remoteConversationId", "remote_conversation_id", "id"],
            ) else {
                continue;
            };
            let title = first_non_empty_str(&item, &["title", "name"])
                .unwrap_or_else(|| remote_conversation_id.clone());
            let updated_at_ms = item
                .get("updatedAtMs")
                .or_else(|| item.get("updated_at_ms"))
                .and_then(Value::as_i64);
            out.push(CloudRemoteConversation {
                remote_conversation_id,
                title,
                updated_at_ms,
            });
        }
        Ok(out)
    }

    async fn read_conversation(
        &self,
        ctx: &CloudConnectorContext,
        remote_conversation_id: &str,
        limit: usize,
    ) -> Result<CloudConversationRead, CloudConnectorError> {
        let val = self
            .invoke_tool(
                ctx,
                &self.contribution.execution.read_conversation_tool,
                json!({
                    "remoteConversationId": remote_conversation_id,
                    "conversationId": remote_conversation_id,
                    "limit": limit,
                }),
                false,
            )
            .await?;

        let working = val.get("working").and_then(Value::as_bool);
        let mut messages = Vec::new();
        if let Some(raw_messages) = val.get("messages").and_then(Value::as_array) {
            for item in raw_messages {
                if let Some(parsed) = parse_normalized_message(item) {
                    messages.push(parsed);
                }
            }
        }
        let mut approvals = Vec::new();
        if let Some(raw_approvals) = val.get("approvals").and_then(Value::as_array) {
            for item in raw_approvals {
                if let Some(parsed) = parse_pending_approval(item) {
                    approvals.push(parsed);
                }
            }
        }
        let title = first_non_empty_str(
            &val,
            &[
                "title",
                "conversationTitle",
                "conversation_title",
                "threadTitle",
                "thread_title",
            ],
        );
        Ok(CloudConversationRead {
            title,
            messages,
            working,
            approvals,
        })
    }

    async fn send_message(
        &self,
        ctx: &CloudConnectorContext,
        remote_conversation_id: Option<&str>,
        payload: CloudOutboundMessage,
    ) -> Result<CloudSendReceipt, CloudConnectorError> {
        let images: Vec<Value> = payload
            .images
            .iter()
            .map(|img| {
                let mut obj = serde_json::Map::new();
                obj.insert("mimeType".to_string(), Value::String(img.mime_type.clone()));
                obj.insert(
                    "dataBase64".to_string(),
                    Value::String(base64::engine::general_purpose::STANDARD.encode(&img.bytes)),
                );
                if let Some(ref name) = img.filename {
                    obj.insert("filename".to_string(), Value::String(name.clone()));
                }
                Value::Object(obj)
            })
            .collect();
        let val = self
            .invoke_tool(
                ctx,
                &self.contribution.execution.send_message_tool,
                json!({
                    "remoteConversationId": remote_conversation_id,
                    "conversationId": remote_conversation_id,
                    "text": payload.text,
                    "clientRef": payload.client_ref,
                    "images": images,
                }),
                true,
            )
            .await?;

        let resolved_conv_id = first_non_empty_str(
            &val,
            &[
                "remoteConversationId",
                "remote_conversation_id",
                "conversationId",
                "conversation_id",
            ],
        )
        .or_else(|| remote_conversation_id.map(ToString::to_string))
        .ok_or_else(|| {
            CloudConnectorError::UnknownOutcome(
                "Connector sendMessage response is missing remoteConversationId".to_string(),
            )
        })?;
        let remote_message_id = first_non_empty_str(
            &val,
            &["remoteMessageId", "remote_message_id", "messageId", "id"],
        );
        let client_ref =
            first_non_empty_str(&val, &["clientRef", "client_ref"]).or(payload.client_ref);
        Ok(CloudSendReceipt {
            remote_conversation_id: resolved_conv_id,
            remote_message_id,
            client_ref,
        })
    }

    async fn cancel_turn(
        &self,
        ctx: &CloudConnectorContext,
        remote_conversation_id: &str,
    ) -> Result<(), CloudConnectorError> {
        let Some(tool) = self
            .contribution
            .execution
            .cancel_turn_tool
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Err(CloudConnectorError::Unsupported(
                "This connector does not support canceling an in-flight turn".to_string(),
            ));
        };
        let _ = self
            .invoke_tool(
                ctx,
                tool,
                json!({
                    "remoteConversationId": remote_conversation_id,
                    "conversationId": remote_conversation_id,
                }),
                false,
            )
            .await?;
        Ok(())
    }

    async fn resolve_approval(
        &self,
        ctx: &CloudConnectorContext,
        remote_conversation_id: &str,
        remote_ask_id: &str,
        remote_ask_kind: &str,
        decision: CloudApprovalDecision,
    ) -> Result<(), CloudConnectorError> {
        let Some(tool) = self
            .contribution
            .execution
            .resolve_approval_tool
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Err(CloudConnectorError::Unsupported(
                "This connector does not support in-app approvals".to_string(),
            ));
        };
        let _ = self
            .invoke_tool(
                ctx,
                tool,
                json!({
                    "remoteConversationId": remote_conversation_id,
                    "conversationId": remote_conversation_id,
                    "remoteAskId": remote_ask_id,
                    "askId": remote_ask_id,
                    "remoteAskKind": remote_ask_kind,
                    "optionId": decision.option_id,
                }),
                false,
            )
            .await?;
        Ok(())
    }

    async fn fetch_attachment(
        &self,
        ctx: &CloudConnectorContext,
        source: &str,
        max_bytes: usize,
    ) -> Result<Vec<u8>, CloudConnectorError> {
        let cap = max_bytes.min(CLOUD_ASSISTANT_MAX_ATTACHMENT_BYTES);
        let trimmed_source = source.trim();
        let Some(tool) = self
            .contribution
            .execution
            .download_attachment_tool
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            if trimmed_source.starts_with("https://") {
                return self
                    .fetch_public_https_attachment(trimmed_source, cap)
                    .await;
            }
            return Err(CloudConnectorError::Unsupported(
                "This connector does not support attachment downloads".to_string(),
            ));
        };
        if trimmed_source.starts_with("http://") || trimmed_source.starts_with("https://") {
            let _ = validate_public_https_url(trimmed_source)
                .map_err(|err| CloudConnectorError::SsrfBlocked(err.message))?;
        }
        let val = self
            .invoke_tool(
                ctx,
                tool,
                json!({
                    "source": trimmed_source,
                    "maxBytes": cap,
                }),
                false,
            )
            .await?;
        let raw_b64 = first_non_empty_str(
            &val,
            &[
                "dataBase64",
                "data_base64",
                "base64",
                "contentBase64",
                "dataUrl",
                "data_url",
                "data",
            ],
        )
        .or_else(|| {
            val.as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
        });
        let Some(raw_b64) = raw_b64 else {
            if let Some(download_url) =
                first_non_empty_str(&val, &["downloadUrl", "download_url", "url"])
                    .filter(|u| u.starts_with("https://"))
            {
                return self.fetch_public_https_attachment(&download_url, cap).await;
            }
            return Err(CloudConnectorError::Refused(
                "Connector fetchAttachment response is missing base64 data".to_string(),
            ));
        };
        let b64_slice = if raw_b64.starts_with("data:")
            && let Some((_, payload)) = raw_b64.split_once(";base64,")
        {
            payload
        } else if raw_b64.starts_with("https://") {
            return self.fetch_public_https_attachment(&raw_b64, cap).await;
        } else {
            raw_b64.as_str()
        };
        let compact_b64: String = b64_slice
            .chars()
            .filter(|ch| !ch.is_ascii_whitespace())
            .collect();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&compact_b64)
            .map_err(|err| {
                CloudConnectorError::Refused(format!(
                    "Connector returned invalid base64 attachment data: {err}"
                ))
            })?;
        if bytes.len() > cap {
            return Err(CloudConnectorError::Refused(format!(
                "Attachment exceeds maximum allowed size ({cap} bytes)"
            )));
        }
        Ok(bytes)
    }

    async fn check_asleep(&self, ctx: &CloudConnectorContext) -> Result<bool, CloudConnectorError> {
        let Some(tool) = self
            .contribution
            .execution
            .check_asleep_tool
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Ok(false);
        };
        let val = self.invoke_tool(ctx, tool, json!({}), false).await?;
        Ok(val
            .get("asleep")
            .or_else(|| val.get("isAsleep"))
            .and_then(Value::as_bool)
            .unwrap_or(false))
    }
}

fn extract_allowed_hosts(
    manifest: &PluginManifest,
    contribution: &PluginCloudAssistantContribution,
) -> Vec<String> {
    let mut hosts: Vec<String> = manifest
        .capabilities
        .network
        .http
        .iter()
        .map(|rule| rule.host.trim().to_ascii_lowercase())
        .filter(|host| !host.is_empty())
        .collect();

    if contribution.execution.runtime == PluginCloudAssistantExecutionKind::McpServer
        && let Some(server_id) = contribution.execution.mcp_server_id.as_deref()
        && let Some(server) = manifest
            .contributes
            .mcp_servers
            .iter()
            .find(|s| s.id == server_id)
        && let Some(url_str) = server.url.as_deref()
        && let Ok(parsed) = reqwest::Url::parse(url_str)
        && let Some(host) = parsed.host_str()
    {
        hosts.push(host.to_ascii_lowercase());
    }

    hosts.sort();
    hosts.dedup();
    hosts
}

fn validate_mcp_endpoint_url(url: &str) -> Result<(), CloudConnectorError> {
    #[cfg(test)]
    {
        if let Ok(parsed) = reqwest::Url::parse(url)
            && matches!(parsed.scheme(), "http" | "https")
            && matches!(parsed.host_str(), Some("127.0.0.1" | "localhost" | "::1"))
        {
            return Ok(());
        }
    }
    let _ = validate_public_https_url(url)
        .map_err(|err| CloudConnectorError::SsrfBlocked(err.message))?;
    Ok(())
}

fn resolve_stdio_command(command: &str, install_dir: Option<&Path>) -> PathBuf {
    let candidate = Path::new(command);
    if candidate.is_absolute() {
        return candidate.to_path_buf();
    }
    if (command.contains('/') || command.contains('\\'))
        && let Some(dir) = install_dir
    {
        let joined = dir.join(candidate);
        if joined.exists() {
            return joined;
        }
    }
    PathBuf::from(command)
}

fn resolve_stdio_args(
    args: &[String],
    install_dir: Option<&Path>,
    account_dir: &Path,
) -> Result<Vec<String>, CloudConnectorError> {
    let mut out = Vec::with_capacity(args.len());
    for arg in args {
        if let Some(rel) = arg.strip_prefix("${pluginDir}/") {
            let Some(dir) = install_dir else {
                return Err(CloudConnectorError::Refused(
                    "Plugin install directory is unavailable for `${pluginDir}` argument"
                        .to_string(),
                ));
            };
            let rel_path = Path::new(rel);
            if rel_path.is_absolute()
                || rel_path.components().any(|c| {
                    matches!(
                        c,
                        Component::ParentDir | Component::RootDir | Component::Prefix(_)
                    )
                })
            {
                return Err(CloudConnectorError::Refused(format!(
                    "Unsafe `${{pluginDir}}` path in stdio MCP args: `{arg}`"
                )));
            }
            out.push(dir.join(rel_path).to_string_lossy().into_owned());
        } else if arg == "${pluginDir}" {
            let Some(dir) = install_dir else {
                return Err(CloudConnectorError::Refused(
                    "Plugin install directory is unavailable for `${pluginDir}` argument"
                        .to_string(),
                ));
            };
            out.push(dir.to_string_lossy().into_owned());
        } else if let Some(rel) = arg.strip_prefix("${accountDir}/") {
            let rel_path = Path::new(rel);
            if rel_path.is_absolute()
                || rel_path.components().any(|c| {
                    matches!(
                        c,
                        Component::ParentDir | Component::RootDir | Component::Prefix(_)
                    )
                })
            {
                return Err(CloudConnectorError::Refused(format!(
                    "Unsafe `${{accountDir}}` path in stdio MCP args: `{arg}`"
                )));
            }
            out.push(account_dir.join(rel_path).to_string_lossy().into_owned());
        } else if arg == "${accountDir}" {
            out.push(account_dir.to_string_lossy().into_owned());
        } else {
            out.push(arg.clone());
        }
    }
    Ok(out)
}

async fn read_stdio_jsonrpc_response(
    reader: &mut BufReader<ChildStdout>,
    expected_id: i64,
) -> Result<Value, CloudConnectorError> {
    let mut line = String::new();
    let mut total_bytes = 0usize;
    loop {
        line.clear();
        let n = reader.read_line(&mut line).await.map_err(|err| {
            CloudConnectorError::Unreachable(format!("Failed to read stdio MCP stdout: {err}"))
        })?;
        if n == 0 {
            return Err(CloudConnectorError::Unreachable(
                "stdio MCP connector closed stdout without responding".to_string(),
            ));
        }
        total_bytes = total_bytes.saturating_add(n);
        if total_bytes > MAX_MCP_RESPONSE_BYTES {
            return Err(CloudConnectorError::Refused(
                "stdio MCP connector output exceeded 4 MiB safety limit".to_string(),
            ));
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(trimmed)
            && val.get("id").and_then(Value::as_i64) == Some(expected_id)
        {
            return extract_jsonrpc_result(val);
        }
    }
}

async fn validate_and_resolve_public_url(raw: &str) -> Result<Url, CloudConnectorError> {
    let validated =
        validate_public_https_url(raw).map_err(|e| CloudConnectorError::SsrfBlocked(e.message))?;
    let parsed = Url::parse(&validated)
        .map_err(|e| CloudConnectorError::SsrfBlocked(format!("invalid URL: {e}")))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| CloudConnectorError::SsrfBlocked("URL missing host".to_string()))?;
    let port = parsed.port_or_known_default().unwrap_or(443);
    let addrs = lookup_host((host, port)).await.map_err(|e| {
        CloudConnectorError::Unreachable(format!("DNS lookup failed for {host}: {e}"))
    })?;
    let mut saw_any = false;
    for addr in addrs {
        saw_any = true;
        if !is_public_ip(addr.ip()) {
            return Err(CloudConnectorError::SsrfBlocked(format!(
                "blocked non-public destination IP {} for {host}",
                addr.ip()
            )));
        }
    }
    if !saw_any {
        return Err(CloudConnectorError::Unreachable(format!(
            "DNS returned no addresses for {host}"
        )));
    }
    Ok(parsed)
}

async fn read_bounded_response(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, CloudConnectorError> {
    let mut out = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|err| {
        CloudConnectorError::Unreachable(format!("Failed reading remote MCP response: {err}"))
    })? {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(CloudConnectorError::Refused(
                "Remote MCP response exceeded 4 MiB safety limit".to_string(),
            ));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

fn parse_sse_jsonrpc_frame(body: &str) -> Result<Value, CloudConnectorError> {
    let mut last_parsed = None;
    for line in body.lines() {
        let trimmed = line.trim();
        if let Some(data) = trimmed.strip_prefix("data:") {
            let payload = data.trim();
            if payload.is_empty() || payload == "[DONE]" {
                continue;
            }
            if let Ok(val) = serde_json::from_str::<Value>(payload) {
                last_parsed = Some(val);
            }
        }
    }
    last_parsed.ok_or_else(|| {
        CloudConnectorError::Unreachable(
            "Remote MCP event stream contained no JSON-RPC payload".to_string(),
        )
    })
}

fn extract_jsonrpc_result(rpc: Value) -> Result<Value, CloudConnectorError> {
    if let Some(err) = rpc.get("error") {
        let code = err.get("code").and_then(Value::as_i64).unwrap_or(-32000);
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Remote MCP tool returned an error")
            .to_string();
        if code == 401 || code == 403 || msg.to_ascii_lowercase().contains("unauthorized") {
            return Err(CloudConnectorError::SignedOut(msg));
        }
        if code == 429 || msg.to_ascii_lowercase().contains("rate limit") {
            return Err(CloudConnectorError::RateLimited(msg));
        }
        return Err(CloudConnectorError::Refused(msg));
    }
    Ok(rpc.get("result").cloned().unwrap_or(rpc))
}

fn unwrap_tool_payload(value: Value, is_send: bool) -> Result<Value, CloudConnectorError> {
    if value
        .get("isError")
        .or_else(|| value.get("is_error"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        let err_text = extract_mcp_text(&value)
            .or_else(|| first_non_empty_str(&value, &["error", "message"]))
            .unwrap_or_else(|| "Connector tool reported an error".to_string());
        return Err(classify_error_message(&err_text, is_send));
    }

    if let Some(structured) = value
        .get("structuredContent")
        .or_else(|| value.get("structured_content"))
        && !structured.is_null()
    {
        return Ok(structured.clone());
    }

    if let Some(text) = extract_mcp_text(&value) {
        if let Ok(parsed) = serde_json::from_str::<Value>(text.trim()) {
            return Ok(parsed);
        }
        return Ok(Value::String(text));
    }

    Ok(value)
}

fn extract_mcp_text(value: &Value) -> Option<String> {
    let content = value.get("content")?.as_array()?;
    let mut combined = Vec::new();
    for block in content {
        if let Some(text) = block.get("text").and_then(Value::as_str) {
            combined.push(text);
        }
    }
    if combined.is_empty() {
        None
    } else {
        Some(combined.join("\n"))
    }
}

fn classify_vibex_error(err: VibexError, is_send: bool) -> CloudConnectorError {
    let code_lower = err.code.to_ascii_lowercase();
    let msg_lower = err.message.to_ascii_lowercase();
    if code_lower.contains("advisory") {
        return CloudConnectorError::DisabledByAdvisory(err.message);
    }
    if is_send && (code_lower.contains("unknown_outcome") || msg_lower.contains("unknown_outcome"))
    {
        return CloudConnectorError::UnknownOutcome(err.message);
    }
    if code_lower.contains("auth")
        || code_lower.contains("signed_out")
        || code_lower.contains("unauthorized")
        || msg_lower.contains("401")
        || msg_lower.contains("unauthorized")
        || msg_lower.contains("signed_out")
        || msg_lower.contains("signed out")
    {
        return CloudConnectorError::SignedOut(err.message);
    }
    if code_lower.contains("rate_limit") || msg_lower.contains("429") {
        return CloudConnectorError::RateLimited(err.message);
    }
    if code_lower.contains("ssrf") {
        return CloudConnectorError::SsrfBlocked(err.message);
    }
    if code_lower.contains("not_found") {
        return CloudConnectorError::NotFound(err.message);
    }
    if err.category == ErrorCategory::Permission || err.category == ErrorCategory::Validation {
        return CloudConnectorError::Refused(err.message);
    }
    if is_send {
        CloudConnectorError::UnknownOutcome(err.message)
    } else {
        CloudConnectorError::Unreachable(err.message)
    }
}

fn classify_error_message(msg: &str, is_send: bool) -> CloudConnectorError {
    let lower = msg.to_ascii_lowercase();
    if is_send && lower.contains("unknown_outcome") {
        CloudConnectorError::UnknownOutcome(msg.to_string())
    } else if lower.contains("401")
        || lower.contains("403")
        || lower.contains("unauthorized")
        || lower.contains("signed_out")
        || lower.contains("signed out")
        || lower.contains("invalid api key")
        || lower.contains("token expired")
        || lower.contains("not signed in")
    {
        CloudConnectorError::SignedOut(msg.to_string())
    } else if lower.contains("429")
        || lower.contains("rate limit")
        || lower.contains("rate_limited")
    {
        CloudConnectorError::RateLimited(msg.to_string())
    } else if lower.contains("not found") || lower.contains("404") || lower.contains("not_found") {
        CloudConnectorError::NotFound(msg.to_string())
    } else if lower.contains("unreachable")
        || lower.contains("timeout")
        || lower.contains("timed out")
    {
        if is_send {
            CloudConnectorError::UnknownOutcome(msg.to_string())
        } else {
            CloudConnectorError::Unreachable(msg.to_string())
        }
    } else {
        CloudConnectorError::Refused(msg.to_string())
    }
}

fn first_non_empty_str(val: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(s) = val.get(*key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn parse_attachments(val: &Value) -> Vec<CloudAttachment> {
    let Some(items) = val.get("attachments").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let name = first_non_empty_str(item, &["name", "filename", "fileName", "title"])
            .unwrap_or_else(|| "attachment".to_string());
        let raw_mime = first_non_empty_str(
            item,
            &["mimeType", "mime_type", "contentType", "content_type"],
        );
        let raw_source = first_non_empty_str(
            item,
            &[
                "source",
                "url",
                "downloadUrl",
                "download_url",
                "imageUrl",
                "image_url",
                "src",
                "dataUrl",
                "data_url",
                "uri",
                "fileId",
                "file_id",
                "attachmentId",
                "attachment_id",
                "key",
                "id",
            ],
        )
        .or_else(|| {
            first_non_empty_str(item, &["dataBase64", "data_base64", "base64"]).map(|b64| {
                if b64.starts_with("data:") {
                    b64
                } else {
                    let mime = raw_mime
                        .as_deref()
                        .filter(|m| m.starts_with("image/"))
                        .or_else(|| super::infer_image_mime_from_path_or_label(&name))
                        .unwrap_or("image/png");
                    format!("data:{mime};base64,{b64}")
                }
            })
        });
        let source = raw_source.filter(|src| {
            let lower = src.to_ascii_lowercase();
            if lower.starts_with("http://") || lower.starts_with("https://") {
                validate_public_https_url(src).is_ok()
            } else if lower.starts_with("data:") {
                lower.starts_with("data:image/") && lower.contains(";base64,")
            } else {
                !lower.starts_with("file:")
            }
        });
        let mime_type = raw_mime
            .filter(|m| !m.eq_ignore_ascii_case("application/octet-stream"))
            .or_else(|| {
                source.as_deref().and_then(|s| {
                    let rest = s.strip_prefix("data:")?;
                    let meta = rest.split(';').next()?.trim();
                    meta.starts_with("image/")
                        .then(|| meta.to_ascii_lowercase())
                })
            })
            .or_else(|| super::infer_image_mime_from_path_or_label(&name).map(ToString::to_string))
            .unwrap_or_else(|| "application/octet-stream".to_string());
        out.push(CloudAttachment {
            name,
            mime_type,
            source,
        });
    }
    out
}

fn parse_subtask_status(raw: Option<&str>) -> CloudAssistantSubtaskStatus {
    match raw.unwrap_or("").trim().to_ascii_lowercase().as_str() {
        "completed" | "done" | "succeeded" => CloudAssistantSubtaskStatus::Completed,
        "failed" | "error" | "canceled" | "cancelled" => CloudAssistantSubtaskStatus::Failed,
        _ => CloudAssistantSubtaskStatus::InProgress,
    }
}

fn parse_normalized_message(item: &Value) -> Option<CloudNormalizedMessage> {
    let remote_message_id =
        first_non_empty_str(item, &["remoteMessageId", "remote_message_id", "id"])?;
    let at_ms = item
        .get("atMs")
        .or_else(|| item.get("at_ms"))
        .or_else(|| item.get("createdAtMs"))
        .and_then(Value::as_i64);
    let kind_str = first_non_empty_str(item, &["kind", "role", "type"])
        .unwrap_or_else(|| "assistant".to_string())
        .to_ascii_lowercase();

    let kind = match kind_str.as_str() {
        "user" => CloudNormalizedMessageKind::User {
            text: item
                .get("text")
                .or_else(|| item.get("content"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            attachments: parse_attachments(item),
            client_ref: first_non_empty_str(item, &["clientRef", "client_ref"]),
        },
        "thought" | "reasoning" => CloudNormalizedMessageKind::Thought {
            text: item
                .get("text")
                .or_else(|| item.get("content"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        },
        "step" => CloudNormalizedMessageKind::Step {
            title: first_non_empty_str(item, &["title", "name"])
                .unwrap_or_else(|| "Step".to_string()),
            detail: item
                .get("detail")
                .or_else(|| item.get("text"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            status: parse_subtask_status(item.get("status").and_then(Value::as_str)),
        },
        "subtask" => {
            let task = item.get("subtask").unwrap_or(item);
            let steps = task
                .get("steps")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(|step| CloudAssistantSubtaskStep {
                            at_ms: step
                                .get("atMs")
                                .or_else(|| step.get("at_ms"))
                                .and_then(Value::as_i64),
                            text: first_non_empty_str(step, &["text", "label", "title", "detail"])
                                .unwrap_or_else(|| "Step".to_string()),
                        })
                        .collect()
                })
                .unwrap_or_default();
            CloudNormalizedMessageKind::Subtask(CloudAssistantSubtask {
                title: first_non_empty_str(task, &["title", "name"])
                    .unwrap_or_else(|| "Cloud task".to_string()),
                status: parse_subtask_status(task.get("status").and_then(Value::as_str)),
                updated_at_ms: task
                    .get("updatedAtMs")
                    .or_else(|| task.get("updated_at_ms"))
                    .and_then(Value::as_i64),
                steps,
            })
        }
        "error" => CloudNormalizedMessageKind::Error {
            text: item
                .get("text")
                .or_else(|| item.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("Cloud Assistant reported an error")
                .to_string(),
        },
        _ => CloudNormalizedMessageKind::Assistant {
            text: item
                .get("text")
                .or_else(|| item.get("content"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            attachments: parse_attachments(item),
            streaming: item
                .get("streaming")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            proactive: item
                .get("proactive")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        },
    };

    Some(CloudNormalizedMessage {
        remote_message_id,
        at_ms,
        kind,
    })
}

fn parse_pending_approval(item: &Value) -> Option<CloudPendingApproval> {
    let remote_ask_id =
        first_non_empty_str(item, &["remoteAskId", "remote_ask_id", "askId", "id"])?;
    let remote_ask_kind = first_non_empty_str(item, &["remoteAskKind", "remote_ask_kind", "kind"])
        .unwrap_or_else(|| "approval".to_string());
    let title = first_non_empty_str(item, &["title", "prompt"])
        .unwrap_or_else(|| "Cloud Assistant approval requested".to_string());
    let detail = item
        .get("detail")
        .or_else(|| item.get("description"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let options = item
        .get("options")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|opt| {
                    let id = first_non_empty_str(opt, &["id", "optionId", "option_id"])?;
                    let label = first_non_empty_str(opt, &["label", "title"]);
                    let kind = match first_non_empty_str(opt, &["kind"])
                        .unwrap_or_default()
                        .to_ascii_lowercase()
                        .as_str()
                    {
                        "allow_always" => CloudAssistantApprovalOptionKind::AllowAlways,
                        "reject_once" | "deny" | "reject" => {
                            CloudAssistantApprovalOptionKind::RejectOnce
                        }
                        "reject_always" => CloudAssistantApprovalOptionKind::RejectAlways,
                        _ => CloudAssistantApprovalOptionKind::AllowOnce,
                    };
                    Some(CloudAssistantApprovalOption { id, label, kind })
                })
                .collect()
        })
        .unwrap_or_default();
    let external_url = first_non_empty_str(item, &["externalUrl", "external_url"])
        .filter(|url| validate_public_https_url(url).is_ok());
    Some(CloudPendingApproval {
        remote_ask_id,
        remote_ask_kind,
        title,
        detail,
        options,
        external_url,
    })
}

fn encode_icon_data_uri(mime: Option<&str>, bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let normalized = mime?
        .trim()
        .split(';')
        .next()
        .map(str::trim)
        .filter(|m| m.starts_with("image/"))?;
    Some(format!(
        "data:{normalized};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}
