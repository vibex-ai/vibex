//! Root-layer borderless NSH modal for Agent "Add Configuration" (Picker) and
//! "Add / Edit Model Provider" (Form).
//!
//! Keeps the outer `modal_dialog_custom` shell mounted once per open session so
//! switching tabs, searching, picking presets, toggling protocol overrides,
//! fetching models, and editing per-model settings never flicker or tear down
//! focused inputs.

use std::collections::BTreeSet;
use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{
    GatewayTokenWindow, ProviderModelWireApi, ProviderReasoningEffortLevel, RouteStrategy,
};
use vibex_nsh_ui::{
    NshLocale, NshTheme, SegmentItem, anchored_menu_overlay, callout_banner, ghost_btn, icon_btn,
    icons, muted_pill, primary_btn, reorder_controls, search_bar,
    secondary_btn, secret_field, segmented_control, text_field, text_field_interactive,
    toggle_switch, tonal_tile, with_alpha,
};

use crate::{
    bridge::{
        AgentPickerProviderItem, AgentPickerRouteGroupItem, AgentProfileModalSubmit,
        AgentProfileModelItem, AgentProviderModalMode, AgentProviderModalTab,
        AgentProviderModalView, MAX_ROUTE_GROUP_MEMBERS, ManagementBridge, ManagementCommand,
        ManagementSnapshot, PresetCategoryKind, ProviderPresetView, RouteGroupFormSubmit,
        RouteGroupMemberSubmit, RouteGroupMemberView, RoutePaletteProviderView,
        RoutePaletteSuggestionView, RouteTemplateKind, format_compact_tokens,
        preset_matches_search, reasoning_effort_label, wire_api_short_label,
    },
    providers::{
        RouteGroupFormSignals,
        create::compact_preset_host,
        route_group::{add_suggestion_members, apply_route_template},
        strategy_description, strategy_label, token_window_label, ws_bare_provider_mark,
        ws_bare_provider_mark_named,
    },
};

const ROUTE_WEIGHT_CHOICES: [u32; 4] = [1, 2, 3, 5];

/// Active step shown inside the mounted Agent configuration modal shell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AgentModalStep {
    #[default]
    Picker,
    ProviderForm,
    CreateRouteGroup,
}

const CONTEXT_PRESETS: &[(u64, &str)] = &[
    (128_000, "128k"),
    (200_000, "200k"),
    (256_000, "256k"),
    (512_000, "512k"),
    (1_000_000, "1M"),
];

const OUTPUT_PRESETS: &[(u64, &str)] = &[
    (4_096, "4k"),
    (8_192, "8k"),
    (16_384, "16k"),
    (32_768, "32k"),
    (65_536, "64k"),
    (128_000, "128k"),
];

/// Local reactive Signals owned by the root-layer Agent Add/Edit Provider modal.
#[derive(Clone, Copy)]
pub struct AgentProviderModalLocalState {
    pub open: Signal<bool>,
    pub modal: Signal<Option<Arc<AgentProviderModalView>>>,
    pub synced_nonce: Signal<u64>,
    pub synced_fetched_nonce: Signal<u64>,
    pub secret_hydrated: Signal<bool>,
    // Navigation within the modal
    pub step: Signal<AgentModalStep>,
    pub from_picker: Signal<bool>,
    pub picker_tab: Signal<usize>,
    pub picker_search: Signal<String>,
    // Route Group creation draft (kept mounted cleanly inside the modal)
    pub rg_form: RouteGroupFormSignals,
    pub rg_name_error: Signal<Option<String>>,
    pub rg_palette_search: Signal<String>,
    pub rg_palette_collapsed: Signal<BTreeSet<String>>,
    pub rg_template_menu_open: Signal<bool>,
    // Form fields
    pub preset_id: Signal<Option<String>>,
    pub no_key: Signal<bool>,
    pub display_name: Signal<String>,
    pub note: Signal<String>,
    pub website_url: Signal<String>,
    pub base_url: Signal<String>,
    pub api_key: Signal<String>,
    pub api_key_revealed: Signal<bool>,
    pub api_key_dirty: Signal<bool>,
    pub secret_clear: Signal<bool>,
    pub protocol_base_urls: Signal<Vec<(ProviderModelWireApi, String)>>,
    pub protocol_advanced_open: Signal<bool>,
    pub headers: Signal<Vec<(String, String)>>,
    pub headers_open: Signal<bool>,
    // Models split pane
    pub models: Signal<Vec<AgentProfileModelItem>>,
    pub seed_models: Signal<Vec<AgentProfileModelItem>>,
    pub model_search: Signal<String>,
    pub selected_model_id: Signal<Option<String>>,
    pub selected_model_rev: Signal<u64>,
    pub custom_model_draft: Signal<String>,
    // Model settings input buffers (kept in sync with `selected_model_id`)
    pub sel_id_buf: Signal<String>,
    pub sel_display_name_buf: Signal<String>,
    pub sel_efforts_text_buf: Signal<String>,
    pub sel_context_buf: Signal<String>,
    pub sel_output_buf: Signal<String>,
    // Local validation feedback
    pub name_error: Signal<Option<String>>,
    pub local_error: Signal<Option<String>>,
}

impl AgentProviderModalLocalState {
    pub fn init() -> Self {
        Self {
            open: signal(false),
            modal: signal(None),
            synced_nonce: signal(0),
            synced_fetched_nonce: signal(0),
            secret_hydrated: signal(false),
            step: signal(AgentModalStep::Picker),
            from_picker: signal(false),
            picker_tab: signal(0),
            picker_search: signal(String::new()),
            rg_form: RouteGroupFormSignals::init(),
            rg_name_error: signal(None),
            rg_palette_search: signal(String::new()),
            rg_palette_collapsed: signal(BTreeSet::new()),
            rg_template_menu_open: signal(false),
            preset_id: signal(None),
            no_key: signal(false),
            display_name: signal(String::new()),
            note: signal(String::new()),
            website_url: signal(String::new()),
            base_url: signal(String::new()),
            api_key: signal(String::new()),
            api_key_revealed: signal(false),
            api_key_dirty: signal(false),
            secret_clear: signal(false),
            protocol_base_urls: signal(Vec::new()),
            protocol_advanced_open: signal(false),
            headers: signal(Vec::new()),
            headers_open: signal(false),
            models: signal(Vec::new()),
            seed_models: signal(Vec::new()),
            model_search: signal(String::new()),
            selected_model_id: signal(None),
            selected_model_rev: signal(0),
            custom_model_draft: signal(String::new()),
            sel_id_buf: signal(String::new()),
            sel_display_name_buf: signal(String::new()),
            sel_efforts_text_buf: signal(String::new()),
            sel_context_buf: signal(String::new()),
            sel_output_buf: signal(String::new()),
            name_error: signal(None),
            local_error: signal(None),
        }
    }

    pub fn sync_from_snapshot(&self, snap: &ManagementSnapshot) {
        let Some(next) = snap.agent_provider_modal.clone() else {
            if self.open.get_untracked() {
                self.open.set(false);
            }
            if self.modal.get_untracked().is_some() {
                self.modal.set(None);
            }
            return;
        };

        let is_new_session =
            !self.open.get_untracked() || self.synced_nonce.get_untracked() != next.nonce;

        if is_new_session {
            self.synced_nonce.set(next.nonce);
            self.synced_fetched_nonce.set(next.fetched_nonce);
            self.step.set(match next.initial_mode {
                AgentProviderModalMode::Picker => AgentModalStep::Picker,
                AgentProviderModalMode::Form => AgentModalStep::ProviderForm,
                AgentProviderModalMode::CreateRouteGroup => AgentModalStep::CreateRouteGroup,
            });
            self.from_picker.set(false);
            self.reset_route_group_draft();
            self.picker_tab.set(match next.initial_tab {
                AgentProviderModalTab::Providers => 0,
                AgentProviderModalTab::RouteGroups => 1,
            });
            self.picker_search.set(String::new());
            self.preset_id.set(None);
            self.no_key.set(false);
            self.display_name.set(next.display_name.clone());
            self.note.set(next.note.clone());
            self.website_url.set(next.website_url.clone());
            self.base_url.set(
                next.fixed_endpoint
                    .clone()
                    .unwrap_or_else(|| next.base_url.clone()),
            );
            let initial_secret = next.secret_loaded.clone().unwrap_or_default();
            self.secret_hydrated.set(next.secret_loaded.is_some());
            self.api_key.set(initial_secret);
            self.api_key_revealed.set(false);
            self.api_key_dirty.set(false);
            self.secret_clear.set(false);
            let proto_urls =
                normalize_protocol_urls(&next.supported_wire_apis, &next.protocol_base_urls);
            let has_proto_overrides = proto_urls.iter().any(|(_, u)| !u.trim().is_empty());
            self.protocol_base_urls.set(proto_urls);
            self.protocol_advanced_open.set(has_proto_overrides);
            self.headers.set(next.headers.clone());
            self.headers_open.set(!next.headers.is_empty());
            self.models.set(next.configured_models.clone());
            self.seed_models.set(next.configured_models.clone());
            self.model_search.set(String::new());
            self.selected_model_id.set(None);
            self.custom_model_draft.set(String::new());
            self.name_error.set(None);
            self.local_error.set(None);
        } else {
            // Hydrate asynchronously loaded stored secret if user has not edited or cleared it.
            if !self.secret_hydrated.get_untracked()
                && !self.api_key_dirty.get_untracked()
                && !self.secret_clear.get_untracked()
                && let Some(secret) = next.secret_loaded.as_ref()
            {
                self.secret_hydrated.set(true);
                self.api_key.set(secret.clone());
            }

            // Merge newly fetched candidate models when `fetched_nonce` advances.
            if self.synced_fetched_nonce.get_untracked() != next.fetched_nonce {
                self.synced_fetched_nonce.set(next.fetched_nonce);
                if !next.fetched_models.is_empty() {
                    let mut current = self.models.get_untracked();
                    for candidate in &next.fetched_models {
                        if let Some(existing) = current.iter_mut().find(|m| m.id == candidate.id) {
                            if existing.context_tokens.is_none() {
                                existing.context_tokens = candidate.context_tokens;
                            }
                            if existing.output_tokens.is_none() {
                                existing.output_tokens = candidate.output_tokens;
                            }
                        } else {
                            current.push(candidate.clone());
                        }
                    }
                    self.models.set(current);
                }
            }
        }

        let changed = self
            .modal
            .get_untracked()
            .as_ref()
            .is_none_or(|prev| prev.as_ref() != next.as_ref());
        if changed {
            self.modal.set(Some(next));
        }
        if !self.open.get_untracked() {
            self.open.set(true);
        }
    }

    fn apply_preset(&self, preset: &ProviderPresetView, modal: &AgentProviderModalView) {
        let preferred_wire = modal
            .supported_wire_apis
            .iter()
            .copied()
            .find(|w| preset.endpoints.iter().any(|(pw, _)| pw == w))
            .unwrap_or(preset.wire_api);
        let chosen_base_url = preset
            .endpoints
            .iter()
            .find(|(pw, _)| *pw == preferred_wire)
            .map(|(_, url)| url.clone())
            .filter(|url| !url.trim().is_empty())
            .unwrap_or_else(|| preset.base_url.clone());

        self.preset_id.set(Some(preset.id.clone()));
        self.no_key.set(preset.no_key);
        self.display_name.set(preset.display_name.clone());
        self.note.set(preset.plan_note.clone().unwrap_or_default());
        self.website_url
            .set(preset.website.clone().unwrap_or_default());
        self.base_url
            .set(modal.fixed_endpoint.clone().unwrap_or(chosen_base_url));
        self.api_key.set(String::new());
        self.api_key_revealed.set(false);
        self.api_key_dirty.set(false);
        self.secret_clear.set(false);
        let proto_urls = normalize_protocol_urls(&modal.supported_wire_apis, &preset.endpoints);
        self.protocol_base_urls.set(proto_urls);
        self.protocol_advanced_open.set(false);
        self.headers.set(Vec::new());
        self.headers_open.set(false);

        let seeded_models: Vec<AgentProfileModelItem> = preset
            .models
            .iter()
            .map(|id| AgentProfileModelItem {
                id: id.clone(),
                display_name: None,
                configured: true,
                enabled: true,
                wire_api: modal
                    .supported_wire_apis
                    .contains(&preferred_wire)
                    .then_some(preferred_wire),
                reasoning: None,
                reasoning_efforts: Vec::new(),
                reasoning_efforts_text: String::new(),
                supports_image: None,
                supports_pdf: None,
                supports_temperature: None,
                context_tokens: None,
                output_tokens: None,
            })
            .collect();
        self.models.set(seeded_models.clone());
        self.seed_models.set(seeded_models);
        self.model_search.set(String::new());
        self.selected_model_id.set(None);
        self.custom_model_draft.set(String::new());
        self.name_error.set(None);
        self.local_error.set(None);
        self.from_picker.set(true);
        self.step.set(AgentModalStep::ProviderForm);
    }

    fn enter_custom_form(&self, modal: &AgentProviderModalView) {
        self.preset_id.set(None);
        self.no_key.set(false);
        self.display_name.set(String::new());
        self.note.set(String::new());
        self.website_url.set(String::new());
        self.base_url
            .set(modal.fixed_endpoint.clone().unwrap_or_default());
        self.api_key.set(String::new());
        self.api_key_revealed.set(false);
        self.api_key_dirty.set(false);
        self.secret_clear.set(false);
        self.protocol_base_urls
            .set(normalize_protocol_urls(&modal.supported_wire_apis, &[]));
        self.protocol_advanced_open.set(false);
        self.headers.set(Vec::new());
        self.headers_open.set(false);
        self.models.set(Vec::new());
        self.seed_models.set(Vec::new());
        self.model_search.set(String::new());
        self.selected_model_id.set(None);
        self.custom_model_draft.set(String::new());
        self.name_error.set(None);
        self.local_error.set(None);
        self.from_picker.set(true);
        self.step.set(AgentModalStep::ProviderForm);
    }

