//! Headless QuickJS execution bridge for enabled `nsh(js)` plugin
//! `contributes.agentTools` on `vibex-server`.
//!
//! Implements [`vibex_desktop_runtime::PluginAgentToolRuntime`] so Agents
//! running on a headless `vibex-server` host discover and invoke
//! `plugin__<slug>__<tool>` tools without requiring a desktop GUI process.
//!
//! Security invariants:
//! - Enforces the strict intersection `ManifestCapabilities ∩ UserApprovedGrants`
//!   both in the `nsh_engine::Policy` and inside the `HostChannel` dispatcher.
//! - Applies the exact same QuickJS memory/stack/time budgets (64 MiB heap,
//!   2 MiB stack, 2s load, 250ms call budget, 20s overall tool timeout).
//! - Refuses raw unsigned `.nshc` bytecode and confines bundle reads via
//!   `PluginConfigService::fetch_plugin_ui_bundle`.
//! - Routes `vibex.http.request` and `vibex.storage.kv.*` through
//!   `PluginConfigService` on the authority host so secrets and OAuth tokens
//!   never enter the QuickJS VM.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nsh_core::access::Capabilities as NshCapabilities;
use nsh_core::{ApproxTextEngine, MountBatch, Size, geometry::px};
use nsh_engine::{
    AppError, BYTECODE_VERSION, Bundle, Chunk, Engine, EngineConfig, HostCall, HostChannel, Limits,
    MountSink, Policy,
};
use serde_json::{Map, Value, json};
use tokio::sync::oneshot;
use vibex_config_switch::{
    PluginBytecodeCache, PluginConfigService, validate_agent_tool_arguments,
};
use vibex_core::{
    PLUGIN_VIRTUAL_SHIM_VERSION, PluginCallOwnMcpToolRequest, PluginId, PluginKvDeleteRequest,
    PluginKvGetRequest, PluginKvListRequest, PluginKvSetRequest, PluginLifecycleState,
    PluginManifest, PluginProxyHttpRequest, PluginSlotKind, PluginSourceKind,
    PluginUiBundleRequest, PluginUiShimProfile, VibexError, VibexUseDynamicToolFuture,
    VibexUseToolDefinition, is_safe_plugin_relative_path, plugin_virtual_shim_chunks,
    unix_timestamp_ms,
};
use vibex_desktop_runtime::PluginAgentToolRuntime;

const PLUGIN_SANDBOX_MEMORY_BYTES: usize = 64 * 1024 * 1024;
const PLUGIN_SANDBOX_STACK_BYTES: usize = 2 * 1024 * 1024;
const PLUGIN_SANDBOX_LOAD_BUDGET: Duration = Duration::from_millis(2_000);
const PLUGIN_SANDBOX_CALL_BUDGET: Duration = Duration::from_millis(250);
const PLUGIN_SANDBOX_MAX_NODES: usize = 4_000;
const PLUGIN_SANDBOX_MAX_OP_VALUES: usize = 32_768;
const PLUGIN_SANDBOX_MAX_CANVAS_OPS: usize = 16_384;
const AGENT_TOOL_CALL_TIMEOUT: Duration = Duration::from_secs(20);
const HEADLESS_BOOT_SETTLE_MS: u64 = 180;

