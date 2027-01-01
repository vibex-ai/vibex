//! Standalone pop-out session windows for Project and Bot conversations.
//!
//! Hovering the top-right corner of an active Project or Bot conversation reveals
//! a subtle "Pop out session" icon button. Clicking it detaches that conversation
//! into an independent resizable mini-window with its own always-on-top pin toggle
//! and one-click dock-back back into the main Vibex workbench window.

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    rc::Rc,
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
use vibex_core::{AgentSessionState, BotExpressionState, BotId, VibexSessionId};

use super::{
    VibexWorkbench, bot_nsh_host::BotPopoutNshState, bot_wiring::BotSpaceTarget,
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
            entry.host_view.update(cx, |_, cx| cx.notify());
        }
    }

    pub(crate) fn notify_bot_host_views(&self, cx: &mut App) {
        for (target, entry) in &self.windows {
            if target.is_bot() {
                entry.host_view.update(cx, |_, cx| cx.notify());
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
        cx.observe(&workbench, |_, _, cx| cx.notify()).detach();
        let bot_nsh_state = if target.is_bot() {
            Some(workbench.update(cx, |wb, cx| {
                wb.create_bot_popout_nsh_state(&target, window, cx)
            }))
        } else {
            None
        };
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
                let app_view = if let Some(state) = self.bot_nsh_state.as_mut() {
                    workbench.update(cx, |wb, cx| {
                        wb.sync_bot_popout_nsh_state(&target_clone, state, window, cx);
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
}
