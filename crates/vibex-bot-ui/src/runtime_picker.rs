//! Shared Agent / Provider / Model / Runtime-Options picker for Vibex Bots.
//!
//! Used across three Bot Space surfaces:
//! - Create Bot Studio (`draft` mode)
//! - Direct Bot Chat composer popover (`live` mode)
//! - Bot Inspector Details card (`live` mode)

use std::collections::{BTreeMap, HashMap, HashSet};

use nsh_base::{button, input};
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_core::{
    AgentId, AgentSessionRuntimeSelectionState, RuntimeAgentSummary, RuntimeAuthSource,
    RuntimeAuthSourceAvailability, RuntimeAuthSourceKind, RuntimeAuthSourceSummary,
    RuntimeModelSelection, RuntimeOptionAvailability, SessionConfigValue, SessionRuntimeFeature,
    SessionRuntimeFeatureKind, SessionRuntimeOption, SessionRuntimeOptionCatalog,
    SessionRuntimeSelection, SessionRuntimeSelectionStatus,
};

use crate::{
    bridge::{BotBrandIcon, BotFavoriteRuntimeModel, BotSpaceLocale},
    controls::{badge_pill, choice_pill, pill_button, toggle_switch},
    icons,
    theme::{SpaceTheme, with_alpha},
};

/// Whether browsing Agent/Provider tabs commits a selection immediately (`Draft`)
/// or waits until the user picks a Model / Runtime Option (`Live`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimePickerMode {
    Draft,
    Live,
}

/// Local reactive browse/search state for [`render_runtime_config_panel`] and
/// [`render_composer_runtime_popover`].
#[derive(Clone, Copy)]
pub struct BotRuntimePickerSignals {
    pub synced_key: Signal<Option<String>>,
    pub browse_agent_id: Signal<Option<AgentId>>,
    pub browse_auth_source: Signal<Option<RuntimeAuthSource>>,
    pub model_search: Signal<String>,
    pub string_drafts: Signal<HashMap<String, String>>,
    pub favorites_view: Signal<bool>,
    pub collapsed_groups: Signal<HashSet<String>>,
}

impl BotRuntimePickerSignals {
    pub fn new() -> Self {
        Self {
            synced_key: signal(None),
            browse_agent_id: signal(None),
            browse_auth_source: signal(None),
            model_search: signal(String::new()),
            string_drafts: signal(HashMap::new()),
            favorites_view: signal(false),
            collapsed_groups: signal(HashSet::new()),
        }
    }

    pub fn reset(&self) {
        self.synced_key.set(None);
        self.browse_agent_id.set(None);
        self.browse_auth_source.set(None);
        self.model_search.set(String::new());
        self.string_drafts.set(HashMap::new());
        self.favorites_view.set(false);
        self.collapsed_groups.set(HashSet::new());
    }

    /// Re-seeds browse tabs when the target scope (e.g. active Bot or initial selection) changes.
    pub fn sync_scope(&self, scope_key: &str, active: Option<&SessionRuntimeSelection>) {
        let should_sync = self
            .synced_key
            .with_untracked(|cur| cur.as_deref() != Some(scope_key));
        if should_sync {
            self.synced_key.set(Some(scope_key.to_string()));
            self.browse_agent_id
                .set(active.map(|sel| sel.agent_id.clone()));
            self.browse_auth_source
                .set(active.map(|sel| sel.auth_source.clone()));
            self.model_search.set(String::new());
            self.string_drafts.set(HashMap::new());
            self.favorites_view.set(false);
            self.collapsed_groups.set(HashSet::new());
        }
    }
}

impl Default for BotRuntimePickerSignals {
    fn default() -> Self {
        Self::new()
    }
}

/// Stable persistence key matching Desktop's `runtime_model_selection_key`.
pub fn runtime_model_selection_key(model: &RuntimeModelSelection) -> String {
    match model {
        RuntimeModelSelection::Explicit { model_id } => format!("model:{model_id}"),
        RuntimeModelSelection::AgentDefault => "agent-default".to_string(),
    }
}

/// The reasoning effort level an unset selection settles on (mirrors Desktop).
pub fn default_reasoning_effort(efforts: &[SessionConfigValue]) -> Option<String> {
    const NAMED_DEFAULTS: [&str; 3] = ["xhigh", "high", "medium"];
    for candidate in NAMED_DEFAULTS {
        if let Some(choice) = efforts
            .iter()
            .find(|choice| choice.value.eq_ignore_ascii_case(candidate))
        {
            return Some(choice.value.clone());
        }
    }
    efforts.first().map(|choice| choice.value.clone())
}

/// Renders a desktop-supplied brand SVG logo (polychrome via `image()`,
/// monochrome `currentColor` via `svg()`) or a monochrome fallback icon.
pub fn render_brand_icon(
    icon: Option<&BotBrandIcon>,
    fallback: ImageSrc,
    size_px: f32,
    fallback_color: Hsla,
    mono_color: Hsla,
) -> impl IntoElement {
    let mut slot = view()
        .size(px(size_px))
        .flex_shrink_0()
        .items_center()
        .justify_center();
    if let Some(brand) = icon {
        let src = ImageSrc::svg_markup(&brand.svg_markup);
        if brand.uses_current_color {
            slot = slot.child(svg(src).size(px(size_px)).text_color(mono_color));
        } else {
            slot = slot.child(image(src).size(px(size_px)));
        }
    } else {
        slot = slot.child(svg(fallback).size(px(size_px)).text_color(fallback_color));
    }
    slot
}

/// Human-readable labels for the four configuration axes of a Bot's runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotRuntimeSummary {
    pub agent_id: Option<AgentId>,
    pub model_id: Option<String>,
    pub agent_label: String,
    pub auth_source_label: String,
    pub model_label: String,
    pub provider_model_label: String,
    pub effort_label: Option<String>,
    pub options_summary: String,
    pub compact_label: String,
    pub has_selection: bool,
}

/// Resolves the effective runtime selection from a preferred value and catalog.
pub fn resolve_effective_selection(
    catalog: Option<&SessionRuntimeOptionCatalog>,
    preferred: Option<&SessionRuntimeSelection>,
) -> Option<SessionRuntimeSelection> {
    if let Some(sel) = preferred {
        return Some(sel.clone());
    }
    let catalog = catalog?;
    catalog
        .options
        .iter()
        .find(|opt| opt.availability == RuntimeOptionAvailability::Available)
        .or_else(|| catalog.options.first())
        .map(|opt| opt.selection.clone())
}

/// Finds the catalog option matching `(agent_id, auth_source, model)`.
pub fn find_matching_option<'a>(
    catalog: &'a SessionRuntimeOptionCatalog,
    selection: &SessionRuntimeSelection,
) -> Option<&'a SessionRuntimeOption> {
    catalog.options.iter().find(|opt| {
        opt.selection.agent_id == selection.agent_id
            && opt.selection.auth_source == selection.auth_source
            && opt.selection.model == selection.model
    })
}

/// Returns the ordered list of agents advertised by the catalog (falling back to
/// deriving summaries from `catalog.options` when `catalog.agents` is empty).
pub fn agents_for_catalog(catalog: &SessionRuntimeOptionCatalog) -> Vec<RuntimeAgentSummary> {
    if !catalog.agents.is_empty() {
        return catalog.agents.clone();
    }
    let mut out: Vec<RuntimeAgentSummary> = Vec::new();
    for opt in &catalog.options {
        if !out.iter().any(|a| a.agent_id == opt.selection.agent_id) {
            out.push(RuntimeAgentSummary {
                agent_id: opt.selection.agent_id.clone(),
                label: if opt.agent_label.trim().is_empty() {
                    opt.selection.agent_id.as_str().to_string()
                } else {
                    opt.agent_label.clone()
                },
            });
        }
    }
    out
}

/// Lightweight provider/auth-source entry for display in the picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthSourceChoice {
    pub source: RuntimeAuthSource,
    pub kind: RuntimeAuthSourceKind,
    pub label: String,
    pub availability: RuntimeAuthSourceAvailability,
    pub account_hint: Option<String>,
}

/// Returns provider/auth sources belonging to `agent_id`.
pub fn auth_sources_for_agent(
    catalog: &SessionRuntimeOptionCatalog,
    agent_id: &AgentId,
) -> Vec<AuthSourceChoice> {
    let mut out: Vec<AuthSourceChoice> = catalog
        .auth_sources
        .iter()
        .filter(|src| &src.agent_id == agent_id)
        .map(|src: &RuntimeAuthSourceSummary| AuthSourceChoice {
            source: src.source.clone(),
            kind: src.kind,
            label: src.label.clone(),
            availability: src.availability,
            account_hint: src.account_hint.clone(),
        })
        .collect();

    for opt in catalog
        .options
        .iter()
        .filter(|opt| &opt.selection.agent_id == agent_id)
    {
        if !out.iter().any(|s| s.source == opt.selection.auth_source) {
            let availability = match opt.availability {
                RuntimeOptionAvailability::Available => RuntimeAuthSourceAvailability::Available,
                RuntimeOptionAvailability::TemporarilyUnavailable => {
                    RuntimeAuthSourceAvailability::TemporarilyUnavailable
                }
                RuntimeOptionAvailability::RequiresConfiguration => {
                    RuntimeAuthSourceAvailability::RequiresConfiguration
                }
            };
            let kind = match opt.selection.auth_source {
                RuntimeAuthSource::AgentAccount { .. } => RuntimeAuthSourceKind::AgentAccount,
                RuntimeAuthSource::ProviderProfile { .. } => RuntimeAuthSourceKind::ProviderProfile,
                RuntimeAuthSource::ModelRoute { .. } => RuntimeAuthSourceKind::ModelRoute,
            };
            out.push(AuthSourceChoice {
                source: opt.selection.auth_source.clone(),
                kind,
                label: opt.auth_source_label.clone(),
                availability,
                account_hint: None,
            });
        }
    }
    out
}

