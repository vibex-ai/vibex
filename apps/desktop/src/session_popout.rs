//! Standalone pop-out session windows for Project and Bot conversations.
//!
//! Hovering the top-right corner of an active Project or Bot conversation reveals
//! a subtle "Pop out session" icon button. Clicking it detaches that conversation
//! into an independent resizable mini-window with its own always-on-top pin toggle
//! and one-click dock-back back into the main Vibex workbench window.

use std::{
    cell::Cell,
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    hash::{Hash as _, Hasher as _},
    rc::Rc,
    sync::Arc,
};

use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Bounds, Context, ElementId, Entity,
    ExternalPaths, FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, ParentElement as _, Render, StatefulInteractiveElement as _, StyleRefinement,
    Styled as _, Task, WeakEntity, Window, WindowBounds, WindowDecorations, WindowId, WindowKind,
    WindowOptions, div, point, prelude::FluentBuilder as _, px, size,
};
use gpui_component::{
    ActiveTheme as _, Icon, Root, Sizable as _, StyledExt as _, TitleBar,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use vibex_core::{
    AgentSession, AgentSessionState, BotExpressionState, BotId, TimelineItem, TimelinePayload,
    VibexSessionId,
};

use super::{
    SessionView, VibexWorkbench, bot_nsh_host::BotPopoutNshState, bot_wiring::BotSpaceTarget,
    release_application_id, window_icon,
};
use crate::{locale, theme};

const POPOUT_DEFAULT_WIDTH_PX: f32 = 520.0;
const POPOUT_DEFAULT_HEIGHT_PX: f32 = 680.0;
const POPOUT_MIN_WIDTH_PX: f32 = 380.0;
const POPOUT_MIN_HEIGHT_PX: f32 = 440.0;
const POPOUT_CASCADE_STEP_PX: f32 = 26.0;
const POPOUT_CASCADE_SLOTS: usize = 6;

/// Identifies one conversation that can be popped out into a standalone window.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum SessionPopoutTarget {
    /// A Project session (conversation timeline + composer, or terminal mode).
    ProjectSession(VibexSessionId),
    /// A Direct Bot conversation pinned to a specific Bot and optional topic session.
    BotDirect {
        bot_id: BotId,
        session_id: Option<VibexSessionId>,
    },
    /// A Multi-Bot Group Room conversation.
    BotRoom { room_id: String },
    /// A Peer-linked external Bot direct conversation.
    BotPeer { instance_id: String, bot_id: BotId },
}

impl SessionPopoutTarget {
    pub(crate) fn is_bot(&self) -> bool {
        !matches!(self, Self::ProjectSession(_))
    }

    pub(crate) fn project_session_id(&self) -> Option<&VibexSessionId> {
        match self {
            Self::ProjectSession(sid) => Some(sid),
            _ => None,
        }
    }

    pub(crate) fn bot_room_id(&self) -> Option<&str> {
        match self {
            Self::BotRoom { room_id } => Some(room_id.as_str()),
            _ => None,
        }
    }

    pub(crate) fn bot_peer_key(&self) -> Option<(&str, &BotId)> {
        match self {
            Self::BotPeer {
                instance_id,
                bot_id,
            } => Some((instance_id.as_str(), bot_id)),
            _ => None,
        }
    }

    pub(crate) fn stable_key(&self) -> String {
        match self {
            Self::ProjectSession(sid) => format!("project:{}", sid.as_str()),
            Self::BotDirect {
                bot_id,
                session_id: Some(sid),
            } => format!("bot:{}:{}", bot_id.as_str(), sid.as_str()),
            Self::BotDirect {
                bot_id,
                session_id: None,
            } => format!("bot:{}", bot_id.as_str()),
            Self::BotRoom { room_id } => format!("room:{room_id}"),
            Self::BotPeer {
                instance_id,
                bot_id,
            } => format!("peer:{instance_id}:{}", bot_id.as_str()),
        }
    }
}

struct PopoutWindowEntry {
    handle: AnyWindowHandle,
    host_view: Entity<SessionPopoutWindow>,
}

/// Workbench-owned registry of open standalone session pop-out windows and their
/// isolated hover-reveal triggers.
pub(crate) struct SessionPopoutManager {
    /// Targets currently popped out (or mid-open), kept synchronously in sync
    /// so the main window immediately swaps to the placeholder card with zero
    /// dual-window mounting overlap.
    active_targets: HashSet<SessionPopoutTarget>,
    windows: HashMap<SessionPopoutTarget, PopoutWindowEntry>,
    opening: HashMap<SessionPopoutTarget, Task<()>>,
    closing_window_id: Rc<Cell<Option<WindowId>>>,
    corner_triggers: HashMap<String, Entity<ProjectPopoutCornerTrigger>>,
    next_cascade_slot: usize,
}

impl SessionPopoutManager {
    pub(crate) fn new() -> Self {
        Self {
            active_targets: HashSet::new(),
            windows: HashMap::new(),
            opening: HashMap::new(),
            closing_window_id: Rc::new(Cell::new(None)),
            corner_triggers: HashMap::new(),
            next_cascade_slot: 0,
        }
    }

    pub(crate) fn has_any(&self) -> bool {
        !self.active_targets.is_empty()
    }

    pub(crate) fn has_bot_popouts(&self) -> bool {
        self.active_targets.iter().any(SessionPopoutTarget::is_bot)
    }

    pub(crate) fn is_open(&self, target: &SessionPopoutTarget) -> bool {
        self.active_targets.contains(target)
    }

    pub(crate) fn is_project_session_open(&self, session_id: &VibexSessionId) -> bool {
        self.active_targets
            .contains(&SessionPopoutTarget::ProjectSession(session_id.clone()))
    }

    pub(crate) fn has_bot_room(&self, room_id: &str) -> bool {
        self.active_targets
            .iter()
            .any(|target| target.bot_room_id() == Some(room_id))
    }

    pub(crate) fn has_bot_peer(&self, instance_id: &str, bot_id: &BotId) -> bool {
        self.active_targets
            .iter()
            .any(|target| target.bot_peer_key() == Some((instance_id, bot_id)))
    }

    pub(crate) fn popped_out_project_session_ids(&self) -> Vec<String> {
        self.active_targets
            .iter()
            .filter_map(|target| {
                target
                    .project_session_id()
                    .map(|id| id.as_str().to_string())
            })
            .collect()
    }

    pub(crate) fn popped_out_room_ids(&self) -> Vec<String> {
        self.active_targets
            .iter()
            .filter_map(|target| target.bot_room_id().map(str::to_string))
            .collect()
    }

    pub(crate) fn popped_out_peer_targets(&self) -> Vec<(String, BotId)> {
        self.active_targets
            .iter()
            .filter_map(|target| {
                target
                    .bot_peer_key()
                    .map(|(iid, bid)| (iid.to_string(), bid.clone()))
            })
            .collect()
    }

    /// Returns all session IDs (Project sessions and Direct Bot sessions) that
    /// must remain pinned in `session_views` so their pop-out windows stay live.
    pub(crate) fn pinned_session_ids(
        &self,
        bot_shell: &super::bot_wiring::BotShellState,
    ) -> Vec<String> {
        let mut ids = Vec::new();
        for target in &self.active_targets {
            match target {
                SessionPopoutTarget::ProjectSession(sid) => {
                    ids.push(sid.as_str().to_string());
                }
                SessionPopoutTarget::BotDirect { bot_id, session_id } => {
                    if let Some(sid) = session_id
                        .clone()
                        .or_else(|| bot_shell.active_session_id_for_bot(bot_id))
                    {
                        ids.push(sid.as_str().to_string());
                    }
                }
                SessionPopoutTarget::BotRoom { .. } | SessionPopoutTarget::BotPeer { .. } => {}
            }
        }
        ids
    }

    pub(crate) fn notify_all_host_views(&self, cx: &mut App) {
        for entry in self.windows.values() {
            entry.host_view.update(cx, |view, cx| {
                view.invalidate_observation_cache();
                cx.notify();
            });
        }
    }

    pub(crate) fn notify_bot_host_views(&self, cx: &mut App) {
        for (target, entry) in &self.windows {
            if target.is_bot() {
                entry.host_view.update(cx, |view, cx| {
                    view.invalidate_observation_cache();
                    cx.notify();
                });
            }
        }
    }

    fn take_cascade_offset_px(&mut self) -> f32 {
        let slot = self.next_cascade_slot % POPOUT_CASCADE_SLOTS;
        self.next_cascade_slot = self.next_cascade_slot.wrapping_add(1);
        (slot as f32) * POPOUT_CASCADE_STEP_PX
    }

    fn target_for_window_id(&self, window_id: WindowId) -> Option<SessionPopoutTarget> {
        self.windows
            .iter()
            .find(|(_, entry)| entry.handle.window_id() == window_id)
            .map(|(target, _)| target.clone())
    }

    fn rekey_bot_direct_topic(
        &mut self,
        old_target: &SessionPopoutTarget,
        new_target: SessionPopoutTarget,
        cx: &mut App,
    ) {
        if old_target == &new_target {
            return;
        }
        if self.active_targets.contains(&new_target) {
            return;
        }
        if let Some(entry) = self.windows.remove(old_target) {
            self.active_targets.remove(old_target);
            self.active_targets.insert(new_target.clone());
            entry.host_view.update(cx, |view, cx| {
                view.target = new_target.clone();
                view.invalidate_observation_cache();
                cx.notify();
            });
            self.windows.insert(new_target, entry);
        }
    }
}

/// Tiny isolated hover sensor mounted in the top-right corner of a Project
/// conversation pane. Keeping hover state on its own entity ensures moving the
/// pointer across the corner never invalidates `VibexWorkbench` or the cached
/// timeline list.
pub(crate) struct ProjectPopoutCornerTrigger {
    workbench: WeakEntity<VibexWorkbench>,
    session_id: VibexSessionId,
    hovered: bool,
}

impl ProjectPopoutCornerTrigger {
    fn new(workbench: WeakEntity<VibexWorkbench>, session_id: VibexSessionId) -> Self {
        Self {
            workbench,
            session_id,
            hovered: false,
        }
    }
}

impl Render for ProjectPopoutCornerTrigger {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sid_key = self.session_id.as_str().to_string();
        let hovered = self.hovered;
        let theme = cx.theme();
        div()
            .id(ElementId::Name(
                format!("project-popout-corner-{sid_key}").into(),
            ))
            .absolute()
            .top(px(8.0))
            .right(px(14.0))
            .w(px(56.0))
            .h(px(44.0))
            .flex()
            .items_start()
            .justify_end()
            .pt(px(2.0))
            .on_hover(cx.listener(|this, is_hovered, _, cx| {
                if this.hovered != *is_hovered {
                    this.hovered = *is_hovered;
                    cx.notify();
                }
            }))
            .when(hovered, |el| {
                el.child(
                    div()
                        .rounded_md()
                        .bg(theme.secondary)
                        .overflow_hidden()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            Button::new(ElementId::Name(
                                format!("project-popout-btn-{sid_key}").into(),
                            ))
                            .xsmall()
                            .ghost()
                            .compact()
                            .size(px(28.0))
                            .icon(
                                Icon::default()
                                    .path("icons/vibex/popout-window.svg")
                                    .size(px(14.0)),
                            )
                            .tooltip(locale::text("Pop out session", "弹出会话", "彈出會話"))
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.hovered = false;
                                    cx.notify();
                                    let session_id = this.session_id.clone();
                                    if let Some(workbench) = this.workbench.upgrade() {
                                        workbench.update(cx, |wb, cx| {
                                            wb.pop_out_project_session(
                                                session_id,
                                                Some(window.window_handle()),
                                                cx,
                                            );
                                        });
                                    }
                                },
                            )),
                        ),
                )
            })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PopoutStatusTone {
    Running,
    Attention,
    Error,
    Idle,
}

struct PopoutHeaderMeta {
    title: String,
    subtitle: Option<String>,
    status_tone: PopoutStatusTone,
    is_bot: bool,
}

/// Root view hosted inside each standalone session pop-out window.
pub(crate) struct SessionPopoutWindow {
    workbench: WeakEntity<VibexWorkbench>,
    target: SessionPopoutTarget,
    always_on_top: bool,
    closing: bool,
    window_title: String,
    focus_handle: FocusHandle,
    bot_nsh_state: Option<BotPopoutNshState>,
    last_observed_digest: u64,
}

impl Focusable for SessionPopoutWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl SessionPopoutWindow {
    fn new(
        workbench: Entity<VibexWorkbench>,
        target: SessionPopoutTarget,
        window_title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        cx.observe(&workbench, |this, workbench, cx| {
            let next_digest = workbench
                .read(cx)
                .popout_observation_digest(&this.target, cx);
            if next_digest != this.last_observed_digest {
                this.last_observed_digest = next_digest;
                cx.notify();
            }
        })
        .detach();
        let bot_nsh_state = if target.is_bot() {
            Some(workbench.update(cx, |wb, cx| {
                wb.create_bot_popout_nsh_state(&target, window, cx)
            }))
        } else {
            None
        };
        let last_observed_digest = workbench.read(cx).popout_observation_digest(&target, cx);
        window.defer(cx, {
            let focus_handle = focus_handle.clone();
            move |window, cx| {
                if window.focused(cx).is_none() {
                    focus_handle.focus(window, cx);
                }
            }
        });
        Self {
            workbench: workbench.downgrade(),
            target,
            always_on_top: false,
            closing: false,
            window_title,
            focus_handle,
            bot_nsh_state,
            last_observed_digest,
        }
    }

    fn invalidate_observation_cache(&mut self) {
        self.last_observed_digest = self.last_observed_digest.wrapping_add(1);
        if let Some(state) = self.bot_nsh_state.as_mut() {
            state.last_snapshot_digest = None;
        }
    }

    fn toggle_always_on_top(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.always_on_top = !self.always_on_top;
        apply_window_always_on_top(window, self.always_on_top, &self.window_title, cx);
        cx.notify();
    }