    fn reset_route_group_draft(&self) {
        self.rg_form.display_name.set(String::new());
        self.rg_form.strategy.set(RouteStrategy::Ordered);
        self.rg_form.pin_session.set(true);
        self.rg_form.auto_failover.set(true);
        self.rg_form.first_token_timeout_ms.set(String::new());
        self.rg_form.patience_ms.set(String::new());
        self.rg_form.context_tokens.set(String::new());
        self.rg_form.token_limit_amount.set(String::new());
        self.rg_form.token_limit_window.set(GatewayTokenWindow::Day);
        self.rg_form.hidden.set(false);
        self.rg_form.use_as_sink.set(false);
        self.rg_form.members.set(Vec::new());
        self.rg_form.error.set(None);
        self.rg_name_error.set(None);
        self.rg_palette_search.set(String::new());
        self.rg_palette_collapsed.set(BTreeSet::new());
        self.rg_template_menu_open.set(false);
    }

    fn enter_create_route_group(&self, from_picker: bool) {
        self.reset_route_group_draft();
        self.from_picker.set(from_picker);
        self.step.set(AgentModalStep::CreateRouteGroup);
    }

    fn select_model(&self, model_id: Option<String>) {
        if let Some(id) = model_id.as_deref()
            && let Some(item) = self.models.get_untracked().into_iter().find(|m| m.id == id)
        {
            self.sel_id_buf.set(item.id.clone());
            self.sel_display_name_buf
                .set(item.display_name.clone().unwrap_or_default());
            self.sel_efforts_text_buf
                .set(item.reasoning_efforts_text.clone());
            self.sel_context_buf.set(
                item.context_tokens
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
            );
            self.sel_output_buf.set(
                item.output_tokens
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
            );
        }
        self.selected_model_id.set(model_id);
        self.selected_model_rev
            .set(self.selected_model_rev.get_untracked().wrapping_add(1));
    }

    fn build_submit(&self, modal: &AgentProviderModalView) -> AgentProfileModalSubmit {
        let api_key = self.api_key.get_untracked().trim().to_string();
        let secret_edited = modal.secret_loaded.as_deref() != Some(api_key.as_str());
        let configured_models = self
            .models
            .get_untracked()
            .into_iter()
            .filter(|m| m.configured)
            .collect();
        AgentProfileModalSubmit {
            agent_id: modal.agent_id.clone(),
            editing_profile_id: modal.editing_profile_id.clone(),
            preset_id: self.preset_id.get_untracked(),
            no_key: self.no_key.get_untracked(),
            display_name: self.display_name.get_untracked().trim().to_string(),
            note: self.note.get_untracked().trim().to_string(),
            website_url: self.website_url.get_untracked().trim().to_string(),
            base_url: modal
                .fixed_endpoint
                .clone()
                .unwrap_or_else(|| self.base_url.get_untracked().trim().to_string()),
            api_key,
            secret_edited,
            secret_clear: self.secret_clear.get_untracked(),
            protocol_base_urls: self.protocol_base_urls.get_untracked(),
            headers: self.headers.get_untracked(),
            detected_wire_api: modal.detected_wire_api,
            configured_models,
        }
    }
}

fn normalize_protocol_urls(
    supported: &[ProviderModelWireApi],
    existing: &[(ProviderModelWireApi, String)],
) -> Vec<(ProviderModelWireApi, String)> {
    let list: Vec<ProviderModelWireApi> = if supported.is_empty() {
        ProviderModelWireApi::ALL.to_vec()
    } else {
        supported.to_vec()
    };
    list.into_iter()
        .map(|wire| {
            let url = existing
                .iter()
                .find(|(w, _)| *w == wire)
                .map(|(_, u)| u.clone())
                .unwrap_or_default();
            (wire, url)
        })
        .collect()
}

fn parse_efforts_csv(raw: &str) -> Vec<ProviderReasoningEffortLevel> {
    let mut out = Vec::new();
    for part in raw.split([',', ';', '\n']) {
        let token = part.split('=').next().unwrap_or("").trim().to_lowercase();
        let parsed = match token.as_str() {
            "minimal" => Some(ProviderReasoningEffortLevel::Minimal),
            "low" => Some(ProviderReasoningEffortLevel::Low),
            "medium" => Some(ProviderReasoningEffortLevel::Medium),
            "high" => Some(ProviderReasoningEffortLevel::High),
            "xhigh" | "x-high" => Some(ProviderReasoningEffortLevel::Xhigh),
            "max" => Some(ProviderReasoningEffortLevel::Max),
            _ => None,
        };
        if let Some(level) = parsed
            && !out.contains(&level)
        {
            out.push(level);
        }
    }
    out
}

/// Render the root-layer NSH Agent Add Configuration / Edit Model Provider /
/// Create Route Group modal.
pub fn render_agent_provider_modal(
    local: AgentProviderModalLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let title_el = dynamic(move || {
        let step = local.step.get();
        let editing = local
            .modal
            .get()
            .is_some_and(|m| m.editing_profile_id.is_some());
        let title = match step {
            AgentModalStep::Picker => locale.tr("Add Configuration", "添加配置", "新增設定"),
            AgentModalStep::ProviderForm if editing => {
                locale.tr("Edit Model Provider", "编辑模型供应商", "編輯模型供應商")
            }
            AgentModalStep::ProviderForm => {
                locale.tr("Add Model Provider", "添加模型供应商", "新增模型供應商")
            }
            AgentModalStep::CreateRouteGroup => {
                locale.tr("New route group", "新建路由组", "新增路由組")
            }
        };
        text(title)
            .text_size(px(15.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg)
            .truncate()
            .into_element()
    })
    .into_element();

    let b_body = bridge.clone();
    let body = dynamic(move || match local.step.get() {
        AgentModalStep::Picker => render_picker_step(local, locale, theme, b_body.clone()),
        AgentModalStep::ProviderForm => render_form_step(local, locale, theme, b_body.clone()),
        AgentModalStep::CreateRouteGroup => render_create_route_group_step(local, locale, theme),
    })
    .into_element();

    let b_footer = bridge.clone();
    let footer_el = dynamic(move || match local.step.get() {
        AgentModalStep::Picker => view().size(px(0.0)).into_element(),
        AgentModalStep::ProviderForm => render_form_footer(local, locale, theme, b_footer.clone()),
        AgentModalStep::CreateRouteGroup => {
            render_create_route_group_footer(local, locale, theme, b_footer.clone())
        }
    })
    .into_element();

    let b_close = bridge.clone();
    let b_escape = bridge;
    vibex_nsh_ui::controls::overlays::modal_dialog_custom_with_escape(
        title_el,
        900.0,
        body,
        Some(footer_el),
        theme,
        move || {
            local.rg_template_menu_open.set(false);
            b_close.send(ManagementCommand::CloseAgentProviderModal)
        },
        move || {
            if local.rg_template_menu_open.get_untracked() {
                local.rg_template_menu_open.set(false);
                return;
            }
            let (saving, updating) = local.modal.with_untracked(|m| {
                m.as_ref()
                    .map(|v| (v.saving, v.editing_profile_id.is_some()))
                    .unwrap_or((false, false))
            });
            if saving {
                return;
            }
            let can_step_back = local.from_picker.get_untracked()
                && match local.step.get_untracked() {
                    AgentModalStep::ProviderForm => !updating,
                    AgentModalStep::CreateRouteGroup => true,
                    AgentModalStep::Picker => false,
                };
            if can_step_back {
                local.from_picker.set(false);
                local.step.set(AgentModalStep::Picker);
                return;
            }
            b_escape.send(ManagementCommand::CloseAgentProviderModal);
        },
    )
}

// ── Step A: Picker (`添加配置`) ──────────────────────────────────────────────

fn render_picker_step(
    local: AgentProviderModalLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let tabs_bar = dynamic(move || {
        let tab = local.picker_tab.get();
        let (providers_count, routes_count) = local
            .modal
            .get()
            .map(|m| (m.existing_providers.len(), m.route_groups.len()))
            .unwrap_or((0, 0));

        let tab_pill =
            |idx: usize, icon: nsh_core::element::ImageSrc, label: &'static str, count: usize| {
                let active = tab == idx;
                button()
                    .on_press(move || {
                        if local.picker_tab.get_untracked() != idx {
                            local.picker_tab.set(idx);
                            local.picker_search.set(String::new());
                        }
                    })
                    .flex_1()
                    .h(px(32.0))
                    .px(px(12.0))
                    .rounded(px(8.0))
                    .bg(if active {
                        theme.surface_card
                    } else {
                        with_alpha(theme.surface_card, 0.0)
                    })
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .child(svg(icon).size(px(14.0)).text_color(if active {
                        theme.fg
                    } else {
                        theme.fg_muted
                    }))
                    .child(
                        text(label)
                            .text_size(px(12.5))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if active { theme.fg } else { theme.fg_secondary }),
                    )
                    .child(
                        text(count.to_string())
                            .text_size(px(11.5))
                            .tabular_nums()
                            .text_color(theme.fg_muted),
                    )
            };

        view()
            .w_full()
            .p(px(3.0))
            .rounded(px(10.0))
            .bg(theme.nested_tile_bg())
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(tab_pill(
                0,
                icons::database(),
                locale.tr("Providers", "供应商", "供應商"),
                providers_count,
            ))
            .child(tab_pill(
                1,
                icons::route(),
                locale.tr("Route groups", "路由组", "路由組"),
                routes_count,
            ))
            .into_element()
    });

    // Keep the search input stably mounted across typing / backspace so focus
    // is never torn down while results filter below.
    let search_slot = search_bar(
        local.picker_search,
        locale.tr(
            "Search providers or route groups",
            "搜索供应商或路由组",
            "搜尋供應商或路由組",
        ),
        true,
        34.0,
        theme,
        move |v| local.picker_search.set(v),
    );

    let b_list = bridge;
    let results_list = dynamic(move || {
        let Some(modal) = local.modal.get() else {
            return view().size(px(0.0)).into_element();
        };
        let tab = local.picker_tab.get();
        let query = local.picker_search.get();
        let query_lc = query.trim().to_lowercase();

        if tab == 0 {
            render_picker_providers_body(
                &modal,
                &query,
                &query_lc,
                local,
                locale,
                theme,
                b_list.clone(),
            )
        } else {
            render_picker_routes_body(&modal, &query_lc, locale, theme, b_list.clone())
        }
    });

    let pinned_bottom = dynamic(move || {
        let Some(modal) = local.modal.get() else {
            return view().size(px(0.0)).into_element();
        };
        let tab = local.picker_tab.get();
        let busy = modal.saving || modal.testing || modal.fetching_models;

        if tab == 0 {
            let m_custom = modal.clone();
            view()
                .w_full()
                .flex_shrink_0()
                .pt(px(10.0))
                .border_t_1()
                .border_color(theme.divider_border)
                .child(
                    button()
                        .disabled(busy)
                        .on_press(move || local.enter_custom_form(&m_custom))
                        .w_full()
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(px(10.0))
                        .bg(theme.nested_tile_bg())
                        .hover(|s| s.bg(theme.card_hover_bg))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(10.0))
                                .min_w(px(0.0))
                                .flex_1()
                                .child(
                                    svg(icons::plus())
                                        .size(px(18.0))
                                        .text_color(theme.fg_secondary)
                                        .flex_shrink_0(),
                                )
                                .child(
                                    view()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .min_w(px(0.0))
                                        .flex_1()
                                        .child(
                                            text(locale.tr(
                                                "Custom provider",
                                                "自定义供应商",
                                                "自訂供應商",
                                            ))
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg)
                                            .truncate(),
                                        )
                                        .child(
                                            text(locale.tr(
                                                "Any OpenAI- or Anthropic-compatible endpoint",
                                                "任意兼容 OpenAI 或 Anthropic 的地址",
                                                "任意相容 OpenAI 或 Anthropic 的位址",
                                            ))
                                            .text_size(px(11.5))
                                            .text_color(theme.fg_muted)
                                            .truncate(),
                                        ),
                                ),
                        )
                        .child(
                            svg(icons::chevron_right())
                                .size(px(14.0))
                                .text_color(theme.fg_muted)
                                .flex_shrink_0(),
                        ),
                )
                .into_element()
        } else {
            view()
                .w_full()
                .flex_shrink_0()
                .pt(px(10.0))
                .border_t_1()
                .border_color(theme.divider_border)
                .child(
                    button()
                        .disabled(busy)
                        .on_press(move || {
                            local.enter_create_route_group(true);
                        })
                        .w_full()
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(px(10.0))
                        .bg(theme.nested_tile_bg())
                        .hover(|s| s.bg(theme.card_hover_bg))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(10.0))
                                .min_w(px(0.0))
                                .flex_1()
                                .child(
                                    svg(icons::plus())
                                        .size(px(18.0))
                                        .text_color(theme.fg_secondary)
                                        .flex_shrink_0(),
                                )
                                .child(
                                    view()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .min_w(px(0.0))
                                        .flex_1()
                                        .child(
                                            text(locale.tr(
                                                "New route group",
                                                "新建路由组",
                                                "新增路由組",
                                            ))
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.fg)
                                            .truncate(),
                                        )
                                        .child(
                                            text(locale.tr(
                                                "Combine models from multiple providers with failover and priority",
                                                "组合多个供应商模型，支持故障切换与优先级排序",
                                                "組合多個供應商模型，支援故障切換與優先權排序",
                                            ))
                                            .text_size(px(11.5))
                                            .text_color(theme.fg_muted)
                                            .truncate(),
                                        ),
                                ),
                        )
                        .child(
                            svg(icons::chevron_right())
                                .size(px(14.0))
                                .text_color(theme.fg_muted)
                                .flex_shrink_0(),
                        ),
                )
                .into_element()
        }
    });

    view()
        .w_full()
        .flex_col()
        .gap(px(12.0))
        .child(tabs_bar)
        .child(search_slot)
        .child(scroll().w_full().h(px(410.0)).child(results_list))
        .child(pinned_bottom)
        .into_element()
}