/// Returns models matching `(agent_id, auth_source)` and optional search query.
pub fn models_for_agent_and_source<'a>(
    catalog: &'a SessionRuntimeOptionCatalog,
    agent_id: &AgentId,
    auth_source: &RuntimeAuthSource,
    query: &str,
) -> Vec<&'a SessionRuntimeOption> {
    let needle = query.trim().to_ascii_lowercase();
    catalog
        .options
        .iter()
        .filter(|opt| {
            &opt.selection.agent_id == agent_id && &opt.selection.auth_source == auth_source
        })
        .filter(|opt| {
            if needle.is_empty() {
                return true;
            }
            opt.model_label.to_ascii_lowercase().contains(&needle)
                || opt
                    .selection
                    .model_id()
                    .is_some_and(|id| id.to_ascii_lowercase().contains(&needle))
                || opt.auth_source_label.to_ascii_lowercase().contains(&needle)
        })
        .collect()
}

/// Builds a new [`SessionRuntimeSelection`] for `option`, carrying over any
/// `reasoning_effort`, `mode_id`, or `config_values` from `previous` that remain
/// valid on `option`.
pub fn build_selection_for_option(
    option: &SessionRuntimeOption,
    previous: Option<&SessionRuntimeSelection>,
) -> SessionRuntimeSelection {
    let mut next = option.selection.clone();

    let prev_effort = previous.and_then(|p| p.reasoning_effort.as_deref());
    if let Some(effort) = prev_effort
        && option.reasoning_efforts.iter().any(|v| v.value == effort)
    {
        next.reasoning_effort = Some(effort.to_string());
    } else if let Some(default_effort) = option.selection.reasoning_effort.as_deref()
        && option
            .reasoning_efforts
            .iter()
            .any(|v| v.value == default_effort)
    {
        next.reasoning_effort = Some(default_effort.to_string());
    } else {
        next.reasoning_effort = None;
    }

    let prev_mode = previous.and_then(|p| p.mode_id.as_deref());
    if let Some(mode) = prev_mode
        && option.modes.iter().any(|v| v.value == mode)
    {
        next.mode_id = Some(mode.to_string());
    } else if let Some(default_mode) = option.selection.mode_id.as_deref()
        && option.modes.iter().any(|v| v.value == default_mode)
    {
        next.mode_id = Some(default_mode.to_string());
    } else {
        next.mode_id = None;
    }

    let mut next_config = BTreeMap::new();
    if let Some(prev) = previous {
        for feature in &option.features {
            if let Some(val) = prev.config_values.get(&feature.id)
                && feature.accepts_value(val)
            {
                next_config.insert(feature.id.clone(), val.clone());
            }
        }
    }
    next.config_values = next_config;
    next
}

fn config_value_label(item: &SessionConfigValue) -> String {
    item.label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&item.value)
        .to_string()
}

fn localize_auth_source_label(
    source: &RuntimeAuthSource,
    raw: &str,
    locale: BotSpaceLocale,
) -> String {
    let trimmed = raw.trim();
    if matches!(source, RuntimeAuthSource::AgentAccount { .. })
        && (trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("agent account")
            || trimmed == "Agent 账号"
            || trimmed == "Agent 帳號")
    {
        return locale
            .tr("Agent account", "Agent 账户", "Agent 帳戶")
            .to_string();
    }
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    match source {
        RuntimeAuthSource::AgentAccount { .. } => locale
            .tr("Agent account", "Agent 账户", "Agent 帳戶")
            .to_string(),
        RuntimeAuthSource::ProviderProfile {
            provider_profile_id,
        } => provider_profile_id.as_str().to_string(),
        RuntimeAuthSource::ModelRoute { model_route_id } => model_route_id.as_str().to_string(),
    }
}

fn fallback_auth_source_label(source: &RuntimeAuthSource, locale: BotSpaceLocale) -> String {
    localize_auth_source_label(source, "", locale)
}

/// Produces concise display labels for the current selection.
pub fn summarize_runtime(
    catalog: Option<&SessionRuntimeOptionCatalog>,
    selection: Option<&SessionRuntimeSelection>,
    locale: BotSpaceLocale,
) -> BotRuntimeSummary {
    let Some(sel) = selection else {
        let placeholder = locale
            .tr("Auto (default)", "自动选择默认", "自動選擇預設")
            .to_string();
        return BotRuntimeSummary {
            agent_id: None,
            model_id: None,
            agent_label: placeholder.clone(),
            auth_source_label: locale.tr("Default", "默认", "預設").to_string(),
            model_label: placeholder.clone(),
            provider_model_label: placeholder.clone(),
            effort_label: None,
            options_summary: locale.tr("Default", "默认", "預設").to_string(),
            compact_label: placeholder,
            has_selection: false,
        };
    };

    let matched = catalog.and_then(|c| find_matching_option(c, sel));
    let agent_label = matched
        .map(|o| o.agent_label.clone())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            catalog.and_then(|c| {
                c.agents
                    .iter()
                    .find(|a| a.agent_id == sel.agent_id)
                    .map(|a| a.label.clone())
            })
        })
        .unwrap_or_else(|| sel.agent_id.as_str().to_string());

    let raw_auth_source_label = matched
        .map(|o| o.auth_source_label.clone())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            catalog.and_then(|c| {
                c.auth_sources
                    .iter()
                    .find(|s| s.agent_id == sel.agent_id && s.source == sel.auth_source)
                    .map(|s| s.label.clone())
            })
        })
        .unwrap_or_else(|| fallback_auth_source_label(&sel.auth_source, locale));
    let auth_source_label =
        localize_auth_source_label(&sel.auth_source, &raw_auth_source_label, locale);

    let model_label = matched
        .map(|o| o.model_label.clone())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| sel.model_id().map(|id| id.to_string()))
        .unwrap_or_else(|| {
            locale
                .tr("Agent default", "Agent 默认", "Agent 預設")
                .to_string()
        });

    let mut option_parts: Vec<String> = Vec::new();
    let explicit_effort_label = sel.reasoning_effort.as_deref().map(|effort| {
        matched
            .and_then(|o| o.reasoning_efforts.iter().find(|v| v.value == effort))
            .map(config_value_label)
            .unwrap_or_else(|| effort.to_string())
    });
    if let Some(label) = &explicit_effort_label {
        option_parts.push(label.clone());
    }
    let effort_label = explicit_effort_label.or_else(|| {
        let opt = matched?;
        let def_val = default_reasoning_effort(&opt.reasoning_efforts)?;
        opt.reasoning_efforts
            .iter()
            .find(|v| v.value == def_val)
            .map(config_value_label)
            .or(Some(def_val))
    });
    if let Some(mode) = sel.mode_id.as_deref() {
        let label = matched
            .and_then(|o| o.modes.iter().find(|v| v.value == mode))
            .map(config_value_label)
            .unwrap_or_else(|| mode.to_string());
        option_parts.push(label);
    }
    for (key, value) in &sel.config_values {
        if let Some(feat) = matched.and_then(|o| o.features.iter().find(|f| f.id == *key)) {
            let rendered = match feat.kind {
                SessionRuntimeFeatureKind::Toggle => {
                    if value == "true" {
                        format!("{}: {}", feat.label, locale.tr("On", "开", "開"))
                    } else {
                        format!("{}: {}", feat.label, locale.tr("Off", "关", "關"))
                    }
                }
                SessionRuntimeFeatureKind::Select => {
                    let vlabel = feat
                        .values
                        .iter()
                        .find(|v| v.value == *value)
                        .map(config_value_label)
                        .unwrap_or_else(|| value.clone());
                    format!("{}: {vlabel}", feat.label)
                }
                SessionRuntimeFeatureKind::String => format!("{}: {value}", feat.label),
            };
            option_parts.push(rendered);
        } else {
            option_parts.push(format!("{key}={value}"));
        }
    }

    let options_summary = if option_parts.is_empty() {
        locale.tr("Default", "默认", "預設").to_string()
    } else {
        option_parts.join(" · ")
    };

    let provider_model_label = format!("{auth_source_label}/{model_label}");

    let mut compact_parts = vec![agent_label.clone(), model_label.clone()];
    if let Some(first_opt) = option_parts.first() {
        compact_parts.push(first_opt.clone());
    }
    let compact_label = compact_parts.join(" · ");

    BotRuntimeSummary {
        agent_id: Some(sel.agent_id.clone()),
        model_id: sel.model_id().map(ToString::to_string),
        agent_label,
        auth_source_label,
        model_label,
        provider_model_label,
        effort_label,
        options_summary,
        compact_label,
        has_selection: true,
    }
}

