//! Desktop `nsh(js)` Plugin Host — isolated QuickJS sandbox runtime,
//! `@vibex/api` capability-gated `HostChannel` router, redacted diagnostics,
//! local dev file watcher, and GPUI `PluginViewMount` error boundary.
//!
//! Strictly governed by `docs/specs/runtime/plugins.md` §5 and
//! `docs/specs/surfaces/plugins.md` §4.

pub mod agent_tools;
pub mod boot_sentinel;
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
pub use boot_sentinel::{
    BootSentinelOutcome, begin_boot_watch, clear_auto_safe_mode_flag, mark_boot_stable,
    was_auto_safe_mode_triggered,
};
pub use diagnostics::{
    PluginDiagnosticEntry, PluginDiagnosticLevel, PluginDiagnosticsRegistry,
    PluginDiagnosticsSnapshot, PluginRpcTraceEntry, PluginRuntimeMetrics,
};
pub use router::{
    PluginHostContext, PluginKvStore, PluginKvStoreRegistry, PluginSessionSnapshot,
    PluginSharedRuntimeState, PluginThemeSnapshot, PluginUiHostAction, PluginWorkspaceSnapshot,
    attach_vibex_host_channel,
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
    pub kv_stores: PluginKvStoreRegistry,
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
        let kv_stores = PluginKvStoreRegistry::new();
        let diagnostics = PluginDiagnosticsRegistry::new();
        let tool_bridge = PluginAgentToolBridge::new(
            home_dir.clone(),
            shared.clone(),
            kv_stores.clone(),
            diagnostics.clone(),
            policy_ceiling.clone(),
        );
        Self {
            home_dir,
            policy_ceiling,
            shared,
            kv_stores,
            diagnostics,
            ui_tx,
            dev_watcher: PluginDevWatcher::start(watch_tx),
            tool_bridge,
        }
    }

    pub fn set_home_dir(&mut self, home_dir: Option<PathBuf>) {
        if self.home_dir != home_dir {
            self.kv_stores.clear();
        }
        self.home_dir = home_dir.clone();
        self.tool_bridge.set_home_dir(home_dir);
    }

    pub fn evict_kv_store(&self, plugin_id: &PluginId) {
        self.kv_stores.evict_plugin(plugin_id);
    }

    pub fn clear_kv_stores(&self) {
        self.kv_stores.clear();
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
        let kv_store = self
            .kv_stores
            .get_or_open(self.home_dir.as_deref(), &plugin.plugin_id);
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use vibex_core::{
        PLUGIN_MANIFEST_SCHEMA_VERSION, PluginAutoUpdatePolicy, PluginCapabilities, PluginCategory,
        PluginContributes, PluginLifecycleState, PluginManifest, PluginTrustTier,
    };

    fn sample_installed_plugin(plugin_id: &str) -> InstalledPlugin {
        let id = PluginId::parse(plugin_id).expect("valid plugin id");
        let manifest = PluginManifest {
            schema_version: PLUGIN_MANIFEST_SCHEMA_VERSION.to_owned(),
            api_version: Some("1".to_owned()),
            id: id.clone(),
            slug: id.slug().to_owned(),
            name: "Host KV Test".to_owned(),
            name_locales: BTreeMap::new(),
            version: "1.0.0".to_owned(),
            min_vibex_version: "0.2.0".to_owned(),
            nsh_runtime_version: Some("0.11.0".to_owned()),
            publisher: "acme".to_owned(),
            license: "MIT".to_owned(),
            description: "Host KV sharing test".to_owned(),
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
            contributes: PluginContributes::default(),
            capabilities: PluginCapabilities {
                storage: true,
                ..Default::default()
            },
        };
        InstalledPlugin {
            plugin_id: id,
            slug: manifest.slug.clone(),
            display_name: manifest.name.clone(),
            source_kind: PluginSourceKind::LocalDirectory,
            trust_tier: PluginTrustTier::LocalDev,
            category: PluginCategory::NativeUi,
            lifecycle_state: PluginLifecycleState::Enabled,
            installed_version: manifest.version.clone(),
            pinned_version: None,
            auto_update_policy: PluginAutoUpdatePolicy::Manual,
            expose_tools_to_agents: false,
            idle_keep_forever: false,
            source_uri: None,
            created_by_session_id: None,
            active_content_sha256: "0".repeat(64),
            manifest,
            last_used_at_ms: None,
            last_error_code: None,
            last_error_message: None,
            installed_at_ms: 0,
            updated_at_ms: 0,
        }
    }

    #[test]
    fn plugin_host_shares_kv_store_across_views_and_tool_bridge_and_clears_on_home_switch() {
        let home_a = tempfile::tempdir().expect("home a");
        let home_b = tempfile::tempdir().expect("home b");
        let (ui_tx, _ui_rx) = futures_channel::mpsc::unbounded();
        let (watch_tx, _watch_rx) = futures_channel::mpsc::unbounded();
        let mut host = PluginHost::new(Some(home_a.path().to_path_buf()), ui_tx, watch_tx);
        let plugin = sample_installed_plugin("acme.host-kv");
        let grants = BTreeMap::from([("storage".to_owned(), true)]);

        let (_g1, ctx_rail) = host.build_context(
            &plugin,
            &grants,
            PluginSlotKind::RightRail,
            "rail".to_owned(),
            None,
            None,
        );
        let (_g2, ctx_tab) = host.build_context(
            &plugin,
            &grants,
            PluginSlotKind::WorkbenchTab,
            "tab".to_owned(),
            None,
            None,
        );
        let bridge_kv = host
            .tool_bridge
            .kv_stores()
            .get_or_open(Some(home_a.path()), &plugin.plugin_id);

        assert!(Arc::ptr_eq(&ctx_rail.kv_store, &ctx_tab.kv_store));
        assert!(Arc::ptr_eq(&ctx_rail.kv_store, &bridge_kv));

        ctx_rail
            .kv_store
            .set("shared_key".to_owned(), json!("from-rail"))
            .expect("set from rail");
        assert_eq!(bridge_kv.get("shared_key"), Some(json!("from-rail")));
        bridge_kv
            .set("tool_key".to_owned(), json!("from-tool"))
            .expect("set from tool");
        assert_eq!(ctx_tab.kv_store.get("tool_key"), Some(json!("from-tool")));

        // Switching authorities (home_dir) clears the registry so state cannot bleed.
        host.set_home_dir(Some(home_b.path().to_path_buf()));
        let (_g3, ctx_home_b) = host.build_context(
            &plugin,
            &grants,
            PluginSlotKind::RightRail,
            "rail".to_owned(),
            None,
            None,
        );
        assert!(!Arc::ptr_eq(&ctx_rail.kv_store, &ctx_home_b.kv_store));
        assert_eq!(ctx_home_b.kv_store.get("shared_key"), None);
    }
}
