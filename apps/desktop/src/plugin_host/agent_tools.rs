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
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use nsh_core::{ApproxTextEngine, MountBatch, Size, geometry::px};
use nsh_engine::{AppError, Engine, EngineConfig, HostChannel, MountSink};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;
use uuid::Uuid;
use vibex_backend::BackendFacade;
use vibex_config_switch::{PluginConfigService, remap_plugin_error_with_sourcemap};
use vibex_core::{
    PluginHookRule, PluginId, PluginLifecycleState, PluginManifest, PluginSlotKind,
    PluginSourceKind, VibexError, VibexUseDynamicToolFuture, VibexUseToolDefinition,
    is_safe_plugin_relative_path,
};
use vibex_desktop_runtime::PluginAgentToolRuntime;

use super::diagnostics::{
    PluginDiagnosticLevel, PluginDiagnosticsRegistry, redact_diagnostic_text,
};
use super::router::{
    BoundedPluginReadError, PluginHostContext, PluginKvStoreRegistry, PluginSharedRuntimeState,
    attach_vibex_host_channel, read_regular_file_bounded, read_regular_file_utf8_bounded,
};
use super::sandbox::{
    EffectivePluginGrants, HostPolicyCeiling, build_sandboxed_bundle_for_surface,
    plugin_sandbox_limits, resolve_confined_workspace_path,
};

const AGENT_TOOL_CALL_TIMEOUT: Duration = Duration::from_secs(20);
const HEADLESS_BOOT_SETTLE_MS: u64 = 180;
const MAX_PLUGIN_AGENT_TOOL_BUNDLE_BYTES: usize = 16 * 1024 * 1024;
const MAX_HOOK_FILE_BYTES: u64 = 64 * 1024;
const MAX_HOOK_RULES_PER_PLUGIN: usize = 32;
const PENDING_TOOL_CALL_PRUNE_THRESHOLD: usize = 64;
const MAX_WARM_DESKTOP_WORKERS: usize = 8;
const WARM_DESKTOP_WORKER_IDLE_TTL: Duration = Duration::from_secs(300);

fn read_plugin_agent_tool_bundle(
    entry_path: &Path,
    entry_label: &str,
) -> Result<Vec<u8>, VibexError> {
    read_regular_file_bounded(entry_path, MAX_PLUGIN_AGENT_TOOL_BUNDLE_BYTES).map_err(|err| {
        match err {
            BoundedPluginReadError::TooLarge => VibexError::validation(
                "plugin_bundle_too_large",
                format!(
                    "plugin bundle `{entry_label}` exceeds maximum size of {MAX_PLUGIN_AGENT_TOOL_BUNDLE_BYTES} bytes"
                ),
            ),
            BoundedPluginReadError::NotRegularFile => VibexError::storage(
                "plugin_bundle_read_failed",
                format!("plugin bundle `{entry_label}` is not a regular file"),
            ),
            BoundedPluginReadError::Io(io_err) => VibexError::storage(
                "plugin_bundle_read_failed",
                format!("failed to read plugin bundle `{entry_label}`: {io_err}"),
            ),
        }
    })
}

/// Pending response map shared across all live plugin `HostChannel` routers.
#[derive(Default)]
pub struct PendingAgentToolCalls {
    waiters: Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>,
}

impl PendingAgentToolCalls {
    pub fn register(&self, call_id: String) -> oneshot::Receiver<Result<Value, String>> {
        let (tx, rx) = oneshot::channel();
        let mut guard = self.waiters.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() >= PENDING_TOOL_CALL_PRUNE_THRESHOLD {
            guard.retain(|_, sender| !sender.is_closed());
        }
        guard.insert(call_id, tx);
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

struct PendingToolCallGuard<'a> {
    pending: &'a PendingAgentToolCalls,
    call_id: String,
    armed: bool,
}

impl<'a> PendingToolCallGuard<'a> {
    fn new(pending: &'a PendingAgentToolCalls, call_id: String) -> Self {
        Self {
            pending,
            call_id,
            armed: true,
        }
    }

    fn defuse(&mut self) {
        self.armed = false;
    }

    fn remove_now(&mut self) {
        if self.armed {
            self.armed = false;
            self.pending.remove(&self.call_id);
        }
    }
}

impl Drop for PendingToolCallGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.armed = false;
            self.pending.remove(&self.call_id);
        }
    }
}

/// Returns `true` when `nsh-engine`'s `HostChannel` has no attached running
/// engine. `HostChannel::send` buffers events into its `pending` inbox and
/// returns `Ok(())` even after its `Engine` has detached/stopped, so checking
/// attachment prevents hanging for 20s on a stale view's channel.
fn host_channel_is_detached(channel: &HostChannel) -> bool {
    let debug = format!("{channel:?}");
    let Some(body) = debug.strip_suffix(" }").or_else(|| debug.strip_suffix('}')) else {
        return false;
    };
    let without_digits = body.trim_end_matches(|c: char| c.is_ascii_digit());
    without_digits.len() < body.len() && without_digits.ends_with(", attached: false, pending: ")
}