    fn request_dock_back(&mut self, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        self.closing = true;
        cx.notify();
        let target = self.target.clone();
        let workbench = self.workbench.clone();
        // Defer so `SessionPopoutWindow` and its `Window` borrow finish
        // unwinding before `dock_session_popout` calls `window.remove_window()`.
        cx.defer(move |cx| {
            if let Some(workbench) = workbench.upgrade() {
                workbench.update(cx, |wb, cx| {
                    wb.dock_session_popout(&target, cx);
                });
            }
        });
    }
}

impl Render for SessionPopoutWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(workbench) = self.workbench.upgrade() else {
            return v_flex()
                .size_full()
                .bg(cx.theme().background)
                .into_any_element();
        };
        if self.closing || !workbench.read(cx).session_popouts.is_open(&self.target) {
            return v_flex()
                .size_full()
                .bg(cx.theme().background)
                .into_any_element();
        }

        let header = workbench.read(cx).resolve_popout_header_meta(&self.target);
        let desired_os_title = format!("{} — Vibex", header.title);
        if self.window_title != desired_os_title {
            self.window_title = desired_os_title.clone();
            window.set_window_title(&desired_os_title);
        }

        let body: AnyElement = match &self.target {
            SessionPopoutTarget::ProjectSession(session_id) => {
                let sid = session_id.clone();
                let owner = cx.entity_id();
                let rendered = crate::motion::with_hover_owner(owner, || {
                    workbench.update(cx, |wb, cx| {
                        wb.render_popout_project_session_body(&sid, window, cx)
                    })
                });
                crate::motion::schedule_hover_frames_for(owner, window);
                rendered
            }
            bot_target => {
                let target_clone = bot_target.clone();
                let snapshot_digest = workbench
                    .read(cx)
                    .popout_observation_digest(&target_clone, cx);
                let app_view = if let Some(state) = self.bot_nsh_state.as_mut() {
                    workbench.update(cx, |wb, cx| {
                        wb.sync_bot_popout_nsh_state(
                            &target_clone,
                            state,
                            snapshot_digest,
                            window,
                            cx,
                        );
                    });
                    state.app_view.clone()
                } else {
                    let state = workbench.update(cx, |wb, cx| {
                        wb.create_bot_popout_nsh_state(&target_clone, window, cx)
                    });
                    let view = state.app_view.clone();
                    self.bot_nsh_state = Some(state);
                    view
                };
                let wb_paste = self.workbench.clone();
                let target_paste = target_clone.clone();
                let wb_drop = self.workbench.clone();
                let target_drop = target_clone;
                div()
                    .relative()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .capture_key_down(move |event: &KeyDownEvent, _window, cx| {
                        let mods = &event.keystroke.modifiers;
                        let primary_mod = mods.platform || mods.control;
                        if primary_mod
                            && !mods.alt
                            && !mods.shift
                            && event.keystroke.key.eq_ignore_ascii_case("v")
                            && let Some(wb) = wb_paste.upgrade()
                        {
                            let handled = wb.update(cx, |wb, cx| {
                                let Some(scope_key) =
                                    wb.bot_composer_scope_key_for_popout(&target_paste)
                                else {
                                    return false;
                                };
                                if wb.paste_bot_composer_clipboard(&scope_key, cx) {
                                    cx.notify();
                                    true
                                } else {
                                    false
                                }
                            });
                            if handled {
                                cx.stop_propagation();
                            }
                        }
                    })
                    .on_drop(move |paths: &ExternalPaths, _window, cx| {
                        if let Some(wb) = wb_drop.upgrade() {
                            wb.update(cx, |wb, cx| {
                                if let Some(scope_key) =
                                    wb.bot_composer_scope_key_for_popout(&target_drop)
                                {
                                    let mut staged = false;
                                    for path in paths.paths() {
                                        staged |=
                                            wb.stage_bot_composer_path(&scope_key, path, None);
                                    }
                                    if staged {
                                        cx.notify();
                                    }
                                }
                            });
                        }
                    })
                    .child(app_view.cached(StyleRefinement::default().size_full()))
                    .into_any_element()
            }
        };

        let theme = cx.theme();
        let status_dot_color = match header.status_tone {
            PopoutStatusTone::Running => theme.success,
            PopoutStatusTone::Attention => theme.warning,
            PopoutStatusTone::Error => theme.danger,
            PopoutStatusTone::Idle => theme.muted_foreground.opacity(0.55),
        };
        let pinned = self.always_on_top;
        let pin_icon = if pinned {
            Icon::default()
                .path("icons/vibex/pin-filled.svg")
                .size(px(13.0))
                .text_color(theme.primary)
        } else {
            Icon::default().path("icons/vibex/pin.svg").size(px(13.0))
        };
        let pin_tooltip = if pinned {
            locale::text("Unpin from top", "取消置顶", "取消置頂")
        } else {
            locale::text("Pin on top", "置顶固定", "置頂固定")
        };
        let dock_tooltip = locale::text("Dock back to main window", "嵌回主窗口", "嵌回主視窗");

        let titlebar = TitleBar::new().child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .px_2()
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex_none()
                                .size(px(7.0))
                                .rounded_full()
                                .bg(status_dot_color),
                        )
                        .child(
                            Icon::default()
                                .path(if header.is_bot {
                                    "icons/vibex/bot-circle-fill.svg"
                                } else {
                                    "icons/vibex/message-square.svg"
                                })
                                .size(px(13.0))
                                .text_color(theme.muted_foreground),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_medium()
                                .text_color(theme.foreground)
                                .child(header.title),
                        )
                        .when_some(header.subtitle, |row, subtitle| {
                            row.child(
                                div()
                                    .flex_shrink(1.0)
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("· {subtitle}")),
                            )
                        }),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap(px(2.0))
                        .pr_1()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            Button::new("session-popout-pin")
                                .xsmall()
                                .compact()
                                .when(pinned, Button::secondary)
                                .when(!pinned, Button::ghost)
                                .icon(pin_icon)
                                .tooltip(pin_tooltip)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_always_on_top(window, cx);
                                })),
                        )
                        .child(
                            Button::new("session-popout-dock")
                                .xsmall()
                                .compact()
                                .ghost()
                                .icon(
                                    Icon::default()
                                        .path("icons/vibex/dock-back.svg")
                                        .size(px(13.5)),
                                )
                                .tooltip(dock_tooltip)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.request_dock_back(cx);
                                })),
                        ),
                ),
        );

        self.last_observed_digest = workbench
            .read(cx)
            .popout_observation_digest(&self.target, cx);

        v_flex()
            .id("session-popout-window")
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(theme.background)
            .text_color(theme.foreground)
            .track_focus(&self.focus_handle)
            .child(titlebar)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(body),
            )
            .into_any_element()
    }
}

impl VibexWorkbench {
    /// Returns the hover-revealed top-right pop-out corner trigger for a Project
    /// conversation pane, reusing a per-session entity so hovering never redraws
    /// the main workbench.
    pub(in crate::app) fn render_project_popout_corner_trigger(
        &mut self,
        session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.is_side_chat_session_id(session_id.as_str())
            || self.session_popouts.is_project_session_open(session_id)
        {
            return None;
        }
        let key = session_id.as_str().to_string();
        let trigger = if let Some(existing) = self.session_popouts.corner_triggers.get(&key) {
            existing.clone()
        } else {
            let weak_wb = cx.weak_entity();
            let sid = session_id.clone();
            let entity = cx.new(|_| ProjectPopoutCornerTrigger::new(weak_wb, sid));
            self.session_popouts
                .corner_triggers
                .insert(key, entity.clone());
            entity
        };
        Some(trigger.into_any_element())
    }

    /// Resolves the active Bot conversation target currently displayed in the
    /// main workbench's Bot stage, if it represents a pop-out-capable chat.
    pub(in crate::app) fn current_bot_space_popout_target(&self) -> Option<SessionPopoutTarget> {
        if self.bot_shell.nsh_subview.is_some() {
            return None;
        }
        match self.bot_shell.space_target.as_ref()? {
            BotSpaceTarget::Bot(bot_id) => Some(SessionPopoutTarget::BotDirect {
                bot_id: bot_id.clone(),
                session_id: self.bot_shell.active_session_id_for_bot(bot_id),
            }),
            BotSpaceTarget::Room(room_id) => Some(SessionPopoutTarget::BotRoom {
                room_id: room_id.clone(),
            }),
            BotSpaceTarget::PeerBot {
                instance_id,
                bot_id,
            } => Some(SessionPopoutTarget::BotPeer {
                instance_id: instance_id.clone(),
                bot_id: bot_id.clone(),
            }),
            BotSpaceTarget::NewGroup => None,
        }
    }