fn render_picker_providers_body(
    modal: &Arc<AgentProviderModalView>,
    query: &str,
    query_lc: &str,
    local: AgentProviderModalLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let matching_existing: Vec<&AgentPickerProviderItem> = modal
        .existing_providers
        .iter()
        .filter(|item| {
            query_lc.is_empty()
                || item.display_name.to_lowercase().contains(query_lc)
                || item.subtitle.to_lowercase().contains(query_lc)
        })
        .collect();

    let matching_presets: Vec<&ProviderPresetView> = modal
        .presets
        .iter()
        .filter(|pr| preset_matches_search(pr, query))
        .collect();

    let mut col = view().w_full().flex_col().gap(px(16.0)).pr(px(4.0));

    if !matching_existing.is_empty() {
        let mut section = view()
            .w_full()
            .flex_col()
            .gap(px(8.0))
            .child(picker_section_heading(
                icons::database(),
                locale.tr("Configured providers", "已配置的供应商", "已設定的供應商"),
                matching_existing.len(),
                theme,
            ));

        section = section.child(two_column_rows(
            matching_existing
                .iter()
                .map(|item| {
                    let b_bind = bridge.clone();
                    let aid = modal.agent_id.clone();
                    let pid = item.id.clone();
                    let in_use = item.in_use;
                    button()
                        .disabled(in_use)
                        .on_press(move || {
                            b_bind.send(ManagementCommand::BindAgentExistingProvider {
                                agent_id: aid.clone(),
                                shared_provider_id: pid.clone(),
                            });
                        })
                        .w_full()
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(px(10.0))
                        .bg(if in_use {
                            with_alpha(theme.nested_tile_bg(), 0.72)
                        } else {
                            theme.nested_tile_bg()
                        })
                        .hover(move |s| if in_use { s } else { s.bg(theme.card_hover_bg) })
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            view()
                                .size(px(24.0))
                                .flex_shrink_0()
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .child(ws_bare_provider_mark(&item.brand_identity, 20.0, theme)),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    text(item.display_name.clone())
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(
                                    text(item.subtitle.clone())
                                        .text_size(px(11.5))
                                        .text_color(theme.fg_muted)
                                        .truncate(),
                                ),
                        )
                        .child(
                            svg(if in_use {
                                icons::check()
                            } else {
                                icons::chevron_right()
                            })
                            .size(px(14.0))
                            .text_color(if in_use {
                                theme.success
                            } else {
                                theme.fg_muted
                            })
                            .flex_shrink_0(),
                        )
                        .into_element()
                })
                .collect(),
        ));
        col = col.child(section);
    }

    let categories = [
        (
            PresetCategoryKind::Vendor,
            icons::network(),
            locale.tr("Providers", "供应商", "供應商"),
        ),
        (
            PresetCategoryKind::Relay,
            icons::route(),
            locale.tr("Relays", "中转", "中轉"),
        ),
        (
            PresetCategoryKind::Local,
            icons::server(),
            locale.tr("Local", "本机", "本機"),
        ),
        (
            PresetCategoryKind::UserDefined,
            icons::sparkles(),
            locale.tr("Templates", "模板", "範本"),
        ),
    ];

    let mut any_presets = false;
    for (cat, icon, label) in categories {
        let group: Vec<&ProviderPresetView> = matching_presets
            .iter()
            .copied()
            .filter(|pr| pr.category == cat)
            .collect();
        if group.is_empty() {
            continue;
        }
        any_presets = true;

        let mut section = view()
            .w_full()
            .flex_col()
            .gap(px(8.0))
            .child(picker_section_heading(icon, label, group.len(), theme));

        section = section.child(two_column_rows(
            group
                .into_iter()
                .map(|preset| {
                    let preset_cloned = preset.clone();
                    let modal_cloned = modal.clone();
                    let host = compact_preset_host(preset);
                    let badge_label = if preset.is_user_defined {
                        Some(locale.tr("Template", "模板", "範本"))
                    } else if preset.no_key {
                        Some(locale.tr("No key", "无需 Key", "無需 Key"))
                    } else if preset.plan_note.is_some() {
                        Some(locale.tr("Plan", "套餐", "方案"))
                    } else {
                        None
                    };

                    let mut title_row = view()
                        .w_full()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            text(preset.display_name.clone())
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg)
                                .truncate(),
                        );
                    if let Some(badge) = badge_label {
                        title_row = title_row.child(muted_pill(badge, false, theme));
                    }

                    button()
                        .on_press(move || local.apply_preset(&preset_cloned, &modal_cloned))
                        .w_full()
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(px(10.0))
                        .bg(theme.nested_tile_bg())
                        .hover(|s| s.bg(theme.card_hover_bg))
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            view()
                                .size(px(24.0))
                                .flex_shrink_0()
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .child(ws_bare_provider_mark_named(
                                    &preset.brand_identity,
                                    &preset.display_name,
                                    20.0,
                                    theme,
                                )),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(2.0))
                                .child(title_row)
                                .children((!host.is_empty()).then(|| {
                                    text(host)
                                        .text_size(px(11.5))
                                        .text_color(theme.fg_muted)
                                        .truncate()
                                })),
                        )
                        .child(
                            svg(icons::chevron_right())
                                .size(px(14.0))
                                .text_color(theme.fg_muted)
                                .flex_shrink_0(),
                        )
                        .into_element()
                })
                .collect(),
        ));
        col = col.child(section);
    }

    if matching_existing.is_empty() && !any_presets {
        col = col.child(
            view()
                .w_full()
                .py(px(40.0))
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .child(
                    text(locale.tr(
                        "No matching providers",
                        "没有匹配的供应商",
                        "沒有符合的供應商",
                    ))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary),
                )
                .child(
                    text(locale.tr(
                        "Try another keyword or choose Custom provider below.",
                        "可尝试其他关键词，或点击下方自定义供应商。",
                        "可嘗試其他關鍵字，或點擊下方自訂供應商。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                ),
        );
    }

    col.into_element()
}

fn render_picker_routes_body(
    modal: &Arc<AgentProviderModalView>,
    query_lc: &str,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let matching: Vec<&AgentPickerRouteGroupItem> = modal
        .route_groups
        .iter()
        .filter(|rg| {
            query_lc.is_empty()
                || rg.display_name.to_lowercase().contains(query_lc)
                || rg.subtitle.to_lowercase().contains(query_lc)
        })
        .collect();

    if matching.is_empty() {
        return view()
            .w_full()
            .py(px(48.0))
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .child(
                svg(icons::route())
                    .size(px(22.0))
                    .text_color(theme.fg_muted),
            )
            .child(
                text(locale.tr("No route groups yet", "暂无可用路由组", "暫無可用路由組"))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary),
            )
            .child(
                text(locale.tr(
                    "Create a route group below to combine models from multiple providers.",
                    "点击下方“新建路由组”组合多个供应商模型。",
                    "點擊下方「新增路由組」組合多個供應商模型。",
                ))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            )
            .into_element();
    }

    view()
        .w_full()
        .flex_col()
        .gap(px(8.0))
        .pr(px(4.0))
        .child(picker_section_heading(
            icons::route(),
            locale.tr("Available route groups", "可用路由组", "可用路由組"),
            matching.len(),
            theme,
        ))
        .child(two_column_rows(
            matching
                .into_iter()
                .map(|item| {
                    let b_bind = bridge.clone();
                    let aid = modal.agent_id.clone();
                    let rid = item.id.clone();
                    let in_use = item.in_use;
                    button()
                        .disabled(in_use)
                        .on_press(move || {
                            b_bind.send(ManagementCommand::BindAgentExistingRouteGroup {
                                agent_id: aid.clone(),
                                route_id: rid.clone(),
                            });
                        })
                        .w_full()
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(px(10.0))
                        .bg(if in_use {
                            with_alpha(theme.nested_tile_bg(), 0.72)
                        } else {
                            theme.nested_tile_bg()
                        })
                        .hover(move |s| if in_use { s } else { s.bg(theme.card_hover_bg) })
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            svg(icons::route())
                                .size(px(18.0))
                                .text_color(theme.primary)
                                .flex_shrink_0(),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    text(item.display_name.clone())
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(
                                    text(item.subtitle.clone())
                                        .text_size(px(11.5))
                                        .text_color(theme.fg_muted)
                                        .truncate(),
                                ),
                        )
                        .child(
                            svg(if in_use {
                                icons::check()
                            } else {
                                icons::chevron_right()
                            })
                            .size(px(14.0))
                            .text_color(if in_use {
                                theme.success
                            } else {
                                theme.fg_muted
                            })
                            .flex_shrink_0(),
                        )
                        .into_element()
                })
                .collect(),
        ))
        .into_element()
}

fn picker_section_heading(
    icon: nsh_core::element::ImageSrc,
    label: &'static str,
    count: usize,
    theme: NshTheme,
) -> AnyElement {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(svg(icon).size(px(13.5)).text_color(theme.fg_muted))
        .child(
            text(label)
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg_secondary),
        )
        .child(
            text(count.to_string())
                .text_size(px(11.5))
                .tabular_nums()
                .text_color(theme.fg_muted),
        )
        .into_element()
}

fn two_column_rows(items: Vec<AnyElement>) -> AnyElement {
    let mut rows = view().w_full().flex_col().gap(px(8.0));
    let mut iter = items.into_iter();
    while let Some(left) = iter.next() {
        let mut row = view()
            .w_full()
            .flex_row()
            .items_stretch()
            .gap(px(8.0))
            .child(view().flex_1().min_w(px(0.0)).child(left));
        if let Some(right) = iter.next() {
            row = row.child(view().flex_1().min_w(px(0.0)).child(right));
        } else {
            row = row.child(view().flex_1().min_w(px(0.0)));
        }
        rows = rows.child(row);
    }
    rows.into_element()
}

// ── Step B: Form (`编辑模型供应商` / `添加模型供应商`) ─────────────────────────

fn render_form_step(
    local: AgentProviderModalLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    // Error callout (reactive without remounting inputs)
    let error_banner = dynamic(move || {
        let err = local
            .local_error
            .get()
            .or_else(|| local.modal.get().and_then(|m| m.error.clone()));
        let Some(msg) = err else {
            return view().size(px(0.0)).into_element();
        };
        callout_banner(icons::alert_triangle(), msg, theme.danger, None, theme)
    });

    // Left top column: 基本信息 (stably mounted inputs!)
    let name_err_el = dynamic(move || {
        let Some(err) = local.name_error.get() else {
            return view().size(px(0.0)).into_element();
        };
        text(err)
            .text_size(px(11.5))
            .text_color(theme.danger)
            .into_element()
    });

    let left_identity = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .gap(px(10.0))
        .child(form_section_header(
            locale.tr("Basic info", "基本信息", "基本資訊"),
            theme,
        ))
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(4.0))
                .child(field_label(
                    locale.tr("Provider name", "供应商名称", "供應商名稱"),
                    theme,
                ))
                .child(text_field(
                    move || local.display_name.get(),
                    locale.tr(
                        "e.g. OpenAI, DeepSeek",
                        "例如 OpenAI、DeepSeek",
                        "例如 OpenAI、DeepSeek",
                    ),
                    false,
                    false,
                    true,
                    None,
                    theme,
                    move |v| {
                        local.display_name.set(v);
                        if local.name_error.get_untracked().is_some() {
                            local.name_error.set(None);
                        }
                    },
                ))
                .child(name_err_el),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(4.0))
                .child(field_label(locale.tr("Note", "备注", "備註"), theme))
                .child(text_field(
                    move || local.note.get(),
                    locale.tr("Note", "备注", "備註"),
                    false,
                    false,
                    true,
                    None,
                    theme,
                    move |v| local.note.set(v),
                )),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(4.0))
                .child(field_label(
                    locale.tr("Website URL", "官网链接", "官網連結"),
                    theme,
                ))
                .child(text_field(
                    move || local.website_url.get(),
                    "https://provider.example",
                    true,
                    false,
                    true,
                    None,
                    theme,
                    move |v| local.website_url.set(v),
                )),
        );

    // Right top column: 连接与凭证
    let api_key_block = render_api_key_section(local, locale, theme);
    let endpoint_block = render_endpoint_section(local, locale, theme);

    let right_connection = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .gap(px(10.0))
        .child(form_section_header(
            locale.tr("Connection & credentials", "连接与凭证", "連線與憑證"),
            theme,
        ))
        .child(api_key_block)
        .child(endpoint_block);

    let top_band = scroll().w_full().max_h(px(236.0)).child(
        view()
            .w_full()
            .flex_row()
            .items_start()
            .gap(px(16.0))
            .pr(px(4.0))
            .child(left_identity)
            .child(right_connection),
    );

    // Bottom split pane: 可选模型 (left) + 模型设置 (right)
    let shows_model = local.modal.get_untracked().is_none_or(|m| m.shows_model);
    let models_split = shows_model.then(|| {
        view()
            .w_full()
            .h(px(300.0))
            .flex_row()
            .items_stretch()
            .gap(px(12.0))
            .child(render_models_list_pane(local, locale, theme, bridge))
            .child(render_model_settings_pane(local, locale, theme))
    });

    view()
        .w_full()
        .flex_col()
        .gap(px(12.0))
        .child(error_banner)
        .child(top_band)
        .children(models_split)
        .into_element()
}

