//! Shared Agent / Provider / Model / Runtime-Options picker for Vibex Bots.
//!
//! Used across three Bot Space surfaces:
//! - Create Bot Studio (`draft` mode)
//! - Direct Bot Chat composer popover (`live` mode)
//! - Bot Inspector Details card (`live` mode)

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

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
    bridge::{BotBrandIcon, BotFavoriteRuntimeModel, BotSpaceLocale, SharedMap},
    controls::{badge_pill, choice_pill, pill_button, toggle_switch},
    icons,
    theme::{SpaceTheme, with_alpha},
};

const PANEL_HEIGHT_PX: f32 = 448.0;
const LEFT_COL_WIDTH_PX: f32 = 320.0;
const RIGHT_COL_WIDTH_PX: f32 = 212.0;
const HEADER_STRIP_HEIGHT_PX: f32 = 40.0;
const SEARCH_ROW_HEIGHT_PX: f32 = 40.0;
const FOOTER_HEIGHT_PX: f32 = 45.0;
const DEFAULT_LIST_VIEWPORT_HEIGHT_PX: f32 =
    PANEL_HEIGHT_PX - HEADER_STRIP_HEIGHT_PX - SEARCH_ROW_HEIGHT_PX - FOOTER_HEIGHT_PX;
const LIST_PAD_Y_PX: f32 = 6.0;
const GROUP_GAP_PX: f32 = 4.0;
const GROUP_HEADER_HEIGHT_PX: f32 = 32.0;
const GROUP_INNER_GAP_PX: f32 = 2.0;
const MODEL_ROW_HEIGHT_PX: f32 = 30.0;
const MODEL_ROW_GAP_PX: f32 = 2.0;
const AGENT_STRIP_PAD_X_PX: f32 = 8.0;
const AGENT_CHIP_SIZE_PX: f32 = 32.0;
const AGENT_CHIP_GAP_PX: f32 = 4.0;
const REVEAL_MARGIN_PX: f32 = 8.0;

/// Local reactive browse/search/scroll state for [`render_reactive_runtime_popover_card`],
/// [`render_composer_runtime_popover`], and [`render_runtime_popover_card`].
#[derive(Clone, Copy)]
pub struct BotRuntimePickerSignals {
    pub synced_key: Signal<Option<String>>,
    pub browse_agent_id: Signal<Option<AgentId>>,
    pub browse_auth_source: Signal<Option<RuntimeAuthSource>>,
    pub model_search: Signal<String>,
    pub string_drafts: Signal<HashMap<String, String>>,
    pub favorites_view: Signal<bool>,
    pub collapsed_groups: Signal<HashSet<String>>,
    pub keyboard_index: Signal<Option<usize>>,
    pub list_scroll_y: Signal<f32>,
    pub right_scroll_y: Signal<f32>,
    pub agent_scroll_x: Signal<f32>,
    pub list_viewport_height: Signal<f32>,
    pub agent_viewport_width: Signal<f32>,
    pub reveal_selected_pending: Signal<bool>,
    pub reveal_agent_pending: Signal<bool>,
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
            keyboard_index: signal(None),
            list_scroll_y: signal(0.0),
            right_scroll_y: signal(0.0),
            agent_scroll_x: signal(0.0),
            list_viewport_height: signal(DEFAULT_LIST_VIEWPORT_HEIGHT_PX),
            agent_viewport_width: signal(LEFT_COL_WIDTH_PX),
            reveal_selected_pending: signal(false),
            reveal_agent_pending: signal(false),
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
        self.keyboard_index.set(None);
        self.list_scroll_y.set(0.0);
        self.right_scroll_y.set(0.0);
        self.agent_scroll_x.set(0.0);
        self.list_viewport_height
            .set(DEFAULT_LIST_VIEWPORT_HEIGHT_PX);
        self.agent_viewport_width.set(LEFT_COL_WIDTH_PX);
        self.reveal_selected_pending.set(false);
        self.reveal_agent_pending.set(false);
    }

    /// Re-seeds browse tabs, expands the active model's provider group, clears
    /// stale search/keyboard state, and arms scroll-to-selection whenever the
    /// picker opens.
    pub fn prepare_open(&self, scope_key: &str, active: Option<&SessionRuntimeSelection>) {
        self.synced_key.set(Some(scope_key.to_string()));
        self.browse_agent_id
            .set(active.map(|sel| sel.agent_id.clone()));
        self.browse_auth_source
            .set(active.map(|sel| sel.auth_source.clone()));
        self.model_search.set(String::new());
        self.string_drafts.set(HashMap::new());
        self.favorites_view.set(false);
        self.keyboard_index.set(None);
        self.right_scroll_y.set(0.0);
        if let Some(sel) = active {
            self.ensure_group_expanded(&sel.agent_id, &sel.auth_source);
        }
        self.reveal_selected_pending.set(true);
        self.reveal_agent_pending.set(true);
    }

    /// Ensures the provider accordion group for `(agent_id, auth_source)` is open
    /// so the active model is never hidden behind a previously collapsed group.
    pub fn ensure_group_expanded(&self, agent_id: &AgentId, auth_source: &RuntimeAuthSource) {
        let key = provider_group_key(agent_id, auth_source);
        let was_collapsed = self
            .collapsed_groups
            .with_untracked(|set| set.contains(&key));
        if was_collapsed {
            let mut next = self.collapsed_groups.get_untracked();
            next.remove(&key);
            self.collapsed_groups.set(next);
        }
    }

    /// Re-seeds browse tabs when the target scope (e.g. active Bot or initial selection) changes.
    pub fn sync_scope(&self, scope_key: &str, active: Option<&SessionRuntimeSelection>) {
        let should_sync = self
            .synced_key
            .with_untracked(|cur| cur.as_deref() != Some(scope_key));
        if should_sync {
            self.prepare_open(scope_key, active);
        }
    }
}

fn provider_group_key(agent_id: &AgentId, auth_source: &RuntimeAuthSource) -> String {
    format!("{}:{}", agent_id.as_str(), auth_source.id())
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

/// Returns catalog agents ordered by `preferred_order` (matching the Project
/// session runtime picker's frequency / drag order), keeping catalog order for
/// any remaining agents.
pub fn agents_for_catalog_ordered(
    catalog: &SessionRuntimeOptionCatalog,
    preferred_order: &[AgentId],
) -> Vec<RuntimeAgentSummary> {
    let mut agents = agents_for_catalog(catalog);
    if !preferred_order.is_empty() {
        agents.sort_by_key(|agent| {
            preferred_order
                .iter()
                .position(|id| id == &agent.agent_id)
                .unwrap_or(usize::MAX)
        });
    }
    agents
}

/// Stable usage key of one Agent + auth source + model triple, matching
/// `vibex_desktop_model::runtime_selection_usage_key` verbatim.
pub fn runtime_selection_usage_key(selection: &SessionRuntimeSelection) -> String {
    format!(
        "{}\u{1f}{}\u{1f}{}",
        selection.agent_id.as_str(),
        runtime_auth_source_usage_key(&selection.auth_source),
        runtime_model_selection_key(&selection.model),
    )
}

fn runtime_auth_source_usage_key(source: &RuntimeAuthSource) -> String {
    match source {
        RuntimeAuthSource::ProviderProfile {
            provider_profile_id,
        } => format!("provider:{}", provider_profile_id.as_str()),
        RuntimeAuthSource::AgentAccount { auth_context_id } => {
            format!("account:{}", auth_context_id.as_str())
        }
        RuntimeAuthSource::ModelRoute { model_route_id } => {
            format!("route:{}", model_route_id.as_str())
        }
    }
}

/// How often one Agent + auth source + model triple was chosen.
pub fn runtime_selection_use_count(
    usage: &BTreeMap<String, u64>,
    selection: &SessionRuntimeSelection,
) -> u64 {
    usage
        .get(&runtime_selection_usage_key(selection))
        .copied()
        .unwrap_or(0)
}

/// How often any model of one Agent + auth source was chosen.
pub fn runtime_auth_source_use_count(
    usage: &BTreeMap<String, u64>,
    agent_id: &AgentId,
    auth_source: &RuntimeAuthSource,
) -> u64 {
    let prefix = format!(
        "{}\u{1f}{}\u{1f}",
        agent_id.as_str(),
        runtime_auth_source_usage_key(auth_source),
    );
    usage
        .iter()
        .filter(|(key, _)| key.starts_with(&prefix))
        .map(|(_, count)| *count)
        .sum()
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
    build_selection_for_option_with_agent_default(option, previous, None)
}

/// Builds a new [`SessionRuntimeSelection`] for `option`, carrying over valid
/// `reasoning_effort`, `mode_id`, and `config_values` from `previous` and the
/// user's saved per-agent default selection (`saved_agent_default`).
///
/// Priority:
/// - Same agent (`previous.agent_id == option.selection.agent_id`):
///   `previous` -> `saved_agent_default` -> `option.selection` -> `None`.
/// - Switching agent (or no `previous`):
///   `saved_agent_default` -> `previous` -> `option.selection` -> `None`.
pub fn build_selection_for_option_with_agent_default(
    option: &SessionRuntimeOption,
    previous: Option<&SessionRuntimeSelection>,
    saved_agent_default: Option<&SessionRuntimeSelection>,
) -> SessionRuntimeSelection {
    let mut next = option.selection.clone();
    let saved = saved_agent_default.filter(|s| s.agent_id == option.selection.agent_id);
    let same_agent = previous.is_some_and(|p| p.agent_id == option.selection.agent_id);

    let ordered_sources: [Option<&SessionRuntimeSelection>; 2] = if same_agent {
        [previous, saved]
    } else {
        [saved, previous]
    };

    next.reasoning_effort = ordered_sources
        .into_iter()
        .flatten()
        .find_map(|source| {
            source
                .reasoning_effort
                .as_deref()
                .filter(|effort| option.reasoning_efforts.iter().any(|v| v.value == *effort))
                .map(ToString::to_string)
        })
        .or_else(|| {
            option
                .selection
                .reasoning_effort
                .as_deref()
                .filter(|effort| option.reasoning_efforts.iter().any(|v| v.value == *effort))
                .map(ToString::to_string)
        });

    next.mode_id = ordered_sources
        .into_iter()
        .flatten()
        .find_map(|source| {
            source
                .mode_id
                .as_deref()
                .filter(|mode| option.modes.iter().any(|v| v.value == *mode))
                .map(ToString::to_string)
        })
        .or_else(|| {
            option
                .selection
                .mode_id
                .as_deref()
                .filter(|mode| option.modes.iter().any(|v| v.value == *mode))
                .map(ToString::to_string)
        });

    let mut next_config = BTreeMap::new();
    for feature in &option.features {
        for source in ordered_sources.into_iter().flatten() {
            if let Some(val) = source.config_values.get(&feature.id)
                && feature.accepts_value(val)
            {
                next_config.insert(feature.id.clone(), val.clone());
                break;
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

/// Resolves the best brand icon for a summarized runtime selection (model icon
/// first, falling back to the Agent icon).
pub fn resolve_runtime_summary_icon<'a>(
    summary: &BotRuntimeSummary,
    agent_icons: &'a HashMap<AgentId, BotBrandIcon>,
    model_icons: &'a HashMap<String, BotBrandIcon>,
) -> Option<&'a BotBrandIcon> {
    summary
        .model_id
        .as_deref()
        .and_then(|id| model_icons.get(id))
        .or_else(|| {
            summary
                .agent_id
                .as_ref()
                .and_then(|aid| agent_icons.get(aid))
        })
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
            let fid_change = feature.id.clone();
            let fid_apply = feature.id.clone();
            let sel_apply = active_selection.clone();
            let on_sel_apply = on_select.clone();
            let current_for_val = current_raw.clone();
            let current_for_btn = current_raw.clone();
            let fid_btn = feature.id.clone();

            let apply_btn_slot = dynamic(move || {
                let draft_val = sig
                    .string_drafts
                    .get()
                    .get(&fid_btn)
                    .cloned()
                    .unwrap_or_else(|| current_for_btn.clone());
                let can_apply = !draft_val.trim().is_empty() && draft_val.trim() != current_for_btn;
                let fid_apply = fid_apply.clone();
                let sel_apply = sel_apply.clone();
                let on_sel_apply = on_sel_apply.clone();
                pill_button(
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
                        let trimmed = draft_val.trim();
                        if !trimmed.is_empty() {
                            let mut next = sel_apply.clone();
                            next.config_values
                                .insert(fid_apply.clone(), trimmed.to_string());
                            on_sel_apply(next);
                        }
                    },
                )
                .into_element()
            });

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
                                    .value(move || {
                                        sig.string_drafts
                                            .get()
                                            .get(&fid_read)
                                            .cloned()
                                            .unwrap_or_else(|| current_for_val.clone())
                                    })
                                    .placeholder(feature.label.clone())
                                    .placeholder_color(theme.fg_muted)
                                    .caret_color(accent)
                                    .text_size(px(12.0))
                                    .text_color(theme.fg)
                                    .on_change(move |v: &str| {
                                        let mut map = sig.string_drafts.get_untracked();
                                        map.insert(fid_change.clone(), v.to_string());
                                        sig.string_drafts.set(map);
                                    }),
                            ),
                    )
                    .child(apply_btn_slot),
            )
        }
    }
}