    /// Renders a calm placeholder in the main workbench whenever the currently
    /// viewed session is open inside a standalone pop-out window.
    pub(in crate::app) fn render_popped_out_session_placeholder(
        &self,
        target: SessionPopoutTarget,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let meta = self.resolve_popout_header_meta(&target);
        let theme = cx.theme();
        let focus_target = target.clone();
        let dock_target = target.clone();
        let id_suffix = target.stable_key();
        v_flex()
            .id(ElementId::Name(
                format!("popped-out-placeholder-{id_suffix}").into(),
            ))
            .size_full()
            .min_w_0()
            .min_h_0()
            .items_center()
            .justify_center()
            .px_6()
            .when(!self.is_floating_sheets_style(), |el| {
                el.bg(theme.background)
            })
            .child(
                v_flex()
                    .max_w(px(380.0))
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .size(px(44.0))
                            .rounded_xl()
                            .bg(theme.secondary)
                            .border_1()
                            .border_color(theme.border)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::default()
                                    .path("icons/vibex/popout-window.svg")
                                    .size(px(20.0))
                                    .text_color(theme.foreground),
                            ),
                    )
                    .child(
                        v_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .text_base()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .text_center()
                                    .child(meta.title),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .text_center()
                                    .child(locale::text(
                                        "This session is open in a floating pop-out window.",
                                        "此会话已在独立小窗中打开。",
                                        "此會話已在獨立小窗中開啟。",
                                    )),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .pt_1()
                            .child(
                                Button::new(ElementId::Name(
                                    format!("popout-placeholder-focus-{id_suffix}").into(),
                                ))
                                .small()
                                .primary()
                                .icon(
                                    Icon::default()
                                        .path("icons/vibex/popout-window.svg")
                                        .size(px(13.5)),
                                )
                                .label(locale::text("Focus window", "聚焦小窗", "聚焦小窗"))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.focus_session_popout(&focus_target, cx);
                                    },
                                )),
                            )
                            .child(
                                Button::new(ElementId::Name(
                                    format!("popout-placeholder-dock-{id_suffix}").into(),
                                ))
                                .small()
                                .secondary()
                                .icon(
                                    Icon::default()
                                        .path("icons/vibex/dock-back.svg")
                                        .size(px(13.5)),
                                )
                                .label(locale::text("Dock back", "嵌回主窗口", "嵌回主視窗"))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.dock_session_popout(&dock_target, cx);
                                    },
                                )),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// Pops a Project session out into its own standalone mini-window.
    pub(in crate::app) fn pop_out_project_session(
        &mut self,
        session_id: VibexSessionId,
        origin_window: Option<AnyWindowHandle>,
        cx: &mut Context<Self>,
    ) {
        let target = SessionPopoutTarget::ProjectSession(session_id.clone());
        if self.focus_session_popout(&target, cx) {
            return;
        }
        if self.session_popouts.opening.contains_key(&target) {
            return;
        }
        if self.registered_session(session_id.as_str()).is_none() {
            return;
        }
        let _ = self.ensure_session_view(&session_id);
        self.prepare_project_session_for_window_handoff(&session_id, cx);
        if self.session_view_needs_load(&session_id) {
            self.ensure_session_group_view_loaded(&session_id, cx);
        }
        self.open_session_popout_window(target, origin_window, cx);
    }

    /// Pops a Bot conversation (Direct Bot, Multi-Bot Group Room, or Peer Bot)
    /// out into its own standalone mini-window.
    pub(in crate::app) fn pop_out_bot_session(
        &mut self,
        target: SessionPopoutTarget,
        cx: &mut Context<Self>,
    ) {
        if self.focus_session_popout(&target, cx) {
            return;
        }
        if self.session_popouts.opening.contains_key(&target) {
            return;
        }
        match &target {
            SessionPopoutTarget::BotDirect { bot_id, session_id } => {
                if let Some(sid) = session_id
                    .clone()
                    .or_else(|| self.bot_shell.active_session_id_for_bot(bot_id))
                {
                    let _ = self.ensure_session_view(&sid);
                    if self.session_view_needs_load(&sid) {
                        self.ensure_session_group_view_loaded(&sid, cx);
                    }
                }
            }
            SessionPopoutTarget::BotRoom { room_id } => {
                if !self.bot_shell.room_messages_cache.contains_key(room_id) {
                    self.refresh_bot_room_messages(room_id.clone(), cx);
                }
            }
            SessionPopoutTarget::BotPeer {
                instance_id,
                bot_id,
            } => {
                if !self
                    .bot_shell
                    .peer_direct_messages_cache
                    .contains_key(&(instance_id.clone(), bot_id.clone()))
                {
                    self.refresh_peer_direct_messages(instance_id.clone(), bot_id.clone(), cx);
                }
            }
            SessionPopoutTarget::ProjectSession(_) => return,
        }
        let origin_window = self.window_handle;
        self.open_session_popout_window(target, origin_window, cx);
    }

    fn open_session_popout_window(
        &mut self,
        target: SessionPopoutTarget,
        _origin_window: Option<AnyWindowHandle>,
        cx: &mut Context<Self>,
    ) {
        // Record the target before opening so the main window immediately swaps
        // to the placeholder card and never dual-mounts the same session view.
        self.session_popouts.active_targets.insert(target.clone());
        self.sync_agent_streaming_surface_visibility();
        cx.notify();

        let header = self.resolve_popout_header_meta(&target);
        let window_title = format!("{} — Vibex", header.title);
        let offset = self.session_popouts.take_cascade_offset_px();
        let base_bounds = Bounds::centered(
            None,
            size(px(POPOUT_DEFAULT_WIDTH_PX), px(POPOUT_DEFAULT_HEIGHT_PX)),
            cx,
        );
        let staggered_bounds = Bounds::new(
            point(
                base_bounds.origin.x + px(offset),
                base_bounds.origin.y + px(offset),
            ),
            base_bounds.size,
        );
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(staggered_bounds)),
            kind: WindowKind::Normal,
            titlebar: Some(crate::titled_titlebar(window_title.clone())),
            window_decorations: Some(WindowDecorations::Client),
            window_min_size: Some(size(px(POPOUT_MIN_WIDTH_PX), px(POPOUT_MIN_HEIGHT_PX))),
            app_id: release_application_id().ok().map(str::to_string),
            icon: window_icon().ok(),
            ..Default::default()
        };

        let workbench = cx.entity();
        let appearance = self.ui_state.appearance.clone();
        let backdrop = self.backdrop();
        let target_for_window = target.clone();
        let title_for_window = window_title.clone();
        let host_slot: Rc<std::cell::RefCell<Option<Entity<SessionPopoutWindow>>>> =
            Rc::new(std::cell::RefCell::new(None));
        let host_capture = host_slot.clone();

        let open_window = cx.open_window(options, move |window, cx| {
            theme::apply_appearance(&appearance, backdrop, Some(window), cx);
            let host = cx.new(|cx| {
                SessionPopoutWindow::new(workbench, target_for_window, title_for_window, window, cx)
            });
            *host_capture.borrow_mut() = Some(host.clone());
            cx.new(|cx| Root::new(host, window, cx))
        });

        let target_key = target.clone();
        let task = cx.spawn(async move |this, cx| {
            let opened = open_window.await;
            let host_view = host_slot.borrow_mut().take();
            let mut handle_to_activate: Option<AnyWindowHandle> = None;
            let mut handle_to_remove: Option<AnyWindowHandle> = None;
            let _ = this.update(cx, |wb, cx| {
                wb.session_popouts.opening.remove(&target_key);
                match (opened, host_view) {
                    (Ok(handle), Some(host_view)) => {
                        let any_handle: AnyWindowHandle = handle.into();
                        wb.session_popouts.windows.insert(
                            target_key.clone(),
                            PopoutWindowEntry {
                                handle: any_handle,
                                host_view,
                            },
                        );
                        handle_to_activate = Some(any_handle);
                    }
                    (Err(error), _) => {
                        eprintln!("failed to open Vibex session pop-out window: {error}");
                        wb.session_popouts.active_targets.remove(&target_key);
                    }
                    (Ok(handle), None) => {
                        handle_to_remove = Some(handle.into());
                        wb.session_popouts.active_targets.remove(&target_key);
                    }
                }
                wb.sync_agent_streaming_surface_visibility();
                cx.notify();
            });
            // Perform OS window activation/removal strictly outside `VibexWorkbench`'s
            // entity borrow so synchronous platform activation callbacks never re-enter
            // `VibexWorkbench::update`.
            cx.update(|cx| {
                if let Some(handle) = handle_to_activate {
                    let _ = handle.update(cx, |_, window, _| window.activate_window());
                    cx.activate(true);
                } else if let Some(handle) = handle_to_remove {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                }
            });
        });
        self.session_popouts.opening.insert(target, task);
    }

    /// Raises an already-open pop-out window for `target` and returns `true` if
    /// one was found.
    pub(in crate::app) fn focus_session_popout(
        &mut self,
        target: &SessionPopoutTarget,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(handle) = self
            .session_popouts
            .windows
            .get(target)
            .map(|entry| entry.handle)
        else {
            return false;
        };
        if !cx.windows().contains(&handle) {
            // Stale window handle: drop it cleanly so a fresh window can open.
            self.session_popouts.windows.remove(target);
            self.session_popouts.active_targets.remove(target);
            self.sync_agent_streaming_surface_visibility();
            return false;
        }
        // Defer activation until `VibexWorkbench`'s lease ends so synchronous
        // main-window deactivation callbacks never re-enter `VibexWorkbench`.
        cx.defer(move |cx| {
            if handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
            {
                cx.activate(true);
            }
        });
        true
    }

    /// Closes the pop-out window for `target`, brings the main Vibex window to
    /// the foreground (restoring it from the system tray if hidden), and focuses
    /// that exact session inline.
    pub(in crate::app) fn dock_session_popout(
        &mut self,
        target: &SessionPopoutTarget,
        cx: &mut Context<Self>,
    ) {
        self.session_popouts.opening.remove(target);
        self.session_popouts.active_targets.remove(target);
        let popout_handle = self
            .session_popouts
            .windows
            .remove(target)
            .map(|entry| entry.handle);
        if let SessionPopoutTarget::ProjectSession(sid) = target {
            self.prepare_project_session_for_window_handoff(sid, cx);
        }
        self.sync_agent_streaming_surface_visibility();
        self.focus_popout_target_in_main_window(target, cx);
        cx.notify();

        let closing_guard = self.session_popouts.closing_window_id.clone();
        let main_handle = self.window_handle;
        let target_restore = target.clone();
        let weak_workbench = cx.weak_entity();
        // Run OS window close + main-window activation/restore strictly after
        // `VibexWorkbench`'s borrow ends: removing or activating a window can
        // synchronously fire `observe_window_activation` (which updates
        // `VibexWorkbench`), and `restore_main_window_and_run` runs inline when
        // the window is already visible.
        cx.defer(move |cx| {
            if let Some(handle) = popout_handle {
                closing_guard.set(Some(handle.window_id()));
                let _ = handle.update(cx, |_, window, _| window.remove_window());
                closing_guard.set(None);
            }
            if let Some(handle) = main_handle
                && handle
                    .update(cx, |_, window, _| window.activate_window())
                    .is_ok()
            {
                cx.activate(true);
            } else {
                if let Some(wb) = weak_workbench.upgrade() {
                    wb.update(cx, |wb, _| {
                        wb.window_handle = None;
                    });
                }
                let _ =
                    crate::system_tray::restore_main_window_and_run(cx, move |workbench, _, cx| {
                        workbench.update(cx, |wb, cx| {
                            wb.focus_popout_target_in_main_window(&target_restore, cx);
                        });
                    });
            }
        });
    }

    /// Handles an OS-initiated close of a session pop-out window. Releases the
    /// session back to the main window without stealing foreground focus.
    pub(in crate::app) fn handle_session_popout_window_closed(
        &mut self,
        window_id: WindowId,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.session_popouts.closing_window_id.get() == Some(window_id) {
            return true;
        }
        let Some(target) = self.session_popouts.target_for_window_id(window_id) else {
            return false;
        };
        self.session_popouts.windows.remove(&target);
        self.session_popouts.opening.remove(&target);
        self.session_popouts.active_targets.remove(&target);
        if let SessionPopoutTarget::ProjectSession(sid) = &target {
            self.prepare_project_session_for_window_handoff(sid, cx);
        }
        self.sync_agent_streaming_surface_visibility();
        cx.notify();
        true
    }

    /// Closes every open session pop-out window (called when the desktop process
    /// is explicitly quitting).
    pub(crate) fn close_all_session_popouts(&mut self, cx: &mut Context<Self>) {
        self.session_popouts.opening.clear();
        self.session_popouts.active_targets.clear();
        let handles: Vec<AnyWindowHandle> = self
            .session_popouts
            .windows
            .drain()
            .map(|(_, entry)| entry.handle)
            .collect();
        self.sync_agent_streaming_surface_visibility();
        if handles.is_empty() {
            return;
        }
        let closing_guard = self.session_popouts.closing_window_id.clone();
        cx.defer(move |cx| {
            for handle in handles {
                closing_guard.set(Some(handle.window_id()));
                let _ = handle.update(cx, |_, window, _| window.remove_window());
                closing_guard.set(None);
            }
        });
    }

    /// Re-targets a popped-out Direct Bot window when the user switches topics
    /// inside that pop-out window.
    pub(in crate::app) fn rekey_bot_popout_topic(
        &mut self,
        old_target: &SessionPopoutTarget,
        bot_id: BotId,
        session_id: VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let next_target = SessionPopoutTarget::BotDirect {
            bot_id,
            session_id: Some(session_id.clone()),
        };
        let _ = self.ensure_session_view(&session_id);
        if self.session_view_needs_load(&session_id) {
            self.ensure_session_group_view_loaded(&session_id, cx);
        }
        self.session_popouts
            .rekey_bot_direct_topic(old_target, next_target, cx);
    }

    fn focus_popout_target_in_main_window(
        &mut self,
        target: &SessionPopoutTarget,
        cx: &mut Context<Self>,
    ) {
        match target {
            SessionPopoutTarget::ProjectSession(session_id) => {
                if self.bot_shell.bot_mode {
                    self.exit_bot_mode(cx);
                }
                self.focus_session_from_notification(session_id.as_str(), cx);
            }
            SessionPopoutTarget::BotDirect { bot_id, session_id } => {
                if !self.bot_shell.bot_mode {
                    self.enter_bot_mode(cx);
                }
                if let Some(sid) = session_id {
                    self.select_bot_space_topic(bot_id.clone(), sid.clone(), cx);
                } else {
                    self.select_bot_space_bot(bot_id.clone(), cx);
                }
            }
            SessionPopoutTarget::BotRoom { room_id } => {
                if !self.bot_shell.bot_mode {
                    self.enter_bot_mode(cx);
                }
                self.select_bot_space_room(room_id.clone(), cx);
            }
            SessionPopoutTarget::BotPeer {
                instance_id,
                bot_id,
            } => {
                if !self.bot_shell.bot_mode {
                    self.enter_bot_mode(cx);
                }
                self.open_peer_bot_chat_from_nsh(instance_id.clone(), bot_id.clone(), cx);
            }
        }
    }

    fn session_view_needs_load(&self, session_id: &VibexSessionId) -> bool {
        if self.view_session_id.as_ref() == Some(session_id) {
            return self.timeline.session_id.as_ref() != Some(session_id);
        }
        self.session_views
            .get(session_id.as_str())
            .is_none_or(|view| view.timeline.session_id.as_ref() != Some(session_id))
    }

    /// Saves the composer draft and tears down window-bound textarea / retained
    /// view wrappers so moving a Project session between the main window and a
    /// pop-out window cleanly rebinds focus, subscriptions, and scroll layers.
    fn prepare_project_session_for_window_handoff(
        &mut self,
        session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        if self.session_view_exists(session_id) {
            self.with_session_view_for_render(Some(session_id), |this| {
                this.remember_composer_draft(cx);
                this.composer_input = None;
                this.composer_subscription = None;
                this.timeline_turn_views.clear();
                this.timeline_elapsed_duration_views.clear();
            });
        }
        self.timeline_surface_views.remove(session_id.as_str());
        self.composer_views.remove(session_id.as_str());
        self.turn_preview_rail_views.remove(session_id.as_str());
        if self.selected_session_id.as_ref() == Some(session_id) {
            self.timeline_view = None;
        }
    }

    /// Renders a live Project session (timeline + composer, or terminal PTY)
    /// inside its standalone pop-out window.
    fn render_popout_project_session_body(
        &mut self,
        session_id: &VibexSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(session) = self.registered_session(session_id.as_str()).cloned() else {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_2()
                .px_6()
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(locale::text(
                            "This session is no longer available.",
                            "此会话已不存在。",
                            "此會話已不存在。",
                        )),
                )
                .into_any_element();
        };
        if session.is_terminal() {
            return self.render_session_terminal_page_for_session(session, true, false, window, cx);
        }

        let pane_session_id = session_id.clone();
        self.with_session_view_for_render(Some(&pane_session_id), |this| {
            if this.timeline.session_id.as_ref() != Some(&pane_session_id) {
                this.agent_loading = true;
                this.ensure_session_group_view_loaded(&pane_session_id, cx);
                this.timeline.session_id = Some(pane_session_id.clone());
            } else if this.agent_loading
                && this.timeline_load_updates.upgrade().is_none()
                && !this
                    .session_group_view_loads
                    .contains(pane_session_id.as_str())
            {
                this.ensure_session_group_view_loaded(&pane_session_id, cx);
            }
            this.prune_elicitation_forms(cx);
            let conversation = this.render_agent_workbench_for(false, window, cx);
            let composer = this
                .ensure_composer_view(Some(&pane_session_id), true, false, cx)
                .into_any_element();
            this.session_group_pane_with_composer(conversation, None, composer, window, cx)
        })
    }

    fn resolve_popout_header_meta(&self, target: &SessionPopoutTarget) -> PopoutHeaderMeta {
        match target {
            SessionPopoutTarget::ProjectSession(session_id) => {
                let session = self.registered_session(session_id.as_str());
                let title = session
                    .map(|s| {
                        let trimmed = s.title.trim();
                        if trimmed.is_empty() {
                            locale::text("Untitled session", "未命名会话", "未命名會話").to_string()
                        } else {
                            trimmed.to_string()
                        }
                    })
                    .unwrap_or_else(|| locale::text("Session", "会话", "會話").to_string());
                let subtitle = session.and_then(|s| {
                    self.workspaces
                        .iter()
                        .find(|(_, ws)| ws.id == s.workspace_id)
                        .map(|(project, _)| project.name.clone())
                });
                let has_pending_request = self
                    .pending_user_request_ids
                    .contains_key(session_id.as_str());
                let status_tone = if has_pending_request {
                    PopoutStatusTone::Attention
                } else {
                    match session.map(|s| s.state) {
                        Some(AgentSessionState::Running | AgentSessionState::Initializing) => {
                            PopoutStatusTone::Running
                        }
                        Some(AgentSessionState::NeedsInput) => PopoutStatusTone::Attention,
                        Some(AgentSessionState::Error) => PopoutStatusTone::Error,
                        _ => PopoutStatusTone::Idle,
                    }
                };
                PopoutHeaderMeta {
                    title,
                    subtitle,
                    status_tone,
                    is_bot: false,
                }
            }
            SessionPopoutTarget::BotDirect { bot_id, session_id } => {
                let status = self.bot_shell.statuses.iter().find(|s| &s.bot.id == bot_id);
                let title = status
                    .map(|s| s.bot.name.clone())
                    .unwrap_or_else(|| "Bot".to_string());
                let effective_sid = session_id
                    .clone()
                    .or_else(|| self.bot_shell.active_session_id_for_bot(bot_id));
                let subtitle = effective_sid.as_ref().and_then(|sid| {
                    self.bot_shell
                        .home_sessions_by_bot
                        .get(bot_id)
                        .and_then(|topics| topics.iter().find(|t| &t.session_id == sid))
                        .map(|t| t.title.trim().to_string())
                        .filter(|t| !t.is_empty())
                });
                let sending = effective_sid
                    .as_ref()
                    .is_some_and(|sid| self.bot_shell.sending_session_ids.contains(sid))
                    || self.bot_shell.sending_bot_ids.contains(bot_id);
                let session_state = effective_sid
                    .as_ref()
                    .and_then(|sid| self.registered_session(sid.as_str()))
                    .map(|s| s.state);
                let status_tone = if sending
                    || matches!(
                        session_state,
                        Some(AgentSessionState::Running | AgentSessionState::Initializing)
                    )
                    || matches!(
                        status.map(|s| s.expression),
                        Some(BotExpressionState::Working)
                    ) {
                    PopoutStatusTone::Running
                } else if matches!(session_state, Some(AgentSessionState::NeedsInput))
                    || status.is_some_and(|s| {
                        !s.needs_you.is_empty()
                            || matches!(s.expression, BotExpressionState::NeedsYou)
                    })
                {
                    PopoutStatusTone::Attention
                } else if matches!(session_state, Some(AgentSessionState::Error)) {
                    PopoutStatusTone::Error
                } else {
                    PopoutStatusTone::Idle
                };
                PopoutHeaderMeta {
                    title,
                    subtitle,
                    status_tone,
                    is_bot: true,
                }
            }
            SessionPopoutTarget::BotRoom { room_id } => {
                let room = self.bot_shell.bot_rooms.iter().find(|r| &r.id == room_id);
                let title = room.map(|r| r.title.clone()).unwrap_or_else(|| {
                    locale::text("Bot Room", "Bot 群聊", "Bot 群聊").to_string()
                });
                let streaming = self
                    .bot_shell
                    .room_streaming_replies
                    .keys()
                    .any(|(rid, _)| rid == room_id)
                    || self.bot_shell.sending_room_ids.contains(room_id);
                PopoutHeaderMeta {
                    title,
                    subtitle: None,
                    status_tone: if streaming {
                        PopoutStatusTone::Running
                    } else {
                        PopoutStatusTone::Idle
                    },
                    is_bot: true,
                }
            }
            SessionPopoutTarget::BotPeer {
                instance_id,
                bot_id,
            } => {
                let peer_bot = self
                    .bot_shell
                    .remote_peer_bots
                    .get(instance_id)
                    .and_then(|bots| bots.iter().find(|b| &b.bot_id == bot_id));
                let title = peer_bot
                    .map(|b| b.name.clone())
                    .unwrap_or_else(|| bot_id.as_str().to_string());
                let subtitle = self
                    .bot_shell
                    .peer_instances
                    .iter()
                    .find(|p| &p.instance_id == instance_id)
                    .map(|p| p.display_name.clone());
                PopoutHeaderMeta {
                    title,
                    subtitle,
                    status_tone: if self.bot_shell.peer_direct_sending {
                        PopoutStatusTone::Running
                    } else {
                        PopoutStatusTone::Idle
                    },
                    is_bot: true,
                }
            }
        }
    }

    fn bot_composer_scope_key_for_popout(&self, target: &SessionPopoutTarget) -> Option<String> {
        match target {
            SessionPopoutTarget::BotDirect { bot_id, session_id } => {
                if let Some(sid) = session_id
                    .clone()
                    .or_else(|| self.bot_shell.active_session_id_for_bot(bot_id))
                {
                    Some(vibex_bot_ui::BotSpaceSnapshot::bot_session_scope_key(
                        bot_id, &sid,
                    ))
                } else {
                    Some(vibex_bot_ui::BotSpaceSnapshot::bot_scope_key(bot_id))
                }
            }
            SessionPopoutTarget::BotRoom { room_id } => {
                Some(vibex_bot_ui::BotSpaceSnapshot::room_scope_key(room_id))
            }
            SessionPopoutTarget::BotPeer { .. } | SessionPopoutTarget::ProjectSession(_) => None,
        }
    }

    /// Computes a target-scoped O(1) observation digest covering every input
    /// read when rendering `target` inside [`SessionPopoutWindow`] while
    /// staying strictly invariant to unrelated main-window activity (typing,
    /// hovering, other sessions streaming, or right-rail / Forge / Office work).
    pub(in crate::app) fn popout_observation_digest(
        &self,
        target: &SessionPopoutTarget,
        cx: &App,
    ) -> u64 {
        let mut h = DefaultHasher::new();
        self.hash_popout_shared_inputs(target, cx, &mut h);
        match target {
            SessionPopoutTarget::ProjectSession(session_id) => {
                self.hash_project_session_popout_inputs(session_id, &mut h);
            }
            SessionPopoutTarget::BotDirect { bot_id, session_id } => {
                self.hash_bot_direct_popout_inputs(bot_id, session_id.as_ref(), &mut h);
            }
            SessionPopoutTarget::BotRoom { room_id } => {
                self.hash_bot_room_popout_inputs(room_id, &mut h);
            }
            SessionPopoutTarget::BotPeer {
                instance_id,
                bot_id,
            } => {
                self.hash_bot_peer_popout_inputs(instance_id, bot_id, &mut h);
            }
        }
        h.finish()
    }

    fn session_view_ref(&self, session_id: &VibexSessionId) -> Option<&SessionView> {
        if self.view_session_id.as_ref() == Some(session_id) {
            Some(&self.view)
        } else {
            self.session_views.get(session_id.as_str())
        }
    }

    fn hash_popout_shared_inputs(
        &self,
        target: &SessionPopoutTarget,
        cx: &App,
        h: &mut impl std::hash::Hasher,
    ) {
        target.hash(h);
        self.session_popouts.is_open(target).hash(h);

        let header = self.resolve_popout_header_meta(target);
        header.title.hash(h);
        header.subtitle.hash(h);
        (header.status_tone as u8).hash(h);
        header.is_bot.hash(h);

        crate::locale::shared_locale().tag().hash(h);

        let appearance = &self.ui_state.appearance;
        std::mem::discriminant(&appearance.theme).hash(h);
        std::mem::discriminant(&appearance.locale).hash(h);
        appearance.window_scale_percent.hash(h);
        appearance.interface_font.family.hash(h);
        appearance.interface_font.size.hash(h);
        appearance.interface_font.weight.hash(h);
        appearance.code_font.family.hash(h);
        appearance.code_font.size.hash(h);
        appearance.code_font.weight.hash(h);
        appearance.reduced_motion.hash(h);
        appearance.pause_inactive_animation.hash(h);
        appearance.high_contrast.hash(h);
        appearance.theme_selection.light.hash(h);
        appearance.theme_selection.dark.hash(h);
        appearance.sidebar_frosted_glass.hash(h);
        appearance.sidebar_frosted_glass_opacity_percent.hash(h);
        appearance.terminal_ligatures.hash(h);
        appearance.terminal_opacity_percent.hash(h);
        std::mem::discriminant(&appearance.surface_style).hash(h);

        let theme = cx.theme();
        theme.is_dark().hash(h);
        theme.font_family.hash(h);
        theme.mono_font_family.hash(h);
        f32::from(theme.font_size).to_bits().hash(h);
        hash_hsla(theme.background, h);
        hash_hsla(theme.foreground, h);
        hash_hsla(theme.primary, h);
        hash_hsla(theme.sidebar, h);
        crate::motion::reduced_motion(cx).hash(h);

        crate::platform::font_table_generation().hash(h);

        self.authority_generation.hash(h);
        std::mem::discriminant(&self.runtime_status).hash(h);
        self.agent_catalog_generation.hash(h);
        self.runtime_catalog
            .as_ref()
            .map(|catalog| Arc::as_ptr(catalog) as usize)
            .hash(h);
        self.runtime_catalog_is_provisional.hash(h);
        self.runtime_provider_profiles.len().hash(h);
        for profile in &self.runtime_provider_profiles {
            profile.id.hash(h);
            profile.display_name.hash(h);
            profile.default_model.hash(h);
            profile.configured_models.len().hash(h);
        }
        std::mem::discriminant(&self.ui_state.session.content_width).hash(h);
        self.ui_state.session.predict_session_input.hash(h);
        self.remote_image_cache_revision.hash(h);
        self.ui_state.composer.favorite_runtime_models.len().hash(h);
        self.ui_state.composer.route_group_order.hash(h);
        self.speech_state
            .snapshot
            .download
            .as_ref()
            .map(|d| (d.downloaded_bytes, d.total_bytes))
            .hash(h);
    }

    fn hash_project_session_popout_inputs(
        &self,
        session_id: &VibexSessionId,
        h: &mut impl std::hash::Hasher,
    ) {
        let sid = session_id.as_str();
        let session = self.registered_session(sid);
        session.is_some().hash(h);
        if let Some(session) = session {
            hash_agent_session_summary(session, h);
            if session.is_terminal() {
                self.session_terminal_surfaces.contains_key(sid).hash(h);
                (self.terminal_session_restart_pending.as_deref() == Some(sid)).hash(h);
                self.session_terminal_error.hash(h);
                (self.session_terminal_focus_request.as_deref() == Some(sid)).hash(h);
            }
            if let Some(ws_ctx) = self.workspace_contexts.get(session.workspace_id.as_str()) {
                true.hash(h);
                ws_ctx.project_name.hash(h);
                ws_ctx.workspace_root.hash(h);
                ws_ctx.branch.hash(h);
                ws_ctx.managed_worktree_id.hash(h);
                ws_ctx.git_available.hash(h);
                ws_ctx.git_dirty.hash(h);
                ws_ctx
                    .worktree_lifecycle_state
                    .as_ref()
                    .map(std::mem::discriminant)
                    .hash(h);
            } else {
                false.hash(h);
            }
            if let Some((project, ws)) = self
                .workspaces
                .iter()
                .find(|(_, ws)| ws.id == session.workspace_id)
            {
                project.name.hash(h);
                ws.root_path.hash(h);
                std::mem::discriminant(&ws.mode).hash(h);
            }
        }

        // Child / subagent sessions parented directly to `session_id`.
        if let Some(node) = self.delegated_tree.get(sid) {
            true.hash(h);
            node.child_count.hash(h);
            node.active_descendants.hash(h);
            node.blocked_descendants.hash(h);
            node.updated_at_ms.hash(h);
        } else {
            false.hash(h);
        }
        let mut child_count = 0usize;
        for (child_id, node) in &self.delegated_tree {
            if node
                .parent_session_ref
                .as_ref()
                .is_some_and(|parent| parent.id.as_str() == sid)
            {
                child_count += 1;
                child_id.hash(h);
                node.title.hash(h);
                node.task_phase.as_ref().map(std::mem::discriminant).hash(h);
                node.blocked_on.as_ref().map(std::mem::discriminant).hash(h);
                node.active_descendants.hash(h);
                node.blocked_descendants.hash(h);
                node.updated_at_ms.hash(h);
                if let Some(child_session) = self.delegated_sessions.get(child_id) {
                    hash_agent_session_summary(child_session, h);
                }
            }
        }
        child_count.hash(h);

        // Per-session runtime selection overrides and popover state.
        self.optimistic_runtime_selections.get(sid).hash(h);
        self.runtime_selection_requests_in_flight
            .contains(sid)
            .hash(h);
        self.runtime_selection_initializations_in_flight
            .contains(sid)
            .hash(h);
        self.runtime_selection_uninitialized_sessions
            .contains(sid)
            .hash(h);
        self.runtime_selection_cancellations_in_flight
            .contains(sid)
            .hash(h);
        let runtime_menu_for_this = self.composer_runtime_menu_open
            && self.composer_runtime_menu_session_id.as_ref() == Some(session_id);
        runtime_menu_for_this.hash(h);
        if runtime_menu_for_this {
            std::mem::discriminant(&self.composer_runtime_menu_view).hash(h);
            self.composer_runtime_menu_agent_id.hash(h);
            self.composer_runtime_menu_auth_source.hash(h);
            self.runtime_provider_favorites_view.hash(h);
            self.runtime_provider_collapsed_groups.len().hash(h);
            self.runtime_menu_closing_since.is_some().hash(h);
        }

        // Workbench-level per-session state strictly scoped to `session_id`.
        self.agent_action_pending.hash(h);
        self.session_group_view_loads.contains(sid).hash(h);
        self.session_group_view_errors.get(sid).hash(h);
        self.pending_agent_turn_session_ids.contains(sid).hash(h);
        if let Some(reqs) = self.pending_user_request_ids.get(sid) {
            reqs.len().hash(h);
            for req_id in reqs {
                req_id.hash(h);
            }
        } else {
            0usize.hash(h);
        }
        if let Some(opt_msgs) = self.optimistic_user_messages.get(sid) {
            opt_msgs.len().hash(h);
            for msg in opt_msgs {
                msg.item_id.hash(h);
                msg.after_sequence.hash(h);
                msg.submitted_at_ms.hash(h);
                msg.text.len().hash(h);
                msg.attachments.len().hash(h);
            }
        } else {
            0usize.hash(h);
        }
        self.turn_stall_watches
            .get(sid)
            .map(|watch| (watch.last_activity_ms, watch.dismissed))
            .hash(h);
        if let Some(draft) = self.composer_drafts.get(sid) {
            true.hash(h);
            draft.content.text().hash(h);
            draft.attachments.len().hash(h);
            draft.attachment_serial.hash(h);
            draft.command_entry.as_ref().map(|c| c.id.as_str()).hash(h);
            draft.schedule.is_some().hash(h);
        } else {
            false.hash(h);
        }
        let mut queued_count = 0usize;
        for msg in &self.composer_queue {
            if msg.session_id == *session_id {
                queued_count += 1;
                msg.id.hash(h);
                msg.text.len().hash(h);
                msg.attachments.len().hash(h);
                msg.scheduled_at_ms.hash(h);
            }
        }
        queued_count.hash(h);
        self.composer_queue_paused_session_ids.contains(sid).hash(h);
        self.composer_queue_manual_session_ids.contains(sid).hash(h);
        self.composer_queue_dispatch_fences
            .contains_key(sid)
            .hash(h);
        self.native_steering_supported_session_ids
            .contains(sid)
            .hash(h);
        self.in_flight_interrupt_sessions.contains(sid).hash(h);
        matches!(
            &self.message_schedule_open,
            Some(super::message_schedule::MessageScheduleTarget::Session(s)) if s == session_id
        )
        .hash(h);
        matches!(
            &self.prompt_drafts_open,
            Some(super::composer_drafts::PromptDraftTarget::Session(s)) if s == session_id
        )
        .hash(h);

        let mut elicitation_count = 0usize;
        for (req_id, form_sid) in &self.elicitation.form_sessions {
            if form_sid == session_id {
                elicitation_count += 1;
                req_id.hash(h);
                self.elicitation.drafts.contains_key(req_id).hash(h);
            }
        }
        elicitation_count.hash(h);

        self.auto_continue_session_ids.contains(sid).hash(h);
        self.auto_continue_paused_session_ids.contains(sid).hash(h);
        self.auto_continue_paused_turn_session_ids
            .contains(sid)
            .hash(h);
        self.auto_continue_turn_statuses
            .get(sid)
            .map(|st| {
                (
                    st.session_updated_at_ms,
                    st.ended_normally,
                    st.confirmed_no_turn,
                    st.explicitly_cancelled,
                )
            })
            .hash(h);
        self.auto_continue_countdowns
            .get(sid)
            .map(|cd| (cd.session_updated_at_ms, cd.remaining_seconds))
            .hash(h);
        self.failover_countdown
            .as_ref()
            .map(|cd| (cd.prompt.id.as_str(), cd.remaining_seconds))
            .hash(h);
        self.failover_notices.len().hash(h);
        if let Some(last) = self.failover_notices.last() {
            last.expires_at_ms.hash(h);
            last.message.hash(h);
        }
        self.composer_delegations.contains_key(sid).hash(h);
        if let Some(controls) = self.session_active_controls.get(sid) {
            (controls.browser, controls.computer, controls.phone).hash(h);
        }
        self.pending_timeline_turn_measurements
            .get(sid)
            .is_some_and(|m| !m.is_empty())
            .hash(h);

        // Search highlight only if this session is the active search target.
        if self.selected_session_id.as_ref() == Some(session_id) {
            self.session_search_highlight_item_id.hash(h);
            self.session_search_highlight_query.hash(h);
        }

        // Speech dictation state strictly for this Project session.
        match &self.speech_state.snapshot.dictation {
            vibex_speech::SpeechDictationPhase::Recording {
                target: vibex_speech::SpeechDictationTarget::ProjectComposer { session_id: t },
                ..
            } if t.as_deref() == Some(sid) => {
                1u8.hash(h);
                self.speech_state.elapsed_ms.hash(h);
            }
            vibex_speech::SpeechDictationPhase::Transcribing {
                target: vibex_speech::SpeechDictationTarget::ProjectComposer { session_id: t },
            }
            | vibex_speech::SpeechDictationPhase::PreparingModel {
                target: vibex_speech::SpeechDictationTarget::ProjectComposer { session_id: t },
                ..
            } if t.as_deref() == Some(sid) => {
                2u8.hash(h);
            }
            _ => {
                0u8.hash(h);
            }
        }

        // Turn-level translations strictly for this session.
        let mut turn_translations = 0usize;
        for ((tr_sid, row_id), entry) in &self.translation_state.turn_row_entries {
            if tr_sid == sid {
                turn_translations += 1;
                row_id.hash(h);
                std::mem::discriminant(&entry.state).hash(h);
            }
        }
        turn_translations.hash(h);

        // SessionView state (live `self.view` when active, parked `self.session_views` otherwise).
        let Some(view) = self.session_view_ref(session_id) else {
            false.hash(h);
            return;
        };
        true.hash(h);
        hash_timeline_summary(&view.timeline, h);

        view.agent_loading.hash(h);
        view.agent_turn_pending.hash(h);
        view.agent_error.hash(h);
        if let Some(rt) = &view.runtime_selection {
            true.hash(h);
            rt.desired.hash(h);
            rt.effective.hash(h);
            std::mem::discriminant(&rt.status).hash(h);
            rt.session_revision.hash(h);
            rt.selection_revision.hash(h);
            rt.activation_generation.hash(h);
            rt.pending_switch_id.hash(h);
            rt.actionable_error.is_some().hash(h);
        } else {
            false.hash(h);
        }
        if let Some(usage) = &view.token_usage {
            true.hash(h);
            usage.input_tokens.hash(h);
            usage.output_tokens.hash(h);
            usage.total_tokens.hash(h);
            usage.context_window_used_tokens.hash(h);
            usage.context_window_size_tokens.hash(h);
        } else {
            false.hash(h);
        }
        view.session_turn_usage.len().hash(h);
        view.agent_generation_stats.is_some().hash(h);
        view.timeline_has_older.hash(h);
        view.timeline_starts_mid_turn.hash(h);
        view.timeline_live_gap_sequence.hash(h);
        view.timeline_older_in_flight.hash(h);
        view.timeline_detail_in_flight.len().hash(h);

        view.timeline_pending_turn_heights.len().hash(h);
        view.timeline_scroll_to_latest_pending.hash(h);
        view.timeline_scroll_anchor_pending.hash(h);
        view.timeline_disclosure_animating.hash(h);
        view.timeline_disclosure_settle_frames.hash(h);
        view.timeline_bottom_control.visible.hash(h);
        view.timeline_bottom_control.mounted.hash(h);
        f32::from(view.pending_timeline_reveal_delta)
            .to_bits()
            .hash(h);
        view.turn_preview_rail_visible.hash(h);
        view.turn_preview_active_index.hash(h);
        view.rail_turn_index
            .as_ref()
            .map(|r| Rc::as_ptr(r) as usize)
            .hash(h);
        view.rail_turn_index_loading.hash(h);

        view.collapsed_timeline_rows.len().hash(h);
        hash_bool_btree(&view.reasoning_expansion, h);
        hash_bool_btree(&view.timeline_process_expansion, h);
        hash_bool_btree(&view.timeline_command_expansion, h);
        hash_bool_btree(&view.timeline_file_changes_expansion, h);
        hash_bool_btree(&view.timeline_body.reveal, h);
        view.pending_user_message_edit.is_some().hash(h);
        view.inline_user_message_edit
            .as_ref()
            .map(|e| (e.row_id.as_str(), e.attachments.len()))
            .hash(h);
        view.attachment_image_preview.is_some().hash(h);

        // Composer UI state owned by this session view.
        view.composer_attachments.len().hash(h);
        view.composer_attachment_serial.hash(h);
        view.composer_command_entry
            .as_ref()
            .map(|c| c.id.as_str())
            .hash(h);
        view.composer_suggestions.entries.len().hash(h);
        view.composer_suggestions.phrases.len().hash(h);
        view.composer_suggestions.delegations.len().hash(h);
        view.composer_suggestions.sessions.len().hash(h);
        view.composer_suggestions.loading.hash(h);
        view.composer_suggestions.request_serial.hash(h);
        view.composer_suggestions.context.is_some().hash(h);
        std::mem::discriminant(&view.composer_suggestions.tab).hash(h);
        view.composer_expanded.hash(h);
        view.composer_run_tray_collapsed.hash(h);
        if let Some(rephrase) = &view.composer_rephrase {
            true.hash(h);
            rephrase.hash_observation_state(h);
        } else {
            false.hash(h);
        }
        view.composer_plan.goal_editing.hash(h);
        view.composer_plan.expanded.is_some().hash(h);
        view.composer_plan.dismissed.len().hash(h);
        view.dismissed_predicted_inputs.len().hash(h);
        view.composer_queue_editing_id.hash(h);
        view.composer_queue_edit_attachments.len().hash(h);
        view.composer_queue_edit_in_composer
            .map(|e| e.message_id)
            .hash(h);
        view.composer_terminals.len().hash(h);
        view.selected_composer_terminal_id.hash(h);
        view.composer_terminal_mode.hash(h);
        view.composer_terminal_panel_open.hash(h);
        view.composer_terminal_panel_mounted.hash(h);
        view.composer_terminal_expanded.hash(h);
        view.composer_terminal_height.to_bits().hash(h);

        // UI surfaces belonging strictly to this session (from its cached map).
        if let Some(cached_surfaces) = view.timeline_resolved_ui_surfaces_cache.borrow().as_ref() {
            cached_surfaces.surfaces.len().hash(h);
            for (surface_id, surface) in cached_surfaces.surfaces.iter() {
                surface_id.hash(h);
                surface.payload.revision.hash(h);
                std::mem::discriminant(&surface.effective_status).hash(h);
                let sid_str = surface_id.as_str();
                let snap_key = format!(
                    "{}:{}",
                    surface.payload.surface_id, surface.payload.revision
                );
                self.ui_surface_snapshots
                    .get(&snap_key)
                    .map(std::mem::discriminant)
                    .hash(h);
                self.ui_surface_inline_loading.contains(sid_str).hash(h);
                self.ui_surface_inline_activated.contains(sid_str).hash(h);
                self.ui_surface_measured_heights.get(sid_str).hash(h);
            }
        }
    }

    fn hash_bot_common_inputs(&self, h: &mut impl std::hash::Hasher) {
        self.bot_host_label().hash(h);
        self.bot_host_is_offline().hash(h);
        self.bot_shell.action_error_revision.hash(h);
        self.bot_shell.copy_notice.hash(h);
        self.bot_shell.export_notice.hash(h);
        self.ui_state.bot_sidebar.inspector_width.hash(h);
        std::mem::discriminant(&self.ui_state.bot_sidebar.topic_sort_mode).hash(h);
        self.bot_shell.live_platform_capabilities.is_some().hash(h);
    }

    fn hash_bot_composer_scope(&self, scope_key: &str, h: &mut impl std::hash::Hasher) {
        self.bot_shell.composer_drafts.get(scope_key).hash(h);
        if let Some(atts) = self.bot_shell.composer_attachments.get(scope_key) {
            atts.len().hash(h);
            for att in atts {
                att.label.hash(h);
                att.uri.hash(h);
                att.mime_type.hash(h);
            }
        } else {
            0usize.hash(h);
        }
        if let Some(queue) = self.bot_shell.composer_queue.get(scope_key) {
            queue.len().hash(h);
            for item in queue {
                item.id.hash(h);
                item.text.hash(h);
                item.attachments.len().hash(h);
                item.created_at_ms.hash(h);
            }
        } else {
            0usize.hash(h);
        }
        self.bot_shell
            .composer_queue_paused
            .contains(scope_key)
            .hash(h);
        self.bot_shell.in_flight_queue_steers.get(scope_key).hash(h);
        self.bot_shell
            .pending_queue_steer_after_interrupt
            .get(scope_key)
            .hash(h);
        self.bot_shell
            .pending_reply_quote
            .as_ref()
            .filter(|(_, k, _, _)| k == scope_key)
            .map(|(seq, _, _, _)| *seq)
            .hash(h);
        self.bot_shell
            .pending_dictation_insert
            .as_ref()
            .filter(|(_, k, _, _)| k == scope_key)
            .map(|(seq, _, _, _)| *seq)
            .hash(h);
        match &self.speech_state.snapshot.dictation {
            vibex_speech::SpeechDictationPhase::Recording {
                target: vibex_speech::SpeechDictationTarget::BotComposer { scope_key: k },
                ..
            } if k == scope_key => {
                1u8.hash(h);
                self.speech_state.elapsed_ms.hash(h);
            }
            vibex_speech::SpeechDictationPhase::Transcribing {
                target: vibex_speech::SpeechDictationTarget::BotComposer { scope_key: k },
            }
            | vibex_speech::SpeechDictationPhase::PreparingModel {
                target: vibex_speech::SpeechDictationTarget::BotComposer { scope_key: k },
                ..
            } if k == scope_key => {
                2u8.hash(h);
            }
            _ => {
                0u8.hash(h);
            }
        }
    }

    fn hash_bot_direct_popout_inputs(
        &self,
        bot_id: &BotId,
        explicit_session_id: Option<&VibexSessionId>,
        h: &mut impl std::hash::Hasher,
    ) {
        self.hash_bot_common_inputs(h);

        let bot = self.bot_shell.bots.iter().find(|b| &b.id == bot_id);
        bot.is_some().hash(h);
        if let Some(bot) = bot {
            bot.name.hash(h);
            bot.slug.hash(h);
            bot.description.hash(h);
            bot.paused.hash(h);
            bot.updated_at_ms.hash(h);
            bot.archived_at_ms.hash(h);
            bot.soul_sha256.hash(h);
            std::mem::discriminant(&bot.avatar.kind).hash(h);
            std::mem::discriminant(&bot.avatar.tile_color).hash(h);
            bot.avatar.outfit.hash(h);
            bot.avatar.revision.hash(h);
            std::mem::discriminant(&bot.reply_style).hash(h);
            std::mem::discriminant(&bot.autonomy_preset).hash(h);
            hash_session_safety(&bot.safety, h);
            bot.default_runtime.hash(h);
            bot.home_session_id.hash(h);
            bot.accepted_offers.len().hash(h);
            bot.first_look_completed.hash(h);
            bot.allowed_project_ids.len().hash(h);
            bot.skill_project_ids.len().hash(h);
            let live_cfg = self
                .ui_state
                .bot_live_config_for(bot_id, bot.autonomy_preset);
            std::mem::discriminant(&live_cfg.backend).hash(h);
            std::mem::discriminant(&live_cfg.default_mode).hash(h);
            std::mem::discriminant(&live_cfg.default_capture_scope).hash(h);
            live_cfg.speak_replies.hash(h);
            live_cfg.pointer_copilot_enabled.hash(h);
        }

        if let Some(status) = self.bot_shell.statuses.iter().find(|s| &s.bot.id == bot_id) {
            true.hash(h);
            std::mem::discriminant(&status.expression).hash(h);
            status.unread_count.hash(h);
            status.authority_host_label.hash(h);
            status.quota_resume_at_ms.hash(h);
            status.first_look.is_some().hash(h);
            status.active_workers.len().hash(h);
            for w in &status.active_workers {
                w.delegation_id.hash(h);
                w.status.hash(h);
                w.needs_attention.hash(h);
                w.human_controlled.hash(h);
                w.updated_at_ms.hash(h);
            }
            status.managed_sessions.len().hash(h);
            for ms in &status.managed_sessions {
                ms.session_id.hash(h);
                std::mem::discriminant(&ms.session_state).hash(h);
            }
            status.needs_you.len().hash(h);
            for ny in &status.needs_you {
                ny.id.hash(h);
                ny.title.hash(h);
            }
            status.pending_waits.len().hash(h);
            for wait in &status.pending_waits {
                wait.id.hash(h);
                wait.attempt.hash(h);
            }
            status.open_items.len().hash(h);
            for item in &status.open_items {
                item.id.hash(h);
                item.title.hash(h);
                std::mem::discriminant(&item.status).hash(h);
            }
            status.pending_offers.len().hash(h);
            for offer in &status.pending_offers {
                offer.offer_id.hash(h);
                offer.accepted.hash(h);
                offer.dismissed.hash(h);
            }
        } else {
            false.hash(h);
        }

        self.bot_shell.unread_bot_counts.get(bot_id).hash(h);
        self.bot_shell.optimistic_bot_runtimes.get(bot_id).hash(h);
        self.bot_shell.fresh_chat_undo_targets.get(bot_id).hash(h);
        (self.bot_shell.takeoff_pending_live_bot_id.as_ref() == Some(bot_id)).hash(h);
        (self.bot_shell.returning_live_bot_id.as_ref() == Some(bot_id)).hash(h);
        self.bot_shell
            .live_avatar_landed
            .as_ref()
            .filter(|(_, bid)| bid == bot_id)
            .map(|(seq, _)| *seq)
            .hash(h);
        self.bot_shell
            .active_live_copilot
            .as_ref()
            .filter(|live| &live.bot_id == bot_id)
            .map(|live| (live.seq, std::mem::discriminant(&live.phase), live.speaking))
            .hash(h);

        // Selected detail panels for this Bot only.
        if let Some(mem) = self
            .bot_shell
            .selected_memory
            .as_ref()
            .filter(|m| &m.bot_id == bot_id)
        {
            true.hash(h);
            mem.home_dir.hash(h);
            mem.global_bytes.hash(h);
            mem.thread_session_id.hash(h);
            mem.thread_lines.hash(h);
        } else {
            false.hash(h);
        }
        if let Some(report) = self
            .bot_shell
            .selected_dream_report
            .as_ref()
            .filter(|r| &r.bot_id == bot_id)
        {
            true.hash(h);
            report.generated_at_ms.hash(h);
            report.candidates.len().hash(h);
            report.applied_count.hash(h);
        } else {
            false.hash(h);
        }
        if let Some(digest) = self
            .bot_shell
            .selected_today_digest
            .as_ref()
            .filter(|d| d.bot_id.as_ref() == Some(bot_id))
        {
            true.hash(h);
            digest.generated_at_ms.hash(h);
            digest.delivered.len().hash(h);
            digest.blockers.len().hash(h);
        } else {
            false.hash(h);
        }
        if self.bot_shell.selected_bot_id.as_ref() == Some(bot_id) {
            true.hash(h);
            self.bot_shell.selected_routines.len().hash(h);
            for routine in &self.bot_shell.selected_routines {
                routine.id.hash(h);
                std::mem::discriminant(&routine.status).hash(h);
                routine.next_run_at_ms.hash(h);
                routine.updated_at_ms.hash(h);
            }
            self.bot_shell.selected_routine_runs.len().hash(h);
            let mut runs_acc = 0u64;
            for (tid, run) in &self.bot_shell.selected_routine_runs {
                let mut rh = DefaultHasher::new();
                tid.hash(&mut rh);
                run.id.hash(&mut rh);
                std::mem::discriminant(&run.status).hash(&mut rh);
                runs_acc = runs_acc.wrapping_add(rh.finish());
            }
            runs_acc.hash(h);
            self.bot_shell.selected_suggestions.len().hash(h);
        } else {
            false.hash(h);
        }
        (self.bot_shell.selected_closed_items_bot_id.as_ref() == Some(bot_id)).hash(h);
        if self.bot_shell.selected_closed_items_bot_id.as_ref() == Some(bot_id) {
            self.bot_shell.selected_closed_items.len().hash(h);
        }
        if self.bot_shell.nsh_workspace_bot_id.as_ref() == Some(bot_id) {
            self.bot_shell.nsh_workspace_dir.hash(h);
            self.bot_shell.nsh_workspace_files.len().hash(h);
        }

        // Topics belonging to this Bot.
        if let Some(topics) = self.bot_shell.home_sessions_by_bot.get(bot_id) {
            topics.len().hash(h);
            for topic in topics {
                topic.session_id.hash(h);
                topic.title.hash(h);
                std::mem::discriminant(&topic.state).hash(h);
                topic.updated_at_ms.hash(h);
                topic.archived_at_ms.hash(h);
                topic.pending_context_reset_at_ms.hash(h);
                self.bot_shell
                    .unread_session_counts
                    .get(&topic.session_id)
                    .hash(h);
                if let Some(s) = self.registered_session(topic.session_id.as_str()) {
                    std::mem::discriminant(&s.state).hash(h);
                    s.updated_at_ms.hash(h);
                }
            }
        } else {
            0usize.hash(h);
        }

        // Active direct topic session, composer scope, and timeline.
        let effective_sid = explicit_session_id
            .cloned()
            .or_else(|| self.bot_shell.active_session_id_for_bot(bot_id));
        effective_sid.hash(h);
        self.bot_shell.sending_bot_ids.contains(bot_id).hash(h);
        effective_sid
            .as_ref()
            .is_some_and(|sid| self.bot_shell.sending_session_ids.contains(sid))
            .hash(h);

        let scope_key = self
            .bot_shell
            .direct_scope_key_for_bot(bot_id, explicit_session_id);
        self.hash_bot_composer_scope(&scope_key, h);

        let suppressed = self.bot_shell.active_suppressed_permission_request_ids();
        suppressed.len().hash(h);
        for id in &suppressed {
            id.hash(h);
        }

        if let Some(sid) = effective_sid.as_ref() {
            if let Some(session) = self.registered_session(sid.as_str()) {
                hash_agent_session_summary(session, h);
            }
            if let Some(btw) = self.bot_shell.selected_btw_by_session.get(sid) {
                true.hash(h);
                btw.question.hash(h);
                btw.answer.len().hash(h);
                btw.created_at_ms.hash(h);
            } else {
                false.hash(h);
            }
            self.bot_shell
                .canvas_manager
                .hash_observation_state_for_session(sid, h);
            if let Some(view) = self.session_view_ref(sid) {
                true.hash(h);
                hash_timeline_summary(&view.timeline, h);
                view.timeline_has_older.hash(h);
                (view.timeline_older_in_flight > 0).hash(h);
                view.agent_loading.hash(h);
                view.dismissed_predicted_inputs.len().hash(h);
                // If the tail item is a UiSurface, track its snapshot status.
                if let Some(TimelineItem {
                    payload: TimelinePayload::UiSurface(surface),
                    ..
                }) = view.timeline.items.last()
                {
                    let key = format!("{}:{}", surface.surface_id, surface.revision);
                    self.ui_surface_snapshots
                        .get(&key)
                        .map(std::mem::discriminant)
                        .hash(h);
                }
            } else {
                false.hash(h);
                // Loading check reads `agent_loading` when no cached view exists.
                (self.selected_session_id.as_ref() == Some(sid)).hash(h);
                self.agent_loading.hash(h);
            }
        }
    }

    fn hash_bot_room_popout_inputs(&self, room_id: &str, h: &mut impl std::hash::Hasher) {
        self.hash_bot_common_inputs(h);

        let room = self.bot_shell.bot_rooms.iter().find(|r| r.id == room_id);
        room.is_some().hash(h);
        if let Some(room) = room {
            room.id.hash(h);
            room.title.hash(h);
            room.lead_bot_id.hash(h);
            std::mem::discriminant(&room.reply_mode).hash(h);
            room.last_addressed_bot_id.hash(h);
            room.updated_at_ms.hash(h);
            room.member_bot_ids.hash(h);
            room.member_refs.hash(h);

            // Member Bot summaries (only Bots participating in this room).
            for member_bot_id in &room.member_bot_ids {
                if let Some(status) = self
                    .bot_shell
                    .statuses
                    .iter()
                    .find(|s| &s.bot.id == member_bot_id)
                {
                    status.bot.name.hash(h);
                    status.bot.paused.hash(h);
                    status.bot.updated_at_ms.hash(h);
                    status.bot.avatar.revision.hash(h);
                    std::mem::discriminant(&status.expression).hash(h);
                }
            }
            for mref in &room.member_refs {
                if let Some(iid) = mref.instance_id.as_ref() {
                    if let Some(peer) = self
                        .bot_shell
                        .peer_instances
                        .iter()
                        .find(|p| p.instance_id == *iid)
                    {
                        peer.online.hash(h);
                        peer.display_name.hash(h);
                    }
                    if let Some(remote_bot) = self
                        .bot_shell
                        .remote_peer_bots
                        .get(iid.as_str())
                        .and_then(|bots| bots.iter().find(|b| b.bot_id == mref.bot_id))
                    {
                        remote_bot.name.hash(h);
                        remote_bot.paused.hash(h);
                    }
                }
            }
        }

        if let Some(unreachable) = self.bot_shell.room_unreachable_members.get(room_id) {
            unreachable.hash(h);
        }
        let mut shared_items_count = 0usize;
        for item in &self.bot_shell.selected_room_shared_items {
            if item.room_id == room_id {
                shared_items_count += 1;
                item.id.hash(h);
                item.title.hash(h);
                std::mem::discriminant(&item.status).hash(h);
            }
        }
        shared_items_count.hash(h);

        // Room messages: len + head id + tail digest.
        let room_msgs = self
            .bot_shell
            .room_messages_cache
            .get(room_id)
            .map(Vec::as_slice)
            .or_else(|| {
                (self.bot_shell.space_target.as_ref()
                    == Some(&BotSpaceTarget::Room(room_id.to_string())))
                .then_some(self.bot_shell.selected_room_messages.as_slice())
            })
            .unwrap_or(&[]);
        room_msgs.len().hash(h);
        if let Some(first) = room_msgs.first() {
            first.id.hash(h);
        }
        if let Some(last) = room_msgs.last() {
            last.id.hash(h);
            last.created_at_ms.hash(h);
            last.sender_label.hash(h);
            last.text.len().hash(h);
            hash_str_tail(&last.text, h);
        }

        self.bot_shell.room_messages_has_older_for(room_id).hash(h);
        (self.bot_shell.loading_room_messages_id.as_deref() == Some(room_id)).hash(h);
        (self.bot_shell.loading_older_room_messages_id.as_deref() == Some(room_id)).hash(h);
        self.bot_shell.sending_room_ids.contains(room_id).hash(h);
        self.bot_shell.unread_room_counts.get(room_id).hash(h);

        // Streaming room replies for `room_id` (order-independent hash).
        let mut streaming_count = 0usize;
        let mut streaming_acc = 0u64;
        for ((rid, bid), (sender_label, text)) in &self.bot_shell.room_streaming_replies {
            if rid == room_id {
                streaming_count += 1;
                let mut sh = DefaultHasher::new();
                bid.hash(&mut sh);
                sender_label.hash(&mut sh);
                text.len().hash(&mut sh);
                hash_str_tail(text, &mut sh);
                streaming_acc = streaming_acc.wrapping_add(sh.finish());
            }
        }
        streaming_count.hash(h);
        streaming_acc.hash(h);

        let scope_key = vibex_bot_ui::BotSpaceSnapshot::room_scope_key(room_id);
        self.hash_bot_composer_scope(&scope_key, h);
    }

    fn hash_bot_peer_popout_inputs(
        &self,
        instance_id: &str,
        bot_id: &BotId,
        h: &mut impl std::hash::Hasher,
    ) {
        self.hash_bot_common_inputs(h);

        if let Some(peer) = self
            .bot_shell
            .peer_instances
            .iter()
            .find(|p| p.instance_id.as_str() == instance_id)
        {
            true.hash(h);
            peer.display_name.hash(h);
            peer.online.hash(h);
            std::mem::discriminant(&peer.trust_tier).hash(h);
            std::mem::discriminant(&peer.transport_kind).hash(h);
            peer.last_seen_at_ms.hash(h);
        } else {
            false.hash(h);
        }

        if let Some(remote_bot) = self
            .bot_shell
            .remote_peer_bots
            .get(instance_id)
            .and_then(|bots| bots.iter().find(|b| &b.bot_id == bot_id))
        {
            true.hash(h);
            remote_bot.name.hash(h);
            remote_bot.slug.hash(h);
            remote_bot.description.hash(h);
            remote_bot.paused.hash(h);
            remote_bot.avatar_id.hash(h);
            remote_bot.avatar_color.hash(h);
            remote_bot.avatar.as_ref().map(|a| a.revision).hash(h);
            std::mem::discriminant(&remote_bot.autonomy_preset).hash(h);
        } else {
            false.hash(h);
        }

        let peer_msgs = self
            .bot_shell
            .peer_direct_messages_cache
            .get(&(instance_id.to_string(), bot_id.clone()))
            .map(Vec::as_slice)
            .or_else(|| {
                matches!(
                    self.bot_shell.space_target.as_ref(),
                    Some(BotSpaceTarget::PeerBot {
                        instance_id: cur_i,
                        bot_id: cur_b,
                    }) if cur_i == instance_id && cur_b == bot_id
                )
                .then_some(self.bot_shell.peer_direct_messages.as_slice())
            })
            .unwrap_or(&[]);
        peer_msgs.len().hash(h);
        if let Some(first) = peer_msgs.first() {
            first.id.hash(h);
        }
        // Hash the tail window (last 4 messages) in O(1) so out-of-order phase
        // or reply updates near the live tail always invalidate the digest.
        for msg in peer_msgs.iter().rev().take(4) {
            msg.id.hash(h);
            std::mem::discriminant(&msg.phase).hash(h);
            msg.updated_at_ms.hash(h);
            msg.prompt_text.len().hash(h);
            if let Some(reply) = &msg.reply_text {
                true.hash(h);
                reply.len().hash(h);
                hash_str_tail(reply, h);
            } else {
                false.hash(h);
            }
            msg.error_text.hash(h);
        }

        self.bot_shell.peer_direct_sending.hash(h);
    }
}

