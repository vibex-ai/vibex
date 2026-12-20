//! Desktop GPUI → NSH projection builders for Phase 3 Providers, Route Groups,
//! and Model Gateway (`ProvidersSlice` and `GatewayLiveSlice`).
//!
//! Kept in a dedicated module so `nsh_bridge.rs` stays focused on lifecycle and
//! Arc-sharded snapshot assembly while high-frequency `GatewayLiveSlice` updates
//! remain completely decoupled from low-frequency `ProvidersSlice` projection.

use std::collections::{BTreeMap, BTreeSet};

use vibex_core::{
    AgentCredentialStatus, AgentModelProviderTestStatus, GatewayFailover, GatewayKeyState,
    GatewayPinScope, GatewayRequestOutcome, GatewayTokenWindow, ModelCatalogAvailability,
    ModelGatewayStatus, ModelProviderEndpointKind, ModelProviderExtraBody,
    ModelProviderHeaderValue, ModelProviderProfile, ModelProviderProfileStatus, ModelRoute,
    ProviderHealthStatus, ProviderModelWireApi, ProviderPreset, ProviderReasoningEffortLevel,
    RouteStatus,
};
use vibex_management_ui::{
    GatewayDetailTab as NshGatewayDetailTab, GatewayDetailView, GatewayInflightView,
    GatewayLiveRequestView, GatewayLiveSlice, GatewayRequestDayOption, GatewayRouteAttemptView,
    GatewayServedGroupView, GatewaySettingsView, GatewayTopologyView, GatewayUpstreamKeysView,
    ModelCatalogFooterView, ProviderAgentBindingView, ProviderCredentialView,
    ProviderDetailTab as NshProviderDetailTab, ProviderDetailView, ProviderEndpointProbeView,
    ProviderExtraBodyRow, ProviderFormSeed, ProviderHealthTone, ProviderModelView,
    ProviderPresetRegionView, ProviderPresetView, ProviderRouteGroupRefView, ProviderSidebarItem,
    ProviderWorkspaceSelection, ProvidersSlice, RankedTrafficRowView, RecommendedRouteGroupView,
    RouteGroupDetailTab as NshRouteGroupDetailTab, RouteGroupDetailView, RouteGroupFormSeed,
    RouteGroupMemberView, RouteGroupSidebarItem, RouteGroupSidebarMember, RoutePaletteProviderView,
    RoutePaletteSuggestionView, TrafficMetricsView, TrafficRangeKind, classify_preset_category,
    nearest_rank_percentile, provider_tls_override_locked,
};
use vibex_nsh_ui::NshLocale;

use super::{
    GATEWAY_ROW_ID, GatewayDetailTab, GatewayRequestRange, ManagementCenter, ManagementMutation,
    ProviderDetailTab, ProviderSidebarTab, RouteGroupDetailTab, TrafficRange, gateway_display_name,
    gateway_request_days, management_route_group_models,
};

impl ManagementCenter {
    /// Project low-frequency Providers, Route Groups, and Gateway configuration
    /// state into [`ProvidersSlice`].
    pub(super) fn build_providers_slice(&self, locale: NshLocale) -> ProvidersSlice {
        let now_ms = vibex_core::unix_timestamp_ms();
        let traffic_range = map_traffic_range(self.traffic_range);
        let cutoff_ms = now_ms.saturating_sub(traffic_range.window_ms());

        let selection = if self.provider_create_page_open {
            ProviderWorkspaceSelection::CreateProvider
        } else if self.route_group_page_open {
            ProviderWorkspaceSelection::CreateRouteGroup
        } else if self.selected_global_provider_id.as_deref() == Some(GATEWAY_ROW_ID) {
            ProviderWorkspaceSelection::Gateway
        } else if self.providers_sidebar_tab == ProviderSidebarTab::RouteGroups {
            match self.selected_global_route_id.as_ref() {
                Some(id) if self.model_routes.iter().any(|r| r.id.as_str() == id) => {
                    ProviderWorkspaceSelection::RouteGroup(id.clone())
                }
                _ => ProviderWorkspaceSelection::Gateway,
            }
        } else if let Some(id) = self.selected_global_provider_id.as_ref()
            && self.providers.iter().any(|p| p.id.as_str() == id)
        {
            ProviderWorkspaceSelection::Provider(id.clone())
        } else {
            ProviderWorkspaceSelection::Gateway
        };

        let provider_tab = match self.provider_detail_tab {
            ProviderDetailTab::Overview => NshProviderDetailTab::Overview,
            ProviderDetailTab::Keys => NshProviderDetailTab::Keys,
            ProviderDetailTab::Models => NshProviderDetailTab::Models,
            ProviderDetailTab::Advanced => NshProviderDetailTab::Settings,
        };
        let route_group_tab = match self.route_group_detail_tab {
            RouteGroupDetailTab::Overview => NshRouteGroupDetailTab::Overview,
            RouteGroupDetailTab::Members => NshRouteGroupDetailTab::Members,
            RouteGroupDetailTab::Settings => NshRouteGroupDetailTab::Settings,
        };
        let gateway_tab = match self.gateway_detail_tab {
            GatewayDetailTab::Overview => NshGatewayDetailTab::Overview,
            GatewayDetailTab::Routing => NshGatewayDetailTab::Routing,
            GatewayDetailTab::Keys => NshGatewayDetailTab::Keys,
            GatewayDetailTab::Advanced => NshGatewayDetailTab::Settings,
        };

        let (gateway_state_label, gateway_state_tone) =
            project_gateway_status(&self.gateway.runtime.status, locale);
        let gateway_display_name_str = gateway_display_name(&self.gateway.settings);
        let gateway_base_url = self.gateway.runtime.base_url();

        let shared_rows = self.shared_providers();
        let providers: Vec<ProviderSidebarItem> = shared_rows
            .iter()
            .map(|row| {
                let profile = &row.profile;
                let id = profile.id.as_str().to_string();
                let (health_label, health_status) = self.shared_provider_health_label(profile);
                let has_ready_key = profile
                    .credentials
                    .iter()
                    .any(|c| c.status == AgentCredentialStatus::Ready);
                let is_local = profile.metadata.category.as_deref() == Some("local")
                    || profile
                        .credentials
                        .iter()
                        .any(|c| matches!(c.credential, vibex_core::AgentCredential::Local { .. }));
                let needs_key = !is_local && !has_ready_key;
                let has_enabled_model = profile.configured_models.iter().any(|m| m.enabled);
                let bound_agent_ids: Vec<String> =
                    row.agents.iter().map(|a| a.as_str().to_string()).collect();
                let primary_model = profile
                    .default_model_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .map(str::to_string)
                    .or_else(|| {
                        profile
                            .configured_models
                            .iter()
                            .find(|m| m.enabled)
                            .map(|m| m.id.clone())
                    })
                    .or_else(|| profile.configured_models.first().map(|m| m.id.clone()));
                ProviderSidebarItem {
                    brand_identity: provider_brand_identity(profile),
                    favorite: self.provider_favorites.contains(&id),
                    id,
                    display_name: profile.display_name.clone(),
                    enabled: profile.status == ModelProviderProfileStatus::Enabled,
                    needs_key,
                    has_enabled_model,
                    route_groups_only: profile.metadata.only_through_route_groups,
                    updated_at_ms: profile.updated_at_ms,
                    health_tone: map_health_tone(health_status),
                    health_label: health_label.to_string(),
                    endpoint_url: primary_api_endpoint(profile),
                    wire_api: explicit_wire_api(profile, primary_model.as_deref()),
                    primary_model,
                    model_ids: profile
                        .configured_models
                        .iter()
                        .map(|m| m.id.clone())
                        .collect(),
                    key_names: profile
                        .credentials
                        .iter()
                        .map(|c| c.display_name.clone())
                        .collect(),
                    bound_agent_ids,
                }
            })
            .collect();

        let route_groups: Vec<RouteGroupSidebarItem> = self
            .model_routes
            .iter()
            .filter(|r| r.deleted_at_ms.is_none())
            .map(|route| {
                let bound_agent_ids: Vec<String> = self
                    .agent_model_route_bindings
                    .iter()
                    .filter(|b| b.model_route_id == route.id && b.deleted_at_ms.is_none())
                    .map(|b| b.agent_id.as_str().to_string())
                    .collect();
                let members: Vec<RouteGroupSidebarMember> = route
                    .members
                    .iter()
                    .map(|member| RouteGroupSidebarMember {
                        provider_name: self
                            .workspace_provider_label(&member.model_provider_profile_id, None),
                        model_id: member.model_id.clone(),
                        enabled: member.enabled,
                    })
                    .collect();
                RouteGroupSidebarItem {
                    id: route.id.as_str().to_string(),
                    display_name: route.display_name.clone(),
                    enabled: route.status == RouteStatus::Enabled,
                    hidden: route.unlists,
                    strategy: route.strategy,
                    agent_model_id: route
                        .agent_model_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    enabled_member_count: route.members.iter().filter(|m| m.enabled).count(),
                    total_member_count: route.members.len(),
                    rule_count: route.rules.len(),
                    members,
                    bound_agent_ids,
                }
            })
            .collect();

        let recommended_route_groups: Vec<RecommendedRouteGroupView> = if self
            .route_group_recommendations_dismissed
        {
            Vec::new()
        } else {
            self.recommended_route_groups()
                .into_iter()
                .map(|item| {
                    let member_summaries: Vec<String> = item
                        .members
                        .iter()
                        .map(|m| {
                            let pname = self.workspace_provider_label(&m.provider_profile_id, None);
                            format!("{pname} / {}", m.model_id)
                        })
                        .collect();
                    let count = member_summaries.len().to_string();
                    let reason = locale.tr_fmt(
                        "{n} providers serve this model",
                        "{n} 个供应商均提供此模型",
                        "{n} 個供應商均提供此模型",
                        &[("n", count)],
                    );
                    RecommendedRouteGroupView {
                        key: item.model_id.clone(),
                        display_name: item.model_id,
                        reason,
                        strategy: vibex_core::RouteStrategy::Ordered,
                        member_summaries,
                    }
                })
                .collect()
        };

        let catalog_footer = self.build_catalog_footer(locale);

        let all_presets = self.provider_library_presets();
        let presets: Vec<ProviderPresetView> = all_presets
            .iter()
            .map(|preset| self.project_preset(preset))
            .collect();

        let create_seed = self
            .nsh
            .create_preset_id
            .as_deref()
            .and_then(|id| all_presets.iter().find(|p| p.id == id))
            .map(preset_to_form_seed)
            .unwrap_or_default();

        let (palette_providers, palette_suggestions) = self.build_route_palette();

        let selected_provider = match &selection {
            ProviderWorkspaceSelection::Provider(id) => self
                .providers
                .iter()
                .find(|p| p.id.as_str() == id)
                .map(|profile| self.build_provider_detail_view(profile, cutoff_ms, now_ms, locale)),
            _ => None,
        };

        let selected_route_group = match &selection {
            ProviderWorkspaceSelection::RouteGroup(id) => self
                .model_routes
                .iter()
                .find(|r| r.id.as_str() == id && r.deleted_at_ms.is_none())
                .map(|route| self.build_route_group_detail_view(route, cutoff_ms)),
            _ => None,
        };

        let gateway_detail = self.build_gateway_detail_view(cutoff_ms, now_ms, locale);

        let busy = self.mutation.is_some();

        ProvidersSlice {
            loading: self.loading,
            busy,
            selection,
            provider_tab,
            route_group_tab,
            gateway_tab,
            traffic_range,
            gateway_display_name: gateway_display_name_str,
            gateway_base_url,
            gateway_state_label,
            gateway_state_tone,
            gateway_enabled: self.gateway.settings.policy.enabled,
            providers,
            route_groups,
            recommended_route_groups,
            catalog_footer,
            presets,
            dismissed_user_presets_count: self.dismissed_user_presets.len(),
            create_seed,
            create_nonce: self.nsh.provider_create_nonce,
            create_fetching_models: self.nsh.create_fetching_models,
            create_fetched_models: self.nsh.create_fetched_models.clone(),
            create_route_group_seed: RouteGroupFormSeed::default(),
            create_route_group_nonce: self.nsh.create_route_group_nonce,
            palette_providers,
            palette_suggestions,
            selected_provider,
            selected_route_group,
            gateway_detail,
            model_import_modal: self.nsh.model_import_modal.clone(),
            error: self.effective_error(),
            notice: self.effective_notice(),
        }
    }

