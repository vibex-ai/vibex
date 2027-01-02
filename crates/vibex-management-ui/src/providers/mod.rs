//! Native Shell (`nsh`) Providers, Route Groups & Model Gateway workspace
//! (`vibex-management-ui`) with three-tier surfaces, soft 1px hairlines, and a
//! 1160px centered detail & routing stage.
//!
//! Strict domain invariants (`docs/specs/surfaces/provider-workbench.md`):
//! - Zero price, cost, quota, balance, or remaining-% displays anywhere.
//! - Shared Provider Delete lives ONLY in the Settings (Advanced) tab.
//! - High-frequency Gateway live events flow through `snap.gateway_live`
//!   independently from `snap.providers_section`.

pub mod create;
pub mod gateway;
pub mod model_editor;
pub mod provider_detail;
pub mod provider_form;
pub mod route_group;
pub mod route_stage_canvas;
pub mod routes_table;
pub mod sidebar;

use std::collections::BTreeSet;
use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_core::{
    GatewayTokenWindow, ProviderModelWireApi, ProviderReasoningEffortLevel, RouteStrategy,
};
use vibex_desktop_model::ManagementSection;
use vibex_nsh_ui::{
    NshLocale, NshTheme, SegmentItem, agent_capsule, bind_card_grid_reveal_slot, ghost_btn, icons,
    secondary_btn, section_card, segmented_control, tonal_tooltip, workbench_breadcrumb_bar,
};

use crate::{
    bridge::{
        ManagementBridge, ManagementCommand, ManagementSnapshot, PresetCategoryKind,
        ProviderAgentBindingView, ProviderExtraBodyRow, ProviderFilterKind, ProviderFormSeed,
        ProviderHealthTone, ProviderModelImportModalView, ProviderModelView, ProviderSortKind,
        ProviderWorkspaceSelection, RouteGroupFormSeed, RouteGroupMemberView,
        RouteRequestOutcomeFilter, TrafficMetricsView, TrafficRangeKind, format_compact_tokens,
    },
    overlays::ConfirmModalState,
    shared::{PROVIDERS_STAGE_MAX_WIDTH, STAGE_HORIZONTAL_PADDING},
};

/// Local NSH UI state for the Providers & Gateway workspace.
///
/// All text inputs own local `Signal<String>` buffers synced via host nonces
/// so IME composition and in-progress edits are never overwritten by async
/// runtime snapshots or high-frequency Gateway events.
#[derive(Clone, Copy)]
pub struct ProvidersLocalState {
    // ── Overview / navigation state ──────────────────────────────────────
    pub detail_open: Signal<bool>,
    /// `0` = All, `1` = Providers, `2` = Route groups
    pub overview_view: Signal<usize>,
    pub last_synced_selection: Signal<Option<ProviderWorkspaceSelection>>,
    pub search_query: Signal<String>,
    pub selecting_mode: Signal<bool>,
    pub selected_provider_ids: Signal<BTreeSet<String>>,
    pub selected_route_ids: Signal<BTreeSet<String>>,
    pub providers_folded: Signal<bool>,
    pub routes_folded: Signal<bool>,
    pub provider_filter: Signal<ProviderFilterKind>,
    pub provider_sort: Signal<ProviderSortKind>,
    pub filter_popover_open: Signal<bool>,
    pub new_menu_open: Signal<bool>,
    pub recommendations_drawer_open: Signal<bool>,
    pub recommendations_drawer_height: Signal<f32>,
    pub sidebar_focus_index: Signal<usize>,

    // ── Create Provider (Step 1 & Step 2) ────────────────────────────────
    pub create_step_two: Signal<bool>,
    pub preset_search: Signal<String>,
    pub preset_category_filter: Signal<Option<PresetCategoryKind>>,
    pub create_synced_nonce: Signal<u64>,
    pub create_form: ProviderFormSignals,
    pub create_api_key: Signal<String>,
    pub create_api_key_revealed: Signal<bool>,
    pub create_models: Signal<Vec<String>>,
    pub create_default_model: Signal<String>,
    pub create_custom_model_input: Signal<String>,
    pub create_auto_fetch_token: Signal<u64>,
    pub create_form_error: Signal<Option<String>>,

    // ── Shared Provider Detail (Keys / Models / Settings) ────────────────
    pub provider_form_synced_nonce: Signal<u64>,
    pub provider_form_profile_id: Signal<Option<String>>,
    pub provider_form: ProviderFormSignals,
    pub provider_form_error: Signal<Option<String>>,
    pub provider_extra_body: Signal<Vec<ProviderExtraBodyRow>>,
    pub provider_overrides_json: Signal<String>,
    pub provider_overrides_error: Signal<Option<String>>,

    // Keys tab local drafts
    pub key_add_mode_batch: Signal<bool>,
    pub key_add_secret: Signal<String>,
    pub key_add_secret_revealed: Signal<bool>,
    pub key_add_name: Signal<String>,
    pub key_batch_textarea: Signal<String>,
    pub key_replace_target: Signal<Option<String>>,
    pub key_replace_value: Signal<String>,
    pub key_replace_revealed: Signal<bool>,
    pub key_scope_target: Signal<Option<String>>,
    pub key_scope_json: Signal<String>,
    pub key_scope_error: Signal<Option<String>>,
    pub key_limits_target: Signal<Option<String>>,
    pub key_limits_concurrency: Signal<String>,
    pub key_limits_rpm: Signal<String>,

    // Models tab local drafts
    pub model_search: Signal<String>,
    pub model_filter: Signal<String>,
    pub model_custom_id: Signal<String>,
    pub model_editor_target: Signal<Option<String>>,
    pub model_edit_display_name: Signal<String>,
    pub model_edit_wire_api: Signal<Option<ProviderModelWireApi>>,
    pub model_edit_reasoning: Signal<Option<bool>>,
    pub model_edit_efforts: Signal<Vec<ProviderReasoningEffortLevel>>,
    pub model_edit_efforts_text: Signal<String>,
    pub model_edit_image: Signal<Option<bool>>,
    pub model_edit_pdf: Signal<Option<bool>>,
    pub model_edit_temperature: Signal<Option<bool>>,
    pub model_edit_context: Signal<String>,
    pub model_edit_output: Signal<String>,
    pub model_edit_error: Signal<Option<String>>,