fn hash_hsla(color: gpui::Hsla, h: &mut impl std::hash::Hasher) {
    color.h.to_bits().hash(h);
    color.s.to_bits().hash(h);
    color.l.to_bits().hash(h);
    color.a.to_bits().hash(h);
}

fn hash_session_safety(safety: &vibex_core::AgentSessionSafety, h: &mut impl std::hash::Hasher) {
    std::mem::discriminant(&safety.permission_mode).hash(h);
    safety.ask_on_risk.hash(h);
    safety.bypass_all_permissions.hash(h);
}

fn hash_bool_btree(map: &std::collections::BTreeMap<String, bool>, h: &mut impl std::hash::Hasher) {
    map.len().hash(h);
    for (k, v) in map {
        k.hash(h);
        v.hash(h);
    }
}

/// O(1) bounded string content digest (length + first 64 bytes + last 64 bytes).
fn hash_str_tail(s: &str, h: &mut impl std::hash::Hasher) {
    let bytes = s.as_bytes();
    bytes.len().hash(h);
    let head_len = bytes.len().min(64);
    bytes[..head_len].hash(h);
    if bytes.len() > 64 {
        let tail_start = bytes.len() - 64;
        bytes[tail_start..].hash(h);
    }
}

fn hash_agent_session_summary(session: &AgentSession, h: &mut impl std::hash::Hasher) {
    session.id.hash(h);
    session.title.hash(h);
    session.project_id.hash(h);
    session.workspace_id.hash(h);
    session.workspace_root.hash(h);
    std::mem::discriminant(&session.workspace_mode).hash(h);
    session.agent_id.hash(h);
    std::mem::discriminant(&session.state).hash(h);
    hash_session_safety(&session.safety, h);
    session.updated_at_ms.hash(h);
    session.last_message_at_ms.hash(h);
    session.archived_at_ms.hash(h);
    session.deleted_at_ms.hash(h);
    std::mem::discriminant(&session.transport).hash(h);
    if let Some(terminal) = session.terminal.as_deref() {
        true.hash(h);
        terminal.terminal_id.hash(h);
        std::mem::discriminant(&terminal.activity).hash(h);
        terminal.observed_at_ms.hash(h);
        terminal.cli_title.hash(h);
    } else {
        false.hash(h);
    }
}

