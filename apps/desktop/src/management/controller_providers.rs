//! Modular Providers & Gateway controller handling NSH Config Center commands
//! for Shared Providers, Route Groups, and the local Model Gateway
//! (`ManagementCommand`).
//!
//! Keeps all backend mutations, keychain secret operations, validation,
//! persistence (`management-provider-favorites.json`,
//! `management-provider-preset-dismissals.json`), and domain invariants on the
//! authoritative `ManagementCenter` controller while decoupling form payloads
//! from legacy GPUI `InputState` / `TextareaState` entities.

use std::collections::{BTreeMap, BTreeSet};

use gpui::{Context, Window};
use vibex_backend::MutationRequest;
use vibex_core::{
    AgentId, AgentModelProviderBindRequest, AgentModelProviderProfileDeleteRequest,
    AgentModelRouteBindRequest, AgentModelRouteUnbindRequest, AgentModelSourceRef,
    GatewayAccountLimits, GatewayFailover, GatewayPinScope, ModelProviderCatalogEntry,
    ModelProviderEndpoint, ModelProviderEndpointKind, ModelProviderFetchModelsRequest,
    ModelProviderHeaderReference, ModelProviderHeaderValue, ModelProviderHeaderVariable,
    ModelProviderMetadata, ModelProviderProfile, ModelProviderProfileCreateRequest,
    ModelProviderProfileId, ModelProviderProfileStatus, ModelProviderProfileUpdateRequest,
    ModelProviderProxyPolicy, ModelRoute, ModelRouteDeleteRequest, ModelRouteId, ModelRouteMember,
    ModelRouteUpdateRequest, ProviderBindingMetadata, ProviderModelAlias,
    ProviderModelReasoningEfforts, ProviderModelWireApi, ProviderOptions, RequestId, RouteKind,
    RouteStatus,
};
use vibex_management_ui::{
    GatewayDetailTab, GatewaySettingsSubmit, ManagementCommand, ProviderBehaviourPatch,
    ProviderDetailTab, ProviderExtraBodyRow, ProviderFormSubmit, ProviderModelEditSubmit,
    ProviderModelImportCandidate, ProviderModelImportModalView, RouteGroupDetailTab,
    RouteGroupFormSubmit, TrafficRangeKind, provider_tls_override_locked, validate_proxy_url,
};

use crate::locale::{self, ResolvedLocale};

use super::{
    GATEWAY_ROW_ID, GatewayDetailTab as DesktopGatewayDetailTab, GatewayRequestRange,
    GatewayTranslation, ManagementCenter, ManagementEvent, ManagementMutation,
    ProviderDetailTab as DesktopProviderDetailTab, ProviderSidebarTab,
    RouteGroupDetailTab as DesktopRouteGroupDetailTab, TrafficRange, UnbindModelSource,
    management_error_text, management_locale_text, management_locale_text_for,
    management_off_thread, parse_gateway_display_name, parse_gateway_token_limit,
    provider_key_row_key, repair_shared_default_model, with_provider_option,
};