    /// Project high-frequency Gateway Routing live state into [`GatewayLiveSlice`].
    pub(super) fn build_gateway_live_slice(&self, locale: NshLocale) -> GatewayLiveSlice {
        let inflight: Vec<GatewayInflightView> = self
            .gateway_inflight
            .iter()
            .map(|entry| {
                let agent_id = entry
                    .agent_id
                    .clone()
                    .unwrap_or_else(|| "agent".to_string());
                let agent_label = self.workspace_agent_label(&agent_id);
                let provider_id = entry.model_provider_profile_id.as_str().to_string();
                let provider_name =
                    self.workspace_provider_label(&entry.model_provider_profile_id, None);
                let failed_provider_ids = self
                    .gateway_route_trails
                    .iter()
                    .find(|t| t.request_id == entry.request_id)
                    .map(|trail| {
                        trail
                            .hops
                            .iter()
                            .filter(|h| h.profile_id != entry.model_provider_profile_id)
                            .map(|h| h.profile_id.as_str().to_string())
                            .collect()
                    })
                    .unwrap_or_default();

                GatewayInflightView {
                    request_id: entry.request_id.as_str().to_string(),
                    agent_id,
                    agent_label,
                    requested_model_label: self
                        .workspace_requested_model_label(&entry.requested_model),
                    provider_id,
                    provider_name,
                    started_at_ms: entry.started_at_ms,
                    attempt_index: entry.attempt.saturating_sub(1) as usize,
                    failed_provider_ids,
                }
            })
            .collect();

        let requests: Vec<GatewayLiveRequestView> = self
            .gateway_requests
            .iter()
            .map(|req| self.project_gateway_request_row(req, locale))
            .collect();

        let total_requests = requests.len();
        let rerouted_requests = requests.iter().filter(|r| r.failover_count > 0).count();
        let failed_requests = requests.iter().filter(|r| !r.succeeded).count();

        let today = chrono::Local::now().date_naive();
        let active_day_key = match self.gateway_request_range {
            GatewayRequestRange::Live => "live".to_string(),
            GatewayRequestRange::Day(day) => day.format("%Y-%m-%d").to_string(),
        };

        let mut day_options = Vec::with_capacity(8);
        day_options.push(GatewayRequestDayOption {
            key: "live".to_string(),
            label: locale.tr("Live", "实时", "即時").to_string(),
        });
        for day in gateway_request_days(today) {
            let key = day.format("%Y-%m-%d").to_string();
            let label = if day == today {
                locale.tr("Today", "今天", "今天").to_string()
            } else {
                day.format("%m-%d").to_string()
            };
            day_options.push(GatewayRequestDayOption { key, label });
        }

        GatewayLiveSlice {
            event_seq: self.nsh.gateway_event_seq,
            inflight_count: inflight.len(),
            inflight,
            requests,
            total_requests,
            rerouted_requests,
            failed_requests,
            has_more_older: self.gateway_requests_has_more,
            loading_requests: self.gateway_requests_loading,
            active_day_key,
            day_options,
            pinned_request_id: self
                .gateway_route_pinned
                .as_ref()
                .map(|id| id.as_str().to_string()),
            replay_nonce: self.nsh.gateway_replay_nonce,
        }
    }

    fn build_catalog_footer(&self, locale: NshLocale) -> ModelCatalogFooterView {
        let refreshing = matches!(
            &self.mutation,
            Some(ManagementMutation::ProviderProbe(action)) if action == "models-catalog-refresh"
        );
        let (availability, summary_label) = match self.catalog_status.as_ref() {
            Some(status) => {
                let label = match status.availability {
                    ModelCatalogAvailability::Fresh => locale
                        .tr(
                            "models.dev · fresh",
                            "models.dev · 最新",
                            "models.dev · 最新",
                        )
                        .to_string(),
                    ModelCatalogAvailability::Stale => locale
                        .tr(
                            "models.dev · stale",
                            "models.dev · 需更新",
                            "models.dev · 需更新",
                        )
                        .to_string(),
                    ModelCatalogAvailability::Bundled => locale
                        .tr(
                            "models.dev · bundled",
                            "models.dev · 内置",
                            "models.dev · 內建",
                        )
                        .to_string(),
                    ModelCatalogAvailability::Missing => locale
                        .tr(
                            "models.dev · offline",
                            "models.dev · 离线",
                            "models.dev · 離線",
                        )
                        .to_string(),
                };
                (Some(status.availability), label)
            }
            None => (
                None,
                locale
                    .tr(
                        "models.dev · cached",
                        "models.dev · 本地缓存",
                        "models.dev · 本地快取",
                    )
                    .to_string(),
            ),
        };
        ModelCatalogFooterView {
            availability,
            summary_label,
            refreshing,
        }
    }

    pub(super) fn project_preset(&self, preset: &ProviderPreset) -> ProviderPresetView {
        let is_user_defined = preset.is_user_defined();
        let wire_api = preset
            .default_wire_api()
            .unwrap_or(ProviderModelWireApi::OpenaiChatCompletions);
        let base_url = preset
            .endpoint_for(wire_api)
            .or_else(|| preset.endpoints.values().next().map(String::as_str))
            .unwrap_or_default()
            .to_string();
        let endpoints: Vec<(ProviderModelWireApi, String)> = preset
            .endpoints
            .iter()
            .filter_map(|(proto, url)| {
                ProviderModelWireApi::from_wire_protocol_id(proto).map(|w| (w, url.clone()))
            })
            .collect();
        let regions: Vec<ProviderPresetRegionView> = preset
            .regions
            .iter()
            .map(|r| {
                let region_base_url = r
                    .endpoints
                    .get(wire_api.wire_protocol_id())
                    .or_else(|| r.endpoints.values().next())
                    .cloned()
                    .unwrap_or_else(|| base_url.clone());
                ProviderPresetRegionView {
                    id: r.id.clone(),
                    label: r.display_name.clone(),
                    base_url: region_base_url,
                    endpoints: r
                        .endpoints
                        .iter()
                        .filter_map(|(proto, url)| {
                            ProviderModelWireApi::from_wire_protocol_id(proto)
                                .map(|w| (w, url.clone()))
                        })
                        .collect(),
                    models_url: None,
                    signup_url: preset.keys_url.clone(),
                }
            })
            .collect();
        let category =
            classify_preset_category(&preset.id, is_user_defined, preset.no_key, &base_url);
        ProviderPresetView {
            id: preset.id.clone(),
            display_name: preset.display_name.clone(),
            brand_identity: join_brand_candidates(&[
                preset.catalog_id.as_deref(),
                preset.icon.as_deref(),
                preset.source_provider_id.as_deref(),
                Some(preset.id.as_str()),
                Some(preset.display_name.as_str()),
            ]),
            wire_api,
            category,
            is_user_defined,
            no_key: preset.no_key,
            website: preset.website.clone(),
            signup_url: preset.keys_url.clone(),
            plan_note: preset.plan_note.clone(),
            base_url,
            endpoints,
            models_url: None,
            catalog_id: preset.catalog_id.clone(),
            icon: preset.icon.clone(),
            models: preset.models.clone(),
            default_model: preset.models.first().cloned(),
            regions,
        }
    }