/// Optional status chip metadata for a live Bot session's runtime state.
pub fn runtime_status_badge(
    state: Option<&AgentSessionRuntimeSelectionState>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    accent: Hsla,
    soft_tint: Hsla,
) -> Option<(&'static str, Hsla, Hsla)> {
    let st = state?;
    match st.status {
        SessionRuntimeSelectionStatus::Ready => None,
        SessionRuntimeSelectionStatus::Preparing => Some((
            locale.tr("Switching…", "切换中…", "切換中…"),
            soft_tint,
            accent,
        )),
        SessionRuntimeSelectionStatus::WaitingForCurrentWork => Some((
            locale.tr("Pending next turn", "下轮生效", "下輪生效"),
            with_alpha(theme.warning, 0.14),
            theme.warning,
        )),
        SessionRuntimeSelectionStatus::FailedUsingPrevious => Some((
            locale.tr("Switch failed", "切换失败", "切換失敗"),
            with_alpha(theme.danger, 0.14),
            theme.danger,
        )),
    }
}

fn availability_dot_color(availability: RuntimeAuthSourceAvailability, theme: SpaceTheme) -> Hsla {
    match availability {
        RuntimeAuthSourceAvailability::Available => theme.success,
        RuntimeAuthSourceAvailability::Verifying
        | RuntimeAuthSourceAvailability::DiscoveringModels => theme.warning,
        RuntimeAuthSourceAvailability::RequiresAuthentication
        | RuntimeAuthSourceAvailability::RequiresConfiguration
        | RuntimeAuthSourceAvailability::TemporarilyUnavailable
        | RuntimeAuthSourceAvailability::Unsupported => theme.danger,
    }
}

fn auth_availability_hint(
    availability: RuntimeAuthSourceAvailability,
    locale: BotSpaceLocale,
) -> Option<&'static str> {
    match availability {
        RuntimeAuthSourceAvailability::Available => None,
        RuntimeAuthSourceAvailability::RequiresAuthentication => Some(locale.tr(
            "Sign in required in Settings",
            "需在设置中登录认证",
            "需在設定中登入認證",
        )),
        RuntimeAuthSourceAvailability::RequiresConfiguration => Some(locale.tr(
            "Configure provider in Settings",
            "需在设置中配置供应商",
            "需在設定中配置供應商",
        )),
        RuntimeAuthSourceAvailability::Verifying => {
            Some(locale.tr("Verifying…", "正在验证…", "正在驗證…"))
        }
        RuntimeAuthSourceAvailability::DiscoveringModels => {
            Some(locale.tr("Discovering models…", "正在发现模型…", "正在發現模型…"))
        }
        RuntimeAuthSourceAvailability::TemporarilyUnavailable => {
            Some(locale.tr("Temporarily unavailable", "暂时不可用", "暫時不可用"))
        }
        RuntimeAuthSourceAvailability::Unsupported => {
            Some(locale.tr("Unsupported", "暂不支持", "暫不支援"))
        }
    }
}

fn pick_best_option_for<'a>(
    options: &[&'a SessionRuntimeOption],
) -> Option<&'a SessionRuntimeOption> {
    options
        .iter()
        .copied()
        .find(|opt| opt.availability == RuntimeOptionAvailability::Available)
        .or_else(|| options.first().copied())
}

#[allow(clippy::too_many_arguments)]
fn render_feature_control(
    feature: &SessionRuntimeFeature,
    active_selection: &SessionRuntimeSelection,
    accent: Hsla,
    soft_tint: Hsla,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    sig: BotRuntimePickerSignals,
    on_select: impl Fn(SessionRuntimeSelection) + Clone + 'static,
) -> impl IntoElement {
    let resolved_val = feature.value_for(&active_selection.config_values);
    let current_raw = resolved_val
        .as_ref()
        .map(|v| v.value.clone())
        .unwrap_or_default();

    let mut header = view().w_full().gap(px(2.0)).child(
        text(feature.label.clone())
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg_secondary),
    );
    if let Some(desc) = feature
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        header = header.child(
            text(desc.to_string())
                .text_size(px(10.5))
                .text_color(theme.fg_muted),
        );
    }

    match feature.kind {
        SessionRuntimeFeatureKind::Toggle => {
            let checked = current_raw == "true";
            let sel = active_selection.clone();
            let fid = feature.id.clone();
            let on_sel = on_select.clone();
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(view().flex_1().min_w(px(0.0)).child(header))
                .child(toggle_switch(checked, accent, theme, move || {
                    let mut next = sel.clone();
                    next.config_values.insert(
                        fid.clone(),
                        if checked { "false" } else { "true" }.to_string(),
                    );
                    on_sel(next);
                }))
        }
        SessionRuntimeFeatureKind::Select => {
            let mut pills = view().w_full().flex_row().flex_wrap().gap(px(5.0));
            for val in &feature.values {
                let is_selected = current_raw == val.value;
                let sel = active_selection.clone();
                let fid = feature.id.clone();
                let v = val.value.clone();
                let on_sel = on_select.clone();
                pills = pills.child(choice_pill(
                    config_value_label(val),
                    is_selected,
                    accent,
                    soft_tint,
                    theme,
                    move || {
                        let mut next = sel.clone();
                        next.config_values.insert(fid.clone(), v.clone());
                        on_sel(next);
                    },
                ));
            }
            view().w_full().gap(px(5.0)).child(header).child(pills)
        }
        SessionRuntimeFeatureKind::String => {
            let fid_read = feature.id.clone();
            let draft_val = sig
                .string_drafts
                .get()
                .get(&fid_read)
                .cloned()
                .unwrap_or_else(|| current_raw.clone());
            let fid_change = feature.id.clone();
            let fid_apply = feature.id.clone();
            let sel_apply = active_selection.clone();
            let on_sel_apply = on_select.clone();
            let draft_apply = draft_val.clone();
            let can_apply = !draft_val.trim().is_empty() && draft_val.trim() != current_raw;

            view().w_full().gap(px(5.0)).child(header).child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .px(px(9.0))
                            .py(px(5.0))
                            .rounded(px(9.0))
                            .bg(theme.input_bg)
                            .border_1()
                            .border_color(theme.border_subtle)
                            .child(
                                input()
                                    .w_full()
                                    .value(draft_val)
                                    .placeholder(feature.label.clone())
                                    .placeholder_color(theme.fg_muted)
                                    .caret_color(accent)
                                    .text_size(px(12.0))
                                    .text_color(theme.fg)
                                    .on_change(move |v: &str| {
                                        let mut map = sig.string_drafts.get();
                                        map.insert(fid_change.clone(), v.to_string());
                                        sig.string_drafts.set(map);
                                    }),
                            ),
                    )
                    .child(pill_button(
                        locale.tr("Apply", "应用", "套用"),
                        None,
                        if can_apply {
                            soft_tint
                        } else {
                            theme.surface_subtle
                        },
                        theme.surface_hover,
                        if can_apply { accent } else { theme.fg_muted },
                        None,
                        move || {
                            let trimmed = draft_apply.trim();
                            if !trimmed.is_empty() {
                                let mut next = sel_apply.clone();
                                next.config_values
                                    .insert(fid_apply.clone(), trimmed.to_string());
                                on_sel_apply(next);
                            }
                        },
                    )),
            )
        }
    }
}

