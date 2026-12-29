//! Desktop GPUI controller for the Config Center `Plugins` tab.
//!
//! Owns host-side plugin marketplace state, asynchronous `PluginBackend`
//! invocations off the GPUI thread, proxied marketplace icon caching, native
//! folder/archive file pickers, and zero-restart desktop theme hot-reload and
//! live try-on coordination.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use gpui::{Context, PathPromptOptions, Task, Window};
use vibex_backend::MutationRequest;
use vibex_core::{
    InstalledPlugin, PluginAdvisory, PluginAutoUpdateRequest, PluginBatchIdsRequest,
    PluginCategory, PluginCheckReport, PluginDetailRequest, PluginDetailResponse, PluginId,
    PluginInstallInspectRequest, PluginInstallRequest, PluginLifecycleState,
    PluginLocalAttachRequest, PluginLocalCheckRequest, PluginMarketDetail,
    PluginMarketDetailRequest, PluginMarketEntry, PluginMarketSearchRequest, PluginMarketSortOrder,
    PluginPermissionsUpdateRequest, PluginPinVersionRequest, PluginPublishRequest,
    PluginPublisherDeviceAuthPollRequest, PluginPublisherDeviceAuthState, PluginSecretSetRequest,
    PluginSetEnabledRequest, PluginSettingsUpdateRequest, PluginSwitchVersionRequest,
    PluginThemePreviewRequest, PluginToolsExposedRequest, PluginTrustTier, PluginUninstallRequest,
    PluginUpdateCandidate, PluginUpdateRequest, PluginVisibility, PluginVisibilityRequest,
    PluginWithdrawVersionRequest, PublishedPluginsResponse,
};
use vibex_management_ui::bridge::{
    PendingPluginInstallReview, PluginCreateStarterTemplate, PluginDeviceAuthView,
    PluginDiagnosticLogItem, PluginKvPreviewItem, PluginPublishModalState, PluginRpcTraceItem,
    PluginRuntimeDiagnosticsView,
};
use vibex_management_ui::{
    ManagementCommand, PluginMarketSort, PluginThemePreviewBannerView, PluginsSlice, PluginsSubView,
};

use super::{
    ManagementCenter, ManagementEvent, PluginAuthoringDraft, management_locale_text,
    management_off_thread,
};
use crate::plugin_host::PluginDiagnosticsRegistry;

#[derive(Default)]
pub(super) struct PluginCenterHostState {
    pub initialized: bool,
    /// Monotonic generation bumped on every authority/instance switch so
    /// in-flight async callbacks from a previous instance are dropped.
    pub authority_generation: u64,
    pub diagnostics: Option<PluginDiagnosticsRegistry>,
    pub sub_view: PluginsSubView,
    pub loading: bool,
    pub busy_action: Option<String>,
    pub busy_plugin_id: Option<String>,
    pub busy_message: Option<String>,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub installed: Vec<InstalledPlugin>,
    pub advisories: Vec<PluginAdvisory>,
    pub idle_plugin_ids: Vec<PluginId>,
    pub update_candidates: Vec<PluginUpdateCandidate>,
    pub favorite_plugin_ids: BTreeSet<String>,
    pub favorites_path: Option<PathBuf>,
    pub market_entries: Vec<PluginMarketEntry>,
    pub market_total: usize,
    pub market_has_more: bool,
    pub market_next_cursor: Option<String>,
    pub market_catalog_generated_at_ms: Option<i64>,
    pub market_stale: bool,
    pub market_loading: bool,
    pub market_loading_more: bool,
    pub market_error: Option<String>,
    pub market_query_nonce: u64,
    pub market_query: String,
    pub market_category: Option<PluginCategory>,
    pub market_official_only: bool,
    pub market_sort: PluginMarketSort,
    pub market_generation: u64,
    pub selected_detail_id: Option<String>,
    pub installed_detail: Option<PluginDetailResponse>,
    pub market_detail: Option<PluginMarketDetail>,
    pub detail_loading: bool,
    pub install_review_nonce: u64,
    pub pending_install_review: Option<PendingPluginInstallReview>,
    pub pending_update_review: Option<PluginUpdateCandidate>,
    pub import_modal_open: bool,
    pub import_path_nonce: u64,
    pub import_path_seed: String,
    pub import_report: Option<PluginCheckReport>,
    pub published: Option<PublishedPluginsResponse>,
    pub published_loading: bool,
    pub theme_preview: Option<PluginThemePreviewBannerView>,
    pub create_ai_modal_open: bool,
    pub create_ai_draft_nonce: u64,
    pub create_ai_template_seed: PluginCreateStarterTemplate,
    pub create_ai_slug_seed: String,
    pub create_ai_name_seed: String,
    pub create_ai_parent_dir_nonce: u64,
    pub create_ai_parent_dir_seed: String,
    pub create_ai_validation_error: Option<String>,
    pub create_ai_conflict: Option<vibex_management_ui::bridge::PluginCreateConflictView>,
    pub device_auth: Option<PluginDeviceAuthView>,
    pub device_auth_poll_task: Option<Task<()>>,
    pub publish_modal: Option<PluginPublishModalState>,
    pub publish_modal_nonce: u64,
    pub publish_check_generation: u64,
    pub pending_publish_after_auth: Option<Option<String>>,
    pub icon_requested: BTreeSet<String>,
    pub icon_versions: BTreeMap<String, String>,
    pub installed_task: Option<Task<()>>,
    pub published_task: Option<Task<()>>,
    pub market_task: Option<Task<()>>,
    pub detail_task: Option<Task<()>>,
    pub action_task: Option<Task<()>>,
    pub cloud_assistant_accounts: Vec<vibex_core::CloudAssistantAccountView>,
}

impl PluginCenterHostState {
    /// Clears all authority-scoped plugin state while preserving host-level
    /// wiring (`diagnostics`, active `sub_view`) and monotonically bumping
    /// generation counters so in-flight responses from the previous authority
    /// cannot race into the newly bound authority.
    pub fn reset_for_instance_switch(&mut self) {
        let diagnostics = self.diagnostics.clone();
        let sub_view = self.sub_view;
        let favorite_plugin_ids = self.favorite_plugin_ids.clone();
        let favorites_path = self.favorites_path.clone();
        let next_authority_gen = self.authority_generation.wrapping_add(1);
        let next_market_gen = self.market_generation.wrapping_add(1);
        let next_query_nonce = self.market_query_nonce.wrapping_add(1);
        let next_review_nonce = self.install_review_nonce.wrapping_add(1);
        let next_import_nonce = self.import_path_nonce.wrapping_add(1);
        let next_publish_nonce = self.publish_modal_nonce.wrapping_add(1);
        let next_publish_check_gen = self.publish_check_generation.wrapping_add(1);
        let next_create_draft_nonce = self.create_ai_draft_nonce.wrapping_add(1);
        let next_create_parent_nonce = self.create_ai_parent_dir_nonce.wrapping_add(1);
        *self = Self {
            authority_generation: next_authority_gen,
            diagnostics,
            sub_view,
            favorite_plugin_ids,
            favorites_path,
            market_generation: next_market_gen,
            market_query_nonce: next_query_nonce,
            install_review_nonce: next_review_nonce,
            import_path_nonce: next_import_nonce,
            publish_modal_nonce: next_publish_nonce,
            publish_check_generation: next_publish_check_gen,
            create_ai_draft_nonce: next_create_draft_nonce,
            create_ai_parent_dir_nonce: next_create_parent_nonce,
            ..Self::default()
        };
    }
}

impl ManagementCenter {
    pub(crate) fn set_plugin_diagnostics(&mut self, diagnostics: PluginDiagnosticsRegistry) {
        self.plugins.diagnostics = Some(diagnostics);
    }

    pub(crate) fn open_plugin_diagnostics(&mut self, plugin_id: &PluginId, cx: &mut Context<Self>) {
        self.select_section(vibex_desktop_model::ManagementSection::Plugins, false, cx);
        self.plugins.sub_view = PluginsSubView::Installed;
        self.open_plugin_detail(plugin_id.as_str().to_owned(), false, cx);
    }

    pub(crate) fn open_plugin_connectors(
        &mut self,
        plugin_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.select_section(vibex_desktop_model::ManagementSection::Plugins, false, cx);
        if let Some(pid) = plugin_id.filter(|s| !s.trim().is_empty()) {
            self.plugins.sub_view = PluginsSubView::Installed;
            self.open_plugin_detail(pid, false, cx);
            self.run_check_plugin_updates(cx);
        } else {
            self.plugins.sub_view = PluginsSubView::Discover;
            self.plugins.selected_detail_id = None;
            self.plugins.installed_detail = None;
            self.plugins.market_detail = None;
            self.plugins.market_category = Some(PluginCategory::BotExtension);
            self.search_plugin_market(false, cx);
        }
        cx.notify();
    }

    pub(crate) fn start_plugin_oauth_for_connector(
        &mut self,
        plugin_id: String,
        cx: &mut Context<Self>,
    ) {
        self.run_connect_plugin_oauth(plugin_id, cx);
    }

    pub(crate) fn set_cloud_assistant_accounts(
        &mut self,
        accounts: Vec<vibex_core::CloudAssistantAccountView>,
        cx: &mut Context<Self>,
    ) {
        if self.plugins.cloud_assistant_accounts != accounts {
            self.plugins.cloud_assistant_accounts = accounts;
            cx.notify();
        }
    }

    pub(crate) fn reopen_create_plugin_with_ai(
        &mut self,
        draft: &PluginAuthoringDraft,
        cx: &mut Context<Self>,
    ) {
        self.select_section(vibex_desktop_model::ManagementSection::Plugins, false, cx);
        self.plugins.create_ai_draft_nonce = self.plugins.create_ai_draft_nonce.wrapping_add(1);
        self.plugins.create_ai_parent_dir_nonce =
            self.plugins.create_ai_parent_dir_nonce.wrapping_add(1);
        self.plugins.create_ai_template_seed = match draft.template {
            vibex_core::PluginStarterTemplate::NativeUi => PluginCreateStarterTemplate::NativeUi,
            vibex_core::PluginStarterTemplate::Theme => PluginCreateStarterTemplate::Theme,
            vibex_core::PluginStarterTemplate::Connector => PluginCreateStarterTemplate::Connector,
            vibex_core::PluginStarterTemplate::CloudAssistant => {
                PluginCreateStarterTemplate::CloudAssistant
            }
            vibex_core::PluginStarterTemplate::McpBundle => PluginCreateStarterTemplate::McpBundle,
        };
        self.plugins.create_ai_slug_seed = draft.slug.clone();
        self.plugins.create_ai_name_seed = draft.name.clone();
        self.plugins.create_ai_parent_dir_seed =
            draft.target_parent_dir.clone().unwrap_or_default();
        self.plugins.create_ai_validation_error = None;
        self.plugins.create_ai_conflict = None;
        self.plugins.create_ai_modal_open = true;
        self.plugins.error = None;
        cx.notify();
    }

    pub(crate) fn notify_plugin_authored(&mut self, reload_themes: bool, cx: &mut Context<Self>) {
        if reload_themes {
            self.reload_desktop_plugin_themes(None, cx);
        }
        self.refresh_plugins_installed(cx);
    }

    pub(crate) fn has_active_theme_preview(&self) -> bool {
        self.plugins.theme_preview.is_some()
    }

    fn plugin_favorites_dir(&self) -> Option<PathBuf> {
        self.local_home_dir
            .clone()
            .or_else(|| self.runtime.as_ref().map(|rt| rt.config().home_dir.clone()))
    }

    pub(super) fn ensure_plugin_favorites_loaded(&mut self) {
        if self.plugins.favorites_path.is_none() {
            let Some(base_dir) = self.plugin_favorites_dir() else {
                return;
            };
            let path = base_dir.join("management-plugin-favorites.json");
            if let Ok(bytes) =
                super::read_management_json_bounded(&path, super::MAX_MANAGEMENT_PREFS_JSON_BYTES)
                && let Ok(ids) = serde_json::from_slice::<Vec<String>>(&bytes)
            {
                self.plugins.favorite_plugin_ids = ids
                    .into_iter()
                    .map(|id| id.trim().to_owned())
                    .filter(|id| !id.is_empty())
                    .collect();
            }
            self.plugins.favorites_path = Some(path);
        }
    }

    fn save_plugin_favorites(&self) {
        let Some(path) = self.plugins.favorites_path.as_ref() else {
            return;
        };
        if let Ok(bytes) = serde_json::to_vec_pretty(
            &self
                .plugins
                .favorite_plugin_ids
                .iter()
                .cloned()
                .collect::<Vec<_>>(),
        ) {
            let _ = super::write_management_json_atomic(path, &bytes);
        }
    }

    fn toggle_plugin_favorite(&mut self, plugin_id: String, cx: &mut Context<Self>) {
        let normalized = plugin_id.trim().to_owned();
        if normalized.is_empty() {
            return;
        }
        self.ensure_plugin_favorites_loaded();
        if !self.plugins.favorite_plugin_ids.remove(&normalized) {
            self.plugins.favorite_plugin_ids.insert(normalized);
        }
        self.save_plugin_favorites();
        cx.notify();
    }

    pub(super) fn open_plugins_section(&mut self, cx: &mut Context<Self>) {
        self.plugins.error = None;
        self.ensure_plugin_favorites_loaded();
        self.refresh_plugins_installed(cx);
        if !self.plugins.initialized {
            self.plugins.initialized = true;
            self.search_plugin_market(false, cx);
            self.refresh_published_plugins(cx);
        } else if self.plugins.sub_view == PluginsSubView::Discover
            && self.plugins.market_entries.is_empty()
            && !self.plugins.market_loading
        {
            self.search_plugin_market(false, cx);
        }
    }