    pub(super) fn build_route_palette(
        &self,
    ) -> (
        Vec<RoutePaletteProviderView>,
        Vec<RoutePaletteSuggestionView>,
    ) {
        let mut providers = Vec::new();
        let mut model_map: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();

        for profile in &self.providers {
            let pid = profile.id.as_str().to_string();
            let pname = profile.display_name.clone();
            let enabled = profile.status == ModelProviderProfileStatus::Enabled;
            let models: Vec<String> = profile
                .configured_models
                .iter()
                .filter(|m| m.enabled)
                .map(|m| m.id.clone())
                .collect();
            for m in &models {
                model_map
                    .entry(m.clone())
                    .or_default()
                    .push((pid.clone(), pname.clone()));
            }
            providers.push(RoutePaletteProviderView {
                provider_id: pid,
                provider_name: pname,
                provider_brand: provider_brand_identity(profile),
                enabled,
                models,
            });
        }

        let mut suggestions: Vec<RoutePaletteSuggestionView> = model_map
            .into_iter()
            .filter(|(_, entries)| entries.len() >= 2)
            .map(|(model_id, entries)| {
                let provider_ids = entries.iter().map(|(id, _)| id.clone()).collect();
                let provider_names = entries.iter().map(|(_, name)| name.clone()).collect();
                RoutePaletteSuggestionView {
                    model_id,
                    provider_ids,
                    provider_names,
                }
            })
            .collect();
        suggestions.sort_by(|a, b| {
            b.provider_ids
                .len()
                .cmp(&a.provider_ids.len())
                .then_with(|| a.model_id.cmp(&b.model_id))
        });

        (providers, suggestions)
    }

