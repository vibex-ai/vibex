//! Desktop `nsh(js)` Plugin Host — isolated QuickJS sandbox runtime,
//! `@vibex/api` capability-gated `HostChannel` router, redacted diagnostics,
//! local dev file watcher, and GPUI `PluginViewMount` error boundary.
//!
//! Strictly governed by `docs/specs/runtime/plugins.md` §5 and
//! `docs/specs/surfaces/plugins.md` §4.

pub mod agent_tools;
pub mod diagnostics;
pub mod http_proxy;
pub mod oauth;
pub mod router;
pub mod sandbox;
pub mod view;
pub mod watcher;

#[cfg(test)]
mod sandbox_tests;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_channel::mpsc::UnboundedSender;
use vibex_backend::BackendFacade;
use vibex_core::{InstalledPlugin, PluginId, PluginSlotKind, PluginSourceKind};

pub use agent_tools::{PendingAgentToolCalls, PluginAgentToolBridge, load_plugin_hooks};
pub use diagnostics::{
    PluginDiagnosticEntry, PluginDiagnosticLevel, PluginDiagnosticsRegistry,
    PluginDiagnosticsSnapshot, PluginRuntimeMetrics,
};
pub use router::{
    PluginHostContext, PluginKvStore, PluginSessionSnapshot, PluginSharedRuntimeState,
    PluginThemeSnapshot, PluginUiHostAction, PluginWorkspaceSnapshot, attach_vibex_host_channel,
};
pub use sandbox::{
    ALL_VIBEX_HOST_METHODS, EffectivePluginGrants, HostPolicyCeiling,
    PLUGIN_DEFAULT_MAX_FLOATING_WINDOWS, VerifiedOutboundUrl, build_sandboxed_bundle,
    inspect_plugin_outbound_url, plugin_sandbox_limits, resolve_confined_workspace_path,
};
pub use view::{
    PluginViewMount, PluginViewMountEvent, PluginViewMountState, ensure_nsh_js_ui_sets_registered,
};
pub use watcher::{PluginDevWatchEvent, PluginDevWatcher, evaluate_local_plugin_change};

/// Coordinates shared plugin host state, policy ceiling, diagnostics, KV
/// storage, and local dev watching across all desktop extension slots.
pub struct PluginHost {
    pub home_dir: Option<PathBuf>,
    pub policy_ceiling: HostPolicyCeiling,
    pub shared: Arc<PluginSharedRuntimeState>,
    pub diagnostics: PluginDiagnosticsRegistry,
    pub ui_tx: UnboundedSender<PluginUiHostAction>,
    pub dev_watcher: PluginDevWatcher,
    pub tool_bridge: Arc<PluginAgentToolBridge>,
}

impl PluginHost {
    pub fn new(
        home_dir: Option<PathBuf>,
        ui_tx: UnboundedSender<PluginUiHostAction>,
        watch_tx: UnboundedSender<PluginDevWatchEvent>,
    ) -> Self {
        let policy_ceiling = HostPolicyCeiling::default();
        let shared = Arc::new(PluginSharedRuntimeState::default());
        let diagnostics = PluginDiagnosticsRegistry::new();
        let tool_bridge = PluginAgentToolBridge::new(
            home_dir.clone(),
            shared.clone(),
            diagnostics.clone(),
            policy_ceiling.clone(),
        );
        Self {
            home_dir,
            policy_ceiling,
            shared,
            diagnostics,
            ui_tx,
            dev_watcher: PluginDevWatcher::start(watch_tx),
            tool_bridge,
        }
    }

    pub fn set_home_dir(&mut self, home_dir: Option<PathBuf>) {
        self.home_dir = home_dir.clone();
        self.tool_bridge.set_home_dir(home_dir);
    }

    /// Computes effective grants and constructs a [`PluginHostContext`] for a
    /// plugin view mount.
    pub fn build_context(
        &self,
        plugin: &InstalledPlugin,
        user_grants: &BTreeMap<String, bool>,
        slot: PluginSlotKind,
        view_id: String,
        backend: Option<Arc<BackendFacade>>,
        tokio_handle: Option<tokio::runtime::Handle>,
    ) -> (EffectivePluginGrants, Arc<PluginHostContext>) {
        self.tool_bridge
            .set_runtime_handles(backend.clone(), tokio_handle.clone());
        let grants = EffectivePluginGrants::compute(
            &plugin.manifest,
            user_grants,
            plugin.source_kind,
            &self.policy_ceiling,
        );
        let kv_store = Arc::new(PluginKvStore::open(
            self.home_dir.as_deref(),
            &plugin.plugin_id,
        ));
        let mut ctx = PluginHostContext::new(
            plugin.plugin_id.clone(),
            plugin.installed_version.clone(),
            slot,
            view_id,
            plugin.manifest.clone(),
            grants.clone(),
            self.shared.clone(),
            backend,
            tokio_handle,
            kv_store,
            self.diagnostics.clone(),
            Some(self.ui_tx.clone()),
        );
        ctx.home_dir = self.home_dir.clone();
        ctx.pending_tool_calls = Some(self.tool_bridge.pending());
        (grants, Arc::new(ctx))
    }

    /// Synchronizes local development directory watchers for all enabled
    /// `LocalDirectory` and `AiAuthored` plugins, unwatching any disabled or
    /// uninstalled plugins immediately.
    ///
    /// When `home_dir` is `None` (driving a remote/attached authority), all
    /// local watchers are stopped so remote `source_uri` paths can never watch
    /// directories on the client machine.
    pub fn sync_dev_watchers(&mut self, installed: &[InstalledPlugin]) {
        if self.home_dir.is_none() {
            self.dev_watcher
                .retain_plugins(&std::collections::HashSet::new());
            return;
        }
        let mut active_watch_ids = std::collections::HashSet::new();
        for plugin in installed {
            let watchable = matches!(
                plugin.source_kind,
                PluginSourceKind::LocalDirectory | PluginSourceKind::AiAuthored
            ) && plugin.lifecycle_state
                == vibex_core::PluginLifecycleState::Enabled;
            if watchable
                && let Some(dir) = plugin.source_uri.as_deref().map(Path::new)
                && dir.is_dir()
            {
                active_watch_ids.insert(plugin.plugin_id.as_str());
                self.dev_watcher.watch_plugin(
                    plugin.plugin_id.clone(),
                    dir.to_path_buf(),
                    plugin.manifest.clone(),
                );
            } else {
                self.dev_watcher.unwatch_plugin(&plugin.plugin_id);
            }
        }
        self.dev_watcher.retain_plugins(&active_watch_ids);
    }

    /// Resolves the on-disk asset directory for an installed plugin when running
    /// against a local runtime. Returns `None` while driving a remote authority.
    pub fn resolve_asset_dir(&self, plugin: &InstalledPlugin) -> Option<PathBuf> {
        let home = self.home_dir.as_deref()?;
        if matches!(
            plugin.source_kind,
            PluginSourceKind::LocalDirectory | PluginSourceKind::AiAuthored
        ) {
            return plugin
                .source_uri
                .as_deref()
                .map(PathBuf::from)
                .filter(|p| p.is_dir());
        }
        let store_dir = home
            .join("plugins")
            .join("store")
            .join(plugin.plugin_id.as_str())
            .join(&plugin.installed_version);
        store_dir.is_dir().then_some(store_dir)
    }

    pub fn diagnostics_snapshot(&self, plugin_id: &PluginId) -> PluginDiagnosticsSnapshot {
        self.diagnostics.snapshot(plugin_id)
    }
}