    pub(super) fn build_plugins_slice(&self) -> PluginsSlice {
        let p = &self.plugins;
        PluginsSlice {
            is_local_authority: self.runtime.is_some(),
            safe_mode: crate::is_safe_mode(),
            auto_safe_mode: crate::plugin_host::was_auto_safe_mode_triggered(),
            sub_view: p.sub_view,
            loading: p.loading,
            busy_action: p.busy_action.clone(),
            busy_plugin_id: p.busy_plugin_id.clone(),
            busy_message: p.busy_message.clone(),
            error: p.error.clone(),
            notice: p.notice.clone(),
            installed: p.installed.clone(),
            advisories: p.advisories.clone(),
            idle_plugin_ids: p.idle_plugin_ids.clone(),
            update_candidates: p.update_candidates.clone(),
            favorite_plugin_ids: p.favorite_plugin_ids.clone(),
            market_entries: p.market_entries.clone(),
            market_total: p.market_total,
            market_has_more: p.market_has_more,
            market_next_cursor: p.market_next_cursor.clone(),
            market_catalog_generated_at_ms: p.market_catalog_generated_at_ms,
            market_stale: p.market_stale,
            market_loading: p.market_loading,
            market_loading_more: p.market_loading_more,
            market_error: p.market_error.clone(),
            market_query_nonce: p.market_query_nonce,
            market_query_seed: p.market_query.clone(),
            market_category: p.market_category,
            market_official_only: p.market_official_only,
            market_sort: p.market_sort,
            selected_detail_id: p.selected_detail_id.clone(),
            installed_detail: p.installed_detail.clone(),
            market_detail: p.market_detail.clone(),
            detail_loading: p.detail_loading,
            pending_install_review: p.pending_install_review.clone(),
            pending_update_review: p.pending_update_review.clone(),
            import_modal_open: p.import_modal_open,
            import_path_nonce: p.import_path_nonce,
            import_path_seed: p.import_path_seed.clone(),
            import_report: p.import_report.clone(),
            published: p.published.clone(),
            published_loading: p.published_loading,
            theme_preview: p.theme_preview.clone(),
            runtime_diagnostics: p
                .selected_detail_id
                .as_deref()
                .and_then(|raw| PluginId::parse(raw).ok())
                .and_then(|pid| {
                    let snap = p.diagnostics.as_ref().map(|reg| reg.snapshot(&pid))?;
                    let kv_entries = self
                        .plugin_favorites_dir()
                        .and_then(|home| {
                            let svc = vibex_config_switch::PluginConfigService::new(
                                &home,
                                home.join("vibex.db"),
                            );
                            let list = svc
                                .plugin_kv_list(vibex_core::PluginKvListRequest {
                                    plugin_id: pid.clone(),
                                    prefix: None,
                                })
                                .ok()?;
                            let mut items = Vec::new();
                            for key in list.keys.into_iter().take(24) {
                                let raw_val = svc
                                    .plugin_kv_get(vibex_core::PluginKvGetRequest {
                                        plugin_id: pid.clone(),
                                        key: key.clone(),
                                    })
                                    .ok()
                                    .map(|v| v.to_string())
                                    .unwrap_or_else(|| "null".to_owned());
                                let redacted =
                                    crate::plugin_host::diagnostics::redact_diagnostic_text(
                                        &raw_val,
                                    );
                                let preview: String = if redacted.chars().count() > 140 {
                                    let mut s: String = redacted.chars().take(140).collect();
                                    s.push('…');
                                    s
                                } else {
                                    redacted
                                };
                                items.push(PluginKvPreviewItem {
                                    key,
                                    value_preview: preview,
                                });
                            }
                            Some(items)
                        })
                        .unwrap_or_default();
                    Some(PluginRuntimeDiagnosticsView {
                        active_mounts: snap.metrics.active_mounts,
                        total_mounts: snap.metrics.total_mounts,
                        rpc_allowed_count: snap.metrics.rpc_allowed_count,
                        rpc_denied_count: snap.metrics.rpc_denied_count,
                        error_count: snap.metrics.error_count,
                        reload_count: snap.metrics.reload_count,
                        last_error: snap.metrics.last_error,
                        warm_worker_active: snap.metrics.warm_worker_active,
                        warm_worker_hits: snap.metrics.warm_worker_hits,
                        warm_worker_misses: snap.metrics.warm_worker_misses,
                        recent_logs: snap
                            .entries
                            .into_iter()
                            .map(|e| PluginDiagnosticLogItem {
                                timestamp_ms: e.timestamp_ms,
                                level: e.level.tag().to_owned(),
                                source: e.source,
                                code: e.code,
                                message: e.message,
                            })
                            .collect(),
                        rpc_traces: snap
                            .rpc_traces
                            .into_iter()
                            .map(|t| PluginRpcTraceItem {
                                timestamp_ms: t.timestamp_ms,
                                method: t.method,
                                status: t.status,
                                duration_ms: t.duration_ms,
                                summary: t.summary,
                            })
                            .collect(),
                        kv_entries,
                    })
                }),
            create_ai_modal_open: p.create_ai_modal_open,
            create_ai_default_parent_dir: self.default_plugin_dev_dir_display(),
            create_ai_draft_nonce: p.create_ai_draft_nonce,
            create_ai_template_seed: p.create_ai_template_seed,
            create_ai_slug_seed: p.create_ai_slug_seed.clone(),
            create_ai_name_seed: p.create_ai_name_seed.clone(),
            create_ai_parent_dir_nonce: p.create_ai_parent_dir_nonce,
            create_ai_parent_dir_seed: p.create_ai_parent_dir_seed.clone(),
            create_ai_validation_error: p.create_ai_validation_error.clone(),
            create_ai_conflict: p.create_ai_conflict.clone(),
            device_auth: p.device_auth.clone(),
            publish_modal: p.publish_modal.clone(),
            cloud_assistant_accounts: p.cloud_assistant_accounts.clone(),
        }
    }

    pub(super) fn plugins_nav_counts(&self) -> (usize, bool) {
        let enabled = self
            .plugins
            .installed
            .iter()
            .filter(|p| p.lifecycle_state == PluginLifecycleState::Enabled)
            .count();
        let attention = !self.plugins.update_candidates.is_empty()
            || self.plugins.installed.iter().any(|p| {
                matches!(
                    p.lifecycle_state,
                    PluginLifecycleState::DisabledByAdvisory
                        | PluginLifecycleState::PendingApproval
                        | PluginLifecycleState::Error
                )
            });
        (enabled, attention)
    }