    // Fetch-and-Choose Models Modal
    pub import_modal_open: Signal<bool>,
    pub import_modal_data: Signal<Option<ProviderModelImportModalView>>,
    pub import_modal_busy: Signal<bool>,
    pub import_modal_synced_nonce: Signal<u64>,
    pub import_modal_search: Signal<String>,
    pub import_modal_selected: Signal<BTreeSet<String>>,

    // ── Route Group Detail & Authoring ───────────────────────────────────
    pub route_form_synced_nonce: Signal<u64>,
    pub route_form_id: Signal<Option<String>>,
    pub route_form: RouteGroupFormSignals,
    pub create_route_synced_nonce: Signal<u64>,
    pub create_route_form: RouteGroupFormSignals,
    pub palette_search: Signal<String>,
    pub palette_expanded_providers: Signal<BTreeSet<String>>,

    // ── Gateway Detail (Header / Routing / Keys / Settings) ──────────────
    pub gateway_renaming: Signal<bool>,
    pub gateway_rename_draft: Signal<String>,
    pub routes_search: Signal<String>,
    pub routes_outcome_filter: Signal<RouteRequestOutcomeFilter>,
    pub open_dropdown: Signal<Option<String>>,
    pub dropdown_search: Signal<String>,
    pub gw_settings_synced_nonce: Signal<u64>,
    pub gw_token_limit_amount: Signal<String>,
    pub gw_token_limit_window: Signal<GatewayTokenWindow>,
    pub gw_error_rate_alert: Signal<String>,
    pub gw_latency_alert: Signal<String>,
    pub gw_connect_timeout: Signal<String>,
    pub gw_request_timeout: Signal<String>,
    pub gw_stream_idle_timeout: Signal<String>,
    pub gw_rate_limit_cooldown: Signal<String>,
    pub gw_upstream_error_cooldown: Signal<String>,
    pub gw_proxy_error_cooldown: Signal<String>,
    pub gw_key_replace_target: Signal<Option<(String, String)>>,
    pub gw_key_replace_value: Signal<String>,
    pub gw_key_replace_revealed: Signal<bool>,
    pub gw_key_limits_target: Signal<Option<(String, String)>>,
    pub gw_key_limits_concurrency: Signal<String>,
    pub gw_key_limits_rpm: Signal<String>,

    // ── Route Stage GPU Canvas animation signals ─────────────────────────
    pub route_stage_width: Signal<f32>,
    pub route_stage_tick: Signal<u64>,
    pub route_stage_replay_start_ms: Signal<i64>,
    pub route_stage_last_replay_key: Signal<(Option<String>, u64)>,
    pub route_stage_timer_active: Signal<bool>,
}

/// Shared signal bundle for the unified Provider Form (Create Step 2 and Provider Settings).
#[derive(Clone, Copy)]
pub struct ProviderFormSignals {
    pub preset_id: Signal<Option<String>>,
    pub preset_display_name: Signal<Option<String>>,
    pub region_id: Signal<Option<String>>,
    pub display_name: Signal<String>,
    pub category: Signal<String>,
    pub note: Signal<String>,
    pub website: Signal<String>,
    pub wire_api: Signal<ProviderModelWireApi>,
    pub no_key: Signal<bool>,
    pub signup_url: Signal<Option<String>>,
    pub base_url: Signal<String>,
    pub protocol_urls: Signal<Vec<(ProviderModelWireApi, String)>>,
    pub protocol_urls_open: Signal<bool>,
    pub models_url: Signal<String>,
    pub login_url: Signal<String>,
    pub proxy_url: Signal<String>,
    pub direct_connect: Signal<bool>,
    pub proxy_service: Signal<String>,
    pub headers_json: Signal<String>,
    pub catalog_id: Signal<String>,
    pub icon: Signal<String>,
    pub route_groups_only: Signal<bool>,
    pub advanced_open: Signal<bool>,
}

impl ProviderFormSignals {
    pub fn init() -> Self {
        Self {
            preset_id: signal(None),
            preset_display_name: signal(None),
            region_id: signal(None),
            display_name: signal(String::new()),
            category: signal(String::new()),
            note: signal(String::new()),
            website: signal(String::new()),
            wire_api: signal(ProviderModelWireApi::OpenaiChatCompletions),
            no_key: signal(false),
            signup_url: signal(None),
            base_url: signal(String::new()),
            protocol_urls: signal(Vec::new()),
            protocol_urls_open: signal(false),
            models_url: signal(String::new()),
            login_url: signal(String::new()),
            proxy_url: signal(String::new()),
            direct_connect: signal(false),
            proxy_service: signal(String::new()),
            headers_json: signal(String::new()),
            catalog_id: signal(String::new()),
            icon: signal(String::new()),
            route_groups_only: signal(false),
            advanced_open: signal(false),
        }
    }

    pub fn load_seed(&self, seed: &ProviderFormSeed) {
        self.preset_id.set(seed.preset_id.clone());
        self.preset_display_name
            .set(seed.preset_display_name.clone());
        self.region_id.set(seed.region_id.clone());
        self.display_name.set(seed.display_name.clone());
        self.category.set(seed.category.clone());
        self.note.set(seed.note.clone());
        self.website.set(seed.website.clone());
        self.wire_api.set(seed.wire_api);
        self.no_key.set(seed.no_key);
        self.signup_url.set(seed.signup_url.clone());
        self.base_url.set(seed.base_url.clone());
        self.protocol_urls.set(seed.protocol_urls.clone());
        self.models_url.set(seed.models_url.clone());
        self.login_url.set(seed.login_url.clone());
        self.proxy_url.set(seed.proxy_url.clone());
        self.direct_connect.set(seed.direct_connect);
        self.proxy_service.set(seed.proxy_service.clone());
        self.headers_json.set(seed.headers_json.clone());
        self.catalog_id.set(seed.catalog_id.clone());
        self.icon.set(seed.icon.clone());
        self.route_groups_only.set(seed.route_groups_only);
    }
}

/// Shared signal bundle for Route Group Members + Settings editing and creation.
#[derive(Clone, Copy)]
pub struct RouteGroupFormSignals {
    pub display_name: Signal<String>,
    pub strategy: Signal<RouteStrategy>,
    pub pin_session: Signal<bool>,
    pub auto_failover: Signal<bool>,
    pub first_token_timeout_ms: Signal<String>,
    pub patience_ms: Signal<String>,
    pub context_tokens: Signal<String>,
    pub token_limit_amount: Signal<String>,
    pub token_limit_window: Signal<GatewayTokenWindow>,
    pub hidden: Signal<bool>,
    pub use_as_sink: Signal<bool>,
    pub members: Signal<Vec<RouteGroupMemberView>>,
    pub error: Signal<Option<String>>,
}