impl ManagementCenter {
    /// Handle one Providers / Route Groups / Gateway command emitted from NSH
    /// `ManagementRoot`. Returns `None` if handled, or `Some(cmd)` to continue routing.
    pub(super) fn handle_nsh_provider_command(
        &mut self,
        cmd: ManagementCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<ManagementCommand> {
        match cmd {
            // ── Workspace Navigation & Tabs ──────────────────────────────
            ManagementCommand::SelectWorkspaceGateway => {
                self.selected_global_provider_id = Some(GATEWAY_ROW_ID.to_string());
                self.selected_global_route_id = None;
                self.providers_sidebar_tab = ProviderSidebarTab::Providers;
                self.provider_create_page_open = false;
                self.route_group_page_open = false;
                cx.notify();
            }
            ManagementCommand::SelectWorkspaceProvider { profile_id } => {
                self.selected_global_provider_id = Some(profile_id);
                self.selected_global_route_id = None;
                self.providers_sidebar_tab = ProviderSidebarTab::Providers;
                self.provider_create_page_open = false;
                self.route_group_page_open = false;
                self.nsh.bump_provider_form();
                cx.notify();
            }
            ManagementCommand::SelectWorkspaceRouteGroup { route_id } => {
                self.selected_global_route_id = Some(route_id);
                self.selected_global_provider_id = None;
                self.providers_sidebar_tab = ProviderSidebarTab::RouteGroups;
                self.provider_create_page_open = false;
                self.route_group_page_open = false;
                self.nsh.bump_route_group_form();
                cx.notify();
            }
            ManagementCommand::SetProviderDetailTab { tab } => {
                self.provider_detail_tab = match tab {
                    ProviderDetailTab::Overview => DesktopProviderDetailTab::Overview,
                    ProviderDetailTab::Keys => DesktopProviderDetailTab::Keys,
                    ProviderDetailTab::Models => DesktopProviderDetailTab::Models,
                    ProviderDetailTab::Settings => DesktopProviderDetailTab::Advanced,
                };
                if tab == ProviderDetailTab::Settings {
                    self.nsh.bump_provider_form();
                }
                cx.notify();
            }
            ManagementCommand::SetRouteGroupDetailTab { tab } => {
                self.route_group_detail_tab = match tab {
                    RouteGroupDetailTab::Overview => DesktopRouteGroupDetailTab::Overview,
                    RouteGroupDetailTab::Members => DesktopRouteGroupDetailTab::Members,
                    RouteGroupDetailTab::Settings => DesktopRouteGroupDetailTab::Settings,
                };
                if matches!(
                    tab,
                    RouteGroupDetailTab::Members | RouteGroupDetailTab::Settings
                ) {
                    self.nsh.bump_route_group_form();
                }
                cx.notify();
            }
            ManagementCommand::SetGatewayDetailTab { tab } => {
                self.gateway_detail_tab = match tab {
                    GatewayDetailTab::Overview => DesktopGatewayDetailTab::Overview,
                    GatewayDetailTab::Routing => DesktopGatewayDetailTab::Routing,
                    GatewayDetailTab::Keys => DesktopGatewayDetailTab::Keys,
                    GatewayDetailTab::Settings => DesktopGatewayDetailTab::Advanced,
                };
                if tab == GatewayDetailTab::Settings {
                    self.nsh.bump_gateway_settings();
                }
                cx.notify();
            }
            ManagementCommand::SetTrafficRange { range } => {
                self.traffic_range = match range {
                    TrafficRangeKind::OneHour => TrafficRange::Hour,
                    TrafficRangeKind::TwentyFourHours => TrafficRange::Day,
                    TrafficRangeKind::SevenDays => TrafficRange::Week,
                };
                cx.notify();
            }
            ManagementCommand::OpenCreateProviderPage { preset_id } => {
                self.provider_create_page_open = true;
                self.route_group_page_open = false;
                self.nsh.create_preset_id = preset_id;
                self.nsh.create_fetched_models.clear();
                self.nsh.create_fetching_models = false;
                self.nsh.bump_provider_create();
                cx.notify();
            }
            ManagementCommand::CancelCreateProviderPage => {
                self.provider_create_page_open = false;
                self.nsh.create_preset_id = None;
                self.nsh.create_fetched_models.clear();
                self.nsh.create_fetching_models = false;
                cx.notify();
            }
            ManagementCommand::OpenCreateRouteGroupPage => {
                self.route_group_page_open = true;
                self.provider_create_page_open = false;
                self.nsh.bump_create_route_group();
                cx.notify();
            }
            ManagementCommand::CancelCreateRouteGroupPage => {
                self.route_group_page_open = false;
                cx.notify();
            }

            // ── Sidebar Global Commands ──────────────────────────────────
            ManagementCommand::ImportSharedProviders => {
                let importable_agents: Vec<String> = self
                    .snapshot
                    .agents
                    .iter()
                    .filter(|agent| {
                        agent.added
                            && vibex_core::is_user_visible_agent(&agent.id)
                            && vibex_core::supports_native_provider_import(&agent.id)
                    })
                    .map(|agent| agent.id.as_str().to_string())
                    .collect();
                self.import_shared_providers(importable_agents, None, cx);
                self.open_native_import_modal(cx);
            }
            ManagementCommand::CloseNativeImportModal => {
                self.close_native_import_modal(cx);
            }
            ManagementCommand::ConfirmNativeImport { item_ids } => {
                self.confirm_native_import_items(item_ids, cx);
            }
            ManagementCommand::RefreshModelCatalog => {
                self.refresh_catalog(cx);
            }
            ManagementCommand::ToggleProviderFavorite { profile_id } => {
                self.ensure_provider_favorites_loaded();
                self.toggle_provider_favorite(profile_id, cx);
            }
            ManagementCommand::BatchSetWorkspaceEnabled {
                provider_ids,
                route_ids,
                enabled,
            } => {
                self.nsh_batch_set_workspace_enabled(provider_ids, route_ids, enabled, cx);
            }
            ManagementCommand::BatchDeleteWorkspaceRecords {
                provider_ids,
                route_ids,
            } => {
                self.nsh_batch_delete_workspace_records(provider_ids, route_ids, cx);
            }
            ManagementCommand::DismissUserPreset { preset_id } => {
                self.ensure_dismissed_user_presets_loaded();
                if let Some(preset) = self.provider_preset_by_id(&preset_id) {
                    self.dismiss_user_preset(&preset, cx);
                }
            }
            ManagementCommand::RestoreDismissedPresets => {
                self.ensure_dismissed_user_presets_loaded();
                self.restore_dismissed_user_presets(cx);
            }
            ManagementCommand::FetchDraftProviderModels {
                wire_api,
                base_url,
                models_url,
                api_key,
                proxy_url: _,
                direct_connect: _,
                headers_json: _,
            } => {
                self.nsh_fetch_draft_provider_models(wire_api, base_url, models_url, api_key, cx);
            }
            ManagementCommand::SaveProviderForm(submit) => {
                self.nsh_save_provider_form(*submit, cx);
            }

            // ── Shared Provider Actions ──────────────────────────────────
            ManagementCommand::SetSharedProviderEnabled {
                profile_id,
                enabled,
            } => {
                if let Ok(parsed) = ModelProviderProfileId::parse(profile_id) {
                    self.set_shared_provider_enabled(parsed, enabled, cx);
                }
            }
            ManagementCommand::TestSharedProvider { profile_id } => {
                if let Ok(parsed) = ModelProviderProfileId::parse(profile_id) {
                    self.test_shared_provider(parsed, cx);
                }
            }
            ManagementCommand::FetchSharedProviderModels { profile_id } => {
                if let Ok(parsed) = ModelProviderProfileId::parse(profile_id) {
                    self.nsh_fetch_shared_provider_models(parsed, cx);
                }
            }
            ManagementCommand::CloseModelImportModal => {
                self.nsh.model_import_modal = None;
                self.nsh.model_import_catalog.clear();
                cx.notify();
            }
            ManagementCommand::ConfirmModelImportModal {
                profile_id,
                selected_model_ids,
            } => {
                if let Ok(parsed) = ModelProviderProfileId::parse(profile_id) {
                    self.nsh_confirm_model_import_modal(parsed, selected_model_ids, cx);
                }
            }
            ManagementCommand::DeleteSharedProvider { profile_id } => {
                if let Ok(parsed) = ModelProviderProfileId::parse(profile_id) {
                    self.delete_shared_provider(parsed, cx);
                }
            }
            ManagementCommand::BindSharedProviderAgent {
                profile_id,
                agent_id,
                bound,
            } => {
                self.nsh_bind_shared_provider_agent(profile_id, agent_id, bound, cx);
            }
            ManagementCommand::BindSharedProviderAllAgents { profile_id, bound } => {
                self.nsh_bind_shared_provider_all_agents(profile_id, bound, cx);
            }
            ManagementCommand::SetAgentDefaultSharedProvider {
                profile_id,
                agent_id,
            } => {
                if let Ok(parsed) = ModelProviderProfileId::parse(profile_id)
                    && let Some(legacy) = self
                        .provider_bindings
                        .iter()
                        .find(|binding| {
                            binding.agent_id.as_str() == agent_id
                                && binding.model_provider_profile_id.as_ref() == Some(&parsed)
                        })
                        .and_then(|binding| binding.legacy_provider_profile_id.clone())
                        .or_else(|| {
                            self.pending_provider_bindings
                                .get(&(parsed.as_str().to_string(), agent_id.clone()))
                                .cloned()
                        })
                {
                    self.set_agent_default_model_source(
                        agent_id,
                        AgentModelSourceRef::Provider(legacy),
                        cx,
                    );
                }
            }

            // ── Shared Provider Keys ─────────────────────────────────────
            ManagementCommand::AddProviderKey {
                profile_id,
                secret,
                display_name,
            } => {
                if let Ok(parsed) = ModelProviderProfileId::parse(profile_id) {
                    self.nsh_add_provider_key(parsed, secret, display_name, cx);
                }
            }
            ManagementCommand::AddProviderKeysBatch { profile_id, lines } => {
                if let Ok(parsed) = ModelProviderProfileId::parse(profile_id) {
                    self.nsh_add_provider_keys_batch(parsed, lines, cx);
                }
            }
            ManagementCommand::ReplaceProviderKey {
                profile_id,
                credential_id,
                secret,
            } => {
                if let (Ok(profile), Ok(credential)) = (
                    ModelProviderProfileId::parse(profile_id),
                    RequestId::parse(credential_id),
                ) {
                    self.nsh_replace_provider_key(profile, credential, secret, cx);
                }
            }
            ManagementCommand::RevealProviderKey {
                profile_id,
                credential_id,
                reveal,
            } => {
                if let (Ok(profile), Ok(credential)) = (
                    ModelProviderProfileId::parse(profile_id),
                    RequestId::parse(credential_id),
                ) {
                    let row_key = provider_key_row_key(&profile, &credential);
                    if !reveal {
                        self.revealed_provider_keys.remove(&row_key);
                        cx.notify();
                    } else if !self.revealed_provider_keys.contains_key(&row_key) {
                        self.toggle_provider_key_reveal(profile, credential, cx);
                    }
                }
            }
            ManagementCommand::TestProviderKey {
                profile_id,
                credential_id,
            } => {
                if let (Ok(profile), Ok(credential)) = (
                    ModelProviderProfileId::parse(profile_id),
                    RequestId::parse(credential_id),
                ) {
                    self.test_shared_provider_key(profile, credential, cx);
                }
            }
            ManagementCommand::SetProviderKeyEnabled {
                profile_id,
                credential_id,
                enabled,
            } => {
                if let (Ok(profile), Ok(credential)) = (
                    ModelProviderProfileId::parse(profile_id),
                    RequestId::parse(credential_id),
                ) {
                    self.set_gateway_key_enabled(profile, credential, enabled, cx);
                }
            }
            ManagementCommand::PreferProviderKey {
                profile_id,
                credential_id,
            } => {
                if let (Ok(profile), Ok(credential)) = (
                    ModelProviderProfileId::parse(profile_id),
                    RequestId::parse(credential_id),
                ) {
                    let currently_preferred =
                        self.gateway.settings.policy.preferred_keys.get(&profile)
                            == Some(&credential);
                    self.set_gateway_key_preferred(profile, credential, !currently_preferred, cx);
                }
            }
            ManagementCommand::RemoveProviderKey {
                profile_id,
                credential_id,
            } => {
                if let (Ok(profile), Ok(credential)) = (
                    ModelProviderProfileId::parse(profile_id),
                    RequestId::parse(credential_id),
                ) {
                    self.remove_gateway_key(profile, credential, cx);
                }
            }
            ManagementCommand::SaveProviderKeyLimits {
                profile_id: _,
                credential_id,
                max_concurrency,
                max_rpm,
            } => {
                if let Ok(credential) = RequestId::parse(credential_id) {
                    let limits = GatewayAccountLimits {
                        max_concurrency,
                        max_rpm,
                        ..GatewayAccountLimits::default()
                    };
                    self.update_gateway_settings(
                        move |request| {
                            if limits.is_configured() {
                                request.account_limits.insert(credential, limits);
                            } else {
                                request.account_limits.remove(&credential);
                            }
                        },
                        cx,
                    );
                }
            }
            ManagementCommand::SaveProviderKeyScopeProxy {
                profile_id,
                credential_id,
                scope_proxy_json,
            } => {
                if let (Ok(profile), Ok(credential)) = (
                    ModelProviderProfileId::parse(profile_id),
                    RequestId::parse(credential_id),
                ) {
                    self.nsh_save_provider_key_scope_proxy(
                        profile,
                        credential,
                        scope_proxy_json,
                        cx,
                    );
                }
            }
            ManagementCommand::TestProviderKeyProxy {
                profile_id,
                credential_id,
            } => {
                if let (Ok(profile), Ok(credential)) = (
                    ModelProviderProfileId::parse(profile_id),
                    RequestId::parse(credential_id),
                ) {
                    self.test_shared_provider_proxy(profile, credential, cx);
                }
            }

            // ── Shared Provider Models ───────────────────────────────────
            ManagementCommand::SetProviderModelEnabled {
                profile_id,
                model_id,
                enabled,
            } => {
                if let Ok(parsed) = ModelProviderProfileId::parse(profile_id) {
                    self.set_shared_provider_model_enabled(parsed, model_id, enabled, cx);
                }
            }
            ManagementCommand::SetAllProviderModelsEnabled {
                profile_id,
                enabled,
            } => {
                if let Ok(parsed) = ModelProviderProfileId::parse(profile_id) {
                    self.set_shared_provider_models_enabled(parsed, enabled, cx);
                }
            }
            ManagementCommand::SetProviderDefaultModel {
                profile_id,
                model_id,
            } => {
                if let Ok(parsed) = ModelProviderProfileId::parse(profile_id) {
                    self.set_shared_provider_default_model(parsed, model_id, cx);
                }
            }
            ManagementCommand::SaveProviderModelEdit(submit) => {
                self.nsh_save_provider_model_edit(submit, cx);
            }
            ManagementCommand::RequestProviderModelSuggestion {
                profile_id,
                model_id,
            } => {
                if let Ok(parsed) = ModelProviderProfileId::parse(profile_id) {
                    self.nsh_request_provider_model_capability_suggestion(parsed, model_id, cx);
                }
            }
            ManagementCommand::AdoptProviderModelSuggestion {
                profile_id,
                model_id,
                field_key,
            } => {
                if let Ok(parsed) = ModelProviderProfileId::parse(profile_id) {
                    self.nsh_adopt_provider_model_suggestion(parsed, model_id, field_key, cx);
                }
            }
            ManagementCommand::AddCustomProviderModel {
                profile_id,
                model_id,
            } => {
                if let Ok(parsed) = ModelProviderProfileId::parse(profile_id) {
                    self.nsh_add_custom_provider_model(parsed, model_id, cx);
                }
            }
            ManagementCommand::DeleteProviderModel {
                profile_id,
                model_id,
            } => {
                if let Ok(parsed) = ModelProviderProfileId::parse(profile_id) {
                    self.delete_shared_provider_model(parsed, model_id, window, cx);
                }
            }

            // ── Shared Provider Settings (Advanced) ──────────────────────
            ManagementCommand::PatchProviderBehaviour { profile_id, patch } => {
                if let Ok(parsed) = ModelProviderProfileId::parse(profile_id) {
                    self.nsh_patch_provider_behaviour(parsed, patch, cx);
                }
            }
            ManagementCommand::SaveProviderExtraBody { profile_id, rows } => {
                if let Ok(parsed) = ModelProviderProfileId::parse(profile_id) {
                    self.nsh_save_provider_extra_body(parsed, rows, cx);
                }
            }
            ManagementCommand::ProbeProviderEndpoints { profile_id } => {
                if let Ok(parsed) = ModelProviderProfileId::parse(profile_id)
                    && let Some(profile) = self.providers.iter().find(|p| p.id == parsed).cloned()
                {
                    self.probe_shared_provider_endpoints(&profile, cx);
                }
            }
            ManagementCommand::AdoptFastestProviderEndpoint { profile_id, url } => {
                if let Ok(parsed) = ModelProviderProfileId::parse(profile_id) {
                    self.nsh_adopt_fastest_provider_endpoint(parsed, url, cx);
                }
            }
            ManagementCommand::SaveProviderOverridesJson {
                profile_id,
                overrides_json,
            } => {
                if let Ok(parsed) = ModelProviderProfileId::parse(profile_id) {
                    self.nsh_save_provider_overrides_json(parsed, overrides_json, cx);
                }
            }

            // ── Route Groups ─────────────────────────────────────────────
            ManagementCommand::SetRouteGroupEnabled { route_id, enabled } => {
                if let Ok(parsed) = ModelRouteId::parse(route_id) {
                    self.nsh_set_route_group_enabled(parsed, enabled, cx);
                }
            }
            ManagementCommand::DuplicateRouteGroup { route_id } => {
                if let Ok(parsed) = ModelRouteId::parse(route_id) {
                    self.clone_route_group(parsed, cx);
                }
            }
            ManagementCommand::DeleteRouteGroup { route_id } => {
                if let Ok(parsed) = ModelRouteId::parse(route_id) {
                    self.nsh_delete_route_group_direct(parsed, cx);
                }
            }
            ManagementCommand::SaveRouteGroupForm(submit) => {
                self.nsh_save_route_group_form(submit, cx);
            }
            ManagementCommand::BindRouteGroupAgent {
                route_id,
                agent_id,
                bound,
            } => {
                if let (Ok(parsed_route), Ok(parsed_agent)) =
                    (ModelRouteId::parse(route_id), AgentId::parse(agent_id))
                {
                    if bound {
                        self.bind_route_group(parsed_agent, parsed_route, cx);
                    } else {
                        self.try_unbind_model_source(
                            parsed_agent,
                            UnbindModelSource::Route(parsed_route),
                            cx,
                        );
                    }
                }
            }
            ManagementCommand::BindRouteGroupAllAgents { route_id, bound } => {
                if let Ok(parsed_route) = ModelRouteId::parse(route_id) {
                    self.nsh_bind_route_group_all_agents(parsed_route, bound, cx);
                }
            }
            ManagementCommand::SetAgentDefaultRouteGroupSource { route_id, agent_id } => {
                if let Ok(parsed_route) = ModelRouteId::parse(route_id) {
                    self.set_agent_default_model_source(
                        agent_id,
                        AgentModelSourceRef::RouteGroup(parsed_route),
                        cx,
                    );
                }
            }
            ManagementCommand::CreateRecommendedRouteGroup { key } => {
                if let Some(suggestion) = self
                    .recommended_route_groups()
                    .into_iter()
                    .find(|s| s.model_id == key)
                {
                    self.create_recommended_route_group(suggestion, cx);
                }
            }
            ManagementCommand::DismissRecommendedRouteGroups => {
                self.route_group_recommendations_dismissed = true;
                self.route_group_recommendations_open = false;
                cx.emit(ManagementEvent::RouteGroupRecommendationsDismissed);
                cx.notify();
            }

            // ── Gateway ──────────────────────────────────────────────────
            ManagementCommand::SetGatewayEnabled { enabled } => {
                self.set_gateway_enabled(enabled, cx);
            }
            ManagementCommand::RenameGateway { display_name } => {
                match parse_gateway_display_name(&display_name) {
                    Ok(name) => {
                        self.gateway_name_error = None;
                        self.gateway_name_editing = false;
                        self.update_gateway_settings(
                            move |request| request.display_name = name,
                            cx,
                        );
                    }
                    Err(message) => {
                        self.error = Some(message.to_string());
                        cx.notify();
                    }
                }
            }
            ManagementCommand::SelectGatewayRequestDay { day_key } => {
                let range = if day_key == "live" {
                    GatewayRequestRange::Live
                } else if let Ok(date) = chrono::NaiveDate::parse_from_str(&day_key, "%Y-%m-%d") {
                    GatewayRequestRange::Day(date)
                } else {
                    GatewayRequestRange::Live
                };
                self.set_gateway_request_range(range, cx);
            }
            ManagementCommand::LoadOlderGatewayRequests => {
                self.load_gateway_request_page(true, cx);
            }
            ManagementCommand::ClearGatewayRequests => {
                self.clear_gateway_requests(window, cx);
            }
            ManagementCommand::PinGatewayRequest { request_id } => {
                self.gateway_route_pinned = request_id.and_then(|id| RequestId::parse(id).ok());
                cx.notify();
            }
            ManagementCommand::ReplayGatewayRequest { request_id } => {
                if let Ok(parsed) = RequestId::parse(request_id) {
                    self.gateway_route_pinned = Some(parsed);
                    self.nsh.bump_gateway_replay();
                    cx.notify();
                }
            }
            ManagementCommand::RetryGatewayKey {
                profile_id,
                credential_id,
            } => {
                if let (Ok(profile), Ok(credential)) = (
                    ModelProviderProfileId::parse(profile_id),
                    RequestId::parse(credential_id),
                ) {
                    self.set_gateway_key_enabled(profile, credential, true, cx);
                }
            }
            ManagementCommand::SaveGatewayTokenLimit { amount, window } => {
                match parse_gateway_token_limit(&amount, window) {
                    Ok(limit) => {
                        self.gateway_token_limit_error = None;
                        self.update_gateway_settings(
                            move |request| request.token_limit = Some(limit),
                            cx,
                        );
                    }
                    Err(message) => {
                        self.error = Some(message.to_string());
                        cx.notify();
                    }
                }
            }
            ManagementCommand::ClearGatewayTokenLimit => {
                self.clear_gateway_token_limit(cx);
            }
            ManagementCommand::SetGatewayProtocolTranslation { protocol, enabled } => {
                let direction = match protocol.as_str() {
                    "openai-chat" => Some(GatewayTranslation::ChatCompletions),
                    "openai-responses" => Some(GatewayTranslation::Responses),
                    "anthropic-messages" => Some(GatewayTranslation::AnthropicMessages),
                    "google-gemini" | "gemini" => Some(GatewayTranslation::Gemini),
                    _ => None,
                };
                if let Some(direction) = direction {
                    self.set_gateway_translation(direction, enabled, cx);
                }
            }
            ManagementCommand::SetGatewayUserAgentMode { mode } => {
                self.set_gateway_user_agent_mode(mode, cx);
            }
            ManagementCommand::SaveGatewaySettings(submit) => {
                self.nsh_save_gateway_settings(submit, cx);
            }

            other => return Some(other),
        }
        None
    }

    // ── Batch Operations (Route Groups ALWAYS deleted before Providers) ──────

    fn nsh_batch_set_workspace_enabled(
        &mut self,
        provider_ids: Vec<String>,
        route_ids: Vec<String>,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let provider_set: BTreeSet<String> = provider_ids.into_iter().collect();
        let route_set: BTreeSet<String> = route_ids.into_iter().collect();
        let providers: Vec<ModelProviderProfile> = self
            .providers
            .iter()
            .filter(|p| provider_set.contains(p.id.as_str()))
            .cloned()
            .collect();
        let routes: Vec<ModelRoute> = self
            .model_routes
            .iter()
            .filter(|r| route_set.contains(r.id.as_str()))
            .cloned()
            .collect();
        let total = providers.len() + routes.len();
        if total == 0 {
            return;
        }
        let active_locale = locale::current_locale();
        self.error = None;
        self.mutation = Some(ManagementMutation::Gateway);
        cx.notify();
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                let mut changed = 0usize;
                let mut failures = Vec::new();
                for mut profile in providers {
                    profile.status = if enabled {
                        ModelProviderProfileStatus::Enabled
                    } else {
                        ModelProviderProfileStatus::Disabled
                    };
                    let expected_revision = profile.revision;
                    match backend
                        .management()
                        .update_model_provider_profile(MutationRequest::new(
                            ModelProviderProfileUpdateRequest {
                                profile,
                                expected_revision,
                            },
                        ))
                        .await
                    {
                        Ok(_) => changed += 1,
                        Err(err) => failures.push((err.code, err.message)),
                    }
                }
                for mut route in routes {
                    route.status = if enabled {
                        RouteStatus::Enabled
                    } else {
                        RouteStatus::Disabled
                    };
                    let expected_revision = route.revision;
                    match backend
                        .management()
                        .update_model_route(MutationRequest::new(ModelRouteUpdateRequest {
                            route,
                            expected_revision,
                        }))
                        .await
                    {
                        Ok(_) => changed += 1,
                        Err(err) => failures.push((err.code, err.message)),
                    }
                }
                Ok::<_, vibex_backend::BackendError>((changed, failures))
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                if let Ok((changed, failures)) = outcome {
                    match failures.first() {
                        Some((code, message)) => {
                            this.error = Some(match active_locale {
                                ResolvedLocale::ZhCn => {
                                    format!("{code}：{message}（已修改 {changed}/{total} 条）")
                                }
                                ResolvedLocale::ZhTw => {
                                    format!("{code}：{message}（已修改 {changed}/{total} 筆）")
                                }
                                _ => format!("{code}: {message} ({changed} of {total} changed)"),
                            });
                        }
                        None => {
                            this.notice = Some(match active_locale {
                                ResolvedLocale::ZhCn => format!("已更新 {changed} 条记录"),
                                ResolvedLocale::ZhTw => format!("已更新 {changed} 筆記錄"),
                                _ => format!("Updated {changed} record(s)"),
                            });
                        }
                    }
                }
                cx.notify();
                this.refresh(cx);
            });
        }));
    }

    fn nsh_batch_delete_workspace_records(
        &mut self,
        provider_ids: Vec<String>,
        route_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let provider_set: BTreeSet<String> = provider_ids.into_iter().collect();
        let route_set: BTreeSet<String> = route_ids.into_iter().collect();
        let providers: Vec<ModelProviderProfile> = self
            .providers
            .iter()
            .filter(|p| provider_set.contains(p.id.as_str()))
            .cloned()
            .collect();
        let routes: Vec<ModelRoute> = self
            .model_routes
            .iter()
            .filter(|r| route_set.contains(r.id.as_str()))
            .cloned()
            .collect();
        let total = providers.len() + routes.len();
        if total == 0 {
            return;
        }
        let active_locale = locale::current_locale();
        self.error = None;
        self.mutation = Some(ManagementMutation::Gateway);
        cx.notify();
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                let mut changed = 0usize;
                let mut failures = Vec::new();
                // Domain invariant: delete Route Groups BEFORE Shared Providers
                // so Provider deletions never hit dangling route references.
                for route in routes {
                    match backend
                        .management()
                        .delete_model_route(MutationRequest::new(ModelRouteDeleteRequest {
                            model_route_id: route.id,
                        }))
                        .await
                    {
                        Ok(_) => changed += 1,
                        Err(err) => failures.push((err.code, err.message)),
                    }
                }
                for profile in providers {
                    match backend
                        .management()
                        .delete_model_provider_profile(MutationRequest::new(profile.id))
                        .await
                    {
                        Ok(()) => changed += 1,
                        Err(err) => failures.push((err.code, err.message)),
                    }
                }
                Ok::<_, vibex_backend::BackendError>((changed, failures))
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                this.workspace_selected_providers.clear();
                this.workspace_selected_routes.clear();
                if let Ok((changed, failures)) = outcome {
                    match failures.first() {
                        Some((code, message)) => {
                            this.error = Some(match active_locale {
                                ResolvedLocale::ZhCn => {
                                    format!("{code}：{message}（已删除 {changed}/{total} 条）")
                                }
                                ResolvedLocale::ZhTw => {
                                    format!("{code}：{message}（已刪除 {changed}/{total} 筆）")
                                }
                                _ => format!("{code}: {message} ({changed} of {total} deleted)"),
                            });
                        }
                        None => {
                            this.notice = Some(match active_locale {
                                ResolvedLocale::ZhCn => format!("已删除 {changed} 条记录"),
                                ResolvedLocale::ZhTw => format!("已刪除 {changed} 筆記錄"),
                                _ => format!("Deleted {changed} record(s)"),
                            });
                        }
                    }
                }
                cx.notify();
                this.refresh(cx);
            });
        }));
    }

    // ── Draft Fetch Models & Save Provider Form ──────────────────────────────

    fn nsh_fetch_draft_provider_models(
        &mut self,
        wire_api: ProviderModelWireApi,
        base_url: String,
        models_url: Option<String>,
        api_key: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let base_url = {
            let primary = base_url.trim();
            if primary.is_empty() {
                models_url.as_deref().unwrap_or_default().trim().to_string()
            } else {
                primary.to_string()
            }
        };
        if base_url.is_empty() {
            return;
        }
        let Some(agent_id) = self
            .workspace_configurable_agents()
            .into_iter()
            .find_map(|(id, _)| AgentId::parse(id).ok())
        else {
            return;
        };
        let mut provider_options = with_provider_option(
            ProviderOptions::empty(),
            "wireApi",
            Some(wire_api.wire_protocol_id().to_string()),
        );
        provider_options = with_provider_option(
            provider_options,
            &wire_api.protocol_base_url_option_key(),
            Some(base_url.clone()),
        );
        self.nsh.create_fetching_models = true;
        self.nsh.create_fetch_generation = self.nsh.create_fetch_generation.wrapping_add(1);
        let generation = self.nsh.create_fetch_generation;
        cx.notify();

        let entity = cx.weak_entity();
        cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .fetch_agent_model_provider_draft_models(
                        vibex_core::AgentModelProviderDraftFetchModelsRequest {
                            agent_id,
                            base_url,
                            api_key: api_key.unwrap_or_default(),
                            configured_models: Vec::new(),
                            provider_options: Some(provider_options),
                        },
                    )
                    .await
                    .map(|response| {
                        response
                            .models
                            .into_iter()
                            .map(|m| m.id)
                            .collect::<Vec<_>>()
                    })
            })
            .await;
            let _ = entity.update(cx, |this, cx| {
                if this.nsh.create_fetch_generation != generation {
                    return;
                }
                this.nsh.create_fetching_models = false;
                match outcome {
                    Ok(models) => {
                        this.nsh.create_fetched_models = models;
                    }
                    Err(err) => {
                        this.error = Some(format!("{}: {}", err.code, err.message));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn nsh_save_provider_form(&mut self, submit: ProviderFormSubmit, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            self.error = Some(
                management_error_text(
                    "Management runtime is not connected",
                    "配置中心运行时未连接",
                    "配置中心執行階段未連線",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let name = submit.display_name.trim().to_string();
        if name.is_empty() {
            self.error = Some(
                management_error_text(
                    "Provider name is required",
                    "请填写供应商名称",
                    "請填寫供應商名稱",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }

        // Parse proxy policy & validate scheme.
        let proxy_trimmed = submit.proxy_url.trim().to_string();
        if !submit.direct_connect
            && let Err(msg) = validate_proxy_url(&proxy_trimmed)
        {
            self.error = Some(msg.to_string());
            cx.notify();
            return;
        }
        let proxy_policy = if submit.direct_connect {
            ModelProviderProxyPolicy::Disabled
        } else if proxy_trimmed.is_empty() {
            ModelProviderProxyPolicy::InheritSystem
        } else {
            ModelProviderProxyPolicy::Endpoint(proxy_trimmed)
        };

        // Parse headers JSON.
        let mut headers = match parse_nsh_headers_json(&submit.headers_json) {
            Ok(parsed) => parsed,
            Err(err) => {
                self.error = Some(err);
                cx.notify();
                return;
            }
        };

        // Build endpoints (API primary + per-protocol + models + login).
        let mut endpoints = Vec::new();
        let base_url = submit.base_url.trim().to_string();
        if !base_url.is_empty() {
            endpoints.push(ModelProviderEndpoint {
                id: "api".to_string(),
                kind: ModelProviderEndpointKind::Api,
                url: base_url,
                wire_protocol_id: Some(submit.wire_api.wire_protocol_id().to_string()),
            });
        }
        for (wire, url) in &submit.protocol_urls {
            let trimmed = url.trim();
            if trimmed.is_empty() {
                continue;
            }
            let wire_id = wire.wire_protocol_id().to_string();
            if !endpoints.iter().any(|e| {
                e.kind == ModelProviderEndpointKind::Api
                    && e.wire_protocol_id.as_deref() == Some(wire_id.as_str())
                    && e.url == trimmed
            }) {
                endpoints.push(ModelProviderEndpoint {
                    id: format!("api-{wire_id}"),
                    kind: ModelProviderEndpointKind::Api,
                    url: trimmed.to_string(),
                    wire_protocol_id: Some(wire_id),
                });
            }
        }
        if endpoints.is_empty() {
            self.error = Some(
                management_error_text(
                    "Enter at least one address for this Provider",
                    "请至少填写一个供应商地址",
                    "請至少填寫一個供應商位址",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        if !submit.models_url.trim().is_empty() {
            endpoints.push(ModelProviderEndpoint {
                id: "models".to_string(),
                kind: ModelProviderEndpointKind::ModelCatalog,
                url: submit.models_url.trim().to_string(),
                wire_protocol_id: None,
            });
        }
        if !submit.login_url.trim().is_empty() {
            endpoints.push(ModelProviderEndpoint {
                id: "auth".to_string(),
                kind: ModelProviderEndpointKind::Auth,
                url: submit.login_url.trim().to_string(),
                wire_protocol_id: None,
            });
        }

        let note = non_empty_trimmed(&submit.note);
        let website_url = non_empty_trimmed(&submit.website);
        let catalog_id = non_empty_trimmed(&submit.catalog_id);
        let icon = non_empty_trimmed(&submit.icon);
        let submitted_category = non_empty_trimmed(&submit.category);

        if let Some(editing_id) = submit.profile_id {
            let Ok(parsed_id) = ModelProviderProfileId::parse(editing_id) else {
                return;
            };
            let Some(mut profile) = self.providers.iter().find(|p| p.id == parsed_id).cloned()
            else {
                return;
            };
            // Preserve secret-reference headers that are not shown in JSON text.
            headers.extend(
                profile
                    .headers
                    .iter()
                    .filter(|h| matches!(h.value, ModelProviderHeaderValue::SecretReference(_)))
                    .cloned(),
            );
            profile.display_name = name;
            profile.endpoints = endpoints;
            profile.headers = headers;
            profile.proxy_policy = proxy_policy;
            profile.metadata.note = note;
            profile.metadata.website_url = website_url;
            profile.metadata.catalog_id = catalog_id;
            profile.metadata.icon = icon;
            profile.metadata.category = submitted_category;
            profile.metadata.only_through_route_groups = submit.route_groups_only;
            // Re-enforce TLS lock if catalog_id became catalogued non-local.
            if provider_tls_override_locked(
                profile.metadata.catalog_id.as_deref(),
                profile.metadata.category.as_deref(),
            ) {
                profile.metadata.tls_accept_invalid = false;
            }
            self.update_shared_provider(
                profile,
                management_locale_text("Provider updated", "供应商已更新", "供應商已更新"),
                cx,
            );
            return;
        }

        // Create new Shared Provider.
        let model_ids: Vec<String> = submit
            .create_models
            .into_iter()
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty())
            .collect();
        let default_model = submit.create_default_model.trim().to_string();
        if !default_model.is_empty() && !model_ids.iter().any(|id| id == &default_model) {
            self.error = Some(
                management_locale_text(
                    "The default model must be one of this Provider's models",
                    "默认模型必须是该供应商的模型之一",
                    "預設模型必須是該供應商的模型之一",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let configured_models: Vec<ModelProviderCatalogEntry> = model_ids
            .iter()
            .map(|id| ModelProviderCatalogEntry {
                id: id.clone(),
                display_name: None,
                enabled: true,
                metadata: vec![ProviderBindingMetadata {
                    key: "wireApi".to_string(),
                    value: submit.wire_api.wire_protocol_id().to_string(),
                }],
                capabilities: Default::default(),
            })
            .collect();

        let preset = submit
            .preset_id
            .as_deref()
            .and_then(|id| self.provider_preset_by_id(id));
        let template_source = preset
            .as_ref()
            .filter(|p| p.is_user_defined())
            .and_then(|p| p.source_provider_id.clone());
        let vendor_hint = preset
            .as_ref()
            .filter(|p| !p.is_user_defined())
            .map(|p| p.id.clone());
        let category = submitted_category
            .or_else(|| preset.as_ref().map(|p| self.provider_preset_record_kind(p)));

        let metadata = ModelProviderMetadata {
            note,
            website_url,
            catalog_id,
            icon,
            category,
            only_through_route_groups: submit.route_groups_only,
            preset_source_provider_id: template_source,
            ..Default::default()
        };

        let request = ModelProviderProfileCreateRequest {
            display_name: name,
            vendor_hint,
            endpoints,
            proxy_policy,
            credentials: Vec::new(),
            configured_models,
            default_model_id: (!default_model.is_empty()).then_some(default_model),
            headers,
            metadata,
            status: ModelProviderProfileStatus::Enabled,
        };
        let api_key = submit.api_key.trim().to_string();
        let active_locale = locale::current_locale();
        self.error = None;
        self.mutation = Some(ManagementMutation::ProfileCreate);
        cx.notify();

        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let create_backend = backend.clone();
            let created = management_off_thread(cx, async move {
                create_backend
                    .management()
                    .create_model_provider_profile(MutationRequest::new(request))
                    .await
            })
            .await;
            let outcome = match created {
                Ok(profile) if !api_key.is_empty() => {
                    let key_backend = backend.clone();
                    management_off_thread(cx, async move {
                        key_backend
                            .management()
                            .add_model_provider_credential(MutationRequest::new(
                                vibex_core::AddModelProviderCredentialRequest {
                                    model_provider_profile_id: profile.id.clone(),
                                    display_name: None,
                                    value: api_key,
                                },
                            ))
                            .await
                            .map(|_| profile)
                    })
                    .await
                }
                other => other,
            };
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(profile) => {
                        let display_name = profile.display_name.clone();
                        let profile_id = profile.id.as_str().to_string();
                        this.apply_shared_provider_success(profile);
                        this.selected_global_provider_id = Some(profile_id);
                        this.selected_global_route_id = None;
                        this.providers_sidebar_tab = ProviderSidebarTab::Providers;
                        this.provider_create_page_open = false;
                        this.nsh.create_preset_id = None;
                        this.nsh.create_fetched_models.clear();
                        this.notice = Some(format!(
                            "{} · {}",
                            management_locale_text_for(
                                active_locale,
                                "Provider created",
                                "供应商已创建",
                                "供應商已建立",
                            ),
                            display_name
                        ));
                        cx.notify();
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                }
            });
        }));
    }

    // ── Shared Provider Fetch-and-Choose Models Modal ────────────────────────

    fn nsh_fetch_shared_provider_models(
        &mut self,
        profile_id: ModelProviderProfileId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        self.mutation = Some(ManagementMutation::ProviderProbe(format!(
            "shared-models:{}",
            profile_id.as_str()
        )));
        self.error = None;
        cx.notify();
        let this = cx.entity();
        let requested = profile_id.clone();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .fetch_model_provider_profile_models(ModelProviderFetchModelsRequest {
                        model_provider_profile_id: profile_id,
                    })
                    .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(response) => {
                        let Some(profile) =
                            this.providers.iter().find(|p| p.id == requested).cloned()
                        else {
                            cx.notify();
                            return;
                        };
                        let auto_include = profile.metadata.auto_refresh_models;
                        let mut preselected = BTreeSet::new();
                        let mut candidates = Vec::new();
                        let mut catalog_map = BTreeMap::new();
                        for model in response.models {
                            let existing = profile
                                .configured_models
                                .iter()
                                .any(|configured| configured.id == model.id);
                            if existing || auto_include {
                                preselected.insert(model.id.clone());
                            }
                            let wire_api = model
                                .metadata
                                .iter()
                                .find(|m| m.key == "wireApi" || m.key == "wire_protocol_id")
                                .and_then(|m| {
                                    ProviderModelWireApi::from_wire_protocol_id(&m.value)
                                });
                            candidates.push(ProviderModelImportCandidate {
                                id: model.id.clone(),
                                display_name: model.display_name.clone(),
                                wire_api,
                                already_configured: existing,
                                reasoning: model.capabilities.reasoning.unwrap_or(false),
                                vision: model.capabilities.image_input.unwrap_or(false),
                                context_tokens: model.capabilities.context_tokens.map(u64::from),
                            });
                            catalog_map.insert(model.id.clone(), model);
                        }
                        candidates.sort_by(|a, b| {
                            let la = a.display_name.as_deref().unwrap_or(&a.id).to_lowercase();
                            let lb = b.display_name.as_deref().unwrap_or(&b.id).to_lowercase();
                            la.cmp(&lb).then_with(|| a.id.cmp(&b.id))
                        });
                        this.nsh.model_import_nonce = this.nsh.model_import_nonce.wrapping_add(1);
                        this.nsh.model_import_catalog = catalog_map;
                        this.nsh.model_import_modal = Some(ProviderModelImportModalView {
                            nonce: this.nsh.model_import_nonce,
                            profile_id: profile.id.as_str().to_string(),
                            provider_name: profile.display_name.clone(),
                            candidates,
                            preselected_ids: preselected,
                        });
                    }
                    Err(error) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn nsh_confirm_model_import_modal(
        &mut self,
        profile_id: ModelProviderProfileId,
        selected_model_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(mut profile) = self.providers.iter().find(|p| p.id == profile_id).cloned() else {
            self.nsh.model_import_modal = None;
            cx.notify();
            return;
        };
        let existing_ids: BTreeSet<String> = profile
            .configured_models
            .iter()
            .map(|m| m.id.clone())
            .collect();
        let mut added = 0usize;
        for id in selected_model_ids {
            if existing_ids.contains(&id) {
                continue;
            }
            if let Some(entry) = self.nsh.model_import_catalog.get(&id).cloned() {
                let mut entry = entry;
                entry.enabled = true;
                profile.configured_models.push(entry);
            } else {
                profile.configured_models.push(ModelProviderCatalogEntry {
                    id,
                    display_name: None,
                    enabled: true,
                    metadata: Vec::new(),
                    capabilities: Default::default(),
                });
            }
            added += 1;
        }
        repair_shared_default_model(&mut profile);
        self.nsh.model_import_modal = None;
        self.nsh.model_import_catalog.clear();
        if added == 0 {
            cx.notify();
            return;
        }
        self.update_shared_provider(
            profile,
            management_locale_text("Models imported", "模型已导入", "模型已匯入"),
            cx,
        );
    }

    // ── Agent Bindings ───────────────────────────────────────────────────────

    fn nsh_bind_shared_provider_agent(
        &mut self,
        profile_id: String,
        agent_id: String,
        bound: bool,
        cx: &mut Context<Self>,
    ) {
        let Ok(parsed_provider) = ModelProviderProfileId::parse(profile_id.clone()) else {
            return;
        };
        let Ok(parsed_agent) = AgentId::parse(agent_id.clone()) else {
            return;
        };
        let Some(profile) = self
            .providers
            .iter()
            .find(|p| p.id == parsed_provider)
            .cloned()
        else {
            return;
        };
        let Some(legacy_id) = profile.legacy_provider_profile_id.clone() else {
            return;
        };
        if bound {
            self.bind_provider_to_agent(parsed_agent, legacy_id, Some(parsed_provider), cx);
        } else {
            // Find the agent-specific legacy binding if present, falling back to profile legacy id.
            let target_legacy = self
                .provider_bindings
                .iter()
                .find(|b| {
                    b.model_provider_profile_id.as_ref() == Some(&parsed_provider)
                        && b.agent_id == parsed_agent
                })
                .and_then(|b| b.legacy_provider_profile_id.clone())
                .unwrap_or(legacy_id);
            self.try_unbind_model_source(
                parsed_agent,
                UnbindModelSource::Provider(target_legacy),
                cx,
            );
        }
    }

    pub(super) fn try_unbind_model_source(
        &mut self,
        agent_id: AgentId,
        source: UnbindModelSource,
        cx: &mut Context<Self>,
    ) {
        if self.count_agent_model_sources(agent_id.as_str()) <= 1 {
            self.error = Some(
                management_error_text(
                    "This is the Agent's only model source. Bind another source before removing it.",
                    "这是该 Agent 唯一的模型来源，请先绑定其他来源再解除。",
                    "這是該 Agent 唯一的模型來源，請先綁定其他來源再解除。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        self.unbind_model_source(agent_id, source, cx);
    }

    fn nsh_bind_shared_provider_all_agents(
        &mut self,
        profile_id: String,
        bound: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let Ok(parsed_provider) = ModelProviderProfileId::parse(profile_id) else {
            return;
        };
        let Some(profile) = self
            .providers
            .iter()
            .find(|p| p.id == parsed_provider)
            .cloned()
        else {
            return;
        };
        let Some(legacy_id) = profile.legacy_provider_profile_id.clone() else {
            return;
        };
        let agents: Vec<AgentId> = self
            .workspace_configurable_agents()
            .into_iter()
            .filter_map(|(id, _)| AgentId::parse(id).ok())
            .collect();
        let existing_bindings: BTreeMap<String, vibex_core::ProviderProfileId> = self
            .provider_bindings
            .iter()
            .filter(|b| b.model_provider_profile_id.as_ref() == Some(&parsed_provider))
            .filter_map(|b| {
                b.legacy_provider_profile_id
                    .clone()
                    .map(|lid| (b.agent_id.as_str().to_string(), lid))
            })
            .collect();
        let default_exists: BTreeSet<String> = agents
            .iter()
            .filter(|a| self.resolved_agent_default_source(a.as_str()).is_some())
            .map(|a| a.as_str().to_string())
            .collect();
        let sole_source_agents: BTreeSet<String> = if !bound {
            agents
                .iter()
                .filter(|a| {
                    existing_bindings.contains_key(a.as_str())
                        && self.count_agent_model_sources(a.as_str()) <= 1
                })
                .map(|a| a.as_str().to_string())
                .collect()
        } else {
            BTreeSet::new()
        };
        let kept_sole_count = sole_source_agents.len();

        self.mutation = Some(ManagementMutation::Gateway);
        self.error = None;
        cx.notify();
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                for agent_id in agents {
                    let already = existing_bindings.get(agent_id.as_str()).cloned();
                    if bound && already.is_none() {
                        let make_default = !default_exists.contains(agent_id.as_str());
                        let _ = backend
                            .management()
                            .bind_agent_model_provider(MutationRequest::new(
                                AgentModelProviderBindRequest {
                                    provider_profile_id: legacy_id.clone(),
                                    model_provider_profile_id: Some(parsed_provider.clone()),
                                    agent_id,
                                    make_default,
                                },
                            ))
                            .await;
                    } else if !bound
                        && !sole_source_agents.contains(agent_id.as_str())
                        && let Some(bound_legacy) = already
                    {
                        let _ = backend
                            .management()
                            .delete_agent_model_provider_profile(MutationRequest::new(
                                AgentModelProviderProfileDeleteRequest {
                                    agent_id,
                                    provider_profile_id: bound_legacy,
                                },
                            ))
                            .await;
                    }
                }
                Ok::<_, vibex_backend::BackendError>(())
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                if let Err(err) = outcome {
                    this.error = Some(format!("{}: {}", err.code, err.message));
                } else if kept_sole_count > 0 {
                    this.notice = Some(match locale::current_locale() {
                        ResolvedLocale::ZhCn => {
                            format!("已保留 {kept_sole_count} 个仅剩此唯一来源的 Agent 绑定")
                        }
                        ResolvedLocale::ZhTw => {
                            format!("已保留 {kept_sole_count} 個僅剩此唯一來源的 Agent 綁定")
                        }
                        _ => format!(
                            "Kept {kept_sole_count} Agent(s) where this is the only model source"
                        ),
                    });
                }
                cx.notify();
                this.refresh(cx);
            });
        }));
    }

    fn nsh_bind_route_group_all_agents(
        &mut self,
        route_id: ModelRouteId,
        bound: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let agents: Vec<AgentId> = self
            .workspace_configurable_agents()
            .into_iter()
            .filter_map(|(id, _)| AgentId::parse(id).ok())
            .collect();
        let currently_bound: BTreeSet<String> = self
            .agent_model_route_bindings
            .iter()
            .filter(|b| b.model_route_id == route_id && b.deleted_at_ms.is_none())
            .map(|b| b.agent_id.as_str().to_string())
            .collect();
        let default_exists: BTreeSet<String> = agents
            .iter()
            .filter(|a| self.resolved_agent_default_source(a.as_str()).is_some())
            .map(|a| a.as_str().to_string())
            .collect();
        let sole_source_agents: BTreeSet<String> = if !bound {
            agents
                .iter()
                .filter(|a| {
                    currently_bound.contains(a.as_str())
                        && self.count_agent_model_sources(a.as_str()) <= 1
                })
                .map(|a| a.as_str().to_string())
                .collect()
        } else {
            BTreeSet::new()
        };
        let kept_sole_count = sole_source_agents.len();

        self.mutation = Some(ManagementMutation::Gateway);
        self.error = None;
        cx.notify();
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                for agent_id in agents {
                    let is_bound = currently_bound.contains(agent_id.as_str());
                    if bound && !is_bound {
                        let make_default = !default_exists.contains(agent_id.as_str());
                        let _ = backend
                            .management()
                            .bind_agent_model_route(MutationRequest::new(
                                AgentModelRouteBindRequest {
                                    agent_id,
                                    model_route_id: route_id.clone(),
                                    make_default,
                                },
                            ))
                            .await;
                    } else if !bound && is_bound && !sole_source_agents.contains(agent_id.as_str())
                    {
                        let _ = backend
                            .management()
                            .unbind_agent_model_route(MutationRequest::new(
                                AgentModelRouteUnbindRequest {
                                    agent_id,
                                    model_route_id: route_id.clone(),
                                },
                            ))
                            .await;
                    }
                }
                Ok::<_, vibex_backend::BackendError>(())
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                if let Err(err) = outcome {
                    this.error = Some(format!("{}: {}", err.code, err.message));
                } else if kept_sole_count > 0 {
                    this.notice = Some(match locale::current_locale() {
                        ResolvedLocale::ZhCn => {
                            format!("已保留 {kept_sole_count} 个仅剩此唯一来源的 Agent 绑定")
                        }
                        ResolvedLocale::ZhTw => {
                            format!("已保留 {kept_sole_count} 個僅剩此唯一來源的 Agent 綁定")
                        }
                        _ => format!(
                            "Kept {kept_sole_count} Agent(s) where this is the only model source"
                        ),
                    });
                }
                cx.notify();
                this.refresh(cx);
            });
        }));
    }

    // ── Keys ─────────────────────────────────────────────────────────────────

    fn nsh_add_provider_key(
        &mut self,
        profile: ModelProviderProfileId,
        secret: String,
        display_name: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let value = secret.trim().to_string();
        if value.is_empty() || self.mutation.is_some() {
            return;
        }
        let display_name = display_name.and_then(|s| non_empty_trimmed(&s));
        self.mutation = Some(ManagementMutation::Gateway);
        self.error = None;
        cx.notify();
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .add_model_provider_credential(MutationRequest::new(
                        vibex_core::AddModelProviderCredentialRequest {
                            model_provider_profile_id: profile,
                            display_name,
                            value,
                        },
                    ))
                    .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(_) => {
                        this.notice = Some(
                            management_locale_text("Key added", "Key 已添加", "Key 已新增")
                                .to_string(),
                        );
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn nsh_add_provider_keys_batch(
        &mut self,
        profile: ModelProviderProfileId,
        lines: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let values: Vec<String> = lines
            .into_iter()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        if values.is_empty() || self.mutation.is_some() {
            return;
        }
        self.mutation = Some(ManagementMutation::Gateway);
        self.error = None;
        cx.notify();
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let mut added = 0usize;
            let mut failure = None;
            for value in values {
                let backend = backend.clone();
                let profile = profile.clone();
                let outcome = management_off_thread(cx, async move {
                    backend
                        .management()
                        .add_model_provider_credential(MutationRequest::new(
                            vibex_core::AddModelProviderCredentialRequest {
                                model_provider_profile_id: profile,
                                display_name: None,
                                value,
                            },
                        ))
                        .await
                })
                .await;
                match outcome {
                    Ok(_) => added += 1,
                    Err(err) => {
                        failure = Some(err);
                        break;
                    }
                }
            }
            this.update(cx, |this, cx| {
                this.mutation = None;
                if let Some(error) = failure {
                    this.error = Some(format!("{}: {}", error.code, error.message));
                } else {
                    this.notice = Some(format!(
                        "{added} {}",
                        management_locale_text("keys added", "个 Key 已添加", "個 Key 已新增")
                    ));
                }
                cx.notify();
                if added > 0 {
                    this.refresh(cx);
                }
            });
        }));
    }

    fn nsh_replace_provider_key(
        &mut self,
        profile: ModelProviderProfileId,
        credential: RequestId,
        secret: String,
        cx: &mut Context<Self>,
    ) {
        let value = secret.trim().to_string();
        if value.is_empty() || self.mutation.is_some() {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.mutation = Some(ManagementMutation::Gateway);
        self.error = None;
        cx.notify();
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .mutate_provider_credential_secret(MutationRequest::new(
                        vibex_core::ProviderCredentialSecretMutationRequest {
                            model_provider_profile_id: profile,
                            credential_id: credential,
                            touched: true,
                            clear: false,
                            value: Some(value),
                        },
                    ))
                    .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(_) => {
                        this.notice = Some(
                            management_locale_text("Key replaced", "Key 已替换", "Key 已取代")
                                .to_string(),
                        );
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn nsh_save_provider_key_scope_proxy(
        &mut self,
        profile_id: ModelProviderProfileId,
        credential_id: RequestId,
        raw: String,
        cx: &mut Context<Self>,
    ) {
        let value = match serde_json::from_str::<serde_json::Value>(&raw) {
            Ok(v) => v,
            Err(error) => {
                self.error = Some(format!(
                    "{}: {error}",
                    management_locale_text(
                        "Key policy JSON is invalid",
                        "Key 策略 JSON 无效",
                        "Key 策略 JSON 無效",
                    )
                ));
                cx.notify();
                return;
            }
        };
        let Some(object) = value.as_object() else {
            self.error = Some(
                management_locale_text(
                    "Key policy must be a JSON object",
                    "Key 策略必须是 JSON 对象",
                    "Key 策略必須是 JSON 物件",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        let models = object
            .get("models")
            .and_then(serde_json::Value::as_array)
            .map(|models| {
                models
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|m| !m.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let proxy_url = object
            .get("proxyUrl")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string);
        if let Some(proxy) = proxy_url.as_deref()
            && let Err(msg) = validate_proxy_url(proxy)
        {
            self.error = Some(msg.to_string());
            cx.notify();
            return;
        }
        let Some(mut profile) = self.providers.iter().find(|p| p.id == profile_id).cloned() else {
            return;
        };
        let Some(credential) = profile
            .credentials
            .iter_mut()
            .find(|c| c.id == credential_id)
        else {
            return;
        };
        credential.models = models;
        credential.proxy_url = proxy_url;
        self.update_shared_provider(
            profile,
            management_locale_text("Key policy updated", "Key 策略已更新", "Key 策略已更新"),
            cx,
        );
    }

    // ── Models ───────────────────────────────────────────────────────────────

    fn nsh_add_custom_provider_model(
        &mut self,
        profile_id: ModelProviderProfileId,
        model_id: String,
        cx: &mut Context<Self>,
    ) {
        let model_id = model_id.trim().to_string();
        if model_id.is_empty() || self.mutation.is_some() {
            return;
        }
        let Some(mut profile) = self.providers.iter().find(|p| p.id == profile_id).cloned() else {
            return;
        };
        if profile.configured_models.iter().any(|m| m.id == model_id) {
            self.error = Some(
                management_locale_text(
                    "This Provider already offers that model",
                    "该供应商已有这个模型",
                    "該供應商已有這個模型",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        profile.configured_models.push(ModelProviderCatalogEntry {
            id: model_id,
            display_name: None,
            enabled: true,
            metadata: Vec::new(),
            capabilities: Default::default(),
        });
        if profile.default_model_id.is_none() {
            profile.default_model_id = profile
                .configured_models
                .iter()
                .find(|m| m.enabled)
                .map(|m| m.id.clone());
        }
        self.update_shared_provider(
            profile,
            management_locale_text("Model added", "模型已添加", "模型已新增"),
            cx,
        );
    }

    fn nsh_save_provider_model_edit(
        &mut self,
        submit: ProviderModelEditSubmit,
        cx: &mut Context<Self>,
    ) {
        let Ok(profile_id) = ModelProviderProfileId::parse(submit.profile_id) else {
            return;
        };
        let Some(mut profile) = self.providers.iter().find(|p| p.id == profile_id).cloned() else {
            return;
        };
        let Some(model) = profile
            .configured_models
            .iter_mut()
            .find(|m| m.id == submit.model_id)
        else {
            return;
        };
        model.display_name = non_empty_trimmed(&submit.display_name);
        model.metadata.retain(|entry| entry.key != "wireApi");
        if let Some(wire_api) = submit.wire_api {
            model.metadata.push(ProviderBindingMetadata {
                key: "wireApi".to_string(),
                value: wire_api.wire_protocol_id().to_string(),
            });
        }
        model.capabilities.reasoning = submit.reasoning;
        model.capabilities.reasoning_efforts = if submit.reasoning == Some(false) {
            None
        } else if !submit.reasoning_efforts_text.trim().is_empty() {
            match ProviderModelReasoningEfforts::parse(&submit.reasoning_efforts_text) {
                Ok(parsed) => parsed,
                Err(err) => {
                    self.error = Some(err);
                    cx.notify();
                    return;
                }
            }
        } else if submit.reasoning_efforts.is_empty() {
            None
        } else {
            let joined = submit
                .reasoning_efforts
                .iter()
                .map(|lvl| lvl.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            match ProviderModelReasoningEfforts::parse(&joined) {
                Ok(parsed) => parsed,
                Err(err) => {
                    self.error = Some(err);
                    cx.notify();
                    return;
                }
            }
        };
        model.capabilities.image_input = submit.supports_image;
        model.capabilities.pdf_input = submit.supports_pdf;
        model.capabilities.temperature = submit.supports_temperature;
        model.capabilities.context_tokens =
            submit.context_tokens.and_then(|v| u32::try_from(v).ok());
        model.capabilities.output_tokens = submit.output_tokens.and_then(|v| u32::try_from(v).ok());
        // Manual edits mark fields as user-declared provenance.
        for field in [
            "reasoning",
            "reasoningEfforts",
            "imageInput",
            "pdfInput",
            "temperature",
            "contextTokens",
            "outputTokens",
        ] {
            model
                .capabilities
                .set_source(field, vibex_core::ModelCapabilitySource::Declared);
        }

        self.update_shared_provider(
            profile,
            management_locale_text("Model settings updated", "模型设置已更新", "模型設定已更新"),
            cx,
        );
    }

    fn nsh_request_provider_model_capability_suggestion(
        &mut self,
        profile_id: ModelProviderProfileId,
        model_id: String,
        cx: &mut Context<Self>,
    ) {
        self.provider_model_edit_id = Some(model_id.clone());
        self.model_capability_suggestion = None;
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(profile) = self.providers.iter().find(|p| p.id == profile_id) else {
            return;
        };
        let provider_id = profile
            .metadata
            .catalog_id
            .clone()
            .filter(|id| !id.trim().is_empty())
            .or_else(|| {
                let slug: String = profile
                    .display_name
                    .to_lowercase()
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                    .collect::<String>()
                    .trim_matches('-')
                    .to_string();
                (!slug.is_empty()).then_some(slug)
            });
        let Some(provider_id) = provider_id else {
            cx.notify();
            return;
        };
        let requested_model = model_id.clone();
        let entity = cx.weak_entity();
        self.model_capability_task = Some(cx.spawn(async move |_, cx| {
            let suggestion = management_off_thread(cx, async move {
                backend
                    .management()
                    .model_capability_suggestion(vibex_core::ModelCapabilitySuggestionRequest {
                        provider_id,
                        model_id,
                    })
                    .await
            })
            .await
            .ok()
            .flatten();
            let _ = entity.update(cx, |this, cx| {
                if this.provider_model_edit_id.as_deref() != Some(requested_model.as_str()) {
                    return;
                }
                this.model_capability_suggestion = suggestion;
                cx.notify();
            });
        }));
    }

    fn nsh_adopt_provider_model_suggestion(
        &mut self,
        profile_id: ModelProviderProfileId,
        model_id: String,
        field_key: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(suggestion) = self.model_capability_suggestion.clone() else {
            return;
        };
        let Some(mut profile) = self.providers.iter().find(|p| p.id == profile_id).cloned() else {
            return;
        };
        let Some(model) = profile
            .configured_models
            .iter_mut()
            .find(|m| m.id == model_id)
        else {
            return;
        };
        let mut applied = false;
        for field in &suggestion.fields {
            if let Some(target) = field_key.as_deref()
                && field.field != target
            {
                continue;
            }
            if field_key.is_none() && field.field == "reasoningEfforts" {
                continue;
            }
            let adopted = match field.field.as_str() {
                "contextTokens" => {
                    if let Ok(v) = field.value.parse::<u32>() {
                        model.capabilities.context_tokens = Some(v);
                        true
                    } else {
                        false
                    }
                }
                "outputTokens" => {
                    if let Ok(v) = field.value.parse::<u32>() {
                        model.capabilities.output_tokens = Some(v);
                        true
                    } else {
                        false
                    }
                }
                "imageInput" => {
                    if let Ok(v) = field.value.parse::<bool>() {
                        model.capabilities.image_input = Some(v);
                        true
                    } else {
                        false
                    }
                }
                "pdfInput" => {
                    if let Ok(v) = field.value.parse::<bool>() {
                        model.capabilities.pdf_input = Some(v);
                        true
                    } else {
                        false
                    }
                }
                "temperature" => {
                    if let Ok(v) = field.value.parse::<bool>() {
                        model.capabilities.temperature = Some(v);
                        true
                    } else {
                        false
                    }
                }
                "reasoning" => {
                    if let Ok(v) = field.value.parse::<bool>() {
                        model.capabilities.reasoning = Some(v);
                        true
                    } else {
                        false
                    }
                }
                "reasoningEfforts" => {
                    if let Ok(Some(efforts)) = ProviderModelReasoningEfforts::parse(&field.value) {
                        model.capabilities.reasoning_efforts = Some(efforts);
                        true
                    } else {
                        false
                    }
                }
                _ => false,
            };
            if adopted {
                model.capabilities.set_source(
                    field.field.clone(),
                    vibex_core::ModelCapabilitySource::Catalog,
                );
                applied = true;
            }
        }
        if applied {
            self.update_shared_provider(
                profile,
                management_locale_text(
                    "Adopted catalogue capability",
                    "已采用目录建议能力",
                    "已採用目錄建議能力",
                ),
                cx,
            );
        }
    }

    // ── Shared Provider Settings (Advanced) ──────────────────────────────────

    fn nsh_patch_provider_behaviour(
        &mut self,
        profile_id: ModelProviderProfileId,
        patch: ProviderBehaviourPatch,
        cx: &mut Context<Self>,
    ) {
        let Some(mut profile) = self.providers.iter().find(|p| p.id == profile_id).cloned() else {
            return;
        };
        match patch {
            ProviderBehaviourPatch::AuthHeaderMode(mode) => {
                if !matches!(mode.as_str(), "auto" | "x-api-key" | "bearer" | "both") {
                    return;
                }
                profile.metadata.auth_header_mode = Some(mode);
            }
            ProviderBehaviourPatch::UserAgentMode(mode) => match mode.as_str() {
                "" | "inherit" => profile.metadata.user_agent_mode = None,
                "default" | "pass_through" => profile.metadata.user_agent_mode = Some(mode),
                _ => return,
            },
            ProviderBehaviourPatch::RouteGroupsOnly(flag) => {
                profile.metadata.only_through_route_groups = flag;
            }
            ProviderBehaviourPatch::PreselectFetchedModels(flag) => {
                profile.metadata.auto_refresh_models = flag;
            }
            ProviderBehaviourPatch::AllowInsecureTls(flag) => {
                // Re-enforce domain invariant: catalogued non-local providers cannot disable TLS.
                if flag
                    && provider_tls_override_locked(
                        profile.metadata.catalog_id.as_deref(),
                        profile.metadata.category.as_deref(),
                    )
                {
                    self.error = Some(
                        management_locale_text(
                            "TLS verification can only be disabled for a custom or local Provider",
                            "只有自定义或本机供应商可以关闭 TLS 校验",
                            "只有自訂或本機供應商可以關閉 TLS 校驗",
                        )
                        .to_string(),
                    );
                    cx.notify();
                    return;
                }
                profile.metadata.tls_accept_invalid = flag;
            }
        }
        self.update_shared_provider(
            profile,
            management_locale_text("Settings updated", "设置已更新", "設定已更新"),
            cx,
        );
    }

    fn nsh_save_provider_extra_body(
        &mut self,
        profile_id: ModelProviderProfileId,
        rows: Vec<ProviderExtraBodyRow>,
        cx: &mut Context<Self>,
    ) {
        let Some(mut profile) = self.providers.iter().find(|p| p.id == profile_id).cloned() else {
            return;
        };
        let mut map = serde_json::Map::new();
        for row in rows {
            let key = row.key.trim().to_string();
            if key.is_empty() {
                continue;
            }
            let raw_val = row.value_json.trim();
            let parsed = if raw_val.is_empty() {
                serde_json::Value::Null
            } else {
                match serde_json::from_str::<serde_json::Value>(raw_val) {
                    Ok(v) => v,
                    Err(_) => serde_json::Value::String(raw_val.to_string()),
                }
            };
            map.insert(key, parsed);
        }
        profile.metadata.extra_body_json = if map.is_empty() {
            None
        } else {
            serde_json::to_string(&serde_json::Value::Object(map)).ok()
        };
        self.update_shared_provider(
            profile,
            management_locale_text(
                "Request body fields updated",
                "请求体字段已更新",
                "請求體欄位已更新",
            ),
            cx,
        );
    }

    fn nsh_adopt_fastest_provider_endpoint(
        &mut self,
        profile_id: ModelProviderProfileId,
        url: String,
        cx: &mut Context<Self>,
    ) {
        let trimmed = url.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let Some(mut profile) = self.providers.iter().find(|p| p.id == profile_id).cloned() else {
            return;
        };
        if let Some(ep) = profile
            .endpoints
            .iter_mut()
            .find(|e| e.kind == ModelProviderEndpointKind::Api)
        {
            ep.url = trimmed;
        } else {
            profile.endpoints.insert(
                0,
                ModelProviderEndpoint {
                    id: "api".to_string(),
                    kind: ModelProviderEndpointKind::Api,
                    url: trimmed,
                    wire_protocol_id: None,
                },
            );
        }
        self.update_shared_provider(
            profile,
            management_locale_text(
                "Endpoint updated to fastest region",
                "已切换至最快节点",
                "已切換至最快節點",
            ),
            cx,
        );
    }

    fn nsh_save_provider_overrides_json(
        &mut self,
        profile_id: ModelProviderProfileId,
        raw: String,
        cx: &mut Context<Self>,
    ) {
        let value = match serde_json::from_str::<serde_json::Value>(&raw) {
            Ok(v) => v,
            Err(error) => {
                self.error = Some(format!(
                    "{}: {error}",
                    management_locale_text(
                        "Advanced JSON is invalid",
                        "高级 JSON 无效",
                        "進階 JSON 無效",
                    )
                ));
                cx.notify();
                return;
            }
        };
        let Some(object) = value.as_object() else {
            self.error = Some(
                management_locale_text(
                    "Advanced settings must be a JSON object",
                    "高级设置必须是 JSON 对象",
                    "進階設定必須是 JSON 物件",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        let Some(mut profile) = self.providers.iter().find(|p| p.id == profile_id).cloned() else {
            return;
        };
        let string = |key: &str| {
            object
                .get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        let number = |key: &str| {
            object
                .get(key)
                .and_then(serde_json::Value::as_u64)
                .filter(|v| *v > 0)
        };
        let auth_header_mode = string("authHeaderMode");
        if auth_header_mode
            .as_deref()
            .is_some_and(|m| !matches!(m, "auto" | "x-api-key" | "bearer" | "both"))
        {
            self.error = Some(
                management_locale_text(
                    "Auth header mode must be auto, x-api-key, bearer, or both",
                    "认证头模式必须是 auto、x-api-key、bearer 或 both",
                    "認證標頭模式必須是 auto、x-api-key、bearer 或 both",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let user_agent_mode = string("userAgentMode");
        if user_agent_mode
            .as_deref()
            .is_some_and(|m| !matches!(m, "default" | "pass_through"))
        {
            self.error = Some(
                management_locale_text(
                    "User-Agent mode must be default or pass_through",
                    "User-Agent 模式必须是 default 或 pass_through",
                    "User-Agent 模式必須是 default 或 pass_through",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let tls_accept_invalid = object
            .get("tlsAcceptInvalid")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        if tls_accept_invalid
            && provider_tls_override_locked(
                profile.metadata.catalog_id.as_deref(),
                profile.metadata.category.as_deref(),
            )
        {
            self.error = Some(
                management_locale_text(
                    "TLS verification can only be disabled for a custom or local Provider",
                    "只有自定义或本机供应商可以关闭 TLS 校验",
                    "只有自訂或本機供應商可以關閉 TLS 校驗",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let model_aliases = object
            .get("modelAliases")
            .and_then(serde_json::Value::as_object)
            .map(|aliases| {
                aliases
                    .iter()
                    .filter_map(|(alias, upstream)| {
                        upstream.as_str().map(|u| ProviderModelAlias {
                            alias: alias.clone(),
                            upstream: u.to_string(),
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        profile.metadata.auth_header_mode = auth_header_mode;
        profile.metadata.user_agent_mode = user_agent_mode;
        profile.metadata.tls_accept_invalid = tls_accept_invalid;
        profile.metadata.connect_timeout_ms = number("connectTimeoutMs");
        profile.metadata.request_timeout_ms = number("requestTimeoutMs");
        profile.metadata.stream_idle_timeout_ms = number("streamIdleTimeoutMs");
        profile.metadata.auto_refresh_models = object
            .get("autoRefreshModels")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        profile.metadata.model_aliases = model_aliases;
        self.update_shared_provider(
            profile,
            management_locale_text(
                "Advanced settings updated",
                "高级设置已更新",
                "進階設定已更新",
            ),
            cx,
        );
    }

    // ── Route Groups ─────────────────────────────────────────────────────────

    fn nsh_set_route_group_enabled(
        &mut self,
        route_id: ModelRouteId,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let Some(mut route) = self.model_routes.iter().find(|r| r.id == route_id).cloned() else {
            return;
        };
        let expected_revision = route.revision;
        route.status = if enabled {
            RouteStatus::Enabled
        } else {
            RouteStatus::Disabled
        };
        self.error = None;
        self.mutation = Some(ManagementMutation::Gateway);
        cx.notify();
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .update_model_route(MutationRequest::new(ModelRouteUpdateRequest {
                        route,
                        expected_revision,
                    }))
                    .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(_) => this.refresh(cx),
                    Err(error) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn nsh_delete_route_group_direct(&mut self, route_id: ModelRouteId, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let deleted_str = route_id.as_str().to_string();
        self.error = None;
        self.mutation = Some(ManagementMutation::Gateway);
        cx.notify();
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                backend
                    .management()
                    .delete_model_route(MutationRequest::new(ModelRouteDeleteRequest {
                        model_route_id: route_id,
                    }))
                    .await
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(_) => {
                        if this.selected_global_route_id.as_deref() == Some(deleted_str.as_str()) {
                            this.selected_global_route_id = None;
                        }
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn nsh_save_route_group_form(&mut self, submit: RouteGroupFormSubmit, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.mutation.is_some() {
            return;
        }
        let name = submit.display_name.trim().to_string();
        if name.is_empty() {
            self.error = Some(
                management_error_text(
                    "Route group name is required",
                    "请填写路由组名称",
                    "請填寫路由組名稱",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let mut members = Vec::new();
        for (idx, m) in submit.members.into_iter().enumerate() {
            let Ok(provider_id) = ModelProviderProfileId::parse(m.provider_id) else {
                continue;
            };
            let mut member = ModelRouteMember::new(provider_id, m.model_id, idx as i64);
            member.weight = m.weight.max(1);
            member.enabled = m.enabled;
            member.reasoning_effort = m
                .reasoning_effort
                .map(|e| vibex_management_ui::reasoning_effort_label(e).to_string());
            members.push(member);
        }
        if members.is_empty() {
            self.error = Some(
                management_locale_text(
                    "Add at least one Provider model to this route group",
                    "请至少添加一个供应商模型到路由组",
                    "請至少新增一個供應商模型到路由組",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let first_token_timeout_ms = parse_optional_positive_u64(&submit.first_token_timeout_ms);
        let patience_ms = parse_optional_positive_u64(&submit.patience_ms);
        let context_tokens =
            parse_optional_positive_u64(&submit.context_tokens).and_then(|v| u32::try_from(v).ok());
        let token_limit = if submit.token_limit_amount.trim().is_empty() {
            None
        } else {
            match parse_gateway_token_limit(&submit.token_limit_amount, submit.token_limit_window) {
                Ok(limit) => Some(limit),
                Err(msg) => {
                    self.error = Some(msg.to_string());
                    cx.notify();
                    return;
                }
            }
        };

        let editing = submit
            .editing_id
            .as_deref()
            .and_then(|id| ModelRouteId::parse(id.to_string()).ok());
        let existing = editing.as_ref().and_then(|id| {
            self.model_routes
                .iter()
                .find(|route| &route.id == id)
                .cloned()
        });
        let expected_revision = existing.as_ref().map(|r| r.revision).unwrap_or(0);

        let mut route = existing.unwrap_or_else(|| ModelRoute {
            kind: RouteKind::ModelGroup,
            status: RouteStatus::Enabled,
            ..Default::default()
        });
        route.display_name = name.clone();
        if route.agent_model_id.is_none() {
            route.agent_model_id = Some(name);
        }
        route.strategy = submit.strategy;
        route.pin = if submit.pin_session {
            GatewayPinScope::Conversation
        } else {
            GatewayPinScope::Off
        };
        route.failover = if submit.auto_failover {
            GatewayFailover::Auto
        } else {
            GatewayFailover::Ask
        };
        route.first_token_timeout_ms = first_token_timeout_ms;
        route.patience_ms = patience_ms;
        route.context_tokens = context_tokens;
        route.token_limit = token_limit;
        route.unlists = submit.hidden;
        route.sink = submit.use_as_sink;
        route.members = members;
        if route.strategy == vibex_core::RouteStrategy::Manual {
            route.pick_member_id = route
                .members
                .iter()
                .find(|m| m.enabled)
                .or_else(|| route.members.first())
                .map(|m| m.id.clone());
        } else {
            route.pick_member_id = None;
        }

        self.error = None;
        self.mutation = Some(ManagementMutation::Gateway);
        cx.notify();
        let this = cx.entity();
        self.mutation_task = Some(cx.spawn(async move |_, cx| {
            let outcome = management_off_thread(cx, async move {
                match editing {
                    Some(_) => {
                        backend
                            .management()
                            .update_model_route(MutationRequest::new(ModelRouteUpdateRequest {
                                route,
                                expected_revision,
                            }))
                            .await
                    }
                    None => {
                        backend
                            .management()
                            .create_model_route(MutationRequest::new(route))
                            .await
                    }
                }
            })
            .await;
            this.update(cx, |this, cx| {
                this.mutation = None;
                match outcome {
                    Ok(saved) => {
                        this.route_group_page_open = false;
                        this.selected_global_route_id = Some(saved.id.to_string());
                        this.selected_global_provider_id = None;
                        this.providers_sidebar_tab = ProviderSidebarTab::RouteGroups;
                        this.notice = Some(
                            management_locale_text(
                                "Route group saved",
                                "路由组已保存",
                                "路由組已儲存",
                            )
                            .to_string(),
                        );
                        cx.notify();
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.error = Some(format!("{}: {}", error.code, error.message));
                        cx.notify();
                    }
                }
            });
        }));
    }

    // ── Gateway Settings ─────────────────────────────────────────────────────

    fn nsh_save_gateway_settings(&mut self, submit: GatewaySettingsSubmit, cx: &mut Context<Self>) {
        let parse_ms = |raw: &str| -> Result<Option<u64>, String> {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            trimmed
                .parse::<u64>()
                .ok()
                .filter(|v| *v > 0)
                .map(Some)
                .ok_or_else(|| {
                    management_locale_text(
                        "Timeouts must be positive whole milliseconds",
                        "超时必须是正整数毫秒",
                        "逾時必須是正整數毫秒",
                    )
                    .to_string()
                })
        };
        let error_rate = {
            let trimmed = submit.error_rate_alert_pct.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                trimmed
                    .parse::<u16>()
                    .ok()
                    .filter(|v| *v <= 100)
                    .map(Some)
                    .ok_or_else(|| {
                        management_locale_text(
                            "The error-rate threshold must be 0-100",
                            "错误率阈值必须在 0-100 之间",
                            "錯誤率閾值必須在 0-100 之間",
                        )
                        .to_string()
                    })
            }
        };
        let parsed = (|| {
            Ok::<_, String>((
                error_rate?,
                parse_ms(&submit.latency_alert_ms)?,
                parse_ms(&submit.connect_timeout_ms)?,
                parse_ms(&submit.request_timeout_ms)?,
                parse_ms(&submit.stream_idle_timeout_ms)?,
                parse_ms(&submit.rate_limit_cooldown_ms)?,
                parse_ms(&submit.upstream_error_cooldown_ms)?,
                parse_ms(&submit.proxy_error_cooldown_ms)?,
            ))
        })();
        let (
            error_rate_warn_percent,
            latency_warn_ms,
            connect_timeout_ms,
            request_timeout_ms,
            stream_idle_timeout_ms,
            rate_cooldown,
            upstream_cooldown,
            proxy_cooldown,
        ) = match parsed {
            Ok(vals) => vals,
            Err(message) => {
                self.error = Some(message);
                cx.notify();
                return;
            }
        };
        let mut cooldowns = BTreeMap::new();
        for (kind, value) in [
            ("rate", rate_cooldown),
            ("upstream", upstream_cooldown),
            ("proxy", proxy_cooldown),
        ] {
            if let Some(value) = value {
                cooldowns.insert(kind.to_string(), value);
            }
        }
        self.update_gateway_settings(
            move |request| {
                request.error_rate_warn_percent = error_rate_warn_percent;
                request.latency_warn_ms = latency_warn_ms;
                request.default_connect_timeout_ms = connect_timeout_ms;
                request.default_request_timeout_ms = request_timeout_ms;
                request.default_stream_idle_timeout_ms = stream_idle_timeout_ms;
                request.cooldown_overrides_ms = cooldowns;
            },
            cx,
        );
    }
}

fn non_empty_trimmed(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn parse_optional_positive_u64(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    trimmed.parse::<u64>().ok().filter(|v| *v > 0)
}

fn parse_nsh_headers_json(raw: &str) -> Result<Vec<ModelProviderHeaderReference>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let object = match serde_json::from_str::<serde_json::Value>(trimmed) {
        Ok(serde_json::Value::Object(map)) => map,
        Ok(_) => {
            return Err(management_locale_text(
                "Headers must be a JSON object",
                "请求头必须是 JSON 对象",
                "請求標頭必須是 JSON 物件",
            )
            .to_string());
        }
        Err(error) => {
            return Err(format!(
                "{}: {error}",
                management_locale_text(
                    "Headers JSON is invalid",
                    "请求头 JSON 无效",
                    "請求標頭 JSON 無效",
                )
            ));
        }
    };
    let mut headers = Vec::new();
    for (name, val) in object {
        let trimmed_name = name.trim();
        if trimmed_name.is_empty() {
            continue;
        }
        let header_value = match val {
            serde_json::Value::String(s) => {
                if s.trim() == "${session_id}" || s.trim() == "{session_id}" {
                    ModelProviderHeaderValue::DynamicVariable(
                        ModelProviderHeaderVariable::SessionId,
                    )
                } else {
                    ModelProviderHeaderValue::NonSecretLiteral(s)
                }
            }
            serde_json::Value::Object(obj) => {
                if obj
                    .get("variable")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|v| v.eq_ignore_ascii_case("session_id"))
                {
                    ModelProviderHeaderValue::DynamicVariable(
                        ModelProviderHeaderVariable::SessionId,
                    )
                } else {
                    ModelProviderHeaderValue::NonSecretLiteral(
                        serde_json::Value::Object(obj).to_string(),
                    )
                }
            }
            other => ModelProviderHeaderValue::NonSecretLiteral(other.to_string()),
        };
        headers.push(ModelProviderHeaderReference {
            name: trimmed_name.to_string(),
            value: header_value,
            redacted_hint: String::new(),
        });
    }
    Ok(headers)
}
