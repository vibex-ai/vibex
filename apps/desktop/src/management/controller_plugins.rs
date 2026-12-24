//! Desktop GPUI controller for the Config Center `Plugins` tab.
//!
//! Owns host-side plugin marketplace state, asynchronous `PluginBackend`
//! invocations off the GPUI thread, proxied marketplace icon caching, native
//! folder/archive file pickers, and zero-restart desktop theme hot-reload and
//! live try-on coordination.

use std::collections::BTreeSet;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use gpui::{Context, PathPromptOptions, Task, Window};
use vibex_backend::MutationRequest;
use vibex_core::{
    InstalledPlugin, PluginAdvisory, PluginAutoUpdateRequest, PluginBatchIdsRequest,
    PluginCategory, PluginCheckReport, PluginDetailRequest, PluginDetailResponse, PluginId,
    PluginInstallRequest, PluginLifecycleState, PluginLocalAttachRequest, PluginLocalCheckRequest,
    PluginMarketDetail, PluginMarketDetailRequest, PluginMarketEntry, PluginMarketSearchRequest,
    PluginPermissionsUpdateRequest, PluginPinVersionRequest, PluginSecretSetRequest,
    PluginSetEnabledRequest, PluginSettingsUpdateRequest, PluginSwitchVersionRequest,
    PluginThemePreviewRequest, PluginToolsExposedRequest, PluginTrustTier, PluginUninstallRequest,
    PluginUpdateCandidate, PluginUpdateRequest, PublishedPluginsResponse,
};
use vibex_management_ui::bridge::{PluginDiagnosticLogItem, PluginRuntimeDiagnosticsView};
use vibex_management_ui::{
    ManagementCommand, PluginMarketSort, PluginThemePreviewBannerView, PluginsSlice, PluginsSubView,
};

use super::{ManagementCenter, ManagementEvent, management_locale_text, management_off_thread};
use crate::plugin_host::PluginDiagnosticsRegistry;

#[derive(Default)]
pub(super) struct PluginCenterHostState {
    pub initialized: bool,
    pub diagnostics: Option<PluginDiagnosticsRegistry>,
    pub sub_view: PluginsSubView,
    pub loading: bool,
    pub busy_action: Option<String>,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub installed: Vec<InstalledPlugin>,
    pub advisories: Vec<PluginAdvisory>,
    pub idle_plugin_ids: Vec<PluginId>,
    pub update_candidates: Vec<PluginUpdateCandidate>,
    pub market_entries: Vec<PluginMarketEntry>,
    pub market_total: usize,
    pub market_has_more: bool,
    pub market_next_cursor: Option<String>,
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
    pub pending_update_review: Option<PluginUpdateCandidate>,
    pub import_modal_open: bool,
    pub import_path_nonce: u64,
    pub import_path_seed: String,
    pub import_report: Option<PluginCheckReport>,
    pub published: Option<PublishedPluginsResponse>,
    pub theme_preview: Option<PluginThemePreviewBannerView>,
    pub icon_requested: BTreeSet<String>,
    pub installed_task: Option<Task<()>>,
    pub market_task: Option<Task<()>>,
    pub detail_task: Option<Task<()>>,
    pub action_task: Option<Task<()>>,
}