impl RouteGroupFormSignals {
    pub fn init() -> Self {
        Self {
            display_name: signal(String::new()),
            strategy: signal(RouteStrategy::Ordered),
            pin_session: signal(true),
            auto_failover: signal(true),
            first_token_timeout_ms: signal(String::new()),
            patience_ms: signal(String::new()),
            context_tokens: signal(String::new()),
            token_limit_amount: signal(String::new()),
            token_limit_window: signal(GatewayTokenWindow::Day),
            hidden: signal(false),
            use_as_sink: signal(false),
            members: signal(Vec::new()),
            error: signal(None),
        }
    }

    pub fn load_seed(&self, seed: &RouteGroupFormSeed) {
        self.display_name.set(seed.display_name.clone());
        self.strategy.set(seed.strategy);
        self.pin_session.set(seed.pin_session);
        self.auto_failover.set(seed.auto_failover);
        self.first_token_timeout_ms
            .set(seed.first_token_timeout_ms.clone());
        self.patience_ms.set(seed.patience_ms.clone());
        self.context_tokens.set(seed.context_tokens.clone());
        self.token_limit_amount.set(seed.token_limit_amount.clone());
        self.token_limit_window.set(seed.token_limit_window);
        self.hidden.set(seed.hidden);
        self.use_as_sink.set(seed.use_as_sink);
        self.members.set(seed.members.clone());
        self.error.set(None);
    }
}

impl ProvidersLocalState {
    pub fn init() -> Self {
        Self {
            detail_open: signal(false),
            overview_view: signal(0),
            last_synced_selection: signal(None),
            search_query: signal(String::new()),
            selecting_mode: signal(false),
            selected_provider_ids: signal(BTreeSet::new()),
            selected_route_ids: signal(BTreeSet::new()),
            providers_folded: signal(false),
            routes_folded: signal(false),
            provider_filter: signal(ProviderFilterKind::All),
            provider_sort: signal(ProviderSortKind::Name),
            filter_popover_open: signal(false),
            new_menu_open: signal(false),
            recommendations_drawer_open: signal(false),
            recommendations_drawer_height: signal(260.0),
            sidebar_focus_index: signal(0),

            create_step_two: signal(false),
            preset_search: signal(String::new()),
            preset_category_filter: signal(None),
            create_synced_nonce: signal(0),
            create_form: ProviderFormSignals::init(),
            create_api_key: signal(String::new()),
            create_api_key_revealed: signal(false),
            create_models: signal(Vec::new()),
            create_default_model: signal(String::new()),
            create_custom_model_input: signal(String::new()),
            create_auto_fetch_token: signal(0),
            create_form_error: signal(None),

            provider_form_synced_nonce: signal(0),
            provider_form_profile_id: signal(None),
            provider_form: ProviderFormSignals::init(),
            provider_form_error: signal(None),
            provider_extra_body: signal(Vec::new()),
            provider_overrides_json: signal(String::new()),
            provider_overrides_error: signal(None),

            key_add_mode_batch: signal(false),
            key_add_secret: signal(String::new()),
            key_add_secret_revealed: signal(false),
            key_add_name: signal(String::new()),
            key_batch_textarea: signal(String::new()),
            key_replace_target: signal(None),
            key_replace_value: signal(String::new()),
            key_replace_revealed: signal(false),
            key_scope_target: signal(None),
            key_scope_json: signal(String::new()),
            key_scope_error: signal(None),
            key_limits_target: signal(None),
            key_limits_concurrency: signal(String::new()),
            key_limits_rpm: signal(String::new()),

            model_search: signal(String::new()),
            model_filter: signal("all".to_string()),
            model_custom_id: signal(String::new()),
            model_editor_target: signal(None),
            model_edit_display_name: signal(String::new()),
            model_edit_wire_api: signal(None),
            model_edit_reasoning: signal(None),
            model_edit_efforts: signal(Vec::new()),
            model_edit_efforts_text: signal(String::new()),
            model_edit_image: signal(None),
            model_edit_pdf: signal(None),
            model_edit_temperature: signal(None),
            model_edit_context: signal(String::new()),
            model_edit_output: signal(String::new()),
            model_edit_error: signal(None),

            import_modal_open: signal(false),
            import_modal_data: signal(None),
            import_modal_busy: signal(false),
            import_modal_synced_nonce: signal(0),
            import_modal_search: signal(String::new()),
            import_modal_selected: signal(BTreeSet::new()),

            route_form_synced_nonce: signal(0),
            route_form_id: signal(None),
            route_form: RouteGroupFormSignals::init(),
            create_route_synced_nonce: signal(0),
            create_route_form: RouteGroupFormSignals::init(),
            palette_search: signal(String::new()),
            palette_expanded_providers: signal(BTreeSet::new()),

            gateway_renaming: signal(false),
            gateway_rename_draft: signal(String::new()),
            routes_search: signal(String::new()),
            routes_outcome_filter: signal(RouteRequestOutcomeFilter::All),
            open_dropdown: signal(None),
            dropdown_search: signal(String::new()),
            gw_settings_synced_nonce: signal(0),
            gw_token_limit_amount: signal(String::new()),
            gw_token_limit_window: signal(GatewayTokenWindow::Day),
            gw_error_rate_alert: signal(String::new()),
            gw_latency_alert: signal(String::new()),
            gw_connect_timeout: signal(String::new()),
            gw_request_timeout: signal(String::new()),
            gw_stream_idle_timeout: signal(String::new()),
            gw_rate_limit_cooldown: signal(String::new()),
            gw_upstream_error_cooldown: signal(String::new()),
            gw_proxy_error_cooldown: signal(String::new()),
            gw_key_replace_target: signal(None),
            gw_key_replace_value: signal(String::new()),
            gw_key_replace_revealed: signal(false),
            gw_key_limits_target: signal(None),
            gw_key_limits_concurrency: signal(String::new()),
            gw_key_limits_rpm: signal(String::new()),

            route_stage_width: signal(720.0),
            route_stage_tick: signal(0),
            route_stage_replay_start_ms: signal(0),
            route_stage_last_replay_key: signal((None, 0)),
            route_stage_timer_active: signal(false),
        }
    }

