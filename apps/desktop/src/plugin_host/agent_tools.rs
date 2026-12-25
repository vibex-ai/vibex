//! Pure-JS `contributes.agentTools` runtime execution bridge and declarative
//! `contributes.hooks` loader.
//!
//! [`PluginAgentToolBridge`] implements [`vibex_desktop_runtime::PluginAgentToolRuntime`]
//! so any Agent connected to Vibex's `Agent-delegation` MCP broker can discover
//! and invoke `plugin__<slug>__<tool>` tools authored purely in sandboxed JS —
//! zero Node.js or Python subprocesses required!
//!
//! Invocation routing:
//! 1. If the plugin already has a mounted UI view registered with the bridge,
//!    the call is forwarded over its live [`HostChannel`] (`agent.tool.invoke`).
//! 2. Otherwise an ephemeral, capability-confined headless QuickJS
//!    `nsh_engine::Engine` worker is launched with the exact same
//!    `EffectivePluginGrants` and `plugin_sandbox_limits()` (64 MiB / timeout),
//!    delivers `agent.tool.invoke`, awaits `vibex.agent.tools.respond`, and
//!    shuts down cleanly.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use nsh_core::{ApproxTextEngine, MountBatch, Size, geometry::px};
use nsh_engine::{AppError, Engine, EngineConfig, HostChannel, MountSink};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use uuid::Uuid;
use vibex_backend::BackendFacade;
use vibex_config_switch::PluginConfigService;
use vibex_core::{
    PluginHookRule, PluginId, PluginLifecycleState, PluginManifest, PluginSlotKind,
    PluginSourceKind, VibexError, VibexUseDynamicToolFuture, VibexUseToolDefinition,
    is_safe_plugin_relative_path,
};
use vibex_desktop_runtime::PluginAgentToolRuntime;

use super::diagnostics::PluginDiagnosticsRegistry;
use super::router::{
    PluginHostContext, PluginKvStoreRegistry, PluginSharedRuntimeState, attach_vibex_host_channel,
};
use super::sandbox::{
    EffectivePluginGrants, HostPolicyCeiling, build_sandboxed_bundle, plugin_sandbox_limits,
    resolve_confined_workspace_path,
};

const AGENT_TOOL_CALL_TIMEOUT: Duration = Duration::from_secs(20);
const HEADLESS_BOOT_SETTLE_MS: u64 = 180;
const MAX_HOOK_FILE_BYTES: u64 = 64 * 1024;
const MAX_HOOK_RULES_PER_PLUGIN: usize = 32;

/// Pending response map shared across all live plugin `HostChannel` routers.
#[derive(Default)]
pub struct PendingAgentToolCalls {
    waiters: Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>,
}

impl PendingAgentToolCalls {
    pub fn register(&self, call_id: String) -> oneshot::Receiver<Result<Value, String>> {
        let (tx, rx) = oneshot::channel();
        self.waiters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(call_id, tx);
        rx
    }

    pub fn resolve(&self, call_id: &str, outcome: Result<Value, String>) -> bool {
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

    pub fn remove(&self, call_id: &str) {
        self.waiters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(call_id);
    }
}

/// Bridges `VibexUseService` dynamic tool discovery & calls into desktop
/// sandboxed JS plugin runtimes.
pub struct PluginAgentToolBridge {
    home_dir: RwLock<Option<PathBuf>>,
    shared: Arc<PluginSharedRuntimeState>,
    kv_stores: PluginKvStoreRegistry,
    diagnostics: PluginDiagnosticsRegistry,
    policy_ceiling: HostPolicyCeiling,
    pending: Arc<PendingAgentToolCalls>,
    /// Live `HostChannel`s registered by currently mounted plugin views.
    live_channels: Mutex<HashMap<String, HostChannel>>,
    backend: RwLock<Option<Arc<BackendFacade>>>,
    tokio_handle: RwLock<Option<tokio::runtime::Handle>>,
}

impl PluginAgentToolBridge {
    pub fn new(
        home_dir: Option<PathBuf>,
        shared: Arc<PluginSharedRuntimeState>,
        kv_stores: PluginKvStoreRegistry,
        diagnostics: PluginDiagnosticsRegistry,
        policy_ceiling: HostPolicyCeiling,
    ) -> Arc<Self> {
        Arc::new(Self {
            home_dir: RwLock::new(home_dir),
            shared,
            kv_stores,
            diagnostics,
            policy_ceiling,
            pending: Arc::new(PendingAgentToolCalls::default()),
            live_channels: Mutex::new(HashMap::new()),
            backend: RwLock::new(None),
            tokio_handle: RwLock::new(None),
        })
    }