/// Snapshot projection consumed by [`render_reactive_runtime_popover_card`].
#[derive(Clone)]
pub struct RuntimePickerViewInput {
    pub catalog: Option<Arc<SessionRuntimeOptionCatalog>>,
    pub active_selection: Option<SessionRuntimeSelection>,
    pub saved_runtime_selections_by_agent: BTreeMap<AgentId, SessionRuntimeSelection>,
    pub agent_icons: SharedMap<AgentId, BotBrandIcon>,
    pub model_icons: SharedMap<String, BotBrandIcon>,
    pub source_icons: SharedMap<String, BotBrandIcon>,
    pub favorites: Vec<BotFavoriteRuntimeModel>,
    pub runtime_selection_usage: BTreeMap<String, u64>,
    pub runtime_agent_order: Vec<AgentId>,
    pub runtime_route_group_order: BTreeMap<String, i64>,
    pub scope_key: String,
    pub locale: BotSpaceLocale,
    pub theme: SpaceTheme,
}

#[derive(Clone)]
struct ProviderModelGroup {
    agent_id: AgentId,
    source: AuthSourceChoice,
    group_key: String,
    header_label: String,
    direct: bool,
    is_collapsed: bool,
    models: Vec<SessionRuntimeOption>,
}

#[derive(Clone)]
struct VisibleModelRow {
    option: SessionRuntimeOption,
    row_top_y: f32,
    row_height: f32,
}