    /// Synchronize host-seeded drafts only when their nonce advances, preserving
    /// in-progress user edits and IME composition across snapshot updates.
    pub fn sync_from_snapshot(&self, snap: &ManagementSnapshot) {
        let p = &snap.providers_section;

        let prev_sel = self.last_synced_selection.get_untracked();
        if prev_sel.as_ref() != Some(&p.selection) {
            self.last_synced_selection.set(Some(p.selection.clone()));
            match (&prev_sel, &p.selection) {
                (None, _) => {
                    if snap.active_section == ManagementSection::Gateway
                        || matches!(
                            p.selection,
                            ProviderWorkspaceSelection::CreateProvider
                                | ProviderWorkspaceSelection::CreateRouteGroup
                        )
                    {
                        self.detail_open.set(true);
                    }
                }
                (
                    Some(
                        ProviderWorkspaceSelection::CreateProvider
                        | ProviderWorkspaceSelection::CreateRouteGroup,
                    ),
                    ProviderWorkspaceSelection::Gateway,
                ) => {
                    self.detail_open.set(false);
                }
                (
                    _,
                    ProviderWorkspaceSelection::Provider(_)
                    | ProviderWorkspaceSelection::RouteGroup(_)
                    | ProviderWorkspaceSelection::CreateProvider
                    | ProviderWorkspaceSelection::CreateRouteGroup,
                ) => {
                    self.detail_open.set(true);
                }
                (_, ProviderWorkspaceSelection::Gateway)
                    if snap.active_section == ManagementSection::Gateway =>
                {
                    self.detail_open.set(true);
                }
                _ => {}
            }
        } else if snap.active_section == ManagementSection::Gateway {
            self.detail_open.set(true);
        }

        // If the currently viewed record was removed, return cleanly to overview.
        if self.detail_open.get_untracked() {
            match &p.selection {
                ProviderWorkspaceSelection::Provider(_) if p.selected_provider.is_none() => {
                    self.detail_open.set(false);
                }
                ProviderWorkspaceSelection::RouteGroup(_) if p.selected_route_group.is_none() => {
                    self.detail_open.set(false);
                }
                _ => {}
            }
        }

        // Prune stale batch-selection IDs for providers/routes deleted externally or via batch delete.
        let cur_sel_providers = self.selected_provider_ids.get_untracked();
        if !cur_sel_providers.is_empty() {
            let live_ids: BTreeSet<&str> = p.providers.iter().map(|pr| pr.id.as_str()).collect();
            let filtered: BTreeSet<String> = cur_sel_providers
                .iter()
                .filter(|id| live_ids.contains(id.as_str()))
                .cloned()
                .collect();
            if filtered.len() != cur_sel_providers.len() {
                self.selected_provider_ids.set(filtered);
            }
        }
        let cur_sel_routes = self.selected_route_ids.get_untracked();
        if !cur_sel_routes.is_empty() {
            let live_ids: BTreeSet<&str> = p.route_groups.iter().map(|rg| rg.id.as_str()).collect();
            let filtered: BTreeSet<String> = cur_sel_routes
                .iter()
                .filter(|id| live_ids.contains(id.as_str()))
                .cloned()
                .collect();
            if filtered.len() != cur_sel_routes.len() {
                self.selected_route_ids.set(filtered);
            }
        }

        if p.create_nonce != self.create_synced_nonce.get_untracked() {
            self.create_synced_nonce.set(p.create_nonce);
            self.preset_search.set(String::new());
            self.preset_category_filter.set(None);
            self.create_form.load_seed(&p.create_seed);
            self.create_api_key.set(String::new());
            self.create_api_key_revealed.set(false);
            self.create_models.set(p.create_seed.create_models.clone());
            self.create_default_model
                .set(p.create_seed.create_default_model.clone());
            self.create_form_error.set(None);
            self.create_step_two.set(p.create_seed.preset_id.is_some());
        }

        if !p.create_fetched_models.is_empty()
            && matches!(p.selection, ProviderWorkspaceSelection::CreateProvider)
            && self.create_models.get_untracked().is_empty()
        {
            self.create_models.set(p.create_fetched_models.clone());
            if self.create_default_model.get_untracked().is_empty()
                && let Some(first) = p.create_fetched_models.first()
            {
                self.create_default_model.set(first.clone());
            }
        }

        if let Some(detail) = p.selected_provider.as_ref() {
            let changed_profile = self.provider_form_profile_id.get_untracked().as_deref()
                != Some(detail.id.as_str());
            if changed_profile
                || detail.form_nonce != self.provider_form_synced_nonce.get_untracked()
            {
                self.provider_form_synced_nonce.set(detail.form_nonce);
                self.provider_form_profile_id.set(Some(detail.id.clone()));
                self.provider_form.load_seed(&detail.form_seed);
                self.provider_form_error.set(None);
                self.provider_extra_body.set(detail.extra_body.clone());
                self.provider_overrides_json
                    .set(detail.overrides_json.clone());
                self.provider_overrides_error.set(None);
                if changed_profile {
                    self.model_editor_target.set(None);
                    self.key_replace_target.set(None);
                    self.key_scope_target.set(None);
                    self.key_limits_target.set(None);
                }
            }
        }

        if let Some(route) = p.selected_route_group.as_ref() {
            let changed_route =
                self.route_form_id.get_untracked().as_deref() != Some(route.id.as_str());
            if changed_route || route.form_nonce != self.route_form_synced_nonce.get_untracked() {
                self.route_form_synced_nonce.set(route.form_nonce);
                self.route_form_id.set(Some(route.id.clone()));
                self.route_form.load_seed(&route.form_seed);
            }
        }

        if p.create_route_group_nonce != self.create_route_synced_nonce.get_untracked() {
            self.create_route_synced_nonce
                .set(p.create_route_group_nonce);
            self.create_route_form.load_seed(&p.create_route_group_seed);
        }

        let gs = &p.gateway_detail.settings;
        if gs.nonce != self.gw_settings_synced_nonce.get_untracked() {
            self.gw_settings_synced_nonce.set(gs.nonce);
            self.gw_token_limit_amount
                .set(gs.token_limit_amount.clone());
            self.gw_token_limit_window.set(gs.token_limit_window);
            self.gw_error_rate_alert
                .set(gs.error_rate_alert_pct.clone());
            self.gw_latency_alert.set(gs.latency_alert_ms.clone());
            self.gw_connect_timeout.set(gs.connect_timeout_ms.clone());
            self.gw_request_timeout.set(gs.request_timeout_ms.clone());
            self.gw_stream_idle_timeout
                .set(gs.stream_idle_timeout_ms.clone());
            self.gw_rate_limit_cooldown
                .set(gs.rate_limit_cooldown_ms.clone());
            self.gw_upstream_error_cooldown
                .set(gs.upstream_error_cooldown_ms.clone());
            self.gw_proxy_error_cooldown
                .set(gs.proxy_error_cooldown_ms.clone());
        }

        let import_open = p.model_import_modal.is_some();
        if self.import_modal_open.get_untracked() != import_open {
            self.import_modal_open.set(import_open);
        }
        if self.import_modal_data.get_untracked() != p.model_import_modal {
            self.import_modal_data.set(p.model_import_modal.clone());
        }
        if self.import_modal_busy.get_untracked() != p.busy {
            self.import_modal_busy.set(p.busy);
        }
        if let Some(modal) = p.model_import_modal.as_ref()
            && modal.nonce != self.import_modal_synced_nonce.get_untracked()
        {
            self.import_modal_synced_nonce.set(modal.nonce);
            self.import_modal_search.set(String::new());
            self.import_modal_selected
                .set(modal.preselected_ids.clone());
        }

        if p.recommended_route_groups.is_empty() && self.recommendations_drawer_open.get_untracked()
        {
            self.recommendations_drawer_open.set(false);
        }
    }