fn render_api_key_section(
    local: AgentProviderModalLocalState,
    locale: NshLocale,
    theme: NshTheme,
) -> AnyElement {
    let modal_opt = local.modal.get_untracked();
    let shows_api_key = modal_opt.as_ref().is_none_or(|m| m.shows_api_key);
    let non_key_title = modal_opt
        .as_ref()
        .and_then(|m| m.non_api_key_credential_title.clone());
    let non_key_detail = modal_opt
        .as_ref()
        .and_then(|m| m.non_api_key_credential_detail.clone());

    if !shows_api_key {
        return view()
            .w_full()
            .p(px(10.0))
            .rounded(px(8.0))
            .bg(theme.nested_tile_bg())
            .flex_col()
            .gap(px(3.0))
            .child(
                text(non_key_title.unwrap_or_else(|| {
                    locale
                        .tr("Automatic credential", "自动凭证", "自動憑證")
                        .to_string()
                }))
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg),
            )
            .children(
                non_key_detail
                    .map(|detail| text(detail).text_size(px(11.5)).text_color(theme.fg_muted)),
            )
            .into_element();
    }

    if local.no_key.get_untracked() {
        return view()
            .w_full()
            .p(px(10.0))
            .rounded(px(8.0))
            .bg(theme.nested_tile_bg())
            .child(
                text(locale.tr(
                    "This service runs locally and needs no API key.",
                    "本地服务，不需要 API Key。",
                    "本機服務，不需要 API Key。",
                ))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            )
            .into_element();
    }

    let header_row = dynamic(move || {
        let modal = local.modal.get();
        let configured = modal.as_ref().is_some_and(|m| m.secret_configured);
        let clearing = local.secret_clear.get();
        let mut left = view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(field_label("API Key", theme));
        if clearing {
            left = left.child(
                text(locale.tr("Will be cleared", "保存后清除", "儲存後清除"))
                    .text_size(px(11.5))
                    .text_color(theme.warning),
            );
        } else if configured {
            left = left.child(
                text(locale.tr("Saved", "已保存", "已儲存"))
                    .text_size(px(11.5))
                    .text_color(theme.success),
            );
        }

        let clear_btn = configured.then(|| {
            let loaded = modal.and_then(|m| m.secret_loaded.clone());
            ghost_btn(
                if clearing {
                    locale.tr("Keep stored key", "保留密钥", "保留密鑰")
                } else {
                    locale.tr("Clear", "清除", "清除")
                },
                None,
                false,
                false,
                22.0,
                theme,
                move || {
                    let next_clear = !local.secret_clear.get_untracked();
                    local.secret_clear.set(next_clear);
                    local.api_key_revealed.set(false);
                    if next_clear {
                        local.api_key.set(String::new());
                    } else if let Some(secret) = loaded.clone() {
                        local.api_key.set(secret);
                    }
                    local.api_key_dirty.set(true);
                },
            )
        });

        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(left)
            .children(clear_btn)
            .into_element()
    });

    let input_row = secret_field(
        move || local.api_key.get(),
        "sk-...",
        local.api_key_revealed,
        true,
        None,
        theme,
        move |v| {
            local.api_key.set(v);
            local.api_key_dirty.set(true);
            if local.secret_clear.get_untracked() {
                local.secret_clear.set(false);
            }
        },
        None,
    );

    let hint_row = dynamic(move || {
        let modal = local.modal.get();
        let configured = modal.as_ref().is_some_and(|m| m.secret_configured);
        let has_loaded = modal.as_ref().is_some_and(|m| m.secret_loaded.is_some());
        let clearing = local.secret_clear.get();
        let hint = if clearing {
            locale.tr(
                "Saving clears the stored key.",
                "保存后会清除已保存的密钥。",
                "儲存後會清除已儲存的密鑰。",
            )
        } else if configured && has_loaded {
            locale.tr(
                "A key is stored, hidden behind asterisks. Use the eye to reveal it, or type a new value to replace it.",
                "已保存密钥，默认用星号隐藏显示，点击右侧眼睛可显示明文；输入新值即可替换。",
                "已儲存密鑰，預設以星號隱藏顯示，點擊右側眼睛可顯示明文；輸入新值即可取代。",
            )
        } else if configured {
            locale.tr(
                "A key is stored. Leave this empty to keep it, or type a new value to replace it.",
                "已保存密钥。留空保持不变，输入新值即可替换。",
                "已儲存密鑰。留空保持不變，輸入新值即可取代。",
            )
        } else {
            locale.tr(
                "No key is stored yet.",
                "还没有保存密钥。",
                "還沒有儲存密鑰。",
            )
        };
        text(hint)
            .text_size(px(11.0))
            .line_height(px(15.5))
            .text_color(theme.fg_muted)
            .into_element()
    });

    view()
        .w_full()
        .flex_col()
        .gap(px(4.0))
        .child(header_row)
        .child(input_row)
        .child(hint_row)
        .into_element()
}

fn render_endpoint_section(
    local: AgentProviderModalLocalState,
    locale: NshLocale,
    theme: NshTheme,
) -> AnyElement {
    let fixed_endpoint = local
        .modal
        .get_untracked()
        .and_then(|m| m.fixed_endpoint.clone());

    let url_input: AnyElement = if let Some(fixed) = fixed_endpoint.clone() {
        view()
            .w_full()
            .h(px(32.0))
            .px(px(10.0))
            .rounded(px(8.0))
            .bg(theme.nested_tile_bg())
            .flex_row()
            .items_center()
            .child(
                text(fixed)
                    .font_family(SharedString::from("monospace"))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted)
                    .truncate(),
            )
            .into_element()
    } else {
        text_field(
            move || local.base_url.get(),
            "https://api.example.com/v1",
            true,
            false,
            true,
            None,
            theme,
            move |v| local.base_url.set(v),
        )
    };

    let proto_disclosure = fixed_endpoint.is_none().then(|| {
        dynamic(move || {
            let expanded = local.protocol_advanced_open.get();
            let urls = local.protocol_base_urls.get();
            let filled_count = urls.iter().filter(|(_, u)| !u.trim().is_empty()).count();

            let mut toggle = button()
                .on_press(move || {
                    local
                        .protocol_advanced_open
                        .set(!local.protocol_advanced_open.get_untracked());
                })
                .py(px(4.0))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    svg(if expanded {
                        icons::chevron_down()
                    } else {
                        icons::chevron_right()
                    })
                    .size(px(13.0))
                    .text_color(theme.fg_muted),
                )
                .child(
                    text(locale.tr(
                        "Set URLs per protocol",
                        "按协议分别设置地址",
                        "依協定分別設定位址",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_secondary),
                );
            if filled_count > 0 {
                toggle = toggle.child(muted_pill(filled_count.to_string(), false, theme));
            }

            let mut wrap = view().w_full().flex_col().gap(px(6.0)).child(toggle);
            if expanded {
                let mut list = view()
                    .w_full()
                    .pl(px(10.0))
                    .border_l_1()
                    .border_color(theme.divider_border)
                    .flex_col()
                    .gap(px(6.0));
                for (wire, _) in urls {
                    let w_read = wire;
                    let w_write = wire;
                    list = list.child(
                        view()
                            .w_full()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                text(wire_api_short_label(wire))
                                    .text_size(px(11.0))
                                    .text_color(theme.fg_muted),
                            )
                            .child(text_field(
                                move || {
                                    local
                                        .protocol_base_urls
                                        .get()
                                        .into_iter()
                                        .find(|(w, _)| *w == w_read)
                                        .map(|(_, u)| u)
                                        .unwrap_or_default()
                                },
                                "https://...",
                                true,
                                false,
                                true,
                                None,
                                theme,
                                move |val| {
                                    let mut next = local.protocol_base_urls.get_untracked();
                                    if let Some(entry) =
                                        next.iter_mut().find(|(w, _)| *w == w_write)
                                    {
                                        entry.1 = val;
                                    } else {
                                        next.push((w_write, val));
                                    }
                                    local.protocol_base_urls.set(next);
                                },
                            )),
                    );
                }
                wrap = wrap.child(list);
            }
            wrap.into_element()
        })
    });

    view()
        .w_full()
        .flex_col()
        .gap(px(4.0))
        .child(field_label(
            locale.tr(
                "Default API request URL",
                "默认 API 请求地址",
                "預設 API 請求位址",
            ),
            theme,
        ))
        .child(url_input)
        .children(proto_disclosure)
        .into_element()
}

// ── Bottom Left Pane: 可选模型 ────────────────────────────────────────────────

fn render_models_list_pane(
    local: AgentProviderModalLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let b_fetch = bridge;
    let header = dynamic(move || {
        let models = local.models.get();
        let configured_count = models.iter().filter(|m| m.configured).count();
        let total_count = models.len();
        let count_text = if total_count == configured_count {
            locale.tr_fmt(
                "{count} models",
                "{count} 个模型",
                "{count} 個模型",
                &[("count", configured_count.to_string())],
            )
        } else {
            locale.tr_fmt(
                "{selected}/{total} models",
                "已选 {selected}/{total} 个模型",
                "已選 {selected}/{total} 個模型",
                &[
                    ("selected", configured_count.to_string()),
                    ("total", total_count.to_string()),
                ],
            )
        };
        let modal = local.modal.get();
        let fetching = modal.as_ref().is_some_and(|m| m.fetching_models);
        let busy = modal
            .as_ref()
            .is_some_and(|m| m.saving || m.testing || m.detecting_apis || m.fetching_models);
        let b_send = b_fetch.clone();

        view()
            .w_full()
            .flex_shrink_0()
            .px(px(12.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(theme.divider_border)
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .min_w(px(0.0))
                    .child(
                        text(locale.tr("Available models", "可选模型", "可選模型"))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                    )
                    .child(
                        text(count_text)
                            .text_size(px(11.5))
                            .tabular_nums()
                            .text_color(theme.fg_muted)
                            .truncate(),
                    ),
            )
            .child(secondary_btn(
                if fetching {
                    locale.tr("Fetching…", "拉取中…", "擷取中…")
                } else {
                    locale.tr("Fetch models", "拉取模型", "擷取模型")
                },
                Some(icons::refresh()),
                busy,
                false,
                26.0,
                theme,
                move || {
                    if let Some(m) = local.modal.get_untracked() {
                        local.local_error.set(None);
                        b_send.send(ManagementCommand::FetchAgentProfileModalModels {
                            agent_id: m.agent_id.clone(),
                            editing_profile_id: m.editing_profile_id.clone(),
                            preset_id: local.preset_id.get_untracked(),
                            base_url: m.fixed_endpoint.clone().unwrap_or_else(|| {
                                local.base_url.get_untracked().trim().to_string()
                            }),
                            api_key: local.api_key.get_untracked().trim().to_string(),
                            protocol_base_urls: local.protocol_base_urls.get_untracked(),
                            headers: local.headers.get_untracked(),
                            configured_models: local
                                .models
                                .get_untracked()
                                .into_iter()
                                .filter(|item| item.configured)
                                .collect(),
                        });
                    }
                },
            ))
            .into_element()
    });

    let rows_list = dynamic(move || {
        let models = local.models.get();
        let selected_id = local.selected_model_id.get();
        let filter = local.model_search.get().trim().to_lowercase();

        let filtered: Vec<AgentProfileModelItem> = models
            .into_iter()
            .filter(|m| {
                filter.is_empty()
                    || m.id.to_lowercase().contains(&filter)
                    || m.display_name
                        .as_deref()
                        .is_some_and(|n| n.to_lowercase().contains(&filter))
            })
            .collect();

        if filtered.is_empty() {
            return view()
                .w_full()
                .py(px(36.0))
                .px(px(12.0))
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(4.0))
                .child(
                    text(locale.tr("No models yet", "还没有配置模型", "還沒有設定模型"))
                        .text_size(px(12.5))
                        .text_color(theme.fg_secondary),
                )
                .child(
                    text(locale.tr(
                        "Fetch models from the endpoint or add a custom model ID below.",
                        "可点击右上角拉取模型，或在下方手动添加模型 ID。",
                        "可點擊右上角擷取模型，或在下方手動新增模型 ID。",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                )
                .into_element();
        }

        let mut list = view().w_full().flex_col().gap(px(4.0)).p(px(8.0));
        for item in filtered {
            let is_sel = selected_id.as_deref() == Some(item.id.as_str());
            let checked = item.configured && item.enabled;
            let id_toggle = item.id.clone();
            let id_select = item.id.clone();
            let id_remove = item.id.clone();

            let title = item
                .display_name
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| item.id.clone());

            let mut sub_parts = Vec::new();
            if item
                .display_name
                .as_deref()
                .is_some_and(|n| !n.trim().is_empty() && n != item.id)
            {
                sub_parts.push(item.id.clone());
            }
            if let Some(ctx) = item.context_tokens {
                sub_parts.push(format!(
                    "{} {}",
                    locale.tr("Context", "上下文", "上下文"),
                    ctx
                ));
            }
            if let Some(wire) = item.wire_api {
                sub_parts.push(wire_api_short_label(wire).to_string());
            }
            if item.configured && !item.enabled {
                sub_parts.push(locale.tr("Disabled", "已停用", "已停用").to_string());
            }
            let subtitle = sub_parts.join(" · ");

            let row_bg = if is_sel {
                with_alpha(theme.primary, if theme.dark { 0.18 } else { 0.10 })
            } else {
                with_alpha(theme.surface_card, 0.0)
            };

            list = list.child(
                view()
                    .w_full()
                    .px(px(8.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .bg(row_bg)
                    .hover(move |s| if is_sel { s } else { s.bg(theme.card_hover_bg) })
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        button()
                            .on_press(move || {
                                let mut next = local.models.get_untracked();
                                let mut became_configured = false;
                                if let Some(entry) = next.iter_mut().find(|m| m.id == id_toggle) {
                                    if !entry.configured {
                                        entry.configured = true;
                                        entry.enabled = true;
                                        became_configured = true;
                                    } else {
                                        entry.enabled = !entry.enabled;
                                    }
                                }
                                local.models.set(next);
                                if became_configured
                                    && local.selected_model_id.get_untracked().as_deref()
                                        == Some(id_toggle.as_str())
                                {
                                    local.select_model(Some(id_toggle.clone()));
                                }
                            })
                            .size(px(16.0))
                            .rounded(px(4.0))
                            .bg(if checked {
                                theme.primary
                            } else {
                                with_alpha(theme.fg_muted, 0.24)
                            })
                            .flex_shrink_0()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .children(checked.then(|| {
                                svg(icons::check())
                                    .size(px(11.0))
                                    .text_color(theme.primary_fg)
                            })),
                    )
                    .child(
                        button()
                            .on_press(move || local.select_model(Some(id_select.clone())))
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_col()
                            .items_start()
                            .gap(px(2.0))
                            .child(
                                text(title)
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if item.configured {
                                        theme.fg
                                    } else {
                                        theme.fg_secondary
                                    })
                                    .truncate(),
                            )
                            .children((!subtitle.is_empty()).then(|| {
                                text(subtitle)
                                    .text_size(px(11.0))
                                    .text_color(theme.fg_muted)
                                    .truncate()
                            })),
                    )
                    .child(icon_btn(
                        icons::trash(),
                        24.0,
                        13.0,
                        theme.danger,
                        false,
                        theme,
                        move || {
                            let mut next = local.models.get_untracked();
                            next.retain(|m| m.id != id_remove);
                            local.models.set(next);
                            if local.selected_model_id.get_untracked().as_deref()
                                == Some(id_remove.as_str())
                            {
                                local.select_model(None);
                            }
                        },
                    )),
            );
        }
        list.into_element()
    });

    let add_custom_model = move || {
        let draft = local.custom_model_draft.get_untracked().trim().to_string();
        if draft.is_empty() {
            return;
        }
        let mut next = local.models.get_untracked();
        if let Some(existing) = next.iter_mut().find(|m| m.id == draft) {
            existing.configured = true;
            existing.enabled = true;
        } else {
            next.push(AgentProfileModelItem {
                id: draft.clone(),
                display_name: None,
                configured: true,
                enabled: true,
                wire_api: None,
                reasoning: None,
                reasoning_efforts: Vec::new(),
                reasoning_efforts_text: String::new(),
                supports_image: None,
                supports_pdf: None,
                supports_temperature: None,
                context_tokens: None,
                output_tokens: None,
            });
        }
        local.models.set(next);
        local.custom_model_draft.set(String::new());
        local.select_model(Some(draft));
    };

    let agent_owns_catalog = local
        .modal
        .get_untracked()
        .is_some_and(|m| m.agent_owns_catalog);

    let custom_band = (!agent_owns_catalog).then(|| {
        view()
            .w_full()
            .flex_shrink_0()
            .p(px(10.0))
            .border_t_1()
            .border_color(theme.divider_border)
            .flex_col()
            .gap(px(6.0))
            .child(field_label(
                locale.tr("Custom model", "自定义模型", "自訂模型"),
                theme,
            ))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(view().flex_1().min_w(px(0.0)).child(text_field_interactive(
                        move || local.custom_model_draft.get(),
                        locale.tr(
                            "e.g. deepseek-chat",
                            "例如 deepseek-chat",
                            "例如 deepseek-chat",
                        ),
                        true,
                        false,
                        true,
                        None,
                        false,
                        false,
                        theme,
                        move |v| local.custom_model_draft.set(v),
                        move |_| add_custom_model(),
                    )))
                    .child(secondary_btn(
                        locale.tr("Add", "添加", "新增"),
                        Some(icons::plus()),
                        false,
                        false,
                        32.0,
                        theme,
                        add_custom_model,
                    )),
            )
    });

    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .rounded(px(10.0))
        .bg(theme.nested_tile_bg())
        .border_1()
        .border_color(theme.card_border)
        .overflow_hidden()
        .flex_col()
        .child(header)
        .child(scroll().w_full().flex_1().min_h(px(0.0)).child(rows_list))
        .children(custom_band)
        .into_element()
}

