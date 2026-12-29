//! Selection floating menu, Helper AI translation, and Side Chat features
//! for [`VibexWorkbench`].
//!
//! Kept in a dedicated child module of `app.rs` so all selection-menu
//! lifecycle, Helper AI translation requests, underline/popover overlays, and
//! side-chat session management stay modular and easy to maintain.

use super::*;

use crate::selection_menu::{
    SelectionMenuAction, SelectionMenuSnapshot, first_line_selection_bounds,
    render_selection_floating_menu,
};
use crate::translation::{
    TRANSLATION_POPOVER_LEAVE_GRACE, TranslationEntryState, TranslationOutcome,
    TurnRowTranslationEntry, TurnRowTranslationState, build_selection_translation_request,
    build_turn_message_translation_request, is_obviously_same_language, parse_translation_reply,
    render_selection_underlines_overlay, render_translation_hover_popover,
};

/// Render boundary for a Side Chat tab inside [`CodeWorkbench`].
///
/// Mirrors [`TimelineSurfaceView`] and [`ChildAgentRailView`]: observes the
/// workbench so streaming chunks, timeline arrivals, and composer state changes
/// repaint the side chat without re-rendering unrelated surfaces.
pub(crate) struct SideChatPaneView {
    workbench: WeakEntity<VibexWorkbench>,
    session_id: VibexSessionId,
}

impl SideChatPaneView {
    fn new(
        workbench: &Entity<VibexWorkbench>,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(workbench, |_, _, cx| cx.notify()).detach();
        Self {
            workbench: workbench.downgrade(),
            session_id,
        }
    }
}

impl Render for SideChatPaneView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(workbench) = self.workbench.upgrade() else {
            return Empty.into_any_element();
        };
        let owner = cx.entity_id();
        let session_id = self.session_id.clone();
        let element = motion::with_hover_owner(owner, || {
            workbench.update(cx, |this, cx| {
                if this.selection_menu.is_open() {
                    this.schedule_selection_translation_overlay_sync(window);
                }
                this.render_side_chat_pane(&session_id, window, cx)
            })
        });
        motion::schedule_hover_frames_for(owner, window);
        element
    }
}

/// Dedicated render boundary for the floating selection toolbar and
/// underlined-selection translation hover popover.
///
/// Isolates `TextViewState::read(cx)` anchor tracking, pointer-hover enter/leave
/// transitions, and 60fps enter/exit `on_next_frame` animation ticks away from
/// root [`VibexWorkbench`] so none of them dirty the shell, sidebar, timeline,
/// composer, or right rail.
pub(crate) struct SelectionTranslationOverlayView {
    workbench: WeakEntity<VibexWorkbench>,
    active: Rc<Cell<bool>>,
}

impl SelectionTranslationOverlayView {
    fn new(workbench: &Entity<VibexWorkbench>, active: Rc<Cell<bool>>) -> Self {
        Self {
            workbench: workbench.downgrade(),
            active,
        }
    }
}

impl Render for SelectionTranslationOverlayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.active.get() {
            return Empty.into_any_element();
        }
        let Some(workbench) = self.workbench.upgrade() else {
            self.active.set(false);
            return Empty.into_any_element();
        };
        let overlay_weak = cx.weak_entity();
        let (translation_hover, selection_menu) = workbench.update(cx, |this, cx| {
            let translation =
                this.render_translation_hover_overlay(overlay_weak.clone(), window, cx);
            let selection = this.render_selection_floating_menu_overlay(overlay_weak, window, cx);
            (translation, selection)
        });
        if translation_hover.is_none() && selection_menu.is_none() {
            self.active.set(false);
            return Empty.into_any_element();
        }
        div()
            .size_full()
            .relative()
            .when_some(translation_hover, |this, overlay| this.child(overlay))
            .when_some(selection_menu, |this, overlay| this.child(overlay))
            .into_any_element()
    }
}

impl VibexWorkbench {
    // -----------------------------------------------------------------------
    // Side Chat session tracking & lifecycle
    // -----------------------------------------------------------------------

    /// Returns the attached side-chat session id for `parent_session_id`, if any.
    pub(super) fn side_chat_session_id_for(&self, parent_session_id: &str) -> Option<String> {
        self.ui_state
            .session
            .side_chat_sessions
            .get(parent_session_id)
            .cloned()
            .or_else(|| {
                self.discovered_side_chat_parents
                    .iter()
                    .find_map(|(side_id, (parent_id, _))| {
                        (parent_id == parent_session_id).then(|| side_id.clone())
                    })
            })
    }

    /// Returns the attached side-chat session id for the currently selected main
    /// session, if any.
    pub(super) fn selected_session_side_chat_id(&self) -> Option<String> {
        let selected = self.selected_session_id.as_ref()?;
        self.side_chat_session_id_for(selected.as_str())
    }

    /// Returns the parent main session id when `session_id` is a side chat.
    pub(super) fn side_chat_parent_session_id(
        &self,
        session_id: &VibexSessionId,
    ) -> Option<VibexSessionId> {
        self.ui_state
            .session
            .side_chat_sessions
            .iter()
            .find_map(|(parent_id, side_id)| {
                (side_id == session_id.as_str())
                    .then(|| VibexSessionId::parse(parent_id.clone()).ok())
                    .flatten()
            })
            .or_else(|| {
                self.discovered_side_chat_parents
                    .get(session_id.as_str())
                    .and_then(|(parent_id, _)| VibexSessionId::parse(parent_id.clone()).ok())
            })
    }

    /// Whether `session_id` belongs to a side chat (hidden from the main
    /// project sidebar list).
    pub(super) fn is_side_chat_session_id(&self, session_id: &str) -> bool {
        self.side_chat_sessions_by_id.contains_key(session_id)
            || self.discovered_side_chat_parents.contains_key(session_id)
            || self.remote_side_chat_session_ids.contains(session_id)
            || self
                .ui_state
                .session
                .side_chat_sessions
                .values()
                .any(|side_id| side_id == session_id)
    }

    /// Returns every known side-chat session id tracked by this workbench.
    pub(super) fn known_side_chat_session_ids(&self) -> BTreeSet<String> {
        self.ui_state
            .session
            .side_chat_sessions
            .values()
            .chain(self.side_chat_sessions_by_id.keys())
            .chain(self.discovered_side_chat_parents.keys())
            .chain(self.remote_side_chat_session_ids.iter())
            .cloned()
            .collect()
    }

    /// Ingests side-chat membership and parent links advertised by the active
    /// remote authority without polluting the local shell's persisted
    /// `desktop-ui-state.json`, then evicts any matching rows from the sidebar.
    pub(super) fn ingest_remote_side_chat_metadata(
        &mut self,
        side_chat_session_ids: &BTreeSet<String>,
        side_chat_parents: &BTreeMap<String, String>,
    ) -> bool {
        let next_remote_ids: BTreeSet<String> = side_chat_session_ids
            .iter()
            .chain(side_chat_parents.keys())
            .cloned()
            .collect();
        let mut changed = self.remote_side_chat_session_ids != next_remote_ids;
        self.remote_side_chat_session_ids = next_remote_ids;

        for (side_id, parent_id) in side_chat_parents {
            if side_id == parent_id {
                continue;
            }
            let existing_title = self
                .discovered_side_chat_parents
                .get(side_id)
                .filter(|(existing_parent, _)| existing_parent == parent_id)
                .and_then(|(_, title)| title.clone());
            let next_entry = (parent_id.clone(), existing_title);
            if self.discovered_side_chat_parents.get(side_id) != Some(&next_entry) {
                self.discovered_side_chat_parents
                    .insert(side_id.clone(), next_entry);
                changed = true;
            }
        }

        let evicted = self.evict_side_chat_sessions_from_sidebar();
        changed || evicted
    }

    /// Returns a `side_chat_session_id -> parent_session_id` map across local UI
    /// state and runtime-discovered side chats for sidebar snapshots and compact
    /// clients.
    pub(super) fn known_side_chat_parents(&self) -> BTreeMap<String, String> {
        let mut parents = BTreeMap::new();
        for (side_id, (parent_id, _)) in &self.discovered_side_chat_parents {
            if side_id != parent_id {
                parents.insert(side_id.clone(), parent_id.clone());
            }
        }
        for (parent_id, side_id) in &self.ui_state.session.side_chat_sessions {
            if side_id != parent_id {
                parents.insert(side_id.clone(), parent_id.clone());
            }
        }
        parents
    }

    /// Resolves the parent main session's title for `side_chat_id`, when known.
    pub(super) fn side_chat_parent_title(&self, side_chat_id: &str) -> Option<String> {
        if let Ok(parsed) = VibexSessionId::parse(side_chat_id)
            && let Some(parent_id) = self.side_chat_parent_session_id(&parsed)
            && let Some(parent) = self.registered_session(parent_id.as_str())
        {
            let title = parent.title.trim();
            if !title.is_empty() {
                return Some(title.to_string());
            }
        }
        self.discovered_side_chat_parents
            .get(side_chat_id)
            .and_then(|(_, title)| title.clone())
            .filter(|title| !title.trim().is_empty())
    }

    /// Builds a `side_chat_session_id -> Option<parent_title>` lookup map for
    /// inline mention rendering so both newly inserted and historical side-chat
    /// chips display their parent main chat title clearly.
    pub(super) fn side_chat_parent_titles_map(&self) -> Arc<BTreeMap<String, Option<String>>> {
        let mut titles = BTreeMap::new();
        for side_id in self.known_side_chat_session_ids() {
            let parent_title = self.side_chat_parent_title(&side_id);
            titles.insert(side_id, parent_title);
        }
        Arc::new(titles)
    }