fn hash_timeline_summary(
    timeline: &vibex_desktop_model::TimelineModel,
    h: &mut impl std::hash::Hasher,
) {
    timeline.session_id.hash(h);
    timeline.revision.hash(h);
    timeline.items.len().hash(h);
    timeline.authoritative_end_sequence.hash(h);
    timeline.needs_authoritative_refetch.hash(h);
    timeline
        .leading_turn_start
        .as_ref()
        .map(|s| s.timestamp_ms)
        .hash(h);
    if let Some(first) = timeline.items.first() {
        first.id.hash(h);
        first.sequence.hash(h);
        first.timestamp_ms.hash(h);
        std::mem::discriminant(&first.payload_depth).hash(h);
    }
    if let Some(last) = timeline.items.last() {
        hash_timeline_tail_item(last, h);
    }
}

fn hash_timeline_tail_item(item: &TimelineItem, h: &mut impl std::hash::Hasher) {
    item.id.hash(h);
    item.sequence.hash(h);
    item.timestamp_ms.hash(h);
    std::mem::discriminant(&item.kind).hash(h);
    std::mem::discriminant(&item.payload_depth).hash(h);
    match &item.payload {
        TimelinePayload::UserMessage(msg) => {
            hash_str_tail(&msg.text, h);
            msg.attachments.len().hash(h);
        }
        TimelinePayload::AgentMessageDelta(delta) => {
            delta.chunk_index.hash(h);
            hash_str_tail(&delta.text_delta, h);
        }
        TimelinePayload::AgentMessage(msg) => {
            msg.is_final.hash(h);
            hash_str_tail(&msg.text, h);
        }
        TimelinePayload::Reasoning(reasoning) => {
            hash_str_tail(&reasoning.text, h);
        }
        TimelinePayload::ToolCall(tool) => {
            tool.tool_call_id.hash(h);
            std::mem::discriminant(&tool.status).hash(h);
            tool.summary.len().hash(h);
            tool.output_summary.as_deref().map(str::len).hash(h);
        }
        TimelinePayload::Command(cmd) => {
            cmd.command.hash(h);
            std::mem::discriminant(&cmd.status).hash(h);
            cmd.exit_code.hash(h);
            cmd.output_summary.as_deref().map(str::len).hash(h);
        }
        TimelinePayload::FileOperation(op) => {
            op.path.hash(h);
            std::mem::discriminant(&op.operation).hash(h);
            op.summary.len().hash(h);
        }
        TimelinePayload::PermissionRequest(req) => {
            req.id.hash(h);
            std::mem::discriminant(&req.status).hash(h);
        }
        TimelinePayload::ElicitationRequest(req) => {
            req.id.hash(h);
            std::mem::discriminant(&req.status).hash(h);
        }
        TimelinePayload::UiSurface(surface) => {
            surface.surface_id.hash(h);
            surface.revision.hash(h);
            std::mem::discriminant(&surface.status).hash(h);
        }
        TimelinePayload::Error(err) => {
            err.message.hash(h);
        }
        TimelinePayload::Plan(plan) => {
            plan.steps.len().hash(h);
        }
        TimelinePayload::TodoUpdate(todo) => {
            todo.title.hash(h);
            todo.items.len().hash(h);
        }
        _ => {}
    }
}