fn try_send_live_tool_invoke(channel: &HostChannel, payload: Value) -> Result<(), String> {
    if host_channel_is_detached(channel) {
        return Err("live plugin host channel is detached".to_owned());
    }
    channel.send("agent.tool.invoke", payload)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DesktopWarmWorkerFingerprint {
    version: String,
    entry: String,
    bundle_sha256: String,
    grants_fingerprint: String,
}

struct DesktopWarmWorkerEntry {
    fingerprint: DesktopWarmWorkerFingerprint,
    _engine: Engine,
    host_channel: HostChannel,
    fatal_stopped: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
    last_used: Instant,
}

impl DesktopWarmWorkerEntry {
    fn is_healthy(&self, now: Instant) -> bool {
        !self.fatal_stopped.load(Ordering::Acquire)
            && !host_channel_is_detached(&self.host_channel)
            && now.duration_since(self.last_used) < WARM_DESKTOP_WORKER_IDLE_TTL
    }
}

#[derive(Default)]
struct DesktopWarmWorkerPool {
    workers: HashMap<String, DesktopWarmWorkerEntry>,
    hits: u64,
    misses: u64,
}

impl DesktopWarmWorkerPool {
    fn prune_unhealthy(&mut self, now: Instant) -> Vec<String> {
        let mut evicted = Vec::new();
        self.workers.retain(|key, entry| {
            let keep = entry.is_healthy(now);
            if !keep {
                evicted.push(key.clone());
            }
            keep
        });
        evicted
    }

    fn get_warm(
        &mut self,
        plugin_id: &str,
        fingerprint: &DesktopWarmWorkerFingerprint,
    ) -> Option<(HostChannel, Arc<Mutex<Option<String>>>)> {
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
            Some((entry.host_channel.clone(), Arc::clone(&entry.last_error)))
        } else {
            self.workers.remove(plugin_id);
            None
        }
    }

    fn insert(&mut self, plugin_id: String, entry: DesktopWarmWorkerEntry) -> Vec<String> {
        let now = Instant::now();
        let mut evicted = self.prune_unhealthy(now);
        self.misses = self.misses.saturating_add(1);
        while self.workers.len() >= MAX_WARM_DESKTOP_WORKERS {
            let oldest = self
                .workers
                .iter()
                .min_by_key(|(_, w)| w.last_used)
                .map(|(k, _)| k.clone());
            if let Some(k) = oldest {
                self.workers.remove(&k);
                evicted.push(k);
            } else {
                break;
            }
        }
        self.workers.insert(plugin_id, entry);
        evicted
    }

    fn evict(&mut self, plugin_id: &str) -> bool {
        self.workers.remove(plugin_id).is_some()
    }

    fn clear(&mut self) -> Vec<String> {
        self.workers.drain().map(|(k, _)| k).collect()
    }
}

fn compute_grants_fingerprint(grants: &EffectivePluginGrants) -> String {
    let mut hasher = Sha256::new();
    for key in &grants.granted_keys {
        hasher.update(key.as_bytes());
        hasher.update(b"\n");
    }
    hasher.update(b"--\n");
    for rpc in &grants.allowed_host_rpcs {
        hasher.update(rpc.as_bytes());
        hasher.update(b"\n");
    }
    format!("{:x}", hasher.finalize())
}

fn sha256_bytes_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

struct DesktopHeadlessSourceMapSink {
    plugin_id: PluginId,
    install_dir: PathBuf,
    entry_rel_path: String,
    bundle_source: Option<String>,
    diagnostics: PluginDiagnosticsRegistry,
    fatal_stopped: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
}

impl MountSink for DesktopHeadlessSourceMapSink {
    fn submit(&self, _batch: MountBatch) {}

    fn report(&self, error: &AppError) {
        let remapped = remap_plugin_error_with_sourcemap(
            Some(&self.install_dir),
            &self.entry_rel_path,
            self.bundle_source.as_deref(),
            &error.message,
        );
        let redacted = redact_diagnostic_text(&remapped);
        if let Ok(mut guard) = self.last_error.lock() {
            *guard = Some(redacted.clone());
        }
        let lower = error.message.to_ascii_lowercase();
        let fatal = error.is_fatal()
            || lower.contains("out of memory")
            || lower.contains("and was stopped");
        if fatal {
            self.fatal_stopped.store(true, Ordering::Release);
            self.diagnostics
                .set_warm_worker_active(&self.plugin_id, false);
        }
        self.diagnostics.record(
            &self.plugin_id,
            if fatal {
                PluginDiagnosticLevel::ResourceLimit
            } else {
                PluginDiagnosticLevel::Warn
            },
            "background_worker",
            if fatal {
                "plugin_background_worker_stopped"
            } else {
                "plugin_background_worker_error"
            },
            &redacted,
        );
    }
}