    pub fn set_home_dir(&self, home_dir: Option<PathBuf>) {
        let mut guard = self.home_dir.write().unwrap_or_else(|e| e.into_inner());
        if *guard != home_dir {
            self.kv_stores.clear();
        }
        *guard = home_dir;
    }

    pub fn kv_stores(&self) -> &PluginKvStoreRegistry {
        &self.kv_stores
    }

    pub fn set_runtime_handles(
        &self,
        backend: Option<Arc<BackendFacade>>,
        tokio_handle: Option<tokio::runtime::Handle>,
    ) {
        *self.backend.write().unwrap_or_else(|e| e.into_inner()) = backend;
        *self.tokio_handle.write().unwrap_or_else(|e| e.into_inner()) = tokio_handle;
    }

    pub fn pending(&self) -> Arc<PendingAgentToolCalls> {
        self.pending.clone()
    }

    /// Registers a live mounted view's `HostChannel` as the preferred handler
    /// for `agent.tool.invoke` calls targeting `plugin_id`.
    pub fn register_live_channel(&self, plugin_id: &PluginId, channel: HostChannel) {
        self.live_channels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(plugin_id.as_str().to_owned(), channel);
    }

    /// Removes a disposed plugin's live channel registration.
    pub fn unregister_live_channel(&self, plugin_id: &PluginId) {
        self.live_channels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(plugin_id.as_str());
    }

    fn plugin_service(&self) -> Option<PluginConfigService> {
        let home = self
            .home_dir
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()?;
        Some(PluginConfigService::new(&home, home.join("vibex.db")))
    }

    async fn invoke_exposed_tool(
        self: Arc<Self>,
        full_name: String,
        arguments: Value,
    ) -> Result<Option<Value>, VibexError> {
        if crate::is_safe_mode() {
            return Ok(None);
        }
        let Some(svc) = self.plugin_service() else {
            return Ok(None);
        };
        let exposed = svc.collect_exposed_plugin_agent_tools()?;
        let Some(target) = exposed.into_iter().find(|t| t.tool_name == full_name) else {
            return Ok(None);
        };

        let call_id = format!("ptool_{}", Uuid::new_v4().simple());
        let rx = self.pending.register(call_id.clone());
        let invoke_payload = json!({
            "callId": call_id,
            "toolName": target.raw_tool_name,
            "prefixedName": target.tool_name,
            "arguments": arguments,
        });

        // Path 1: Fast-path through an already-mounted live plugin view.
        let live_channel = self
            .live_channels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(target.plugin_id.as_str())
            .cloned();

        if let Some(channel) = live_channel
            && channel
                .send("agent.tool.invoke", invoke_payload.clone())
                .is_ok()
        {
            match tokio::time::timeout(AGENT_TOOL_CALL_TIMEOUT, rx).await {
                Ok(Ok(Ok(val))) => return Ok(Some(val)),
                Ok(Ok(Err(msg))) => {
                    return Err(VibexError::process("plugin_agent_tool_failed", msg));
                }
                Ok(Err(_)) | Err(_) => {
                    self.pending.remove(&call_id);
                    return Err(VibexError::process(
                        "plugin_agent_tool_timeout",
                        format!(
                            "plugin tool `{}` timed out waiting for JS response",
                            target.tool_name
                        ),
                    ));
                }
            }
        }

        // Path 2: Ephemeral bounded headless QuickJS sandbox worker so tools
        // work even before the user opens the plugin's UI panel!
        self.pending.remove(&call_id);
        let outcome = self
            .invoke_via_headless_worker(
                &target.plugin_id,
                &target.raw_tool_name,
                &target.tool_name,
                arguments,
            )
            .await?;
        Ok(Some(outcome))
    }