fn runtime_selection_matches_model(
    left: &SessionRuntimeSelection,
    right: &SessionRuntimeSelection,
) -> bool {
    left.agent_id == right.agent_id
        && left.auth_source == right.auth_source
        && left.model == right.model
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

fn agent_label_for_id(agents: &[RuntimeAgentSummary], agent_id: &AgentId) -> String {
    agents
        .iter()
        .find(|a| &a.agent_id == agent_id)
        .map(|a| a.label.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| agent_id.as_str().to_string())
}

fn option_model_display_label(opt: &SessionRuntimeOption, locale: BotSpaceLocale) -> String {
    if opt.model_label.trim().is_empty() {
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
    }
}

fn runtime_model_search_rank(normalized_query: &str, label: &str, model_id: &str) -> Option<usize> {
    if normalized_query.is_empty() {
        return Some(1);
    }
    let label_lower = label.to_lowercase();
    if label_lower.starts_with(normalized_query) {
        return Some(0);
    }
    if label_lower.contains(normalized_query) {
        return Some(1);
    }
    model_id
        .to_lowercase()
        .contains(normalized_query)
        .then_some(2)
}

fn route_group_sort_key(
    group: &ProviderModelGroup,
    route_group_order: &BTreeMap<String, i64>,
) -> i64 {
    if group.source.kind == RuntimeAuthSourceKind::ModelRoute {
        route_group_order
            .get(&format!(
                "{}:{}",
                group.agent_id.as_str(),
                group.source.source.id()
            ))
            .copied()
            .unwrap_or(i64::MAX)
    } else {
        i64::MIN
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_provider_model_groups(
    catalog: &SessionRuntimeOptionCatalog,
    agents: &[RuntimeAgentSummary],
    browsed_agent: &AgentId,
    favorites_active: bool,
    favorites: &[BotFavoriteRuntimeModel],
    usage: &BTreeMap<String, u64>,
    route_group_order: &BTreeMap<String, i64>,
    query: &str,
    collapsed_set: &HashSet<String>,
    locale: BotSpaceLocale,
) -> Vec<ProviderModelGroup> {
    let target_agents: Vec<AgentId> = if favorites_active {
        agents.iter().map(|a| a.agent_id.clone()).collect()
    } else {
        vec![browsed_agent.clone()]
    };

    let mut groups = Vec::new();
    for agent_id in &target_agents {
        let agent_name = agent_label_for_id(agents, agent_id);
        let mut sources = auth_sources_for_agent(catalog, agent_id);
        sources.sort_by(|left, right| {
            runtime_auth_source_use_count(usage, agent_id, &right.source)
                .cmp(&runtime_auth_source_use_count(
                    usage,
                    agent_id,
                    &left.source,
                ))
                .then_with(|| {
                    (!matches!(left.kind, RuntimeAuthSourceKind::AgentAccount))
                        .cmp(&!matches!(right.kind, RuntimeAuthSourceKind::AgentAccount))
                })
                .then_with(|| left.label.cmp(&right.label))
                .then_with(|| left.source.cmp(&right.source))
        });

        for source in sources {
            let localized_source_label =
                localize_auth_source_label(&source.source, &source.label, locale);
            let source_matches_query = !query.is_empty()
                && (localized_source_label.to_ascii_lowercase().contains(query)
                    || source.label.to_ascii_lowercase().contains(query)
                    || (favorites_active && agent_name.to_ascii_lowercase().contains(query))
                    || source
                        .account_hint
                        .as_deref()
                        .is_some_and(|h| h.to_ascii_lowercase().contains(query)));
            let mut ranked = Vec::new();
            for (input_index, opt) in catalog
                .options
                .iter()
                .filter(|opt| {
                    &opt.selection.agent_id == agent_id
                        && opt.selection.auth_source == source.source
                })
                .enumerate()
            {
                if favorites_active {
                    let key = runtime_model_selection_key(&opt.selection.model);
                    if !is_model_favorite(
                        favorites,
                        &opt.selection.agent_id,
                        &opt.selection.auth_source,
                        &key,
                    ) {
                        continue;
                    }
                }
                let model_id = opt.selection.model_id().unwrap_or("");
                let rank = if source_matches_query {
                    Some(1)
                } else {
                    runtime_model_search_rank(query, &opt.model_label, model_id)
                };
                if let Some(rank) = rank {
                    // Search match specificity outranks frequency; when empty or
                    // tied, the most frequently used model leads its group, and
                    // catalog order breaks remaining ties.
                    ranked.push((
                        rank,
                        std::cmp::Reverse(runtime_selection_use_count(usage, &opt.selection)),
                        input_index,
                        opt.clone(),
                    ));
                }
            }
            ranked.sort_by_key(|(rank, use_count, idx, _)| (*rank, *use_count, *idx));
            let models: Vec<SessionRuntimeOption> =
                ranked.into_iter().map(|(_, _, _, opt)| opt).collect();
            if models.is_empty() {
                continue;
            }
            let group_key = provider_group_key(agent_id, &source.source);
            let direct = source.kind == RuntimeAuthSourceKind::ModelRoute && models.len() == 1;
            let is_collapsed = !direct && query.is_empty() && collapsed_set.contains(&group_key);
            let header_label = if favorites_active {
                format!("{agent_name} · {localized_source_label}")
            } else {
                localized_source_label
            };
            groups.push(ProviderModelGroup {
                agent_id: agent_id.clone(),
                source,
                group_key,
                header_label,
                direct,
                is_collapsed,
                models,
            });
        }
    }

    // Frequency leads across every provider, Agent account, and route group
    // (matching Project sessions). Ties fall back to Agent accounts & providers
    // before route groups (in saved drag order), then label order.
    groups.sort_by(|left, right| {
        runtime_auth_source_use_count(usage, &right.agent_id, &right.source.source)
            .cmp(&runtime_auth_source_use_count(
                usage,
                &left.agent_id,
                &left.source.source,
            ))
            .then_with(|| {
                route_group_sort_key(left, route_group_order)
                    .cmp(&route_group_sort_key(right, route_group_order))
            })
            .then_with(|| {
                (!matches!(left.source.kind, RuntimeAuthSourceKind::AgentAccount)).cmp(&!matches!(
                    right.source.kind,
                    RuntimeAuthSourceKind::AgentAccount
                ))
            })
            .then_with(|| left.header_label.cmp(&right.header_label))
            .then_with(|| left.source.source.cmp(&right.source.source))
    });
    groups
}

/// Flattens all currently visible (expanded or direct) model rows together with
/// their exact vertical layout positions inside the left provider/model list.
fn flatten_visible_model_rows(groups: &[ProviderModelGroup]) -> Vec<VisibleModelRow> {
    let mut rows = Vec::new();
    let mut y = LIST_PAD_Y_PX;
    for (g_idx, group) in groups.iter().enumerate() {
        if g_idx > 0 {
            y += GROUP_GAP_PX;
        }
        if group.direct {
            if let Some(opt) = group.models.first() {
                rows.push(VisibleModelRow {
                    option: opt.clone(),
                    row_top_y: y,
                    row_height: GROUP_HEADER_HEIGHT_PX,
                });
            }
            y += GROUP_HEADER_HEIGHT_PX;
            continue;
        }
        y += GROUP_HEADER_HEIGHT_PX;
        if !group.is_collapsed {
            y += GROUP_INNER_GAP_PX;
            for (m_idx, opt) in group.models.iter().enumerate() {
                if m_idx > 0 {
                    y += MODEL_ROW_GAP_PX;
                }
                rows.push(VisibleModelRow {
                    option: opt.clone(),
                    row_top_y: y,
                    row_height: MODEL_ROW_HEIGHT_PX,
                });
                y += MODEL_ROW_HEIGHT_PX;
            }
        }
    }
    rows
}

/// Computes a scroll offset that centers `row_top_y..row_top_y+row_height`
/// inside a viewport of `viewport_height` (clamped to `>= 0.0`).
pub(crate) fn compute_centered_scroll_y(
    row_top_y: f32,
    row_height: f32,
    viewport_height: f32,
) -> f32 {
    let vh = if viewport_height > 1.0 {
        viewport_height
    } else {
        DEFAULT_LIST_VIEWPORT_HEIGHT_PX
    };
    (row_top_y - (vh - row_height) * 0.5).max(0.0)
}

/// Computes the minimum vertical scroll offset needed to bring a row cleanly
/// into view with comfortable breathing margin (`REVEAL_MARGIN_PX`), returning
/// `None` when the row is already fully visible.
pub(crate) fn compute_reveal_scroll_y(
    row_top_y: f32,
    row_height: f32,
    current_scroll_y: f32,
    viewport_height: f32,
) -> Option<f32> {
    let vh = if viewport_height > 1.0 {
        viewport_height
    } else {
        DEFAULT_LIST_VIEWPORT_HEIGHT_PX
    };
    let top_visible = current_scroll_y + REVEAL_MARGIN_PX;
    let bottom_visible = current_scroll_y + vh - REVEAL_MARGIN_PX;
    let row_bottom = row_top_y + row_height;
    if row_top_y < top_visible {
        Some((row_top_y - REVEAL_MARGIN_PX).max(0.0))
    } else if row_bottom > bottom_visible {
        Some((row_bottom + REVEAL_MARGIN_PX - vh).max(0.0))
    } else {
        None
    }
}

/// Computes the horizontal scroll offset needed to center the `agent_index`-th
/// Agent chip (after the leading Favorites star chip) inside the top strip.
pub(crate) fn compute_active_agent_scroll_x(agent_index: usize, viewport_width: f32) -> f32 {
    let vw = if viewport_width > 1.0 {
        viewport_width
    } else {
        LEFT_COL_WIDTH_PX
    };
    let stride = AGENT_CHIP_SIZE_PX + AGENT_CHIP_GAP_PX;
    let chip_left = AGENT_STRIP_PAD_X_PX + ((agent_index + 1) as f32) * stride;
    let chip_center = chip_left + AGENT_CHIP_SIZE_PX * 0.5;
    (chip_center - vw * 0.5).max(0.0)
}

fn find_selected_row_scroll_y(
    groups: &[ProviderModelGroup],
    selected: Option<&SessionRuntimeSelection>,
    viewport_height: f32,
) -> Option<f32> {
    let sel = selected?;
    let rows = flatten_visible_model_rows(groups);
    let matched = rows
        .iter()
        .find(|row| runtime_selection_matches_model(&row.option.selection, sel))?;
    Some(compute_centered_scroll_y(
        matched.row_top_y,
        matched.row_height,
        viewport_height,
    ))
}

fn has_docked_options_for_selection(
    catalog: Option<&SessionRuntimeOptionCatalog>,
    selection: Option<&SessionRuntimeSelection>,
) -> bool {
    let (Some(catalog), Some(sel)) = (catalog, selection) else {
        return false;
    };
    find_matching_option(catalog, sel).is_some_and(|opt| {
        !opt.reasoning_efforts.is_empty() || !opt.modes.is_empty() || !opt.features.is_empty()
    })
}

fn resolve_browsed_agent(
    agents: &[RuntimeAgentSummary],
    sig: BotRuntimePickerSignals,
    effective: Option<&SessionRuntimeSelection>,
) -> AgentId {
    sig.browse_agent_id
        .get()
        .filter(|id| agents.iter().any(|a| &a.agent_id == id))
        .or_else(|| {
            effective
                .map(|s| s.agent_id.clone())
                .filter(|id| agents.iter().any(|a| &a.agent_id == id))
        })
        .unwrap_or_else(|| agents[0].agent_id.clone())
}

fn resolve_browsed_agent_untracked(
    agents: &[RuntimeAgentSummary],
    sig: BotRuntimePickerSignals,
    effective: Option<&SessionRuntimeSelection>,
) -> AgentId {
    sig.browse_agent_id
        .get_untracked()
        .filter(|id| agents.iter().any(|a| &a.agent_id == id))
        .or_else(|| {
            effective
                .map(|s| s.agent_id.clone())
                .filter(|id| agents.iter().any(|a| &a.agent_id == id))
        })
        .unwrap_or_else(|| agents[0].agent_id.clone())
}

#[allow(clippy::too_many_arguments)]
fn render_agent_strip_chips(
    agents: &[RuntimeAgentSummary],
    agent_icons: &HashMap<AgentId, BotBrandIcon>,
    browsed_agent: &AgentId,
    active_agent: Option<&AgentId>,
    favorites_active: bool,
    theme: SpaceTheme,
    sig: BotRuntimePickerSignals,
    on_tab_switched: impl Fn(Option<AgentId>, bool) + Clone + 'static,
) -> View {
    let rest_bg = with_alpha(theme.surface_elevated, 0.0);
    let hover_bg = with_alpha(theme.fg, if theme.dark { 0.08 } else { 0.05 });
    let selected_bg = with_alpha(theme.fg, if theme.dark { 0.11 } else { 0.06 });
    let mono_icon_color = with_alpha(theme.fg, 0.88);

    let mut row = view()
        .h_full()
        .px(px(AGENT_STRIP_PAD_X_PX))
        .flex_row()
        .items_center()
        .gap(px(AGENT_CHIP_GAP_PX));

    // Leading Favorites chip
    {
        let on_switch = on_tab_switched.clone();
        let mut star_chip = button()
            .on_press(move || {
                sig.favorites_view.set(true);
                sig.keyboard_index.set(None);
                on_switch(None, true);
            })
            .relative()
            .size(px(AGENT_CHIP_SIZE_PX))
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
        row = row.child(star_chip);
    }

    // One icon-only brand logo chip per Agent
    for agent in agents {
        let is_browsed = !favorites_active && &agent.agent_id == browsed_agent;
        let owns_active_model = active_agent == Some(&agent.agent_id);
        let target_agent = agent.agent_id.clone();
        let brand = agent_icons.get(&agent.agent_id);
        let on_switch = on_tab_switched.clone();

        let mut chip = button()
            .on_press(move || {
                sig.favorites_view.set(false);
                sig.browse_agent_id.set(Some(target_agent.clone()));
                sig.browse_auth_source.set(None);
                sig.keyboard_index.set(None);
                on_switch(Some(target_agent.clone()), false);
            })
            .relative()
            .size(px(AGENT_CHIP_SIZE_PX))
            .flex_shrink_0()
            .rounded(px(8.0))
            .bg(if is_browsed { selected_bg } else { rest_bg })
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(if is_browsed { selected_bg } else { hover_bg }))
            .child(render_brand_icon(
                brand,
                icons::cpu(),
                18.0,
                theme.fg_secondary,
                mono_icon_color,
            ));

        if is_browsed {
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
        } else if owns_active_model {
            // Subtle dot marks the Agent owning the Bot's active model while browsing another Agent.
            chip = chip.child(
                view()
                    .absolute()
                    .top(px(4.0))
                    .right(px(4.0))
                    .size(px(5.0))
                    .rounded_full()
                    .bg(theme.success),
            );
        }
        row = row.child(chip);
    }

    row
}

#[allow(clippy::too_many_arguments)]
fn render_provider_groups_body(
    groups: &[ProviderModelGroup],
    effective: Option<&SessionRuntimeSelection>,
    saved_runtime_selections_by_agent: &BTreeMap<AgentId, SessionRuntimeSelection>,
    agent_icons: &HashMap<AgentId, BotBrandIcon>,
    model_icons: &HashMap<String, BotBrandIcon>,
    source_icons: &HashMap<String, BotBrandIcon>,
    favorites: &[BotFavoriteRuntimeModel],
    favorites_active: bool,
    query: &str,
    keyboard_index: Option<usize>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    sig: BotRuntimePickerSignals,
    on_select: impl Fn(SessionRuntimeSelection) + Clone + 'static,
    on_toggle_favorite: impl Fn(AgentId, RuntimeAuthSource, String) + Clone + 'static,
) -> View {
    let rest_bg = with_alpha(theme.surface_elevated, 0.0);
    let hover_bg = with_alpha(theme.fg, if theme.dark { 0.08 } else { 0.05 });
    let selected_bg = with_alpha(theme.fg, if theme.dark { 0.11 } else { 0.06 });
    let kb_border = with_alpha(theme.primary, if theme.dark { 0.42 } else { 0.34 });
    let mono_icon_color = with_alpha(theme.fg, 0.88);
    let semantic_blue = hsla(217.0, 0.88, if theme.dark { 0.64 } else { 0.50 }, 1.0);

    let mut groups_list = view().w_full().p(px(LIST_PAD_Y_PX)).gap(px(GROUP_GAP_PX));

    if groups.is_empty() {
        let empty_msg = if favorites_active && query.is_empty() {
            locale.tr(
                "No starred models yet. Click ☆ next to a model to pin it here.",
                "还没有收藏模型，点击模型右侧星标即可收藏到这里。",
                "還沒有收藏模型，點擊模型右側星標即可收藏到這裡。",
            )
        } else {
            locale.tr("No matching models", "没有匹配的模型", "沒有符合的模型")
        };
        return groups_list.child(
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

    let mut flat_row_idx = 0usize;

    for group in groups {
        let group_icon = match group.source.kind {
            RuntimeAuthSourceKind::AgentAccount => render_brand_icon(
                agent_icons.get(&group.agent_id),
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
                source_icons.get(&group.group_key),
                icons::database(),
                16.0,
                semantic_blue,
                mono_icon_color,
            ),
        };

        // Direct single-model route group: 1-click selectable row (matching Projects session).
        if group.direct
            && let Some(opt) = group.models.first()
        {
            let row_idx = flat_row_idx;
            flat_row_idx += 1;

            let is_selected =
                effective.is_some_and(|sel| runtime_selection_matches_model(sel, &opt.selection));
            let is_kb_focused = keyboard_index == Some(row_idx);
            let model_key = runtime_model_selection_key(&opt.selection.model);
            let is_fav = is_model_favorite(
                favorites,
                &opt.selection.agent_id,
                &opt.selection.auth_source,
                &model_key,
            );
            let next_sel = build_selection_for_option_with_agent_default(
                opt,
                effective,
                saved_runtime_selections_by_agent.get(&opt.selection.agent_id),
            );
            let next_agent = opt.selection.agent_id.clone();
            let next_src = opt.selection.auth_source.clone();
            let on_sel = on_select.clone();
            let fav_agent = opt.selection.agent_id.clone();
            let fav_source = opt.selection.auth_source.clone();
            let fav_key = model_key.clone();
            let on_fav = on_toggle_favorite.clone();
            let unavailable = opt.availability != RuntimeOptionAvailability::Available;

            let mut pick_btn = button()
                .on_press(move || {
                    sig.browse_agent_id.set(Some(next_agent.clone()));
                    sig.browse_auth_source.set(Some(next_src.clone()));
                    sig.keyboard_index.set(None);
                    on_sel(next_sel.clone());
                })
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .cursor_pointer()
                .child(group_icon)
                .child(
                    text(group.header_label.clone())
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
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
                .h(px(GROUP_HEADER_HEIGHT_PX))
                .pl(px(8.0))
                .pr(px(4.0))
                .rounded(px(6.0))
                .bg(if is_selected {
                    selected_bg
                } else if is_kb_focused {
                    hover_bg
                } else {
                    rest_bg
                })
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .hover(move |s| s.bg(if is_selected { selected_bg } else { hover_bg }))
                .child(pick_btn)
                .child(star_btn);
            if is_kb_focused {
                row = row.border_1().border_color(kb_border);
            }
            groups_list = groups_list.child(row);
            continue;
        }

        let toggle_group_key = group.group_key.clone();
        let is_collapsed = group.is_collapsed;
        let contains_active = effective.is_some_and(|sel| {
            group
                .models
                .iter()
                .any(|opt| runtime_selection_matches_model(sel, &opt.selection))
        });

        let mut header_trailing = view()
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .gap(px(6.0));
        if is_collapsed && contains_active {
            header_trailing = header_trailing.child(
                view()
                    .size(px(6.0))
                    .rounded_full()
                    .bg(theme.success)
                    .flex_shrink_0(),
            );
        }
        header_trailing = header_trailing
            .child(
                text(model_count_label(group.models.len(), locale))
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
            );

        let group_header = button()
            .on_press(move || {
                let mut next = sig.collapsed_groups.get_untracked();
                if !next.remove(&toggle_group_key) {
                    next.insert(toggle_group_key.clone());
                }
                sig.collapsed_groups.set(next);
                sig.keyboard_index.set(None);
            })
            .w_full()
            .h(px(GROUP_HEADER_HEIGHT_PX))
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
                        text(group.header_label.clone())
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg)
                            .truncate(),
                    ),
            )
            .child(header_trailing);

        let mut group_block = view()
            .w_full()
            .gap(px(GROUP_INNER_GAP_PX))
            .child(group_header);

        if !is_collapsed {
            let mut model_rows = view().w_full().gap(px(MODEL_ROW_GAP_PX));
            for opt in &group.models {
                let row_idx = flat_row_idx;
                flat_row_idx += 1;

                let is_selected = effective
                    .is_some_and(|sel| runtime_selection_matches_model(sel, &opt.selection));
                let is_kb_focused = keyboard_index == Some(row_idx);
                let model_key = runtime_model_selection_key(&opt.selection.model);
                let is_fav = is_model_favorite(
                    favorites,
                    &opt.selection.agent_id,
                    &opt.selection.auth_source,
                    &model_key,
                );
                let next_sel = build_selection_for_option_with_agent_default(
                    opt,
                    effective,
                    saved_runtime_selections_by_agent.get(&opt.selection.agent_id),
                );
                let next_agent = opt.selection.agent_id.clone();
                let next_src = opt.selection.auth_source.clone();
                let on_sel = on_select.clone();

                let fav_agent = opt.selection.agent_id.clone();
                let fav_source = opt.selection.auth_source.clone();
                let fav_key = model_key.clone();
                let on_fav = on_toggle_favorite.clone();

                let label = option_model_display_label(opt, locale);
                let unavailable = opt.availability != RuntimeOptionAvailability::Available;
                let model_icon = opt.selection.model_id().and_then(|id| model_icons.get(id));

                // Selecting a model applies immediately while keeping the popover
                // open so the user can also adjust Thinking depth / Mode / Options.
                let mut pick_btn = button()
                    .on_press(move || {
                        sig.browse_agent_id.set(Some(next_agent.clone()));
                        sig.browse_auth_source.set(Some(next_src.clone()));
                        sig.keyboard_index.set(None);
                        on_sel(next_sel.clone());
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
                    .h(px(MODEL_ROW_HEIGHT_PX))
                    .pl(px(22.0))
                    .pr(px(4.0))
                    .rounded(px(6.0))
                    .bg(if is_selected {
                        selected_bg
                    } else if is_kb_focused {
                        hover_bg
                    } else {
                        rest_bg
                    })
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .hover(move |s| s.bg(if is_selected { selected_bg } else { hover_bg }))
                    .child(pick_btn)
                    .child(star_btn);
                if is_kb_focused {
                    row = row.border_1().border_color(kb_border);
                }
                model_rows = model_rows.child(row);
            }
            group_block = group_block.child(model_rows);
        }

        groups_list = groups_list.child(group_block);
    }

    groups_list
}

#[allow(clippy::too_many_arguments)]
fn render_configure_agent_footer(
    agents: &[RuntimeAgentSummary],
    browsed_agent: &AgentId,
    favorites_active: bool,
    effective: Option<&SessionRuntimeSelection>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    on_configure_agent: impl Fn(AgentId) + Clone + 'static,
    on_close: impl Fn() + Clone + 'static,
) -> View {
    let rest_bg = with_alpha(theme.surface_elevated, 0.0);
    let hover_bg = with_alpha(theme.fg, if theme.dark { 0.08 } else { 0.05 });
    let cfg_agent = if favorites_active {
        effective
            .map(|s| s.agent_id.clone())
            .unwrap_or_else(|| browsed_agent.clone())
    } else {
        browsed_agent.clone()
    };
    let agent_name = agent_label_for_id(agents, &cfg_agent);
    let footer_label = locale.tr_fmt(
        "Configure {agent}",
        "配置 {agent}",
        "配置 {agent}",
        &[("agent", agent_name)],
    );

    view()
        .w_full()
        .flex_shrink_0()
        .border_t_1()
        .border_color(theme.border)
        .p(px(6.0))
        .child(
            button()
                .on_press(move || {
                    on_close();
                    on_configure_agent(cfg_agent.clone());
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
                    text(footer_label)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                ),
        )
}

fn render_close_button(theme: SpaceTheme, on_close: impl Fn() + 'static) -> impl IntoElement {
    let hover_bg = with_alpha(theme.fg, if theme.dark { 0.08 } else { 0.05 });
    button()
        .on_press(on_close)
        .size(px(24.0))
        .flex_shrink_0()
        .rounded(px(6.0))
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .child(
            svg(icons::x_mark())
                .size(px(13.0))
                .text_color(theme.fg_muted),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_docked_options_header(
    catalog: &SessionRuntimeOptionCatalog,
    selection: &SessionRuntimeSelection,
    agent_icons: &HashMap<AgentId, BotBrandIcon>,
    model_icons: &HashMap<String, BotBrandIcon>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    on_close: impl Fn() + 'static,
) -> View {
    let summary = summarize_runtime(Some(catalog), Some(selection), locale);
    let active_icon = resolve_runtime_summary_icon(&summary, agent_icons, model_icons);
    let mono_icon_color = with_alpha(theme.fg, 0.88);
    let semantic_blue = hsla(217.0, 0.88, if theme.dark { 0.64 } else { 0.50 }, 1.0);

    view()
        .w_full()
        .h(px(HEADER_STRIP_HEIGHT_PX))
        .flex_shrink_0()
        .px(px(10.0))
        .border_b_1()
        .border_color(theme.border)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(render_brand_icon(
                    active_icon,
                    icons::sparkles(),
                    14.5,
                    semantic_blue,
                    mono_icon_color,
                ))
                .child(
                    text(summary.model_label)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .truncate(),
                ),
        )
        .child(render_close_button(theme, on_close))
}

#[allow(clippy::too_many_arguments)]
fn render_docked_options_body(
    active_opt: &SessionRuntimeOption,
    sel: &SessionRuntimeSelection,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    sig: BotRuntimePickerSignals,
    on_select: impl Fn(SessionRuntimeSelection) + Clone + 'static,
) -> View {
    let selected_bg = with_alpha(theme.fg, if theme.dark { 0.11 } else { 0.06 });
    let has_efforts = !active_opt.reasoning_efforts.is_empty();
    let has_modes = !active_opt.modes.is_empty();
    let has_features = !active_opt.features.is_empty();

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

    opts
}

fn render_empty_or_loading_panel(
    catalog: Option<&SessionRuntimeOptionCatalog>,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    on_refresh: impl Fn() + 'static,
    on_close: impl Fn() + 'static,
) -> View {
    if catalog.is_none() {
        return view()
            .w(px(LEFT_COL_WIDTH_PX))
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
                .flex_1()
                .min_w(px(0.0))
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
                on_refresh,
            ))
            .child(render_close_button(theme, on_close));
    }

    view()
        .w(px(LEFT_COL_WIDTH_PX))
        .p(px(14.0))
        .gap(px(10.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_start()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(locale.tr(
                        "No Agents or model providers configured yet. Configure a provider or sign in to an Agent in Settings.",
                        "暂未检测到可用的 Agent 或模型供应商，请先在设置中配置供应商或登录 Agent 账号。",
                        "暫未偵測到可用的 Agent 或模型供應商，請先在設定中配置供應商或登入 Agent 帳號。",
                    ))
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                )
                .child(render_close_button(theme, on_close)),
        )
        .child(
            view().flex_row().justify_end().child(pill_button(
                locale.tr("Refresh", "刷新", "重新整理"),
                Some(icons::refresh_cw()),
                theme.surface_subtle,
                theme.surface_hover,
                theme.fg_secondary,
                Some(theme.border_subtle),
                on_refresh,
            )),
        )
}

/// Persistent reactive floating runtime picker card for surfaces backed by
/// reactive signals (Direct Bot Chat & Bot Right Inspector).
///
/// Keeps the search `input()`, horizontal Agent strip `scroll()`, provider/model
/// `scroll()`, and right-hand options `scroll()` mounted for the entire lifetime
/// of the open popover so typing, starring models, folding groups, switching
/// models, adjusting runtime parameters, or receiving live chat snapshots never
/// blurs the search field or jumps the scroll offset back to top.
#[allow(clippy::too_many_arguments)]
pub fn render_reactive_runtime_popover_card(
    read_state: impl Fn() -> RuntimePickerViewInput + Clone + 'static,
    read_state_untracked: impl Fn() -> RuntimePickerViewInput + Clone + 'static,
    sig: BotRuntimePickerSignals,
    on_select: impl Fn(SessionRuntimeSelection) + Clone + 'static,
    on_toggle_favorite: impl Fn(AgentId, RuntimeAuthSource, String) + Clone + 'static,
    on_configure_agent: impl Fn(AgentId) + Clone + 'static,
    on_refresh: impl Fn() + Clone + 'static,
    on_close: impl Fn() + Clone + 'static,
) -> impl IntoElement {
    let initial = read_state_untracked();
    let initial_effective = resolve_effective_selection(
        initial.catalog.as_deref(),
        initial.active_selection.as_ref(),
    );
    sig.prepare_open(&initial.scope_key, initial_effective.as_ref());
    // Freeze frequency counts for the lifetime of this open popover so clicking
    // a model highlights it cleanly in place without teleporting rows under the
    // pointer; the updated counts take effect on the next open.
    let open_usage = initial.runtime_selection_usage.clone();

    let agent_scroll_ref = element_ref();
    let search_input_ref = element_ref();
    let list_scroll_ref = element_ref();
    let right_scroll_ref = element_ref();

    let has_catalog_memo = computed({
        let read = read_state.clone();
        move || {
            let data = read();
            data.catalog
                .as_ref()
                .is_some_and(|c| !agents_for_catalog(c).is_empty() && !c.options.is_empty())
        }
    });

    let has_docked_options_memo = computed({
        let read = read_state.clone();
        move || {
            let data = read();
            let effective = resolve_effective_selection(
                data.catalog.as_deref(),
                data.active_selection.as_ref(),
            );
            has_docked_options_for_selection(data.catalog.as_deref(), effective.as_ref())
        }
    });

    let theme_memo = computed({
        let read = read_state.clone();
        move || read().theme
    });

    let locale_memo = computed({
        let read = read_state.clone();
        move || read().locale
    });

    // Helper closure to compute current visible rows for keyboard navigation.
    let visible_rows_now = {
        let read_untracked = read_state_untracked.clone();
        let usage_nav = open_usage.clone();
        move || -> Option<(RuntimePickerViewInput, Option<SessionRuntimeSelection>, Vec<VisibleModelRow>)> {
            let data = read_untracked();
            let catalog = data.catalog.as_deref()?;
            let agents = agents_for_catalog_ordered(catalog, &data.runtime_agent_order);
            if agents.is_empty() {
                return None;
            }
            let effective = resolve_effective_selection(Some(catalog), data.active_selection.as_ref());
            let browsed = resolve_browsed_agent_untracked(&agents, sig, effective.as_ref());
            let query = sig.model_search.get_untracked().trim().to_ascii_lowercase();
            let collapsed = sig.collapsed_groups.get_untracked();
            let fav_active = sig.favorites_view.get_untracked();
            let groups = collect_provider_model_groups(
                catalog,
                &agents,
                &browsed,
                fav_active,
                &data.favorites,
                &usage_nav,
                &data.runtime_route_group_order,
                &query,
                &collapsed,
                data.locale,
            );
            let rows = flatten_visible_model_rows(&groups);
            Some((data, effective, rows))
        }
    };

    // Keyboard navigation: ↑ / ↓ step visible models (with minimum-scroll reveal),
    // Enter selects highlighted model without closing, Escape dismisses.
    {
        let get_rows_down = visible_rows_now.clone();
        on_key_with(
            "down",
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                over_focused: nsh_core::keymap::OverFocused::Always,
                repeat: true,
                ..Default::default()
            },
            move |_| {
                let Some((_, effective, rows)) = get_rows_down() else {
                    return;
                };
                if rows.is_empty() {
                    return;
                }
                let cur = sig.keyboard_index.get_untracked().or_else(|| {
                    effective.as_ref().and_then(|sel| {
                        rows.iter()
                            .position(|r| runtime_selection_matches_model(&r.option.selection, sel))
                    })
                });
                let next_idx = match cur {
                    Some(idx) => (idx + 1) % rows.len(),
                    None => 0,
                };
                sig.keyboard_index.set(Some(next_idx));
                let row = &rows[next_idx];
                if let Some(next_y) = compute_reveal_scroll_y(
                    row.row_top_y,
                    row.row_height,
                    sig.list_scroll_y.get_untracked(),
                    sig.list_viewport_height.get_untracked(),
                ) {
                    sig.list_scroll_y.set(next_y);
                    list_scroll_ref.scroll_to(Point::new(px(0.0), px(next_y)), false);
                }
            },
        );

        let get_rows_up = visible_rows_now.clone();
        on_key_with(
            "up",
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                over_focused: nsh_core::keymap::OverFocused::Always,
                repeat: true,
                ..Default::default()
            },
            move |_| {
                let Some((_, effective, rows)) = get_rows_up() else {
                    return;
                };
                if rows.is_empty() {
                    return;
                }
                let cur = sig.keyboard_index.get_untracked().or_else(|| {
                    effective.as_ref().and_then(|sel| {
                        rows.iter()
                            .position(|r| runtime_selection_matches_model(&r.option.selection, sel))
                    })
                });
                let next_idx = match cur {
                    Some(0) | None => rows.len() - 1,
                    Some(idx) => idx - 1,
                };
                sig.keyboard_index.set(Some(next_idx));
                let row = &rows[next_idx];
                if let Some(next_y) = compute_reveal_scroll_y(
                    row.row_top_y,
                    row.row_height,
                    sig.list_scroll_y.get_untracked(),
                    sig.list_viewport_height.get_untracked(),
                ) {
                    sig.list_scroll_y.set(next_y);
                    list_scroll_ref.scroll_to(Point::new(px(0.0), px(next_y)), false);
                }
            },
        );

        let get_rows_enter = visible_rows_now;
        let on_sel_enter = on_select.clone();
        on_key_with(
            "enter",
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                over_focused: nsh_core::keymap::OverFocused::Always,
                ..Default::default()
            },
            move |_| {
                let Some((data, effective, rows)) = get_rows_enter() else {
                    return;
                };
                if rows.is_empty() {
                    return;
                }
                let idx = sig.keyboard_index.get_untracked().or_else(|| {
                    if !sig.model_search.get_untracked().trim().is_empty() {
                        Some(0)
                    } else {
                        None
                    }
                });
                let Some(target) = idx.and_then(|i| rows.get(i)) else {
                    return;
                };
                let next_sel = build_selection_for_option_with_agent_default(
                    &target.option,
                    effective.as_ref(),
                    data.saved_runtime_selections_by_agent
                        .get(&target.option.selection.agent_id),
                );
                sig.browse_agent_id
                    .set(Some(target.option.selection.agent_id.clone()));
                sig.browse_auth_source
                    .set(Some(target.option.selection.auth_source.clone()));
                sig.keyboard_index.set(None);
                on_sel_enter(next_sel);
            },
        );

        let on_close_esc = on_close.clone();
        on_key_with(
            "escape",
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                over_focused: nsh_core::keymap::OverFocused::Always,
                ..Default::default()
            },
            move |_| {
                on_close_esc();
            },
        );
    }

    // Tab switch callback: reveal active model if the target tab owns it, otherwise scroll to top.
    let on_tab_switched = {
        let read_untracked = read_state_untracked.clone();
        let usage_tab = open_usage.clone();
        move |target_agent: Option<AgentId>, to_favorites: bool| {
            let data = read_untracked();
            let Some(catalog) = data.catalog.as_deref() else {
                sig.list_scroll_y.set(0.0);
                list_scroll_ref.scroll_to(Point::new(px(0.0), px(0.0)), false);
                return;
            };
            let effective =
                resolve_effective_selection(Some(catalog), data.active_selection.as_ref());
            if let Some(sel) = effective.as_ref()
                && (to_favorites || target_agent.as_ref() == Some(&sel.agent_id))
            {
                sig.ensure_group_expanded(&sel.agent_id, &sel.auth_source);
            }
            let read_for_timer = read_untracked.clone();
            let usage_timer = usage_tab.clone();
            set_timeout(Duration::from_millis(16), move || {
                let data = read_for_timer();
                let Some(catalog) = data.catalog.as_deref() else {
                    return;
                };
                let agents = agents_for_catalog_ordered(catalog, &data.runtime_agent_order);
                if agents.is_empty() {
                    return;
                }
                let effective =
                    resolve_effective_selection(Some(catalog), data.active_selection.as_ref());
                let browsed = resolve_browsed_agent_untracked(&agents, sig, effective.as_ref());
                let query = sig.model_search.get_untracked().trim().to_ascii_lowercase();
                let collapsed = sig.collapsed_groups.get_untracked();
                let fav_active = sig.favorites_view.get_untracked();
                let groups = collect_provider_model_groups(
                    catalog,
                    &agents,
                    &browsed,
                    fav_active,
                    &data.favorites,
                    &usage_timer,
                    &data.runtime_route_group_order,
                    &query,
                    &collapsed,
                    data.locale,
                );
                let vh = sig.list_viewport_height.get_untracked();
                let target_y =
                    find_selected_row_scroll_y(&groups, effective.as_ref(), vh).unwrap_or(0.0);
                sig.list_scroll_y.set(target_y);
                list_scroll_ref.scroll_to(Point::new(px(0.0), px(target_y)), false);
            });
        }
    };

    let fallback_panel = {
        let read = read_state.clone();
        let on_ref = on_refresh;
        let on_cl = on_close.clone();
        when(
            move || !has_catalog_memo.get(),
            move || {
                let read_f = read.clone();
                let on_ref_f = on_ref.clone();
                let on_cl_f = on_cl.clone();
                dynamic(move || {
                    let data = read_f();
                    render_empty_or_loading_panel(
                        data.catalog.as_deref(),
                        data.locale,
                        data.theme,
                        on_ref_f.clone(),
                        on_cl_f.clone(),
                    )
                    .into_element()
                })
            },
        )
    };

    let main_panel = {
        let read_main = read_state;
        let read_untracked_main = read_state_untracked;
        let on_sel_main = on_select;
        let on_fav_main = on_toggle_favorite;
        let on_cfg_main = on_configure_agent;
        let on_cl_main = on_close;
        let usage_main = open_usage;
        when(
            move || has_catalog_memo.get(),
            move || {
                // Schedule initial scroll-to-selected + Agent strip reveal +
                // search focus right after mount/layout (also works if the
                // catalog arrived asynchronously after the popover opened).
                {
                    let read_u = read_untracked_main.clone();
                    let usage_mount = usage_main.clone();
                    set_timeout(Duration::from_millis(16), move || {
                        let data = read_u();
                        search_input_ref.focus();
                        let Some(catalog) = data.catalog.as_deref() else {
                            return;
                        };
                        let agents = agents_for_catalog_ordered(catalog, &data.runtime_agent_order);
                        if agents.is_empty() {
                            return;
                        }
                        let effective = resolve_effective_selection(
                            Some(catalog),
                            data.active_selection.as_ref(),
                        );
                        let browsed =
                            resolve_browsed_agent_untracked(&agents, sig, effective.as_ref());

                        if sig.reveal_agent_pending.get_untracked() {
                            sig.reveal_agent_pending.set(false);
                            if let Some(agent_idx) =
                                agents.iter().position(|a| a.agent_id == browsed)
                            {
                                let target_x = compute_active_agent_scroll_x(
                                    agent_idx,
                                    sig.agent_viewport_width.get_untracked(),
                                );
                                sig.agent_scroll_x.set(target_x);
                                agent_scroll_ref
                                    .scroll_to(Point::new(px(target_x), px(0.0)), false);
                            }
                        }

                        if sig.reveal_selected_pending.get_untracked() {
                            sig.reveal_selected_pending.set(false);
                            let query =
                                sig.model_search.get_untracked().trim().to_ascii_lowercase();
                            let collapsed = sig.collapsed_groups.get_untracked();
                            let fav_active = sig.favorites_view.get_untracked();
                            let groups = collect_provider_model_groups(
                                catalog,
                                &agents,
                                &browsed,
                                fav_active,
                                &data.favorites,
                                &usage_mount,
                                &data.runtime_route_group_order,
                                &query,
                                &collapsed,
                                data.locale,
                            );
                            let vh = sig.list_viewport_height.get_untracked();
                            let target_y =
                                find_selected_row_scroll_y(&groups, effective.as_ref(), vh)
                                    .unwrap_or(0.0);
                            sig.list_scroll_y.set(target_y);
                            list_scroll_ref.scroll_to(Point::new(px(0.0), px(target_y)), false);
                        }
                    });
                }

                // 1. Top Agent strip (scroll container stays mounted; only inner chips react)
                let agent_strip_inner = {
                    let read = read_main.clone();
                    let on_switch = on_tab_switched.clone();
                    dynamic(move || {
                        let data = read();
                        let Some(catalog) = data.catalog.as_deref() else {
                            return view().into_element();
                        };
                        let agents = agents_for_catalog_ordered(catalog, &data.runtime_agent_order);
                        if agents.is_empty() {
                            return view().into_element();
                        }
                        let effective = resolve_effective_selection(
                            Some(catalog),
                            data.active_selection.as_ref(),
                        );
                        let browsed = resolve_browsed_agent(&agents, sig, effective.as_ref());
                        let fav_active = sig.favorites_view.get();
                        render_agent_strip_chips(
                            &agents,
                            &data.agent_icons,
                            &browsed,
                            effective.as_ref().map(|s| &s.agent_id),
                            fav_active,
                            data.theme,
                            sig,
                            on_switch.clone(),
                        )
                        .into_element()
                    })
                };

                let single_col_close = {
                    let on_cl = on_cl_main.clone();
                    when(
                        move || !has_docked_options_memo.get(),
                        move || {
                            let theme = theme_memo.get();
                            view()
                                .h_full()
                                .pr(px(6.0))
                                .flex_shrink_0()
                                .items_center()
                                .justify_center()
                                .child(render_close_button(theme, on_cl.clone()))
                        },
                    )
                };

                let agent_strip = view()
                    .w_full()
                    .h(px(HEADER_STRIP_HEIGHT_PX))
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(move || theme_memo.get().border)
                    .flex_row()
                    .items_center()
                    .child(
                        scroll()
                            .horizontal()
                            .element_ref(&agent_scroll_ref)
                            .flex_1()
                            .min_w(px(0.0))
                            .h_full()
                            .on_layout(move |bounds: &Bounds<Points>| {
                                let w = bounds.size.width.0;
                                if w > 1.0
                                    && (sig.agent_viewport_width.get_untracked() - w).abs() > 0.5
                                {
                                    sig.agent_viewport_width.set(w);
                                }
                            })
                            .on_scroll(move |ev: &ScrollEvent| {
                                sig.agent_scroll_x.set(ev.offset.x.0);
                            })
                            .child(agent_strip_inner),
                    )
                    .child(single_col_close);

                // 2. Permanently mounted Search bar (never unmounts or loses focus on keystroke)
                let search_clear_btn = when(
                    move || !sig.model_search.get().is_empty(),
                    move || {
                        let theme = theme_memo.get();
                        let hover_bg = with_alpha(theme.fg, if theme.dark { 0.08 } else { 0.05 });
                        button()
                            .on_press(move || {
                                sig.model_search.set(String::new());
                                sig.keyboard_index.set(None);
                                search_input_ref.focus();
                            })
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
                            )
                    },
                );

                let search_row = view()
                    .w_full()
                    .h(px(SEARCH_ROW_HEIGHT_PX))
                    .flex_shrink_0()
                    .px(px(12.0))
                    .border_b_1()
                    .border_color(move || theme_memo.get().border)
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        svg(icons::search())
                            .size(px(14.0))
                            .flex_shrink_0()
                            .text_color(move || theme_memo.get().fg_muted),
                    )
                    .child(
                        input()
                            .element_ref(&search_input_ref)
                            .flex_1()
                            .min_w(px(0.0))
                            .value(move || sig.model_search.get())
                            .placeholder(move || {
                                locale_memo
                                    .get()
                                    .tr(
                                        "Search providers and models",
                                        "搜索模型供应商与模型",
                                        "搜尋模型供應商與模型",
                                    )
                                    .to_string()
                            })
                            .placeholder_color(move || theme_memo.get().fg_muted)
                            .caret_color(move || theme_memo.get().fg)
                            .text_size(px(12.5))
                            .text_color(move || theme_memo.get().fg)
                            .on_change(move |v: &str| {
                                sig.model_search.set(v.to_string());
                                sig.keyboard_index.set(None);
                                sig.list_scroll_y.set(0.0);
                                list_scroll_ref.scroll_to(Point::new(px(0.0), px(0.0)), false);
                            }),
                    )
                    .child(search_clear_btn);

                // 3. Permanently mounted left Provider/Model scroll viewport
                let list_body_inner = {
                    let read = read_main.clone();
                    let on_sel = on_sel_main.clone();
                    let on_fav = on_fav_main.clone();
                    let usage_list = usage_main.clone();
                    dynamic(move || {
                        let data = read();
                        let Some(catalog) = data.catalog.as_deref() else {
                            return view().into_element();
                        };
                        let agents = agents_for_catalog_ordered(catalog, &data.runtime_agent_order);
                        if agents.is_empty() {
                            return view().into_element();
                        }
                        let effective = resolve_effective_selection(
                            Some(catalog),
                            data.active_selection.as_ref(),
                        );
                        let browsed = resolve_browsed_agent(&agents, sig, effective.as_ref());
                        let fav_active = sig.favorites_view.get();
                        let query = sig.model_search.get().trim().to_ascii_lowercase();
                        let collapsed = sig.collapsed_groups.get();
                        let kb_idx = sig.keyboard_index.get();
                        let groups = collect_provider_model_groups(
                            catalog,
                            &agents,
                            &browsed,
                            fav_active,
                            &data.favorites,
                            &usage_list,
                            &data.runtime_route_group_order,
                            &query,
                            &collapsed,
                            data.locale,
                        );
                        render_provider_groups_body(
                            &groups,
                            effective.as_ref(),
                            &data.saved_runtime_selections_by_agent,
                            &data.agent_icons,
                            &data.model_icons,
                            &data.source_icons,
                            &data.favorites,
                            fav_active,
                            &query,
                            kb_idx,
                            data.locale,
                            data.theme,
                            sig,
                            on_sel.clone(),
                            on_fav.clone(),
                        )
                        .into_element()
                    })
                };

                let list_scroll = scroll()
                    .element_ref(&list_scroll_ref)
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .on_layout(move |bounds: &Bounds<Points>| {
                        let h = bounds.size.height.0;
                        if h > 1.0 && (sig.list_viewport_height.get_untracked() - h).abs() > 0.5 {
                            sig.list_viewport_height.set(h);
                        }
                    })
                    .on_scroll(move |ev: &ScrollEvent| {
                        sig.list_scroll_y.set(ev.offset.y.0);
                    })
                    .child(list_body_inner);

                // 4. Bottom Configure {Agent} footer
                let footer = {
                    let read = read_main.clone();
                    let on_cfg = on_cfg_main.clone();
                    let on_cl = on_cl_main.clone();
                    dynamic(move || {
                        let data = read();
                        let Some(catalog) = data.catalog.as_deref() else {
                            return view().into_element();
                        };
                        let agents = agents_for_catalog_ordered(catalog, &data.runtime_agent_order);
                        if agents.is_empty() {
                            return view().into_element();
                        }
                        let effective = resolve_effective_selection(
                            Some(catalog),
                            data.active_selection.as_ref(),
                        );
                        let browsed = resolve_browsed_agent(&agents, sig, effective.as_ref());
                        let fav_active = sig.favorites_view.get();
                        render_configure_agent_footer(
                            &agents,
                            &browsed,
                            fav_active,
                            effective.as_ref(),
                            data.locale,
                            data.theme,
                            on_cfg.clone(),
                            on_cl.clone(),
                        )
                        .into_element()
                    })
                };

                let left_col = view()
                    .w(px(LEFT_COL_WIDTH_PX))
                    .h_full()
                    .flex_shrink_0()
                    .flex_col()
                    .child(agent_strip)
                    .child(search_row)
                    .child(list_scroll)
                    .child(footer);

                // 5. Right docked column with aligned 40px active model header + persistent scroll options
                let right_col = {
                    let read_hdr = read_main.clone();
                    let read_opts = read_main.clone();
                    let on_sel = on_sel_main.clone();
                    let on_cl = on_cl_main.clone();
                    when(
                        move || has_docked_options_memo.get(),
                        move || {
                            let read_h = read_hdr.clone();
                            let read_o = read_opts.clone();
                            let on_sel_o = on_sel.clone();
                            let on_cl_h = on_cl.clone();

                            let header_el = dynamic(move || {
                                let data = read_h();
                                let Some(catalog) = data.catalog.as_deref() else {
                                    return view().into_element();
                                };
                                let Some(sel) = resolve_effective_selection(
                                    Some(catalog),
                                    data.active_selection.as_ref(),
                                ) else {
                                    return view().into_element();
                                };
                                render_docked_options_header(
                                    catalog,
                                    &sel,
                                    &data.agent_icons,
                                    &data.model_icons,
                                    data.locale,
                                    data.theme,
                                    on_cl_h.clone(),
                                )
                                .into_element()
                            });

                            let body_el = dynamic(move || {
                                let data = read_o();
                                let Some(catalog) = data.catalog.as_deref() else {
                                    return view().into_element();
                                };
                                let Some(sel) = resolve_effective_selection(
                                    Some(catalog),
                                    data.active_selection.as_ref(),
                                ) else {
                                    return view().into_element();
                                };
                                let Some(active_opt) = find_matching_option(catalog, &sel) else {
                                    return view().into_element();
                                };
                                render_docked_options_body(
                                    active_opt,
                                    &sel,
                                    data.locale,
                                    data.theme,
                                    sig,
                                    on_sel_o.clone(),
                                )
                                .into_element()
                            });

                            view()
                                .w(px(RIGHT_COL_WIDTH_PX))
                                .h_full()
                                .flex_shrink_0()
                                .flex_col()
                                .border_l_1()
                                .border_color(move || theme_memo.get().border)
                                .child(header_el)
                                .child(
                                    scroll()
                                        .element_ref(&right_scroll_ref)
                                        .flex_1()
                                        .min_h(px(0.0))
                                        .w_full()
                                        .on_scroll(move |ev: &ScrollEvent| {
                                            sig.right_scroll_y.set(ev.offset.y.0);
                                        })
                                        .child(body_el),
                                )
                        },
                    )
                };

                view()
                    .w(move || {
                        px(if has_docked_options_memo.get() {
                            LEFT_COL_WIDTH_PX + RIGHT_COL_WIDTH_PX
                        } else {
                            LEFT_COL_WIDTH_PX
                        })
                    })
                    .h(px(PANEL_HEIGHT_PX))
                    .flex_row()
                    .items_stretch()
                    .child(left_col)
                    .child(right_col)
            },
        )
    };

    view()
        .rounded(px(12.0))
        .bg(move || theme_memo.get().surface_elevated)
        .border_1()
        .border_color(move || theme_memo.get().border_subtle)
        .shadow_xl()
        .overflow_hidden()
        .on_press(|| {})
        .child(fallback_panel)
        .child(main_panel)
}