    pub fn open_model_editor(&self, model: &ProviderModelView) {
        self.model_editor_target.set(Some(model.id.clone()));
        self.model_edit_display_name
            .set(model.display_name.clone().unwrap_or_default());
        self.model_edit_wire_api.set(model.wire_api);
        self.model_edit_reasoning.set(model.reasoning);
        self.model_edit_efforts.set(model.reasoning_efforts.clone());
        let efforts_str = if !model.reasoning_efforts_text.trim().is_empty() {
            model.reasoning_efforts_text.clone()
        } else {
            model
                .reasoning_efforts
                .iter()
                .map(|e| crate::bridge::reasoning_effort_label(*e))
                .collect::<Vec<_>>()
                .join(", ")
        };
        self.model_edit_efforts_text.set(efforts_str);
        self.model_edit_image.set(model.supports_image);
        self.model_edit_pdf.set(model.supports_pdf);
        self.model_edit_temperature.set(model.supports_temperature);
        self.model_edit_context.set(
            model
                .context_tokens
                .map(|v| v.to_string())
                .unwrap_or_default(),
        );
        self.model_edit_output.set(
            model
                .output_tokens
                .map(|v| v.to_string())
                .unwrap_or_default(),
        );
        self.model_edit_error.set(None);
    }
}

/// Unified full-canvas Providers, Route Groups & Gateway workbench router.
///
/// Opens to the `1120px` overview grid matching Agents, MCP, Skills, and
/// Prompts, and drills cleanly into full-canvas detail / authoring views with
/// a sticky breadcrumb bar.
pub fn render_providers_workbench(
    snap: Arc<ManagementSnapshot>,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    workbench_width: f32,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    dynamic(move || {
        let sel = &snap.providers_section.selection;
        let in_create = matches!(
            sel,
            ProviderWorkspaceSelection::CreateProvider
                | ProviderWorkspaceSelection::CreateRouteGroup
        );
        if in_create || local.detail_open.get() {
            return render_providers_detail_with_bar(
                snap.clone(),
                local,
                confirm_modal,
                workbench_width,
                theme,
                bridge.clone(),
            );
        }
        sidebar::render_sidebar_with_width(
            snap.clone(),
            local,
            confirm_modal,
            workbench_width,
            theme,
            bridge.clone(),
        )
    })
    .into_element()
}

fn render_providers_detail_with_bar(
    snap: Arc<ManagementSnapshot>,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    workbench_width: f32,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let p = &snap.providers_section;
    let in_preset_gallery = matches!(p.selection, ProviderWorkspaceSelection::CreateProvider)
        && !local.create_step_two.get();

    let current_label: String = match &p.selection {
        ProviderWorkspaceSelection::CreateProvider => locale
            .tr("New Provider", "新建供应商", "新增供應商")
            .to_string(),
        ProviderWorkspaceSelection::CreateRouteGroup => locale
            .tr("New route group", "新建路由组", "新增路由組")
            .to_string(),
        ProviderWorkspaceSelection::Provider(_) => p
            .selected_provider
            .as_ref()
            .map(|d| d.display_name.clone())
            .unwrap_or_else(|| p.gateway_display_name.clone()),
        ProviderWorkspaceSelection::RouteGroup(_) => p
            .selected_route_group
            .as_ref()
            .map(|d| d.display_name.clone())
            .unwrap_or_else(|| p.gateway_display_name.clone()),
        ProviderWorkspaceSelection::Gateway => p.gateway_display_name.clone(),
    };

    let mut bar_actions: Vec<AnyElement> = Vec::new();
    if in_preset_gallery {
        if p.dismissed_user_presets_count > 0 {
            let b_res = bridge.clone();
            bar_actions.push(ghost_btn(
                locale.tr(
                    "Restore removed templates",
                    "恢复已移除模板",
                    "還原已移除範本",
                ),
                Some(icons::rotate_ccw()),
                false,
                false,
                28.0,
                theme,
                move || b_res.send(ManagementCommand::RestoreDismissedPresets),
            ));
        }
        let b_imp = bridge.clone();
        bar_actions.push(secondary_btn(
            locale.tr("Import configuration", "导入已有配置", "匯入既有設定"),
            Some(icons::import()),
            false,
            true,
            28.0,
            theme,
            move || b_imp.send(ManagementCommand::ImportSharedProviders),
        ));
    }

    let stage_max_width = if in_preset_gallery {
        create::PRESET_GALLERY_STAGE_MAX_WIDTH
    } else {
        PROVIDERS_STAGE_MAX_WIDTH
    };

    let sel_for_back = p.selection.clone();
    let b_back = bridge.clone();
    let bar = workbench_breadcrumb_bar(
        "Provider",
        current_label,
        None,
        bar_actions,
        stage_max_width,
        STAGE_HORIZONTAL_PADDING,
        theme,
        move || {
            local.detail_open.set(false);
            match sel_for_back {
                ProviderWorkspaceSelection::CreateProvider => {
                    b_back.send(ManagementCommand::CancelCreateProviderPage);
                }
                ProviderWorkspaceSelection::CreateRouteGroup => {
                    b_back.send(ManagementCommand::CancelCreateRouteGroupPage);
                }
                _ => {}
            }
        },
    );

    let body = render_providers_detail_with_width(
        snap,
        local,
        confirm_modal,
        workbench_width,
        theme,
        bridge,
    );

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .child(bind_card_grid_reveal_slot(bar, 0))
        .child(bind_card_grid_reveal_slot(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .overflow_hidden()
                .child(body),
            1,
        ))
        .into_element()
}