// ── Bottom Right Pane: 模型设置 ───────────────────────────────────────────────

fn render_model_settings_pane(
    local: AgentProviderModalLocalState,
    locale: NshLocale,
    theme: NshTheme,
) -> AnyElement {
    let header = dynamic(move || {
        let sel_id = local.selected_model_id.get();
        let sel_title = sel_id.as_deref().and_then(|id| {
            local
                .models
                .get()
                .into_iter()
                .find(|m| m.id == id)
                .map(|m| {
                    m.display_name
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(m.id)
                })
        });

        view()
            .w_full()
            .flex_shrink_0()
            .px(px(12.0))
            .py(px(10.0))
            .border_b_1()
            .border_color(theme.divider_border)
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                text(locale.tr("Model settings", "模型设置", "模型設定"))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
            )
            .children(sel_title.map(|title| {
                text(title)
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted)
                    .truncate()
            }))
            .into_element()
    });

    // Only remount the settings editor when `selected_model_id` or its
    // configured state switches, so typing in Display Name / Context / Output
    // never drops focus.
    let body = dynamic(move || {
        let _rev = local.selected_model_rev.get();
        let sel_id = local.selected_model_id.get();
        let Some(model_id) = sel_id else {
            return view()
                .w_full()
                .h_full()
                .py(px(64.0))
                .px(px(16.0))
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(
                    svg(icons::inbox())
                        .size(px(22.0))
                        .text_color(theme.fg_muted),
                )
                .child(
                    text(locale.tr("No model selected", "未选择模型", "未選擇模型"))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                )
                .child(
                    text(locale.tr(
                        "Pick a model on the left to edit its settings.",
                        "在左侧点选模型，这里会显示它的设置。",
                        "在左側點選模型，這裡會顯示它的設定。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                )
                .into_element();
        };

        let models_snap = local.models.get_untracked();
        let Some(model) = models_snap.into_iter().find(|m| m.id == model_id) else {
            return view().size(px(0.0)).into_element();
        };

        if !model.configured {
            let add_id = model.id.clone();
            return view()
                .w_full()
                .py(px(56.0))
                .px(px(16.0))
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(
                    text(model.id.clone())
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "This Provider does not offer this model yet.",
                        "该供应商尚未提供这个模型。",
                        "該供應商尚未提供這個模型。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                )
                .child(secondary_btn(
                    locale.tr("Add this model", "添加该模型", "新增該模型"),
                    Some(icons::plus()),
                    false,
                    false,
                    30.0,
                    theme,
                    move || {
                        let mut next = local.models.get_untracked();
                        if let Some(entry) = next.iter_mut().find(|m| m.id == add_id) {
                            entry.configured = true;
                            entry.enabled = true;
                        }
                        local.models.set(next);
                        local.select_model(Some(add_id.clone()));
                    },
                ))
                .into_element();
        }

        let supported_wires = local
            .modal
            .get_untracked()
            .map(|m| m.supported_wire_apis.clone())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| ProviderModelWireApi::ALL.to_vec());

        let mid_name = model.id.clone();
        let mid_en = model.id.clone();
        let mid_wire = model.id.clone();
        let mid_reason = model.id.clone();
        let mid_caps = model.id.clone();
        let mid_ctx = model.id.clone();
        let mid_out = model.id.clone();
        let mid_reset = model.id.clone();

        let enabled_row = dynamic(move || {
            let enabled = local
                .models
                .get()
                .into_iter()
                .find(|m| m.id == mid_en)
                .is_some_and(|m| m.enabled);
            let target = mid_en.clone();
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(field_label(
                    locale.tr("Enabled", "启用该模型", "啟用該模型"),
                    theme,
                ))
                .child(toggle_switch(enabled, false, theme, move || {
                    update_model_in_place(local, &target, |m| m.enabled = !enabled);
                }))
                .into_element()
        });

        let wire_row = dynamic(move || {
            let cur_wire = local
                .models
                .get()
                .into_iter()
                .find(|m| m.id == mid_wire)
                .and_then(|m| m.wire_api);
            let mut chips = view().w_full().flex_row().flex_wrap().gap(px(6.0));
            let t_none = mid_wire.clone();
            chips = chips.child(chip_btn(
                locale.tr("Inherit", "继承默认", "繼承預設").to_string(),
                cur_wire.is_none(),
                theme,
                move || update_model_in_place(local, &t_none, |m| m.wire_api = None),
            ));
            for wire in &supported_wires {
                let w = *wire;
                let t_w = mid_wire.clone();
                chips = chips.child(chip_btn(
                    wire_api_short_label(w).to_string(),
                    cur_wire == Some(w),
                    theme,
                    move || update_model_in_place(local, &t_w, |m| m.wire_api = Some(w)),
                ));
            }
            view()
                .w_full()
                .flex_col()
                .gap(px(5.0))
                .child(field_label(
                    locale.tr("Wire protocol", "接口协议", "介面協定"),
                    theme,
                ))
                .child(chips)
                .into_element()
        });

        let reasoning_block = dynamic(move || {
            let cur = local.models.get().into_iter().find(|m| m.id == mid_reason);
            let reasoning_state = cur.as_ref().and_then(|m| m.reasoning);
            let efforts = cur
                .as_ref()
                .map(|m| m.reasoning_efforts.clone())
                .unwrap_or_default();
            let idx = match reasoning_state {
                None => 0,
                Some(true) => 1,
                Some(false) => 2,
            };
            let t_seg = mid_reason.clone();
            let mut col = view().w_full().flex_col().gap(px(6.0)).child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(field_label(
                        locale.tr("Reasoning", "支持思考 / 推理", "支援思考 / 推理"),
                        theme,
                    ))
                    .child(segmented_control(
                        vec![
                            SegmentItem::text(locale.tr("Auto", "自动", "自動")),
                            SegmentItem::text(locale.tr("Yes", "支持", "支援")),
                            SegmentItem::text(locale.tr("No", "不支持", "不支援")),
                        ],
                        idx,
                        true,
                        24.0,
                        false,
                        theme,
                        move |picked| {
                            let next_val = match picked {
                                0 => None,
                                1 => Some(true),
                                _ => Some(false),
                            };
                            update_model_in_place(local, &t_seg, |m| {
                                m.reasoning = next_val;
                                if next_val == Some(false) {
                                    m.reasoning_efforts.clear();
                                    m.reasoning_efforts_text.clear();
                                }
                            });
                            if next_val == Some(false) {
                                local.sel_efforts_text_buf.set(String::new());
                            }
                        },
                    )),
            );

            if reasoning_state != Some(false) {
                let mut effort_chips = view().flex_row().flex_wrap().gap(px(5.0));
                for level in ProviderReasoningEffortLevel::ALL {
                    let active = efforts.contains(&level);
                    let t_lv = mid_reason.clone();
                    effort_chips = effort_chips.child(chip_btn(
                        reasoning_effort_label(level).to_string(),
                        active,
                        theme,
                        move || {
                            let mut next_text = String::new();
                            update_model_in_place(local, &t_lv, |m| {
                                if let Some(pos) =
                                    m.reasoning_efforts.iter().position(|e| *e == level)
                                {
                                    m.reasoning_efforts.remove(pos);
                                } else {
                                    m.reasoning_efforts.push(level);
                                }
                                next_text = m
                                    .reasoning_efforts
                                    .iter()
                                    .map(|e| reasoning_effort_label(*e))
                                    .collect::<Vec<_>>()
                                    .join(", ");
                                m.reasoning_efforts_text = next_text.clone();
                            });
                            local.sel_efforts_text_buf.set(next_text);
                        },
                    ));
                }
                col = col.child(effort_chips);
            }
            col.into_element()
        });

        let caps_block = dynamic(move || {
            let cur = local.models.get().into_iter().find(|m| m.id == mid_caps);
            let img = cur.as_ref().and_then(|m| m.supports_image);
            let pdf = cur.as_ref().and_then(|m| m.supports_pdf);
            let temp = cur.as_ref().and_then(|m| m.supports_temperature);

            let t_img = mid_caps.clone();
            let t_pdf = mid_caps.clone();
            let t_temp = mid_caps.clone();

            view()
                .w_full()
                .flex_col()
                .gap(px(6.0))
                .child(tristate_row(
                    locale.tr("Image input", "图像输入", "影像輸入"),
                    img,
                    locale,
                    theme,
                    move |v| update_model_in_place(local, &t_img, |m| m.supports_image = v),
                ))
                .child(tristate_row(
                    locale.tr("PDF input", "PDF 输入", "PDF 輸入"),
                    pdf,
                    locale,
                    theme,
                    move |v| update_model_in_place(local, &t_pdf, |m| m.supports_pdf = v),
                ))
                .child(tristate_row(
                    locale.tr("Temperature", "温度参数", "溫度參數"),
                    temp,
                    locale,
                    theme,
                    move |v| update_model_in_place(local, &t_temp, |m| m.supports_temperature = v),
                ))
                .into_element()
        });

        let mid_ctx_chips = mid_ctx.clone();
        let mid_out_chips = mid_out.clone();

        let limits_block = view()
            .w_full()
            .flex_col()
            .gap(px(8.0))
            .child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(4.0))
                    .child(field_label(
                        locale.tr("Context tokens", "上下文长度", "上下文長度"),
                        theme,
                    ))
                    .child(text_field(
                        move || local.sel_context_buf.get(),
                        "128000",
                        true,
                        false,
                        true,
                        None,
                        theme,
                        move |v| {
                            let parsed = v.trim().parse::<u64>().ok().filter(|n| *n > 0);
                            local.sel_context_buf.set(v);
                            update_model_in_place(local, &mid_ctx, |m| m.context_tokens = parsed);
                        },
                    ))
                    .child(token_preset_row(CONTEXT_PRESETS, theme, move |val| {
                        local.sel_context_buf.set(val.to_string());
                        update_model_in_place(local, &mid_ctx_chips, |m| {
                            m.context_tokens = Some(val);
                        });
                    })),
            )
            .child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(4.0))
                    .child(field_label(
                        locale.tr("Max output tokens", "最大输出", "最大輸出"),
                        theme,
                    ))
                    .child(text_field(
                        move || local.sel_output_buf.get(),
                        "8192",
                        true,
                        false,
                        true,
                        None,
                        theme,
                        move |v| {
                            let parsed = v.trim().parse::<u64>().ok().filter(|n| *n > 0);
                            local.sel_output_buf.set(v);
                            update_model_in_place(local, &mid_out, |m| m.output_tokens = parsed);
                        },
                    ))
                    .child(token_preset_row(OUTPUT_PRESETS, theme, move |val| {
                        local.sel_output_buf.set(val.to_string());
                        update_model_in_place(local, &mid_out_chips, |m| {
                            m.output_tokens = Some(val);
                        });
                    })),
            );

        let mid_eff_in = model.id.clone();
        let efforts_csv_input = text_field(
            move || local.sel_efforts_text_buf.get(),
            "low, medium, high",
            true,
            false,
            true,
            None,
            theme,
            move |v| {
                let parsed = parse_efforts_csv(&v);
                local.sel_efforts_text_buf.set(v.clone());
                update_model_in_place(local, &mid_eff_in, |m| {
                    m.reasoning_efforts = parsed.clone();
                    m.reasoning_efforts_text = v.clone();
                });
            },
        );

        let reset_btn = view()
            .w_full()
            .pt(px(4.0))
            .flex_row()
            .justify_end()
            .child(ghost_btn(
                locale.tr("Revert this model", "丢弃该模型的修改", "捨棄該模型的修改"),
                None,
                false,
                false,
                26.0,
                theme,
                move || {
                    if let Some(orig) = local
                        .seed_models
                        .get_untracked()
                        .into_iter()
                        .find(|m| m.id == mid_reset)
                    {
                        update_model_in_place(local, &mid_reset, |m| *m = orig.clone());
                        local.select_model(Some(mid_reset.clone()));
                    }
                },
            ));

        view()
            .w_full()
            .p(px(12.0))
            .flex_col()
            .gap(px(10.0))
            .child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(4.0))
                    .child(field_label(
                        locale.tr("Display name", "显示名称", "顯示名稱"),
                        theme,
                    ))
                    .child(text_field(
                        move || local.sel_display_name_buf.get(),
                        model.id.clone(),
                        false,
                        false,
                        true,
                        None,
                        theme,
                        move |v| {
                            local.sel_display_name_buf.set(v.clone());
                            let trimmed = v.trim().to_string();
                            update_model_in_place(local, &mid_name, |m| {
                                m.display_name = (!trimmed.is_empty()).then_some(trimmed.clone());
                            });
                        },
                    )),
            )
            .child(enabled_row)
            .child(wire_row)
            .child(reasoning_block)
            .child(efforts_csv_input)
            .child(caps_block)
            .child(limits_block)
            .child(reset_btn)
            .into_element()
    });

    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .rounded(px(10.0))
        .bg(theme.nested_tile_bg())
        .border_1()
        .border_color(theme.card_border)
        .overflow_hidden()
        .flex_col()
        .child(header)
        .child(scroll().w_full().flex_1().min_h(px(0.0)).child(body))
        .into_element()
}

