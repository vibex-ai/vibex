//! Root-layer borderless NSH modal for Agent "Add Configuration" (Picker) and
//! "Add / Edit Model Provider" (Form).
//!
//! Keeps the outer `modal_dialog_custom` shell mounted once per open session so
//! switching tabs, searching, picking presets, toggling protocol overrides,
//! fetching models, and editing per-model settings never flicker or tear down
//! focused inputs.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{ProviderModelWireApi, ProviderReasoningEffortLevel};
use vibex_nsh_ui::{
    NshLocale, NshTheme, SegmentItem, callout_banner, ghost_btn, icon_btn, icons,
    modal_dialog_custom, muted_pill, primary_btn, search_bar, secondary_btn, secret_field,
    segmented_control, text_field, text_field_interactive, toggle_switch, with_alpha,
};

use crate::{
    bridge::{
        AgentPickerProviderItem, AgentPickerRouteGroupItem, AgentProfileModalSubmit,
        AgentProfileModelItem, AgentProviderModalMode, AgentProviderModalTab,
        AgentProviderModalView, ManagementBridge, ManagementCommand, ManagementSnapshot,
        PresetCategoryKind, ProviderPresetView, format_compact_tokens, preset_matches_search,
        reasoning_effort_label, wire_api_short_label,
    },
    providers::{create::compact_preset_host, ws_bare_provider_mark, ws_bare_provider_mark_named},
};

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
    pub step_in_form: Signal<bool>,
    pub from_picker: Signal<bool>,
    pub picker_tab: Signal<usize>,
    pub picker_search: Signal<String>,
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
            step_in_form: signal(false),
            from_picker: signal(false),
            picker_tab: signal(0),
            picker_search: signal(String::new()),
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
            self.step_in_form
                .set(next.initial_mode == AgentProviderModalMode::Form);
            self.from_picker.set(false);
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
        self.step_in_form.set(true);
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
        self.step_in_form.set(true);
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

/// Render the root-layer NSH Agent Add Configuration / Edit Model Provider modal.
pub fn render_agent_provider_modal(
    local: AgentProviderModalLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let title_el = dynamic(move || {
        let in_form = local.step_in_form.get();
        let editing = local
            .modal
            .get()
            .is_some_and(|m| m.editing_profile_id.is_some());
        let title = if !in_form {
            locale.tr("Add Configuration", "添加配置", "新增設定")
        } else if editing {
            locale.tr("Edit Model Provider", "编辑模型供应商", "編輯模型供應商")
        } else {
            locale.tr("Add Model Provider", "添加模型供应商", "新增模型供應商")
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
    let body = dynamic(move || {
        let in_form = local.step_in_form.get();
        if !in_form {
            render_picker_step(local, locale, theme, b_body.clone())
        } else {
            render_form_step(local, locale, theme, b_body.clone())
        }
    })
    .into_element();

    let b_footer = bridge.clone();
    let footer_el = dynamic(move || {
        if !local.step_in_form.get() {
            return view().size(px(0.0)).into_element();
        }
        render_form_footer(local, locale, theme, b_footer.clone())
    })
    .into_element();

    modal_dialog_custom(title_el, 900.0, body, Some(footer_el), theme, move || {
        bridge.send(ManagementCommand::CloseAgentProviderModal)
    })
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

    let b_list = bridge.clone();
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

    let b_bottom = bridge;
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
            let aid = modal.agent_id.clone();
            let b_new_rg = b_bottom.clone();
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
                            b_new_rg.send(ManagementCommand::OpenAgentNewRouteGroupFromPicker {
                                agent_id: aid.clone(),
                            });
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
            saving,
            false,
            30.0,
            theme,
            move || {
                local.local_error.set(None);
                local.name_error.set(None);
                local.from_picker.set(false);
                local.step_in_form.set(false);
            },
        ));
    }
    if let Some(shared_id) = modal.shared_profile_id.clone() {
        let b_global = bridge.clone();
        left_group = left_group.child(ghost_btn(
            locale.tr("All Provider settings", "全部供应商设置", "全部供應商設定"),
            Some(icons::settings_2()),
            cancel_disabled,
            false,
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
            busy,
            false,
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
        cancel_disabled,
        false,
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