/// Entrypoint for the Providers & Gateway overview surface.
pub fn render_providers_sidebar(
    snap: Arc<ManagementSnapshot>,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    sidebar::render_sidebar(snap, local, confirm_modal, theme, bridge)
}

/// Entrypoint for the Providers & Gateway detail workbench pane.
pub fn render_providers_detail(
    snap: Arc<ManagementSnapshot>,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    render_providers_detail_with_width(snap, local, confirm_modal, 1280.0, theme, bridge)
}

fn render_providers_detail_with_width(
    snap: Arc<ManagementSnapshot>,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    workbench_width: f32,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    match &snap.providers_section.selection {
        ProviderWorkspaceSelection::CreateProvider => create::render_create_provider_with_width(
            snap,
            local,
            confirm_modal,
            workbench_width,
            theme,
            bridge,
        ),
        ProviderWorkspaceSelection::CreateRouteGroup => {
            route_group::render_create_route_group(snap, local, theme, bridge)
        }
        ProviderWorkspaceSelection::Provider(_) => {
            if snap.providers_section.selected_provider.is_some() {
                provider_detail::render_provider_detail(snap, local, confirm_modal, theme, bridge)
            } else {
                gateway::render_gateway_detail(snap, local, confirm_modal, theme, bridge)
            }
        }
        ProviderWorkspaceSelection::RouteGroup(_) => {
            if snap.providers_section.selected_route_group.is_some() {
                route_group::render_route_group_detail(snap, local, confirm_modal, theme, bridge)
            } else {
                gateway::render_gateway_detail(snap, local, confirm_modal, theme, bridge)
            }
        }
        ProviderWorkspaceSelection::Gateway => {
            gateway::render_gateway_detail(snap, local, confirm_modal, theme, bridge)
        }
    }
}

/// Root-layer overlays owned by the Providers workspace (Fetch-and-Choose Models Modal).
pub fn render_providers_overlays(
    local: ProvidersLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    model_editor::render_model_import_modal(local, locale, theme, bridge)
}

// ── Shared Borderless Primitives for Providers / Route Groups / Gateway ─────

pub fn health_tone_color(tone: ProviderHealthTone, theme: NshTheme) -> Hsla {
    match tone {
        ProviderHealthTone::Pass => theme.success,
        ProviderHealthTone::Warn => theme.warning,
        ProviderHealthTone::Fail => theme.danger,
        ProviderHealthTone::Skipped => theme.info,
        ProviderHealthTone::Unknown => theme.fg_muted,
    }
}

pub fn traffic_range_label(range: TrafficRangeKind, locale: NshLocale) -> &'static str {
    match range {
        TrafficRangeKind::OneHour => locale.tr("1h", "1 小时", "1 小時"),
        TrafficRangeKind::TwentyFourHours => locale.tr("24h", "24 小时", "24 小時"),
        TrafficRangeKind::SevenDays => locale.tr("7d", "7 天", "7 天"),
    }
}

pub fn strategy_label(strategy: RouteStrategy, locale: NshLocale) -> &'static str {
    match strategy {
        RouteStrategy::Ordered => locale.tr("In order", "按顺序", "依順序"),
        RouteStrategy::RoundRobin => locale.tr("Round robin", "轮询", "輪詢"),
        RouteStrategy::LeastUsed => locale.tr("Least used", "最少使用", "最少使用"),
        RouteStrategy::Smart => locale.tr("Smart", "智能路由", "智慧路由"),
        RouteStrategy::LowestLatency => locale.tr("Lowest latency", "最低延迟", "最低延遲"),
        RouteStrategy::Weighted => locale.tr("Weighted", "按权重", "依權重"),
        RouteStrategy::Manual => locale.tr("Manual", "手动", "手動"),
    }
}

pub fn strategy_description(strategy: RouteStrategy, locale: NshLocale) -> &'static str {
    match strategy {
        RouteStrategy::Ordered => locale.tr(
            "Tries members in order and falls back on failure.",
            "按顺序依次尝试成员，失败时自动故障转移。",
            "依序嘗試成員，失敗時自動容錯移轉。",
        ),
        RouteStrategy::RoundRobin => locale.tr(
            "Spreads requests evenly across enabled members.",
            "在已启用成员间均匀轮询分发请求。",
            "在已啟用成員間均勻輪詢分發請求。",
        ),
        RouteStrategy::LeastUsed => locale.tr(
            "Picks the enabled member with the fewest active or recent requests.",
            "优先选择当前并发或近期请求最少的成员。",
            "優先選擇目前並行或近期請求最少的成員。",
        ),
        RouteStrategy::Smart => locale.tr(
            "Balances health, latency, and recent failures automatically.",
            "综合健康度、延迟与近期失败情况自动选路。",
            "綜合健康度、延遲與近期失敗情況自動選路。",
        ),
        RouteStrategy::LowestLatency => locale.tr(
            "Prefers the member with the lowest recent response latency.",
            "优先选择近期响应最快的成员。",
            "優先選擇近期回應最快的成員。",
        ),
        RouteStrategy::Weighted => locale.tr(
            "Distributes requests proportionally by member weight.",
            "按成员权重比例分发请求。",
            "依成員權重比例分發請求。",
        ),
        RouteStrategy::Manual => locale.tr(
            "Always routes to the first enabled member unless switched manually.",
            "始终使用首个已启用成员，不自动切换。",
            "始終使用首個已啟用成員，不自動切換。",
        ),
    }
}

pub fn token_window_label(window: GatewayTokenWindow, locale: NshLocale) -> &'static str {
    match window {
        GatewayTokenWindow::Day => locale.tr("Day", "每天", "每天"),
        GatewayTokenWindow::Week => locale.tr("Week", "每周", "每週"),
        GatewayTokenWindow::Month => locale.tr("Month", "每月", "每月"),
    }
}