    async fn invoke_via_headless_worker(
        &self,
        plugin_id: &PluginId,
        tool_name: &str,
        prefixed_name: &str,
        arguments: Value,
    ) -> Result<Value, VibexError> {
        let Some(home) = self
            .home_dir
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        else {
            return Err(VibexError::capability(
                "plugin_host_unavailable",
                "local plugin home directory is not attached",
            ));
        };
        let svc = PluginConfigService::new(&home, home.join("vibex.db"));
        let installed_list = svc.list_installed_plugins()?;
        let Some(plugin) = installed_list.plugins.into_iter().find(|p| {
            p.plugin_id == *plugin_id && p.lifecycle_state == PluginLifecycleState::Enabled
        }) else {
            return Err(VibexError::validation(
                "plugin_not_enabled",
                format!("plugin `{plugin_id}` is not enabled"),
            ));
        };
        let Some(primary_view) = plugin.manifest.contributes.views.first() else {
            return Err(VibexError::validation(
                "plugin_tool_no_entry",
                format!("plugin `{plugin_id}` declares agentTools without a JS view entry bundle"),
            ));
        };
        let Some(install_dir) = svc.resolve_plugin_install_dir(plugin_id)? else {
            return Err(VibexError::storage(
                "plugin_install_dir_missing",
                format!("installation directory missing for plugin `{plugin_id}`"),
            ));
        };
        let entry_path = resolve_confined_workspace_path(&install_dir, &primary_view.entry)
            .map_err(|err| VibexError::permission("plugin_entry_invalid", err.message))?;
        let bundle_bytes = fs::read(&entry_path).map_err(|err| {
            VibexError::storage(
                "plugin_bundle_read_failed",
                format!(
                    "failed to read plugin bundle `{}`: {err}",
                    primary_view.entry
                ),
            )
        })?;

        let detail = svc.get_plugin_detail(plugin_id)?;
        let grants_map: BTreeMap<String, bool> = detail
            .permissions
            .into_iter()
            .map(|g| (g.capability_key, g.granted))
            .collect();
        let grants = EffectivePluginGrants::compute(
            &plugin.manifest,
            &grants_map,
            plugin.source_kind,
            &self.policy_ceiling,
        );
        let harden = !matches!(
            plugin.source_kind,
            PluginSourceKind::LocalDirectory | PluginSourceKind::AiAuthored
        );
        let bundle = build_sandboxed_bundle(
            plugin_id,
            &primary_view.entry,
            &bundle_bytes,
            &grants,
            harden,
        )?;

        let host_channel = HostChannel::new();
        let kv_store = self.kv_stores.get_or_open(Some(&home), plugin_id);
        let backend = self
            .backend
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let tokio_handle = self
            .tokio_handle
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .or_else(|| tokio::runtime::Handle::try_current().ok());

        let mut ctx = PluginHostContext::new(
            plugin.plugin_id.clone(),
            plugin.installed_version.clone(),
            PluginSlotKind::RightRail,
            primary_view.id.clone(),
            plugin.manifest.clone(),
            grants,
            self.shared.clone(),
            backend,
            tokio_handle,
            kv_store,
            self.diagnostics.clone(),
            None,
        );
        ctx.home_dir = Some(home);
        ctx.pending_tool_calls = Some(self.pending.clone());
        attach_vibex_host_channel(&host_channel, Arc::new(ctx));

        let call_id = format!("ptool_{}", Uuid::new_v4().simple());
        let rx = self.pending.register(call_id.clone());

        struct HeadlessNullSink;
        impl MountSink for HeadlessNullSink {
            fn submit(&self, _batch: MountBatch) {}
            fn report(&self, _error: &AppError) {}
        }

        let config = EngineConfig {
            viewport: Size::new(px(400.0), px(300.0)),
            limits: plugin_sandbox_limits(),
            host: host_channel.clone(),
            ..EngineConfig::new(bundle)
        };
        let _engine =
            Engine::start(config, || ApproxTextEngine, HeadlessNullSink).map_err(|err| {
                self.pending.remove(&call_id);
                VibexError::process(
                    "plugin_headless_worker_failed",
                    format!("failed to start sandboxed plugin worker: {err}"),
                )
            })?;

        // Give QuickJS module top-level `host.on("agent.tool.invoke", ...)` a
        // brief settle window before dispatching the call.
        tokio::time::sleep(Duration::from_millis(HEADLESS_BOOT_SETTLE_MS)).await;
        let _ = host_channel.send(
            "agent.tool.invoke",
            json!({
                "callId": call_id,
                "toolName": tool_name,
                "prefixedName": prefixed_name,
                "arguments": arguments,
            }),
        );

        let result = match tokio::time::timeout(AGENT_TOOL_CALL_TIMEOUT, rx).await {
            Ok(Ok(Ok(val))) => Ok(val),
            Ok(Ok(Err(msg))) => Err(VibexError::process("plugin_agent_tool_failed", msg)),
            Ok(Err(_)) | Err(_) => {
                self.pending.remove(&call_id);
                Err(VibexError::process(
                    "plugin_agent_tool_timeout",
                    format!("plugin tool `{prefixed_name}` did not respond within timeout"),
                ))
            }
        };
        drop(_engine);
        result
    }
}

impl PluginAgentToolRuntime for PluginAgentToolBridge {
    fn list_exposed_tools(&self) -> Vec<VibexUseToolDefinition> {
        if crate::is_safe_mode() {
            return Vec::new();
        }
        let Some(svc) = self.plugin_service() else {
            return Vec::new();
        };
        let Ok(tools) = svc.collect_exposed_plugin_agent_tools() else {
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
        // Clone lightweight Arc-backed state via a thin wrapper because
        // `invoke_exposed_tool` needs owned `'static`-free borrowing cleanly.
        let home_dir = self
            .home_dir
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let shared = self.shared.clone();
        let kv_stores = self.kv_stores.clone();
        let diagnostics = self.diagnostics.clone();
        let policy_ceiling = self.policy_ceiling.clone();
        let pending = self.pending.clone();
        let live_channels = self
            .live_channels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let backend = self
            .backend
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let tokio_handle = self
            .tokio_handle
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let name = tool_name.to_owned();

        Box::pin(async move {
            let helper = Arc::new(PluginAgentToolBridge {
                home_dir: RwLock::new(home_dir),
                shared,
                kv_stores,
                diagnostics,
                policy_ceiling,
                pending,
                live_channels: Mutex::new(live_channels),
                backend: RwLock::new(backend),
                tokio_handle: RwLock::new(tokio_handle),
            });
            helper.invoke_exposed_tool(name, arguments).await
        })
    }
}

/// Loads declarative [`PluginHookRule`] descriptors from a plugin's
/// `contributes.hooks` relative JSON files, strictly confined to `install_dir`.
pub fn load_plugin_hooks(install_dir: &Path, manifest: &PluginManifest) -> Vec<PluginHookRule> {
    let mut rules = Vec::new();
    for rel in &manifest.contributes.hooks {
        if rules.len() >= MAX_HOOK_RULES_PER_PLUGIN {
            break;
        }
        if !is_safe_plugin_relative_path(rel) || !rel.to_ascii_lowercase().ends_with(".json") {
            continue;
        }
        let Ok(resolved) = resolve_confined_workspace_path(install_dir, rel) else {
            continue;
        };
        let Ok(meta) = fs::metadata(&resolved) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_HOOK_FILE_BYTES {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&resolved) else {
            continue;
        };
        let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if let Ok(list) = serde_json::from_value::<Vec<PluginHookRule>>(parsed.clone()) {
            rules.extend(list);
        } else if let Some(arr) = parsed.get("hooks")
            && let Ok(list) = serde_json::from_value::<Vec<PluginHookRule>>(arr.clone())
        {
            rules.extend(list);
        } else if let Ok(single) = serde_json::from_value::<PluginHookRule>(parsed) {
            rules.push(single);
        }
    }
    rules.truncate(MAX_HOOK_RULES_PER_PLUGIN);
    rules
}