// ── Form Footer Bar ──────────────────────────────────────────────────────────

fn render_form_footer(
    local: AgentProviderModalLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let Some(modal) = local.modal.get() else {
        return view().size(px(0.0)).into_element();
    };
    let updating = modal.editing_profile_id.is_some();
    let saving = modal.saving;
    let testing = modal.testing;
    let detecting = modal.detecting_apis;
    let busy = saving || testing || detecting || modal.fetching_models;
    let cancel_disabled = saving;

    let mut left_group = view().flex_row().items_center().gap(px(8.0));
    if local.from_picker.get() && !updating {
        left_group = left_group.child(ghost_btn(
            locale.tr("Back", "返回", "返回"),
            Some(icons::chevron_left()),
            false,
            saving,
            30.0,
            theme,
            move || {
                local.local_error.set(None);
                local.name_error.set(None);
                local.from_picker.set(false);
                local.step.set(AgentModalStep::Picker);
            },
        ));
    }
    if let Some(shared_id) = modal.shared_profile_id.clone() {
        let b_global = bridge.clone();
        left_group = left_group.child(ghost_btn(
            locale.tr("All Provider settings", "全部供应商设置", "全部供應商設定"),
            Some(icons::settings_2()),
            false,
            cancel_disabled,
            30.0,
            theme,
            move || {
                b_global.send(ManagementCommand::OpenSharedProviderFromAgentModal {
                    shared_provider_id: shared_id.clone(),
                });
            },
        ));
    }

    let b_test = bridge.clone();
    let m_test = modal.clone();
    let mut right_group = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(secondary_btn(
            if testing {
                locale.tr("Testing…", "测试中…", "測試中…")
            } else {
                locale.tr("Test connection", "测试连接", "測試連線")
            },
            Some(icons::network()),
            busy,
            false,
            32.0,
            theme,
            move || {
                local.local_error.set(None);
                let submit = local.build_submit(&m_test);
                b_test.send(ManagementCommand::TestAgentProfileModalConnection(
                    Box::new(submit),
                ));
            },
        ));

    if !updating {
        let b_detect = bridge.clone();
        let m_detect = modal.clone();
        right_group = right_group.child(ghost_btn(
            if detecting {
                locale.tr("Detecting…", "检测中…", "偵測中…")
            } else {
                locale.tr("Detect APIs", "检测 API", "偵測 API")
            },
            None,
            false,
            busy,
            32.0,
            theme,
            move || {
                local.local_error.set(None);
                b_detect.send(ManagementCommand::DetectAgentProfileModalApis {
                    agent_id: m_detect.agent_id.clone(),
                    base_url: m_detect
                        .fixed_endpoint
                        .clone()
                        .unwrap_or_else(|| local.base_url.get_untracked().trim().to_string()),
                    api_key: local.api_key.get_untracked().trim().to_string(),
                    no_key: local.no_key.get_untracked(),
                    protocol_base_urls: local.protocol_base_urls.get_untracked(),
                    headers: local.headers.get_untracked(),
                });
            },
        ));
    }

    let b_cancel = bridge.clone();
    right_group = right_group.child(ghost_btn(
        locale.tr("Cancel", "取消", "取消"),
        None,
        false,
        cancel_disabled,
        32.0,
        theme,
        move || b_cancel.send(ManagementCommand::CloseAgentProviderModal),
    ));

    let b_save = bridge;
    let m_save = modal;
    right_group = right_group.child(primary_btn(
        if saving {
            locale.tr("Saving…", "保存中…", "儲存中…")
        } else if updating {
            locale.tr("Save changes", "保存修改", "儲存修改")
        } else {
            locale.tr("Add and verify", "添加并验证", "新增並驗證")
        },
        None,
        busy,
        32.0,
        theme,
        move || {
            let submit = local.build_submit(&m_save);
            if submit.display_name.is_empty() {
                local.name_error.set(Some(
                    locale
                        .tr(
                            "Provider name is required",
                            "请填写供应商名称",
                            "請填寫供應商名稱",
                        )
                        .to_string(),
                ));
                return;
            }
            local.name_error.set(None);
            local.local_error.set(None);
            b_save.send(ManagementCommand::SaveAgentProfileModal(Box::new(submit)));
        },
    ));

    view()
        .w_full()
        .flex_shrink_0()
        .px(px(20.0))
        .py(px(12.0))
        .border_t_1()
        .border_color(theme.divider_border)
        .bg(theme.footer_bg())
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(left_group)
        .child(right_group)
        .into_element()
}

// ── Step C: Create Route Group (`新建路由组`) ────────────────────────────────