/// Renders the unified 4-section Agent / Provider / Model / Runtime Options panel.
#[allow(clippy::too_many_arguments)]
pub fn render_runtime_config_panel(
    catalog: Option<&SessionRuntimeOptionCatalog>,
    active_selection: Option<&SessionRuntimeSelection>,
    scope_key: &str,
    mode: RuntimePickerMode,
    accent: Hsla,
    soft_tint: Hsla,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    sig: BotRuntimePickerSignals,
    on_select: impl Fn(SessionRuntimeSelection) + Clone + 'static,
    on_refresh: impl Fn() + Clone + 'static,
) -> impl IntoElement {
    let effective = resolve_effective_selection(catalog, active_selection);
    sig.sync_scope(scope_key, effective.as_ref());

    let Some(catalog) = catalog else {
        let on_ref = on_refresh.clone();
        return view()
            .w_full()
            .p(px(12.0))
            .rounded(px(12.0))
            .bg(theme.surface_subtle)
            .border_1()
            .border_color(theme.border_subtle)
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                text(locale.tr(
                    "Loading available Agents & models…",
                    "正在加载可用的 Agent 与模型目录…",
                    "正在載入可用的 Agent 與模型目錄…",
                ))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            )
            .child(pill_button(
                locale.tr("Refresh", "刷新", "重新整理"),
                Some(icons::refresh_cw()),
                theme.surface_card,
                theme.surface_hover,
                theme.fg_secondary,
                Some(theme.border_subtle),
                on_ref,
            ));
    };

    let agents = agents_for_catalog(catalog);
    if agents.is_empty() || catalog.options.is_empty() {
        let on_ref = on_refresh.clone();
        return view()
            .w_full()
            .p(px(12.0))
            .rounded(px(12.0))
            .bg(theme.surface_subtle)
            .border_1()
            .border_color(theme.border_subtle)
            .gap(px(8.0))
            .child(
                text(locale.tr(
                    "No Agents or model providers configured yet. Configure a provider or sign in to an Agent in Settings.",
                    "暂未检测到可用的 Agent 或模型供应商，请先在设置中配置供应商或登录 Agent 账号。",
                    "暫未偵測到可用的 Agent 或模型供應商，請先在設定中配置供應商或登入 Agent 帳號。",
                ))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
            )
            .child(
                view().flex_row().justify_end().child(pill_button(
                    locale.tr("Refresh", "刷新", "重新整理"),
                    Some(icons::refresh_cw()),
                    theme.surface_card,
                    theme.surface_hover,
                    theme.fg_secondary,
                    Some(theme.border_subtle),
                    on_ref,
                )),
            );
    }

    // Resolve browsed Agent (must exist in catalog agents)
    let browsed_agent = sig
        .browse_agent_id
        .get()
        .filter(|id| agents.iter().any(|a| &a.agent_id == id))
        .or_else(|| {
            effective
                .as_ref()
                .map(|s| s.agent_id.clone())
                .filter(|id| agents.iter().any(|a| &a.agent_id == id))
        })
        .unwrap_or_else(|| agents[0].agent_id.clone());

    // Resolve browsed Provider / Auth Source for browsed Agent
    let auth_sources = auth_sources_for_agent(catalog, &browsed_agent);
    let browsed_source = sig
        .browse_auth_source
        .get()
        .filter(|src| auth_sources.iter().any(|s| &s.source == src))
        .or_else(|| {
            effective
                .as_ref()
                .filter(|sel| sel.agent_id == browsed_agent)
                .map(|sel| sel.auth_source.clone())
                .filter(|src| auth_sources.iter().any(|s| &s.source == src))
        })
        .or_else(|| {
            auth_sources
                .iter()
                .find(|s| s.availability == RuntimeAuthSourceAvailability::Available)
                .map(|s| s.source.clone())
        })
        .or_else(|| auth_sources.first().map(|s| s.source.clone()));

    let mut container = view().w_full().gap(px(10.0));

    // Section 1: Agent
    let mut agent_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
    for agent in &agents {
        let is_selected = agent.agent_id == browsed_agent;
        let target_agent = agent.agent_id.clone();
        let next_sources = auth_sources_for_agent(catalog, &target_agent);
        let default_source = next_sources
            .iter()
            .find(|s| s.availability == RuntimeAuthSourceAvailability::Available)
            .or_else(|| next_sources.first())
            .map(|s| s.source.clone());
        let draft_selection = if mode == RuntimePickerMode::Draft {
            default_source.as_ref().and_then(|src| {
                let candidates = models_for_agent_and_source(catalog, &target_agent, src, "");
                pick_best_option_for(&candidates)
                    .map(|opt| build_selection_for_option(opt, effective.as_ref()))
            })
        } else {
            None
        };
        let on_sel = on_select.clone();
        agent_row = agent_row.child(choice_pill(
            agent.label.clone(),
            is_selected,
            accent,
            soft_tint,
            theme,
            move || {
                sig.browse_agent_id.set(Some(target_agent.clone()));
                sig.browse_auth_source.set(default_source.clone());
                sig.model_search.set(String::new());
                if let Some(sel) = draft_selection.clone() {
                    on_sel(sel);
                }
            },
        ));
    }

    container = container.child(
        view()
            .w_full()
            .gap(px(5.0))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(locale.tr("Agent", "Agent", "Agent"))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        button()
                            .on_press(on_refresh)
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.surface_hover))
                            .child(
                                svg(icons::refresh_cw())
                                    .size(px(11.0))
                                    .text_color(theme.fg_muted),
                            )
                            .child(
                                text(locale.tr("Refresh", "刷新", "重新整理"))
                                    .text_size(px(10.5))
                                    .text_color(theme.fg_muted),
                            ),
                    ),
            )
            .child(agent_row),
    );

    // Section 2: Provider / Auth Source
    if !auth_sources.is_empty() {
        let mut source_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
        let mut active_source_hint: Option<String> = None;

        for src in &auth_sources {
            let is_selected = browsed_source.as_ref() == Some(&src.source);
            if is_selected {
                if let Some(avail_hint) = auth_availability_hint(src.availability, locale) {
                    active_source_hint = Some(avail_hint.to_string());
                } else if let Some(acct) = src.account_hint.as_deref()
                    && !acct.trim().is_empty()
                {
                    active_source_hint = Some(acct.to_string());
                }
            }
            let target_source = src.source.clone();
            let draft_selection = if mode == RuntimePickerMode::Draft {
                let candidates =
                    models_for_agent_and_source(catalog, &browsed_agent, &target_source, "");
                pick_best_option_for(&candidates)
                    .map(|opt| build_selection_for_option(opt, effective.as_ref()))
            } else {
                None
            };
            let dot_col = availability_dot_color(src.availability, theme);
            let on_sel = on_select.clone();
            let label = src.label.clone();

            let mut pill = button()
                .on_press(move || {
                    sig.browse_auth_source.set(Some(target_source.clone()));
                    sig.model_search.set(String::new());
                    if let Some(sel) = draft_selection.clone() {
                        on_sel(sel);
                    }
                })
                .px(px(9.0))
                .h(px(26.0))
                .rounded_full()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .border_1()
                .transition_all()
                .duration(130.0)
                .active(|s| s.scale(0.96));

            if is_selected {
                pill = pill.bg(soft_tint).border_color(accent);
            } else {
                pill = pill
                    .bg(theme.surface_subtle)
                    .border_color(theme.border_subtle)
                    .hover(move |s| s.bg(theme.surface_hover));
            }

            source_row = source_row.child(
                pill.child(view().size(px(6.0)).rounded_full().bg(dot_col))
                    .child(
                        text(label)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if is_selected {
                                accent
                            } else {
                                theme.fg_secondary
                            })
                            .truncate(),
                    ),
            );
        }

        let mut source_sec = view()
            .w_full()
            .gap(px(5.0))
            .child(
                text(locale.tr(
                    "Provider / Auth",
                    "模型供应商 / 认证源",
                    "模型供應商 / 認證源",
                ))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg_muted),
            )
            .child(source_row);

        if let Some(hint) = active_source_hint {
            source_sec = source_sec.child(
                text(hint)
                    .text_size(px(10.5))
                    .text_color(theme.fg_muted)
                    .truncate(),
            );
        }

        container = container.child(source_sec);
    }

    // Section 3: Model list (with search when >= 6 models)
    if let Some(ref src) = browsed_source {
        let all_models = models_for_agent_and_source(catalog, &browsed_agent, src, "");
        let query = sig.model_search.get();
        let filtered_models = models_for_agent_and_source(catalog, &browsed_agent, src, &query);

        let mut model_sec = view().w_full().gap(px(5.0)).child(
            text(locale.tr("Model", "模型", "模型"))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg_muted),
        );

        if all_models.len() >= 6 || !query.is_empty() {
            model_sec = model_sec.child(
                view()
                    .w_full()
                    .px(px(9.0))
                    .py(px(5.0))
                    .rounded(px(9.0))
                    .bg(theme.input_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        svg(icons::search())
                            .size(px(12.0))
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        input()
                            .flex_1()
                            .min_w(px(0.0))
                            .value(query.clone())
                            .placeholder(locale.tr("Filter models…", "搜索模型…", "搜尋模型…"))
                            .placeholder_color(theme.fg_muted)
                            .caret_color(accent)
                            .text_size(px(12.0))
                            .text_color(theme.fg)
                            .on_change(move |v: &str| sig.model_search.set(v.to_string())),
                    ),
            );
        }

        let mut list = view().w_full().gap(px(3.0));
        if filtered_models.is_empty() {
            list = list.child(
                text(locale.tr(
                    "No matching models under this provider.",
                    "当前供应商下暂无匹配模型。",
                    "目前供應商下暫無符合的模型。",
                ))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
            );
        } else {
            for opt in filtered_models {
                let is_active = effective.as_ref().is_some_and(|sel| {
                    sel.agent_id == opt.selection.agent_id
                        && sel.auth_source == opt.selection.auth_source
                        && sel.model == opt.selection.model
                });
                let next_sel = build_selection_for_option(opt, effective.as_ref());
                let on_sel = on_select.clone();
                let unavailable = opt.availability != RuntimeOptionAvailability::Available;

                let mut row = button()
                    .on_press(move || {
                        on_sel(next_sel.clone());
                    })
                    .w_full()
                    .px(px(9.0))
                    .py(px(6.0))
                    .rounded(px(9.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .border_1()
                    .transition_all()
                    .duration(120.0);

                if is_active {
                    row = row.bg(soft_tint).border_color(accent);
                } else {
                    row = row
                        .bg(theme.canvas_bg)
                        .border_color(theme.border_subtle)
                        .hover(move |s| s.bg(theme.surface_hover));
                }

                let mut left = view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        text(opt.model_label.clone())
                            .text_size(px(12.0))
                            .font_weight(if is_active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if is_active {
                                accent
                            } else if unavailable {
                                theme.fg_muted
                            } else {
                                theme.fg
                            })
                            .truncate(),
                    );

                if opt.auto_routes && opt.member_count > 1 {
                    left = left.child(badge_pill(
                        format!("{}x", opt.member_count),
                        theme.surface_subtle,
                        theme.fg_muted,
                    ));
                }

                let mut right = view().flex_row().items_center().gap(px(4.0));
                if unavailable {
                    right = right.child(badge_pill(
                        match opt.availability {
                            RuntimeOptionAvailability::RequiresConfiguration => {
                                locale.tr("Setup", "需配置", "需配置")
                            }
                            _ => locale.tr("Unavailable", "不可用", "不可用"),
                        },
                        with_alpha(theme.warning, 0.14),
                        theme.warning,
                    ));
                }
                if is_active {
                    right = right.child(svg(icons::check()).size(px(13.0)).text_color(accent));
                }

                list = list.child(row.child(left).child(right));
            }
        }

        model_sec = model_sec.child(scroll().w_full().max_h(px(156.0)).child(list));
        container = container.child(model_sec);
    }

    // Section 4: Runtime Options (Reasoning effort, Mode, ACP Features) for active option
    if let Some(ref sel) = effective
        && let Some(active_opt) = find_matching_option(catalog, sel)
    {
        let has_efforts = !active_opt.reasoning_efforts.is_empty();
        let has_modes = !active_opt.modes.is_empty();
        let has_features = !active_opt.features.is_empty();

        if has_efforts || has_modes || has_features {
            let mut opts_box = view()
                .w_full()
                .p(px(9.0))
                .rounded(px(11.0))
                .bg(theme.canvas_bg)
                .border_1()
                .border_color(theme.border_subtle)
                .gap(px(8.0))
                .child(
                    text(locale.tr("Runtime options", "运行选项", "執行選項"))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg_muted),
                );

            if has_efforts {
                let mut effort_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
                // Default / Auto pill
                {
                    let is_default = sel.reasoning_effort.is_none();
                    let next_base = sel.clone();
                    let on_sel = on_select.clone();
                    effort_row = effort_row.child(choice_pill(
                        locale.tr("Default", "默认", "預設"),
                        is_default,
                        accent,
                        soft_tint,
                        theme,
                        move || {
                            let mut next = next_base.clone();
                            next.reasoning_effort = None;
                            on_sel(next);
                        },
                    ));
                }
                for effort in &active_opt.reasoning_efforts {
                    let is_selected =
                        sel.reasoning_effort.as_deref() == Some(effort.value.as_str());
                    let next_base = sel.clone();
                    let val = effort.value.clone();
                    let on_sel = on_select.clone();
                    effort_row = effort_row.child(choice_pill(
                        config_value_label(effort),
                        is_selected,
                        accent,
                        soft_tint,
                        theme,
                        move || {
                            let mut next = next_base.clone();
                            next.reasoning_effort = Some(val.clone());
                            on_sel(next);
                        },
                    ));
                }
                opts_box = opts_box.child(
                    view()
                        .w_full()
                        .gap(px(4.0))
                        .child(
                            text(locale.tr("Thinking depth", "思考深度", "思考深度"))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_secondary),
                        )
                        .child(effort_row),
                );
            }

            if has_modes {
                let mut mode_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
                {
                    let is_default = sel.mode_id.is_none();
                    let next_base = sel.clone();
                    let on_sel = on_select.clone();
                    mode_row = mode_row.child(choice_pill(
                        locale.tr("Default", "默认", "預設"),
                        is_default,
                        accent,
                        soft_tint,
                        theme,
                        move || {
                            let mut next = next_base.clone();
                            next.mode_id = None;
                            on_sel(next);
                        },
                    ));
                }
                for m in &active_opt.modes {
                    let is_selected = sel.mode_id.as_deref() == Some(m.value.as_str());
                    let next_base = sel.clone();
                    let val = m.value.clone();
                    let on_sel = on_select.clone();
                    mode_row = mode_row.child(choice_pill(
                        config_value_label(m),
                        is_selected,
                        accent,
                        soft_tint,
                        theme,
                        move || {
                            let mut next = next_base.clone();
                            next.mode_id = Some(val.clone());
                            on_sel(next);
                        },
                    ));
                }
                opts_box = opts_box.child(
                    view()
                        .w_full()
                        .gap(px(4.0))
                        .child(
                            text(locale.tr("Mode", "对话模式", "對話模式"))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_secondary),
                        )
                        .child(mode_row),
                );
            }

            for feature in &active_opt.features {
                opts_box = opts_box.child(render_feature_control(
                    feature,
                    sel,
                    accent,
                    soft_tint,
                    locale,
                    theme,
                    sig,
                    on_select.clone(),
                ));
            }

            container = container.child(opts_box);
        }
    }

    container
}