/// Renders the elevated card shell wrapping [`render_composer_runtime_popover`]
/// for snapshot-by-ref callers such as Create Bot Studio (`draft` mode).
#[allow(clippy::too_many_arguments)]
pub fn render_runtime_popover_card(
    catalog: Option<&SessionRuntimeOptionCatalog>,
    active_selection: Option<&SessionRuntimeSelection>,
    saved_runtime_selections_by_agent: &BTreeMap<AgentId, SessionRuntimeSelection>,
    agent_icons: &HashMap<AgentId, BotBrandIcon>,
    model_icons: &HashMap<String, BotBrandIcon>,
    source_icons: &HashMap<String, BotBrandIcon>,
    favorites: &[BotFavoriteRuntimeModel],
    runtime_selection_usage: &BTreeMap<String, u64>,
    runtime_agent_order: &[AgentId],
    runtime_route_group_order: &BTreeMap<String, i64>,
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
    view()
        .rounded(px(12.0))
        .bg(theme.surface_elevated)
        .border_1()
        .border_color(theme.border_subtle)
        .shadow_xl()
        .overflow_hidden()
        .on_press(|| {})
        .child(render_composer_runtime_popover(
            catalog,
            active_selection,
            saved_runtime_selections_by_agent,
            agent_icons,
            model_icons,
            source_icons,
            favorites,
            runtime_selection_usage,
            runtime_agent_order,
            runtime_route_group_order,
            scope_key,
            locale,
            theme,
            sig,
            on_select,
            on_toggle_favorite,
            on_configure_agent,
            on_refresh,
            on_close,
        ))
}