fn render_create_route_group_step(
    local: AgentProviderModalLocalState,
    locale: NshLocale,
    theme: NshTheme,
) -> AnyElement {
    let form = local.rg_form;

    let error_banner = dynamic(move || {
        let err = form
            .error
            .get()
            .or_else(|| local.modal.get().and_then(|m| m.error.clone()));
        let Some(msg) = err else {
            return view().size(px(0.0)).into_element();
        };
        callout_banner(icons::alert_triangle(), msg, theme.danger, None, theme)
    });

    // ── Card 1: Name ─────────────────────────────────────────────────────
    let name_input = text_field(
        move || form.display_name.get(),
        locale.tr("Route group", "路由组", "路由組"),
        false,
        false,
        true,
        None,
        theme,
        move |v| {
            form.display_name.set(v);
            if local.rg_name_error.get_untracked().is_some() {
                local.rg_name_error.set(None);
            }
            if form.error.get_untracked().is_some() {
                form.error.set(None);
            }
        },
    );

    let name_error_line = dynamic(move || {
        let Some(err) = local.rg_name_error.get() else {
            return view().size(px(0.0)).into_element();
        };
        text(err)
            .text_size(px(11.5))
            .text_color(theme.danger)
            .into_element()
    });

    let name_card = rg_modal_card(theme)
        .child(
            text(locale.tr("Name", "名称", "名稱"))
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(6.0))
                .child(field_label(locale.tr("Name", "名称", "名稱"), theme))
                .child(name_input)
                .child(name_error_line)
                .child(
                    text(locale.tr(
                        "Agents ask for this name as if it were a model. Members may use different upstream models.",
                        "Agent 会把这个名称当作模型来请求；组内成员可以使用不同的上游模型。",
                        "Agent 會把這個名稱當作模型來請求；組內成員可以使用不同的上游模型。",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                ),
        );

    // ── Card 2: Members + Add Models Palette ─────────────────────────────
    let member_count_label = dynamic(move || {
        let count = form.members.get().len();
        text(locale.tr_fmt(
            "{count}/{max} members",
            "{count}/{max} 个成员",
            "{count}/{max} 個成員",
            &[
                ("count", count.to_string()),
                ("max", MAX_ROUTE_GROUP_MEMBERS.to_string()),
            ],
        ))
        .text_size(px(11.5))
        .tabular_nums()
        .text_color(theme.fg_muted)
        .into_element()
    });

    let members_list = dynamic(move || {
        let members = form.members.get();
        let strategy = form.strategy.get();
        let busy = local.modal.get().is_some_and(|m| m.saving);

        if members.is_empty() {
            return view()
                .w_full()
                .py(px(6.0))
                .child(
                    text(locale.tr(
                        "Pick at least one model below.",
                        "请在下方选择至少一个模型。",
                        "請在下方選擇至少一個模型。",
                    ))
                    .text_size(px(12.5))
                    .text_color(theme.fg_muted),
                )
                .into_element();
        }

        let count = members.len();
        let mut rows = view().w_full().flex_col().gap(px(6.0));
        for (idx, member) in members.into_iter().enumerate() {
            let current_weight = member.weight.max(1);
            let current_effort = member.reasoning_effort;
            let current_enabled = member.enabled;

            let move_btns = reorder_controls(
                idx > 0 && !busy,
                idx + 1 < count && !busy,
                false,
                theme,
                move || {
                    let mut list = form.members.get_untracked();
                    if idx > 0 && idx < list.len() {
                        list.swap(idx - 1, idx);
                        form.members.set(list);
                    }
                },
                move || {
                    let mut list = form.members.get_untracked();
                    if idx + 1 < list.len() {
                        list.swap(idx, idx + 1);
                        form.members.set(list);
                    }
                },
            );

            let top_line = view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .min_w(px(0.0))
                        .flex_1()
                        .child(
                            text(format!("#{}", idx + 1))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .tabular_nums()
                                .text_color(theme.fg_muted),
                        )
                        .child(move_btns)
                        .child(ws_bare_provider_mark(&member.provider_brand, 16.0, theme))
                        .child(
                            view()
                                .flex_col()
                                .min_w(px(0.0))
                                .flex_1()
                                .overflow_hidden()
                                .child(
                                    text(member.provider_name)
                                        .w_full()
                                        .min_w(px(0.0))
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(
                                    text(member.model_id)
                                        .w_full()
                                        .min_w(px(0.0))
                                        .text_size(px(11.5))
                                        .font_family("monospace")
                                        .text_color(theme.fg_muted)
                                        .truncate(),
                                ),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .flex_shrink_0()
                        .child(toggle_switch(current_enabled, busy, theme, move || {
                            let mut list = form.members.get_untracked();
                            if let Some(m) = list.get_mut(idx) {
                                m.enabled = !current_enabled;
                                form.members.set(list);
                            }
                        }))
                        .child(icon_btn(
                            icons::x_mark(),
                            24.0,
                            12.0,
                            theme.fg_muted,
                            busy,
                            theme,
                            move || {
                                let mut list = form.members.get_untracked();
                                if idx < list.len() {
                                    list.remove(idx);
                                    form.members.set(list);
                                }
                            },
                        )),
                );

            let mut weight_row = view().flex_row().items_center().gap(px(4.0)).child(
                text(locale.tr("Weight", "权重", "權重"))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted),
            );
            for w in ROUTE_WEIGHT_CHOICES {
                let active = current_weight == w;
                weight_row =
                    weight_row.child(chip_btn(format!("×{w}"), active, theme, move || {
                        if busy {
                            return;
                        }
                        let mut list = form.members.get_untracked();
                        if let Some(m) = list.get_mut(idx) {
                            m.weight = w;
                            form.members.set(list);
                        }
                    }));
            }

            let mut effort_row = view()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(4.0))
                .child(
                    text(locale.tr("Effort", "推理深度", "推理深度"))
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted),
                );
            effort_row = effort_row.child(chip_btn(
                locale.tr("Inherit", "跟随默认", "跟隨預設").to_string(),
                current_effort.is_none(),
                theme,
                move || {
                    if busy {
                        return;
                    }
                    let mut list = form.members.get_untracked();
                    if let Some(m) = list.get_mut(idx) {
                        m.reasoning_effort = None;
                        form.members.set(list);
                    }
                },
            ));
            for level in ProviderReasoningEffortLevel::ALL {
                let active = current_effort == Some(level);
                effort_row = effort_row.child(chip_btn(
                    reasoning_effort_label(level).to_string(),
                    active,
                    theme,
                    move || {
                        if busy {
                            return;
                        }
                        let mut list = form.members.get_untracked();
                        if let Some(m) = list.get_mut(idx) {
                            m.reasoning_effort = Some(level);
                            form.members.set(list);
                        }
                    },
                ));
            }

            let controls_line = view()
                .w_full()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(12.0))
                .pl(px(26.0))
                .when(strategy == RouteStrategy::Weighted, |el| {
                    el.child(weight_row)
                })
                .child(effort_row);

            rows = rows.child(
                tonal_tile(theme)
                    .w_full()
                    .px(px(12.0))
                    .py(px(10.0))
                    .flex_col()
                    .gap(px(8.0))
                    .child(top_line)
                    .child(controls_line),
            );
        }
        rows.into_element()
    });

    // Template menu trigger + anchored popover
    let template_anchor = element_ref();
    let template_trigger = dynamic(move || {
        let modal = local.modal.get();
        let busy = modal.as_ref().is_some_and(|m| m.saving);
        let has_enabled_models = modal.as_ref().is_some_and(|m| {
            m.palette_providers
                .iter()
                .any(|p| p.enabled && !p.models.is_empty())
        });
        let menu_open = local.rg_template_menu_open.get();
        let disabled = busy || !has_enabled_models;

        let trigger_btn = button()
            .element_ref(&template_anchor)
            .disabled(disabled)
            .on_press(move || {
                local
                    .rg_template_menu_open
                    .set(!local.rg_template_menu_open.get_untracked());
            })
            .h(px(28.0))
            .px(px(10.0))
            .rounded(px(7.0))
            .bg(if menu_open {
                theme.surface_active
            } else {
                theme.nested_tile_bg()
            })
            .hover(|s| s.bg(theme.card_hover_bg))
            .opacity(if disabled { 0.48 } else { 1.0 })
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(
                svg(icons::sliders())
                    .size(px(13.0))
                    .text_color(theme.fg_secondary),
            )
            .child(
                text(locale.tr("Templates", "模板", "範本"))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
            )
            .child(
                svg(icons::chevron_down())
                    .size(px(12.0))
                    .text_color(theme.fg_muted),
            );

        let popover = if menu_open && !disabled {
            let enabled_providers: Arc<[RoutePaletteProviderView]> = modal
                .as_ref()
                .map(|m| {
                    m.palette_providers
                        .iter()
                        .filter(|p| p.enabled && !p.models.is_empty())
                        .cloned()
                        .collect::<Vec<_>>()
                        .into()
                })
                .unwrap_or_default();
            let enabled_suggestions: Arc<[RoutePaletteSuggestionView]> = modal
                .as_ref()
                .map(|m| {
                    m.palette_suggestions
                        .iter()
                        .filter_map(|s| {
                            let valid_ids: Vec<String> = s
                                .provider_ids
                                .iter()
                                .filter(|id| {
                                    enabled_providers.iter().any(|p| &p.provider_id == *id)
                                })
                                .cloned()
                                .collect();
                            if valid_ids.len() < 2 {
                                return None;
                            }
                            let valid_names: Vec<String> = valid_ids
                                .iter()
                                .filter_map(|id| {
                                    enabled_providers
                                        .iter()
                                        .find(|p| &p.provider_id == id)
                                        .map(|p| p.provider_name.clone())
                                })
                                .collect();
                            Some(RoutePaletteSuggestionView {
                                model_id: s.model_id.clone(),
                                provider_ids: valid_ids,
                                provider_names: valid_names,
                            })
                        })
                        .collect::<Vec<_>>()
                        .into()
                })
                .unwrap_or_default();

            let templates = [
                (
                    RouteTemplateKind::Stable,
                    locale.tr("Stable", "稳妥主力", "穩妥主力"),
                    locale.tr(
                        "Ordered flagship models for failover",
                        "按顺序编排主力模型用于故障转移",
                        "依序編排主力模型用於容錯移轉",
                    ),
                ),
                (
                    RouteTemplateKind::Lightweight,
                    locale.tr("Lightweight", "轻量高速", "輕量高速"),
                    locale.tr(
                        "Fast smaller models across Providers",
                        "汇集各供应商的轻量高速模型",
                        "匯集各供應商的輕量高速模型",
                    ),
                ),
                (
                    RouteTemplateKind::LowLatency,
                    locale.tr("Low latency", "最低延迟", "最低延遲"),
                    locale.tr(
                        "Lowest-latency routing across models",
                        "使用最低延迟策略在可用模型间调度",
                        "使用最低延遲策略在可用模型間排程",
                    ),
                ),
                (
                    RouteTemplateKind::SameModel,
                    locale.tr("Same model", "同模型多源", "同模型多源"),
                    locale.tr(
                        "Same model across multiple Providers",
                        "同一模型由多个供应商互为热备",
                        "同一模型由多個供應商互為熱備",
                    ),
                ),
            ];

            let mut menu_col = view().w_full().flex_col().gap(px(2.0));
            for (kind, label, desc) in templates {
                let provs = enabled_providers.clone();
                let suggs = enabled_suggestions.clone();
                let item_disabled =
                    kind == RouteTemplateKind::SameModel && enabled_suggestions.is_empty();
                menu_col = menu_col.child(
                    button()
                        .disabled(item_disabled)
                        .on_press(move || {
                            apply_route_template(kind, form, &provs, &suggs);
                            form.error.set(None);
                            local.rg_template_menu_open.set(false);
                        })
                        .w_full()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(7.0))
                        .hover(|s| s.bg(theme.surface_hover))
                        .opacity(if item_disabled { 0.45 } else { 1.0 })
                        .flex_col()
                        .items_start()
                        .gap(px(2.0))
                        .child(
                            text(label)
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg),
                        )
                        .child(text(desc).text_size(px(11.0)).text_color(theme.fg_muted)),
                );
            }

            Some(anchored_menu_overlay(
                &template_anchor,
                250.0,
                theme,
                move || local.rg_template_menu_open.set(false),
                menu_col.into_element(),
            ))
        } else {
            None
        };

        view()
            .flex_row()
            .items_center()
            .child(trigger_btn)
            .children(popover)
            .into_element()
    });

    // Keep palette search bar stably mounted outside the dynamic results list
    let palette_search_bar = search_bar(
        local.rg_palette_search,
        locale.tr(
            "Search providers or models",
            "搜索供应商或模型",
            "搜尋供應商或模型",
        ),
        true,
        32.0,
        theme,
        move |v| local.rg_palette_search.set(v),
    );

    let palette_results = dynamic(move || {
        let Some(modal) = local.modal.get() else {
            return view().size(px(0.0)).into_element();
        };
        let busy = modal.saving;
        let current_members = form.members.get();
        let full = current_members.len() >= MAX_ROUTE_GROUP_MEMBERS;
        let query = local.rg_palette_search.get().trim().to_lowercase();
        let collapsed = local.rg_palette_collapsed.get();

        let enabled_providers: Vec<RoutePaletteProviderView> = modal
            .palette_providers
            .iter()
            .filter(|p| p.enabled && !p.models.is_empty())
            .cloned()
            .collect();

        if enabled_providers.is_empty() {
            return view()
                .w_full()
                .pt(px(2.0))
                .child(
                    text(locale.tr(
                        "No enabled provider models available. Add models in Providers first.",
                        "没有可用的已启用供应模型。请先在供应商中添加模型。",
                        "沒有可用的已啟用供應商模型。請先在供應商中新增模型。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.warning),
                )
                .into_element();
        }

        let providers_arc: Arc<[RoutePaletteProviderView]> = enabled_providers.clone().into();
        let mut col = view().w_full().flex_col().gap(px(10.0));

        // Multi-provider same-model quick chips when search is empty
        if query.is_empty() {
            let valid_suggestions: Vec<RoutePaletteSuggestionView> = modal
                .palette_suggestions
                .iter()
                .filter_map(|s| {
                    let valid_ids: Vec<String> = s
                        .provider_ids
                        .iter()
                        .filter(|id| enabled_providers.iter().any(|p| &p.provider_id == *id))
                        .cloned()
                        .collect();
                    if valid_ids.len() < 2 {
                        return None;
                    }
                    let valid_names: Vec<String> = valid_ids
                        .iter()
                        .filter_map(|id| {
                            enabled_providers
                                .iter()
                                .find(|p| &p.provider_id == id)
                                .map(|p| p.provider_name.clone())
                        })
                        .collect();
                    Some(RoutePaletteSuggestionView {
                        model_id: s.model_id.clone(),
                        provider_ids: valid_ids,
                        provider_names: valid_names,
                    })
                })
                .take(3)
                .collect();

            if !valid_suggestions.is_empty() {
                let mut chips = view().w_full().flex_row().flex_wrap().gap(px(6.0));
                for sugg in valid_suggestions {
                    let provs = providers_arc.clone();
                    let mid = sugg.model_id.clone();
                    let pids = sugg.provider_ids.clone();
                    let label = format!("{} ({})", sugg.model_id, sugg.provider_names.join(" · "));
                    chips = chips.child(
                        button()
                            .disabled(busy || full)
                            .on_press(move || {
                                add_suggestion_members(form, &mid, &pids, &provs);
                                form.error.set(None);
                            })
                            .px(px(10.0))
                            .h(px(26.0))
                            .rounded(px(7.0))
                            .bg(theme.tinted_surface(theme.primary))
                            .hover(|s| s.bg(with_alpha(theme.primary, 0.22)))
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .child(svg(icons::plus()).size(px(12.0)).text_color(theme.primary))
                            .child(
                                text(label)
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.primary)
                                    .truncate(),
                            ),
                    );
                }
                col = col.child(
                    view()
                        .w_full()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            text(locale.tr(
                                "Suggested multi-provider models",
                                "推荐的多供应商同款模型",
                                "推薦的多供應商同款模型",
                            ))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted),
                        )
                        .child(chips),
                );
            }
        }

        // Provider groups
        let mut group_blocks: Vec<AnyElement> = Vec::new();
        for prov in &enabled_providers {
            let filtered_models: Vec<&String> = prov
                .models
                .iter()
                .filter(|m| {
                    query.is_empty()
                        || m.to_lowercase().contains(&query)
                        || prov.provider_name.to_lowercase().contains(&query)
                })
                .collect();
            if filtered_models.is_empty() {
                continue;
            }
            let is_open = !query.is_empty() || !collapsed.contains(&prov.provider_id);
            let pid_toggle = prov.provider_id.clone();

            let head = button()
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(8.0))
                .bg(theme.nested_tile_bg())
                .hover(|s| s.bg(theme.card_hover_bg))
                .on_press(move || {
                    let mut set = local.rg_palette_collapsed.get_untracked();
                    if !set.remove(&pid_toggle) {
                        set.insert(pid_toggle.clone());
                    }
                    local.rg_palette_collapsed.set(set);
                })
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .min_w(px(0.0))
                        .flex_1()
                        .child(
                            svg(if is_open {
                                icons::chevron_down()
                            } else {
                                icons::chevron_right()
                            })
                            .size(px(13.0))
                            .text_color(theme.fg_muted),
                        )
                        .child(ws_bare_provider_mark(&prov.provider_brand, 16.0, theme))
                        .child(
                            text(prov.provider_name.clone())
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg)
                                .truncate(),
                        ),
                )
                .child(muted_pill(filtered_models.len().to_string(), true, theme));

            let mut block = view().w_full().flex_col().gap(px(6.0)).child(head);
            if is_open {
                let mut pills = view()
                    .w_full()
                    .pl(px(22.0))
                    .pb(px(2.0))
                    .flex_row()
                    .flex_wrap()
                    .gap(px(6.0));
                for model_id in filtered_models {
                    let already = current_members
                        .iter()
                        .any(|m| m.provider_id == prov.provider_id && m.model_id == *model_id);
                    let pid = prov.provider_id.clone();
                    let pname = prov.provider_name.clone();
                    let pbrand = prov.provider_brand.clone();
                    let mid = model_id.clone();
                    let p_enabled = prov.enabled;

                    pills = pills.child(
                        button()
                            .disabled(busy || (!already && full))
                            .on_press(move || {
                                let mut list = form.members.get_untracked();
                                if let Some(pos) = list
                                    .iter()
                                    .position(|m| m.provider_id == pid && m.model_id == mid)
                                {
                                    list.remove(pos);
                                } else if list.len() < MAX_ROUTE_GROUP_MEMBERS {
                                    list.push(RouteGroupMemberView {
                                        provider_id: pid.clone(),
                                        provider_name: pname.clone(),
                                        provider_brand: pbrand.clone(),
                                        model_id: mid.clone(),
                                        weight: 1,
                                        reasoning_effort: None,
                                        enabled: true,
                                        available: p_enabled,
                                    });
                                }
                                form.members.set(list);
                                form.error.set(None);
                            })
                            .px(px(9.0))
                            .h(px(26.0))
                            .rounded(px(6.0))
                            .bg(if already {
                                theme.tinted_surface(theme.primary)
                            } else {
                                theme.nested_tile_bg()
                            })
                            .border_1()
                            .border_color(if already {
                                theme.primary
                            } else {
                                theme.card_border
                            })
                            .hover(|s| {
                                s.bg(if already {
                                    with_alpha(theme.primary, 0.22)
                                } else {
                                    theme.card_hover_bg
                                })
                            })
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .when(already, |el| {
                                el.child(
                                    svg(icons::check()).size(px(12.0)).text_color(theme.primary),
                                )
                            })
                            .child(
                                text(model_id.clone())
                                    .text_size(px(11.5))
                                    .font_family("monospace")
                                    .text_color(if already { theme.primary } else { theme.fg }),
                            ),
                    );
                }
                block = block.child(pills);
            }
            group_blocks.push(block.into_element());
        }

        if group_blocks.is_empty() {
            col = col.child(
                text(locale.tr(
                    "No provider models match your search.",
                    "没有匹配筛选条件的供应商模型。",
                    "沒有符合篩選條件的供應商模型。",
                ))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            );
        } else {
            col = col.child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(6.0))
                    .children(group_blocks),
            );
        }

        col.into_element()
    });

    let members_and_palette_card = rg_modal_card(theme)
        .child(
            view()
                .w_full()
                .flex_row()
                .items_start()
                .justify_between()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            text(locale.tr("Members", "成员", "成員"))
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        )
                        .child(
                            text(locale.tr(
                                "Tried from the top. Use the arrow buttons to reorder.",
                                "从上往下尝试；点击上下箭头即可调整顺序。",
                                "從上往下嘗試；點擊上下箭頭即可調整順序。",
                            ))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                        ),
                )
                .child(member_count_label),
        )
        .child(members_list)
        .child(view().w_full().h(px(1.0)).bg(theme.divider_border))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_start()
                .justify_between()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            text(locale.tr("Add models", "添加模型", "新增模型"))
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        )
                        .child(
                            text(locale.tr(
                                "Grouped by provider; templates only replace this draft until saved.",
                                "按供应商分组；模板只替换草稿，保存后才写入。",
                                "依供應商分組；範本只替換草稿，儲存後才寫入。",
                            ))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                        ),
                )
                .child(template_trigger),
        )
        .child(palette_search_bar)
        .child(palette_results);

    // ── Card 3: Strategy & Behaviour ─────────────────────────────────────
    let strategy_and_behaviour = dynamic(move || {
        let active_strategy = form.strategy.get();
        let pin_session = form.pin_session.get();
        let auto_failover = form.auto_failover.get();
        let busy = local.modal.get().is_some_and(|m| m.saving);

        let cards: Vec<AnyElement> = RouteStrategy::ALL
            .into_iter()
            .map(|s| {
                let selected = active_strategy == s;
                let radio_dot = view()
                    .size(px(14.0))
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(if selected {
                        theme.primary
                    } else {
                        theme.fg_muted
                    })
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .when(selected, |el| {
                        el.child(view().size(px(7.0)).rounded(px(3.5)).bg(theme.primary))
                    });

                button()
                    .w_full()
                    .h_full()
                    .disabled(busy)
                    .on_press(move || {
                        form.strategy.set(s);
                    })
                    .p(px(11.0))
                    .rounded(px(10.0))
                    .bg(if selected {
                        theme.tinted_surface(theme.primary)
                    } else {
                        theme.nested_tile_bg()
                    })
                    .border_1()
                    .border_color(if selected {
                        theme.primary
                    } else {
                        theme.card_border
                    })
                    .hover(move |st| {
                        st.bg(if selected {
                            with_alpha(theme.primary, 0.20)
                        } else {
                            theme.card_hover_bg
                        })
                    })
                    .flex_col()
                    .items_start()
                    .gap(px(4.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .gap(px(7.0))
                            .child(radio_dot)
                            .child(
                                text(strategy_label(s, locale))
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if selected { theme.primary } else { theme.fg })
                                    .truncate(),
                            ),
                    )
                    .child(
                        text(strategy_description(s, locale))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                    )
                    .into_element()
            })
            .collect();

        view()
            .w_full()
            .flex_col()
            .gap(px(10.0))
            .child(three_column_rows(cards))
            .child(rg_toggle_row(
                locale.tr(
                    "Keep a conversation on one member",
                    "同一对话固定成员",
                    "同一對話固定成員",
                ),
                locale.tr(
                    "Vendors cache a prompt per account; moving a conversation loses that cache.",
                    "厂商按账号缓存提示词，换成员会丢掉缓存。",
                    "廠商按帳號快取提示詞，換成員會遺失快取。",
                ),
                pin_session,
                busy,
                theme,
                move |v| form.pin_session.set(v),
            ))
            .child(rg_toggle_row(
                locale.tr("Switch on failure", "失败时自动切换", "失敗時自動切換"),
                locale.tr(
                    "Move to the next member without asking when the current one fails. Off asks first.",
                    "当前成员失败时，不经询问直接切换到下一个；关闭则先询问。",
                    "目前成員失敗時，不經詢問直接切換到下一個；關閉則先詢問。",
                ),
                auto_failover,
                busy,
                theme,
                move |v| form.auto_failover.set(v),
            ))
            .into_element()
    });

    let strategy_card = rg_modal_card(theme)
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(2.0))
                .child(
                    text(locale.tr("Strategy", "策略", "策略"))
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "How the gateway picks a member for each request.",
                        "网关为每个请求挑选成员的方式。",
                        "閘道為每個請求挑選成員的方式。",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                ),
        )
        .child(strategy_and_behaviour);

    // ── Card 4: Limits (stably mounted numeric fields) ───────────────────
    let token_window_seg = dynamic(move || {
        let active_win = form.token_limit_window.get();
        let busy = local.modal.get().is_some_and(|m| m.saving);
        let win_idx = GatewayTokenWindow::ALL
            .iter()
            .position(|w| *w == active_win)
            .unwrap_or(0);
        segmented_control(
            GatewayTokenWindow::ALL
                .iter()
                .map(|w| SegmentItem::text(token_window_label(*w, locale)))
                .collect(),
            win_idx,
            true,
            30.0,
            busy,
            theme,
            move |idx| {
                if let Some(w) = GatewayTokenWindow::ALL.get(idx).copied() {
                    form.token_limit_window.set(w);
                }
            },
        )
    });

    let limits_card = rg_modal_card(theme)
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(2.0))
                .child(
                    text(locale.tr("Limits", "限制", "限制"))
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "Leave a field empty to use the gateway's default.",
                        "留空表示使用网关默认值。",
                        "留空表示使用閘道預設值。",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .gap(px(12.0))
                .child(rg_numeric_field(
                    locale.tr("First token timeout (ms)", "首字超时 (ms)", "首字逾時 (ms)"),
                    form.first_token_timeout_ms,
                    "15000",
                    theme,
                ))
                .child(rg_numeric_field(
                    locale.tr("Patience (ms)", "耐心等待 (ms)", "耐心等待 (ms)"),
                    form.patience_ms,
                    "4000",
                    theme,
                )),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .gap(px(12.0))
                .child(rg_numeric_field(
                    locale.tr("Context tokens", "上下文 Token", "上下文 Token"),
                    form.context_tokens,
                    "128000",
                    theme,
                ))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(5.0))
                        .child(field_label(
                            locale.tr(
                                "Token ceiling (local)",
                                "本地 Token 上限",
                                "本機 Token 上限",
                            ),
                            theme,
                        ))
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(view().flex_1().min_w(px(0.0)).child(text_field(
                                    move || form.token_limit_amount.get(),
                                    locale.tr("Unlimited", "留空不限", "留空不限"),
                                    false,
                                    false,
                                    true,
                                    None,
                                    theme,
                                    move |v| form.token_limit_amount.set(v),
                                )))
                                .child(token_window_seg),
                        ),
                ),
        );

    // ── Card 5: Visibility ───────────────────────────────────────────────
    let visibility_rows = dynamic(move || {
        let hidden = form.hidden.get();
        let use_as_sink = form.use_as_sink.get();
        let busy = local.modal.get().is_some_and(|m| m.saving);
        view()
            .w_full()
            .flex_col()
            .gap(px(8.0))
            .child(rg_toggle_row(
                locale.tr("Hide from pickers", "在选择器中隐藏", "在選擇器中隱藏"),
                locale.tr(
                    "Keep this route group callable by name without listing it in Agent model pickers.",
                    "仍可按名称调用该路由组，但不在 Agent 模型选择器中显示。",
                    "仍可按名稱呼叫該路由組，但不在 Agent 模型選擇器中顯示。",
                ),
                hidden,
                busy,
                theme,
                move |v| form.hidden.set(v),
            ))
            .child(rg_toggle_row(
                locale.tr("Use as a sink", "设为兜底路由", "設為兜底路由"),
                locale.tr(
                    "Accept unmatched model names sent to this route group instead of rejecting them.",
                    "接收发送到该路由组的未匹配模型名，而不是直接拒绝。",
                    "接收傳送到該路由組的未符合模型名，而不是直接拒絕。",
                ),
                use_as_sink,
                busy,
                theme,
                move |v| form.use_as_sink.set(v),
            ))
            .into_element()
    });

    let visibility_card = rg_modal_card(theme)
        .child(
            text(locale.tr("Visibility", "可见性", "可見性"))
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
        )
        .child(visibility_rows);

    scroll()
        .w_full()
        .h(px(530.0))
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(14.0))
                .pr(px(4.0))
                .child(error_banner)
                .child(name_card)
                .child(members_and_palette_card)
                .child(strategy_card)
                .child(limits_card)
                .child(visibility_card),
        )
        .into_element()
}