    /// Records side-chat parent metadata carried on a composer `@` session
    /// suggestion entry so clicking the resulting mention chip immediately
    /// resolves its parent main session and opens the right-panel side chat.
    pub(super) fn remember_side_chat_parent_from_entry(&mut self, entry: &AgentCommandEntry) {
        let Some(side_id) = super::composer_suggestion_session_id(entry) else {
            return;
        };
        let Some(parent_id) = entry
            .metadata
            .iter()
            .find(|m| m.key == vibex_desktop_runtime::COMPOSER_SESSION_SIDE_CHAT_PARENT_ID_KEY)
            .map(|m| m.value.trim().to_string())
            .filter(|id| !id.is_empty() && id != side_id.as_str())
        else {
            return;
        };
        let parent_title = entry
            .metadata
            .iter()
            .find(|m| m.key == vibex_desktop_runtime::COMPOSER_SESSION_SIDE_CHAT_PARENT_TITLE_KEY)
            .map(|m| m.value.trim().to_string())
            .filter(|title| !title.is_empty());
        self.discovered_side_chat_parents.insert(
            side_id.as_str().to_string(),
            (parent_id.clone(), parent_title),
        );
        self.ui_state
            .session
            .side_chat_sessions
            .entry(parent_id)
            .or_insert_with(|| side_id.as_str().to_string());
    }

    /// Whether `side_chat_session_id` is currently visible to the user in an
    /// active Side Chat tab inside the open preview panel.
    pub(super) fn is_side_chat_currently_visible(&self, side_chat_session_id: &str) -> bool {
        self.preview_panel_open()
            && self
                .code_active_side_chat_session_ids
                .borrow()
                .contains(side_chat_session_id)
    }

    /// Returns the isolated [`crate::arena::Companion`] and mirror for the
    /// currently borrowed composer view.
    ///
    /// The selected main session keeps [`Self::session_companion`] so its duel
    /// surface continues to cover the primary session column; Side Chat tabs
    /// and non-selected split panes each own an independent slot so two
    /// composers never fight over one shared roaming stage, clock, or lane
    /// width.
    pub(super) fn companion_slot_for_current_view(
        &mut self,
        cx: &mut Context<Self>,
    ) -> (
        Entity<crate::arena::Companion>,
        crate::arena::CompanionLaneMirror,
    ) {
        let secondary_key = self
            .view_session_id
            .as_ref()
            .filter(|sid| {
                self.is_side_chat_session_id(sid.as_str())
                    || self.selected_session_id.as_ref() != Some(*sid)
            })
            .map(|sid| sid.as_str().to_string());
        let Some(key) = secondary_key else {
            return (
                self.session_companion.clone(),
                self.session_companion_lane_mirror.clone(),
            );
        };
        if let Some(slot) = self.secondary_session_companions.get(&key) {
            return (slot.companion.clone(), slot.lane_mirror.clone());
        }
        let companion = cx.new(|_| crate::arena::Companion::new());
        let battle_active = companion.read(cx).battle_active_flag();
        let lane_mirror = companion.read(cx).lane_mirror();
        let subscriptions = vec![
            cx.subscribe(&companion, |_, _, _: &crate::arena::SurfaceChanged, cx| {
                cx.notify()
            }),
            cx.subscribe(&companion, |this, _, event: &crate::arena::Awakened, cx| {
                this.unlock_companion(event.key, event.clear_ms, cx)
            }),
        ];
        self.secondary_session_companions.insert(
            key,
            SessionCompanionSlot {
                companion: companion.clone(),
                battle_active,
                lane_mirror: lane_mirror.clone(),
                _subscriptions: subscriptions,
            },
        );
        (companion, lane_mirror)
    }

    /// Resolves the sidebar status of the side chat attached to
    /// `parent_session_id`, returning `(side_chat_id, state, unread)`.
    ///
    /// A freshly opened side chat pre-warms its deferred ACP runtime in
    /// `AgentSessionState::Initializing` before the user sends any message.
    /// Until a turn is actually running (or locally pending submission),
    /// `Initializing` is reported as `Idle` so merely opening Side Chat does
    /// not mark it as running in the sidebar.
    pub(super) fn side_chat_sidebar_status(
        &self,
        parent_session_id: &str,
    ) -> Option<(String, AgentSessionState, bool)> {
        let side_chat_id = self.side_chat_session_id_for(parent_session_id)?;
        let raw_state = if let Some(side_session) = self.side_chat_sessions_by_id.get(&side_chat_id)
        {
            self.sidebar_session_row_state(side_session)
        } else if VibexSessionId::parse(&side_chat_id)
            .is_ok_and(|parsed| self.session_turn_pending(&parsed))
        {
            AgentSessionState::Running
        } else if self
            .pending_user_request_ids
            .get(&side_chat_id)
            .is_some_and(|requests| !requests.is_empty())
        {
            AgentSessionState::NeedsInput
        } else {
            AgentSessionState::Idle
        };
        let state = if raw_state == AgentSessionState::Initializing {
            AgentSessionState::Idle
        } else {
            raw_state
        };
        let unread = raw_state == AgentSessionState::Idle
            && self
                .unread_agent_completion_session_ids
                .contains(&side_chat_id)
            && !self.is_side_chat_currently_visible(&side_chat_id);
        Some((side_chat_id, state, unread))
    }

    /// Renders a compact side-chat presence and live status mark on the parent
    /// session's left-sidebar row.
    pub(super) fn render_sidebar_side_chat_badge(
        &self,
        parent_session_id: &VibexSessionId,
        cx: &App,
    ) -> Option<AnyElement> {
        let (side_chat_id, state, unread) =
            self.side_chat_sidebar_status(parent_session_id.as_str())?;
        let element_id = format!("sidebar-session-side-chat-{}", parent_session_id.as_str());
        match state {
            AgentSessionState::Running => {
                let tooltip_text = locale::text("Side Chat running", "侧聊运行中", "側聊執行中");
                let accent = cx.theme().primary;
                Some(
                    h_flex()
                        .id(element_id)
                        .flex_none()
                        .items_center()
                        .gap(px(3.0))
                        .px(px(4.5))
                        .py(px(1.5))
                        .rounded_full()
                        .bg(accent.opacity(0.12))
                        .border_1()
                        .border_color(accent.opacity(0.26))
                        .tooltip(move |window, cx| Tooltip::new(tooltip_text).build(window, cx))
                        .child(
                            Icon::default()
                                .path("icons/vibex/message-square.svg")
                                .size(px(11.0))
                                .text_color(accent),
                        )
                        .child(
                            ActivityIndicator::sidebar(format!(
                                "sidebar-side-chat-activity-{side_chat_id}"
                            ))
                            .size(px(12.0))
                            .color(accent),
                        )
                        .into_any_element(),
                )
            }
            AgentSessionState::NeedsInput => {
                let tooltip_text = locale::text(
                    "Side Chat waiting for you",
                    "侧聊等待你的回复",
                    "側聊等待你的回覆",
                );
                let accent = cx.theme().warning;
                Some(
                    h_flex()
                        .id(element_id)
                        .flex_none()
                        .items_center()
                        .gap(px(3.0))
                        .px(px(4.5))
                        .py(px(1.5))
                        .rounded_full()
                        .bg(accent.opacity(0.14))
                        .border_1()
                        .border_color(accent.opacity(0.32))
                        .tooltip(move |window, cx| Tooltip::new(tooltip_text).build(window, cx))
                        .child(
                            Icon::default()
                                .path("icons/vibex/message-square.svg")
                                .size(px(11.0))
                                .text_color(accent),
                        )
                        .child(div().size(px(5.0)).rounded_full().bg(accent))
                        .into_any_element(),
                )
            }
            AgentSessionState::Error => {
                let tooltip_text = locale::text("Side Chat error", "侧聊出错", "側聊發生錯誤");
                let accent = cx.theme().danger;
                Some(
                    h_flex()
                        .id(element_id)
                        .flex_none()
                        .items_center()
                        .gap(px(3.0))
                        .px(px(4.5))
                        .py(px(1.5))
                        .rounded_full()
                        .bg(accent.opacity(0.12))
                        .border_1()
                        .border_color(accent.opacity(0.30))
                        .tooltip(move |window, cx| Tooltip::new(tooltip_text).build(window, cx))
                        .child(
                            Icon::default()
                                .path("icons/vibex/message-square.svg")
                                .size(px(11.0))
                                .text_color(accent),
                        )
                        .child(div().size(px(5.0)).rounded_full().bg(accent))
                        .into_any_element(),
                )
            }
            _ if unread => {
                let tooltip_text =
                    locale::text("Side Chat has unread reply", "侧聊有新回复", "側聊有新回覆");
                let accent = cx.theme().primary;
                Some(
                    h_flex()
                        .id(element_id)
                        .flex_none()
                        .items_center()
                        .gap(px(3.0))
                        .px(px(4.5))
                        .py(px(1.5))
                        .rounded_full()
                        .bg(accent.opacity(0.10))
                        .border_1()
                        .border_color(accent.opacity(0.24))
                        .tooltip(move |window, cx| Tooltip::new(tooltip_text).build(window, cx))
                        .child(
                            Icon::default()
                                .path("icons/vibex/message-square.svg")
                                .size(px(11.0))
                                .text_color(accent),
                        )
                        .child(div().size(px(5.0)).rounded_full().bg(accent))
                        .into_any_element(),
                )
            }
            _ => {
                let tooltip_text = locale::text("Has Side Chat", "已开启侧聊", "已開啟側聊");
                Some(
                    div()
                        .id(element_id)
                        .flex_none()
                        .flex()
                        .items_center()
                        .tooltip(move |window, cx| Tooltip::new(tooltip_text).build(window, cx))
                        .child(
                            Icon::default()
                                .path("icons/vibex/message-square.svg")
                                .size(px(12.0))
                                .text_color(cx.theme().muted_foreground.opacity(0.72)),
                        )
                        .into_any_element(),
                )
            }
        }
    }