/// Bridges `VibexUseService` dynamic tool discovery & calls into desktop
/// sandboxed JS plugin runtimes (mounted UI views first, then a bounded warm
/// background QuickJS worker pool).
pub struct PluginAgentToolBridge {
    home_dir: RwLock<Option<PathBuf>>,
    shared: Arc<PluginSharedRuntimeState>,
    kv_stores: PluginKvStoreRegistry,
    diagnostics: PluginDiagnosticsRegistry,
    policy_ceiling: HostPolicyCeiling,
    pending: Arc<PendingAgentToolCalls>,
    /// Live `HostChannel`s registered by currently mounted plugin views.
    live_channels: Arc<Mutex<HashMap<String, HostChannel>>>,
    /// Bounded warm background QuickJS worker pool for unmounted / headless tools.
    warm_workers: Arc<Mutex<DesktopWarmWorkerPool>>,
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
            live_channels: Arc::new(Mutex::new(HashMap::new())),
            warm_workers: Arc::new(Mutex::new(DesktopWarmWorkerPool::default())),
            backend: RwLock::new(None),
            tokio_handle: RwLock::new(None),
        })
    }

    pub fn set_home_dir(&self, home_dir: Option<PathBuf>) {
        let mut guard = self.home_dir.write().unwrap_or_else(|e| e.into_inner());
        if *guard != home_dir {
            self.kv_stores.clear();
            self.clear_warm_workers();
        }
        *guard = home_dir;
    }

    /// Evicts any pooled warm background QuickJS worker for `plugin_id` (e.g.
    /// after hot reload, disable, uninstall, or permission change).
    pub fn invalidate_warm_worker(&self, plugin_id: &PluginId) {
        let evicted = self
            .warm_workers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .evict(plugin_id.as_str());
        if evicted {
            self.diagnostics.set_warm_worker_active(plugin_id, false);
        }
    }

    /// Evicts all pooled warm background QuickJS workers (e.g. authority switch).
    pub fn clear_warm_workers(&self) {
        let evicted = self
            .warm_workers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        for key in evicted {
            if let Ok(pid) = PluginId::parse(&key) {
                self.diagnostics.set_warm_worker_active(&pid, false);
            }
        }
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
        self.invoke_exposed_tool_with_timeout(full_name, arguments, AGENT_TOOL_CALL_TIMEOUT)
            .await
    }

    async fn invoke_exposed_tool_with_timeout(
        self: Arc<Self>,
        full_name: String,
        arguments: Value,
        call_timeout: Duration,
    ) -> Result<Option<Value>, VibexError> {
        if crate::is_safe_mode() {
            return Ok(None);
        }
        let Some(svc) = self.plugin_service() else {
            return Ok(None);
        };
        let exposed = svc.collect_exposed_plugin_agent_tools()?;
        let target = match exposed.into_iter().find(|t| t.tool_name == full_name) {
            Some(found) => found,
            None => match svc.resolve_cloud_assistant_plugin_tool(&full_name)? {
                Some(found) => found,
                None => return Ok(None),
            },
        };

        let call_id = format!("ptool_{}", Uuid::new_v4().simple());
        let rx = self.pending.register(call_id.clone());
        let mut call_guard = PendingToolCallGuard::new(&self.pending, call_id.clone());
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

        if let Some(channel) = live_channel {
            match try_send_live_tool_invoke(&channel, invoke_payload.clone()) {
                Ok(()) => match tokio::time::timeout(call_timeout, rx).await {
                    Ok(Ok(Ok(val))) => {
                        call_guard.defuse();
                        return Ok(Some(val));
                    }
                    Ok(Ok(Err(msg))) => {
                        call_guard.defuse();
                        return Err(VibexError::process("plugin_agent_tool_failed", msg));
                    }
                    Ok(Err(_)) | Err(_) => {
                        call_guard.remove_now();
                        return Err(VibexError::process(
                            "plugin_agent_tool_timeout",
                            format!(
                                "plugin tool `{}` timed out waiting for JS response",
                                target.tool_name
                            ),
                        ));
                    }
                },
                Err(_) => {
                    let mut guard = self.live_channels.lock().unwrap_or_else(|e| e.into_inner());
                    let should_remove = if host_channel_is_detached(&channel) {
                        guard
                            .get(target.plugin_id.as_str())
                            .is_some_and(host_channel_is_detached)
                    } else {
                        true
                    };
                    if should_remove {
                        guard.remove(target.plugin_id.as_str());
                    }
                }
            }
        }

        // Path 2: Ephemeral bounded headless QuickJS sandbox worker so tools
        // work even before the user opens the plugin's UI panel!
        call_guard.remove_now();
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
            self.invalidate_warm_worker(plugin_id);
            return Err(VibexError::validation(
                "plugin_not_enabled",
                format!("plugin `{plugin_id}` is not enabled"),
            ));
        };
        let Some(entry_rel) = plugin.manifest.resolve_js_tool_entry().map(str::to_owned) else {
            return Err(VibexError::validation(
                "plugin_tool_no_entry",
                format!(
                    "plugin `{plugin_id}` declares agentTools without a `backgroundEntry` or JS view entry bundle"
                ),
            ));
        };
        let Some(install_dir) = svc.resolve_plugin_install_dir(plugin_id)? else {
            return Err(VibexError::storage(
                "plugin_install_dir_missing",
                format!("installation directory missing for plugin `{plugin_id}`"),
            ));
        };
        let entry_path = resolve_confined_workspace_path(&install_dir, &entry_rel)
            .map_err(|err| VibexError::permission("plugin_entry_invalid", err.message))?;
        let bundle_bytes = read_plugin_agent_tool_bundle(&entry_path, &entry_rel)?;
        let bundle_source = std::str::from_utf8(&bundle_bytes).ok().map(str::to_owned);
        let bundle_sha256 = sha256_bytes_hex(&bundle_bytes);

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
        let fingerprint = DesktopWarmWorkerFingerprint {
            version: plugin.installed_version.clone(),
            entry: entry_rel.clone(),
            bundle_sha256,
            grants_fingerprint: compute_grants_fingerprint(&grants),
        };

        let warm_hit = self
            .warm_workers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_warm(plugin_id.as_str(), &fingerprint);

        let (host_channel, last_error, was_cold_boot) = if let Some((channel, last_err)) = warm_hit
        {
            self.diagnostics.record_warm_worker_hit(plugin_id);
            (channel, last_err, false)
        } else {
            let harden = !matches!(
                plugin.source_kind,
                PluginSourceKind::LocalDirectory | PluginSourceKind::AiAuthored
            );
            let bundle = build_sandboxed_bundle_for_surface(
                plugin_id,
                &entry_rel,
                &bundle_bytes,
                &grants,
                harden,
                vibex_core::PluginUiShimProfile::Headless,
                Some(&home),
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
            let view_id = plugin
                .manifest
                .contributes
                .views
                .first()
                .map(|v| v.id.clone())
                .unwrap_or_else(|| "background".to_owned());

            let mut ctx = PluginHostContext::new(
                plugin.plugin_id.clone(),
                plugin.installed_version.clone(),
                PluginSlotKind::RightRail,
                view_id,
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

            let fatal_stopped = Arc::new(AtomicBool::new(false));
            let last_error = Arc::new(Mutex::new(None));
            let sink = DesktopHeadlessSourceMapSink {
                plugin_id: plugin.plugin_id.clone(),
                install_dir: install_dir.clone(),
                entry_rel_path: entry_rel.clone(),
                bundle_source: bundle_source.clone(),
                diagnostics: self.diagnostics.clone(),
                fatal_stopped: Arc::clone(&fatal_stopped),
                last_error: Arc::clone(&last_error),
            };

            let config = EngineConfig {
                viewport: Size::new(px(400.0), px(300.0)),
                limits: plugin_sandbox_limits(),
                host: host_channel.clone(),
                ..EngineConfig::new(bundle)
            };
            let engine = Engine::start(config, || ApproxTextEngine, sink).map_err(|err| {
                VibexError::process(
                    "plugin_headless_worker_failed",
                    format!("failed to start sandboxed plugin worker: {err}"),
                )
            })?;

            let evicted = self
                .warm_workers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(
                    plugin_id.as_str().to_owned(),
                    DesktopWarmWorkerEntry {
                        fingerprint,
                        _engine: engine,
                        host_channel: host_channel.clone(),
                        fatal_stopped,
                        last_error: Arc::clone(&last_error),
                        last_used: Instant::now(),
                    },
                );
            for evicted_id in evicted {
                if let Ok(pid) = PluginId::parse(&evicted_id) {
                    self.diagnostics.set_warm_worker_active(&pid, false);
                }
            }
            self.diagnostics.record_warm_worker_miss(plugin_id);
            (host_channel, last_error, true)
        };

        let call_id = format!("ptool_{}", Uuid::new_v4().simple());
        let rx = self.pending.register(call_id.clone());
        let mut call_guard = PendingToolCallGuard::new(&self.pending, call_id.clone());

        if was_cold_boot {
            // Give QuickJS module top-level `host.on("agent.tool.invoke", ...)` a
            // brief settle window on cold boot; warm hits dispatch immediately!
            tokio::time::sleep(Duration::from_millis(HEADLESS_BOOT_SETTLE_MS)).await;
        }
        if host_channel
            .send(
                "agent.tool.invoke",
                json!({
                    "callId": call_id,
                    "toolName": tool_name,
                    "prefixedName": prefixed_name,
                    "arguments": arguments,
                }),
            )
            .is_err()
        {
            call_guard.remove_now();
            self.invalidate_warm_worker(plugin_id);
            return Err(VibexError::process(
                "plugin_headless_worker_failed",
                format!("warm plugin worker channel closed for `{prefixed_name}`"),
            ));
        }

        match tokio::time::timeout(AGENT_TOOL_CALL_TIMEOUT, rx).await {
            Ok(Ok(Ok(val))) => {
                call_guard.defuse();
                Ok(val)
            }
            Ok(Ok(Err(msg))) => {
                call_guard.defuse();
                let remapped = remap_plugin_error_with_sourcemap(
                    Some(&install_dir),
                    &entry_rel,
                    bundle_source.as_deref(),
                    &msg,
                );
                Err(VibexError::process("plugin_agent_tool_failed", remapped))
            }
            Ok(Err(_)) | Err(_) => {
                call_guard.remove_now();
                self.invalidate_warm_worker(plugin_id);
                let detail_err = last_error
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                    .map(|e| format!(" (last VM error: {e})"))
                    .unwrap_or_default();
                Err(VibexError::process(
                    "plugin_agent_tool_timeout",
                    format!(
                        "plugin tool `{prefixed_name}` did not respond within timeout{detail_err}"
                    ),
                ))
            }
        }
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
        let live_channels = self.live_channels.clone();
        let warm_workers = self.warm_workers.clone();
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
                live_channels,
                warm_workers,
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
        let Ok(raw) = read_regular_file_utf8_bounded(&resolved, MAX_HOOK_FILE_BYTES as usize)
        else {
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

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use vibex_core::{
        InstalledPlugin, PLUGIN_MANIFEST_SCHEMA_VERSION, PluginAgentToolContribution,
        PluginAutoUpdatePolicy, PluginCapabilities, PluginCategory, PluginContributes,
        PluginTrustTier, PluginViewContribution,
    };

    struct TestNullSink;
    impl MountSink for TestNullSink {
        fn submit(&self, _batch: MountBatch) {}
        fn report(&self, _error: &AppError) {}
    }

    fn seed_agent_tool_plugin(
        home_dir: &Path,
        plugin_dir: &Path,
        plugin_id_str: &str,
        js_source: &str,
    ) -> (PluginId, PluginManifest) {
        let plugin_id = PluginId::parse(plugin_id_str).expect("valid plugin id");
        fs::create_dir_all(plugin_dir.join("ui")).expect("create plugin ui dir");
        fs::write(plugin_dir.join("ui/bundle.js"), js_source).expect("write bundle.js");

        let manifest = PluginManifest {
            schema_version: PLUGIN_MANIFEST_SCHEMA_VERSION.to_owned(),
            api_version: Some("1".to_owned()),
            id: plugin_id.clone(),
            slug: plugin_id.slug().to_owned(),
            name: "Agent Tool Test".to_owned(),
            name_locales: BTreeMap::new(),
            version: "1.0.0".to_owned(),
            min_vibex_version: "0.2.0".to_owned(),
            nsh_runtime_version: Some("0.11.0".to_owned()),
            publisher: "acme".to_owned(),
            license: "MIT".to_owned(),
            description: "Agent tool eviction test".to_owned(),
            description_locales: BTreeMap::new(),
            readme_locales: BTreeMap::new(),
            screenshots: Vec::new(),
            category: PluginCategory::NativeUi,
            tags: Vec::new(),
            icon: None,
            icon_light: None,
            icon_dark: None,
            homepage: None,
            repository: None,
            contributes: PluginContributes {
                views: vec![PluginViewContribution {
                    id: "panel".to_owned(),
                    title: "Panel".to_owned(),
                    slot: PluginSlotKind::RightRail,
                    entry: "ui/bundle.js".to_owned(),
                    icon: None,
                    icon_light: None,
                    icon_dark: None,
                    supports_compact_mobile: false,
                }],
                agent_tools: vec![PluginAgentToolContribution {
                    name: "echo".to_owned(),
                    description: "Echo input payload".to_owned(),
                    input_schema: json!({ "type": "object", "properties": {} }),
                }],
                ..Default::default()
            },
            capabilities: PluginCapabilities::default(),
        };

        let installed = InstalledPlugin {
            plugin_id: plugin_id.clone(),
            slug: manifest.slug.clone(),
            display_name: manifest.name.clone(),
            source_kind: PluginSourceKind::LocalDirectory,
            trust_tier: PluginTrustTier::LocalDev,
            category: PluginCategory::NativeUi,
            lifecycle_state: PluginLifecycleState::Enabled,
            installed_version: manifest.version.clone(),
            pinned_version: None,
            auto_update_policy: PluginAutoUpdatePolicy::Manual,
            expose_tools_to_agents: true,
            idle_keep_forever: false,
            source_uri: Some(plugin_dir.to_string_lossy().into_owned()),
            created_by_session_id: None,
            active_content_sha256: "0".repeat(64),
            manifest: manifest.clone(),
            last_used_at_ms: None,
            last_error_code: None,
            last_error_message: None,
            installed_at_ms: 0,
            updated_at_ms: 0,
        };

        let db_path = home_dir.join("vibex.db");
        let mut conn = vibex_db::open_database(&db_path).expect("open db");
        vibex_db::apply_migrations(&mut conn).expect("migrate db");
        vibex_db::PluginRepository::upsert_plugin(&conn, &installed).expect("seed plugin");
        (plugin_id, manifest)
    }

    fn start_live_plugin_engine(
        bridge: &PluginAgentToolBridge,
        home_dir: &Path,
        manifest: &PluginManifest,
        js_source: &str,
    ) -> (Engine, HostChannel) {
        let grants = EffectivePluginGrants::compute(
            manifest,
            &BTreeMap::new(),
            PluginSourceKind::LocalDirectory,
            &HostPolicyCeiling::default(),
        );
        let bundle = build_sandboxed_bundle_for_surface(
            &manifest.id,
            "ui/bundle.js",
            js_source.as_bytes(),
            &grants,
            false,
            vibex_core::PluginUiShimProfile::Headless,
            Some(home_dir),
        )
        .expect("build sandboxed bundle");

        let host_channel = HostChannel::new();
        let kv_store = bridge.kv_stores.get_or_open(Some(home_dir), &manifest.id);
        let mut ctx = PluginHostContext::new(
            manifest.id.clone(),
            manifest.version.clone(),
            PluginSlotKind::RightRail,
            "panel".to_owned(),
            manifest.clone(),
            grants,
            bridge.shared.clone(),
            None,
            tokio::runtime::Handle::try_current().ok(),
            kv_store,
            bridge.diagnostics.clone(),
            None,
        );
        ctx.home_dir = Some(home_dir.to_path_buf());
        ctx.pending_tool_calls = Some(bridge.pending());
        attach_vibex_host_channel(&host_channel, Arc::new(ctx));
        let mut params = host_channel.params();
        params.insert("mode".to_owned(), Value::String("live".to_owned()));
        host_channel.set_params(params);

        let config = EngineConfig {
            viewport: Size::new(px(400.0), px(300.0)),
            limits: plugin_sandbox_limits(),
            host: host_channel.clone(),
            ..EngineConfig::new(bundle)
        };
        let engine =
            Engine::start(config, || ApproxTextEngine, TestNullSink).expect("start live engine");
        (engine, host_channel)
    }

    #[tokio::test]
    async fn invoke_tool_evicts_disconnected_live_channel_and_falls_back_to_headless() {
        let temp = tempfile::tempdir().expect("agent tools tempdir");
        let home_dir = temp.path().join("home");
        let plugin_dir = temp.path().join("plugin");
        fs::create_dir_all(&home_dir).expect("home dir");

        let js_source = r#"
            import { host } from "nsh";
            host.on("agent.tool.invoke", (req) => {
                const mode = (host.params && host.params.mode) ? host.params.mode : "headless";
                host.call("vibex.agent.tools.respond", {
                    callId: req.callId,
                    ok: true,
                    result: { mode, args: req.arguments }
                });
            });
        "#;

        let (plugin_id, manifest) =
            seed_agent_tool_plugin(&home_dir, &plugin_dir, "acme.live-evict", js_source);

        let bridge = PluginAgentToolBridge::new(
            Some(home_dir.clone()),
            Arc::new(PluginSharedRuntimeState::default()),
            PluginKvStoreRegistry::new(),
            PluginDiagnosticsRegistry::new(),
            HostPolicyCeiling::default(),
        );
        let full_tool_name = bridge
            .list_exposed_tools()
            .into_iter()
            .map(|t| t.name)
            .next()
            .expect("exposed plugin tool registered");

        // 1. Live attached engine handles the tool call directly over its registered channel.
        let (live_engine, live_channel) =
            start_live_plugin_engine(&bridge, &home_dir, &manifest, js_source);
        bridge.register_live_channel(&plugin_id, live_channel.clone());
        // Wait for the spawned engine thread to attach its HostChannel and register `host.on`.
        let attach_deadline = std::time::Instant::now() + Duration::from_secs(3);
        while host_channel_is_detached(&live_channel) && std::time::Instant::now() < attach_deadline
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            !host_channel_is_detached(&live_channel),
            "running engine channel must report attached"
        );
        tokio::time::sleep(Duration::from_millis(HEADLESS_BOOT_SETTLE_MS)).await;

        let live_res = bridge
            .invoke_tool(&full_tool_name, json!({ "seq": 1 }))
            .await
            .expect("live invoke succeeds")
            .expect("tool matched");
        assert_eq!(live_res, json!({ "mode": "live", "args": { "seq": 1 } }));
        assert!(
            bridge
                .live_channels
                .lock()
                .unwrap()
                .contains_key(plugin_id.as_str()),
            "healthy live channel must remain registered"
        );

        // 2. Drop the live engine without unregistering its channel (simulating a dead/crashed view).
        drop(live_engine);
        assert!(
            host_channel_is_detached(&live_channel),
            "dropped engine channel must report detached"
        );

        // 3. Invoking via `PluginAgentToolRuntime::invoke_tool` must evict the stale entry from
        //    the shared `Arc<Mutex<HashMap<String, HostChannel>>>` AND fall back to headless.
        let fallback_res = bridge
            .invoke_tool(&full_tool_name, json!({ "seq": 2 }))
            .await
            .expect("headless fallback succeeds")
            .expect("tool matched");
        assert_eq!(
            fallback_res,
            json!({ "mode": "headless", "args": { "seq": 2 } })
        );
        assert!(
            !bridge
                .live_channels
                .lock()
                .unwrap()
                .contains_key(plugin_id.as_str()),
            "disconnected stale live channel must be evicted from shared live_channels across invoke_tool"
        );
    }

    #[tokio::test]
    async fn live_channel_timeout_returns_timeout_without_headless_double_execution() {
        let temp = tempfile::tempdir().expect("agent tools timeout tempdir");
        let home_dir = temp.path().join("home");
        let plugin_dir = temp.path().join("plugin");
        fs::create_dir_all(&home_dir).expect("home dir");

        // Live view ignores `agent.tool.invoke` (simulating a slow side-effecting call),
        // while headless would answer immediately if mistakenly invoked as a fallback.
        let js_source = r#"
            import { host } from "nsh";
            host.on("agent.tool.invoke", (req) => {
                if (host.params && host.params.mode === "live") {
                    return;
                }
                host.call("vibex.agent.tools.respond", {
                    callId: req.callId,
                    ok: true,
                    result: { mode: "headless" }
                });
            });
        "#;

        let (plugin_id, manifest) =
            seed_agent_tool_plugin(&home_dir, &plugin_dir, "acme.live-timeout", js_source);

        let bridge = PluginAgentToolBridge::new(
            Some(home_dir.clone()),
            Arc::new(PluginSharedRuntimeState::default()),
            PluginKvStoreRegistry::new(),
            PluginDiagnosticsRegistry::new(),
            HostPolicyCeiling::default(),
        );
        let full_tool_name = bridge
            .list_exposed_tools()
            .into_iter()
            .map(|t| t.name)
            .next()
            .expect("exposed plugin tool registered");

        let (_live_engine, live_channel) =
            start_live_plugin_engine(&bridge, &home_dir, &manifest, js_source);
        bridge.register_live_channel(&plugin_id, live_channel.clone());
        let attach_deadline = std::time::Instant::now() + Duration::from_secs(3);
        while host_channel_is_detached(&live_channel) && std::time::Instant::now() < attach_deadline
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            !host_channel_is_detached(&live_channel),
            "running engine channel must report attached"
        );
        tokio::time::sleep(Duration::from_millis(HEADLESS_BOOT_SETTLE_MS)).await;

        let err = bridge
            .clone()
            .invoke_exposed_tool_with_timeout(
                full_tool_name,
                json!({ "sideEffect": true }),
                Duration::from_millis(200),
            )
            .await
            .expect_err("slow live tool call must time out instead of executing twice in headless");
        assert_eq!(err.code, "plugin_agent_tool_timeout");
        assert!(
            bridge
                .live_channels
                .lock()
                .unwrap()
                .contains_key(plugin_id.as_str()),
            "attached live channel should not be evicted on timeout"
        );
    }

    #[test]
    fn pending_agent_tool_calls_register_prunes_closed_waiters_at_threshold() {
        let pending = PendingAgentToolCalls::default();
        let _live_rx = pending.register("call-live".to_owned());
        for idx in 0..63 {
            let rx = pending.register(format!("call-closed-{idx}"));
            drop(rx);
        }
        assert_eq!(pending.waiters.lock().unwrap().len(), 64);

        let _fresh_rx = pending.register("call-fresh".to_owned());
        let waiters = pending.waiters.lock().unwrap();
        assert_eq!(
            waiters.len(),
            2,
            "register must prune closed receivers once waiters.len() >= 64"
        );
        assert!(waiters.contains_key("call-live"));
        assert!(waiters.contains_key("call-fresh"));
    }

    #[tokio::test]
    async fn cancelling_in_flight_tool_invocations_cleans_up_pending_waiters() {
        let temp = tempfile::tempdir().expect("agent tools cancel tempdir");
        let home_dir = temp.path().join("home");
        let plugin_dir = temp.path().join("plugin");
        fs::create_dir_all(&home_dir).expect("home dir");

        // Never responds to `agent.tool.invoke`, keeping the future suspended in-flight.
        let js_source = r#"
            import { host } from "nsh";
            host.on("agent.tool.invoke", (_req) => {});
        "#;

        let (plugin_id, manifest) =
            seed_agent_tool_plugin(&home_dir, &plugin_dir, "acme.cancel-guard", js_source);

        let bridge = PluginAgentToolBridge::new(
            Some(home_dir.clone()),
            Arc::new(PluginSharedRuntimeState::default()),
            PluginKvStoreRegistry::new(),
            PluginDiagnosticsRegistry::new(),
            HostPolicyCeiling::default(),
        );
        let full_tool_name = bridge
            .list_exposed_tools()
            .into_iter()
            .map(|t| t.name)
            .next()
            .expect("exposed plugin tool registered");

        // Path 1 (live channel): drop/cancel while awaiting response removes waiter immediately.
        let (_live_engine, live_channel) =
            start_live_plugin_engine(&bridge, &home_dir, &manifest, js_source);
        bridge.register_live_channel(&plugin_id, live_channel.clone());
        let attach_deadline = std::time::Instant::now() + Duration::from_secs(3);
        while host_channel_is_detached(&live_channel) && std::time::Instant::now() < attach_deadline
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!host_channel_is_detached(&live_channel));

        let live_task = tokio::spawn({
            let bridge = bridge.clone();
            let tool = full_tool_name.clone();
            async move {
                bridge
                    .invoke_exposed_tool_with_timeout(tool, json!({}), Duration::from_secs(10))
                    .await
            }
        });
        let wait_deadline = std::time::Instant::now() + Duration::from_secs(3);
        while bridge.pending.waiters.lock().unwrap().is_empty()
            && std::time::Instant::now() < wait_deadline
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(bridge.pending.waiters.lock().unwrap().len(), 1);
        live_task.abort();
        let _ = live_task.await;
        assert!(
            bridge.pending.waiters.lock().unwrap().is_empty(),
            "cancelling live-channel invoke_exposed_tool_with_timeout must remove pending waiter"
        );

        // Path 2 (headless worker): cancel while in boot settle / waiting for response.
        bridge.unregister_live_channel(&plugin_id);
        let headless_task = tokio::spawn({
            let bridge = bridge.clone();
            let tool = full_tool_name;
            async move {
                bridge
                    .invoke_exposed_tool_with_timeout(tool, json!({}), Duration::from_secs(10))
                    .await
            }
        });
        let wait_deadline = std::time::Instant::now() + Duration::from_secs(3);
        while bridge.pending.waiters.lock().unwrap().is_empty()
            && std::time::Instant::now() < wait_deadline
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(bridge.pending.waiters.lock().unwrap().len(), 1);
        headless_task.abort();
        let _ = headless_task.await;
        assert!(
            bridge.pending.waiters.lock().unwrap().is_empty(),
            "cancelling headless-worker invocation must remove pending waiter"
        );
    }

    #[test]
    fn plugin_bundle_reader_rejects_oversized_and_symlink_files() {
        let temp = tempfile::tempdir().expect("bundle reader tempdir");

        let valid = temp.path().join("bundle.js");
        fs::write(&valid, "export default {};").expect("write valid bundle");
        assert_eq!(
            read_plugin_agent_tool_bundle(&valid, "ui/bundle.js").expect("valid bundle"),
            b"export default {};"
        );

        let oversized = temp.path().join("oversized.js");
        let oversized_file = fs::File::create(&oversized).expect("create oversized bundle");
        oversized_file
            .set_len((MAX_PLUGIN_AGENT_TOOL_BUNDLE_BYTES as u64) + 1)
            .expect("extend oversized bundle");
        drop(oversized_file);
        let oversized_err = read_plugin_agent_tool_bundle(&oversized, "ui/oversized.js")
            .expect_err("oversized bundle must fail");
        assert_eq!(oversized_err.code, "plugin_bundle_too_large");

        let dir_path = temp.path().join("dir-entry");
        fs::create_dir(&dir_path).expect("create dir");
        let dir_err = read_plugin_agent_tool_bundle(&dir_path, "ui/dir-entry")
            .expect_err("directory bundle must fail");
        assert_eq!(dir_err.code, "plugin_bundle_read_failed");

        #[cfg(unix)]
        {
            let link = temp.path().join("link.js");
            std::os::unix::fs::symlink(&valid, &link).expect("create symlink bundle");
            let link_err = read_plugin_agent_tool_bundle(&link, "ui/link.js")
                .expect_err("symlink bundle must fail");
            assert_eq!(link_err.code, "plugin_bundle_read_failed");
        }
    }

    #[test]
    fn load_plugin_hooks_enforces_size_cap_and_rejects_symlinks() {
        let temp = tempfile::tempdir().expect("hooks tempdir");
        let install_dir = temp.path().join("plugin");
        let hooks_dir = install_dir.join("hooks");
        fs::create_dir_all(&hooks_dir).expect("create hooks dir");

        let valid_rule = json!({
            "event": "session.completed",
            "toastMessage": "done"
        });
        fs::write(hooks_dir.join("valid.json"), valid_rule.to_string()).expect("write valid hook");

        // Oversized hook file (> MAX_HOOK_FILE_BYTES) must be ignored.
        let oversized_path = hooks_dir.join("oversized.json");
        let pad = " ".repeat(MAX_HOOK_FILE_BYTES as usize + 32);
        fs::write(
            &oversized_path,
            format!(r#"{{"event":"session.completed","toastMessage":"big"{pad}}}"#),
        )
        .expect("write oversized hook");

        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut hook_paths = vec![
            "hooks/valid.json".to_owned(),
            "hooks/oversized.json".to_owned(),
        ];

        #[cfg(unix)]
        {
            let outside = temp.path().join("outside-hook.json");
            fs::write(
                &outside,
                json!({
                    "event": "session.completed",
                    "toastMessage": "escaped"
                })
                .to_string(),
            )
            .expect("write outside hook");
            std::os::unix::fs::symlink(&outside, hooks_dir.join("symlink.json"))
                .expect("create symlink hook");
            hook_paths.push("hooks/symlink.json".to_owned());
        }

        let plugin_id = PluginId::parse("acme.hooks-bounds").expect("valid id");
        let manifest = PluginManifest {
            schema_version: PLUGIN_MANIFEST_SCHEMA_VERSION.to_owned(),
            api_version: Some("1".to_owned()),
            id: plugin_id.clone(),
            slug: plugin_id.slug().to_owned(),
            name: "Hooks Bounds".to_owned(),
            name_locales: BTreeMap::new(),
            version: "1.0.0".to_owned(),
            min_vibex_version: "0.2.0".to_owned(),
            nsh_runtime_version: Some("0.11.0".to_owned()),
            publisher: "acme".to_owned(),
            license: "MIT".to_owned(),
            description: "Hooks bounds test".to_owned(),
            description_locales: BTreeMap::new(),
            readme_locales: BTreeMap::new(),
            screenshots: Vec::new(),
            category: PluginCategory::NativeUi,
            tags: Vec::new(),
            icon: None,
            icon_light: None,
            icon_dark: None,
            homepage: None,
            repository: None,
            contributes: PluginContributes {
                hooks: hook_paths,
                ..Default::default()
            },
            capabilities: PluginCapabilities::default(),
        };

        let loaded = load_plugin_hooks(&install_dir, &manifest);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].toast_message.as_deref(), Some("done"));
    }
}