/// Renders the two-column docked Agent / Provider-Model / Runtime-Options
/// popover by snapshot reference (used in Create Bot Studio draft mode).
#[allow(clippy::too_many_arguments)]
pub fn render_composer_runtime_popover(
    catalog: Option<&SessionRuntimeOptionCatalog>,
    active_selection: Option<&SessionRuntimeSelection>,
    saved_runtime_selections_by_agent: &BTreeMap<AgentId, SessionRuntimeSelection>,
    agent_icons: &HashMap<AgentId, BotBrandIcon>,
    model_icons: &HashMap<String, BotBrandIcon>,
    source_icons: &HashMap<String, BotBrandIcon>,
    favorites: &[BotFavoriteRuntimeModel],
    runtime_selection_usage: &BTreeMap<String, u64>,
    runtime_agent_order: &[AgentId],
    runtime_route_group_order: &BTreeMap<String, i64>,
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

    let Some(catalog) = catalog else {
        return render_empty_or_loading_panel(None, locale, theme, on_refresh, on_close);
    };
    let agents = agents_for_catalog_ordered(catalog, runtime_agent_order);
    if agents.is_empty() || catalog.options.is_empty() {
        return render_empty_or_loading_panel(Some(catalog), locale, theme, on_refresh, on_close);
    }

    let favorites_active = sig.favorites_view.get();
    let browsed_agent = resolve_browsed_agent(&agents, sig, effective.as_ref());
    let query_raw = sig.model_search.get();
    let query = query_raw.trim().to_ascii_lowercase();
    let collapsed_set = sig.collapsed_groups.get();
    let kb_idx = sig.keyboard_index.get();

    let groups = collect_provider_model_groups(
        catalog,
        &agents,
        &browsed_agent,
        favorites_active,
        favorites,
        runtime_selection_usage,
        runtime_route_group_order,
        &query,
        &collapsed_set,
        locale,
    );

    let agent_scroll_ref = element_ref();
    let list_scroll_ref = element_ref();
    let right_scroll_ref = element_ref();

    // Restore or center-reveal scroll positions cleanly after layout.
    let target_list_y = if sig.reveal_selected_pending.get_untracked() {
        sig.reveal_selected_pending.set(false);
        let vh = sig.list_viewport_height.get_untracked();
        let y = find_selected_row_scroll_y(&groups, effective.as_ref(), vh).unwrap_or(0.0);
        sig.list_scroll_y.set(y);
        y
    } else {
        sig.list_scroll_y.get_untracked()
    };
    if target_list_y > 0.5 {
        let sr = list_scroll_ref;
        set_timeout(Duration::from_millis(16), move || {
            sr.scroll_to(Point::new(px(0.0), px(target_list_y)), false);
        });
    }

    let target_agent_x = if sig.reveal_agent_pending.get_untracked() {
        sig.reveal_agent_pending.set(false);
        let x = agents
            .iter()
            .position(|a| a.agent_id == browsed_agent)
            .map(|idx| compute_active_agent_scroll_x(idx, sig.agent_viewport_width.get_untracked()))
            .unwrap_or(0.0);
        sig.agent_scroll_x.set(x);
        x
    } else {
        sig.agent_scroll_x.get_untracked()
    };
    if target_agent_x > 0.5 {
        let sr = agent_scroll_ref;
        set_timeout(Duration::from_millis(16), move || {
            sr.scroll_to(Point::new(px(target_agent_x), px(0.0)), false);
        });
    }

    let saved_right_y = sig.right_scroll_y.get_untracked();
    if saved_right_y > 0.5 {
        let sr = right_scroll_ref;
        set_timeout(Duration::from_millis(16), move || {
            sr.scroll_to(Point::new(px(0.0), px(saved_right_y)), false);
        });
    }

    let hover_bg = with_alpha(theme.fg, if theme.dark { 0.08 } else { 0.05 });
    let active_opt = effective
        .as_ref()
        .and_then(|sel| find_matching_option(catalog, sel));
    let has_docked_opts = active_opt.is_some_and(|opt| {
        !opt.reasoning_efforts.is_empty() || !opt.modes.is_empty() || !opt.features.is_empty()
    });

    let effective_for_tab = effective.clone();
    let agent_strip_row = render_agent_strip_chips(
        &agents,
        agent_icons,
        &browsed_agent,
        effective.as_ref().map(|s| &s.agent_id),
        favorites_active,
        theme,
        sig,
        move |target_agent, to_favorites| {
            if let Some(sel) = effective_for_tab.as_ref()
                && (to_favorites || target_agent.as_ref() == Some(&sel.agent_id))
            {
                sig.ensure_group_expanded(&sel.agent_id, &sel.auth_source);
                sig.reveal_selected_pending.set(true);
            } else {
                sig.list_scroll_y.set(0.0);
            }
        },
    );

    let mut agent_strip = view()
        .w_full()
        .h(px(HEADER_STRIP_HEIGHT_PX))
        .flex_shrink_0()
        .border_b_1()
        .border_color(theme.border)
        .flex_row()
        .items_center()
        .child(
            scroll()
                .horizontal()
                .element_ref(&agent_scroll_ref)
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .on_layout(move |bounds: &Bounds<Points>| {
                    let w = bounds.size.width.0;
                    if w > 1.0 && (sig.agent_viewport_width.get_untracked() - w).abs() > 0.5 {
                        sig.agent_viewport_width.set(w);
                    }
                })
                .on_scroll(move |ev: &ScrollEvent| {
                    sig.agent_scroll_x.set(ev.offset.x.0);
                })
                .child(agent_strip_row),
        );
    if !has_docked_opts {
        agent_strip = agent_strip.child(
            view()
                .h_full()
                .pr(px(6.0))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(render_close_button(theme, on_close.clone())),
        );
    }

    let on_close_esc = on_close.clone();
    let mut search_row = view()
        .w_full()
        .h(px(SEARCH_ROW_HEIGHT_PX))
        .flex_shrink_0()
        .px(px(12.0))
        .border_b_1()
        .border_color(theme.border)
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
                .on_change(move |v: &str| {
                    sig.model_search.set(v.to_string());
                    sig.keyboard_index.set(None);
                    sig.list_scroll_y.set(0.0);
                })
                .on_key_press(move |key: &str| {
                    if key == "Escape" {
                        on_close_esc();
                    }
                }),
        );
    if !query_raw.is_empty() {
        search_row = search_row.child(
            button()
                .on_press(move || {
                    sig.model_search.set(String::new());
                    sig.keyboard_index.set(None);
                })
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

    let groups_list = render_provider_groups_body(
        &groups,
        effective.as_ref(),
        saved_runtime_selections_by_agent,
        agent_icons,
        model_icons,
        source_icons,
        favorites,
        favorites_active,
        &query,
        kb_idx,
        locale,
        theme,
        sig,
        on_select.clone(),
        on_toggle_favorite,
    );

    let footer = render_configure_agent_footer(
        &agents,
        &browsed_agent,
        favorites_active,
        effective.as_ref(),
        locale,
        theme,
        on_configure_agent,
        on_close.clone(),
    );

    let left_col = view()
        .w(px(LEFT_COL_WIDTH_PX))
        .h_full()
        .flex_shrink_0()
        .flex_col()
        .child(agent_strip)
        .child(search_row)
        .child(
            scroll()
                .element_ref(&list_scroll_ref)
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .on_layout(move |bounds: &Bounds<Points>| {
                    let h = bounds.size.height.0;
                    if h > 1.0 && (sig.list_viewport_height.get_untracked() - h).abs() > 0.5 {
                        sig.list_viewport_height.set(h);
                    }
                })
                .on_scroll(move |ev: &ScrollEvent| {
                    sig.list_scroll_y.set(ev.offset.y.0);
                })
                .child(groups_list),
        )
        .child(footer);

    let docked_options =
        if has_docked_opts && let (Some(sel), Some(opt)) = (effective.as_ref(), active_opt) {
            Some(
                view()
                    .w(px(RIGHT_COL_WIDTH_PX))
                    .h_full()
                    .flex_shrink_0()
                    .flex_col()
                    .border_l_1()
                    .border_color(theme.border)
                    .child(render_docked_options_header(
                        catalog,
                        sel,
                        agent_icons,
                        model_icons,
                        locale,
                        theme,
                        on_close,
                    ))
                    .child(
                        scroll()
                            .element_ref(&right_scroll_ref)
                            .flex_1()
                            .min_h(px(0.0))
                            .w_full()
                            .on_scroll(move |ev: &ScrollEvent| {
                                sig.right_scroll_y.set(ev.offset.y.0);
                            })
                            .child(render_docked_options_body(
                                opt, sel, locale, theme, sig, on_select,
                            )),
                    ),
            )
        } else {
            None
        };

    let total_width = if docked_options.is_some() {
        LEFT_COL_WIDTH_PX + RIGHT_COL_WIDTH_PX
    } else {
        LEFT_COL_WIDTH_PX
    };
    let mut panel = view()
        .w(px(total_width))
        .h(px(PANEL_HEIGHT_PX))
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

    #[test]
    fn build_selection_inherits_saved_agent_default_mode_and_reasoning_when_switching_agents() {
        let catalog = sample_catalog();
        let claude_opt = &catalog.options[0];
        let codex_opt = &catalog.options[1];

        let mut ag_opt = claude_opt.clone();
        ag_opt.selection.agent_id = AgentId::parse("antigravity").unwrap();
        ag_opt.modes = vec![
            SessionConfigValue {
                value: "ask".to_string(),
                label: Some("Ask".to_string()),
            },
            SessionConfigValue {
                value: "yolo".to_string(),
                label: Some("YOLO".to_string()),
            },
        ];
        ag_opt.selection.mode_id = None;
        ag_opt.selection.reasoning_effort = None;

        let mut saved_ag = ag_opt.selection.clone();
        saved_ag.mode_id = Some("yolo".to_string());
        saved_ag.reasoning_effort = Some("high".to_string());

        // 1. Switching from an agent with no mode (codex, mode_id = None) to antigravity
        //    inherits antigravity's saved default mode ("yolo") and effort ("high").
        let mut from_codex = codex_opt.selection.clone();
        from_codex.mode_id = None;
        from_codex.reasoning_effort = Some("low".to_string());
        let switched = build_selection_for_option_with_agent_default(
            &ag_opt,
            Some(&from_codex),
            Some(&saved_ag),
        );
        assert_eq!(switched.agent_id.as_str(), "antigravity");
        assert_eq!(switched.mode_id.as_deref(), Some("yolo"));
        assert_eq!(switched.reasoning_effort.as_deref(), Some("high"));

        // 2. Switching from another agent with a different mode (claude "plan") prefers
        //    target agent's saved default ("yolo") rather than carrying over or dropping to None.
        let mut from_claude = claude_opt.selection.clone();
        from_claude.mode_id = Some("plan".to_string());
        from_claude.reasoning_effort = Some("low".to_string());
        let switched_from_claude = build_selection_for_option_with_agent_default(
            &ag_opt,
            Some(&from_claude),
            Some(&saved_ag),
        );
        assert_eq!(switched_from_claude.mode_id.as_deref(), Some("yolo"));
        assert_eq!(
            switched_from_claude.reasoning_effort.as_deref(),
            Some("high")
        );

        // 3. Switching within the SAME agent preserves explicit active mode ("ask")
        //    over saved default ("yolo").
        let mut active_ag = ag_opt.selection.clone();
        active_ag.mode_id = Some("ask".to_string());
        active_ag.reasoning_effort = Some("low".to_string());
        let same_agent_explicit = build_selection_for_option_with_agent_default(
            &ag_opt,
            Some(&active_ag),
            Some(&saved_ag),
        );
        assert_eq!(same_agent_explicit.mode_id.as_deref(), Some("ask"));
        assert_eq!(same_agent_explicit.reasoning_effort.as_deref(), Some("low"));

        // 4. Within the SAME agent, if active mode_id is None, fall back to saved default ("yolo").
        let mut active_ag_no_mode = ag_opt.selection.clone();
        active_ag_no_mode.mode_id = None;
        active_ag_no_mode.reasoning_effort = None;
        let same_agent_fallback = build_selection_for_option_with_agent_default(
            &ag_opt,
            Some(&active_ag_no_mode),
            Some(&saved_ag),
        );
        assert_eq!(same_agent_fallback.mode_id.as_deref(), Some("yolo"));
        assert_eq!(
            same_agent_fallback.reasoning_effort.as_deref(),
            Some("high")
        );

        // 5. Invalid saved mode not listed in option.modes is pruned to None.
        let mut invalid_saved = ag_opt.selection.clone();
        invalid_saved.mode_id = Some("nonexistent".to_string());
        invalid_saved.reasoning_effort = Some("ultra".to_string());
        let pruned = build_selection_for_option_with_agent_default(
            &ag_opt,
            Some(&from_codex),
            Some(&invalid_saved),
        );
        assert_eq!(pruned.mode_id, None);
        // Falls back to valid previous reasoning_effort ("low") when saved is invalid.
        assert_eq!(pruned.reasoning_effort.as_deref(), Some("low"));
    }

    #[test]
    fn frequency_ordering_puts_used_providers_models_and_agents_first() {
        let ag = AgentId::parse("antigravity").expect("antigravity");
        let claude = AgentId::parse("claude").expect("claude");
        let p_alpha = ProviderProfileId::parse("provider_alpha").expect("p_alpha");
        let p_beta = ProviderProfileId::parse("provider_beta").expect("p_beta");
        let route_a = vibex_core::ModelRouteId::parse("model_route_a").expect("route_a");
        let route_b = vibex_core::ModelRouteId::parse("model_route_b").expect("route_b");

        let mk_opt = |agent: &AgentId,
                      source: RuntimeAuthSource,
                      source_label: &str,
                      model_id: &str,
                      model_label: &str| SessionRuntimeOption {
            selection: SessionRuntimeSelection {
                agent_id: agent.clone(),
                auth_source: source,
                model: RuntimeModelSelection::explicit(model_id),
                reasoning_effort: None,
                mode_id: None,
                config_values: BTreeMap::new(),
            },
            agent_label: agent.as_str().to_string(),
            auth_source_label: source_label.to_string(),
            model_label: model_label.to_string(),
            reasoning_efforts: vec![],
            modes: vec![],
            features: vec![],
            availability: RuntimeOptionAvailability::Available,
            member_count: 1,
            auto_routes: false,
        };

        let src_alpha = RuntimeAuthSource::ProviderProfile {
            provider_profile_id: p_alpha.clone(),
        };
        let src_beta = RuntimeAuthSource::ProviderProfile {
            provider_profile_id: p_beta.clone(),
        };
        let src_route_a = RuntimeAuthSource::ModelRoute {
            model_route_id: route_a.clone(),
        };
        let src_route_b = RuntimeAuthSource::ModelRoute {
            model_route_id: route_b.clone(),
        };

        let opt_alpha_1 = mk_opt(&ag, src_alpha.clone(), "Alpha", "m-alpha-1", "Alpha First");
        let opt_beta_1 = mk_opt(&ag, src_beta.clone(), "Beta", "m-beta-1", "Beta Regular");
        let opt_beta_2 = mk_opt(&ag, src_beta.clone(), "Beta", "m-beta-2", "Beta Frequent");
        let opt_beta_3 = mk_opt(&ag, src_beta.clone(), "Beta", "m-beta-3", "Helium Pro");
        let opt_route_a = mk_opt(&ag, src_route_a.clone(), "Route A", "r-a", "Route A");
        let opt_route_b = mk_opt(&ag, src_route_b.clone(), "Route B", "r-b", "Route B");

        let catalog = SessionRuntimeOptionCatalog {
            revision: 1,
            agents: vec![
                RuntimeAgentSummary {
                    agent_id: claude.clone(),
                    label: "Claude Code".to_string(),
                },
                RuntimeAgentSummary {
                    agent_id: ag.clone(),
                    label: "Antigravity".to_string(),
                },
            ],
            auth_sources: vec![
                RuntimeAuthSourceSummary {
                    source: src_alpha,
                    auth_source_revision: 1,
                    agent_id: ag.clone(),
                    label: "Alpha".to_string(),
                    kind: RuntimeAuthSourceKind::ProviderProfile,
                    availability: RuntimeAuthSourceAvailability::Available,
                    account_hint: None,
                    model_catalog_status: AgentAuthModelCatalogStatus::Available,
                    supported_actions: vec![],
                },
                RuntimeAuthSourceSummary {
                    source: src_beta,
                    auth_source_revision: 1,
                    agent_id: ag.clone(),
                    label: "Beta".to_string(),
                    kind: RuntimeAuthSourceKind::ProviderProfile,
                    availability: RuntimeAuthSourceAvailability::Available,
                    account_hint: None,
                    model_catalog_status: AgentAuthModelCatalogStatus::Available,
                    supported_actions: vec![],
                },
                RuntimeAuthSourceSummary {
                    source: src_route_a,
                    auth_source_revision: 1,
                    agent_id: ag.clone(),
                    label: "Route A".to_string(),
                    kind: RuntimeAuthSourceKind::ModelRoute,
                    availability: RuntimeAuthSourceAvailability::Available,
                    account_hint: None,
                    model_catalog_status: AgentAuthModelCatalogStatus::Available,
                    supported_actions: vec![],
                },
                RuntimeAuthSourceSummary {
                    source: src_route_b,
                    auth_source_revision: 1,
                    agent_id: ag.clone(),
                    label: "Route B".to_string(),
                    kind: RuntimeAuthSourceKind::ModelRoute,
                    availability: RuntimeAuthSourceAvailability::Available,
                    account_hint: None,
                    model_catalog_status: AgentAuthModelCatalogStatus::Available,
                    supported_actions: vec![],
                },
            ],
            options: vec![
                opt_alpha_1.clone(),
                opt_beta_1.clone(),
                opt_beta_2.clone(),
                opt_beta_3.clone(),
                opt_route_a,
                opt_route_b,
            ],
        };

        // 1. Agent order respects preferred_order (antigravity before claude).
        let ordered_agents = agents_for_catalog_ordered(&catalog, &[ag.clone(), claude]);
        assert_eq!(ordered_agents[0].agent_id, ag);

        // 2. Beta has higher total usage (6 vs 1) -> Beta group leads Alpha,
        //    and inside Beta `opt_beta_2` (count 5) leads `opt_beta_1` (count 1).
        //    Route B has smaller drag rank (0 < 1) -> Route B leads Route A,
        //    and single-model routes render as direct 1-click rows.
        let usage = BTreeMap::from([
            (runtime_selection_usage_key(&opt_alpha_1.selection), 1),
            (runtime_selection_usage_key(&opt_beta_1.selection), 1),
            (runtime_selection_usage_key(&opt_beta_2.selection), 5),
        ]);
        let route_order = BTreeMap::from([
            (format!("{}:model_route_b", ag.as_str()), 0),
            (format!("{}:model_route_a", ag.as_str()), 1),
        ]);
        let groups = collect_provider_model_groups(
            &catalog,
            &ordered_agents,
            &ag,
            false,
            &[],
            &usage,
            &route_order,
            "",
            &HashSet::new(),
            BotSpaceLocale::En,
        );
        let group_labels: Vec<&str> = groups.iter().map(|g| g.header_label.as_str()).collect();
        assert_eq!(group_labels, vec!["Beta", "Alpha", "Route B", "Route A"]);
        assert!(groups[2].direct && groups[3].direct);
        let beta_models: Vec<&str> = groups[0]
            .models
            .iter()
            .map(|m| m.model_label.as_str())
            .collect();
        assert_eq!(
            beta_models,
            vec!["Beta Frequent", "Beta Regular", "Helium Pro"]
        );

        // 3. Search prefix match ("helium") beats usage counts.
        let search_groups = collect_provider_model_groups(
            &catalog,
            &ordered_agents,
            &ag,
            false,
            &[],
            &usage,
            &route_order,
            "helium",
            &HashSet::new(),
            BotSpaceLocale::En,
        );
        assert_eq!(search_groups.len(), 1);
        assert_eq!(search_groups[0].models.len(), 1);
        assert_eq!(search_groups[0].models[0].model_label, "Helium Pro");
    }

    #[test]
    fn scroll_reveal_centers_deep_selected_model_and_reveals_keyboard_steps() {
        let ag = AgentId::parse("antigravity").expect("antigravity");
        let acc =
            vibex_core::AgentAuthContextId::parse("agent_auth_context_default").expect("default");
        let src_acc = RuntimeAuthSource::AgentAccount {
            auth_context_id: acc,
        };

        let mut options = Vec::new();
        let mut auth_sources = Vec::new();
        for idx in 0..3 {
            let pid = ProviderProfileId::parse(format!("provider_p_{idx}")).expect("pid");
            let src = RuntimeAuthSource::ProviderProfile {
                provider_profile_id: pid,
            };
            auth_sources.push(RuntimeAuthSourceSummary {
                source: src.clone(),
                auth_source_revision: 1,
                agent_id: ag.clone(),
                label: format!("Provider {idx}"),
                kind: RuntimeAuthSourceKind::ProviderProfile,
                availability: RuntimeAuthSourceAvailability::Available,
                account_hint: None,
                model_catalog_status: AgentAuthModelCatalogStatus::Available,
                supported_actions: vec![],
            });
            options.push(SessionRuntimeOption {
                selection: SessionRuntimeSelection {
                    agent_id: ag.clone(),
                    auth_source: src,
                    model: RuntimeModelSelection::explicit(format!("prov-model-{idx}")),
                    reasoning_effort: None,
                    mode_id: None,
                    config_values: BTreeMap::new(),
                },
                agent_label: "Antigravity".to_string(),
                auth_source_label: format!("Provider {idx}"),
                model_label: format!("Provider Model {idx}"),
                reasoning_efforts: vec![],
                modes: vec![],
                features: vec![],
                availability: RuntimeOptionAvailability::Available,
                member_count: 1,
                auto_routes: false,
            });
        }
        auth_sources.push(RuntimeAuthSourceSummary {
            source: src_acc.clone(),
            auth_source_revision: 1,
            agent_id: ag.clone(),
            label: "Agent Account".to_string(),
            kind: RuntimeAuthSourceKind::AgentAccount,
            availability: RuntimeAuthSourceAvailability::Available,
            account_hint: None,
            model_catalog_status: AgentAuthModelCatalogStatus::Available,
            supported_actions: vec![],
        });
        for m in 0..25 {
            options.push(SessionRuntimeOption {
                selection: SessionRuntimeSelection {
                    agent_id: ag.clone(),
                    auth_source: src_acc.clone(),
                    model: RuntimeModelSelection::explicit(format!("acc-model-{m}")),
                    reasoning_effort: None,
                    mode_id: None,
                    config_values: BTreeMap::new(),
                },
                agent_label: "Antigravity".to_string(),
                auth_source_label: "Agent Account".to_string(),
                model_label: format!("Model {m}"),
                reasoning_efforts: vec![],
                modes: vec![],
                features: vec![],
                availability: RuntimeOptionAvailability::Available,
                member_count: 1,
                auto_routes: false,
            });
        }

        let catalog = SessionRuntimeOptionCatalog {
            revision: 1,
            agents: vec![RuntimeAgentSummary {
                agent_id: ag.clone(),
                label: "Antigravity".to_string(),
            }],
            auth_sources,
            options,
        };
        let selected = SessionRuntimeSelection {
            agent_id: ag.clone(),
            auth_source: src_acc,
            model: RuntimeModelSelection::explicit("acc-model-20"),
            reasoning_effort: None,
            mode_id: None,
            config_values: BTreeMap::new(),
        };
        let agents = agents_for_catalog(&catalog);
        let groups = collect_provider_model_groups(
            &catalog,
            &agents,
            &ag,
            false,
            &[],
            &BTreeMap::new(),
            &BTreeMap::new(),
            "",
            &HashSet::new(),
            BotSpaceLocale::ZhCn,
        );
        let target_y = find_selected_row_scroll_y(&groups, Some(&selected), 320.0)
            .expect("selected deep model must resolve a scroll offset");
        assert!(
            target_y > 300.0,
            "model #20 should scroll well past top viewport, got {target_y}"
        );

        // Already visible inside viewport -> no scroll needed.
        assert_eq!(compute_reveal_scroll_y(120.0, 30.0, 60.0, 320.0), None);
        // Below viewport -> minimal scroll downward.
        let down = compute_reveal_scroll_y(400.0, 30.0, 60.0, 320.0).expect("must scroll down");
        assert!(down > 60.0 && down < 200.0, "unexpected down scroll {down}");
        // Above viewport -> minimal scroll upward.
        let up = compute_reveal_scroll_y(20.0, 30.0, 150.0, 320.0).expect("must scroll up");
        assert!(up < 20.0, "unexpected up scroll {up}");
        // Off-screen 9th Agent chip -> positive horizontal scroll.
        assert!(compute_active_agent_scroll_x(8, LEFT_COL_WIDTH_PX) > 80.0);
    }

    #[test]
    fn favorites_view_prefixes_provider_headers_with_agent_name() {
        let catalog = sample_catalog();
        let agents = agents_for_catalog(&catalog);
        let claude_sel = &catalog.options[0].selection;
        let favorites = vec![BotFavoriteRuntimeModel {
            agent_id: claude_sel.agent_id.clone(),
            auth_source: claude_sel.auth_source.clone(),
            model_key: runtime_model_selection_key(&claude_sel.model),
        }];
        let groups = collect_provider_model_groups(
            &catalog,
            &agents,
            &catalog.agents[1].agent_id,
            true,
            &favorites,
            &BTreeMap::new(),
            &BTreeMap::new(),
            "",
            &HashSet::new(),
            BotSpaceLocale::En,
        );
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].header_label, "Claude Code · Anthropic Direct");
    }

    #[test]
    fn prepare_open_and_reactive_popover_keep_open_on_model_click() {
        use nsh_core::{
            AttributedText, Core, EventKind, EventPayload, MountItem, NodeId, Points, Size,
            TextEngine, TextLayout,
            element::{IntoElement, JsEvent, Root, component},
        };
        use std::cell::RefCell;
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        #[derive(Default)]
        struct SimpleTextEngine;

        impl TextEngine for SimpleTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, max_width: Option<Points>) -> Size<Points> {
                let natural_w = (chars as f32) * 8.0;
                match max_width.map(|m| m.0) {
                    Some(max) if max > 0.0 && natural_w > max => Size {
                        width: Points(max),
                        height: Points((natural_w / max).ceil().max(1.0) * 20.0),
                    },
                    _ => Size {
                        width: Points(natural_w),
                        height: Points(20.0),
                    },
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        let mut catalog = sample_catalog();
        let mut haiku_opt = catalog.options[0].clone();
        haiku_opt.selection.model = RuntimeModelSelection::explicit("claude-haiku-4-5");
        haiku_opt.model_label = "Claude Haiku 4.5".to_string();
        catalog.options.push(haiku_opt.clone());

        let selected_holder: Arc<std::sync::Mutex<Option<SessionRuntimeSelection>>> =
            Arc::new(std::sync::Mutex::new(None));
        let close_count = Arc::new(AtomicUsize::new(0));
        let configure_count = Arc::new(AtomicUsize::new(0));

        struct Setup {
            catalog: SessionRuntimeOptionCatalog,
            selected_holder: Arc<std::sync::Mutex<Option<SessionRuntimeSelection>>>,
            close_count: Arc<AtomicUsize>,
            configure_count: Arc<AtomicUsize>,
        }

        thread_local! {
            static PICKER_SETUP: RefCell<Option<Setup>> = const { RefCell::new(None) };
        }

        PICKER_SETUP.with(|slot| {
            *slot.borrow_mut() = Some(Setup {
                catalog: catalog.clone(),
                selected_holder: Arc::clone(&selected_holder),
                close_count: Arc::clone(&close_count),
                configure_count: Arc::clone(&configure_count),
            });
        });

        #[component]
        fn PickerHarness() -> impl IntoElement {
            let setup = PICKER_SETUP
                .with(|slot| slot.borrow_mut().take())
                .expect("picker setup");
            let sig = BotRuntimePickerSignals::new();
            let active_sel = signal(Some(setup.catalog.options[0].selection.clone()));

            // Pre-dirty signal state & collapse the active provider group to verify
            // `render_reactive_runtime_popover_card`'s `prepare_open` cleans everything.
            sig.model_search.set("stale-query".to_string());
            sig.favorites_view.set(true);
            sig.keyboard_index.set(Some(3));
            let active_group_key = provider_group_key(
                &setup.catalog.options[0].selection.agent_id,
                &setup.catalog.options[0].selection.auth_source,
            );
            sig.collapsed_groups
                .set(HashSet::from([active_group_key.clone()]));

            let cat_read = Arc::new(setup.catalog.clone());
            let cat_untracked = Arc::new(setup.catalog);
            let sel_holder = setup.selected_holder;
            let close_cnt = setup.close_count;
            let cfg_cnt = setup.configure_count;

            let card = render_reactive_runtime_popover_card(
                move || RuntimePickerViewInput {
                    catalog: Some(Arc::clone(&cat_read)),
                    active_selection: active_sel.get(),
                    saved_runtime_selections_by_agent: BTreeMap::new(),
                    agent_icons: SharedMap::new(),
                    model_icons: SharedMap::new(),
                    source_icons: SharedMap::new(),
                    favorites: vec![],
                    runtime_selection_usage: BTreeMap::new(),
                    runtime_agent_order: vec![],
                    runtime_route_group_order: BTreeMap::new(),
                    scope_key: "test-bot".to_string(),
                    locale: BotSpaceLocale::En,
                    theme: SpaceTheme::for_mode(false),
                },
                move || RuntimePickerViewInput {
                    catalog: Some(Arc::clone(&cat_untracked)),
                    active_selection: active_sel.get_untracked(),
                    saved_runtime_selections_by_agent: BTreeMap::new(),
                    agent_icons: SharedMap::new(),
                    model_icons: SharedMap::new(),
                    source_icons: SharedMap::new(),
                    favorites: vec![],
                    runtime_selection_usage: BTreeMap::new(),
                    runtime_agent_order: vec![],
                    runtime_route_group_order: BTreeMap::new(),
                    scope_key: "test-bot".to_string(),
                    locale: BotSpaceLocale::En,
                    theme: SpaceTheme::for_mode(false),
                },
                sig,
                move |next| {
                    *sel_holder.lock().expect("lock") = Some(next.clone());
                    active_sel.set(Some(next));
                },
                |_, _, _| {},
                move |_| {
                    cfg_cnt.fetch_add(1, Ordering::SeqCst);
                },
                || {},
                move || {
                    close_cnt.fetch_add(1, Ordering::SeqCst);
                },
            );

            assert!(sig.model_search.get_untracked().is_empty());
            assert!(!sig.favorites_view.get_untracked());
            assert_eq!(sig.keyboard_index.get_untracked(), None);
            assert!(
                !sig.collapsed_groups
                    .get_untracked()
                    .contains(&active_group_key),
                "prepare_open must auto-expand the collapsed active provider group"
            );
            assert!(sig.reveal_selected_pending.get_untracked());
            assert!(sig.reveal_agent_pending.get_untracked());

            card
        }

        #[derive(Default)]
        struct PickerTree {
            parents: HashMap<NodeId, NodeId>,
            texts: HashMap<NodeId, String>,
            pressable: HashSet<NodeId>,
        }

        impl PickerTree {
            fn pump(&mut self, core: &mut Core<SimpleTextEngine>) {
                for _ in 0..8 {
                    let mut events = Vec::new();
                    core.take_events(&mut events);
                    let mut had_layout = false;
                    for ev in events {
                        if let JsEvent::LayoutListener {
                            host,
                            id,
                            listener,
                            frame,
                        } = ev
                        {
                            core.component_layout(host, id, &listener, frame);
                            had_layout = true;
                        }
                    }
                    let Some(batch) = core.commit() else {
                        if !had_layout {
                            break;
                        }
                        continue;
                    };
                    for item in batch.items {
                        match item {
                            MountItem::Insert { parent, child, .. } => {
                                self.parents.insert(child, parent);
                            }
                            MountItem::Remove { id } => {
                                self.parents.remove(&id);
                            }
                            MountItem::Delete { id } => {
                                self.parents.remove(&id);
                                self.texts.remove(&id);
                                self.pressable.remove(&id);
                            }
                            MountItem::Text { id, text, .. } => {
                                self.texts.insert(id, text.text.to_string());
                            }
                            MountItem::Events { id, events } => {
                                if events.contains(EventKind::Press) {
                                    self.pressable.insert(id);
                                } else {
                                    self.pressable.remove(&id);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }

            fn pressable_ancestor_of_text(&self, needle: &str) -> Option<NodeId> {
                let text_id = self
                    .texts
                    .iter()
                    .find(|(_, t)| t.as_str() == needle)
                    .map(|(&id, _)| id)?;
                let mut cur = Some(text_id);
                while let Some(id) = cur {
                    if self.pressable.contains(&id) {
                        return Some(id);
                    }
                    cur = self.parents.get(&id).copied();
                }
                None
            }
        }

        let mut core = Core::new(
            SimpleTextEngine,
            Size {
                width: Points(600.0),
                height: Points(520.0),
            },
        );
        let root = Root::new::<PickerHarness>(|| ());
        core.mount_root(&root);
        let mut tree = PickerTree::default();
        tree.pump(&mut core);

        // Click "Claude Haiku 4.5" -> selects model WITHOUT closing the popover.
        let haiku_btn = tree
            .pressable_ancestor_of_text("Claude Haiku 4.5")
            .expect("Claude Haiku 4.5 button must be visible after auto-expand");
        core.component_event(haiku_btn, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);

        let picked = selected_holder.lock().expect("lock").clone();
        assert_eq!(
            picked.as_ref().and_then(|s| s.model_id()),
            Some("claude-haiku-4-5")
        );
        assert_eq!(
            close_count.load(Ordering::SeqCst),
            0,
            "clicking a model must keep the runtime popover open so user can tune options"
        );

        // Click "Configure Claude Code" -> invokes configure AND closes popover.
        let cfg_btn = tree
            .pressable_ancestor_of_text("Configure Claude Code")
            .expect("Configure Claude Code footer button must exist");
        core.component_event(cfg_btn, EventKind::Press, &EventPayload::None);
        tree.pump(&mut core);
        assert_eq!(configure_count.load(Ordering::SeqCst), 1);
        assert_eq!(close_count.load(Ordering::SeqCst), 1);
    }
}
