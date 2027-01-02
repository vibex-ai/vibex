//! Desktop GPUI ↔ NSH bridge for the Config Center (`vibex-management-ui`).
//!
//! Owns the embedded `nsh_platform_gpui::AppView` lifecycle via
//! [`crate::nsh_host::NshSurfaceHost`], Arc-sharded [`ManagementSnapshot`]
//! projection, runtime-fetched market icon base64 data URI cache, interactive
//! CLI auth terminal modal overlay layering, and command-channel dispatch into
//! `controller_agents.rs` and `controller_resources.rs`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use futures_util::StreamExt as _;
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Styled as _, Window, div,
};
use gpui_component::ActiveTheme as _;
use vibex_core::{
    AgentAuthContextStatus, AgentAuthMethodEffect, AgentAuthMethodKind, AgentBuiltinTool,
    AgentInstallStatus, AgentManagedInstallActivity, AgentManagedInstallProgress,
    AgentManagedInstallStage, AgentManagedInstallStatus, AgentSnapshotEntry, AgentSourceKind,
    BrowserToolDelivery, ComputerUseDelivery, unix_timestamp_ms,
};
use vibex_desktop_model::{AgentOrderEntry, ManagementSection, ordered_agent_ids};
use vibex_management_ui::{
    AgentAuthBrowserHandoffView, AgentAuthEnvVarView, AgentAuthMethodView, AgentAuthStatusTone,
    AgentAuthTerminalStatus, AgentAuthTerminalView, AgentAuthView, AgentBuiltinToolAction,
    AgentBuiltinToolState, AgentDefaultSourceView, AgentInstallView, AgentPickerProviderItem,
    AgentPickerRouteGroupItem, AgentProfileModelItem, AgentProviderModalMode,
    AgentProviderModalTab, AgentProviderModalView, AgentProviderProfileItem, AgentRouteGroupItem,
    AgentSidebarItem, AgentTargetInfo, AgentsSlice, GatewayLiveSlice, ManagementBridge,
    ManagementCommand, ManagementRoot, ManagementSnapshot, McpEditorDraftInit, McpSlice,
    NativeImportCandidateView, NativeImportSourceGroupView, NavSummarySlice, PluginsSlice,
    PromptEditorDraftInit, PromptsSlice, ProviderHealthTone, ProviderModelImportModalView,
    ProviderNativeImportModalView, ProvidersSlice, SelectedAgentDetailView, SkillEditorDraftInit,
    SkillsSlice,
};
use vibex_nsh_ui::NshLocale;

use crate::nsh_host::{
    NshSurfaceHost, build_nsh_theme_palette, current_nsh_appearance, current_nsh_locale,
    mount_nsh_view,
};

use super::nsh_bridge_providers::join_brand_candidates;
use super::{
    AgentAuthOperationPhase, AgentAuthTerminalState, ManagementCenter, ManagementMutation,
    MarketTransportFilter, ProjectionCredentialSurface, agent_auth_catalog_is_externally_managed,
    agent_auth_catalog_supports_reauthentication, agent_auth_input_key,
    agent_auth_method_is_drivable, agent_auth_method_is_visible, agent_bound_profile_ids,
    agent_uses_shared_provider, compact_native_import_url, management_agent_browser_tool_tip,
    management_agent_computer_tool_tip, management_agent_group,
    management_agent_installation_pending, management_agent_phone_tool_tip,
    management_agent_status_label, management_locale_text, management_model_count,
    management_primary_section, management_resolved_origin_summary, management_route_group_models,
    management_route_group_provider_names, management_unconfigured_label,
    management_user_cli_upgrade_command, native_import_item_status_note,
    native_import_moves_its_secret, native_import_source_label, native_import_sources,
};

/// Host-side state for the NSH root-layer Agent Add Configuration / Edit Model
/// Provider modal.
#[derive(Clone, Debug)]
pub(super) struct AgentProviderModalHostState {
    pub open: bool,
    pub nonce: u64,
    pub agent_id: String,
    pub initial_mode: AgentProviderModalMode,
    pub initial_tab: AgentProviderModalTab,
    pub editing_profile_id: Option<String>,
    pub shared_profile_id: Option<String>,
    pub display_name: String,
    pub note: String,
    pub website_url: String,
    pub base_url: String,
    pub secret_configured: bool,
    pub secret_loaded: Option<String>,
    pub protocol_base_urls: Vec<(vibex_core::ProviderModelWireApi, String)>,
    pub headers: Vec<(String, String)>,
    pub provider_options: vibex_core::ProviderOptions,
    pub configured_models: Vec<AgentProfileModelItem>,
    pub fetched_nonce: u64,
    pub fetched_models: Vec<AgentProfileModelItem>,
    pub detected_wire_api: Option<vibex_core::ProviderModelWireApi>,
    pub error: Option<String>,
}

impl Default for AgentProviderModalHostState {
    fn default() -> Self {
        Self {
            open: false,
            nonce: 0,
            agent_id: String::new(),
            initial_mode: AgentProviderModalMode::default(),
            initial_tab: AgentProviderModalTab::default(),
            editing_profile_id: None,
            shared_profile_id: None,
            display_name: String::new(),
            note: String::new(),
            website_url: String::new(),
            base_url: String::new(),
            secret_configured: false,
            secret_loaded: None,
            protocol_base_urls: Vec::new(),
            headers: Vec::new(),
            provider_options: vibex_core::ProviderOptions::empty(),
            configured_models: Vec::new(),
            fetched_nonce: 0,
            fetched_models: Vec::new(),
            detected_wire_api: None,
            error: None,
        }
    }
}

/// Per-`ManagementCenter` state backing the embedded NSH Config Center surface.
#[derive(Default)]
pub(super) struct ManagementNshState {
    pub host: Option<NshSurfaceHost<Arc<ManagementSnapshot>, ManagementCommand>>,
    pub enter_seq: u64,
    /// `true` while Config Center is off-screen so the retained NSH surface
    /// parks its reveal slots and avoids a 1-frame flash when re-opened.
    pub page_hidden: bool,
    pub agent_detail_open: bool,
    pub custom_agent_editor_nonce: u64,
    pub auth_callback_handoff_nonce: u64,
    pub auth_terminal_modal_open: bool,
    pub last_auth_terminal_id: Option<String>,
    pub mcp_editor_nonce: u64,
    pub mcp_pending_discard_nonce: u64,
    pub mcp_pending_discard_section: Option<ManagementSection>,
    pub mcp_market_query_nonce: u64,
    pub mcp_install_nonce: u64,
    pub skill_editor_nonce: u64,
    pub skill_pending_discard_nonce: u64,
    pub skill_pending_discard_section: Option<ManagementSection>,
    pub skill_market_query_nonce: u64,
    pub skill_install_nonce: u64,
    pub prompt_editor_nonce: u64,
    pub pending_discard_nonce: u64,
    pub pending_discard_section: Option<ManagementSection>,
    // Phase 3: Providers & Gateway nonces, draft-fetch state, model import modal & live seq
    pub provider_form_nonce: u64,
    pub provider_create_nonce: u64,
    pub route_group_form_nonce: u64,
    pub create_route_group_nonce: u64,
    pub gateway_settings_nonce: u64,
    pub gateway_replay_nonce: u64,
    pub gateway_event_seq: u64,
    pub create_preset_id: Option<String>,
    pub create_fetching_models: bool,
    pub create_fetch_generation: u64,
    pub create_fetched_models: Vec<String>,
    pub model_import_nonce: u64,
    pub model_import_modal: Option<ProviderModelImportModalView>,
    pub model_import_catalog: BTreeMap<String, vibex_core::ModelProviderCatalogEntry>,
    pub native_import_modal_open: bool,
    pub agent_provider_modal: AgentProviderModalHostState,
    market_icon_data_uris: BTreeMap<String, String>,
    market_icons_revision: u64,
    cached_icons_revision: Option<u64>,
    last_projected_locale: Option<NshLocale>,
    /// Inline feedback persisted after `present_feedback` drains one-shot toasts,
    /// so error/notice banners inside NSH views remain visible until cleared.
    pub inline_error: Option<String>,
    pub inline_agent_auth_error: Option<String>,
    pub inline_notice: Option<String>,
    cached_nav: Option<Arc<NavSummarySlice>>,
    cached_agents: Option<Arc<Vec<AgentTargetInfo>>>,
    cached_agents_section: Option<Arc<AgentsSlice>>,
    cached_providers_section: Option<Arc<ProvidersSlice>>,
    cached_gateway_live: Option<Arc<GatewayLiveSlice>>,
    cached_icons: Option<Arc<BTreeMap<String, String>>>,
    cached_mcp: Option<Arc<McpSlice>>,
    cached_skills: Option<Arc<SkillsSlice>>,
    cached_prompts: Option<Arc<PromptsSlice>>,
    cached_plugins: Option<Arc<PluginsSlice>>,
}

impl ManagementNshState {
    pub fn clear_inline_feedback(&mut self) {
        self.inline_error = None;
        self.inline_agent_auth_error = None;
        self.inline_notice = None;
    }

    pub fn bump_custom_agent_editor(&mut self) {
        self.custom_agent_editor_nonce = self.custom_agent_editor_nonce.wrapping_add(1);
    }

    pub fn bump_auth_callback_handoff(&mut self) {
        self.auth_callback_handoff_nonce = self.auth_callback_handoff_nonce.wrapping_add(1);
    }

    pub fn bump_mcp_editor(&mut self) {
        self.mcp_editor_nonce = self.mcp_editor_nonce.wrapping_add(1);
    }

    pub fn bump_mcp_pending_discard(&mut self) {
        self.mcp_pending_discard_nonce = self.mcp_pending_discard_nonce.wrapping_add(1);
    }

    pub fn bump_mcp_market_query(&mut self) {
        self.mcp_market_query_nonce = self.mcp_market_query_nonce.wrapping_add(1);
    }

    pub fn bump_mcp_install(&mut self) {
        self.mcp_install_nonce = self.mcp_install_nonce.wrapping_add(1);
    }

    pub fn bump_skill_editor(&mut self) {
        self.skill_editor_nonce = self.skill_editor_nonce.wrapping_add(1);
    }

    pub fn bump_skill_pending_discard(&mut self) {
        self.skill_pending_discard_nonce = self.skill_pending_discard_nonce.wrapping_add(1);
    }

    pub fn bump_skill_market_query(&mut self) {
        self.skill_market_query_nonce = self.skill_market_query_nonce.wrapping_add(1);
    }

    pub fn bump_skill_install(&mut self) {
        self.skill_install_nonce = self.skill_install_nonce.wrapping_add(1);
    }

    pub fn bump_prompt_editor(&mut self) {
        self.prompt_editor_nonce = self.prompt_editor_nonce.wrapping_add(1);
    }

    pub fn bump_pending_discard(&mut self) {
        self.pending_discard_nonce = self.pending_discard_nonce.wrapping_add(1);
    }

    pub fn bump_provider_form(&mut self) {
        self.provider_form_nonce = self.provider_form_nonce.wrapping_add(1);
    }

    pub fn bump_provider_create(&mut self) {
        self.provider_create_nonce = self.provider_create_nonce.wrapping_add(1);
    }

    pub fn bump_route_group_form(&mut self) {
        self.route_group_form_nonce = self.route_group_form_nonce.wrapping_add(1);
    }