/// Flat, borderless KPI stat cell used inside [`ws_kpi_strip`] and
/// [`ws_traffic_card`] across Provider, Route Group, and Gateway Overviews.
pub fn ws_stat_tile(
    label: impl Into<String>,
    value: impl Into<String>,
    caption: impl Into<String>,
    accent: Option<Hsla>,
    theme: NshTheme,
) -> AnyElement {
    let val_color = accent.unwrap_or(theme.fg);
    view()
        .flex_1()
        .min_w(px(136.0))
        .overflow_hidden()
        .px(px(16.0))
        .py(px(13.0))
        .flex_col()
        .gap(px(4.0))
        .child(
            text(label.into())
                .w_full()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted)
                .truncate(),
        )
        .child(
            text(value.into())
                .w_full()
                .min_w(px(0.0))
                .text_size(px(20.0))
                .font_weight(FontWeight::SEMIBOLD)
                .tabular_nums()
                .text_color(val_color)
                .truncate(),
        )
        .child(
            text(caption.into())
                .w_full()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .text_color(theme.fg_muted)
                .truncate(),
        )
        .into_element()
}

/// Hairline-divided horizontal KPI strip hosting 3–4 flat [`ws_stat_tile`] cells
/// on one unified surface (zero nested bordered boxes).
pub fn ws_kpi_strip(tiles: Vec<AnyElement>, theme: NshTheme) -> AnyElement {
    let mut row = view()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .rounded(px(12.0))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border)
        .flex_row()
        .flex_wrap()
        .items_stretch();

    for (idx, tile) in tiles.into_iter().enumerate() {
        let mut cell = view().flex_1().min_w(px(140.0)).flex_col();
        if idx > 0 {
            cell = cell.border_l_1().border_color(theme.divider_border);
        }
        row = row.child(cell.child(tile));
    }

    row.into_element()
}

/// Shared Traffic section card (1h / 24h / 7d segmented control + 4 KPI tiles).
/// Strictly omits price, cost, quota, balance, and remaining-% per domain contract.
pub fn ws_traffic_card(
    traffic: &TrafficMetricsView,
    active_range: TrafficRangeKind,
    extra_footer: Option<AnyElement>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let active_idx = TrafficRangeKind::ALL
        .iter()
        .position(|r| *r == active_range)
        .unwrap_or(1);

    let b_range = bridge;
    let range_control = segmented_control(
        TrafficRangeKind::ALL
            .iter()
            .map(|r| SegmentItem::text(traffic_range_label(*r, locale)))
            .collect(),
        active_idx,
        true,
        26.0,
        false,
        theme,
        move |idx| {
            if let Some(range) = TrafficRangeKind::ALL.get(idx).copied() {
                b_range.send(ManagementCommand::SetTrafficRange { range });
            }
        },
    );

    let success_caption = if traffic.total == 0 {
        locale
            .tr("No traffic yet", "还没有流量", "還沒有流量")
            .to_string()
    } else {
        format!(
            "{} {:.0}%",
            locale.tr("Success", "成功率", "成功率"),
            traffic.succeeded as f64 * 100.0 / traffic.total as f64
        )
    };
    let fmt_ms = |v: Option<i64>| {
        v.map(|ms| format!("{ms} ms"))
            .unwrap_or_else(|| "—".to_string())
    };
    let errors = traffic.total.saturating_sub(traffic.succeeded);
    let error_caption = traffic
        .top_error
        .map(|(status, count)| format!("HTTP {status} × {count}"))
        .unwrap_or_else(|| locale.tr("No errors", "没有错误", "沒有錯誤").to_string());

    let metric_cells = [
        ws_stat_tile(
            locale.tr("Requests", "请求", "請求"),
            traffic.total.to_string(),
            success_caption,
            None,
            theme,
        ),
        ws_stat_tile(
            locale.tr("Latency p50", "延迟 p50", "延遲 p50"),
            fmt_ms(traffic.p50_ms),
            format!("p95 {}", fmt_ms(traffic.p95_ms)),
            None,
            theme,
        ),
        ws_stat_tile(
            "Token",
            format_compact_tokens(traffic.tokens),
            locale.tr("Counted by the gateway", "网关计数", "閘道計數"),
            None,
            theme,
        ),
        ws_stat_tile(
            locale.tr("Errors", "错误", "錯誤"),
            errors.to_string(),
            error_caption,
            (errors > 0).then_some(theme.warning),
            theme,
        ),
    ];

    let mut tiles_row = view().w_full().flex_row().flex_wrap().items_stretch();
    for (idx, cell) in metric_cells.into_iter().enumerate() {
        let mut wrap = view().flex_1().min_w(px(140.0)).flex_col();
        if idx > 0 {
            wrap = wrap.border_l_1().border_color(theme.divider_border);
        }
        tiles_row = tiles_row.child(wrap.child(cell));
    }

    let mut rows = vec![tiles_row.into_element()];
    if let Some(extra) = extra_footer {
        rows.push(
            view()
                .w_full()
                .border_t_1()
                .border_color(theme.divider_border)
                .child(extra)
                .into_element(),
        );
    }

    section_card(
        Some(locale.tr("Traffic", "流量", "流量")),
        None,
        Some(range_control),
        rows,
        theme,
    )
    .into_element()
}