fn is_model_favorite(
    favorites: &[BotFavoriteRuntimeModel],
    agent_id: &AgentId,
    auth_source: &RuntimeAuthSource,
    model_key: &str,
) -> bool {
    favorites.iter().any(|fav| {
        &fav.agent_id == agent_id && &fav.auth_source == auth_source && fav.model_key == model_key
    })
}

fn model_count_label(count: usize, locale: BotSpaceLocale) -> String {
    match locale {
        BotSpaceLocale::ZhCn => format!("{count} 个模型"),
        BotSpaceLocale::ZhTw => format!("{count} 個模型"),
        _ => {
            if count == 1 {
                "1 model".to_string()
            } else {
                format!("{count} models")
            }
        }
    }
}

/// Renders the two-column docked Agent / Provider-Model / Runtime-Options
/// popover used by the Bot chat composer, matching the desktop session
/// composer's icon-only Agent strip, Favorites tab, full-bleed search bar,
/// collapsible provider accordions with star toggles, Configure Agent footer,
/// and neutral docked runtime options column.
#[allow(clippy::too_many_arguments)]
pub fn render_composer_runtime_popover(
    catalog: Option<&SessionRuntimeOptionCatalog>,
    active_selection: Option<&SessionRuntimeSelection>,
    agent_icons: &HashMap<AgentId, BotBrandIcon>,
    model_icons: &HashMap<String, BotBrandIcon>,
    source_icons: &HashMap<String, BotBrandIcon>,
    favorites: &[BotFavoriteRuntimeModel],
    scope_key: &str,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    sig: BotRuntimePickerSignals,
    on_select: impl Fn(SessionRuntimeSelection) + Clone + 'static,
    on_toggle_favorite: impl Fn(AgentId, RuntimeAuthSource, String) + Clone + 'static,
    on_configure_agent: impl Fn(AgentId) + Clone + 'static,
    on_refresh: impl Fn() + Clone + 'static,
    on_close: impl Fn() + Clone + 'static,
) -> impl IntoElement {
    let effective = resolve_effective_selection(catalog, active_selection);
    sig.sync_scope(scope_key, effective.as_ref());

    let rest_bg = with_alpha(theme.surface_elevated, 0.0);
    let hover_bg = with_alpha(theme.fg, if theme.dark { 0.08 } else { 0.05 });
    let selected_bg = with_alpha(theme.fg, if theme.dark { 0.11 } else { 0.06 });
    let selected_ring = with_alpha(theme.fg, if theme.dark { 0.09 } else { 0.07 });
    let hairline = theme.border;
    let mono_icon_color = with_alpha(theme.fg, 0.88);
    let semantic_blue = hsla(217.0, 0.88, if theme.dark { 0.64 } else { 0.50 }, 1.0);

    let Some(catalog) = catalog else {
        let on_ref = on_refresh.clone();
        return view()
            .w(px(320.0))
            .p(px(14.0))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                text(locale.tr(
                    "Loading available Agents & models…",
                    "正在加载可用的 Agent 与模型目录…",
                    "正在載入可用的 Agent 與模型目錄…",
                ))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            )
            .child(pill_button(
                locale.tr("Refresh", "刷新", "重新整理"),
                Some(icons::refresh_cw()),
                theme.surface_subtle,
                theme.surface_hover,
                theme.fg_secondary,
                Some(theme.border_subtle),
                on_ref,
            ));
    };

    let agents = agents_for_catalog(catalog);
    if agents.is_empty() || catalog.options.is_empty() {
        let on_ref = on_refresh.clone();
        return view()
            .w(px(320.0))
            .p(px(14.0))
            .gap(px(10.0))
            .child(
                text(locale.tr(
                    "No Agents or model providers configured yet. Configure a provider or sign in to an Agent in Settings.",
                    "暂未检测到可用的 Agent 或模型供应商，请先在设置中配置供应商或登录 Agent 账号。",
                    "暫未偵測到可用的 Agent 或模型供應商，請先在設定中配置供應商或登入 Agent 帳號。",
                ))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            )
            .child(
                view().flex_row().justify_end().child(pill_button(
                    locale.tr("Refresh", "刷新", "重新整理"),
                    Some(icons::refresh_cw()),
                    theme.surface_subtle,
                    theme.surface_hover,
                    theme.fg_secondary,
                    Some(theme.border_subtle),
                    on_ref,
                )),
            );
    }

    let favorites_active = sig.favorites_view.get();
    let browsed_agent = sig
        .browse_agent_id
        .get()
        .filter(|id| agents.iter().any(|a| &a.agent_id == id))
        .or_else(|| {
            effective
                .as_ref()
                .map(|s| s.agent_id.clone())
                .filter(|id| agents.iter().any(|a| &a.agent_id == id))
        })
        .unwrap_or_else(|| agents[0].agent_id.clone());

    let query_raw = sig.model_search.get();
    let query = query_raw.trim().to_ascii_lowercase();
    let collapsed_set = sig.collapsed_groups.get();

    // 1. Top horizontal icon-only Agent strip (leading Favorites Star + Agent brand logos)
    let mut agent_strip_row = view()
        .h_full()
        .px(px(8.0))
        .flex_row()
        .items_center()
        .gap(px(4.0));

    // Leading Favorites chip
    {
        let mut star_chip = button()
            .on_press(move || {
                sig.favorites_view.set(true);
            })
            .relative()
            .size(px(32.0))
            .flex_shrink_0()
            .rounded(px(8.0))
            .bg(if favorites_active {
                selected_bg
            } else {
                rest_bg
            })
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| {
                s.bg(if favorites_active {
                    selected_bg
                } else {
                    hover_bg
                })
            })
            .child(
                svg(icons::star(favorites_active))
                    .size(px(16.0))
                    .text_color(if favorites_active {
                        theme.warning
                    } else {
                        theme.fg_muted
                    }),
            );
        if favorites_active {
            star_chip = star_chip.child(
                view()
                    .absolute()
                    .bottom(px(0.0))
                    .left(px(8.0))
                    .right(px(8.0))
                    .h(px(2.0))
                    .rounded_full()
                    .bg(theme.fg),
            );
        }
        agent_strip_row = agent_strip_row.child(star_chip);
    }

    // One icon-only brand logo chip per Agent
    for agent in &agents {
        let is_active = !favorites_active && agent.agent_id == browsed_agent;
        let target_agent = agent.agent_id.clone();
        let brand = agent_icons.get(&agent.agent_id);
        let mut chip = button()
            .on_press(move || {
                sig.favorites_view.set(false);
                sig.browse_agent_id.set(Some(target_agent.clone()));
                sig.browse_auth_source.set(None);
            })
            .relative()
            .size(px(32.0))
            .flex_shrink_0()
            .rounded(px(8.0))
            .bg(if is_active { selected_bg } else { rest_bg })
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(if is_active { selected_bg } else { hover_bg }))
            .child(render_brand_icon(
                brand,
                icons::cpu(),
                18.0,
                theme.fg_secondary,
                mono_icon_color,
            ));
        if is_active {
            chip = chip.child(
                view()
                    .absolute()
                    .bottom(px(0.0))
                    .left(px(8.0))
                    .right(px(8.0))
                    .h(px(2.0))
                    .rounded_full()
                    .bg(theme.fg),
            );
        }
        agent_strip_row = agent_strip_row.child(chip);
    }

    let agent_strip = view()
        .w_full()
        .h(px(40.0))
        .flex_shrink_0()
        .border_b_1()
        .border_color(hairline)
        .child(
            scroll()
                .horizontal()
                .w_full()
                .h_full()
                .child(agent_strip_row),
        );

    // 2. Full-bleed Search row
    let mut search_row = view()
        .w_full()
        .h(px(40.0))
        .flex_shrink_0()
        .px(px(12.0))
        .border_b_1()
        .border_color(hairline)
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            svg(icons::search())
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(theme.fg_muted),
        )
        .child(
            input()
                .flex_1()
                .min_w(px(0.0))
                .value(query_raw.clone())
                .placeholder(locale.tr(
                    "Search providers and models",
                    "搜索模型供应商与模型",
                    "搜尋模型供應商與模型",
                ))
                .placeholder_color(theme.fg_muted)
                .caret_color(theme.fg)
                .text_size(px(12.5))
                .text_color(theme.fg)
                .on_change(move |v: &str| sig.model_search.set(v.to_string())),
        );
    if !query_raw.is_empty() {
        search_row = search_row.child(
            button()
                .on_press(move || sig.model_search.set(String::new()))
                .size(px(20.0))
                .flex_shrink_0()
                .rounded(px(5.0))
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .child(
                    svg(icons::x_mark())
                        .size(px(12.0))
                        .text_color(theme.fg_muted),
                ),
        );
    }

    // 3. Scrollable collapsible Provider -> Model groups
    let target_agents: Vec<AgentId> = if favorites_active {
        agents.iter().map(|a| a.agent_id.clone()).collect()
    } else {
        vec![browsed_agent.clone()]
    };

    let mut groups_list = view().w_full().p(px(6.0)).gap(px(4.0));
    let mut any_model_matched = false;

    for agent_id in &target_agents {
        let sources = auth_sources_for_agent(catalog, agent_id);
        for source in &sources {
            let localized_source_label =
                localize_auth_source_label(&source.source, &source.label, locale);
            let source_matches_query = !query.is_empty()
                && (localized_source_label.to_ascii_lowercase().contains(&query)
                    || source.label.to_ascii_lowercase().contains(&query)
                    || source
                        .account_hint
                        .as_deref()
                        .is_some_and(|h| h.to_ascii_lowercase().contains(&query)));
            let filter_query = if source_matches_query { "" } else { &query };
            let mut models =
                models_for_agent_and_source(catalog, agent_id, &source.source, filter_query);
            if favorites_active {
                models.retain(|opt| {
                    let key = runtime_model_selection_key(&opt.selection.model);
                    is_model_favorite(
                        favorites,
                        &opt.selection.agent_id,
                        &opt.selection.auth_source,
                        &key,
                    )
                });
            }
            if models.is_empty() {
                continue;
            }
            any_model_matched = true;

            let group_key = format!("{}:{}", agent_id.as_str(), source.source.id());
            let is_collapsed = query.is_empty() && collapsed_set.contains(&group_key);
            let toggle_group_key = group_key.clone();

            let group_icon = match source.kind {
                RuntimeAuthSourceKind::AgentAccount => render_brand_icon(
                    agent_icons.get(agent_id),
                    icons::cpu(),
                    16.0,
                    theme.fg_secondary,
                    mono_icon_color,
                ),
                RuntimeAuthSourceKind::ModelRoute => render_brand_icon(
                    None,
                    icons::directions(),
                    16.0,
                    theme.primary,
                    mono_icon_color,
                ),
                RuntimeAuthSourceKind::ProviderProfile => render_brand_icon(
                    source_icons.get(&group_key),
                    icons::database(),
                    16.0,
                    semantic_blue,
                    mono_icon_color,
                ),
            };

            let group_header = button()
                .on_press(move || {
                    let mut next = sig.collapsed_groups.get();
                    if !next.remove(&toggle_group_key) {
                        next.insert(toggle_group_key.clone());
                    }
                    sig.collapsed_groups.set(next);
                })
                .w_full()
                .h(px(32.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .bg(rest_bg)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(group_icon)
                        .child(
                            text(localized_source_label)
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        ),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            text(model_count_label(models.len(), locale))
                                .text_size(px(11.5))
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            svg(if is_collapsed {
                                icons::chevron_down()
                            } else {
                                icons::chevron_up()
                            })
                            .size(px(13.0))
                            .text_color(theme.fg_muted),
                        ),
                );

            let mut group_block = view().w_full().gap(px(2.0)).child(group_header);

            if !is_collapsed {
                let mut model_rows = view().w_full().gap(px(2.0));
                for opt in models {
                    let is_selected = effective.as_ref().is_some_and(|sel| {
                        sel.agent_id == opt.selection.agent_id
                            && sel.auth_source == opt.selection.auth_source
                            && sel.model == opt.selection.model
                    });
                    let model_key = runtime_model_selection_key(&opt.selection.model);
                    let is_fav = is_model_favorite(
                        favorites,
                        &opt.selection.agent_id,
                        &opt.selection.auth_source,
                        &model_key,
                    );
                    let next_sel = build_selection_for_option(opt, effective.as_ref());
                    let next_agent = opt.selection.agent_id.clone();
                    let next_src = opt.selection.auth_source.clone();
                    let on_sel = on_select.clone();
                    let on_cl = on_close.clone();

                    let fav_agent = opt.selection.agent_id.clone();
                    let fav_source = opt.selection.auth_source.clone();
                    let fav_key = model_key.clone();
                    let on_fav = on_toggle_favorite.clone();

                    let label = if opt.model_label.trim().is_empty() {
                        opt.selection
                            .model_id()
                            .map(ToString::to_string)
                            .unwrap_or_else(|| {
                                locale
                                    .tr("Agent default", "Agent 默认", "Agent 預設")
                                    .to_string()
                            })
                    } else {
                        opt.model_label.clone()
                    };
                    let unavailable = opt.availability != RuntimeOptionAvailability::Available;
                    let model_icon = opt.selection.model_id().and_then(|id| model_icons.get(id));

                    let mut pick_btn = button()
                        .on_press(move || {
                            sig.browse_agent_id.set(Some(next_agent.clone()));
                            sig.browse_auth_source.set(Some(next_src.clone()));
                            on_sel(next_sel.clone());
                            on_cl();
                        })
                        .flex_1()
                        .min_w(px(0.0))
                        .h_full()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .child(render_brand_icon(
                            model_icon,
                            icons::sparkles(),
                            15.5,
                            semantic_blue,
                            mono_icon_color,
                        ))
                        .child(
                            text(label)
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(12.5))
                                .font_weight(if is_selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if unavailable {
                                    theme.fg_muted
                                } else {
                                    theme.fg
                                })
                                .truncate(),
                        );

                    if is_selected {
                        pick_btn = pick_btn.child(
                            svg(icons::check())
                                .size(px(14.0))
                                .flex_shrink_0()
                                .text_color(theme.fg),
                        );
                    } else if unavailable {
                        pick_btn = pick_btn.child(badge_pill(
                            locale.tr("Unavailable", "不可用", "不可用"),
                            with_alpha(theme.warning, 0.14),
                            theme.warning,
                        ));
                    }

                    let star_btn = button()
                        .on_press(move || {
                            on_fav(fav_agent.clone(), fav_source.clone(), fav_key.clone());
                        })
                        .size(px(22.0))
                        .flex_shrink_0()
                        .rounded(px(6.0))
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .child(
                            svg(icons::star(is_fav))
                                .size(px(13.0))
                                .text_color(if is_fav {
                                    theme.warning
                                } else {
                                    with_alpha(theme.fg_muted, 0.72)
                                }),
                        );

                    let mut row = view()
                        .w_full()
                        .h(px(30.0))
                        .pl(px(22.0))
                        .pr(px(4.0))
                        .rounded(px(6.0))
                        .bg(if is_selected { selected_bg } else { rest_bg })
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .hover(move |s| s.bg(if is_selected { selected_bg } else { hover_bg }))
                        .child(pick_btn)
                        .child(star_btn);
                    if is_selected {
                        row = row.border_1().border_color(selected_ring);
                    }
                    model_rows = model_rows.child(row);
                }
                group_block = group_block.child(model_rows);
            }

            groups_list = groups_list.child(group_block);
        }
    }

    if !any_model_matched {
        let empty_msg = if favorites_active && query.is_empty() {
            locale.tr(
                "No starred models yet. Click ☆ next to a model to pin it here.",
                "还没有收藏模型，点击模型右侧星标即可收藏到这里。",
                "還沒有收藏模型，點擊模型右側星標即可收藏到這裡。",
            )
        } else {
            locale.tr("No matching models", "没有匹配的模型", "沒有符合的模型")
        };
        groups_list = groups_list.child(
            view()
                .w_full()
                .py(px(28.0))
                .px(px(14.0))
                .items_center()
                .child(
                    text(empty_msg)
                        .text_size(px(12.0))
                        .text_color(theme.fg_muted),
                ),
        );
    }

    // 4. Bottom Footer: "Configure Agent"
    let cfg_agent = browsed_agent.clone();
    let on_cfg = on_configure_agent.clone();
    let on_cl_footer = on_close.clone();
    let footer = view()
        .w_full()
        .flex_shrink_0()
        .border_t_1()
        .border_color(hairline)
        .p(px(6.0))
        .child(
            button()
                .on_press(move || {
                    on_cl_footer();
                    on_cfg(cfg_agent.clone());
                })
                .w_full()
                .h(px(32.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .bg(rest_bg)
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .child(
                    svg(icons::settings())
                        .size(px(14.0))
                        .flex_shrink_0()
                        .text_color(theme.fg_secondary),
                )
                .child(
                    text(locale.tr("Configure Agent", "配置 Agent", "配置 Agent"))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                ),
        );

    let left_col = view()
        .w(px(320.0))
        .h_full()
        .flex_shrink_0()
        .flex_col()
        .child(agent_strip)
        .child(search_row)
        .child(scroll().flex_1().min_h(px(0.0)).w_full().child(groups_list))
        .child(footer);

    // 5. Right docked column: Thinking depth, Conversation mode, Runtime Features
    let docked_options = effective.as_ref().and_then(|sel| {
        let active_opt = find_matching_option(catalog, sel)?;
        let has_efforts = !active_opt.reasoning_efforts.is_empty();
        let has_modes = !active_opt.modes.is_empty();
        let has_features = !active_opt.features.is_empty();
        if !has_efforts && !has_modes && !has_features {
            return None;
        }

        let mut opts = view().w_full().p(px(8.0)).gap(px(12.0));

        if has_efforts {
            let def_effort = default_reasoning_effort(&active_opt.reasoning_efforts);
            let mut effort_col = view().w_full().gap(px(2.0));
            for effort in &active_opt.reasoning_efforts {
                let is_default_choice = def_effort.as_deref() == Some(effort.value.as_str());
                let is_selected = sel.reasoning_effort.as_deref() == Some(effort.value.as_str())
                    || (sel.reasoning_effort.is_none() && is_default_choice);
                let next_base = sel.clone();
                let val = effort.value.clone();
                let on_sel = on_select.clone();
                effort_col = effort_col.child(render_docked_option_row(
                    config_value_label(effort),
                    is_selected,
                    is_default_choice,
                    locale,
                    theme,
                    move || {
                        let mut next = next_base.clone();
                        next.reasoning_effort = Some(val.clone());
                        on_sel(next);
                    },
                ));
            }
            opts = opts.child(
                view()
                    .w_full()
                    .gap(px(4.0))
                    .child(
                        view()
                            .w_full()
                            .px(px(8.0))
                            .py(px(4.0))
                            .flex_row()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                svg(icons::brain())
                                    .size(px(14.5))
                                    .flex_shrink_0()
                                    .text_color(theme.success),
                            )
                            .child(
                                text(locale.tr("Thinking depth", "思考深度", "思考深度"))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg_muted),
                            ),
                    )
                    .child(effort_col),
            );
        }

        if has_modes {
            let def_mode = active_opt.selection.mode_id.as_deref();
            let mut mode_col = view().w_full().gap(px(2.0));
            for m in &active_opt.modes {
                let is_default_choice = def_mode == Some(m.value.as_str());
                let is_selected = sel.mode_id.as_deref() == Some(m.value.as_str())
                    || (sel.mode_id.is_none() && is_default_choice);
                let next_base = sel.clone();
                let val = m.value.clone();
                let on_sel = on_select.clone();
                mode_col = mode_col.child(render_docked_option_row(
                    config_value_label(m),
                    is_selected,
                    is_default_choice,
                    locale,
                    theme,
                    move || {
                        let mut next = next_base.clone();
                        next.mode_id = Some(val.clone());
                        on_sel(next);
                    },
                ));
            }
            opts = opts.child(
                view()
                    .w_full()
                    .gap(px(4.0))
                    .child(
                        view()
                            .w_full()
                            .px(px(8.0))
                            .py(px(4.0))
                            .flex_row()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                svg(icons::shield_alert())
                                    .size(px(14.5))
                                    .flex_shrink_0()
                                    .text_color(theme.success),
                            )
                            .child(
                                text(locale.tr("Conversation mode", "对话模式", "對話模式"))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg_muted),
                            ),
                    )
                    .child(mode_col),
            );
        }

        if has_features {
            let mut feat_col = view().w_full().gap(px(8.0));
            for feature in &active_opt.features {
                feat_col = feat_col.child(render_feature_control(
                    feature,
                    sel,
                    theme.fg,
                    selected_bg,
                    locale,
                    theme,
                    sig,
                    on_select.clone(),
                ));
            }
            opts = opts.child(
                view()
                    .w_full()
                    .gap(px(4.0))
                    .child(
                        view()
                            .w_full()
                            .px(px(8.0))
                            .py(px(4.0))
                            .flex_row()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                svg(icons::zap())
                                    .size(px(14.0))
                                    .flex_shrink_0()
                                    .text_color(theme.warning),
                            )
                            .child(
                                text(locale.tr("Options", "高级选项", "進階選項"))
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg_muted),
                            ),
                    )
                    .child(view().w_full().px(px(4.0)).child(feat_col)),
            );
        }

        Some(
            view()
                .w(px(200.0))
                .h_full()
                .flex_shrink_0()
                .border_l_1()
                .border_color(hairline)
                .child(scroll().flex_1().min_h(px(0.0)).w_full().child(opts)),
        )
    });

    let total_width = if docked_options.is_some() {
        520.0
    } else {
        320.0
    };
    let mut panel = view()
        .w(px(total_width))
        .h(px(448.0))
        .flex_row()
        .items_stretch()
        .child(left_col);

    if let Some(right_col) = docked_options {
        panel = panel.child(right_col);
    }

    panel
}