impl PluginCenterHostState {
    pub fn reset(&mut self) {
        *self = Self::default();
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

    pub(super) fn open_plugins_section(&mut self, cx: &mut Context<Self>) {
        self.plugins.error = None;
        self.refresh_plugins_installed(cx);
        if !self.plugins.initialized {
            self.plugins.initialized = true;
            self.search_plugin_market(false, cx);
            self.refresh_published_plugins(cx);
        }
    }

    pub(super) fn build_plugins_slice(&self) -> PluginsSlice {
        let p = &self.plugins;
        PluginsSlice {
            sub_view: p.sub_view,
            loading: p.loading,
            busy_action: p.busy_action.clone(),
            error: p.error.clone(),
            notice: p.notice.clone(),
            installed: p.installed.clone(),
            advisories: p.advisories.clone(),
            idle_plugin_ids: p.idle_plugin_ids.clone(),
            update_candidates: p.update_candidates.clone(),
            market_entries: p.market_entries.clone(),
            market_total: p.market_total,
            market_has_more: p.market_has_more,
            market_next_cursor: p.market_next_cursor.clone(),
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
            pending_update_review: p.pending_update_review.clone(),
            import_modal_open: p.import_modal_open,
            import_path_nonce: p.import_path_nonce,
            import_path_seed: p.import_path_seed.clone(),
            import_report: p.import_report.clone(),
            published: p.published.clone(),
            theme_preview: p.theme_preview.clone(),
            runtime_diagnostics: p
                .selected_detail_id
                .as_deref()
                .and_then(|raw| PluginId::parse(raw).ok())
                .and_then(|pid| p.diagnostics.as_ref().map(|reg| reg.snapshot(&pid)))
                .map(|snap| PluginRuntimeDiagnosticsView {
                    active_mounts: snap.metrics.active_mounts,
                    total_mounts: snap.metrics.total_mounts,
                    rpc_allowed_count: snap.metrics.rpc_allowed_count,
                    rpc_denied_count: snap.metrics.rpc_denied_count,
                    error_count: snap.metrics.error_count,
                    reload_count: snap.metrics.reload_count,
                    last_error: snap.metrics.last_error,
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
                }),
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
        _window: &mut Window,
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
            ManagementCommand::LoadMorePluginMarket => {
                self.search_plugin_market(true, cx);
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
            ManagementCommand::InstallPlugin {
                plugin_id,
                version,
                source_uri,
                approved_permissions,
            } => {
                self.run_install_plugin(plugin_id, version, source_uri, approved_permissions, cx);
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
                self.run_try_plugin_theme(plugin_id, theme_slug, cx);
                None
            }
            ManagementCommand::RevertPluginThemePreview => {
                self.revert_plugin_theme_preview(cx);
                None
            }
            ManagementCommand::OpenPluginView { plugin_id, view_id } => {
                cx.emit(ManagementEvent::OpenPluginView { plugin_id, view_id });
                None
            }
            ManagementCommand::StartCreatePluginWithAi => {
                self.plugins.notice = Some(
                    management_locale_text(
                        "AI plugin authoring skill & one-click scaffold launches in Phase 3. You can import and live-test any local plugin folder right now via Import.",
                        "AI 一键创建插件工作流将在 Phase 3 上线。现在已可通过右上角“导入插件”加载本地目录并实时预览主题与能力包。",
                        "AI 一鍵建立外掛工作流將於 Phase 3 上線。現在已可透過右上角「匯入外掛」載入本機資料夾並即時預覽主題與能力包。",
                    )
                    .to_string(),
                );
                cx.notify();
                None
            }
            other => Some(other),
        }
    }

    fn reload_desktop_plugin_themes(&self, cx: &mut Context<Self>) {
        if let Some(runtime) = self.runtime.as_ref() {
            crate::theme::reapply_installed_themes(&runtime.config().home_dir, cx);
        }
        cx.emit(ManagementEvent::PluginsCatalogChanged);
    }

    fn refresh_plugins_installed(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.plugins.loading = true;
        cx.notify();
        self.plugins.installed_task = Some(cx.spawn(async move |this, cx| {
            let result = management_off_thread(cx, async move {
                backend.plugin().list_installed_plugins().await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.plugins.loading = false;
                match result {
                    Ok(resp) => {
                        this.plugins.installed = resp.plugins;
                        this.plugins.advisories = resp.advisories;
                        this.plugins.idle_plugin_ids = resp.idle_plugin_ids;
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
        cx.spawn(async move |this, cx| {
            let result = management_off_thread(cx, async move {
                backend.plugin().list_my_published_plugins().await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(resp) = result {
                    this.plugins.published = Some(resp);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn search_plugin_market(&mut self, append: bool, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if append && (!self.plugins.market_has_more || self.plugins.market_loading_more) {
            return;
        }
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
            trust_tier: self
                .plugins
                .market_official_only
                .then_some(PluginTrustTier::Verified),
            publisher: None,
            limit: 24,
            offset: 0,
            cursor: if append {
                self.plugins.market_next_cursor.clone()
            } else {
                None
            },
        };
        let sort = self.plugins.market_sort;
        cx.notify();
        self.plugins.market_task = Some(cx.spawn(async move |this, cx| {
            let result = management_off_thread(cx, async move {
                backend.plugin().search_plugin_market(request).await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.plugins.market_generation != generation {
                    return;
                }
                this.plugins.market_loading = false;
                this.plugins.market_loading_more = false;
                match result {
                    Ok(mut resp) => {
                        match sort {
                            PluginMarketSort::Popular => resp.entries.sort_by(|a, b| {
                                b.stars.cmp(&a.stars).then(b.downloads.cmp(&a.downloads))
                            }),
                            PluginMarketSort::RecentlyUpdated | PluginMarketSort::Newest => resp
                                .entries
                                .sort_by_key(|a| std::cmp::Reverse(a.updated_at_ms)),
                        }
                        let ids_to_fetch: Vec<PluginId> =
                            resp.entries.iter().map(|e| e.plugin_id.clone()).collect();
                        if append {
                            this.plugins.market_entries.extend(resp.entries);
                        } else {
                            this.plugins.market_entries = resp.entries;
                        }
                        this.plugins.market_total = resp.total_matches;
                        this.plugins.market_has_more = resp.has_more;
                        this.plugins.market_next_cursor = resp.next_cursor;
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

    fn fetch_plugin_market_icons(&mut self, plugin_ids: Vec<PluginId>, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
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
                    && let Some(mime) = icon.mime
                    && !icon.bytes.is_empty()
                {
                    let data_uri =
                        format!("data:{mime};base64,{}", BASE64_STANDARD.encode(&icon.bytes));
                    let _ = this.update(cx, |this, cx| {
                        this.nsh.market_icon_data_uris.insert(key, data_uri);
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
        self.plugins.selected_detail_id = Some(plugin_id_str);
        self.plugins.detail_loading = true;
        self.plugins.installed_detail = None;
        self.plugins.market_detail = None;
        self.plugins.error = None;
        cx.notify();

        let is_installed = self
            .plugins
            .installed
            .iter()
            .any(|p| p.plugin_id == plugin_id);
        self.plugins.detail_task = Some(cx.spawn(async move |this, cx| {
            let id_inst = plugin_id.clone();
            let id_mkt = plugin_id.clone();
            let result = management_off_thread(cx, async move {
                let installed_res = if is_installed {
                    backend
                        .plugin()
                        .get_plugin_detail(PluginDetailRequest { plugin_id: id_inst })
                        .await
                        .ok()
                } else {
                    None
                };
                let market_res = backend
                    .plugin()
                    .get_plugin_market_detail(PluginMarketDetailRequest { plugin_id: id_mkt })
                    .await
                    .ok();
                Ok((installed_res, market_res))
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                this.plugins.detail_loading = false;
                if let Ok((inst, mkt)) = result {
                    this.plugins.installed_detail = inst;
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
        self.plugins.busy_action = Some("check".to_owned());
        self.plugins.error = None;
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
                this.plugins.busy_action = None;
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
        self.plugins.busy_action = Some("attach".to_owned());
        self.plugins.error = None;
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
                this.plugins.busy_action = None;
                match res {
                    Ok(installed) => {
                        this.plugins.import_modal_open = false;
                        this.plugins.import_report = None;
                        this.plugins.sub_view = PluginsSubView::Installed;
                        this.plugins.notice = Some(format!(
                            "Loaded {} v{}",
                            installed.display_name, installed.installed_version
                        ));
                        this.reload_desktop_plugin_themes(cx);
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
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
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
        self.plugins.busy_action = Some("install".to_owned());
        self.plugins.error = None;
        cx.notify();
        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .install_plugin(MutationRequest::new(PluginInstallRequest {
                        plugin_id: parsed_id,
                        version,
                        source_uri,
                        approved_permissions,
                    }))
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.plugins.busy_action = None;
                match res {
                    Ok(installed) => {
                        this.plugins.import_modal_open = false;
                        this.plugins.import_report = None;
                        this.plugins.theme_preview = None;
                        this.plugins.notice = Some(format!(
                            "Installed {} v{}",
                            installed.display_name, installed.installed_version
                        ));
                        this.reload_desktop_plugin_themes(cx);
                        this.refresh_plugins_installed(cx);
                        if this.plugins.selected_detail_id.as_deref()
                            == Some(installed.plugin_id.as_str())
                        {
                            this.open_plugin_detail(
                                installed.plugin_id.as_str().to_owned(),
                                false,
                                cx,
                            );
                        }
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
        let Ok(parsed_id) = PluginId::parse(plugin_id) else {
            return;
        };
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
                match res {
                    Ok(_) => {
                        this.reload_desktop_plugin_themes(cx);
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
                match res {
                    Ok(_) => this.open_plugin_detail(plugin_id, false, cx),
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
        self.plugins.busy_action = Some("updates".to_owned());
        self.plugins.error = None;
        cx.notify();
        self.plugins.action_task =
            Some(cx.spawn(async move |this, cx| {
                let res = management_off_thread(cx, async move {
                    backend.plugin().check_plugin_updates().await
                })
                .await;
                let _ = this.update(cx, |this, cx| {
                    this.plugins.busy_action = None;
                    match res {
                        Ok(resp) => {
                            let count = resp.candidates.len();
                            this.plugins.update_candidates = resp.candidates;
                            this.refresh_plugins_installed(cx);
                            this.plugins.notice = Some(if count == 0 {
                                management_locale_text(
                                    "All installed plugins are up to date",
                                    "所有已安装插件均为最新版本",
                                    "所有已安裝外掛皆為最新版本",
                                )
                                .to_string()
                            } else {
                                format!("{count} plugin update(s) available")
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
        self.plugins.busy_action = Some("update".to_owned());
        self.plugins.error = None;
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
                this.plugins.busy_action = None;
                this.plugins.pending_update_review = None;
                match res {
                    Ok(updated) => {
                        this.plugins
                            .update_candidates
                            .retain(|c| c.plugin_id != updated.plugin_id);
                        this.plugins.notice = Some(format!(
                            "Updated {} to v{}",
                            updated.display_name, updated.installed_version
                        ));
                        this.reload_desktop_plugin_themes(cx);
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
                match res {
                    Ok(updated) => {
                        this.plugins.notice = Some(format!(
                            "Switched {} to v{} (pinned)",
                            updated.display_name, updated.installed_version
                        ));
                        this.reload_desktop_plugin_themes(cx);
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
                match res {
                    Ok(()) => {
                        if this.plugins.selected_detail_id.as_deref() == Some(plugin_id.as_str()) {
                            this.plugins.selected_detail_id = None;
                            this.plugins.installed_detail = None;
                        }
                        this.reload_desktop_plugin_themes(cx);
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
        let parsed: Vec<PluginId> = plugin_ids
            .into_iter()
            .filter_map(|s| PluginId::parse(s).ok())
            .collect();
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
                match res {
                    Ok(_) => {
                        this.reload_desktop_plugin_themes(cx);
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
        let parsed: Vec<PluginId> = plugin_ids
            .into_iter()
            .filter_map(|s| PluginId::parse(s).ok())
            .collect();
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
                match res {
                    Ok(_) => {
                        this.reload_desktop_plugin_themes(cx);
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
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(parsed_id) = PluginId::parse(plugin_id.clone()) else {
            return;
        };
        let plugin_name = self
            .plugins
            .installed
            .iter()
            .find(|p| p.plugin_id == parsed_id)
            .map(|p| p.display_name.clone())
            .or_else(|| {
                self.plugins
                    .market_entries
                    .iter()
                    .find(|e| e.plugin_id == parsed_id)
                    .map(|e| e.name.clone())
            })
            .unwrap_or_else(|| plugin_id.clone());
        let is_installed = self
            .plugins
            .installed
            .iter()
            .any(|p| p.plugin_id == parsed_id);

        self.plugins.action_task = Some(cx.spawn(async move |this, cx| {
            let id_req = parsed_id.clone();
            let res = management_off_thread(cx, async move {
                backend
                    .plugin()
                    .preview_plugin_theme(PluginThemePreviewRequest {
                        plugin_id: id_req,
                        version: None,
                        theme_slug,
                    })
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(payload) => {
                        if let Some(runtime) = this.runtime.as_ref() {
                            match crate::theme::preview_live_plugin_theme(
                                &runtime.config().home_dir,
                                &payload.plugin_id,
                                payload.plugin_id.slug(),
                                &payload.theme_id,
                                &payload.theme_json,
                                cx,
                            ) {
                                Ok(()) => {
                                    this.plugins.theme_preview =
                                        Some(PluginThemePreviewBannerView {
                                            plugin_id: payload.plugin_id.as_str().to_owned(),
                                            plugin_name: plugin_name.clone(),
                                            theme_id: payload.theme_id,
                                            theme_name: plugin_name,
                                            installed: is_installed,
                                        });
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

    pub(super) fn revert_plugin_theme_preview(&mut self, cx: &mut Context<Self>) {
        self.plugins.theme_preview = None;
        if let Some(runtime) = self.runtime.as_ref() {
            crate::theme::revert_live_plugin_theme_preview(&runtime.config().home_dir, cx);
        }
        cx.notify();
    }
}