    pub(super) fn handle_nsh_plugin_command(
        &mut self,
        cmd: ManagementCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<ManagementCommand> {
        match cmd {
            ManagementCommand::SetPluginsSubView { sub_view } => {
                self.plugins.sub_view = sub_view;
                self.plugins.error = None;
                self.plugins.notice = None;
                match sub_view {
                    PluginsSubView::Discover => {
                        if self.plugins.market_entries.is_empty() && !self.plugins.market_loading {
                            self.search_plugin_market(false, cx);
                        }
                    }
                    PluginsSubView::Installed => self.refresh_plugins_installed(cx),
                    PluginsSubView::Published => self.refresh_published_plugins(cx),
                }
                cx.notify();
                None
            }
            ManagementCommand::RefreshPluginsInstalled => {
                self.refresh_plugins_installed(cx);
                None
            }
            ManagementCommand::RefreshPublishedPlugins => {
                self.refresh_published_plugins(cx);
                None
            }
            ManagementCommand::SearchPluginMarket {
                query,
                category,
                official_only,
                sort,
            } => {
                self.plugins.market_query = query;
                self.plugins.market_category = category;
                self.plugins.market_official_only = official_only;
                self.plugins.market_sort = sort;
                self.search_plugin_market(false, cx);
                None
            }
            ManagementCommand::RefreshPluginMarket => {
                self.invalidate_plugin_icon_cache(None);
                self.refresh_plugins_installed(cx);
                self.search_plugin_market_inner(false, true, cx);
                None
            }
            ManagementCommand::LoadMorePluginMarket => {
                self.search_plugin_market(true, cx);
                None
            }
            ManagementCommand::TogglePluginFavorite { plugin_id } => {
                self.toggle_plugin_favorite(plugin_id, cx);
                None
            }
            ManagementCommand::OpenPluginDetail {
                plugin_id,
                from_market,
            } => {
                self.open_plugin_detail(plugin_id, from_market, cx);
                None
            }
            ManagementCommand::ClosePluginDetail => {
                self.plugins.selected_detail_id = None;
                self.plugins.installed_detail = None;
                self.plugins.market_detail = None;
                self.plugins.detail_loading = false;
                cx.notify();
                None
            }
            ManagementCommand::OpenPluginImportModal => {
                self.plugins.import_modal_open = true;
                self.plugins.import_report = None;
                cx.notify();
                None
            }
            ManagementCommand::ClosePluginImportModal => {
                self.plugins.import_modal_open = false;
                self.plugins.import_report = None;
                cx.notify();
                None
            }
            ManagementCommand::PickLocalPluginFolder => {
                self.pick_local_plugin_path(true, cx);
                None
            }
            ManagementCommand::PickLocalPluginArchive => {
                self.pick_local_plugin_path(false, cx);
                None
            }
            ManagementCommand::CheckLocalPlugin { directory } => {
                self.run_check_local_plugin(directory, cx);
                None
            }
            ManagementCommand::AttachLocalPlugin { directory } => {
                self.run_attach_local_plugin(directory, cx);
                None
            }
            ManagementCommand::RequestPluginInstall {
                plugin_id,
                version,
                source_uri,
                apply_theme,
            } => {
                self.run_inspect_plugin_install(plugin_id, version, source_uri, apply_theme, cx);
                None
            }
            ManagementCommand::ClosePluginInstallReview => {
                self.plugins.pending_install_review = None;
                cx.notify();
                None
            }
            ManagementCommand::InstallPlugin {
                plugin_id,
                version,
                source_uri,
                approved_permissions,
                apply_theme,
            } => {
                self.plugins.pending_install_review = None;
                self.run_install_plugin(
                    plugin_id,
                    version,
                    source_uri,
                    approved_permissions,
                    apply_theme,
                    cx,
                );
                None
            }
            ManagementCommand::SetPluginEnabled { plugin_id, enabled } => {
                self.run_set_plugin_enabled(plugin_id, enabled, cx);
                None
            }
            ManagementCommand::SetPluginToolsExposed { plugin_id, expose } => {
                self.run_set_plugin_tools_exposed(plugin_id, expose, cx);
                None
            }
            ManagementCommand::SetPluginAutoUpdate { plugin_id, policy } => {
                self.run_set_plugin_auto_update(plugin_id, policy, cx);
                None
            }
            ManagementCommand::SavePluginSettings { plugin_id, values } => {
                self.run_save_plugin_settings(plugin_id, values, cx);
                None
            }
            ManagementCommand::SavePluginSecret {
                plugin_id,
                setting_key,
                plaintext_value,
            } => {
                self.run_save_plugin_secret(plugin_id, setting_key, plaintext_value, cx);
                None
            }
            ManagementCommand::ConnectPluginOAuth { plugin_id } => {
                self.run_connect_plugin_oauth(plugin_id, cx);
                None
            }
            ManagementCommand::DisconnectPluginOAuth { plugin_id } => {
                self.run_disconnect_plugin_oauth(plugin_id, cx);
                None
            }
            ManagementCommand::SetPluginPermissions { plugin_id, grants } => {
                self.run_set_plugin_permissions(plugin_id, grants, cx);
                None
            }
            ManagementCommand::CheckPluginUpdates => {
                self.run_check_plugin_updates(cx);
                None
            }
            ManagementCommand::OpenPluginUpdateReview { plugin_id } => {
                self.plugins.pending_update_review = self
                    .plugins
                    .update_candidates
                    .iter()
                    .find(|c| c.plugin_id.as_str() == plugin_id)
                    .cloned();
                cx.notify();
                None
            }
            ManagementCommand::ClosePluginUpdateReview => {
                self.plugins.pending_update_review = None;
                cx.notify();
                None
            }
            ManagementCommand::ApplyPluginUpdate {
                plugin_id,
                target_version,
                approved_new_permissions,
            } => {
                self.run_apply_plugin_update(
                    plugin_id,
                    target_version,
                    approved_new_permissions,
                    cx,
                );
                None
            }
            ManagementCommand::SwitchPluginVersion {
                plugin_id,
                target_version,
                approved_new_permissions,
            } => {
                self.run_switch_plugin_version(
                    plugin_id,
                    target_version,
                    approved_new_permissions,
                    cx,
                );
                None
            }
            ManagementCommand::PinPluginVersion {
                plugin_id,
                pinned_version,
            } => {
                self.run_pin_plugin_version(plugin_id, pinned_version, cx);
                None
            }
            ManagementCommand::UninstallPlugin {
                plugin_id,
                purge_settings,
            } => {
                self.run_uninstall_plugin(plugin_id, purge_settings, cx);
                None
            }
            ManagementCommand::MarkPluginsKept { plugin_ids } => {
                self.run_mark_plugins_kept(plugin_ids, cx);
                None
            }
            ManagementCommand::BatchDisablePlugins { plugin_ids } => {
                self.run_batch_disable_plugins(plugin_ids, cx);
                None
            }
            ManagementCommand::BatchUninstallPlugins { plugin_ids } => {
                self.run_batch_uninstall_plugins(plugin_ids, cx);
                None
            }
            ManagementCommand::TryPluginTheme {
                plugin_id,
                theme_slug,
            } => {
                self.run_try_plugin_theme(plugin_id, theme_slug, window, cx);
                None
            }
            ManagementCommand::ApplyPluginTheme { plugin_id } => {
                self.run_apply_plugin_theme(plugin_id, cx);
                None
            }
            ManagementCommand::RevertPluginThemePreview => {
                self.revert_plugin_theme_preview(Some(window), cx);
                None
            }
            ManagementCommand::OpenPluginView { plugin_id, view_id } => {
                cx.emit(ManagementEvent::OpenPluginView { plugin_id, view_id });
                None
            }
            ManagementCommand::OpenConnectCloudAssistant { connector_id } => {
                cx.emit(ManagementEvent::OpenConnectCloudAssistant { connector_id });
                None
            }
            ManagementCommand::StartCreatePluginWithAi => {
                self.plugins.create_ai_draft_nonce =
                    self.plugins.create_ai_draft_nonce.wrapping_add(1);
                self.plugins.create_ai_parent_dir_nonce =
                    self.plugins.create_ai_parent_dir_nonce.wrapping_add(1);
                self.plugins.create_ai_template_seed = PluginCreateStarterTemplate::NativeUi;
                self.plugins.create_ai_slug_seed.clear();
                self.plugins.create_ai_name_seed.clear();
                self.plugins.create_ai_parent_dir_seed.clear();
                self.plugins.create_ai_validation_error = None;
                self.plugins.create_ai_conflict = None;
                self.plugins.create_ai_modal_open = true;
                self.plugins.error = None;
                cx.notify();
                None
            }
            ManagementCommand::CloseCreatePluginWithAi => {
                self.plugins.create_ai_modal_open = false;
                self.plugins.create_ai_validation_error = None;
                self.plugins.create_ai_conflict = None;
                cx.notify();
                None
            }
            ManagementCommand::PickCreatePluginParentFolder => {
                self.pick_create_plugin_parent_folder(cx);
                None
            }
            ManagementCommand::ClearCreatePluginStatus => {
                if self.plugins.create_ai_validation_error.is_some()
                    || self.plugins.create_ai_conflict.is_some()
                {
                    self.plugins.create_ai_validation_error = None;
                    self.plugins.create_ai_conflict = None;
                    cx.notify();
                }
                None
            }
            ManagementCommand::EnterPluginAuthoringMode {
                template,
                slug,
                name,
                parent_dir,
                reuse_existing_dir,
            } => {
                self.enter_plugin_authoring_mode(
                    template,
                    slug,
                    name,
                    parent_dir,
                    reuse_existing_dir,
                    cx,
                );
                None
            }
            ManagementCommand::StartPublisherDeviceAuth => {
                self.run_start_publisher_device_auth(cx);
                None
            }
            ManagementCommand::PollPublisherDeviceAuth { device_code_id } => {
                self.run_poll_publisher_device_auth_once(device_code_id, cx);
                None
            }
            ManagementCommand::CancelPublisherDeviceAuth => {
                self.plugins.device_auth = None;
                self.plugins.device_auth_poll_task = None;
                self.plugins.pending_publish_after_auth = None;
                cx.notify();
                None
            }
            ManagementCommand::SignOutPublisher => {
                self.run_sign_out_publisher(cx);
                None
            }
            ManagementCommand::OpenPluginPublishModal { source_dir } => {
                self.open_plugin_publish_modal(source_dir, cx);
                None
            }
            ManagementCommand::ClosePluginPublishModal => {
                self.plugins.publish_modal = None;
                cx.notify();
                None
            }
            ManagementCommand::PickPublishPluginFolder => {
                self.pick_publish_plugin_folder(cx);
                None
            }
            ManagementCommand::CheckPublishPluginFolder { directory } => {
                self.run_check_publish_plugin_folder(directory, cx);
                None
            }
            ManagementCommand::ConfirmPublishPlugin {
                source_dir,
                visibility,
                release_notes,
                submit_registry_pr,
            } => {
                self.run_confirm_publish_plugin(
                    source_dir,
                    visibility,
                    release_notes,
                    submit_registry_pr,
                    cx,
                );
                None
            }
            ManagementCommand::SetPublishedPluginVisibility {
                plugin_id,
                visibility,
            } => {
                self.run_set_published_visibility(plugin_id, visibility, cx);
                None
            }
            ManagementCommand::WithdrawPublishedPluginVersion { plugin_id, version } => {
                self.run_withdraw_published_version(plugin_id, version, cx);
                None
            }
            ManagementCommand::RevealLocalPluginFolder { directory } => {
                let path = PathBuf::from(directory.trim());
                if path.exists() {
                    if let Err(err) = crate::platform::reveal_path_in_file_manager(&path) {
                        self.plugins.error = Some(err.message);
                    }
                } else {
                    self.plugins.error = Some(
                        management_locale_text(
                            "Local plugin directory no longer exists",
                            "本地插件目录已不存在",
                            "本機外掛資料夾已不存在",
                        )
                        .to_owned(),
                    );
                }
                cx.notify();
                None
            }
            ManagementCommand::ReloadLocalPlugin {
                plugin_id,
                directory,
            } => {
                self.run_reload_local_plugin(plugin_id, directory, cx);
                None
            }
            ManagementCommand::CopyPluginDiagnostics { payload, .. } => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(payload));
                self.plugins.notice = Some(
                    management_locale_text(
                        "Copied plugin diagnostics to clipboard",
                        "已复制插件诊断信息到剪贴板",
                        "已複製外掛診斷資訊到剪貼簿",
                    )
                    .to_owned(),
                );
                cx.notify();
                None
            }
            ManagementCommand::ClearPluginDiagnostics { plugin_id } => {
                if let (Some(registry), Ok(parsed_id)) = (
                    self.plugins.diagnostics.as_ref(),
                    PluginId::parse(plugin_id.clone()),
                ) {
                    registry.clear(&parsed_id);
                    self.plugins.notice = Some(
                        management_locale_text(
                            "Cleared plugin diagnostics logs",
                            "已清空插件诊断日志",
                            "已清除外掛診斷日誌",
                        )
                        .to_owned(),
                    );
                }
                cx.notify();
                None
            }
            ManagementCommand::SimulatePluginWebhook { plugin_id, hook_id } => {
                self.run_simulate_plugin_webhook(plugin_id, hook_id, cx);
                None
            }
            ManagementCommand::FilterMarketByPublisher { publisher } => {
                self.plugins.selected_detail_id = None;
                self.plugins.installed_detail = None;
                self.plugins.market_detail = None;
                self.plugins.detail_loading = false;
                self.plugins.sub_view = PluginsSubView::Discover;
                self.plugins.market_query = publisher;
                self.plugins.market_query_nonce = self.plugins.market_query_nonce.wrapping_add(1);
                self.plugins.market_category = None;
                self.plugins.market_official_only = false;
                self.search_plugin_market(false, cx);
                cx.notify();
                None
            }
            ManagementCommand::ExitPluginSafeMode => {
                if let Some(home_dir) = self.plugin_theme_home_dir() {
                    crate::plugin_host::mark_boot_stable(&home_dir);
                }
                crate::disable_safe_mode();
                self.reload_desktop_plugin_themes(Some(window), cx);
                self.refresh_plugins_installed(cx);
                self.plugins.notice = Some(
                    management_locale_text(
                        "Exited Safe Mode and reloaded enabled plugins",
                        "已退出安全模式并重新加载已启用的插件",
                        "已退出安全模式並重新載入已啟用的外掛",
                    )
                    .to_owned(),
                );
                cx.notify();
                None
            }
            other => Some(other),
        }
    }

    fn set_plugin_busy(
        &mut self,
        action: impl Into<String>,
        plugin_id: Option<String>,
        message: impl Into<String>,
    ) {
        self.plugins.busy_action = Some(action.into());
        self.plugins.busy_plugin_id = plugin_id;
        self.plugins.busy_message = Some(message.into());
        self.plugins.error = None;
    }

    fn clear_plugin_busy(&mut self) {
        self.plugins.busy_action = None;
        self.plugins.busy_plugin_id = None;
        self.plugins.busy_message = None;
    }

    fn resolve_plugin_display_name(&self, plugin_id: &str) -> String {
        self.plugins
            .installed
            .iter()
            .find(|p| p.plugin_id.as_str() == plugin_id)
            .map(|p| p.display_name.clone())
            .or_else(|| {
                self.plugins
                    .market_entries
                    .iter()
                    .find(|e| e.plugin_id.as_str() == plugin_id)
                    .map(|e| e.name.clone())
            })
            .or_else(|| {
                self.plugins
                    .market_detail
                    .as_ref()
                    .filter(|d| d.entry.plugin_id.as_str() == plugin_id)
                    .map(|d| d.entry.name.clone())
            })
            .or_else(|| {
                self.plugins.published.as_ref().and_then(|p| {
                    p.plugins
                        .iter()
                        .find(|item| item.plugin_id.as_str() == plugin_id)
                        .map(|item| item.name.clone())
                })
            })
            .unwrap_or_else(|| plugin_id.to_owned())
    }

    fn plugin_theme_home_dir(&self) -> Option<std::path::PathBuf> {
        self.runtime
            .as_ref()
            .map(|r| r.config().home_dir.clone())
            .or_else(|| self.local_home_dir.clone())
    }

    fn reload_desktop_plugin_themes(&self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if let Some(runtime) = self.runtime.as_ref() {
            let home_dir = runtime.config().home_dir.clone();
            crate::theme::reapply_installed_themes(&home_dir, window, cx);
            cx.emit(ManagementEvent::PluginsCatalogChanged);
            cx.emit(ManagementEvent::ThemeAppearanceChanged);
            return;
        }
        if let (Some(backend), Some(local_home)) =
            (self.backend.clone(), self.local_home_dir.clone())
        {
            let generation = self.plugins.authority_generation;
            cx.spawn(async move |this, cx| {
                let payloads = management_off_thread(cx, async move {
                    backend.plugin().list_enabled_plugin_themes().await
                })
                .await;
                let _ = this.update(cx, |this, cx| {
                    if this.plugins.authority_generation != generation {
                        return;
                    }
                    if let Ok(payloads) = payloads {
                        crate::theme::reapply_remote_plugin_themes(&local_home, payloads, None, cx);
                    }
                    cx.emit(ManagementEvent::PluginsCatalogChanged);
                    cx.emit(ManagementEvent::ThemeAppearanceChanged);
                });
            })
            .detach();
            return;
        }
        cx.emit(ManagementEvent::PluginsCatalogChanged);
        cx.emit(ManagementEvent::ThemeAppearanceChanged);
    }

    pub(crate) fn apply_background_plugin_governance(
        &mut self,
        pending_candidates: Vec<PluginUpdateCandidate>,
        refresh_installed: bool,
        cx: &mut Context<Self>,
    ) {
        self.plugins.update_candidates = pending_candidates;
        if refresh_installed {
            self.refresh_plugins_installed(cx);
        }
        cx.notify();
    }

    /// Re-syncs Config Center's Plugins view (and Layer-1 MCP/Skills/Prompts
    /// snapshot when already loaded) in response to a runtime or remote
    /// `PluginsChanged` event.
    pub(crate) fn refresh_plugins_from_runtime_event(
        &mut self,
        refresh_catalog: bool,
        cx: &mut Context<Self>,
    ) {
        if self.plugins.initialized
            || !self.plugins.installed.is_empty()
            || self.plugins.selected_detail_id.is_some()
        {
            self.refresh_plugins_installed(cx);
            if let Some(selected_id) = self.plugins.selected_detail_id.clone()
                && self.plugins.installed_detail.is_some()
            {
                self.refresh_selected_plugin_detail_silently(&selected_id, cx);
            }
        }
        if refresh_catalog && self.details_ready {
            self.refresh(cx);
        }
    }

    fn refresh_selected_plugin_detail_silently(
        &mut self,
        plugin_id_str: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(plugin_id) = PluginId::parse(plugin_id_str.to_owned()) else {
            return;
        };
        let target_id = plugin_id_str.to_owned();
        let auth_gen = self.plugins.authority_generation;
        self.plugins.detail_task = Some(cx.spawn(async move |this, cx| {
            let detail = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .get_plugin_detail(PluginDetailRequest { plugin_id })
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.plugins.authority_generation != auth_gen
                    || this.plugins.selected_detail_id.as_deref() != Some(target_id.as_str())
                {
                    return;
                }
                match detail {
                    Ok(resp) => {
                        this.plugins.installed_detail = Some(resp);
                    }
                    Err(_) => {
                        this.plugins.installed_detail = None;
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn refresh_plugins_installed(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let auth_gen = self.plugins.authority_generation;
        self.plugins.loading = true;
        cx.notify();
        self.plugins.installed_task = Some(cx.spawn(async move |this, cx| {
            let result = management_off_thread(cx, async move {
                backend.plugin().list_installed_plugins().await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.plugins.authority_generation != auth_gen {
                    return;
                }
                this.plugins.loading = false;
                match result {
                    Ok(resp) => {
                        let mut installed_ids = Vec::with_capacity(resp.plugins.len());
                        for p in &resp.plugins {
                            let pid_str = p.plugin_id.as_str().to_owned();
                            let ver_sig =
                                format!("inst:{}:{}", p.installed_version, p.active_content_sha256);
                            if this
                                .plugins
                                .icon_versions
                                .get(&pid_str)
                                .is_some_and(|prev| prev != &ver_sig)
                            {
                                this.invalidate_plugin_icon_cache(Some(&pid_str));
                            }
                            this.plugins.icon_versions.insert(pid_str, ver_sig);
                            installed_ids.push(p.plugin_id.clone());
                        }
                        this.plugins.installed = resp.plugins;
                        this.plugins.advisories = resp.advisories;
                        this.plugins.idle_plugin_ids = resp.idle_plugin_ids;
                        this.fetch_plugin_market_icons(installed_ids, cx);
                    }
                    Err(err) => {
                        this.plugins.error = Some(err.message);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn refresh_published_plugins(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let auth_gen = self.plugins.authority_generation;
        self.plugins.published_loading = true;
        cx.notify();
        self.plugins.published_task = Some(cx.spawn(async move |this, cx| {
            let result = management_off_thread(cx, async move {
                backend.plugin().list_my_published_plugins().await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.plugins.authority_generation != auth_gen {
                    return;
                }
                this.plugins.published_loading = false;
                match result {
                    Ok(resp) => {
                        this.plugins.published = Some(resp);
                    }
                    Err(err) => {
                        if this.plugins.sub_view == PluginsSubView::Published {
                            this.plugins.error = Some(err.message);
                        }
                    }
                }
                cx.notify();
            });
        }));
    }

    fn search_plugin_market(&mut self, append: bool, cx: &mut Context<Self>) {
        self.search_plugin_market_inner(append, false, cx);
    }

    pub(super) fn search_plugin_market_inner(
        &mut self,
        append: bool,
        force_refresh: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if append && (!self.plugins.market_has_more || self.plugins.market_loading_more) {
            return;
        }
        let auth_gen = self.plugins.authority_generation;
        self.plugins.market_generation = self.plugins.market_generation.wrapping_add(1);
        let generation = self.plugins.market_generation;
        if append {
            self.plugins.market_loading_more = true;
        } else {
            self.plugins.market_loading = true;
            self.plugins.market_error = None;
        }
        let request = PluginMarketSearchRequest {
            query: self.plugins.market_query.clone(),
            category: self.plugins.market_category,
            trust_tier: None,
            trust_tiers: if self.plugins.market_official_only {
                vec![PluginTrustTier::Official, PluginTrustTier::Verified]
            } else {
                Vec::new()
            },
            publisher: None,
            sort: match self.plugins.market_sort {
                PluginMarketSort::Popular => PluginMarketSortOrder::Popular,
                PluginMarketSort::RecentlyUpdated => PluginMarketSortOrder::RecentlyUpdated,
                PluginMarketSort::Newest => PluginMarketSortOrder::Newest,
            },
            limit: 24,
            offset: 0,
            cursor: if append {
                self.plugins.market_next_cursor.clone()
            } else {
                None
            },
            force_refresh,
        };
        let is_remote = self.runtime.is_none();
        let requested_category = request.category;
        let fallback_request = PluginMarketSearchRequest {
            category: None,
            limit: 50,
            offset: 0,
            cursor: None,
            ..request.clone()
        };
        cx.notify();
        self.plugins.market_task = Some(cx.spawn(async move |this, cx| {
            let result = management_off_thread(cx, async move {
                match backend.plugin().search_plugin_market(request).await {
                    Ok(resp) => Ok(resp),
                    Err(err)
                        if should_fallback_remote_market_category(
                            is_remote,
                            requested_category,
                            &err,
                        ) =>
                    {
                        let target_cat = requested_category.unwrap_or(PluginCategory::Other);
                        let mut merged = backend
                            .plugin()
                            .search_plugin_market(fallback_request.clone())
                            .await?;
                        let mut pages = 1usize;
                        while merged.has_more && pages < 4 {
                            let Some(cursor) = merged.next_cursor.clone() else {
                                break;
                            };
                            let next_req = PluginMarketSearchRequest {
                                cursor: Some(cursor),
                                ..fallback_request.clone()
                            };
                            let Ok(next_page) =
                                backend.plugin().search_plugin_market(next_req).await
                            else {
                                break;
                            };
                            merged.entries.extend(next_page.entries);
                            merged.has_more = next_page.has_more;
                            merged.next_cursor = next_page.next_cursor;
                            pages += 1;
                        }
                        Ok(filter_market_search_response_for_category(
                            merged, target_cat,
                        ))
                    }
                    Err(err) => Err(err),
                }
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.plugins.authority_generation != auth_gen
                    || this.plugins.market_generation != generation
                {
                    return;
                }
                this.plugins.market_loading = false;
                this.plugins.market_loading_more = false;
                match result {
                    Ok(resp) => {
                        let mut ids_to_fetch = Vec::with_capacity(resp.entries.len());
                        for e in &resp.entries {
                            let pid_str = e.plugin_id.as_str().to_owned();
                            let installed_present = this
                                .plugins
                                .installed
                                .iter()
                                .any(|p| p.plugin_id == e.plugin_id);
                            if !installed_present {
                                let ver_sig = format!("mkt:{}", e.latest_version);
                                if this
                                    .plugins
                                    .icon_versions
                                    .get(&pid_str)
                                    .is_some_and(|prev| prev != &ver_sig)
                                {
                                    this.invalidate_plugin_icon_cache(Some(&pid_str));
                                }
                                this.plugins.icon_versions.insert(pid_str, ver_sig);
                            }
                            ids_to_fetch.push(e.plugin_id.clone());
                        }
                        if append {
                            this.plugins.market_entries.extend(resp.entries);
                        } else {
                            this.plugins.market_entries = resp.entries;
                        }
                        this.plugins.market_total = resp.total_matches;
                        this.plugins.market_has_more = resp.has_more;
                        this.plugins.market_next_cursor = resp.next_cursor;
                        this.plugins.market_catalog_generated_at_ms = resp.catalog_generated_at_ms;
                        this.plugins.market_stale = resp.catalog_stale;
                        this.plugins.market_error = None;
                        this.fetch_plugin_market_icons(ids_to_fetch, cx);
                    }
                    Err(err) => {
                        this.plugins.market_error = Some(err.message);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn invalidate_plugin_icon_cache(&mut self, plugin_id: Option<&str>) {
        if let Some(pid) = plugin_id {
            let base = format!("plugin:{pid}");
            let light = format!("{base}:light");
            let dark = format!("{base}:dark");
            self.plugins.icon_requested.remove(&base);
            self.nsh.market_icon_data_uris.remove(&base);
            self.nsh.market_icon_data_uris.remove(&light);
            self.nsh.market_icon_data_uris.remove(&dark);
        } else {
            self.plugins.icon_requested.clear();
            self.plugins.icon_versions.clear();
            self.nsh
                .market_icon_data_uris
                .retain(|k, _| !k.starts_with("plugin:"));
        }
    }

    fn fetch_plugin_market_icons(&mut self, plugin_ids: Vec<PluginId>, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let auth_gen = self.plugins.authority_generation;
        for plugin_id in plugin_ids {
            let key = format!("plugin:{}", plugin_id.as_str());
            if self.nsh.market_icon_data_uris.contains_key(&key)
                || !self.plugins.icon_requested.insert(key.clone())
            {
                continue;
            }
            let backend = backend.clone();
            cx.spawn(async move |this, cx| {
                let res = management_off_thread(cx, async move {
                    backend.plugin().get_plugin_market_icon(plugin_id).await
                })
                .await;
                if let Ok(icon) = res
                    && !icon.is_empty()
                {
                    let encode = |mime: Option<&str>, bytes: &[u8]| -> Option<String> {
                        let m = mime?;
                        (!bytes.is_empty())
                            .then(|| format!("data:{m};base64,{}", BASE64_STANDARD.encode(bytes)))
                    };
                    let default_uri = encode(icon.mime.as_deref(), &icon.bytes);
                    let light_uri = encode(icon.light_mime.as_deref(), &icon.light_bytes);
                    let dark_uri = encode(icon.dark_mime.as_deref(), &icon.dark_bytes);
                    let _ = this.update(cx, |this, cx| {
                        if this.plugins.authority_generation != auth_gen {
                            return;
                        }
                        if let Some(uri) = default_uri {
                            this.nsh.market_icon_data_uris.insert(key.clone(), uri);
                        }
                        if let Some(uri) = light_uri {
                            this.nsh
                                .market_icon_data_uris
                                .insert(format!("{key}:light"), uri);
                        }
                        if let Some(uri) = dark_uri {
                            this.nsh
                                .market_icon_data_uris
                                .insert(format!("{key}:dark"), uri);
                        }
                        cx.notify();
                    });
                }
            })
            .detach();
        }
    }

    fn open_plugin_detail(
        &mut self,
        plugin_id_str: String,
        _from_market: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(plugin_id) = PluginId::parse(plugin_id_str.clone()) else {
            return;
        };
        let same_plugin =
            self.plugins.selected_detail_id.as_deref() == Some(plugin_id_str.as_str());
        let has_existing_data =
            self.plugins.installed_detail.is_some() || self.plugins.market_detail.is_some();
        self.plugins.selected_detail_id = Some(plugin_id_str.clone());
        if !same_plugin || !has_existing_data {
            self.plugins.detail_loading = true;
            self.plugins.installed_detail = None;
            self.plugins.market_detail = None;
        }
        self.plugins.error = None;
        self.fetch_plugin_market_icons(vec![plugin_id.clone()], cx);
        cx.notify();

        let preferred_locale = Some(crate::locale::current_locale().tag().to_owned());
        let auth_gen = self.plugins.authority_generation;
        self.plugins.detail_task = Some(cx.spawn(async move |this, cx| {
            // Phase 1: Resolve local installed plugin detail immediately (~1ms
            // from SQLite + local disk) so installed plugin pages render
            // instantaneously without blocking on remote README fetches.
            let backend_local = backend.clone();
            let id_inst = plugin_id.clone();
            let local_res = management_off_thread(cx, async move {
                Ok(backend_local
                    .plugin()
                    .get_plugin_detail(PluginDetailRequest { plugin_id: id_inst })
                    .await
                    .ok())
            })
            .await;

            if let Ok(inst) = local_res {
                let mut still_selected = false;
                let _ = this.update(cx, |this, cx| {
                    if this.plugins.authority_generation != auth_gen
                        || this.plugins.selected_detail_id.as_deref()
                            != Some(plugin_id_str.as_str())
                    {
                        return;
                    }
                    still_selected = true;
                    let has_inst = inst.is_some();
                    this.plugins.installed_detail = inst;
                    if has_inst {
                        this.plugins.detail_loading = false;
                    }
                    cx.notify();
                });
                if !still_selected {
                    return;
                }
            }

            // Phase 2: Hydrate marketplace metadata (stars, versions, cached
            // localized README) in the background without blocking Phase 1.
            let market_res = management_off_thread(cx, async move {
                Ok(backend
                    .plugin()
                    .get_plugin_market_detail(PluginMarketDetailRequest {
                        plugin_id,
                        preferred_locale,
                    })
                    .await
                    .ok())
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if this.plugins.authority_generation != auth_gen
                    || this.plugins.selected_detail_id.as_deref() != Some(plugin_id_str.as_str())
                {
                    return;
                }
                this.plugins.detail_loading = false;
                if let Ok(mkt) = market_res
                    && (mkt.is_some() || this.plugins.market_detail.is_none())
                {
                    this.plugins.market_detail = mkt;
                }
                cx.notify();
            });
        }));
    }

    fn pick_local_plugin_path(&mut self, directory: bool, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: !directory,
            directories: directory,
            multiple: false,
            prompt: Some(
                if directory {
                    management_locale_text(
                        "Select plugin directory",
                        "选择插件目录",
                        "選擇外掛資料夾",
                    )
                } else {
                    management_locale_text(
                        "Select .vbxpkg plugin archive",
                        "选择 .vbxpkg 插件安装包",
                        "選擇 .vbxpkg 外掛安裝包",
                    )
                }
                .into(),
            ),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = prompt.await
                && let Some(first) = paths.into_iter().next()
            {
                let chosen = first.to_string_lossy().into_owned();
                let _ = this.update(cx, |this, cx| {
                    this.plugins.import_path_seed = chosen.clone();
                    this.plugins.import_path_nonce = this.plugins.import_path_nonce.wrapping_add(1);
                    if directory {
                        this.run_check_local_plugin(chosen, cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn run_check_local_plugin(&mut self, directory: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.set_plugin_busy(
            "check",
            None,
            management_locale_text(
                "Validating plugin package...",
                "正在校验插件包...",
                "正在驗證外掛包...",
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .check_local_plugin(PluginLocalCheckRequest { directory })
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(report) => this.plugins.import_report = Some(report),
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_attach_local_plugin(&mut self, directory: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.set_plugin_busy(
            "attach",
            None,
            management_locale_text(
                "Loading local plugin...",
                "正在加载本地插件...",
                "正在載入本機外掛...",
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .attach_local_plugin(MutationRequest::new(PluginLocalAttachRequest {
                        directory,
                        created_by_session_id: None,
                        approved_permissions: Vec::new(),
                    }))
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(installed) => {
                        this.plugins.import_modal_open = false;
                        this.plugins.import_report = None;
                        this.plugins.sub_view = PluginsSubView::Installed;
                        this.plugins.notice = Some(
                            management_locale_text(
                                "Loaded {name} v{version}",
                                "已加载 {name} v{version}",
                                "已載入 {name} v{version}",
                            )
                            .replace("{name}", &installed.display_name)
                            .replace("{version}", &installed.installed_version),
                        );
                        this.reload_desktop_plugin_themes(None, cx);
                        this.refresh_plugins_installed(cx);
                        this.refresh(cx);
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_inspect_plugin_install(
        &mut self,
        plugin_id: Option<String>,
        version: Option<String>,
        source_uri: Option<String>,
        apply_theme: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        // When driving a remote runtime and the user picked a local `.vbxpkg`
        // archive file on this machine, inspect the archive locally first so
        // the user still reviews & approves requested permissions before the
        // archive bytes are uploaded to the remote authority.
        let remote_local_archive = self.runtime.is_none()
            && plugin_id.is_none()
            && source_uri.as_deref().map(str::trim).is_some_and(|uri| {
                !uri.is_empty()
                    && !uri.starts_with("http://")
                    && !uri.starts_with("https://")
                    && std::path::Path::new(uri).is_file()
            });
        let local_inspect_home = remote_local_archive.then(|| {
            self.plugin_theme_home_dir().unwrap_or_else(|| {
                std::env::var_os("HOME")
                    .map(|h| PathBuf::from(h).join(".vibex"))
                    .unwrap_or_else(std::env::temp_dir)
            })
        });
        let parsed_id = match plugin_id.as_deref() {
            Some(id) => match PluginId::parse(id) {
                Ok(parsed) => Some(parsed),
                Err(err) => {
                    self.plugins.error = Some(err.message);
                    cx.notify();
                    return;
                }
            },
            None => None,
        };
        let display_name = plugin_id
            .as_deref()
            .map(|id| self.resolve_plugin_display_name(id));
        let busy_msg = match display_name {
            Some(name) => format!(
                "{} “{name}”...",
                management_locale_text(
                    "Inspecting permissions for",
                    "正在检查插件权限",
                    "正在檢查外掛權限",
                )
            ),
            None => management_locale_text(
                "Inspecting plugin permissions...",
                "正在检查插件权限...",
                "正在檢查外掛權限...",
            )
            .to_owned(),
        };
        self.set_plugin_busy("inspect", plugin_id.clone(), busy_msg);
        cx.notify();

        let inspect_req = PluginInstallInspectRequest {
            plugin_id: parsed_id,
            version: version.clone(),
            source_uri: source_uri.clone(),
        };
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                if let Some(home_dir) = local_inspect_home {
                    let db_path = home_dir.join("vibex.db");
                    let service = vibex_config_switch::PluginConfigService::new(home_dir, db_path);
                    service
                        .inspect_plugin_install(inspect_req)
                        .map_err(vibex_backend::BackendError::from)
                } else {
                    backend.plugin().inspect_plugin_install(inspect_req).await
                }
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(plan) => {
                        if !plan.advisories.is_empty() {
                            let adv = &plan.advisories[0];
                            this.plugins.error =
                                Some(format!("{}: {}", adv.advisory_id, adv.reason));
                        } else if !plan.compatible {
                            this.plugins.error = Some(
                                management_locale_text(
                                    "Plugin requires Vibex >= {v}",
                                    "该插件需要 Vibex >= {v} 才能安装",
                                    "該外掛需要 Vibex >= {v} 才能安裝",
                                )
                                .replace("{v}", &plan.manifest.min_vibex_version),
                            );
                        } else if plan.requested_permissions.is_empty() {
                            this.run_install_plugin(
                                plugin_id,
                                version,
                                source_uri,
                                Vec::new(),
                                apply_theme,
                                cx,
                            );
                            return;
                        } else {
                            this.plugins.install_review_nonce =
                                this.plugins.install_review_nonce.wrapping_add(1);
                            this.plugins.pending_install_review =
                                Some(PendingPluginInstallReview {
                                    review_nonce: this.plugins.install_review_nonce,
                                    plugin_id,
                                    version,
                                    source_uri,
                                    apply_theme,
                                    plan,
                                });
                        }
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_install_plugin_archive_upload(
        &mut self,
        archive_path: PathBuf,
        approved_permissions: Vec<String>,
        apply_theme: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let file_name = archive_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("plugin.vbxpkg")
            .to_owned();
        self.set_plugin_busy(
            "install",
            None,
            management_locale_text(
                "Uploading & installing plugin archive...",
                "正在上传并安装插件包...",
                "正在上傳並安裝外掛包...",
            )
            .to_owned(),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                let bytes = std::fs::read(&archive_path).map_err(|err| {
                    vibex_backend::BackendError::from(vibex_core::VibexError::storage(
                        "plugin_archive_read_failed",
                        format!("failed to read archive `{file_name}`: {err}"),
                    ))
                })?;
                if bytes.len() > vibex_core::PLUGIN_ARCHIVE_UPLOAD_MAX_BYTES {
                    return Err(vibex_backend::BackendError::from(
                        vibex_core::VibexError::validation(
                            "plugin_archive_too_large",
                            format!(
                                "plugin archive exceeds maximum upload size ({} bytes)",
                                vibex_core::PLUGIN_ARCHIVE_UPLOAD_MAX_BYTES
                            ),
                        ),
                    ));
                }
                let archive_base64 = BASE64_STANDARD.encode(&bytes);
                let installed = backend
                    .plugin()
                    .install_plugin_archive_bytes(MutationRequest::new(
                        vibex_core::PluginInstallArchiveBytesRequest {
                            file_name,
                            archive_base64,
                            approved_permissions,
                        },
                    ))
                    .await?;
                let installed_detail = backend
                    .plugin()
                    .get_plugin_detail(PluginDetailRequest {
                        plugin_id: installed.plugin_id.clone(),
                    })
                    .await
                    .ok();
                Ok((installed, installed_detail))
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok((installed, installed_detail)) => {
                        this.plugins.import_modal_open = false;
                        this.plugins.import_report = None;
                        this.plugins.theme_preview = None;
                        if let Some(existing) = this
                            .plugins
                            .installed
                            .iter_mut()
                            .find(|p| p.plugin_id == installed.plugin_id)
                        {
                            *existing = installed.clone();
                        } else {
                            this.plugins.installed.push(installed.clone());
                        }
                        this.reload_desktop_plugin_themes(None, cx);
                        if apply_theme && !installed.manifest.contributes.themes.is_empty() {
                            let (light_id, dark_id) =
                                crate::theme::resolved_plugin_theme_pair(&installed.slug);
                            if light_id.is_some() || dark_id.is_some() {
                                cx.emit(ManagementEvent::ApplyPluginTheme { light_id, dark_id });
                            }
                        }
                        this.plugins.notice = Some(
                            management_locale_text(
                                "Uploaded and installed {name} v{version}",
                                "已上传并安装 {name} v{version}",
                                "已上傳並安裝 {name} v{version}",
                            )
                            .replace("{name}", &installed.display_name)
                            .replace("{version}", &installed.installed_version),
                        );
                        if this.plugins.selected_detail_id.as_deref()
                            == Some(installed.plugin_id.as_str())
                            && let Some(detail) = installed_detail
                        {
                            this.plugins.detail_loading = false;
                            this.plugins.installed_detail = Some(detail);
                        }
                        this.refresh_plugins_installed(cx);
                        this.refresh(cx);
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_install_plugin(
        &mut self,
        plugin_id: Option<String>,
        version: Option<String>,
        source_uri: Option<String>,
        approved_permissions: Vec<String>,
        apply_theme: bool,
        cx: &mut Context<Self>,
    ) {
        if self.runtime.is_none()
            && plugin_id.is_none()
            && let Some(local_path) = source_uri.as_deref().map(str::trim).filter(|uri| {
                !uri.is_empty()
                    && !uri.starts_with("http://")
                    && !uri.starts_with("https://")
                    && std::path::Path::new(uri).is_file()
            })
        {
            self.run_install_plugin_archive_upload(
                PathBuf::from(local_path),
                approved_permissions,
                apply_theme,
                cx,
            );
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let raw_plugin_id = plugin_id.clone();
        let parsed_id = match plugin_id {
            Some(id) => match PluginId::parse(id) {
                Ok(parsed) => Some(parsed),
                Err(err) => {
                    self.plugins.error = Some(err.message);
                    cx.notify();
                    return;
                }
            },
            None => None,
        };
        let display_name = raw_plugin_id
            .as_deref()
            .map(|id| self.resolve_plugin_display_name(id));
        let busy_msg = match (apply_theme, display_name) {
            (true, Some(name)) => format!(
                "{} “{name}”...",
                management_locale_text(
                    "Downloading, installing & applying",
                    "正在下载、安装并应用",
                    "正在下載、安裝並套用",
                )
            ),
            (false, Some(name)) => format!(
                "{} “{name}”...",
                management_locale_text(
                    "Downloading & installing",
                    "正在下载并安装",
                    "正在下載並安裝"
                )
            ),
            _ => {
                management_locale_text("Installing plugin...", "正在安装插件...", "正在安裝外掛...")
                    .to_owned()
            }
        };
        self.set_plugin_busy(
            if apply_theme {
                "install_apply"
            } else {
                "install"
            },
            raw_plugin_id,
            busy_msg,
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                let installed = backend
                    .plugin()
                    .install_plugin(MutationRequest::new(PluginInstallRequest {
                        plugin_id: parsed_id,
                        version,
                        source_uri,
                        approved_permissions,
                    }))
                    .await?;
                let installed_detail = backend
                    .plugin()
                    .get_plugin_detail(PluginDetailRequest {
                        plugin_id: installed.plugin_id.clone(),
                    })
                    .await
                    .ok();
                Ok((installed, installed_detail))
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok((installed, installed_detail)) => {
                        let was_previewing = this
                            .plugins
                            .theme_preview
                            .as_ref()
                            .is_some_and(|p| p.plugin_id == installed.plugin_id.as_str());
                        let should_apply_theme = apply_theme || was_previewing;
                        this.plugins.import_modal_open = false;
                        this.plugins.import_report = None;
                        this.plugins.theme_preview = None;
                        if let Some(existing) = this
                            .plugins
                            .installed
                            .iter_mut()
                            .find(|p| p.plugin_id == installed.plugin_id)
                        {
                            *existing = installed.clone();
                        } else {
                            this.plugins.installed.push(installed.clone());
                        }
                        this.reload_desktop_plugin_themes(None, cx);
                        if should_apply_theme && !installed.manifest.contributes.themes.is_empty() {
                            let (light_id, dark_id) =
                                crate::theme::resolved_plugin_theme_pair(&installed.slug);
                            if light_id.is_some() || dark_id.is_some() {
                                cx.emit(ManagementEvent::ApplyPluginTheme { light_id, dark_id });
                            }
                            this.plugins.notice = Some(format!(
                                "{} {} v{}",
                                management_locale_text(
                                    "Installed and applied",
                                    "已安装并应用主题",
                                    "已安裝並套用主題",
                                ),
                                installed.display_name,
                                installed.installed_version
                            ));
                        } else {
                            this.plugins.notice = Some(
                                management_locale_text(
                                    "Installed {name} v{version}",
                                    "已安装 {name} v{version}",
                                    "已安裝 {name} v{version}",
                                )
                                .replace("{name}", &installed.display_name)
                                .replace("{version}", &installed.installed_version),
                            );
                        }
                        if this.plugins.selected_detail_id.as_deref()
                            == Some(installed.plugin_id.as_str())
                        {
                            this.plugins.detail_loading = false;
                            if let Some(detail) = installed_detail {
                                this.plugins.installed_detail = Some(detail);
                            } else {
                                this.open_plugin_detail(
                                    installed.plugin_id.as_str().to_owned(),
                                    false,
                                    cx,
                                );
                            }
                        }
                        this.refresh_plugins_installed(cx);
                        this.refresh(cx);
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_set_plugin_enabled(&mut self, plugin_id: String, enabled: bool, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(parsed_id) = PluginId::parse(plugin_id.clone()) else {
            return;
        };
        let display_name = self.resolve_plugin_display_name(&plugin_id);
        self.set_plugin_busy(
            "toggle",
            Some(plugin_id.clone()),
            format!(
                "{} “{display_name}”...",
                if enabled {
                    management_locale_text("Enabling", "正在启用", "正在啟用")
                } else {
                    management_locale_text("Disabling", "正在停用", "正在停用")
                }
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .set_plugin_enabled(MutationRequest::new(PluginSetEnabledRequest {
                        plugin_id: parsed_id,
                        enabled,
                    }))
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(_) => {
                        if !enabled
                            && this
                                .plugins
                                .theme_preview
                                .as_ref()
                                .is_some_and(|p| p.plugin_id == plugin_id)
                        {
                            this.plugins.theme_preview = None;
                        }
                        this.reload_desktop_plugin_themes(None, cx);
                        this.refresh_plugins_installed(cx);
                        this.refresh(cx);
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_set_plugin_tools_exposed(
        &mut self,
        plugin_id: String,
        expose: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(parsed_id) = PluginId::parse(plugin_id.clone()) else {
            return;
        };
        let display_name = self.resolve_plugin_display_name(&plugin_id);
        self.set_plugin_busy(
            "tools_exposed",
            Some(plugin_id.clone()),
            format!(
                "{} “{display_name}”...",
                if expose {
                    management_locale_text(
                        "Exposing Agent tools for",
                        "正在对 Agent 开放工具：",
                        "正在對 Agent 開放工具：",
                    )
                } else {
                    management_locale_text(
                        "Hiding Agent tools for",
                        "正在对 Agent 隐藏工具：",
                        "正在對 Agent 隱藏工具：",
                    )
                }
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .set_plugin_tools_exposed(MutationRequest::new(PluginToolsExposedRequest {
                        plugin_id: parsed_id,
                        expose_to_agents: expose,
                    }))
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(_) => {
                        this.refresh_plugins_installed(cx);
                        if this.plugins.selected_detail_id.as_deref() == Some(plugin_id.as_str()) {
                            this.open_plugin_detail(plugin_id, false, cx);
                        }
                        this.refresh(cx);
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_set_plugin_auto_update(
        &mut self,
        plugin_id: String,
        policy: vibex_core::PluginAutoUpdatePolicy,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(parsed_id) = PluginId::parse(plugin_id.clone()) else {
            return;
        };
        self.set_plugin_busy(
            "auto_update",
            Some(plugin_id.clone()),
            management_locale_text(
                "Updating auto-update policy...",
                "正在更新自动更新策略...",
                "正在更新自動更新策略...",
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .set_plugin_auto_update(MutationRequest::new(PluginAutoUpdateRequest {
                        plugin_id: parsed_id,
                        policy,
                    }))
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(_) => {
                        this.refresh_plugins_installed(cx);
                        if this.plugins.selected_detail_id.as_deref() == Some(plugin_id.as_str()) {
                            this.open_plugin_detail(plugin_id, false, cx);
                        }
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_save_plugin_settings(
        &mut self,
        plugin_id: String,
        values: std::collections::BTreeMap<String, serde_json::Value>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(parsed_id) = PluginId::parse(plugin_id.clone()) else {
            return;
        };
        self.set_plugin_busy(
            "save_settings",
            Some(plugin_id.clone()),
            management_locale_text(
                "Saving plugin settings...",
                "正在保存插件配置...",
                "正在儲存外掛設定...",
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .set_plugin_settings(MutationRequest::new(PluginSettingsUpdateRequest {
                        plugin_id: parsed_id,
                        values,
                    }))
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(_) => {
                        this.plugins.notice = Some(
                            management_locale_text(
                                "Plugin settings saved",
                                "插件配置已保存",
                                "外掛設定已儲存",
                            )
                            .to_string(),
                        );
                        cx.emit(ManagementEvent::PluginSettingsChanged {
                            plugin_id: plugin_id.clone(),
                        });
                        this.open_plugin_detail(plugin_id, false, cx);
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_save_plugin_secret(
        &mut self,
        plugin_id: String,
        setting_key: String,
        plaintext_value: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(parsed_id) = PluginId::parse(plugin_id.clone()) else {
            return;
        };
        self.set_plugin_busy(
            "save_secret",
            Some(plugin_id.clone()),
            management_locale_text(
                "Saving secret to OS Keychain...",
                "正在保存密钥至系统密钥链...",
                "正在儲存金鑰至系統鑰匙圈...",
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .set_plugin_secret(MutationRequest::new(PluginSecretSetRequest {
                        plugin_id: parsed_id,
                        setting_key,
                        plaintext_value,
                    }))
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(_) => {
                        this.plugins.notice = Some(
                            management_locale_text(
                                "Secret updated in OS Keychain",
                                "密钥已更新至系统密钥链",
                                "金鑰已更新至系統鑰匙圈",
                            )
                            .to_string(),
                        );
                        cx.emit(ManagementEvent::PluginSettingsChanged {
                            plugin_id: plugin_id.clone(),
                        });
                        this.open_plugin_detail(plugin_id, false, cx);
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_connect_plugin_oauth(&mut self, plugin_id: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(parsed_id) = PluginId::parse(plugin_id.clone()) else {
            return;
        };
        let provider_name = self
            .plugins
            .installed_detail
            .as_ref()
            .filter(|d| d.plugin.plugin_id == parsed_id)
            .and_then(|d| d.plugin.manifest.contributes.oauth.as_ref())
            .map(|o| o.provider_name.clone())
            .unwrap_or_else(|| self.resolve_plugin_display_name(&plugin_id));
        self.set_plugin_busy(
            "oauth",
            Some(plugin_id.clone()),
            format!(
                "{} {provider_name}...",
                management_locale_text(
                    "Waiting for browser authorization for",
                    "正在等待浏览器完成授权：",
                    "正在等待瀏覽器完成授權：",
                )
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            enum ConnectOutcome {
                Connected,
                DeviceFlow(vibex_core::PluginOAuthDeviceAuthStart),
            }
            let res = management_off_thread(cx, async move {
                let params = backend
                    .plugin()
                    .prepare_plugin_oauth_connect(parsed_id.clone())
                    .await?;
                match params.oauth.grant_flow {
                    vibex_core::PluginOAuthGrantFlow::ClientCredentials => {
                        backend
                            .plugin()
                            .connect_plugin_oauth_client_credentials(MutationRequest::new(
                                parsed_id,
                            ))
                            .await?;
                        Ok(ConnectOutcome::Connected)
                    }
                    vibex_core::PluginOAuthGrantFlow::DeviceCode => {
                        let start = backend
                            .plugin()
                            .start_plugin_oauth_device_flow(parsed_id)
                            .await?;
                        Ok(ConnectOutcome::DeviceFlow(start))
                    }
                    vibex_core::PluginOAuthGrantFlow::AuthorizationCode => {
                        // Fetch non-secret OAuth parameters from the active authority
                        // (local or remote), complete browser sign-in locally on the
                        // desktop loopback / vibex:// listener, then send the
                        // authorization code back to the authority so it performs the
                        // token exchange with its Keychain-held `client_secret`.
                        let exchange_req =
                            crate::plugin_host::oauth::run_remote_plugin_oauth_connect(params)
                                .await
                                .map_err(|msg| {
                                    vibex_backend::BackendError::from(
                                        vibex_core::VibexError::process("plugin_oauth_failed", msg),
                                    )
                                })?;
                        backend
                            .plugin()
                            .exchange_plugin_oauth_code(MutationRequest::new(exchange_req))
                            .await?;
                        Ok(ConnectOutcome::Connected)
                    }
                }
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(ConnectOutcome::Connected) => {
                        this.plugins.error = None;
                        this.plugins.notice = Some(format!(
                            "{} {provider_name}",
                            management_locale_text(
                                "Connected OAuth account:",
                                "已完成 OAuth 连接：",
                                "已完成 OAuth 連線：",
                            )
                        ));
                        cx.emit(ManagementEvent::PluginSettingsChanged {
                            plugin_id: plugin_id.clone(),
                        });
                        this.open_plugin_detail(plugin_id, false, cx);
                    }
                    Ok(ConnectOutcome::DeviceFlow(start)) => {
                        let device_code_id = start.device_code_id.clone();
                        let interval_secs = start.interval_secs.max(2);
                        let verification_uri = start
                            .verification_uri_complete
                            .unwrap_or(start.verification_uri);
                        this.plugins.device_auth = Some(PluginDeviceAuthView {
                            plugin_id: Some(plugin_id),
                            provider_name: Some(provider_name),
                            device_code_id: start.device_code_id,
                            user_code: start.user_code,
                            verification_uri,
                            interval_secs: start.interval_secs,
                            expires_at_ms: start.expires_at_ms,
                            state: PluginPublisherDeviceAuthState::Pending,
                            message: None,
                            polling: false,
                        });
                        this.start_device_auth_poll_loop(device_code_id, interval_secs, cx);
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_disconnect_plugin_oauth(&mut self, plugin_id: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(parsed_id) = PluginId::parse(plugin_id.clone()) else {
            return;
        };
        self.set_plugin_busy(
            "oauth_disconnect",
            Some(plugin_id.clone()),
            management_locale_text(
                "Disconnecting OAuth account...",
                "正在断开 OAuth 连接...",
                "正在中斷 OAuth 連線...",
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .clear_plugin_oauth_tokens(MutationRequest::new(parsed_id))
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(()) => {
                        this.plugins.error = None;
                        this.plugins.notice = Some(
                            management_locale_text(
                                "Disconnected OAuth account and cleared tokens from Keychain",
                                "已断开 OAuth 连接并清除密钥链中的令牌",
                                "已中斷 OAuth 連線並清除鑰匙圈中的權杖",
                            )
                            .to_string(),
                        );
                        cx.emit(ManagementEvent::PluginSettingsChanged {
                            plugin_id: plugin_id.clone(),
                        });
                        this.open_plugin_detail(plugin_id, false, cx);
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_set_plugin_permissions(
        &mut self,
        plugin_id: String,
        grants: std::collections::BTreeMap<String, bool>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(parsed_id) = PluginId::parse(plugin_id.clone()) else {
            return;
        };
        self.set_plugin_busy(
            "permissions",
            Some(plugin_id.clone()),
            management_locale_text(
                "Updating plugin permissions...",
                "正在更新插件权限...",
                "正在更新外掛權限...",
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .set_plugin_permissions(MutationRequest::new(PluginPermissionsUpdateRequest {
                        plugin_id: parsed_id,
                        grants,
                    }))
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(_) => {
                        this.refresh_plugins_installed(cx);
                        this.open_plugin_detail(plugin_id, false, cx);
                        cx.emit(ManagementEvent::PluginsCatalogChanged);
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_check_plugin_updates(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.set_plugin_busy(
            "updates",
            None,
            management_locale_text(
                "Checking for plugin updates...",
                "正在检查插件更新...",
                "正在檢查外掛更新...",
            ),
        );
        cx.notify();
        self.plugins.action_task =
            Some(cx.spawn(async move |this, cx| {
                let res = management_off_thread(cx, async move {
                    backend.plugin().check_plugin_updates().await
                })
                .await;
                let _ = this.update(cx, |this, cx| {
                    this.clear_plugin_busy();
                    match res {
                        Ok(resp) => {
                            let count = resp.candidates.len();
                            let quarantined = !resp.blocked_by_advisory.is_empty();
                            this.plugins.update_candidates = resp.candidates;
                            if quarantined {
                                this.reload_desktop_plugin_themes(None, cx);
                            }
                            this.refresh_plugins_installed(cx);
                            this.plugins.notice = Some(if count == 0 {
                                management_locale_text(
                                    "All installed plugins are up to date",
                                    "所有已安装插件均为最新版本",
                                    "所有已安裝外掛皆為最新版本",
                                )
                                .to_string()
                            } else {
                                management_locale_text(
                                    "{count} plugin update(s) available",
                                    "发现 {count} 个插件可更新",
                                    "發現 {count} 個外掛可更新",
                                )
                                .replace("{count}", &count.to_string())
                            });
                        }
                        Err(err) => this.plugins.error = Some(err.message),
                    }
                    cx.notify();
                });
            }));
    }

    fn run_apply_plugin_update(
        &mut self,
        plugin_id: String,
        target_version: Option<String>,
        approved_new_permissions: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(parsed_id) = PluginId::parse(plugin_id.clone()) else {
            return;
        };
        let display_name = self.resolve_plugin_display_name(&plugin_id);
        self.set_plugin_busy(
            "update",
            Some(plugin_id.clone()),
            format!(
                "{} “{display_name}”...",
                management_locale_text(
                    "Downloading & updating",
                    "正在下载并更新",
                    "正在下載並更新"
                )
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .update_plugin(MutationRequest::new(PluginUpdateRequest {
                        plugin_id: parsed_id,
                        target_version,
                        approved_new_permissions,
                    }))
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                this.plugins.pending_update_review = None;
                match res {
                    Ok(updated) => {
                        this.plugins
                            .update_candidates
                            .retain(|c| c.plugin_id != updated.plugin_id);
                        this.plugins.notice = Some(
                            management_locale_text(
                                "Updated {name} to v{version}",
                                "已将 {name} 更新至 v{version}",
                                "已將 {name} 更新至 v{version}",
                            )
                            .replace("{name}", &updated.display_name)
                            .replace("{version}", &updated.installed_version),
                        );
                        this.reload_desktop_plugin_themes(None, cx);
                        this.refresh_plugins_installed(cx);
                        if this.plugins.selected_detail_id.as_deref() == Some(plugin_id.as_str()) {
                            this.open_plugin_detail(plugin_id, false, cx);
                        }
                        this.refresh(cx);
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_switch_plugin_version(
        &mut self,
        plugin_id: String,
        target_version: String,
        approved_new_permissions: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(parsed_id) = PluginId::parse(plugin_id.clone()) else {
            return;
        };
        let display_name = self.resolve_plugin_display_name(&plugin_id);
        self.set_plugin_busy(
            "switch",
            Some(plugin_id.clone()),
            format!(
                "{} “{display_name}” v{target_version}...",
                management_locale_text("Switching to", "正在切换至", "正在切換至")
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .switch_plugin_version(MutationRequest::new(PluginSwitchVersionRequest {
                        plugin_id: parsed_id,
                        target_version,
                        approved_new_permissions,
                    }))
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(updated) => {
                        this.plugins.notice = Some(
                            management_locale_text(
                                "Switched {name} to v{version} (pinned)",
                                "已将 {name} 切换至 v{version}（已锁定版本）",
                                "已將 {name} 切換至 v{version}（已鎖定版本）",
                            )
                            .replace("{name}", &updated.display_name)
                            .replace("{version}", &updated.installed_version),
                        );
                        this.reload_desktop_plugin_themes(None, cx);
                        this.refresh_plugins_installed(cx);
                        this.open_plugin_detail(plugin_id, false, cx);
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_pin_plugin_version(
        &mut self,
        plugin_id: String,
        pinned_version: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(parsed_id) = PluginId::parse(plugin_id.clone()) else {
            return;
        };
        self.set_plugin_busy(
            "pin",
            Some(plugin_id.clone()),
            management_locale_text(
                "Updating version policy...",
                "正在更新版本锁定策略...",
                "正在更新版本鎖定策略...",
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .pin_plugin_version(MutationRequest::new(PluginPinVersionRequest {
                        plugin_id: parsed_id,
                        pinned_version,
                    }))
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(_) => {
                        this.refresh_plugins_installed(cx);
                        this.open_plugin_detail(plugin_id, false, cx);
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_uninstall_plugin(
        &mut self,
        plugin_id: String,
        purge_settings: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(parsed_id) = PluginId::parse(plugin_id.clone()) else {
            return;
        };
        let display_name = self.resolve_plugin_display_name(&plugin_id);
        self.set_plugin_busy(
            "uninstall",
            Some(plugin_id.clone()),
            format!(
                "{} “{display_name}”...",
                management_locale_text("Uninstalling", "正在卸载", "正在解除安裝")
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .uninstall_plugin(MutationRequest::new(PluginUninstallRequest {
                        plugin_id: parsed_id,
                        purge_settings,
                    }))
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(()) => {
                        if this.plugins.selected_detail_id.as_deref() == Some(plugin_id.as_str()) {
                            this.plugins.selected_detail_id = None;
                            this.plugins.installed_detail = None;
                        }
                        if this
                            .plugins
                            .theme_preview
                            .as_ref()
                            .is_some_and(|p| p.plugin_id == plugin_id)
                        {
                            this.plugins.theme_preview = None;
                        }
                        this.plugins
                            .update_candidates
                            .retain(|c| c.plugin_id.as_str() != plugin_id);
                        if this
                            .plugins
                            .pending_update_review
                            .as_ref()
                            .is_some_and(|c| c.plugin_id.as_str() == plugin_id)
                        {
                            this.plugins.pending_update_review = None;
                        }
                        this.reload_desktop_plugin_themes(None, cx);
                        this.refresh_plugins_installed(cx);
                        this.refresh(cx);
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_mark_plugins_kept(&mut self, plugin_ids: Vec<String>, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let parsed: Vec<PluginId> = plugin_ids
            .into_iter()
            .filter_map(|s| PluginId::parse(s).ok())
            .collect();
        self.set_plugin_busy(
            "batch_keep",
            None,
            management_locale_text(
                "Updating selected plugins...",
                "正在保留所选插件...",
                "正在保留所選外掛...",
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .mark_plugins_kept(MutationRequest::new(PluginBatchIdsRequest {
                        plugin_ids: parsed,
                    }))
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(()) => this.refresh_plugins_installed(cx),
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_batch_disable_plugins(&mut self, plugin_ids: Vec<String>, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let raw_ids = plugin_ids.clone();
        let parsed: Vec<PluginId> = plugin_ids
            .into_iter()
            .filter_map(|s| PluginId::parse(s).ok())
            .collect();
        self.set_plugin_busy(
            "batch_disable",
            None,
            management_locale_text(
                "Disabling selected plugins...",
                "正在停用所选插件...",
                "正在停用所選外掛...",
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .batch_disable_plugins(MutationRequest::new(PluginBatchIdsRequest {
                        plugin_ids: parsed,
                    }))
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(_) => {
                        if this
                            .plugins
                            .theme_preview
                            .as_ref()
                            .is_some_and(|p| raw_ids.iter().any(|id| id == &p.plugin_id))
                        {
                            this.plugins.theme_preview = None;
                        }
                        this.plugins
                            .update_candidates
                            .retain(|c| !raw_ids.iter().any(|id| id == c.plugin_id.as_str()));
                        if this
                            .plugins
                            .pending_update_review
                            .as_ref()
                            .is_some_and(|c| raw_ids.iter().any(|id| id == c.plugin_id.as_str()))
                        {
                            this.plugins.pending_update_review = None;
                        }
                        this.reload_desktop_plugin_themes(None, cx);
                        this.refresh_plugins_installed(cx);
                        this.refresh(cx);
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_batch_uninstall_plugins(&mut self, plugin_ids: Vec<String>, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let raw_ids = plugin_ids.clone();
        let parsed: Vec<PluginId> = plugin_ids
            .into_iter()
            .filter_map(|s| PluginId::parse(s).ok())
            .collect();
        self.set_plugin_busy(
            "batch_uninstall",
            None,
            management_locale_text(
                "Uninstalling selected plugins...",
                "正在卸载所选插件...",
                "正在解除安裝所選外掛...",
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .batch_uninstall_plugins(MutationRequest::new(PluginBatchIdsRequest {
                        plugin_ids: parsed,
                    }))
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(_) => {
                        if this
                            .plugins
                            .theme_preview
                            .as_ref()
                            .is_some_and(|p| raw_ids.iter().any(|id| id == &p.plugin_id))
                        {
                            this.plugins.theme_preview = None;
                        }
                        this.plugins
                            .update_candidates
                            .retain(|c| !raw_ids.iter().any(|id| id == c.plugin_id.as_str()));
                        if this
                            .plugins
                            .pending_update_review
                            .as_ref()
                            .is_some_and(|c| raw_ids.iter().any(|id| id == c.plugin_id.as_str()))
                        {
                            this.plugins.pending_update_review = None;
                        }
                        this.reload_desktop_plugin_themes(None, cx);
                        this.refresh_plugins_installed(cx);
                        this.refresh(cx);
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_try_plugin_theme(
        &mut self,
        plugin_id: String,
        theme_slug: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(parsed_id) = PluginId::parse(plugin_id.clone()) else {
            return;
        };
        let plugin_name = self.resolve_plugin_display_name(&plugin_id);
        let is_installed = self
            .plugins
            .installed
            .iter()
            .any(|p| p.plugin_id == parsed_id);

        self.set_plugin_busy(
            "try",
            Some(plugin_id),
            format!(
                "{} “{plugin_name}”...",
                management_locale_text(
                    "Loading full theme preview for",
                    "正在加载主题与特效预览",
                    "正在載入主題與特效預覽",
                )
            ),
        );
        cx.notify();

        let local_home_dir = self.plugin_theme_home_dir();
        let is_local_authority = self.runtime.is_some();

        self.plugins.action_task = Some(cx.spawn_in(window, async move |this, cx| {
            let id_req = parsed_id.clone();
            let req = PluginThemePreviewRequest {
                plugin_id: id_req,
                version: None,
                theme_slug,
            };
            let res = management_off_thread(cx, async move {
                // Themes always render inside the local desktop window: when
                // connected to a remote authority, stage preview assets locally
                // so Theme Pack v2 wallpapers, decorations, and icons resolve
                // on the desktop's own filesystem.
                if !is_local_authority
                    && let Some(home) = local_home_dir
                {
                    let svc =
                        vibex_config_switch::PluginConfigService::new(&home, home.join("vibex.db"));
                    return svc
                        .preview_plugin_theme(req)
                        .map_err(vibex_backend::BackendError::from);
                }
                backend.plugin().preview_plugin_theme(req).await
            })
            .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(payload) => {
                        if let Some(home_dir) = this.plugin_theme_home_dir() {
                            let asset_dir_buf = payload
                                .asset_dir
                                .as_deref()
                                .map(std::path::PathBuf::from)
                                .filter(|dir| dir.is_dir());
                            let visuals_source = payload
                                .contribution
                                .as_ref()
                                .map(|contrib| (asset_dir_buf.as_deref(), contrib));
                            if let Some(contrib) = payload.contribution.as_ref()
                                && asset_dir_buf.is_none()
                                && (contrib.wallpaper.is_some()
                                    || !contrib.decorations.is_empty()
                                    || !contrib.icon_overrides.is_empty())
                            {
                                tracing::warn!(
                                    plugin = %payload.plugin_id,
                                    "theme preview loaded without local visual asset directory; only palette and shader effects will apply"
                                );
                            }
                            match crate::theme::preview_live_plugin_theme(
                                &home_dir,
                                &payload.plugin_id,
                                payload.plugin_id.slug(),
                                &payload.theme_id,
                                &payload.theme_json,
                                visuals_source,
                                Some(window),
                                cx,
                            ) {
                                Ok(_) => {
                                    this.plugins.theme_preview =
                                        Some(PluginThemePreviewBannerView {
                                            plugin_id: payload.plugin_id.as_str().to_owned(),
                                            plugin_name: plugin_name.clone(),
                                            theme_id: payload.theme_id,
                                            theme_name: plugin_name,
                                            installed: is_installed,
                                        });
                                    cx.emit(ManagementEvent::ThemeAppearanceChanged);
                                }
                                Err(err) => this.plugins.error = Some(err),
                            }
                        }
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_apply_plugin_theme(&mut self, plugin_id: String, cx: &mut Context<Self>) {
        let Ok(parsed_id) = PluginId::parse(plugin_id.clone()) else {
            return;
        };
        let Some(installed) = self
            .plugins
            .installed
            .iter()
            .find(|p| p.plugin_id == parsed_id)
            .cloned()
        else {
            return;
        };
        self.plugins.theme_preview = None;
        self.reload_desktop_plugin_themes(None, cx);
        let (light_id, dark_id) = crate::theme::resolved_plugin_theme_pair(&installed.slug);
        if light_id.is_some() || dark_id.is_some() {
            cx.emit(ManagementEvent::ApplyPluginTheme { light_id, dark_id });
            self.plugins.notice = Some(format!(
                "{} {}",
                management_locale_text("Applied theme", "已应用主题", "已套用主題"),
                installed.display_name
            ));
        }
        cx.notify();
    }

    pub(super) fn revert_plugin_theme_preview(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.plugins.theme_preview = None;
        if let Some(home_dir) = self.plugin_theme_home_dir() {
            crate::theme::revert_live_plugin_theme_preview(&home_dir, window, cx);
        }
        cx.emit(ManagementEvent::ThemeAppearanceChanged);
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // Phase 3: Create with AI (Deferred Draft), GitHub Device Flow & Publishing
    // -----------------------------------------------------------------------

    fn default_plugin_dev_dir(&self) -> Option<PathBuf> {
        self.runtime
            .as_ref()
            .map(|r| r.config().home_dir.join("plugins").join("dev"))
    }

    fn default_plugin_dev_dir_display(&self) -> String {
        if let Some(dir) = self.default_plugin_dev_dir() {
            dir.to_string_lossy().into_owned()
        } else {
            "plugins/dev".to_owned()
        }
    }

    fn pick_create_plugin_parent_folder(&mut self, cx: &mut Context<Self>) {
        if self.runtime.is_none() {
            return;
        }
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(
                management_locale_text(
                    "Select parent directory for new plugin",
                    "选择新插件的工程保存目录",
                    "選擇新外掛的專案儲存目錄",
                )
                .into(),
            ),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = prompt.await
                && let Some(first) = paths.into_iter().next()
            {
                let chosen = first.to_string_lossy().into_owned();
                let _ = this.update(cx, |this, cx| {
                    this.plugins.create_ai_parent_dir_nonce =
                        this.plugins.create_ai_parent_dir_nonce.wrapping_add(1);
                    this.plugins.create_ai_parent_dir_seed = chosen;
                    this.plugins.create_ai_validation_error = None;
                    this.plugins.create_ai_conflict = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn enter_plugin_authoring_mode(
        &mut self,
        template: PluginCreateStarterTemplate,
        slug: String,
        name: String,
        parent_dir: Option<String>,
        reuse_existing_dir: bool,
        cx: &mut Context<Self>,
    ) {
        if self.backend.is_none() {
            self.plugins.create_ai_validation_error = Some(
                management_locale_text(
                    "Active runtime required to create a plugin",
                    "创建插件需要已连接的运行时",
                    "建立外掛需要已連線的執行階段",
                )
                .to_owned(),
            );
            cx.notify();
            return;
        }
        let slug = slug.trim().to_ascii_lowercase();
        if !vibex_core::is_plugin_segment(&slug, 48) {
            self.plugins.create_ai_validation_error = Some(
                management_locale_text(
                    "Plugin slug must use lowercase letters, digits, and hyphens (max 48 chars), starting and ending with a letter or digit.",
                    "插件标识 slug 只能包含小写字母、数字和连字符（最多 48 个字符），且必须以字母或数字开头和结尾。",
                    "外掛識別碼 slug 只能包含小寫字母、數字與連字號（最多 48 個字元），且必須以字母或數字開頭和結尾。",
                )
                .to_owned(),
            );
            self.plugins.create_ai_conflict = None;
            cx.notify();
            return;
        }
        let starter_tpl = match template {
            PluginCreateStarterTemplate::NativeUi => vibex_core::PluginStarterTemplate::NativeUi,
            PluginCreateStarterTemplate::Theme => vibex_core::PluginStarterTemplate::Theme,
            PluginCreateStarterTemplate::Connector => vibex_core::PluginStarterTemplate::Connector,
            PluginCreateStarterTemplate::CloudAssistant => {
                vibex_core::PluginStarterTemplate::CloudAssistant
            }
            PluginCreateStarterTemplate::McpBundle => vibex_core::PluginStarterTemplate::McpBundle,
        };
        let is_local = self.runtime.is_some();
        let publisher = self
            .plugins
            .published
            .as_ref()
            .and_then(|p| p.account.as_ref())
            .map(|a| a.handle.to_ascii_lowercase().replace('_', "-"));

        let custom_parent = if is_local {
            parent_dir
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        } else {
            None
        };
        if let Some(ref custom) = custom_parent
            && !std::path::Path::new(custom).is_absolute()
        {
            self.plugins.create_ai_validation_error = Some(
                management_locale_text(
                    "Project location must be an absolute directory path.",
                    "工程保存位置必须是绝对路径。",
                    "專案儲存位置必須是絕對路徑。",
                )
                .to_owned(),
            );
            self.plugins.create_ai_conflict = None;
            cx.notify();
            return;
        }

        let target_dir_display = if is_local {
            let effective_parent = custom_parent
                .as_ref()
                .map(PathBuf::from)
                .or_else(|| self.default_plugin_dev_dir())
                .unwrap_or_else(|| PathBuf::from("plugins/dev"));
            let target_dir = effective_parent.join(&slug);
            if !reuse_existing_dir
                && let Some(can_continue_existing) = inspect_local_create_conflict(&target_dir)
            {
                let suggested_slug = next_available_plugin_slug(&slug, |cand| {
                    inspect_local_create_conflict(&effective_parent.join(cand)).is_some()
                        || self.plugins.installed.iter().any(|p| p.slug == cand)
                });
                self.plugins.create_ai_validation_error = None;
                self.plugins.create_ai_conflict =
                    Some(vibex_management_ui::bridge::PluginCreateConflictView {
                        slug,
                        target_dir: target_dir.to_string_lossy().into_owned(),
                        suggested_slug,
                        can_continue_existing,
                    });
                cx.notify();
                return;
            }
            target_dir.to_string_lossy().into_owned()
        } else {
            let remote_dir = format!("plugins/dev/{slug}");
            if !reuse_existing_dir && self.plugins.installed.iter().any(|p| p.slug == slug) {
                let suggested_slug = next_available_plugin_slug(&slug, |cand| {
                    self.plugins.installed.iter().any(|p| p.slug == cand)
                });
                self.plugins.create_ai_validation_error = None;
                self.plugins.create_ai_conflict =
                    Some(vibex_management_ui::bridge::PluginCreateConflictView {
                        slug,
                        target_dir: remote_dir,
                        suggested_slug,
                        can_continue_existing: true,
                    });
                cx.notify();
                return;
            }
            remote_dir
        };

        self.plugins.create_ai_modal_open = false;
        self.plugins.create_ai_validation_error = None;
        self.plugins.create_ai_conflict = None;
        self.plugins.error = None;
        cx.emit(ManagementEvent::StartPluginAuthoringMode(
            PluginAuthoringDraft {
                template: starter_tpl,
                slug,
                name: name.trim().to_owned(),
                publisher,
                target_parent_dir: custom_parent,
                target_dir_display,
                reuse_existing_dir,
                is_local,
            },
        ));
        cx.notify();
    }

    fn run_start_publisher_device_auth(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.set_plugin_busy(
            "device-auth",
            None,
            management_locale_text(
                "Requesting GitHub device authorization...",
                "正在请求 GitHub 设备码授权...",
                "正在請求 GitHub 裝置碼授權...",
            ),
        );
        cx.notify();

        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend.plugin().start_publisher_device_auth().await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(challenge) => {
                        let device_code_id = challenge.device_code_id.clone();
                        let interval_secs = challenge.interval_secs.max(2);
                        this.plugins.device_auth = Some(PluginDeviceAuthView {
                            plugin_id: None,
                            provider_name: Some("GitHub".to_owned()),
                            device_code_id: challenge.device_code_id,
                            user_code: challenge.user_code,
                            verification_uri: challenge.verification_uri,
                            interval_secs: challenge.interval_secs,
                            expires_at_ms: challenge.expires_at_ms,
                            state: PluginPublisherDeviceAuthState::Pending,
                            message: None,
                            polling: false,
                        });
                        this.start_device_auth_poll_loop(device_code_id, interval_secs, cx);
                    }
                    Err(err) => {
                        this.plugins.error = Some(err.message);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn start_device_auth_poll_loop(
        &mut self,
        device_code_id: String,
        interval_secs: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.plugins.device_auth_poll_task = Some(cx.spawn(async move |this, cx| {
            let mut delay_secs = interval_secs.max(2);
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(delay_secs))
                    .await;
                let active_plugin_id = this
                    .read_with(cx, |this, _| {
                        this.plugins
                            .device_auth
                            .as_ref()
                            .filter(|a| a.device_code_id == device_code_id)
                            .map(|a| a.plugin_id.clone())
                    })
                    .ok()
                    .flatten();
                let Some(active_plugin_id) = active_plugin_id else {
                    break;
                };
                let backend_poll = backend.clone();
                let id_poll = device_code_id.clone();
                let is_plugin_oauth = active_plugin_id.is_some();
                let res = management_off_thread(cx, async move {
                    if is_plugin_oauth {
                        backend_poll
                            .plugin()
                            .poll_plugin_oauth_device_flow(id_poll)
                            .await
                    } else {
                        backend_poll
                            .plugin()
                            .poll_publisher_device_auth(PluginPublisherDeviceAuthPollRequest {
                                device_code_id: id_poll,
                            })
                            .await
                    }
                })
                .await;

                let mut done = false;
                let _ = this.update(cx, |this, cx| {
                    if let Ok(status) = res {
                        match status.state {
                            PluginPublisherDeviceAuthState::Authorized => {
                                let completed_plugin = this
                                    .plugins
                                    .device_auth
                                    .as_ref()
                                    .and_then(|v| v.plugin_id.clone());
                                let completed_provider = this
                                    .plugins
                                    .device_auth
                                    .as_ref()
                                    .and_then(|v| v.provider_name.clone());
                                this.plugins.device_auth = None;
                                this.plugins.device_auth_poll_task = None;
                                if let Some(pid) = completed_plugin {
                                    let label = completed_provider.unwrap_or_else(|| pid.clone());
                                    this.plugins.notice = Some(format!(
                                        "{} {label}",
                                        management_locale_text(
                                            "Connected OAuth account:",
                                            "已完成 OAuth 连接：",
                                            "已完成 OAuth 連線：",
                                        )
                                    ));
                                    cx.emit(ManagementEvent::PluginSettingsChanged {
                                        plugin_id: pid.clone(),
                                    });
                                    this.open_plugin_detail(pid, false, cx);
                                } else {
                                    this.plugins.notice = status.account.as_ref().map(|a| {
                                        format!("Connected GitHub publisher @{}", a.handle)
                                    });
                                    this.refresh_published_plugins(cx);
                                    if let Some(pending_dir) =
                                        this.plugins.pending_publish_after_auth.take()
                                    {
                                        this.open_publish_modal_direct(pending_dir, cx);
                                    }
                                }
                                done = true;
                            }
                            PluginPublisherDeviceAuthState::SlowDown => {
                                delay_secs = delay_secs.saturating_add(5);
                                if let Some(view) = this.plugins.device_auth.as_mut() {
                                    view.state = status.state;
                                    view.message = status.message;
                                }
                            }
                            PluginPublisherDeviceAuthState::Expired
                            | PluginPublisherDeviceAuthState::Denied => {
                                if let Some(view) = this.plugins.device_auth.as_mut() {
                                    view.state = status.state;
                                    view.message = status.message;
                                }
                                done = true;
                            }
                            PluginPublisherDeviceAuthState::Pending => {}
                        }
                        cx.notify();
                    }
                });
                if done {
                    break;
                }
            }
        }));
    }

    fn run_poll_publisher_device_auth_once(
        &mut self,
        device_code_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.plugins.device_auth.as_ref().is_some_and(|a| a.polling) {
            return;
        }
        let is_plugin_oauth = self
            .plugins
            .device_auth
            .as_ref()
            .is_some_and(|a| a.device_code_id == device_code_id && a.plugin_id.is_some());
        if let Some(view) = self.plugins.device_auth.as_mut()
            && view.device_code_id == device_code_id
        {
            view.polling = true;
            view.message = None;
        }
        cx.notify();
        let auth_gen = self.plugins.authority_generation;
        let expected_code_id = device_code_id.clone();
        cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                if is_plugin_oauth {
                    backend
                        .plugin()
                        .poll_plugin_oauth_device_flow(device_code_id)
                        .await
                } else {
                    backend
                        .plugin()
                        .poll_publisher_device_auth(PluginPublisherDeviceAuthPollRequest {
                            device_code_id,
                        })
                        .await
                }
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.plugins.authority_generation != auth_gen {
                    return;
                }
                if let Some(view) = this.plugins.device_auth.as_mut()
                    && view.device_code_id == expected_code_id
                {
                    view.polling = false;
                }
                match res {
                    Ok(status) => {
                        if status.state == PluginPublisherDeviceAuthState::Authorized {
                            let completed_plugin = this
                                .plugins
                                .device_auth
                                .as_ref()
                                .and_then(|v| v.plugin_id.clone());
                            let completed_provider = this
                                .plugins
                                .device_auth
                                .as_ref()
                                .and_then(|v| v.provider_name.clone());
                            this.plugins.device_auth = None;
                            this.plugins.device_auth_poll_task = None;
                            if let Some(pid) = completed_plugin {
                                let label = completed_provider.unwrap_or_else(|| pid.clone());
                                this.plugins.notice = Some(format!(
                                    "{} {label}",
                                    management_locale_text(
                                        "Connected OAuth account:",
                                        "已完成 OAuth 连接：",
                                        "已完成 OAuth 連線：",
                                    )
                                ));
                                cx.emit(ManagementEvent::PluginSettingsChanged {
                                    plugin_id: pid.clone(),
                                });
                                this.open_plugin_detail(pid, false, cx);
                            } else {
                                this.plugins.notice = status.account.as_ref().map(|a| {
                                    format!("Connected GitHub publisher @{}", a.handle)
                                });
                                this.refresh_published_plugins(cx);
                                if let Some(pending_dir) =
                                    this.plugins.pending_publish_after_auth.take()
                                {
                                    this.open_publish_modal_direct(pending_dir, cx);
                                }
                            }
                        } else if let Some(view) = this.plugins.device_auth.as_mut()
                            && view.device_code_id == expected_code_id
                        {
                            view.state = status.state;
                            view.message = status.message.or_else(|| {
                                (status.state == PluginPublisherDeviceAuthState::Pending).then(
                                    || {
                                        management_locale_text(
                                            "Still waiting for browser confirmation. Approve the code in your browser and check again.",
                                            "暂未检测到授权结果，请先在浏览器中完成确认后再试。",
                                            "尚未偵測到授權結果，請先在瀏覽器中完成確認後再試。",
                                        )
                                        .to_owned()
                                    },
                                )
                            });
                        }
                    }
                    Err(err) => {
                        if let Some(view) = this.plugins.device_auth.as_mut()
                            && view.device_code_id == expected_code_id
                        {
                            view.message = Some(err.message);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_sign_out_publisher(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.set_plugin_busy(
            "sign_out",
            None,
            management_locale_text(
                "Signing out GitHub publisher...",
                "正在退出 GitHub 发布者账号...",
                "正在登出 GitHub 發佈者帳號...",
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .sign_out_publisher(MutationRequest::new(()))
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(()) => {
                        this.plugins.notice = Some(
                            management_locale_text(
                                "Signed out GitHub publisher account",
                                "已退出 GitHub 发布者账号",
                                "已登出 GitHub 發佈者帳號",
                            )
                            .to_owned(),
                        );
                        this.refresh_published_plugins(cx);
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn open_plugin_publish_modal(&mut self, source_dir: Option<String>, cx: &mut Context<Self>) {
        if self.plugins.busy_action.is_some() {
            return;
        }
        let connected = self
            .plugins
            .published
            .as_ref()
            .and_then(|p| p.account.as_ref())
            .is_some();
        if !connected {
            self.plugins.pending_publish_after_auth = Some(source_dir);
            self.run_start_publisher_device_auth(cx);
            return;
        }
        self.open_publish_modal_direct(source_dir, cx);
    }

    fn open_publish_modal_direct(&mut self, source_dir: Option<String>, cx: &mut Context<Self>) {
        self.plugins.publish_modal_nonce = self.plugins.publish_modal_nonce.wrapping_add(1);
        let seed = source_dir.clone().unwrap_or_default();
        self.plugins.error = None;
        self.plugins.publish_modal = Some(PluginPublishModalState {
            source_dir_nonce: self.plugins.publish_modal_nonce,
            source_dir_seed: seed.clone(),
            visibility: PluginVisibility::Public,
            release_notes: String::new(),
            submit_registry_pr: true,
            report: None,
            files: Vec::new(),
            checking: !seed.trim().is_empty(),
            busy: false,
            published_result: None,
        });
        cx.notify();
        if !seed.trim().is_empty() {
            self.run_check_publish_plugin_folder(seed, cx);
        }
    }

    fn pick_publish_plugin_folder(&mut self, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(
                management_locale_text(
                    "Select plugin directory to publish",
                    "选择要发布的插件目录",
                    "選擇要發佈的外掛資料夾",
                )
                .into(),
            ),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = prompt.await
                && let Some(first) = paths.into_iter().next()
            {
                let chosen = first.to_string_lossy().into_owned();
                let _ = this.update(cx, |this, cx| {
                    this.plugins.publish_modal_nonce =
                        this.plugins.publish_modal_nonce.wrapping_add(1);
                    if let Some(modal) = this.plugins.publish_modal.as_mut() {
                        modal.source_dir_nonce = this.plugins.publish_modal_nonce;
                        modal.source_dir_seed = chosen.clone();
                    }
                    this.run_check_publish_plugin_folder(chosen, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn run_simulate_plugin_webhook(
        &mut self,
        plugin_id: String,
        hook_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.runtime.clone() else {
            self.plugins.error = Some(
                management_locale_text(
                    "Webhook simulation is only available on the local Vibex authority",
                    "Webhook 模拟触发仅在本地 Vibex 宿主上可用",
                    "Webhook 模擬觸發僅在本機 Vibex 宿主上可用",
                )
                .to_owned(),
            );
            cx.notify();
            return;
        };
        let Ok(parsed_id) = PluginId::parse(plugin_id.clone()) else {
            return;
        };
        let diagnostics = self.plugins.diagnostics.clone();
        self.set_plugin_busy(
            "webhook_test",
            Some(plugin_id.clone()),
            management_locale_text(
                "Sending test webhook event...",
                "正在发送测试 Webhook 事件...",
                "正在傳送測試 Webhook 事件...",
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let pid_for_diag = parsed_id.clone();
            let hook_for_diag = hook_id.clone();
            let res = management_off_thread(cx, async move {
                let cfg = runtime.config();
                let svc =
                    vibex_config_switch::PluginConfigService::new(&cfg.home_dir, &cfg.database_path);
                let detail = svc.get_plugin_detail(&parsed_id)?;
                let plugin = detail.plugin;
                let webhook = plugin
                    .manifest
                    .contributes
                    .webhooks
                    .iter()
                    .find(|w| w.id == hook_id)
                    .cloned()
                    .ok_or_else(|| {
                        vibex_core::VibexError::validation(
                            "plugin_webhook_not_found",
                            format!("webhook `{hook_id}` not declared on plugin `{parsed_id}`"),
                        )
                    })?;
                let secret = svc
                    .resolve_plugin_secret_plaintext(&parsed_id, &webhook.secret_setting)?
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        vibex_core::VibexError::permission(
                            "plugin_webhook_secret_missing",
                            format!(
                                "configure secret `{}` in Settings before testing webhook `{hook_id}`",
                                webhook.secret_setting
                            ),
                        )
                    })?;
                let now_ms = vibex_core::unix_timestamp_ms();
                let body = serde_json::to_vec(&serde_json::json!({
                    "simulated": true,
                    "source": "vibex_diagnostics",
                    "hookId": hook_id,
                    "triggeredAtMs": now_ms,
                }))
                .unwrap_or_default();
                let mut headers = BTreeMap::new();
                headers.insert("content-type".to_owned(), "application/json".to_owned());
                let sig_header = webhook
                    .signature_header
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(match webhook.auth_kind {
                        vibex_core::PluginWebhookAuthKind::HmacSha256 => "x-hub-signature-256",
                        vibex_core::PluginWebhookAuthKind::BearerToken => "authorization",
                        vibex_core::PluginWebhookAuthKind::StaticHeader => "x-webhook-token",
                    })
                    .to_ascii_lowercase();
                let sig_val = match webhook.auth_kind {
                    vibex_core::PluginWebhookAuthKind::HmacSha256 => {
                        format!(
                            "sha256={}",
                            vibex_desktop_runtime::hmac_sha256_hex(secret.as_bytes(), &body)
                        )
                    }
                    vibex_core::PluginWebhookAuthKind::BearerToken => format!("Bearer {secret}"),
                    vibex_core::PluginWebhookAuthKind::StaticHeader => secret,
                };
                headers.insert(sig_header, sig_val);
                if let Some(delivery_hdr) = webhook
                    .delivery_id_header
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    headers.insert(
                        delivery_hdr.to_ascii_lowercase(),
                        format!("sim-{now_ms}"),
                    );
                }
                if let Some(event_hdr) = webhook
                    .event_type_header
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    headers.insert(event_hdr.to_ascii_lowercase(), "vibex.simulated".to_owned());
                }
                runtime
                    .ingest_plugin_webhook(vibex_core::PluginWebhookIngestRequest {
                        plugin_slug: plugin.slug,
                        hook_id,
                        headers,
                        body,
                    })
                    .await
                    .map_err(vibex_backend::BackendError::from)
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(outcome) => {
                        if let Some(reg) = diagnostics.as_ref() {
                            reg.record(
                                &pid_for_diag,
                                crate::plugin_host::PluginDiagnosticLevel::Info,
                                "webhook_simulator",
                                "plugin_webhook_simulated",
                                format!(
                                    "Simulated webhook `{hook_for_diag}` accepted={} duplicate={}",
                                    outcome.accepted, outcome.duplicate
                                ),
                            );
                        }
                        this.plugins.notice = Some(
                            management_locale_text(
                                "Simulated webhook delivered successfully",
                                "测试 Webhook 已成功触发",
                                "測試 Webhook 已成功觸發",
                            )
                            .to_owned(),
                        );
                    }
                    Err(err) => {
                        if let Some(reg) = diagnostics.as_ref() {
                            reg.record(
                                &pid_for_diag,
                                crate::plugin_host::PluginDiagnosticLevel::Error,
                                "webhook_simulator",
                                &err.code,
                                &err.message,
                            );
                        }
                        this.plugins.error = Some(err.message);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn run_reload_local_plugin(
        &mut self,
        plugin_id: String,
        directory: String,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(parsed_id) = PluginId::parse(plugin_id.clone()) else {
            return;
        };
        self.set_plugin_busy(
            "reload",
            Some(plugin_id.clone()),
            management_locale_text(
                "Reloading local plugin...",
                "正在重载本地插件...",
                "正在重載本機外掛...",
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                // Preserve already-granted permissions while keeping any newly
                // added manifest capabilities denied closed until approved.
                let approved_permissions = backend
                    .plugin()
                    .get_plugin_detail(PluginDetailRequest {
                        plugin_id: parsed_id,
                    })
                    .await
                    .ok()
                    .map(|detail| {
                        detail
                            .permissions
                            .into_iter()
                            .filter(|g| g.granted)
                            .map(|g| g.capability_key)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let installed = backend
                    .plugin()
                    .attach_local_plugin(MutationRequest::new(PluginLocalAttachRequest {
                        directory,
                        created_by_session_id: None,
                        approved_permissions,
                    }))
                    .await?;
                let detail = backend
                    .plugin()
                    .get_plugin_detail(PluginDetailRequest {
                        plugin_id: installed.plugin_id.clone(),
                    })
                    .await
                    .ok();
                Ok::<_, vibex_backend::BackendError>((installed, detail))
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok((installed, detail)) => {
                        if let Some(existing) = this
                            .plugins
                            .installed
                            .iter_mut()
                            .find(|p| p.plugin_id == installed.plugin_id)
                        {
                            *existing = installed.clone();
                        }
                        if this.plugins.selected_detail_id.as_deref()
                            == Some(installed.plugin_id.as_str())
                            && let Some(detail) = detail
                        {
                            this.plugins.installed_detail = Some(detail);
                        }
                        this.plugins.notice = Some(
                            management_locale_text(
                                "Reloaded {name} v{version}",
                                "已重载 {name} v{version}",
                                "已重載 {name} v{version}",
                            )
                            .replace("{name}", &installed.display_name)
                            .replace("{version}", &installed.installed_version),
                        );
                        this.reload_desktop_plugin_themes(None, cx);
                        cx.emit(ManagementEvent::PluginsCatalogChanged);
                        this.refresh_plugins_installed(cx);
                        this.refresh(cx);
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_check_publish_plugin_folder(&mut self, directory: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let auth_gen = self.plugins.authority_generation;
        self.plugins.publish_check_generation =
            self.plugins.publish_check_generation.wrapping_add(1);
        let check_gen = self.plugins.publish_check_generation;
        if let Some(modal) = self.plugins.publish_modal.as_mut() {
            modal.checking = true;
            modal.published_result = None;
        }
        self.plugins.error = None;
        cx.notify();
        let dir_for_inventory = directory.clone();
        cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                let report = backend
                    .plugin()
                    .check_local_plugin(PluginLocalCheckRequest { directory })
                    .await?;
                let files =
                    collect_publish_preview_file_list(std::path::Path::new(&dir_for_inventory));
                Ok::<_, vibex_backend::BackendError>((report, files))
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.plugins.authority_generation != auth_gen
                    || this.plugins.publish_check_generation != check_gen
                {
                    return;
                }
                if let Some(modal) = this.plugins.publish_modal.as_mut() {
                    modal.checking = false;
                }
                match res {
                    Ok((report, files)) => {
                        if let Some(modal) = this.plugins.publish_modal.as_mut() {
                            modal.report = Some(report);
                            modal.files = files;
                        }
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_confirm_publish_plugin(
        &mut self,
        source_dir: String,
        visibility: PluginVisibility,
        release_notes: String,
        submit_registry_pr: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if let Some(modal) = self.plugins.publish_modal.as_mut() {
            modal.checking = false;
            modal.busy = true;
            modal.published_result = None;
        }
        self.plugins.error = None;
        cx.notify();

        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .publish_plugin(MutationRequest::new(PluginPublishRequest {
                        source_dir,
                        visibility,
                        release_notes,
                        submit_registry_pr,
                    }))
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(modal) = this.plugins.publish_modal.as_mut() {
                    modal.busy = false;
                    match res {
                        Ok(published) => {
                            this.plugins.notice = Some(
                                management_locale_text(
                                    "Published {name} v{version} to {url}",
                                    "已发布 {name} v{version} 至 {url}",
                                    "已發佈 {name} v{version} 至 {url}",
                                )
                                .replace("{name}", published.plugin_id.as_str())
                                .replace("{version}", &published.version)
                                .replace("{url}", &published.release_url),
                            );
                            modal.published_result = Some(published);
                            this.refresh_published_plugins(cx);
                        }
                        Err(err) => {
                            this.plugins.error = Some(err.message);
                        }
                    }
                }
                cx.notify();
            });
        }));
    }

    fn run_set_published_visibility(
        &mut self,
        plugin_id: String,
        visibility: PluginVisibility,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(parsed) = PluginId::parse(plugin_id.clone()) else {
            return;
        };
        let display_name = self.resolve_plugin_display_name(&plugin_id);
        let vis_verb = match visibility {
            PluginVisibility::Public => management_locale_text(
                "Making `{name}` public on GitHub...",
                "正在将“{name}”设为公开...",
                "正在將「{name}」設為公開...",
            ),
            PluginVisibility::Private => management_locale_text(
                "Making `{name}` private on GitHub...",
                "正在将“{name}”设为仅自己可见...",
                "正在將「{name}」設為僅自己可見...",
            ),
            PluginVisibility::Unlisted => management_locale_text(
                "Unlisting `{name}` from marketplace index...",
                "正在取消“{name}”的公开索引...",
                "正在取消「{name}」的公開索引...",
            ),
        }
        .replace("{name}", &display_name);
        self.set_plugin_busy("visibility", Some(plugin_id), vis_verb);
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .set_published_visibility(MutationRequest::new(PluginVisibilityRequest {
                        plugin_id: parsed,
                        visibility,
                    }))
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(summary) => {
                        let visibility_label = match summary.visibility {
                            PluginVisibility::Public => {
                                management_locale_text("Public", "公开", "公開")
                            }
                            PluginVisibility::Private => {
                                management_locale_text("Only me", "仅自己可见", "僅自己可見")
                            }
                            PluginVisibility::Unlisted => {
                                management_locale_text("Unlisted", "已下架", "已下架")
                            }
                        };
                        this.plugins.notice = Some(
                            management_locale_text(
                                "Updated visibility for `{slug}` to {visibility}",
                                "已将“{slug}”的可见性更新为{visibility}",
                                "已將「{slug}」的可見性更新為{visibility}",
                            )
                            .replace("{slug}", &summary.slug)
                            .replace("{visibility}", visibility_label),
                        );
                        this.refresh_published_plugins(cx);
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    fn run_withdraw_published_version(
        &mut self,
        plugin_id: String,
        version: String,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(parsed) = PluginId::parse(plugin_id.clone()) else {
            return;
        };
        let display_name = self.resolve_plugin_display_name(&plugin_id);
        self.set_plugin_busy(
            "withdraw",
            Some(plugin_id),
            format!(
                "{} “{display_name}” v{version}...",
                management_locale_text("Withdrawing", "正在撤回", "正在撤回")
            ),
        );
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .withdraw_published_version(MutationRequest::new(
                        PluginWithdrawVersionRequest {
                            plugin_id: parsed,
                            version,
                        },
                    ))
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.clear_plugin_busy();
                match res {
                    Ok(()) => {
                        this.plugins.notice = Some(
                            management_locale_text(
                                "Release withdrawn on GitHub",
                                "已撤回 GitHub 上的该发布版本",
                                "已撤回 GitHub 上的該發佈版本",
                            )
                            .to_owned(),
                        );
                        this.refresh_published_plugins(cx);
                    }
                    Err(err) => this.plugins.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }
}

fn collect_publish_preview_file_list(root: &std::path::Path) -> Vec<String> {
    const MAX_PREVIEW_FILES: usize = 40;
    const MAX_DEPTH: usize = 10;

    fn walk(root: &std::path::Path, dir: &std::path::Path, depth: usize, out: &mut Vec<String>) {
        if depth > MAX_DEPTH || out.len() >= MAX_PREVIEW_FILES {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut children: Vec<std::path::PathBuf> =
            entries.flatten().map(|entry| entry.path()).collect();
        children.sort();
        for path in children {
            if out.len() >= MAX_PREVIEW_FILES {
                break;
            }
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default();
            if matches!(
                name.as_ref(),
                ".git" | "node_modules" | "target" | ".DS_Store"
            ) {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                walk(root, &path, depth + 1, out);
            } else if meta.is_file()
                && let Ok(rel) = path.strip_prefix(root)
            {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }

    let mut out = Vec::new();
    walk(root, root, 0, &mut out);
    out
}

fn is_remote_payload_invalid_error(err: &vibex_backend::BackendError) -> bool {
    err.code == "remote_agent_payload_invalid"
        || err
            .message
            .contains("remote Agent operation payload is invalid")
}

fn should_fallback_remote_market_category(
    is_remote: bool,
    category: Option<PluginCategory>,
    err: &vibex_backend::BackendError,
) -> bool {
    is_remote
        && matches!(
            category,
            Some(PluginCategory::Connector | PluginCategory::Other)
        )
        && is_remote_payload_invalid_error(err)
}

fn filter_market_search_response_for_category(
    mut resp: vibex_core::PluginMarketSearchResponse,
    category: PluginCategory,
) -> vibex_core::PluginMarketSearchResponse {
    resp.entries.retain(|entry| entry.category == category);
    resp.total_matches = resp.entries.len();
    resp.has_more = false;
    resp.next_cursor = None;
    resp
}

/// Checks whether `target_dir` conflicts with scaffolding a brand-new plugin.
///
/// Returns `None` when the directory does not exist yet or is an empty real
/// directory (matching `inspect_scaffold_target`), `Some(true)` when it is a
/// non-empty real directory that the user can continue developing inside, and
/// `Some(false)` when a file/symlink/unreadable entry occupies the path.
fn inspect_local_create_conflict(target_dir: &std::path::Path) -> Option<bool> {
    let meta = match std::fs::symlink_metadata(target_dir) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(_) => return Some(false),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Some(false);
    }
    match std::fs::read_dir(target_dir) {
        Ok(mut entries) => entries.next().is_some().then_some(true),
        Err(_) => Some(false),
    }
}

fn next_available_plugin_slug(slug: &str, mut is_taken: impl FnMut(&str) -> bool) -> String {
    let (base, start_num) = match slug.rsplit_once('-') {
        Some((prefix, suffix))
            if !prefix.is_empty()
                && !suffix.is_empty()
                && suffix.bytes().all(|b| b.is_ascii_digit()) =>
        {
            let next = suffix.parse::<u32>().unwrap_or(1).saturating_add(1);
            (prefix, next.max(2))
        }
        _ => (slug, 2),
    };
    for n in start_num..start_num.saturating_add(100) {
        let suffix = format!("-{n}");
        let max_base = 48usize.saturating_sub(suffix.len());
        let trimmed_base = base[..base.len().min(max_base)].trim_end_matches('-');
        let prefix = if trimmed_base.is_empty() {
            "plugin"
        } else {
            trimmed_base
        };
        let candidate = format!("{prefix}{suffix}");
        if vibex_core::is_plugin_segment(&candidate, 48) && !is_taken(&candidate) {
            return candidate;
        }
    }
    format!("{base}-next")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_market_category_fallback_triggers_only_for_new_categories_on_older_remotes() {
        let payload_err = vibex_backend::BackendError::from(vibex_core::VibexError::validation(
            "remote_agent_payload_invalid",
            "remote Agent operation payload is invalid",
        ));
        let network_err = vibex_backend::BackendError::from(vibex_core::VibexError::new(
            vibex_core::ErrorCategory::Remote,
            "remote_unavailable",
            "connection lost",
        ));

        assert!(should_fallback_remote_market_category(
            true,
            Some(PluginCategory::Connector),
            &payload_err,
        ));
        assert!(should_fallback_remote_market_category(
            true,
            Some(PluginCategory::Other),
            &payload_err,
        ));
        assert!(!should_fallback_remote_market_category(
            false,
            Some(PluginCategory::Connector),
            &payload_err,
        ));
        assert!(!should_fallback_remote_market_category(
            true,
            Some(PluginCategory::Theme),
            &payload_err,
        ));
        assert!(!should_fallback_remote_market_category(
            true,
            Some(PluginCategory::Connector),
            &network_err,
        ));
    }

    #[test]
    fn filter_market_search_response_for_category_retains_matching_entries_and_clears_paging() {
        let make_entry = |id: &str, category: PluginCategory| PluginMarketEntry {
            plugin_id: PluginId::parse(id).unwrap(),
            slug: id.split('.').nth(1).unwrap().to_owned(),
            name: id.to_owned(),
            name_locales: BTreeMap::new(),
            publisher: "vibex-ai".to_owned(),
            trust_tier: PluginTrustTier::Official,
            category,
            description: String::new(),
            description_locales: BTreeMap::new(),
            latest_version: "1.0.0".to_owned(),
            compatible_version: Some("1.0.0".to_owned()),
            min_vibex_version: "0.2.0".to_owned(),
            repository_url: None,
            homepage_url: None,
            license: Some("MIT".to_owned()),
            stars: 0,
            downloads: 0,
            has_native_ui: true,
            has_themes: false,
            has_mcp_servers: false,
            theme_swatch: None,
            updated_at_ms: 0,
        };
        let resp = vibex_core::PluginMarketSearchResponse {
            entries: vec![
                make_entry("vibex-ai.theme", PluginCategory::Theme),
                make_entry("vibex-ai.linear", PluginCategory::Connector),
            ],
            total_matches: 2,
            has_more: true,
            next_cursor: Some("cursor-1".to_owned()),
            catalog_generated_at_ms: Some(123),
            catalog_stale: false,
        };

        let filtered = filter_market_search_response_for_category(resp, PluginCategory::Connector);
        assert_eq!(filtered.entries.len(), 1);
        assert_eq!(filtered.entries[0].plugin_id.as_str(), "vibex-ai.linear");
        assert_eq!(filtered.total_matches, 1);
        assert!(!filtered.has_more);
        assert!(filtered.next_cursor.is_none());
    }

    #[test]
    fn plugin_host_state_reset_preserves_user_favorites_across_instance_switch() {
        let mut state = PluginCenterHostState::default();
        state
            .favorite_plugin_ids
            .insert("vibex-ai.notion-connector".to_owned());
        state.favorites_path = Some(PathBuf::from("/tmp/management-plugin-favorites.json"));
        state.initialized = true;

        state.reset_for_instance_switch();

        assert!(!state.initialized);
        assert!(
            state
                .favorite_plugin_ids
                .contains("vibex-ai.notion-connector"),
            "user plugin favorites should survive authority switches"
        );
        assert_eq!(
            state.favorites_path.as_deref(),
            Some(std::path::Path::new(
                "/tmp/management-plugin-favorites.json"
            ))
        );
    }

    #[gpui::test]
    fn toggle_plugin_favorite_persists_and_reloads_from_local_home(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_component::init);
        let dir = tempfile::tempdir().unwrap();
        let (center, cx) = cx.add_window_view(ManagementCenter::new);

        center.update(cx, |center, cx| {
            center.local_home_dir = Some(dir.path().to_path_buf());
            center.toggle_plugin_favorite("vibex-ai.todo".to_owned(), cx);
            assert!(
                center
                    .build_plugins_slice()
                    .favorite_plugin_ids
                    .contains("vibex-ai.todo")
            );

            // Simulate a fresh load from disk.
            center.plugins.favorite_plugin_ids.clear();
            center.plugins.favorites_path = None;
            center.ensure_plugin_favorites_loaded();
            assert!(
                center.plugins.favorite_plugin_ids.contains("vibex-ai.todo"),
                "favorited plugin should reload from management-plugin-favorites.json"
            );

            // Toggling again removes the favorite and updates disk.
            center.toggle_plugin_favorite("vibex-ai.todo".to_owned(), cx);
            assert!(!center.plugins.favorite_plugin_ids.contains("vibex-ai.todo"));
        });

        let saved: Vec<String> = serde_json::from_slice(
            &std::fs::read(dir.path().join("management-plugin-favorites.json")).unwrap(),
        )
        .unwrap();
        assert!(saved.is_empty());
    }
}
