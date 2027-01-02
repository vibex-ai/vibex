//! Embedded Native Shell (`nsh`) host for the desktop Bot workspace.
//!
//! Mounts [`vibex_bot_ui::BotSidebarRoot`] inside the existing desktop left
//! sidebar and [`vibex_bot_ui::BotMainRoot`] inside the existing desktop center
//! stage, sharing one [`BotSpaceBridge`] so immutable [`BotSpaceSnapshot`]
//! updates stream to both roots and typed [`BotSpaceCommand`] actions dispatch
//! back into [`VibexWorkbench`].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_util::StreamExt as _;
use gpui::{
    AnyElement, AppContext as _, ClipboardEntry, ClipboardItem, Context, Entity,
    EntityInputHandler as _, ExternalPaths, Image, InteractiveElement as _, IntoElement as _,
    KeyDownEvent, MouseButton, ParentElement as _, Styled as _, Task, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, WindowExt as _, h_flex};
use vibex_backend::BackendFacade;
use vibex_bot::redact_secrets;
use vibex_bot_ui::{
    BOT_HTML_CANVAS_COMPONENT, BotBrandIcon, BotComposerQueueItem, BotDocEditorSnapshot,
    BotDocTarget, BotFavoriteRuntimeModel, BotFilePreviewSnapshot, BotIdleCandidate, BotMainRoot,
    BotMentionSessionChoice, BotPredictedInput, BotProjectChoice, BotRoomStreamingReply,
    BotRoutinePreset, BotRuntimeHealthTone, BotRuntimeSectionSnapshot, BotSidebarGroup,
    BotSidebarMultiInstanceMode, BotSidebarRoot, BotSidebarSort, BotSpaceAppearance,
    BotSpaceBridge, BotSpaceCommand, BotSpaceLocale, BotSpaceSnapshot, BotSpaceThemePalette,
    BotSpaceViewTarget, BotTopicSort, BotUiSurfaceSnapshotState, BotWorkspaceChoice,
    BotWorkspaceFileItem, SharedMap, SharedVec, ThemeRgba,
};
use vibex_core::{
    AgentId, AgentSession, AgentSessionRuntimeSelectionState, AgentSessionState, BotAvatar,
    BotAvatarKind, BotExecutionPolicy, BotExpressionState, BotId, BotMemoryScope, BotRecord,
    BotStatusSnapshot, CreateBotRequest, CreateBotRoomRequest, CreateBotRoutineRequest,
    MessageAttachment, ProjectId, RuntimeAuthSourceKind, RuntimeOptionAvailability,
    SaveBotMemoryRequest, ScheduledTaskBotRoutineMode, ScheduledTaskPrecheckKind,
    SendBotMessageRequest, SessionRuntimeSelection, SteerAgentMessageRequest, SteerMessageOutcome,
    TimelinePayload, UiSurfaceMode, UiSurfaceStatus, UpdateBotRequest, UpdateBotRoomRequest,
    VibexSessionId,
};

use super::bot_wiring::{BotSpaceTarget, format_bot_backend_error};
use super::{
    AGENT_TIMELINE_TURN_WINDOW, VibexWorkbench, attachment_preview_image_format, unix_timestamp_ms,
};
use crate::gpui_ext::{defer_window_activation, defer_window_removal};

fn current_bot_locale() -> BotSpaceLocale {
    BotSpaceLocale::from_shared(crate::locale::shared_locale())
}

fn bot_sidebar_sort_from_model(mode: vibex_desktop_model::BotSidebarSortMode) -> BotSidebarSort {
    match mode {
        vibex_desktop_model::BotSidebarSortMode::Created => BotSidebarSort::Created,
        vibex_desktop_model::BotSidebarSortMode::Manual => BotSidebarSort::Manual,
        vibex_desktop_model::BotSidebarSortMode::Name => BotSidebarSort::Name,
        vibex_desktop_model::BotSidebarSortMode::Updated => BotSidebarSort::Updated,
    }
}

fn bot_sidebar_sort_to_model(sort: BotSidebarSort) -> vibex_desktop_model::BotSidebarSortMode {
    match sort {
        BotSidebarSort::Created => vibex_desktop_model::BotSidebarSortMode::Created,
        BotSidebarSort::Manual => vibex_desktop_model::BotSidebarSortMode::Manual,
        BotSidebarSort::Name => vibex_desktop_model::BotSidebarSortMode::Name,
        BotSidebarSort::Updated => vibex_desktop_model::BotSidebarSortMode::Updated,
    }
}

fn bot_topic_sort_from_model(mode: vibex_desktop_model::BotTopicSortMode) -> BotTopicSort {
    match mode {
        vibex_desktop_model::BotTopicSortMode::Created => BotTopicSort::Created,
        vibex_desktop_model::BotTopicSortMode::Updated => BotTopicSort::Updated,
        vibex_desktop_model::BotTopicSortMode::Name => BotTopicSort::Name,
    }
}

fn bot_topic_sort_to_model(sort: BotTopicSort) -> vibex_desktop_model::BotTopicSortMode {
    match sort {
        BotTopicSort::Created => vibex_desktop_model::BotTopicSortMode::Created,
        BotTopicSort::Updated => vibex_desktop_model::BotTopicSortMode::Updated,
        BotTopicSort::Name => vibex_desktop_model::BotTopicSortMode::Name,
    }
}

enum DirectNativeSteerOutcome {
    Injected,
    PromptRequired {
        refreshed_session: Option<Box<AgentSession>>,
    },
    FallbackToInterrupt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PromptRequiredNextAction {
    DispatchNow,
    WaitForSettleWithoutInterrupt,
    InterruptAndDispatch,
}

fn decide_prompt_required_next_action(
    refreshed_state: Option<AgentSessionState>,
    sending_in_flight: bool,
    fallback_busy: bool,
) -> PromptRequiredNextAction {
    match refreshed_state {
        Some(AgentSessionState::Running | AgentSessionState::Initializing) => {
            PromptRequiredNextAction::InterruptAndDispatch
        }
        Some(_) => {
            if sending_in_flight {
                PromptRequiredNextAction::WaitForSettleWithoutInterrupt
            } else {
                PromptRequiredNextAction::DispatchNow
            }
        }
        None => {
            if fallback_busy {
                PromptRequiredNextAction::InterruptAndDispatch
            } else {
                PromptRequiredNextAction::DispatchNow
            }
        }
    }
}

#[derive(Debug, Clone)]
struct RoomInterruptOutcome {
    updated_sessions: Vec<AgentSession>,
    first_error: Option<String>,
}

/// Filters room linked sessions to prefer known active/running/streaming
/// sessions (plus locally uncached sessions that will be probed before
/// interrupting) when interrupting a multi-Bot room, avoiding redundant
/// interrupts against known-idle Bots. Returns `(session_id, known_active)` pairs.
fn select_room_interrupt_targets(
    candidates: &[(BotId, VibexSessionId, Option<AgentSessionState>)],
    streaming_bot_ids: &HashSet<BotId>,
) -> Vec<(VibexSessionId, bool)> {
    let mut active = Vec::new();
    let mut unknown = Vec::new();
    let mut all = Vec::new();
    let mut seen_all = HashSet::new();
    let mut seen_active = HashSet::new();
    let mut seen_unknown = HashSet::new();

    for (bot_id, sid, state) in candidates {
        if seen_all.insert(sid.clone()) {
            all.push((sid.clone(), false));
        }
        let is_active = streaming_bot_ids.contains(bot_id)
            || matches!(
                state,
                Some(
                    AgentSessionState::Running
                        | AgentSessionState::Initializing
                        | AgentSessionState::NeedsInput
                )
            );
        if is_active {
            if seen_active.insert(sid.clone()) {
                active.push((sid.clone(), true));
            }
        } else if state.is_none() && seen_unknown.insert(sid.clone()) {
            unknown.push((sid.clone(), false));
        }
    }

    if !active.is_empty() || !unknown.is_empty() {
        active.extend(
            unknown
                .into_iter()
                .filter(|(sid, _)| !seen_active.contains(sid)),
        );
        active
    } else {
        all
    }
}

/// Applies the result of interrupting room sessions onto `BotShellState` after
/// session snapshots have already been upserted. Preserves settled streaming
/// cleanup even on partial interrupt failure while keeping all queued messages
/// intact and surfacing `action_error`.
fn reconcile_room_interrupt_outcome(
    bot_shell: &mut super::bot_wiring::BotShellState,
    scope_key: &str,
    room_id: &str,
    outcome: &RoomInterruptOutcome,
    any_registered_session_running: bool,
) -> Option<BotComposerQueueItem> {
    let any_updated_running = outcome.updated_sessions.iter().any(|session| {
        matches!(
            session.state,
            AgentSessionState::Running | AgentSessionState::Initializing
        )
    });
    if outcome.first_error.is_none() && !any_updated_running {
        bot_shell.clear_room_streaming_for_room(room_id);
    } else if !outcome.updated_sessions.is_empty() {
        let settled_session_ids: HashSet<&VibexSessionId> = outcome
            .updated_sessions
            .iter()
            .filter(|session| {
                !matches!(
                    session.state,
                    AgentSessionState::Running | AgentSessionState::Initializing
                )
            })
            .map(|session| &session.id)
            .collect();
        if !settled_session_ids.is_empty() {
            let room_ref = format!("bot_room:{room_id}");
            let settled_bot_ids: HashSet<BotId> = bot_shell
                .linked_sessions
                .iter()
                .filter(|link| {
                    link.external_ref.as_deref() == Some(room_ref.as_str())
                        && settled_session_ids.contains(&link.session_id)
                })
                .map(|link| link.bot_id.clone())
                .collect();
            if !settled_bot_ids.is_empty() {
                bot_shell
                    .room_streaming_replies
                    .retain(|(rid, bid), _| rid != room_id || !settled_bot_ids.contains(bid));
                bot_shell
                    .settling_room_streaming_replies
                    .retain(|(rid, bid)| rid != room_id || !settled_bot_ids.contains(bid));
            }
        }
    }

    if let Some(err_msg) = outcome.first_error.as_ref() {
        bot_shell.fail_queue_steer_interrupt(scope_key, err_msg.clone());
        return None;
    }

    let still_busy = any_registered_session_running
        || bot_shell.sending_room_ids.contains(room_id)
        || bot_shell.has_active_room_streaming(room_id);
    bot_shell.complete_queue_steer_interrupt(scope_key, still_busy)
}

#[allow(clippy::too_many_arguments)]
fn is_direct_timeline_loading(
    active_session_id: Option<&VibexSessionId>,
    view_session_id: Option<&VibexSessionId>,
    selected_session_id: Option<&VibexSessionId>,
    has_loaded_cached_session_view: bool,
    agent_loading: bool,
    timeline_load_in_flight: bool,
    snapshot_stale_after_switch: bool,
    direct_timeline_is_empty: bool,
) -> bool {
    if !direct_timeline_is_empty {
        return false;
    }
    if snapshot_stale_after_switch {
        return true;
    }
    let Some(active_sid) = active_session_id else {
        return false;
    };
    if view_session_id == Some(active_sid) {
        agent_loading || timeline_load_in_flight
    } else if has_loaded_cached_session_view {
        false
    } else {
        selected_session_id == Some(active_sid) || agent_loading
    }
}

fn text(en: &'static str, zh_cn: &'static str, zh_tw: &'static str) -> &'static str {
    current_bot_locale().tr(en, zh_cn, zh_tw)
}

fn text_filled(
    en: &'static str,
    zh_cn: &'static str,
    zh_tw: &'static str,
    args: &[(&str, String)],
) -> String {
    current_bot_locale().tr_fmt(en, zh_cn, zh_tw, args)
}

const MAX_PREVIEW_BYTES: usize = 64 * 1024;
const MAX_BOT_TOPIC_DOC_BYTES: usize = 8 * 1024 * 1024;
const BOT_IDLE_THRESHOLD_MS: i64 = 30 * 24 * 60 * 60 * 1_000;

/// Active full-canvas NSH sub-view layered over the Bot Space center stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum BotNshSubView {
    CreateBot,
    MemoryDoc(BotDocEditorSnapshot),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DirectTimelineCacheKey {
    session_id: VibexSessionId,
    from_active_view: bool,
    timeline_revision: u64,
    items_len: usize,
    items_ptr: usize,
    first_id: Option<vibex_core::TimelineItemId>,
    last_id: Option<vibex_core::TimelineItemId>,
    last_sequence: Option<i64>,
}

impl DirectTimelineCacheKey {
    fn from_timeline(
        session_id: &VibexSessionId,
        from_active_view: bool,
        timeline: &vibex_desktop_model::TimelineModel,
    ) -> Self {
        Self {
            session_id: session_id.clone(),
            from_active_view,
            timeline_revision: timeline.revision,
            items_len: timeline.items.len(),
            items_ptr: timeline.items.as_ptr() as usize,
            first_id: timeline.items.first().map(|item| item.id.clone()),
            last_id: timeline.items.last().map(|item| item.id.clone()),
            last_sequence: timeline.items.last().map(|item| item.sequence),
        }
    }

    fn matches(
        &self,
        session_id: &VibexSessionId,
        from_active_view: bool,
        timeline: &vibex_desktop_model::TimelineModel,
    ) -> bool {
        self.from_active_view == from_active_view
            && self.timeline_revision == timeline.revision
            && self.items_len == timeline.items.len()
            && self.items_ptr == timeline.items.as_ptr() as usize
            && self.last_sequence == timeline.items.last().map(|item| item.sequence)
            && &self.session_id == session_id
            && self.first_id.as_ref() == timeline.items.first().map(|item| &item.id)
            && self.last_id.as_ref() == timeline.items.last().map(|item| &item.id)
    }
}

#[derive(Debug, Default)]
struct BotDirectTimelineCache {
    key: Option<DirectTimelineCacheKey>,
    items: SharedVec<vibex_core::TimelineItem>,
    empty_items: SharedVec<vibex_core::TimelineItem>,
    has_ui_surface: bool,
    latest_visible_preview: Option<(String, i64)>,
}

impl BotDirectTimelineCache {
    fn resolve(
        &mut self,
        target: Option<(&VibexSessionId, bool, &vibex_desktop_model::TimelineModel)>,
    ) -> (
        SharedVec<vibex_core::TimelineItem>,
        bool,
        Option<&(String, i64)>,
    ) {
        let Some((session_id, from_active_view, timeline)) = target else {
            self.key = None;
            self.has_ui_surface = false;
            self.latest_visible_preview = None;
            return (self.empty_items.clone(), false, None);
        };
        if timeline.items.is_empty() {
            self.key = None;
            self.has_ui_surface = false;
            self.latest_visible_preview = None;
            return (self.empty_items.clone(), false, None);
        }
        if self
            .key
            .as_ref()
            .is_some_and(|cached| cached.matches(session_id, from_active_view, timeline))
        {
            return (
                self.items.clone(),
                self.has_ui_surface,
                self.latest_visible_preview.as_ref(),
            );
        }
        let items = SharedVec::from_vec(timeline.items.clone());
        let has_ui_surface = timeline
            .items
            .iter()
            .any(|item| matches!(item.payload, TimelinePayload::UiSurface(_)));
        let latest_visible_preview = latest_visible_bot_timeline_preview(&timeline.items);
        self.key = Some(DirectTimelineCacheKey::from_timeline(
            session_id,
            from_active_view,
            timeline,
        ));
        self.items = items;
        self.has_ui_surface = has_ui_surface;
        self.latest_visible_preview = latest_visible_preview;
        (
            self.items.clone(),
            self.has_ui_surface,
            self.latest_visible_preview.as_ref(),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProviderProfileIconKey {
    id: vibex_core::ProviderProfileId,
    display_name: String,
    default_or_first_model: Option<String>,
}

fn provider_profile_default_or_first_model(
    profile: &vibex_core::ProviderProfileSummary,
) -> Option<&str> {
    profile
        .default_model
        .as_deref()
        .or_else(|| profile.configured_models.first().map(|m| m.id.as_str()))
}

fn provider_profiles_icon_keys_match(
    cached: &[ProviderProfileIconKey],
    live: &[vibex_core::ProviderProfileSummary],
) -> bool {
    cached.len() == live.len()
        && cached.iter().zip(live).all(|(c, p)| {
            c.id == p.id
                && c.display_name == p.display_name
                && c.default_or_first_model.as_deref() == provider_profile_default_or_first_model(p)
        })
}

fn option_arc_ptr_eq<T>(a: &Option<Arc<T>>, b: Option<&Arc<T>>) -> bool {
    match (a.as_ref(), b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

#[derive(Debug, Default)]
struct BotBrandIconCache {
    initialized: bool,
    catalog: Option<Arc<vibex_core::SessionRuntimeOptionCatalog>>,
    active_runtime: Option<SessionRuntimeSelection>,
    default_runtime: Option<SessionRuntimeSelection>,
    provider_profiles: Vec<ProviderProfileIconKey>,
    agent_icons: SharedMap<AgentId, BotBrandIcon>,
    model_icons: SharedMap<String, BotBrandIcon>,
    source_icons: SharedMap<String, BotBrandIcon>,
}

impl BotBrandIconCache {
    fn get_or_build(
        &mut self,
        catalog: Option<&Arc<vibex_core::SessionRuntimeOptionCatalog>>,
        active_runtime: Option<&SessionRuntimeSelection>,
        default_runtime: Option<&SessionRuntimeSelection>,
        runtime_provider_profiles: &[vibex_core::ProviderProfileSummary],
        build: impl FnOnce() -> (
            HashMap<AgentId, BotBrandIcon>,
            HashMap<String, BotBrandIcon>,
            HashMap<String, BotBrandIcon>,
        ),
    ) -> (
        SharedMap<AgentId, BotBrandIcon>,
        SharedMap<String, BotBrandIcon>,
        SharedMap<String, BotBrandIcon>,
    ) {
        if self.initialized
            && option_arc_ptr_eq(&self.catalog, catalog)
            && self.active_runtime.as_ref() == active_runtime
            && self.default_runtime.as_ref() == default_runtime
            && provider_profiles_icon_keys_match(&self.provider_profiles, runtime_provider_profiles)
        {
            return (
                self.agent_icons.clone(),
                self.model_icons.clone(),
                self.source_icons.clone(),
            );
        }

        let (agent_icons, model_icons, source_icons) = build();
        self.initialized = true;
        self.catalog = catalog.map(Arc::clone);
        self.active_runtime = active_runtime.cloned();
        self.default_runtime = default_runtime.cloned();
        self.provider_profiles = runtime_provider_profiles
            .iter()
            .map(|p| ProviderProfileIconKey {
                id: p.id.clone(),
                display_name: p.display_name.clone(),
                default_or_first_model: provider_profile_default_or_first_model(p)
                    .map(ToOwned::to_owned),
            })
            .collect();
        self.agent_icons = SharedMap::from_map(agent_icons);
        self.model_icons = SharedMap::from_map(model_icons);
        self.source_icons = SharedMap::from_map(source_icons);
        (
            self.agent_icons.clone(),
            self.model_icons.clone(),
            self.source_icons.clone(),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BotNshThemeOverridesCacheKey {
    is_dark: bool,
    interface_font_family: Option<String>,
    code_font_family: Option<String>,
    colors: [ThemeRgba; 18],
}

#[derive(Debug, Default)]
struct BotNshThemeOverridesCache {
    key: Option<BotNshThemeOverridesCacheKey>,
    json: Option<String>,
}

impl BotNshThemeOverridesCache {
    /// Returns `(json, json_changed)` while skipping all string formatting and
    /// JSON serialization whenever `(is_dark, font families, 18 theme colors)`
    /// are unchanged.
    fn get_or_build(
        &mut self,
        is_dark: bool,
        interface_font_family: Option<&str>,
        code_font_family: Option<&str>,
        colors: [ThemeRgba; 18],
        build_json: impl FnOnce() -> String,
    ) -> (&str, bool) {
        let hit = self.key.as_ref().is_some_and(|cached| {
            cached.is_dark == is_dark
                && cached.colors == colors
                && cached.interface_font_family.as_deref() == interface_font_family
                && cached.code_font_family.as_deref() == code_font_family
        });
        if hit && self.json.is_some() {
            return (self.json.as_deref().unwrap_or(""), false);
        }
        let next_json = build_json();
        let json_changed = self.json.as_deref() != Some(next_json.as_str());
        self.key = Some(BotNshThemeOverridesCacheKey {
            is_dark,
            interface_font_family: interface_font_family.map(ToOwned::to_owned),
            code_font_family: code_font_family.map(ToOwned::to_owned),
            colors,
        });
        if json_changed {
            self.json = Some(next_json);
        }
        (self.json.as_deref().unwrap_or(""), json_changed)
    }
}

#[derive(Debug, Default)]
struct BotNshProjectionCaches {
    direct_timeline: BotDirectTimelineCache,
    brand_icons: BotBrandIconCache,
    theme_overrides: BotNshThemeOverridesCache,
    projects: SharedVec<BotProjectChoice>,
    workspaces: SharedVec<BotWorkspaceChoice>,
    mention_sessions: SharedVec<BotMentionSessionChoice>,
}

fn sync_bot_nsh_host_composer_draft(host: &mut BotNshHostState, scope_key: &str, text: &str) {
    if let Some(last) = host.last_snapshot.as_mut() {
        let unchanged = if text.is_empty() {
            !last.composer_drafts.contains_key(scope_key)
        } else {
            last.composer_drafts.get(scope_key).map(String::as_str) == Some(text)
        };
        if !unchanged {
            let snap = Arc::make_mut(last);
            if text.is_empty() {
                snap.composer_drafts.remove(scope_key);
            } else {
                snap.composer_drafts
                    .insert(scope_key.to_string(), text.to_string());
            }
        }
    }
    host.bridge.update_latest_composer_draft(scope_key, text);
}

/// Live embedded `nsh_platform_gpui::AppView` state owned by one standalone
/// popped-out Bot session window.
pub(super) struct BotPopoutNshState {
    pub app_view: Entity<nsh_platform_gpui::AppView>,
    pub bridge: Arc<BotSpaceBridge>,
    pub _command_task: Task<()>,
    pub last_dark: bool,
    pub last_ui_scale: f32,
    pub last_font_scale: f32,
    pub last_nsh_locale: Option<nsh_core::platform::Locale>,
    pub last_snapshot: Option<Arc<BotSpaceSnapshot>>,
    pub last_snapshot_digest: Option<u64>,
    caches: BotNshProjectionCaches,
    pub revision: u64,
}

/// Live embedded `nsh_platform_gpui::AppView` state owned by `BotShellState`.
pub(super) struct BotNshHostState {
    pub sidebar_view: Entity<nsh_platform_gpui::AppView>,
    pub main_view: Entity<nsh_platform_gpui::AppView>,
    pub bridge: Arc<BotSpaceBridge>,
    pub _command_task: Task<()>,
    pub last_dark: bool,
    pub last_ui_scale: f32,
    pub last_font_scale: f32,
    pub last_nsh_locale: Option<nsh_core::platform::Locale>,
    pub last_font_table_generation: u64,
    pub last_theme_font_family: gpui::SharedString,
    pub last_theme_mono_font_family: gpui::SharedString,
    pub text_system_font_count: usize,
    pub last_snapshot: Option<Arc<BotSpaceSnapshot>>,
    caches: Option<BotNshProjectionCaches>,
    pub revision: u64,
    pub last_synced_frame_id: u64,
    pub paused: bool,
}

/// Extracts the latest user-visible preview text and timestamp from a direct
/// Bot session timeline, skipping system continuation triggers (routines,
/// scheduled tasks, repo steward events, worker wakes, greetings), non-final
/// agent messages, and `[[QUIET]]` replies.
fn latest_visible_bot_timeline_preview(
    items: &[vibex_core::TimelineItem],
) -> Option<(String, i64)> {
    items.iter().rev().find_map(|item| match &item.payload {
        TimelinePayload::AgentMessage(msg) if msg.is_final => {
            let preview = vibex_core::sanitize_bot_preview_text(&msg.text)?;
            Some((preview, item.timestamp_ms))
        }
        TimelinePayload::UserMessage(msg) if !vibex_core::is_hidden_system_user_message(msg) => {
            let preview = vibex_core::sanitize_bot_preview_text(&msg.text)?;
            Some((preview, item.timestamp_ms))
        }
        _ => None,
    })
}

impl VibexWorkbench {
    /// Initializes (once) and synchronizes both embedded NSH views (`sidebar_view`
    /// and `main_view`) against the latest workbench state, typography, scale,
    /// locale, and theme mode.
    fn ensure_bot_nsh_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let frame_id = self.bot_shell.nsh_render_frame_id;
        if frame_id != 0
            && self
                .bot_shell
                .nsh_host
                .as_ref()
                .is_some_and(|host| !host.paused && host.last_synced_frame_id == frame_id)
        {
            return;
        }
        self.maybe_drain_bot_composer_queue(cx);
        if self.bot_shell.live_platform_capabilities.is_none()
            && !self.bot_shell.live_capabilities_probing
            && !self.bot_shell.live_capabilities_attempted
            && self.backend.is_some()
        {
            self.refresh_bot_live_capabilities_from_ui(cx);
        }
        // On Linux, selecting a previously unloaded system font registers it
        // into GPUI's TextSystem at runtime. Recreating the embedded NSH host
        // refreshes GpuiTextEngine's cached font table so the new family resolves.
        // Guard the `all_font_names()` allocation behind the monotonic font
        // table generation and configured font family names so normal render
        // frames pay only an atomic load + two cheap SharedString checks.
        let font_table_generation = crate::platform::font_table_generation();
        let theme_font_family = cx.theme().font_family.clone();
        let theme_mono_font_family = cx.theme().mono_font_family.clone();
        let should_probe_font_count = self.bot_shell.nsh_host.as_ref().is_some_and(|host| {
            host.last_font_table_generation != font_table_generation
                || host.last_theme_font_family != theme_font_family
                || host.last_theme_mono_font_family != theme_mono_font_family
        });
        let mut probed_font_count = None;
        if should_probe_font_count {
            let text_system_font_count = cx.text_system().all_font_names().len();
            probed_font_count = Some(text_system_font_count);
            if self
                .bot_shell
                .nsh_host
                .as_ref()
                .is_some_and(|host| host.text_system_font_count != text_system_font_count)
            {
                self.stop_bot_nsh_host(cx);
            } else if let Some(host) = self.bot_shell.nsh_host.as_mut() {
                host.last_font_table_generation = font_table_generation;
                host.last_theme_font_family = theme_font_family.clone();
                host.last_theme_mono_font_family = theme_mono_font_family.clone();
            }
        }

        let mut caches = self
            .bot_shell
            .nsh_host
            .as_mut()
            .and_then(|host| host.caches.take())
            .unwrap_or_default();

        // Keep the active Direct Bot preview aligned with the loaded session
        // timeline using the cached timeline projection so unchanged frames do
        // not rescan `self.timeline.items` or allocate duplicate preview strings.
        let mut active_timeline_has_ui_surface = None;
        if let Some(BotSpaceTarget::Bot(bot_id)) = self.bot_shell.space_target.clone() {
            let active_sid = self.bot_shell.active_session_id_for_bot(&bot_id);
            if let Some(sid) = active_sid.as_ref()
                && self.view_session_id.as_ref() == Some(sid)
            {
                let (_, has_ui_surface, latest_preview) =
                    caches
                        .direct_timeline
                        .resolve(Some((sid, true, &self.timeline)));
                active_timeline_has_ui_surface = Some(has_ui_surface);
                if let Some((preview, ts)) = latest_preview {
                    if self.bot_shell.bot_previews.get(&bot_id).map(String::as_str)
                        != Some(preview.as_str())
                    {
                        self.bot_shell
                            .bot_previews
                            .insert(bot_id.clone(), preview.clone());
                    }
                    if *ts > 0
                        && self.bot_shell.bot_last_activity_ms.get(&bot_id).copied() != Some(*ts)
                    {
                        self.bot_shell
                            .bot_last_activity_ms
                            .insert(bot_id.clone(), *ts);
                    }
                } else if self
                    .bot_shell
                    .bot_previews
                    .get(&bot_id)
                    .is_some_and(|existing| {
                        vibex_core::sanitize_bot_preview_text(existing).is_none()
                    })
                {
                    self.bot_shell.bot_previews.remove(&bot_id);
                }
            } else if let Some(sid) = active_sid.as_ref()
                && let Some(view) = self.session_views.get(sid.as_str())
            {
                let (_, has_ui_surface, _) =
                    caches
                        .direct_timeline
                        .resolve(Some((sid, false, &view.timeline)));
                active_timeline_has_ui_surface = Some(has_ui_surface);
            }

            // Auto-populate the NSH workspace file browser when a Bot's home_dir arrives.
            if let Some(home_dir) = self
                .bot_shell
                .selected_memory
                .as_ref()
                .filter(|m| m.bot_id == bot_id)
                .map(|m| m.home_dir.clone())
                .filter(|dir| !dir.trim().is_empty())
            {
                let needs_scan = self.bot_shell.nsh_workspace_bot_id.as_ref() != Some(&bot_id)
                    || self.bot_shell.nsh_workspace_dir.is_empty();
                if needs_scan {
                    self.bot_shell.nsh_workspace_bot_id = Some(bot_id.clone());
                    self.bot_shell.nsh_workspace_dir = home_dir.clone();
                    self.bot_shell.nsh_file_preview = None;
                    if self.local_authority().is_some() {
                        self.bot_shell.nsh_workspace_files = list_nsh_workspace_dir(&home_dir);
                    } else {
                        self.bot_shell.nsh_workspace_files.clear();
                        self.load_nsh_workspace_files_remote(bot_id, None, home_dir, cx);
                    }
                }
            }
        }

        self.sync_bot_ui_surfaces_with_hint(cx, active_timeline_has_ui_surface);

        let is_dark = cx.theme().is_dark();
        let reduced_motion = crate::motion::reduced_motion(cx);
        let animations_paused =
            reduced_motion || crate::motion::pauses_while_inactive(!window.is_window_active());
        let mut snapshot = self.build_bot_space_snapshot_with_caches(&mut caches, cx);
        let ui_scale = snapshot.appearance.ui_scale();
        let font_scale = snapshot.appearance.font_scale();
        let nsh_locale = bot_locale_to_nsh_locale(snapshot.locale);
        let theme_override_colors = build_bot_nsh_theme_override_colors_key(cx);
        let (theme_overrides_json_ref, theme_overrides_changed) =
            caches.theme_overrides.get_or_build(
                is_dark,
                snapshot.appearance.interface_font_family.as_deref(),
                snapshot.appearance.code_font_family.as_deref(),
                theme_override_colors,
                || {
                    build_bot_nsh_theme_overrides_json_from_colors(
                        &snapshot.appearance,
                        &theme_override_colors,
                    )
                },
            );

        if self.bot_shell.nsh_host.is_none() {
            let text_system_font_count =
                probed_font_count.unwrap_or_else(|| cx.text_system().all_font_names().len());
            let theme_overrides_init = theme_overrides_json_ref.to_owned();
            snapshot.revision = 1;
            let initial = Arc::new(snapshot);
            let (bridge, mut command_rx) = BotSpaceBridge::new(Arc::clone(&initial));
            bridge.set_animations_paused(animations_paused);
            bridge.set_reduced_motion(reduced_motion);

            let appearance = if is_dark {
                nsh_platform_gpui::Appearance::Dark
            } else {
                nsh_platform_gpui::Appearance::Light
            };

            let sidebar_options = nsh_platform_gpui::AppOptions {
                inline_root: true,
                transparent: true,
                app_id: "ai.vibex.bot-sidebar".to_owned(),
                appearance: nsh_platform_gpui::Appearance::System,
                context: nsh_core::element::EngineContext::default().with(bridge.clone()),
                ..Default::default()
            };
            let sidebar_overrides = theme_overrides_init.clone();
            let sidebar_view = cx.new(|cx| {
                let view = nsh_platform_gpui::AppView::new(sidebar_options, window, cx);
                view.set_appearance(appearance, cx);
                let _ = view.set_theme_overrides(Some(&sidebar_overrides), cx);
                view.set_ui_scale(ui_scale, cx);
                view.set_font_scale(Some(font_scale), cx);
                view.set_locale(nsh_locale, cx);
                let mut root =
                    nsh_platform_gpui::Root::of::<BotSidebarRoot>().app_id("ai.vibex.bot-sidebar");
                if let Ok(tokens) = nsh_base::tokens_of(None) {
                    root = root.tokens(tokens);
                }
                view.load(nsh_platform_gpui::App::Rust(root));
                view
            });

            let main_options = nsh_platform_gpui::AppOptions {
                inline_root: true,
                transparent: true,
                app_id: "ai.vibex.bot-main".to_owned(),
                appearance: nsh_platform_gpui::Appearance::System,
                context: nsh_core::element::EngineContext::default().with(bridge.clone()),
                ..Default::default()
            };
            let main_overrides = theme_overrides_init;
            let canvas_factory = self.bot_shell.canvas_manager.component_factory();
            let main_view = cx.new(|cx| {
                let view = nsh_platform_gpui::AppView::new(main_options, window, cx);
                view.set_appearance(appearance, cx);
                let _ = view.set_theme_overrides(Some(&main_overrides), cx);
                view.set_ui_scale(ui_scale, cx);
                view.set_font_scale(Some(font_scale), cx);
                view.set_locale(nsh_locale, cx);
                view.register_component(BOT_HTML_CANVAS_COMPONENT, canvas_factory);
                let mut root =
                    nsh_platform_gpui::Root::of::<BotMainRoot>().app_id("ai.vibex.bot-main");
                if let Ok(tokens) = nsh_base::tokens_of(None) {
                    root = root.tokens(tokens);
                }
                view.load(nsh_platform_gpui::App::Rust(root));
                view
            });

            let command_task = cx.spawn(async move |this, cx| {
                while let Some(cmd) = command_rx.next().await {
                    let alive = this.update(cx, |this, cx| {
                        this.handle_bot_nsh_command(cmd, cx);
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            });

            self.bot_shell.nsh_host = Some(BotNshHostState {
                sidebar_view,
                main_view,
                bridge,
                _command_task: command_task,
                last_dark: is_dark,
                last_ui_scale: ui_scale,
                last_font_scale: font_scale,
                last_nsh_locale: nsh_locale,
                last_font_table_generation: font_table_generation,
                last_theme_font_family: theme_font_family,
                last_theme_mono_font_family: theme_mono_font_family,
                text_system_font_count,
                last_snapshot: Some(initial),
                caches: Some(caches),
                revision: 1,
                last_synced_frame_id: frame_id,
                paused: false,
            });
        } else if let Some(host) = self.bot_shell.nsh_host.as_mut() {
            host.paused = false;
            host.last_synced_frame_id = frame_id;
            host.bridge.set_animations_paused(animations_paused);
            host.bridge.set_reduced_motion(reduced_motion);
            if host.last_dark != is_dark {
                host.last_dark = is_dark;
                let appearance = if is_dark {
                    nsh_platform_gpui::Appearance::Dark
                } else {
                    nsh_platform_gpui::Appearance::Light
                };
                host.sidebar_view.update(cx, |v, cx| {
                    v.set_appearance(appearance, cx);
                });
                host.main_view.update(cx, |v, cx| {
                    v.set_appearance(appearance, cx);
                });
            }

            if theme_overrides_changed {
                let updated_overrides = theme_overrides_json_ref;
                host.sidebar_view.update(cx, |v, cx| {
                    let _ = v.set_theme_overrides(Some(updated_overrides), cx);
                });
                host.main_view.update(cx, |v, cx| {
                    let _ = v.set_theme_overrides(Some(updated_overrides), cx);
                });
            }

            if (host.last_ui_scale - ui_scale).abs() > 1e-4 {
                host.last_ui_scale = ui_scale;
                host.sidebar_view.update(cx, |v, cx| {
                    v.set_ui_scale(ui_scale, cx);
                });
                host.main_view.update(cx, |v, cx| {
                    v.set_ui_scale(ui_scale, cx);
                });
            }

            if (host.last_font_scale - font_scale).abs() > 1e-4 {
                host.last_font_scale = font_scale;
                host.sidebar_view.update(cx, |v, cx| {
                    v.set_font_scale(Some(font_scale), cx);
                });
                host.main_view.update(cx, |v, cx| {
                    v.set_font_scale(Some(font_scale), cx);
                });
            }

            if host.last_nsh_locale != nsh_locale {
                host.last_nsh_locale = nsh_locale;
                host.sidebar_view.update(cx, |v, cx| {
                    v.set_locale(nsh_locale, cx);
                });
                host.main_view.update(cx, |v, cx| {
                    v.set_locale(nsh_locale, cx);
                });
            }

            host.caches = Some(caches);

            let snapshot_changed = host
                .last_snapshot
                .as_deref()
                .is_none_or(|prev| !prev.content_eq(&snapshot));
            if snapshot_changed {
                host.revision = host.revision.saturating_add(1);
                snapshot.revision = host.revision;
                let next_snap = Arc::new(snapshot);
                host.last_snapshot = Some(Arc::clone(&next_snap));
                host.bridge.push_snapshot(next_snap);
            }
        }
    }

    /// Pauses the embedded NSH Bot Space views when Bot mode is temporarily
    /// inactive (for example when switching to the Projects tab) without tearing
    /// down their mounted surfaces, so switching back to Bots paints on frame 1
    /// with zero flash and preserves scroll/UI state while background animations
    /// stay completely idle.
    pub(super) fn pause_bot_nsh_host(&mut self) {
        if let Some(host) = self.bot_shell.nsh_host.as_mut()
            && !host.paused
        {
            host.paused = true;
            // Preserve any synchronous draft edits cached in the bridge so
            // switching away from Bots never drops un-drained keystrokes.
            self.bot_shell.composer_drafts = host.bridge.latest_snapshot().composer_drafts.clone();
            host.bridge
                .dismiss_overlays(vibex_bot_ui::OverlayDismissScope::All);
            host.bridge.set_animations_paused(true);
        }
    }

    /// Stops and tears down the embedded NSH Bot Space views (used when
    /// disabling Bot workspace or refreshing system fonts).
    pub(super) fn stop_bot_nsh_host(&mut self, cx: &mut Context<Self>) {
        if let Some(host) = self.bot_shell.nsh_host.take() {
            // Preserve any synchronous draft edits cached in the bridge before
            // tearing down the NSH host so switching away from Bots never drops
            // un-drained keystrokes.
            self.bot_shell.composer_drafts = host.bridge.latest_snapshot().composer_drafts.clone();
            host.bridge.set_animations_paused(true);
            host.sidebar_view.read(cx).stop();
            host.main_view.read(cx).stop();
        }
    }

    /// Renders the NSH Bot sidebar inside the desktop's existing left sidebar,
    /// directly beneath the `Projects | Bots` tab bar.
    pub(super) fn render_bot_nsh_sidebar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.ensure_bot_nsh_host(window, cx);
        let (sidebar_view, sidebar_bridge) = {
            let host = self
                .bot_shell
                .nsh_host
                .as_ref()
                .expect("nsh_host initialized");
            (host.sidebar_view.clone(), host.bridge.clone())
        };

        let transparent_plate = self.sidebar_uses_transparent_desk_plate();

        div()
            .id("bot-nsh-sidebar")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .when(!transparent_plate, |this| this.bg(cx.theme().sidebar))
            .child(
                gpui::canvas(
                    move |bounds, _window, _cx| {
                        sidebar_bridge.set_sidebar_origin_y_px(f32::from(bounds.origin.y));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(sidebar_view.cached(gpui::StyleRefinement::default().size_full()))
            .into_any_element()
    }

    pub(super) fn create_bot_popout_nsh_state(
        &mut self,
        target: &super::session_popout::SessionPopoutTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> BotPopoutNshState {
        let mut caches = BotNshProjectionCaches::default();
        let is_dark = cx.theme().is_dark();
        let reduced_motion = crate::motion::reduced_motion(cx);
        let animations_paused =
            reduced_motion || crate::motion::pauses_while_inactive(!window.is_window_active());
        let mut snapshot = self.build_bot_space_snapshot_inner(Some(target), &mut caches, cx);
        let ui_scale = snapshot.appearance.ui_scale();
        let font_scale = snapshot.appearance.font_scale();
        let nsh_locale = bot_locale_to_nsh_locale(snapshot.locale);
        let theme_override_colors = build_bot_nsh_theme_override_colors_key(cx);
        let (theme_overrides_json_ref, _) = caches.theme_overrides.get_or_build(
            is_dark,
            snapshot.appearance.interface_font_family.as_deref(),
            snapshot.appearance.code_font_family.as_deref(),
            theme_override_colors,
            || {
                build_bot_nsh_theme_overrides_json_from_colors(
                    &snapshot.appearance,
                    &theme_override_colors,
                )
            },
        );
        let theme_overrides_init = theme_overrides_json_ref.to_owned();
        snapshot.revision = 1;
        let initial = Arc::new(snapshot);
        let (bridge, mut command_rx) = BotSpaceBridge::new(Arc::clone(&initial));
        bridge.set_animations_paused(animations_paused);
        bridge.set_reduced_motion(reduced_motion);

        let appearance = if is_dark {
            nsh_platform_gpui::Appearance::Dark
        } else {
            nsh_platform_gpui::Appearance::Light
        };
        let app_id = format!("ai.vibex.bot-popout.{}", target.stable_key());
        let options = nsh_platform_gpui::AppOptions {
            inline_root: true,
            transparent: true,
            app_id: app_id.clone(),
            appearance: nsh_platform_gpui::Appearance::System,
            context: nsh_core::element::EngineContext::default().with(bridge.clone()),
            ..Default::default()
        };
        let canvas_factory = self.bot_shell.canvas_manager.component_factory();
        let app_view = cx.new(|cx| {
            let view = nsh_platform_gpui::AppView::new(options, window, cx);
            view.set_appearance(appearance, cx);
            let _ = view.set_theme_overrides(Some(&theme_overrides_init), cx);
            view.set_ui_scale(ui_scale, cx);
            view.set_font_scale(Some(font_scale), cx);
            view.set_locale(nsh_locale, cx);
            view.register_component(BOT_HTML_CANVAS_COMPONENT, canvas_factory);
            let mut root = nsh_platform_gpui::Root::of::<BotMainRoot>().app_id(app_id);
            if let Ok(tokens) = nsh_base::tokens_of(None) {
                root = root.tokens(tokens);
            }
            view.load(nsh_platform_gpui::App::Rust(root));
            view
        });

        let mut tracked_target = target.clone();
        let command_task = cx.spawn(async move |this, cx| {
            while let Some(cmd) = command_rx.next().await {
                let alive = this.update(cx, |this, cx| {
                    if let BotSpaceCommand::SelectBotTopic {
                        ref bot_id,
                        ref session_id,
                    } = cmd
                        && matches!(
                            &tracked_target,
                            super::session_popout::SessionPopoutTarget::BotDirect {
                                bot_id: cur_bot,
                                ..
                            } if cur_bot == bot_id
                        )
                    {
                        let old = tracked_target.clone();
                        this.rekey_bot_popout_topic(&old, bot_id.clone(), session_id.clone(), cx);
                        tracked_target = super::session_popout::SessionPopoutTarget::BotDirect {
                            bot_id: bot_id.clone(),
                            session_id: Some(session_id.clone()),
                        };
                        cx.notify();
                        return;
                    }
                    this.handle_bot_nsh_command(cmd, cx);
                });
                if alive.is_err() {
                    break;
                }
            }
        });

        let initial_digest = self.popout_observation_digest(target, cx);
        BotPopoutNshState {
            app_view,
            bridge,
            _command_task: command_task,
            last_dark: is_dark,
            last_ui_scale: ui_scale,
            last_font_scale: font_scale,
            last_nsh_locale: nsh_locale,
            last_snapshot: Some(initial),
            last_snapshot_digest: Some(initial_digest),
            caches,
            revision: 1,
        }
    }

    pub(super) fn sync_bot_popout_nsh_state(
        &mut self,
        target: &super::session_popout::SessionPopoutTarget,
        state: &mut BotPopoutNshState,
        snapshot_digest: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_dark = cx.theme().is_dark();
        let reduced_motion = crate::motion::reduced_motion(cx);
        let animations_paused =
            reduced_motion || crate::motion::pauses_while_inactive(!window.is_window_active());
        state.bridge.set_animations_paused(animations_paused);
        state.bridge.set_reduced_motion(reduced_motion);

        // Reuse the cached `Arc<BotSpaceSnapshot>` without rebuilding when the
        // target-scoped pop-out digest and dark-mode bit are unchanged (e.g.
        // window focus, blur, or resize repaints).
        if state.last_snapshot_digest == Some(snapshot_digest)
            && state.last_dark == is_dark
            && state.last_snapshot.is_some()
        {
            return;
        }

        self.maybe_drain_bot_composer_queue(cx);

        let mut snapshot = self.build_bot_space_snapshot_inner(Some(target), &mut state.caches, cx);
        let ui_scale = snapshot.appearance.ui_scale();
        let font_scale = snapshot.appearance.font_scale();
        let nsh_locale = bot_locale_to_nsh_locale(snapshot.locale);
        let theme_override_colors = build_bot_nsh_theme_override_colors_key(cx);
        let (theme_overrides_json_ref, theme_overrides_changed) =
            state.caches.theme_overrides.get_or_build(
                is_dark,
                snapshot.appearance.interface_font_family.as_deref(),
                snapshot.appearance.code_font_family.as_deref(),
                theme_override_colors,
                || {
                    build_bot_nsh_theme_overrides_json_from_colors(
                        &snapshot.appearance,
                        &theme_override_colors,
                    )
                },
            );

        if state.last_dark != is_dark {
            state.last_dark = is_dark;
            let appearance = if is_dark {
                nsh_platform_gpui::Appearance::Dark
            } else {
                nsh_platform_gpui::Appearance::Light
            };
            state.app_view.update(cx, |v, cx| {
                v.set_appearance(appearance, cx);
            });
        }
        if theme_overrides_changed {
            let updated_overrides = theme_overrides_json_ref.to_owned();
            state.app_view.update(cx, |v, cx| {
                let _ = v.set_theme_overrides(Some(&updated_overrides), cx);
            });
        }
        if (state.last_ui_scale - ui_scale).abs() > 1e-4 {
            state.last_ui_scale = ui_scale;
            state.app_view.update(cx, |v, cx| {
                v.set_ui_scale(ui_scale, cx);
            });
        }
        if (state.last_font_scale - font_scale).abs() > 1e-4 {
            state.last_font_scale = font_scale;
            state.app_view.update(cx, |v, cx| {
                v.set_font_scale(Some(font_scale), cx);
            });
        }
        if state.last_nsh_locale != nsh_locale {
            state.last_nsh_locale = nsh_locale;
            state.app_view.update(cx, |v, cx| {
                v.set_locale(nsh_locale, cx);
            });
        }

        let snapshot_changed = state
            .last_snapshot
            .as_deref()
            .is_none_or(|prev| !prev.content_eq(&snapshot));
        if snapshot_changed {
            state.revision = state.revision.saturating_add(1);
            snapshot.revision = state.revision;
            let next_snap = Arc::new(snapshot);
            state.last_snapshot = Some(Arc::clone(&next_snap));
            state.bridge.push_snapshot(next_snap);
        }
        state.last_snapshot_digest = Some(self.popout_observation_digest(target, cx));
    }

    /// Renders the NSH Bot main stage (`Chat / Group / Studio / Editor` + optional
    /// right inspector, without any duplicate left sidebar) inside the desktop's
    /// center workbench column.
    pub(super) fn render_bot_nsh_main(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(popout_target) = self.current_bot_space_popout_target()
            && self.session_popouts.is_open(&popout_target)
        {
            return self.render_popped_out_session_placeholder(popout_target, cx);
        }
        self.ensure_bot_nsh_host(window, cx);
        self.ensure_bot_device_event_bridges(window, cx);
        let (main_view, main_bridge) = {
            let host = self
                .bot_shell
                .nsh_host
                .as_ref()
                .expect("nsh_host initialized");
            (host.main_view.clone(), host.bridge.clone())
        };
        let viewport_w: f32 = window.viewport_size().width.into();
        let side_fullscreen = self.bot_stage_is_effective_fullscreen(viewport_w);
        let side_canvas = self.render_bot_live_stage(window, cx);
        let container_width_slot = self.bot_shell.stage_manager.container_width_px.clone();

        let stage_geom_slot = self.bot_shell.nsh_main_stage_geometry.clone();
        let main_stage_with_probe = div()
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(
                gpui::canvas(
                    move |bounds, window, _cx| {
                        main_bridge.set_main_origin_y_px(f32::from(bounds.origin.y));
                        stage_geom_slot.set(Some((bounds, window.window_bounds().get_bounds())));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(main_view.cached(gpui::StyleRefinement::default().size_full()));

        let stage_content: AnyElement = if side_fullscreen && let Some(panel) = side_canvas {
            panel
        } else if let Some(panel) = side_canvas {
            h_flex()
                .items_stretch()
                .size_full()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_hidden()
                        .child(main_stage_with_probe),
                )
                .child(panel)
                .into_any_element()
        } else {
            main_stage_with_probe.into_any_element()
        };

        div()
            .id("bot-nsh-main")
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(cx.theme().background)
            .when(self.bot_shell.stage_manager.resize_drag.is_some(), |el| {
                el.cursor_col_resize()
            })
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_bot_stage_resize(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_bot_stage_resize(cx)),
            )
            .child(
                gpui::canvas(
                    move |bounds, _, _| {
                        container_width_slot.set(f32::from(bounds.size.width));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                let mods = &event.keystroke.modifiers;
                if this.attachment_image_preview.is_some()
                    && !mods.platform
                    && !mods.control
                    && !mods.alt
                    && event.keystroke.key.eq_ignore_ascii_case("escape")
                {
                    this.close_attachment_preview(cx);
                    cx.stop_propagation();
                    return;
                }
                let primary_mod = mods.platform || mods.control;
                if primary_mod
                    && !mods.alt
                    && !mods.shift
                    && event.keystroke.key.eq_ignore_ascii_case("v")
                    && let Some(scope_key) = this.active_bot_composer_scope_key()
                    && this.paste_bot_composer_clipboard(&scope_key, cx)
                {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
                if let Some(scope_key) = this.active_bot_composer_scope_key() {
                    let mut staged = false;
                    for path in paths.paths() {
                        staged |= this.stage_bot_composer_path(&scope_key, path, None);
                    }
                    if staged {
                        cx.notify();
                    }
                }
            }))
            .child(stage_content)
            .into_any_element()
    }

    /// Copies the active Bot chat bubble text selection to the system clipboard
    /// when no modal overlay is active and no NSH text input holds a non-empty
    /// text selection of its own.
    pub(super) fn copy_active_bot_bubble_selection(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.is_bot_stage_open()
            || self.command_palette_open
            || self.settings_open
            || self.runtime_manager_open
            || self.conversation_find_open
            || self.onboarding.open
            || self.attachment_image_preview.is_some()
            || self.pasted_text_preview.is_some()
            || self.bot_shell.nsh_idle_review_open
            || window.has_active_dialog(cx)
            || window.has_active_sheet(cx)
        {
            return false;
        }
        let Some(host) = self.bot_shell.nsh_host.as_ref() else {
            return false;
        };
        let Some(selected) = host.bridge.active_bubble_selection() else {
            return false;
        };
        let main_input_has_selection = host.main_view.update(cx, |view, cx| {
            view.selected_text_range(false, window, cx)
                .is_some_and(|sel| !sel.range.is_empty())
        });
        if main_input_has_selection {
            return false;
        }
        let sidebar_input_has_selection = host.sidebar_view.update(cx, |view, cx| {
            view.selected_text_range(false, window, cx)
                .is_some_and(|sel| !sel.range.is_empty())
        });
        if sidebar_input_has_selection {
            return false;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(selected));
        true
    }

    fn default_new_bot_runtime_fallback(&self) -> Option<SessionRuntimeSelection> {
        self.new_session_runtime_selection.clone().or_else(|| {
            self.runtime_catalog.as_ref().and_then(|catalog| {
                catalog
                    .options
                    .iter()
                    .find(|opt| opt.availability == RuntimeOptionAvailability::Available)
                    .or_else(|| catalog.options.first())
                    .map(|opt| {
                        vibex_bot_ui::runtime_picker::build_selection_for_option_with_agent_default(
                            opt,
                            None,
                            self.ui_state
                                .composer
                                .runtime_selections_by_agent
                                .get(&opt.selection.agent_id),
                        )
                    })
            })
        })
    }

    fn active_bot_runtime_state_for(
        &self,
        bot: &BotRecord,
    ) -> Option<AgentSessionRuntimeSelectionState> {
        let active_sid = self.bot_shell.active_session_id_for_bot(&bot.id)?;
        if self.view_session_id.as_ref() == Some(&active_sid) {
            self.runtime_selection.clone()
        } else {
            self.session_views
                .get(active_sid.as_str())
                .and_then(|view| view.runtime_selection.clone())
        }
    }

    fn resolve_active_bot_runtime(&self, bot_id: &BotId) -> Option<SessionRuntimeSelection> {
        if let Some(optimistic) = self.bot_shell.optimistic_bot_runtimes.get(bot_id) {
            return Some(optimistic.clone());
        }
        let bot = self.bot_shell.bots.iter().find(|b| &b.id == bot_id);
        if let Some(active_sid) = self.bot_shell.active_session_id_for_bot(bot_id)
            && let Some(selection) = self.runtime_selection_for_session(&active_sid)
        {
            return Some(selection);
        }
        bot.and_then(|b| b.default_runtime.clone())
            .or_else(|| self.default_new_bot_runtime_fallback())
    }

    fn build_bot_space_appearance(&self, cx: &Context<Self>) -> BotSpaceAppearance {
        let app = &self.ui_state.appearance;
        let theme = cx.theme();
        let interface_font_family = resolve_nsh_interface_font_family(theme.font_family.as_ref());
        let code_font_family = resolve_nsh_code_font_family(theme.mono_font_family.as_ref());
        let content_max_width_px =
            super::session_content_max_width(self.ui_state.session.content_width);
        let command_enter_to_send = matches!(
            self.ui_state.composer.message_send_key,
            vibex_desktop_model::MessageSendKey::CommandEnter
        );

        BotSpaceAppearance {
            interface_font_family,
            interface_font_size_px: app.interface_font.size,
            interface_font_weight: app.interface_font.weight,
            code_font_family,
            code_font_size_px: app.code_font.size,
            code_font_weight: app.code_font.weight,
            window_scale_percent: app.window_scale_percent,
            reduced_motion: crate::motion::reduced_motion(cx),
            high_contrast: app.high_contrast,
            content_max_width_px,
            command_enter_to_send,
            message_reactions_enabled: self.ui_state.message_reactions.enabled,
            intelligent_ui_mode: self.ui_state.session.intelligent_ui_mode,
            inline_code_highlight_enabled: self.ui_state.session.inline_code_highlight_enabled,
        }
    }

    fn resolve_bot_projects_cached(
        &self,
        cache: &mut SharedVec<BotProjectChoice>,
    ) -> SharedVec<BotProjectChoice> {
        let mut refs: Vec<&vibex_core::ProjectRecord> = Vec::new();
        for (project, workspace) in &self.workspaces {
            if self.is_bot_home_workspace_record(workspace) {
                continue;
            }
            if !refs.iter().any(|existing| existing.id == project.id) {
                refs.push(project);
            }
        }
        if cache.len() == refs.len()
            && cache.iter().zip(&refs).all(|(cached, project)| {
                cached.id == project.id
                    && cached.name == project.name
                    && cached.root_path == project.root_path
            })
        {
            return cache.clone();
        }
        let next = SharedVec::from_vec(
            refs.into_iter()
                .map(|p| BotProjectChoice {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    root_path: p.root_path.clone(),
                })
                .collect(),
        );
        *cache = next;
        cache.clone()
    }

    fn resolve_bot_workspaces_cached(
        &self,
        cache: &mut SharedVec<BotWorkspaceChoice>,
    ) -> SharedVec<BotWorkspaceChoice> {
        let mut idx = 0usize;
        let mut all_match = true;
        for (project, ws) in &self.workspaces {
            if self.is_bot_home_workspace_record(ws)
                || self.bot_shell.bot_owned_workspace_ids.contains(&ws.id)
            {
                continue;
            }
            let label = Path::new(&ws.root_path)
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|name| *name != project.name)
                .unwrap_or("");
            if !cache.get(idx).is_some_and(|cached| {
                cached.workspace_id == ws.id
                    && cached.project_id == project.id
                    && cached.project_name == project.name
                    && cached.label == label
                    && cached.root_path == ws.root_path
            }) {
                all_match = false;
                break;
            }
            idx += 1;
        }
        if all_match && idx == cache.len() {
            return cache.clone();
        }
        let next = SharedVec::from_vec(
            self.workspaces
                .iter()
                .filter(|(_, ws)| {
                    !self.is_bot_home_workspace_record(ws)
                        && !self.bot_shell.bot_owned_workspace_ids.contains(&ws.id)
                })
                .map(|(project, ws)| {
                    let label = Path::new(&ws.root_path)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .filter(|name| *name != project.name)
                        .map(ToString::to_string)
                        .unwrap_or_default();
                    BotWorkspaceChoice {
                        workspace_id: ws.id.clone(),
                        project_id: project.id.clone(),
                        project_name: project.name.clone(),
                        label,
                        root_path: ws.root_path.clone(),
                    }
                })
                .collect(),
        );
        *cache = next;
        cache.clone()
    }

    fn resolve_bot_mention_sessions_cached(
        &self,
        projects: &[BotProjectChoice],
        cache: &mut SharedVec<BotMentionSessionChoice>,
    ) -> SharedVec<BotMentionSessionChoice> {
        let mut project_names: HashMap<&ProjectId, &str> =
            HashMap::with_capacity(projects.len() + self.workspaces.len());
        for p in projects {
            project_names.insert(&p.id, p.name.as_str());
        }
        for (p, _) in &self.workspaces {
            project_names.entry(&p.id).or_insert(p.name.as_str());
        }
        let mut candidates: Vec<(&AgentSession, &str, i64)> = self
            .sessions
            .iter()
            .filter(|s| {
                s.deleted_at_ms.is_none()
                    && s.archived_at_ms.is_none()
                    && !self.is_bot_session_record(s)
            })
            .map(|s| {
                let project_name = project_names.get(&s.project_id).copied().unwrap_or("");
                let updated_at_ms = s.last_message_at_ms.max(s.updated_at_ms);
                (s, project_name, updated_at_ms)
            })
            .collect();
        candidates.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.title.cmp(&b.0.title)));
        candidates.truncate(40);

        if cache.len() == candidates.len()
            && cache.iter().zip(&candidates).all(
                |(cached, (session, project_name, updated_at_ms))| {
                    cached.id == session.id
                        && cached.title == session.title
                        && cached.project_name == *project_name
                        && cached.state == session.state
                        && cached.updated_at_ms == *updated_at_ms
                },
            )
        {
            return cache.clone();
        }

        let next = SharedVec::from_vec(
            candidates
                .into_iter()
                .map(|(s, project_name, updated_at_ms)| BotMentionSessionChoice {
                    id: s.id.clone(),
                    title: s.title.clone(),
                    project_name: project_name.to_string(),
                    state: s.state,
                    updated_at_ms,
                })
                .collect(),
        );
        *cache = next;
        cache.clone()
    }

    fn build_bot_space_snapshot_with_caches(
        &self,
        caches: &mut BotNshProjectionCaches,
        cx: &Context<Self>,
    ) -> BotSpaceSnapshot {
        self.build_bot_space_snapshot_inner(None, caches, cx)
    }

    fn build_bot_space_snapshot_inner(
        &self,
        popout_override: Option<&super::session_popout::SessionPopoutTarget>,
        caches: &mut BotNshProjectionCaches,
        cx: &Context<Self>,
    ) -> BotSpaceSnapshot {
        let locale = current_bot_locale();
        let dark_mode = cx.theme().is_dark();
        let theme_palette = Some(build_bot_theme_palette(
            cx,
            self.ui_state.appearance.sidebar_frosted_glass,
        ));
        let appearance = self.build_bot_space_appearance(cx);
        let host_label = self.bot_host_label();
        let host_offline = self.bot_host_is_offline();
        let all_paused = !self.bot_shell.bots.is_empty()
            && self
                .bot_shell
                .bots
                .iter()
                .filter(|b| b.archived_at_ms.is_none())
                .all(|b| b.paused);

        let active_bot_sidebar = self
            .ui_state
            .bot_sidebar
            .state_for(self.ui_state.sidebar.active_authority());
        let sort_mode = bot_sidebar_sort_from_model(self.ui_state.bot_sidebar.sort_mode);
        let topic_sort_mode = bot_topic_sort_from_model(self.ui_state.bot_sidebar.topic_sort_mode);
        let bot_order: Vec<BotId> = active_bot_sidebar
            .bot_order
            .iter()
            .filter_map(|bid| BotId::parse(bid).ok())
            .collect();
        let pinned_keys = active_bot_sidebar.pinned_keys;
        let custom_groups: Vec<BotSidebarGroup> = active_bot_sidebar
            .groups
            .iter()
            .map(|g| BotSidebarGroup {
                id: g.id.clone(),
                name: g.name.clone(),
                collapsed: g.collapsed,
            })
            .collect();
        let bot_group_assignments: HashMap<BotId, String> = active_bot_sidebar
            .bot_group_assignments
            .iter()
            .filter_map(|(bid, gid)| BotId::parse(bid).ok().map(|id| (id, gid.clone())))
            .collect();
        let bot_tags: HashMap<BotId, String> = active_bot_sidebar
            .bot_tags
            .iter()
            .filter_map(|(bid, tag)| BotId::parse(bid).ok().map(|id| (id, tag.clone())))
            .collect();

        let popout_mode = popout_override.is_some();
        let (target, doc_editor, active_bot_id, popout_direct_session_override) =
            if let Some(override_target) = popout_override {
                match override_target {
                    super::session_popout::SessionPopoutTarget::BotDirect {
                        bot_id,
                        session_id,
                    } => (
                        BotSpaceViewTarget::Bot(bot_id.clone()),
                        None,
                        Some(bot_id.clone()),
                        session_id.clone(),
                    ),
                    super::session_popout::SessionPopoutTarget::BotRoom { room_id } => {
                        (BotSpaceViewTarget::Room(room_id.clone()), None, None, None)
                    }
                    super::session_popout::SessionPopoutTarget::BotPeer {
                        instance_id,
                        bot_id,
                    } => (
                        BotSpaceViewTarget::PeerBot {
                            instance_id: instance_id.clone(),
                            bot_id: bot_id.clone(),
                        },
                        None,
                        None,
                        None,
                    ),
                    super::session_popout::SessionPopoutTarget::ProjectSession(_) => {
                        (BotSpaceViewTarget::None, None, None, None)
                    }
                }
            } else {
                let base_target = match self.bot_shell.space_target.as_ref() {
                    Some(BotSpaceTarget::Bot(id)) => BotSpaceViewTarget::Bot(id.clone()),
                    Some(BotSpaceTarget::Room(id)) => BotSpaceViewTarget::Room(id.clone()),
                    Some(BotSpaceTarget::PeerBot {
                        instance_id,
                        bot_id,
                    }) => BotSpaceViewTarget::PeerBot {
                        instance_id: instance_id.clone(),
                        bot_id: bot_id.clone(),
                    },
                    Some(BotSpaceTarget::NewGroup) => BotSpaceViewTarget::NewGroup,
                    None => BotSpaceViewTarget::None,
                };
                let (target, doc_editor) = match self.bot_shell.nsh_subview.as_ref() {
                    Some(BotNshSubView::CreateBot) => (BotSpaceViewTarget::CreateBot, None),
                    Some(BotNshSubView::MemoryDoc(editor)) => (base_target, Some(editor.clone())),
                    None => (base_target, None),
                };
                let active_bot_id = match &self.bot_shell.space_target {
                    Some(BotSpaceTarget::Bot(id)) => Some(id.clone()),
                    _ => self.bot_shell.selected_bot_id.clone(),
                };
                (target, doc_editor, active_bot_id, None)
            };

        let active_bot = active_bot_id
            .as_ref()
            .and_then(|id| self.bot_shell.bots.iter().find(|b| &b.id == id));

        let active_session_id = popout_direct_session_override.or_else(|| {
            active_bot.and_then(|bot| self.bot_shell.active_session_id_for_bot(&bot.id))
        });

        let (
            direct_timeline,
            direct_timeline_has_ui_surface,
            direct_timeline_loading,
            direct_timeline_has_older,
            direct_timeline_loading_older,
        ) = if let Some(active_sid) = active_session_id.as_ref() {
            let has_loaded_cached_view = self
                .session_views
                .get(active_sid.as_str())
                .is_some_and(|view| view.timeline.session_id.as_ref() == Some(active_sid));
            let timeline_load_in_flight = self.view_session_id.as_ref() == Some(active_sid)
                && self.timeline.session_id.as_ref() != Some(active_sid)
                && (self.timeline_load_updates.upgrade().is_some()
                    || self.session_group_view_loads.contains(active_sid.as_str()));
            let (timeline_target, has_older, older_in_flight) =
                if self.view_session_id.as_ref() == Some(active_sid) {
                    (
                        Some((active_sid, true, &self.timeline)),
                        self.timeline_has_older,
                        self.timeline_older_in_flight > 0,
                    )
                } else if let Some(view) = self.session_views.get(active_sid.as_str()) {
                    (
                        Some((active_sid, false, &view.timeline)),
                        view.timeline_has_older,
                        view.timeline_older_in_flight > 0,
                    )
                } else {
                    (None, false, false)
                };
            let (items, has_ui_surface, _) = caches.direct_timeline.resolve(timeline_target);
            let loading = is_direct_timeline_loading(
                Some(active_sid),
                self.view_session_id.as_ref(),
                self.selected_session_id.as_ref(),
                has_loaded_cached_view,
                self.agent_loading,
                timeline_load_in_flight,
                self.bot_shell.snapshot_stale_after_switch,
                items.is_empty(),
            );
            (items, has_ui_surface, loading, has_older, older_in_flight)
        } else {
            let (items, _, _) = caches.direct_timeline.resolve(None);
            let loading = is_direct_timeline_loading(
                None,
                self.view_session_id.as_ref(),
                self.selected_session_id.as_ref(),
                false,
                self.agent_loading,
                false,
                self.bot_shell.snapshot_stale_after_switch,
                items.is_empty(),
            );
            (items, false, loading, false, false)
        };

        let mut ui_surface_snapshots: BTreeMap<String, BotUiSurfaceSnapshotState> = BTreeMap::new();
        if direct_timeline_has_ui_surface {
            for item in &direct_timeline {
                if let TimelinePayload::UiSurface(surface) = &item.payload
                    && matches!(surface.mode, UiSurfaceMode::Html | UiSurfaceMode::McpApp)
                {
                    let key = format!("{}:{}", surface.surface_id, surface.revision);
                    if let Some(entry) = self.ui_surface_snapshots.get(&key) {
                        let projected = match entry {
                            super::ui_surface_card::UiSurfaceSnapshotEntry::Loading => {
                                BotUiSurfaceSnapshotState::Loading
                            }
                            super::ui_surface_card::UiSurfaceSnapshotEntry::Ready {
                                cache_path: Some(path),
                                width,
                                height,
                                ..
                            } => BotUiSurfaceSnapshotState::Ready {
                                path: path.clone(),
                                width: *width,
                                height: *height,
                            },
                            super::ui_surface_card::UiSurfaceSnapshotEntry::Ready {
                                cache_path: None,
                                ..
                            }
                            | super::ui_surface_card::UiSurfaceSnapshotEntry::Failed => {
                                BotUiSurfaceSnapshotState::Failed
                            }
                        };
                        ui_surface_snapshots.insert(key, projected);
                    }
                }
            }
        }
        let ui_surface_inline_states = active_session_id
            .as_ref()
            .map(|sid| self.bot_shell.canvas_manager.inline_states_for_session(sid))
            .unwrap_or_default();
        let inline_canvas_capable = self.can_host_bot_inline_canvas(cx);
        let active_canvas_surface_id = self.bot_shell.canvas_manager.active_side_surface_id();

        let direct_offers = active_bot
            .map(|bot| self.build_inline_offer_cards(bot))
            .unwrap_or_default();

        let direct_memory = self
            .bot_shell
            .selected_memory
            .as_ref()
            .filter(|m| active_bot_id.as_ref() == Some(&m.bot_id))
            .cloned();

        let direct_routines =
            if active_bot_id.is_some() && self.bot_shell.selected_bot_id == active_bot_id {
                self.bot_shell.selected_routines.clone()
            } else {
                Vec::new()
            };

        let direct_routine_runs =
            if active_bot_id.is_some() && self.bot_shell.selected_bot_id == active_bot_id {
                self.bot_shell.selected_routine_runs.clone()
            } else {
                HashMap::new()
            };

        let direct_dream_report = self
            .bot_shell
            .selected_dream_report
            .as_ref()
            .filter(|r| active_bot_id.as_ref() == Some(&r.bot_id))
            .cloned();

        let direct_suggestions =
            if active_bot_id.is_some() && self.bot_shell.selected_bot_id == active_bot_id {
                self.bot_shell.selected_suggestions.clone()
            } else {
                Vec::new()
            };

        let direct_today_digest = self
            .bot_shell
            .selected_today_digest
            .as_ref()
            .filter(|d| d.bot_id.as_ref() == active_bot_id.as_ref())
            .cloned();

        let direct_closed_items_loaded =
            active_bot_id.is_some() && self.bot_shell.selected_closed_items_bot_id == active_bot_id;
        let direct_closed_items = if direct_closed_items_loaded {
            self.bot_shell.selected_closed_items.clone()
        } else {
            Vec::new()
        };

        let direct_btw = active_session_id
            .as_ref()
            .and_then(|sid| self.bot_shell.selected_btw_by_session.get(sid))
            .filter(|b| active_bot_id.as_ref() == Some(&b.bot_id))
            .cloned();

        let projects = self.resolve_bot_projects_cached(&mut caches.projects);
        let workspaces = self.resolve_bot_workspaces_cached(&mut caches.workspaces);

        let idle_bots = collect_idle_bot_candidates(
            &self.bot_shell.bots,
            &self.bot_shell.statuses,
            &self.bot_shell.dismissed_idle_bot_ids,
            unix_timestamp_ms(),
        );

        let runtime_catalog = self.runtime_catalog.clone();
        let default_new_bot_runtime = self.default_new_bot_runtime_fallback();
        let active_bot_runtime =
            active_bot.and_then(|bot| self.resolve_active_bot_runtime(&bot.id));
        let active_bot_runtime_state =
            active_bot.and_then(|bot| self.active_bot_runtime_state_for(bot));
        let (runtime_agent_icons, runtime_model_icons, runtime_source_icons) =
            caches.brand_icons.get_or_build(
                runtime_catalog.as_ref(),
                active_bot_runtime.as_ref(),
                default_new_bot_runtime.as_ref(),
                &self.runtime_provider_profiles,
                || {
                    self.collect_bot_runtime_brand_icons(
                        runtime_catalog.as_deref(),
                        active_bot_runtime.as_ref(),
                        default_new_bot_runtime.as_ref(),
                    )
                },
            );
        let favorite_runtime_models = self
            .ui_state
            .composer
            .favorite_runtime_models
            .iter()
            .filter_map(|fav| {
                let auth_source = fav.auth_source.clone()?;
                Some(BotFavoriteRuntimeModel {
                    agent_id: fav.agent_id.clone(),
                    auth_source,
                    model_key: fav.model_key.clone(),
                })
            })
            .collect();
        let runtime_selection_usage = self.ui_state.composer.runtime_selection_usage.clone();
        let runtime_agent_order = self
            .runtime_agent_choices()
            .into_iter()
            .map(|agent| agent.id)
            .collect();
        let runtime_route_group_order = self.ui_state.composer.route_group_order.clone();

        let mut statuses = self.bot_shell.statuses.clone();
        for status in &mut statuses {
            if let Some(&extra) = self.bot_shell.unread_bot_counts.get(&status.bot.id) {
                status.unread_count = status.unread_count.saturating_add(extra);
            }
        }
        let mut room_streaming_replies: Vec<BotRoomStreamingReply> = self
            .bot_shell
            .room_streaming_replies
            .iter()
            .map(
                |((room_id, bot_id), (sender_label, text))| BotRoomStreamingReply {
                    room_id: room_id.clone(),
                    bot_id: bot_id.clone(),
                    sender_label: sender_label.clone(),
                    text: text.clone(),
                },
            )
            .collect();
        room_streaming_replies.sort_by(|a, b| {
            a.room_id
                .cmp(&b.room_id)
                .then_with(|| a.bot_id.as_str().cmp(b.bot_id.as_str()))
        });

        let direct_session_running = active_session_id.as_ref().and_then(|active_sid| {
            self.registered_session(active_sid.as_str()).map(|session| {
                matches!(
                    session.state,
                    vibex_core::AgentSessionState::Running
                        | vibex_core::AgentSessionState::Initializing
                )
            })
        });

        let mut sending_bot_ids: Vec<BotId> =
            self.bot_shell.sending_bot_ids.iter().cloned().collect();
        sending_bot_ids.sort_by(|a, b| a.as_str().cmp(b.as_str()));

        let mut sending_session_ids: Vec<VibexSessionId> =
            self.bot_shell.sending_session_ids.iter().cloned().collect();
        sending_session_ids.sort_by(|a, b| a.as_str().cmp(b.as_str()));

        let mut sending_room_ids: Vec<String> =
            self.bot_shell.sending_room_ids.iter().cloned().collect();
        sending_room_ids.sort();

        let mut bot_topics: HashMap<BotId, Vec<vibex_core::BotHomeSessionSummary>> =
            HashMap::with_capacity(self.bot_shell.bots.len());
        for bot in &self.bot_shell.bots {
            let mut topics = self
                .bot_shell
                .projected_home_sessions_for(&bot.id, bot.home_session_id.as_ref());
            for topic in &mut topics {
                if let Some(session) = self.registered_session(topic.session_id.as_str()) {
                    sync_bot_topic_projection_from_session(topic, session);
                }
                topic.unread_count = self
                    .bot_shell
                    .unread_session_counts
                    .get(&topic.session_id)
                    .copied()
                    .map(|count| u32::try_from(count).unwrap_or(u32::MAX))
                    .unwrap_or(0);
            }
            let effective_topic_sort = if bot.backing_kind
                == vibex_core::BotBackingKind::CloudAssistant
                && topic_sort_mode == vibex_bot_ui::sidebar::BotTopicSort::Created
            {
                vibex_bot_ui::sidebar::BotTopicSort::Updated
            } else {
                topic_sort_mode
            };
            vibex_bot_ui::sidebar::sort_bot_topics(
                &mut topics,
                &bot.name,
                locale,
                effective_topic_sort,
            );
            bot_topics.insert(bot.id.clone(), topics);
        }

        let mut bot_last_activity_ms: HashMap<BotId, i64> =
            HashMap::with_capacity(self.bot_shell.statuses.len());
        for status in &self.bot_shell.statuses {
            let cached_ts = self
                .bot_shell
                .bot_last_activity_ms
                .get(&status.bot.id)
                .copied()
                .unwrap_or(0);
            let session_ref = status
                .bot
                .home_session_id
                .as_ref()
                .and_then(|sid| self.registered_session(sid.as_str()));
            let session_msg_ts = session_ref.map(|s| s.last_message_at_ms).unwrap_or(0);
            let topic_ts = bot_topics
                .get(&status.bot.id)
                .and_then(|topics| {
                    topics
                        .iter()
                        .filter(|t| t.archived_at_ms.is_none())
                        .map(|t| t.updated_at_ms)
                        .max()
                })
                .unwrap_or(0);
            let best_msg_ts = cached_ts.max(session_msg_ts).max(topic_ts);
            let resolved_ts = if best_msg_ts > 0 {
                best_msg_ts
            } else {
                session_ref
                    .map(|s| s.updated_at_ms.max(status.bot.updated_at_ms))
                    .unwrap_or(status.bot.updated_at_ms)
            };
            bot_last_activity_ms.insert(status.bot.id.clone(), resolved_ts);
        }

        let mention_sessions =
            self.resolve_bot_mention_sessions_cached(&projects, &mut caches.mention_sessions);

        let direct_busy = active_bot.is_some_and(|bot| {
            active_session_id
                .as_ref()
                .is_some_and(|sid| self.bot_shell.sending_session_ids.contains(sid))
                || self.bot_shell.sending_bot_ids.contains(&bot.id)
                || direct_session_running.unwrap_or(false)
        });
        let direct_predicted_input = if self.ui_state.session.predict_session_input
            && active_bot.is_some()
            && !direct_busy
        {
            super::predicted_session_input_from_items(&direct_timeline)
                .filter(|pred| !self.dismissed_predicted_inputs.contains(&pred.item_id))
                .map(|pred| BotPredictedInput {
                    item_id: pred.item_id,
                    text: pred.text,
                })
        } else {
            None
        };

        let direct_home_sessions = active_bot
            .and_then(|bot| bot_topics.get(&bot.id).cloned())
            .unwrap_or_default();
        let direct_undo_previous_home_session_id = active_bot.and_then(|bot| {
            if active_session_id.as_ref() != bot.home_session_id.as_ref() {
                return None;
            }
            self.bot_shell
                .active_fresh_chat_undo_target(&bot.id, bot.home_session_id.as_ref())
        });

        let mut composer_queue_paused: Vec<String> = self
            .bot_shell
            .composer_queue_paused
            .iter()
            .cloned()
            .collect();
        composer_queue_paused.sort();

        let bot_live_configs: HashMap<BotId, vibex_core::BotLiveCoPilotConfig> = self
            .bot_shell
            .bots
            .iter()
            .map(|bot| {
                (
                    bot.id.clone(),
                    self.ui_state
                        .bot_live_config_for(&bot.id, bot.autonomy_preset),
                )
            })
            .collect();
        let live_provider_profiles: Vec<(String, String)> = self
            .runtime_provider_profiles
            .iter()
            .map(|p| (p.id.as_str().to_string(), p.display_name.clone()))
            .collect();

        let (speech_dictation_scope, speech_dictation_transcribing, speech_dictation_elapsed_ms) =
            match &self.speech_state.snapshot.dictation {
                vibex_speech::SpeechDictationPhase::Recording {
                    target: vibex_speech::SpeechDictationTarget::BotComposer { scope_key },
                    ..
                } => (Some(scope_key.clone()), false, self.speech_state.elapsed_ms),
                vibex_speech::SpeechDictationPhase::Transcribing {
                    target: vibex_speech::SpeechDictationTarget::BotComposer { scope_key },
                }
                | vibex_speech::SpeechDictationPhase::PreparingModel {
                    target: vibex_speech::SpeechDictationTarget::BotComposer { scope_key },
                    ..
                } => (Some(scope_key.clone()), true, 0),
                _ => (None, false, 0),
            };
        let speech_download_percent = self.speech_state.snapshot.download.as_ref().map(|d| {
            d.downloaded_bytes
                .saturating_mul(100)
                .checked_div(d.total_bytes)
                .unwrap_or(0)
                .min(100) as u8
        });

        let mut selected_session_by_bot = self.bot_shell.selected_session_by_bot.clone();
        if popout_mode
            && let (Some(bot_id), Some(sid)) = (active_bot_id.as_ref(), active_session_id.as_ref())
        {
            selected_session_by_bot.insert(bot_id.clone(), sid.clone());
        }
        let room_messages = match popout_override {
            Some(super::session_popout::SessionPopoutTarget::BotRoom { room_id }) => self
                .bot_shell
                .room_messages_cache
                .get(room_id)
                .cloned()
                .unwrap_or_else(|| {
                    if self.bot_shell.space_target.as_ref()
                        == Some(&BotSpaceTarget::Room(room_id.clone()))
                    {
                        self.bot_shell.selected_room_messages.clone()
                    } else {
                        Vec::new()
                    }
                }),
            _ => self.bot_shell.selected_room_messages.clone(),
        };
        let room_messages_has_older = match &target {
            BotSpaceViewTarget::Room(room_id) => {
                self.bot_shell.room_messages_has_older_for(room_id)
            }
            _ => false,
        };
        let peer_direct_messages = match popout_override {
            Some(super::session_popout::SessionPopoutTarget::BotPeer {
                instance_id,
                bot_id,
            }) => self
                .bot_shell
                .peer_direct_messages_cache
                .get(&(instance_id.clone(), bot_id.clone()))
                .cloned()
                .unwrap_or_else(|| {
                    if matches!(
                        self.bot_shell.space_target.as_ref(),
                        Some(BotSpaceTarget::PeerBot {
                            instance_id: cur_i,
                            bot_id: cur_b,
                        }) if cur_i == instance_id && cur_b == bot_id
                    ) {
                        self.bot_shell.peer_direct_messages.clone()
                    } else {
                        Vec::new()
                    }
                }),
            _ => self.bot_shell.peer_direct_messages.clone(),
        };

        let (multi_instance_mode, selected_runtime_id, runtime_sections) =
            self.build_bot_sidebar_multi_instance_state();
        let active_direct_session_id = if popout_mode {
            active_session_id.clone()
        } else {
            self.active_bot_direct_session_id()
        };
        let (active_device_controls, active_stage_modality, device_stage_capabilities) =
            self.build_bot_stage_snapshot_state(active_direct_session_id.as_ref());

        BotSpaceSnapshot {
            revision: 0,
            locale,
            dark_mode,
            theme_palette,
            appearance,
            left_sidebar_visible: if popout_mode {
                false
            } else {
                resolve_bot_left_sidebar_visible(
                    self.last_visibility.sidebar_docked,
                    self.ui_state.workbench.sidebar_visible,
                )
            },
            inspector_width: self.ui_state.bot_sidebar.inspector_width.map(|w| w as f32),
            host_label,
            host_offline,
            all_paused,
            is_sending: self.bot_shell.any_sending(),
            sending_bot_ids,
            sending_session_ids,
            sending_room_ids,
            direct_session_running,
            creating_bot: self.bot_shell.creating_bot.clone(),
            action_error: self.bot_shell.action_error.clone(),
            action_error_revision: self.bot_shell.action_error_revision,
            copy_notice: self.bot_shell.copy_notice.clone(),
            export_notice: self.bot_shell.export_notice.clone(),
            statuses,
            rooms: self.bot_shell.bot_rooms.clone(),
            sort_mode,
            topic_sort_mode,
            bot_order,
            pinned_keys,
            custom_groups,
            bot_group_assignments,
            bot_tags,
            bot_previews: self.bot_shell.bot_previews.clone(),
            bot_last_activity_ms,
            selected_session_by_bot,
            bot_topics,
            room_previews: self.bot_shell.room_previews.clone(),
            room_unread_counts: self.bot_shell.unread_room_counts.clone(),
            target,
            direct_timeline,
            direct_timeline_loading,
            direct_timeline_has_older,
            direct_timeline_loading_older,
            direct_home_sessions,
            direct_undo_previous_home_session_id,
            direct_offers,
            direct_memory,
            direct_routines,
            direct_routine_runs,
            direct_dream_report,
            direct_suggestions,
            direct_today_digest,
            direct_closed_items,
            direct_closed_items_loaded,
            direct_btw,
            workspace_dir: self.bot_shell.nsh_workspace_dir.clone(),
            workspace_files: self.bot_shell.nsh_workspace_files.clone(),
            file_preview: if popout_mode {
                None
            } else {
                self.bot_shell.nsh_file_preview.clone()
            },
            room_messages,
            room_messages_loading_id: self.bot_shell.loading_room_messages_id.clone(),
            room_messages_has_older,
            room_messages_loading_older_id: self.bot_shell.loading_older_room_messages_id.clone(),
            room_streaming_replies,
            projects,
            workspaces,
            idle_bots,
            idle_review_open: !popout_mode && self.bot_shell.nsh_idle_review_open,
            doc_editor,
            runtime_catalog,
            saved_runtime_selections_by_agent: self
                .ui_state
                .composer
                .runtime_selections_by_agent
                .clone(),
            default_new_bot_runtime,
            active_bot_runtime,
            active_bot_runtime_state,
            runtime_agent_icons,
            runtime_model_icons,
            runtime_source_icons,
            favorite_runtime_models,
            runtime_selection_usage,
            runtime_agent_order,
            runtime_route_group_order,
            mention_sessions,
            direct_predicted_input,
            composer_attachments: self.bot_shell.composer_attachments.clone(),
            composer_drafts: self.bot_shell.composer_drafts.clone(),
            composer_queue: self.bot_shell.composer_queue.clone(),
            composer_queue_paused,
            composer_queue_steering: self.bot_shell.composer_queue_steering_snapshot(),
            suppressed_permission_request_ids: self
                .bot_shell
                .active_suppressed_permission_request_ids(),
            peer_instances: self.bot_shell.peer_instances.clone(),
            remote_grants: self.bot_shell.selected_remote_grants.clone(),
            remote_delegations: self.bot_shell.selected_remote_delegations.clone(),
            remote_peer_bots: self.bot_shell.remote_peer_bots.clone(),
            remote_peer_workspaces: self.bot_shell.remote_peer_workspaces.clone(),
            room_unreachable_members: self.bot_shell.room_unreachable_members.clone(),
            peer_inbound_collaborations: self
                .bot_shell
                .selected_peer_inbound_collaborations
                .clone(),
            bot_peer_link_overrides: self.bot_shell.selected_peer_link_overrides.clone(),
            room_shared_items: self.bot_shell.selected_room_shared_items.clone(),
            colleague_link_dialog: if popout_mode {
                Default::default()
            } else {
                self.bot_shell.colleague_link_dialog.clone()
            },
            cloud_assistant_connectors: self.bot_shell.cloud_assistant_connectors.clone(),
            cloud_assistant_accounts: self.bot_shell.cloud_assistant_accounts.clone(),
            cloud_assistant_conversations: self.bot_shell.cloud_assistant_conversations.clone(),
            cloud_assistant_handoffs: self.bot_shell.cloud_assistant_handoffs.clone(),
            cloud_assistant_grants: self.bot_shell.cloud_assistant_grants.clone(),
            cloud_assistant_dialog: if popout_mode {
                Default::default()
            } else {
                self.bot_shell.cloud_assistant_dialog.clone()
            },
            peer_direct_messages,
            peer_direct_sending: self.bot_shell.peer_direct_sending,
            inbound_peer_links: self.bot_shell.inbound_peer_links.clone(),
            active_live_copilot: self.bot_shell.active_live_copilot.clone(),
            takeoff_pending_live_bot_id: self.bot_shell.takeoff_pending_live_bot_id.clone(),
            returning_live_bot_id: self.bot_shell.returning_live_bot_id.clone(),
            live_avatar_landed: self.bot_shell.live_avatar_landed.clone(),
            bot_live_configs,
            live_platform_capabilities: self.bot_shell.live_platform_capabilities.clone(),
            live_provider_profiles,
            global_speech_stt: self.ui_state.speech.to_bot_live_stt_config(),
            speech_dictation_scope,
            speech_dictation_transcribing,
            speech_dictation_elapsed_ms,
            speech_download_percent,
            speech_dictation_insert: self.bot_shell.pending_dictation_insert.clone(),
            ui_surface_snapshots,
            ui_surface_inline_states,
            inline_canvas_capable,
            active_canvas_surface_id,
            active_device_controls,
            active_stage_modality,
            device_stage_capabilities,
            pending_reply_quote: self.bot_shell.pending_reply_quote.clone(),
            multi_instance_mode,
            selected_runtime_id,
            runtime_sections,
            popout_mode,
        }
    }

    /// Projects the unified multi-instance sidebar mode (`Single`, `Tabs`, or
    /// `Grouped`) and ordered per-instance Bot sections for [`BotSidebarRoot`].
    fn build_bot_sidebar_multi_instance_state(
        &self,
    ) -> (
        BotSidebarMultiInstanceMode,
        Option<String>,
        Vec<BotRuntimeSectionSnapshot>,
    ) {
        let is_aggregated = !self.runtime_registry.runtimes.is_empty()
            && self.ui_state.sidebar.runtime_scope.is_aggregated();
        if !is_aggregated {
            return (BotSidebarMultiInstanceMode::Single, None, Vec::new());
        }

        let mode = if self.ui_state.sidebar.multi_instance_layout.is_tabs() {
            BotSidebarMultiInstanceMode::Tabs
        } else {
            BotSidebarMultiInstanceMode::Grouped
        };
        let agg_model = self.build_aggregated_sidebar_model_for_render();
        let active_id = self.runtime_registry.active_runtime_id();
        let selected_runtime_id = if mode == BotSidebarMultiInstanceMode::Tabs {
            self.sidebar_multi_instance_selected_tab_id
                .as_ref()
                .filter(|id| agg_model.sections.iter().any(|s| s.runtime_id == **id))
                .cloned()
                .or_else(|| {
                    agg_model
                        .sections
                        .iter()
                        .find(|s| s.runtime_id == active_id)
                        .map(|s| s.runtime_id.clone())
                })
                .or_else(|| agg_model.sections.first().map(|s| s.runtime_id.clone()))
        } else {
            None
        };

        let mut sections = Vec::with_capacity(agg_model.sections.len());
        for sec in agg_model.sections {
            let is_focal = sec.runtime_id == active_id;
            let state = if sec.is_local {
                self.runtime_state(super::RuntimeTarget::Local)
            } else {
                self.runtime_state(super::RuntimeTarget::Remote(&sec.runtime_id))
            };
            let health_tone = if sec.needs_attention_home_conflict || sec.is_connecting {
                BotRuntimeHealthTone::Warning
            } else {
                match state {
                    super::RuntimeStatePresentation::Ready => BotRuntimeHealthTone::Ready,
                    super::RuntimeStatePresentation::Connecting
                    | super::RuntimeStatePresentation::Degraded
                    | super::RuntimeStatePresentation::Reconnecting
                    | super::RuntimeStatePresentation::NeedsAttention
                    | super::RuntimeStatePresentation::Incompatible => {
                        BotRuntimeHealthTone::Warning
                    }
                    super::RuntimeStatePresentation::Offline
                    | super::RuntimeStatePresentation::Revoked
                    | super::RuntimeStatePresentation::Failed => BotRuntimeHealthTone::Danger,
                    super::RuntimeStatePresentation::Stopped
                    | super::RuntimeStatePresentation::Paused => BotRuntimeHealthTone::Muted,
                }
            };
            let route_label = if sec.is_local {
                crate::locale::text("Local", "本机", "本機").to_string()
            } else {
                sec.route_badge
                    .clone()
                    .unwrap_or_else(|| crate::locale::text("Remote", "远程", "遠端").to_string())
            };
            let mirror = if is_focal && !self.bot_shell.snapshot_stale_after_switch {
                self.snapshot_focal_bot_mirror()
            } else {
                self.bot_shell
                    .runtime_mirrors
                    .get(&sec.runtime_id)
                    .cloned()
                    .unwrap_or_default()
            };
            let sec_authority = self.sidebar_authority_for_runtime(&sec.runtime_id);
            let sec_bot_sidebar = self.ui_state.bot_sidebar.state_for(&sec_authority);
            let sec_custom_groups: Vec<BotSidebarGroup> = sec_bot_sidebar
                .groups
                .into_iter()
                .map(|g| BotSidebarGroup {
                    id: g.id,
                    name: g.name,
                    collapsed: g.collapsed,
                })
                .collect();
            let sec_bot_group_assignments: HashMap<BotId, String> = sec_bot_sidebar
                .bot_group_assignments
                .into_iter()
                .filter_map(|(bid, gid)| BotId::parse(bid).ok().map(|id| (id, gid)))
                .collect();
            let sec_bot_tags: HashMap<BotId, String> = sec_bot_sidebar
                .bot_tags
                .into_iter()
                .filter_map(|(bid, tag)| BotId::parse(bid).ok().map(|id| (id, tag)))
                .collect();
            let sec_bot_order: Vec<BotId> = sec_bot_sidebar
                .bot_order
                .into_iter()
                .filter_map(|bid| BotId::parse(bid).ok())
                .collect();
            sections.push(BotRuntimeSectionSnapshot {
                runtime_id: sec.runtime_id,
                display_name: sec.display_name,
                is_local: sec.is_local,
                is_focal,
                is_online: sec.is_online,
                is_connecting: sec.is_connecting,
                needs_attention_home_conflict: sec.needs_attention_home_conflict,
                health_tone,
                route_label,
                offline_relative_label: sec.offline_relative_label,
                collapsed: sec.collapsed,
                statuses: mirror.statuses,
                rooms: mirror.rooms,
                bot_topics: mirror.bot_topics,
                bot_previews: mirror.bot_previews,
                bot_last_activity_ms: mirror.bot_last_activity_ms,
                room_previews: mirror.room_previews,
                room_unread_counts: mirror.room_unread_counts,
                selected_session_by_bot: mirror.selected_session_by_bot,
                pinned_keys: sec_bot_sidebar.pinned_keys,
                custom_groups: sec_custom_groups,
                bot_group_assignments: sec_bot_group_assignments,
                bot_tags: sec_bot_tags,
                bot_order: sec_bot_order,
            });
        }

        (mode, selected_runtime_id, sections)
    }

    fn collect_bot_runtime_brand_icons(
        &self,
        catalog: Option<&vibex_core::SessionRuntimeOptionCatalog>,
        active_runtime: Option<&SessionRuntimeSelection>,
        default_runtime: Option<&SessionRuntimeSelection>,
    ) -> (
        HashMap<AgentId, BotBrandIcon>,
        HashMap<String, BotBrandIcon>,
        HashMap<String, BotBrandIcon>,
    ) {
        let mut agent_icons = HashMap::new();
        let mut model_icons = HashMap::new();
        let mut source_icons = HashMap::new();

        let to_brand_icon = |asset: crate::assets::AgentBrandAsset| -> Option<BotBrandIcon> {
            let svg_markup = crate::assets::load_brand_svg_markup(asset.path)?;
            Some(BotBrandIcon {
                svg_markup,
                uses_current_color: asset.uses_current_color,
            })
        };

        let register_agent = |agent_icons: &mut HashMap<AgentId, BotBrandIcon>,
                              agent_id: &AgentId| {
            if agent_icons.contains_key(agent_id) {
                return;
            }
            if let Some(asset) = crate::assets::agent_brand_asset(agent_id.as_str())
                && let Some(icon) = to_brand_icon(asset)
            {
                agent_icons.insert(agent_id.clone(), icon);
            }
        };

        let register_model = |model_icons: &mut HashMap<String, BotBrandIcon>, model_id: &str| {
            if model_icons.contains_key(model_id) {
                return;
            }
            if let Some(asset) = crate::assets::model_brand_asset(model_id)
                && let Some(icon) = to_brand_icon(asset)
            {
                model_icons.insert(model_id.to_string(), icon);
            }
        };

        for sel in [active_runtime, default_runtime].into_iter().flatten() {
            register_agent(&mut agent_icons, &sel.agent_id);
            if let Some(model_id) = sel.model_id() {
                register_model(&mut model_icons, model_id);
            }
        }

        if let Some(catalog) = catalog {
            for agent in &catalog.agents {
                register_agent(&mut agent_icons, &agent.agent_id);
            }
            for opt in &catalog.options {
                register_agent(&mut agent_icons, &opt.selection.agent_id);
                if let Some(model_id) = opt.selection.model_id() {
                    register_model(&mut model_icons, model_id);
                }
            }
            for src in &catalog.auth_sources {
                register_agent(&mut agent_icons, &src.agent_id);
                let key = format!("{}:{}", src.agent_id.as_str(), src.source.id());
                if source_icons.contains_key(&key) {
                    continue;
                }
                match src.kind {
                    RuntimeAuthSourceKind::AgentAccount => {
                        if let Some(icon) = agent_icons.get(&src.agent_id) {
                            source_icons.insert(key, icon.clone());
                        }
                    }
                    RuntimeAuthSourceKind::ProviderProfile => {
                        let profile = self
                            .runtime_provider_profiles
                            .iter()
                            .find(|p| p.id.as_str() == src.source.id());
                        let default_model = profile.and_then(|p| {
                            p.default_model
                                .as_deref()
                                .or_else(|| p.configured_models.first().map(|m| m.id.as_str()))
                        });
                        let candidates = [
                            Some(src.label.as_str()),
                            profile.map(|p| p.display_name.as_str()),
                            default_model,
                        ];
                        if let Some(icon) = candidates
                            .into_iter()
                            .flatten()
                            .find_map(crate::assets::model_brand_asset)
                            .and_then(to_brand_icon)
                        {
                            source_icons.insert(key, icon);
                        }
                    }
                    RuntimeAuthSourceKind::ModelRoute => {}
                }
            }
        }

        (agent_icons, model_icons, source_icons)
    }

    /// Opens the Create Bot studio home page inside the Bots workbench.
    pub(super) fn open_create_bot_home(&mut self, cx: &mut Context<Self>) {
        if !self.ui_state.bot_sidebar.enabled {
            return;
        }
        self.dismiss_sidebar_for_navigation();
        self.bot_shell.bot_mode = true;
        self.settings_open = false;
        self.new_session_open = false;
        self.return_to_bot_stage(cx);
        self.sync_agent_streaming_surface_visibility();
        self.bot_shell.action_error = None;
        self.bot_shell.nsh_file_preview = None;
        self.bot_shell.nsh_idle_review_open = false;
        self.bot_shell.nsh_subview = Some(BotNshSubView::CreateBot);
        if self.runtime_catalog.is_none() {
            self.load_agent_runtime_catalog(cx);
        }
        self.refresh_peer_catalog(cx);
        cx.notify();
    }

    fn handle_bot_nsh_command(&mut self, cmd: BotSpaceCommand, cx: &mut Context<Self>) {
        match cmd {
            BotSpaceCommand::SelectBot(bot_id) => {
                self.bot_shell.nsh_subview = None;
                self.bot_shell.nsh_file_preview = None;
                self.select_bot_space_bot(bot_id, cx);
            }
            BotSpaceCommand::SelectBotTopic { bot_id, session_id } => {
                self.select_bot_space_topic(bot_id, session_id, cx);
            }
            BotSpaceCommand::SelectScopedBot { runtime_id, bot_id } => {
                self.select_scoped_bot_target(
                    runtime_id,
                    super::bot_wiring::PendingScopedBotTarget::Bot(bot_id),
                    cx,
                );
            }
            BotSpaceCommand::SelectScopedBotTopic {
                runtime_id,
                bot_id,
                session_id,
            } => {
                self.select_scoped_bot_target(
                    runtime_id,
                    super::bot_wiring::PendingScopedBotTarget::BotTopic { bot_id, session_id },
                    cx,
                );
            }
            BotSpaceCommand::SelectScopedRoom {
                runtime_id,
                room_id,
            } => {
                self.select_scoped_bot_target(
                    runtime_id,
                    super::bot_wiring::PendingScopedBotTarget::Room(room_id),
                    cx,
                );
            }
            BotSpaceCommand::OpenCreateBotForRuntime { runtime_id } => {
                self.select_scoped_bot_target(
                    runtime_id,
                    super::bot_wiring::PendingScopedBotTarget::CreateBot,
                    cx,
                );
            }
            BotSpaceCommand::OpenNewGroupForRuntime { runtime_id } => {
                self.select_scoped_bot_target(
                    runtime_id,
                    super::bot_wiring::PendingScopedBotTarget::NewGroup,
                    cx,
                );
            }
            BotSpaceCommand::ToggleRuntimeSectionCollapsed { runtime_id } => {
                self.ui_state.sidebar.toggle_runtime_collapsed(&runtime_id);
                self.queue_ui_state();
                self.publish_sidebar_invalidation();
                cx.notify();
            }
            BotSpaceCommand::ConnectRuntime { runtime_id } => {
                self.switch_to_runtime(runtime_id, cx);
            }
            BotSpaceCommand::FocusRuntime { runtime_id } => {
                self.select_single_runtime_scope(runtime_id, cx);
            }
            BotSpaceCommand::OpenRuntimeDetails { runtime_id } => {
                self.open_runtime_manager(cx);
                self.open_runtime_detail(runtime_id, cx);
            }
            BotSpaceCommand::ReconnectRuntime { runtime_id } => {
                self.reconnect_pooled_runtime(runtime_id, cx);
            }
            BotSpaceCommand::DisconnectRuntime { runtime_id } => {
                self.disconnect_pooled_runtime(runtime_id, cx);
            }
            BotSpaceCommand::MoveRuntimeSectionToTop { runtime_id } => {
                let avail = self.all_registered_runtime_ids();
                self.ui_state
                    .sidebar
                    .move_runtime_to_front(&runtime_id, &avail);
                self.queue_ui_state();
                self.publish_sidebar_invalidation();
                cx.notify();
            }
            BotSpaceCommand::ReorderRuntimeSection {
                runtime_id,
                target_runtime_id,
                after,
            } => {
                let avail = self.all_registered_runtime_ids();
                if self.ui_state.sidebar.reorder_runtime_relative(
                    &runtime_id,
                    &target_runtime_id,
                    after,
                    &avail,
                ) {
                    self.queue_ui_state();
                    self.publish_sidebar_invalidation();
                }
                cx.notify();
            }
            BotSpaceCommand::CreateDirectTopic { bot_id, title } => {
                self.create_direct_topic_from_ui(bot_id, title, cx);
            }
            BotSpaceCommand::RenameDirectTopic {
                bot_id,
                session_id,
                title,
            } => {
                self.rename_direct_topic_from_ui(bot_id, session_id, title, cx);
            }
            BotSpaceCommand::ArchiveDirectTopic {
                bot_id,
                session_id,
                archived,
            } => {
                self.archive_direct_topic_from_ui(bot_id, session_id, archived, cx);
            }
            BotSpaceCommand::DeleteDirectTopic { bot_id, session_id } => {
                self.delete_direct_topic_from_ui(bot_id, session_id, cx);
            }
            BotSpaceCommand::ForkBtwToTopic {
                bot_id,
                source_session_id,
                question,
                answer,
            } => {
                self.fork_btw_to_topic_from_ui(bot_id, source_session_id, question, answer, cx);
            }
            BotSpaceCommand::SelectRoom(room_id) => {
                self.bot_shell.nsh_subview = None;
                self.bot_shell.nsh_file_preview = None;
                self.select_bot_space_room(room_id, cx);
            }
            BotSpaceCommand::OpenNewGroup => {
                self.dismiss_sidebar_for_navigation();
                self.bot_shell.nsh_subview = None;
                self.bot_shell.nsh_file_preview = None;
                self.bot_shell.action_error = None;
                self.bot_shell.space_target = Some(BotSpaceTarget::NewGroup);
                self.return_to_bot_stage(cx);
                self.refresh_peer_catalog(cx);
                cx.notify();
            }
            BotSpaceCommand::OpenCreateBot => {
                self.open_create_bot_home(cx);
            }
            BotSpaceCommand::CloseSubView => {
                self.bot_shell.nsh_subview = None;
                self.bot_shell.action_error = None;
                if matches!(
                    self.bot_shell.space_target,
                    None | Some(BotSpaceTarget::NewGroup)
                ) {
                    if let Some(bot_id) = self
                        .bot_shell
                        .selected_bot_id
                        .clone()
                        .filter(|id| self.bot_shell.statuses.iter().any(|s| &s.bot.id == id))
                        .or_else(|| self.bot_shell.statuses.first().map(|s| s.bot.id.clone()))
                    {
                        self.select_bot_space_bot(bot_id, cx);
                        return;
                    }
                    self.bot_shell.space_target = None;
                }
                cx.notify();
            }
            BotSpaceCommand::TogglePin(key) => {
                self.toggle_bot_space_pin(key, cx);
            }
            BotSpaceCommand::CreateBotGroup { name } => {
                self.create_bot_sidebar_group(name, cx);
            }
            BotSpaceCommand::RenameBotGroup { group_id, name } => {
                self.rename_bot_sidebar_group(group_id, name, cx);
            }
            BotSpaceCommand::DeleteBotGroup { group_id } => {
                self.delete_bot_sidebar_group(group_id, cx);
            }
            BotSpaceCommand::MoveBotGroup { group_id, delta } => {
                self.move_bot_sidebar_group(group_id, delta, cx);
            }
            BotSpaceCommand::ToggleBotGroupCollapsed { group_id } => {
                self.toggle_bot_sidebar_group_collapsed(group_id, cx);
            }
            BotSpaceCommand::AssignBotGroup { bot_id, group_id } => {
                self.assign_bot_sidebar_group(bot_id, group_id, cx);
            }
            BotSpaceCommand::SetBotSidebarSort(sort) => {
                self.set_bot_sidebar_sort_mode(bot_sidebar_sort_to_model(sort), cx);
            }
            BotSpaceCommand::SetBotTopicSort(sort) => {
                self.set_bot_topic_sort_mode(bot_topic_sort_to_model(sort), cx);
            }
            BotSpaceCommand::ReorderBots {
                bot_order,
                moved_bot_ids,
                target_group_id,
            } => {
                self.reorder_bot_sidebar_bots(bot_order, moved_bot_ids, target_group_id, cx);
            }
            BotSpaceCommand::SetBotTag { bot_id, tag } => {
                self.set_bot_sidebar_tag(bot_id, tag, cx);
            }
            BotSpaceCommand::SetInspectorWidth(width) => {
                self.set_bot_inspector_width(width, cx);
            }
            BotSpaceCommand::OpenWorkerSession(session_id) => {
                self.bot_shell.nsh_subview = None;
                self.exit_bot_mode(cx);
                if self.ui_state.workbench.active_tab != "agent" {
                    self.ui_state.workbench.active_tab = "agent".to_string();
                }
                self.select_session(session_id, cx);
            }
            BotSpaceCommand::OpenRemoteDelegation {
                instance_id,
                remote_session_id,
            } => {
                self.open_remote_delegation_session(instance_id, remote_session_id, cx);
            }
            BotSpaceCommand::ReleaseManagedSession { bot_id, session_id } => {
                self.release_managed_session_from_ui(bot_id, session_id, cx);
            }
            BotSpaceCommand::ResumeManagedSession { bot_id, session_id } => {
                self.resume_managed_session_from_ui(bot_id, session_id, cx);
            }
            BotSpaceCommand::RefreshRuntimeCatalog => {
                self.load_agent_runtime_catalog(cx);
            }
            BotSpaceCommand::ToggleRuntimeModelFavorite {
                agent_id,
                auth_source,
                model_key,
            } => {
                self.toggle_runtime_model_favorite(&agent_id, &auth_source, &model_key, cx);
            }
            BotSpaceCommand::OpenAgentAuthManagement(agent_id) => {
                self.open_agent_auth_management(agent_id, cx);
            }
            BotSpaceCommand::SendDirectMessage {
                bot_id,
                session_id,
                text,
                attachments,
                desired_runtime,
            } => {
                self.send_direct_bot_nsh_message(
                    bot_id,
                    session_id,
                    text,
                    attachments,
                    desired_runtime,
                    cx,
                );
            }
            BotSpaceCommand::StopDirectBot { bot_id, session_id } => {
                self.stop_direct_bot_nsh_generation(bot_id, session_id, true, cx);
            }
            BotSpaceCommand::RequestDirectContextReset { bot_id, session_id } => {
                self.request_direct_context_reset_from_ui(bot_id, session_id, cx);
            }
            BotSpaceCommand::CancelDirectContextReset { bot_id, session_id } => {
                self.cancel_direct_context_reset_from_ui(bot_id, session_id, cx);
            }
            BotSpaceCommand::ShowActionError { message } => {
                self.bot_shell.set_action_error(message);
                cx.notify();
            }
            BotSpaceCommand::StartFreshChat(bot_id) => {
                self.start_fresh_bot_chat_from_ui(bot_id, cx);
            }
            BotSpaceCommand::SwitchHomeSession { bot_id, session_id } => {
                self.switch_bot_home_session_from_ui(bot_id, session_id, cx);
            }
            BotSpaceCommand::RefreshHomeSessions(bot_id) => {
                self.refresh_bot_home_sessions(bot_id, cx);
            }
            BotSpaceCommand::DismissFreshChatUndo(bot_id) => {
                if self.bot_shell.clear_fresh_chat_undo_target(&bot_id) {
                    cx.notify();
                }
            }
            BotSpaceCommand::LoadOlderDirectTimeline { bot_id, session_id } => {
                self.load_older_bot_direct_timeline(bot_id, session_id, cx);
            }
            BotSpaceCommand::SendRoomMessage {
                room_id,
                text,
                attachments,
            } => {
                self.send_room_bot_nsh_message(room_id, text, attachments, cx);
            }
            BotSpaceCommand::StopRoom(room_id) => {
                self.stop_room_bot_nsh_generation(room_id, true, cx);
            }
            BotSpaceCommand::LoadOlderRoomMessages { room_id } => {
                self.load_older_bot_room_messages(room_id, cx);
            }
            BotSpaceCommand::PickComposerAttachments { scope_key } => {
                self.pick_bot_composer_attachments(scope_key, cx);
            }
            BotSpaceCommand::RemoveComposerAttachment { scope_key, index } => {
                if let Some(list) = self.bot_shell.composer_attachments.get_mut(&scope_key)
                    && index < list.len()
                {
                    list.remove(index);
                    if list.is_empty() {
                        self.bot_shell.composer_attachments.remove(&scope_key);
                    }
                    cx.notify();
                }
            }
            BotSpaceCommand::PreviewAttachment(attachment) => {
                self.preview_bot_attachment(attachment, cx);
            }
            BotSpaceCommand::PreviewComposerAttachment { scope_key, index } => {
                self.preview_bot_composer_attachment(&scope_key, index, cx);
            }
            BotSpaceCommand::RestoreComposerAttachments {
                scope_key,
                attachments,
            } => {
                let entry = self
                    .bot_shell
                    .composer_attachments
                    .entry(scope_key)
                    .or_default();
                for att in attachments {
                    let exists = entry
                        .iter()
                        .any(|existing| existing.uri == att.uri && existing.label == att.label);
                    if !exists {
                        entry.push(att);
                    }
                }
                cx.notify();
            }
            BotSpaceCommand::SetComposerDraft { scope_key, text } => {
                if text.is_empty() {
                    self.bot_shell.composer_drafts.remove(&scope_key);
                } else {
                    self.bot_shell
                        .composer_drafts
                        .insert(scope_key.clone(), text.clone());
                }
                if let Some(host) = self.bot_shell.nsh_host.as_mut() {
                    sync_bot_nsh_host_composer_draft(host, &scope_key, &text);
                }
            }
            BotSpaceCommand::EnqueueComposerMessage {
                scope_key,
                text,
                attachments,
            } => {
                self.enqueue_bot_composer_message(scope_key, text, attachments, cx);
            }
            BotSpaceCommand::SendQueuedMessageNow {
                scope_key,
                queue_id,
            } => {
                self.send_queued_bot_composer_message_now(scope_key, queue_id, cx);
            }
            BotSpaceCommand::RemoveQueuedMessage {
                scope_key,
                queue_id,
            } => {
                self.remove_queued_bot_composer_message(&scope_key, queue_id, cx);
            }
            BotSpaceCommand::DismissPredictedInput(item_id) => {
                self.dismissed_predicted_inputs.insert(item_id);
                cx.notify();
            }
            BotSpaceCommand::ActivateInlineToken { kind, target, raw } => {
                self.activate_bot_inline_token(kind, target, raw, cx);
            }
            BotSpaceCommand::OpenExternalUrl(url) => {
                let trimmed = url.trim();
                if !trimmed.is_empty() {
                    match vibex_ui::markdown::markdown_link_kind(trimmed) {
                        vibex_ui::markdown::MarkdownLinkKind::Local => {
                            self.open_bot_local_link(trimmed, cx);
                        }
                        vibex_ui::markdown::MarkdownLinkKind::Web => {
                            self.open_bot_web_link(trimmed, cx);
                        }
                        vibex_ui::markdown::MarkdownLinkKind::Unsupported => {
                            if trimmed.to_ascii_lowercase().starts_with("mailto:") {
                                cx.open_url(trimmed);
                            }
                        }
                    }
                }
            }
            BotSpaceCommand::OpenPathExternal(path) => {
                self.open_bot_path_external(&path, cx);
            }
            BotSpaceCommand::OpenLiveCoPilot { bot_id } => {
                self.open_bot_live_copilot_from_ui(bot_id, false, cx);
            }
            BotSpaceCommand::StartLiveCoPilot {
                bot_id,
                force_handover,
            } => {
                self.open_bot_live_copilot_from_ui(bot_id, force_handover, cx);
            }
            BotSpaceCommand::StopLiveCoPilot => {
                self.stop_bot_live_copilot_from_ui(cx);
            }
            BotSpaceCommand::UpdateBotLiveConfig { bot_id, config } => {
                let show_subtitles = config.show_subtitles;
                self.ui_state.set_bot_live_config(&bot_id, config);
                self.queue_ui_state();
                if let Some(handle) = self.bot_live_pill_window {
                    let target_bot_id = bot_id.clone();
                    let _ = handle.update(cx, |surface, window, cx| {
                        if surface.bot_id() == &target_bot_id {
                            surface.set_show_subtitles(show_subtitles, window, cx);
                        }
                    });
                }
                cx.notify();
            }
            BotSpaceCommand::RefreshBotLiveCapabilities => {
                self.refresh_bot_live_capabilities_from_ui(cx);
            }
            BotSpaceCommand::OpenComputerPanel => {
                self.open_computer_panel(cx);
            }
            BotSpaceCommand::OpenBotStage {
                bot_id,
                modality,
                target_id,
            } => {
                self.open_bot_stage_from_ui(bot_id, modality, target_id, cx);
            }
            BotSpaceCommand::CloseBotStage { .. } => {
                self.close_bot_stage_from_ui(cx);
            }
            BotSpaceCommand::HandBackBotDeviceControl {
                modality,
                target_id,
                ..
            } => {
                self.hand_back_bot_device_control_from_ui(modality, target_id, cx);
            }
            BotSpaceCommand::PauseBotComputer { paused, .. } => {
                self.pause_bot_computer_from_ui(paused, cx);
            }
            BotSpaceCommand::EmergencyStopBotComputer { .. } => {
                self.emergency_stop_bot_computer_from_ui(cx);
            }
            BotSpaceCommand::ReleaseBotPhone { device_id, .. } => {
                self.release_bot_phone_from_ui(device_id, cx);
            }
            BotSpaceCommand::CloseBotBrowserTab { tab_id, .. } => {
                self.close_bot_browser_tab_from_ui(tab_id, cx);
            }
            BotSpaceCommand::SetBotAutoOpenLiveStage(enabled) => {
                self.bot_shell.stage_manager.auto_open_on_control = enabled;
                cx.notify();
            }
            BotSpaceCommand::OpenSpeechSettings => {
                if let Some(handle) = self.window_handle {
                    // Defer so the workbench lease held by `handle_bot_nsh_command`
                    // is released before re-entering the workbench inside the window.
                    let entity = cx.weak_entity();
                    cx.defer(move |cx| {
                        let _ = cx.update_window(handle, move |_, window, cx| {
                            let _ = entity.update(cx, |wb, cx| {
                                wb.open_settings_section(
                                    super::SettingsSection::Speech,
                                    window,
                                    cx,
                                );
                                wb.refresh_speech_status(cx);
                            });
                        });
                    });
                }
            }
            BotSpaceCommand::ToggleBotDictation { scope_key } => {
                self.toggle_speech_dictation(
                    vibex_speech::SpeechDictationTarget::BotComposer { scope_key },
                    cx,
                );
            }
            BotSpaceCommand::StopBotDictation { auto_send } => {
                self.stop_speech_dictation(auto_send, cx);
            }
            BotSpaceCommand::CancelBotDictation => {
                self.cancel_speech_dictation(cx);
            }
            BotSpaceCommand::PrepareSpeechModel => {
                self.hover_prepare_speech_model(cx);
            }
            BotSpaceCommand::CreateBot {
                name,
                description,
                custom_silhouette,
                tile_color,
                reply_style,
                autonomy_preset,
                delegate_code_work,
                allowed_project_ids,
                remote_grants,
                default_runtime,
            } => {
                self.create_bot_from_nsh(
                    name,
                    description,
                    custom_silhouette,
                    tile_color,
                    reply_style,
                    autonomy_preset,
                    delegate_code_work,
                    allowed_project_ids,
                    remote_grants,
                    default_runtime,
                    cx,
                );
            }
            BotSpaceCommand::SetBotRuntime { bot_id, selection } => {
                self.set_bot_runtime_from_nsh(bot_id, selection, cx);
            }
            BotSpaceCommand::UpdateBotProfile {
                bot_id,
                name,
                description,
                custom_silhouette,
                tile_color,
                reply_style,
                autonomy_preset,
                delegate_code_work,
            } => {
                self.update_bot_profile_from_nsh(
                    bot_id,
                    name,
                    description,
                    custom_silhouette,
                    tile_color,
                    reply_style,
                    autonomy_preset,
                    delegate_code_work,
                    cx,
                );
            }
            BotSpaceCommand::SetBotPaused { bot_id, paused } => {
                self.set_bot_paused_from_ui(bot_id, paused, cx);
            }
            BotSpaceCommand::TogglePauseAll => {
                self.pause_all_bots_from_ui(cx);
            }
            BotSpaceCommand::DeleteBot(bot_id) => {
                let bot_prefix = BotSpaceSnapshot::bot_scope_key(&bot_id);
                let session_prefix = format!("{bot_prefix}:session:");
                let matching_scopes: Vec<String> = self
                    .bot_shell
                    .composer_drafts
                    .keys()
                    .chain(self.bot_shell.composer_attachments.keys())
                    .chain(self.bot_shell.composer_queue.keys())
                    .filter(|k| *k == &bot_prefix || k.starts_with(&session_prefix))
                    .cloned()
                    .collect();
                for scope in matching_scopes {
                    self.clear_bot_composer_draft(&scope);
                    self.bot_shell.composer_attachments.remove(&scope);
                    self.bot_shell.composer_queue.remove(&scope);
                    self.bot_shell.composer_queue_paused.remove(&scope);
                    self.bot_shell.clear_queue_steer_for_scope(&scope);
                }
                self.bot_shell.purge_deleted_bot(&bot_id);
                self.bot_shell.nsh_subview = None;
                self.bot_shell.nsh_file_preview = None;
                self.delete_single_bot_from_ui(bot_id, cx);
            }
            BotSpaceCommand::ExportBundle(bot_id) => {
                self.export_bot_bundle_from_ui(bot_id, cx);
            }
            BotSpaceCommand::ImportBundleFromDisk => {
                self.import_bot_bundle_from_ui(cx);
            }
            BotSpaceCommand::ResolveSoulDrift { bot_id, resolution } => {
                self.resolve_bot_soul_drift_from_ui(bot_id, resolution, cx);
            }
            BotSpaceCommand::AcceptOffer {
                bot_id,
                offer_id,
                grant_project_id,
            } => {
                self.accept_bot_offer_from_ui(bot_id, offer_id, grant_project_id, cx);
            }
            BotSpaceCommand::DismissOffer { bot_id, offer_id } => {
                self.dismiss_bot_offer_from_ui(bot_id, offer_id, cx);
            }
            BotSpaceCommand::DismissNeedsYou { bot_id, item_id } => {
                self.dismiss_bot_item_from_ui(bot_id, item_id, cx);
            }
            BotSpaceCommand::ReplyNeedsYouItem {
                bot_id,
                item_id,
                session_id,
                item_title,
                reply_text,
            } => {
                let formatted = format!("> {item_title}\n{reply_text}");
                self.update_bot_item_status_from_ui(
                    bot_id.clone(),
                    item_id,
                    vibex_core::BotItemStatus::Working,
                    cx,
                );
                self.dispatch_direct_bot_nsh_message(
                    bot_id,
                    Some(session_id),
                    formatted,
                    Vec::new(),
                    None,
                    false,
                    true,
                    cx,
                );
            }
            BotSpaceCommand::ResolvePermission {
                bot_id,
                session_id,
                request_id,
                response,
            } => {
                self.resolve_bot_permission_from_ui(bot_id, session_id, request_id, response, cx);
            }
            BotSpaceCommand::UpdateItemStatus {
                bot_id,
                item_id,
                status,
            } => {
                self.update_bot_item_status_from_ui(bot_id, item_id, status, cx);
            }
            BotSpaceCommand::SnoozeItem {
                bot_id,
                item_id,
                until_ms,
            } => {
                self.snooze_bot_item_from_ui(bot_id, item_id, until_ms, cx);
            }
            BotSpaceCommand::LoadClosedItems(bot_id) => {
                self.load_bot_closed_items_from_ui(bot_id, cx);
            }
            BotSpaceCommand::CancelWait { bot_id, wait_id } => {
                self.cancel_bot_wait_from_ui(bot_id, wait_id, cx);
            }
            BotSpaceCommand::ResolveElicitation { bot_id, request } => {
                self.resolve_bot_elicitation_from_nsh(bot_id, request, cx);
            }
            BotSpaceCommand::SubmitUiSurface { bot_id, request } => {
                self.submit_bot_ui_surface_from_nsh(bot_id, request, cx);
            }
            BotSpaceCommand::DismissUiSurface { bot_id, request } => {
                self.dismiss_bot_ui_surface_from_nsh(bot_id, request, cx);
            }
            BotSpaceCommand::ActivateInlineUiSurface {
                bot_id,
                session_id,
                surface,
            } => {
                self.activate_bot_inline_canvas_deferred(
                    bot_id, session_id, surface, false, false, cx,
                );
            }
            BotSpaceCommand::OpenUiSurfaceCanvas {
                bot_id,
                session_id,
                surface,
            } => {
                self.activate_bot_inline_canvas_deferred(
                    bot_id, session_id, surface, true, false, cx,
                );
            }
            BotSpaceCommand::CloseUiSurfaceCanvas => {
                self.close_bot_canvas_side_panel(cx);
            }
            BotSpaceCommand::CopyUiSurfaceHtml {
                bot_id: _,
                session_id,
                surface,
            } => {
                self.copy_ui_surface_html_source_for(session_id, surface, true, cx);
            }
            BotSpaceCommand::ExportUiSurfacePng {
                bot_id: _,
                session_id,
                surface,
            } => {
                self.export_ui_surface_png_for(session_id, surface, true, cx);
            }
            BotSpaceCommand::OpenUiSurfaceExternal {
                bot_id: _,
                session_id,
                surface,
            } => {
                self.open_ui_surface_external_for(session_id, surface, true, cx);
            }
            BotSpaceCommand::ToggleUiSurfacePin {
                bot_id,
                session_id,
                surface,
                pinned,
            } => {
                self.toggle_ui_surface_pin_for(session_id, surface, pinned, Some(bot_id), cx);
            }
            BotSpaceCommand::CreateRoutine {
                bot_id,
                title,
                prompt,
                preset,
            } => {
                self.create_bot_routine_from_nsh(bot_id, title, prompt, preset, cx);
            }
            BotSpaceCommand::SetRoutinePaused {
                bot_id,
                task_id,
                paused,
            } => {
                self.set_bot_routine_paused_from_ui(bot_id, task_id, paused, cx);
            }
            BotSpaceCommand::RunRoutineNow { bot_id, task_id } => {
                self.run_bot_routine_now_from_ui(bot_id, task_id, cx);
            }
            BotSpaceCommand::DeleteRoutine { bot_id, task_id } => {
                self.delete_bot_routine_from_ui(bot_id, task_id, cx);
            }
            BotSpaceCommand::SetLookAround { bot_id, enabled } => {
                self.toggle_bot_look_around_from_ui(bot_id, enabled, cx);
            }
            BotSpaceCommand::OpenGlobalMemory(bot_id) => {
                self.open_nsh_doc_editor(bot_id, BotDocTarget::GlobalMemory, None, cx);
            }
            BotSpaceCommand::OpenSoulDoc(bot_id) => {
                self.open_nsh_doc_editor(bot_id, BotDocTarget::Soul, None, cx);
            }
            BotSpaceCommand::OpenTopicMemory {
                bot_id,
                slug,
                title,
            } => {
                self.open_nsh_doc_editor(bot_id, BotDocTarget::Topic { slug }, Some(title), cx);
            }
            BotSpaceCommand::NewTopicNote(bot_id) => {
                self.open_nsh_doc_editor(bot_id, BotDocTarget::NewTopic, None, cx);
            }
            BotSpaceCommand::SaveDocEditor {
                bot_id,
                target,
                title,
                content,
            } => {
                self.save_nsh_doc_editor(bot_id, target, title, content, cx);
            }
            BotSpaceCommand::CloseDocEditor => {
                self.bot_shell.nsh_subview = None;
                cx.notify();
            }
            BotSpaceCommand::UndoMemory { bot_id, journal_id } => {
                self.undo_bot_memory_from_ui(bot_id, journal_id, cx);
            }
            BotSpaceCommand::ForgetMemory {
                bot_id,
                scope,
                topic,
                query,
            } => {
                self.forget_bot_memory_from_ui(bot_id, scope, topic, query, cx);
            }
            BotSpaceCommand::RunDream { bot_id, dry_run } => {
                self.run_bot_dream_from_ui(bot_id, !dry_run, cx);
            }
            BotSpaceCommand::ToggleProjectAccess {
                bot_id,
                project_id,
                grant,
            } => {
                self.set_bot_project_access_from_nsh(bot_id, project_id, grant, cx);
            }
            BotSpaceCommand::ToggleRemoteInstanceGrant {
                bot_id,
                instance_id,
                grant_kind,
                target_id,
                allow_code_mutation,
                grant_id,
                grant,
            } => {
                self.toggle_bot_remote_instance_grant_from_nsh(
                    bot_id,
                    instance_id,
                    grant_kind,
                    target_id,
                    allow_code_mutation,
                    grant_id,
                    grant,
                    cx,
                );
            }
            BotSpaceCommand::ResolveRemoteApproval {
                bot_id,
                local_approval_id,
                response,
            } => {
                self.resolve_bot_remote_approval_from_ui(bot_id, local_approval_id, response, cx);
            }
            BotSpaceCommand::OpenColleagueLinkDialog => {
                self.open_colleague_link_dialog_from_nsh(cx);
            }
            BotSpaceCommand::CloseColleagueLinkDialog => {
                self.close_colleague_link_dialog_from_nsh(cx);
            }
            BotSpaceCommand::RefreshLanNearbyColleagues => {
                self.refresh_lan_nearby_colleagues_from_nsh(cx);
            }
            BotSpaceCommand::GenerateColleagueInvite => {
                self.generate_colleague_invite_from_nsh(cx);
            }
            BotSpaceCommand::SelectColleagueInviteMethod { method } => {
                self.select_colleague_invite_method_from_nsh(method, cx);
            }
            BotSpaceCommand::ConnectColleagueByCode {
                code,
                default_preset,
            } => {
                self.connect_colleague_by_code_from_nsh(code, default_preset, cx);
            }
            BotSpaceCommand::ConnectLanPeer {
                display_name,
                direct_origin,
                zero_config,
                server_id,
                server_identity_public_key,
                default_preset,
            } => {
                self.connect_lan_peer_from_nsh(
                    display_name,
                    direct_origin,
                    zero_config,
                    server_id,
                    server_identity_public_key,
                    default_preset,
                    cx,
                );
            }
            BotSpaceCommand::DecideIncomingLanLink {
                request_id,
                approve,
            } => {
                self.decide_incoming_lan_link_from_nsh(request_id, approve, cx);
            }
            BotSpaceCommand::DisconnectColleague { instance_id } => {
                self.disconnect_colleague_from_nsh(instance_id, cx);
            }
            BotSpaceCommand::OpenPeerBotChat {
                instance_id,
                bot_id,
            } => {
                self.open_peer_bot_chat_from_nsh(instance_id, bot_id, cx);
            }
            BotSpaceCommand::SendPeerDirectMessage {
                instance_id,
                bot_id,
                remote_bot_name,
                text,
            } => {
                self.send_peer_direct_message_from_nsh(
                    instance_id,
                    bot_id,
                    remote_bot_name,
                    text,
                    cx,
                );
            }
            BotSpaceCommand::ClearPeerDirectChat {
                instance_id,
                bot_id,
            } => {
                self.clear_peer_direct_chat_from_nsh(instance_id, bot_id, cx);
            }
            BotSpaceCommand::RevokeInboundPeerLink { device_id } => {
                self.revoke_inbound_peer_link_from_nsh(device_id, cx);
            }
            BotSpaceCommand::SetBotPeerLinkPreset { bot_id, preset } => {
                self.set_bot_peer_link_preset_from_nsh(bot_id, preset, cx);
            }
            BotSpaceCommand::SetBotPeerLinkOverride {
                bot_id,
                instance_id,
                preset,
                allowed_project_ids,
            } => {
                self.set_bot_peer_link_override_from_nsh(
                    bot_id,
                    instance_id,
                    preset,
                    allowed_project_ids,
                    cx,
                );
            }
            BotSpaceCommand::RemoveBotPeerLinkOverride {
                bot_id,
                instance_id,
            } => {
                self.remove_bot_peer_link_override_from_nsh(bot_id, instance_id, cx);
            }
            BotSpaceCommand::ResolvePeerInboundCollaboration {
                bot_id,
                collaboration_id,
                action,
            } => {
                self.resolve_peer_inbound_collaboration_from_nsh(
                    bot_id,
                    collaboration_id,
                    action,
                    cx,
                );
            }
            BotSpaceCommand::ApproveOutboundPeerConsensus {
                bot_id,
                delegation_id,
                approved,
            } => {
                self.approve_outbound_peer_consensus_from_nsh(bot_id, delegation_id, approved, cx);
            }
            BotSpaceCommand::CancelPeerCollaboration {
                bot_id,
                delegation_id,
            } => {
                self.cancel_peer_collaboration_from_nsh(bot_id, delegation_id, cx);
            }
            BotSpaceCommand::PromotePeerCollaborationToRoom {
                bot_id,
                delegation_id,
                title,
            } => {
                self.promote_peer_collaboration_to_room_from_nsh(bot_id, delegation_id, title, cx);
            }
            BotSpaceCommand::UpsertBotRoomSharedItem { room_id, request } => {
                self.upsert_bot_room_shared_item_from_nsh(room_id, request, cx);
            }
            BotSpaceCommand::DeleteBotRoomSharedItem { room_id, item_id } => {
                self.delete_bot_room_shared_item_from_nsh(room_id, item_id, cx);
            }
            BotSpaceCommand::OpenCloudAssistantDialog {
                reconnect_account_id,
                connector_id,
            } => {
                self.bot_shell.cloud_assistant_dialog.open = true;
                self.bot_shell.cloud_assistant_dialog.reconnect_account_id = reconnect_account_id;
                self.bot_shell.cloud_assistant_dialog.selected_connector_id = connector_id;
                self.bot_shell.cloud_assistant_dialog.busy = false;
                self.bot_shell.cloud_assistant_dialog.error = None;
                self.refresh_cloud_assistant_catalog(cx);
                cx.notify();
            }
            BotSpaceCommand::SelectCloudAssistantConnector(connector_id) => {
                self.bot_shell.cloud_assistant_dialog.selected_connector_id = Some(connector_id);
                self.bot_shell.cloud_assistant_dialog.error = None;
                cx.notify();
            }
            BotSpaceCommand::OpenPluginsConnectors { plugin_id } => {
                self.open_management(cx);
                self.management_view.update(cx, |mgmt, cx| {
                    mgmt.open_plugin_connectors(plugin_id, cx);
                });
            }
            BotSpaceCommand::StartPluginOAuthForConnector { plugin_id } => {
                self.management_view.update(cx, |mgmt, cx| {
                    mgmt.start_plugin_oauth_for_connector(plugin_id, cx);
                });
            }
            BotSpaceCommand::CloseCloudAssistantDialog => {
                self.bot_shell.cloud_assistant_dialog.open = false;
                self.bot_shell.cloud_assistant_dialog.reconnect_account_id = None;
                self.bot_shell.cloud_assistant_dialog.selected_connector_id = None;
                self.bot_shell.cloud_assistant_dialog.busy = false;
                self.bot_shell.cloud_assistant_dialog.error = None;
                cx.notify();
            }
            BotSpaceCommand::ConnectCloudAssistant(request) => {
                self.connect_cloud_assistant_from_nsh(request, cx);
            }
            BotSpaceCommand::ReconnectCloudAssistant(request) => {
                self.reconnect_cloud_assistant_from_nsh(request, cx);
            }
            BotSpaceCommand::DisconnectCloudAssistant { account_id } => {
                self.disconnect_cloud_assistant_from_nsh(account_id, cx);
            }
            BotSpaceCommand::UpdateCloudAssistantAccount(request) => {
                self.update_cloud_assistant_account_from_nsh(request, cx);
            }
            BotSpaceCommand::RefreshCloudAssistantConversations { account_id } => {
                self.refresh_cloud_assistant_conversations_from_nsh(account_id, cx);
            }
            BotSpaceCommand::OpenCloudAssistantConversation(request) => {
                self.open_cloud_assistant_conversation_from_nsh(request, cx);
            }
            BotSpaceCommand::RetryCloudAssistantSync { account_id } => {
                self.retry_cloud_assistant_sync_from_nsh(account_id, cx);
            }
            BotSpaceCommand::CancelCloudAssistantTurn {
                account_id,
                session_id,
            } => {
                self.cancel_cloud_assistant_turn_from_nsh(account_id, session_id, cx);
            }
            BotSpaceCommand::ResolveCloudAssistantApproval(request) => {
                self.resolve_cloud_assistant_approval_from_nsh(request, cx);
            }
            BotSpaceCommand::ResolveCloudAssistantHandoffConsent(request) => {
                self.resolve_cloud_assistant_handoff_consent_from_nsh(request, cx);
            }
            BotSpaceCommand::CancelCloudAssistantHandoff { handoff_id } => {
                self.cancel_cloud_assistant_handoff_from_nsh(handoff_id, cx);
            }
            BotSpaceCommand::UpdateCloudAssistantHandoffGrant(request) => {
                self.update_cloud_assistant_handoff_grant_from_nsh(request, cx);
            }
            BotSpaceCommand::HandOverWorkspace {
                bot_id,
                workspace_id,
                goal,
            } => {
                self.hand_over_workspace_to_bot_from_ui(bot_id, workspace_id, goal, cx);
            }
            BotSpaceCommand::BrowseWorkspaceDir { bot_id, path } => {
                self.browse_nsh_workspace_dir(bot_id, path, cx);
            }
            BotSpaceCommand::PreviewWorkspaceFile { bot_id, path } => {
                self.preview_nsh_workspace_file(bot_id, path, cx);
            }
            BotSpaceCommand::CloseFilePreview => {
                self.bot_shell.nsh_file_preview = None;
                cx.notify();
            }
            BotSpaceCommand::CreateRoom {
                title,
                member_bot_ids,
                member_refs,
                lead_bot_id,
                reply_mode,
            } => {
                self.create_bot_room_from_nsh(
                    title,
                    member_bot_ids,
                    member_refs,
                    lead_bot_id,
                    reply_mode,
                    cx,
                );
            }
            BotSpaceCommand::UpdateRoom {
                room_id,
                title,
                lead_bot_id,
                sticky_bot_id: _,
                member_bot_ids,
                member_refs,
                reply_mode,
            } => {
                self.update_bot_room_from_nsh(
                    room_id,
                    title,
                    lead_bot_id,
                    member_bot_ids,
                    member_refs,
                    reply_mode,
                    cx,
                );
            }
            BotSpaceCommand::DeleteRoom(room_id) => {
                let scope_key = BotSpaceSnapshot::room_scope_key(&room_id);
                self.clear_bot_composer_draft(&scope_key);
                self.delete_bot_room_from_ui(room_id, cx);
            }
            BotSpaceCommand::OpenIdleReview => {
                self.bot_shell.nsh_idle_review_open = true;
                cx.notify();
            }
            BotSpaceCommand::CloseIdleReview => {
                self.bot_shell.nsh_idle_review_open = false;
                cx.notify();
            }
            BotSpaceCommand::ArchiveIdleBots(bot_ids) => {
                self.bot_shell.nsh_idle_review_open = false;
                self.delete_idle_bots_from_ui(bot_ids, cx);
            }
            BotSpaceCommand::CopyText(value) => {
                cx.write_to_clipboard(ClipboardItem::new_string(value));
                self.bot_shell.copy_notice =
                    Some(text("Copied.", "已复制。", "已複製。").to_string());
                cx.notify();
            }
            BotSpaceCommand::MarkInboxState {
                bot_id,
                item_key,
                state,
            } => {
                self.mark_bot_inbox_state_from_ui(bot_id, item_key, state, cx);
            }
            BotSpaceCommand::UpdateSuggestion {
                bot_id,
                suggestion_id,
                status,
            } => {
                self.update_bot_suggestion_from_ui(bot_id, suggestion_id, status, cx);
            }
            BotSpaceCommand::RefreshTodayDigest(bot_id) => {
                self.refresh_bot_today_digest_from_ui(bot_id, cx);
            }
            BotSpaceCommand::RunTidyUp(bot_id) => {
                self.run_bot_tidy_up_from_ui(bot_id, cx);
            }
            BotSpaceCommand::AskBtw {
                bot_id,
                session_id,
                question,
            } => {
                self.ask_bot_btw_from_ui(bot_id, session_id, question, cx);
            }
            BotSpaceCommand::ClearBtw { bot_id, session_id } => {
                if let Some(sid) = session_id {
                    self.bot_shell.selected_btw_by_session.remove(&sid);
                } else if let Some(bid) = bot_id {
                    if let Some(active_sid) = self.bot_shell.active_session_id_for_bot(&bid) {
                        self.bot_shell.selected_btw_by_session.remove(&active_sid);
                    } else {
                        self.bot_shell
                            .selected_btw_by_session
                            .retain(|_, resp| resp.bot_id != bid);
                    }
                } else {
                    self.bot_shell.selected_btw_by_session.clear();
                }
                cx.notify();
            }
            BotSpaceCommand::CollaborateWithBot {
                from_bot_id,
                to_bot_id,
                kind,
                message,
            } => {
                self.collaborate_between_bots_from_ui(from_bot_id, to_bot_id, kind, message, cx);
            }
            BotSpaceCommand::ClearNotice => {
                self.bot_shell.action_error = None;
                self.bot_shell.copy_notice = None;
                self.bot_shell.export_notice = None;
                cx.notify();
            }
            BotSpaceCommand::PopOutBotDirect { bot_id, session_id } => {
                let effective_sid =
                    session_id.or_else(|| self.bot_shell.active_session_id_for_bot(&bot_id));
                self.pop_out_bot_session(
                    super::session_popout::SessionPopoutTarget::BotDirect {
                        bot_id,
                        session_id: effective_sid,
                    },
                    cx,
                );
            }
            BotSpaceCommand::PopOutBotRoom { room_id } => {
                self.pop_out_bot_session(
                    super::session_popout::SessionPopoutTarget::BotRoom { room_id },
                    cx,
                );
            }
            BotSpaceCommand::PopOutPeerBot {
                instance_id,
                bot_id,
            } => {
                self.pop_out_bot_session(
                    super::session_popout::SessionPopoutTarget::BotPeer {
                        instance_id,
                        bot_id,
                    },
                    cx,
                );
            }
        }
    }

    fn clear_bot_composer_draft(&mut self, scope_key: &str) {
        self.bot_shell.composer_drafts.remove(scope_key);
        if let Some(host) = self.bot_shell.nsh_host.as_mut() {
            sync_bot_nsh_host_composer_draft(host, scope_key, "");
        }
    }

    fn load_older_bot_direct_timeline(
        &mut self,
        bot_id: BotId,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let is_popped_out =
            self.session_popouts
                .is_open(&super::session_popout::SessionPopoutTarget::BotDirect {
                    bot_id: bot_id.clone(),
                    session_id: Some(session_id.clone()),
                });
        if is_popped_out {
            self.with_session_view_for_render(Some(&session_id), |this| {
                if this.timeline.session_id.as_ref() != Some(&session_id)
                    || this.agent_loading
                    || this.timeline_load_updates.upgrade().is_some()
                    || !this.timeline_has_older
                    || this.timeline_older_in_flight > 0
                {
                    return;
                }
                let Some(before_sequence) = this.timeline.items.first().map(|item| item.sequence)
                else {
                    return;
                };
                if !this.load_older_agent_timeline(
                    session_id.clone(),
                    before_sequence,
                    this.session_generation,
                    AGENT_TIMELINE_TURN_WINDOW,
                    cx,
                ) {
                    return;
                }
                this.timeline_older_in_flight += 1;
                cx.notify();
            });
            return;
        }
        if self.bot_shell.space_target.as_ref() != Some(&BotSpaceTarget::Bot(bot_id.clone()))
            || self.bot_shell.active_session_id_for_bot(&bot_id).as_ref() != Some(&session_id)
            || self.selected_session_id.as_ref() != Some(&session_id)
            || self.view_session_id.as_ref() != Some(&session_id)
            || self.timeline.session_id.as_ref() != Some(&session_id)
        {
            return;
        }
        if self.agent_loading
            || self.timeline_load_updates.upgrade().is_some()
            || !self.timeline_has_older
            || self.timeline_older_in_flight > 0
        {
            return;
        }
        let Some(before_sequence) = self.timeline.items.first().map(|item| item.sequence) else {
            return;
        };
        if !self.load_older_agent_timeline(
            session_id,
            before_sequence,
            self.session_generation,
            AGENT_TIMELINE_TURN_WINDOW,
            cx,
        ) {
            return;
        }
        self.timeline_older_in_flight += 1;
        cx.notify();
    }

    fn send_direct_bot_nsh_message(
        &mut self,
        bot_id: BotId,
        session_id: Option<VibexSessionId>,
        text_msg: String,
        attachments: Vec<MessageAttachment>,
        desired_runtime: Option<SessionRuntimeSelection>,
        cx: &mut Context<Self>,
    ) {
        self.dispatch_direct_bot_nsh_message(
            bot_id,
            session_id,
            text_msg,
            attachments,
            desired_runtime,
            true,
            true,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_direct_bot_nsh_message(
        &mut self,
        bot_id: BotId,
        session_id: Option<VibexSessionId>,
        text_msg: String,
        mut attachments: Vec<MessageAttachment>,
        desired_runtime: Option<SessionRuntimeSelection>,
        clear_composer_state: bool,
        clear_queue_pause: bool,
        cx: &mut Context<Self>,
    ) {
        let trimmed = vibex_bot_ui::inline_token::trim_message_preserving_inline_offsets(
            &text_msg,
            &mut attachments,
        );
        if trimmed.is_empty() && attachments.is_empty() {
            return;
        }
        let target_session_id =
            session_id.or_else(|| self.bot_shell.active_session_id_for_bot(&bot_id));
        let scope_key = self
            .bot_shell
            .direct_scope_key_for_bot(&bot_id, target_session_id.as_ref());
        if clear_composer_state {
            self.bot_shell.composer_attachments.remove(&scope_key);
            self.clear_bot_composer_draft(&scope_key);
        }
        if clear_queue_pause {
            self.bot_shell.composer_queue_paused.remove(&scope_key);
        }
        // Also clear legacy bot-only scope key if a topic session now exists.
        let legacy_scope_key = BotSpaceSnapshot::bot_scope_key(&bot_id);
        if legacy_scope_key != scope_key {
            if clear_composer_state {
                self.bot_shell
                    .composer_attachments
                    .remove(&legacy_scope_key);
                self.clear_bot_composer_draft(&legacy_scope_key);
            }
            if clear_queue_pause {
                self.bot_shell
                    .composer_queue_paused
                    .remove(&legacy_scope_key);
            }
        }

        if attachments.is_empty()
            && let Some(btw_question) = strip_btw_command(&trimmed)
        {
            self.ask_bot_btw_from_ui(bot_id, target_session_id, btw_question.to_string(), cx);
            return;
        }
        self.bot_shell.clear_fresh_chat_undo_target(&bot_id);
        let preview_line = if !trimmed.is_empty() {
            trimmed.clone()
        } else {
            attachments
                .first()
                .map(|att| format!("[{}]", att.label))
                .unwrap_or_default()
        };
        if !preview_line.is_empty() {
            self.bot_shell
                .bot_previews
                .insert(bot_id.clone(), preview_line);
        }
        self.bot_shell
            .bot_last_activity_ms
            .insert(bot_id.clone(), unix_timestamp_ms());

        let effective_runtime =
            desired_runtime.or_else(|| self.resolve_active_bot_runtime(&bot_id));

        if let Some(sid) = target_session_id.as_ref() {
            let viewing_this_topic = self.is_bot_stage_open()
                && self.bot_shell.space_target.as_ref()
                    == Some(&BotSpaceTarget::Bot(bot_id.clone()))
                && self.bot_shell.active_session_id_for_bot(&bot_id).as_ref() == Some(sid);
            if viewing_this_topic
                && (self.selected_session_id.as_ref() != Some(sid)
                    || self.view_session_id.as_ref() != Some(sid))
            {
                self.select_session(sid.clone(), cx);
            }
            if self.try_dispatch_bot_composer_message(
                sid,
                &trimmed,
                &attachments,
                effective_runtime.clone(),
                cx,
            ) {
                cx.notify();
                return;
            }
        }

        let Some(backend) = self.backend.clone() else {
            return;
        };
        if let Some(sid) = target_session_id.as_ref() {
            self.bot_shell.sending_session_ids.insert(sid.clone());
        } else {
            self.bot_shell.sending_bot_ids.insert(bot_id.clone());
        }
        self.bot_shell.action_error = None;
        cx.notify();

        let submitted_text = trimmed.clone();
        let submitted_attachments = attachments.clone();
        let persisted_user_count_before = target_session_id
            .as_ref()
            .map(|sid| self.count_persisted_user_messages(sid))
            .unwrap_or(0);
        let request = SendBotMessageRequest {
            bot_id: bot_id.clone(),
            session_id: target_session_id.clone(),
            text: trimmed,
            attachments,
            sender_label: Some("Owner (Desktop)".to_string()),
            desired_runtime: effective_runtime,
        };
        let runner =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { backend.bot().send_bot_message(request).await },
            );
        let task_bot_id = bot_id.clone();
        let task_sid = target_session_id.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(sid) = task_sid.as_ref() {
                    this.bot_shell.sending_session_ids.remove(sid);
                    this.bot_shell.session_send_tasks.remove(sid);
                } else {
                    this.bot_shell.sending_bot_ids.remove(&task_bot_id);
                    this.bot_shell.bot_send_tasks.remove(&task_bot_id);
                }
                match result {
                    Ok(Ok(items)) => {
                        if let Some(sid) = items.first().map(|item| item.session_id.clone()) {
                            if task_sid.is_none() {
                                this.register_bot_home_session(&task_bot_id, &sid);
                            }
                            let viewing_this_topic = this.is_bot_stage_open()
                                && this.bot_shell.space_target.as_ref()
                                    == Some(&BotSpaceTarget::Bot(task_bot_id.clone()))
                                && this
                                    .bot_shell
                                    .active_session_id_for_bot(&task_bot_id)
                                    .as_ref()
                                    == Some(&sid);
                            if viewing_this_topic && this.view_session_id.as_ref() != Some(&sid) {
                                this.select_session(sid, cx);
                            }
                        }
                        this.refresh_bots_snapshot(cx);
                        this.refresh_bot_detail(task_bot_id, cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell
                            .set_action_error(format_bot_backend_error(&err));
                        let persisted_now = task_sid
                            .as_ref()
                            .map(|sid| this.count_persisted_user_messages(sid))
                            .unwrap_or(0);
                        if persisted_now <= persisted_user_count_before {
                            this.restore_unsent_bot_draft_if_inactive(
                                &scope_key,
                                &submitted_text,
                                &submitted_attachments,
                            );
                        }
                    }
                    Err(err) => {
                        this.bot_shell.set_action_error(err.to_string());
                        let persisted_now = task_sid
                            .as_ref()
                            .map(|sid| this.count_persisted_user_messages(sid))
                            .unwrap_or(0);
                        if persisted_now <= persisted_user_count_before {
                            this.restore_unsent_bot_draft_if_inactive(
                                &scope_key,
                                &submitted_text,
                                &submitted_attachments,
                            );
                        }
                    }
                }
                this.maybe_drain_bot_composer_queue(cx);
                cx.notify();
            });
        });
        if let Some(sid) = target_session_id {
            self.bot_shell.session_send_tasks.insert(sid, task);
        } else {
            self.bot_shell.bot_send_tasks.insert(bot_id, task);
        }
    }

    fn send_room_bot_nsh_message(
        &mut self,
        room_id: String,
        text_msg: String,
        attachments: Vec<MessageAttachment>,
        cx: &mut Context<Self>,
    ) {
        self.dispatch_room_bot_nsh_message(room_id, text_msg, attachments, true, true, cx);
    }

    fn dispatch_room_bot_nsh_message(
        &mut self,
        room_id: String,
        text_msg: String,
        mut attachments: Vec<MessageAttachment>,
        clear_composer_state: bool,
        clear_queue_pause: bool,
        cx: &mut Context<Self>,
    ) {
        let trimmed = vibex_bot_ui::inline_token::trim_message_preserving_inline_offsets(
            &text_msg,
            &mut attachments,
        );
        if trimmed.is_empty() && attachments.is_empty() {
            return;
        }
        let scope_key = BotSpaceSnapshot::room_scope_key(&room_id);
        if clear_composer_state {
            self.bot_shell.composer_attachments.remove(&scope_key);
            self.clear_bot_composer_draft(&scope_key);
        }
        if clear_queue_pause {
            self.bot_shell.composer_queue_paused.remove(&scope_key);
        }

        let outgoing = format_room_message_with_attachments(&trimmed, &attachments);
        if outgoing.trim().is_empty() {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.sending_room_ids.insert(room_id.clone());
        self.bot_shell.action_error = None;
        let submitted_text = trimmed.clone();
        let submitted_attachments = attachments.clone();
        let preview_line = if !trimmed.is_empty() {
            trimmed
        } else {
            attachments
                .first()
                .map(|att| format!("[{}]", att.label))
                .unwrap_or_else(|| outgoing.clone())
        };
        self.bot_shell
            .room_previews
            .insert(room_id.clone(), preview_line);
        cx.notify();

        let rid = room_id.clone();
        let task_rid = room_id.clone();
        let map_rid = room_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .route_bot_room_message(
                    room_id,
                    "Owner (Desktop)".to_string(),
                    outgoing,
                    Vec::new(),
                )
                .await
        });
        let task = cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.sending_room_ids.remove(&task_rid);
                this.bot_shell.room_send_tasks.remove(&task_rid);
                match result {
                    Ok(Ok(outcome)) => {
                        if outcome.unreachable_members.is_empty() {
                            this.bot_shell.room_unreachable_members.remove(&rid);
                        } else {
                            this.bot_shell
                                .room_unreachable_members
                                .insert(rid.clone(), outcome.unreachable_members);
                        }
                        this.refresh_bots_snapshot(cx);
                        this.refresh_bot_room_messages(rid, cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell
                            .set_action_error(format_bot_backend_error(&err));
                        this.restore_unsent_bot_draft_if_inactive(
                            &scope_key,
                            &submitted_text,
                            &submitted_attachments,
                        );
                    }
                    Err(err) => {
                        this.bot_shell.set_action_error(err.to_string());
                        this.restore_unsent_bot_draft_if_inactive(
                            &scope_key,
                            &submitted_text,
                            &submitted_attachments,
                        );
                    }
                }
                this.maybe_drain_bot_composer_queue(cx);
                cx.notify();
            });
        });
        self.bot_shell.room_send_tasks.insert(map_rid, task);
    }

    pub(super) fn count_persisted_user_messages(&self, session_id: &VibexSessionId) -> usize {
        let items = if self.view_session_id.as_ref() == Some(session_id) {
            &self.timeline.items
        } else if let Some(view) = self.session_views.get(session_id.as_str()) {
            &view.timeline.items
        } else {
            return 0;
        };
        items
            .iter()
            .filter(|item| matches!(item.payload, TimelinePayload::UserMessage(_)))
            .count()
    }

    /// Restores an unsent Bot message into the host draft cache when the user
    /// already navigated away from `scope_key` before a pre-dispatch send
    /// failure settled. When `scope_key` is still mounted, the NSH composer
    /// restores directly from `PendingOutgoingState::reconcile_*`.
    pub(super) fn restore_unsent_bot_draft_if_inactive(
        &mut self,
        scope_key: &str,
        text: &str,
        attachments: &[MessageAttachment],
    ) {
        if self.active_bot_composer_scope_key().as_deref() == Some(scope_key) {
            return;
        }
        let has_draft = self
            .bot_shell
            .composer_drafts
            .get(scope_key)
            .is_some_and(|draft| !draft.trim().is_empty());
        let has_attachments = self
            .bot_shell
            .composer_attachments
            .get(scope_key)
            .is_some_and(|list| !list.is_empty());
        if has_draft || has_attachments {
            return;
        }
        if !text.trim().is_empty() {
            self.bot_shell
                .composer_drafts
                .insert(scope_key.to_string(), text.to_string());
            if let Some(host) = self.bot_shell.nsh_host.as_mut() {
                sync_bot_nsh_host_composer_draft(host, scope_key, text);
            }
        }
        if !attachments.is_empty() {
            self.bot_shell
                .composer_attachments
                .insert(scope_key.to_string(), attachments.to_vec());
        }
    }

    pub(super) fn append_text_to_active_bot_composer(
        &mut self,
        snippet: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(scope_key) = self.active_bot_composer_scope_key() else {
            return;
        };
        let existing = self
            .bot_shell
            .composer_drafts
            .get(&scope_key)
            .cloned()
            .unwrap_or_default();
        let next = if existing.trim().is_empty() {
            snippet.to_owned()
        } else {
            format!("{}\n{}", existing.trim_end(), snippet)
        };
        self.bot_shell
            .composer_drafts
            .insert(scope_key.clone(), next.clone());
        if let Some(host) = self.bot_shell.nsh_host.as_mut() {
            sync_bot_nsh_host_composer_draft(host, &scope_key, &next);
        }
        cx.notify();
    }

    pub(super) fn active_bot_composer_scope_key(&self) -> Option<String> {
        if matches!(self.bot_shell.nsh_subview, Some(BotNshSubView::CreateBot)) {
            return None;
        }
        match self.bot_shell.space_target.as_ref() {
            Some(BotSpaceTarget::Bot(bot_id)) => {
                Some(self.bot_shell.direct_scope_key_for_bot(bot_id, None))
            }
            Some(BotSpaceTarget::Room(room_id)) => Some(BotSpaceSnapshot::room_scope_key(room_id)),
            _ => None,
        }
    }

    pub(super) fn stage_bot_composer_path(
        &mut self,
        scope_key: &str,
        path: &Path,
        label_override: Option<String>,
    ) -> bool {
        let canonical = path.to_path_buf();
        let label = label_override
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                canonical
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(ToString::to_string)
            })
            .unwrap_or_else(|| canonical.to_string_lossy().to_string());
        let mime_type = super::attachment_mime_type(&canonical);
        let uri = Some(format!("file://{}", canonical.display()));
        let entry = self
            .bot_shell
            .composer_attachments
            .entry(scope_key.to_string())
            .or_default();
        if entry.iter().any(|existing| existing.uri == uri) {
            return false;
        }
        entry.push(MessageAttachment {
            label,
            mime_type,
            uri,
            inline_text_offset: None,
        });
        true
    }

    fn stage_bot_composer_image(&mut self, scope_key: &str, image: &Image) -> bool {
        match self.persist_composer_image(image) {
            Ok(path) => {
                let label = format!(
                    "{}.{}",
                    text("Pasted image", "粘贴的图片", "貼上的圖片"),
                    image.format().extension()
                );
                self.stage_bot_composer_path(scope_key, &path, Some(label))
            }
            Err(err) => {
                self.bot_shell.action_error =
                    Some(format!("clipboard image capture failed: {err}"));
                false
            }
        }
    }

    fn stage_bot_composer_pasted_text(&mut self, scope_key: &str, text: &str) -> bool {
        let Ok(path) = self.persist_composer_pasted_text(text) else {
            return false;
        };
        self.pasted_text_preview_cache.insert_for_path(&path, text);
        let label =
            crate::pasted_text_preview::pasted_text_attachment_label(text, self.resolved_locale());
        let uri = Some(format!("file://{}", path.display()));
        let entry = self
            .bot_shell
            .composer_attachments
            .entry(scope_key.to_string())
            .or_default();
        entry.push(MessageAttachment {
            label,
            mime_type: Some(vibex_core::PASTED_TEXT_ATTACHMENT_MIME_TYPE.to_string()),
            uri,
            inline_text_offset: None,
        });
        true
    }

    pub(super) fn paste_bot_composer_clipboard(
        &mut self,
        scope_key: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(clipboard) = cx.read_from_clipboard() else {
            return false;
        };
        let mut captured = false;
        for entry in clipboard.into_entries() {
            match entry {
                ClipboardEntry::Image(image) => {
                    captured |= self.stage_bot_composer_image(scope_key, &image);
                }
                ClipboardEntry::ExternalPaths(paths) => {
                    for path in paths.paths() {
                        captured |= self.stage_bot_composer_path(scope_key, path, None);
                    }
                }
                ClipboardEntry::String(string) => {
                    let mut captured_image = false;
                    if let Some((format, bytes)) = super::decode_html_data_image(&string.text) {
                        captured_image |= self
                            .stage_bot_composer_image(scope_key, &Image::from_bytes(format, bytes));
                    }
                    if let Some(meta) = string.metadata.as_deref()
                        && let Some((format, bytes)) = super::decode_html_data_image(meta)
                    {
                        captured_image |= self
                            .stage_bot_composer_image(scope_key, &Image::from_bytes(format, bytes));
                    }
                    if captured_image {
                        captured = true;
                        continue;
                    }
                    if crate::pasted_text_preview::should_collapse_pasted_text(&string.text) {
                        captured |= self.stage_bot_composer_pasted_text(scope_key, &string.text);
                    }
                }
            }
        }
        captured
    }

    fn pick_bot_composer_attachments(&mut self, scope_key: String, cx: &mut Context<Self>) {
        if self.bot_shell.attachment_picker_task.is_some() {
            return;
        }
        let dialog_title = text("Attach files", "添加附件", "新增附件").to_string();
        let picker = gpui_tokio::Tokio::spawn(cx, async move {
            rfd::AsyncFileDialog::new()
                .set_title(&dialog_title)
                .pick_files()
                .await
        });
        self.bot_shell.attachment_picker_task = Some(cx.spawn(async move |this, cx| {
            let picked = picker.await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.attachment_picker_task = None;
                if let Some(files) = picked {
                    for handle in files {
                        this.stage_bot_composer_path(&scope_key, handle.path(), None);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn preview_bot_attachment(&mut self, att: MessageAttachment, cx: &mut Context<Self>) {
        if vibex_core::is_pasted_text_attachment(&att) {
            self.open_message_pasted_text_preview(att, None, cx);
            return;
        }
        if vibex_ui::inline_token::attachment_is_image(&att) {
            self.open_message_attachment_preview_without_window(att, cx);
            return;
        }
        let Some(uri) = att.uri.as_deref() else {
            return;
        };
        let decoded_path = super::attachment_local_path(uri);
        let path_str = decoded_path.as_deref().unwrap_or(uri);
        if let Some(bot_id) = self.active_direct_bot_id()
            && let Some(home_dir) = self
                .bot_shell
                .selected_memory
                .as_ref()
                .filter(|m| m.bot_id == bot_id)
                .map(|m| m.home_dir.clone())
            && let Some(confined) = confine_path_to_home(&home_dir, path_str)
            && confined.is_file()
        {
            self.preview_nsh_workspace_file(bot_id, confined.to_string_lossy().to_string(), cx);
            return;
        }
        self.open_bot_path_external(path_str, cx);
    }

    fn preview_bot_composer_attachment(
        &mut self,
        scope_key: &str,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(att) = self
            .bot_shell
            .composer_attachments
            .get(scope_key)
            .and_then(|list| list.get(index))
            .cloned()
        else {
            return;
        };
        if vibex_core::is_pasted_text_attachment(&att) {
            self.open_bot_composer_pasted_text_preview(scope_key.to_string(), index, att, cx);
            return;
        }
        self.preview_bot_attachment(att, cx);
    }

    fn stop_direct_bot_nsh_generation(
        &mut self,
        bot_id: BotId,
        session_id: Option<VibexSessionId>,
        pause_queue: bool,
        cx: &mut Context<Self>,
    ) {
        let target_sid = session_id.or_else(|| self.bot_shell.active_session_id_for_bot(&bot_id));
        if let Some(sid) = target_sid.as_ref() {
            self.bot_shell.session_send_tasks.remove(sid);
            self.bot_shell.sending_session_ids.remove(sid);
        }
        self.bot_shell.bot_send_tasks.remove(&bot_id);
        self.bot_shell.sending_bot_ids.remove(&bot_id);
        let scope_key = self
            .bot_shell
            .direct_scope_key_for_bot(&bot_id, target_sid.as_ref());
        self.bot_shell.clear_queue_steer_for_scope(&scope_key);
        let legacy_scope_key = BotSpaceSnapshot::bot_scope_key(&bot_id);
        if legacy_scope_key != scope_key {
            self.bot_shell
                .clear_queue_steer_for_scope(&legacy_scope_key);
        }
        if pause_queue
            && self
                .bot_shell
                .composer_queue
                .get(&scope_key)
                .is_some_and(|q| !q.is_empty())
        {
            self.bot_shell.composer_queue_paused.insert(scope_key);
        }

        if let (Some(backend), Some(sid)) = (self.backend.clone(), target_sid) {
            if self.view_session_id.as_ref() == Some(&sid) {
                self.agent_turn_pending = false;
            }
            if let Some(account_id) = self
                .bot_shell
                .bots
                .iter()
                .find(|b| {
                    b.id == bot_id && b.backing_kind == vibex_core::BotBackingKind::CloudAssistant
                })
                .and_then(|b| b.cloud_assistant_account_id.clone())
            {
                self.cancel_cloud_assistant_turn_from_nsh(account_id, Some(sid), cx);
                return;
            }
            let bid = bot_id.clone();
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                backend
                    .agent()
                    .interrupt(vibex_backend::MutationRequest::new(sid))
                    .await
            });
            self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
                let result = runner.await;
                let _ = this.update(cx, |this, cx| {
                    if let Ok(Err(err)) = result {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    this.refresh_bots_snapshot(cx);
                    this.refresh_bot_detail(bid, cx);
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    fn room_linked_session_ids(&self, room_id: &str) -> Vec<VibexSessionId> {
        let room_ref = format!("bot_room:{room_id}");
        self.bot_shell
            .linked_sessions
            .iter()
            .filter(|link| link.external_ref.as_deref() == Some(room_ref.as_str()))
            .map(|link| link.session_id.clone())
            .collect()
    }

    fn stop_room_bot_nsh_generation(
        &mut self,
        room_id: String,
        pause_queue: bool,
        cx: &mut Context<Self>,
    ) {
        self.bot_shell.room_send_tasks.remove(&room_id);
        self.bot_shell.sending_room_ids.remove(&room_id);
        self.bot_shell.clear_room_streaming_for_room(&room_id);
        let scope_key = BotSpaceSnapshot::room_scope_key(&room_id);
        self.bot_shell.clear_queue_steer_for_scope(&scope_key);
        if pause_queue
            && self
                .bot_shell
                .composer_queue
                .get(&scope_key)
                .is_some_and(|q| !q.is_empty())
        {
            self.bot_shell.composer_queue_paused.insert(scope_key);
        }

        let session_ids = self.room_linked_session_ids(&room_id);

        if let Some(backend) = self.backend.clone()
            && !session_ids.is_empty()
        {
            let rid = room_id.clone();
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                for sid in session_ids {
                    let _ = backend
                        .agent()
                        .interrupt(vibex_backend::MutationRequest::new(sid))
                        .await;
                }
            });
            self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
                let _ = runner.await;
                let _ = this.update(cx, |this, cx| {
                    this.refresh_bots_snapshot(cx);
                    this.refresh_bot_room_messages(rid, cx);
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    fn enqueue_bot_composer_message(
        &mut self,
        scope_key: String,
        text_msg: String,
        mut attachments: Vec<MessageAttachment>,
        cx: &mut Context<Self>,
    ) {
        let trimmed = vibex_bot_ui::inline_token::trim_message_preserving_inline_offsets(
            &text_msg,
            &mut attachments,
        );
        if trimmed.is_empty() && attachments.is_empty() {
            return;
        }
        self.bot_shell.composer_attachments.remove(&scope_key);
        self.clear_bot_composer_draft(&scope_key);
        self.bot_shell.composer_queue_serial =
            self.bot_shell.composer_queue_serial.wrapping_add(1).max(1);
        let id = self.bot_shell.composer_queue_serial;
        self.bot_shell
            .composer_queue
            .entry(scope_key)
            .or_default()
            .push(BotComposerQueueItem {
                id,
                text: trimmed,
                attachments,
                created_at_ms: unix_timestamp_ms(),
            });
        cx.notify();
    }

    fn remove_queued_bot_composer_message(
        &mut self,
        scope_key: &str,
        queue_id: u64,
        cx: &mut Context<Self>,
    ) {
        if self.bot_shell.remove_queued_message(scope_key, queue_id) {
            cx.notify();
        }
    }

    fn sync_bot_topic_session_state(&mut self, _bot_id: &BotId, session: &AgentSession) {
        self.bot_shell.sync_home_session_snapshot(session);
        if self.view_session_id.as_ref() == Some(&session.id)
            && !matches!(
                session.state,
                AgentSessionState::Running | AgentSessionState::Initializing
            )
        {
            self.agent_turn_pending = false;
        }
    }

    fn send_queued_bot_composer_message_now(
        &mut self,
        scope_key: String,
        queue_id: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self
            .bot_shell
            .find_queued_message(&scope_key, queue_id)
            .cloned()
        else {
            return;
        };
        if self.bot_shell.is_queue_steer_active(&scope_key) {
            return;
        }

        if let Some((bot_id, session_id)) = BotSpaceSnapshot::parse_bot_scope_key(&scope_key) {
            let target_sid = session_id
                .clone()
                .or_else(|| self.bot_shell.active_session_id_for_bot(&bot_id));
            let is_btw =
                item.attachments.is_empty() && strip_btw_command(item.text.trim()).is_some();
            let is_busy = self.is_direct_session_busy_for_queue(&bot_id, target_sid.as_ref());
            if !is_busy || is_btw {
                if let Some(popped) = self
                    .bot_shell
                    .take_queued_message_preserving_pause(&scope_key, queue_id)
                {
                    self.dispatch_direct_bot_nsh_message(
                        bot_id,
                        session_id,
                        popped.text,
                        popped.attachments,
                        None,
                        false,
                        false,
                        cx,
                    );
                }
                cx.notify();
                return;
            }

            if let (Some(backend), Some(sid)) = (self.backend.clone(), target_sid.clone()) {
                if !self
                    .bot_shell
                    .begin_native_queue_steer(&scope_key, queue_id)
                {
                    return;
                }
                self.bot_shell.action_error = None;
                cx.notify();

                let authority_generation = self.authority_generation;
                let request = SteerAgentMessageRequest {
                    session_id: sid.clone(),
                    text: item.text.clone(),
                    attachments: item.attachments.clone(),
                    correlation_id: None,
                    prompt_context: None,
                    provenance: vibex_core::MessageProvenance::HumanInput,
                };
                let steer_sid = sid.clone();
                let runner = gpui_tokio::Tokio::spawn(cx, async move {
                    match backend
                        .bot()
                        .steer_bot_message(vibex_backend::MutationRequest::new(request))
                        .await
                    {
                        Ok(steer_result)
                            if steer_result.outcome == SteerMessageOutcome::Injected =>
                        {
                            DirectNativeSteerOutcome::Injected
                        }
                        Ok(steer_result)
                            if steer_result.outcome == SteerMessageOutcome::PromptRequired =>
                        {
                            let refreshed_session = backend
                                .agent()
                                .open_session(steer_sid)
                                .await
                                .ok()
                                .map(Box::new);
                            DirectNativeSteerOutcome::PromptRequired { refreshed_session }
                        }
                        // Non-owner turn (`bot_steer_requires_owner_turn`), unsupported
                        // provider/backend steering, or transient steer error falls back to
                        // serialized interrupt + `send_bot_message`.
                        Ok(_) | Err(_) => DirectNativeSteerOutcome::FallbackToInterrupt,
                    }
                });
                let task_scope_key = scope_key.clone();
                let task = cx.spawn(async move |this, cx| {
                    let result = runner.await;
                    let _ = this.update(cx, |this, cx| {
                        if this.authority_generation != authority_generation {
                            return;
                        }
                        match result {
                            Ok(DirectNativeSteerOutcome::Injected) => {
                                let removed = this
                                    .bot_shell
                                    .finish_native_queue_steer_injected(&task_scope_key, queue_id);
                                this.bot_shell.clear_fresh_chat_undo_target(&bot_id);
                                let preview_src = removed.as_ref().unwrap_or(&item);
                                let preview_line = if !preview_src.text.trim().is_empty() {
                                    preview_src.text.trim().to_string()
                                } else {
                                    preview_src
                                        .attachments
                                        .first()
                                        .map(|att| format!("[{}]", att.label))
                                        .unwrap_or_default()
                                };
                                if !preview_line.is_empty() {
                                    this.bot_shell
                                        .bot_previews
                                        .insert(bot_id.clone(), preview_line);
                                }
                                this.bot_shell
                                    .bot_last_activity_ms
                                    .insert(bot_id.clone(), unix_timestamp_ms());
                                this.refresh_bots_snapshot(cx);
                                this.refresh_bot_detail(bot_id, cx);
                                cx.notify();
                                return;
                            }
                            Ok(DirectNativeSteerOutcome::PromptRequired { refreshed_session }) => {
                                this.bot_shell
                                    .in_flight_queue_steers
                                    .remove(&task_scope_key);
                                this.bot_shell.queue_steer_tasks.remove(&task_scope_key);
                                let refreshed_state = refreshed_session.as_deref().map(|s| s.state);
                                if let Some(session) = refreshed_session {
                                    this.sync_bot_topic_session_state(&bot_id, &session);
                                    this.upsert_session_snapshot(*session);
                                }
                                if this
                                    .bot_shell
                                    .find_queued_message(&task_scope_key, queue_id)
                                    .is_none()
                                {
                                    cx.notify();
                                    return;
                                }
                                let sending_in_flight =
                                    this.bot_shell.sending_session_ids.contains(&sid)
                                        || this.bot_shell.sending_bot_ids.contains(&bot_id);
                                let fallback_busy =
                                    this.is_direct_session_busy_for_queue(&bot_id, Some(&sid));
                                match decide_prompt_required_next_action(
                                    refreshed_state,
                                    sending_in_flight,
                                    fallback_busy,
                                ) {
                                    PromptRequiredNextAction::DispatchNow => {
                                        if let Some(popped) =
                                            this.bot_shell.take_queued_message_preserving_pause(
                                                &task_scope_key,
                                                queue_id,
                                            )
                                        {
                                            this.dispatch_direct_bot_nsh_message(
                                                bot_id,
                                                session_id,
                                                popped.text,
                                                popped.attachments,
                                                None,
                                                false,
                                                false,
                                                cx,
                                            );
                                        }
                                        cx.notify();
                                        return;
                                    }
                                    PromptRequiredNextAction::WaitForSettleWithoutInterrupt => {
                                        this.bot_shell.arm_queue_steer_after_interrupt(
                                            &task_scope_key,
                                            queue_id,
                                            false,
                                        );
                                        cx.notify();
                                        return;
                                    }
                                    PromptRequiredNextAction::InterruptAndDispatch => {
                                        this.interrupt_and_dispatch_direct_queued_message(
                                            task_scope_key,
                                            queue_id,
                                            bot_id,
                                            Some(sid),
                                            session_id,
                                            cx,
                                        );
                                        return;
                                    }
                                }
                            }
                            Ok(DirectNativeSteerOutcome::FallbackToInterrupt) | Err(_) => {
                                this.bot_shell
                                    .in_flight_queue_steers
                                    .remove(&task_scope_key);
                                this.bot_shell.queue_steer_tasks.remove(&task_scope_key);
                            }
                        }

                        if this
                            .bot_shell
                            .find_queued_message(&task_scope_key, queue_id)
                            .is_none()
                        {
                            cx.notify();
                            return;
                        }

                        if !this.is_direct_session_busy_for_queue(&bot_id, Some(&sid)) {
                            if let Some(popped) = this
                                .bot_shell
                                .take_queued_message_preserving_pause(&task_scope_key, queue_id)
                            {
                                this.dispatch_direct_bot_nsh_message(
                                    bot_id,
                                    session_id,
                                    popped.text,
                                    popped.attachments,
                                    None,
                                    false,
                                    false,
                                    cx,
                                );
                            }
                            cx.notify();
                            return;
                        }

                        this.interrupt_and_dispatch_direct_queued_message(
                            task_scope_key,
                            queue_id,
                            bot_id,
                            Some(sid),
                            session_id,
                            cx,
                        );
                    });
                });
                self.bot_shell.queue_steer_tasks.insert(scope_key, task);
                return;
            }

            self.interrupt_and_dispatch_direct_queued_message(
                scope_key, queue_id, bot_id, target_sid, session_id, cx,
            );
        } else if let Some(room_id) = scope_key.strip_prefix("room:") {
            let room_id = room_id.to_string();
            if !self.is_room_busy_for_queue(&room_id) {
                if let Some(popped) = self
                    .bot_shell
                    .take_queued_message_preserving_pause(&scope_key, queue_id)
                {
                    self.dispatch_room_bot_nsh_message(
                        room_id,
                        popped.text,
                        popped.attachments,
                        false,
                        false,
                        cx,
                    );
                }
                cx.notify();
                return;
            }
            self.interrupt_and_dispatch_room_queued_message(scope_key, queue_id, room_id, cx);
        }
    }

    fn interrupt_and_dispatch_direct_queued_message(
        &mut self,
        scope_key: String,
        queue_id: u64,
        bot_id: BotId,
        target_sid: Option<VibexSessionId>,
        session_id: Option<VibexSessionId>,
        cx: &mut Context<Self>,
    ) {
        if self
            .bot_shell
            .find_queued_message(&scope_key, queue_id)
            .is_none()
        {
            self.bot_shell.clear_queue_steer_for_scope(&scope_key);
            cx.notify();
            return;
        }
        let (Some(backend), Some(sid)) = (self.backend.clone(), target_sid) else {
            if !self.is_direct_session_busy_for_queue(&bot_id, None) {
                if let Some(popped) = self
                    .bot_shell
                    .take_queued_message_preserving_pause(&scope_key, queue_id)
                {
                    self.dispatch_direct_bot_nsh_message(
                        bot_id,
                        session_id,
                        popped.text,
                        popped.attachments,
                        None,
                        false,
                        false,
                        cx,
                    );
                }
            } else {
                self.bot_shell
                    .arm_queue_steer_after_interrupt(&scope_key, queue_id, false);
            }
            cx.notify();
            return;
        };

        if !self
            .bot_shell
            .arm_queue_steer_after_interrupt(&scope_key, queue_id, true)
        {
            cx.notify();
            return;
        }
        self.bot_shell.action_error = None;
        cx.notify();

        let authority_generation = self.authority_generation;
        let interrupt_sid = sid.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .interrupt(vibex_backend::MutationRequest::new(interrupt_sid.clone()))
                .await?;
            Ok::<_, vibex_backend::BackendError>(
                backend.agent().open_session(interrupt_sid).await.ok(),
            )
        });
        let task_scope_key = scope_key.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if this.authority_generation != authority_generation {
                    return;
                }
                match result {
                    Ok(Ok(maybe_session)) => {
                        if let Some(session) = maybe_session {
                            this.upsert_session_snapshot(session.clone());
                            this.sync_bot_topic_session_state(&bot_id, &session);
                        }
                        let still_busy = this.is_direct_session_busy_for_queue(&bot_id, Some(&sid));
                        if let Some(item) = this
                            .bot_shell
                            .complete_queue_steer_interrupt(&task_scope_key, still_busy)
                        {
                            this.dispatch_direct_bot_nsh_message(
                                bot_id,
                                session_id,
                                item.text,
                                item.attachments,
                                None,
                                false,
                                false,
                                cx,
                            );
                        } else {
                            this.refresh_bots_snapshot(cx);
                            this.refresh_bot_detail(bot_id, cx);
                        }
                    }
                    Ok(Err(err)) => {
                        this.bot_shell
                            .fail_queue_steer_interrupt(&task_scope_key, err.message);
                    }
                    Err(err) => {
                        this.bot_shell.fail_queue_steer_interrupt(
                            &task_scope_key,
                            format!("Agent interrupt failed: {err}"),
                        );
                    }
                }
                cx.notify();
            });
        });
        self.bot_shell.queue_steer_tasks.insert(scope_key, task);
    }

    fn interrupt_and_dispatch_room_queued_message(
        &mut self,
        scope_key: String,
        queue_id: u64,
        room_id: String,
        cx: &mut Context<Self>,
    ) {
        if self
            .bot_shell
            .find_queued_message(&scope_key, queue_id)
            .is_none()
        {
            self.bot_shell.clear_queue_steer_for_scope(&scope_key);
            cx.notify();
            return;
        }
        let Some(backend) = self.backend.clone() else {
            self.bot_shell
                .arm_queue_steer_after_interrupt(&scope_key, queue_id, false);
            cx.notify();
            return;
        };

        let room_ref = format!("bot_room:{room_id}");
        let candidates: Vec<(BotId, VibexSessionId, Option<AgentSessionState>)> = self
            .bot_shell
            .linked_sessions
            .iter()
            .filter(|link| link.external_ref.as_deref() == Some(room_ref.as_str()))
            .map(|link| {
                let state = self
                    .registered_session(link.session_id.as_str())
                    .map(|session| session.state);
                (link.bot_id.clone(), link.session_id.clone(), state)
            })
            .collect();
        let streaming_bot_ids: HashSet<BotId> = self
            .bot_shell
            .room_streaming_replies
            .keys()
            .filter(|key| {
                key.0 == room_id
                    && !self
                        .bot_shell
                        .settling_room_streaming_replies
                        .contains(*key)
            })
            .map(|(_, bot_id)| bot_id.clone())
            .collect();
        let initial_targets = select_room_interrupt_targets(&candidates, &streaming_bot_ids);
        let member_bot_ids: Vec<BotId> = self
            .bot_shell
            .bot_rooms
            .iter()
            .find(|r| r.id == room_id)
            .map(|r| r.member_bot_ids.clone())
            .unwrap_or_default();

        if !self
            .bot_shell
            .arm_queue_steer_after_interrupt(&scope_key, queue_id, true)
        {
            cx.notify();
            return;
        }
        self.bot_shell.action_error = None;
        cx.notify();

        let authority_generation = self.authority_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let mut targets = initial_targets;
            if targets.is_empty() {
                let mut seen = HashSet::new();
                for bot_id in member_bot_ids {
                    if let Ok(links) = backend.bot().list_bot_sessions(bot_id).await {
                        for link in links {
                            if link.external_ref.as_deref() == Some(room_ref.as_str())
                                && seen.insert(link.session_id.clone())
                            {
                                targets.push((link.session_id, false));
                            }
                        }
                    }
                }
            }

            let mut updated_sessions = Vec::with_capacity(targets.len());
            let mut first_error: Option<String> = None;
            for (sid, known_active) in targets {
                if !known_active
                    && let Ok(session) = backend.agent().open_session(sid.clone()).await
                {
                    let is_active = matches!(
                        session.state,
                        AgentSessionState::Running
                            | AgentSessionState::Initializing
                            | AgentSessionState::NeedsInput
                    );
                    if !is_active {
                        updated_sessions.push(session);
                        continue;
                    }
                }
                match backend
                    .agent()
                    .interrupt(vibex_backend::MutationRequest::new(sid.clone()))
                    .await
                {
                    Ok(_) => {
                        if let Ok(session) = backend.agent().open_session(sid).await {
                            updated_sessions.push(session);
                        }
                    }
                    Err(err) => {
                        if first_error.is_none() {
                            first_error = Some(err.message);
                        }
                    }
                }
            }

            RoomInterruptOutcome {
                updated_sessions,
                first_error,
            }
        });
        let task_scope_key = scope_key.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if this.authority_generation != authority_generation {
                    return;
                }
                match result {
                    Ok(outcome) => {
                        for session in &outcome.updated_sessions {
                            this.upsert_session_snapshot(session.clone());
                        }
                        let any_registered_session_running =
                            this.room_linked_session_ids(&room_id).iter().any(|sid| {
                                this.registered_session(sid.as_str())
                                    .is_some_and(|session| {
                                        matches!(
                                            session.state,
                                            AgentSessionState::Running
                                                | AgentSessionState::Initializing
                                        )
                                    })
                            });
                        if let Some(item) = reconcile_room_interrupt_outcome(
                            &mut this.bot_shell,
                            &task_scope_key,
                            &room_id,
                            &outcome,
                            any_registered_session_running,
                        ) {
                            this.dispatch_room_bot_nsh_message(
                                room_id,
                                item.text,
                                item.attachments,
                                false,
                                false,
                                cx,
                            );
                        } else if outcome.first_error.is_none()
                            || !outcome.updated_sessions.is_empty()
                        {
                            this.refresh_bots_snapshot(cx);
                            this.refresh_bot_room_messages(room_id, cx);
                        }
                    }
                    Err(err) => {
                        this.bot_shell.fail_queue_steer_interrupt(
                            &task_scope_key,
                            format!("Room interrupt failed: {err}"),
                        );
                    }
                }
                cx.notify();
            });
        });
        self.bot_shell.queue_steer_tasks.insert(scope_key, task);
    }

    fn is_direct_session_busy_for_queue(
        &self,
        bot_id: &BotId,
        session_id: Option<&VibexSessionId>,
    ) -> bool {
        let target_sid = session_id
            .cloned()
            .or_else(|| self.bot_shell.active_session_id_for_bot(bot_id));
        if let Some(sid) = target_sid.as_ref() {
            if self.bot_shell.sending_session_ids.contains(sid) {
                return true;
            }
            if let Some(session) = self.registered_session(sid.as_str()) {
                return matches!(
                    session.state,
                    AgentSessionState::Running | AgentSessionState::Initializing
                );
            }
            if let Some(topic) = self
                .bot_shell
                .home_sessions_by_bot
                .get(bot_id)
                .and_then(|topics| topics.iter().find(|t| &t.session_id == sid))
            {
                return matches!(
                    topic.state,
                    AgentSessionState::Running | AgentSessionState::Initializing
                );
            }
            return false;
        }
        if self.bot_shell.sending_bot_ids.contains(bot_id) {
            return true;
        }
        self.bot_shell
            .statuses
            .iter()
            .find(|s| &s.bot.id == bot_id)
            .is_some_and(|s| {
                matches!(s.expression, BotExpressionState::Working) && s.active_workers.is_empty()
            })
    }

    fn is_room_busy_for_queue(&self, room_id: &str) -> bool {
        if self.bot_shell.sending_room_ids.contains(room_id)
            || self.bot_shell.has_active_room_streaming(room_id)
        {
            return true;
        }
        self.room_linked_session_ids(room_id).iter().any(|sid| {
            self.registered_session(sid.as_str())
                .is_some_and(|session| {
                    matches!(
                        session.state,
                        AgentSessionState::Running | AgentSessionState::Initializing
                    )
                })
        })
    }

    pub(super) fn maybe_drain_bot_composer_queue(&mut self, cx: &mut Context<Self>) {
        if self.bot_shell.composer_queue.is_empty() {
            return;
        }
        let candidate_keys: Vec<String> = self
            .bot_shell
            .composer_queue
            .iter()
            .filter(|(scope_key, queue)| {
                !queue.is_empty()
                    && !self
                        .bot_shell
                        .in_flight_queue_steers
                        .contains_key(*scope_key)
                    && (!self.bot_shell.composer_queue_paused.contains(*scope_key)
                        || self
                            .bot_shell
                            .pending_queue_steer_after_interrupt
                            .contains_key(*scope_key))
            })
            .map(|(k, _)| k.clone())
            .collect();

        for scope_key in candidate_keys {
            if let Some((bot_id, session_id)) = BotSpaceSnapshot::parse_bot_scope_key(&scope_key) {
                let is_busy = self.is_direct_session_busy_for_queue(&bot_id, session_id.as_ref());
                if let Some(item) = self
                    .bot_shell
                    .next_drainable_queued_message(&scope_key, is_busy)
                {
                    self.dispatch_direct_bot_nsh_message(
                        bot_id,
                        session_id,
                        item.text,
                        item.attachments,
                        None,
                        false,
                        false,
                        cx,
                    );
                }
            } else if let Some(room_id) = scope_key.strip_prefix("room:") {
                let is_busy = self.is_room_busy_for_queue(room_id);
                if let Some(item) = self
                    .bot_shell
                    .next_drainable_queued_message(&scope_key, is_busy)
                {
                    self.dispatch_room_bot_nsh_message(
                        room_id.to_string(),
                        item.text,
                        item.attachments,
                        false,
                        false,
                        cx,
                    );
                }
            }
        }
    }

    fn activate_bot_inline_token(
        &mut self,
        kind: String,
        target: String,
        raw: String,
        cx: &mut Context<Self>,
    ) {
        let target_trimmed = target.trim();
        if let Some(bot_id_raw) = target_trimmed.strip_prefix("vibex://bot/") {
            if let Ok(bot_id) = BotId::parse(bot_id_raw) {
                self.bot_shell.nsh_subview = None;
                self.bot_shell.nsh_file_preview = None;
                self.select_bot_space_bot(bot_id, cx);
                return;
            }
        } else if kind == "bot" {
            let needle = raw.trim().trim_start_matches('@');
            if let Some(bot_id) = self
                .bot_shell
                .bots
                .iter()
                .find(|b| b.name.eq_ignore_ascii_case(needle))
                .map(|b| b.id.clone())
            {
                self.bot_shell.nsh_subview = None;
                self.bot_shell.nsh_file_preview = None;
                self.select_bot_space_bot(bot_id, cx);
                return;
            }
        }

        if let Some(session_id_raw) = target_trimmed.strip_prefix("vibex://session/") {
            if let Ok(session_id) = VibexSessionId::parse(session_id_raw) {
                self.bot_shell.nsh_subview = None;
                self.exit_bot_mode(cx);
                if self.ui_state.workbench.active_tab != "agent" {
                    self.ui_state.workbench.active_tab = "agent".to_string();
                }
                self.select_session(session_id, cx);
                return;
            }
        } else if kind == "session"
            && let Ok(session_id) = VibexSessionId::parse(target_trimmed)
        {
            self.bot_shell.nsh_subview = None;
            self.exit_bot_mode(cx);
            if self.ui_state.workbench.active_tab != "agent" {
                self.ui_state.workbench.active_tab = "agent".to_string();
            }
            self.select_session(session_id, cx);
            return;
        }

        if let Some(surface_id_raw) = target_trimmed.strip_prefix("vibex://ui/").or_else(|| {
            (kind == "ui" || kind == "ui_surface")
                .then_some(target_trimmed)
                .filter(|s| !s.is_empty())
        }) {
            let surface_id_str = surface_id_raw.split(['?', '#']).next().unwrap_or("");
            if !surface_id_str.is_empty()
                && let Some(BotSpaceTarget::Bot(bot_id)) = self.bot_shell.space_target.clone()
                && let Some(session_id) = self.bot_shell.active_session_id_for_bot(&bot_id)
            {
                let timeline_items = if self.view_session_id.as_ref() == Some(&session_id) {
                    Some(self.timeline.items.as_slice())
                } else {
                    self.session_views
                        .get(session_id.as_str())
                        .map(|view| view.timeline.items.as_slice())
                };
                if let Some(items) = timeline_items
                    && let Ok(parsed_id) = vibex_core::UiSurfaceId::parse(surface_id_str)
                    && let Some(resolved) =
                        vibex_ui::resolve_session_ui_surfaces(items).remove(&parsed_id)
                    && matches!(
                        resolved.payload.mode,
                        UiSurfaceMode::Html | UiSurfaceMode::McpApp
                    )
                {
                    self.activate_bot_inline_canvas_deferred(
                        bot_id,
                        session_id,
                        resolved.payload,
                        true,
                        false,
                        cx,
                    );
                    return;
                }
            }
        }

        if target_trimmed.starts_with("http://") || target_trimmed.starts_with("https://") {
            self.open_bot_web_link(target_trimmed, cx);
            return;
        }

        if matches!(kind.as_str(), "file" | "image")
            || vibex_ui::markdown::is_file_url(target_trimmed)
            || vibex_ui::markdown::is_windows_drive_path(target_trimmed)
        {
            let raw_input = if target_trimmed.is_empty() {
                raw.trim()
            } else {
                target_trimmed
            };
            let active_bot_id = self.active_direct_bot_id();
            let search_roots = self.bot_file_search_roots(active_bot_id.as_ref());
            let Some(resolved) = resolve_bot_local_path(raw_input, &search_roots) else {
                return;
            };
            if kind == "image" || attachment_preview_image_format(&resolved, None).is_some() {
                let label = resolved
                    .file_name()
                    .and_then(|name| name.to_str())
                    .filter(|name| !name.is_empty())
                    .unwrap_or("Image")
                    .to_string();
                let mime_type = attachment_preview_image_format(&resolved, None)
                    .map(|format| format.mime_type().to_string());
                let attachment = MessageAttachment {
                    label,
                    mime_type,
                    uri: Some(format!("file://{}", resolved.to_string_lossy())),
                    inline_text_offset: None,
                };
                self.open_message_attachment_preview_without_window(attachment, cx);
                return;
            }
            if kind == "file"
                && let Some(bot_id) = active_bot_id
                && let Some(home_dir) = self
                    .bot_shell
                    .selected_memory
                    .as_ref()
                    .filter(|m| m.bot_id == bot_id)
                    .map(|m| m.home_dir.clone())
                && let Some(confined) = confine_path_to_home(&home_dir, &resolved.to_string_lossy())
                && confined.is_file()
            {
                self.preview_nsh_workspace_file(bot_id, confined.to_string_lossy().to_string(), cx);
                return;
            }
            self.open_bot_resolved_path(&resolved, cx);
        }
    }

    pub(super) fn active_direct_bot_id(&self) -> Option<BotId> {
        resolve_active_direct_bot_id(
            self.bot_shell.space_target.as_ref(),
            self.bot_shell.selected_bot_id.as_ref(),
        )
    }

    fn bot_file_search_roots(&self, bot_id: Option<&BotId>) -> Vec<PathBuf> {
        let mut roots = Vec::new();
        let mut push_unique = |path: PathBuf| {
            if !path.as_os_str().is_empty() && !roots.contains(&path) {
                roots.push(path);
            }
        };

        let mut relevant_bots: Vec<&BotRecord> = Vec::new();
        if let Some(target_bot_id) = bot_id {
            if let Some(memory) = self.bot_shell.selected_memory.as_ref()
                && &memory.bot_id == target_bot_id
            {
                push_unique(PathBuf::from(&memory.home_dir));
            }
            if !self.bot_shell.nsh_workspace_dir.trim().is_empty()
                && self
                    .bot_shell
                    .nsh_workspace_bot_id
                    .as_ref()
                    .is_none_or(|id| id == target_bot_id)
            {
                push_unique(PathBuf::from(self.bot_shell.nsh_workspace_dir.trim()));
            }
            if let Some(bot) = self.bot_shell.bots.iter().find(|b| &b.id == target_bot_id) {
                relevant_bots.push(bot);
            }
        } else if let Some(BotSpaceTarget::Room(room_id)) = self.bot_shell.space_target.as_ref()
            && let Some(room) = self.bot_shell.bot_rooms.iter().find(|r| &r.id == room_id)
        {
            if let Some(memory) = self.bot_shell.selected_memory.as_ref()
                && room.member_bot_ids.contains(&memory.bot_id)
            {
                push_unique(PathBuf::from(&memory.home_dir));
            }
            if !self.bot_shell.nsh_workspace_dir.trim().is_empty()
                && self
                    .bot_shell
                    .nsh_workspace_bot_id
                    .as_ref()
                    .is_some_and(|id| room.member_bot_ids.contains(id))
            {
                push_unique(PathBuf::from(self.bot_shell.nsh_workspace_dir.trim()));
            }
            for member_id in &room.member_bot_ids {
                if let Some(bot) = self.bot_shell.bots.iter().find(|b| &b.id == member_id) {
                    relevant_bots.push(bot);
                }
            }
        }

        let all_projects = self.projects_for_bot_ui();
        for bot in relevant_bots {
            let direct_project_id = match &bot.execution_policy {
                BotExecutionPolicy::DirectInWorkspace { project_id, .. } => Some(project_id),
                _ => None,
            };
            for project_id in direct_project_id
                .into_iter()
                .chain(bot.allowed_project_ids.iter())
            {
                if let Some(project) = all_projects.iter().find(|p| &p.id == project_id) {
                    push_unique(PathBuf::from(&project.root_path));
                }
                for (project, ws) in &self.workspaces {
                    if &project.id == project_id
                        && !self.is_bot_home_workspace_record(ws)
                        && !self.bot_shell.bot_owned_workspace_ids.contains(&ws.id)
                    {
                        push_unique(PathBuf::from(&ws.root_path));
                    }
                }
            }
        }

        roots
    }

    fn open_bot_resolved_path(&mut self, resolved: &Path, cx: &mut Context<Self>) {
        if let Err(err) = crate::platform::open_path_with_default_app(resolved) {
            self.bot_shell.action_error = Some(err.to_string());
            cx.notify();
        }
    }

    /// Opens a local link clicked inside Bot chat/doc Markdown: files confined
    /// to the active direct Bot's home directory open in the in-app workspace
    /// file preview, while other resolved paths open in the OS default app.
    fn open_bot_local_link(&mut self, raw_path: &str, cx: &mut Context<Self>) {
        let active_bot_id = self.active_direct_bot_id();
        let search_roots = self.bot_file_search_roots(active_bot_id.as_ref());
        let Some(resolved) = resolve_bot_local_path(raw_path, &search_roots) else {
            return;
        };
        if let Some(bot_id) = active_bot_id
            && let Some(home_dir) = self
                .bot_shell
                .selected_memory
                .as_ref()
                .filter(|m| m.bot_id == bot_id)
                .map(|m| m.home_dir.clone())
            && let Some(confined) = confine_path_to_home(&home_dir, &resolved.to_string_lossy())
            && confined.is_file()
        {
            self.preview_nsh_workspace_file(bot_id, confined.to_string_lossy().to_string(), cx);
            return;
        }
        self.open_bot_resolved_path(&resolved, cx);
    }

    /// Always opens a resolved local path in the OS default application
    /// (used by explicit "Open Externally" actions in the doc editor and file
    /// preview).
    fn open_bot_path_external(&mut self, raw_path: &str, cx: &mut Context<Self>) {
        let active_bot_id = self.active_direct_bot_id();
        let search_roots = self.bot_file_search_roots(active_bot_id.as_ref());
        let Some(resolved) = resolve_bot_local_path(raw_path, &search_roots) else {
            return;
        };
        self.open_bot_resolved_path(&resolved, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn create_bot_from_nsh(
        &mut self,
        name: String,
        description: String,
        custom_silhouette: Option<vibex_core::BotSilhouetteSpec>,
        tile_color: vibex_core::BotAvatarColor,
        reply_style: vibex_core::BotReplyStyle,
        autonomy_preset: vibex_core::BotAutonomyPreset,
        delegate_code_work: bool,
        allowed_project_ids: Vec<ProjectId>,
        remote_grants: Vec<vibex_bot_ui::BotCreateRemoteGrantDraft>,
        default_runtime: Option<SessionRuntimeSelection>,
        cx: &mut Context<Self>,
    ) {
        let trimmed_name = name.trim().to_string();
        if trimmed_name.is_empty() {
            self.bot_shell.action_error = Some(
                text(
                    "Bot name cannot be empty.",
                    "Bot 名称不能为空。",
                    "Bot 名稱不能為空。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let execution_policy = if delegate_code_work {
            BotExecutionPolicy::DelegateCodeWork
        } else if let Some(project_id) = allowed_project_ids.first().cloned() {
            BotExecutionPolicy::DirectInWorkspace { project_id }
        } else {
            self.bot_shell.action_error = Some(
                text(
                    "Select at least one project for direct workspace mode.",
                    "直接工作区模式至少需要选择一个项目。",
                    "直接工作區模式至少需要選擇一個專案。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        let Some(backend) = self.backend.clone() else {
            self.bot_shell.action_error = Some(
                text(
                    "Runtime backend is not ready.",
                    "运行时后端尚未就绪。",
                    "執行階段後端尚未就緒。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };

        let avatar_kind = match custom_silhouette {
            Some(spec) => match vibex_ui::bot_avatar::validate_silhouette(&spec) {
                Ok(valid) => BotAvatarKind::Silhouette { spec: valid.spec },
                Err(errs) => {
                    self.bot_shell.action_error = errs.into_iter().next();
                    cx.notify();
                    return;
                }
            },
            None => BotAvatarKind::default(),
        };

        if self.bot_shell.creating_bot.is_some() {
            return;
        }
        let avatar = BotAvatar {
            kind: avatar_kind,
            outfit: None,
            tile_color,
            revision: 1,
        };
        let trimmed_desc = description.trim().to_string();
        let request = CreateBotRequest {
            name: trimmed_name.clone(),
            description: (!trimmed_desc.is_empty()).then_some(trimmed_desc),
            template_id: None,
            avatar: Some(avatar.clone()),
            reply_style: Some(reply_style),
            soul: None,
            default_runtime: default_runtime.or_else(|| self.default_new_bot_runtime_fallback()),
            autonomy_preset: Some(autonomy_preset),
            execution_policy: Some(execution_policy),
            allowed_project_ids: allowed_project_ids.clone(),
            skill_project_ids: allowed_project_ids,
            memory_config: None,
            look_around: None,
        };
        self.bot_shell.creating_bot = Some(vibex_bot_ui::BotCreatingSnapshot {
            name: trimmed_name,
            avatar,
        });
        self.bot_shell.creating_bot_created_id = None;
        self.bot_shell.action_error = None;
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let bot = backend.bot().create_bot(request).await?;
            for draft in remote_grants {
                let _ = backend
                    .bot()
                    .set_remote_grant(vibex_core::SetBotRemoteGrantRequest {
                        bot_id: bot.id.clone(),
                        instance_id: draft.instance_id,
                        grant_kind: draft.grant_kind,
                        target_id: draft.target_id,
                        allow_code_mutation: draft.allow_code_mutation,
                    })
                    .await;
            }
            Ok::<_, vibex_backend::BackendError>(bot)
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(bot)) => {
                    this.bot_shell.creating_bot_created_id = Some(bot.id.clone());
                    this.bot_shell.nsh_subview = None;
                    this.bot_shell.nsh_file_preview = None;
                    this.bot_shell.selected_bot_id = Some(bot.id.clone());
                    this.bot_shell.space_target = Some(BotSpaceTarget::Bot(bot.id.clone()));
                    this.bot_shell
                        .bot_home_workspace_ids
                        .insert(bot.home_workspace_id.clone());
                    this.bot_shell
                        .bot_owned_workspace_ids
                        .insert(bot.home_workspace_id.clone());
                    if let Some(session_id) = bot.home_session_id.clone() {
                        this.register_bot_home_session(&bot.id, &session_id);
                        this.select_session(session_id, cx);
                    }
                    this.refresh_bots_snapshot(cx);
                    this.load_agent_overview(cx);
                    this.refresh_bot_detail(bot.id, cx);
                    cx.notify();
                }
                Ok(Err(err)) => {
                    this.bot_shell.creating_bot = None;
                    this.bot_shell.creating_bot_created_id = None;
                    this.bot_shell.action_error = Some(err.message);
                    cx.notify();
                }
                Err(err) => {
                    this.bot_shell.creating_bot = None;
                    this.bot_shell.creating_bot_created_id = None;
                    this.bot_shell.action_error = Some(err.to_string());
                    cx.notify();
                }
            });
        }));
    }

    fn set_bot_runtime_from_nsh(
        &mut self,
        bot_id: BotId,
        selection: SessionRuntimeSelection,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let active_session_id = self.bot_shell.active_session_id_for_bot(&bot_id);
        let prev_runtime = self.resolve_active_bot_runtime(&bot_id);
        let model_triple_changed = prev_runtime.as_ref().is_none_or(|prev| {
            prev.agent_id != selection.agent_id
                || prev.auth_source != selection.auth_source
                || prev.model != selection.model
        });

        self.bot_shell
            .optimistic_bot_runtimes
            .insert(bot_id.clone(), selection.clone());
        if let Some(sid) = active_session_id.as_ref() {
            self.optimistic_runtime_selections
                .insert(sid.as_str().to_string(), selection.clone());
        }
        self.runtime_preference_write_fence
            .begin(&selection.agent_id);
        let prev_agent_defaults = self
            .ui_state
            .composer
            .runtime_selections_by_agent
            .get(&selection.agent_id)
            .map(|existing| (existing.mode_id.clone(), existing.reasoning_effort.clone()));
        // Persist the actual model selection cleanly so `runtime_selections_by_model`
        // is never polluted with modes/efforts unsupported by this model, while
        // preserving saved per-agent mode/effort defaults when `selection` leaves them unset.
        self.persist_runtime_selection(&selection);
        if model_triple_changed {
            // Feed the shared frequency counter whenever the user switches
            // Agent/provider/model (not on pure effort/mode tweaks) so Bot
            // choices rank alongside Project choices on the next open.
            self.record_runtime_selection_use(&selection);
            self.queue_ui_state();
        }
        if let Some((prev_mode, prev_effort)) = prev_agent_defaults
            && let Some(saved_agent) = self
                .ui_state
                .composer
                .runtime_selections_by_agent
                .get_mut(&selection.agent_id)
        {
            let mut preserved = false;
            if saved_agent.mode_id.is_none() && prev_mode.is_some() {
                saved_agent.mode_id = prev_mode;
                preserved = true;
            }
            if saved_agent.reasoning_effort.is_none() && prev_effort.is_some() {
                saved_agent.reasoning_effort = prev_effort;
                preserved = true;
            }
            if preserved {
                self.queue_ui_state();
            }
        }
        self.bot_shell.action_error = None;
        cx.notify();

        let bid = bot_id.clone();
        let request = UpdateBotRequest {
            bot_id: bot_id.clone(),
            name: None,
            description: None,
            avatar: None,
            reply_style: None,
            soul: None,
            default_runtime: Some(selection),
            autonomy_preset: None,
            execution_policy: None,
            allowed_project_ids: None,
            skill_project_ids: None,
            memory_config: None,
            look_around: None,
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().update_bot(bot_id, request).await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(updated_bot)) => {
                        if let Some(cached) = this
                            .bot_shell
                            .bots
                            .iter_mut()
                            .find(|b| b.id == updated_bot.id)
                        {
                            cached.default_runtime = updated_bot.default_runtime.clone();
                        }
                        if let Some(status) = this
                            .bot_shell
                            .statuses
                            .iter_mut()
                            .find(|s| s.bot.id == updated_bot.id)
                        {
                            status.bot.default_runtime = updated_bot.default_runtime.clone();
                        }
                        this.bot_shell.optimistic_bot_runtimes.remove(&bid);
                        if let Some(sid) = active_session_id.as_ref() {
                            this.optimistic_runtime_selections.remove(sid.as_str());
                        }
                        if let Some(sid) = updated_bot.home_session_id.as_ref() {
                            this.optimistic_runtime_selections.remove(sid.as_str());
                        }
                        this.refresh_bots_snapshot(cx);
                        this.refresh_bot_detail(bid, cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.optimistic_bot_runtimes.remove(&bid);
                        if let Some(sid) = active_session_id.as_ref() {
                            this.optimistic_runtime_selections.remove(sid.as_str());
                        }
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.optimistic_bot_runtimes.remove(&bid);
                        if let Some(sid) = active_session_id.as_ref() {
                            this.optimistic_runtime_selections.remove(sid.as_str());
                        }
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    #[allow(clippy::too_many_arguments)]
    fn update_bot_profile_from_nsh(
        &mut self,
        bot_id: BotId,
        name: String,
        description: String,
        custom_silhouette: Option<vibex_core::BotSilhouetteSpec>,
        tile_color: vibex_core::BotAvatarColor,
        reply_style: vibex_core::BotReplyStyle,
        autonomy_preset: vibex_core::BotAutonomyPreset,
        delegate_code_work: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let trimmed_name = name.trim().to_string();
        if trimmed_name.is_empty() {
            self.bot_shell.action_error = Some(
                text(
                    "Bot name cannot be empty.",
                    "Bot 名称不能为空。",
                    "Bot 名稱不能為空。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let fallback_project_id = self.projects_for_bot_ui().first().map(|p| p.id.clone());
        let current_bot = self.bot_shell.bots.iter().find(|b| b.id == bot_id).cloned();
        let avatar_kind = match custom_silhouette {
            Some(spec) => match vibex_ui::bot_avatar::validate_silhouette(&spec) {
                Ok(valid) => BotAvatarKind::Silhouette { spec: valid.spec },
                Err(errs) => {
                    self.bot_shell.action_error = errs.into_iter().next();
                    cx.notify();
                    return;
                }
            },
            None => current_bot
                .as_ref()
                .map(|b| b.avatar.kind.clone())
                .unwrap_or_default(),
        };
        let outfit = current_bot.as_ref().and_then(|b| b.avatar.outfit);
        let revision = current_bot
            .as_ref()
            .map(|b| b.avatar.revision.saturating_add(1))
            .unwrap_or(1);
        let avatar = BotAvatar {
            kind: avatar_kind,
            outfit,
            tile_color,
            revision,
        };
        let is_cloud_assistant = current_bot
            .as_ref()
            .is_some_and(|b| b.backing_kind == vibex_core::BotBackingKind::CloudAssistant);
        let execution_policy = if is_cloud_assistant {
            None
        } else if delegate_code_work {
            Some(BotExecutionPolicy::DelegateCodeWork)
        } else {
            current_bot
                .as_ref()
                .and_then(|b| b.allowed_project_ids.first().cloned())
                .or(fallback_project_id)
                .map(|project_id| BotExecutionPolicy::DirectInWorkspace { project_id })
        };

        let bid = bot_id.clone();
        let request = UpdateBotRequest {
            bot_id: bot_id.clone(),
            name: Some(trimmed_name),
            description: Some(description.trim().to_string()),
            avatar: Some(avatar),
            reply_style: (!is_cloud_assistant).then_some(reply_style),
            soul: None,
            default_runtime: None,
            autonomy_preset: (!is_cloud_assistant).then_some(autonomy_preset),
            execution_policy,
            allowed_project_ids: None,
            skill_project_ids: None,
            memory_config: None,
            look_around: None,
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().update_bot(bot_id, request).await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(_)) => {
                        this.bot_shell.copy_notice = Some(
                            text("Profile saved.", "已保存设置。", "已儲存設定。").to_string(),
                        );
                        this.refresh_bots_snapshot(cx);
                        this.refresh_bot_detail(bid, cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn resolve_bot_elicitation_from_nsh(
        &mut self,
        bot_id: BotId,
        request: vibex_core::ResolveElicitationRequest,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.action_error = None;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .resolve_elicitation(vibex_backend::MutationRequest::new(request))
                .await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(_)) => {
                        this.refresh_bots_snapshot(cx);
                        this.refresh_bot_detail(bot_id, cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn sync_bot_ui_surfaces_with_hint(
        &mut self,
        cx: &mut Context<Self>,
        has_ui_surface_hint: Option<bool>,
    ) {
        if !self.is_bot_stage_open() {
            return;
        }
        let Some(BotSpaceTarget::Bot(bot_id)) = self.bot_shell.space_target.clone() else {
            self.reclaim_bot_canvases_outside_session(None, cx);
            return;
        };
        let Some(active_session_id) = self.bot_shell.active_session_id_for_bot(&bot_id) else {
            self.reclaim_bot_canvases_outside_session(None, cx);
            return;
        };
        self.reclaim_bot_canvases_outside_session(Some(&active_session_id), cx);

        if has_ui_surface_hint == Some(false) {
            return;
        }

        let timeline_items = if self.view_session_id.as_ref() == Some(&active_session_id) {
            self.timeline.items.as_slice()
        } else if let Some(view) = self.session_views.get(active_session_id.as_str()) {
            view.timeline.items.as_slice()
        } else {
            return;
        };
        if has_ui_surface_hint.is_none()
            && !timeline_items
                .iter()
                .any(|item| matches!(item.payload, TimelinePayload::UiSurface(_)))
        {
            return;
        }

        let tail_start_seq = timeline_items
            .len()
            .checked_sub(6)
            .and_then(|idx| timeline_items.get(idx))
            .map(|item| item.sequence)
            .unwrap_or(0);

        let resolved_map = vibex_ui::resolve_session_ui_surfaces(timeline_items);
        let mut html_surfaces: Vec<(vibex_ui::ResolvedUiSurface, Option<i64>)> = resolved_map
            .into_values()
            .filter(|resolved| {
                matches!(
                    resolved.payload.mode,
                    UiSurfaceMode::Html | UiSurfaceMode::McpApp
                )
            })
            .map(|resolved| {
                let latest_ts = timeline_items
                    .iter()
                    .rev()
                    .find(|item| item.sequence == resolved.latest_sequence)
                    .map(|item| item.timestamp_ms);
                (resolved, latest_ts)
            })
            .collect();
        if html_surfaces.is_empty() {
            return;
        }
        html_surfaces.sort_by_key(|(resolved, _)| std::cmp::Reverse(resolved.latest_sequence));

        for (resolved, _) in &html_surfaces {
            self.ensure_ui_surface_snapshot_loaded_for(&active_session_id, &resolved.payload, cx);
        }

        if !self.can_host_bot_inline_canvas(cx) {
            return;
        }

        let is_dark = cx.theme().is_dark();

        // 1. Live-refresh any already-loaded Bot canvas (inline or side panel)
        //    whenever its revision or desktop theme polarity changes.
        let active_side_id = self.bot_shell.canvas_manager.active_side_surface_id();
        for (resolved, _) in &html_surfaces {
            let sid = resolved.payload.surface_id.as_str();
            if self
                .bot_shell
                .canvas_manager
                .needs_refresh(sid, resolved.payload.revision, is_dark)
            {
                let in_side = active_side_id.as_deref() == Some(sid);
                self.activate_bot_inline_canvas_deferred(
                    bot_id.clone(),
                    active_session_id.clone(),
                    resolved.payload.clone(),
                    in_side,
                    false,
                    cx,
                );
            }
        }

        // 2. Auto-activate inline live canvas inside the chat card (never
        //    auto-opening the side panel) for freshly streamed canvases OR the
        //    single latest canvas in the conversation tail.
        let mut activated_tail_once = false;
        for (idx, (resolved, latest_ts)) in html_surfaces.into_iter().enumerate() {
            if matches!(
                resolved.effective_status,
                UiSurfaceStatus::Dismissed | UiSurfaceStatus::Error
            ) {
                continue;
            }
            let sid = resolved.payload.surface_id.as_str();
            if self.bot_shell.canvas_manager.has_live_or_loading(sid) {
                continue;
            }
            let auto_key = format!("bot:{sid}:{}", resolved.payload.revision);
            if self.ui_surface_auto_activated.contains(&auto_key) {
                continue;
            }
            let is_fresh = latest_ts.is_some_and(|ts| ts >= self.app_started_at_ms);
            let is_latest_in_tail =
                idx == 0 && !activated_tail_once && resolved.latest_sequence >= tail_start_seq;
            if is_fresh || is_latest_in_tail {
                self.ui_surface_auto_activated.insert(auto_key);
                if is_latest_in_tail {
                    activated_tail_once = true;
                }
                self.activate_bot_inline_canvas_deferred(
                    bot_id.clone(),
                    active_session_id.clone(),
                    resolved.payload,
                    false,
                    false,
                    cx,
                );
            }
        }
    }

    fn submit_bot_ui_surface_from_nsh(
        &mut self,
        bot_id: BotId,
        request: vibex_core::SubmitUiSurfaceRequest,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.action_error = None;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .submit_ui_surface(vibex_backend::MutationRequest::new(request))
                .await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(_)) => {
                        this.refresh_bots_snapshot(cx);
                        this.refresh_bot_detail(bot_id, cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn dismiss_bot_ui_surface_from_nsh(
        &mut self,
        bot_id: BotId,
        request: vibex_core::DismissUiSurfaceRequest,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.action_error = None;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .dismiss_ui_surface(vibex_backend::MutationRequest::new(request))
                .await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(_)) => {
                        this.refresh_bots_snapshot(cx);
                        this.refresh_bot_detail(bot_id, cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn create_bot_routine_from_nsh(
        &mut self,
        bot_id: BotId,
        title: String,
        prompt: String,
        preset: BotRoutinePreset,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let title = title.trim().to_string();
        let prompt = prompt.trim().to_string();
        if title.is_empty() || prompt.is_empty() {
            self.bot_shell.action_error = Some(
                text(
                    "Enter both a routine title and instructions.",
                    "请填写例行任务标题与执行说明。",
                    "請填寫例行任務標題與執行說明。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let request = CreateBotRoutineRequest {
            bot_id: bot_id.clone(),
            title,
            prompt,
            schedule: preset.to_schedule(unix_timestamp_ms()),
            mode: ScheduledTaskBotRoutineMode::HomeSession,
            precheck: ScheduledTaskPrecheckKind::None,
            target_session_id: None,
            delivery_session_id: None,
        };
        self.bot_shell.action_error = None;
        cx.notify();

        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().create_bot_routine(request).await
        });
        self.bot_shell.routine_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(_)) => {
                        this.bot_shell.copy_notice = Some(
                            text("Routine created.", "已创建例行任务。", "已建立例行任務。")
                                .to_string(),
                        );
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                this.refresh_bot_detail(bid, cx);
                cx.notify();
            });
        }));
    }

    fn open_nsh_doc_editor(
        &mut self,
        bot_id: BotId,
        target: BotDocTarget,
        title_override: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let bot = self.bot_shell.bots.iter().find(|b| b.id == bot_id);
        let bot_name = bot
            .map(|b| b.name.clone())
            .unwrap_or_else(|| "Bot".to_string());
        let mem = self
            .bot_shell
            .selected_memory
            .as_ref()
            .filter(|m| m.bot_id == bot_id);

        let is_remote = self.local_authority().is_none();
        let (title, content, max_lines, max_bytes) = match &target {
            BotDocTarget::GlobalMemory => (
                "MEMORY.md".to_string(),
                mem.map(|m| m.global_markdown.clone()).unwrap_or_default(),
                mem.map(|m| m.global_max_lines).unwrap_or(200),
                mem.map(|m| m.global_max_bytes).unwrap_or(16 * 1024),
            ),
            BotDocTarget::Soul => (
                "SOUL.md".to_string(),
                bot.map(|b| b.soul.clone()).unwrap_or_default(),
                400,
                32 * 1024,
            ),
            BotDocTarget::Topic { slug } => {
                let title = title_override.unwrap_or_else(|| format!("{slug}.md"));
                let content = if is_remote {
                    String::new()
                } else {
                    mem.and_then(|m| resolve_bot_doc_path(&m.home_dir, &target))
                        .and_then(|p| read_bot_topic_doc_bounded(&p))
                        .unwrap_or_default()
                };
                (title, content, 200, 16 * 1024)
            }
            BotDocTarget::NewTopic => (String::new(), String::new(), 200, 16 * 1024),
        };

        let file_path = match &target {
            BotDocTarget::GlobalMemory | BotDocTarget::Topic { .. } => mem
                .and_then(|m| resolve_bot_doc_path(&m.home_dir, &target))
                .map(|p| p.to_string_lossy().to_string()),
            BotDocTarget::Soul => mem.filter(|m| !m.home_dir.trim().is_empty()).map(|m| {
                Path::new(&m.home_dir)
                    .join("SOUL.md")
                    .to_string_lossy()
                    .to_string()
            }),
            BotDocTarget::NewTopic => None,
        };

        let remote_topic_slug = match (&target, is_remote) {
            (BotDocTarget::Topic { slug }, true) => Some(slug.clone()),
            _ => None,
        };
        self.bot_shell.nsh_file_preview = None;
        self.bot_shell.nsh_subview = Some(BotNshSubView::MemoryDoc(BotDocEditorSnapshot {
            bot_id: bot_id.clone(),
            bot_name,
            target,
            title,
            content,
            file_path,
            max_lines,
            max_bytes,
            saving: false,
            error: None,
        }));
        cx.notify();

        if let Some(slug) = remote_topic_slug
            && let Some(backend) = self.backend.clone()
        {
            let expected_bot_id = bot_id.clone();
            let expected_slug = slug.clone();
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                backend
                    .bot()
                    .read_bot_doc(bot_id, vibex_core::BotDocKind::Topic { slug })
                    .await
            });
            cx.spawn(async move |this, cx| {
                if let Ok(Ok(resp)) = runner.await {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(BotNshSubView::MemoryDoc(doc)) =
                            this.bot_shell.nsh_subview.as_mut()
                            && doc.bot_id == expected_bot_id
                            && matches!(&doc.target, BotDocTarget::Topic { slug } if slug == &expected_slug)
                        {
                            doc.content = resp.content;
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
    }

    fn save_nsh_doc_editor(
        &mut self,
        bot_id: BotId,
        target: BotDocTarget,
        title: String,
        content: String,
        cx: &mut Context<Self>,
    ) {
        match target.clone() {
            BotDocTarget::Soul => {
                let Some(backend) = self.backend.clone() else {
                    self.set_nsh_doc_error(
                        text(
                            "Runtime backend is not ready.",
                            "运行时后端尚未就绪。",
                            "執行階段後端尚未就緒。",
                        )
                        .to_string(),
                        cx,
                    );
                    return;
                };
                if let Some(BotNshSubView::MemoryDoc(doc)) = self.bot_shell.nsh_subview.as_mut() {
                    doc.saving = true;
                    doc.error = None;
                }
                cx.notify();

                let bid = bot_id.clone();
                let saved_content = content.clone();
                let runner = gpui_tokio::Tokio::spawn(cx, async move {
                    backend
                        .bot()
                        .update_bot(
                            bot_id.clone(),
                            UpdateBotRequest {
                                bot_id,
                                name: None,
                                description: None,
                                avatar: None,
                                reply_style: None,
                                soul: Some(content),
                                default_runtime: None,
                                autonomy_preset: None,
                                execution_policy: None,
                                allowed_project_ids: None,
                                skill_project_ids: None,
                                memory_config: None,
                                look_around: None,
                            },
                        )
                        .await
                });
                self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
                    let result = runner.await;
                    let _ = this.update(cx, |this, cx| match result {
                        Ok(Ok(_)) => {
                            if let Some(BotNshSubView::MemoryDoc(doc)) =
                                this.bot_shell.nsh_subview.as_mut()
                            {
                                doc.saving = false;
                                doc.content = saved_content;
                                doc.error = None;
                            }
                            this.bot_shell.copy_notice =
                                Some(text("Saved.", "已保存。", "已儲存。").to_string());
                            this.refresh_bots_snapshot(cx);
                            this.refresh_bot_detail(bid, cx);
                            cx.notify();
                        }
                        Ok(Err(err)) => {
                            this.set_nsh_doc_error(err.message, cx);
                        }
                        Err(err) => {
                            this.set_nsh_doc_error(err.to_string(), cx);
                        }
                    });
                }));
            }
            BotDocTarget::GlobalMemory | BotDocTarget::Topic { .. } => {
                if self.local_authority().is_none() {
                    let Some(backend) = self.backend.clone() else {
                        self.set_nsh_doc_error(
                            text(
                                "Runtime backend is not ready.",
                                "运行时后端尚未就绪。",
                                "執行階段後端尚未就緒。",
                            )
                            .to_string(),
                            cx,
                        );
                        return;
                    };
                    let doc_kind = match &target {
                        BotDocTarget::GlobalMemory => vibex_core::BotDocKind::GlobalMemory,
                        BotDocTarget::Topic { slug } => {
                            vibex_core::BotDocKind::Topic { slug: slug.clone() }
                        }
                        _ => return,
                    };
                    if let Some(BotNshSubView::MemoryDoc(doc)) = self.bot_shell.nsh_subview.as_mut()
                    {
                        doc.saving = true;
                        doc.error = None;
                    }
                    cx.notify();
                    let bid = bot_id.clone();
                    let runner = gpui_tokio::Tokio::spawn(cx, async move {
                        backend.bot().write_bot_doc(bot_id, doc_kind, content).await
                    });
                    self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
                        let result = runner.await;
                        let _ = this.update(cx, |this, cx| match result {
                            Ok(Ok(written)) => {
                                if let Some(BotNshSubView::MemoryDoc(doc)) =
                                    this.bot_shell.nsh_subview.as_mut()
                                {
                                    doc.saving = false;
                                    doc.content = written.content;
                                    doc.error = None;
                                }
                                this.bot_shell.copy_notice = Some(if written.redacted_count > 0 {
                                    text_filled(
                                        "Saved ({count} secret(s) scrubbed).",
                                        "已保存（已脱敏 {count} 处密钥）。",
                                        "已儲存（已脫敏 {count} 處金鑰）。",
                                        &[("count", written.redacted_count.to_string())],
                                    )
                                } else {
                                    text("Saved.", "已保存。", "已儲存。").to_string()
                                });
                                this.refresh_bot_detail(bid.clone(), cx);
                                if !this.bot_shell.nsh_workspace_dir.is_empty() {
                                    let dir = this.bot_shell.nsh_workspace_dir.clone();
                                    this.browse_nsh_workspace_dir(bid, dir, cx);
                                }
                                cx.notify();
                            }
                            Ok(Err(err)) => {
                                this.set_nsh_doc_error(err.message, cx);
                            }
                            Err(err) => {
                                this.set_nsh_doc_error(err.to_string(), cx);
                            }
                        });
                    }));
                    return;
                }
                let Some(home_dir) = self
                    .bot_shell
                    .selected_memory
                    .as_ref()
                    .filter(|m| m.bot_id == bot_id)
                    .map(|m| m.home_dir.clone())
                else {
                    self.set_nsh_doc_error(
                        text(
                            "Unable to resolve local memory file path.",
                            "无法解析本地记忆文件路径。",
                            "無法解析本機記憶檔案路徑。",
                        )
                        .to_string(),
                        cx,
                    );
                    return;
                };
                let Some(path) = resolve_bot_doc_path(&home_dir, &target) else {
                    self.set_nsh_doc_error(
                        text(
                            "Unable to resolve local memory file path.",
                            "无法解析本地记忆文件路径。",
                            "無法解析本機記憶檔案路徑。",
                        )
                        .to_string(),
                        cx,
                    );
                    return;
                };
                match write_bot_doc_file(&path, &content) {
                    Ok(redacted_count) => {
                        let written = read_bot_topic_doc_bounded(&path).unwrap_or(content);
                        if let Some(BotNshSubView::MemoryDoc(doc)) =
                            self.bot_shell.nsh_subview.as_mut()
                        {
                            doc.saving = false;
                            doc.content = written;
                            doc.error = None;
                        }
                        self.bot_shell.copy_notice = Some(if redacted_count > 0 {
                            text_filled(
                                "Saved ({count} secret(s) scrubbed).",
                                "已保存（已脱敏 {count} 处密钥）。",
                                "已儲存（已脫敏 {count} 處金鑰）。",
                                &[("count", redacted_count.to_string())],
                            )
                        } else {
                            text("Saved.", "已保存。", "已儲存。").to_string()
                        });
                        self.refresh_bot_detail(bot_id, cx);
                        if !self.bot_shell.nsh_workspace_dir.is_empty() {
                            self.bot_shell.nsh_workspace_files =
                                list_nsh_workspace_dir(&self.bot_shell.nsh_workspace_dir);
                        }
                        cx.notify();
                    }
                    Err(err) => {
                        self.set_nsh_doc_error(err, cx);
                    }
                }
            }
            BotDocTarget::NewTopic => {
                let trimmed = content.trim().to_string();
                if trimmed.is_empty() {
                    self.set_nsh_doc_error(
                        text(
                            "Memory note cannot be empty.",
                            "记忆内容不能为空。",
                            "記憶內容不能為空。",
                        )
                        .to_string(),
                        cx,
                    );
                    return;
                }
                let Some(backend) = self.backend.clone() else {
                    self.set_nsh_doc_error(
                        text(
                            "Runtime backend is not ready.",
                            "运行时后端尚未就绪。",
                            "執行階段後端尚未就緒。",
                        )
                        .to_string(),
                        cx,
                    );
                    return;
                };
                if let Some(BotNshSubView::MemoryDoc(doc)) = self.bot_shell.nsh_subview.as_mut() {
                    doc.saving = true;
                    doc.error = None;
                }
                cx.notify();

                let topic_name = {
                    let t = title.trim();
                    (!t.is_empty()).then(|| t.to_string())
                };
                let scope = if topic_name.is_some() {
                    BotMemoryScope::Topic
                } else {
                    BotMemoryScope::Global
                };
                let request = SaveBotMemoryRequest {
                    bot_id: bot_id.clone(),
                    scope,
                    topic: topic_name,
                    note: trimmed,
                };
                let runner = gpui_tokio::Tokio::spawn(cx, async move {
                    backend.bot().save_memory(request).await
                });
                self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
                    let result = runner.await;
                    let _ = this.update(cx, |this, cx| match result {
                        Ok(Ok(_)) => {
                            this.bot_shell.nsh_subview = None;
                            this.bot_shell.copy_notice =
                                Some(text("Saved.", "已保存。", "已儲存。").to_string());
                            this.refresh_bot_detail(bot_id, cx);
                            cx.notify();
                        }
                        Ok(Err(err)) => {
                            this.set_nsh_doc_error(err.message, cx);
                        }
                        Err(err) => {
                            this.set_nsh_doc_error(err.to_string(), cx);
                        }
                    });
                }));
            }
        }
    }

    fn set_nsh_doc_error(&mut self, message: String, cx: &mut Context<Self>) {
        if let Some(BotNshSubView::MemoryDoc(doc)) = self.bot_shell.nsh_subview.as_mut() {
            doc.saving = false;
            doc.error = Some(message);
        } else {
            self.bot_shell.action_error = Some(message);
        }
        cx.notify();
    }

    fn set_bot_project_access_from_nsh(
        &mut self,
        bot_id: BotId,
        project_id: ProjectId,
        grant: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(bot) = self.bot_shell.bots.iter().find(|b| b.id == bot_id) else {
            return;
        };
        let mut allowed = bot.allowed_project_ids.clone();
        if grant {
            if !allowed.contains(&project_id) {
                allowed.push(project_id);
            }
        } else {
            allowed.retain(|p| p != &project_id);
        }
        let bid = bot_id.clone();
        let request = UpdateBotRequest {
            bot_id: bot_id.clone(),
            name: None,
            description: None,
            avatar: None,
            reply_style: None,
            soul: None,
            default_runtime: None,
            autonomy_preset: None,
            execution_policy: None,
            allowed_project_ids: Some(allowed),
            skill_project_ids: None,
            memory_config: None,
            look_around: None,
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().update_bot(bot_id, request).await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bid, cx);
            });
        }));
    }

    #[allow(clippy::too_many_arguments)]
    fn toggle_bot_remote_instance_grant_from_nsh(
        &mut self,
        bot_id: BotId,
        instance_id: String,
        grant_kind: vibex_core::BotRemoteGrantKind,
        target_id: Option<String>,
        allow_code_mutation: bool,
        grant_id: Option<String>,
        grant: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            if grant {
                backend
                    .bot()
                    .set_remote_grant(vibex_core::SetBotRemoteGrantRequest {
                        bot_id,
                        instance_id,
                        grant_kind,
                        target_id,
                        allow_code_mutation,
                    })
                    .await
                    .map(|_| ())
            } else if let Some(id) = grant_id {
                backend.bot().remove_remote_grant(id).await.map(|_| ())
            } else {
                Ok(())
            }
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bid, cx);
            });
        }));
    }

    fn open_colleague_link_dialog_from_nsh(&mut self, cx: &mut Context<Self>) {
        self.bot_shell.colleague_link_dialog.open = true;
        self.bot_shell.colleague_link_dialog.connect_error = None;
        self.bot_shell.colleague_link_dialog.invite_error = None;
        cx.notify();
        self.refresh_peer_catalog(cx);
        self.refresh_lan_nearby_colleagues_from_nsh(cx);
        self.start_peer_lan_window_poller_from_nsh(cx);
        self.refresh_colleague_remote_methods_and_invite_from_nsh(cx);
    }

    fn refresh_colleague_remote_methods_and_invite_from_nsh(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            match backend.device().remote_connectivity_snapshot().await {
                Ok(snapshot) => build_colleague_remote_methods_from_snapshot(&snapshot),
                Err(_) => match backend.device().pairing_publications().await {
                    Ok(publications) => {
                        build_colleague_remote_methods_from_publications(&publications)
                    }
                    Err(_) => default_colleague_remote_methods(),
                },
            }
        });
        self.bot_shell.colleague_link_task = Some(cx.spawn(async move |this, cx| {
            let Ok(methods) = runner.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if !this.bot_shell.colleague_link_dialog.open {
                    return;
                }
                let selected = preferred_colleague_invite_method(
                    this.bot_shell.colleague_link_dialog.selected_invite_method,
                    &methods,
                );
                this.bot_shell.colleague_link_dialog.remote_methods = methods;
                this.bot_shell.colleague_link_dialog.selected_invite_method = selected;
                this.sync_colleague_invite_for_selected_method(cx);
                cx.notify();
            });
        }));
    }

    fn select_colleague_invite_method_from_nsh(
        &mut self,
        method: vibex_bot_ui::bridge::BotLinkRemoteMethod,
        cx: &mut Context<Self>,
    ) {
        self.bot_shell.colleague_link_dialog.selected_invite_method = method;
        self.bot_shell.colleague_link_dialog.invite_error = None;
        if method == vibex_bot_ui::bridge::BotLinkRemoteMethod::LocalNetwork {
            if !self.bot_shell.colleague_link_dialog.lan_window_active {
                self.start_peer_lan_window_poller_from_nsh(cx);
            }
            cx.notify();
            return;
        }
        self.sync_colleague_invite_for_selected_method(cx);
        cx.notify();
    }

    fn sync_colleague_invite_for_selected_method(&mut self, cx: &mut Context<Self>) {
        let selected = self.bot_shell.colleague_link_dialog.selected_invite_method;
        if selected == vibex_bot_ui::bridge::BotLinkRemoteMethod::LocalNetwork {
            self.bot_shell.colleague_link_dialog.invite_error = None;
            return;
        }
        let is_online = self
            .bot_shell
            .colleague_link_dialog
            .remote_methods
            .iter()
            .find(|item| item.method == selected)
            .is_some_and(|item| item.status == vibex_bot_ui::bridge::BotLinkMethodStatus::Online);
        if !is_online {
            self.bot_shell.colleague_link_dialog.invite_code = None;
            self.bot_shell.colleague_link_dialog.invite_error = None;
            return;
        }
        let now_ms = unix_timestamp_ms();
        let has_fresh_matching_fragment = self
            .bot_shell
            .colleague_link_dialog
            .invite_expires_at_ms
            .is_some_and(|exp| exp > now_ms + 30_000)
            && self
                .bot_shell
                .colleague_link_dialog
                .invite_offer_methods
                .contains(&selected);
        if has_fresh_matching_fragment
            && let Some(fragment) = self
                .bot_shell
                .colleague_link_dialog
                .invite_launch_fragment
                .as_deref()
            && let Some(link) = format_colleague_invite_link(selected, fragment)
        {
            self.bot_shell.colleague_link_dialog.invite_code = Some(link);
            self.bot_shell.colleague_link_dialog.invite_error = None;
            return;
        }
        if !self.bot_shell.colleague_link_dialog.invite_busy {
            self.generate_colleague_invite_from_nsh(cx);
        }
    }

    fn close_colleague_link_dialog_from_nsh(&mut self, cx: &mut Context<Self>) {
        self.bot_shell.colleague_link_dialog.open = false;
        self.bot_shell.colleague_link_dialog.connect_error = None;
        self.bot_shell.colleague_link_dialog.invite_error = None;
        self.bot_shell.colleague_link_dialog.lan_window_active = false;
        self.bot_shell.colleague_link_dialog.active_lan_peer_name = None;
        self.bot_shell
            .colleague_link_dialog
            .active_lan_verification_code = None;
        self.bot_shell
            .colleague_link_dialog
            .incoming_lan_requests
            .clear();
        self.bot_shell.colleague_lan_window_task = None;
        if let Some(backend) = self.backend.clone() {
            gpui_tokio::Tokio::spawn(cx, async move {
                if let Ok(Some(win)) = backend.device().lan_pairing_window().await
                    && win.discovery.permission_level
                        == vibex_core::RemoteDevicePermissionLevel::PeerBotOnly
                {
                    let _ = backend.device().cancel_lan_pairing().await;
                }
            })
            .detach();
        }
        cx.notify();
    }

    fn start_peer_lan_window_poller_from_nsh(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let start_backend = backend.clone();
        let start_task = gpui_tokio::Tokio::spawn(cx, async move {
            let req = vibex_core::RemoteStartLanPairingRequest {
                permission_level: vibex_core::RemoteDevicePermissionLevel::PeerBotOnly,
                ttl_ms: Some(10 * 60 * 1000),
            };
            if start_backend
                .device()
                .lan_pairing_window()
                .await
                .ok()
                .flatten()
                .is_none()
                && start_backend
                    .device()
                    .start_zero_config_lan_pairing(vibex_backend::MutationRequest::new(req))
                    .await
                    .is_err()
            {
                let _ = start_backend
                    .device()
                    .start_lan_pairing(vibex_backend::MutationRequest::new(req))
                    .await;
            }
        });
        let tokio = gpui_tokio::Tokio::handle(cx);
        self.bot_shell.colleague_lan_window_task = Some(cx.spawn(async move |this, cx| {
            let _ = start_task.await;
            loop {
                let poll_backend = backend.clone();
                let (window_active, requests): (
                    bool,
                    Vec<vibex_bot_ui::bridge::BotIncomingLanLinkRequest>,
                ) = tokio
                    .spawn(async move {
                        match poll_backend
                            .device()
                            .lan_pairing_window()
                            .await
                            .ok()
                            .flatten()
                        {
                            Some(win) => {
                                let pending = win
                                    .pending_requests
                                    .into_iter()
                                    .filter(|r| {
                                        r.state == vibex_core::RemoteLanPairingRequestState::Pending
                                    })
                                    .map(|r| vibex_bot_ui::bridge::BotIncomingLanLinkRequest {
                                        request_id: r.request_id.into_string(),
                                        display_name: r.display_name,
                                        verification_code: r.verification_code,
                                        expires_at_ms: r.expires_at_ms,
                                    })
                                    .collect();
                                (true, pending)
                            }
                            None => (false, Vec::new()),
                        }
                    })
                    .await
                    .unwrap_or_else(|_| (false, Vec::new()));
                let keep_polling = this
                    .update(cx, |this, cx| {
                        if !this.bot_shell.colleague_link_dialog.open {
                            return false;
                        }
                        let mut changed = false;
                        if this.bot_shell.colleague_link_dialog.lan_window_active != window_active {
                            this.bot_shell.colleague_link_dialog.lan_window_active = window_active;
                            changed = true;
                        }
                        if this.bot_shell.colleague_link_dialog.incoming_lan_requests != requests {
                            this.bot_shell.colleague_link_dialog.incoming_lan_requests = requests;
                            changed = true;
                        }
                        if changed {
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep_polling {
                    break;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(800))
                    .await;
            }
        }));
    }

    fn decide_incoming_lan_link_from_nsh(
        &mut self,
        request_id: String,
        approve: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Ok(req_id) = vibex_core::RequestId::parse(request_id.clone()) else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .device()
                .decide_lan_pairing(vibex_backend::MutationRequest::new(
                    vibex_core::RemoteLanPairingDecision {
                        request_id: req_id,
                        approve,
                    },
                ))
                .await
        });
        cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(Ok(win)) => {
                        this.bot_shell.colleague_link_dialog.incoming_lan_requests = win
                            .pending_requests
                            .into_iter()
                            .filter(|r| {
                                r.state == vibex_core::RemoteLanPairingRequestState::Pending
                            })
                            .map(|r| vibex_bot_ui::bridge::BotIncomingLanLinkRequest {
                                request_id: r.request_id.into_string(),
                                display_name: r.display_name,
                                verification_code: r.verification_code,
                                expires_at_ms: r.expires_at_ms,
                            })
                            .collect();
                        this.bot_shell.colleague_link_dialog.connect_error = None;
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.colleague_link_dialog.connect_error = Some(err.message);
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn connect_lan_peer_from_nsh(
        &mut self,
        display_name: String,
        direct_origin: String,
        zero_config: bool,
        server_id: Option<String>,
        server_identity_public_key: Option<String>,
        default_preset: vibex_core::BotPeerLinkPreset,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let allow_insecure = cfg!(debug_assertions);
        let fallback_display_name = std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(|u| format!("{u} · Vibex"))
            .unwrap_or_else(|| "Vibex Desktop".to_string());
        self.bot_shell.colleague_link_dialog.connect_busy = true;
        self.bot_shell.colleague_link_dialog.connect_error = None;
        self.bot_shell.colleague_link_dialog.active_lan_peer_name = Some(display_name.clone());
        self.bot_shell
            .colleague_link_dialog
            .active_lan_verification_code = None;
        cx.notify();

        let (code_tx, code_rx) = tokio::sync::oneshot::channel::<String>();
        let peer_name_for_task = display_name.clone();
        let lan_peer_origin = direct_origin.clone();
        let is_remote_authority = self.local_authority().is_none();
        let existing_colleague_slots: std::collections::HashMap<String, String> = self
            .runtime_registry
            .colleague_links
            .iter()
            .map(|r| (r.credential.expected_server_id.clone(), r.id.clone()))
            .collect();
        let same_owner_ids: std::collections::HashSet<String> = self
            .runtime_registry
            .runtimes
            .iter()
            .map(|r| r.id.clone())
            .collect();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let local_display_name = backend
                .device()
                .runtime_name()
                .await
                .ok()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or(fallback_display_name);
            let credential = crate::remote_client::connect_desktop_lan_peer(
                direct_origin,
                zero_config,
                server_id,
                server_identity_public_key,
                peer_name_for_task,
                local_display_name,
                allow_insecure,
                code_tx,
            )
            .await?;
            let server_id = credential.expected_server_id.clone();
            let instance_id = if !is_remote_authority {
                existing_colleague_slots
                    .get(&server_id)
                    .cloned()
                    .unwrap_or_else(|| {
                        if same_owner_ids.contains(&server_id) {
                            format!("peer-{server_id}")
                        } else {
                            server_id.clone()
                        }
                    })
            } else {
                server_id.clone()
            };
            let resolved_name = credential
                .display_name
                .clone()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| instance_id.clone());
            let endpoint_json = build_peer_endpoint_json(&credential, is_remote_authority);
            backend
                .bot()
                .upsert_peer_instance(vibex_core::UpsertPeerInstanceRequest {
                    instance_id: instance_id.clone(),
                    server_id,
                    display_name: resolved_name,
                    transport_kind: vibex_core::PeerTransportKind::Direct,
                    endpoint_json,
                    credential_ref: credential.record.auth.device_id.as_str().to_string(),
                    trust_tier: vibex_core::PeerTrustTier::RestrictedPeer,
                    default_peer_link_preset: default_preset,
                    confirm_before_autonomous_ask: true,
                    enabled: true,
                })
                .await?;
            Ok::<_, vibex_backend::BackendError>((instance_id, credential))
        });

        let code_watcher = gpui_tokio::Tokio::spawn(cx, async move { code_rx.await.ok() });
        cx.spawn(async move |this, cx| {
            if let Ok(Some(code)) = code_watcher.await {
                let _ = this.update(cx, |this, cx| {
                    if this.bot_shell.colleague_link_dialog.connect_busy {
                        this.bot_shell
                            .colleague_link_dialog
                            .active_lan_verification_code = Some(code);
                        cx.notify();
                    }
                });
            }
        })
        .detach();

        self.bot_shell.colleague_link_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.colleague_link_dialog.connect_busy = false;
                this.bot_shell.colleague_link_dialog.active_lan_verification_code = None;
                this.bot_shell.colleague_link_dialog.active_lan_peer_name = None;
                match outcome {
                    Ok(Ok((peer_instance_id, credential))) => {
                        if !is_remote_authority {
                            let now_ms = unix_timestamp_ms();
                            let runtime_id = this.runtime_registry.upsert_colleague(
                                credential,
                                default_preset,
                                now_ms,
                            );
                            this.persist_runtime_registry(cx);
                            if let Some(runtime) =
                                this.runtime_registry.colleague(&runtime_id).cloned()
                            {
                                this.connect_pooled_runtime_in_background(runtime, cx);
                            }
                        }
                        this.spawn_reciprocal_peer_link_push(
                            peer_instance_id,
                            default_preset,
                            Some(lan_peer_origin.clone()),
                            cx,
                        );
                        this.close_colleague_link_dialog_from_nsh(cx);
                        this.refresh_peer_catalog(cx);
                        if let Some(bot_id) = this.bot_shell.selected_bot_id.clone() {
                            this.refresh_bot_detail(bot_id, cx);
                        }
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.colleague_link_dialog.connect_error = Some(err.message);
                    }
                    Err(_) => {
                        this.bot_shell.colleague_link_dialog.connect_error = Some(
                            text(
                                "Could not complete LAN Bot Link handshake. Try again or use a pairing code.",
                                "局域网 Bot 互联握手失败，请重试或改用配对码连接。",
                                "區域網 Bot 互聯握手失敗，請重試或改用配對碼連線。",
                            )
                            .to_string(),
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn refresh_lan_nearby_colleagues_from_nsh(&mut self, cx: &mut Context<Self>) {
        self.bot_shell.colleague_link_dialog.lan_scanning = true;
        cx.notify();
        let exclude_server_id = self
            .remote_client
            .as_ref()
            .map(|client| client.credential.expected_server_id.clone())
            .or_else(|| {
                self.local_authority().and_then(|rt| {
                    rt.remote()
                        .gateway()
                        .identity()
                        .ok()
                        .map(|id| id.server_id().to_string())
                })
            });
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            tokio::task::spawn_blocking(move || {
                vibex_desktop_runtime::discover_lan_colleagues(
                    std::time::Duration::from_millis(900),
                    exclude_server_id.as_deref(),
                )
            })
            .await
            .unwrap_or_default()
        });
        self.bot_shell.colleague_lan_scan_task = Some(cx.spawn(async move |this, cx| {
            let discovered = runner.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.colleague_link_dialog.lan_scanning = false;
                this.bot_shell.colleague_link_dialog.lan_colleagues = discovered
                    .into_iter()
                    .map(|item| vibex_bot_ui::bridge::BotLanNearbyColleague {
                        advertisement_id: item.advertisement_id,
                        display_name: item.display_name,
                        server_id: item.server_id,
                        server_identity_public_key: item.server_identity_public_key,
                        direct_origin: item.direct_origin,
                        port: item.port,
                        zero_config: item.zero_config,
                    })
                    .collect();
                cx.notify();
            });
        }));
    }

    fn generate_colleague_invite_from_nsh(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            self.bot_shell.colleague_link_dialog.invite_error = Some(
                text(
                    "Runtime backend is not ready yet.",
                    "当前运行时尚未就绪，请稍后重试。",
                    "目前執行階段尚未就緒，請稍後重試。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        let requested_method = self.bot_shell.colleague_link_dialog.selected_invite_method;
        self.bot_shell.colleague_link_dialog.invite_busy = true;
        self.bot_shell.colleague_link_dialog.invite_error = None;
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let response = backend
                .device()
                .create_pairing_offer_v2(vibex_backend::MutationRequest::new(
                    vibex_core::RemoteCreatePairingOfferRequest {
                        permission_level: vibex_core::RemoteDevicePermissionLevel::PeerBotOnly,
                        ttl_ms: Some(10 * 60 * 1000),
                        direct_candidates: Vec::new(),
                        relay_candidate: None,
                    },
                ))
                .await?;
            let offer_methods = colleague_offer_methods(&response.offer.summary);
            let effective_method = if offer_methods.contains(&requested_method) {
                requested_method
            } else {
                [
                    vibex_bot_ui::bridge::BotLinkRemoteMethod::OfficialRelay,
                    vibex_bot_ui::bridge::BotLinkRemoteMethod::SelfHostedRelay,
                    vibex_bot_ui::bridge::BotLinkRemoteMethod::TailscaleServe,
                    vibex_bot_ui::bridge::BotLinkRemoteMethod::DirectHttps,
                ]
                .into_iter()
                .find(|m| offer_methods.contains(m))
                .ok_or_else(|| {
                    vibex_backend::BackendError::unsupported(
                        "remote_pairing_routes_unavailable",
                        "No online remote route is available to generate a pairing link.",
                    )
                })?
            };
            let fragment = response
                .launch_fragment
                .strip_prefix('#')
                .unwrap_or(response.launch_fragment.as_str())
                .to_string();
            let invite_link = format_colleague_invite_link(effective_method, &fragment)
                .ok_or_else(|| {
                    vibex_backend::BackendError::failed(
                        "remote_pairing_routes_unavailable",
                        "Selected method does not support pairing links.",
                    )
                })?;
            Ok::<_, vibex_backend::BackendError>((
                invite_link,
                fragment,
                offer_methods,
                effective_method,
                response.offer.summary.expires_at_ms,
            ))
        });
        self.bot_shell.colleague_link_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.colleague_link_dialog.invite_busy = false;
                match outcome {
                    Ok(Ok((code, fragment, offer_methods, effective_method, expires_at_ms))) => {
                        this.bot_shell.colleague_link_dialog.invite_code = Some(code);
                        this.bot_shell.colleague_link_dialog.invite_launch_fragment =
                            Some(fragment);
                        this.bot_shell.colleague_link_dialog.invite_offer_methods = offer_methods;
                        this.bot_shell.colleague_link_dialog.selected_invite_method =
                            effective_method;
                        this.bot_shell.colleague_link_dialog.invite_expires_at_ms =
                            Some(expires_at_ms);
                        this.bot_shell.colleague_link_dialog.invite_error = None;
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.colleague_link_dialog.invite_error = Some(err.message);
                    }
                    Err(_) => {
                        this.bot_shell.colleague_link_dialog.invite_error = Some(
                            text(
                                "Failed to generate Bot Link pairing link.",
                                "生成 Bot 互联配对链接失败，请重试。",
                                "產生 Bot 互聯配對連結失敗，請重試。",
                            )
                            .to_string(),
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn connect_colleague_by_code_from_nsh(
        &mut self,
        code: String,
        default_preset: vibex_core::BotPeerLinkPreset,
        cx: &mut Context<Self>,
    ) {
        let trimmed = code.trim().to_string();
        if trimmed.is_empty() {
            self.bot_shell.colleague_link_dialog.connect_error = Some(
                text(
                    "Paste a Bot Link pairing code or link first.",
                    "请先粘贴对方发来的 Bot 互联配对码或链接。",
                    "請先貼上對方發來的 Bot 互聯配對碼或連結。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let allow_insecure = cfg!(debug_assertions);
        let is_remote_authority = self.local_authority().is_none();
        let existing_colleague_slots: std::collections::HashMap<String, String> = self
            .runtime_registry
            .colleague_links
            .iter()
            .map(|r| (r.credential.expected_server_id.clone(), r.id.clone()))
            .collect();
        let same_owner_ids: std::collections::HashSet<String> = self
            .runtime_registry
            .runtimes
            .iter()
            .map(|r| r.id.clone())
            .collect();
        self.bot_shell.colleague_link_dialog.connect_busy = true;
        self.bot_shell.colleague_link_dialog.connect_error = None;
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let local_display_name = backend
                .device()
                .runtime_name()
                .await
                .ok()
                .filter(|n| !n.trim().is_empty());
            let credential = crate::remote_client::claim_desktop_pairing_offer_as(
                trimmed,
                local_display_name,
                allow_insecure,
            )
            .await?;
            let server_id = credential.expected_server_id.clone();
            let instance_id = if !is_remote_authority {
                existing_colleague_slots
                    .get(&server_id)
                    .cloned()
                    .unwrap_or_else(|| {
                        if same_owner_ids.contains(&server_id) {
                            format!("peer-{server_id}")
                        } else {
                            server_id.clone()
                        }
                    })
            } else {
                server_id.clone()
            };
            let display_name = credential
                .display_name
                .clone()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| instance_id.clone());
            let transport_kind = if credential.is_relay_only() {
                vibex_core::PeerTransportKind::Relay
            } else {
                vibex_core::PeerTransportKind::Direct
            };
            let endpoint_json = build_peer_endpoint_json(&credential, is_remote_authority);
            backend
                .bot()
                .upsert_peer_instance(vibex_core::UpsertPeerInstanceRequest {
                    instance_id: instance_id.clone(),
                    server_id,
                    display_name,
                    transport_kind,
                    endpoint_json,
                    credential_ref: credential.record.auth.device_id.as_str().to_string(),
                    trust_tier: vibex_core::PeerTrustTier::RestrictedPeer,
                    default_peer_link_preset: default_preset,
                    confirm_before_autonomous_ask: true,
                    enabled: true,
                })
                .await?;
            Ok::<_, vibex_backend::BackendError>((instance_id, credential))
        });
        self.bot_shell.colleague_link_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.colleague_link_dialog.connect_busy = false;
                match outcome {
                    Ok(Ok((peer_instance_id, credential))) => {
                        let preferred_lan_origin = (!credential.is_relay_only()
                            && url::Url::parse(&credential.record.server_url)
                                .is_ok_and(|u| vibex_core::url_host_is_local_network(&u)))
                        .then(|| credential.record.server_url.clone());
                        if !is_remote_authority {
                            let now_ms = unix_timestamp_ms();
                            let runtime_id = this.runtime_registry.upsert_colleague(
                                credential,
                                default_preset,
                                now_ms,
                            );
                            this.persist_runtime_registry(cx);
                            if let Some(runtime) =
                                this.runtime_registry.colleague(&runtime_id).cloned()
                            {
                                this.connect_pooled_runtime_in_background(runtime, cx);
                            }
                        }
                        this.spawn_reciprocal_peer_link_push(
                            peer_instance_id,
                            default_preset,
                            preferred_lan_origin,
                            cx,
                        );
                        this.bot_shell.colleague_link_dialog.open = false;
                        this.bot_shell.colleague_link_dialog.connect_error = None;
                        this.refresh_peer_catalog(cx);
                        if let Some(bot_id) = this.bot_shell.selected_bot_id.clone() {
                            this.refresh_bot_detail(bot_id, cx);
                        }
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.colleague_link_dialog.connect_error = Some(err.message);
                    }
                    Err(_) => {
                        this.bot_shell.colleague_link_dialog.connect_error = Some(
                            text(
                                "Could not connect to peer Bot. Check the pairing code and try again.",
                                "无法连接到对方 Bot，请检查配对码后重试。",
                                "無法連線到對方 Bot，請檢查配對碼後重試。",
                            )
                            .to_string(),
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    fn connect_cloud_assistant_from_nsh(
        &mut self,
        request: vibex_core::CloudAssistantConnectRequest,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.cloud_assistant_dialog.busy = true;
        self.bot_shell.cloud_assistant_dialog.error = None;
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().connect_cloud_assistant(request).await
        });
        self.bot_shell.cloud_assistant_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.cloud_assistant_dialog.busy = false;
                match outcome {
                    Ok(Ok(res)) => {
                        this.bot_shell.cloud_assistant_dialog.open = false;
                        this.bot_shell.cloud_assistant_dialog.reconnect_account_id = None;
                        this.bot_shell.cloud_assistant_dialog.error = None;
                        this.refresh_cloud_assistant_catalog(cx);
                        this.schedule_bot_event_refresh(true, cx);
                        this.select_bot_space_bot(res.bot.id, cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.cloud_assistant_dialog.error = Some(err.message);
                    }
                    Err(_) => {
                        this.bot_shell.cloud_assistant_dialog.error =
                            Some("Failed to connect Cloud Assistant".to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn reconnect_cloud_assistant_from_nsh(
        &mut self,
        request: vibex_core::CloudAssistantReconnectRequest,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.cloud_assistant_dialog.busy = true;
        self.bot_shell.cloud_assistant_dialog.error = None;
        cx.notify();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().reconnect_cloud_assistant(request).await
        });
        self.bot_shell.cloud_assistant_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.cloud_assistant_dialog.busy = false;
                match outcome {
                    Ok(Ok(_)) => {
                        this.bot_shell.cloud_assistant_dialog.open = false;
                        this.bot_shell.cloud_assistant_dialog.reconnect_account_id = None;
                        this.bot_shell.cloud_assistant_dialog.error = None;
                        this.refresh_cloud_assistant_catalog(cx);
                        this.schedule_bot_event_refresh(true, cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.cloud_assistant_dialog.error = Some(err.message);
                    }
                    Err(_) => {
                        this.bot_shell.cloud_assistant_dialog.error =
                            Some("Failed to reconnect Cloud Assistant".to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn disconnect_cloud_assistant_from_nsh(
        &mut self,
        account_id: vibex_core::CloudAssistantAccountId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().disconnect_cloud_assistant(account_id).await
        });
        cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(Ok(_)) => {
                        this.refresh_cloud_assistant_catalog(cx);
                        this.schedule_bot_event_refresh(true, cx);
                    }
                    Ok(Err(err)) => this.bot_shell.set_action_error(err.message),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn update_cloud_assistant_account_from_nsh(
        &mut self,
        request: vibex_core::CloudAssistantAccountUpdateRequest,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().update_cloud_assistant_account(request).await
        });
        cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(Ok(_)) => {
                        this.refresh_cloud_assistant_catalog(cx);
                        this.schedule_bot_event_refresh(true, cx);
                    }
                    Ok(Err(err)) => this.bot_shell.set_action_error(err.message),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn refresh_cloud_assistant_conversations_from_nsh(
        &mut self,
        account_id: vibex_core::CloudAssistantAccountId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let acc = account_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .list_cloud_assistant_conversations(account_id)
                .await
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(convs)) = runner.await {
                let _ = this.update(cx, |this, cx| {
                    let bot_id = this
                        .bot_shell
                        .cloud_assistant_accounts
                        .iter()
                        .find(|a| a.account_id == acc)
                        .map(|a| a.bot_id.clone());
                    let needs_topic_refresh = bot_id.as_ref().is_some_and(|bid| {
                        let existing = this.bot_shell.home_sessions_by_bot.get(bid);
                        convs.iter().any(|conv| {
                            let Some(sid) = conv.session_id.as_ref() else {
                                return true;
                            };
                            match existing
                                .and_then(|list| list.iter().find(|t| &t.session_id == sid))
                            {
                                None => true,
                                Some(topic) => {
                                    !conv.title.trim().is_empty() && topic.title != conv.title
                                }
                            }
                        })
                    });
                    this.bot_shell
                        .cloud_assistant_conversations
                        .insert(acc, convs);
                    if needs_topic_refresh && let Some(bot_id) = bot_id {
                        this.refresh_bot_home_sessions(bot_id, cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn sync_cloud_assistant_topic_on_open(
        &mut self,
        account_id: vibex_core::CloudAssistantAccountId,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let req = vibex_core::CloudAssistantOpenConversationRequest {
            account_id,
            remote_conversation_id: None,
            session_id: Some(session_id),
            title: None,
            preserve_archived: true,
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().open_cloud_assistant_conversation(req).await
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(opened)) = runner.await {
                let _ = this.update(cx, |this, cx| {
                    if this.bot_shell.sync_home_session_snapshot(&opened.session) {
                        this.notify_sidebar_surface(cx);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn open_cloud_assistant_conversation_from_nsh(
        &mut self,
        request: vibex_core::CloudAssistantOpenConversationRequest,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let target_acc = request.account_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .open_cloud_assistant_conversation(request)
                .await
        });
        cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(Ok(opened)) => {
                        let bot_id = this
                            .bot_shell
                            .cloud_assistant_accounts
                            .iter()
                            .find(|a| a.account_id == target_acc)
                            .map(|a| a.bot_id.clone());
                        if let Some(bot_id) = bot_id {
                            this.select_bot_space_topic_with_cloud_sync(
                                bot_id,
                                opened.session.id,
                                false,
                                cx,
                            );
                        }
                        this.refresh_cloud_assistant_catalog(cx);
                    }
                    Ok(Err(err)) => this.bot_shell.set_action_error(err.message),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn retry_cloud_assistant_sync_from_nsh(
        &mut self,
        account_id: vibex_core::CloudAssistantAccountId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().retry_cloud_assistant_sync(account_id).await
        });
        cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(Ok(_)) => {
                        this.refresh_cloud_assistant_catalog(cx);
                        this.schedule_bot_event_refresh(true, cx);
                    }
                    Ok(Err(err)) => this.bot_shell.set_action_error(err.message),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_cloud_assistant_turn_from_nsh(
        &mut self,
        account_id: vibex_core::CloudAssistantAccountId,
        session_id: Option<VibexSessionId>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .cancel_cloud_assistant_turn(account_id, session_id)
                .await
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Err(err)) = runner.await {
                let _ = this.update(cx, |this, cx| {
                    this.bot_shell.set_action_error(err.message);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn resolve_cloud_assistant_approval_from_nsh(
        &mut self,
        request: vibex_core::CloudAssistantResolveApprovalRequest,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .resolve_cloud_assistant_approval(request)
                .await
        });
        cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(Ok(_)) => {
                        this.refresh_cloud_assistant_catalog(cx);
                        this.schedule_bot_event_refresh(true, cx);
                    }
                    Ok(Err(err)) => this.bot_shell.set_action_error(err.message),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn resolve_cloud_assistant_handoff_consent_from_nsh(
        &mut self,
        request: vibex_core::CloudAssistantResolveHandoffConsentRequest,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .resolve_cloud_assistant_handoff_consent(request)
                .await
        });
        cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(Ok(_)) => {
                        this.refresh_cloud_assistant_catalog(cx);
                        this.schedule_bot_event_refresh(true, cx);
                    }
                    Ok(Err(err)) => this.bot_shell.set_action_error(err.message),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_cloud_assistant_handoff_from_nsh(
        &mut self,
        handoff_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .cancel_cloud_assistant_handoff(handoff_id)
                .await
        });
        cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(Ok(_)) => {
                        this.refresh_cloud_assistant_catalog(cx);
                        this.schedule_bot_event_refresh(true, cx);
                    }
                    Ok(Err(err)) => this.bot_shell.set_action_error(err.message),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn update_cloud_assistant_handoff_grant_from_nsh(
        &mut self,
        request: vibex_core::CloudAssistantHandoffGrantRequest,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .update_cloud_assistant_handoff_grant(request)
                .await
        });
        cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(Ok(_)) => {
                        this.refresh_cloud_assistant_catalog(cx);
                        this.schedule_bot_event_refresh(true, cx);
                    }
                    Ok(Err(err)) => this.bot_shell.set_action_error(err.message),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn disconnect_colleague_from_nsh(&mut self, instance_id: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let normalized = vibex_core::normalize_peer_instance_id(&instance_id);
        let matching_colleague_ids: Vec<String> = self
            .runtime_registry
            .colleague_links
            .iter()
            .filter(|rt| {
                vibex_core::normalize_peer_instance_id(&rt.id) == normalized
                    || rt.credential.expected_server_id == instance_id
            })
            .map(|rt| rt.id.clone())
            .collect();
        for rid in matching_colleague_ids {
            self.disconnect_pooled_runtime(rid.clone(), cx);
            self.runtime_registry.remove_colleague(&rid);
        }
        // Also clean up any legacy RestrictedPeer entry left in `runtimes` from
        // older versions, without touching SameOwner SSH/remote runtimes.
        let matching_legacy_ids: Vec<String> = self
            .runtime_registry
            .runtimes
            .iter()
            .filter(|rt| {
                rt.trust_tier == vibex_core::PeerTrustTier::RestrictedPeer
                    && (vibex_core::normalize_peer_instance_id(&rt.id) == normalized
                        || rt.credential.expected_server_id == instance_id)
            })
            .map(|rt| rt.id.clone())
            .collect();
        for rid in matching_legacy_ids {
            self.disconnect_pooled_runtime(rid.clone(), cx);
            self.runtime_registry.remove(&rid);
        }
        self.persist_runtime_registry(cx);
        let iid = instance_id.clone();
        let runner =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { backend.bot().remove_peer_instance(iid).await },
            );
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_peer_catalog(cx);
                this.refresh_bots_snapshot(cx);
                if let Some(bot_id) = this.bot_shell.selected_bot_id.clone() {
                    this.refresh_bot_detail(bot_id, cx);
                }
            });
        }));
    }

    fn spawn_reciprocal_peer_link_push(
        &mut self,
        peer_instance_id: String,
        default_preset: vibex_core::BotPeerLinkPreset,
        preferred_lan_peer_origin: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let local_rt = self.local_authority();
        gpui_tokio::Tokio::spawn(cx, async move {
            let lan_link = if let (Some(local_rt), Some(peer_origin)) =
                (local_rt.as_ref(), preferred_lan_peer_origin.as_deref())
                && let Some(lan_info) = local_rt.remote().gateway().local_lan_gateway_info()
                && let Some(local_v4) = resolve_local_lan_ipv4_for_peer(
                    peer_origin,
                    lan_info.bound_addr.ip().is_loopback(),
                ) {
                let local_lan_origin = format!("https://{local_v4}:{}", lan_info.bound_addr.port());
                local_rt
                    .remote()
                    .gateway()
                    .create_reciprocal_lan_pairing_offer(
                        vibex_core::RemoteDevicePermissionLevel::PeerBotOnly,
                        5 * 60 * 1000,
                        &local_lan_origin,
                    )
                    .ok()
                    .and_then(|offer_resp| {
                        format_colleague_invite_link(
                            vibex_bot_ui::bridge::BotLinkRemoteMethod::DirectHttps,
                            &offer_resp.launch_fragment,
                        )
                    })
            } else {
                None
            };
            let link = match lan_link {
                Some(link) => link,
                None => {
                    let Ok(offer_resp) = backend
                        .device()
                        .create_pairing_offer_v2(vibex_backend::MutationRequest::new(
                            vibex_core::RemoteCreatePairingOfferRequest {
                                permission_level:
                                    vibex_core::RemoteDevicePermissionLevel::PeerBotOnly,
                                ttl_ms: Some(5 * 60 * 1000),
                                direct_candidates: Vec::new(),
                                relay_candidate: None,
                            },
                        ))
                        .await
                    else {
                        return;
                    };
                    let offer_methods = colleague_offer_methods(&offer_resp.offer.summary);
                    let Some(chosen) = [
                        vibex_bot_ui::bridge::BotLinkRemoteMethod::DirectHttps,
                        vibex_bot_ui::bridge::BotLinkRemoteMethod::TailscaleServe,
                        vibex_bot_ui::bridge::BotLinkRemoteMethod::SelfHostedRelay,
                        vibex_bot_ui::bridge::BotLinkRemoteMethod::OfficialRelay,
                    ]
                    .into_iter()
                    .find(|m| offer_methods.contains(m)) else {
                        return;
                    };
                    let Some(link) =
                        format_colleague_invite_link(chosen, &offer_resp.launch_fragment)
                    else {
                        return;
                    };
                    link
                }
            };
            let sender_name = backend
                .device()
                .runtime_name()
                .await
                .ok()
                .filter(|n| !n.trim().is_empty());
            let _ = backend
                .bot()
                .push_reciprocal_peer_link(peer_instance_id, link, sender_name, default_preset)
                .await;
        })
        .detach();
    }

    pub(super) fn open_peer_bot_chat_from_nsh(
        &mut self,
        instance_id: String,
        bot_id: BotId,
        cx: &mut Context<Self>,
    ) {
        self.bot_shell.nsh_subview = None;
        self.bot_shell.space_target = Some(BotSpaceTarget::PeerBot {
            instance_id: instance_id.clone(),
            bot_id: bot_id.clone(),
        });
        self.bot_shell.peer_direct_messages.clear();
        self.bot_shell.peer_direct_sending = false;
        self.refresh_peer_direct_messages(instance_id, bot_id, cx);
        cx.notify();
    }

    fn send_peer_direct_message_from_nsh(
        &mut self,
        instance_id: String,
        bot_id: BotId,
        remote_bot_name: String,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() || self.bot_shell.peer_direct_sending {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.peer_direct_sending = true;
        cx.notify();
        let req_iid = instance_id.clone();
        let req_bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .send_peer_direct_message(vibex_core::SendPeerDirectChatRequest {
                    instance_id,
                    remote_bot_id: bot_id,
                    remote_bot_name,
                    text: trimmed,
                })
                .await
        });
        self.bot_shell.peer_direct_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.peer_direct_sending = false;
                match outcome {
                    Ok(Ok(_msg)) => {
                        this.refresh_peer_direct_messages(req_iid, req_bid, cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        }));
    }

    fn clear_peer_direct_chat_from_nsh(
        &mut self,
        instance_id: String,
        bot_id: BotId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let req_iid = instance_id.clone();
        let req_bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .clear_peer_direct_messages(instance_id, bot_id)
                .await
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(_)) = runner.await {
                let _ = this.update(cx, |this, cx| {
                    this.bot_shell
                        .peer_direct_messages_cache
                        .remove(&(req_iid.clone(), req_bid.clone()));
                    let still_target = matches!(
                        this.bot_shell.space_target.as_ref(),
                        Some(BotSpaceTarget::PeerBot { instance_id, bot_id })
                            if instance_id == &req_iid && bot_id == &req_bid
                    );
                    let popped_out = this.session_popouts.has_bot_peer(&req_iid, &req_bid);
                    if still_target {
                        this.bot_shell.peer_direct_messages.clear();
                        cx.notify();
                    } else if popped_out {
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn revoke_inbound_peer_link_from_nsh(
        &mut self,
        device_id: vibex_core::DeviceId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .device()
                .revoke_device(vibex_backend::MutationRequest::new(
                    vibex_core::RemoteRevokeDeviceRequest {
                        device_id,
                        reason: Some("revoked_from_bot_link".to_string()),
                    },
                ))
                .await
        });
        cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = outcome {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_peer_catalog(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn set_bot_peer_link_preset_from_nsh(
        &mut self,
        bot_id: BotId,
        preset: vibex_core::BotPeerLinkPreset,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().set_bot_peer_link_preset(bot_id, preset).await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bid, cx);
            });
        }));
    }

    fn set_bot_peer_link_override_from_nsh(
        &mut self,
        bot_id: BotId,
        instance_id: String,
        preset: vibex_core::BotPeerLinkPreset,
        allowed_project_ids: Option<Vec<ProjectId>>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .upsert_bot_peer_link_override(vibex_core::UpsertBotPeerLinkOverrideRequest {
                    bot_id,
                    instance_id,
                    preset,
                    allowed_project_ids,
                    allowed_memory_topics: None,
                })
                .await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bot_detail(bid, cx);
            });
        }));
    }

    fn remove_bot_peer_link_override_from_nsh(
        &mut self,
        bot_id: BotId,
        instance_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .remove_bot_peer_link_override(bot_id, instance_id)
                .await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bot_detail(bid, cx);
            });
        }));
    }

    fn resolve_peer_inbound_collaboration_from_nsh(
        &mut self,
        bot_id: BotId,
        collaboration_id: String,
        action: vibex_core::ResolvePeerInboundAction,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .resolve_peer_inbound_collaboration(collaboration_id, action)
                .await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bid, cx);
            });
        }));
    }

    fn approve_outbound_peer_consensus_from_nsh(
        &mut self,
        bot_id: BotId,
        delegation_id: String,
        approved: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .approve_outbound_peer_consensus(delegation_id, approved)
                .await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bid, cx);
            });
        }));
    }

    fn cancel_peer_collaboration_from_nsh(
        &mut self,
        bot_id: BotId,
        delegation_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().cancel_peer_collaboration(delegation_id).await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bid, cx);
            });
        }));
    }

    fn promote_peer_collaboration_to_room_from_nsh(
        &mut self,
        bot_id: BotId,
        delegation_id: String,
        title: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .promote_peer_collaboration_to_room(delegation_id, title)
                .await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(room)) => {
                        this.bot_shell.space_target = Some(BotSpaceTarget::Room(room.id.clone()));
                        this.refresh_bots_snapshot(cx);
                        this.refresh_bot_room_messages(room.id, cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                        this.refresh_bot_detail(bid, cx);
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        }));
    }

    fn upsert_bot_room_shared_item_from_nsh(
        &mut self,
        room_id: String,
        request: vibex_core::UpsertBotRoomSharedItemRequest,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let rid = room_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().upsert_bot_room_shared_item(request).await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bot_room_messages(rid, cx);
            });
        }));
    }

    fn delete_bot_room_shared_item_from_nsh(
        &mut self,
        room_id: String,
        item_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let rid = room_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .delete_bot_room_shared_item(room_id, item_id)
                .await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bot_room_messages(rid, cx);
            });
        }));
    }

    fn open_remote_delegation_session(
        &mut self,
        instance_id: String,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let normalized_target = vibex_core::normalize_peer_instance_id(&instance_id);
        let peer_server_id = self
            .bot_shell
            .peer_instances
            .iter()
            .find(|p| vibex_core::normalize_peer_instance_id(&p.instance_id) == normalized_target)
            .map(|p| p.server_id.clone());
        let matched_runtime_id = self
            .runtime_registry
            .runtimes
            .iter()
            .find(|rt| {
                vibex_core::normalize_peer_instance_id(&rt.id) == normalized_target
                    || rt.credential.expected_server_id == instance_id
                    || peer_server_id.as_deref().is_some_and(|sid| {
                        !sid.is_empty() && rt.credential.expected_server_id == sid
                    })
            })
            .map(|rt| rt.id.clone());
        let Some(runtime_id) = matched_runtime_id else {
            self.bot_shell.action_error = Some(
                text(
                    "This remote instance is not connected in your desktop Connections list.",
                    "该远程实例尚未添加到桌面端「连接」列表，无法直接跳转查看会话。",
                    "該遠端實例尚未加入桌面端「連線」清單，無法直接跳轉檢視會話。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        self.bot_shell.nsh_subview = None;
        self.exit_bot_mode(cx);
        if self.ui_state.workbench.active_tab != "agent" {
            self.ui_state.workbench.active_tab = "agent".to_string();
        }
        self.select_scoped_session(runtime_id, session_id, cx);
    }

    fn load_nsh_workspace_files_remote(
        &mut self,
        bot_id: BotId,
        relative_dir: Option<String>,
        display_dir: String,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let expected_bot_id = bot_id.clone();
        let expected_dir = display_dir.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .list_bot_workspace_files(bot_id, relative_dir)
                .await
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(entries)) = runner.await {
                let _ = this.update(cx, |this, cx| {
                    if this.bot_shell.nsh_workspace_bot_id.as_ref() == Some(&expected_bot_id)
                        && this.bot_shell.nsh_workspace_dir == expected_dir
                    {
                        this.bot_shell.nsh_workspace_files = entries
                            .into_iter()
                            .map(|e| BotWorkspaceFileItem {
                                name: e.name,
                                path: e.path,
                                is_dir: e.is_dir,
                                size_bytes: e.size_bytes,
                            })
                            .collect();
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn browse_nsh_workspace_dir(&mut self, bot_id: BotId, path: String, cx: &mut Context<Self>) {
        let Some(home_dir) = self
            .bot_shell
            .selected_memory
            .as_ref()
            .filter(|m| m.bot_id == bot_id)
            .map(|m| m.home_dir.clone())
        else {
            return;
        };
        if self.local_authority().is_none() {
            let trimmed = path.trim();
            let home_trimmed = home_dir.trim_end_matches(['/', '\\']);
            let relative = if trimmed.is_empty() || trimmed == home_trimmed || trimmed == home_dir {
                None
            } else if let Some(rest) = trimmed
                .strip_prefix(home_trimmed)
                .map(|r| r.trim_start_matches(['/', '\\']))
                .filter(|r| !r.is_empty())
            {
                Some(rest.replace('\\', "/"))
            } else if !trimmed.starts_with('/') && !trimmed.contains(':') {
                Some(trimmed.replace('\\', "/"))
            } else {
                None
            };
            let display_dir = match &relative {
                Some(rel) => format!("{home_trimmed}/{rel}"),
                None => home_dir,
            };
            self.bot_shell.nsh_workspace_bot_id = Some(bot_id.clone());
            self.bot_shell.nsh_workspace_dir = display_dir.clone();
            self.bot_shell.nsh_file_preview = None;
            self.load_nsh_workspace_files_remote(bot_id, relative, display_dir, cx);
            cx.notify();
            return;
        }
        let target_dir = if path.trim().is_empty() {
            PathBuf::from(&home_dir)
        } else {
            match confine_path_to_home(&home_dir, &path) {
                Some(p) if p.is_dir() => p,
                _ => PathBuf::from(&home_dir),
            }
        };
        let dir_str = target_dir.to_string_lossy().to_string();
        self.bot_shell.nsh_workspace_bot_id = Some(bot_id);
        self.bot_shell.nsh_workspace_dir = dir_str.clone();
        self.bot_shell.nsh_workspace_files = list_nsh_workspace_dir(&dir_str);
        self.bot_shell.nsh_file_preview = None;
        cx.notify();
    }

    fn preview_nsh_workspace_file(&mut self, bot_id: BotId, path: String, cx: &mut Context<Self>) {
        let confined_target = self
            .bot_shell
            .selected_memory
            .as_ref()
            .filter(|m| m.bot_id == bot_id)
            .and_then(|m| confine_path_to_home(&m.home_dir, &path));
        let kind = vibex_desktop_model::content_preview_kind_for_path(&path);
        let is_large_text = confined_target
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok())
            .is_some_and(|m| m.len() > vibex_core::LARGE_TEXT_STREAM_THRESHOLD_BYTES);
        let open_in_stage = matches!(
            kind,
            vibex_desktop_model::ContentPreviewKind::Office
                | vibex_desktop_model::ContentPreviewKind::Pdf
                | vibex_desktop_model::ContentPreviewKind::DataTable
                | vibex_desktop_model::ContentPreviewKind::Archive
                | vibex_desktop_model::ContentPreviewKind::MediaExternalOnly
                | vibex_desktop_model::ContentPreviewKind::UnsupportedBinary
        ) || (kind == vibex_desktop_model::ContentPreviewKind::TextEditor
            && is_large_text);
        if open_in_stage {
            let target_path = confined_target
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or(path);
            self.open_bot_document_in_stage(bot_id, target_path, cx);
            return;
        }
        let Some(home_dir) = self
            .bot_shell
            .selected_memory
            .as_ref()
            .filter(|m| m.bot_id == bot_id)
            .map(|m| m.home_dir.clone())
        else {
            return;
        };
        if self.local_authority().is_none() {
            let Some(backend) = self.backend.clone() else {
                return;
            };
            let home_trimmed = home_dir.trim_end_matches(['/', '\\']);
            let relative = path
                .trim()
                .strip_prefix(home_trimmed)
                .map(|r| r.trim_start_matches(['/', '\\']).replace('\\', "/"))
                .unwrap_or_else(|| path.trim().replace('\\', "/"));
            let name = relative
                .rsplit('/')
                .next()
                .filter(|n| !n.is_empty())
                .unwrap_or(&relative)
                .to_string();
            let display_path = path.clone();
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                backend
                    .bot()
                    .read_bot_workspace_file(bot_id, relative, Some(MAX_PREVIEW_BYTES + 1))
                    .await
            });
            cx.spawn(async move |this, cx| {
                let outcome = runner.await;
                let _ = this.update(cx, |this, cx| match outcome {
                    Ok(Ok(mut content)) => {
                        let truncated = content.len() > MAX_PREVIEW_BYTES;
                        if truncated {
                            let mut cut = MAX_PREVIEW_BYTES;
                            while cut > 0 && !content.is_char_boundary(cut) {
                                cut -= 1;
                            }
                            content.truncate(cut);
                        }
                        if matches!(
                            this.bot_shell.nsh_subview,
                            Some(BotNshSubView::MemoryDoc(_))
                        ) {
                            this.bot_shell.nsh_subview = None;
                        }
                        this.bot_shell.nsh_file_preview = Some(BotFilePreviewSnapshot {
                            name,
                            path: display_path,
                            content,
                            truncated,
                        });
                        cx.notify();
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                        cx.notify();
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                        cx.notify();
                    }
                });
            })
            .detach();
            return;
        }
        let Some(resolved) = confine_path_to_home(&home_dir, &path) else {
            return;
        };
        let name = resolved
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path.clone());
        match read_nsh_workspace_file_preview(&resolved, MAX_PREVIEW_BYTES) {
            Ok(Some((content, truncated))) => {
                if matches!(
                    self.bot_shell.nsh_subview,
                    Some(BotNshSubView::MemoryDoc(_))
                ) {
                    self.bot_shell.nsh_subview = None;
                }
                self.bot_shell.nsh_file_preview = Some(BotFilePreviewSnapshot {
                    name,
                    path: resolved.to_string_lossy().to_string(),
                    content,
                    truncated,
                });
                cx.notify();
            }
            Ok(None) => {}
            Err(err) => {
                self.bot_shell.action_error = Some(err.to_string());
                cx.notify();
            }
        }
    }

    fn create_bot_room_from_nsh(
        &mut self,
        raw_title: String,
        member_bot_ids: Vec<BotId>,
        member_refs: Option<Vec<vibex_core::QualifiedBotRef>>,
        lead_bot_id: Option<BotId>,
        reply_mode: Option<vibex_core::BotRoomReplyMode>,
        cx: &mut Context<Self>,
    ) {
        let has_refs = member_refs.as_ref().is_some_and(|refs| !refs.is_empty());
        if member_bot_ids.is_empty() && !has_refs {
            self.bot_shell.action_error = Some(
                text(
                    "Select at least one Bot.",
                    "请至少选择一个 Bot。",
                    "請至少選擇一個 Bot。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let trimmed = raw_title.trim().to_string();
        let title = if trimmed.is_empty() {
            let mut names: Vec<String> = member_bot_ids
                .iter()
                .filter_map(|id| {
                    self.bot_shell
                        .statuses
                        .iter()
                        .find(|s| &s.bot.id == id)
                        .map(|s| s.bot.name.clone())
                })
                .take(3)
                .collect();
            if names.len() < 3
                && let Some(refs) = member_refs.as_ref()
            {
                for r in refs.iter().filter(|r| !r.is_local()) {
                    if names.len() >= 3 {
                        break;
                    }
                    let label = r
                        .cached_name
                        .clone()
                        .unwrap_or_else(|| r.bot_id.as_str().to_string());
                    names.push(label);
                }
            }
            if names.is_empty() {
                text("Bot Group", "Bot 群组", "Bot 群組").to_string()
            } else {
                names.join(", ")
            }
        } else {
            trimmed
        };
        let lead = lead_bot_id.or_else(|| member_bot_ids.first().cloned());
        let request = CreateBotRoomRequest {
            title,
            member_bot_ids,
            member_refs,
            lead_bot_id: lead,
            group_id: None,
            reply_mode,
        };
        self.bot_shell.action_error = None;
        cx.notify();

        let runner =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { backend.bot().create_bot_room(request).await },
            );
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(room)) => {
                    this.refresh_bots_snapshot(cx);
                    this.select_bot_space_room(room.id, cx);
                }
                Ok(Err(err)) => {
                    this.bot_shell.action_error = Some(err.message);
                    cx.notify();
                }
                Err(err) => {
                    this.bot_shell.action_error = Some(err.to_string());
                    cx.notify();
                }
            });
        }));
    }

    #[allow(clippy::too_many_arguments)]
    fn update_bot_room_from_nsh(
        &mut self,
        room_id: String,
        title: Option<String>,
        lead_bot_id: Option<BotId>,
        member_bot_ids: Option<Vec<BotId>>,
        member_refs: Option<Vec<vibex_core::QualifiedBotRef>>,
        reply_mode: Option<vibex_core::BotRoomReplyMode>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let cleaned_title = title.and_then(|t| {
            let s = t.trim().to_string();
            (!s.is_empty()).then_some(s)
        });
        let request = UpdateBotRoomRequest {
            room_id,
            title: cleaned_title,
            member_bot_ids,
            member_refs,
            lead_bot_id,
            reply_mode,
        };
        let runner =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { backend.bot().update_bot_room(request).await },
            );
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bots_snapshot(cx);
                cx.notify();
            });
        }));
    }
}

fn open_regular_file_nofollow_nonblock(path: &Path) -> std::io::Result<Option<std::fs::File>> {
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let lstat = std::fs::symlink_metadata(path)?;
        if lstat.file_type().is_symlink() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "refusing to follow symbolic link",
            ));
        }
        if lstat.is_dir() {
            return Ok(None);
        }
    }

    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // macOS `<sys/fcntl.h>`: `#define O_NOFOLLOW 0x0100`, `#define O_NONBLOCK 0x0004` (stable Darwin ABI).
        options.custom_flags(0x0100 | 0x0004);
    }

    let file = match options.open(path) {
        Ok(file) => file,
        #[cfg(target_os = "linux")]
        Err(err) if err.raw_os_error() == Some(libc::EISDIR) => return Ok(None),
        #[cfg(target_os = "macos")]
        Err(err) if err.raw_os_error() == Some(21) => return Ok(None),
        Err(err) if err.kind() == std::io::ErrorKind::IsADirectory => return Ok(None),
        Err(err) => return Err(err),
    };

    let meta = file.metadata()?;
    if !meta.is_file() {
        return Ok(None);
    }
    Ok(Some(file))
}

/// Streams at most `max_bytes + 1` bytes from a non-symlink regular file so
/// UI-thread Bot workspace file previews never slurp multi-GB files or block on
/// FIFOs. Returns `Ok(None)` for directories and non-regular files.
fn read_nsh_workspace_file_preview(
    path: &Path,
    max_bytes: usize,
) -> std::io::Result<Option<(String, bool)>> {
    use std::io::Read as _;

    let Some(file) = open_regular_file_nofollow_nonblock(path)? else {
        return Ok(None);
    };
    let initial_cap = file
        .metadata()
        .ok()
        .map(|meta| (meta.len() as usize).min(max_bytes.saturating_add(1)))
        .unwrap_or(0)
        .min(64 * 1024);
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;

    let truncated = bytes.len() > max_bytes;
    let slice = if truncated {
        &bytes[..max_bytes]
    } else {
        &bytes[..]
    };
    let content = if truncated {
        match std::str::from_utf8(slice) {
            Ok(valid) => valid.to_string(),
            Err(err) if err.error_len().is_none() => {
                // Truncated mid multi-byte UTF-8 sequence; drop trailing partial bytes.
                std::str::from_utf8(&slice[..err.valid_up_to()])
                    .unwrap_or_default()
                    .to_string()
            }
            Err(_) => String::from_utf8_lossy(slice).into_owned(),
        }
    } else {
        String::from_utf8_lossy(slice).into_owned()
    };
    Ok(Some((content, truncated)))
}

/// Reads a Bot topic Markdown document via a single non-symlink regular-file
/// open capped at [`MAX_BOT_TOPIC_DOC_BYTES`] (8 MiB).
fn read_bot_topic_doc_bounded(path: &Path) -> Option<String> {
    read_bot_topic_doc_bounded_with_limit(path, MAX_BOT_TOPIC_DOC_BYTES)
}

fn read_bot_topic_doc_bounded_with_limit(path: &Path, max_bytes: usize) -> Option<String> {
    use std::io::Read as _;

    let file = open_regular_file_nofollow_nonblock(path).ok()??;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > max_bytes as u64 {
        return None;
    }
    let initial_cap = (meta.len() as usize).min(max_bytes).min(64 * 1024);
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > max_bytes {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn confine_path_to_home(home_dir: &str, candidate: &str) -> Option<PathBuf> {
    let root = std::fs::canonicalize(Path::new(home_dir)).ok()?;
    let candidate_path = Path::new(candidate);
    let joined = if candidate_path.is_absolute() {
        candidate_path.to_path_buf()
    } else {
        root.join(candidate_path)
    };
    let target = std::fs::canonicalize(&joined).ok()?;
    if target.starts_with(&root) {
        Some(target)
    } else {
        None
    }
}

/// Resolves a file reference from a Bot message (`file:///C:/...#L10-L20`,
/// percent-encoded paths, Windows/POSIX absolute paths, or relative paths)
/// against `search_roots` (Bot home directory + authorized project workspaces).
fn resolve_bot_local_path(raw: &str, search_roots: &[PathBuf]) -> Option<PathBuf> {
    let normalized = vibex_ui::markdown::normalize_local_file_path(raw);
    if normalized.is_empty() {
        return None;
    }
    let candidate = PathBuf::from(&normalized);
    if candidate.is_absolute() || vibex_ui::markdown::is_windows_drive_path(&normalized) {
        return Some(candidate);
    }
    for root in search_roots {
        let joined = root.join(&candidate);
        if joined.exists() {
            return Some(joined);
        }
    }
    search_roots
        .first()
        .map(|root| root.join(&candidate))
        .or(Some(candidate))
}

fn default_colleague_remote_methods() -> Vec<vibex_bot_ui::bridge::BotLinkRemoteMethodOption> {
    use vibex_bot_ui::bridge::{
        BotLinkMethodStatus, BotLinkRemoteMethod, BotLinkRemoteMethodOption,
    };
    BotLinkRemoteMethod::ALL
        .into_iter()
        .map(|method| BotLinkRemoteMethodOption {
            method,
            status: if method == BotLinkRemoteMethod::LocalNetwork {
                BotLinkMethodStatus::OnDemand
            } else {
                BotLinkMethodStatus::Disabled
            },
            origin: None,
        })
        .collect()
}

fn map_remote_method_state(
    snapshot: &vibex_core::RemoteMethodSnapshot,
) -> vibex_bot_ui::bridge::BotLinkMethodStatus {
    use vibex_bot_ui::bridge::BotLinkMethodStatus;
    use vibex_core::RemoteMethodState;
    match snapshot.state {
        RemoteMethodState::Online if snapshot.candidate_available => BotLinkMethodStatus::Online,
        RemoteMethodState::Online
        | RemoteMethodState::Checking
        | RemoteMethodState::Enabling
        | RemoteMethodState::Degraded
        | RemoteMethodState::Stopping => BotLinkMethodStatus::Connecting,
        RemoteMethodState::Error
        | RemoteMethodState::Conflict
        | RemoteMethodState::RepairRequired
        | RemoteMethodState::ConfirmationNeeded => BotLinkMethodStatus::Error,
        RemoteMethodState::Disabled => BotLinkMethodStatus::Disabled,
    }
}

fn build_colleague_remote_methods_from_snapshot(
    snapshot: &vibex_core::RemoteConnectivitySnapshot,
) -> Vec<vibex_bot_ui::bridge::BotLinkRemoteMethodOption> {
    use vibex_bot_ui::bridge::{
        BotLinkMethodStatus, BotLinkRemoteMethod, BotLinkRemoteMethodOption,
    };
    use vibex_core::RemoteConnectivityMethod;

    let relay_snap = snapshot.method(RemoteConnectivityMethod::SelfHostedRelay);
    let relay_is_official = relay_snap
        .and_then(|s| s.origin.as_deref())
        .is_some_and(vibex_core::is_official_relay_origin);
    let relay_is_custom = relay_snap
        .and_then(|s| s.origin.as_deref())
        .is_some_and(|o| !o.trim().is_empty() && !vibex_core::is_official_relay_origin(o));

    let official_relay = if relay_is_official {
        let s = relay_snap.unwrap();
        BotLinkRemoteMethodOption {
            method: BotLinkRemoteMethod::OfficialRelay,
            status: map_remote_method_state(s),
            origin: None,
        }
    } else {
        BotLinkRemoteMethodOption {
            method: BotLinkRemoteMethod::OfficialRelay,
            status: BotLinkMethodStatus::Disabled,
            origin: None,
        }
    };

    let local_network = BotLinkRemoteMethodOption {
        method: BotLinkRemoteMethod::LocalNetwork,
        status: BotLinkMethodStatus::OnDemand,
        origin: None,
    };

    let tailscale = match snapshot.method(RemoteConnectivityMethod::TailscaleServe) {
        Some(s) => BotLinkRemoteMethodOption {
            method: BotLinkRemoteMethod::TailscaleServe,
            status: map_remote_method_state(s),
            origin: s.origin.clone(),
        },
        None => BotLinkRemoteMethodOption {
            method: BotLinkRemoteMethod::TailscaleServe,
            status: BotLinkMethodStatus::Disabled,
            origin: None,
        },
    };

    let direct_https = match snapshot.method(RemoteConnectivityMethod::Direct) {
        Some(s) => BotLinkRemoteMethodOption {
            method: BotLinkRemoteMethod::DirectHttps,
            status: map_remote_method_state(s),
            origin: s.origin.clone(),
        },
        None => BotLinkRemoteMethodOption {
            method: BotLinkRemoteMethod::DirectHttps,
            status: BotLinkMethodStatus::Disabled,
            origin: None,
        },
    };

    let self_hosted_relay = if relay_is_custom {
        let s = relay_snap.unwrap();
        BotLinkRemoteMethodOption {
            method: BotLinkRemoteMethod::SelfHostedRelay,
            status: map_remote_method_state(s),
            origin: s.origin.clone(),
        }
    } else {
        BotLinkRemoteMethodOption {
            method: BotLinkRemoteMethod::SelfHostedRelay,
            status: BotLinkMethodStatus::Disabled,
            origin: None,
        }
    };

    vec![
        official_relay,
        local_network,
        tailscale,
        direct_https,
        self_hosted_relay,
    ]
}

fn build_colleague_remote_methods_from_publications(
    publications: &[vibex_core::RemotePairingPublicationSummary],
) -> Vec<vibex_bot_ui::bridge::BotLinkRemoteMethodOption> {
    use vibex_bot_ui::bridge::{BotLinkMethodStatus, BotLinkRemoteMethod};
    use vibex_core::{RemotePairingPublicationMethod, RemotePairingPublicationState};

    let mut options = default_colleague_remote_methods();
    for pub_item in publications {
        let target = match pub_item.method {
            RemotePairingPublicationMethod::TailscaleServe => {
                Some(BotLinkRemoteMethod::TailscaleServe)
            }
            RemotePairingPublicationMethod::Direct => Some(BotLinkRemoteMethod::DirectHttps),
            RemotePairingPublicationMethod::SelfHostedRelay => match pub_item.origin.as_deref() {
                Some(origin) if vibex_core::is_official_relay_origin(origin) => {
                    Some(BotLinkRemoteMethod::OfficialRelay)
                }
                Some(origin) if !origin.trim().is_empty() => {
                    Some(BotLinkRemoteMethod::SelfHostedRelay)
                }
                _ => None,
            },
            RemotePairingPublicationMethod::Unknown => None,
        };
        let Some(target) = target else {
            continue;
        };
        let status = match pub_item.state {
            RemotePairingPublicationState::Online => BotLinkMethodStatus::Online,
            RemotePairingPublicationState::Checking
            | RemotePairingPublicationState::Enabling
            | RemotePairingPublicationState::Degraded
            | RemotePairingPublicationState::Stopping
            | RemotePairingPublicationState::Unknown => BotLinkMethodStatus::Connecting,
            RemotePairingPublicationState::Error
            | RemotePairingPublicationState::Conflict
            | RemotePairingPublicationState::RepairRequired
            | RemotePairingPublicationState::ConfirmationNeeded => BotLinkMethodStatus::Error,
            RemotePairingPublicationState::Disabled => BotLinkMethodStatus::Disabled,
        };
        if let Some(slot) = options.iter_mut().find(|item| item.method == target) {
            slot.status = status;
            slot.origin = (target != BotLinkRemoteMethod::OfficialRelay)
                .then(|| pub_item.origin.clone())
                .flatten()
                .filter(|o| !vibex_core::is_official_relay_origin(o));
        }
    }
    options
}

fn preferred_colleague_invite_method(
    current: vibex_bot_ui::bridge::BotLinkRemoteMethod,
    methods: &[vibex_bot_ui::bridge::BotLinkRemoteMethodOption],
) -> vibex_bot_ui::bridge::BotLinkRemoteMethod {
    use vibex_bot_ui::bridge::{BotLinkMethodStatus, BotLinkRemoteMethod};
    let is_online = |m: BotLinkRemoteMethod| {
        methods
            .iter()
            .find(|item| item.method == m)
            .is_some_and(|item| item.status == BotLinkMethodStatus::Online)
    };
    if current != BotLinkRemoteMethod::LocalNetwork && is_online(current) {
        return current;
    }
    for candidate in [
        BotLinkRemoteMethod::OfficialRelay,
        BotLinkRemoteMethod::SelfHostedRelay,
        BotLinkRemoteMethod::TailscaleServe,
        BotLinkRemoteMethod::DirectHttps,
    ] {
        if is_online(candidate) {
            return candidate;
        }
    }
    BotLinkRemoteMethod::LocalNetwork
}

fn colleague_offer_methods(
    summary: &vibex_core::RemotePairingOfferSummary,
) -> Vec<vibex_bot_ui::bridge::BotLinkRemoteMethod> {
    use vibex_bot_ui::bridge::BotLinkRemoteMethod;
    let mut out = Vec::new();
    if let Some(relay) = summary.relay_candidate.as_ref() {
        let method = if vibex_core::is_official_relay_origin(&relay.url) {
            BotLinkRemoteMethod::OfficialRelay
        } else {
            BotLinkRemoteMethod::SelfHostedRelay
        };
        out.push(method);
    }
    for candidate in &summary.direct_candidates {
        let method = match candidate.transport {
            vibex_core::RemotePairingTransport::Tailnet => {
                Some(BotLinkRemoteMethod::TailscaleServe)
            }
            vibex_core::RemotePairingTransport::Direct => Some(BotLinkRemoteMethod::DirectHttps),
            _ => None,
        };
        if let Some(m) = method
            && !out.contains(&m)
        {
            out.push(m);
        }
    }
    out
}

fn resolve_local_lan_ipv4_for_peer(
    peer_origin: &str,
    gateway_loopback_only: bool,
) -> Option<std::net::Ipv4Addr> {
    let parsed = url::Url::parse(peer_origin.trim()).ok()?;
    let url::Host::Ipv4(target_v4) = parsed.host()? else {
        return None;
    };
    if gateway_loopback_only && !target_v4.is_loopback() {
        return None;
    }
    let port = parsed.port_or_known_default().unwrap_or(443);
    let socket = std::net::UdpSocket::bind((std::net::Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((target_v4, port)).ok()?;
    let std::net::IpAddr::V4(local_v4) = socket.local_addr().ok()?.ip() else {
        return None;
    };
    if local_v4.is_unspecified()
        || (gateway_loopback_only && !local_v4.is_loopback())
        || (!gateway_loopback_only && local_v4.is_loopback() && !target_v4.is_loopback())
        || !vibex_core::is_local_network_address(std::net::IpAddr::V4(local_v4))
    {
        return None;
    }
    Some(local_v4)
}

fn format_colleague_invite_link(
    method: vibex_bot_ui::bridge::BotLinkRemoteMethod,
    launch_fragment: &str,
) -> Option<String> {
    let segment = method.invite_transport_segment()?;
    let fragment = launch_fragment.strip_prefix('#').unwrap_or(launch_fragment);
    Some(format!("vibex://open/{segment}#{fragment}"))
}

fn build_peer_endpoint_json(
    credential: &crate::remote_client::DesktopRemoteCredential,
    include_headless_credentials: bool,
) -> serde_json::Value {
    if !include_headless_credentials {
        return serde_json::json!({
            "serverUrl": credential.record.server_url,
            "deviceId": credential.record.auth.device_id.as_str(),
        });
    }
    let relay = credential.relay.as_ref().map(|r| {
        serde_json::json!({
            "url": r.url,
            "roomId": r.room_id,
            "localPeerId": r.local_peer_id,
            "pcPeerId": r.pc_peer_id,
            "pcPublicKey": r.pc_public_key,
        })
    });
    serde_json::json!({
        "serverUrl": credential.record.server_url,
        "deviceId": credential.record.auth.device_id.as_str(),
        "url": credential.record.server_url,
        "auth": {
            "deviceId": credential.record.auth.device_id.as_str(),
            "authToken": credential.record.auth.auth_token,
        },
        "identityPrivateKey": credential.identity_private_key,
        "expectedServerId": credential.expected_server_id,
        "expectedServerIdentityPublicKey": credential.record.server_identity_public_key,
        "pinnedTlsCertificateDer": credential.pinned_tls_certificate_der,
        "allowInsecureLocalDev": credential.allow_insecure_local_dev,
        "relay": relay,
    })
}

fn list_nsh_workspace_dir(dir: &str) -> Vec<BotWorkspaceFileItem> {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name == ".DS_Store" {
            continue;
        }
        let path = entry.path();
        let meta = entry.metadata().ok();
        let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
        let size_bytes = if is_dir {
            0
        } else {
            meta.as_ref().map(|m| m.len()).unwrap_or(0)
        };
        items.push(BotWorkspaceFileItem {
            name,
            path: path.to_string_lossy().to_string(),
            is_dir,
            size_bytes,
        });
    }
    items.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    items
}

fn collect_idle_bot_candidates(
    bots: &[BotRecord],
    statuses: &[BotStatusSnapshot],
    dismissed: &HashSet<BotId>,
    now_ms: i64,
) -> Vec<BotIdleCandidate> {
    let mut entries = Vec::new();
    for bot in bots {
        if bot.archived_at_ms.is_some() || dismissed.contains(&bot.id) {
            continue;
        }
        if let Some(st) = statuses.iter().find(|s| s.bot.id == bot.id)
            && (!st.active_workers.is_empty()
                || !st.needs_you.is_empty()
                || st.expression == BotExpressionState::Working)
        {
            continue;
        }
        let last_activity_ms = bot.updated_at_ms.max(bot.created_at_ms);
        let idle_ms = now_ms.saturating_sub(last_activity_ms);
        if idle_ms < BOT_IDLE_THRESHOLD_MS {
            continue;
        }
        let idle_days = (idle_ms / (24 * 60 * 60 * 1_000)).max(30) as u64;
        entries.push(BotIdleCandidate {
            bot_id: bot.id.clone(),
            name: bot.name.clone(),
            idle_days,
        });
    }
    entries.sort_by(|a, b| b.idle_days.cmp(&a.idle_days).then(a.name.cmp(&b.name)));
    entries
}

fn resolve_bot_doc_path(home_dir: &str, target: &BotDocTarget) -> Option<PathBuf> {
    if home_dir.trim().is_empty() {
        return None;
    }
    let home = Path::new(home_dir);
    let memory_dir = home.join("memory");
    match target {
        BotDocTarget::GlobalMemory => Some(memory_dir.join("MEMORY.md")),
        BotDocTarget::Soul => home.parent().map(|root| root.join("meta").join("SOUL.md")),
        BotDocTarget::Topic { slug } => {
            let trimmed = slug.trim();
            if trimmed.is_empty()
                || trimmed.contains('/')
                || trimmed.contains('\\')
                || trimmed.contains("..")
            {
                return None;
            }
            Some(memory_dir.join(format!("{trimmed}.md")))
        }
        BotDocTarget::NewTopic => None,
    }
}

static BOT_DOC_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn rename_bot_doc_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
            ) && std::fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            std::fs::remove_file(to)?;
            std::fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

fn write_bot_doc_file(path: &Path, raw_content: &str) -> Result<usize, String> {
    use std::ffi::OsString;
    use std::io::Write as _;
    use std::sync::atomic::Ordering;

    let redacted = redact_secrets(raw_content);
    let normalized = redacted.sanitized.replace('\r', "");
    let Some(file_name) = path.file_name().filter(|name| !name.is_empty()) else {
        return Err("bot doc path must include a file name".to_string());
    };
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }

    let pid = std::process::id();
    let mut opened = None;
    for _ in 0..64 {
        let seq = BOT_DOC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut tmp_name = OsString::from(".");
        tmp_name.push(file_name);
        tmp_name.push(format!(".tmp.{pid}.{seq}"));
        let tmp_path = path.with_file_name(tmp_name);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&tmp_path) {
            Ok(file) => {
                opened = Some((tmp_path, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        }
    }

    let Some((tmp_path, mut file)) = opened else {
        return Err("could not allocate unique temp file for bot doc".to_string());
    };

    let write_result = (|| -> std::io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(normalized.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if let Err(error) = write_result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(error.to_string());
    }

    if let Err(error) = rename_bot_doc_replacing(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(error.to_string());
    }

    Ok(redacted.redaction_count)
}

fn hsla_to_theme_rgba(color: gpui::Hsla) -> ThemeRgba {
    let rgba: gpui::Rgba = color.into();
    let r = (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    let a = (rgba.a.clamp(0.0, 1.0) * 255.0).round() as u32;
    ThemeRgba((r << 24) | (g << 16) | (b << 8) | a)
}

fn hsla_relative_luminance(color: gpui::Hsla) -> f32 {
    let rgba: gpui::Rgba = color.into();
    let linear = |c: f32| {
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(rgba.r) + 0.7152 * linear(rgba.g) + 0.0722 * linear(rgba.b)
}

fn hsla_contrast_ratio(a: gpui::Hsla, b: gpui::Hsla) -> f32 {
    let la = hsla_relative_luminance(a);
    let lb = hsla_relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn resolve_bot_bubble_bg(is_dark: bool, card: gpui::Hsla, muted: gpui::Hsla) -> gpui::Hsla {
    if is_dark {
        // `module_surface(true)` only blends 35% from `background` toward `card`
        // so nested tiles can sit above it, which leaves borderless dark-mode
        // bot bubbles nearly indistinguishable from the canvas. Step halfway
        // from `card` to `muted` so bot bubbles lift cleanly off the dark
        // canvas as a calm neutral surface.
        crate::motion::mix(card, muted, 0.50)
    } else {
        crate::theme::module_surface(false)
    }
}

fn resolve_user_bubble_colors(
    is_dark: bool,
    page_bg: gpui::Hsla,
    foreground: gpui::Hsla,
    theme_accent: gpui::Hsla,
) -> (gpui::Hsla, gpui::Hsla) {
    let page_bg = page_bg.alpha(1.0);
    let foreground = foreground.alpha(1.0);
    let accent = theme_accent.alpha(1.0);
    let pure_white = gpui::white();
    let pure_black = gpui::black();

    if is_dark {
        // Tint the opaque page surface with the active theme's signature accent
        // (`sidebar-primary`). Scale the mix weight down for bright pastel
        // accents (e.g. Monokai gold, Catppuccin mauve) so the bubble stays
        // calm and legible while deep accents (e.g. Vibex Dark blue) read with
        // unmistakable separation from neutral bot bubbles.
        let bubble_bg = if accent.s < 0.12 && accent.l < 0.25 {
            crate::motion::mix(page_bg, foreground, 0.22)
        } else {
            let accent_lum = hsla_relative_luminance(accent);
            let mix_t = (0.55 - (accent_lum - 0.08) * 0.65).clamp(0.24, 0.55);
            crate::motion::mix(page_bg, accent, mix_t)
        };
        let fg = if hsla_contrast_ratio(bubble_bg, foreground) >= 5.0 {
            foreground
        } else if hsla_contrast_ratio(bubble_bg, pure_white)
            >= hsla_contrast_ratio(bubble_bg, pure_black)
        {
            pure_white
        } else {
            pure_black
        };
        (bubble_bg, fg)
    } else {
        // In light themes, use the active theme's signature accent directly for
        // instant separation from light neutral bot bubbles, gently deepening
        // toward `foreground` only when needed to keep white text WCAG AA+.
        let mut bubble_bg = accent;
        for step in 1..=12 {
            if hsla_contrast_ratio(bubble_bg, pure_white) >= 4.8 {
                break;
            }
            bubble_bg = crate::motion::mix(accent, foreground, (step as f32) * 0.08);
        }
        let fg = if hsla_contrast_ratio(bubble_bg, pure_white)
            >= hsla_contrast_ratio(bubble_bg, foreground)
        {
            pure_white
        } else {
            foreground
        };
        (bubble_bg, fg)
    }
}

fn build_bot_theme_palette<T>(
    cx: &Context<T>,
    sidebar_frosted_glass: bool,
) -> BotSpaceThemePalette {
    let t = cx.theme();
    let is_dark = t.is_dark();
    // When frosted glass or a wallpaper backdrop is active, the desktop's
    // docked sidebar container owns the blurred/translucent surface; keep the
    // nested NSH sidebar root transparent so it shines straight through without
    // opaque cover or double-compounding alpha.
    let sidebar_bg = if sidebar_frosted_glass || t.sidebar.a < 0.99 {
        ThemeRgba(0x00000000)
    } else {
        hsla_to_theme_rgba(t.sidebar)
    };
    let card_surface = crate::theme::semantic_color("card", is_dark);
    let bot_bubble_bg = resolve_bot_bubble_bg(is_dark, card_surface, t.muted);
    let (user_bubble_bg, user_bubble_fg) = resolve_user_bubble_colors(
        is_dark,
        crate::theme::page_plate(is_dark),
        t.foreground,
        t.sidebar_primary,
    );
    let composer_surface = crate::theme::semantic_color("composer-surface", is_dark);
    let composer_input_bg = if is_dark {
        crate::motion::mix(
            composer_surface,
            crate::theme::semantic_color("foreground", is_dark),
            0.055,
        )
    } else {
        composer_surface
    };
    let composer_border = if is_dark {
        t.foreground.opacity(0.14)
    } else {
        t.border
    };
    let composer_focus_border = crate::motion::mix(composer_border, t.ring, 0.6);
    let (inline_code_fg, inline_code_bg) = crate::markdown::inline_code_tint_colors(t);
    BotSpaceThemePalette {
        dark: is_dark,
        sidebar_bg,
        canvas_bg: hsla_to_theme_rgba(t.background),
        inspector_bg: hsla_to_theme_rgba(crate::theme::semantic_color(
            "right-rail-surface",
            is_dark,
        )),
        glass_header_bg: hsla_to_theme_rgba(t.background.opacity(0.92)),
        surface_card: hsla_to_theme_rgba(card_surface),
        surface_elevated: hsla_to_theme_rgba(t.popover),
        surface_subtle: hsla_to_theme_rgba(t.muted.opacity(if is_dark { 0.45 } else { 0.55 })),
        surface_hover: hsla_to_theme_rgba(crate::theme::hover_wash(is_dark)),
        surface_active: hsla_to_theme_rgba(crate::theme::active_wash(is_dark)),
        pill_track: hsla_to_theme_rgba(crate::theme::tab_strip_plate(t)),
        input_bg: hsla_to_theme_rgba(composer_input_bg),
        composer_border: hsla_to_theme_rgba(composer_border),
        composer_focus_border: hsla_to_theme_rgba(composer_focus_border),
        border: hsla_to_theme_rgba(t.border),
        border_subtle: hsla_to_theme_rgba(t.border.opacity(0.60)),
        border_strong: hsla_to_theme_rgba(t.foreground.opacity(if is_dark { 0.24 } else { 0.22 })),
        fg: hsla_to_theme_rgba(t.foreground),
        fg_secondary: hsla_to_theme_rgba(t.secondary_foreground),
        fg_muted: hsla_to_theme_rgba(t.muted_foreground),
        primary: hsla_to_theme_rgba(t.primary),
        primary_hover: hsla_to_theme_rgba(t.primary_hover),
        primary_fg: hsla_to_theme_rgba(t.primary_foreground),
        success: hsla_to_theme_rgba(t.success),
        warning: hsla_to_theme_rgba(t.warning),
        danger: hsla_to_theme_rgba(t.danger),
        danger_fg: hsla_to_theme_rgba(t.danger_foreground),
        info: hsla_to_theme_rgba(t.info),
        inline_code_fg: hsla_to_theme_rgba(inline_code_fg),
        inline_code_bg: hsla_to_theme_rgba(inline_code_bg),
        chart_1: hsla_to_theme_rgba(t.chart_1),
        chart_2: hsla_to_theme_rgba(t.chart_2),
        chart_3: hsla_to_theme_rgba(t.chart_3),
        chart_4: hsla_to_theme_rgba(t.chart_4),
        chart_5: hsla_to_theme_rgba(t.chart_5),
        bot_bubble_bg: hsla_to_theme_rgba(bot_bubble_bg),
        bot_bubble_border: hsla_to_theme_rgba(t.border.opacity(0.75)),
        user_bubble_bg: hsla_to_theme_rgba(user_bubble_bg),
        user_bubble_fg: hsla_to_theme_rgba(user_bubble_fg),
        scrim: hsla_to_theme_rgba(t.overlay),
    }
}

fn strip_btw_command(input: &str) -> Option<&str> {
    let bytes = input.as_bytes();
    if bytes.len() <= 4 || !bytes[..4].eq_ignore_ascii_case(b"/btw") {
        return None;
    }
    let rest = &input[4..];
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let question = rest.trim();
    (!question.is_empty()).then_some(question)
}

fn resolve_nsh_interface_font_family(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case(".SystemUIFont")
        || trimmed.eq_ignore_ascii_case("platform_default")
        || trimmed.eq_ignore_ascii_case("system-ui")
        || trimmed.eq_ignore_ascii_case("sans-serif")
    {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn resolve_nsh_code_font_family(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    let candidate = if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("platform_monospace")
        || trimmed.eq_ignore_ascii_case("monospace")
    {
        crate::theme::default_mono_font_family().to_string()
    } else {
        trimmed.to_string()
    };
    let clean = candidate
        .trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .trim();
    if clean.is_empty() {
        None
    } else {
        Some(clean.to_string())
    }
}

fn bot_locale_to_nsh_locale(locale: BotSpaceLocale) -> Option<nsh_core::platform::Locale> {
    let tag = match locale {
        BotSpaceLocale::En => "en-US",
        BotSpaceLocale::ZhCn => "zh-CN",
        BotSpaceLocale::ZhTw => "zh-TW",
        BotSpaceLocale::Ja => "ja-JP",
        BotSpaceLocale::Ko => "ko-KR",
        BotSpaceLocale::De => "de-DE",
        BotSpaceLocale::Fr => "fr-FR",
        BotSpaceLocale::Es => "es-ES",
        BotSpaceLocale::PtBr => "pt-BR",
        BotSpaceLocale::Ru => "ru-RU",
    };
    nsh_core::platform::Locale::parse(tag)
}

struct NshThemeOverrideColors {
    background: String,
    foreground: String,
    card: String,
    card_foreground: String,
    popover: String,
    popover_foreground: String,
    primary: String,
    primary_foreground: String,
    secondary: String,
    secondary_foreground: String,
    muted: String,
    muted_foreground: String,
    accent: String,
    accent_foreground: String,
    destructive: String,
    destructive_foreground: String,
    border: String,
    input: String,
    ring: String,
}

fn format_bot_nsh_theme_overrides_json(
    appearance: &BotSpaceAppearance,
    colors: &NshThemeOverrideColors,
) -> String {
    let mut theme = serde_json::Map::new();
    theme.insert(
        "background".to_string(),
        serde_json::Value::String(colors.background.clone()),
    );
    theme.insert(
        "foreground".to_string(),
        serde_json::Value::String(colors.foreground.clone()),
    );
    theme.insert(
        "card".to_string(),
        serde_json::Value::String(colors.card.clone()),
    );
    theme.insert(
        "card-foreground".to_string(),
        serde_json::Value::String(colors.card_foreground.clone()),
    );
    theme.insert(
        "popover".to_string(),
        serde_json::Value::String(colors.popover.clone()),
    );
    theme.insert(
        "popover-foreground".to_string(),
        serde_json::Value::String(colors.popover_foreground.clone()),
    );
    theme.insert(
        "primary".to_string(),
        serde_json::Value::String(colors.primary.clone()),
    );
    theme.insert(
        "primary-foreground".to_string(),
        serde_json::Value::String(colors.primary_foreground.clone()),
    );
    theme.insert(
        "secondary".to_string(),
        serde_json::Value::String(colors.secondary.clone()),
    );
    theme.insert(
        "secondary-foreground".to_string(),
        serde_json::Value::String(colors.secondary_foreground.clone()),
    );
    theme.insert(
        "muted".to_string(),
        serde_json::Value::String(colors.muted.clone()),
    );
    theme.insert(
        "muted-foreground".to_string(),
        serde_json::Value::String(colors.muted_foreground.clone()),
    );
    theme.insert(
        "accent".to_string(),
        serde_json::Value::String(colors.accent.clone()),
    );
    theme.insert(
        "accent-foreground".to_string(),
        serde_json::Value::String(colors.accent_foreground.clone()),
    );
    theme.insert(
        "destructive".to_string(),
        serde_json::Value::String(colors.destructive.clone()),
    );
    theme.insert(
        "destructive-foreground".to_string(),
        serde_json::Value::String(colors.destructive_foreground.clone()),
    );
    theme.insert(
        "border".to_string(),
        serde_json::Value::String(colors.border.clone()),
    );
    theme.insert(
        "input".to_string(),
        serde_json::Value::String(colors.input.clone()),
    );
    theme.insert(
        "ring".to_string(),
        serde_json::Value::String(colors.ring.clone()),
    );

    if let Some(sans) = appearance.interface_font_family.as_deref()
        && !sans.trim().is_empty()
    {
        theme.insert(
            "font-sans".to_string(),
            serde_json::Value::String(sans.trim().to_string()),
        );
    }
    if let Some(mono) = appearance.code_font_family.as_deref()
        && !mono.trim().is_empty()
    {
        theme.insert(
            "font-mono".to_string(),
            serde_json::Value::String(mono.trim().to_string()),
        );
    }

    serde_json::json!({
        "cssVars": {
            "theme": theme,
        }
    })
    .to_string()
}

fn theme_rgba_to_css_hex(color: ThemeRgba) -> String {
    let r = ((color.0 >> 24) & 0xff) as u8;
    let g = ((color.0 >> 16) & 0xff) as u8;
    let b = ((color.0 >> 8) & 0xff) as u8;
    let a = (color.0 & 0xff) as u8;
    if a >= 254 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

fn build_bot_nsh_theme_override_colors_key<T>(cx: &Context<T>) -> [ThemeRgba; 18] {
    let t = cx.theme();
    let is_dark = t.is_dark();
    [
        hsla_to_theme_rgba(t.background),
        hsla_to_theme_rgba(t.foreground),
        hsla_to_theme_rgba(crate::theme::semantic_color("card", is_dark)),
        hsla_to_theme_rgba(t.popover),
        hsla_to_theme_rgba(t.popover_foreground),
        hsla_to_theme_rgba(t.primary),
        hsla_to_theme_rgba(t.primary_foreground),
        hsla_to_theme_rgba(t.secondary),
        hsla_to_theme_rgba(t.secondary_foreground),
        hsla_to_theme_rgba(t.muted),
        hsla_to_theme_rgba(t.muted_foreground),
        hsla_to_theme_rgba(t.accent),
        hsla_to_theme_rgba(t.accent_foreground),
        hsla_to_theme_rgba(t.danger),
        hsla_to_theme_rgba(t.danger_foreground),
        hsla_to_theme_rgba(t.border),
        hsla_to_theme_rgba(t.input),
        hsla_to_theme_rgba(t.ring),
    ]
}

fn build_bot_nsh_theme_overrides_json_from_colors(
    appearance: &BotSpaceAppearance,
    key: &[ThemeRgba; 18],
) -> String {
    let colors = NshThemeOverrideColors {
        background: theme_rgba_to_css_hex(key[0]),
        foreground: theme_rgba_to_css_hex(key[1]),
        card: theme_rgba_to_css_hex(key[2]),
        card_foreground: theme_rgba_to_css_hex(key[1]),
        popover: theme_rgba_to_css_hex(key[3]),
        popover_foreground: theme_rgba_to_css_hex(key[4]),
        primary: theme_rgba_to_css_hex(key[5]),
        primary_foreground: theme_rgba_to_css_hex(key[6]),
        secondary: theme_rgba_to_css_hex(key[7]),
        secondary_foreground: theme_rgba_to_css_hex(key[8]),
        muted: theme_rgba_to_css_hex(key[9]),
        muted_foreground: theme_rgba_to_css_hex(key[10]),
        accent: theme_rgba_to_css_hex(key[11]),
        accent_foreground: theme_rgba_to_css_hex(key[12]),
        destructive: theme_rgba_to_css_hex(key[13]),
        destructive_foreground: theme_rgba_to_css_hex(key[14]),
        border: theme_rgba_to_css_hex(key[15]),
        input: theme_rgba_to_css_hex(key[16]),
        ring: theme_rgba_to_css_hex(key[17]),
    };
    format_bot_nsh_theme_overrides_json(appearance, &colors)
}

fn format_room_message_with_attachments(
    trimmed: &str,
    attachments: &[MessageAttachment],
) -> String {
    vibex_bot_ui::inline_token::format_room_message_with_attachments(trimmed, attachments)
}

/// Returns the active direct Bot target, or `None` when the workspace is
/// currently showing a multi-Bot room or the new-group flow (where a stale
/// `selected_bot_id` must not hijack room-level path resolution).
fn resolve_active_direct_bot_id(
    space_target: Option<&BotSpaceTarget>,
    selected_bot_id: Option<&BotId>,
) -> Option<BotId> {
    match space_target {
        Some(BotSpaceTarget::Bot(id)) => Some(id.clone()),
        Some(
            BotSpaceTarget::Room(_) | BotSpaceTarget::PeerBot { .. } | BotSpaceTarget::NewGroup,
        ) => None,
        None => selected_bot_id.cloned(),
    }
}

/// Returns `true` only when the desktop left sidebar is both eligible to dock
/// inline in the current viewport and expanded by the user.
fn resolve_bot_left_sidebar_visible(sidebar_docked: bool, sidebar_visible: bool) -> bool {
    sidebar_docked && sidebar_visible
}

impl VibexWorkbench {
    /// Opens or focuses the Floating Bot Companion Pill for `bot_id`, offering a
    /// compact handover confirmation dialog if another Bot currently holds the
    /// single-Bot desktop lease.
    pub(super) fn open_bot_live_copilot_from_ui(
        &mut self,
        bot_id: BotId,
        force_handover: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(bot) = self.bot_shell.bots.iter().find(|b| b.id == bot_id).cloned() else {
            return;
        };
        if bot.backing_kind == vibex_core::BotBackingKind::CloudAssistant {
            return;
        }

        // Already active on this Bot: reveal or reopen the floating Companion Pill.
        if let Some(active) = self.bot_shell.active_live_copilot.clone() {
            if active.bot_id == bot_id {
                if let Some(handle) = self.bot_live_pill_window {
                    defer_window_activation(handle, cx, false, |_, _| {});
                    return;
                }
                self.open_bot_live_pill_window(backend, bot, Some(active), None, None, cx);
                return;
            }
            if !force_handover {
                self.prompt_bot_live_handover_dialog(active.bot_name, bot, cx);
                return;
            }
        }

        // Read persisted per-Bot Live Co-Pilot preferences before falling back
        // to BotDefault (reusing this Bot's own configured Agent/Provider) +
        // global Speech STT settings.
        let saved_cfg = self
            .ui_state
            .bot_live_config_for(&bot.id, bot.autonomy_preset);
        let idle_timeout_secs = saved_cfg.clamped_idle_timeout_secs();
        let pointer_copilot_enabled = saved_cfg.pointer_copilot_enabled;

        // Auto-enable built-in offline STT (SenseVoice Small) and start the
        // background download when Live Co-Pilot will rely on global STT and
        // no STT engine/model is ready yet.
        let uses_global_stt = match &saved_cfg.backend {
            None | Some(vibex_core::BotLiveBackendSelection::BotDefault { .. }) => {
                std::env::var("VIBEX_BOT_LIVE_REALTIME_URL")
                    .ok()
                    .map(|s| s.trim().is_empty())
                    .unwrap_or(true)
            }
            Some(vibex_core::BotLiveBackendSelection::Composed { stt, .. }) => {
                matches!(stt, vibex_core::BotLiveSttConfig::Off)
            }
            Some(vibex_core::BotLiveBackendSelection::NativeRealtime { .. }) => false,
        };
        if uses_global_stt {
            self.ensure_speech_ready_for_bot_live(cx);
        }

        let global_stt = self.ui_state.speech.to_bot_live_stt_config();
        let backend_selection = match saved_cfg.backend {
            None | Some(vibex_core::BotLiveBackendSelection::BotDefault { .. }) => {
                self.default_bot_live_backend_selection()
            }
            Some(vibex_core::BotLiveBackendSelection::Composed {
                brain_source, stt, ..
            }) => {
                let effective_stt = if matches!(stt, vibex_core::BotLiveSttConfig::Off) {
                    global_stt
                } else {
                    stt
                };
                Some(vibex_core::BotLiveBackendSelection::Composed {
                    brain_source,
                    stt: effective_stt,
                    tts: vibex_core::BotLiveTtsConfig::Off,
                })
            }
            Some(native @ vibex_core::BotLiveBackendSelection::NativeRealtime { .. }) => {
                Some(native)
            }
        };
        let speak_replies = matches!(
            backend_selection,
            Some(vibex_core::BotLiveBackendSelection::NativeRealtime { .. })
        ) && saved_cfg.speak_replies;
        let request = vibex_core::StartBotLiveCoPilotRequest {
            bot_id: bot.id.clone(),
            mode: Some(saved_cfg.default_mode),
            capture_scope: Some(saved_cfg.default_capture_scope),
            backend: backend_selection,
            idle_timeout_secs: Some(idle_timeout_secs),
            speak_replies: Some(speak_replies),
            pointer_copilot_enabled: Some(pointer_copilot_enabled),
            force_handover,
        };

        let tokio = gpui_tokio::Tokio::handle(cx);
        let start_backend = backend.clone();
        let join =
            tokio.spawn(async move { start_backend.bot().start_bot_live_copilot(request).await });

        // Close any previous Bot's floating pill & overlay immediately before
        // starting the new session (cancelling any in-flight flight animation).
        self.bot_shell.takeoff_pending_live_bot_id = None;
        self.bot_shell.takeoff_pending_fallback_task = None;
        self.bot_shell.returning_live_bot_id = None;
        if let Some(prev) = self.bot_live_pill_window.take() {
            defer_window_removal(prev, cx);
        }
        if let Some(prev_ov) = self.bot_live_overlay_window.take() {
            defer_window_removal(prev_ov, cx);
        }

        let bot_for_open = bot.clone();
        let backend_for_open = backend.clone();
        self.bot_live_pill_open_task = Some(cx.spawn(async move |this, cx| {
            let outcome = match join.await {
                Ok(Ok(live)) => Ok(live),
                Ok(Err(err)) => Err(format_bot_backend_error(&err)),
                Err(_) => Err("Bot SayGo start task was interrupted".to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.bot_live_pill_open_task = None;
                match outcome {
                    Ok(live) => {
                        this.bot_shell.returning_live_bot_id = None;
                        this.bot_shell.active_live_copilot = Some(live.clone());
                        this.bot_shell.live_platform_capabilities = Some(live.capabilities.clone());
                        let takeoff_anchor = this.bot_live_chat_avatar_anchor(&bot_for_open.id, cx);
                        if takeoff_anchor.is_some() {
                            let pending_id = bot_for_open.id.clone();
                            this.bot_shell.takeoff_pending_live_bot_id = Some(pending_id.clone());
                            this.bot_shell.takeoff_pending_fallback_task =
                                Some(cx.spawn(async move |this, cx| {
                                    cx.background_executor()
                                        .timer(std::time::Duration::from_millis(300))
                                        .await;
                                    let _ = this.update(cx, |this, cx| {
                                        if this.bot_shell.takeoff_pending_live_bot_id.as_ref()
                                            == Some(&pending_id)
                                        {
                                            this.bot_shell.takeoff_pending_live_bot_id = None;
                                            this.bot_shell.takeoff_pending_fallback_task = None;
                                            cx.notify();
                                        }
                                    });
                                }));
                        } else {
                            this.bot_shell.takeoff_pending_live_bot_id = None;
                            this.bot_shell.takeoff_pending_fallback_task = None;
                        }
                        // Open the click-through overlay first and the interactive
                        // Companion Pill second so the Pill stays above the overlay
                        // in topmost Z-order.
                        this.open_bot_live_overlay_window(
                            backend_for_open.clone(),
                            bot_for_open.clone(),
                            Some(live.clone()),
                            cx,
                        );
                        this.open_bot_live_pill_window(
                            backend_for_open,
                            bot_for_open,
                            Some(live),
                            None,
                            takeoff_anchor,
                            cx,
                        );
                    }
                    Err(message) => {
                        // Never silently drop the click: open the Companion Pill expanded
                        // with the actionable readiness/provider message.
                        this.open_bot_live_pill_window(
                            backend_for_open,
                            bot_for_open,
                            None,
                            Some(message),
                            None,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn refresh_bot_live_capabilities_from_ui(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.live_capabilities_probing = true;
        self.bot_shell.live_capabilities_attempted = true;
        let tokio = gpui_tokio::Tokio::handle(cx);
        let join = tokio.spawn(async move { backend.bot().probe_bot_live_capabilities().await });
        self.bot_shell.live_capabilities_task = Some(cx.spawn(async move |this, cx| {
            let probed = join.await.ok().and_then(Result::ok);
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.live_capabilities_probing = false;
                this.bot_shell.live_capabilities_task = None;
                if let Some(caps) = probed {
                    this.bot_shell.live_platform_capabilities = Some(caps);
                    cx.notify();
                }
            });
        }));
    }

    /// Returns the screen/window anchor for `bot_id`'s direct chat top-center
    /// avatar slot **only** when that Bot's direct chat is actively visible on
    /// screen and motion is enabled.
    fn bot_live_chat_avatar_anchor(
        &self,
        bot_id: &BotId,
        cx: &gpui::App,
    ) -> Option<crate::bot_live_pill::BotLiveFlightAnchor> {
        if !self.is_bot_stage_open()
            || self.bot_shell.nsh_subview.is_some()
            || self.bot_stage_is_fullscreen()
            || crate::motion::reduced_motion(cx)
        {
            return None;
        }
        if self.bot_shell.space_target.as_ref() != Some(&BotSpaceTarget::Bot(bot_id.clone())) {
            return None;
        }
        let (stage_bounds, win_bounds) = self.bot_shell.nsh_main_stage_geometry.get()?;
        let stage_w = f32::from(stage_bounds.size.width);
        let stage_h = f32::from(stage_bounds.size.height);
        if stage_w <= 1.0 || stage_h <= 1.0 {
            return None;
        }
        let win_ox = f32::from(win_bounds.origin.x);
        let win_oy = f32::from(win_bounds.origin.y);
        let is_wayland = crate::bot_live_overlay::is_wayland_session();
        let hyprland_placement = if is_wayland {
            crate::bot_live_overlay::hyprland_process_window_placement()
        } else {
            None
        };
        let main_window_origin = if !is_wayland || win_ox.abs() > 0.5 || win_oy.abs() > 0.5 {
            Some((win_ox, win_oy))
        } else {
            None
        };
        Some(crate::bot_live_pill::BotLiveFlightAnchor {
            stage_center_x: f32::from(stage_bounds.origin.x) + stage_w * 0.5,
            stage_avatar_top_y: f32::from(stage_bounds.origin.y) + 8.0,
            main_window_origin,
            hyprland_placement,
            main_window_size: (
                f32::from(win_bounds.size.width),
                f32::from(win_bounds.size.height),
            ),
        })
    }

    /// Closes the SayGo Companion Pill (and always removes the click-through
    /// annotation overlay immediately). When `allow_return_animation` is true
    /// and `bot_id`'s direct chat is currently open on screen, flies the
    /// Companion Pill back into the chat avatar slot before removing the window.
    fn close_bot_live_pill_with_optional_return(
        &mut self,
        bot_id: Option<BotId>,
        allow_return_animation: bool,
        cx: &mut Context<Self>,
    ) {
        self.bot_shell.takeoff_pending_live_bot_id = None;
        self.bot_shell.takeoff_pending_fallback_task = None;
        self.bot_live_overlay_open_task = None;
        if let Some(handle) = self.bot_live_overlay_window.take() {
            defer_window_removal(handle, cx);
        }

        if allow_return_animation
            && let Some(bot_id) = bot_id
            && let Some(handle) = self.bot_live_pill_window
            && let Some(anchor) = self.bot_live_chat_avatar_anchor(&bot_id, cx)
        {
            self.bot_shell.returning_live_bot_id = Some(bot_id);
            let started = handle
                .update(cx, |surface, window, cx| {
                    surface.start_return_flight(anchor, window, cx);
                })
                .is_ok();
            if started {
                cx.notify();
                return;
            }
        }

        self.bot_shell.returning_live_bot_id = None;
        if let Some(handle) = self.bot_live_pill_window.take() {
            defer_window_removal(handle, cx);
        }
        cx.notify();
    }

    pub(super) fn stop_bot_live_copilot_from_ui(&mut self, cx: &mut Context<Self>) {
        let closing_bot_id = self
            .bot_shell
            .active_live_copilot
            .as_ref()
            .map(|live| live.bot_id.clone());
        self.bot_shell.active_live_copilot = None;
        self.close_bot_live_pill_with_optional_return(closing_bot_id, true, cx);
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let tokio = gpui_tokio::Tokio::handle(cx);
        tokio.spawn(async move {
            let _ = backend
                .bot()
                .stop_bot_live_copilot(Some("owner_closed".to_string()))
                .await;
        });
    }

    pub(crate) fn toggle_bot_live_copilot_shortcut(&mut self, cx: &mut Context<Self>) {
        if self.bot_shell.active_live_copilot.is_some() {
            self.stop_bot_live_copilot_from_ui(cx);
            return;
        }
        let target_bot_id = resolve_active_direct_bot_id(
            self.bot_shell.space_target.as_ref(),
            self.bot_shell.selected_bot_id.as_ref(),
        )
        .or_else(|| {
            self.bot_shell
                .bots
                .iter()
                .find(|bot| !bot.paused)
                .or_else(|| self.bot_shell.bots.first())
                .map(|bot| bot.id.clone())
        });
        if let Some(bot_id) = target_bot_id {
            self.open_bot_live_copilot_from_ui(bot_id, false, cx);
        }
    }

    pub(crate) fn toggle_bot_live_mute_shortcut(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.bot_shell.active_live_copilot.as_ref() else {
            return;
        };
        let next_muted = !active.muted;
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let tokio = gpui_tokio::Tokio::handle(cx);
        let join = tokio.spawn(async move { backend.bot().set_bot_live_muted(next_muted).await });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(updated)) = join.await {
                let _ = this.update(cx, |this, cx| {
                    this.bot_shell.active_live_copilot = Some(updated);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn default_bot_live_backend_selection(&self) -> Option<vibex_core::BotLiveBackendSelection> {
        let env_ws = std::env::var("VIBEX_BOT_LIVE_REALTIME_URL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if let Some(endpoint_url) = env_ws {
            let protocol = std::env::var("VIBEX_BOT_LIVE_REALTIME_PROTOCOL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "openai_realtime_compat".to_string());
            let model = std::env::var("VIBEX_BOT_LIVE_REALTIME_MODEL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "gpt-realtime".to_string());
            return Some(vibex_core::BotLiveBackendSelection::NativeRealtime {
                protocol,
                provider_profile_id: None,
                endpoint_url: Some(endpoint_url),
                model,
            });
        }
        Some(vibex_core::BotLiveBackendSelection::BotDefault {
            stt: self.ui_state.speech.to_bot_live_stt_config(),
        })
    }

    fn prompt_bot_live_handover_dialog(
        &mut self,
        holder_name: String,
        target_bot: BotRecord,
        cx: &mut Context<Self>,
    ) {
        let Some(window_handle) = self.window_handle else {
            return;
        };
        let entity = cx.entity().downgrade();
        let target_id = target_bot.id.clone();
        let target_name = target_bot.name.clone();
        let locale = current_bot_locale();
        let title = locale.tr_fmt(
            "Switch Bot SayGo to \"{target}\"?",
            "切换 Bot SayGo 给「{target}」？",
            "切換 Bot SayGo 給「{target}」？",
            &[("target", target_name)],
        );
        let body = locale.tr_fmt(
            "The active Bot SayGo session for \"{holder}\" will end and save a summary to its home chat.",
            "「{holder}」当前的 Bot SayGo 会话将结束，并把摘要保存到其主对话。",
            "「{holder}」目前的 Bot SayGo 對話將結束，並把摘要儲存到其主對話。",
            &[("holder", holder_name)],
        );
        let cancel_label = locale.tr("Cancel", "取消", "取消").to_string();
        let switch_label = locale
            .tr("Switch control", "切换控制权", "切換控制權")
            .to_string();

        let _ = window_handle.update(cx, |_, window, cx| {
            window.open_dialog(cx, move |dialog, _, _| {
                let accept_entity = entity.clone();
                let accept_id = target_id.clone();
                dialog
                    .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                    .title(title.clone())
                    .child(div().child(body.clone()))
                    .footer(
                        gpui_component::dialog::DialogFooter::new()
                            .child(
                                gpui_component::dialog::DialogClose::new().child(
                                    gpui_component::button::Button::new("cancel-bot-live-handover")
                                        .secondary()
                                        .label(cancel_label.clone()),
                                ),
                            )
                            .child(
                                gpui_component::dialog::DialogAction::new().child(
                                    gpui_component::button::Button::new(
                                        "confirm-bot-live-handover",
                                    )
                                    .primary()
                                    .label(switch_label.clone()),
                                ),
                            ),
                    )
                    .on_ok(move |_, _, cx| {
                        let _ = accept_entity.update(cx, |this, cx| {
                            this.open_bot_live_copilot_from_ui(accept_id.clone(), true, cx);
                        });
                        true
                    })
            });
        });
    }

    fn open_bot_live_pill_window(
        &mut self,
        backend: BackendFacade,
        bot: BotRecord,
        initial_live: Option<vibex_core::BotLiveCoPilotSnapshot>,
        initial_error: Option<String>,
        takeoff_anchor: Option<crate::bot_live_pill::BotLiveFlightAnchor>,
        cx: &mut Context<Self>,
    ) {
        self.open_bot_live_pill_window_with_mode(
            backend,
            bot,
            initial_live,
            initial_error,
            takeoff_anchor,
            true,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn open_bot_live_pill_window_with_mode(
        &mut self,
        backend: BackendFacade,
        bot: BotRecord,
        initial_live: Option<vibex_core::BotLiveCoPilotSnapshot>,
        initial_error: Option<String>,
        takeoff_anchor: Option<crate::bot_live_pill::BotLiveFlightAnchor>,
        prefer_wayland_layer_shell: bool,
        cx: &mut Context<Self>,
    ) {
        let use_wayland_layer_shell =
            prefer_wayland_layer_shell && crate::bot_live_overlay::is_wayland_session();
        let fixed_region_mode = cfg!(target_os = "windows") || use_wayland_layer_shell;
        let canvas_overlay_mode = use_wayland_layer_shell;

        if use_wayland_layer_shell {
            crate::bot_live_overlay::ensure_hyprland_layer_rules();
        }

        let appearance_state = self.ui_state.appearance.clone();
        let backdrop = self.backdrop();
        let theme_palette = build_bot_theme_palette(cx, false);
        let bot_appearance = self.build_bot_space_appearance(cx);
        let ui_scale = bot_appearance.ui_scale().clamp(0.5, 3.0);

        // On Linux Wayland LayerShell, use a full-display transparent overlay
        // canvas (`size(0, 0)` per `zwlr_layer_shell_v1` so the compositor
        // matches landscape/portrait/HiDPI monitor geometry accurately) shaped
        // via `wl_surface::set_input_region`. On Windows, keep a fixed
        // frameless `WS_POPUP` scaled by `ui_scale` and shaped via `SetWindowRgn`.
        let initial_bounds = if canvas_overlay_mode {
            gpui::Bounds::new(
                gpui::point(gpui::px(0.0), gpui::px(0.0)),
                gpui::size(gpui::px(0.0), gpui::px(0.0)),
            )
        } else {
            let initial_size = if fixed_region_mode || initial_error.is_some() {
                gpui::size(
                    gpui::px(vibex_bot_ui::PILL_EXPANDED_WIDTH_PX * ui_scale),
                    gpui::px(vibex_bot_ui::PILL_EXPANDED_HEIGHT_PX * ui_scale),
                )
            } else {
                gpui::size(
                    gpui::px(vibex_bot_ui::PILL_COLLAPSED_WIDTH_PX * ui_scale),
                    gpui::px(vibex_bot_ui::PILL_COLLAPSED_HEIGHT_PX * ui_scale),
                )
            };
            cx.primary_display()
                .map(|display| {
                    let bounds = display.bounds();
                    let x = bounds.origin.x + (bounds.size.width - initial_size.width) * 0.5;
                    let y = bounds.origin.y + gpui::px(24.0);
                    gpui::Bounds::new(gpui::point(x, y), initial_size)
                })
                .unwrap_or_else(|| gpui::Bounds::centered(None, initial_size, cx))
        };

        #[cfg(target_os = "windows")]
        let kind = gpui::WindowKind::PopUp;
        #[cfg(target_os = "linux")]
        let kind = if use_wayland_layer_shell {
            gpui::WindowKind::LayerShell(gpui::layer_shell::LayerShellOptions {
                namespace: "vibex-bot-live-pill".to_string(),
                layer: gpui::layer_shell::Layer::Overlay,
                anchor: gpui::layer_shell::Anchor::TOP
                    | gpui::layer_shell::Anchor::BOTTOM
                    | gpui::layer_shell::Anchor::LEFT
                    | gpui::layer_shell::Anchor::RIGHT,
                exclusive_zone: None,
                exclusive_edge: None,
                margin: None,
                keyboard_interactivity: gpui::layer_shell::KeyboardInteractivity::OnDemand,
            })
        } else {
            gpui::WindowKind::Floating
        };
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        let kind = gpui::WindowKind::Floating;

        let options = gpui::WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(initial_bounds)),
            kind,
            titlebar: None,
            window_decorations: Some(gpui::WindowDecorations::Client),
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            focus: false,
            is_movable: !use_wayland_layer_shell,
            is_resizable: false,
            is_minimizable: false,
            window_min_size: Some(gpui::size(
                gpui::px(vibex_bot_ui::PILL_COLLAPSED_WIDTH_PX * ui_scale),
                gpui::px(vibex_bot_ui::PILL_COLLAPSED_HEIGHT_PX * ui_scale),
            )),
            app_id: super::release_application_id().ok().map(str::to_string),
            icon: super::window_icon().ok(),
            ..Default::default()
        };

        let initial_show_subtitles = self
            .ui_state
            .bot_live_config_for(&bot.id, bot.autonomy_preset)
            .show_subtitles;
        let tokio = gpui_tokio::Tokio::handle(cx);
        let workbench = cx.weak_entity();
        let fallback_backend = backend.clone();
        let fallback_bot = bot.clone();
        let fallback_live = initial_live.clone();
        let fallback_error = initial_error.clone();
        let fallback_anchor = takeoff_anchor;

        let open_window = cx.open_window(options, move |window, cx| {
            crate::theme::apply_appearance(&appearance_state, backdrop, Some(window), cx);
            window.set_background_appearance(gpui::WindowBackgroundAppearance::Transparent);
            window.set_rem_size(cx.theme().font_size);
            let surface = cx.new(|cx| {
                crate::bot_live_pill::BotLivePillSurface::new(
                    backend,
                    tokio,
                    bot.id.clone(),
                    bot.name.clone(),
                    bot.avatar.clone(),
                    initial_live,
                    initial_error,
                    theme_palette,
                    bot_appearance,
                    initial_show_subtitles,
                    fixed_region_mode,
                    canvas_overlay_mode,
                    takeoff_anchor,
                    window,
                    cx,
                )
            });

            let surface_events = surface.clone();
            cx.subscribe(
                &surface_events,
                move |_, event: &crate::bot_live_pill::BotLivePillSurfaceEvent, cx| {
                    let workbench = workbench.clone();
                    match event {
                        crate::bot_live_pill::BotLivePillSurfaceEvent::SnapshotUpdated(next) => {
                            let next = next.as_deref().cloned();
                            let _ = workbench.update(cx, |this, cx| {
                                this.bot_shell.active_live_copilot = next;
                                cx.notify();
                            });
                        }
                        crate::bot_live_pill::BotLivePillSurfaceEvent::OpenWorkerSession(sid) => {
                            let sid = sid.clone();
                            let _ = workbench.update(cx, |this, cx| {
                                this.bot_shell.nsh_subview = None;
                                this.exit_bot_mode(cx);
                                if this.ui_state.workbench.active_tab != "agent" {
                                    this.ui_state.workbench.active_tab = "agent".to_string();
                                }
                                this.select_session(sid, cx);
                            });
                        }
                        crate::bot_live_pill::BotLivePillSurfaceEvent::TakeoffStarted(bot_id) => {
                            let bot_id = bot_id.clone();
                            let _ = workbench.update(cx, |this, cx| {
                                if this.bot_shell.takeoff_pending_live_bot_id.as_ref()
                                    == Some(&bot_id)
                                {
                                    this.bot_shell.takeoff_pending_live_bot_id = None;
                                    this.bot_shell.takeoff_pending_fallback_task = None;
                                    cx.notify();
                                }
                            });
                        }
                        crate::bot_live_pill::BotLivePillSurfaceEvent::CloseRequested(bot_id) => {
                            let bot_id = bot_id.clone();
                            let _ = workbench.update(cx, |this, cx| {
                                this.bot_shell.active_live_copilot = None;
                                this.close_bot_live_pill_with_optional_return(
                                    Some(bot_id),
                                    true,
                                    cx,
                                );
                            });
                        }
                        crate::bot_live_pill::BotLivePillSurfaceEvent::ReturnFlightFinished(
                            bot_id,
                        ) => {
                            let bot_id = bot_id.clone();
                            let _ = workbench.update(cx, |this, cx| {
                                if let Some(handle) = this.bot_live_pill_window.take() {
                                    defer_window_removal(handle, cx);
                                }
                                if let Some(handle) = this.bot_live_overlay_window.take() {
                                    defer_window_removal(handle, cx);
                                }
                                if this.bot_shell.returning_live_bot_id.as_ref() == Some(&bot_id) {
                                    this.bot_shell.returning_live_bot_id = None;
                                    this.bot_shell.live_avatar_landed_seq = this
                                        .bot_shell
                                        .live_avatar_landed_seq
                                        .wrapping_add(1)
                                        .max(1);
                                    this.bot_shell.live_avatar_landed =
                                        Some((this.bot_shell.live_avatar_landed_seq, bot_id));
                                }
                                cx.notify();
                            });
                        }
                        crate::bot_live_pill::BotLivePillSurfaceEvent::Closed => {
                            let _ = workbench.update(cx, |this, cx| {
                                this.close_bot_live_pill_with_optional_return(None, false, cx);
                            });
                        }
                    }
                },
            )
            .detach();
            // Return `BotLivePillSurface` directly without `gpui_component::Root`
            // so the kit host never paints an opaque rectangular background plate
            // or window border around the rounded transparent capsule.
            surface
        });

        self.bot_live_pill_open_task = Some(cx.spawn(async move |this, cx| {
            let opened = open_window.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_live_pill_open_task = None;
                match opened {
                    Ok(handle) => {
                        this.bot_live_pill_window = Some(handle);
                        cx.notify();
                    }
                    Err(err) if use_wayland_layer_shell => {
                        // Stock Wayland compositors lacking `zwlr_layer_shell_v1`
                        // (such as GNOME Mutter) fall back cleanly to Floating.
                        tracing::info!(
                            "live co-pilot layer-shell pill unavailable on this compositor, falling back to floating window: {err}"
                        );
                        this.open_bot_live_pill_window_with_mode(
                            fallback_backend,
                            fallback_bot,
                            fallback_live,
                            fallback_error,
                            fallback_anchor,
                            false,
                            cx,
                        );
                    }
                    Err(err) => {
                        tracing::warn!("failed to open live co-pilot companion pill window: {err}");
                    }
                }
            });
        }));
    }

    fn open_bot_live_overlay_window(
        &mut self,
        backend: BackendFacade,
        bot: BotRecord,
        initial_live: Option<vibex_core::BotLiveCoPilotSnapshot>,
        cx: &mut Context<Self>,
    ) {
        if let Some(prev) = self.bot_live_overlay_window.take() {
            defer_window_removal(prev, cx);
        }

        let app_id = super::release_application_id().ok().map(str::to_string);
        let options = crate::bot_live_overlay::overlay_window_options(app_id, cx);
        let appearance_state = self.ui_state.appearance.clone();
        let backdrop = self.backdrop();
        let tokio = gpui_tokio::Tokio::handle(cx);
        let workbench = cx.weak_entity();

        let open_window = cx.open_window(options, move |window, cx| {
            crate::theme::apply_appearance(&appearance_state, backdrop, Some(window), cx);
            window.set_background_appearance(gpui::WindowBackgroundAppearance::Transparent);
            window.set_rem_size(cx.theme().font_size);
            let surface = cx.new(|cx| {
                crate::bot_live_overlay::BotLiveOverlaySurface::new(
                    backend,
                    tokio,
                    bot.id.clone(),
                    bot.name.clone(),
                    bot.avatar.tile_color,
                    initial_live,
                    window,
                    cx,
                )
            });

            let surface_events = surface.clone();
            cx.subscribe(
                &surface_events,
                move |_, event: &crate::bot_live_overlay::BotLiveOverlaySurfaceEvent, cx| {
                    let workbench = workbench.clone();
                    match event {
                        crate::bot_live_overlay::BotLiveOverlaySurfaceEvent::Closed => {
                            let _ = workbench.update(cx, |this, cx| {
                                if let Some(handle) = this.bot_live_overlay_window.take() {
                                    defer_window_removal(handle, cx);
                                }
                                cx.notify();
                            });
                        }
                    }
                },
            )
            .detach();
            // Return `BotLiveOverlaySurface` directly without `gpui_component::Root`
            // so the full-screen click-through overlay stays truly transparent
            // instead of painting an opaque background plate across the display.
            surface
        });

        self.bot_live_overlay_open_task = Some(cx.spawn(async move |this, cx| {
            let opened = open_window.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_live_overlay_open_task = None;
                match opened {
                    Ok(handle) => {
                        this.bot_live_overlay_window = Some(handle.into());
                        cx.notify();
                    }
                    Err(err) => {
                        // Honest Wayland/compositor degradation (e.g. stock GNOME lacking
                        // zwlr_layer_shell_v1): log once and continue using Companion Pill.
                        tracing::info!(
                            "live co-pilot click-through overlay unavailable on this compositor: {err}"
                        );
                    }
                }
            });
        }));
    }
}

fn sync_bot_topic_projection_from_session(
    topic: &mut vibex_core::BotHomeSessionSummary,
    session: &AgentSession,
) {
    let session_ts = session.last_message_at_ms.max(session.updated_at_ms);
    if session_ts >= topic.updated_at_ms && !session.title.is_empty() {
        topic.title = session.title.clone();
    }
    topic.state = session.state;
    topic.archived_at_ms = session.archived_at_ms;
    topic.updated_at_ms = topic.updated_at_ms.max(session_ts);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_colors() -> NshThemeOverrideColors {
        NshThemeOverrideColors {
            background: "#121214".to_string(),
            foreground: "#f4f4f6".to_string(),
            card: "#1a1a1d".to_string(),
            card_foreground: "#f4f4f6".to_string(),
            popover: "#1d1d21".to_string(),
            popover_foreground: "#f4f4f6".to_string(),
            primary: "#3b82f6".to_string(),
            primary_foreground: "#ffffff".to_string(),
            secondary: "#26262b".to_string(),
            secondary_foreground: "#e4e4e7".to_string(),
            muted: "#222227".to_string(),
            muted_foreground: "#a1a1aa".to_string(),
            accent: "#2a2a30".to_string(),
            accent_foreground: "#f4f4f6".to_string(),
            destructive: "#ef4444".to_string(),
            destructive_foreground: "#ffffff".to_string(),
            border: "#32323a".to_string(),
            input: "#26262b".to_string(),
            ring: "#60a5fa".to_string(),
        }
    }

    #[test]
    fn bot_locale_maps_all_locales_to_nsh_locale() {
        for locale in BotSpaceLocale::ALL {
            assert!(
                bot_locale_to_nsh_locale(locale).is_some(),
                "expected nsh locale for {locale:?}"
            );
        }
    }

    #[test]
    fn resolve_nsh_interface_font_filters_platform_sentinels() {
        assert_eq!(resolve_nsh_interface_font_family(""), None);
        assert_eq!(resolve_nsh_interface_font_family(".SystemUIFont"), None);
        assert_eq!(resolve_nsh_interface_font_family("platform_default"), None);
        assert_eq!(resolve_nsh_interface_font_family("system-ui"), None);
        assert_eq!(
            resolve_nsh_interface_font_family("\"Inter\""),
            Some("Inter".to_string())
        );
    }

    #[test]
    fn resolve_nsh_code_font_falls_back_to_default_mono() {
        let fallback = resolve_nsh_code_font_family("platform_monospace");
        assert!(fallback.is_some());
        assert_eq!(
            resolve_nsh_code_font_family("JetBrains Mono"),
            Some("JetBrains Mono".to_string())
        );
    }

    #[test]
    fn theme_overrides_json_parses_with_nsh_base_and_preserves_fonts() {
        let appearance = BotSpaceAppearance {
            interface_font_family: Some("Inter".to_string()),
            code_font_family: Some("JetBrains Mono".to_string()),
            ..BotSpaceAppearance::default()
        };
        let json = format_bot_nsh_theme_overrides_json(&appearance, &sample_colors());
        let parsed = nsh_base::theme_overrides(&json).expect("valid nsh theme overrides JSON");
        assert_eq!(parsed.font("font-sans").map(AsRef::as_ref), Some("Inter"));
        assert_eq!(
            parsed.font("font-mono").map(AsRef::as_ref),
            Some("JetBrains Mono")
        );
        assert!(parsed.color("background").is_some());
        assert!(!parsed.is_empty());

        let system_default = BotSpaceAppearance {
            interface_font_family: None,
            code_font_family: Some("JetBrains Mono".to_string()),
            ..BotSpaceAppearance::default()
        };
        let default_json = format_bot_nsh_theme_overrides_json(&system_default, &sample_colors());
        let default_parsed =
            nsh_base::theme_overrides(&default_json).expect("valid default nsh overrides JSON");
        assert_eq!(default_parsed.font("font-sans"), None);
        assert_eq!(
            default_parsed.font("font-mono").map(AsRef::as_ref),
            Some("JetBrains Mono")
        );
    }

    #[test]
    fn dark_bot_bubble_bg_lifts_clearly_above_canvas_and_below_user_bubble() {
        let dark = vibex_ui::default_theme(vibex_ui::GpuiThemeMode::Dark);
        let bg = crate::theme::semantic_color_for(&dark, "background");
        let card = crate::theme::semantic_color_for(&dark, "card");
        let muted = crate::theme::semantic_color_for(&dark, "muted");
        let bubble = resolve_bot_bubble_bg(true, card, muted);

        assert!(
            bubble.l - bg.l > 0.05,
            "dark bot bubble ({}) should separate clearly from canvas ({})",
            bubble.l,
            bg.l
        );
        assert!(
            bubble.l > card.l && bubble.l < muted.l,
            "dark bot bubble ({}) should sit between card ({}) and user muted ({})",
            bubble.l,
            card.l,
            muted.l
        );
    }

    #[test]
    fn user_bubble_colors_follow_theme_accent_and_separate_from_bot_bubble() {
        let rgb_distance = |a: gpui::Hsla, b: gpui::Hsla| -> f32 {
            let ra: gpui::Rgba = a.into();
            let rb: gpui::Rgba = b.into();
            ((ra.r - rb.r).powi(2) + (ra.g - rb.g).powi(2) + (ra.b - rb.b).powi(2)).sqrt()
        };

        for mode in vibex_ui::GpuiThemeMode::ALL {
            let is_dark = mode.is_dark();
            let mut distinct_user_bgs = std::collections::HashSet::new();
            for def in vibex_ui::themes_for(mode) {
                let bg = crate::theme::semantic_color_for(&def, "background");
                let card = crate::theme::semantic_color_for(&def, "card");
                let muted = crate::theme::semantic_color_for(&def, "muted");
                let fg = crate::theme::semantic_color_for(&def, "foreground");
                let accent = crate::theme::semantic_color_for(&def, "sidebar-primary");

                let bot_bg = if is_dark {
                    resolve_bot_bubble_bg(true, card, muted)
                } else {
                    muted
                };
                let (user_bg, user_fg) = resolve_user_bubble_colors(is_dark, bg, fg, accent);

                assert_eq!(user_bg.a, 1.0, "{}: user bubble should stay opaque", def.id);
                let contrast = hsla_contrast_ratio(user_bg, user_fg);
                assert!(
                    contrast >= 4.8,
                    "{}: user bubble contrast ({contrast:.2}) must meet WCAG AA+",
                    def.id
                );
                let dist = rgb_distance(user_bg, bot_bg);
                assert!(
                    dist > 0.12,
                    "{}: user bubble should separate visually from bot bubble (dist={dist:.3})",
                    def.id
                );
                distinct_user_bgs.insert(hsla_to_theme_rgba(user_bg).0);
            }
            assert!(
                distinct_user_bgs.len() > 1,
                "{mode:?}: user bubble color should adapt across themes"
            );
        }
    }

    #[test]
    fn resolve_bot_local_path_handles_windows_file_urls_anchors_and_percent_encoding() {
        let win_url = "file:///C:/Users/Alice/My%20Docs/%E6%B5%8B%E8%AF%95.md#L10-L20";
        assert_eq!(
            resolve_bot_local_path(win_url, &[]),
            Some(PathBuf::from("C:/Users/Alice/My Docs/测试.md"))
        );

        let two_slash_win = "file://C:/Users/Alice/src/lib.rs:42:5";
        assert_eq!(
            resolve_bot_local_path(two_slash_win, &[]),
            Some(PathBuf::from("C:/Users/Alice/src/lib.rs"))
        );

        let posix_url = "file:///tmp/my%20folder/%E6%96%87%E6%A1%A3.txt#L3";
        assert_eq!(
            resolve_bot_local_path(posix_url, &[]),
            Some(PathBuf::from("/tmp/my folder/文档.txt"))
        );
    }

    #[test]
    fn resolve_bot_local_path_searches_bot_home_and_authorized_project_roots() {
        let unique = format!(
            "vibex-bot-path-test-{}-{}",
            std::process::id(),
            unix_timestamp_ms()
        );
        let base = std::env::temp_dir().join(unique);
        let home_dir = base.join("bot-home");
        let project_dir = base.join("project-a");
        std::fs::create_dir_all(home_dir.join("notes")).expect("create home notes dir");
        std::fs::create_dir_all(project_dir.join("src")).expect("create project src dir");
        let home_file = home_dir.join("notes").join("todo.md");
        let project_file = project_dir.join("src").join("main.rs");
        std::fs::write(&home_file, "# todo\n").expect("write home file");
        std::fs::write(&project_file, "fn main() {}\n").expect("write project file");

        let roots = vec![home_dir.clone(), project_dir.clone()];

        // Relative file in Bot home with #L anchor resolves to Bot home.
        assert_eq!(
            resolve_bot_local_path("notes/todo.md#L1-L5", &roots),
            Some(home_file.clone())
        );
        // Relative file in authorized project root resolves when absent from Bot home.
        assert_eq!(
            resolve_bot_local_path("src/main.rs:10:2", &roots),
            Some(project_file.clone())
        );
        // confine_path_to_home accepts relative paths inside home_dir and rejects escapes.
        let confined = confine_path_to_home(&home_dir.to_string_lossy(), "notes/todo.md")
            .expect("relative path inside home_dir should confine");
        assert_eq!(
            confined,
            std::fs::canonicalize(&home_file).expect("canonicalize home file")
        );
        assert!(
            confine_path_to_home(&home_dir.to_string_lossy(), "../project-a/src/main.rs").is_none()
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn resolve_active_direct_bot_id_excludes_room_and_new_group_targets() {
        let stale = BotId::new();
        let direct = BotId::new();

        assert_eq!(
            resolve_active_direct_bot_id(Some(&BotSpaceTarget::Bot(direct.clone())), Some(&stale)),
            Some(direct)
        );
        assert_eq!(
            resolve_active_direct_bot_id(
                Some(&BotSpaceTarget::Room("room-1".to_string())),
                Some(&stale)
            ),
            None
        );
        assert_eq!(
            resolve_active_direct_bot_id(Some(&BotSpaceTarget::NewGroup), Some(&stale)),
            None
        );
        assert_eq!(
            resolve_active_direct_bot_id(None, Some(&stale)),
            Some(stale)
        );
        assert_eq!(resolve_active_direct_bot_id(None, None), None);
    }

    #[test]
    fn bot_shell_fresh_chat_undo_lifecycle_and_home_session_projection() {
        let mut state = super::super::bot_wiring::BotShellState::default();
        let bot_a = BotId::new();
        let bot_b = BotId::new();
        let s1 = VibexSessionId::new();
        let s2 = VibexSessionId::new();
        let s3 = VibexSessionId::new();
        let sb = VibexSessionId::new();

        // Recording fresh chat from s1 -> s2 exposes s1 as undo target while on s2.
        state.record_fresh_chat_undo_target(&bot_a, Some(s1.clone()), &s2);
        assert_eq!(
            state.active_fresh_chat_undo_target(&bot_a, Some(&s2)),
            Some(s1.clone())
        );
        // If active session already matches the undo target, it is suppressed.
        assert_eq!(state.active_fresh_chat_undo_target(&bot_a, Some(&s1)), None);

        // Starting another fresh chat s2 -> s3 updates the undo target to s2.
        state.record_fresh_chat_undo_target(&bot_a, Some(s2.clone()), &s3);
        assert_eq!(
            state.active_fresh_chat_undo_target(&bot_a, Some(&s3)),
            Some(s2.clone())
        );

        // Clearing (on switch/send/dismiss) removes the undo target.
        assert!(state.clear_fresh_chat_undo_target(&bot_a));
        assert!(!state.clear_fresh_chat_undo_target(&bot_a));
        assert_eq!(state.active_fresh_chat_undo_target(&bot_a, Some(&s3)), None);

        // Projected home sessions filter by bot_id and sync `is_home` to the live home_session_id.
        state.selected_home_sessions = vec![
            vibex_core::BotHomeSessionSummary {
                bot_id: bot_a.clone(),
                session_id: s2.clone(),
                is_home: true,
                title: "Alpha Home".to_string(),
                message_count: 3,
                preview: Some("Second chat".to_string()),
                created_at_ms: 200,
                updated_at_ms: 250,
                state: AgentSessionState::Idle,
                unread_count: 0,
                pending_attention_count: 0,
                archived_at_ms: None,
                pending_context_reset_at_ms: None,
            },
            vibex_core::BotHomeSessionSummary {
                bot_id: bot_a.clone(),
                session_id: s1.clone(),
                is_home: false,
                title: "Alpha Home".to_string(),
                message_count: 10,
                preview: Some("First chat".to_string()),
                created_at_ms: 100,
                updated_at_ms: 150,
                state: AgentSessionState::Idle,
                unread_count: 0,
                pending_attention_count: 0,
                archived_at_ms: None,
                pending_context_reset_at_ms: None,
            },
            vibex_core::BotHomeSessionSummary {
                bot_id: bot_b.clone(),
                session_id: sb.clone(),
                is_home: true,
                title: "Beta Home".to_string(),
                message_count: 1,
                preview: None,
                created_at_ms: 300,
                updated_at_ms: 300,
                state: AgentSessionState::Idle,
                unread_count: 0,
                pending_attention_count: 0,
                archived_at_ms: None,
                pending_context_reset_at_ms: None,
            },
        ];

        let projected = state.projected_home_sessions_for(&bot_a, Some(&s1));
        assert_eq!(projected.len(), 2);
        // Active home session must be pinned first even when another session has a newer updated_at_ms.
        assert_eq!(projected[0].session_id, s1);
        assert!(projected[0].is_home);
        assert_eq!(projected[1].session_id, s2);
        assert!(!projected[1].is_home);
    }

    #[test]
    fn bot_shell_isolates_selected_topic_scope_keys_unread_and_btw_per_session() {
        let mut state = super::super::bot_wiring::BotShellState::default();
        let bot_id = BotId::new();
        let main_sid = VibexSessionId::new();
        let topic_a = VibexSessionId::new();
        let topic_b = VibexSessionId::new();

        state.home_sessions_by_bot.insert(
            bot_id.clone(),
            vec![
                vibex_core::BotHomeSessionSummary {
                    bot_id: bot_id.clone(),
                    session_id: main_sid.clone(),
                    is_home: true,
                    title: "Main".to_string(),
                    message_count: 2,
                    preview: None,
                    created_at_ms: 100,
                    updated_at_ms: 150,
                    state: AgentSessionState::Idle,
                    unread_count: 0,
                    pending_attention_count: 0,
                    archived_at_ms: None,
                    pending_context_reset_at_ms: None,
                },
                vibex_core::BotHomeSessionSummary {
                    bot_id: bot_id.clone(),
                    session_id: topic_a.clone(),
                    is_home: false,
                    title: "Topic A".to_string(),
                    message_count: 1,
                    preview: None,
                    created_at_ms: 200,
                    updated_at_ms: 300,
                    state: AgentSessionState::Running,
                    unread_count: 0,
                    pending_attention_count: 0,
                    archived_at_ms: None,
                    pending_context_reset_at_ms: None,
                },
                vibex_core::BotHomeSessionSummary {
                    bot_id: bot_id.clone(),
                    session_id: topic_b.clone(),
                    is_home: false,
                    title: "Archived Topic".to_string(),
                    message_count: 1,
                    preview: None,
                    created_at_ms: 250,
                    updated_at_ms: 400,
                    state: AgentSessionState::Idle,
                    unread_count: 0,
                    pending_attention_count: 0,
                    archived_at_ms: Some(500),
                    pending_context_reset_at_ms: None,
                },
            ],
        );

        // Selecting a sub-topic changes the active session and scope key without
        // mutating `is_home` on the fixed main topic.
        state
            .selected_session_by_bot
            .insert(bot_id.clone(), topic_a.clone());
        assert_eq!(
            state.active_session_id_for_bot(&bot_id),
            Some(topic_a.clone())
        );
        assert_eq!(
            state.direct_scope_key_for_bot(&bot_id, None),
            BotSpaceSnapshot::bot_session_scope_key(&bot_id, &topic_a)
        );
        assert_ne!(
            state.direct_scope_key_for_bot(&bot_id, Some(&main_sid)),
            state.direct_scope_key_for_bot(&bot_id, Some(&topic_a))
        );

        // Projected ordering: main first, then active sub-topics (newest created_at_ms
        // first regardless of updated_at_ms bumps), then archived topics.
        let topic_c = VibexSessionId::new();
        state.home_sessions_by_bot.get_mut(&bot_id).unwrap().push(
            vibex_core::BotHomeSessionSummary {
                bot_id: bot_id.clone(),
                session_id: topic_c.clone(),
                is_home: false,
                title: "Newer Topic C".to_string(),
                message_count: 1,
                preview: None,
                created_at_ms: 220,
                updated_at_ms: 220,
                state: AgentSessionState::Idle,
                unread_count: 0,
                pending_attention_count: 0,
                archived_at_ms: None,
                pending_context_reset_at_ms: None,
            },
        );
        let projected = state.projected_home_sessions_for(&bot_id, Some(&main_sid));
        assert_eq!(projected[0].session_id, main_sid);
        assert!(projected[0].is_home);
        // topic_c (created=220, updated=220) stays ahead of topic_a (created=200, updated=300).
        assert_eq!(projected[1].session_id, topic_c);
        assert_eq!(projected[2].session_id, topic_a);
        assert!(projected[2].archived_at_ms.is_none());
        assert_eq!(projected[3].session_id, topic_b);
        assert!(projected[3].archived_at_ms.is_some());

        // Per-topic unread counts aggregate onto the Bot and clear individually.
        state.record_topic_unread(&bot_id, &main_sid);
        state.record_topic_unread(&bot_id, &topic_a);
        state.record_topic_unread(&bot_id, &topic_a);
        assert_eq!(state.unread_session_counts.get(&main_sid), Some(&1));
        assert_eq!(state.unread_session_counts.get(&topic_a), Some(&2));
        assert_eq!(state.unread_bot_counts.get(&bot_id), Some(&3));

        state.mark_topic_session_read(&bot_id, &topic_a);
        assert_eq!(state.unread_session_counts.get(&topic_a), None);
        assert_eq!(state.unread_session_counts.get(&main_sid), Some(&1));
        assert_eq!(state.unread_bot_counts.get(&bot_id), Some(&1));

        // `/btw` responses are isolated per topic session_id.
        state.selected_btw_by_session.insert(
            topic_a.clone(),
            vibex_core::BotBtwResponse {
                bot_id: bot_id.clone(),
                session_id: topic_a.clone(),
                question: "What broke?".to_string(),
                answer: "Line 42".to_string(),
                context_message_count: 1,
                created_at_ms: 999,
            },
        );
        assert!(state.selected_btw_by_session.contains_key(&topic_a));
        assert!(!state.selected_btw_by_session.contains_key(&main_sid));
    }

    fn make_queue_item(id: u64, text: &str) -> BotComposerQueueItem {
        BotComposerQueueItem {
            id,
            text: text.to_string(),
            attachments: Vec::new(),
            created_at_ms: id as i64 * 100,
        }
    }

    #[test]
    fn bot_composer_queue_native_steer_keeps_item_until_injected_and_preserves_remaining_pause() {
        let mut state = super::super::bot_wiring::BotShellState::default();
        let bot_id = BotId::new();
        let sid = VibexSessionId::new();
        let scope = BotSpaceSnapshot::bot_session_scope_key(&bot_id, &sid);

        state.composer_queue.insert(
            scope.clone(),
            vec![make_queue_item(1, "first"), make_queue_item(2, "second")],
        );
        state.composer_queue_paused.insert(scope.clone());

        assert!(state.begin_native_queue_steer(&scope, 2));
        // Duplicate click while steer is in flight must be ignored.
        assert!(!state.begin_native_queue_steer(&scope, 1));
        assert!(state.is_queue_steer_active(&scope));
        assert_eq!(
            state.composer_queue_steering_snapshot().get(&scope),
            Some(&2)
        );
        // Item stays in the queue until the backend confirms `Injected`.
        assert_eq!(state.composer_queue.get(&scope).map(Vec::len), Some(2));
        // Auto-drain must not race ahead while native steer is in flight.
        assert!(state.next_drainable_queued_message(&scope, false).is_none());

        let injected = state.finish_native_queue_steer_injected(&scope, 2);
        assert_eq!(injected.as_ref().map(|item| item.id), Some(2));
        assert!(!state.is_queue_steer_active(&scope));
        assert!(state.composer_queue_steering_snapshot().is_empty());
        // Remaining item and pause flag are preserved.
        let remaining = state.composer_queue.get(&scope).expect("remaining queue");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, 1);
        assert!(state.composer_queue_paused.contains(&scope));

        // Consuming the final entry cleans up both the queue and pause flag.
        let last = state.take_queued_message_preserving_pause(&scope, 1);
        assert_eq!(last.as_ref().map(|item| item.id), Some(1));
        assert!(!state.composer_queue.contains_key(&scope));
        assert!(!state.composer_queue_paused.contains(&scope));
    }

    #[test]
    fn bot_composer_queue_interrupt_fallback_waits_for_settle_and_prioritizes_armed_item() {
        let mut state = super::super::bot_wiring::BotShellState::default();
        let bot_id = BotId::new();
        let sid = VibexSessionId::new();
        let scope = BotSpaceSnapshot::bot_session_scope_key(&bot_id, &sid);

        state.composer_queue.insert(
            scope.clone(),
            vec![
                make_queue_item(1, "head"),
                make_queue_item(2, "urgent"),
                make_queue_item(3, "tail"),
            ],
        );
        state.composer_queue_paused.insert(scope.clone());

        assert!(state.arm_queue_steer_after_interrupt(&scope, 2, true));
        // While interrupt RPC is in flight, nothing can drain and all items remain queued.
        assert_eq!(state.composer_queue.get(&scope).map(Vec::len), Some(3));
        assert!(state.next_drainable_queued_message(&scope, false).is_none());

        // Interrupt returned while turn is still winding down (`is_still_busy = true`).
        assert!(state.complete_queue_steer_interrupt(&scope, true).is_none());
        assert!(state.is_queue_steer_active(&scope));
        assert_eq!(
            state.composer_queue_steering_snapshot().get(&scope),
            Some(&2)
        );
        assert!(state.next_drainable_queued_message(&scope, true).is_none());

        // Once settled (`is_busy = false`), the armed item drains ahead of the queue head
        // even though the queue is paused, while keeping remaining entries paused.
        let drained = state.next_drainable_queued_message(&scope, false);
        assert_eq!(drained.as_ref().map(|item| item.id), Some(2));
        assert!(!state.is_queue_steer_active(&scope));
        let remaining_ids: Vec<u64> = state
            .composer_queue
            .get(&scope)
            .expect("remaining items")
            .iter()
            .map(|item| item.id)
            .collect();
        assert_eq!(remaining_ids, vec![1, 3]);
        assert!(state.composer_queue_paused.contains(&scope));

        // Remaining paused items must stay paused until user resumes or explicitly sends.
        assert!(state.next_drainable_queued_message(&scope, false).is_none());
    }

    #[test]
    fn bot_composer_queue_interrupt_failure_preserves_messages_and_sets_error() {
        let mut state = super::super::bot_wiring::BotShellState::default();
        let bot_id = BotId::new();
        let sid = VibexSessionId::new();
        let scope = BotSpaceSnapshot::bot_session_scope_key(&bot_id, &sid);

        state.composer_queue.insert(
            scope.clone(),
            vec![
                make_queue_item(1, "keep me"),
                make_queue_item(2, "retry me"),
            ],
        );
        state.composer_queue_paused.insert(scope.clone());

        assert!(state.arm_queue_steer_after_interrupt(&scope, 2, true));
        state.fail_queue_steer_interrupt(&scope, "interrupt rpc failed".to_string());

        assert!(!state.is_queue_steer_active(&scope));
        assert!(state.composer_queue_steering_snapshot().is_empty());
        assert_eq!(state.action_error.as_deref(), Some("interrupt rpc failed"));
        let remaining_ids: Vec<u64> = state
            .composer_queue
            .get(&scope)
            .expect("queued items preserved")
            .iter()
            .map(|item| item.id)
            .collect();
        assert_eq!(remaining_ids, vec![1, 2]);
        assert!(state.composer_queue_paused.contains(&scope));
    }

    #[test]
    fn bot_composer_queue_room_steer_immediate_settle_and_cancellation() {
        let mut state = super::super::bot_wiring::BotShellState::default();
        let room_scope = BotSpaceSnapshot::room_scope_key("room-alpha");
        let other_room_scope = BotSpaceSnapshot::room_scope_key("room-beta");

        state.composer_queue.insert(
            room_scope.clone(),
            vec![
                make_queue_item(10, "queued one"),
                make_queue_item(11, "steer now"),
            ],
        );
        state.composer_queue_paused.insert(room_scope.clone());
        state.composer_queue.insert(
            other_room_scope.clone(),
            vec![make_queue_item(20, "other room item")],
        );

        assert!(state.arm_queue_steer_after_interrupt(&room_scope, 11, true));
        assert!(state.arm_queue_steer_after_interrupt(&other_room_scope, 20, true));

        // Room alpha settles immediately once its linked sessions interrupt completes.
        let dispatched = state.complete_queue_steer_interrupt(&room_scope, false);
        assert_eq!(dispatched.as_ref().map(|item| item.id), Some(11));
        assert!(!state.is_queue_steer_active(&room_scope));
        assert_eq!(
            state
                .composer_queue
                .get(&room_scope)
                .map(|items| items.iter().map(|i| i.id).collect::<Vec<_>>()),
            Some(vec![10])
        );
        assert!(state.composer_queue_paused.contains(&room_scope));

        // Unrelated room beta remains armed until explicitly cleared or removed.
        assert!(state.is_queue_steer_active(&other_room_scope));
        state.clear_queue_steer_for_scope(&other_room_scope);
        assert!(!state.is_queue_steer_active(&other_room_scope));
        assert!(state.remove_queued_message(&other_room_scope, 20));
        assert!(!state.composer_queue.contains_key(&other_room_scope));
    }

    fn make_test_agent_session(id: VibexSessionId, state: AgentSessionState) -> AgentSession {
        AgentSession {
            id,
            title: "Room Bot".to_string(),
            project_id: vibex_core::ProjectId::new(),
            workspace_id: vibex_core::WorkspaceId::new(),
            workspace_root: "/tmp/bot".to_string(),
            workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
            agent_id: vibex_core::AgentId::parse("claude-code").expect("agent id"),
            state,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 100,
            updated_at_ms: 200,
            last_message_at_ms: 200,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: vibex_core::SessionToolSettings::default(),
            transport: vibex_core::SessionTransport::default(),
            terminal: None,
        }
    }

    #[test]
    fn prompt_required_refreshes_stale_busy_state_before_deciding_interrupt() {
        // Backend refreshed as Idle while local state was stale-busy -> dispatch directly
        // without issuing a redundant interrupt RPC.
        assert_eq!(
            decide_prompt_required_next_action(Some(AgentSessionState::Idle), false, true),
            PromptRequiredNextAction::DispatchNow
        );
        assert_eq!(
            decide_prompt_required_next_action(Some(AgentSessionState::Error), false, true),
            PromptRequiredNextAction::DispatchNow
        );

        // Backend refreshed as Idle while an in-flight desktop send task is still unwinding
        // -> arm pending steer without sending an interrupt RPC.
        assert_eq!(
            decide_prompt_required_next_action(Some(AgentSessionState::Idle), true, true),
            PromptRequiredNextAction::WaitForSettleWithoutInterrupt
        );

        // Backend refreshed as Running / Initializing -> must interrupt before dispatching.
        assert_eq!(
            decide_prompt_required_next_action(Some(AgentSessionState::Running), false, false),
            PromptRequiredNextAction::InterruptAndDispatch
        );
        assert_eq!(
            decide_prompt_required_next_action(Some(AgentSessionState::Initializing), false, false),
            PromptRequiredNextAction::InterruptAndDispatch
        );

        // Refresh RPC failed (`None`) -> fall back to local busy heuristic.
        assert_eq!(
            decide_prompt_required_next_action(None, false, true),
            PromptRequiredNextAction::InterruptAndDispatch
        );
        assert_eq!(
            decide_prompt_required_next_action(None, false, false),
            PromptRequiredNextAction::DispatchNow
        );
    }

    #[test]
    fn select_room_interrupt_targets_prefers_active_and_probed_sessions_over_idle_bots() {
        let bot_running = BotId::new();
        let bot_idle = BotId::new();
        let bot_unknown = BotId::new();
        let sid_running = VibexSessionId::new();
        let sid_idle = VibexSessionId::new();
        let sid_unknown = VibexSessionId::new();

        // Multi-Bot room with one running and one idle bot interrupts only the active bot.
        let targets = select_room_interrupt_targets(
            &[
                (
                    bot_running.clone(),
                    sid_running.clone(),
                    Some(AgentSessionState::Running),
                ),
                (
                    bot_idle.clone(),
                    sid_idle.clone(),
                    Some(AgentSessionState::Idle),
                ),
            ],
            &HashSet::new(),
        );
        assert_eq!(targets, vec![(sid_running.clone(), true)]);

        // Active + unknown + idle: active is interrupted directly, unknown is kept for
        // open_session probing (`known_active = false`), and known-idle is skipped.
        let targets_with_unknown = select_room_interrupt_targets(
            &[
                (
                    bot_idle.clone(),
                    sid_idle.clone(),
                    Some(AgentSessionState::Idle),
                ),
                (bot_unknown.clone(), sid_unknown.clone(), None),
                (
                    bot_running.clone(),
                    sid_running.clone(),
                    Some(AgentSessionState::Running),
                ),
            ],
            &HashSet::new(),
        );
        assert_eq!(
            targets_with_unknown,
            vec![(sid_running.clone(), true), (sid_unknown.clone(), false)]
        );

        // Streaming bot is treated as active even if its cached session state is Idle.
        let mut streaming = HashSet::new();
        streaming.insert(bot_idle.clone());
        let streaming_targets = select_room_interrupt_targets(
            &[
                (
                    bot_idle.clone(),
                    sid_idle.clone(),
                    Some(AgentSessionState::Idle),
                ),
                (
                    bot_running.clone(),
                    sid_running.clone(),
                    Some(AgentSessionState::Idle),
                ),
            ],
            &streaming,
        );
        assert_eq!(streaming_targets, vec![(sid_idle.clone(), true)]);

        // When all bots are cached Idle and none are streaming, fall back to probing all.
        let all_idle_targets = select_room_interrupt_targets(
            &[
                (
                    bot_idle.clone(),
                    sid_idle.clone(),
                    Some(AgentSessionState::Idle),
                ),
                (
                    bot_running.clone(),
                    sid_running.clone(),
                    Some(AgentSessionState::Idle),
                ),
            ],
            &HashSet::new(),
        );
        assert_eq!(
            all_idle_targets,
            vec![(sid_idle, false), (sid_running, false)]
        );
    }

    #[test]
    fn reconcile_room_interrupt_outcome_preserves_partial_updates_and_handles_full_settle() {
        let mut state = super::super::bot_wiring::BotShellState::default();
        let room_id = "room-multi";
        let room_scope = BotSpaceSnapshot::room_scope_key(room_id);
        let room_ref = format!("bot_room:{room_id}");

        let bot_a = BotId::new();
        let bot_b = BotId::new();
        let sid_a = VibexSessionId::new();
        let sid_b = VibexSessionId::new();

        state.linked_sessions = vec![
            vibex_core::BotSessionLink {
                bot_id: bot_a.clone(),
                session_id: sid_a.clone(),
                kind: vibex_core::BotSessionKind::Thread,
                external_ref: Some(room_ref.clone()),
                is_home: false,
                created_at_ms: 100,
            },
            vibex_core::BotSessionLink {
                bot_id: bot_b.clone(),
                session_id: sid_b.clone(),
                kind: vibex_core::BotSessionKind::Thread,
                external_ref: Some(room_ref),
                is_home: false,
                created_at_ms: 100,
            },
        ];
        state.room_streaming_replies.insert(
            (room_id.to_string(), bot_a.clone()),
            ("msg-a".to_string(), "bot A streaming".to_string()),
        );
        state.room_streaming_replies.insert(
            (room_id.to_string(), bot_b.clone()),
            ("msg-b".to_string(), "bot B streaming".to_string()),
        );
        state.composer_queue.insert(
            room_scope.clone(),
            vec![make_queue_item(1, "queued"), make_queue_item(2, "urgent")],
        );
        state.composer_queue_paused.insert(room_scope.clone());

        assert!(state.arm_queue_steer_after_interrupt(&room_scope, 2, true));

        // Partial interrupt failure: Bot A settled to Idle while Bot B's interrupt RPC errored.
        let partial_outcome = RoomInterruptOutcome {
            updated_sessions: vec![make_test_agent_session(
                sid_a.clone(),
                AgentSessionState::Idle,
            )],
            first_error: Some("bot B interrupt failed".to_string()),
        };
        let dispatched = reconcile_room_interrupt_outcome(
            &mut state,
            &room_scope,
            room_id,
            &partial_outcome,
            true,
        );
        assert!(dispatched.is_none());
        // Settled Bot A's streaming reply is cleared, while Bot B's remains.
        assert!(
            !state
                .room_streaming_replies
                .contains_key(&(room_id.to_string(), bot_a.clone()))
        );
        assert!(
            state
                .room_streaming_replies
                .contains_key(&(room_id.to_string(), bot_b.clone()))
        );
        // Steering markers cleared, error recorded, queued items & pause preserved.
        assert!(!state.is_queue_steer_active(&room_scope));
        assert_eq!(
            state.action_error.as_deref(),
            Some("bot B interrupt failed")
        );
        let remaining_ids: Vec<u64> = state
            .composer_queue
            .get(&room_scope)
            .expect("queued items preserved")
            .iter()
            .map(|item| item.id)
            .collect();
        assert_eq!(remaining_ids, vec![1, 2]);
        assert!(state.composer_queue_paused.contains(&room_scope));

        // Retrying once Bot B interrupts cleanly settles the room and dispatches item 2.
        state.action_error = None;
        assert!(state.arm_queue_steer_after_interrupt(&room_scope, 2, true));
        let success_outcome = RoomInterruptOutcome {
            updated_sessions: vec![make_test_agent_session(sid_b, AgentSessionState::Idle)],
            first_error: None,
        };
        let dispatched = reconcile_room_interrupt_outcome(
            &mut state,
            &room_scope,
            room_id,
            &success_outcome,
            false,
        );
        assert_eq!(dispatched.as_ref().map(|item| item.id), Some(2));
        assert!(state.room_streaming_replies.is_empty());
        assert!(!state.is_queue_steer_active(&room_scope));
        assert_eq!(
            state
                .composer_queue
                .get(&room_scope)
                .map(|items| items.iter().map(|i| i.id).collect::<Vec<_>>()),
            Some(vec![1])
        );
        assert!(state.composer_queue_paused.contains(&room_scope));
    }

    #[test]
    fn latest_visible_bot_timeline_preview_skips_system_and_quiet_messages() {
        let sid = VibexSessionId::parse("session_preview_filter").expect("session id");
        let make_user =
            |seq: i64, ts: i64, text: &str, provenance: vibex_core::MessageProvenance| {
                vibex_core::TimelineItem {
                    id: vibex_core::TimelineItemId::parse(format!("timeline_u_{seq}")).unwrap(),
                    session_id: sid.clone(),
                    sequence: seq,
                    timestamp_ms: ts,
                    source: vibex_core::TimelineSource::User,
                    kind: vibex_core::TimelineItemKind::UserMessage,
                    payload: TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                        text: text.to_string(),
                        attachments: Vec::new(),
                        delivery: vibex_core::UserMessageDelivery::Prompt,
                        provenance,
                        mentions: Vec::new(),
                    }),
                    correlation_id: None,
                    provider_correlation_id: None,
                    redaction_state: vibex_core::TimelineRedactionState::None,
                    execution_attribution: None,
                    payload_depth: vibex_core::TimelinePayloadDepth::Detail,
                }
            };
        let make_agent = |seq: i64, ts: i64, text: &str, is_final: bool| vibex_core::TimelineItem {
            id: vibex_core::TimelineItemId::parse(format!("timeline_a_{seq}")).unwrap(),
            session_id: sid.clone(),
            sequence: seq,
            timestamp_ms: ts,
            source: vibex_core::TimelineSource::Agent,
            kind: vibex_core::TimelineItemKind::AgentMessage,
            payload: TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                text: text.to_string(),
                is_final,
            }),
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: vibex_core::TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
        };

        let items = vec![
            make_user(
                1,
                1000,
                "[From Vibex · routine · authority=owner_routine]\n你刚刚被主人领养",
                vibex_core::MessageProvenance::SystemContinuation {
                    policy_id: vibex_core::BOT_FIRST_LOOK_GREETING_POLICY_ID.to_string(),
                    trigger_event_id: "evt-1".to_string(),
                },
            ),
            make_agent(2, 2000, "你好！[[NEXT]]很高兴认识你", true),
            make_user(
                3,
                3000,
                "[From GitHub:vibex-ai/vibex (stillmoon) · github_steward_event · authority=info_only]\n[Repo Steward Event]",
                vibex_core::MessageProvenance::SystemContinuation {
                    policy_id: "bot:github_steward_event".to_string(),
                    trigger_event_id: "evt-2".to_string(),
                },
            ),
            make_agent(4, 4000, "[[QUIET]]", true),
            make_user(
                5,
                5000,
                "[From Routine: Morning Digest · routine · authority=owner_routine]\nRun check",
                vibex_core::MessageProvenance::LegacyUnknown,
            ),
            make_agent(6, 6000, "Partial streaming draft", false),
        ];

        assert_eq!(
            latest_visible_bot_timeline_preview(&items),
            Some(("你好！ 很高兴认识你".to_string(), 2000))
        );

        let only_system = vec![items[2].clone(), items[3].clone()];
        assert_eq!(latest_visible_bot_timeline_preview(&only_system), None);
    }

    #[test]
    fn resolve_bot_left_sidebar_visible_requires_docked_and_visible() {
        assert!(resolve_bot_left_sidebar_visible(true, true));
        assert!(!resolve_bot_left_sidebar_visible(true, false));
        assert!(!resolve_bot_left_sidebar_visible(false, true));
        assert!(!resolve_bot_left_sidebar_visible(false, false));

        let expanded = BotSpaceSnapshot {
            left_sidebar_visible: true,
            ..Default::default()
        };
        let collapsed = BotSpaceSnapshot {
            left_sidebar_visible: false,
            ..Default::default()
        };
        assert_ne!(
            expanded, collapsed,
            "toggling left_sidebar_visible must invalidate last_snapshot comparison"
        );
    }

    #[test]
    fn format_room_message_with_attachments_round_trips_inline_image_offsets() {
        let att = MessageAttachment {
            label: "粘贴的图片 #1.png".to_string(),
            mime_type: Some("image/png".to_string()),
            uri: Some("file:///tmp/my folder/shot #1.png".to_string()),
            inline_text_offset: Some("请看".encode_utf16().count() as u32),
        };
        let encoded =
            format_room_message_with_attachments("请看 这张截图", std::slice::from_ref(&att));
        let (decoded_text, extracted) =
            vibex_bot_ui::inline_token::extract_room_user_message_attachments(&encoded);
        assert_eq!(decoded_text, "请看 这张截图");
        assert_eq!(extracted.len(), 1);
        assert_eq!(extracted[0].label, "粘贴的图片 #1.png");
        assert_eq!(
            extracted[0].uri.as_deref(),
            Some("file:///tmp/my folder/shot #1.png")
        );
        assert_eq!(extracted[0].inline_text_offset, att.inline_text_offset);
        assert!(vibex_ui::inline_token::attachment_is_image(&extracted[0]));
        let segments =
            vibex_bot_ui::inline_token::user_message_inline_segments(&decoded_text, &extracted);
        assert_eq!(segments.len(), 3);
        assert_eq!(
            segments[0],
            vibex_bot_ui::inline_token::UserMessageInlineSegment::Text("请看".to_string())
        );
        assert!(matches!(
            segments[1],
            vibex_bot_ui::inline_token::UserMessageInlineSegment::Attachment(_)
        ));
        assert_eq!(
            segments[2],
            vibex_bot_ui::inline_token::UserMessageInlineSegment::Text("这张截图".to_string())
        );
    }

    #[test]
    fn bot_queued_message_preserves_inline_image_attachment_metadata_and_offsets() {
        let mut attachments = vec![MessageAttachment {
            label: "screen.png".to_string(),
            mime_type: Some("image/png".to_string()),
            uri: Some("file:///tmp/screen.png".to_string()),
            inline_text_offset: Some("   看图 ".encode_utf16().count() as u32),
        }];
        let trimmed = vibex_bot_ui::inline_token::trim_message_preserving_inline_offsets(
            "   看图 反馈   ",
            &mut attachments,
        );
        assert_eq!(trimmed, "看图 反馈");
        assert_eq!(
            attachments[0].inline_text_offset,
            Some("看图 ".encode_utf16().count() as u32)
        );

        let scope = "bot:test-bot".to_string();
        let mut state = crate::app::bot_wiring::BotShellState::default();
        state.composer_queue.insert(
            scope.clone(),
            vec![BotComposerQueueItem {
                id: 1,
                text: trimmed,
                attachments: attachments.clone(),
                created_at_ms: 1,
            }],
        );
        let drained = state
            .next_drainable_queued_message(&scope, false)
            .expect("queued image message should drain when idle");
        assert_eq!(drained.text, "看图 反馈");
        assert_eq!(drained.attachments, attachments);
    }

    #[test]
    fn bot_preview_attachment_command_and_image_conversion_preserve_local_path() {
        let attachment = MessageAttachment {
            label: "diagram.png".to_string(),
            mime_type: Some("image/png".to_string()),
            uri: Some("file:///Users/demo/my%20shots/diagram.png".to_string()),
            inline_text_offset: Some(4),
        };
        let command = BotSpaceCommand::PreviewAttachment(attachment.clone());
        match command {
            BotSpaceCommand::PreviewAttachment(received) => {
                assert_eq!(received, attachment);
                assert!(vibex_ui::inline_token::attachment_is_image(&received));
                let composer_att = super::super::composer_attachment_from_message(
                    &received,
                    "bot-preview".to_string(),
                );
                assert!(composer_att.is_image());
                assert_eq!(
                    composer_att.path.as_deref(),
                    Some("/Users/demo/my shots/diagram.png")
                );
                assert_eq!(
                    attachment_preview_image_format(
                        Path::new(composer_att.path.as_deref().unwrap()),
                        composer_att.mime_type.as_deref(),
                    ),
                    Some(gpui::ImageFormat::Png)
                );
            }
            _ => panic!("expected BotSpaceCommand::PreviewAttachment"),
        }

        let posix_hash = MessageAttachment {
            label: "shot #1.png".to_string(),
            mime_type: Some("image/png".to_string()),
            uri: Some("file:///home/u/my%20shot%20%231.png".to_string()),
            inline_text_offset: None,
        };
        assert_eq!(
            super::super::composer_attachment_from_message(&posix_hash, "posix-hash".to_string())
                .path
                .as_deref(),
            Some("/home/u/my shot #1.png")
        );

        let posix_localhost = MessageAttachment {
            label: "diagram.png".to_string(),
            mime_type: Some("image/png".to_string()),
            uri: Some("file://localhost/Users/demo/my%20shots/diagram.png".to_string()),
            inline_text_offset: None,
        };
        assert_eq!(
            super::super::composer_attachment_from_message(
                &posix_localhost,
                "posix-localhost".to_string()
            )
            .path
            .as_deref(),
            Some("/Users/demo/my shots/diagram.png")
        );

        let expected_win_hash = if cfg!(windows) {
            r"C:\Users\demo\my shots\diagram #1.png"
        } else {
            "C:/Users/demo/my shots/diagram #1.png"
        };
        let win_attachment = MessageAttachment {
            label: "diagram #1.png".to_string(),
            mime_type: Some("image/png".to_string()),
            uri: Some("file:///C:/Users/demo/my%20shots/diagram%20%231.png".to_string()),
            inline_text_offset: None,
        };
        let win_composer = super::super::composer_attachment_from_message(
            &win_attachment,
            "win-preview".to_string(),
        );
        assert!(win_composer.is_image());
        assert_eq!(win_composer.path.as_deref(), Some(expected_win_hash));
        assert_eq!(
            attachment_preview_image_format(
                Path::new(win_composer.path.as_deref().unwrap()),
                win_composer.mime_type.as_deref(),
            ),
            Some(gpui::ImageFormat::Png)
        );

        let expected_win_localhost = if cfg!(windows) {
            r"C:\Users\demo\my shots\diagram.png"
        } else {
            "C:/Users/demo/my shots/diagram.png"
        };
        let win_localhost = MessageAttachment {
            label: "diagram.png".to_string(),
            mime_type: Some("image/png".to_string()),
            uri: Some("file://localhost/C:/Users/demo/my%20shots/diagram.png".to_string()),
            inline_text_offset: None,
        };
        assert_eq!(
            super::super::composer_attachment_from_message(
                &win_localhost,
                "win-localhost".to_string()
            )
            .path
            .as_deref(),
            Some(expected_win_localhost)
        );
    }

    #[test]
    fn sync_bot_topic_projection_from_session_updates_title_state_and_timestamp() {
        let session_id = VibexSessionId::new();
        let mut topic = vibex_core::BotHomeSessionSummary {
            bot_id: BotId::new(),
            session_id: session_id.clone(),
            title: "Nova Topic".to_string(),
            is_home: false,
            state: AgentSessionState::Idle,
            unread_count: 0,
            pending_attention_count: 0,
            message_count: 0,
            preview: None,
            created_at_ms: 100,
            updated_at_ms: 100,
            archived_at_ms: None,
            pending_context_reset_at_ms: None,
        };
        let session = AgentSession {
            id: session_id,
            project_id: vibex_core::ProjectId::new(),
            workspace_id: vibex_core::WorkspaceId::new(),
            workspace_root: "/tmp/bot-home".to_string(),
            workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
            agent_id: vibex_core::AgentId::parse("claude").unwrap(),
            title: "Fix retry backoff".to_string(),
            state: AgentSessionState::Running,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: vibex_core::SessionToolSettings::default(),
            created_at_ms: 100,
            updated_at_ms: 200,
            last_message_at_ms: 240,
            archived_at_ms: None,
            deleted_at_ms: None,
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };

        sync_bot_topic_projection_from_session(&mut topic, &session);
        assert_eq!(topic.title, "Fix retry backoff");
        assert_eq!(topic.state, AgentSessionState::Running);
        assert_eq!(topic.updated_at_ms, 240);

        // A stale registered_session snapshot must not clobber a fresher topic title.
        let mut stale_session = session;
        stale_session.title = "Old Stale Title".to_string();
        stale_session.updated_at_ms = 180;
        stale_session.last_message_at_ms = 180;
        sync_bot_topic_projection_from_session(&mut topic, &stale_session);
        assert_eq!(topic.title, "Fix retry backoff");
        assert_eq!(topic.updated_at_ms, 240);
    }

    #[test]
    fn direct_timeline_loading_distinguishes_in_flight_switch_from_empty_session() {
        let sid_a = VibexSessionId::new();
        let sid_b = VibexSessionId::new();

        // Brand-new Bot with no session yet is genuinely empty, not loading.
        assert!(!super::is_direct_timeline_loading(
            None, None, None, false, false, false, false, true
        ));
        // Non-empty timeline is never loading.
        assert!(!super::is_direct_timeline_loading(
            Some(&sid_a),
            Some(&sid_a),
            Some(&sid_a),
            true,
            true,
            true,
            true,
            false
        ));
        // Active session currently fetching its initial history IS loading.
        assert!(super::is_direct_timeline_loading(
            Some(&sid_a),
            Some(&sid_a),
            Some(&sid_a),
            false,
            true,
            false,
            false,
            true
        ));
        // Active view whose initial timeline RPC is still in flight IS loading.
        assert!(super::is_direct_timeline_loading(
            Some(&sid_a),
            Some(&sid_a),
            Some(&sid_a),
            false,
            false,
            true,
            false,
            true
        ));
        // Active session that finished fetching 0 items is genuinely empty.
        assert!(!super::is_direct_timeline_loading(
            Some(&sid_a),
            Some(&sid_a),
            Some(&sid_a),
            false,
            false,
            false,
            false,
            true
        ));
        // Switching to an uncached (or unloaded placeholder) session whose
        // select_session is in flight IS loading.
        assert!(super::is_direct_timeline_loading(
            Some(&sid_b),
            Some(&sid_a),
            Some(&sid_b),
            false,
            false,
            false,
            false,
            true
        ));
        // Switching to a loaded cached session with 0 items is genuinely empty.
        assert!(!super::is_direct_timeline_loading(
            Some(&sid_b),
            Some(&sid_a),
            Some(&sid_b),
            true,
            false,
            false,
            false,
            true
        ));
        // During a remote/runtime switch before the incoming Bot snapshot
        // lands, an empty timeline MUST remain in loading state so the empty
        // hero does not flash and hide the floating capsule.
        assert!(super::is_direct_timeline_loading(
            Some(&sid_a),
            None,
            None,
            false,
            false,
            false,
            true,
            true
        ));
        assert!(super::is_direct_timeline_loading(
            None, None, None, false, false, false, true, true
        ));
    }

    #[test]
    fn write_bot_doc_file_enforces_0600_overwrites_atomically_and_cleans_up_on_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let doc_path = dir.path().join("meta").join("SOUL.md");

        let count = super::write_bot_doc_file(&doc_path, "# Soul\r\nLine 1\r\n")
            .expect("initial bot doc write");
        assert_eq!(count, 0);
        assert_eq!(
            std::fs::read_to_string(&doc_path).expect("read doc"),
            "# Soul\nLine 1\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&doc_path)
                .expect("doc metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
            std::fs::set_permissions(&doc_path, std::fs::Permissions::from_mode(0o644))
                .expect("chmod 0644");
        }

        super::write_bot_doc_file(&doc_path, "# Updated Soul\n").expect("atomic doc overwrite");
        assert_eq!(
            std::fs::read_to_string(&doc_path).expect("read updated doc"),
            "# Updated Soul\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&doc_path)
                .expect("updated doc metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let parent = doc_path.parent().expect("doc parent");
        let entries: Vec<String> = std::fs::read_dir(parent)
            .expect("read doc dir")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["SOUL.md".to_string()]);

        // Replace target with a non-empty directory so rename fails and verify temp cleanup.
        std::fs::remove_file(&doc_path).expect("remove doc file");
        std::fs::create_dir_all(&doc_path).expect("create blocking dir");
        std::fs::write(doc_path.join("blocker"), b"busy").expect("write blocker");

        assert!(
            super::write_bot_doc_file(&doc_path, "# Blocked\n").is_err(),
            "rename onto non-empty directory must fail"
        );
        let remaining: Vec<String> = std::fs::read_dir(parent)
            .expect("read doc dir after failure")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            remaining,
            vec!["SOUL.md".to_string()],
            "failed bot doc write must clean up its sibling temp file"
        );
    }

    #[test]
    fn bot_workspace_preview_reader_streams_bounded_prefix_and_rejects_symlinks_and_non_files() {
        let dir = tempfile::tempdir().expect("tempdir");

        // Regular file within MAX_PREVIEW_BYTES returns full content with truncated = false.
        let small = dir.path().join("small.txt");
        std::fs::write(&small, "hello bot preview").expect("write small");
        let (content, truncated) =
            super::read_nsh_workspace_file_preview(&small, MAX_PREVIEW_BYTES)
                .expect("small preview")
                .expect("regular file");
        assert_eq!(content, "hello bot preview");
        assert!(!truncated);

        // Huge sparse file (1 GiB) streams only MAX_PREVIEW_BYTES + 1 bytes and marks truncated = true.
        let huge = dir.path().join("huge.log");
        {
            use std::io::Write as _;
            let mut file = std::fs::File::create(&huge).expect("create huge");
            file.write_all(b"HEADER:").expect("write prefix");
            file.set_len(1024 * 1024 * 1024)
                .expect("set 1 GiB sparse len");
        }
        let (huge_preview, huge_truncated) =
            super::read_nsh_workspace_file_preview(&huge, MAX_PREVIEW_BYTES)
                .expect("huge preview")
                .expect("regular file");
        assert!(huge_truncated);
        assert_eq!(huge_preview.len(), MAX_PREVIEW_BYTES);
        assert!(huge_preview.starts_with("HEADER:"));

        // Multi-byte UTF-8 boundary truncation drops partial trailing bytes cleanly.
        let utf8_path = dir.path().join("cjk.txt");
        let repeated = "中".repeat(10); // 30 bytes (3 bytes per char)
        std::fs::write(&utf8_path, &repeated).expect("write cjk");
        let (utf8_preview, utf8_truncated) = super::read_nsh_workspace_file_preview(&utf8_path, 10)
            .expect("utf8 preview")
            .expect("regular file");
        assert!(utf8_truncated);
        assert_eq!(utf8_preview, "中中中");

        // Directory silently returns Ok(None).
        let subdir = dir.path().join("subdir");
        std::fs::create_dir(&subdir).expect("create subdir");
        assert!(
            super::read_nsh_workspace_file_preview(&subdir, MAX_PREVIEW_BYTES)
                .expect("dir no-op")
                .is_none()
        );

        // Symlink is rejected via O_NOFOLLOW.
        #[cfg(unix)]
        {
            let link = dir.path().join("link.txt");
            std::os::unix::fs::symlink(&small, &link).expect("create symlink");
            assert!(
                super::read_nsh_workspace_file_preview(&link, MAX_PREVIEW_BYTES).is_err(),
                "symlink preview must be rejected"
            );
        }

        // FIFO returns Ok(None) immediately without blocking.
        #[cfg(target_os = "linux")]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt as _;
            let fifo = dir.path().join("preview.fifo");
            let c_path = CString::new(fifo.as_os_str().as_bytes()).expect("cstr fifo");
            assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
            assert!(
                super::read_nsh_workspace_file_preview(&fifo, MAX_PREVIEW_BYTES)
                    .expect("fifo non-blocking no-op")
                    .is_none()
            );
        }
    }

    #[test]
    fn bot_topic_doc_reader_enforces_8mib_cap_utf8_and_nofollow() {
        let dir = tempfile::tempdir().expect("tempdir");

        let valid = dir.path().join("topic.md");
        std::fs::write(&valid, "# Topic\nNotes here.\n").expect("write topic");
        assert_eq!(
            super::read_bot_topic_doc_bounded(&valid).as_deref(),
            Some("# Topic\nNotes here.\n")
        );

        let oversized = dir.path().join("oversized.md");
        let file = std::fs::File::create(&oversized).expect("create oversized");
        file.set_len((super::MAX_BOT_TOPIC_DOC_BYTES as u64) + 1)
            .expect("extend oversized");
        drop(file);
        assert!(super::read_bot_topic_doc_bounded(&oversized).is_none());

        let subdir = dir.path().join("dir.md");
        std::fs::create_dir(&subdir).expect("create dir");
        assert!(super::read_bot_topic_doc_bounded(&subdir).is_none());

        #[cfg(unix)]
        {
            let link = dir.path().join("linked.md");
            std::os::unix::fs::symlink(&valid, &link).expect("symlink topic");
            assert!(
                super::read_bot_topic_doc_bounded(&link).is_none(),
                "symlinked topic doc must be rejected"
            );
        }
    }

    #[test]
    fn bot_nsh_theme_overrides_cache_hits_on_unchanged_inputs_and_invalidates_exactly() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let opaque = gpui::hsla(217.0 / 360.0, 0.88, 0.50, 1.0);
        let translucent = gpui::hsla(217.0 / 360.0, 0.88, 0.50, 0.5);
        assert_eq!(
            super::theme_rgba_to_css_hex(super::hsla_to_theme_rgba(opaque)),
            crate::nsh_host::hsla_to_css_hex(opaque)
        );
        assert_eq!(
            super::theme_rgba_to_css_hex(super::hsla_to_theme_rgba(translucent)),
            crate::nsh_host::hsla_to_css_hex(translucent)
        );

        let mut cache = super::BotNshThemeOverridesCache::default();
        let builds = AtomicUsize::new(0);
        let mut appearance = BotSpaceAppearance {
            interface_font_family: Some("Inter".into()),
            code_font_family: Some("JetBrains Mono".into()),
            ..Default::default()
        };
        let mut colors = [ThemeRgba(0x112233ff); 18];

        let (json1, changed1) = cache.get_or_build(
            true,
            appearance.interface_font_family.as_deref(),
            appearance.code_font_family.as_deref(),
            colors,
            || {
                builds.fetch_add(1, Ordering::SeqCst);
                super::build_bot_nsh_theme_overrides_json_from_colors(&appearance, &colors)
            },
        );
        assert!(changed1);
        assert!(json1.contains("\"font-sans\":\"Inter\""));
        assert_eq!(builds.load(Ordering::SeqCst), 1);

        // Identical inputs hit cache without invoking build_json.
        let (json2, changed2) = cache.get_or_build(
            true,
            appearance.interface_font_family.as_deref(),
            appearance.code_font_family.as_deref(),
            colors,
            || {
                builds.fetch_add(1, Ordering::SeqCst);
                super::build_bot_nsh_theme_overrides_json_from_colors(&appearance, &colors)
            },
        );
        assert!(!changed2);
        assert!(json2.contains("\"font-sans\":\"Inter\""));
        assert_eq!(builds.load(Ordering::SeqCst), 1);

        // Changing interface font family invalidates immediately.
        appearance.interface_font_family = Some("IBM Plex Sans".into());
        let (json3, changed3) = cache.get_or_build(
            true,
            appearance.interface_font_family.as_deref(),
            appearance.code_font_family.as_deref(),
            colors,
            || {
                builds.fetch_add(1, Ordering::SeqCst);
                super::build_bot_nsh_theme_overrides_json_from_colors(&appearance, &colors)
            },
        );
        assert!(changed3);
        assert!(json3.contains("\"font-sans\":\"IBM Plex Sans\""));
        assert_eq!(builds.load(Ordering::SeqCst), 2);

        // Changing a single theme color slot (e.g. ring) invalidates immediately.
        colors[17] = ThemeRgba(0xaabbccff);
        let (json4, changed4) = cache.get_or_build(
            true,
            appearance.interface_font_family.as_deref(),
            appearance.code_font_family.as_deref(),
            colors,
            || {
                builds.fetch_add(1, Ordering::SeqCst);
                super::build_bot_nsh_theme_overrides_json_from_colors(&appearance, &colors)
            },
        );
        assert!(changed4);
        assert!(json4.contains("\"ring\":\"#aabbcc\""));
        assert_eq!(builds.load(Ordering::SeqCst), 3);

        // Changing polarity (is_dark) invalidates cache key.
        let (_json5, _changed5) = cache.get_or_build(
            false,
            appearance.interface_font_family.as_deref(),
            appearance.code_font_family.as_deref(),
            colors,
            || {
                builds.fetch_add(1, Ordering::SeqCst);
                super::build_bot_nsh_theme_overrides_json_from_colors(&appearance, &colors)
            },
        );
        assert_eq!(builds.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn bot_brand_icon_cache_reuses_shared_maps_and_invalidates_on_catalog_runtime_or_profile_change()
     {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let claude = AgentId::parse("claude").unwrap();
        let codex = AgentId::parse("codex").unwrap();
        let catalog_a = Arc::new(vibex_core::SessionRuntimeOptionCatalog {
            revision: 1,
            agents: Vec::new(),
            auth_sources: Vec::new(),
            options: Vec::new(),
        });
        let active_a = SessionRuntimeSelection {
            agent_id: claude.clone(),
            auth_source: vibex_core::RuntimeAuthSource::AgentAccount {
                auth_context_id: vibex_core::AgentAuthContextId::new(),
            },
            model: vibex_core::RuntimeModelSelection::AgentDefault,
            reasoning_effort: None,
            mode_id: None,
            config_values: BTreeMap::new(),
        };
        let default_a = active_a.clone();
        let mut profiles = vec![vibex_core::ProviderProfileSummary {
            id: vibex_core::ProviderProfileId::parse("provider_1").unwrap(),
            agent_id: claude.clone(),
            kind: vibex_core::ProviderKind::Claude,
            display_name: "Alpha Gateway".into(),
            status: vibex_core::ProviderProfileStatus::Enabled,
            account_alias: None,
            default_model: Some("gpt-5".into()),
            configured_models: Vec::new(),
            secret_setup_state: vibex_core::ProviderSecretSetupState::Available,
            updated_at_ms: 1_000,
            launch_revision: 1,
        }];

        let mut cache = super::BotBrandIconCache::default();
        let builds = AtomicUsize::new(0);
        let make_maps = |tag: &str| {
            let mut agent = HashMap::new();
            agent.insert(
                claude.clone(),
                BotBrandIcon {
                    svg_markup: Arc::from(format!("<svg>{tag}</svg>")),
                    uses_current_color: true,
                },
            );
            (agent, HashMap::new(), HashMap::new())
        };

        let (a1, m1, s1) = cache.get_or_build(
            Some(&catalog_a),
            Some(&active_a),
            Some(&default_a),
            &profiles,
            || {
                builds.fetch_add(1, Ordering::SeqCst);
                make_maps("v1")
            },
        );
        assert_eq!(builds.load(Ordering::SeqCst), 1);

        // Exact cache hit returns pointer-identical SharedMaps without rebuilding.
        let (a2, m2, s2) = cache.get_or_build(
            Some(&catalog_a),
            Some(&active_a),
            Some(&default_a),
            &profiles,
            || {
                builds.fetch_add(1, Ordering::SeqCst);
                make_maps("should-not-run")
            },
        );
        assert_eq!(builds.load(Ordering::SeqCst), 1);
        assert!(a1.ptr_eq(&a2));
        assert!(m1.ptr_eq(&m2));
        assert!(s1.ptr_eq(&s2));

        // Replacing catalog Arc invalidates even if revision/content were identical.
        let catalog_b = Arc::new((*catalog_a).clone());
        let (a3, _, _) = cache.get_or_build(
            Some(&catalog_b),
            Some(&active_a),
            Some(&default_a),
            &profiles,
            || {
                builds.fetch_add(1, Ordering::SeqCst);
                make_maps("v2")
            },
        );
        assert_eq!(builds.load(Ordering::SeqCst), 2);
        assert!(!a1.ptr_eq(&a3));

        // Changing active runtime invalidates.
        let mut active_b = active_a.clone();
        active_b.agent_id = codex;
        let _ = cache.get_or_build(
            Some(&catalog_b),
            Some(&active_b),
            Some(&default_a),
            &profiles,
            || {
                builds.fetch_add(1, Ordering::SeqCst);
                make_maps("v3")
            },
        );
        assert_eq!(builds.load(Ordering::SeqCst), 3);

        // Mutating a provider profile display_name/default_model with the same catalog Arc invalidates.
        profiles[0].default_model = Some("claude-sonnet".into());
        let _ = cache.get_or_build(
            Some(&catalog_b),
            Some(&active_b),
            Some(&default_a),
            &profiles,
            || {
                builds.fetch_add(1, Ordering::SeqCst);
                make_maps("v4")
            },
        );
        assert_eq!(builds.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn bot_direct_timeline_cache_reuses_shared_vec_and_invalidates_on_revision_or_in_place_mutation()
     {
        let sid = VibexSessionId::parse("session_cache_test").unwrap();
        let make_msg = |seq: i64, ts: i64, text: &str| vibex_core::TimelineItem {
            id: vibex_core::TimelineItemId::parse(format!("timeline_cache_{seq}")).unwrap(),
            session_id: sid.clone(),
            sequence: seq,
            timestamp_ms: ts,
            source: vibex_core::TimelineSource::Agent,
            kind: vibex_core::TimelineItemKind::AgentMessage,
            payload: TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                text: text.to_string(),
                is_final: true,
            }),
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: vibex_core::TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
        };

        let mut model = vibex_desktop_model::TimelineModel::default();
        model.replace_authoritative(sid.clone(), vec![make_msg(1, 1_000, "Initial reply")]);

        let mut cache = super::BotDirectTimelineCache::default();
        let (items1, has_ui1, preview1) = cache.resolve(Some((&sid, true, &model)));
        assert!(!has_ui1);
        assert_eq!(preview1, Some(&("Initial reply".to_string(), 1_000)));

        // Unchanged timeline returns the exact same SharedVec allocation via Arc::clone.
        let (items2, has_ui2, preview2) = cache.resolve(Some((&sid, true, &model)));
        assert!(items1.ptr_eq(&items2));
        assert!(!has_ui2);
        assert_eq!(preview2, Some(&("Initial reply".to_string(), 1_000)));

        // Appending a live item bumps model.revision and invalidates the cache.
        let live_ui = vibex_core::TimelineItem {
            id: vibex_core::TimelineItemId::parse("timeline_cache_ui_2").unwrap(),
            session_id: sid.clone(),
            sequence: 2,
            timestamp_ms: 2_000,
            source: vibex_core::TimelineSource::Agent,
            kind: vibex_core::TimelineItemKind::UiSurface,
            payload: TimelinePayload::UiSurface(vibex_core::UiSurfacePayload {
                surface_id: vibex_core::UiSurfaceId::parse("uisurf_cache_1").unwrap(),
                revision: 1,
                mode: UiSurfaceMode::Html,
                interaction: vibex_core::UiInteractionMode::Passive,
                status: UiSurfaceStatus::Active,
                title: "Chart".into(),
                subtitle: None,
                origin_label: "test".into(),
                spec: None,
                html_meta: None,
                fallback_markdown: String::new(),
                pinned: false,
            }),
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: vibex_core::TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
        };
        assert!(model.apply_live(vibex_core::TimelineLiveEvent {
            session_id: sid.clone(),
            sequence: 2,
            item: live_ui,
        }));
        let (items3, has_ui3, preview3) = cache.resolve(Some((&sid, true, &model)));
        assert!(!items2.ptr_eq(&items3));
        assert!(has_ui3);
        assert_eq!(items3.len(), 2);
        assert_eq!(preview3, Some(&("Initial reply".to_string(), 1_000)));

        // In-place replacement of item at sequence 1 bumps revision and must NEVER serve stale content.
        assert!(model.apply_live(vibex_core::TimelineLiveEvent {
            session_id: sid.clone(),
            sequence: 1,
            item: make_msg(1, 1_000, "Edited reply"),
        }));
        let (items4, has_ui4, preview4) = cache.resolve(Some((&sid, true, &model)));
        assert!(!items3.ptr_eq(&items4));
        assert!(has_ui4);
        assert_eq!(preview4, Some(&("Edited reply".to_string(), 1_000)));

        // Empty / None resolutions share a single empty SharedVec allocation.
        let (empty1, has_ui_e1, preview_e1_is_none) = {
            let (items, has_ui, preview) = cache.resolve(None);
            (items, has_ui, preview.is_none())
        };
        let (empty2, has_ui_e2, preview_e2_is_none) = {
            let (items, has_ui, preview) = cache.resolve(None);
            (items, has_ui, preview.is_none())
        };
        assert!(empty1.is_empty());
        assert!(empty1.ptr_eq(&empty2));
        assert!(!has_ui_e1 && !has_ui_e2);
        assert!(preview_e1_is_none && preview_e2_is_none);
    }

    #[test]
    fn font_table_generation_bumps_monotonically_for_nsh_host_probe_gating() {
        let before = crate::platform::font_table_generation();
        crate::platform::bump_font_table_generation();
        let after = crate::platform::font_table_generation();
        assert!(after > before);
    }
}