const HEADLESS_HOST_METHODS: &[&str] = &[
    "vibex.app.capabilities",
    "vibex.app.locale",
    "vibex.app.settings",
    "vibex.agent.tools.respond",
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

struct HeadlessPluginGrants {
    granted_keys: BTreeSet<String>,
    allowed_host_rpcs: BTreeSet<String>,
}

impl HeadlessPluginGrants {
    fn compute(manifest: &PluginManifest, user_grants: &BTreeMap<String, bool>) -> Self {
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

struct HeadlessRpcContext {
    plugin_id: PluginId,
    manifest: PluginManifest,
    grants: HeadlessPluginGrants,
    home_dir: PathBuf,
    db_path: PathBuf,
    tokio_handle: tokio::runtime::Handle,
    expected_call_id: String,
    waiter: Mutex<Option<oneshot::Sender<Result<Value, String>>>>,
}

impl HeadlessRpcContext {
    fn service(&self) -> PluginConfigService {
        PluginConfigService::new(&self.home_dir, &self.db_path)
    }

    fn resolve_tool_call(&self, call_id: &str, outcome: Result<Value, String>) -> bool {
        if call_id != self.expected_call_id {
            return false;
        }
        let tx = self.waiter.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(sender) = tx {
            let _ = sender.send(outcome);
            true
        } else {
            false
        }
    }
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
            let matched = ctx.resolve_tool_call(call_id, outcome);
            call.resolve(json!({ "matched": matched }));
        }
        _ => {
            call.reject(format!(
                "capability/headless_server_unsupported: `{method}` is unavailable in headless server workers"
            ));
        }
    }
}

/// Headless server [`PluginAgentToolRuntime`] backed by ephemeral sandboxed
/// QuickJS (`nsh-engine`) workers.
pub(crate) struct ServerPluginAgentToolRuntime {
    home_dir: PathBuf,
    db_path: PathBuf,
    tokio_handle: tokio::runtime::Handle,
}

impl ServerPluginAgentToolRuntime {
    pub(crate) fn new(
        home_dir: PathBuf,
        db_path: PathBuf,
        tokio_handle: tokio::runtime::Handle,
    ) -> Arc<Self> {
        Arc::new(Self {
            home_dir,
            db_path,
            tokio_handle,
        })
    }

    fn service(&self) -> PluginConfigService {
        PluginConfigService::new(&self.home_dir, &self.db_path)
    }

    async fn invoke_headless_tool(
        home_dir: PathBuf,
        db_path: PathBuf,
        tokio_handle: tokio::runtime::Handle,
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
            return Err(VibexError::validation(
                "plugin_not_enabled",
                format!("plugin `{}` is not enabled", target.plugin_id),
            ));
        }
        let Some(primary_view) = plugin.manifest.contributes.views.first() else {
            return Err(VibexError::validation(
                "plugin_tool_no_entry",
                format!(
                    "plugin `{}` declares agentTools without a JS view entry bundle",
                    target.plugin_id
                ),
            ));
        };
        if !is_safe_plugin_relative_path(&primary_view.entry) {
            return Err(VibexError::validation(
                "plugin_manifest_entry_path_invalid",
                format!("unsafe plugin UI entry `{}`", primary_view.entry),
            ));
        }
        if primary_view.entry.ends_with(".nshc") {
            return Err(VibexError::permission(
                "plugin_integrity_failed",
                "unsigned raw QuickJS bytecode (.nshc) is refused; ship a JS bundle (.js)",
            ));
        }

        let bundle_payload = svc.fetch_plugin_ui_bundle(PluginUiBundleRequest {
            plugin_id: plugin.plugin_id.clone(),
            version: plugin.installed_version.clone(),
            entry: primary_view.entry.clone(),
        })?;
        let source = String::from_utf8(bundle_payload.bytes).map_err(|err| {
            VibexError::validation(
                "plugin_bundle_invalid_utf8",
                format!(
                    "plugin JS bundle `{}` is not valid UTF-8: {err}",
                    primary_view.entry
                ),
            )
        })?;

        let grants_map: BTreeMap<String, bool> = detail
            .permissions
            .into_iter()
            .map(|g| (g.capability_key, g.granted))
            .collect();
        let grants = HeadlessPluginGrants::compute(&plugin.manifest, &grants_map);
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
        let bundle =
            build_headless_server_bundle(&home_dir, &plugin.plugin_id, source, policy, harden);

        let call_id = next_call_id();
        let (tx, rx) = oneshot::channel();

        let host_channel = HostChannel::new();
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
        params.insert("viewId".to_owned(), Value::String(primary_view.id.clone()));
        params.insert(
            "slot".to_owned(),
            serde_json::to_value(PluginSlotKind::RightRail).unwrap_or(Value::Null),
        );
        params.insert(
            "grantedCapabilities".to_owned(),
            json!(grants.granted_keys.iter().collect::<Vec<_>>()),
        );
        host_channel.set_params(params);
        host_channel.handle_open_url(|request| {
            // Headless workers never open OS URLs silently.
            request.handled();
        });

        let rpc_ctx = Arc::new(HeadlessRpcContext {
            plugin_id: plugin.plugin_id.clone(),
            manifest: plugin.manifest.clone(),
            grants,
            home_dir: home_dir.clone(),
            db_path: db_path.clone(),
            tokio_handle: tokio_handle.clone(),
            expected_call_id: call_id.clone(),
            waiter: Mutex::new(Some(tx)),
        });
        for &method in HEADLESS_HOST_METHODS {
            let ctx = Arc::clone(&rpc_ctx);
            host_channel.handle(method, move |call| {
                dispatch_headless_rpc(&ctx, method, call);
            });
        }

        struct HeadlessNullSink;
        impl MountSink for HeadlessNullSink {
            fn submit(&self, _batch: MountBatch) {}
            fn report(&self, _error: &AppError) {}
        }

        let config = EngineConfig {
            viewport: Size::new(px(400.0), px(300.0)),
            limits: sandbox_limits(),
            host: host_channel.clone(),
            ..EngineConfig::new(bundle)
        };
        let _engine =
            Engine::start(config, || ApproxTextEngine, HeadlessNullSink).map_err(|err| {
                VibexError::process(
                    "plugin_headless_worker_failed",
                    format!("failed to start headless server plugin worker: {err}"),
                )
            })?;

        tokio::time::sleep(Duration::from_millis(HEADLESS_BOOT_SETTLE_MS)).await;
        let _ = host_channel.send(
            "agent.tool.invoke",
            json!({
                "callId": call_id,
                "toolName": target.raw_tool_name,
                "prefixedName": target.tool_name,
                "arguments": arguments,
            }),
        );

        let outcome = match tokio::time::timeout(AGENT_TOOL_CALL_TIMEOUT, rx).await {
            Ok(Ok(Ok(val))) => Ok(Some(val)),
            Ok(Ok(Err(msg))) => Err(VibexError::process("plugin_agent_tool_failed", msg)),
            Ok(Err(_)) | Err(_) => Err(VibexError::process(
                "plugin_agent_tool_timeout",
                format!(
                    "headless plugin tool `{}` did not respond within timeout",
                    target.tool_name
                ),
            )),
        };
        drop(_engine);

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
    home_dir: &std::path::Path,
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
        let full_name = tool_name.to_owned();
        Box::pin(async move {
            Self::invoke_headless_tool(home_dir, db_path, tokio_handle, full_name, arguments).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use vibex_core::PluginLocalAttachRequest;

    #[tokio::test]
    async fn headless_server_executes_pure_js_plugin_agent_tool_and_kv_storage() {
        let base = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("tmp"))
            .filter(|p| p.is_dir() || fs::create_dir_all(p).is_ok())
            .unwrap_or_else(std::env::temp_dir);
        let dir = tempfile::Builder::new()
            .prefix("vibex-server-plugin-tool-")
            .tempdir_in(base)
            .expect("tempdir");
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

host.on("agent.tool.invoke", async (req) => {
  try {
    if (req.toolName === "echo_note") {
      await vibex.storage.set("last_note", req.arguments.text);
      const saved = await vibex.storage.get("last_note");
      await vibex.agent.respondTool({
        callId: req.callId,
        ok: true,
        result: {
          echoed: saved,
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

        // Second invocation hits verified cached bytecode and succeeds identically.
        let second = runtime
            .invoke_tool("echo-tool_echo_note", json!({ "text": "hello cached" }))
            .await
            .expect("invoke tool cached")
            .expect("cached tool should resolve");
        assert_eq!(second["echoed"], json!("hello cached"));

        // Verify KV was persisted to authority storage too.
        let persisted = svc
            .plugin_kv_get(PluginKvGetRequest {
                plugin_id: PluginId::parse("local.echo-tool").unwrap(),
                key: "last_note".to_owned(),
            })
            .expect("kv persisted");
        assert_eq!(persisted, json!("hello cached"));
    }
}