    pub fn bump_create_route_group(&mut self) {
        self.create_route_group_nonce = self.create_route_group_nonce.wrapping_add(1);
    }

    pub fn bump_gateway_settings(&mut self) {
        self.gateway_settings_nonce = self.gateway_settings_nonce.wrapping_add(1);
    }

    pub fn bump_gateway_replay(&mut self) {
        self.gateway_replay_nonce = self.gateway_replay_nonce.wrapping_add(1);
    }

    /// Encode fetched raw icon bytes as a `data:<mime>;base64,...` URI and store
    /// it in the NSH icon cache under `key`.
    pub fn store_market_icon(&mut self, key: String, mime: Option<&str>, bytes: &[u8]) {
        if let Some(uri) = encode_market_icon_data_uri(bytes, mime) {
            self.insert_market_icon_uri(key, uri);
        }
    }

    pub fn insert_market_icon_uri(&mut self, key: String, uri: String) {
        if self.market_icon_data_uris.get(&key).map(String::as_str) == Some(uri.as_str()) {
            return;
        }
        self.market_icon_data_uris.insert(key, uri);
        self.market_icons_revision = self.market_icons_revision.wrapping_add(1);
    }

    pub fn remove_market_icon(&mut self, key: &str) {
        if self.market_icon_data_uris.remove(key).is_some() {
            self.market_icons_revision = self.market_icons_revision.wrapping_add(1);
        }
    }

    pub fn retain_market_icons(&mut self, f: impl FnMut(&String, &mut String) -> bool) {
        let prev_len = self.market_icon_data_uris.len();
        self.market_icon_data_uris.retain(f);
        if self.market_icon_data_uris.len() != prev_len {
            self.market_icons_revision = self.market_icons_revision.wrapping_add(1);
        }
    }

    pub fn clear_market_icons(&mut self) {
        if !self.market_icon_data_uris.is_empty() {
            self.market_icon_data_uris.clear();
            self.market_icons_revision = self.market_icons_revision.wrapping_add(1);
        }
    }

    pub fn has_market_icon(&self, key: &str) -> bool {
        self.market_icon_data_uris.contains_key(key)
    }

    #[cfg(test)]
    pub fn market_icons_is_empty(&self) -> bool {
        self.market_icon_data_uris.is_empty()
    }

    /// Drop cached section slices (e.g. on locale switch or runtime instance
    /// change) so every section re-projects cleanly from fresh state.
    pub fn invalidate_section_slice_caches(&mut self) {
        self.cached_agents_section = None;
        self.cached_providers_section = None;
        self.cached_gateway_live = None;
        self.cached_mcp = None;
        self.cached_skills = None;
        self.cached_prompts = None;
        self.cached_plugins = None;
    }

    /// Return the cached `Arc` map of Base64 market icons in O(1) whenever
    /// [`Self::market_icons_revision`] has not changed since the last build.
    pub(super) fn project_market_icons_arc(&mut self) -> Arc<BTreeMap<String, String>> {
        if self.cached_icons_revision == Some(self.market_icons_revision)
            && let Some(existing) = self.cached_icons.as_ref()
        {
            return Arc::clone(existing);
        }
        let arc = Arc::new(self.market_icon_data_uris.clone());
        self.cached_icons = Some(Arc::clone(&arc));
        self.cached_icons_revision = Some(self.market_icons_revision);
        arc
    }

    pub fn stop<T>(&mut self, cx: &Context<T>) {
        if let Some(host) = self.host.take() {
            host.stop(cx);
        }
    }

    fn reuse_or_update_arc<V: PartialEq>(slot: &mut Option<Arc<V>>, next: V) -> Arc<V> {
        if let Some(existing) = slot.as_ref()
            && existing.as_ref() == &next
        {
            return existing.clone();
        }
        let arc = Arc::new(next);
        *slot = Some(arc.clone());
        arc
    }
}

/// Returns true when the Agent can switch between local CLI and Vibex-managed
/// runtime preferences in Config Center (non-custom Agents that have a
/// Vibex-managed distribution).
fn agent_supports_program_preference_switch(agent: &AgentSnapshotEntry) -> bool {
    agent.source_kind != AgentSourceKind::Custom && agent.managed_install.managed
}

/// Encode raw image bytes into a `data:<mime>;base64,...` URI for NSH `ImageSrc`.
pub(super) fn encode_market_icon_data_uri(bytes: &[u8], mime: Option<&str>) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let normalized = mime
        .map(str::trim)
        .filter(|m| m.starts_with("image/"))
        .and_then(|m| m.split(';').next())
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or("image/png");
    let encoded = BASE64_STANDARD.encode(bytes);
    Some(format!("data:{normalized};base64,{encoded}"))
}

impl ManagementCenter {
    /// Updates whether Config Center is currently presented on screen. Pushing
    /// `false` while off-screen parks the retained NSH reveal slots at their
    /// hidden start keyframes so the next sidebar visit never flashes stale
    /// settled content.
    pub fn set_page_visible(&mut self, visible: bool, _cx: &mut Context<Self>) {
        let hidden = !visible;
        if self.nsh.page_hidden == hidden {
            return;
        }
        self.nsh.page_hidden = hidden;
        if !cfg!(test)
            && let Some(host) = self.nsh.host.as_mut()
        {
            let mut next = (*host.last_snapshot).clone();
            next.page_visible = visible;
            next.revision = host.env.next_revision();
            host.push_if_changed(Arc::new(next), true);
        }
    }

    /// Advances the entrance animation sequence so Config Center replays its
    /// staggered page reveal whenever the user navigates into it from the
    /// sidebar, pushing an O(1) shallow copy immediately to the mounted NSH
    /// bridge so the wave starts without waiting for a deferred render frame
    /// and without duplicating the full snapshot build that
    /// [`Self::ensure_nsh_host_for_window`] runs on draw.
    pub fn trigger_page_enter(&mut self, cx: &mut Context<Self>) {
        self.nsh.page_hidden = false;
        self.nsh.enter_seq = self.nsh.enter_seq.saturating_add(1);
        if !cfg!(test)
            && let Some(host) = self.nsh.host.as_mut()
        {
            let mut next = (*host.last_snapshot).clone();
            next.page_visible = true;
            next.enter_seq = self.nsh.enter_seq;
            next.revision = host.env.next_revision();
            host.push_if_changed(Arc::new(next), true);
        }
        cx.notify();
    }
    pub(crate) fn stop_nsh_host(&mut self, cx: &mut Context<Self>) {
        self.nsh.stop(cx);
    }

    #[cfg(test)]
    pub(crate) fn nsh_host_window_id(&self) -> Option<gpui::WindowId> {
        self.nsh.host.as_ref().and_then(|host| host.env.window_id)
    }

    #[cfg(test)]
    pub(crate) fn send_test_nsh_command(&self, cmd: ManagementCommand) -> bool {
        let Some(host) = self.nsh.host.as_ref() else {
            return false;
        };
        host.bridge.send(cmd);
        true
    }