/// Applies or clears OS-level always-on-top z-order on a pop-out window.
pub(crate) fn apply_window_always_on_top(
    window: &Window,
    always_on_top: bool,
    window_title: &str,
    cx: &App,
) {
    #[cfg(target_os = "windows")]
    {
        let _ = (window_title, cx);
        windows_native::set_window_topmost(window, always_on_top);
    }

    #[cfg(target_os = "macos")]
    {
        let _ = (window_title, cx);
        macos_native::set_ns_window_floating(window, always_on_top);
    }

    #[cfg(target_os = "linux")]
    {
        if crate::bot_live_overlay::is_wayland_session() {
            let title = window_title.to_string();
            cx.background_executor()
                .spawn(async move {
                    linux_wayland_pin::set_wayland_window_pinned(&title, always_on_top);
                })
                .detach();
        } else {
            let _ = (window_title, cx);
            linux_x11_pin::set_x11_window_above(window, always_on_top);
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = (window, always_on_top, window_title, cx);
    }
}

#[cfg(target_os = "windows")]
mod windows_native {
    use gpui::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
    };

    pub(super) fn set_window_topmost(window: &Window, topmost: bool) {
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let RawWindowHandle::Win32(win32) = handle.as_raw() else {
            return;
        };
        let hwnd = HWND(win32.hwnd.get() as *mut std::ffi::c_void);
        let insert_after = if topmost {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        // SAFETY: valid HWND borrowed from the active GPUI window.
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(insert_after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

#[cfg(target_os = "macos")]
mod macos_native {
    use std::ffi::{c_char, c_void};

    use gpui::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    const NS_NORMAL_WINDOW_LEVEL: i64 = 0;
    const NS_FLOATING_WINDOW_LEVEL: i64 = 3;

    #[link(name = "objc")]
    unsafe extern "C" {
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
    }

    pub(super) fn set_ns_window_floating(window: &Window, floating: bool) {
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return;
        };
        let ns_view = appkit.ns_view.as_ptr();
        if ns_view.is_null() {
            return;
        }
        // SAFETY: exact non-variadic cast of `objc_msgSend` for `NSView::window`
        // and `NSWindow::setLevel:` (NSInteger = i64 on 64-bit macOS).
        unsafe {
            let win_sel = sel_registerName(c"window".as_ptr());
            let get_window: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
                std::mem::transmute(objc_msgSend as *const ());
            let ns_window = get_window(ns_view, win_sel);
            if ns_window.is_null() {
                return;
            }
            let level_sel = sel_registerName(c"setLevel:".as_ptr());
            let set_level: unsafe extern "C" fn(*mut c_void, *mut c_void, i64) =
                std::mem::transmute(objc_msgSend as *const ());
            let level = if floating {
                NS_FLOATING_WINDOW_LEVEL
            } else {
                NS_NORMAL_WINDOW_LEVEL
            };
            set_level(ns_window, level_sel, level);
        }
    }
}

#[cfg(target_os = "linux")]
mod linux_x11_pin {
    use std::ffi::{c_char, c_int, c_long, c_ulong, c_void};
    use std::sync::OnceLock;

    use gpui::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    const CLIENT_MESSAGE: c_int = 33;
    const SUBSTRUCTURE_NOTIFY_MASK: c_long = 1 << 19;
    const SUBSTRUCTURE_REDIRECT_MASK: c_long = 1 << 20;
    const NET_WM_STATE_REMOVE: c_long = 0;
    const NET_WM_STATE_ADD: c_long = 1;

    #[repr(C)]
    struct XClientMessageEvent {
        type_: c_int,
        serial: c_ulong,
        send_event: c_int,
        display: *mut c_void,
        window: c_ulong,
        message_type: c_ulong,
        format: c_int,
        data: [c_long; 5],
    }

    #[repr(C)]
    union XEvent {
        client: std::mem::ManuallyDrop<XClientMessageEvent>,
        pad: [c_long; 24],
    }

    type XOpenDisplayFn = unsafe extern "C" fn(*const c_char) -> *mut c_void;
    type XDefaultRootWindowFn = unsafe extern "C" fn(*mut c_void) -> c_ulong;
    type XInternAtomFn = unsafe extern "C" fn(*mut c_void, *const c_char, c_int) -> c_ulong;
    type XSendEventFn =
        unsafe extern "C" fn(*mut c_void, c_ulong, c_int, c_long, *mut XEvent) -> c_int;
    type XFlushFn = unsafe extern "C" fn(*mut c_void) -> c_int;
    type XCloseDisplayFn = unsafe extern "C" fn(*mut c_void) -> c_int;

    struct X11AboveApi {
        open_display: XOpenDisplayFn,
        default_root_window: XDefaultRootWindowFn,
        intern_atom: XInternAtomFn,
        send_event: XSendEventFn,
        flush: XFlushFn,
        close_display: XCloseDisplayFn,
    }

    static X11_ABOVE_API: OnceLock<Option<X11AboveApi>> = OnceLock::new();

    fn load_x11_above_api() -> Option<&'static X11AboveApi> {
        X11_ABOVE_API
            .get_or_init(|| unsafe {
                let flags = libc::RTLD_LAZY | libc::RTLD_LOCAL;
                let lib_x11 = libc::dlopen(c"libX11.so.6".as_ptr(), flags);
                if lib_x11.is_null() {
                    return None;
                }
                let open_ptr = libc::dlsym(lib_x11, c"XOpenDisplay".as_ptr());
                let root_ptr = libc::dlsym(lib_x11, c"XDefaultRootWindow".as_ptr());
                let intern_ptr = libc::dlsym(lib_x11, c"XInternAtom".as_ptr());
                let send_ptr = libc::dlsym(lib_x11, c"XSendEvent".as_ptr());
                let flush_ptr = libc::dlsym(lib_x11, c"XFlush".as_ptr());
                let close_ptr = libc::dlsym(lib_x11, c"XCloseDisplay".as_ptr());
                if open_ptr.is_null()
                    || root_ptr.is_null()
                    || intern_ptr.is_null()
                    || send_ptr.is_null()
                    || flush_ptr.is_null()
                    || close_ptr.is_null()
                {
                    return None;
                }
                Some(X11AboveApi {
                    open_display: std::mem::transmute::<*mut c_void, XOpenDisplayFn>(open_ptr),
                    default_root_window: std::mem::transmute::<*mut c_void, XDefaultRootWindowFn>(
                        root_ptr,
                    ),
                    intern_atom: std::mem::transmute::<*mut c_void, XInternAtomFn>(intern_ptr),
                    send_event: std::mem::transmute::<*mut c_void, XSendEventFn>(send_ptr),
                    flush: std::mem::transmute::<*mut c_void, XFlushFn>(flush_ptr),
                    close_display: std::mem::transmute::<*mut c_void, XCloseDisplayFn>(close_ptr),
                })
            })
            .as_ref()
    }

    pub(super) fn set_x11_window_above(window: &Window, above: bool) {
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let xid: c_ulong = match handle.as_raw() {
            RawWindowHandle::Xcb(xcb) => c_ulong::from(xcb.window.get()),
            RawWindowHandle::Xlib(xlib) => xlib.window as c_ulong,
            _ => return,
        };
        let Some(api) = load_x11_above_api() else {
            return;
        };
        // SAFETY: sends a standard EWMH `_NET_WM_STATE` ClientMessage toggling
        // `_NET_WM_STATE_ABOVE` on the transient X11 connection and closes it.
        unsafe {
            let dpy = (api.open_display)(std::ptr::null());
            if dpy.is_null() {
                return;
            }
            let root = (api.default_root_window)(dpy);
            let wm_state = (api.intern_atom)(dpy, c"_NET_WM_STATE".as_ptr(), 0);
            let wm_state_above = (api.intern_atom)(dpy, c"_NET_WM_STATE_ABOVE".as_ptr(), 0);
            if wm_state != 0 && wm_state_above != 0 {
                let mut ev = XEvent { pad: [0; 24] };
                ev.client = std::mem::ManuallyDrop::new(XClientMessageEvent {
                    type_: CLIENT_MESSAGE,
                    serial: 0,
                    send_event: 1,
                    display: dpy,
                    window: xid,
                    message_type: wm_state,
                    format: 32,
                    data: [
                        if above {
                            NET_WM_STATE_ADD
                        } else {
                            NET_WM_STATE_REMOVE
                        },
                        wm_state_above as c_long,
                        0,
                        1, // source indication: normal application
                        0,
                    ],
                });
                let _ = (api.send_event)(
                    dpy,
                    root,
                    0,
                    SUBSTRUCTURE_REDIRECT_MASK | SUBSTRUCTURE_NOTIFY_MASK,
                    &mut ev,
                );
                let _ = (api.flush)(dpy);
            }
            let _ = (api.close_display)(dpy);
        }
    }
}

#[cfg(target_os = "linux")]
mod linux_wayland_pin {
    use std::process::{Command, Stdio};

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(super) struct HyprlandClientMatch {
        pub address: String,
        pub floating: bool,
        pub pinned: bool,
    }

    pub(super) fn find_hyprland_client_for_popout(
        clients_json: &str,
        pid: u32,
        expected_title: &str,
    ) -> Option<HyprlandClientMatch> {
        let clients: Vec<serde_json::Value> = serde_json::from_str(clients_json).ok()?;
        let mut fallback: Option<HyprlandClientMatch> = None;
        for client in &clients {
            let c_pid = client.get("pid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            if c_pid != pid {
                continue;
            }
            if client.get("mapped").and_then(|v| v.as_bool()) == Some(false) {
                continue;
            }
            let Some(address) = client
                .get("address")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let title = client.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let initial_title = client
                .get("initialTitle")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let matched = HyprlandClientMatch {
                address: address.to_string(),
                floating: client
                    .get("floating")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                pinned: client
                    .get("pinned")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            };
            if title == expected_title || initial_title == expected_title {
                return Some(matched);
            }
            if fallback.is_none()
                && client.get("focusHistoryID").and_then(|v| v.as_i64()) == Some(0)
            {
                fallback = Some(matched);
            }
        }
        fallback
    }

    fn run_cli(program: &str, args: &[&str]) -> Option<String> {
        let mut command = Command::new(program);
        vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut command);
        let output = command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        String::from_utf8(output.stdout).ok()
    }

    pub(super) fn set_wayland_window_pinned(window_title: &str, pinned: bool) {
        if std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
            .ok()
            .is_some_and(|v| !v.trim().is_empty())
        {
            if let Some(clients_json) = run_cli("hyprctl", &["-j", "clients"])
                && let Some(matched) =
                    find_hyprland_client_for_popout(&clients_json, std::process::id(), window_title)
            {
                let addr_selector = format!("address:{}", matched.address);
                if pinned {
                    if !matched.floating {
                        let _ = run_cli("hyprctl", &["dispatch", "setfloating", &addr_selector]);
                    }
                    if !matched.pinned {
                        let _ = run_cli("hyprctl", &["dispatch", "pin", &addr_selector]);
                    }
                } else if matched.pinned {
                    let _ = run_cli("hyprctl", &["dispatch", "pin", &addr_selector]);
                }
            }
            return;
        }

        if std::env::var("SWAYSOCK")
            .ok()
            .is_some_and(|v| !v.trim().is_empty())
        {
            let escaped_title = window_title.replace('\\', "\\\\").replace('"', "\\\"");
            let rule = if pinned {
                format!(
                    "[pid={} title=\"^{escaped_title}$\"] floating enable, sticky enable",
                    std::process::id()
                )
            } else {
                format!(
                    "[pid={} title=\"^{escaped_title}$\"] sticky disable",
                    std::process::id()
                )
            };
            let _ = run_cli("swaymsg", &[&rule]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popout_manager_tracks_targets_and_cascade_slots() {
        let mut mgr = SessionPopoutManager::new();
        assert!(!mgr.has_any());
        assert!(!mgr.has_bot_popouts());

        let proj_sid = VibexSessionId::parse("session_popout_1").unwrap();
        let proj_target = SessionPopoutTarget::ProjectSession(proj_sid.clone());
        let bot_target = SessionPopoutTarget::BotRoom {
            room_id: "room_alpha".to_string(),
        };

        mgr.active_targets.insert(proj_target.clone());
        assert!(mgr.has_any());
        assert!(!mgr.has_bot_popouts());
        assert!(mgr.is_project_session_open(&proj_sid));
        assert_eq!(
            mgr.popped_out_project_session_ids(),
            vec!["session_popout_1".to_string()]
        );

        mgr.active_targets.insert(bot_target.clone());
        assert!(mgr.has_bot_popouts());
        assert!(mgr.has_bot_room("room_alpha"));
        assert!(!mgr.has_bot_room("room_beta"));

        let offsets: Vec<f32> = (0..7).map(|_| mgr.take_cascade_offset_px()).collect();
        assert_eq!(offsets[0], 0.0);
        assert_eq!(offsets[1], POPOUT_CASCADE_STEP_PX);
        assert_eq!(offsets[6], 0.0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn hyprland_client_matcher_prefers_exact_title_over_focus_fallback() {
        let json = r#"[
            {"address":"0x111","pid":4242,"mapped":true,"title":"Vibex","initialTitle":"Vibex","floating":false,"pinned":false,"focusHistoryID":0},
            {"address":"0x222","pid":4242,"mapped":true,"title":"Fix bug — Vibex","initialTitle":"Fix bug — Vibex","floating":true,"pinned":false,"focusHistoryID":1}
        ]"#;
        let matched =
            linux_wayland_pin::find_hyprland_client_for_popout(json, 4242, "Fix bug — Vibex")
                .expect("should match popout title");
        assert_eq!(matched.address, "0x222");
        assert!(matched.floating);
        assert!(!matched.pinned);
    }

    fn digest_timeline(model: &vibex_desktop_model::TimelineModel) -> u64 {
        let mut h = DefaultHasher::new();
        hash_timeline_summary(model, &mut h);
        h.finish()
    }

    #[test]
    fn timeline_summary_digest_is_stable_at_rest_and_sensitive_to_tail_deltas() {
        let sid = VibexSessionId::parse("session_digest_1").unwrap();
        let mut model = vibex_desktop_model::TimelineModel::default();
        let d0 = digest_timeline(&model);
        assert_eq!(d0, digest_timeline(&model));

        let delta_item = TimelineItem {
            id: vibex_core::TimelineItemId::parse("item_tail_1").unwrap(),
            session_id: sid.clone(),
            sequence: 1,
            timestamp_ms: 1_000,
            source: vibex_core::TimelineSource::Agent,
            kind: vibex_core::TimelineItemKind::AgentMessageDelta,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: vibex_core::TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload: TimelinePayload::AgentMessageDelta(vibex_core::AgentMessageDeltaPayload {
                text_delta: "Hello".to_string(),
                chunk_index: 1,
                phase: None,
            }),
        };
        model.replace_authoritative(sid.clone(), vec![delta_item.clone()]);
        let d1 = digest_timeline(&model);
        assert_ne!(d0, d1, "appending a timeline item must change digest");

        let mut grown_item = delta_item;
        grown_item.payload =
            TimelinePayload::AgentMessageDelta(vibex_core::AgentMessageDeltaPayload {
                text_delta: "Hello, world!".to_string(),
                chunk_index: 2,
                phase: None,
            });
        model.replace_authoritative(sid, vec![grown_item]);
        let d2 = digest_timeline(&model);
        assert_ne!(d1, d2, "streaming delta growth at tail must change digest");
    }

    #[test]
    fn str_tail_digest_tracks_head_tail_and_length_changes() {
        let hash_one = |s: &str| {
            let mut h = DefaultHasher::new();
            hash_str_tail(s, &mut h);
            h.finish()
        };
        let long_a = format!("{}MIDDLE_A{}", "a".repeat(80), "z".repeat(80));
        let long_b = format!("{}MIDDLE_A{}!", "a".repeat(80), "z".repeat(80));
        let long_c = format!("{}MIDDLE_A{}", "a".repeat(80), "y".repeat(80));
        assert_eq!(hash_one(&long_a), hash_one(&long_a));
        assert_ne!(hash_one(&long_a), hash_one(&long_b));
        assert_ne!(hash_one(&long_a), hash_one(&long_c));
    }

    #[gpui::test]
    fn popout_observation_digest_is_invariant_to_unrelated_sessions_and_sensitive_to_target(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_, cx) = cx.add_window_view(|window, cx| {
            gpui_component::init(cx);
            let wb = cx.new(|cx| VibexWorkbench::new(window, cx));
            gpui_component::Root::new(wb, window, cx)
        });
        let wb = cx.update(|window, cx| {
            let root = window
                .root::<gpui_component::Root>()
                .flatten()
                .expect("root view mounted");
            root.read(cx)
                .view()
                .clone()
                .downcast::<VibexWorkbench>()
                .expect("workbench root")
        });

        let sid_a = VibexSessionId::parse("session_popout_a").unwrap();
        let sid_b = VibexSessionId::parse("session_popout_b").unwrap();
        let target_a = SessionPopoutTarget::ProjectSession(sid_a.clone());

        cx.update(|_, cx| {
            wb.update(cx, |this, _| {
                let make_session = |sid: &VibexSessionId, title: &str| AgentSession {
                    id: sid.clone(),
                    title: title.to_string(),
                    project_id: vibex_core::ProjectId::parse("proj_1").unwrap(),
                    workspace_id: vibex_core::WorkspaceId::parse("ws_1").unwrap(),
                    workspace_root: "/tmp/ws".to_string(),
                    workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
                    agent_id: vibex_core::AgentId::parse("claude").unwrap(),
                    state: AgentSessionState::Idle,
                    safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
                    created_at_ms: 100,
                    updated_at_ms: 100,
                    last_message_at_ms: 100,
                    archived_at_ms: None,
                    deleted_at_ms: None,
                    tools: vibex_core::SessionToolSettings::default(),
                    transport: vibex_core::SessionTransport::default(),
                    terminal: None,
                };
                this.sessions = vec![
                    make_session(&sid_a, "Popout A"),
                    make_session(&sid_b, "Main Window B"),
                ];
                // Main window is viewing Session B while Session A is parked in `session_views`.
                this.view_session_id = Some(sid_b.clone());
                this.selected_session_id = Some(sid_b.clone());
                let mut view_a = SessionView::new(this.ui_state.session.content_width);
                view_a.timeline.session_id = Some(sid_a.clone());
                this.session_views
                    .insert(sid_a.as_str().to_string(), view_a);
                this.session_popouts.active_targets.insert(target_a.clone());
            });
        });

        let baseline = cx.update(|_, cx| wb.read(cx).popout_observation_digest(&target_a, cx));

        // Unrelated main-window mutations: typing in Session B, streaming in Session B,
        // toggling preview/right rail, changing another Bot room.
        cx.update(|_, cx| {
            wb.update(cx, |this, _| {
                this.sessions[1].title = "Main Window B (edited)".to_string();
                this.sessions[1].state = AgentSessionState::Running;
                this.sessions[1].updated_at_ms = 500;
                this.view.timeline.revision = this.view.timeline.revision.wrapping_add(1);
                this.view.agent_turn_pending = true;
                this.pending_agent_turn_session_ids
                    .insert(sid_b.as_str().to_string());
                this.composer_drafts.save(
                    sid_b.as_str(),
                    crate::app::ComposerDraft {
                        content: gpui_component::input::InputContent::new("typing in main window"),
                        attachments: Vec::new(),
                        command_entry: None,
                        attachment_serial: 1,
                        schedule: None,
                    },
                );
                this.code_preview_visible = !this.code_preview_visible;
                this.bot_shell
                    .composer_drafts
                    .insert("room:unrelated".to_string(), "hi room".to_string());
            });
        });
        let after_unrelated =
            cx.update(|_, cx| wb.read(cx).popout_observation_digest(&target_a, cx));
        assert_eq!(
            baseline, after_unrelated,
            "unrelated main-window mutations must leave ProjectSession popout digest unchanged"
        );

        // Target-scoped mutation on Session A must immediately invalidate the digest.
        cx.update(|_, cx| {
            wb.update(cx, |this, _| {
                if let Some(view_a) = this.session_views.get_mut(sid_a.as_str()) {
                    view_a.timeline.revision = view_a.timeline.revision.wrapping_add(1);
                }
            });
        });
        let after_target_timeline =
            cx.update(|_, cx| wb.read(cx).popout_observation_digest(&target_a, cx));
        assert_ne!(
            baseline, after_target_timeline,
            "target session timeline update must change popout digest"
        );

        // BotRoom popout digest invariance vs sensitivity.
        let room_target = SessionPopoutTarget::BotRoom {
            room_id: "room_1".to_string(),
        };
        let room_baseline =
            cx.update(|_, cx| wb.read(cx).popout_observation_digest(&room_target, cx));
        cx.update(|_, cx| {
            wb.update(cx, |this, _| {
                this.bot_shell
                    .composer_drafts
                    .insert("room:room_2".to_string(), "other room draft".to_string());
                this.bot_shell.sending_room_ids.insert("room_2".to_string());
            });
        });
        let room_after_unrelated =
            cx.update(|_, cx| wb.read(cx).popout_observation_digest(&room_target, cx));
        assert_eq!(
            room_baseline, room_after_unrelated,
            "unrelated BotRoom activity must not change room_1 popout digest"
        );

        cx.update(|_, cx| {
            wb.update(cx, |this, _| {
                this.bot_shell.room_streaming_replies.insert(
                    ("room_1".to_string(), BotId::parse("bot_alpha").unwrap()),
                    ("Alpha".to_string(), "Streaming reply...".to_string()),
                );
            });
        });
        let room_after_streaming =
            cx.update(|_, cx| wb.read(cx).popout_observation_digest(&room_target, cx));
        assert_ne!(
            room_baseline, room_after_streaming,
            "streaming reply in target room must change BotRoom popout digest"
        );
    }
}
