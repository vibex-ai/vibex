//! Headless QuickJS execution bridge for enabled `nsh(js)` plugin
//! `contributes.agentTools`, `webhooks`, `schedules`, `hooks`, and `imChannels`
//! on `vibex-server`.
//!
//! Implements [`vibex_desktop_runtime::PluginAgentToolRuntime`] with:
//! - **Warm Background QuickJS Worker Pool**: keeps up to `MAX_WARM_WORKERS`
//!   booted QuickJS `Engine` instances warm across invocations (5-minute idle
//!   TTL, LRU eviction) so repeated tool/webhook/schedule calls run with zero
//!   cold-boot settle latency. Workers are keyed by `(plugin_id, version,
//!   entry, bundle_sha256, grants_fingerprint)` so any code update, hot reload,
//!   or permission change immediately evicts and replaces the VM.
//! - **Full Non-GUI `@vibex/api` v1 RPC Parity**: when attached to a live
//!   [`DesktopRuntime`] via [`NativeBackend`], headless workers expose the full
//!   non-GUI `@vibex/api` surface (`workspace.*`, `git.*`, `git.forge.summary`,
//!   `agent.*`, `bot.*`, `storage.kv.*`, `secrets.has`, `http.request`,
//!   `auth.status`, `mcp.*`, `app.*`) gated by `ManifestCapabilities ∩ UserGrants`.
//! - **`contributes.backgroundEntry` Support**: pure connector/tool plugins with
//!   zero UI views execute cleanly from `backgroundEntry` (falling back to
//!   `views[0].entry`).
//! - **SourceMap v3 Error Remapping**: QuickJS uncaught/load errors are remapped
//!   through any sidecar `<entry>.map` or inline SourceMap before returning.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nsh_core::access::Capabilities as NshCapabilities;
use nsh_core::{ApproxTextEngine, MountBatch, Size, geometry::px};
use nsh_engine::{
    AppError, BYTECODE_VERSION, Bundle, Chunk, Engine, EngineConfig, HostCall, HostChannel, Limits,
    MountSink, Policy,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;
use vibex_backend::{BackendFacade, MutationRequest, NativeBackend};
use vibex_config_switch::{
    PluginBytecodeCache, PluginConfigService, remap_plugin_error_with_sourcemap,
    validate_agent_tool_arguments,
};
use vibex_core::{
    AgentUsageStatisticsRequest, ChangeRequestListQuery, FileEntryKind, FileReadRequest,
    FileTreeRequest, FileWriteRequest, GitChangeKind, GitCommitRequest, GitDiffRequest,
    GitHistoryRequest, GitStageRequest, HelperCompletionRequest, HelperTarget, IssueListQuery,
    PLUGIN_VIRTUAL_SHIM_VERSION, PluginApiFileEntryV1, PluginApiFileReadV1, PluginApiFileWriteV1,
    PluginApiGitStatusEntryV1, PluginApiGitStatusV1, PluginApiSessionV1, PluginApiWorkspaceV1,
    PluginCallOwnMcpToolRequest, PluginId, PluginKvDeleteRequest, PluginKvGetRequest,
    PluginKvListRequest, PluginKvSetRequest, PluginLifecycleState, PluginManifest,
    PluginProxyHttpRequest, PluginSlotKind, PluginSourceKind, PluginUiBundleRequest,
    PluginUiShimProfile, SendAgentMessageRequest, UserMessageDelivery, VibexError, VibexSessionId,
    VibexUseDynamicToolFuture, VibexUseToolDefinition, WorkspaceId, is_safe_plugin_relative_path,
    plugin_virtual_shim_chunks, unix_timestamp_ms,
};
use vibex_desktop_runtime::{DesktopRuntime, PluginAgentToolRuntime};

const PLUGIN_SANDBOX_MEMORY_BYTES: usize = 64 * 1024 * 1024;
const PLUGIN_SANDBOX_STACK_BYTES: usize = 2 * 1024 * 1024;
const PLUGIN_SANDBOX_LOAD_BUDGET: Duration = Duration::from_millis(2_000);
const PLUGIN_SANDBOX_CALL_BUDGET: Duration = Duration::from_millis(250);
const PLUGIN_SANDBOX_MAX_NODES: usize = 4_000;
const PLUGIN_SANDBOX_MAX_OP_VALUES: usize = 32_768;
const PLUGIN_SANDBOX_MAX_CANVAS_OPS: usize = 16_384;
const AGENT_TOOL_CALL_TIMEOUT: Duration = Duration::from_secs(20);
const HEADLESS_BOOT_SETTLE_MS: u64 = 180;
const PLUGIN_WORKSPACE_FILE_MAX_BYTES: usize = 2 * 1024 * 1024;
const AGENT_SEND_MIN_INTERVAL: Duration = Duration::from_secs(1);
const AGENT_SEND_MAX_CHARS: usize = 8_000;
const MAX_WARM_WORKERS: usize = 8;
const WARM_WORKER_IDLE_TTL: Duration = Duration::from_secs(300);
const PENDING_CALL_PRUNE_THRESHOLD: usize = 64;

const HEADLESS_HOST_METHODS: &[&str] = &[
    // Host environment & capability negotiation
    "vibex.app.capabilities",
    "vibex.app.locale",
    "vibex.app.settings",
    // Workspace (non-GUI)
    "vibex.workspace.listWorkspaces",
    "vibex.workspace.activeWorkspace",
    "vibex.workspace.listFiles",
    "vibex.workspace.readFile",
    "vibex.workspace.writeFile",
    // Git & Forge
    "vibex.git.status",
    "vibex.git.diff",
    "vibex.git.branches",
    "vibex.git.log",
    "vibex.git.stage",
    "vibex.git.commit",
    "vibex.git.forge.summary",
    // Agent & Bot (non-GUI)
    "vibex.agent.activeSession",
    "vibex.agent.usageSnapshot",
    "vibex.agent.helperAi.complete",
    "vibex.agent.sendMessage",
    "vibex.agent.postCard",
    "vibex.agent.tools.respond",
    "vibex.bot.activeSession",
    "vibex.bot.usageSnapshot",
    "vibex.bot.helperAi.complete",
    "vibex.bot.sendMessage",
    "vibex.bot.postCard",
    // Storage, Secrets, Host-Signed HTTP, OAuth & MCP
    "vibex.storage.kv.get",
    "vibex.storage.kv.set",
    "vibex.storage.kv.delete",
    "vibex.storage.kv.list",
    "vibex.secrets.has",
    "vibex.http.request",
    "vibex.auth.status",
    "vibex.mcp.status",
    "vibex.mcp.listOwnTools",
    "vibex.mcp.callOwnTool",
];

static TOOL_CALL_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_call_id() -> String {
    let seq = TOOL_CALL_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("srv_ptool_{}_{}", unix_timestamp_ms(), seq)
}

fn sandbox_limits() -> Limits {
    Limits {
        memory_bytes: PLUGIN_SANDBOX_MEMORY_BYTES,
        stack_bytes: PLUGIN_SANDBOX_STACK_BYTES,
        load_budget: PLUGIN_SANDBOX_LOAD_BUDGET,
        call_budget: PLUGIN_SANDBOX_CALL_BUDGET,
        max_op_values: PLUGIN_SANDBOX_MAX_OP_VALUES,
        max_canvas_ops: PLUGIN_SANDBOX_MAX_CANVAS_OPS,
        max_nodes: PLUGIN_SANDBOX_MAX_NODES,
    }
}

fn host_channel_is_detached(channel: &HostChannel) -> bool {
    let debug = format!("{channel:?}");
    let Some(body) = debug.strip_suffix(" }").or_else(|| debug.strip_suffix('}')) else {
        return false;
    };
    let without_digits = body.trim_end_matches(|c: char| c.is_ascii_digit());
    without_digits.len() < body.len() && without_digits.ends_with(", attached: false, pending: ")
}

struct HeadlessPluginGrants {
    granted_keys: BTreeSet<String>,
    allowed_host_rpcs: BTreeSet<String>,
}

impl HeadlessPluginGrants {
    fn compute(
        manifest: &PluginManifest,
        user_grants: &BTreeMap<String, bool>,
        has_backend: bool,
    ) -> Self {
        let mut granted_keys = BTreeSet::new();
        for key in manifest.capabilities.canonical_keys() {
            if user_grants.get(&key).copied().unwrap_or(false) {
                granted_keys.insert(key);
            }
        }
        let has_key = |k: &str| granted_keys.contains(k);
        let mut allowed_host_rpcs = BTreeSet::new();
        allowed_host_rpcs.insert("vibex.app.capabilities".to_owned());
        allowed_host_rpcs.insert("vibex.app.locale".to_owned());
        allowed_host_rpcs.insert("vibex.app.settings".to_owned());
        if !manifest.contributes.agent_tools.is_empty() {
            allowed_host_rpcs.insert("vibex.agent.tools.respond".to_owned());
        }
        if has_backend {
            if has_key("workspace.read") {
                for method in [
                    "vibex.workspace.listWorkspaces",
                    "vibex.workspace.activeWorkspace",
                    "vibex.workspace.listFiles",
                    "vibex.workspace.readFile",
                ] {
                    allowed_host_rpcs.insert(method.to_owned());
                }
            }
            if has_key("workspace.write") {
                allowed_host_rpcs.insert("vibex.workspace.writeFile".to_owned());
            }
            if has_key("git.read") {
                for method in [
                    "vibex.git.status",
                    "vibex.git.diff",
                    "vibex.git.branches",
                    "vibex.git.log",
                ] {
                    allowed_host_rpcs.insert(method.to_owned());
                }
            }
            if has_key("git.write") {
                allowed_host_rpcs.insert("vibex.git.stage".to_owned());
                allowed_host_rpcs.insert("vibex.git.commit".to_owned());
            }
            if has_key("forge.read") {
                allowed_host_rpcs.insert("vibex.git.forge.summary".to_owned());
            }
            if has_key("agent.read") {
                for method in [
                    "vibex.agent.activeSession",
                    "vibex.agent.usageSnapshot",
                    "vibex.bot.activeSession",
                    "vibex.bot.usageSnapshot",
                ] {
                    allowed_host_rpcs.insert(method.to_owned());
                }
            }
            if has_key("agent.send") {
                for method in [
                    "vibex.agent.sendMessage",
                    "vibex.agent.postCard",
                    "vibex.bot.sendMessage",
                    "vibex.bot.postCard",
                ] {
                    allowed_host_rpcs.insert(method.to_owned());
                }
            }
            if has_key("agent.helper_ai") {
                allowed_host_rpcs.insert("vibex.agent.helperAi.complete".to_owned());
                allowed_host_rpcs.insert("vibex.bot.helperAi.complete".to_owned());
            }
        }
        if has_key("storage") {
            for method in [
                "vibex.storage.kv.get",
                "vibex.storage.kv.set",
                "vibex.storage.kv.delete",
                "vibex.storage.kv.list",
            ] {
                allowed_host_rpcs.insert(method.to_owned());
            }
        }
        let declares_settings = manifest.contributes.settings_schema.is_some();
        if declares_settings || has_key("storage") {
            allowed_host_rpcs.insert("vibex.secrets.has".to_owned());
        }
        if manifest.contributes.oauth.is_some() || declares_settings {
            allowed_host_rpcs.insert("vibex.auth.status".to_owned());
        }
        if !manifest.contributes.mcp_servers.is_empty() {
            allowed_host_rpcs.insert("vibex.mcp.status".to_owned());
            allowed_host_rpcs.insert("vibex.mcp.listOwnTools".to_owned());
            allowed_host_rpcs.insert("vibex.mcp.callOwnTool".to_owned());
        }
        let has_network_grant = granted_keys.iter().any(|k| {
            k.starts_with("network.host:")
                || k.starts_with("network.http:")
                || k.starts_with("network.private_host:")
        });
        if has_network_grant {
            allowed_host_rpcs.insert("vibex.http.request".to_owned());
        }
        Self {
            granted_keys,
            allowed_host_rpcs,
        }
    }

    fn has_rpc(&self, method: &str) -> bool {
        self.allowed_host_rpcs.contains(method)
    }

    fn fingerprint(&self) -> String {
        let mut hasher = Sha256::new();
        for key in &self.granted_keys {
            hasher.update(key.as_bytes());
            hasher.update(b"\n");
        }
        hasher.update(b"--\n");
        for rpc in &self.allowed_host_rpcs {
            hasher.update(rpc.as_bytes());
            hasher.update(b"\n");
        }
        format!("{:x}", hasher.finalize())
    }

    fn to_nsh_capabilities(&self) -> Result<NshCapabilities, VibexError> {
        let host_list: Vec<Value> = self
            .allowed_host_rpcs
            .iter()
            .map(|m| Value::String(m.clone()))
            .collect();
        let json_str = json!({ "host": host_list }).to_string();
        nsh_engine::parse_capabilities(&json_str).map_err(|err| {
            VibexError::validation(
                "plugin_capabilities_invalid",
                format!("failed to compile headless plugin capabilities: {err}"),
            )
        })
    }
}

#[derive(Default)]
struct PendingHeadlessToolCalls {
    waiters: Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>,
}

impl PendingHeadlessToolCalls {
    fn register(&self, call_id: String) -> oneshot::Receiver<Result<Value, String>> {
        let (tx, rx) = oneshot::channel();
        let mut guard = self.waiters.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() >= PENDING_CALL_PRUNE_THRESHOLD {
            guard.retain(|_, sender| !sender.is_closed());
        }
        guard.insert(call_id, tx);
        rx
    }

    fn resolve(&self, call_id: &str, outcome: Result<Value, String>) -> bool {
        let tx = self
            .waiters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(call_id);
        if let Some(sender) = tx {
            let _ = sender.send(outcome);
            true
        } else {
            false
        }
    }

    fn remove(&self, call_id: &str) {
        self.waiters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(call_id);
    }
}

struct PendingCallGuard {
    pending: Arc<PendingHeadlessToolCalls>,
    call_id: String,
    armed: bool,
}

impl PendingCallGuard {
    fn new(pending: Arc<PendingHeadlessToolCalls>, call_id: String) -> Self {
        Self {
            pending,
            call_id,
            armed: true,
        }
    }

    fn defuse(&mut self) {
        self.armed = false;
    }
}

impl Drop for PendingCallGuard {
    fn drop(&mut self) {
        if self.armed {
            self.armed = false;
            self.pending.remove(&self.call_id);
        }
    }
}

struct HeadlessRpcContext {
    plugin_id: PluginId,
    manifest: PluginManifest,
    grants: HeadlessPluginGrants,
    home_dir: PathBuf,
    db_path: PathBuf,
    backend: Option<Arc<BackendFacade>>,
    tokio_handle: tokio::runtime::Handle,
    pending_calls: Arc<PendingHeadlessToolCalls>,
    agent_last_send: Mutex<Option<Instant>>,
}

impl HeadlessRpcContext {
    fn service(&self) -> PluginConfigService {
        PluginConfigService::new(&self.home_dir, &self.db_path)
    }

    fn check_agent_send_rate_limit(&self) -> Result<(), String> {
        let mut guard = self
            .agent_last_send
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if let Some(prev) = *guard
            && now.duration_since(prev) < AGENT_SEND_MIN_INTERVAL
        {
            return Err(
                "permission/plugin_agent_rate_limited: agent session writes are capped at 1/sec"
                    .to_owned(),
            );
        }
        *guard = Some(now);
        Ok(())
    }
}

fn parse_workspace_id(data: &Value) -> Option<WorkspaceId> {
    data.get("workspaceId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|raw| WorkspaceId::parse(raw).ok())
}

async fn resolve_headless_workspace_id(
    backend: &BackendFacade,
    override_id: Option<WorkspaceId>,
) -> Result<WorkspaceId, String> {
    if let Some(id) = override_id {
        return Ok(id);
    }
    let items = backend
        .workspace()
        .list_workspaces()
        .await
        .map_err(|e| format!("{}: {}", e.code, e.message))?;
    items
        .into_iter()
        .next()
        .map(|item| item.workspace.id)
        .ok_or_else(|| "validation/workspace_missing: no workspace is open on host".to_owned())
}

fn spawn_backend_rpc<F, Fut>(ctx: &Arc<HeadlessRpcContext>, call: HostCall, op: F)
where
    F: FnOnce(Arc<BackendFacade>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<Value, String>> + Send + 'static,
{
    let Some(backend) = ctx.backend.clone() else {
        call.reject(
            "capability/headless_backend_unavailable: host runtime backend is not attached",
        );
        return;
    };
    ctx.tokio_handle.spawn(async move {
        match op(backend).await {
            Ok(val) => call.resolve(val),
            Err(err) => call.reject(err),
        }
    });
}

fn dispatch_headless_rpc(ctx: &Arc<HeadlessRpcContext>, method: &'static str, call: HostCall) {
    if !ctx.grants.has_rpc(method) {
        call.reject(format!(
            "permission/plugin_capability_denied: plugin `{}` is not granted `{method}`",
            ctx.plugin_id
        ));
        return;
    }

    match method {
        // -------------------------------------------------------------------
        // vibex.app.*
        // -------------------------------------------------------------------
        "vibex.app.capabilities" => {
            let caps = vibex_core::PluginApiCapabilitiesV1::server_headless(
                env!("CARGO_PKG_VERSION"),
                ctx.grants.allowed_host_rpcs.iter().cloned().collect(),
                ctx.grants.granted_keys.iter().cloned().collect(),
            );
            match serde_json::to_value(caps) {
                Ok(val) => call.resolve(val),
                Err(err) => call.reject(format!("internal/serialize_failed: {err}")),
            }
        }
        "vibex.app.locale" => {
            call.resolve(json!({ "locale": "en", "bcp47": "en-US" }));
        }
        "vibex.app.settings" => {
            let mut merged = Map::new();
            if let Some(props) = ctx
                .manifest
                .contributes
                .settings_schema
                .as_ref()
                .and_then(|s| s.get("properties"))
                .and_then(Value::as_object)
            {
                for (key, prop) in props {
                    let is_secret = prop.get("format").and_then(Value::as_str) == Some("secret");
                    if !is_secret && let Some(default_val) = prop.get("default") {
                        merged.insert(key.clone(), default_val.clone());
                    }
                }
            }
            let ctx_clone = Arc::clone(ctx);
            ctx.tokio_handle.spawn_blocking(move || {
                let svc = ctx_clone.service();
                match svc.get_plugin_detail(&ctx_clone.plugin_id) {
                    Ok(detail) => {
                        for entry in detail.settings {
                            merged.insert(entry.setting_key, entry.value);
                        }
                        call.resolve(json!({ "values": merged }));
                    }
                    Err(err) => call.reject(format!("{}: {}", err.code, err.message)),
                }
            });
        }

        // -------------------------------------------------------------------
        // vibex.workspace.* (non-GUI parity)
        // -------------------------------------------------------------------
        "vibex.workspace.listWorkspaces" => {
            spawn_backend_rpc(ctx, call, |backend| async move {
                let items = backend
                    .workspace()
                    .list_workspaces()
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                let v1: Vec<PluginApiWorkspaceV1> = items
                    .into_iter()
                    .map(|item| PluginApiWorkspaceV1 {
                        workspace_id: item.workspace.id.as_str().to_owned(),
                        project_name: item.project.name,
                        root_path: item.workspace.root_path,
                        branch: item.git_branch,
                    })
                    .collect();
                serde_json::to_value(v1).map_err(|e| e.to_string())
            });
        }
        "vibex.workspace.activeWorkspace" => {
            spawn_backend_rpc(ctx, call, |backend| async move {
                let items = backend
                    .workspace()
                    .list_workspaces()
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                match items.into_iter().next() {
                    Some(item) => {
                        let v1 = PluginApiWorkspaceV1 {
                            workspace_id: item.workspace.id.as_str().to_owned(),
                            project_name: item.project.name,
                            root_path: item.workspace.root_path,
                            branch: item.git_branch,
                        };
                        serde_json::to_value(v1).map_err(|e| e.to_string())
                    }
                    None => Ok(Value::Null),
                }
            });
        }
        "vibex.workspace.listFiles" => {
            let requested_path = call
                .data()
                .get("path")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if let Some(rel) = requested_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && !is_safe_plugin_relative_path(rel)
            {
                call.reject("permission/plugin_capability_denied: unsafe workspace relative path");
                return;
            }
            let ws_override = parse_workspace_id(call.data());
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let workspace_id = resolve_headless_workspace_id(&backend, ws_override).await?;
                let entries = backend
                    .file()
                    .file_tree(FileTreeRequest {
                        workspace_id,
                        path: requested_path,
                        max_depth: Some(3),
                        include_hidden: false,
                    })
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                let v1: Vec<PluginApiFileEntryV1> = entries
                    .into_iter()
                    .map(|entry| PluginApiFileEntryV1 {
                        name: entry.name,
                        path: entry.path,
                        kind: match entry.kind {
                            FileEntryKind::Directory => "directory".to_owned(),
                            _ => "file".to_owned(),
                        },
                        size_bytes: entry.size_bytes,
                    })
                    .collect();
                serde_json::to_value(v1).map_err(|e| e.to_string())
            });
        }
        "vibex.workspace.readFile" => {
            let Some(rel_path) = call
                .data()
                .get("path")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                call.reject("validation/missing_path: `path` string is required");
                return;
            };
            if !is_safe_plugin_relative_path(&rel_path) {
                call.reject("permission/plugin_capability_denied: unsafe workspace relative path");
                return;
            }
            let ws_override = parse_workspace_id(call.data());
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let workspace_id = resolve_headless_workspace_id(&backend, ws_override).await?;
                let res = backend
                    .file()
                    .read_file(FileReadRequest {
                        workspace_id,
                        path: rel_path,
                        max_bytes: Some(PLUGIN_WORKSPACE_FILE_MAX_BYTES as u64),
                        encoding_override: None,
                    })
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                let v1 = PluginApiFileReadV1 {
                    path: res.path,
                    content: res.content.unwrap_or_default(),
                    revision: (!res.content_revision.is_empty()).then_some(res.content_revision),
                    truncated: res.truncated,
                };
                serde_json::to_value(v1).map_err(|e| e.to_string())
            });
        }
        "vibex.workspace.writeFile" => {
            let Some(rel_path) = call
                .data()
                .get("path")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                call.reject("validation/missing_path: `path` string is required");
                return;
            };
            if !is_safe_plugin_relative_path(&rel_path) {
                call.reject("permission/plugin_capability_denied: unsafe workspace relative path");
                return;
            }
            let Some(content) = call
                .data()
                .get("content")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                call.reject("validation/missing_content: `content` string is required");
                return;
            };
            if content.len() > PLUGIN_WORKSPACE_FILE_MAX_BYTES {
                call.reject(format!(
                    "validation/file_too_large: writeFile exceeds {PLUGIN_WORKSPACE_FILE_MAX_BYTES} bytes"
                ));
                return;
            }
            let ws_override = parse_workspace_id(call.data());
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let workspace_id = resolve_headless_workspace_id(&backend, ws_override).await?;
                let res = backend
                    .file()
                    .write_file(MutationRequest::new(FileWriteRequest {
                        workspace_id,
                        path: rel_path,
                        content,
                        create_if_missing: true,
                        expected_revision: None,
                        encoding: None,
                        line_ending: None,
                    }))
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                let v1 = PluginApiFileWriteV1 {
                    ok: true,
                    path: res.path,
                    revision: (!res.content_revision.is_empty()).then_some(res.content_revision),
                };
                serde_json::to_value(v1).map_err(|e| e.to_string())
            });
        }

        // -------------------------------------------------------------------
        // vibex.git.* & vibex.git.forge.summary
        // -------------------------------------------------------------------
        "vibex.git.status" => {
            let ws_override = parse_workspace_id(call.data());
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let workspace_id = resolve_headless_workspace_id(&backend, ws_override).await?;
                let res = backend
                    .git()
                    .git_status(workspace_id)
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                let v1 = PluginApiGitStatusV1 {
                    branch: res.branch,
                    clean: !res.dirty,
                    ahead: 0,
                    behind: 0,
                    entries: res
                        .changes
                        .into_iter()
                        .map(|ch| PluginApiGitStatusEntryV1 {
                            path: ch.path,
                            status: match ch.kind {
                                GitChangeKind::Added => "added",
                                GitChangeKind::Modified => "modified",
                                GitChangeKind::Deleted => "deleted",
                                GitChangeKind::Renamed => "renamed",
                                GitChangeKind::Copied => "copied",
                                GitChangeKind::TypeChanged => "type_changed",
                                GitChangeKind::Untracked => "untracked",
                                GitChangeKind::Unmerged => "unmerged",
                                GitChangeKind::Unknown => "unknown",
                            }
                            .to_owned(),
                            staged: ch.staged,
                            unstaged: ch.unstaged,
                        })
                        .collect(),
                };
                serde_json::to_value(v1).map_err(|e| e.to_string())
            });
        }
        "vibex.git.diff" => {
            let ws_override = parse_workspace_id(call.data());
            let path = call
                .data()
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let staged = call
                .data()
                .get("staged")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let workspace_id = resolve_headless_workspace_id(&backend, ws_override).await?;
                let res = backend
                    .git()
                    .git_diff(GitDiffRequest {
                        workspace_id,
                        path,
                        staged,
                    })
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            });
        }
        "vibex.git.branches" => {
            let ws_override = parse_workspace_id(call.data());
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let workspace_id = resolve_headless_workspace_id(&backend, ws_override).await?;
                let res = backend
                    .git()
                    .git_branch_list(workspace_id)
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            });
        }
        "vibex.git.log" => {
            let ws_override = parse_workspace_id(call.data());
            let limit = call
                .data()
                .get("limit")
                .and_then(Value::as_u64)
                .map(|v| (v as u32).clamp(1, 100))
                .unwrap_or(25);
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let workspace_id = resolve_headless_workspace_id(&backend, ws_override).await?;
                let res = backend
                    .git()
                    .git_history(GitHistoryRequest {
                        workspace_id,
                        limit: Some(limit),
                        before_commit: None,
                        ref_name: None,
                        all_branches: false,
                        skip: None,
                        author: None,
                        query: None,
                        authored_after_ms: None,
                        authored_before_ms: None,
                    })
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            });
        }
        "vibex.git.stage" => {
            let ws_override = parse_workspace_id(call.data());
            let paths: Vec<String> = call
                .data()
                .get("paths")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if paths.is_empty() || paths.iter().any(|p| !is_safe_plugin_relative_path(p)) {
                call.reject("validation/invalid_paths: safe relative `paths` array is required");
                return;
            }
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let workspace_id = resolve_headless_workspace_id(&backend, ws_override).await?;
                let res = backend
                    .git()
                    .stage(MutationRequest::new(GitStageRequest {
                        workspace_id,
                        paths,
                    }))
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            });
        }
        "vibex.git.commit" => {
            let ws_override = parse_workspace_id(call.data());
            let Some(message) = call
                .data()
                .get("message")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(str::to_owned)
            else {
                call.reject("validation/missing_message: non-empty commit `message` is required");
                return;
            };
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let workspace_id = resolve_headless_workspace_id(&backend, ws_override).await?;
                let res = backend
                    .git()
                    .commit(MutationRequest::new(GitCommitRequest {
                        workspace_id,
                        message,
                        paths: Vec::new(),
                        amend: false,
                        push_after: false,
                    }))
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            });
        }
        "vibex.git.forge.summary" => {
            let ws_override = parse_workspace_id(call.data());
            let branch_override = call
                .data()
                .get("branch")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let limit = call
                .data()
                .get("limit")
                .and_then(Value::as_u64)
                .map(|v| (v as u32).clamp(1, 25))
                .unwrap_or(10);
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let workspace_id = resolve_headless_workspace_id(&backend, ws_override).await?;
                let (readiness, capabilities, repo) = backend
                    .forge()
                    .probe_readiness(workspace_id.clone())
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                let branch_status = backend
                    .forge()
                    .get_branch_status(workspace_id.clone(), branch_override)
                    .await
                    .ok();
                let open_change_requests = backend
                    .forge()
                    .list_change_requests(ChangeRequestListQuery {
                        workspace_id: Some(workspace_id.clone()),
                        repo: repo.clone(),
                        state: Some("open".to_owned()),
                        author: None,
                        review_requested: false,
                        search: None,
                        limit,
                        cursor: None,
                    })
                    .await
                    .ok()
                    .map(|p| p.items)
                    .unwrap_or_default();
                let open_issues = backend
                    .forge()
                    .list_issues(IssueListQuery {
                        workspace_id: Some(workspace_id),
                        repo: repo.clone(),
                        state: Some("open".to_owned()),
                        author: None,
                        assignee: None,
                        label: None,
                        search: None,
                        limit,
                        cursor: None,
                    })
                    .await
                    .ok()
                    .map(|p| p.items)
                    .unwrap_or_default();
                Ok(json!({
                    "readiness": readiness,
                    "capabilities": capabilities,
                    "repo": repo,
                    "branchStatus": branch_status,
                    "openChangeRequests": open_change_requests,
                    "openIssues": open_issues,
                }))
            });
        }

        // -------------------------------------------------------------------
        // vibex.agent.* & vibex.bot.* (non-GUI parity)
        // -------------------------------------------------------------------
        "vibex.agent.activeSession" | "vibex.bot.activeSession" => {
            spawn_backend_rpc(ctx, call, |backend| async move {
                let mut sessions = backend
                    .agent()
                    .list_sessions(false)
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                sessions.sort_by_key(|s| std::cmp::Reverse(s.updated_at_ms));
                match sessions.into_iter().next() {
                    Some(s) => {
                        let v1 = PluginApiSessionV1 {
                            session_id: s.id.as_str().to_owned(),
                            mode: "agent".to_owned(),
                            title: s.title,
                            workspace_id: Some(s.workspace_id.as_str().to_owned()),
                        };
                        serde_json::to_value(v1).map_err(|e| e.to_string())
                    }
                    None => Ok(Value::Null),
                }
            });
        }
        "vibex.agent.usageSnapshot" | "vibex.bot.usageSnapshot" => {
            spawn_backend_rpc(ctx, call, |backend| async move {
                let res = backend
                    .agent()
                    .usage_statistics(AgentUsageStatisticsRequest::default())
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            });
        }
        "vibex.agent.helperAi.complete" | "vibex.bot.helperAi.complete" => {
            let system = call
                .data()
                .get("system")
                .and_then(Value::as_str)
                .unwrap_or("You are a concise helper assistant invoked by a Vibex plugin.")
                .to_owned();
            let Some(prompt) = call
                .data()
                .get("prompt")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
            else {
                call.reject("validation/missing_prompt: non-empty `prompt` string is required");
                return;
            };
            let max_tokens = call
                .data()
                .get("maxTokens")
                .and_then(Value::as_u64)
                .map(|v| (v as u32).clamp(16, 4096))
                .unwrap_or(512);
            let model = call
                .data()
                .get("model")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| "default".to_owned());
            let request = HelperCompletionRequest {
                target: HelperTarget::Gateway { model },
                system,
                user: prompt,
                max_tokens,
                temperature: Some(0.2),
                timeout: Duration::from_secs(15),
            };
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let res = backend
                    .management()
                    .helper_complete(request)
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            });
        }
        "vibex.agent.sendMessage" | "vibex.bot.sendMessage" => {
            if let Err(err) = ctx.check_agent_send_rate_limit() {
                call.reject(err);
                return;
            }
            let Some(text) = call
                .data()
                .get("text")
                .or_else(|| call.data().get("message"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(AGENT_SEND_MAX_CHARS).collect::<String>())
            else {
                call.reject("validation/missing_text: non-empty `text` string is required");
                return;
            };
            let explicit_session_id = call
                .data()
                .get("sessionId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let plugin_name = ctx.manifest.name.clone();
            spawn_backend_rpc(ctx, call, move |backend| async move {
                let session_id = match explicit_session_id {
                    Some(raw) => VibexSessionId::parse(raw)
                        .map_err(|e| format!("validation/invalid_session_id: {e}"))?,
                    None => {
                        let mut sessions = backend
                            .agent()
                            .list_sessions(false)
                            .await
                            .map_err(|e| format!("{}: {}", e.code, e.message))?;
                        sessions.sort_by_key(|s| std::cmp::Reverse(s.updated_at_ms));
                        sessions.into_iter().next().map(|s| s.id).ok_or_else(|| {
                            "validation/session_missing: no active Agent session exists on host"
                                .to_owned()
                        })?
                    }
                };
                let selection = backend
                    .agent()
                    .runtime_selection(session_id.clone())
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                let attributed_text = format!("[Plugin: {plugin_name}]\n\n{}", text.trim());
                let req = SendAgentMessageRequest {
                    session_id,
                    message_idempotency_key: format!("plugin_srv_{}", next_call_id()),
                    desired_runtime: selection.desired,
                    text: attributed_text,
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    reasoning_effort: None,
                    correlation_id: None,
                    delivery: UserMessageDelivery::Prompt,
                    prompt_context: None,
                    provenance: vibex_core::MessageProvenance::human_input(),
                };
                backend
                    .agent()
                    .send_message(MutationRequest::new(req))
                    .await
                    .map_err(|e| format!("{}: {}", e.code, e.message))?;
                Ok(json!({ "ok": true }))
            });
        }
        "vibex.agent.postCard" | "vibex.bot.postCard" => {
            if let Err(err) = ctx.check_agent_send_rate_limit() {
                call.reject(err);
                return;
            }
            let title = call
                .data()
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or(&ctx.manifest.name)
                .chars()
                .take(120)
                .collect::<String>();
            let Some(markdown) = call
                .data()
                .get("markdown")
                .or_else(|| call.data().get("body"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(AGENT_SEND_MAX_CHARS).collect::<String>())
            else {
                call.reject("validation/missing_markdown: non-empty `markdown` string is required");
                return;
            };
            let tone = call
                .data()
                .get("tone")
                .and_then(Value::as_str)
                .unwrap_or("info");
            eprintln!(
                "plugin_card plugin={} title={:?} tone={} bytes={}",
                ctx.plugin_id,
                title,
                tone,
                markdown.len()
            );
            call.resolve(json!({ "ok": true }));
        }

        // -------------------------------------------------------------------
        // vibex.secrets.*, vibex.storage.kv.*, vibex.http.*, vibex.auth.*, vibex.mcp.*
        // -------------------------------------------------------------------
        "vibex.secrets.has" => {
            let Some(setting_key) = call
                .data()
                .get("key")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                call.reject("validation/missing_key: `key` string is required");
                return;
            };
            let ctx_clone = Arc::clone(ctx);
            ctx.tokio_handle.spawn_blocking(move || {
                let svc = ctx_clone.service();
                match svc.get_plugin_detail(&ctx_clone.plugin_id) {
                    Ok(detail) => {
                        let configured = detail
                            .secrets
                            .iter()
                            .any(|s| s.setting_key == setting_key && s.setup_state == "configured");
                        call.resolve(json!({ "configured": configured }));
                    }
                    Err(err) => call.reject(format!("{}: {}", err.code, err.message)),
                }
            });
        }
        "vibex.storage.kv.get" => {
            let Some(key) = call
                .data()
                .get("key")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                call.reject("validation/missing_key: `key` string is required");
                return;
            };
            let ctx_clone = Arc::clone(ctx);
            ctx.tokio_handle.spawn_blocking(move || {
                let svc = ctx_clone.service();
                match svc.plugin_kv_get(PluginKvGetRequest {
                    plugin_id: ctx_clone.plugin_id.clone(),
                    key,
                }) {
                    Ok(val) => call.resolve(val),
                    Err(err) => call.reject(format!("{}: {}", err.code, err.message)),
                }
            });
        }
        "vibex.storage.kv.set" => {
            let Some(key) = call
                .data()
                .get("key")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                call.reject("validation/missing_key: `key` string is required");
                return;
            };
            let value = call.data().get("value").cloned().unwrap_or(Value::Null);
            let ctx_clone = Arc::clone(ctx);
            ctx.tokio_handle.spawn_blocking(move || {
                let svc = ctx_clone.service();
                match svc.plugin_kv_set(PluginKvSetRequest {
                    plugin_id: ctx_clone.plugin_id.clone(),
                    key,
                    value,
                }) {
                    Ok(()) => call.resolve(json!({ "ok": true })),
                    Err(err) => call.reject(format!("{}: {}", err.code, err.message)),
                }
            });
        }
        "vibex.storage.kv.delete" => {
            let Some(key) = call
                .data()
                .get("key")
                .and_then(Value::as_str)
                .map(str::to_owned)
            else {
                call.reject("validation/missing_key: `key` string is required");
                return;
            };
            let ctx_clone = Arc::clone(ctx);
            ctx.tokio_handle.spawn_blocking(move || {
                let svc = ctx_clone.service();
                match svc.plugin_kv_delete(PluginKvDeleteRequest {
                    plugin_id: ctx_clone.plugin_id.clone(),
                    key,
                }) {
                    Ok(deleted) => call.resolve(json!({ "deleted": deleted })),
                    Err(err) => call.reject(format!("{}: {}", err.code, err.message)),
                }
            });
        }
        "vibex.storage.kv.list" => {
            let prefix = call
                .data()
                .get("prefix")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let ctx_clone = Arc::clone(ctx);
            ctx.tokio_handle.spawn_blocking(move || {
                let svc = ctx_clone.service();
                match svc.plugin_kv_list(PluginKvListRequest {
                    plugin_id: ctx_clone.plugin_id.clone(),
                    prefix,
                }) {
                    Ok(res) => call.resolve(json!({ "keys": res.keys })),
                    Err(err) => call.reject(format!("{}: {}", err.code, err.message)),
                }
            });
        }
        "vibex.http.request" => {
            let Some(url) = call
                .data()
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
            else {
                call.reject("validation/missing_url: `url` string is required");
                return;
            };
            let method_str = call
                .data()
                .get("method")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let mut headers = BTreeMap::new();
            if let Some(obj) = call.data().get("headers").and_then(Value::as_object) {
                for (k, v) in obj {
                    if let Some(s) = v.as_str() {
                        headers.insert(k.clone(), s.to_owned());
                    }
                }
            }
            let body = call.data().get("body").cloned();
            let timeout_ms = call.data().get("timeoutMs").and_then(Value::as_u64);
            let req = PluginProxyHttpRequest {
                plugin_id: ctx.plugin_id.clone(),
                url,
                method: method_str,
                headers,
                body,
                timeout_ms,
            };
            let ctx_clone = Arc::clone(ctx);
            ctx.tokio_handle.spawn_blocking(move || {
                let svc = ctx_clone.service();
                match svc.proxy_plugin_http_request(req) {
                    Ok(resp) => match serde_json::to_value(resp) {
                        Ok(val) => call.resolve(val),
                        Err(err) => call.reject(format!("network/serialize_failed: {err}")),
                    },
                    Err(err) => call.reject(format!("{}: {}", err.code, err.message)),
                }
            });
        }
        "vibex.auth.status" => {
            let ctx_clone = Arc::clone(ctx);
            ctx.tokio_handle.spawn_blocking(move || {
                let svc = ctx_clone.service();
                match svc.plugin_oauth_status(&ctx_clone.plugin_id) {
                    Ok(status) => match serde_json::to_value(status) {
                        Ok(val) => call.resolve(val),
                        Err(err) => call.reject(format!("auth/serialize_failed: {err}")),
                    },
                    Err(err) => call.reject(format!("{}: {}", err.code, err.message)),
                }
            });
        }
        "vibex.mcp.status" => {
            let servers: Vec<Value> = ctx
                .manifest
                .contributes
                .mcp_servers
                .iter()
                .map(|s| {
                    json!({
                        "id": s.id,
                        "displayName": s.display_name,
                        "transport": s.transport,
                        "exposeToAgentsByDefault": s.expose_to_agents_by_default,
                    })
                })
                .collect();
            call.resolve(json!({ "servers": servers }));
        }
        "vibex.mcp.listOwnTools" => {
            let tools: Vec<Value> = ctx
                .manifest
                .contributes
                .agent_tools
                .iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "description": t.description,
                        "inputSchema": t.input_schema,
                    })
                })
                .collect();
            call.resolve(json!({ "tools": tools }));
        }
        "vibex.mcp.callOwnTool" => {
            let Some(tool_name) = call
                .data()
                .get("name")
                .or_else(|| call.data().get("toolName"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
            else {
                call.reject("validation/missing_tool_name: non-empty `name` string is required");
                return;
            };
            let server_id = call
                .data()
                .get("serverId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let arguments = call
                .data()
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let req = PluginCallOwnMcpToolRequest {
                plugin_id: ctx.plugin_id.clone(),
                server_id,
                tool_name,
                arguments,
            };
            let ctx_clone = Arc::clone(ctx);
            ctx.tokio_handle.spawn_blocking(move || {
                let svc = ctx_clone.service();
                match svc.call_plugin_own_mcp_tool(req) {
                    Ok(result) => call.resolve(result),
                    Err(err) => call.reject(format!("{}: {}", err.code, err.message)),
                }
            });
        }
        "vibex.agent.tools.respond" => {
            let Some(call_id) = call
                .data()
                .get("callId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                call.reject("validation/missing_call_id: `callId` string is required");
                return;
            };
            let ok = call
                .data()
                .get("ok")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let outcome = if ok {
                Ok(call.data().get("result").cloned().unwrap_or(Value::Null))
            } else {
                Err(call
                    .data()
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("plugin agent tool returned an error")
                    .to_owned())
            };
            let matched = ctx.pending_calls.resolve(call_id, outcome);
            call.resolve(json!({ "matched": matched }));
        }
        _ => {
            call.reject(format!(
                "capability/headless_server_unsupported: `{method}` is unavailable in headless server workers"
            ));
        }
    }
}

// ---------------------------------------------------------------------------
// Warm Background QuickJS Worker Pool
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct WarmWorkerFingerprint {
    version: String,
    entry: String,
    bundle_sha256: String,
    grants_fingerprint: String,
}

struct WarmWorkerEntry {
    fingerprint: WarmWorkerFingerprint,
    _engine: Engine,
    host_channel: HostChannel,
    pending_calls: Arc<PendingHeadlessToolCalls>,
    fatal_stopped: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
    last_used: Instant,
}

impl WarmWorkerEntry {
    fn is_healthy(&self, now: Instant) -> bool {
        !self.fatal_stopped.load(Ordering::Acquire)
            && !host_channel_is_detached(&self.host_channel)
            && now.duration_since(self.last_used) < WARM_WORKER_IDLE_TTL
    }
}

#[derive(Default)]
struct WarmHeadlessWorkerPool {
    workers: HashMap<String, WarmWorkerEntry>,
    hits: u64,
    misses: u64,
}

type WarmWorkerLease = (
    HostChannel,
    Arc<PendingHeadlessToolCalls>,
    Arc<Mutex<Option<String>>>,
);

impl WarmHeadlessWorkerPool {
    fn prune_unhealthy(&mut self, now: Instant) {
        self.workers.retain(|_, w| w.is_healthy(now));
    }

    fn get_warm(
        &mut self,
        plugin_id: &str,
        fingerprint: &WarmWorkerFingerprint,
    ) -> Option<WarmWorkerLease> {
        let now = Instant::now();
        self.prune_unhealthy(now);
        let matches = self
            .workers
            .get(plugin_id)
            .is_some_and(|w| w.fingerprint == *fingerprint);
        if matches {
            let entry = self.workers.get_mut(plugin_id)?;
            entry.last_used = now;
            self.hits = self.hits.saturating_add(1);
            Some((
                entry.host_channel.clone(),
                Arc::clone(&entry.pending_calls),
                Arc::clone(&entry.last_error),
            ))
        } else {
            // Fingerprint changed (bundle updated / permission changed): evict stale worker.
            self.workers.remove(plugin_id);
            None
        }
    }

    fn insert(&mut self, plugin_id: String, entry: WarmWorkerEntry) {
        let now = Instant::now();
        self.prune_unhealthy(now);
        self.misses = self.misses.saturating_add(1);
        while self.workers.len() >= MAX_WARM_WORKERS {
            let oldest_key = self
                .workers
                .iter()
                .min_by_key(|(_, w)| w.last_used)
                .map(|(k, _)| k.clone());
            if let Some(k) = oldest_key {
                self.workers.remove(&k);
            } else {
                break;
            }
        }
        self.workers.insert(plugin_id, entry);
    }

    fn evict(&mut self, plugin_id: &str) {
        self.workers.remove(plugin_id);
    }
}

struct HeadlessSourceMapSink {
    install_dir: Option<PathBuf>,
    entry_rel_path: String,
    bundle_source: String,
    fatal_stopped: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
}

impl MountSink for HeadlessSourceMapSink {
    fn submit(&self, _batch: MountBatch) {}

    fn report(&self, error: &AppError) {
        let remapped = remap_plugin_error_with_sourcemap(
            self.install_dir.as_deref(),
            &self.entry_rel_path,
            Some(&self.bundle_source),
            &error.message,
        );
        if let Ok(mut guard) = self.last_error.lock() {
            *guard = Some(remapped);
        }
        let lower = error.message.to_ascii_lowercase();
        if error.is_fatal() || lower.contains("out of memory") || lower.contains("and was stopped")
        {
            self.fatal_stopped.store(true, Ordering::Release);
        }
    }
}

/// Headless server [`PluginAgentToolRuntime`] backed by a bounded warm pool of
/// sandboxed QuickJS (`nsh-engine`) workers with full non-GUI `@vibex/api` v1
/// RPC parity.
pub(crate) struct ServerPluginAgentToolRuntime {
    home_dir: PathBuf,
    db_path: PathBuf,
    tokio_handle: tokio::runtime::Handle,
    backend: Option<Arc<BackendFacade>>,
    warm_pool: Arc<Mutex<WarmHeadlessWorkerPool>>,
}

impl ServerPluginAgentToolRuntime {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn new(
        home_dir: PathBuf,
        db_path: PathBuf,
        tokio_handle: tokio::runtime::Handle,
    ) -> Arc<Self> {
        Arc::new(Self {
            home_dir,
            db_path,
            tokio_handle,
            backend: None,
            warm_pool: Arc::new(Mutex::new(WarmHeadlessWorkerPool::default())),
        })
    }

    /// Creates a headless server plugin tool runtime attached to `runtime`'s
    /// local [`BackendFacade`] so headless plugins enjoy full non-GUI
    /// `@vibex/api` v1 workspace, git, forge, and agent RPC parity.
    pub(crate) fn new_with_runtime(
        home_dir: PathBuf,
        db_path: PathBuf,
        tokio_handle: tokio::runtime::Handle,
        runtime: Arc<DesktopRuntime>,
    ) -> Arc<Self> {
        let backend = Arc::new(Arc::new(NativeBackend::new(runtime)).facade());
        Arc::new(Self {
            home_dir,
            db_path,
            tokio_handle,
            backend: Some(backend),
            warm_pool: Arc::new(Mutex::new(WarmHeadlessWorkerPool::default())),
        })
    }

    #[cfg(test)]
    pub(crate) fn warm_pool_stats(&self) -> (u64, u64, usize) {
        let guard = self.warm_pool.lock().unwrap_or_else(|e| e.into_inner());
        (guard.hits, guard.misses, guard.workers.len())
    }

    #[allow(dead_code)]
    pub(crate) fn invalidate_plugin(&self, plugin_id: &PluginId) {
        self.warm_pool
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .evict(plugin_id.as_str());
    }

    fn service(&self) -> PluginConfigService {
        PluginConfigService::new(&self.home_dir, &self.db_path)
    }

    #[allow(clippy::too_many_arguments)]
    async fn invoke_headless_tool(
        home_dir: PathBuf,
        db_path: PathBuf,
        tokio_handle: tokio::runtime::Handle,
        backend: Option<Arc<BackendFacade>>,
        warm_pool: Arc<Mutex<WarmHeadlessWorkerPool>>,
        full_name: String,
        arguments: Value,
    ) -> Result<Option<Value>, VibexError> {
        let svc = PluginConfigService::new(&home_dir, &db_path);
        let exposed = svc.collect_exposed_plugin_agent_tools()?;
        let Some(target) = exposed.into_iter().find(|t| t.tool_name == full_name) else {
            return Ok(None);
        };
        validate_agent_tool_arguments(&target.input_schema, &arguments)?;

        let detail = svc.get_plugin_detail(&target.plugin_id)?;
        let plugin = detail.plugin;
        if plugin.lifecycle_state != PluginLifecycleState::Enabled {
            warm_pool
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .evict(target.plugin_id.as_str());
            return Err(VibexError::validation(
                "plugin_not_enabled",
                format!("plugin `{}` is not enabled", target.plugin_id),
            ));
        }
        let Some(entry_rel) = plugin.manifest.resolve_js_tool_entry().map(str::to_owned) else {
            return Err(VibexError::validation(
                "plugin_tool_no_entry",
                format!(
                    "plugin `{}` declares agentTools without a `backgroundEntry` or JS view entry bundle",
                    target.plugin_id
                ),
            ));
        };
        if !is_safe_plugin_relative_path(&entry_rel) {
            return Err(VibexError::validation(
                "plugin_manifest_entry_path_invalid",
                format!("unsafe plugin JS entry `{entry_rel}`"),
            ));
        }
        if entry_rel.ends_with(".nshc") {
            return Err(VibexError::permission(
                "plugin_integrity_failed",
                "unsigned raw QuickJS bytecode (.nshc) is refused; ship a JS bundle (.js)",
            ));
        }

        let bundle_payload = svc.fetch_plugin_ui_bundle(PluginUiBundleRequest {
            plugin_id: plugin.plugin_id.clone(),
            version: plugin.installed_version.clone(),
            entry: entry_rel.clone(),
        })?;
        let bundle_sha256 = bundle_payload.sha256.clone();
        let source = String::from_utf8(bundle_payload.bytes).map_err(|err| {
            VibexError::validation(
                "plugin_bundle_invalid_utf8",
                format!("plugin JS bundle `{entry_rel}` is not valid UTF-8: {err}"),
            )
        })?;
        let install_dir = svc
            .resolve_plugin_install_dir(&plugin.plugin_id)
            .ok()
            .flatten();

        let grants_map: BTreeMap<String, bool> = detail
            .permissions
            .into_iter()
            .map(|g| (g.capability_key, g.granted))
            .collect();
        let grants =
            HeadlessPluginGrants::compute(&plugin.manifest, &grants_map, backend.is_some());
        let fingerprint = WarmWorkerFingerprint {
            version: plugin.installed_version.clone(),
            entry: entry_rel.clone(),
            bundle_sha256,
            grants_fingerprint: grants.fingerprint(),
        };

        let plugin_key = plugin.plugin_id.as_str().to_owned();
        let warm_hit = warm_pool
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_warm(&plugin_key, &fingerprint);

        let (host_channel, pending_calls, last_error, was_cold_boot) = if let Some(hit) = warm_hit {
            (hit.0, hit.1, hit.2, false)
        } else {
            let caps = grants.to_nsh_capabilities()?;
            let harden = !matches!(
                plugin.source_kind,
                PluginSourceKind::LocalDirectory | PluginSourceKind::AiAuthored
            );
            let mut policy = if harden {
                Policy::default()
            } else {
                Policy::development()
            };
            policy.declared = Some(caps.clone());
            policy.granted = Some(caps);
            let bundle = build_headless_server_bundle(
                &home_dir,
                &plugin.plugin_id,
                source.clone(),
                policy,
                harden,
            );

            let host_channel = HostChannel::new();
            let view_id = plugin
                .manifest
                .contributes
                .views
                .first()
                .map(|v| v.id.clone())
                .unwrap_or_else(|| "background".to_owned());
            let mut params = Map::new();
            params.insert(
                "pluginId".to_owned(),
                Value::String(plugin.plugin_id.as_str().to_owned()),
            );
            params.insert(
                "slug".to_owned(),
                Value::String(plugin.manifest.slug.clone()),
            );
            params.insert(
                "version".to_owned(),
                Value::String(plugin.installed_version.clone()),
            );
            params.insert("viewId".to_owned(), Value::String(view_id));
            params.insert(
                "slot".to_owned(),
                serde_json::to_value(PluginSlotKind::RightRail).unwrap_or(Value::Null),
            );
            params.insert("surface".to_owned(), Value::String("server".to_owned()));
            params.insert(
                "grantedCapabilities".to_owned(),
                json!(grants.granted_keys.iter().collect::<Vec<_>>()),
            );
            host_channel.set_params(params);
            host_channel.handle_open_url(|request| {
                // Headless workers never open OS URLs silently.
                request.handled();
            });

            let pending_calls = Arc::new(PendingHeadlessToolCalls::default());
            let rpc_ctx = Arc::new(HeadlessRpcContext {
                plugin_id: plugin.plugin_id.clone(),
                manifest: plugin.manifest.clone(),
                grants,
                home_dir: home_dir.clone(),
                db_path: db_path.clone(),
                backend: backend.clone(),
                tokio_handle: tokio_handle.clone(),
                pending_calls: Arc::clone(&pending_calls),
                agent_last_send: Mutex::new(None),
            });
            for &method in HEADLESS_HOST_METHODS {
                let ctx = Arc::clone(&rpc_ctx);
                host_channel.handle(method, move |call| {
                    dispatch_headless_rpc(&ctx, method, call);
                });
            }

            let fatal_stopped = Arc::new(AtomicBool::new(false));
            let last_error = Arc::new(Mutex::new(None));
            let sink = HeadlessSourceMapSink {
                install_dir: install_dir.clone(),
                entry_rel_path: entry_rel.clone(),
                bundle_source: source.clone(),
                fatal_stopped: Arc::clone(&fatal_stopped),
                last_error: Arc::clone(&last_error),
            };

            let config = EngineConfig {
                viewport: Size::new(px(400.0), px(300.0)),
                limits: sandbox_limits(),
                host: host_channel.clone(),
                ..EngineConfig::new(bundle)
            };
            let engine = Engine::start(config, || ApproxTextEngine, sink).map_err(|err| {
                VibexError::process(
                    "plugin_headless_worker_failed",
                    format!("failed to start headless server plugin worker: {err}"),
                )
            })?;

            warm_pool.lock().unwrap_or_else(|e| e.into_inner()).insert(
                plugin_key.clone(),
                WarmWorkerEntry {
                    fingerprint,
                    _engine: engine,
                    host_channel: host_channel.clone(),
                    pending_calls: Arc::clone(&pending_calls),
                    fatal_stopped,
                    last_error: Arc::clone(&last_error),
                    last_used: Instant::now(),
                },
            );
            (host_channel, pending_calls, last_error, true)
        };

        if was_cold_boot {
            tokio::time::sleep(Duration::from_millis(HEADLESS_BOOT_SETTLE_MS)).await;
        }

        let call_id = next_call_id();
        let rx = pending_calls.register(call_id.clone());
        let mut call_guard = PendingCallGuard::new(Arc::clone(&pending_calls), call_id.clone());

        if host_channel
            .send(
                "agent.tool.invoke",
                json!({
                    "callId": call_id,
                    "toolName": target.raw_tool_name,
                    "prefixedName": target.tool_name,
                    "arguments": arguments,
                }),
            )
            .is_err()
        {
            warm_pool
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .evict(&plugin_key);
            return Err(VibexError::process(
                "plugin_headless_worker_failed",
                format!(
                    "warm plugin worker channel closed for `{}`",
                    target.tool_name
                ),
            ));
        }

        let outcome = match tokio::time::timeout(AGENT_TOOL_CALL_TIMEOUT, rx).await {
            Ok(Ok(Ok(val))) => {
                call_guard.defuse();
                Ok(Some(val))
            }
            Ok(Ok(Err(msg))) => {
                call_guard.defuse();
                let remapped = remap_plugin_error_with_sourcemap(
                    install_dir.as_deref(),
                    &entry_rel,
                    Some(&source),
                    &msg,
                );
                Err(VibexError::process("plugin_agent_tool_failed", remapped))
            }
            Ok(Err(_)) | Err(_) => {
                // Timeout or dropped channel: evict potentially stuck worker from warm pool.
                warm_pool
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .evict(&plugin_key);
                let detail_err = last_error
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                    .map(|e| format!(" (last VM error: {e})"))
                    .unwrap_or_default();
                Err(VibexError::process(
                    "plugin_agent_tool_timeout",
                    format!(
                        "headless plugin tool `{}` did not respond within timeout{detail_err}",
                        target.tool_name
                    ),
                ))
            }
        };

        if outcome.is_ok() {
            let pid = target.plugin_id.clone();
            let _ = tokio_handle
                .spawn_blocking(move || {
                    let svc = PluginConfigService::new(&home_dir, &db_path);
                    let _ = svc.touch_plugin_last_used_throttled(&pid);
                })
                .await;
        }
        outcome
    }
}

fn build_headless_server_bundle(
    home_dir: &Path,
    plugin_id: &PluginId,
    source: String,
    policy: Policy,
    harden: bool,
) -> Bundle {
    let app_id = format!("vibex.plugin.{}", plugin_id.as_str());
    let shims = plugin_virtual_shim_chunks(PluginUiShimProfile::Headless);
    let strip = if harden {
        nsh_js::Strip::Source
    } else {
        nsh_js::Strip::Nothing
    };
    let profile_tag = format!(
        "{}:{}",
        PluginUiShimProfile::Headless.cache_profile_tag(),
        if harden { "rel" } else { "dev" }
    );
    let cache = PluginBytecodeCache::for_home(home_dir);
    if let Ok(compiled) = cache.get_or_compile(
        BYTECODE_VERSION,
        &profile_tag,
        PLUGIN_VIRTUAL_SHIM_VERSION,
        shims,
        &source,
        || {
            let mut compile_list: Vec<(&str, &str)> = Vec::with_capacity(shims.len() + 1);
            compile_list.push((nsh_js::BUNDLE_NAME, &source));
            compile_list.extend_from_slice(shims);
            let mut chunks = nsh_js::compile_chunk_bytecode(&source, &compile_list, strip, &[])
                .map_err(|err| err.message)?;
            if chunks.len() != shims.len() + 1 {
                return Err(format!(
                    "unexpected compiled chunk count: got {}, expected {}",
                    chunks.len(),
                    shims.len() + 1
                ));
            }
            let entry = chunks.remove(0);
            let shim_bytes = shims
                .iter()
                .zip(chunks)
                .map(|(&(id, _), bytes)| (id.to_owned(), bytes))
                .collect();
            Ok((entry, shim_bytes))
        },
    ) {
        let runtime_chunks: Vec<Chunk> = compiled
            .shim_chunks
            .into_iter()
            // SAFETY: Bytecode was either freshly compiled by this process's
            // `nsh_js::compile_chunk_bytecode` or verified with constant-time
            // HMAC-SHA256 using the host-private `.cache-key` bound to the
            // exact current `BYTECODE_VERSION`, shim sources, and JS source.
            .map(|(id, bytes)| unsafe { Chunk::bytecode(id, bytes) })
            .collect();
        // SAFETY: Same host-authenticated `BYTECODE_VERSION` invariant.
        return unsafe { Bundle::bytecode(compiled.entry_bytecode) }
            .with_chunks(runtime_chunks)
            .with_app_id(Some(&app_id))
            .with_policy(policy);
    }

    let source_chunks: Vec<Chunk> = shims
        .iter()
        .map(|&(id, code)| Chunk::source(id, code.to_owned()))
        .collect();
    Bundle::source(source)
        .with_chunks(source_chunks)
        .with_app_id(Some(&app_id))
        .with_policy(policy)
}

impl PluginAgentToolRuntime for ServerPluginAgentToolRuntime {
    fn list_exposed_tools(&self) -> Vec<VibexUseToolDefinition> {
        let Ok(tools) = self.service().collect_exposed_plugin_agent_tools() else {
            return Vec::new();
        };
        tools
            .into_iter()
            .map(|t| VibexUseToolDefinition {
                name: t.tool_name,
                description: format!("[Plugin: {}] {}", t.plugin_id.slug(), t.description),
                input_schema: if t.input_schema.is_object() {
                    t.input_schema
                } else {
                    json!({ "type": "object", "properties": {} })
                },
            })
            .collect()
    }

    fn invoke_tool<'a>(
        &'a self,
        tool_name: &'a str,
        arguments: Value,
    ) -> VibexUseDynamicToolFuture<'a> {
        let home_dir = self.home_dir.clone();
        let db_path = self.db_path.clone();
        let tokio_handle = self.tokio_handle.clone();
        let backend = self.backend.clone();
        let warm_pool = Arc::clone(&self.warm_pool);
        let full_name = tool_name.to_owned();
        Box::pin(async move {
            Self::invoke_headless_tool(
                home_dir,
                db_path,
                tokio_handle,
                backend,
                warm_pool,
                full_name,
                arguments,
            )
            .await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use vibex_core::{OpenWorkspaceRequest, PluginLocalAttachRequest};
    use vibex_desktop_runtime::{DesktopRuntimeConfig, DesktopRuntimeFacade};

    fn test_tempdir(prefix: &str) -> tempfile::TempDir {
        let base = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("tmp"))
            .filter(|p| p.is_dir() || fs::create_dir_all(p).is_ok())
            .unwrap_or_else(std::env::temp_dir);
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(base)
            .expect("tempdir")
    }

    #[tokio::test]
    async fn headless_server_executes_pure_js_plugin_agent_tool_and_kv_storage() {
        let dir = test_tempdir("vibex-server-plugin-tool-");
        let home = dir.path().join("home");
        fs::create_dir_all(&home).expect("home");
        let db_path = home.join("vibex.db");

        let plugin_dir = dir.path().join("echo-tool-plugin");
        fs::create_dir_all(plugin_dir.join("ui")).expect("ui dir");
        fs::write(plugin_dir.join("README.md"), "# Echo Tool\n").expect("readme");
        fs::write(
            plugin_dir.join("vibex-plugin.json"),
            serde_json::to_string_pretty(&json!({
                "schemaVersion": "vibex-plugin.v1",
                "id": "local.echo-tool",
                "slug": "echo-tool",
                "name": "Echo Tool",
                "version": "0.1.0",
                "minVibexVersion": "0.2.0",
                "publisher": "local",
                "license": "MIT",
                "description": "Headless pure-JS echo and counter tool",
                "category": "development",
                "contributes": {
                    "views": [
                        {
                            "id": "main",
                            "title": "Echo Tool",
                            "slot": "right_rail",
                            "entry": "ui/bundle.js"
                        }
                    ],
                    "agentTools": [
                        {
                            "name": "echo_note",
                            "description": "Echoes a note and stores it in plugin KV",
                            "inputSchema": {
                                "type": "object",
                                "required": ["text"],
                                "properties": {
                                    "text": { "type": "string" }
                                }
                            }
                        }
                    ]
                },
                "capabilities": {
                    "storage": true
                }
            }))
            .expect("manifest json"),
        )
        .expect("write manifest");

        fs::write(
            plugin_dir.join("ui/bundle.js"),
            r#"
import { host, vibex, apiVersion } from "@vibex/api";
import { View, Button } from "@vibex/ui";

let invocations = 0;

host.on("agent.tool.invoke", async (req) => {
  try {
    if (req.toolName === "echo_note") {
      invocations += 1;
      await vibex.storage.set("last_note", req.arguments.text);
      const saved = await vibex.storage.get("last_note");
      await vibex.agent.respondTool({
        callId: req.callId,
        ok: true,
        result: {
          echoed: saved,
          invocations,
          source: "headless-server",
          apiVersion,
          uiStubbed: typeof View === "function" && typeof Button === "function",
        },
      });
    }
  } catch (err) {
    await vibex.agent.respondTool({
      callId: req.callId,
      ok: false,
      error: String(err),
    });
  }
});

export default function App() {
  return null;
}
"#,
        )
        .expect("write bundle");

        let svc = PluginConfigService::new(&home, &db_path);
        svc.attach_local_plugin(PluginLocalAttachRequest {
            directory: plugin_dir.to_string_lossy().into_owned(),
            created_by_session_id: None,
            approved_permissions: vec!["storage".to_owned()],
        })
        .expect("attach plugin");

        let runtime = ServerPluginAgentToolRuntime::new(
            home.clone(),
            db_path.clone(),
            tokio::runtime::Handle::current(),
        );
        let listed = runtime.list_exposed_tools();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "echo-tool_echo_note");

        let result = runtime
            .invoke_tool("echo-tool_echo_note", json!({ "text": "hello headless" }))
            .await
            .expect("invoke tool")
            .expect("tool should resolve");
        assert_eq!(
            result,
            json!({
                "echoed": "hello headless",
                "invocations": 1,
                "source": "headless-server",
                "apiVersion": "1.0.0",
                "uiStubbed": true
            })
        );

        // Verify host-local AOT bytecode cache was populated under home/cache/plugin-bytecode.
        let bc_root = PluginBytecodeCache::for_home(&home)
            .cache_root()
            .join(PluginBytecodeCache::engine_dir_tag(BYTECODE_VERSION));
        assert!(
            bc_root.is_dir(),
            "headless server should populate BYTECODE_VERSION-keyed local bytecode cache"
        );

        // Second invocation hits the warm QuickJS worker pool without rebooting!
        let second = runtime
            .invoke_tool("echo-tool_echo_note", json!({ "text": "hello warm" }))
            .await
            .expect("invoke tool warm")
            .expect("warm tool should resolve");
        assert_eq!(second["echoed"], json!("hello warm"));
        assert_eq!(second["invocations"], json!(2));
        let (hits, misses, active) = runtime.warm_pool_stats();
        assert_eq!(hits, 1);
        assert_eq!(misses, 1);
        assert_eq!(active, 1);

        // Verify KV was persisted to authority storage too.
        let persisted = svc
            .plugin_kv_get(PluginKvGetRequest {
                plugin_id: PluginId::parse("local.echo-tool").unwrap(),
                key: "last_note".to_owned(),
            })
            .expect("kv persisted");
        assert_eq!(persisted, json!("hello warm"));
    }

    #[tokio::test]
    async fn headless_background_entry_supports_full_workspace_rpc_parity() {
        let dir = test_tempdir("vibex-server-bg-rpc-");
        let home = dir.path().join("home");
        let ws_dir = dir.path().join("project");
        fs::create_dir_all(&home).expect("home");
        fs::create_dir_all(&ws_dir).expect("workspace dir");
        fs::write(ws_dir.join("hello.txt"), "from-workspace").expect("seed file");

        let mut config = DesktopRuntimeConfig::isolated_preview(&home);
        config.remote_gateway.service.enabled = false;
        config.install_managed_adapters = false;
        config.acquire_home_lock = false;
        let db_path = config.database_path.clone();
        let desktop_rt = DesktopRuntime::start(config).await.expect("start runtime");
        let facade = Arc::new(NativeBackend::new(Arc::clone(&desktop_rt))).facade();
        let opened = facade
            .workspace()
            .open_workspace(MutationRequest::new(OpenWorkspaceRequest {
                root_path: ws_dir.to_string_lossy().into_owned(),
                mode: None,
            }))
            .await
            .expect("open workspace");

        let plugin_dir = dir.path().join("bg-worker-plugin");
        fs::create_dir_all(plugin_dir.join("bg")).expect("bg dir");
        fs::write(plugin_dir.join("README.md"), "# BG Worker\n").expect("readme");
        fs::write(
            plugin_dir.join("vibex-plugin.json"),
            serde_json::to_string_pretty(&json!({
                "schemaVersion": "vibex-plugin.v1",
                "id": "local.bg-worker",
                "slug": "bg-worker",
                "name": "Background Worker",
                "version": "0.1.0",
                "minVibexVersion": "0.2.0",
                "publisher": "local",
                "license": "MIT",
                "description": "Headless backgroundEntry worker with workspace RPC parity",
                "category": "development",
                "contributes": {
                    "backgroundEntry": "bg/worker.js",
                    "agentTools": [
                        {
                            "name": "read_and_write",
                            "description": "Reads hello.txt and writes out.txt",
                            "inputSchema": { "type": "object", "properties": {} }
                        }
                    ]
                },
                "capabilities": {
                    "workspace": ["read", "write"]
                }
            }))
            .expect("manifest"),
        )
        .expect("write manifest");

        fs::write(
            plugin_dir.join("bg/worker.js"),
            r#"
import { host, vibex } from "@vibex/api";

host.on("agent.tool.invoke", async (req) => {
  try {
    const caps = await vibex.app.capabilities();
    const list = await vibex.workspace.listWorkspaces();
    const file = await vibex.workspace.readFile({ path: "hello.txt" });
    await vibex.workspace.writeFile({ path: "out.txt", content: file.content + ":ok" });
    await vibex.agent.respondTool({
      callId: req.callId,
      ok: true,
      result: {
        headlessRpcParity: caps.features.headlessRpcParity,
        warmBackgroundWorkers: caps.features.warmBackgroundWorkers,
        workspaceCount: list.length,
        readContent: file.content,
      },
    });
  } catch (err) {
    await vibex.agent.respondTool({
      callId: req.callId,
      ok: false,
      error: String(err),
    });
  }
});
"#,
        )
        .expect("write bg worker");

        let svc = PluginConfigService::new(&home, &db_path);
        svc.attach_local_plugin(PluginLocalAttachRequest {
            directory: plugin_dir.to_string_lossy().into_owned(),
            created_by_session_id: None,
            approved_permissions: vec!["workspace.read".to_owned(), "workspace.write".to_owned()],
        })
        .expect("attach plugin");

        let tool_rt = ServerPluginAgentToolRuntime::new_with_runtime(
            home.clone(),
            db_path.clone(),
            tokio::runtime::Handle::current(),
            Arc::clone(&desktop_rt),
        );
        let res = tool_rt
            .invoke_tool("bg-worker_read_and_write", json!({}))
            .await
            .expect("invoke bg worker")
            .expect("tool resolved");

        assert_eq!(res["headlessRpcParity"], json!(true));
        assert_eq!(res["warmBackgroundWorkers"], json!(true));
        assert_eq!(res["workspaceCount"], json!(1));
        assert_eq!(res["readContent"], json!("from-workspace"));
        assert_eq!(
            fs::read_to_string(ws_dir.join("out.txt")).expect("out.txt written"),
            "from-workspace:ok"
        );
        let _ = opened;
        let _ = desktop_rt.shutdown().await;
    }
}