    pub(crate) fn ensure_nsh_host_for_window(
        &mut self,
        reduced_motion: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Recreate the embedded NSH host if the backing GPUI window changed
        // (e.g. close-to-tray restore) or GPUI's TextSystem loaded new fonts.
        if self
            .nsh
            .host
            .as_ref()
            .is_some_and(|host| host.env.needs_host_reset(window, cx))
        {
            self.nsh.stop(cx);
        }

        if self.nsh.host.is_none() {
            let initial = Arc::new(self.build_management_nsh_snapshot(1, reduced_motion, cx));
            let (bridge, mut command_rx) = ManagementBridge::new(Arc::clone(&initial));
            bridge.set_reduced_motion(reduced_motion);

            let (view, env) = mount_nsh_view::<ManagementRoot, ManagementBridge, Self>(
                "ai.vibex.management",
                bridge.clone(),
                reduced_motion,
                true,
                window,
                cx,
            );

            let window_handle = window.window_handle();
            let command_task = cx.spawn(async move |this, cx| {
                while let Some(cmd) = command_rx.next().await {
                    let updated = window_handle.update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| {
                            this.handle_nsh_management_command(cmd, window, cx);
                        })
                    });
                    if updated.is_err() || matches!(updated, Ok(Err(_))) {
                        if this.upgrade().is_none() {
                            break;
                        }
                        tracing::warn!(
                            ?updated,
                            "management NSH command failed to dispatch onto its bound window"
                        );
                    }
                }
            });

            self.nsh.host = Some(NshSurfaceHost {
                view,
                bridge,
                env,
                last_snapshot: initial,
                _command_task: command_task,
            });
        } else {
            let env_changed = if let Some(host) = self.nsh.host.as_mut() {
                host.sync_env(reduced_motion, cx)
            } else {
                false
            };

            let current_revision = self
                .nsh
                .host
                .as_ref()
                .map(|host| host.last_snapshot.revision)
                .unwrap_or(1);
            let mut next_snapshot =
                self.build_management_nsh_snapshot(current_revision, reduced_motion, cx);

            if let Some(host) = self.nsh.host.as_mut() {
                let snapshot_changed = env_changed || next_snapshot != *host.last_snapshot;
                if snapshot_changed {
                    next_snapshot.revision = host.env.next_revision();
                    host.push_if_changed(Arc::new(next_snapshot), true);
                }
            }
        }
    }

    /// Mount (lazily) and synchronize the embedded NSH Config Center `AppView`.
    pub(super) fn render_nsh_surface(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.nsh.page_hidden = false;
        if management_primary_section(self.navigation.active) == ManagementSection::Providers {
            self.ensure_provider_favorites_loaded();
            self.ensure_dismissed_user_presets_loaded();
            self.schedule_gateway_cooldown_refresh(cx);
        } else if management_primary_section(self.navigation.active) == ManagementSection::Plugins {
            self.ensure_plugin_favorites_loaded();
        }

        // Keep the interactive CLI auth terminal modal auto-opened whenever a
        // new PTY auth session starts, and reset cleanly when cleared.
        let current_terminal_id = self
            .agent_auth_terminal
            .as_ref()
            .and_then(|terminal| terminal.terminal_id.as_ref())
            .map(|id| id.as_str().to_string());
        if current_terminal_id != self.nsh.last_auth_terminal_id {
            self.nsh.last_auth_terminal_id = current_terminal_id.clone();
            self.nsh.auth_terminal_modal_open = current_terminal_id.is_some();
        }
        if self.agent_auth_terminal.is_some() {
            self.ensure_agent_auth_terminal_surface(window, cx);
        }

        let reduced_motion = crate::motion::reduced_motion(cx);

        // `nsh_platform_gpui::rt::init` binds a single process-wide `OnceLock`
        // channel to the first GPUI scheduler that mounts an `AppView`. Because
        // `ManagementCenter` opens on `Agents` (routed to NSH) across dozens of
        // parallel `#[gpui::test]` cases, skip mounting `AppView` under unit
        // tests while still exercising snapshot projection and the GPUI auth
        // terminal overlay.
        if cfg!(test) {
            if self
                .nsh
                .host
                .as_ref()
                .is_some_and(|host| host.env.needs_host_reset(window, cx))
            {
                self.nsh.stop(cx);
            }
            let _snapshot = self.build_management_nsh_snapshot(1, reduced_motion, cx);
            let auth_terminal_overlay = self.render_auth_terminal_modal_overlay(window, cx);
            return div()
                .id("management-center-nsh")
                .relative()
                .size_full()
                .min_w_0()
                .min_h_0()
                .bg(cx.theme().background)
                .children(auth_terminal_overlay)
                .into_any_element();
        }

        self.ensure_nsh_host_for_window(reduced_motion, window, cx);

        let Some(view) = self.nsh.host.as_ref().map(|host| host.view.clone()) else {
            return div().size_full().into_any_element();
        };

        let auth_terminal_overlay = self.render_auth_terminal_modal_overlay(window, cx);

        div()
            .id("management-center-nsh")
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .child(view.cached(gpui::StyleRefinement::default().size_full()))
            .children(auth_terminal_overlay)
            .into_any_element()
    }

    /// Project current `ManagementCenter` state into an Arc-sharded
    /// [`ManagementSnapshot`] for NSH `ManagementRoot`.
    pub(super) fn build_management_nsh_snapshot(
        &mut self,
        revision: u64,
        reduced_motion: bool,
        cx: &Context<Self>,
    ) -> ManagementSnapshot {
        let active_section = management_primary_section(self.navigation.active);
        let locale = current_nsh_locale();
        let appearance = current_nsh_appearance(reduced_motion, cx);
        let theme = build_nsh_theme_palette(cx);
        let dark_mode = cx.theme().is_dark();

        if self.nsh.last_projected_locale != Some(locale) {
            self.nsh.invalidate_section_slice_caches();
            self.nsh.last_projected_locale = Some(locale);
        }

        // Ordered agent targets for logos & enablement matrices.
        let visible_agents: Vec<_> = self
            .snapshot
            .agents
            .iter()
            .filter(|agent| agent.is_user_visible())
            .collect();
        let order_entries: Vec<AgentOrderEntry> = visible_agents
            .iter()
            .map(|agent| AgentOrderEntry {
                id: agent.id.as_str().to_string(),
                label: agent.label.clone(),
            })
            .collect();
        let ordered_ids = ordered_agent_ids(&order_entries, &self.agent_ordering);
        let mut agents: Vec<AgentTargetInfo> = visible_agents
            .iter()
            .map(|agent| {
                let id = agent.id.as_str().to_string();
                AgentTargetInfo {
                    brand_identity: id.clone(),
                    display_name: agent.label.clone(),
                    id,
                    added: agent.added,
                }
            })
            .collect();
        agents.sort_by_key(|info| {
            ordered_ids
                .iter()
                .position(|id| id == &info.id)
                .unwrap_or(usize::MAX)
        });

        let gateway_running =
            self.gateway.runtime.status == vibex_core::ModelGatewayStatus::Running;
        let gateway_port = self.gateway.runtime.port;
        let remote_label = if self.runtime.is_none() && self.backend.is_some() {
            Some(
                locale
                    .tr("Remote authority", "远程运行时", "遠端執行階段")
                    .to_string(),
            )
        } else {
            None
        };

        let (plugins_count, plugins_attention) = self.plugins_nav_counts();
        let nav_slice = NavSummarySlice {
            agents_count: visible_agents.iter().filter(|a| a.added).count(),
            providers_count: self.providers.len(),
            mcp_count: self.snapshot.mcp_servers.len(),
            skills_count: self.snapshot.skills.len(),
            prompts_count: self.snapshot.prompts.len(),
            plugins_count,
            plugins_attention,
            gateway_running,
            gateway_port,
            remote_label,
        };

        let nav = ManagementNshState::reuse_or_update_arc(&mut self.nsh.cached_nav, nav_slice);
        let agents_arc =
            ManagementNshState::reuse_or_update_arc(&mut self.nsh.cached_agents, agents);
        let market_icons = self.nsh.project_market_icons_arc();

        let agents_section = if active_section != ManagementSection::Agents
            && let Some(cached) = self.nsh.cached_agents_section.as_ref()
        {
            Arc::clone(cached)
        } else {
            let agents_section_slice = self.build_agents_slice(&ordered_ids, locale);
            ManagementNshState::reuse_or_update_arc(
                &mut self.nsh.cached_agents_section,
                agents_section_slice,
            )
        };

        let (providers_section, gateway_live) = if active_section != ManagementSection::Providers
            && let Some(cached_providers) = self.nsh.cached_providers_section.as_ref()
            && let Some(cached_live) = self.nsh.cached_gateway_live.as_ref()
        {
            (Arc::clone(cached_providers), Arc::clone(cached_live))
        } else {
            let providers_section_slice = self.build_providers_slice(locale);
            let gateway_live_slice = self.build_gateway_live_slice(locale);
            (
                ManagementNshState::reuse_or_update_arc(
                    &mut self.nsh.cached_providers_section,
                    providers_section_slice,
                ),
                ManagementNshState::reuse_or_update_arc(
                    &mut self.nsh.cached_gateway_live,
                    gateway_live_slice,
                ),
            )
        };

        let mcp = if active_section != ManagementSection::Mcp
            && let Some(cached) = self.nsh.cached_mcp.as_ref()
            && cached.dirty == self.navigation.is_dirty(ManagementSection::Mcp)
        {
            Arc::clone(cached)
        } else {
            let mcp_slice = self.build_mcp_slice(cx);
            ManagementNshState::reuse_or_update_arc(&mut self.nsh.cached_mcp, mcp_slice)
        };

        let skills = if active_section != ManagementSection::Skills
            && let Some(cached) = self.nsh.cached_skills.as_ref()
            && cached.dirty == self.navigation.is_dirty(ManagementSection::Skills)
        {
            Arc::clone(cached)
        } else {
            let skills_slice = self.build_skills_slice(cx);
            ManagementNshState::reuse_or_update_arc(&mut self.nsh.cached_skills, skills_slice)
        };

        let prompts = if active_section != ManagementSection::PromptsHooks
            && let Some(cached) = self.nsh.cached_prompts.as_ref()
            && cached.dirty == self.navigation.is_dirty(ManagementSection::PromptsHooks)
        {
            Arc::clone(cached)
        } else {
            let prompts_slice = self.build_prompts_slice();
            ManagementNshState::reuse_or_update_arc(&mut self.nsh.cached_prompts, prompts_slice)
        };

        let plugins = if active_section != ManagementSection::Plugins
            && let Some(cached) = self.nsh.cached_plugins.as_ref()
        {
            Arc::clone(cached)
        } else {
            let plugins_slice = self.build_plugins_slice();
            ManagementNshState::reuse_or_update_arc(&mut self.nsh.cached_plugins, plugins_slice)
        };

        let native_import_modal = self.build_native_import_modal_view();
        let agent_provider_modal = self.build_agent_provider_modal_view(locale);

        ManagementSnapshot {
            revision,
            enter_seq: self.nsh.enter_seq,
            page_visible: !self.nsh.page_hidden,
            theme,
            appearance,
            locale,
            dark_mode,
            active_section,
            refreshing: self.loading,
            nav,
            agents: agents_arc,
            agents_section,
            providers_section,
            gateway_live,
            market_icons,
            mcp,
            skills,
            prompts,
            plugins,
            native_import_modal,
            agent_provider_modal,
        }
    }

    fn build_mcp_slice(&self, cx: &Context<Self>) -> McpSlice {
        let mcp_busy = match &self.mutation {
            Some(ManagementMutation::McpAction(action)) => Some(action.clone()),
            _ => None,
        };
        let mcp_editor_init = self.build_mcp_editor_draft_init(cx);
        McpSlice {
            loading: self.loading,
            busy_action: mcp_busy,
            servers: self.snapshot.mcp_servers.clone(),
            selected_id: self.selected_mcp_id.clone(),
            validation: self.mcp_validation.clone(),
            editor_open: self.mcp_editor_open,
            editor_nonce: self.nsh.mcp_editor_nonce,
            editor_init: mcp_editor_init,
            dirty: self.navigation.is_dirty(ManagementSection::Mcp),
            pending_discard_nonce: self.nsh.mcp_pending_discard_nonce,
            pending_discard_section: self.nsh.mcp_pending_discard_section,
            import_open: self.mcp_import_open,
            discovery: self.mcp_discovery.clone(),
            market_open: self.mcp_market_open,
            market_query_nonce: self.nsh.mcp_market_query_nonce,
            market_query_seed: self.mcp_market_query.read(cx).value().to_string(),
            market_transport: self
                .mcp_market_transport
                .map(MarketTransportFilter::request_filter),
            market_entries: self.mcp_market_entries.clone(),
            market_page: self.mcp_market_page,
            market_has_more: self.mcp_market_has_more,
            market_total: self.mcp_market_total,
            market_loading: self.mcp_market_loading,
            market_error: self.mcp_market_error.clone(),
            market_effective_queries: self.mcp_market_effective_queries.clone(),
            market_search_notice: self.mcp_market_search_notice,
            market_install_target: self.mcp_market_install_target.clone(),
            market_install_nonce: self.nsh.mcp_install_nonce,
            market_install_agents: self.mcp_market_install_agents.clone(),
        }
    }

    fn build_skills_slice(&self, cx: &Context<Self>) -> SkillsSlice {
        let skill_busy = match &self.mutation {
            Some(ManagementMutation::SkillAction(action)) => Some(action.clone()),
            _ => None,
        };
        let skill_editor_init = self.build_skill_editor_draft_init(cx);
        SkillsSlice {
            loading: self.loading,
            busy_action: skill_busy,
            skills: self.snapshot.skills.clone(),
            selected_id: self.selected_skill_id.clone(),
            validation: self.skill_validation.clone(),
            editor_open: self.skill_editor_open,
            editor_nonce: self.nsh.skill_editor_nonce,
            editor_init: skill_editor_init,
            dirty: self.navigation.is_dirty(ManagementSection::Skills),
            pending_discard_nonce: self.nsh.skill_pending_discard_nonce,
            pending_discard_section: self.nsh.skill_pending_discard_section,
            import_open: self.skill_import_open,
            discovery: self.skill_discovery.clone(),
            market_open: self.skill_market_open,
            market_query_nonce: self.nsh.skill_market_query_nonce,
            market_query_seed: self.skill_market_query.read(cx).value().to_string(),
            market_sort: self.skill_market_sort,
            market_entries: self.skill_market_entries.clone(),
            market_summaries: self.skill_market_summaries.clone(),
            market_summary_pending: self.skill_market_summary_pending.clone(),
            market_page: self.skill_market_page,
            market_next_cursor: self.skill_market_next_cursor.clone(),
            market_loading: self.skill_market_loading,
            market_loading_more: self.skill_market_loading_more,
            market_error: self.skill_market_error.clone(),
            market_install_target: self.skill_market_install_target.clone(),
            market_install_nonce: self.nsh.skill_install_nonce,
            market_install_agents: self.skill_market_install_agents.clone(),
            market_document: self.skill_market_document.clone(),
            market_preview_loading: self.skill_market_preview_loading,
            market_install_armed: self.skill_market_install_armed,
        }
    }

    fn build_prompts_slice(&self) -> PromptsSlice {
        let prompt_busy = match &self.mutation {
            Some(ManagementMutation::PromptAction(action)) => Some(action.clone()),
            _ => None,
        };
        let prompt_editor_init = self.build_prompt_editor_draft_init();
        PromptsSlice {
            loading: self.loading,
            busy_action: prompt_busy,
            prompts: self.snapshot.prompts.clone(),
            selected_id: self.selected_prompt_id.clone(),
            editor_nonce: self.nsh.prompt_editor_nonce,
            editor_init: prompt_editor_init,
            dirty: self.navigation.is_dirty(ManagementSection::PromptsHooks),
            pending_discard_nonce: self.nsh.pending_discard_nonce,
            pending_discard_section: self.nsh.pending_discard_section,
        }
    }

    fn build_agent_provider_modal_view(
        &self,
        locale: NshLocale,
    ) -> Option<Arc<AgentProviderModalView>> {
        let host = &self.nsh.agent_provider_modal;
        if !host.open {
            return None;
        }
        let agent_id_str = host.agent_id.clone();
        let parsed_agent_id = vibex_core::AgentId::parse(agent_id_str.clone()).ok();
        let agent_label = self
            .snapshot
            .agents
            .iter()
            .find(|agent| agent.id.as_str() == agent_id_str)
            .map(|agent| agent.label.clone())
            .unwrap_or_else(|| agent_id_str.clone());
        let agent_owns_catalog = parsed_agent_id
            .as_ref()
            .is_some_and(vibex_core::agent_owns_model_catalog);

        let credential_surface = self.projection_editor.credential_surface();
        let shows_api_key = credential_surface == ProjectionCredentialSurface::ApiKey;
        let (non_api_key_credential_title, non_api_key_credential_detail) = if shows_api_key {
            (None, None)
        } else {
            let (title, detail) = match credential_surface {
                ProjectionCredentialSurface::OAuth => (
                    "OAuth",
                    locale.tr(
                        "Agent or host authentication status",
                        "Agent 或主机认证状态",
                        "Agent 或主機驗證狀態",
                    ),
                ),
                ProjectionCredentialSurface::Cloud => (
                    locale.tr("Cloud credential", "云凭证", "雲端憑證"),
                    locale.tr(
                        "Cloud profile and credential references",
                        "云端配置与凭证引用",
                        "雲端設定與憑證引用",
                    ),
                ),
                ProjectionCredentialSurface::AgentManaged => (
                    locale.tr("Agent account", "Agent 账户", "Agent 帳戶"),
                    locale.tr(
                        "Authentication is managed by the Agent",
                        "认证由 Agent 管理",
                        "驗證由 Agent 管理",
                    ),
                ),
                ProjectionCredentialSurface::Local => (
                    locale.tr("Local runtime", "本地运行时", "本機執行階段"),
                    locale.tr(
                        "No remote credential is projected",
                        "不会投影远程凭证",
                        "不會投影遠端憑證",
                    ),
                ),
                ProjectionCredentialSurface::ServiceMarketplace => (
                    locale.tr("Service marketplace", "服务市场", "服務市集"),
                    locale.tr(
                        "Authentication is owned by the service",
                        "认证由服务管理",
                        "驗證由服務管理",
                    ),
                ),
                ProjectionCredentialSurface::Unsupported | ProjectionCredentialSurface::ApiKey => (
                    locale.tr("Automatic credential", "自动凭证", "自動憑證"),
                    locale.tr(
                        "Unsupported or unverified for this compatible runtime",
                        "当前兼容运行时不支持或尚未验证",
                        "目前相容執行階段不支援或尚未驗證",
                    ),
                ),
            };
            (Some(title.to_string()), Some(detail.to_string()))
        };

        let shows_model = self
            .projection_editor
            .shows(vibex_core::AgentProjectionFormControl::Model);
        let fixed_endpoint = self.projection_editor.fixed_endpoint().map(str::to_string);
        let supported_wire_apis = self.projection_editor.wire_api_choices();

        let existing_providers: Vec<AgentPickerProviderItem> = self
            .provider_picker_existing_profiles("")
            .into_iter()
            .map(|profile| {
                let in_use = parsed_agent_id.as_ref().is_some_and(|aid| {
                    agent_uses_shared_provider(aid, &profile, &self.provider_bindings)
                });
                let enabled_models = profile
                    .configured_models
                    .iter()
                    .filter(|model| model.enabled)
                    .count();
                let origin = profile
                    .vendor_hint
                    .as_deref()
                    .filter(|v| !v.trim().is_empty())
                    .map(str::to_string)
                    .or_else(|| {
                        profile
                            .endpoints
                            .first()
                            .map(|ep| ep.url.trim().to_string())
                            .filter(|u| !u.is_empty())
                    });
                let subtitle = match origin {
                    Some(origin) => {
                        format!("{origin} · {}", management_model_count(enabled_models))
                    }
                    None => management_model_count(enabled_models),
                };
                let brand_identity = join_brand_candidates(&[
                    profile.metadata.catalog_id.as_deref(),
                    profile.metadata.icon.as_deref(),
                    profile.vendor_hint.as_deref(),
                    Some(profile.display_name.as_str()),
                    profile.endpoints.first().map(|ep| ep.url.as_str()),
                ]);
                AgentPickerProviderItem {
                    id: profile.id.as_str().to_string(),
                    display_name: profile.display_name,
                    brand_identity,
                    subtitle,
                    in_use,
                }
            })
            .collect();

        let route_groups: Vec<AgentPickerRouteGroupItem> = self
            .provider_picker_route_groups("")
            .into_iter()
            .map(|row| {
                let in_use = row.agents.contains(&agent_id_str);
                let providers = management_route_group_provider_names(&row.route, &self.providers);
                let models = management_route_group_models(&row.route, &self.providers);
                let mut parts = Vec::new();
                if !providers.is_empty() {
                    parts.push(providers.join(" / "));
                }
                if !models.is_empty() {
                    parts.push(management_model_count(models.len()));
                }
                let subtitle = if parts.is_empty() {
                    locale
                        .tr("No route members yet", "暂未配置成员", "暫未設定成員")
                        .to_string()
                } else {
                    parts.join(" · ")
                };
                AgentPickerRouteGroupItem {
                    id: row.route.id.as_str().to_string(),
                    display_name: row.route.display_name,
                    subtitle,
                    in_use,
                }
            })
            .collect();

        let presets = self
            .provider_library_presets()
            .iter()
            .map(|preset| self.project_preset(preset))
            .collect();
        let (palette_providers, palette_suggestions) = self.build_route_palette();

        let saving = matches!(
            self.mutation,
            Some(ManagementMutation::ProfileCreate)
                | Some(ManagementMutation::ProfileUpdate(_))
                | Some(ManagementMutation::Gateway)
        );
        let fetching_models = matches!(
            &self.mutation,
            Some(ManagementMutation::ProviderProbe(action))
                if action.starts_with("models:") || action.starts_with("draft-models:")
        );
        let testing = host.editing_profile_id.as_deref().is_some_and(|pid| {
            matches!(&self.mutation, Some(ManagementMutation::ProviderProbe(action)) if action == pid)
        }) || matches!(
            &self.mutation,
            Some(ManagementMutation::ProviderProbe(action)) if action.starts_with("draft-test:")
        );
        let detecting_apis = matches!(
            &self.mutation,
            Some(ManagementMutation::ProviderProbe(action)) if action.starts_with("detect:")
        );

        Some(Arc::new(AgentProviderModalView {
            nonce: host.nonce,
            agent_id: agent_id_str,
            agent_label,
            initial_mode: host.initial_mode,
            initial_tab: host.initial_tab,
            editing_profile_id: host.editing_profile_id.clone(),
            shared_profile_id: host.shared_profile_id.clone(),
            agent_owns_catalog,
            shows_api_key,
            non_api_key_credential_title,
            non_api_key_credential_detail,
            shows_model,
            fixed_endpoint,
            supported_wire_apis,
            existing_providers,
            route_groups,
            presets,
            palette_providers,
            palette_suggestions,
            display_name: host.display_name.clone(),
            note: host.note.clone(),
            website_url: host.website_url.clone(),
            base_url: host.base_url.clone(),
            secret_configured: host.secret_configured,
            secret_loaded: host.secret_loaded.clone(),
            protocol_base_urls: host.protocol_base_urls.clone(),
            headers: host.headers.clone(),
            configured_models: host.configured_models.clone(),
            fetched_nonce: host.fetched_nonce,
            fetched_models: host.fetched_models.clone(),
            fetching_models,
            saving,
            testing,
            detecting_apis,
            detected_wire_api: host.detected_wire_api,
            error: host.error.clone(),
        }))
    }

    fn build_native_import_modal_view(&self) -> Option<Arc<ProviderNativeImportModalView>> {
        if !self.nsh.native_import_modal_open {
            return None;
        }
        let scanning = matches!(
            &self.mutation,
            Some(ManagementMutation::ProviderPreview(action))
                if action == "native-scan" || action == "native-import"
        );
        let scoped_to_agent = self.native_import_target.is_some();

        let (sources, empty_message) = if let Some(preview) = self.native_import_picker.as_ref() {
            let items = self.native_import_picker_items(preview);
            if items.is_empty() {
                (Vec::new(), self.native_import_empty_note.clone())
            } else {
                let mut groups = Vec::new();
                for source in native_import_sources() {
                    let mut source_items: Vec<_> = items
                        .iter()
                        .filter(|item| item.source == source)
                        .cloned()
                        .collect();
                    if source_items.is_empty() {
                        continue;
                    }
                    source_items.sort_by_key(|item| item.display_name.to_lowercase());
                    let source_id = match source {
                        vibex_core::ProviderNativeImportSource::Codex => "codex",
                        vibex_core::ProviderNativeImportSource::Claude => "claude",
                        vibex_core::ProviderNativeImportSource::CcSwitch => "cc-switch",
                    }
                    .to_string();
                    let brand_slug = match source {
                        vibex_core::ProviderNativeImportSource::Codex => "codex",
                        vibex_core::ProviderNativeImportSource::Claude => "claude",
                        vibex_core::ProviderNativeImportSource::CcSwitch => "database",
                    }
                    .to_string();
                    let candidates = source_items
                        .iter()
                        .map(|item| {
                            let mut meta = Vec::new();
                            if let Some(base_url) = item.base_url.as_deref() {
                                meta.push(compact_native_import_url(base_url));
                            }
                            let model_count = item
                                .configured_models
                                .iter()
                                .filter(|model| model.enabled)
                                .count();
                            if model_count > 0 {
                                meta.push(management_model_count(model_count));
                            }
                            if meta.is_empty() {
                                meta.push(item.provider_kind.to_string());
                            }
                            let status_tone = match item.status {
                                vibex_core::ProviderNativeImportItemStatus::Importable => {
                                    ProviderHealthTone::Unknown
                                }
                                vibex_core::ProviderNativeImportItemStatus::NeedsSecretSetup => {
                                    if native_import_moves_its_secret(item) {
                                        ProviderHealthTone::Pass
                                    } else {
                                        ProviderHealthTone::Warn
                                    }
                                }
                                vibex_core::ProviderNativeImportItemStatus::Partial => {
                                    ProviderHealthTone::Skipped
                                }
                                vibex_core::ProviderNativeImportItemStatus::BlockedByParseError => {
                                    ProviderHealthTone::Fail
                                }
                            };
                            NativeImportCandidateView {
                                item_id: item.import_item_id.as_str().to_string(),
                                display_name: item.display_name.clone(),
                                brand_slug: format!("{} {}", item.provider_kind, item.display_name),
                                subtitle: meta.join(" · "),
                                status_note: native_import_item_status_note(item)
                                    .map(str::to_string),
                                status_tone,
                            }
                        })
                        .collect();
                    groups.push(NativeImportSourceGroupView {
                        source_id,
                        label: native_import_source_label(source).to_string(),
                        brand_slug,
                        items: candidates,
                    });
                }
                (groups, None)
            }
        } else {
            (
                Vec::new(),
                self.effective_error()
                    .or_else(|| self.native_import_empty_note.clone()),
            )
        };

        Some(Arc::new(ProviderNativeImportModalView {
            generation: self.native_import_generation,
            scoped_to_agent,
            scanning,
            empty_message,
            sources,
        }))
    }

    pub(super) fn effective_error(&self) -> Option<String> {
        self.error.clone().or_else(|| self.nsh.inline_error.clone())
    }

    pub(super) fn effective_agent_auth_error(&self) -> Option<String> {
        self.agent_auth_error
            .clone()
            .or_else(|| self.nsh.inline_agent_auth_error.clone())
    }

    pub(super) fn effective_notice(&self) -> Option<String> {
        self.notice
            .clone()
            .or_else(|| self.nsh.inline_notice.clone())
    }

    fn build_agents_slice(&self, ordered_ids: &[String], locale: NshLocale) -> AgentsSlice {
        let mut visible: Vec<&vibex_core::AgentSnapshotEntry> = self
            .snapshot
            .agents
            .iter()
            .filter(|agent| agent.is_user_visible())
            .collect();
        visible.sort_by_key(|agent| {
            let id = agent.id.as_str();
            let pos = ordered_ids
                .iter()
                .position(|candidate| candidate == id)
                .unwrap_or(usize::MAX);
            (management_agent_group(agent), pos, id.to_string())
        });

        let items: Vec<AgentSidebarItem> = visible
            .iter()
            .map(|agent| {
                let id = agent.id.as_str().to_string();
                let managed = agent.managed_install.managed;
                let show_install_prompt =
                    agent.added && !managed && agent.install_status == AgentInstallStatus::Missing;
                let pending = self.agent_mutations.contains_key(&id)
                    || management_agent_installation_pending(agent.added, &agent.managed_install)
                    || agent.managed_install.progress.is_some()
                    || matches!(
                        agent.managed_install.status,
                        AgentManagedInstallStatus::Installing
                            | AgentManagedInstallStatus::Upgrading
                    )
                    || self.runtime.as_ref().is_some_and(|runtime| {
                        runtime
                            .management()
                            .providers()
                            .management()
                            .managed_install_progress(&agent.id)
                            .is_some()
                    });
                let supports_model_providers = self.model_provider_agent_ids.contains(&id);
                let provider_profile_count = self.visible_provider_profiles_for_agent(&id).len();
                let tools = self.build_agent_builtin_tools(&id);
                let local_authority = self.runtime.is_some();
                let update_pinned =
                    local_authority && managed && self.agent_update_settings.is_pinned(&id);
                let update_suppressed = local_authority
                    && managed
                    && agent
                        .managed_install
                        .available_version
                        .as_deref()
                        .is_some_and(|version| {
                            self.agent_update_settings.is_version_ignored(&id, version)
                        });

                AgentSidebarItem {
                    id,
                    label: agent.label.clone(),
                    description: agent.description.clone(),
                    added: agent.added,
                    enabled: agent.enabled,
                    installed: agent.installed,
                    managed,
                    is_custom: agent.source_kind == AgentSourceKind::Custom,
                    install_status: agent.install_status,
                    managed_status: agent.managed_install.status,
                    status_label: management_agent_status_label(agent).to_string(),
                    supports_model_providers,
                    provider_profile_count,
                    show_install_prompt,
                    pending,
                    update_pinned,
                    update_suppressed,
                    tools,
                }
            })
            .collect();

        let selected_detail = self
            .selected_agent_id
            .as_deref()
            .and_then(|sel_id| {
                self.snapshot
                    .agents
                    .iter()
                    .find(|agent| agent.id.as_str() == sel_id)
            })
            .map(|agent| self.build_selected_agent_detail(agent, locale));
        let detail_open = self.nsh.agent_detail_open && selected_detail.is_some();

        AgentsSlice {
            loading: self.loading,
            details_ready: self.details_ready,
            busy: self.mutation.is_some(),
            items,
            selected_agent_id: self.selected_agent_id.clone(),
            selected_detail,
            detail_open,
            custom_agent_editor_open: self.custom_agent_editor_open,
            custom_agent_editor_nonce: self.nsh.custom_agent_editor_nonce,
            error: self.effective_error(),
            notice: self.effective_notice(),
        }
    }

    fn build_agent_builtin_tools(&self, agent_id: &str) -> Vec<AgentBuiltinToolState> {
        let computer_ready = self.computer_tools_ready;
        let browser_enabled = self
            .agent_tools
            .enabled(agent_id, AgentBuiltinTool::Browser);
        let browser_action = if vibex_desktop_runtime::BrowserRuntime::delivery_for(agent_id)
            == BrowserToolDelivery::Unavailable
        {
            AgentBuiltinToolAction::None
        } else {
            AgentBuiltinToolAction::Toggle
        };

        let computer_delivery = vibex_desktop_runtime::ComputerRuntime::use_delivery_for(agent_id);
        let computer_enabled = computer_ready
            && self
                .agent_tools
                .enabled(agent_id, AgentBuiltinTool::Computer);
        let computer_action = match computer_delivery {
            ComputerUseDelivery::McpTool | ComputerUseDelivery::CliSkill => {
                if computer_ready {
                    AgentBuiltinToolAction::Toggle
                } else {
                    AgentBuiltinToolAction::OpenComputerSettings
                }
            }
            ComputerUseDelivery::NativeAgentFeature | ComputerUseDelivery::Unavailable => {
                AgentBuiltinToolAction::None
            }
        };

        let phone_enabled = self.agent_tools.enabled(agent_id, AgentBuiltinTool::Phone);
        let phone_action = if vibex_desktop_runtime::BrowserRuntime::delivery_for(agent_id)
            == BrowserToolDelivery::Unavailable
        {
            AgentBuiltinToolAction::None
        } else {
            AgentBuiltinToolAction::Toggle
        };

        vec![
            AgentBuiltinToolState {
                tool: AgentBuiltinTool::Browser,
                enabled: browser_enabled,
                action: browser_action,
                tooltip: management_agent_browser_tool_tip(agent_id, browser_enabled),
            },
            AgentBuiltinToolState {
                tool: AgentBuiltinTool::Computer,
                enabled: computer_enabled,
                action: computer_action,
                tooltip: management_agent_computer_tool_tip(
                    agent_id,
                    computer_enabled,
                    computer_ready,
                ),
            },
            AgentBuiltinToolState {
                tool: AgentBuiltinTool::Phone,
                enabled: phone_enabled,
                action: phone_action,
                tooltip: management_agent_phone_tool_tip(agent_id, phone_enabled),
            },
        ]
    }

    fn visible_provider_profiles_for_agent(
        &self,
        agent_id: &str,
    ) -> Vec<vibex_desktop_model::ProviderProfileProjection> {
        let bound_agent_id = vibex_core::AgentId::parse(agent_id.to_string()).ok();
        let bound_profile_ids = match (&bound_agent_id, self.provider_bindings.is_empty()) {
            (Some(parsed), false) => Some(agent_bound_profile_ids(parsed, &self.provider_bindings)),
            _ => None,
        };
        let mut profiles: Vec<_> = self
            .snapshot
            .profiles
            .iter()
            .filter(|profile| match &bound_profile_ids {
                Some(ids) => ids.contains(&profile.id),
                None => profile.agent_id == agent_id,
            })
            .cloned()
            .collect();
        profiles.sort_by_key(|profile| {
            (
                !self
                    .provider_display_order
                    .contains_key(profile.id.as_str()),
                self.provider_display_order
                    .get(profile.id.as_str())
                    .copied()
                    .unwrap_or(i64::MAX),
            )
        });
        profiles
    }

    fn build_selected_agent_detail(
        &self,
        agent: &vibex_core::AgentSnapshotEntry,
        locale: NshLocale,
    ) -> SelectedAgentDetailView {
        let id = agent.id.as_str().to_string();
        let state = &agent.managed_install;
        let mutation = self.agent_mutations.get(&id);
        let live_progress = self
            .runtime
            .as_ref()
            .and_then(|runtime| {
                runtime
                    .management()
                    .providers()
                    .management()
                    .managed_install_progress(&agent.id)
            })
            .or_else(|| state.progress.clone());

        let is_agent_install_mutation = matches!(
            mutation,
            Some(ManagementMutation::AgentInstall(active_id))
                | Some(ManagementMutation::AgentRollback(active_id))
                if active_id == &id
        );
        let installation_pending = management_agent_installation_pending(agent.added, state)
            || is_agent_install_mutation
            || live_progress.is_some()
            || matches!(
                state.status,
                AgentManagedInstallStatus::Installing | AgentManagedInstallStatus::Upgrading
            );
        let is_rolling_back = matches!(
            mutation,
            Some(ManagementMutation::AgentRollback(active_id)) if active_id == &id
        );
        let is_upgrading = !is_rolling_back
            && matches!(
                state.status,
                AgentManagedInstallStatus::UpdateAvailable | AgentManagedInstallStatus::Upgrading
            );
        let installation_pending_title = if is_rolling_back {
            locale
                .tr(
                    "Rolling back Agent runtime",
                    "正在回滚 Agent 运行时",
                    "正在回滾 Agent 執行階段",
                )
                .to_string()
        } else if is_upgrading {
            locale
                .tr(
                    "Upgrading Agent runtime",
                    "正在升级 Agent 运行时",
                    "正在升級 Agent 執行階段",
                )
                .to_string()
        } else {
            locale
                .tr(
                    "Downloading Agent runtime",
                    "正在下载 Agent 运行时",
                    "正在下載 Agent 執行階段",
                )
                .to_string()
        };
        let installation_pending_subtitle = locale
            .tr(
                "Vibex is fetching and verifying the managed package. This completes automatically.",
                "Vibex 正在拉取并校验托管安装包，完成后将自动刷新。",
                "Vibex 正在拉取並驗證託管安裝套件，完成後將自動重新整理。",
            )
            .to_string();
        let install_progress = if !installation_pending {
            None
        } else if let Some(progress) = live_progress {
            Some(progress)
        } else if let Some(tracker) = self.agent_install_trackers.get(&id) {
            let (stage, activity) = if tracker.post_install_probing.load(Ordering::Acquire) {
                (
                    AgentManagedInstallStage::ProbingRuntime,
                    AgentManagedInstallActivity::ProbingRuntime,
                )
            } else {
                (
                    AgentManagedInstallStage::ResolvingRelease,
                    AgentManagedInstallActivity::ResolvingRelease,
                )
            };
            Some(AgentManagedInstallProgress {
                stage,
                activity: Some(activity),
                percent: None,
                downloaded_bytes: None,
                total_bytes: None,
                started_at_ms: tracker.started_at_ms,
                updated_at_ms: tracker.started_at_ms,
            })
        } else {
            let started_at_ms = state.updated_at_ms.unwrap_or_else(unix_timestamp_ms);
            Some(AgentManagedInstallProgress {
                stage: AgentManagedInstallStage::ResolvingRelease,
                activity: Some(AgentManagedInstallActivity::ResolvingRelease),
                percent: None,
                downloaded_bytes: None,
                total_bytes: None,
                started_at_ms,
                updated_at_ms: started_at_ms,
            })
        };

        let install = self.build_agent_install_view(agent, locale);
        let auth = self.build_agent_auth_view(&id);
        let default_source = self.build_agent_default_source_view(&id, locale);
        let route_groups = self.build_agent_route_groups_view(&id);
        let provider_profiles = self.build_agent_provider_profiles_view(&id);
        let tools = self.build_agent_builtin_tools(&id);
        let show_install_prompt =
            agent.added && !state.managed && agent.install_status == AgentInstallStatus::Missing;

        SelectedAgentDetailView {
            id: id.clone(),
            label: agent.label.clone(),
            description: agent.description.clone(),
            added: agent.added,
            enabled: agent.enabled,
            status_label: management_agent_status_label(agent).to_string(),
            managed: state.managed,
            is_custom: agent.source_kind == AgentSourceKind::Custom,
            show_install_prompt,
            supports_model_providers: self.model_provider_agent_ids.contains(&id),
            supports_native_provider_import: vibex_core::supports_native_provider_import(&agent.id),
            installation_pending,
            installation_pending_title,
            installation_pending_subtitle,
            install_progress,
            tools,
            install,
            auth,
            default_source,
            route_groups,
            provider_profiles,
            selected_profile_id: self
                .selected_management_provider_profile()
                .map(|p| p.id.as_str().to_string()),
            selected_route_group_id: self.selected_agent_route_id.clone(),
            mutating: self.mutation.is_some() || self.agent_mutations.contains_key(&id),
        }
    }

    fn build_agent_install_view(
        &self,
        agent: &vibex_core::AgentSnapshotEntry,
        locale: NshLocale,
    ) -> AgentInstallView {
        let id = agent.id.as_str().to_string();
        let state = &agent.managed_install;
        let mutation = self.agent_mutations.get(&id);
        let healthy_installation = state.has_usable_installation();
        let needs_install = state.managed
            && !healthy_installation
            && matches!(
                state.status,
                AgentManagedInstallStatus::NotInstalled | AgentManagedInstallStatus::Failed
            );
        let update_available = state.status == AgentManagedInstallStatus::UpdateAvailable;
        let rollback_version = if state.managed {
            state.rollback_version(&agent.id).map(ToString::to_string)
        } else {
            None
        };
        let available_version = state
            .available_version
            .as_deref()
            .filter(|v| state.installed_version.as_deref() != Some(*v))
            .map(ToString::to_string);

        let resolved_origin_summary = agent
            .resolved_origin
            .as_ref()
            .map(|origin| {
                let (label, detail) = management_resolved_origin_summary(origin);
                match detail {
                    Some(d) => format!("{label} · {d}"),
                    None => label.to_string(),
                }
            })
            .unwrap_or_else(|| {
                if state.managed {
                    locale
                        .tr(
                            "Vibex managed package",
                            "Vibex 托管运行时",
                            "Vibex 託管執行階段",
                        )
                        .to_string()
                } else {
                    locale
                        .tr("System PATH", "系统 PATH", "系統 PATH")
                        .to_string()
                }
            });

        AgentInstallView {
            managed: state.managed,
            can_switch_program_preference: agent_supports_program_preference_switch(agent),
            installed: agent.installed,
            install_status: agent.install_status,
            managed_status: state.status,
            current_version: state.installed_version.clone(),
            latest_version: available_version,
            rollback_version: rollback_version.clone(),
            resolved_origin_summary,
            user_cli_upgrade_command: management_user_cli_upgrade_command(agent),
            program_preference: agent.program_preference,
            can_configure_update_policy: self.runtime.is_some(),
            global_auto_update_mode: self.agent_update_settings.auto_update_mode,
            update_policy: self
                .agent_update_settings
                .agent_overrides
                .get(&id)
                .cloned()
                .unwrap_or_default(),
            last_error_message: state.last_error_message.clone(),
            installing_or_upgrading: matches!(
                mutation,
                Some(ManagementMutation::AgentInstall(active_id)) if active_id == &id
            ),
            checking_update: matches!(
                mutation,
                Some(ManagementMutation::AgentUpdateCheck(active_id)) if active_id == &id
            ),
            rolling_back: matches!(
                mutation,
                Some(ManagementMutation::AgentRollback(active_id)) if active_id == &id
            ),
            uninstalling: matches!(
                mutation,
                Some(ManagementMutation::AgentUninstall(active_id)) if active_id == &id
            ),
            preference_updating: matches!(
                &self.mutation,
                Some(ManagementMutation::AgentToggle(tag)) if tag == &format!("pref:{id}")
            ),
            probing: matches!(
                &self.mutation,
                Some(ManagementMutation::AgentToggle(tag)) if tag == &format!("probe:{id}")
            ),
            can_install: needs_install,
            can_check_update: state.managed && !needs_install && healthy_installation,
            can_upgrade: state.managed && update_available && healthy_installation,
            can_rollback: state.managed && rollback_version.is_some(),
            can_uninstall: state.managed && (agent.added || state.installed_version.is_some()),
        }
    }

    fn build_agent_auth_view(&self, selected_agent_id: &str) -> AgentAuthView {
        let active_auth_operation = self.agent_auth_operations.get(selected_agent_id).cloned();
        let selected_agent_pending = self.agent_mutations.contains_key(selected_agent_id);
        let pending = self.mutation.is_some()
            || selected_agent_pending
            || self.agent_auth_terminal_state == Some(AgentAuthTerminalState::Running);
        let auth_available = self.backend.is_some() && self.current_agent_auth_scope().is_some();
        let catalog = self.agent_auth_catalog.as_ref();
        let context = self.agent_auth_context.as_ref();

        let (status_label, status_tone) = if !auth_available {
            (
                management_locale_text("Agent disabled", "Agent 已停用", "Agent 已停用"),
                AgentAuthStatusTone::Muted,
            )
        } else if active_auth_operation
            .as_ref()
            .is_some_and(|op| op.phase == AgentAuthOperationPhase::Cancelling)
        {
            (
                management_locale_text("Stopping sign-in", "正在终止登录", "正在終止登入"),
                AgentAuthStatusTone::Warning,
            )
        } else if active_auth_operation.is_some() {
            (
                management_locale_text("Signing in", "正在登录", "正在登入"),
                AgentAuthStatusTone::Info,
            )
        } else {
            match context.map(|ctx| ctx.status) {
                Some(AgentAuthContextStatus::Authenticated) => (
                    management_locale_text("Signed in", "已登录", "已登入"),
                    AgentAuthStatusTone::Success,
                ),
                Some(AgentAuthContextStatus::AuthenticationRequired) => (
                    management_locale_text("Sign-in required", "需要登录", "需要登入"),
                    AgentAuthStatusTone::Warning,
                ),
                Some(AgentAuthContextStatus::Verifying) => (
                    management_locale_text("Verifying", "正在验证", "正在驗證"),
                    AgentAuthStatusTone::Info,
                ),
                Some(AgentAuthContextStatus::Unavailable) => (
                    management_locale_text("Temporarily unavailable", "暂不可用", "暫不可用"),
                    AgentAuthStatusTone::Danger,
                ),
                Some(AgentAuthContextStatus::Unverified) => (
                    management_locale_text("Not verified", "尚未验证", "尚未驗證"),
                    AgentAuthStatusTone::Muted,
                ),
                None if self.agent_auth_loading => (
                    management_locale_text("Discovering", "正在发现", "正在探索"),
                    AgentAuthStatusTone::Info,
                ),
                None => (
                    management_locale_text("Unavailable", "暂不可用", "暫不可用"),
                    AgentAuthStatusTone::Muted,
                ),
            }
        };

        let native_authenticated =
            context.is_some_and(|ctx| ctx.status == AgentAuthContextStatus::Authenticated);
        let authenticated_method_id =
            context.and_then(|ctx| ctx.authenticated_via_method.as_deref());
        let supports_logout =
            catalog.is_some_and(|cat| cat.supports_logout) && native_authenticated;
        let supports_reauthentication = native_authenticated
            && catalog.is_some_and(agent_auth_catalog_supports_reauthentication);
        let externally_managed_credentials =
            catalog.is_some_and(agent_auth_catalog_is_externally_managed);
        let reauthenticating = supports_reauthentication && self.agent_auth_reauthentication;

        let logout_loading = matches!(
            self.agent_mutations.get(selected_agent_id),
            Some(ManagementMutation::AgentAuth { action, .. })
                if action == "logout" || action == "logout-preview"
        );
        let verify_loading = matches!(
            self.agent_mutations.get(selected_agent_id),
            Some(ManagementMutation::AgentAuth { action, .. }) if action == "verify"
        );
        let models_loading = matches!(
            self.agent_mutations.get(selected_agent_id),
            Some(ManagementMutation::AgentAuth { action, .. }) if action == "refresh-models"
        );

        let authenticated_method_visible = authenticated_method_id.is_some_and(|id| {
            catalog.is_some_and(|cat| {
                cat.methods.iter().any(|method| {
                    method.id == id
                        && method.effect != AgentAuthMethodEffect::RequiresProviderProfile
                        && method.kind != AgentAuthMethodKind::Environment
                })
            })
        });

        let methods: Vec<AgentAuthMethodView> = catalog
            .map(|cat| {
                cat.methods
                    .iter()
                    .filter(|method| agent_auth_method_is_visible(method))
                    .map(|method| {
                        let method_authenticated = native_authenticated
                            && authenticated_method_id == Some(method.id.as_str());
                        let method_locked =
                            native_authenticated && !reauthenticating && !method_authenticated;
                        let method_op = active_auth_operation
                            .as_ref()
                            .filter(|op| op.method_id == method.id);
                        let terminal_running = self.agent_auth_terminal_state
                            == Some(AgentAuthTerminalState::Running)
                            && self
                                .agent_auth_terminal
                                .as_ref()
                                .is_some_and(|t| t.id == method.id);
                        let drivable = agent_auth_method_is_drivable(
                            &cat.agent_id,
                            cat.supports_logout,
                            method,
                        );
                        let environment = method
                            .environment
                            .iter()
                            .map(|var| {
                                let input_key = agent_auth_input_key(&method.id, &var.name);
                                let clearing = self.agent_auth_clear_values.contains(&input_key);
                                AgentAuthEnvVarView {
                                    input_key,
                                    name: var.name.clone(),
                                    label: var.label.clone(),
                                    secret: var.secret,
                                    optional: var.optional,
                                    configured: var.configured,
                                    clearing,
                                }
                            })
                            .collect();

                        AgentAuthMethodView {
                            id: method.id.clone(),
                            name: method.name.clone(),
                            description: method.description.clone(),
                            kind: method.kind,
                            authenticated: method_authenticated,
                            locked: method_locked,
                            drivable,
                            active_operation_id: method_op
                                .map(|op| op.operation_id.as_str().to_string()),
                            cancelling: method_op
                                .is_some_and(|op| op.phase == AgentAuthOperationPhase::Cancelling),
                            terminal_running,
                            credential_link: method.credential_link.clone(),
                            environment,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();

        let browser_handoff =
            self.agent_auth_browser_handoff
                .as_ref()
                .map(|handoff| AgentAuthBrowserHandoffView {
                    url: handoff.url.clone(),
                    callback_port: handoff.callback_port,
                    bridge_port: self.agent_auth_callback_bridge.as_ref().map(|b| b.port()),
                    bridge_error: self.agent_auth_callback_bridge_error.clone(),
                    submit_error: self.agent_auth_callback_submit_error.clone(),
                    submitting: self.agent_auth_callback_submitting,
                    nonce: self.nsh.auth_callback_handoff_nonce,
                });

        let terminal = self.agent_auth_terminal.as_ref().map(|_| {
            let status = match self.agent_auth_terminal_state {
                Some(AgentAuthTerminalState::Running) => AgentAuthTerminalStatus::Running,
                Some(AgentAuthTerminalState::Succeeded) => AgentAuthTerminalStatus::Succeeded,
                Some(AgentAuthTerminalState::Failed) => AgentAuthTerminalStatus::Failed,
                None => AgentAuthTerminalStatus::Ready,
            };
            AgentAuthTerminalView {
                status,
                modal_open: self.nsh.auth_terminal_modal_open,
            }
        });

        AgentAuthView {
            available: auth_available,
            loading: self.agent_auth_loading,
            pending,
            status_label: status_label.to_string(),
            status_tone,
            account_summary: context.and_then(|ctx| ctx.display_account_summary()),
            native_authenticated,
            authenticated_method_visible,
            supports_logout,
            supports_reauthentication,
            reauthenticating,
            externally_managed_credentials,
            logout_loading,
            verify_loading,
            models_loading,
            logout_preview_affected_count: self
                .agent_auth_logout_preview
                .as_ref()
                .map(|p| p.affected_session_ids.len()),
            model_catalog_count: self
                .agent_auth_model_catalog
                .as_ref()
                .map(|m| m.models.len()),
            has_context: context.is_some(),
            has_catalog: catalog.is_some(),
            methods,
            browser_handoff,
            terminal,
            error: self.effective_agent_auth_error(),
        }
    }

    fn build_agent_default_source_view(
        &self,
        agent_id: &str,
        locale: NshLocale,
    ) -> AgentDefaultSourceView {
        let source = self.resolved_agent_default_source(agent_id);
        let (effective_summary, effective_kind_badge) = match source {
            Some(ref src) => {
                let kind_badge = match src {
                    vibex_core::AgentModelSourceRef::RouteGroup(_) => {
                        Some(locale.tr("Route group", "路由组", "路由組").to_string())
                    }
                    vibex_core::AgentModelSourceRef::Provider(_) => {
                        Some(locale.tr("Provider", "供应商", "供應商").to_string())
                    }
                };
                (self.agent_model_source_display(src), kind_badge)
            }
            None => (
                locale
                    .tr(
                        "No default model source",
                        "尚未设置默认模型源",
                        "尚未設定預設模型來源",
                    )
                    .to_string(),
                None,
            ),
        };
        let stale = self.explicit_default_source_is_stale(agent_id);
        let stale_warning = stale.then(|| {
            locale
                .tr(
                    "The saved default source is unavailable; the fallback shown above is what a new session uses.",
                    "已保存的默认模型源不可用；上方显示的回退项才是新会话实际使用的来源。",
                    "已儲存的預設模型來源不可用；上方顯示的回退項才是新工作階段實際使用的來源。",
                )
                .to_string()
        });

        AgentDefaultSourceView {
            effective_summary,
            effective_kind_badge,
            stale_warning,
            can_clear_stale: stale,
        }
    }

    fn build_agent_route_groups_view(&self, agent_id: &str) -> Vec<AgentRouteGroupItem> {
        let default_route_id = self
            .agent_model_route_bindings
            .iter()
            .find(|binding| {
                binding.agent_id.as_str() == agent_id
                    && binding.deleted_at_ms.is_none()
                    && binding.is_default
            })
            .map(|binding| binding.model_route_id.clone());

        self.ordered_agent_route_groups(agent_id)
            .into_iter()
            .map(|route| {
                let models = management_route_group_models(&route, &self.providers);
                let provider_names = management_route_group_provider_names(&route, &self.providers);
                let shared_agent_names: Vec<String> = self
                    .agent_model_route_bindings
                    .iter()
                    .filter(|binding| {
                        binding.model_route_id == route.id
                            && binding.deleted_at_ms.is_none()
                            && binding.agent_id.as_str() != agent_id
                    })
                    .map(|binding| binding.agent_id.as_str().to_string())
                    .collect();
                let model_summary = if models.is_empty() {
                    management_locale_text(
                        "This group names no model Agents can ask for.",
                        "这个路由组没有 Agent 可请求的模型名。",
                        "這個路由組沒有 Agent 可請求的模型名。",
                    )
                    .to_string()
                } else {
                    models.join(" · ")
                };
                let model_tooltip =
                    (!provider_names.is_empty()).then(|| provider_names.join(" → "));

                AgentRouteGroupItem {
                    id: route.id.as_str().to_string(),
                    display_name: route.display_name.clone(),
                    enabled: route.status == vibex_core::RouteStatus::Enabled,
                    is_default: default_route_id.as_ref() == Some(&route.id),
                    model_summary,
                    model_tooltip,
                    shared_agent_names,
                    member_count: route.members.len(),
                }
            })
            .collect()
    }

    fn build_agent_provider_profiles_view(&self, agent_id: &str) -> Vec<AgentProviderProfileItem> {
        let profiles = self.visible_provider_profiles_for_agent(agent_id);
        profiles
            .into_iter()
            .map(|profile| {
                let id = profile.id.clone();
                let shared_provider_id = self
                    .provider_bindings
                    .iter()
                    .find(|binding| {
                        binding
                            .legacy_provider_profile_id
                            .as_ref()
                            .is_some_and(|legacy| legacy.as_str() == id)
                    })
                    .and_then(|binding| binding.model_provider_profile_id.as_ref())
                    .map(|mid| mid.as_str().to_string());
                let is_default = self
                    .agent_profile_states
                    .iter()
                    .find(|state| state.agent_id == agent_id && state.profile_id == id)
                    .is_some_and(|state| state.is_default);
                let endpoint_summary = profile
                    .base_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(management_unconfigured_label);
                let testing = matches!(
                    &self.mutation,
                    Some(ManagementMutation::ProviderProbe(active_id)) if active_id == &id
                );

                AgentProviderProfileItem {
                    id,
                    shared_provider_id,
                    brand_identity: format!("{} {}", profile.kind, profile.display_name),
                    display_name: profile.display_name,
                    kind: profile.kind,
                    is_default,
                    endpoint_summary,
                    model_count: profile.configured_model_count,
                    primary_model: profile.default_model,
                    testing,
                    test_status: None,
                }
            })
            .collect()
    }

    fn build_mcp_editor_draft_init(&self, cx: &Context<Self>) -> McpEditorDraftInit {
        if let Some(editing_id) = self.editing_mcp_server_id.as_deref()
            && let Some(existing) = self
                .snapshot
                .mcp_servers
                .iter()
                .find(|server| server.id.as_str() == editing_id)
        {
            return McpEditorDraftInit {
                editing_id: Some(existing.id.as_str().to_string()),
                transport: existing.transport_kind,
                scope: existing.scope_kind,
                name: existing.display_name.clone(),
                command: existing.command.clone().unwrap_or_default(),
                args_text: existing.args.join("\n"),
                url: existing.url.clone().unwrap_or_default(),
                env_text: existing
                    .env
                    .iter()
                    .map(|e| format!("{}={}", e.name, e.value))
                    .collect::<Vec<_>>()
                    .join("\n"),
                headers_text: existing
                    .headers
                    .iter()
                    .map(|h| format!("{}: {}", h.name, h.value))
                    .collect::<Vec<_>>()
                    .join("\n"),
                description: existing.description.clone().unwrap_or_default(),
            };
        }

        McpEditorDraftInit {
            editing_id: self.editing_mcp_server_id.clone(),
            transport: self.mcp_transport_draft,
            scope: self.mcp_scope_draft,
            name: self.mcp_name_draft.read(cx).value().to_string(),
            command: self.mcp_command_draft.read(cx).value().to_string(),
            args_text: self.mcp_args_draft.read(cx).value().to_string(),
            url: self.mcp_url_draft.read(cx).value().to_string(),
            env_text: self.mcp_env_draft.read(cx).value().to_string(),
            headers_text: self.mcp_headers_draft.read(cx).value().to_string(),
            description: self.mcp_description_draft.read(cx).value().to_string(),
        }
    }

    fn build_skill_editor_draft_init(&self, cx: &Context<Self>) -> SkillEditorDraftInit {
        if let Some(editing_id) = self.editing_skill_id.as_deref()
            && let Some(existing) = self
                .snapshot
                .skills
                .iter()
                .find(|skill| skill.id.as_str() == editing_id)
        {
            return SkillEditorDraftInit {
                editing_id: Some(existing.id.as_str().to_string()),
                name: existing.display_name.clone(),
                description: existing.description.clone().unwrap_or_default(),
                body: existing.body.clone().unwrap_or_default(),
            };
        }

        SkillEditorDraftInit {
            editing_id: self.editing_skill_id.clone(),
            name: self.skill_name_draft.read(cx).value().to_string(),
            description: self.skill_description_draft.read(cx).value().to_string(),
            body: self.skill_body_draft.read(cx).value().to_string(),
        }
    }

    fn build_prompt_editor_draft_init(&self) -> PromptEditorDraftInit {
        if let Some(prompt) = self.selected_prompt() {
            PromptEditorDraftInit {
                selected_id: Some(prompt.id.as_str().to_string()),
                name: prompt.display_name.clone(),
                body: prompt.body.clone(),
            }
        } else {
            PromptEditorDraftInit {
                selected_id: None,
                name: String::new(),
                body: String::new(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase_four_normalizes_removed_hidden_sections_to_agents() {
        assert_eq!(
            management_primary_section(ManagementSection::Agents),
            ManagementSection::Agents
        );
        assert_eq!(
            management_primary_section(ManagementSection::ModelProviders),
            ManagementSection::Agents
        );
        assert_eq!(
            management_primary_section(ManagementSection::Providers),
            ManagementSection::Providers
        );
        assert_eq!(
            management_primary_section(ManagementSection::Gateway),
            ManagementSection::Providers
        );
        assert_eq!(
            management_primary_section(ManagementSection::Mcp),
            ManagementSection::Mcp
        );
        assert_eq!(
            management_primary_section(ManagementSection::Skills),
            ManagementSection::Skills
        );
        assert_eq!(
            management_primary_section(ManagementSection::PromptsHooks),
            ManagementSection::PromptsHooks
        );
        for legacy in [
            ManagementSection::Advanced,
            ManagementSection::Scheduled,
            ManagementSection::Automation,
            ManagementSection::Recovery,
        ] {
            assert_eq!(
                management_primary_section(legacy),
                ManagementSection::Agents,
                "removed historical hidden section {legacy:?} must normalize to Agents"
            );
        }
    }

    #[gpui::test]
    fn management_center_renders_unified_nsh_shell_and_dispatches_commands(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_component::init);
        let (center, cx) = cx.add_window_view(ManagementCenter::new);

        // Selecting any removed hidden section normalizes cleanly to Agents.
        for legacy in [
            ManagementSection::Advanced,
            ManagementSection::Scheduled,
            ManagementSection::Automation,
            ManagementSection::Recovery,
        ] {
            cx.update(|window, cx| {
                center.update(cx, |center, cx| {
                    assert!(center.select_section(legacy, true, cx));
                    assert_eq!(center.active_section(), ManagementSection::Agents);
                });
                let _ = window.draw(cx);
            });
        }

        // Dispatch NSH commands across sections and verify snapshot projection.
        cx.update(|window, cx| {
            center.update(cx, |center, cx| {
                center.handle_nsh_management_command(
                    ManagementCommand::SelectSection {
                        section: ManagementSection::Providers,
                        discard_dirty: true,
                    },
                    window,
                    cx,
                );
                assert_eq!(center.active_section(), ManagementSection::Providers);
                let snap = center.build_management_nsh_snapshot(2, false, cx);
                assert_eq!(snap.active_section, ManagementSection::Providers);
                assert_eq!(snap.revision, 2);

                center.handle_nsh_management_command(
                    ManagementCommand::SelectSection {
                        section: ManagementSection::PromptsHooks,
                        discard_dirty: true,
                    },
                    window,
                    cx,
                );
                assert_eq!(center.active_section(), ManagementSection::PromptsHooks);
                let snap = center.build_management_nsh_snapshot(3, false, cx);
                assert_eq!(snap.active_section, ManagementSection::PromptsHooks);
                assert_eq!(snap.revision, 3);
            });
            let _ = window.draw(cx);
        });
    }

    #[test]
    fn gateway_live_updates_preserve_providers_slice_arc_identity() {
        let mut state = ManagementNshState::default();
        let providers_a = ManagementNshState::reuse_or_update_arc(
            &mut state.cached_providers_section,
            ProvidersSlice::default(),
        );
        let live_a = ManagementNshState::reuse_or_update_arc(
            &mut state.cached_gateway_live,
            GatewayLiveSlice {
                event_seq: 1,
                ..GatewayLiveSlice::default()
            },
        );

        let providers_b = ManagementNshState::reuse_or_update_arc(
            &mut state.cached_providers_section,
            ProvidersSlice::default(),
        );
        let live_b = ManagementNshState::reuse_or_update_arc(
            &mut state.cached_gateway_live,
            GatewayLiveSlice {
                event_seq: 2,
                inflight_count: 1,
                ..GatewayLiveSlice::default()
            },
        );

        assert!(
            Arc::ptr_eq(&providers_a, &providers_b),
            "high-frequency GatewayLiveSlice updates must keep ProvidersSlice Arc pointer unchanged"
        );
        assert!(
            !Arc::ptr_eq(&live_a, &live_b),
            "mutated GatewayLiveSlice must allocate a fresh Arc pointer"
        );
    }

    #[test]
    fn encode_market_icon_data_uri_normalizes_mime_and_rejects_empty() {
        assert_eq!(encode_market_icon_data_uri(&[], Some("image/png")), None);
        assert_eq!(
            encode_market_icon_data_uri(b"hi", None).as_deref(),
            Some("data:image/png;base64,aGk=")
        );
        assert_eq!(
            encode_market_icon_data_uri(b"hi", Some(" image/svg+xml ; charset=utf-8 ")).as_deref(),
            Some("data:image/svg+xml;base64,aGk=")
        );
        assert_eq!(
            encode_market_icon_data_uri(b"hi", Some("text/plain")).as_deref(),
            Some("data:image/png;base64,aGk=")
        );
    }

    #[test]
    fn nsh_state_caches_icons_and_reuses_unchanged_arc_slices() {
        let mut state = ManagementNshState::default();
        let empty_a = state.project_market_icons_arc();
        let empty_b = state.project_market_icons_arc();
        assert!(
            Arc::ptr_eq(&empty_a, &empty_b),
            "empty market icon cache should reuse Arc in O(1)"
        );

        state.store_market_icon("empty".into(), Some("image/png"), &[]);
        assert!(state.market_icon_data_uris.is_empty());
        assert!(
            Arc::ptr_eq(&empty_b, &state.project_market_icons_arc()),
            "rejected empty icon must not bump market_icons_revision"
        );

        state.store_market_icon("mcp/demo".into(), Some("image/webp"), b"abc");
        assert_eq!(
            state
                .market_icon_data_uris
                .get("mcp/demo")
                .map(String::as_str),
            Some("data:image/webp;base64,YWJj")
        );

        let first = state.project_market_icons_arc();
        let second = state.project_market_icons_arc();
        assert!(
            Arc::ptr_eq(&first, &second),
            "unchanged market_icons_revision must reuse the exact same Arc pointer without cloning"
        );

        // Inserting the identical URI again is a no-op and preserves Arc identity.
        state.store_market_icon("mcp/demo".into(), Some("image/webp"), b"abc");
        assert!(
            Arc::ptr_eq(&second, &state.project_market_icons_arc()),
            "duplicate icon insert must not bump market_icons_revision"
        );

        state.store_market_icon("mcp/other".into(), Some("image/png"), b"xyz");
        let third = state.project_market_icons_arc();
        assert!(
            !Arc::ptr_eq(&second, &third),
            "mutated market icons must allocate a new Arc pointer"
        );

        state.remove_market_icon("mcp/missing");
        assert!(Arc::ptr_eq(&third, &state.project_market_icons_arc()));

        state.remove_market_icon("mcp/other");
        let fourth = state.project_market_icons_arc();
        assert!(!Arc::ptr_eq(&third, &fourth));
        assert_eq!(fourth.len(), 1);

        state.clear_market_icons();
        let cleared = state.project_market_icons_arc();
        assert!(!Arc::ptr_eq(&fourth, &cleared));
        assert!(cleared.is_empty());

        // Clearing an already-empty map keeps the cached Arc pointer intact.
        state.clear_market_icons();
        assert!(Arc::ptr_eq(&cleared, &state.project_market_icons_arc()));
    }

    #[gpui::test]
    fn lazy_active_section_projection_preserves_inactive_slice_arcs(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_component::init);
        let (center, cx) = cx.add_window_view(ManagementCenter::new);

        cx.update(|_, cx| {
            center.update(cx, |center, cx| {
                assert_eq!(center.active_section(), ManagementSection::Agents);
                let first = center.build_management_nsh_snapshot(1, false, cx);

                // Mutate off-screen section state while staying on Agents: inactive
                // slices must reuse their cached Arc pointers in O(1), while the
                // active Agents slice and icon revision cache behave accurately.
                center.mcp_market_loading = true;
                center.skill_market_loading = true;
                center.nsh.prompt_editor_nonce = center.nsh.prompt_editor_nonce.wrapping_add(1);
                center.nsh.gateway_event_seq = center.nsh.gateway_event_seq.wrapping_add(1);
                center.plugins.loading = true;
                center.nsh.custom_agent_editor_nonce =
                    center.nsh.custom_agent_editor_nonce.wrapping_add(1);

                let second = center.build_management_nsh_snapshot(2, false, cx);
                assert!(
                    !Arc::ptr_eq(&first.agents_section, &second.agents_section),
                    "active Agents section must re-project on mutation"
                );
                assert!(
                    Arc::ptr_eq(&first.providers_section, &second.providers_section),
                    "inactive Providers slice must reuse cached Arc"
                );
                assert!(
                    Arc::ptr_eq(&first.gateway_live, &second.gateway_live),
                    "inactive GatewayLive slice must reuse cached Arc"
                );
                assert!(
                    Arc::ptr_eq(&first.mcp, &second.mcp),
                    "inactive MCP slice must reuse cached Arc"
                );
                assert!(
                    Arc::ptr_eq(&first.skills, &second.skills),
                    "inactive Skills slice must reuse cached Arc"
                );
                assert!(
                    Arc::ptr_eq(&first.prompts, &second.prompts),
                    "inactive Prompts slice must reuse cached Arc"
                );
                assert!(
                    Arc::ptr_eq(&first.plugins, &second.plugins),
                    "inactive Plugins slice must reuse cached Arc"
                );
                assert!(
                    Arc::ptr_eq(&first.market_icons, &second.market_icons),
                    "unchanged market_icons must reuse cached Arc"
                );

                // Switching active section to MCP immediately projects fresh MCP state
                // while keeping previously active Agents cached.
                assert!(center.select_section(ManagementSection::Mcp, true, cx));
                let third = center.build_management_nsh_snapshot(3, false, cx);
                assert!(
                    !Arc::ptr_eq(&second.mcp, &third.mcp),
                    "newly activated MCP section must project fresh state"
                );
                assert!(third.mcp.market_loading);
                assert!(
                    Arc::ptr_eq(&second.agents_section, &third.agents_section),
                    "now-inactive Agents slice must reuse cached Arc"
                );

                // Locale invalidation clears all cached section slices so every slice
                // re-projects for the new locale on the next snapshot build.
                center.nsh.last_projected_locale = Some(if third.locale == NshLocale::En {
                    NshLocale::ZhCn
                } else {
                    NshLocale::En
                });
                let fourth = center.build_management_nsh_snapshot(4, false, cx);
                assert!(
                    !Arc::ptr_eq(&third.agents_section, &fourth.agents_section),
                    "locale change must invalidate cached inactive Agents slice"
                );
                assert!(
                    !Arc::ptr_eq(&third.plugins, &fourth.plugins),
                    "locale change must invalidate cached inactive Plugins slice"
                );
            });
        });
    }

    #[test]
    fn program_preference_switch_allows_managed_builtin_and_catalog_agents_only() {
        let definitions = vibex_core::builtin_agent_definitions();
        let mut switchable = 0usize;
        let mut external_catalog = 0usize;
        for def in &definitions {
            let snapshot = AgentSnapshotEntry::from_definition(def, None, None);
            let expected = vibex_core::acp_registry_agent_id(&def.id).is_some();
            assert_eq!(
                agent_supports_program_preference_switch(&snapshot),
                expected,
                "unexpected preference switch availability for {}",
                def.id
            );
            if expected {
                switchable += 1;
            } else {
                external_catalog += 1;
            }
        }
        assert!(switchable >= 50);
        assert_eq!(external_catalog, 2);

        let gemini_def = definitions
            .iter()
            .find(|def| def.id.as_str() == "gemini")
            .expect("gemini catalog definition");
        assert_eq!(gemini_def.source_kind, AgentSourceKind::Catalog);
        assert!(agent_supports_program_preference_switch(
            &AgentSnapshotEntry::from_definition(gemini_def, None, None)
        ));

        let claude_def = definitions
            .iter()
            .find(|def| def.id.as_str() == "claude")
            .expect("claude builtin definition");
        assert_eq!(claude_def.source_kind, AgentSourceKind::Builtin);
        assert!(agent_supports_program_preference_switch(
            &AgentSnapshotEntry::from_definition(claude_def, None, None)
        ));

        for external_id in ["blackbox", "aider"] {
            let def = definitions
                .iter()
                .find(|def| def.id.as_str() == external_id)
                .expect("external catalog definition");
            assert!(
                !agent_supports_program_preference_switch(&AgentSnapshotEntry::from_definition(
                    def, None, None
                )),
                "{external_id} has no managed runtime and must not expose a preference switch"
            );
        }

        let mut custom = AgentSnapshotEntry::from_definition(claude_def, None, None);
        custom.source_kind = AgentSourceKind::Custom;
        assert!(!agent_supports_program_preference_switch(&custom));
    }
}