    fn build_provider_detail_view(
        &self,
        profile: &ModelProviderProfile,
        cutoff_ms: i64,
        now_ms: i64,
        locale: NshLocale,
    ) -> ProviderDetailView {
        let pid = profile.id.as_str().to_string();
        let (health_label, health_status) = self.shared_provider_health_label(profile);

        let traffic = collect_traffic_metrics(self.gateway_traffic_requests.iter().filter(|req| {
            req.created_at_ms >= cutoff_ms && req.model_provider_profile_id == profile.id
        }));

        let agent_bindings = self.build_provider_agent_bindings(profile);
        let route_groups: Vec<ProviderRouteGroupRefView> = self
            .model_routes
            .iter()
            .filter(|r| r.deleted_at_ms.is_none())
            .filter_map(|r| {
                let priority = r
                    .members
                    .iter()
                    .position(|m| m.model_provider_profile_id == profile.id)?;
                Some(ProviderRouteGroupRefView {
                    id: r.id.as_str().to_string(),
                    display_name: r.display_name.clone(),
                    priority: priority + 1,
                    strategy: r.strategy,
                    enabled: r.status == RouteStatus::Enabled,
                })
            })
            .collect();

        let gateway_upstream = self
            .gateway
            .upstreams
            .iter()
            .find(|u| u.model_provider_profile_id == profile.id);
        let preferred_cred_id = self.gateway.settings.policy.preferred_keys.get(&profile.id);

        let credentials: Vec<ProviderCredentialView> = profile
            .credentials
            .iter()
            .map(|cred| {
                self.project_credential_view(
                    profile,
                    cred,
                    gateway_upstream,
                    preferred_cred_id,
                    now_ms,
                    locale,
                )
            })
            .collect();

        let default_wire = primary_wire_api(profile);
        let models: Vec<ProviderModelView> = profile
            .configured_models
            .iter()
            .map(|model| {
                let model_wire = model
                    .metadata
                    .iter()
                    .find(|m| m.key == "wireApi" || m.key == "wire_protocol_id")
                    .and_then(|m| ProviderModelWireApi::from_wire_protocol_id(&m.value));
                let effective_wire_api = model_wire.unwrap_or(default_wire);
                let reasoning_efforts = model
                    .capabilities
                    .reasoning_efforts
                    .as_ref()
                    .map(|re| re.declared_levels().map(|(level, _)| level).collect())
                    .unwrap_or_default();
                let reasoning_efforts_text = model
                    .capabilities
                    .reasoning_efforts
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default();
                let active_suggestion = self
                    .provider_model_edit_id
                    .as_deref()
                    .filter(|id| *id == model.id.as_str())
                    .and(self.model_capability_suggestion.as_ref());
                let catalog_suggested_efforts = active_suggestion
                    .and_then(|s| {
                        s.fields
                            .iter()
                            .find(|f| f.field == "reasoningEfforts")
                            .and_then(|f| {
                                vibex_core::ProviderModelReasoningEfforts::parse(&f.value)
                                    .ok()
                                    .flatten()
                            })
                    })
                    .map(|re| re.declared_levels().map(|(level, _)| level).collect())
                    .unwrap_or_default();
                let suggestions = active_suggestion
                    .map(|s| {
                        s.fields
                            .iter()
                            .filter(|f| f.field != "reasoningEfforts")
                            .filter_map(|f| {
                                let already_matches = match f.field.as_str() {
                                    "contextTokens" => {
                                        model.capabilities.context_tokens.map(|v| v.to_string())
                                            == Some(f.value.clone())
                                    }
                                    "outputTokens" => {
                                        model.capabilities.output_tokens.map(|v| v.to_string())
                                            == Some(f.value.clone())
                                    }
                                    "reasoning" => {
                                        model.capabilities.reasoning.map(|v| v.to_string())
                                            == Some(f.value.clone())
                                    }
                                    "imageInput" => {
                                        model.capabilities.image_input.map(|v| v.to_string())
                                            == Some(f.value.clone())
                                    }
                                    "pdfInput" => {
                                        model.capabilities.pdf_input.map(|v| v.to_string())
                                            == Some(f.value.clone())
                                    }
                                    "temperature" => {
                                        model.capabilities.temperature.map(|v| v.to_string())
                                            == Some(f.value.clone())
                                    }
                                    _ => return None,
                                };
                                if already_matches {
                                    return None;
                                }
                                let label = match f.field.as_str() {
                                    "contextTokens" => {
                                        locale.tr("Context window", "上下文窗口", "上下文視窗")
                                    }
                                    "outputTokens" => {
                                        locale.tr("Max output", "最大输出", "最大輸出")
                                    }
                                    "reasoning" => locale.tr("Reasoning", "推理", "推理"),
                                    "imageInput" => locale.tr("Images", "图片输入", "圖片輸入"),
                                    "pdfInput" => locale.tr("PDF", "PDF 输入", "PDF 輸入"),
                                    "temperature" => {
                                        locale.tr("Temperature", "温度参数", "溫度參數")
                                    }
                                    _ => return None,
                                };
                                Some(vibex_management_ui::ModelCapabilitySuggestionView {
                                    field_key: f.field.clone(),
                                    label: label.to_string(),
                                    summary: f.value.clone(),
                                    detail: s.approximate.then(|| {
                                        locale
                                            .tr("Approximate match", "近似匹配", "近似匹配")
                                            .to_string()
                                    }),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                ProviderModelView {
                    id: model.id.clone(),
                    display_name: model.display_name.clone(),
                    enabled: model.enabled,
                    is_default: profile.default_model_id.as_deref() == Some(model.id.as_str()),
                    wire_api: model_wire,
                    effective_wire_api,
                    reasoning: model.capabilities.reasoning,
                    reasoning_efforts,
                    reasoning_efforts_text,
                    catalog_suggested_efforts,
                    supports_image: model.capabilities.image_input,
                    supports_pdf: model.capabilities.pdf_input,
                    supports_temperature: model.capabilities.temperature,
                    context_tokens: model.capabilities.context_tokens.map(u64::from),
                    output_tokens: model.capabilities.output_tokens.map(u64::from),
                    suggestions,
                }
            })
            .collect();

        let form_seed = profile_to_form_seed(profile);

        let extra_body_parsed = ModelProviderExtraBody::for_request(&profile.metadata);
        let extra_body: Vec<ProviderExtraBodyRow> = extra_body_parsed
            .fields()
            .map(|(k, v)| ProviderExtraBodyRow {
                key: k.to_string(),
                value_json: serde_json::to_string(v).unwrap_or_else(|_| "null".to_string()),
            })
            .collect();

        let probing_endpoints = matches!(
            &self.mutation,
            Some(ManagementMutation::ProviderProbe(action))
                if action == &format!("endpoint-probe:{pid}")
        );
        let current_api_url = primary_api_endpoint(profile);
        let endpoint_probes: Vec<ProviderEndpointProbeView> =
            if self.provider_endpoint_probes_profile.as_ref() == Some(&profile.id) {
                self.provider_endpoint_probes
                    .as_deref()
                    .unwrap_or(&[])
                    .iter()
                    .map(|probe| ProviderEndpointProbeView {
                        is_current: probe.url.trim() == current_api_url.trim(),
                        url: probe.url.clone(),
                        ok: probe.status == AgentModelProviderTestStatus::Pass,
                        latency_ms: probe.latency_ms.and_then(|ms| u64::try_from(ms).ok()),
                        status_code: None,
                        detail: (!probe.message.trim().is_empty()).then(|| probe.message.clone()),
                    })
                    .collect()
            } else {
                Vec::new()
            };

        let overrides_json = serialize_provider_overrides_json(&profile.metadata);

        let testing = matches!(
            &self.mutation,
            Some(ManagementMutation::ProviderProbe(action))
                if action == &format!("shared-test:{pid}")
        );
        let fetching_models = matches!(
            &self.mutation,
            Some(ManagementMutation::ProviderProbe(action))
                if action == &format!("shared-models:{pid}")
        );

        let allow_insecure_tls_locked = provider_tls_override_locked(
            profile.metadata.catalog_id.as_deref(),
            profile.metadata.category.as_deref(),
        );

        ProviderDetailView {
            id: pid.clone(),
            display_name: profile.display_name.clone(),
            brand_identity: provider_brand_identity(profile),
            enabled: profile.status == ModelProviderProfileStatus::Enabled,
            favorite: self.provider_favorites.contains(&pid),
            route_groups_only: profile.metadata.only_through_route_groups,
            catalog_id: profile.metadata.catalog_id.clone(),
            category: profile.metadata.category.clone(),
            endpoint_url: current_api_url,
            model_count: profile.configured_models.len(),
            enabled_model_count: profile
                .configured_models
                .iter()
                .filter(|m| m.enabled)
                .count(),
            key_count: profile.credentials.len(),
            ready_key_count: profile
                .credentials
                .iter()
                .filter(|c| c.status == AgentCredentialStatus::Ready)
                .count(),
            health_tone: map_health_tone(health_status),
            health_label: health_label.to_string(),
            testing,
            test_result: None,
            fetching_models,
            traffic,
            agent_bindings,
            route_groups,
            credentials,
            models,
            form_seed,
            form_nonce: self.nsh.provider_form_nonce,
            auth_header_mode: profile
                .metadata
                .auth_header_mode
                .clone()
                .unwrap_or_else(|| "auto".to_string()),
            user_agent_mode: profile
                .metadata
                .user_agent_mode
                .clone()
                .unwrap_or_else(|| "default".to_string()),
            preselect_fetched_models: profile.metadata.auto_refresh_models,
            allow_insecure_tls: !allow_insecure_tls_locked && profile.metadata.tls_accept_invalid,
            allow_insecure_tls_locked,
            extra_body,
            probing_endpoints,
            endpoint_probes,
            overrides_json,
        }
    }

    fn build_provider_agent_bindings(
        &self,
        profile: &ModelProviderProfile,
    ) -> Vec<ProviderAgentBindingView> {
        let configurable = self.workspace_configurable_agents();
        configurable
            .into_iter()
            .map(|(agent_id, label)| {
                let bound = self.provider_bindings.iter().any(|b| {
                    b.agent_id.as_str() == agent_id
                        && b.model_provider_profile_id.as_ref() == Some(&profile.id)
                });
                let is_default = self.provider_bindings.iter().any(|b| {
                    b.agent_id.as_str() == agent_id
                        && b.model_provider_profile_id.as_ref() == Some(&profile.id)
                        && b.legacy_provider_profile_id.as_ref().is_some_and(|legacy| {
                            self.agent_profile_states.iter().any(|st| {
                                st.agent_id == agent_id
                                    && st.profile_id == legacy.as_str()
                                    && st.is_default
                            })
                        })
                });
                let total_sources = self.count_agent_model_sources(&agent_id);
                ProviderAgentBindingView {
                    brand_identity: agent_id.clone(),
                    agent_id,
                    label,
                    bound,
                    is_default,
                    is_sole_source: bound && total_sources <= 1,
                }
            })
            .collect()
    }

    fn build_route_group_agent_bindings(
        &self,
        route: &ModelRoute,
    ) -> Vec<ProviderAgentBindingView> {
        let configurable = self.workspace_configurable_agents();
        configurable
            .into_iter()
            .map(|(agent_id, label)| {
                let binding = self.agent_model_route_bindings.iter().find(|b| {
                    b.agent_id.as_str() == agent_id
                        && b.model_route_id == route.id
                        && b.deleted_at_ms.is_none()
                });
                let bound = binding.is_some();
                let is_default = binding.is_some_and(|b| b.is_default);
                let total_sources = self.count_agent_model_sources(&agent_id);
                ProviderAgentBindingView {
                    brand_identity: agent_id.clone(),
                    agent_id,
                    label,
                    bound,
                    is_default,
                    is_sole_source: bound && total_sources <= 1,
                }
            })
            .collect()
    }

    pub(super) fn count_agent_model_sources(&self, agent_id: &str) -> usize {
        let direct_providers: BTreeSet<&str> = self
            .provider_bindings
            .iter()
            .filter(|b| b.agent_id.as_str() == agent_id)
            .filter_map(|b| {
                b.model_provider_profile_id
                    .as_ref()
                    .map(|id| id.as_str())
                    .or_else(|| b.legacy_provider_profile_id.as_ref().map(|id| id.as_str()))
            })
            .collect();
        let route_groups: BTreeSet<&str> = self
            .agent_model_route_bindings
            .iter()
            .filter(|b| b.agent_id.as_str() == agent_id && b.deleted_at_ms.is_none())
            .map(|b| b.model_route_id.as_str())
            .collect();
        direct_providers.len() + route_groups.len()
    }

    fn project_credential_view(
        &self,
        profile: &ModelProviderProfile,
        cred: &vibex_core::ModelProviderCredentialReference,
        gateway_upstream: Option<&vibex_core::GatewayUpstreamSummary>,
        preferred_cred_id: Option<&vibex_core::RequestId>,
        now_ms: i64,
        locale: NshLocale,
    ) -> ProviderCredentialView {
        let key_id = cred.id.as_str().to_string();
        let profile_id = profile.id.as_str().to_string();
        let reveal_key = format!("{profile_id}:{key_id}");
        let revealed_secret = self.revealed_provider_keys.get(&reveal_key).cloned();
        let revealing = self.revealing_provider_key.as_deref() == Some(reveal_key.as_str());

        let gw_key =
            gateway_upstream.and_then(|u| u.keys.iter().find(|k| k.credential_id == cred.id));
        let key_state = gw_key.map(|k| k.state);
        let enabled = match key_state {
            Some(GatewayKeyState::Disabled) => false,
            Some(_) => true,
            None => cred.status == AgentCredentialStatus::Ready,
        };
        let preferred = preferred_cred_id == Some(&cred.id);
        let tokens_used = gw_key.map(|k| k.used_tokens).unwrap_or(0);

        let (status_tag, status_tone, cooldown_until_label) = match key_state {
            Some(GatewayKeyState::Ready) => (
                Some(locale.tr("Ready", "可用", "可用").to_string()),
                ProviderHealthTone::Pass,
                None,
            ),
            Some(GatewayKeyState::Cooling { until_ms, .. }) => {
                let cd =
                    until_ms.map(|u| format_cooldown_remaining(u.saturating_sub(now_ms), locale));
                (
                    Some(locale.tr("Cooling", "冷却中", "冷卻中").to_string()),
                    ProviderHealthTone::Warn,
                    cd,
                )
            }
            Some(GatewayKeyState::Invalid) => (
                Some(locale.tr("Invalid", "已失效", "已失效").to_string()),
                ProviderHealthTone::Fail,
                None,
            ),
            Some(GatewayKeyState::Disabled) => (
                Some(locale.tr("Disabled", "已停用", "已停用").to_string()),
                ProviderHealthTone::Skipped,
                None,
            ),
            None => match cred.status {
                AgentCredentialStatus::Ready => (
                    Some(locale.tr("Ready", "可用", "可用").to_string()),
                    ProviderHealthTone::Pass,
                    None,
                ),
                AgentCredentialStatus::Expired => (
                    Some(locale.tr("Expired", "已过期", "已過期").to_string()),
                    ProviderHealthTone::Fail,
                    None,
                ),
                AgentCredentialStatus::Missing => (
                    Some(locale.tr("Missing", "缺失", "缺失").to_string()),
                    ProviderHealthTone::Warn,
                    None,
                ),
                _ => (None, ProviderHealthTone::Unknown, None),
            },
        };

        let limits = self
            .gateway
            .settings
            .policy
            .account_limits
            .get(&cred.id)
            .or_else(|| gw_key.and_then(|k| k.limits.as_ref()));

        let mut scope_obj = serde_json::Map::new();
        if !cred.models.is_empty() {
            scope_obj.insert("models".to_string(), serde_json::json!(cred.models));
        }
        if let Some(proxy) = cred.proxy_url.as_deref().filter(|s| !s.trim().is_empty()) {
            scope_obj.insert("proxyUrl".to_string(), serde_json::json!(proxy));
        }
        let scope_proxy_json = if scope_obj.is_empty() {
            "{}".to_string()
        } else {
            serde_json::to_string_pretty(&serde_json::Value::Object(scope_obj))
                .unwrap_or_else(|_| "{}".to_string())
        };

        let testing = matches!(
            &self.mutation,
            Some(ManagementMutation::ProviderProbe(action))
                if action == &format!("key-test:{key_id}")
        );
        let proxy_testing = matches!(
            &self.mutation,
            Some(ManagementMutation::ProviderProbe(action))
                if action == &format!("key-proxy-test:{key_id}")
        );

        let has_value = super::provider_credential_has_value(cred);
        let can_reveal = super::provider_credential_can_reveal(cred);
        let masked_hint = if !has_value {
            locale.tr("Not configured", "未配置", "未設定").to_string()
        } else if !cred.masked_hint.trim().is_empty() {
            cred.masked_hint.clone()
        } else {
            "••••".to_string()
        };

        ProviderCredentialView {
            id: key_id,
            profile_id,
            display_name: (!cred.display_name.trim().is_empty()).then(|| cred.display_name.clone()),
            masked_hint,
            can_reveal,
            revealed_secret,
            revealing,
            enabled,
            preferred,
            tokens_used,
            status_tag,
            status_tone,
            key_state,
            cooldown_until_label,
            last_error: None,
            testing,
            test_result: None,
            max_concurrency: limits.and_then(|l| l.max_concurrency),
            max_rpm: limits.and_then(|l| l.max_rpm),
            scope_proxy_json,
            proxy_url_configured: cred
                .proxy_url
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
            proxy_testing,
            proxy_test_result: None,
        }
    }

    fn build_route_group_detail_view(
        &self,
        route: &ModelRoute,
        cutoff_ms: i64,
    ) -> RouteGroupDetailView {
        let route_id_str = route.id.as_str().to_string();
        let group_prefix = format!("group/{route_id_str}/");
        let traffic = collect_traffic_metrics(self.gateway_traffic_requests.iter().filter(|req| {
            req.created_at_ms >= cutoff_ms
                && (req.model_requested.starts_with(&group_prefix)
                    || vibex_core::route_group_model_ref(&req.model_requested)
                        .is_some_and(|parsed| parsed.group_id == route_id_str))
        }));

        let members: Vec<RouteGroupMemberView> = route
            .members
            .iter()
            .map(|member| {
                let provider = self
                    .providers
                    .iter()
                    .find(|p| p.id == member.model_provider_profile_id);
                let provider_name =
                    self.workspace_provider_label(&member.model_provider_profile_id, None);
                let provider_brand = provider
                    .map(provider_brand_identity)
                    .unwrap_or_else(|| provider_name.clone());
                let available = provider.is_some_and(|p| {
                    p.status == ModelProviderProfileStatus::Enabled
                        && p.configured_models
                            .iter()
                            .any(|m| m.id == member.model_id && m.enabled)
                });
                let reasoning_effort = member
                    .reasoning_effort
                    .as_deref()
                    .and_then(parse_reasoning_effort);
                RouteGroupMemberView {
                    provider_id: member.model_provider_profile_id.as_str().to_string(),
                    provider_name,
                    provider_brand,
                    model_id: member.model_id.clone(),
                    weight: member.weight,
                    reasoning_effort,
                    enabled: member.enabled,
                    available,
                }
            })
            .collect();

        let model_names = management_route_group_models(route, &self.providers);
        let agent_bindings = self.build_route_group_agent_bindings(route);

        let (token_limit_amount, token_limit_window) = match route.token_limit {
            Some(limit) => (limit.tokens.to_string(), limit.window),
            None => (String::new(), GatewayTokenWindow::Day),
        };

        let form_seed = RouteGroupFormSeed {
            editing_id: Some(route_id_str.clone()),
            display_name: route.display_name.clone(),
            strategy: route.strategy,
            pin_session: route.pin != GatewayPinScope::Off,
            auto_failover: route.failover != GatewayFailover::Ask,
            first_token_timeout_ms: route
                .first_token_timeout_ms
                .map(|v| v.to_string())
                .unwrap_or_default(),
            patience_ms: route.patience_ms.map(|v| v.to_string()).unwrap_or_default(),
            context_tokens: route
                .context_tokens
                .map(|v| v.to_string())
                .unwrap_or_default(),
            token_limit_amount,
            token_limit_window,
            hidden: route.unlists,
            use_as_sink: route.sink,
            members: members.clone(),
        };

        RouteGroupDetailView {
            id: route_id_str,
            display_name: route.display_name.clone(),
            enabled: route.status == RouteStatus::Enabled,
            hidden: route.unlists,
            strategy: route.strategy,
            enabled_member_count: members.iter().filter(|m| m.enabled).count(),
            total_member_count: members.len(),
            model_names,
            traffic,
            members,
            agent_bindings,
            form_seed,
            form_nonce: self.nsh.route_group_form_nonce,
        }
    }

    fn build_gateway_detail_view(
        &self,
        cutoff_ms: i64,
        now_ms: i64,
        locale: NshLocale,
    ) -> GatewayDetailView {
        let snapshot = &self.gateway;
        let (state_label, state_tone) = project_gateway_status(&snapshot.runtime.status, locale);
        let uptime_label = snapshot.runtime.started_at_ms.map(|started| {
            let secs = (now_ms.saturating_sub(started) / 1000).max(0);
            let hours = secs / 3600;
            let mins = (secs % 3600) / 60;
            if hours > 0 {
                format!("{hours}h {mins}m")
            } else {
                format!("{mins}m")
            }
        });

        let total_keys: usize = snapshot.upstreams.iter().map(|u| u.keys.len()).sum();
        let ready_keys = snapshot.ready_key_count();
        let route_group_count = snapshot
            .models
            .iter()
            .filter_map(|m| m.route_id.as_deref())
            .collect::<BTreeSet<_>>()
            .len();

        let window_requests: Vec<&vibex_core::GatewayRequestSummary> = self
            .gateway_traffic_requests
            .iter()
            .filter(|req| req.created_at_ms >= cutoff_ms)
            .collect();
        let traffic = collect_traffic_metrics(window_requests.iter().copied());

        // Top 5 Providers & Top 5 Models in active traffic window.
        let mut by_provider: BTreeMap<String, (usize, u64)> = BTreeMap::new();
        let mut by_model: BTreeMap<String, (usize, u64)> = BTreeMap::new();
        for req in &window_requests {
            let plabel = self
                .workspace_provider_label(&req.model_provider_profile_id, Some(&req.provider_name));
            let p_entry = by_provider.entry(plabel).or_insert((0, 0));
            p_entry.0 += 1;
            p_entry.1 = p_entry.1.saturating_add(req.total_tokens);

            let mlabel = self.workspace_requested_model_label(&req.model_requested);
            let m_entry = by_model.entry(mlabel).or_insert((0, 0));
            m_entry.0 += 1;
            m_entry.1 = m_entry.1.saturating_add(req.total_tokens);
        }
        let mut top_providers: Vec<RankedTrafficRowView> = by_provider
            .into_iter()
            .map(|(label, (requests, tokens))| RankedTrafficRowView {
                label,
                requests,
                tokens,
            })
            .collect();
        top_providers.sort_by(|a, b| {
            b.requests
                .cmp(&a.requests)
                .then_with(|| b.tokens.cmp(&a.tokens))
        });
        top_providers.truncate(5);

        let mut top_models: Vec<RankedTrafficRowView> = by_model
            .into_iter()
            .map(|(label, (requests, tokens))| RankedTrafficRowView {
                label,
                requests,
                tokens,
            })
            .collect();
        top_models.sort_by(|a, b| {
            b.requests
                .cmp(&a.requests)
                .then_with(|| b.tokens.cmp(&a.tokens))
        });
        top_models.truncate(5);

        // Static 3-column topology: Agents using route groups -> Gateway -> Upstream targets.
        let mut topology_agents = Vec::new();
        let mut seen_agents = BTreeSet::new();
        for binding in &self.agent_model_route_bindings {
            if binding.deleted_at_ms.is_none()
                && seen_agents.insert(binding.agent_id.as_str().to_string())
            {
                let id = binding.agent_id.as_str().to_string();
                let label = self.workspace_agent_label(&id);
                topology_agents.push((id.clone(), label, id));
            }
        }
        let topology_targets: Vec<(String, String, bool)> = snapshot
            .upstreams
            .iter()
            .map(|u| {
                let pid = u.model_provider_profile_id.as_str().to_string();
                let pname = self
                    .workspace_provider_label(&u.model_provider_profile_id, Some(&u.display_name));
                let healthy = u.keys.iter().any(|k| k.state.is_ready());
                (pid, pname, healthy)
            })
            .collect();

        // Served model groups.
        let mut served_map: BTreeMap<(Option<String>, String), Vec<String>> = BTreeMap::new();
        for model in &snapshot.models {
            let group_name = self.workspace_route_group_label(
                model.route_id.as_deref(),
                Some(model.provider_name.as_str()),
            );
            let model_label = self.workspace_served_model_label(&model.model_id);
            let entry = served_map
                .entry((model.route_id.clone(), group_name))
                .or_default();
            if !entry.contains(&model_label) {
                entry.push(model_label);
            }
        }
        let served_groups: Vec<GatewayServedGroupView> = served_map
            .into_iter()
            .map(|((route_id, group_name), models)| GatewayServedGroupView {
                route_id,
                group_name,
                models,
            })
            .collect();

        // Grouped upstream keys for Gateway Keys tab.
        let upstream_keys: Vec<GatewayUpstreamKeysView> = snapshot
            .upstreams
            .iter()
            .map(|upstream| {
                let profile = self
                    .providers
                    .iter()
                    .find(|p| p.id == upstream.model_provider_profile_id);
                let preferred_cred_id = snapshot
                    .settings
                    .policy
                    .preferred_keys
                    .get(&upstream.model_provider_profile_id);
                let keys = if let Some(profile) = profile {
                    profile
                        .credentials
                        .iter()
                        .map(|cred| {
                            self.project_credential_view(
                                profile,
                                cred,
                                Some(upstream),
                                preferred_cred_id,
                                now_ms,
                                locale,
                            )
                        })
                        .collect()
                } else {
                    upstream
                        .keys
                        .iter()
                        .map(|gw_key| {
                            let (status_tag, status_tone, cooldown_until_label) = match gw_key.state
                            {
                                GatewayKeyState::Ready => (
                                    Some(locale.tr("Ready", "可用", "可用").to_string()),
                                    ProviderHealthTone::Pass,
                                    None,
                                ),
                                GatewayKeyState::Cooling { until_ms, .. } => (
                                    Some(locale.tr("Cooling", "冷却中", "冷卻中").to_string()),
                                    ProviderHealthTone::Warn,
                                    until_ms.map(|u| {
                                        format_cooldown_remaining(u.saturating_sub(now_ms), locale)
                                    }),
                                ),
                                GatewayKeyState::Invalid => (
                                    Some(locale.tr("Invalid", "已失效", "已失效").to_string()),
                                    ProviderHealthTone::Fail,
                                    None,
                                ),
                                GatewayKeyState::Disabled => (
                                    Some(locale.tr("Disabled", "已停用", "已停用").to_string()),
                                    ProviderHealthTone::Skipped,
                                    None,
                                ),
                            };
                            ProviderCredentialView {
                                id: gw_key.credential_id.as_str().to_string(),
                                profile_id: upstream.model_provider_profile_id.as_str().to_string(),
                                display_name: (!gw_key.display_name.trim().is_empty())
                                    .then(|| gw_key.display_name.clone()),
                                masked_hint: if gw_key.masked_hint.trim().is_empty() {
                                    locale.tr("Not configured", "未配置", "未設定").to_string()
                                } else {
                                    gw_key.masked_hint.clone()
                                },
                                can_reveal: !gw_key.masked_hint.trim().is_empty(),
                                revealed_secret: None,
                                revealing: false,
                                enabled: gw_key.state != GatewayKeyState::Disabled,
                                preferred: preferred_cred_id == Some(&gw_key.credential_id),
                                tokens_used: gw_key.used_tokens,
                                status_tag,
                                status_tone,
                                key_state: Some(gw_key.state),
                                cooldown_until_label,
                                last_error: None,
                                testing: false,
                                test_result: None,
                                max_concurrency: gw_key
                                    .limits
                                    .as_ref()
                                    .and_then(|l| l.max_concurrency),
                                max_rpm: gw_key.limits.as_ref().and_then(|l| l.max_rpm),
                                scope_proxy_json: "{}".to_string(),
                                proxy_url_configured: gw_key.proxy_url.is_some(),
                                proxy_testing: false,
                                proxy_test_result: None,
                            }
                        })
                        .collect()
                };
                GatewayUpstreamKeysView {
                    provider_id: upstream.model_provider_profile_id.as_str().to_string(),
                    provider_name: self.workspace_provider_label(
                        &upstream.model_provider_profile_id,
                        Some(&upstream.display_name),
                    ),
                    provider_brand: profile
                        .map(provider_brand_identity)
                        .unwrap_or_else(|| upstream.display_name.clone()),
                    enabled: profile
                        .map(|p| p.status == ModelProviderProfileStatus::Enabled)
                        .unwrap_or(true),
                    keys,
                }
            })
            .collect();

        // Gateway settings projection.
        let policy = &snapshot.settings.policy;
        let (token_limit_amount, token_limit_window, has_token_limit) = match policy.token_limit {
            Some(limit) => (limit.tokens.to_string(), limit.window, true),
            None => (String::new(), GatewayTokenWindow::Day, false),
        };
        let settings = GatewaySettingsView {
            token_limit_amount,
            token_limit_window,
            has_token_limit,
            translate_openai_chat: policy.translate.openai_chat_completions,
            translate_openai_responses: policy.translate.openai_responses,
            translate_anthropic_messages: policy.translate.anthropic_messages,
            translate_google_gemini: policy.translate.google_generative_ai,
            error_rate_alert_pct: policy
                .error_rate_warn_percent
                .map(|v| v.to_string())
                .unwrap_or_default(),
            latency_alert_ms: policy
                .latency_warn_ms
                .map(|v| v.to_string())
                .unwrap_or_default(),
            connect_timeout_ms: policy
                .default_connect_timeout_ms
                .map(|v| v.to_string())
                .unwrap_or_default(),
            request_timeout_ms: policy
                .default_request_timeout_ms
                .map(|v| v.to_string())
                .unwrap_or_default(),
            stream_idle_timeout_ms: policy
                .default_stream_idle_timeout_ms
                .map(|v| v.to_string())
                .unwrap_or_default(),
            rate_limit_cooldown_ms: policy
                .cooldown_overrides_ms
                .get("rate")
                .map(|v| v.to_string())
                .unwrap_or_default(),
            upstream_error_cooldown_ms: policy
                .cooldown_overrides_ms
                .get("upstream")
                .map(|v| v.to_string())
                .unwrap_or_default(),
            proxy_error_cooldown_ms: policy
                .cooldown_overrides_ms
                .get("proxy")
                .map(|v| v.to_string())
                .unwrap_or_default(),
            nonce: self.nsh.gateway_settings_nonce,
        };

        GatewayDetailView {
            display_name: gateway_display_name(&snapshot.settings),
            enabled: policy.enabled,
            state_label,
            state_tone,
            base_url: snapshot.runtime.base_url(),
            uptime_label,
            ready_keys,
            total_keys,
            route_group_count,
            served_model_count: snapshot.models.len(),
            traffic,
            top_providers,
            top_models,
            topology: GatewayTopologyView {
                agents: topology_agents,
                targets: topology_targets,
            },
            served_groups,
            upstream_keys,
            settings,
        }
    }

    fn project_gateway_request_row(
        &self,
        req: &vibex_core::GatewayRequestSummary,
        locale: NshLocale,
    ) -> GatewayLiveRequestView {
        let agent_id = req.agent_id.clone().unwrap_or_else(|| "agent".to_string());
        let agent_label = self.workspace_agent_label(&agent_id);
        let requested_model_label = self.workspace_requested_model_label(&req.model_requested);
        let route_group_label = vibex_core::route_group_model_ref(&req.model_requested)
            .map(|p| self.workspace_route_group_label(Some(p.group_id), None));
        let answered_provider_name =
            self.workspace_provider_label(&req.model_provider_profile_id, Some(&req.provider_name));
        let answered_model_id = req
            .model_served
            .clone()
            .unwrap_or_else(|| self.workspace_served_model_label(&req.model_requested));
        let succeeded = matches!(
            req.outcome,
            GatewayRequestOutcome::Ok | GatewayRequestOutcome::Failover
        );

        let resolved_locale = match locale {
            NshLocale::ZhCn => super::ResolvedLocale::ZhCn,
            NshLocale::ZhTw => super::ResolvedLocale::ZhTw,
            _ => super::ResolvedLocale::En,
        };
        let error_code = super::gateway_request_error_code(req);
        let mut attempts = Vec::new();
        let mut error_message = None;
        if let Some(route) = req.route.as_ref() {
            for skipped in &route.skipped_members {
                let pname = self.workspace_provider_label(
                    &skipped.model_provider_profile_id,
                    skipped.provider_name.as_deref(),
                );
                let failure_label =
                    super::gateway_failure_text(skipped.failure, resolved_locale).to_string();
                attempts.push(GatewayRouteAttemptView {
                    provider_id: skipped.model_provider_profile_id.as_str().to_string(),
                    provider_name: pname,
                    model_id: answered_model_id.clone(),
                    succeeded: false,
                    status: None,
                    latency_ms: None,
                    error_reason: Some(failure_label.clone()),
                    failure_tag: Some(failure_label),
                });
            }
            for failed in &route.failed_attempts {
                let failure_label =
                    super::gateway_failure_text(failed.failure, resolved_locale).to_string();
                attempts.push(GatewayRouteAttemptView {
                    provider_id: req.model_provider_profile_id.as_str().to_string(),
                    provider_name: failed
                        .credential_name
                        .clone()
                        .unwrap_or_else(|| answered_provider_name.clone()),
                    model_id: answered_model_id.clone(),
                    succeeded: false,
                    status: None,
                    latency_ms: None,
                    error_reason: Some(failure_label.clone()),
                    failure_tag: Some(failure_label),
                });
            }
            error_message = match (error_code.as_deref(), route.error_message.as_deref()) {
                (Some(code), Some(msg)) if !msg.trim().is_empty() && !msg.contains(code) => {
                    Some(format!("{code} · {}", msg.trim()))
                }
                (Some(code), _) => Some(code.to_string()),
                (None, Some(msg)) if !msg.trim().is_empty() => Some(msg.trim().to_string()),
                _ => None,
            };
        } else if let Some(code) = error_code.clone() {
            error_message = Some(code);
        }
        attempts.push(GatewayRouteAttemptView {
            provider_id: req.model_provider_profile_id.as_str().to_string(),
            provider_name: answered_provider_name.clone(),
            model_id: answered_model_id.clone(),
            succeeded,
            status: req.status,
            latency_ms: req.latency_ms,
            error_reason: (!succeeded).then(|| error_message.clone()).flatten(),
            failure_tag: (!succeeded).then(|| {
                error_code.clone().unwrap_or_else(|| {
                    super::gateway_failure_text(
                        vibex_core::GatewayFailureKind::Other,
                        resolved_locale,
                    )
                    .to_string()
                })
            }),
        });

        let failover_count = if req.outcome == GatewayRequestOutcome::Failover {
            attempts.len().saturating_sub(1).max(1)
        } else {
            attempts
                .iter()
                .filter(|a| !a.succeeded)
                .count()
                .min(attempts.len().saturating_sub(1))
        };

        let tokens_per_sec = match (req.output_tokens, req.latency_ms) {
            (out, Some(ms)) if out > 0 && ms > 0 => {
                let tps = ((out as f64) * 1000.0 / (ms as f64)).round() as u32;
                (tps > 0).then_some(tps)
            }
            _ => None,
        };

        let time_label = chrono::DateTime::from_timestamp_millis(req.created_at_ms)
            .map(|utc| {
                utc.with_timezone(&chrono::Local)
                    .format("%H:%M:%S")
                    .to_string()
            })
            .unwrap_or_else(|| "--:--:--".to_string());

        GatewayLiveRequestView {
            id: req.request_id.as_str().to_string(),
            started_at_ms: req.created_at_ms,
            time_label,
            agent_id,
            agent_label,
            requested_model_label,
            route_group_label,
            answered_provider_id: (!req.model_provider_profile_id.as_str().is_empty())
                .then(|| req.model_provider_profile_id.as_str().to_string()),
            answered_provider_name,
            answered_model_id,
            succeeded,
            failover_count,
            status: req.status,
            latency_ms: req.latency_ms,
            ttft_ms: None,
            input_tokens: req.input_tokens,
            cached_tokens: req.cached_read_tokens,
            output_tokens: req.output_tokens,
            total_tokens: req.total_tokens,
            tokens_per_sec,
            error_message,
            attempts,
        }
    }
}

fn map_traffic_range(range: TrafficRange) -> TrafficRangeKind {
    match range {
        TrafficRange::Hour => TrafficRangeKind::OneHour,
        TrafficRange::Day => TrafficRangeKind::TwentyFourHours,
        TrafficRange::Week => TrafficRangeKind::SevenDays,
    }
}

fn map_health_tone(status: ProviderHealthStatus) -> ProviderHealthTone {
    match status {
        ProviderHealthStatus::Pass => ProviderHealthTone::Pass,
        ProviderHealthStatus::Warn => ProviderHealthTone::Warn,
        ProviderHealthStatus::Fail => ProviderHealthTone::Fail,
        ProviderHealthStatus::Skipped | ProviderHealthStatus::Unsupported => {
            ProviderHealthTone::Skipped
        }
        ProviderHealthStatus::Unknown => ProviderHealthTone::Unknown,
    }
}

fn project_gateway_status(
    status: &ModelGatewayStatus,
    locale: NshLocale,
) -> (String, ProviderHealthTone) {
    match status {
        ModelGatewayStatus::Running => (
            locale.tr("Running", "运行中", "執行中").to_string(),
            ProviderHealthTone::Pass,
        ),
        ModelGatewayStatus::Degraded => (
            locale.tr("Degraded", "降级", "降級").to_string(),
            ProviderHealthTone::Warn,
        ),
        ModelGatewayStatus::Starting => (
            locale.tr("Starting", "启动中", "啟動中").to_string(),
            ProviderHealthTone::Warn,
        ),
        ModelGatewayStatus::Unavailable => (
            locale.tr("Unavailable", "不可用", "不可用").to_string(),
            ProviderHealthTone::Fail,
        ),
        ModelGatewayStatus::Disabled => (
            locale.tr("Disabled", "已停用", "已停用").to_string(),
            ProviderHealthTone::Skipped,
        ),
    }
}

pub(super) fn join_brand_candidates(candidates: &[Option<&str>]) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for candidate in candidates.iter().flatten() {
        let trimmed = candidate.trim();
        if !trimmed.is_empty() && !parts.contains(&trimmed) {
            parts.push(trimmed);
        }
    }
    parts.join("|")
}

fn provider_brand_identity(profile: &ModelProviderProfile) -> String {
    join_brand_candidates(&[
        profile.metadata.catalog_id.as_deref(),
        profile.metadata.icon.as_deref(),
        profile.vendor_hint.as_deref(),
        Some(profile.display_name.as_str()),
    ])
}

fn primary_api_endpoint(profile: &ModelProviderProfile) -> String {
    profile
        .endpoints
        .iter()
        .find(|e| e.kind == ModelProviderEndpointKind::Api && e.wire_protocol_id.is_none())
        .or_else(|| {
            profile
                .endpoints
                .iter()
                .find(|e| e.kind == ModelProviderEndpointKind::Api)
        })
        .map(|e| e.url.clone())
        .unwrap_or_default()
}

fn explicit_wire_api(
    profile: &ModelProviderProfile,
    primary_model_id: Option<&str>,
) -> Option<ProviderModelWireApi> {
    if let Some(model_id) = primary_model_id
        && let Some(model) = profile.configured_models.iter().find(|m| m.id == model_id)
        && let Some(wire) = model
            .metadata
            .iter()
            .find(|m| m.key == "wireApi" || m.key == "wire_protocol_id")
            .and_then(|m| ProviderModelWireApi::from_wire_protocol_id(&m.value))
    {
        return Some(wire);
    }
    profile
        .endpoints
        .iter()
        .find(|e| e.kind == ModelProviderEndpointKind::Api && e.wire_protocol_id.is_some())
        .and_then(|e| e.wire_protocol_id.as_deref())
        .and_then(ProviderModelWireApi::from_wire_protocol_id)
}

fn primary_wire_api(profile: &ModelProviderProfile) -> ProviderModelWireApi {
    profile
        .endpoints
        .iter()
        .find(|e| e.kind == ModelProviderEndpointKind::Api)
        .and_then(|e| e.wire_protocol_id.as_deref())
        .and_then(ProviderModelWireApi::from_wire_protocol_id)
        .unwrap_or(ProviderModelWireApi::OpenaiChatCompletions)
}

fn preset_to_form_seed(preset: &ProviderPreset) -> ProviderFormSeed {
    let wire_api = preset
        .default_wire_api()
        .unwrap_or(ProviderModelWireApi::OpenaiChatCompletions);
    let base_url = preset
        .endpoint_for(wire_api)
        .or_else(|| preset.endpoints.values().next().map(String::as_str))
        .unwrap_or_default()
        .to_string();
    let protocol_urls: Vec<(ProviderModelWireApi, String)> = preset
        .endpoints
        .iter()
        .filter_map(|(proto, url)| {
            ProviderModelWireApi::from_wire_protocol_id(proto).map(|w| (w, url.clone()))
        })
        .collect();
    let region_id = preset.regions.first().map(|r| r.id.clone());
    ProviderFormSeed {
        preset_id: Some(preset.id.clone()),
        preset_display_name: Some(preset.display_name.clone()),
        region_id,
        display_name: preset.display_name.clone(),
        category: preset
            .category
            .clone()
            .filter(|c| !c.trim().is_empty())
            .unwrap_or_else(|| if preset.no_key { "local" } else { "vendor" }.to_string()),
        note: String::new(),
        website: preset.website.clone().unwrap_or_default(),
        wire_api,
        no_key: preset.no_key,
        signup_url: preset.keys_url.clone(),
        base_url,
        protocol_urls,
        models_url: String::new(),
        login_url: String::new(),
        proxy_url: String::new(),
        direct_connect: false,
        proxy_service: String::new(),
        headers_json: preset.header_override().unwrap_or_default(),
        catalog_id: preset.catalog_id.clone().unwrap_or_default(),
        icon: preset.icon.clone().unwrap_or_default(),
        route_groups_only: false,
        create_models: preset.models.clone(),
        create_default_model: preset.models.first().cloned().unwrap_or_default(),
    }
}

fn profile_to_form_seed(profile: &ModelProviderProfile) -> ProviderFormSeed {
    let base_url = primary_api_endpoint(profile);
    let wire_api = primary_wire_api(profile);
    let protocol_urls: Vec<(ProviderModelWireApi, String)> = profile
        .endpoints
        .iter()
        .filter(|e| e.kind == ModelProviderEndpointKind::Api)
        .filter_map(|e| {
            e.wire_protocol_id
                .as_deref()
                .and_then(ProviderModelWireApi::from_wire_protocol_id)
                .map(|w| (w, e.url.clone()))
        })
        .collect();
    let models_url = profile
        .endpoints
        .iter()
        .find(|e| e.kind == ModelProviderEndpointKind::ModelCatalog)
        .map(|e| e.url.clone())
        .unwrap_or_default();
    let login_url = profile
        .endpoints
        .iter()
        .find(|e| e.kind == ModelProviderEndpointKind::Auth)
        .map(|e| e.url.clone())
        .unwrap_or_default();
    let (proxy_url, direct_connect) = match &profile.proxy_policy {
        vibex_core::ModelProviderProxyPolicy::Endpoint(url) => (url.clone(), false),
        vibex_core::ModelProviderProxyPolicy::Disabled => (String::new(), true),
        vibex_core::ModelProviderProxyPolicy::InheritSystem => (String::new(), false),
    };
    let mut headers_map = serde_json::Map::new();
    for h in &profile.headers {
        // SecretReference headers are preserved directly on save by
        // `nsh_save_provider_form`; omitting them here avoids turning redacted
        // hints into duplicate literal headers.
        let value_str = match &h.value {
            ModelProviderHeaderValue::NonSecretLiteral(v) => v.clone(),
            ModelProviderHeaderValue::DynamicVariable(var) => format!("${{{}}}", var.id()),
            ModelProviderHeaderValue::SecretReference(_) => continue,
        };
        headers_map.insert(h.name.clone(), serde_json::Value::String(value_str));
    }
    let headers_json = if headers_map.is_empty() {
        String::new()
    } else {
        serde_json::to_string_pretty(&serde_json::Value::Object(headers_map)).unwrap_or_default()
    };

    ProviderFormSeed {
        preset_id: None,
        preset_display_name: None,
        region_id: None,
        display_name: profile.display_name.clone(),
        category: profile.metadata.category.clone().unwrap_or_default(),
        note: profile.metadata.note.clone().unwrap_or_default(),
        website: profile.metadata.website_url.clone().unwrap_or_default(),
        wire_api,
        no_key: profile.metadata.category.as_deref() == Some("local"),
        signup_url: None,
        base_url,
        protocol_urls,
        models_url,
        login_url,
        proxy_url,
        direct_connect,
        proxy_service: String::new(),
        headers_json,
        catalog_id: profile.metadata.catalog_id.clone().unwrap_or_default(),
        icon: profile.metadata.icon.clone().unwrap_or_default(),
        route_groups_only: profile.metadata.only_through_route_groups,
        create_models: profile
            .configured_models
            .iter()
            .map(|m| m.id.clone())
            .collect(),
        create_default_model: profile.default_model_id.clone().unwrap_or_default(),
    }
}

/// Serialize only the 8 editable Advanced Overrides fields into the exact JSON
/// shape expected by `nsh_save_provider_overrides_json`, including mapping
/// `modelAliases` as a `{ "alias": "upstream" }` object rather than an array.
pub(super) fn serialize_provider_overrides_json(
    metadata: &vibex_core::ModelProviderMetadata,
) -> String {
    let mut map = serde_json::Map::new();
    if let Some(mode) = metadata.auth_header_mode.as_deref() {
        map.insert("authHeaderMode".to_string(), serde_json::json!(mode));
    }
    if let Some(mode) = metadata.user_agent_mode.as_deref() {
        map.insert("userAgentMode".to_string(), serde_json::json!(mode));
    }
    if metadata.tls_accept_invalid {
        map.insert("tlsAcceptInvalid".to_string(), serde_json::json!(true));
    }
    if let Some(ms) = metadata.connect_timeout_ms {
        map.insert("connectTimeoutMs".to_string(), serde_json::json!(ms));
    }
    if let Some(ms) = metadata.request_timeout_ms {
        map.insert("requestTimeoutMs".to_string(), serde_json::json!(ms));
    }
    if let Some(ms) = metadata.stream_idle_timeout_ms {
        map.insert("streamIdleTimeoutMs".to_string(), serde_json::json!(ms));
    }
    if metadata.auto_refresh_models {
        map.insert("autoRefreshModels".to_string(), serde_json::json!(true));
    }
    if !metadata.model_aliases.is_empty() {
        let mut aliases = serde_json::Map::new();
        for entry in &metadata.model_aliases {
            aliases.insert(entry.alias.clone(), serde_json::json!(entry.upstream));
        }
        map.insert(
            "modelAliases".to_string(),
            serde_json::Value::Object(aliases),
        );
    }
    if map.is_empty() {
        "{}".to_string()
    } else {
        serde_json::to_string_pretty(&serde_json::Value::Object(map))
            .unwrap_or_else(|_| "{}".to_string())
    }
}

fn collect_traffic_metrics<'a>(
    requests: impl Iterator<Item = &'a vibex_core::GatewayRequestSummary>,
) -> TrafficMetricsView {
    let mut total = 0usize;
    let mut succeeded = 0usize;
    let mut tokens = 0u64;
    let mut input_tokens = 0u64;
    let mut cached_tokens = 0u64;
    let mut output_tokens = 0u64;
    let mut failovers = 0usize;
    let mut latencies: Vec<i64> = Vec::new();
    let mut error_counts: BTreeMap<u16, usize> = BTreeMap::new();

    for req in requests {
        total += 1;
        let is_ok = matches!(
            req.outcome,
            GatewayRequestOutcome::Ok | GatewayRequestOutcome::Failover
        );
        if is_ok {
            succeeded += 1;
        }
        if req.outcome == GatewayRequestOutcome::Failover {
            failovers += 1;
        }
        tokens = tokens.saturating_add(req.total_tokens);
        input_tokens = input_tokens.saturating_add(req.input_tokens);
        cached_tokens = cached_tokens.saturating_add(req.cached_read_tokens);
        output_tokens = output_tokens.saturating_add(req.output_tokens);
        if let Some(ms) = req.latency_ms {
            latencies.push(ms);
        }
        if !is_ok
            && let Some(code) = req.status
            && code >= 400
        {
            *error_counts.entry(code).or_insert(0) += 1;
        }
    }

    let p50_ms = nearest_rank_percentile(latencies.clone(), 0.5);
    let p95_ms = nearest_rank_percentile(latencies, 0.95);
    let top_error = error_counts.into_iter().max_by_key(|(_, count)| *count);

    TrafficMetricsView {
        total,
        succeeded,
        tokens,
        input_tokens,
        cached_tokens,
        output_tokens,
        failovers,
        p50_ms,
        p95_ms,
        top_error,
    }
}

fn format_cooldown_remaining(remaining_ms: i64, locale: NshLocale) -> String {
    let secs = (remaining_ms / 1000).max(0);
    if secs < 60 {
        locale.tr_fmt("{n}s", "{n} 秒", "{n} 秒", &[("n", secs.to_string())])
    } else {
        let mins = (secs + 59) / 60;
        locale.tr_fmt("{n}m", "{n} 分钟", "{n} 分鐘", &[("n", mins.to_string())])
    }
}

fn parse_reasoning_effort(raw: &str) -> Option<ProviderReasoningEffortLevel> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "off" | "none" => Some(ProviderReasoningEffortLevel::Off),
        "minimal" => Some(ProviderReasoningEffortLevel::Minimal),
        "low" => Some(ProviderReasoningEffortLevel::Low),
        "medium" => Some(ProviderReasoningEffortLevel::Medium),
        "high" => Some(ProviderReasoningEffortLevel::High),
        "xhigh" | "extra_high" => Some(ProviderReasoningEffortLevel::Xhigh),
        "max" => Some(ProviderReasoningEffortLevel::Max),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serialize_provider_overrides_json_projects_eight_fields_and_object_aliases() {
        let metadata = vibex_core::ModelProviderMetadata {
            auth_header_mode: Some("x-api-key".into()),
            user_agent_mode: Some("custom".into()),
            tls_accept_invalid: true,
            connect_timeout_ms: Some(5000),
            request_timeout_ms: Some(60000),
            stream_idle_timeout_ms: Some(30000),
            auto_refresh_models: true,
            model_aliases: vec![vibex_core::ProviderModelAlias {
                alias: "fast".into(),
                upstream: "gpt-4o-mini".into(),
            }],
            // Unrelated metadata fields must not leak into overrides JSON.
            note: Some("internal note".into()),
            catalog_id: Some("openai".into()),
            ..Default::default()
        };

        let json = serialize_provider_overrides_json(&metadata);
        let value: serde_json::Value = serde_json::from_str(&json).expect("valid overrides JSON");
        assert_eq!(value["authHeaderMode"], "x-api-key");
        assert_eq!(value["userAgentMode"], "custom");
        assert_eq!(value["tlsAcceptInvalid"], true);
        assert_eq!(value["connectTimeoutMs"], 5000);
        assert_eq!(value["requestTimeoutMs"], 60000);
        assert_eq!(value["streamIdleTimeoutMs"], 30000);
        assert_eq!(value["autoRefreshModels"], true);
        assert_eq!(value["modelAliases"]["fast"], "gpt-4o-mini");
        assert!(value.get("note").is_none());
        assert!(value.get("catalogId").is_none());
        assert!(value.get("catalog_id").is_none());
    }
}