fn render_create_route_group_footer(
    local: AgentProviderModalLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let Some(modal) = local.modal.get() else {
        return view().size(px(0.0)).into_element();
    };
    let form = local.rg_form;
    let saving = modal.saving;
    let enabled_members = form.members.get().iter().filter(|m| m.enabled).count();

    let mut left_group = view().flex_row().items_center().gap(px(8.0));
    if local.from_picker.get() {
        left_group = left_group.child(ghost_btn(
            locale.tr("Back", "返回", "返回"),
            Some(icons::chevron_left()),
            false,
            saving,
            30.0,
            theme,
            move || {
                local.rg_name_error.set(None);
                form.error.set(None);
                local.rg_template_menu_open.set(false);
                local.from_picker.set(false);
                local.picker_tab.set(1);
                local.step.set(AgentModalStep::Picker);
            },
        ));
    }

    let b_cancel = bridge.clone();
    let b_save = bridge;
    let agent_id = modal.agent_id.clone();

    let right_group = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(ghost_btn(
            locale.tr("Cancel", "取消", "取消"),
            None,
            false,
            saving,
            32.0,
            theme,
            move || {
                local.rg_template_menu_open.set(false);
                b_cancel.send(ManagementCommand::CloseAgentProviderModal);
            },
        ))
        .child(primary_btn(
            if saving {
                locale.tr("Creating…", "创建中…", "建立中…")
            } else {
                locale.tr("Create route group", "创建路由组", "建立路由組")
            },
            None,
            saving || enabled_members == 0,
            32.0,
            theme,
            move || {
                let display_name = form.display_name.get_untracked().trim().to_string();
                if display_name.is_empty() {
                    local.rg_name_error.set(Some(
                        locale
                            .tr(
                                "Enter a name for this route group.",
                                "请为该路由组输入名称。",
                                "請為該路由組輸入名稱。",
                            )
                            .to_string(),
                    ));
                    return;
                }
                let members = form.members.get_untracked();
                if !members.iter().any(|m| m.enabled) {
                    form.error.set(Some(
                        locale
                            .tr(
                                "Add at least one enabled provider model to this route group.",
                                "请至少添加一个已启用的供应商模型到此路由组。",
                                "請至少新增一個已啟用的供應商模型到此路由組。",
                            )
                            .to_string(),
                    ));
                    return;
                }
                local.rg_name_error.set(None);
                form.error.set(None);
                local.rg_template_menu_open.set(false);
                b_save.send(ManagementCommand::SaveAgentRouteGroupModal {
                    agent_id: agent_id.clone(),
                    submit: Box::new(RouteGroupFormSubmit {
                        editing_id: None,
                        display_name,
                        strategy: form.strategy.get_untracked(),
                        pin_session: form.pin_session.get_untracked(),
                        auto_failover: form.auto_failover.get_untracked(),
                        first_token_timeout_ms: form.first_token_timeout_ms.get_untracked(),
                        patience_ms: form.patience_ms.get_untracked(),
                        context_tokens: form.context_tokens.get_untracked(),
                        token_limit_amount: form.token_limit_amount.get_untracked(),
                        token_limit_window: form.token_limit_window.get_untracked(),
                        hidden: form.hidden.get_untracked(),
                        use_as_sink: form.use_as_sink.get_untracked(),
                        members: members
                            .into_iter()
                            .map(|m| RouteGroupMemberSubmit {
                                provider_id: m.provider_id,
                                model_id: m.model_id,
                                weight: m.weight.max(1),
                                reasoning_effort: m.reasoning_effort,
                                enabled: m.enabled,
                            })
                            .collect(),
                    }),
                });
            },
        ));

    view()
        .w_full()
        .flex_shrink_0()
        .px(px(20.0))
        .py(px(12.0))
        .border_t_1()
        .border_color(theme.divider_border)
        .bg(theme.footer_bg())
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(left_group)
        .child(right_group)
        .into_element()
}

fn rg_modal_card(theme: NshTheme) -> View {
    view()
        .w_full()
        .rounded(px(12.0))
        .bg(theme.surface_card)
        .border_1()
        .border_color(theme.card_border)
        .p(px(16.0))
        .flex_col()
        .gap(px(12.0))
}

fn rg_toggle_row(
    title: &'static str,
    subtitle: &'static str,
    checked: bool,
    disabled: bool,
    theme: NshTheme,
    on_change: impl Fn(bool) + 'static,
) -> AnyElement {
    tonal_tile(theme)
        .w_full()
        .px(px(12.0))
        .py(px(9.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
                .flex_col()
                .gap(px(2.0))
                .min_w(px(0.0))
                .flex_1()
                .child(
                    text(title)
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                )
                .child(
                    text(subtitle)
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                ),
        )
        .child(toggle_switch(checked, disabled, theme, move || {
            on_change(!checked);
        }))
        .into_element()
}

fn rg_numeric_field(
    label: &'static str,
    sig: Signal<String>,
    placeholder: &'static str,
    theme: NshTheme,
) -> AnyElement {
    view()
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .gap(px(5.0))
        .child(field_label(label, theme))
        .child(text_field(
            move || sig.get(),
            placeholder,
            false,
            false,
            true,
            None,
            theme,
            move |v| sig.set(v),
        ))
        .into_element()
}

fn three_column_rows(items: Vec<AnyElement>) -> AnyElement {
    let mut rows = view().w_full().flex_col().gap(px(8.0));
    let mut iter = items.into_iter();
    while let Some(first) = iter.next() {
        let mut row = view()
            .w_full()
            .flex_row()
            .items_stretch()
            .gap(px(8.0))
            .child(view().flex_1().min_w(px(0.0)).child(first));
        for _ in 0..2 {
            if let Some(next) = iter.next() {
                row = row.child(view().flex_1().min_w(px(0.0)).child(next));
            } else {
                row = row.child(view().flex_1().min_w(px(0.0)));
            }
        }
        rows = rows.child(row);
    }
    rows.into_element()
}

// ── Shared Tiny Helpers ──────────────────────────────────────────────────────

fn form_section_header(label: &'static str, theme: NshTheme) -> AnyElement {
    view()
        .w_full()
        .pb(px(5.0))
        .border_b_1()
        .border_color(theme.divider_border)
        .child(
            text(label)
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg_muted),
        )
        .into_element()
}

fn field_label(label: impl Into<String>, theme: NshTheme) -> AnyElement {
    text(label.into())
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.fg_secondary)
        .into_element()
}

fn update_model_in_place(
    local: AgentProviderModalLocalState,
    model_id: &str,
    mutate: impl FnOnce(&mut AgentProfileModelItem),
) {
    let mut next = local.models.get_untracked();
    if let Some(entry) = next.iter_mut().find(|m| m.id == model_id) {
        mutate(entry);
        local.models.set(next);
    }
}

fn chip_btn(
    label: String,
    active: bool,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    button()
        .on_press(on_press)
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .bg(if active {
            with_alpha(theme.primary, if theme.dark { 0.24 } else { 0.14 })
        } else {
            theme.surface_card
        })
        .border_1()
        .border_color(if active {
            theme.primary
        } else {
            theme.card_border
        })
        .flex_row()
        .items_center()
        .child(
            text(label)
                .text_size(px(11.5))
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active {
                    theme.primary
                } else {
                    theme.fg_secondary
                }),
        )
        .into_element()
}

fn tristate_row(
    label: &'static str,
    value: Option<bool>,
    locale: NshLocale,
    theme: NshTheme,
    on_change: impl Fn(Option<bool>) + 'static,
) -> AnyElement {
    let idx = match value {
        None => 0,
        Some(true) => 1,
        Some(false) => 2,
    };
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(field_label(label, theme))
        .child(segmented_control(
            vec![
                SegmentItem::text(locale.tr("Auto", "自动", "自動")),
                SegmentItem::text(locale.tr("Yes", "支持", "支援")),
                SegmentItem::text(locale.tr("No", "不支持", "不支援")),
            ],
            idx,
            true,
            24.0,
            false,
            theme,
            move |picked| {
                on_change(match picked {
                    0 => None,
                    1 => Some(true),
                    _ => Some(false),
                });
            },
        ))
        .into_element()
}

fn token_preset_row(
    presets: &[(u64, &str)],
    theme: NshTheme,
    on_pick: impl Fn(u64) + 'static,
) -> AnyElement {
    let on_pick = Arc::new(on_pick);
    let mut row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
    for (val, label) in presets {
        let v = *val;
        let cb = on_pick.clone();
        row = row.child(
            button()
                .on_press(move || cb(v))
                .h(px(22.0))
                .px(px(7.0))
                .rounded(px(5.0))
                .bg(theme.surface_card)
                .hover(|s| s.bg(theme.card_hover_bg))
                .flex_row()
                .items_center()
                .child(
                    text((*label).to_string())
                        .text_size(px(11.0))
                        .tabular_nums()
                        .text_color(theme.fg_muted),
                ),
        );
    }
    row.into_element()
}

/// Format compact context label helper re-exported for tests.
#[allow(dead_code)]
pub(crate) fn format_model_context_summary(tokens: u64) -> String {
    format_compact_tokens(tokens)
}