fn render_docked_option_row(
    label: String,
    is_selected: bool,
    is_default: bool,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let rest_bg = with_alpha(theme.surface_elevated, 0.0);
    let hover_bg = with_alpha(theme.fg, if theme.dark { 0.08 } else { 0.05 });
    let selected_bg = with_alpha(theme.fg, if theme.dark { 0.11 } else { 0.06 });
    let selected_ring = with_alpha(theme.fg, if theme.dark { 0.09 } else { 0.07 });

    let mut right_cluster = view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(6.0));
    if is_default {
        right_cluster = right_cluster.child(
            text(locale.tr("Default", "默认", "預設"))
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(with_alpha(theme.fg_muted, 0.72)),
        );
    }
    if is_selected {
        right_cluster = right_cluster.child(
            svg(icons::check())
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(theme.fg),
        );
    }

    let mut row = button()
        .on_press(on_press)
        .w_full()
        .h(px(30.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .bg(if is_selected { selected_bg } else { rest_bg })
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(if is_selected { selected_bg } else { hover_bg }))
        .child(
            text(label)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.5))
                .font_weight(if is_selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(theme.fg)
                .truncate(),
        );
    if is_default || is_selected {
        row = row.child(right_cluster);
    }
    if is_selected {
        row = row.border_1().border_color(selected_ring);
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{AgentAuthModelCatalogStatus, ProviderProfileId, RuntimeAuthSourceKind};

    fn sample_catalog() -> SessionRuntimeOptionCatalog {
        let claude = AgentId::parse("claude").expect("claude");
        let codex = AgentId::parse("codex").expect("codex");
        let p_anth = ProviderProfileId::parse("provider_anthropic").expect("p_anth");
        let p_oai = ProviderProfileId::parse("provider_openai").expect("p_oai");

        let mut claude_opt = SessionRuntimeOption {
            selection: SessionRuntimeSelection::provider(
                claude.clone(),
                p_anth.clone(),
                "claude-sonnet-4-5",
            ),
            agent_label: "Claude Code".to_string(),
            auth_source_label: "Anthropic Direct".to_string(),
            model_label: "Claude Sonnet 4.5".to_string(),
            reasoning_efforts: vec![
                SessionConfigValue {
                    value: "low".to_string(),
                    label: Some("Low".to_string()),
                },
                SessionConfigValue {
                    value: "high".to_string(),
                    label: Some("High".to_string()),
                },
            ],
            modes: vec![
                SessionConfigValue {
                    value: "code".to_string(),
                    label: Some("Code".to_string()),
                },
                SessionConfigValue {
                    value: "plan".to_string(),
                    label: Some("Plan".to_string()),
                },
            ],
            features: vec![SessionRuntimeFeature {
                id: "fast_mode".to_string(),
                label: "Fast Mode".to_string(),
                description: None,
                kind: SessionRuntimeFeatureKind::Toggle,
                current_value: None,
                default_value: Some(SessionConfigValue {
                    value: "false".to_string(),
                    label: None,
                }),
                values: Vec::new(),
            }],
            availability: RuntimeOptionAvailability::Available,
            member_count: 1,
            auto_routes: false,
        };
        claude_opt.selection.reasoning_effort = Some("low".to_string());

        let codex_opt = SessionRuntimeOption {
            selection: SessionRuntimeSelection::provider(
                codex.clone(),
                p_oai.clone(),
                "gpt-5-codex",
            ),
            agent_label: "Codex".to_string(),
            auth_source_label: "OpenAI API".to_string(),
            model_label: "GPT-5 Codex".to_string(),
            reasoning_efforts: vec![SessionConfigValue {
                value: "high".to_string(),
                label: Some("High".to_string()),
            }],
            modes: Vec::new(),
            features: Vec::new(),
            availability: RuntimeOptionAvailability::Available,
            member_count: 1,
            auto_routes: false,
        };

        SessionRuntimeOptionCatalog {
            revision: 1,
            agents: vec![
                RuntimeAgentSummary {
                    agent_id: claude.clone(),
                    label: "Claude Code".to_string(),
                },
                RuntimeAgentSummary {
                    agent_id: codex.clone(),
                    label: "Codex".to_string(),
                },
            ],
            auth_sources: vec![
                RuntimeAuthSourceSummary {
                    source: RuntimeAuthSource::provider_profile(p_anth),
                    auth_source_revision: 1,
                    agent_id: claude,
                    label: "Anthropic Direct".to_string(),
                    kind: RuntimeAuthSourceKind::ProviderProfile,
                    availability: RuntimeAuthSourceAvailability::Available,
                    account_hint: Some("api.anthropic.com".to_string()),
                    model_catalog_status: AgentAuthModelCatalogStatus::Available,
                    supported_actions: Vec::new(),
                },
                RuntimeAuthSourceSummary {
                    source: RuntimeAuthSource::provider_profile(p_oai),
                    auth_source_revision: 1,
                    agent_id: codex,
                    label: "OpenAI API".to_string(),
                    kind: RuntimeAuthSourceKind::ProviderProfile,
                    availability: RuntimeAuthSourceAvailability::Available,
                    account_hint: None,
                    model_catalog_status: AgentAuthModelCatalogStatus::Available,
                    supported_actions: Vec::new(),
                },
            ],
            options: vec![claude_opt, codex_opt],
        }
    }

    #[test]
    fn build_selection_preserves_supported_options_and_prunes_unsupported() {
        let catalog = sample_catalog();
        let mut prev = catalog.options[0].selection.clone();
        prev.reasoning_effort = Some("high".to_string());
        prev.mode_id = Some("plan".to_string());
        prev.config_values
            .insert("fast_mode".to_string(), "true".to_string());

        // Switching to Codex keeps supported `high` reasoning effort, drops unsupported mode/feature.
        let switched = build_selection_for_option(&catalog.options[1], Some(&prev));
        assert_eq!(switched.agent_id.as_str(), "codex");
        assert_eq!(switched.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(switched.mode_id, None);
        assert!(switched.config_values.is_empty());

        // Switching back to Claude keeps `high` effort as well.
        let switched_back = build_selection_for_option(&catalog.options[0], Some(&switched));
        assert_eq!(switched_back.agent_id.as_str(), "claude");
        assert_eq!(switched_back.reasoning_effort.as_deref(), Some("high"));
    }

    #[test]
    fn summarize_runtime_formats_all_four_axes() {
        let catalog = sample_catalog();
        let mut sel = catalog.options[0].selection.clone();
        sel.reasoning_effort = Some("high".to_string());
        sel.mode_id = Some("plan".to_string());
        sel.config_values
            .insert("fast_mode".to_string(), "true".to_string());

        let summary = summarize_runtime(Some(&catalog), Some(&sel), BotSpaceLocale::ZhCn);
        assert!(summary.has_selection);
        assert_eq!(
            summary.agent_id.as_ref().map(|a| a.as_str()),
            Some("claude")
        );
        assert_eq!(summary.model_id.as_deref(), Some("claude-sonnet-4-5"));
        assert_eq!(summary.agent_label, "Claude Code");
        assert_eq!(summary.auth_source_label, "Anthropic Direct");
        assert_eq!(summary.model_label, "Claude Sonnet 4.5");
        assert_eq!(
            summary.provider_model_label,
            "Anthropic Direct/Claude Sonnet 4.5"
        );
        assert_eq!(summary.effort_label.as_deref(), Some("High"));
        assert_eq!(summary.options_summary, "High · Plan · Fast Mode: 开");
        assert_eq!(
            summary.compact_label,
            "Claude Code · Claude Sonnet 4.5 · High"
        );
    }

    #[test]
    fn default_reasoning_effort_prefers_xhigh_then_high_then_medium() {
        let mk = |v: &str| SessionConfigValue {
            value: v.to_string(),
            label: None,
        };
        assert_eq!(
            default_reasoning_effort(&[mk("low"), mk("medium"), mk("high"), mk("xhigh")]),
            Some("xhigh".to_string())
        );
        assert_eq!(
            default_reasoning_effort(&[mk("low"), mk("medium"), mk("high")]),
            Some("high".to_string())
        );
        assert_eq!(
            default_reasoning_effort(&[mk("low"), mk("medium")]),
            Some("medium".to_string())
        );
        assert_eq!(
            default_reasoning_effort(&[mk("low")]),
            Some("low".to_string())
        );
        assert_eq!(default_reasoning_effort(&[]), None);
    }

    #[test]
    fn runtime_model_selection_key_matches_desktop_format() {
        assert_eq!(
            runtime_model_selection_key(&RuntimeModelSelection::Explicit {
                model_id: "gemini-4-neon".to_string(),
            }),
            "model:gemini-4-neon"
        );
        assert_eq!(
            runtime_model_selection_key(&RuntimeModelSelection::AgentDefault),
            "agent-default"
        );
    }

    #[test]
    fn models_for_agent_and_source_filters_by_query() {
        let catalog = sample_catalog();
        let claude = AgentId::parse("claude").unwrap();
        let src = catalog.options[0].selection.auth_source.clone();
        assert_eq!(
            models_for_agent_and_source(&catalog, &claude, &src, "sonnet").len(),
            1
        );
        assert_eq!(
            models_for_agent_and_source(&catalog, &claude, &src, "nonexistent").len(),
            0
        );
    }
}