    /// Refreshes authoritative snapshots for side chats that are active,
    /// pinned, or not yet hydrated for a visible parent session. Because root
    /// session lists intentionally omit side chats, this keeps remote and
    /// post-restart sidebar status badges accurate without polling idle chats.
    pub(super) fn refresh_active_side_chat_snapshots(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let visible_parents: BTreeSet<&str> = self
            .sessions
            .iter()
            .map(|session| session.id.as_str())
            .collect();
        let pinned: BTreeSet<String> = self.pinned_side_chat_session_ids().into_iter().collect();
        let mut to_refresh = Vec::new();
        let mut seen_side_ids = BTreeSet::new();
        let mut unhydrated_budget = 8usize;
        let tracked_pairs = self
            .ui_state
            .session
            .side_chat_sessions
            .iter()
            .map(|(parent_id, side_id)| (parent_id.as_str(), side_id.as_str()))
            .chain(
                self.discovered_side_chat_parents
                    .iter()
                    .map(|(side_id, (parent_id, _))| (parent_id.as_str(), side_id.as_str())),
            );
        for (parent_id, side_id) in tracked_pairs {
            if !visible_parents.contains(parent_id) || !seen_side_ids.insert(side_id) {
                continue;
            }
            let cached = self.side_chat_sessions_by_id.get(side_id);
            let active = self.pending_agent_turn_session_ids.contains(side_id)
                || cached.is_some_and(|session| {
                    matches!(
                        session.display_state(),
                        AgentSessionState::Running
                            | AgentSessionState::Initializing
                            | AgentSessionState::NeedsInput
                    )
                });
            let needs_hydrate = cached.is_none() && unhydrated_budget > 0;
            let should_refresh = active || pinned.contains(side_id) || needs_hydrate;
            if should_refresh && let Ok(parsed) = VibexSessionId::parse(side_id) {
                if needs_hydrate {
                    unhydrated_budget = unhydrated_budget.saturating_sub(1);
                }
                to_refresh.push(parsed);
            }
        }
        if to_refresh.is_empty() {
            return;
        }
        let authority_generation = self.authority_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let mut refreshed = Vec::with_capacity(to_refresh.len());
            for sid in to_refresh {
                if let Ok(session) = backend.agent().open_session(sid).await {
                    refreshed.push(session);
                }
            }
            refreshed
        });
        cx.spawn(async move |entity, cx| {
            let Ok(refreshed) = runner.await else {
                return;
            };
            let _ = entity.update(cx, |this, cx| {
                if this.authority_generation != authority_generation || refreshed.is_empty() {
                    return;
                }
                let mut any_changed = false;
                for session in refreshed {
                    if !this.is_side_chat_session_id(session.id.as_str())
                        || session.deleted_at_ms.is_some()
                    {
                        continue;
                    }
                    let previous = this
                        .side_chat_sessions_by_id
                        .get(session.id.as_str())
                        .cloned();
                    if previous.as_ref() != Some(&session) {
                        any_changed = true;
                    }
                    this.upsert_session_snapshot(session.clone());
                    this.reconcile_pending_agent_turn(&session);
                }
                if any_changed {
                    this.invalidate_sidebar_projection_cache();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Moves any side-chat sessions that landed in `self.sessions` (or in
    /// cached sidebar mirrors before UI state hydrated) out of the sidebar and
    /// into `side_chat_sessions_by_id`.
    pub(super) fn evict_side_chat_sessions_from_sidebar(&mut self) -> bool {
        let side_chat_ids = self.known_side_chat_session_ids();
        if side_chat_ids.is_empty() {
            return false;
        }
        let mut evicted = false;
        let mut retained = Vec::with_capacity(self.sessions.len());
        for session in std::mem::take(&mut self.sessions) {
            if side_chat_ids.contains(session.id.as_str()) {
                self.side_chat_sessions_by_id
                    .insert(session.id.as_str().to_string(), session);
                evicted = true;
            } else {
                retained.push(session);
            }
        }
        self.sessions = retained;
        let mirrors_changed = self.sidebar_mirrors.strip_sessions_all(&side_chat_ids);
        if evicted || mirrors_changed {
            self.invalidate_sidebar_projection_cache();
        }
        evicted || mirrors_changed
    }

    /// Returns every side-chat session id currently mounted or linked to the
    /// active main session so its [`SessionView`] stays pinned and receives
    /// live timeline events.
    pub(super) fn pinned_side_chat_session_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.side_chat_pane_views.keys().cloned().collect();
        if let Some(selected_side_chat) = self.selected_session_side_chat_id()
            && !ids.contains(&selected_side_chat)
        {
            ids.push(selected_side_chat);
        }
        ids
    }

    /// Returns (or creates) the retained [`SideChatPaneView`] entity for
    /// `session_id` so [`CodeWorkbench`] can mount it inside a `SideChat` tab.
    pub(crate) fn ensure_side_chat_pane_view(
        &mut self,
        session_id: &str,
        cx: &mut Context<Self>,
    ) -> Entity<SideChatPaneView> {
        if let Some(view) = self.side_chat_pane_views.get(session_id) {
            return view.clone();
        }
        let parsed = VibexSessionId::parse(session_id.to_string()).unwrap_or_else(|_| {
            // Fallback should never trigger for valid tab ids; keeps UI total.
            VibexSessionId::new()
        });
        let workbench = cx.entity();
        let view = cx.new(|cx| SideChatPaneView::new(&workbench, parsed, cx));
        self.side_chat_pane_views
            .insert(session_id.to_string(), view.clone());
        view
    }

    /// Toggles the selected main session's side chat from the right-rail
    /// activity button so clicking it while open collapses the preview panel,
    /// matching the toggle behavior of the other right-rail buttons.
    pub(super) fn toggle_side_chat_for_selected(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = self.preview_panel_open()
            && self
                .selected_session_side_chat_id()
                .as_deref()
                .is_some_and(|id| self.code_active_side_chat_session_ids.borrow().contains(id));
        if active {
            self.collapse_code_preview(cx);
        } else {
            self.open_side_chat_for_selected(None, None, window, cx);
        }
    }

    /// Opens an existing side chat in the right-side editor panel when a user
    /// clicks a mention/link referencing a side-chat session (never mounting it
    /// as a standalone main conversation).
    ///
    /// If the side chat belongs to a parent main session that is not currently
    /// selected, navigates the main pane to that parent first and then reveals
    /// the attached side chat tab in the right panel.
    pub(super) fn open_existing_side_chat_from_reference(
        &mut self,
        side_chat_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let side_chat_id_str = side_chat_id.as_str().to_string();
        let parent_session_id = self
            .side_chat_parent_session_id(&side_chat_id)
            .filter(|parent| {
                parent != &side_chat_id && !self.is_side_chat_session_id(parent.as_str())
            });

        if let Some(parent_id) = parent_session_id.as_ref() {
            let needs_parent_focus = self.selected_session_id.as_ref() != Some(parent_id)
                || self.ui_state.workbench.active_tab != "agent"
                || self.bot_shell.bot_mode;
            if needs_parent_focus {
                self.select_session(parent_id.clone(), cx);
            }
        } else {
            if self.bot_shell.bot_mode {
                self.bot_shell.bot_mode = false;
                self.bot_shell.nsh_subview = None;
                self.bot_shell.nsh_file_preview = None;
                self.bot_shell.nsh_idle_review_open = false;
                self.pause_bot_nsh_host();
            }
            if self.ui_state.workbench.active_tab != "agent" {
                self.ui_state.workbench.active_tab = "agent".to_string();
                self.queue_ui_state();
            }
        }

        // Ensure the workbench tracks this session as a side chat even when
        // opened from a cross-device reference before local UI state recorded it.
        if !self.is_side_chat_session_id(&side_chat_id_str)
            && let Some(active_parent) = self.selected_session_id.clone().filter(|parent| {
                parent != &side_chat_id && !self.is_side_chat_session_id(parent.as_str())
            })
        {
            self.ui_state
                .session
                .side_chat_sessions
                .entry(active_parent.as_str().to_string())
                .or_insert_with(|| side_chat_id_str.clone());
        }

        self.ensure_session_view(&side_chat_id);
        self.ensure_session_group_view_loaded(&side_chat_id, cx);
        let needs_runtime_state = self
            .session_views
            .get(&side_chat_id_str)
            .is_none_or(|view| view.runtime_selection.is_none());
        if needs_runtime_state {
            self.fetch_side_chat_runtime_selection(&side_chat_id, cx);
        }
        if self.registered_session(&side_chat_id_str).is_none()
            && let Some(parent_id) = parent_session_id.or_else(|| self.selected_session_id.clone())
        {
            self.fetch_side_chat_session_metadata(parent_id, side_chat_id.clone(), cx);
        }
        self.reveal_side_chat_tab(side_chat_id_str.clone(), None, cx);
        self.session_group_composer_focus_request = Some(side_chat_id_str);
        cx.notify();
    }

    /// Opens the selected main session's side chat inside the editor panel,
    /// creating one if none exists yet. Each main session holds at most one
    /// side chat at a time. Optionally inserts `quote_text` into its composer.
    pub(super) fn open_side_chat_for_selected(
        &mut self,
        quote_text: Option<String>,
        pane_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(parent_session_id) = self.selected_session_id.clone() else {
            return;
        };
        // Never allow creating a nested side chat inside a side chat.
        if self.is_side_chat_session_id(parent_session_id.as_str()) {
            self.open_existing_side_chat_from_reference(parent_session_id.clone(), cx);
            if let Some(text) = quote_text {
                self.with_session_view(&parent_session_id, |this| {
                    this.quote_in_composer(&text, window, cx);
                });
            }
            return;
        }
        let Some(parent_session) = self.registered_session(parent_session_id.as_str()).cloned()
        else {
            return;
        };

        // Reuse the existing side chat if this main session already has one.
        if let Some(existing_id_str) = self.side_chat_session_id_for(parent_session_id.as_str())
            && let Ok(existing_id) = VibexSessionId::parse(existing_id_str.clone())
        {
            self.ensure_session_view(&existing_id);
            self.ensure_session_group_view_loaded(&existing_id, cx);
            let needs_runtime_state = self
                .session_views
                .get(&existing_id_str)
                .is_none_or(|view| view.runtime_selection.is_none());
            if needs_runtime_state {
                self.fetch_side_chat_runtime_selection(&existing_id, cx);
            }
            if self.registered_session(&existing_id_str).is_none() {
                self.fetch_side_chat_session_metadata(
                    parent_session_id.clone(),
                    existing_id.clone(),
                    cx,
                );
            }
            self.reveal_side_chat_tab(existing_id_str, pane_id, cx);
            if let Some(text) = quote_text {
                self.with_session_view(&existing_id, |this| {
                    this.quote_in_composer(&text, window, cx);
                });
            } else {
                self.session_group_composer_focus_request = Some(existing_id.as_str().to_string());
            }
            cx.notify();
            return;
        }

        // Create a brand-new side chat backed by a real AgentSession so it
        // shares full rendering, streaming, tools, and persistence with normal
        // project sessions.
        let Some(backend) = self.backend.clone() else {
            hint_layer::push(
                window,
                hint_notification(
                    NotificationType::Warning,
                    locale::text(
                        "Runtime is not ready to create a side chat",
                        "运行时尚未就绪，暂时无法创建侧聊",
                        "執行階段尚未就緒，暫時無法建立側聊",
                    ),
                )
                .autohide(true),
                cx,
            );
            return;
        };

        let Some(runtime_selection) = self.resolve_side_chat_initial_runtime(&parent_session)
        else {
            hint_layer::push(
                window,
                hint_notification(
                    NotificationType::Warning,
                    locale::text(
                        "No Agent runtime is available for Side Chat",
                        "当前没有可用于侧聊的 Agent 运行时",
                        "目前沒有可用於側聊的 Agent 執行階段",
                    ),
                )
                .autohide(true),
                cx,
            );
            return;
        };

        let side_chat_id = VibexSessionId::new();
        let side_chat_id_str = side_chat_id.as_str().to_string();
        let now_ms = unix_timestamp_ms();
        let title = locale::text("Side Chat", "侧聊", "側聊").to_string();

        // Optimistic session record so the Side Chat tab renders immediately.
        let optimistic_session = AgentSession {
            id: side_chat_id.clone(),
            title: title.clone(),
            project_id: parent_session.project_id.clone(),
            workspace_id: parent_session.workspace_id.clone(),
            workspace_root: parent_session.workspace_root.clone(),
            workspace_mode: parent_session.workspace_mode,
            agent_id: runtime_selection.agent_id.clone(),
            state: AgentSessionState::Idle,
            safety: parent_session.safety.clone(),
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            last_message_at_ms: now_ms,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: parent_session.tools.clone(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };

        self.ui_state.session.side_chat_sessions.insert(
            parent_session_id.as_str().to_string(),
            side_chat_id_str.clone(),
        );
        self.side_chat_sessions_by_id
            .insert(side_chat_id_str.clone(), optimistic_session);
        self.queue_ui_state();

        // Pre-seed the Side Chat's SessionView with a clean initial runtime
        // state (zeroed revisions so it never borrows the main chat's revision
        // numbers) so the composer is immediately ready for input and tuning.
        let seeded_runtime_state = vibex_core::AgentSessionRuntimeSelectionState {
            desired: runtime_selection.clone(),
            effective: runtime_selection.clone(),
            status: vibex_core::SessionRuntimeSelectionStatus::Ready,
            session_revision: 0,
            selection_revision: 0,
            current_binding_id: None,
            activation_generation: 0,
            pending_switch_id: None,
            actionable_error: None,
        };
        self.ensure_session_view(&side_chat_id);
        self.with_session_view(&side_chat_id, |this| {
            this.timeline.session_id = Some(side_chat_id.clone());
            this.agent_loading = false;
            this.runtime_selection = Some(seeded_runtime_state);
            if let Some(text) = quote_text.as_deref() {
                this.quote_in_composer(text, window, cx);
            }
        });
        if quote_text.is_none() {
            self.session_group_composer_focus_request = Some(side_chat_id_str.clone());
        }

        self.reveal_side_chat_tab(side_chat_id_str.clone(), pane_id, cx);
        cx.notify();

        // Persist the new side chat session on the authoritative backend and
        // grant read access to the parent main session.
        let request = vibex_core::CreateAgentSessionRequest {
            runtime: runtime_selection,
            workspace_root: parent_session.workspace_root.clone(),
            workspace_mode: parent_session.workspace_mode,
            title: Some(title),
            safety: Some(parent_session.safety.clone()),
            session_id: Some(side_chat_id.clone()),
            defer_runtime_materialization: true,
            tools: parent_session.tools.clone(),
            side_chat_parent_session_id: Some(parent_session_id.clone()),
        };
        let authority_generation = self.authority_generation;
        let created_parent_id = parent_session_id.clone();
        let created_side_chat_id = side_chat_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let session = backend
                .agent()
                .create_session(MutationRequest::new(request))
                .await
                .map_err(remote_error_into_vibex)?;
            // Best-effort read grant so Agents with session tools can also read
            // older turns from the main conversation directly.
            let _ = backend
                .agent()
                .set_session_access(MutationRequest::new(vibex_core::SessionAccessRequest {
                    grantee_session_id: session.id.clone(),
                    target_session_id: created_parent_id,
                    access: vibex_core::SessionAccess::Read,
                }))
                .await;
            Ok::<AgentSession, vibex_core::VibexError>(session)
        });
        cx.spawn_in(window, async move |entity, cx| {
            let result = runner.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                if this.authority_generation != authority_generation {
                    return;
                }
                match result {
                    Ok(Ok(session)) => {
                        let sid_str = session.id.as_str().to_string();
                        this.sessions.retain(|item| item.id != session.id);
                        this.side_chat_sessions_by_id
                            .insert(sid_str.clone(), session.clone());
                        this.load_session_group_view(&session.id, true, cx);
                        this.fetch_side_chat_runtime_selection(&session.id, cx);
                        cx.notify();
                    }
                    Ok(Err(error)) => {
                        this.rollback_failed_side_chat(
                            &parent_session_id,
                            &created_side_chat_id,
                            cx,
                        );
                        hint_layer::push(
                            window,
                            hint_notification(
                                NotificationType::Error,
                                locale::localize_error_message(&error.to_string()),
                            )
                            .autohide(true),
                            cx,
                        );
                    }
                    Err(error) => {
                        this.rollback_failed_side_chat(
                            &parent_session_id,
                            &created_side_chat_id,
                            cx,
                        );
                        hint_layer::push(
                            window,
                            hint_notification(
                                NotificationType::Error,
                                format!("Failed to create side chat: {error}"),
                            )
                            .autohide(true),
                            cx,
                        );
                    }
                }
            });
        })
        .detach();
    }

    fn resolve_side_chat_initial_runtime(
        &self,
        parent_session: &AgentSession,
    ) -> Option<SessionRuntimeSelection> {
        if let Some(selection) = self.view_runtime_selection() {
            return Some(selection);
        }
        if let Some(selection) = self.selected_runtime_selection() {
            return Some(selection);
        }
        if let Some(catalog) = self.runtime_catalog.as_ref() {
            if let Some(matched) = catalog
                .options
                .iter()
                .find(|option| {
                    option.availability == vibex_core::RuntimeOptionAvailability::Available
                        && option.selection.agent_id == parent_session.agent_id
                })
                .map(|option| option.selection.clone())
            {
                return Some(matched);
            }
            if let Some(any) = catalog
                .options
                .iter()
                .find(|option| {
                    option.availability == vibex_core::RuntimeOptionAvailability::Available
                })
                .map(|option| option.selection.clone())
            {
                return Some(any);
            }
        }
        self.ui_state.composer.default_runtime_selection.clone()
    }

    fn reveal_side_chat_tab(
        &mut self,
        side_chat_id_str: String,
        pane_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Ok(parsed) = VibexSessionId::parse(side_chat_id_str.clone()) {
            let _ = self.mark_project_session_read_and_sync(&parsed, cx);
        }
        self.ui_state.workbench.preview_visible = true;
        if !self.last_visibility.preview_docked {
            self.preview_overlay_open = true;
            self.right_rail_overlay_open = false;
        }
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.open_side_chat_tab(side_chat_id_str, pane_id, cx);
        });
        self.queue_ui_state();
    }

    pub(super) fn fetch_side_chat_runtime_selection(
        &mut self,
        side_chat_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let authority_generation = self.authority_generation;
        let sid = side_chat_id.clone();
        let request_sid = sid.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.agent().runtime_selection(request_sid).await
        });
        cx.spawn(async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                if this.authority_generation != authority_generation {
                    return;
                }
                if !this.is_side_chat_session_id(sid.as_str()) {
                    return;
                }
                if let Ok(Ok(state)) = outcome {
                    this.ensure_session_view(&sid);
                    this.apply_runtime_selection_state(&sid, state, cx);
                    this.notify_composer_view(Some(&sid), cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn fetch_side_chat_session_metadata(
        &mut self,
        parent_session_id: VibexSessionId,
        side_chat_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let authority_generation = self.authority_generation;
        let sid = side_chat_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .open_session(sid)
                .await
                .map_err(remote_error_into_vibex)
        });
        cx.spawn(async move |entity, cx| {
            let result = runner.await;
            let _ = entity.update(cx, |this, cx| {
                if this.authority_generation != authority_generation {
                    return;
                }
                match result {
                    Ok(Ok(session)) if session.deleted_at_ms.is_none() => {
                        this.sessions.retain(|item| item.id != session.id);
                        this.side_chat_sessions_by_id
                            .insert(session.id.as_str().to_string(), session.clone());
                        this.load_session_group_view(&session.id, true, cx);
                        this.fetch_side_chat_runtime_selection(&session.id, cx);
                        cx.notify();
                    }
                    Ok(Ok(_)) | Ok(Err(_)) => {
                        // Backing session was deleted externally; clear stale link.
                        this.rollback_failed_side_chat(&parent_session_id, &side_chat_id, cx);
                    }
                    Err(_) => {}
                }
            });
        })
        .detach();
    }

    fn rollback_failed_side_chat(
        &mut self,
        parent_session_id: &VibexSessionId,
        side_chat_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let sid = side_chat_id.as_str();
        if self
            .ui_state
            .session
            .side_chat_sessions
            .get(parent_session_id.as_str())
            .is_some_and(|id| id == sid)
        {
            self.ui_state
                .session
                .side_chat_sessions
                .remove(parent_session_id.as_str());
        }
        self.side_chat_sessions_by_id.remove(sid);
        self.side_chat_pane_views.remove(sid);
        self.secondary_session_companions.remove(sid);
        self.unread_agent_completion_session_ids.remove(sid);
        self.forget_session_view(sid);
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.close_side_chat_tab(sid, cx);
        });
        self.queue_ui_state();
        cx.notify();
    }

    /// Prompts before deleting a non-empty side chat, or deletes an empty one
    /// right away so the user can create a fresh side chat immediately.
    pub(super) fn confirm_or_delete_side_chat(
        &mut self,
        side_chat_session_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let has_messages = self
            .session_views
            .get(side_chat_session_id)
            .is_some_and(|view| !view.timeline.items.is_empty())
            || self
                .side_chat_sessions_by_id
                .get(side_chat_session_id)
                .is_some_and(|session| session.last_message_at_ms > session.created_at_ms);

        if !has_messages {
            self.delete_side_chat_by_session_id(side_chat_session_id, cx);
            return;
        }

        let strings = self.strings();
        let target_id = side_chat_session_id.to_string();
        let entity = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let entity = entity.clone();
            let target_id = target_id.clone();
            dialog
                .entrance(gpui_component::dialog::DialogEntrance::FadeSlide)
                .title(locale::text(
                    "Delete Side Chat?",
                    "删除侧聊？",
                    "刪除側聊？",
                ))
                .child(locale::text(
                    "This removes the current side chat conversation. You can create a new side chat afterwards.",
                    "这将删除当前侧聊会话内容。删除后可以随时重新创建新的侧聊。",
                    "這將刪除目前的側聊會話內容。刪除後可以隨時重新建立新的側聊。",
                ))
                .footer(
                    DialogFooter::new()
                        .child(
                            DialogClose::new().child(
                                Button::new("cancel-delete-side-chat")
                                    .secondary()
                                    .label(strings.sidebar_cancel),
                            ),
                        )
                        .child(
                            DialogAction::new().child(
                                Button::new("confirm-delete-side-chat")
                                    .danger()
                                    .label(strings.sidebar_delete),
                            ),
                        ),
                )
                .on_ok(move |_, _, cx| {
                    let _ = entity.update(cx, |this, cx| {
                        this.delete_side_chat_by_session_id(&target_id, cx);
                    });
                    true
                })
        });
    }

    /// Permanently removes a side chat session, closes its editor tab, clears
    /// its right-rail shortcut, and deletes the backing session on the backend.
    pub(super) fn delete_side_chat_by_session_id(
        &mut self,
        side_chat_session_id: &str,
        cx: &mut Context<Self>,
    ) {
        let reduced = motion::reduced_motion(cx);
        let sid_owned = side_chat_session_id.to_string();

        self.ui_state
            .session
            .side_chat_sessions
            .retain(|_, side_id| side_id != &sid_owned);
        self.side_chat_sessions_by_id.remove(&sid_owned);
        self.side_chat_pane_views.remove(&sid_owned);
        self.secondary_session_companions.remove(&sid_owned);
        self.unread_agent_completion_session_ids.remove(&sid_owned);
        if self
            .composer_runtime_menu_session_id
            .as_ref()
            .is_some_and(|id| id.as_str() == sid_owned)
        {
            self.composer_runtime_menu_open = false;
            self.composer_runtime_menu_session_id = None;
        }
        self.deleted_session_ids.insert(sid_owned.clone());
        self.translation_state.clear_session(&sid_owned, reduced);
        self.notify_selection_translation_overlay(cx);
        self.forget_session_view(&sid_owned);
        self.composer_drafts.consume(&sid_owned);
        self.composer_queue
            .retain(|queued| queued.session_id.as_str() != sid_owned);

        // Close the side chat tab in the active preview and in any parked
        // preview layouts.
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.close_side_chat_tab(&sid_owned, cx);
        });
        let tab_id = vibex_desktop_model::PreviewTarget::SideChat {
            session_id: sid_owned.clone(),
        }
        .tab_id();
        self.ui_state.preview.layout.close(&tab_id, true);
        for parked in self.ui_state.preview.layout_scopes.values_mut() {
            parked.close(&tab_id, true);
        }
        self.queue_ui_state();
        cx.notify();

        if let (Some(backend), Ok(parsed_id)) = (
            self.backend.clone(),
            VibexSessionId::parse(sid_owned.clone()),
        ) {
            gpui_tokio::Tokio::spawn(cx, async move {
                let _ = backend
                    .agent()
                    .delete_session(MutationRequest::new(parsed_id))
                    .await;
            })
            .detach();
        }
    }

    /// Cleans up linked side chats whenever their parent main sessions are
    /// deleted.
    pub(super) fn delete_linked_side_chats_for_parents(
        &mut self,
        parent_ids: &BTreeSet<String>,
        cx: &mut Context<Self>,
    ) {
        let linked_side_chat_ids: Vec<String> = self
            .ui_state
            .session
            .side_chat_sessions
            .iter()
            .filter(|(parent_id, _)| parent_ids.contains(*parent_id))
            .map(|(_, side_id)| side_id.clone())
            .collect();
        for side_id in linked_side_chat_ids {
            self.delete_side_chat_by_session_id(&side_id, cx);
        }
    }

    /// Empty-state canvas shown inside a new Side Chat before its first turn.
    pub(super) fn render_side_chat_empty_state(&self, cx: &App) -> AnyElement {
        let agent_id = self
            .view_runtime_selection()
            .map(|selection| selection.agent_id)
            .or_else(|| self.view_session().map(|session| session.agent_id.clone()));
        let (agent_identity, agent_label) = match agent_id.as_ref() {
            Some(agent_id) => {
                let label = runtime_agent_label(&self.agent_snapshots, agent_id);
                let identity = self
                    .agent_snapshots
                    .iter()
                    .find(|agent| &agent.id == agent_id)
                    .map(agent_brand_identity)
                    .unwrap_or_else(|| agent_id.to_string());
                (Some(identity), label)
            }
            None => (None, "Agent".to_string()),
        };

        let title = h_flex()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .child(locale::text("Ask", "问问", "問問"))
            .when_some(agent_identity, |this, identity| {
                this.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(agent_brand_icon(
                            &identity,
                            px(20.0),
                            Some(cx.theme().foreground),
                        )),
                )
            })
            .child(agent_label);

        EmptyState::new()
            .size_full()
            .gap_2()
            .header(
                EmptyHeader::new()
                    .max_w(px(460.0))
                    .title(EmptyTitle::new().text_lg().font_semibold().child(title))
                    .description(EmptyDescription::new().child(locale::text(
                        "Ask about the main chat without interrupting it.",
                        "可以询问主聊天的内容，不打断当前的主聊天",
                        "可以詢問主聊天的內容，不打斷目前的主聊天",
                    ))),
            )
            .into_any_element()
    }

    /// Renders a Side Chat tab body: compact header bar + full live session
    /// timeline and composer identical to a normal project session.
    pub(super) fn render_side_chat_pane(
        &mut self,
        session_id: &VibexSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sid_str = session_id.as_str().to_string();
        let Some(_session) = self.registered_session(&sid_str).cloned() else {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_2()
                .p_4()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(locale::text(
                    "Side Chat session is unavailable",
                    "侧聊会话不可用",
                    "側聊會話無法使用",
                ))
                .into_any_element();
        };

        let delete_id = sid_str.clone();
        let header = h_flex()
            .w_full()
            .h(px(34.0))
            .flex_none()
            .px_3()
            .gap_2()
            .items_center()
            .justify_between()
            .bg(cx.theme().secondary.opacity(0.65))
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .min_w_0()
                    .flex_1()
                    .items_center()
                    .gap_2()
                    .child(
                        Icon::default()
                            .path("icons/vibex/message-square.svg")
                            .size(px(14.0))
                            .text_color(cx.theme().primary),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(cx.theme().foreground)
                            .child(locale::text("Side Chat", "侧聊", "側聊")),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(locale::text(
                                "Context synced with main chat",
                                "已感知主聊天上下文",
                                "已感知主聊天上下文",
                            )),
                    ),
            )
            .child(
                Button::new(format!("delete-side-chat-header:{sid_str}"))
                    .xsmall()
                    .ghost()
                    .compact()
                    .icon(Icon::default().path("icons/vibex/trash-2.svg"))
                    .label(locale::text("Delete", "删除侧聊", "刪除側聊"))
                    .tooltip(locale::text(
                        "Delete Side Chat",
                        "删除当前侧聊",
                        "刪除目前側聊",
                    ))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.confirm_or_delete_side_chat(&delete_id, window, cx);
                    })),
            );

        // Borrow the side chat's SessionView (unweighed during render) so its
        // timeline, streaming, scroll state, and composer render identically to
        // a normal project session while leaving the main chat untouched.
        let had_view = self.borrow_session_view_unweighed(session_id);
        let needs_runtime_fetch = !had_view || self.runtime_selection.is_none();
        if !had_view && self.timeline.session_id.as_ref() != Some(session_id) {
            // Queue the load before stamping `timeline.session_id` so
            // `load_session_group_view` does not mistake this placeholder view
            // for an already-loaded conversation and skip fetching history.
            self.agent_loading = true;
            self.ensure_session_group_view_loaded(session_id, cx);
            self.timeline.session_id = Some(session_id.clone());
        } else if self.agent_loading
            && self.timeline_load_updates.upgrade().is_none()
            && !self.session_group_view_loads.contains(session_id.as_str())
        {
            self.ensure_session_group_view_loaded(session_id, cx);
        }
        if self.timeline.session_id.is_none() {
            self.timeline.session_id = Some(session_id.clone());
        }
        self.prune_elicitation_forms(cx);
        let conversation = self.render_agent_workbench_for(false, window, cx);
        let composer = self
            .ensure_composer_view(Some(session_id), true, true, cx)
            .into_any_element();
        let body = self.session_group_pane_with_composer(conversation, None, composer, window, cx);
        let body = if let Some(slot) = self
            .secondary_session_companions
            .get(&sid_str)
            .filter(|slot| slot.battle_active.get())
        {
            crate::arena::session_surface(&slot.companion, body, cx)
        } else {
            body
        };
        self.release_session_view_unweighed();
        if !had_view && needs_runtime_fetch {
            self.fetch_side_chat_runtime_selection(session_id, cx);
        }

        v_flex()
            .id(format!("side-chat-pane:{sid_str}"))
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(cx.theme().background)
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(body),
            )
            .into_any_element()
    }

    // -----------------------------------------------------------------------
    // Selection Floating Menu & Translation Overlay Isolation
    // -----------------------------------------------------------------------

    pub(super) fn ensure_selection_translation_overlay_view(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Entity<SelectionTranslationOverlayView> {
        let active = self.selection_menu.has_visual() || self.translation_state.hover.has_visual();
        self.selection_translation_overlay_active.set(active);
        if let Some(existing) = self.selection_translation_overlay_view.as_ref() {
            return existing.clone();
        }
        let workbench = cx.entity();
        let flag = self.selection_translation_overlay_active.clone();
        let view = cx.new(|_| SelectionTranslationOverlayView::new(&workbench, flag));
        self.selection_translation_overlay_view = Some(view.clone());
        view
    }

    pub(super) fn notify_selection_translation_overlay(&self, cx: &mut Context<Self>) {
        let active = self.selection_menu.has_visual() || self.translation_state.hover.has_visual();
        self.selection_translation_overlay_active.set(active);
        if let Some(view) = self.selection_translation_overlay_view.as_ref() {
            view.update(cx, |_, cx| cx.notify());
        }
    }

    pub(super) fn schedule_selection_translation_overlay_sync(&self, window: &mut Window) {
        let Some(view) = self.selection_translation_overlay_view.as_ref() else {
            return;
        };
        let weak = view.downgrade();
        window.on_next_frame(move |_, cx| {
            let _ = weak.update(cx, |_, cx| cx.notify());
        });
    }

    fn notify_translation_surface_views(&self, session_id: &str, cx: &mut Context<Self>) {
        if let Some(side_chat_view) = self.side_chat_pane_views.get(session_id) {
            side_chat_view.update(cx, |_, cx| cx.notify());
        } else {
            self.notify_timeline_surface_views_only(cx);
        }
    }

    /// Called whenever `TextSelection` changes in the window.
    pub(super) fn on_window_text_selection_changed(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reduced = motion::reduced_motion(cx);
        if !TextSelection::has_selection(window, cx) {
            self.selection_menu_settle_task = None;
            if self.selection_menu.is_open() {
                self.selection_menu.close(reduced);
                self.notify_selection_translation_overlay(cx);
            }
            return;
        }
        if self.selection_menu.is_dragging() {
            return;
        }
        self.schedule_selection_menu_settle(window, cx);
    }

    /// Defers selection-menu settlement by one frame so `TextSelection` has
    /// committed its final selection ranges across all `TextViewState`s.
    pub(super) fn schedule_selection_menu_settle(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selection_menu_settle_task = Some(cx.spawn_in(window, async move |entity, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(24))
                .await;
            let _ = entity.update_in(cx, |this, window, cx| {
                this.selection_menu_settle_task = None;
                this.refresh_selection_menu_settled(window, cx);
            });
        }));
    }

    /// Inspects the current window text selection against rendered conversation
    /// message surfaces and opens or closes the floating selection toolbar.
    pub(super) fn refresh_selection_menu_settled(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reduced = motion::reduced_motion(cx);
        if self.selection_menu.is_dragging()
            || self.ui_state.workbench.active_tab != "agent"
            || self.new_session_open
            || self.onboarding.open
            || self.settings_open
            || self.command_palette_open
            || window.has_active_dialog(cx)
            || window.has_active_sheet(cx)
        {
            if self.selection_menu.is_open() {
                self.selection_menu.close(reduced);
                self.notify_selection_translation_overlay(cx);
            }
            return;
        }

        if !TextSelection::has_selection(window, cx) {
            if self.selection_menu.is_open() {
                self.selection_menu.close(reduced);
                self.notify_selection_translation_overlay(cx);
            }
            return;
        }

        let selected_text = TextSelection::selected_text(window, cx);
        let trimmed = selected_text.trim();
        if trimmed.is_empty() {
            if self.selection_menu.is_open() {
                self.selection_menu.close(reduced);
                self.notify_selection_translation_overlay(cx);
            }
            return;
        }

        let Some(snapshot) = self.capture_timeline_selection_snapshot(trimmed, window, cx) else {
            if self.selection_menu.is_open() {
                self.selection_menu.close(reduced);
                self.notify_selection_translation_overlay(cx);
            }
            return;
        };

        self.selection_menu
            .set_settled_selection(Some(snapshot), reduced);
        self.notify_selection_translation_overlay(cx);
    }

    /// Locates the conversation message surface owning the current selection
    /// across the primary session and any visible split or side-chat views.
    fn capture_timeline_selection_snapshot(
        &self,
        window_selected_text: &str,
        window: &Window,
        cx: &App,
    ) -> Option<SelectionMenuSnapshot> {
        let helper_ai_enabled =
            self.helper_ai_supported() && self.helper_ai_preferences().is_configured();

        // Check borrowed primary view first, then stored views (including open
        // side chats and split panes).
        let mut candidate_tables: Vec<(String, &BTreeMap<String, MarkdownTextState>)> = Vec::new();
        if let Some(sid) = self.view_session_id.as_ref() {
            candidate_tables.push((sid.as_str().to_string(), &self.markdown_text_states));
        }
        for (sid, view) in &self.session_views {
            if self
                .view_session_id
                .as_ref()
                .is_some_and(|borrowed| borrowed.as_str() == sid)
            {
                continue;
            }
            candidate_tables.push((sid.clone(), &view.markdown_text_states));
        }

        let mut matched_surface: Option<(
            String,
            String,
            &MarkdownTextState,
            Option<Range<usize>>,
        )> = None;
        let mut match_count = 0usize;

        for (sid, table) in candidate_tables {
            for (surface_key, entry) in table {
                // Only offer the floating menu on actual conversation message
                // text surfaces (agent markdown, user messages, reasoning,
                // inline translations).
                if !is_conversation_selection_surface_key(surface_key) {
                    continue;
                }
                let (selected, range) = {
                    let state = entry.state.read(cx);
                    (state.selected_text(), state.selected_source_range())
                };
                if selected.trim().is_empty() {
                    continue;
                }
                match_count += 1;
                if matched_surface.is_none() {
                    matched_surface = Some((sid.clone(), surface_key.clone(), entry, range));
                }
            }
        }

        let (session_id, surface_key, entry, range) = matched_surface?;
        let single_surface = match_count == 1;
        let source_range = if single_surface { range } else { None };
        let markdown = if single_surface && !surface_key.starts_with("user-message-text:") {
            source_range.clone().and_then(|r| {
                entry
                    .source
                    .get(crate::markdown::map_prepared_source_range(
                        &entry.prepared_edits,
                        r,
                    ))
                    .map(str::to_string)
            })
        } else {
            None
        };

        let anchor_rect = {
            let state = entry.state.read(cx);
            source_range
                .clone()
                .and_then(|r| first_line_selection_bounds(state, &entry.prepared_source, r))
                .or_else(|| {
                    let b = state.bounds();
                    (b.size.width > px(0.0) && b.size.height > px(0.0)).then_some(Bounds {
                        origin: point(
                            window.mouse_position().x - px(40.0),
                            (window.mouse_position().y - px(10.0)).max(b.origin.y),
                        ),
                        size: gpui::size(px(80.0), px(20.0)),
                    })
                })
                .unwrap_or_else(|| Bounds {
                    origin: point(
                        window.mouse_position().x - px(40.0),
                        window.mouse_position().y - px(10.0),
                    ),
                    size: gpui::size(px(80.0), px(20.0)),
                })
        };

        // Ensure anchor is visible inside the window viewport.
        let viewport = window.viewport_size();
        if anchor_rect.origin.y + anchor_rect.size.height < px(0.0)
            || anchor_rect.origin.y > viewport.height
        {
            return None;
        }

        Some(SelectionMenuSnapshot {
            in_side_chat: self.is_side_chat_session_id(&session_id),
            session_id,
            surface_key,
            source_range,
            text: window_selected_text.to_string(),
            markdown,
            anchor_rect,
            helper_ai_enabled,
        })
    }

    /// Executes one action from the floating selection toolbar.
    pub(super) fn handle_selection_menu_action(
        &mut self,
        action: SelectionMenuAction,
        snapshot: SelectionMenuSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reduced = motion::reduced_motion(cx);
        TextSelection::clear(window, cx);
        self.selection_menu.close(reduced);
        self.notify_selection_translation_overlay(cx);

        match action {
            SelectionMenuAction::Copy => {
                cx.write_to_clipboard(ClipboardItem::new_string(snapshot.text));
            }
            SelectionMenuAction::Quote => {
                let quote_text = snapshot
                    .markdown
                    .clone()
                    .unwrap_or_else(|| snapshot.text.clone());
                if let Ok(target_session_id) = VibexSessionId::parse(snapshot.session_id.clone()) {
                    self.with_session_view(&target_session_id, |this| {
                        this.quote_in_composer(&quote_text, window, cx);
                    });
                } else {
                    self.quote_in_composer(&quote_text, window, cx);
                }
            }
            SelectionMenuAction::Translate => {
                self.start_selection_translation(snapshot, window, cx);
            }
            SelectionMenuAction::SideChat => {
                let quote_text = snapshot
                    .markdown
                    .clone()
                    .unwrap_or_else(|| snapshot.text.clone());
                self.open_side_chat_for_selected(Some(quote_text), None, window, cx);
            }
        }
    }

    /// Renders the animated floating selection pill inside
    /// [`SelectionTranslationOverlayView`], tracking scroll updates and
    /// scheduling animation frames solely on that overlay boundary.
    fn render_selection_floating_menu_overlay(
        &mut self,
        overlay_weak: WeakEntity<SelectionTranslationOverlayView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // Keep the open pill anchored to its text as the timeline scrolls.
        if let Some(active) = self.selection_menu.active().cloned()
            && let Some(entry) =
                self.find_markdown_surface_entry(&active.session_id, &active.surface_key)
            && let Some(range) = active.source_range.clone()
            && let Some(fresh_rect) =
                first_line_selection_bounds(entry.state.read(cx), &entry.prepared_source, range)
        {
            let viewport = window.viewport_size();
            if fresh_rect.origin.y + fresh_rect.size.height < px(40.0)
                || fresh_rect.origin.y > viewport.height - px(40.0)
            {
                let reduced = motion::reduced_motion(cx);
                self.selection_menu.close(reduced);
            } else {
                self.selection_menu.refresh_anchor(
                    fresh_rect,
                    self.helper_ai_supported() && self.helper_ai_preferences().is_configured(),
                );
            }
        }

        let (snapshot, progress, animating) = self.selection_menu.sample_and_advance()?;
        if animating {
            window.on_next_frame(move |_, cx| {
                let _ = overlay_weak.update(cx, |_, cx| cx.notify());
            });
        }

        let entity = cx.weak_entity();
        let action_snapshot = snapshot.clone();
        let viewport = window.viewport_size();
        Some(render_selection_floating_menu(
            &snapshot,
            progress,
            viewport,
            move |action, window, cx| {
                let snap = action_snapshot.clone();
                let _ = entity.update(cx, |this, cx| {
                    this.handle_selection_menu_action(action, snap, window, cx);
                });
            },
            cx,
        ))
    }

    fn find_markdown_surface_entry(
        &self,
        session_id: &str,
        surface_key: &str,
    ) -> Option<&MarkdownTextState> {
        if self
            .view_session_id
            .as_ref()
            .is_some_and(|borrowed| borrowed.as_str() == session_id)
        {
            return self.markdown_text_states.get(surface_key);
        }
        self.session_views
            .get(session_id)
            .and_then(|view| view.markdown_text_states.get(surface_key))
    }

    // -----------------------------------------------------------------------
    // Helper AI Translation (Selection Underline + Hover Popover & Turn)
    // -----------------------------------------------------------------------

    /// Starts translating a selected text range using the configured Helper AI,
    /// adding a bottom underline to the selection that reveals the translation
    /// on hover.
    pub(super) fn start_selection_translation(
        &mut self,
        snapshot: SelectionMenuSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.helper_ai_supported() || !self.helper_ai_preferences().is_configured() {
            hint_layer::push(
                window,
                hint_notification(
                    NotificationType::Info,
                    locale::text(
                        "Enable Helper AI in Settings to translate text",
                        "请先在设置中开启辅助 AI 后使用翻译",
                        "請先在設定中開啟輔助 AI 後使用翻譯",
                    ),
                )
                .autohide(true),
                cx,
            );
            return;
        }

        let target_locale = self.resolved_locale();
        if is_obviously_same_language(&snapshot.text, target_locale) {
            hint_layer::push(
                window,
                hint_notification(
                    NotificationType::Info,
                    locale::text(
                        "Selected text is already in your current language",
                        "选中文本已是当前界面语言，无需翻译",
                        "選取文字已是目前的介面語言，無需翻譯",
                    ),
                )
                .autohide(true),
                cx,
            );
            return;
        }

        let Some(source_range) = snapshot.source_range.clone() else {
            hint_layer::push(
                window,
                hint_notification(
                    NotificationType::Info,
                    locale::text(
                        "Select text within a single message to underline-translate",
                        "请在单条消息内划词翻译，或右键空白处翻译本轮",
                        "請在單則訊息內劃詞翻譯，或右鍵空白處翻譯本輪",
                    ),
                )
                .autohide(true),
                cx,
            );
            return;
        };

        let Some(request) = build_selection_translation_request(
            self.helper_ai_preferences(),
            &snapshot.text,
            target_locale,
        ) else {
            return;
        };
        let Some(backend) = self.backend.clone() else {
            return;
        };

        let translation_session_id = snapshot.session_id.clone();
        let entry_id = self.translation_state.insert_selection_loading(
            snapshot.session_id.clone(),
            snapshot.surface_key.clone(),
            source_range,
            snapshot.text.clone(),
            target_locale,
        );
        self.notify_translation_surface_views(&translation_session_id, cx);
        self.notify_selection_translation_overlay(cx);

        let original_text = snapshot.text.clone();
        let authority_generation = self.authority_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.management().helper_complete(request).await
        });
        cx.spawn_in(window, async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                if this.authority_generation != authority_generation {
                    return;
                }
                let reduced = motion::reduced_motion(cx);
                match outcome {
                    Ok(Ok(completion)) => {
                        match parse_translation_reply(&completion.text, &original_text, false) {
                            TranslationOutcome::SameLanguage => {
                                this.translation_state.remove_selection(entry_id, reduced);
                                hint_layer::push(
                                    window,
                                    hint_notification(
                                        NotificationType::Info,
                                        locale::text(
                                            "Selected text is already in your current language",
                                            "选中文本已是当前界面语言，无需翻译",
                                            "選取文字已是目前的介面語言，無需翻譯",
                                        ),
                                    )
                                    .autohide(true),
                                    cx,
                                );
                            }
                            TranslationOutcome::Translated(translated) => {
                                if let Some(entry) =
                                    this.translation_state.selection_entries.get_mut(&entry_id)
                                {
                                    entry.state = TranslationEntryState::Ready(translated);
                                }
                            }
                        }
                    }
                    Ok(Err(error)) => {
                        let msg = locale::localize_error_message(&error.message);
                        if let Some(entry) =
                            this.translation_state.selection_entries.get_mut(&entry_id)
                        {
                            entry.state = TranslationEntryState::Error(msg.clone());
                        }
                        hint_layer::push(
                            window,
                            hint_notification(NotificationType::Warning, msg).autohide(true),
                            cx,
                        );
                    }
                    Err(error) => {
                        this.translation_state.remove_selection(entry_id, reduced);
                        hint_layer::push(
                            window,
                            hint_notification(
                                NotificationType::Warning,
                                format!("Translation failed: {error}"),
                            )
                            .autohide(true),
                            cx,
                        );
                    }
                }
                this.notify_translation_surface_views(&translation_session_id, cx);
                this.notify_selection_translation_overlay(cx);
            });
        })
        .detach();
    }

    /// Translates all existing text rows in `turn_id` using Helper AI and
    /// displays each translation directly beneath its original message.
    /// Messages already in the user's current Vibex UI language are skipped.
    pub(super) fn start_turn_translation(
        &mut self,
        session_id: Option<VibexSessionId>,
        turn_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.helper_ai_supported() || !self.helper_ai_preferences().is_configured() {
            hint_layer::push(
                window,
                hint_notification(
                    NotificationType::Info,
                    locale::text(
                        "Enable Helper AI in Settings to translate this turn",
                        "请先在设置中开启辅助 AI 后使用翻译本轮",
                        "請先在設定中開啟輔助 AI 後使用翻譯本輪",
                    ),
                )
                .autohide(true),
                cx,
            );
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };

        let target_locale = self.resolved_locale();
        let rows_to_translate: Vec<(String, String, i64, String)> = self
            .with_session_view_for_render(session_id.as_ref(), |this| {
                let Some(sid) = this.timeline.session_id.as_ref() else {
                    return Vec::new();
                };
                let sid_str = sid.as_str().to_string();
                let Some(turn) = this.timeline_turn_by_id(&turn_id) else {
                    return Vec::new();
                };
                let mut rows = Vec::new();
                if let Some(user_row) = turn.user_row.as_ref()
                    && !user_row.body.trim().is_empty()
                {
                    rows.push((
                        sid_str.clone(),
                        user_row.id.clone(),
                        user_row.last_sequence,
                        user_row.body.clone(),
                    ));
                }
                for row in &turn.process_rows {
                    if row.kind == TimelineRowKind::AgentMessage
                        && !row.streaming
                        && !row.body.trim().is_empty()
                    {
                        rows.push((
                            sid_str.clone(),
                            row.id.clone(),
                            row.last_sequence,
                            row.body.clone(),
                        ));
                    }
                }
                if let Some(conclusion_row) = timeline_turn_conclusion_row(&turn)
                    && !conclusion_row.streaming
                    && !conclusion_row.body.trim().is_empty()
                    && !rows.iter().any(|(_, id, _, _)| id == &conclusion_row.id)
                {
                    rows.push((
                        sid_str,
                        conclusion_row.id.clone(),
                        conclusion_row.last_sequence,
                        conclusion_row.body.clone(),
                    ));
                }
                rows
            });

        if rows_to_translate.is_empty() {
            return;
        }

        let mut scheduled = 0usize;
        for (sid_str, row_id, row_sequence, body) in rows_to_translate {
            if is_obviously_same_language(&body, target_locale) {
                continue;
            }
            let Some(request) = build_turn_message_translation_request(
                self.helper_ai_preferences(),
                &body,
                target_locale,
            ) else {
                continue;
            };
            scheduled += 1;
            self.translation_state.turn_row_entries.insert(
                (sid_str.clone(), row_id.clone()),
                TurnRowTranslationEntry {
                    session_id: sid_str.clone(),
                    turn_id: turn_id.clone(),
                    row_id: row_id.clone(),
                    row_sequence,
                    target_locale,
                    state: TurnRowTranslationState::Loading,
                },
            );

            let backend = backend.clone();
            let authority_generation = self.authority_generation;
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                backend.management().helper_complete(request).await
            });
            cx.spawn_in(window, async move |entity, cx| {
                let outcome = runner.await;
                let _ = entity.update_in(cx, |this, _window, cx| {
                    if this.authority_generation != authority_generation {
                        return;
                    }
                    let key = (sid_str.clone(), row_id.clone());
                    match outcome {
                        Ok(Ok(completion)) => {
                            match parse_translation_reply(&completion.text, &body, true) {
                                TranslationOutcome::SameLanguage => {
                                    this.translation_state.turn_row_entries.remove(&key);
                                }
                                TranslationOutcome::Translated(translated_md) => {
                                    if let Some(entry) =
                                        this.translation_state.turn_row_entries.get_mut(&key)
                                    {
                                        entry.state = TurnRowTranslationState::Ready(Arc::from(
                                            translated_md,
                                        ));
                                    }
                                }
                            }
                        }
                        Ok(Err(error)) => {
                            if let Some(entry) =
                                this.translation_state.turn_row_entries.get_mut(&key)
                            {
                                entry.state = TurnRowTranslationState::Error(
                                    locale::localize_error_message(&error.message),
                                );
                            }
                        }
                        Err(error) => {
                            if let Some(entry) =
                                this.translation_state.turn_row_entries.get_mut(&key)
                            {
                                entry.state = TurnRowTranslationState::Error(format!(
                                    "Translation failed: {error}"
                                ));
                            }
                        }
                    }
                    this.notify_timeline_surface_views_only(cx);
                    cx.notify();
                });
            })
            .detach();
        }

        if scheduled == 0 {
            hint_layer::push(
                window,
                hint_notification(
                    NotificationType::Info,
                    locale::text(
                        "This turn is already in your current language",
                        "本轮文本已是当前界面语言，无需翻译",
                        "本輪文字已是目前的介面語言，無需翻譯",
                    ),
                )
                .autohide(true),
                cx,
            );
            return;
        }

        self.notify_timeline_surface_views_only(cx);
        cx.notify();
    }

    /// Renders an inline turn translation directly beneath a message's original
    /// text content (preserving inline code spans and Markdown structure).
    pub(super) fn render_row_inline_translation(
        &mut self,
        row_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.rendering_child_agent_timeline() {
            return None;
        }
        let session_id = self.timeline.session_id.as_ref()?.as_str().to_string();
        let entry = self
            .translation_state
            .turn_row_translation(&session_id, row_id)?
            .clone();

        match entry.state {
            TurnRowTranslationState::Loading => Some(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .mt_2()
                    .items_center()
                    .gap_1p5()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(Spinner::status_indicator().with_size(gpui_component::Size::XSmall))
                    .child(locale::text("Translating", "正在翻译", "正在翻譯"))
                    .into_any_element(),
            ),
            TurnRowTranslationState::Ready(translated_md) => {
                let surface_id = format!("turn-translation:{row_id}");
                let markdown_entity = cx.weak_entity();
                let image_plugin = self.session_image_plugin(markdown_entity.clone());
                let token_plugin = self.inline_token_markdown_plugin(
                    markdown_entity.clone(),
                    Arc::new(BTreeMap::new()),
                    None,
                    cx,
                );
                let state = self.markdown_text_state(&surface_id, &translated_md, None, false, cx);
                let text_view = session_markdown_text_view(
                    &state,
                    MarkdownPresentation::Thought,
                    cx,
                    image_plugin,
                    Some(token_plugin),
                    None,
                    move |url, _, window, cx| {
                        let _ = markdown_entity
                            .update(cx, |this, cx| this.open_markdown_link(url, "", window, cx));
                    },
                );
                Some(
                    div()
                        .w_full()
                        .min_w_0()
                        .mt_2()
                        .child(text_view)
                        .into_any_element(),
                )
            }
            TurnRowTranslationState::Error(error) => Some(
                div()
                    .w_full()
                    .min_w_0()
                    .mt_1p5()
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .child(error)
                    .into_any_element(),
            ),
        }
    }

    /// Builds a zero-layout underline overlay for any selection translations
    /// attached to `surface_key` in the currently borrowed session view.
    pub(super) fn render_surface_translation_underlines(
        &self,
        surface_key: &str,
        text_state: &Entity<TextViewState>,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if self.rendering_child_agent_timeline() {
            return None;
        }
        let session_id = self.timeline.session_id.as_ref()?.as_str();
        let entries = self
            .translation_state
            .selection_entries_for_surface(session_id, surface_key);
        if entries.is_empty() {
            return None;
        }
        let prepared_source = self
            .markdown_text_states
            .get(surface_key)?
            .prepared_source
            .clone();
        let entity = cx.weak_entity();
        Some(render_selection_underlines_overlay(
            text_state.clone(),
            prepared_source,
            entries,
            move |updates, cx| {
                let _ = entity.update(cx, |this, _| {
                    this.translation_state.update_painted_rects(updates);
                });
            },
        ))
    }

    /// Tracks pointer movement over underlined selection translations to open
    /// and dismiss the hover translation popover smoothly.
    pub(super) fn handle_translation_pointer_move(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.translation_state.selection_entries.is_empty() {
            return;
        }
        let reduced = motion::reduced_motion(cx);
        let (changed, needs_leave_timer) = self
            .translation_state
            .handle_pointer_move(position, reduced);
        if changed {
            self.notify_selection_translation_overlay(cx);
        }
        if needs_leave_timer {
            self.translation_leave_task = Some(cx.spawn_in(window, async move |entity, cx| {
                cx.background_executor()
                    .timer(TRANSLATION_POPOVER_LEAVE_GRACE + Duration::from_millis(10))
                    .await;
                let _ = entity.update(cx, |this, cx| {
                    this.translation_leave_task = None;
                    let reduced = motion::reduced_motion(cx);
                    if this.translation_state.flush_pending_leave(reduced) {
                        this.notify_selection_translation_overlay(cx);
                    }
                });
            }));
        }
    }

    /// Renders the floating hover popover for an underlined selection
    /// translation inside [`SelectionTranslationOverlayView`], scheduling
    /// animation frames solely on that overlay boundary.
    fn render_translation_hover_overlay(
        &mut self,
        overlay_weak: WeakEntity<SelectionTranslationOverlayView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (entry_id, anchor_rect, progress, animating) =
            self.translation_state.hover.sample_and_advance()?;
        if animating {
            window.on_next_frame(move |_, cx| {
                let _ = overlay_weak.update(cx, |_, cx| cx.notify());
            });
        }
        let entry = self
            .translation_state
            .selection_entries
            .get(&entry_id)?
            .clone();
        let dismiss_session_id = entry.session_id.clone();
        let viewport = window.viewport_size();
        let bounds_entity = cx.weak_entity();
        let dismiss_entity = cx.weak_entity();
        Some(render_translation_hover_popover(
            &entry,
            anchor_rect,
            progress,
            viewport,
            move |bounds, cx| {
                let _ = bounds_entity.update(cx, |this, _| {
                    this.translation_state.hover.set_popover_bounds(bounds);
                });
            },
            move |id, _window, cx| {
                let session_id = dismiss_session_id.clone();
                let _ = dismiss_entity.update(cx, |this, cx| {
                    let reduced = motion::reduced_motion(cx);
                    this.translation_state.remove_selection(id, reduced);
                    this.notify_translation_surface_views(&session_id, cx);
                    this.notify_selection_translation_overlay(cx);
                });
            },
            cx,
        ))
    }
}

pub(super) fn is_conversation_selection_surface_key(key: &str) -> bool {
    key.starts_with("markdown:")
        || key.starts_with("markdown-chunk:")
        || key.starts_with("user-message-text:")
        || key.starts_with("turn-translation:")
        || key.starts_with("thought:")
        || key.starts_with("reasoning-")
}