/// Interactive Agent bindings section shared by Shared Provider Overview and
/// Route Group Overview: supports `Enable all` / `Disable all`, per-agent
/// capsule toggle, independent default star (sibling button, never propagates),
/// sole-source block, and default-source confirmation guard.
#[allow(clippy::too_many_arguments)]
pub fn ws_agent_bindings_section(
    source_is_route_group: bool,
    source_id: String,
    bindings: &[ProviderAgentBindingView],
    busy: bool,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let all_bound = !bindings.is_empty() && bindings.iter().all(|b| b.bound);
    let any_bound = bindings.iter().any(|b| b.bound);

    let b_en = bridge.clone();
    let id_en = source_id.clone();
    let b_dis = bridge.clone();
    let id_dis = source_id.clone();

    let actions = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(ghost_btn(
            locale.tr("Enable all", "全部启用", "全部啟用"),
            None,
            false,
            busy || all_bound || bindings.is_empty(),
            26.0,
            theme,
            move || {
                if source_is_route_group {
                    b_en.send(ManagementCommand::BindRouteGroupAllAgents {
                        route_id: id_en.clone(),
                        bound: true,
                    });
                } else {
                    b_en.send(ManagementCommand::BindSharedProviderAllAgents {
                        profile_id: id_en.clone(),
                        bound: true,
                    });
                }
            },
        ))
        .child(ghost_btn(
            locale.tr("Disable all", "全部停用", "全部停用"),
            None,
            false,
            busy || !any_bound,
            26.0,
            theme,
            move || {
                if source_is_route_group {
                    b_dis.send(ManagementCommand::BindRouteGroupAllAgents {
                        route_id: id_dis.clone(),
                        bound: false,
                    });
                } else {
                    b_dis.send(ManagementCommand::BindSharedProviderAllAgents {
                        profile_id: id_dis.clone(),
                        bound: false,
                    });
                }
            },
        ))
        .into_element();

    let body = if bindings.is_empty() {
        view()
            .p(px(10.0))
            .child(
                text(locale.tr(
                    "No Agent can use a model source yet. Add an Agent first.",
                    "还没有可以使用模型来源的 Agent，请先添加 Agent。",
                    "還沒有可以使用模型來源的 Agent，請先新增 Agent。",
                ))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            )
            .into_element()
    } else {
        let mut grid = view()
            .w_full()
            .p(px(8.0))
            .flex_row()
            .flex_wrap()
            .gap(px(8.0));

        for row in bindings {
            let b_toggle = bridge.clone();
            let sid = source_id.clone();
            let aid = row.agent_id.clone();
            let aname = row.label.clone();
            let bound = row.bound;
            let is_default = row.is_default;
            let sole = row.is_sole_source;

            let tip = if sole && bound {
                format!(
                    "{} · {}",
                    row.label,
                    locale.tr(
                        "Only model source for this Agent",
                        "此 Agent 唯一的模型来源",
                        "此 Agent 唯一的模型來源",
                    )
                )
            } else if is_default {
                format!("{} · {}", row.label, locale.tr("Default", "默认", "預設"))
            } else if bound {
                format!(
                    "{} · {}",
                    row.label,
                    locale.tr("Enabled", "已启用", "已啟用")
                )
            } else {
                format!(
                    "{} · {}",
                    row.label,
                    locale.tr("Disabled", "未启用", "未啟用")
                )
            };

            let star_state = if bound { Some(is_default) } else { None };
            let star_cb: Option<Box<dyn Fn() + 'static>> = if bound && !is_default {
                let b_def = bridge.clone();
                let sid_def = source_id.clone();
                let aid_def = row.agent_id.clone();
                Some(Box::new(move || {
                    if source_is_route_group {
                        b_def.send(ManagementCommand::SetAgentDefaultRouteGroupSource {
                            route_id: sid_def.clone(),
                            agent_id: aid_def.clone(),
                        });
                    } else {
                        b_def.send(ManagementCommand::SetAgentDefaultSharedProvider {
                            profile_id: sid_def.clone(),
                            agent_id: aid_def.clone(),
                        });
                    }
                }))
            } else if bound && is_default {
                // Already default: render filled star with inert press handler.
                Some(Box::new(|| {}))
            } else {
                None
            };

            let capsule = agent_capsule(
                &row.brand_identity,
                row.label.clone(),
                bound,
                busy || (bound && sole),
                star_state,
                theme,
                move || {
                    if bound && sole {
                        return;
                    }
                    if bound && is_default {
                        confirm_modal.set(Some(ConfirmModalState::UnbindDefaultModelSource {
                            source_is_route_group,
                            source_id: sid.clone(),
                            agent_id: aid.clone(),
                            agent_name: aname.clone(),
                        }));
                        return;
                    }
                    if source_is_route_group {
                        b_toggle.send(ManagementCommand::BindRouteGroupAgent {
                            route_id: sid.clone(),
                            agent_id: aid.clone(),
                            bound: !bound,
                        });
                    } else {
                        b_toggle.send(ManagementCommand::BindSharedProviderAgent {
                            profile_id: sid.clone(),
                            agent_id: aid.clone(),
                            bound: !bound,
                        });
                    }
                },
                star_cb,
            );

            grid = grid.child(view().tooltip(tonal_tooltip(tip, theme)).child(capsule));
        }
        grid.into_element()
    };

    section_card(
        Some(locale.tr("Agents", "Agent 绑定", "Agent 綁定")),
        Some(locale.tr(
            "Choose which Agents can use this model source. Click the star to make it an Agent's default.",
            "选择哪些 Agent 可以使用该模型来源；点击星标可设为该 Agent 的默认来源。",
            "選擇哪些 Agent 可以使用該模型來源；點擊星標可設為該 Agent 的預設來源。",
        )),
        Some(actions),
        vec![body],
        theme,
    )
    .into_element()
}

/// Sticky identity header shared by Provider, Route Group, and Gateway detail pages.
pub fn ws_page_header(
    mark: AnyElement,
    title: AnyElement,
    facts: Vec<AnyElement>,
    actions: Vec<AnyElement>,
    theme: NshTheme,
) -> AnyElement {
    let mut facts_row = view()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(6.0));
    for (idx, item) in facts.into_iter().enumerate() {
        if idx > 0 {
            facts_row = facts_row.child(text("·").text_size(px(11.5)).text_color(theme.fg_muted));
        }
        facts_row = facts_row.child(item);
    }

    let mut actions_row = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .flex_shrink_0();
    for act in actions {
        actions_row = actions_row.child(act);
    }

    view()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(14.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_1()
                .child(mark)
                .child(
                    view()
                        .flex_col()
                        .gap(px(3.0))
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .flex_1()
                        .child(title)
                        .child(facts_row),
                ),
        )
        .child(actions_row)
        .into_element()
}

/// Frameless bare icon slot used on identity headers (Gateway, Route Group).
pub fn ws_header_icon_plate(
    icon: nsh_core::element::ImageSrc,
    tone: Hsla,
    _theme: NshTheme,
) -> AnyElement {
    view()
        .size(px(36.0))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .child(svg(icon).size(px(28.0)).text_color(tone))
        .into_element()
}

/// Bare brand mark (no plate) used on sidebar Provider rows to keep rows calm.
pub fn ws_bare_provider_mark(brand_identity: &str, size_px: f32, theme: NshTheme) -> AnyElement {
    icons::model_brand_logo(brand_identity, size_px, theme.fg, theme.fg_muted)
}

pub fn ws_bare_provider_mark_named(
    brand_identity: &str,
    display_name: &str,
    size_px: f32,
    theme: NshTheme,
) -> AnyElement {
    icons::provider_brand_logo(
        brand_identity,
        display_name,
        size_px,
        theme.fg,
        theme.fg_secondary,
    )
}
