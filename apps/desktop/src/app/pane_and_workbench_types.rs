use super::*;

impl PaneHostKey {
    /// The group this host is, when it is one.
    pub(in crate::app) fn group_id(&self) -> Option<&str> {
        match self {
            Self::Group(group_id) => Some(group_id.as_str()),
            Self::AdHoc => None,
        }
    }
}

#[derive(Clone)]
pub(in crate::app) struct SessionGroupTabDrag {
    pub(in crate::app) host: PaneHostKey,
    pub(in crate::app) session_id: String,
    pub(in crate::app) label: SharedString,
    pub(in crate::app) agent_id: String,
}

impl Render for SessionGroupTabDrag {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_2()
            .px_3()
            .py_1()
            .rounded(px(16.0))
            .border_1()
            .border_color(cx.theme().drag_border)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .shadow_md()
            .child(sidebar_agent_logo(&self.agent_id, false, cx))
            .child(self.label.clone())
    }
}

/// One session-group pane's element tree, behind a cached view boundary.
///
/// The workbench is a single entity, so every notify rebuilt every pane's
/// conversation and composer. That multiplied the cost of any repaint by the
/// number of panes, and it made a pane's own animation everyone's problem:
/// `Window::request_animation_frame` notifies the view whose tree holds the
/// animated element, and with the panes built inline that view was always the
/// workbench. A spinner or a loading shimmer in one pane therefore rebuilt the
/// whole split, every frame.
///
/// A pane that owns its element tree re-renders alone. The pane still reads the
/// workbench's state, so this view observes the workbench: any workbench notify
/// refreshes the pane exactly as the inline render did, while a notify raised
/// inside the pane — its own animation, its virtual list, its text input —
/// reaches only this entity.
pub(in crate::app) struct SessionGroupPaneView {
    pub(in crate::app) workbench: WeakEntity<VibexWorkbench>,
    pub(in crate::app) host: PaneHostKey,
    pub(in crate::app) pane_id: String,
}

impl SessionGroupPaneView {
    pub(in crate::app) fn new(
        workbench: &Entity<VibexWorkbench>,
        host: PaneHostKey,
        pane_id: String,
        cx: &mut Context<Self>,
    ) -> Self {
        // The pane renders the workbench's state, so a workbench notify has to
        // refresh it. Dropping the subscription would freeze the pane at its
        // first frame.
        cx.observe(workbench, |_, _, cx| cx.notify()).detach();
        Self {
            workbench: workbench.downgrade(),
            host,
            pane_id,
        }
    }
}

impl Render for SessionGroupPaneView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(workbench) = self.workbench.upgrade() else {
            return Empty.into_any_element();
        };
        let host = self.host.clone();
        let pane_id = self.pane_id.clone();
        let owner = cx.entity_id();
        let element = motion::with_hover_owner(owner, || {
            workbench.update(cx, |this, cx| {
                let Some(pane) = this
                    .pane_layout(&host)
                    .and_then(|layout| layout.tree.find_pane(&pane_id))
                    .cloned()
                else {
                    return Empty.into_any_element();
                };
                let element = this.render_session_group_pane(&host, pane, window, cx);
                // The pane borrowed its own view for the render pass. Hand the
                // primary back here so the invariant every non-pane path relies on
                // holds once this pane has been built.
                this.release_session_view_unweighed();
                element
            })
        });
        motion::schedule_hover_frames_for(owner, window);
        element
    }
}

/// The floating title bar's own cached render boundary.
///
/// Keeping the title bar behind its own entity lets `VibexWorkbench` shallow
/// redraws reuse the chrome via `gpui-fast` and keeps button hover fades local
/// to the title bar rather than rebuilding the whole workbench.
pub(in crate::app) struct TitleBarView {
    pub(in crate::app) workbench: WeakEntity<VibexWorkbench>,
}

impl TitleBarView {
    pub(in crate::app) fn new(workbench: &Entity<VibexWorkbench>, cx: &mut Context<Self>) -> Self {
        cx.observe(workbench, |_, _, cx| cx.notify()).detach();
        Self {
            workbench: workbench.downgrade(),
        }
    }
}

impl Render for TitleBarView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(workbench) = self.workbench.upgrade() else {
            return Empty.into_any_element();
        };
        let owner = cx.entity_id();
        let element = motion::with_hover_owner(owner, || {
            workbench.update(cx, |this, cx| this.render_title_bar(window, cx))
        });
        motion::schedule_hover_frames_for(owner, window);
        element
    }
}

/// Cached handles allowing [`SidebarView`] to pass through 30fps sidebar
/// shimmer/activity ticks without calling `workbench.update(cx)` or rebuilding
/// [`SidebarHeaderView`].
pub(in crate::app) struct SidebarShellSnapshot {
    pub(in crate::app) bot_mode: bool,
    pub(in crate::app) frosted_glass: bool,
    pub(in crate::app) header_view: Entity<SidebarHeaderView>,
    pub(in crate::app) hover_backdrop_view: Entity<SidebarHoverBackdropView>,
    pub(in crate::app) list_view: Entity<SidebarListView>,
    pub(in crate::app) sidebar_scroll: ScrollHandle,
}

/// Renders the sidebar's top navigation, mode tabs, projects toolbar, and batch
/// action bar in its own retained boundary so 30fps running-session animations
/// inside [`SidebarListView`] never rebuild the sidebar chrome.
pub(in crate::app) struct SidebarHeaderView {
    pub(in crate::app) workbench: WeakEntity<VibexWorkbench>,
}

impl SidebarHeaderView {
    pub(in crate::app) fn new(workbench: &Entity<VibexWorkbench>, cx: &mut Context<Self>) -> Self {
        cx.observe(workbench, |_, _, cx| cx.notify()).detach();
        Self {
            workbench: workbench.downgrade(),
        }
    }
}

impl Render for SidebarHeaderView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(workbench) = self.workbench.upgrade() else {
            return Empty.into_any_element();
        };
        let owner = cx.entity_id();
        let element = motion::with_hover_owner(owner, || {
            workbench.update(cx, |this, cx| this.render_agent_sidebar_header(window, cx))
        });
        motion::schedule_hover_frames_for(owner, window);
        element
    }
}

/// The sidebar's own render boundary.
///
/// The sidebar is the hottest subtree in the workbench: hover fades, the
/// collapse tween, and every streaming session-status update repaint it. Giving
/// it a view of its own keeps those repaints from rebuilding the timeline and
/// composer. Hover fades inside it are owned by this view (see
/// [`motion::with_hover_owner`]) rather than by [`VibexWorkbench`].
///
/// Because `.pinned_scrollbar(&self.sidebar_scroll)` lives inside this view,
/// `gpui-fast`'s `splice_cached` cannot splice across `SidebarView` directly.
/// On passthrough frames (when only a nested 30fps indicator inside
/// [`SidebarListView`] notified), `sync_needed` stays `false` and `render`
/// composes the cached [`SidebarHeaderView`] + [`SidebarListView`] + scrollbar
/// with zero `workbench.update()` calls, keeping [`SidebarHeaderView`] retained
/// and letting [`SidebarListView::splice_cached`] splice the animation in place.
pub(in crate::app) struct SidebarView {
    pub(in crate::app) workbench: WeakEntity<VibexWorkbench>,
    pub(in crate::app) sync_needed: bool,
    pub(in crate::app) cached_shell: Option<SidebarShellSnapshot>,
}

impl SidebarView {
    pub(in crate::app) fn new(workbench: &Entity<VibexWorkbench>, cx: &mut Context<Self>) -> Self {
        // The sidebar renders workbench state, so a workbench notify has to
        // refresh it. Dropping the subscription would freeze it on frame one.
        cx.observe(workbench, |this, _, cx| {
            this.sync_needed = true;
            cx.notify();
        })
        .detach();
        cx.observe_self(|this, _| {
            this.sync_needed = true;
        })
        .detach();
        Self {
            workbench: workbench.downgrade(),
            sync_needed: true,
            cached_shell: None,
        }
    }
}

impl Render for SidebarView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(workbench) = self.workbench.upgrade() else {
            return Empty.into_any_element();
        };
        if !self.sync_needed
            && let Some(snapshot) = self.cached_shell.as_ref()
            && !snapshot.bot_mode
        {
            let blur_target = self.workbench.clone();
            return v_flex()
                .id("agent-sidebar")
                .size_full()
                .min_w_0()
                .overflow_hidden()
                .when(!snapshot.frosted_glass, |this| this.bg(cx.theme().sidebar))
                .text_color(cx.theme().sidebar_foreground)
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    let _ = blur_target.update(cx, |this, cx| {
                        this.finish_sidebar_rename_on_blur(cx);
                    });
                })
                .child(snapshot.header_view.clone())
                .child(
                    div()
                        .id("sidebar-session-list-container")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .relative()
                        .overflow_hidden()
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .child(snapshot.hover_backdrop_view.clone()),
                        )
                        .child(
                            snapshot
                                .list_view
                                .clone()
                                .cached(StyleRefinement::default().size_full()),
                        )
                        .pinned_scrollbar(&snapshot.sidebar_scroll, ScrollbarAxis::Vertical),
                )
                .into_any_element();
        }
        self.sync_needed = false;
        let owner = cx.entity_id();
        let (element, snapshot) = motion::with_hover_owner(owner, || {
            workbench.update(cx, |this, cx| {
                let element = this.render_agent_sidebar(window, cx);
                let snapshot = this.capture_sidebar_shell_snapshot(cx);
                (element, snapshot)
            })
        });
        self.cached_shell = Some(snapshot);
        motion::schedule_hover_frames_for(owner, window);
        element
    }
}

/// The sidebar session list's own cached render boundary.
///
/// Keeping the scrollable session list inside its own `.cached()` view — while
/// the pinned scrollbar overlay sits outside it on the container — keeps
/// `Scrollbar`'s scroll-offset reads out of this view's retained dependencies.
/// `gpui-fast`'s `splice_cached` can therefore splice nested running-session
/// shimmers and spinners in place without rebuilding the project/session tree.
pub(in crate::app) struct SidebarListView {
    pub(in crate::app) workbench: WeakEntity<VibexWorkbench>,
}

impl SidebarListView {
    pub(in crate::app) fn new(workbench: &Entity<VibexWorkbench>, cx: &mut Context<Self>) -> Self {
        cx.observe(workbench, |_, _, cx| cx.notify()).detach();
        Self {
            workbench: workbench.downgrade(),
        }
    }
}

impl Render for SidebarListView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(workbench) = self.workbench.upgrade() else {
            return Empty.into_any_element();
        };
        let owner = cx.entity_id();
        let element = motion::with_hover_owner(owner, || {
            workbench.update(cx, |this, cx| this.render_sidebar_session_list(window, cx))
        });
        motion::schedule_hover_frames_for(owner, window);
        element
    }
}

/// Dedicated lightweight backdrop view for [`SIDEBAR_SESSION_LIST_HOVER_TRACK`].
///
/// Mounted as a sibling behind [`SidebarListView`] inside
/// `sidebar-session-list-container` so hover row transitions and their 180ms
/// 60fps glide frames repaint only this single pill quad instead of busting
/// [`SidebarListView`]'s `.cached()` subtree and rebuilding every sidebar row.
pub(in crate::app) struct SidebarHoverBackdropView;

impl SidebarHoverBackdropView {
    pub(in crate::app) fn new(cx: &mut Context<Self>) -> Self {
        motion::register_hover_track_backdrop_owner(
            SIDEBAR_SESSION_LIST_HOVER_TRACK,
            cx.entity_id(),
        );
        Self
    }
}

impl Render for SidebarHoverBackdropView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = cx.entity_id();
        motion::register_hover_track_backdrop_owner(SIDEBAR_SESSION_LIST_HOVER_TRACK, owner);
        let element = motion::with_hover_owner(owner, || {
            motion::hover_track_backdrop(
                SIDEBAR_SESSION_LIST_HOVER_TRACK,
                theme::hover_wash(cx.theme().is_dark()),
                cx.has_active_drag(),
            )
        });
        motion::schedule_hover_frames_for(owner, window);
        element
    }
}

/// The terminal-mode session's own render boundary.
///
/// It exists for the same reason [`TimelineView`] does: the Agent's TUI repaints
/// on its own clock, and asking the whole workbench to rebuild on every frame of
/// a full-screen CLI would redraw the sidebar and every parked pane with it.
/// Keeping the surface behind its own entity means a terminal frame refreshes
/// only the surface.
///
/// It is also the layer that owns the `Window` a [`TerminalSurface`] needs to
/// construct itself, which is why the page cannot be built inline from
/// `render_column_page`.
pub(in crate::app) struct SessionTerminalView {
    pub(in crate::app) workbench: WeakEntity<VibexWorkbench>,
}

impl SessionTerminalView {
    pub(in crate::app) fn new(workbench: &Entity<VibexWorkbench>, cx: &mut Context<Self>) -> Self {
        cx.observe(workbench, |_, _, cx| cx.notify()).detach();
        Self {
            workbench: workbench.downgrade(),
        }
    }
}

impl Render for SessionTerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(workbench) = self.workbench.upgrade() else {
            return Empty.into_any_element();
        };
        let owner = cx.entity_id();
        let element = motion::with_hover_owner(owner, || {
            workbench.update(cx, |this, cx| this.render_session_terminal_page(window, cx))
        });
        motion::schedule_hover_frames_for(owner, window);
        element
    }
}

#[derive(Clone, Copy)]
pub(in crate::app) struct TimelineBottomControlSnapshot {
    pub(in crate::app) visible: bool,
    pub(in crate::app) unread_count: u32,
    pub(in crate::app) locale: locale::ResolvedLocale,
    pub(in crate::app) reduced_motion: bool,
}

pub(in crate::app) fn render_timeline_bottom_control_element(
    workbench: &WeakEntity<VibexWorkbench>,
    session_id: Option<VibexSessionId>,
    snapshot: TimelineBottomControlSnapshot,
    cx: &App,
) -> AnyElement {
    let button = Button::new("follow-agent-bottom").small().primary();
    let button = if snapshot.unread_count > 0 {
        button.label(match snapshot.locale {
            locale::ResolvedLocale::En => format!("{} new", snapshot.unread_count),
            locale::ResolvedLocale::ZhCn => format!("{} 条新消息", snapshot.unread_count),
            locale::ResolvedLocale::ZhTw => format!("{} 條新訊息", snapshot.unread_count),
            _ => format!("{} new", snapshot.unread_count),
        })
    } else {
        button
            .icon(Icon::new(IconName::ArrowDown).size(px(14.0)))
            .tooltip(match snapshot.locale {
                locale::ResolvedLocale::En => "Scroll to conversation bottom",
                locale::ResolvedLocale::ZhCn => "滚动到会话底部",
                locale::ResolvedLocale::ZhTw => "捲動到會話底部",
                _ => "Scroll to conversation bottom",
            })
    };
    let follow_workbench = workbench.clone();
    let control = h_flex()
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .h(px(AGENT_TIMELINE_BOTTOM_CONTROL_HEIGHT_PX))
        .items_center()
        .justify_center()
        .overflow_hidden()
        .child(
            button
                // The button now sits above timeline content, so it
                // carries the elevation that explains the stacking.
                .when(cx.theme().shadow, |this| this.shadow_sm())
                .on_click(move |_, _, cx| {
                    let _ = follow_workbench.update(cx, |this, cx| {
                        this.with_session_view_for_render(session_id.as_ref(), |this| {
                            this.request_timeline_smooth_jump_to_latest();
                        });
                        cx.notify();
                    });
                }),
        );
    if snapshot.reduced_motion {
        control.into_any_element()
    } else if snapshot.visible {
        Transition::new(AGENT_TIMELINE_BOTTOM_CONTROL_TRANSITION_DURATION)
            .ease(motion::EASE.easing())
            .height(px(0.0), px(AGENT_TIMELINE_BOTTOM_CONTROL_HEIGHT_PX))
            .fade(0.0, 1.0)
            .apply(control, "agent-timeline-bottom-control-open")
            .into_any_element()
    } else {
        Transition::new(AGENT_TIMELINE_BOTTOM_CONTROL_TRANSITION_DURATION)
            .ease(motion::EASE.easing())
            .height(px(AGENT_TIMELINE_BOTTOM_CONTROL_HEIGHT_PX), px(0.0))
            .fade(1.0, 0.0)
            .apply(control, "agent-timeline-bottom-control-close")
            .into_any_element()
    }
}

/// Isolated width-transition spacer view for docked side panels (inline left
/// sidebar, docked preview / unified right panel, and docked right rail).
///
/// `AnimationElement` calls `Window::request_animation_frame()` on
/// `window.current_view()`. Applying `Transition::width` directly inside
/// `VibexWorkbench::render` therefore notified `VibexWorkbench` on every vsync
/// frame of the 200ms slide, firing every `cx.observe(workbench, ...)` boundary
/// (`SidebarView`, `TitleBarView`, `TimelineView`, `TimelineSurfaceView`,
/// `ComposerView`, `TurnPreviewRailView`, `ChildAgentRailView`). Hosting the
/// animating spacer in its own element-state-backed view keeps all animation
/// notifications local to the spacer so unchanged siblings remain retained and
/// the timeline / composer stay on their passthrough shells.
pub(in crate::app) struct DockedPanelSpacerView {
    pub(in crate::app) scope: &'static str,
    pub(in crate::app) animation_state: SidebarAnimationState,
}

impl Render for DockedPanelSpacerView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        Transition::new(SIDEBAR_INLINE_TRANSITION_DURATION)
            .ease(motion::EASE_OUT.easing())
            .width(
                px(self.animation_state.from_value),
                px(self.animation_state.target_value),
            )
            .apply(
                div().h_full().flex_none(),
                sidebar_animation_id(self.scope, self.animation_state),
            )
    }
}

/// Renders the in-flow width spacer for a docked side panel.
///
/// Resting frames emit a plain zero-overhead fixed-width `div`; travelling
/// frames mount a fresh [`DockedPanelSpacerView`] via `with_element_state`
/// (deliberately avoiding `use_keyed_state`, which observes the entity and
/// would notify `VibexWorkbench` on every frame). Keeping the outer
/// `{scope}-panel-width-slot` wrapper constant preserves the sibling panel
/// subtree's `GlobalElementId` across resting and travelling transitions.
pub(in crate::app) fn render_docked_panel_width_spacer(
    scope: &'static str,
    animation_state: SidebarAnimationState,
    animate: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let slot_id = ElementId::Name(SharedString::from(format!("{scope}-panel-width-slot")));
    let inner = if !animate || !animation_state.is_travelling() {
        div()
            .h_full()
            .flex_none()
            .w(px(animation_state.target_value))
            .into_any_element()
    } else {
        let key = sidebar_animation_id(scope, animation_state);
        let entity = window.with_global_id(key, |global_id, window| {
            window.with_element_state::<Entity<DockedPanelSpacerView>, _>(global_id, |state, _| {
                let entity = state.unwrap_or_else(|| {
                    cx.new(|_| DockedPanelSpacerView {
                        scope,
                        animation_state,
                    })
                });
                (entity.clone(), entity)
            })
        });
        entity.into_any_element()
    };
    div()
        .id(slot_id)
        .h_full()
        .flex_none()
        .child(inner)
        .into_any_element()
}

/// Horizontal anchor rule for the locked single-session conversation column
/// while a docked side panel animates open or closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum TimelineDockLockAnchor {
    /// Center the locked surface in the live sheet (`(W - locked) * 0.5`).
    /// Used when both endpoints share identical prose width and insets, or
    /// when both left and right panels travel simultaneously.
    Center,
    /// A right docked panel is travelling (the center sheet's left edge is
    /// stationary). Tracks the live viewport's natural centered column
    /// (`max((W - cap) * 0.5, inset)`) so the prose's left edge never jumps on
    /// open or close, never overlaps the left turn-preview rail, and glides
    /// smoothly into center without stalling on the left until settle.
    Start,
    /// The left inline sidebar is travelling (the center sheet's right edge is
    /// stationary). Mirror of [`Self::Start`]: tracks
    /// `min((W + cap) * 0.5, W - inset)` so the prose's right edge stays
    /// anchored while narrow and glides smoothly into center once above the
    /// content cap.
    End,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct TimelineDockWidthLock {
    /// Fixed layout width held by `TimelineSurfaceView` across the transition
    /// (the transition's target inner width `end_inner`).
    pub(in crate::app) width: f32,
    pub(in crate::app) anchor: TimelineDockLockAnchor,
    /// Effective horizontal inset inside [`Self::width`] (`session_content_insets`).
    pub(in crate::app) inset: f32,
    /// Effective prose box width inside [`Self::width`] (`timeline_content_width`).
    pub(in crate::app) prose_width: f32,
    /// Optional session content max-width cap (`Narrow` / `Standard`; `None` for `Full`).
    pub(in crate::app) content_max_width: Option<f32>,
    /// Whether `ComposerView` shares this fixed-width lock container.
    ///
    /// True when the center sheet is narrowing (`end_inner <= start_inner`,
    /// e.g. opening a panel) so `ComposerView` stays unclipped, shares the
    /// timeline's exact right edge, and avoids calling `VibexWorkbench::update`
    /// while stationary. False when expanding (`end_inner > start_inner`, e.g.
    /// closing a panel) so the composer pill smoothly expands along the
    /// retracting panel seam without clipping its right-side controls.
    pub(in crate::app) lock_composer: bool,
}

impl TimelineDockWidthLock {
    /// Horizontal offset applied to the locked [`Self::width`] surface inside a
    /// live center sheet of width `viewport_width`.
    ///
    /// Evaluates to `0.0` once `viewport_width == self.width`, guaranteeing a
    /// zero-pixel handoff when the lock releases on settle.
    pub(in crate::app) fn offset_x_for_viewport(&self, viewport_width: f32) -> f32 {
        if !viewport_width.is_finite() || viewport_width <= 0.0 {
            return 0.0;
        }
        let locked_prose_left = ((self.width - self.prose_width) * 0.5).max(0.0);
        match self.anchor {
            TimelineDockLockAnchor::Center => (viewport_width - self.width) * 0.5,
            TimelineDockLockAnchor::Start => {
                let live_prose_left = match self.content_max_width {
                    Some(cap) => ((viewport_width - cap) * 0.5).max(self.inset),
                    None => self.inset,
                };
                live_prose_left - locked_prose_left
            }
            TimelineDockLockAnchor::End => {
                let locked_prose_right = self.width - locked_prose_left;
                let live_prose_right = match self.content_max_width {
                    Some(cap) => ((viewport_width + cap) * 0.5).min(viewport_width - self.inset),
                    None => viewport_width - self.inset,
                };
                live_prose_right - locked_prose_right
            }
        }
    }

    pub(in crate::app) fn composer_lock(self) -> Option<Self> {
        self.lock_composer.then_some(self)
    }
}

/// Layout wrapper that holds a conversation surface at its target width during
/// a docked side-panel transition while translating its horizontal origin in
/// lockstep with the live laid-out sheet width.
///
/// Driving the offset from `bounds.size.width` inside `prepaint` keeps motion
/// frame-synchronized with [`DockedPanelSpacerView`] (zero clock drift) while
/// keeping `GlobalElementId` stable across resting and travelling frames.
pub(in crate::app) struct TimelineDockLockContainer {
    lock: Option<TimelineDockWidthLock>,
    fill_height: bool,
    child: AnyElement,
}

impl TimelineDockLockContainer {
    pub(in crate::app) fn new(
        lock: Option<TimelineDockWidthLock>,
        fill_height: bool,
        child: AnyElement,
    ) -> Self {
        Self {
            lock,
            fill_height,
            child,
        }
    }
}

impl Element for TimelineDockLockContainer {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = gpui::Style {
            display: gpui::Display::Flex,
            flex_direction: gpui::FlexDirection::Row,
            ..Default::default()
        };
        style.size.width = relative(1.0).into();
        style.min_size.width = px(0.0).into();
        if self.fill_height {
            style.size.height = relative(1.0).into();
            style.min_size.height = px(0.0).into();
            style.overflow = point(gpui::Overflow::Hidden, gpui::Overflow::Hidden);
        } else {
            style.flex_shrink = 0.0;
        }
        let child_layout = self.child.request_layout(window, cx);
        (window.request_layout(style, [child_layout], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let offset_x = self
            .lock
            .map(|lock| lock.offset_x_for_viewport(f32::from(bounds.size.width)))
            .unwrap_or(0.0);
        let mut prepaint_child = |window: &mut Window| {
            if offset_x.abs() >= 0.01 {
                window.with_element_offset(point(px(offset_x), px(0.0)), |window| {
                    self.child.prepaint(window, cx);
                });
            } else {
                self.child.prepaint(window, cx);
            }
        };
        if self.fill_height {
            window.with_content_mask(Some(gpui::ContentMask { bounds }), prepaint_child);
        } else {
            prepaint_child(window);
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.fill_height {
            window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                self.child.paint(window, cx);
            });
        } else {
            self.child.paint(window, cx);
        }
    }
}

pub(in crate::app) fn render_timeline_dock_locked_slot(
    lock: Option<TimelineDockWidthLock>,
    fill_height: bool,
    child: AnyElement,
) -> AnyElement {
    let inner = div()
        .when(fill_height, |el| {
            el.h_full().min_h_0().flex().flex_col().overflow_hidden()
        })
        .when_else(
            lock.is_some(),
            |el| {
                el.w(px(lock.map(|lock| lock.width).unwrap_or_default()))
                    .flex_none()
            },
            |el| el.flex_1().min_w_0(),
        )
        .child(child)
        .into_any_element();
    TimelineDockLockContainer::new(lock, fill_height, inner).into_any_element()
}

/// Cached shell handles allowing [`TimelineView`] to pass through streaming
/// delta frames (`timeline_surface_only`), 30fps transcript animations, and
/// composer/companion ticks without calling `workbench.update(cx)` — which
/// would otherwise stamp `VibexWorkbench` as written during `request_layout`
/// and force unnotified [`ComposerView`] and [`TurnPreviewRailView`] to rebuild.
pub(in crate::app) struct TimelineShellSnapshot {
    pub(in crate::app) session_id: Option<VibexSessionId>,
    pub(in crate::app) passthrough_safe: bool,
    pub(in crate::app) floating_sheets: bool,
    pub(in crate::app) locked_content_width: Option<TimelineDockWidthLock>,
    pub(in crate::app) timeline_scroll: gpui::ListState,
    pub(in crate::app) surface_view: Entity<TimelineSurfaceView>,
    pub(in crate::app) composer_view: Entity<ComposerView>,
    pub(in crate::app) rail_view: Option<Entity<TurnPreviewRailView>>,
    pub(in crate::app) bottom_control: Option<TimelineBottomControlSnapshot>,
    pub(in crate::app) live_label_frame_gate: timeline_activity::LiveLabelFrameGate,
}

pub(in crate::app) fn render_timeline_passthrough_shell(
    workbench: &WeakEntity<VibexWorkbench>,
    snapshot: &TimelineShellSnapshot,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let live_session_id = snapshot.session_id.clone();
    let down_workbench = workbench.clone();
    let down_session_id = live_session_id.clone();
    let up_workbench = workbench.clone();
    let up_session_id = live_session_id.clone();
    let up_out_workbench = workbench.clone();
    let up_out_session_id = live_session_id.clone();
    let timeline_surface = div()
        .relative()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .flex()
        .flex_col()
        .capture_any_mouse_down(move |event: &MouseDownEvent, _, cx| {
            let _ = down_workbench.update(cx, |this, cx| {
                this.with_session_view_for_render(down_session_id.as_ref(), |this| {
                    this.begin_timeline_scrollbar_interaction(event, cx)
                });
            });
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| {
            let _ = up_workbench.update(cx, |this, cx| {
                this.with_session_view_for_render(up_session_id.as_ref(), |this| {
                    this.finish_timeline_scrollbar_interaction(cx)
                });
            });
        })
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
            let _ = up_out_workbench.update(cx, |this, cx| {
                this.with_session_view_for_render(up_out_session_id.as_ref(), |this| {
                    this.finish_timeline_scrollbar_interaction(cx)
                });
            });
        })
        .child(render_timeline_dock_locked_slot(
            snapshot.locked_content_width,
            true,
            snapshot
                .surface_view
                .clone()
                .cached(StyleRefinement::default().size_full())
                .into_any_element(),
        ))
        .child(crate::gpui_ext::pinned_scrollbar_overlay(
            ElementId::Name(
                format!(
                    "timeline-pinned-scrollbar-{}",
                    live_session_id
                        .as_ref()
                        .map(VibexSessionId::as_str)
                        .unwrap_or("none")
                )
                .into(),
            ),
            &snapshot.timeline_scroll,
            ScrollbarAxis::Vertical,
            window,
            cx,
        ))
        .into_any_element();

    v_flex()
        .id("agent-workbench")
        .size_full()
        .min_h_0()
        .min_w_0()
        .justify_end()
        .overflow_hidden()
        .when(!snapshot.floating_sheets, |this| {
            this.bg(cx.theme().background)
        })
        .child(
            v_flex()
                .relative()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_hidden()
                // Preserve exact child slot index matching `render_agent_workbench_for`'s
                // empty `runtime_controls` div so `GlobalElementId`s stay identical across
                // sync and passthrough frames.
                .child(div())
                .child(timeline_surface)
                .when_some(snapshot.bottom_control, |this, control| {
                    this.child(render_timeline_bottom_control_element(
                        workbench,
                        live_session_id.clone(),
                        control,
                        cx,
                    ))
                }),
        )
        .child(render_timeline_dock_locked_slot(
            snapshot
                .locked_content_width
                .and_then(TimelineDockWidthLock::composer_lock),
            false,
            snapshot.composer_view.clone().into_any_element(),
        ))
        .when_some(snapshot.rail_view.clone(), |this, rail| {
            this.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(px(AGENT_TURN_PREVIEW_RAIL_WIDTH))
                    .child(rail),
            )
        })
        .into_any_element()
}

/// The primary timeline's own render boundary.
///
/// The timeline and composer rebuild on every streamed token, and their hover
/// washes run while scrolling. Isolating them behind this view means a sidebar
/// hover or a shell chrome repaint reuses the cached timeline instead of
/// walking every visible row again. Hover fades inside it are owned by this view
/// rather than by [`VibexWorkbench`].
///
/// Group panes keep their own [`SessionGroupPaneView`]; only the focused
/// workbench center uses this one.
pub(in crate::app) struct TimelineView {
    pub(in crate::app) workbench: WeakEntity<VibexWorkbench>,
    pub(in crate::app) sync_needed: bool,
    pub(in crate::app) passthrough_notify_only: bool,
    pub(in crate::app) last_rem_size: Pixels,
    pub(in crate::app) cached_shell: Option<TimelineShellSnapshot>,
    #[cfg(test)]
    pub(in crate::app) render_count: Cell<usize>,
}

impl TimelineView {
    pub(in crate::app) fn new(workbench: &Entity<VibexWorkbench>, cx: &mut Context<Self>) -> Self {
        // The transcript's list lives inside [`TimelineSurfaceView`], so wheel
        // frames notify only that surface and never reach the workbench. Every
        // workbench notify that arrives here is a genuine state update (scroll
        // idle, scrollbar release, older-page load, session change) and must
        // refresh this boundary instead of being dropped.
        cx.observe(workbench, |this, _, cx| {
            this.sync_needed = true;
            this.passthrough_notify_only = false;
            cx.notify();
        })
        .detach();
        cx.observe_self(|this, _| {
            if std::mem::take(&mut this.passthrough_notify_only) {
                return;
            }
            this.sync_needed = true;
        })
        .detach();
        Self {
            workbench: workbench.downgrade(),
            sync_needed: true,
            passthrough_notify_only: false,
            last_rem_size: px(0.0),
            cached_shell: None,
            #[cfg(test)]
            render_count: Cell::new(0),
        }
    }

    /// Notifies `TimelineView` to render its lightweight passthrough shell
    /// without calling `VibexWorkbench::update`.
    ///
    /// Discrete mouse-wheel smoothing updates `ListState` via
    /// `set_offset_from_scrollbar`, which queues its scroll record in
    /// `gpui-fast`'s thread-local `OFFSETS_SET` rather than immediately in
    /// `window.fast_layers.scrolls.scrolled_sources`. If `TimelineView` stayed
    /// unnotified beside a clean sibling offset reader (`TurnPreviewRailView`
    /// or `ScrollbarOverlay`), `gpui-fast 0.1.25` would enter
    /// `try_splice_prepaint`, drain `OFFSETS_SET` mid-prepaint, roll back the
    /// transaction without clearing `layer.rows.frame`, and panic in
    /// `DispatchTree::set_active_node` (`key_dispatch.rs:179`). Taking the
    /// passthrough notify skips splicing altogether while keeping
    /// `TimelineSurfaceView`'s scroll layer composited and `VibexWorkbench`
    /// untouched.
    pub(in crate::app) fn notify_passthrough_only(&mut self, cx: &mut Context<Self>) {
        self.passthrough_notify_only = true;
        cx.notify();
    }
}

impl Render for TimelineView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        self.render_count.set(self.render_count.get() + 1);
        let Some(workbench) = self.workbench.upgrade() else {
            return Empty.into_any_element();
        };
        let rem_size = window.rem_size();
        if !self.sync_needed
            && self.last_rem_size == rem_size
            && let Some(snapshot) = self.cached_shell.as_ref()
            && snapshot.passthrough_safe
        {
            // Keep the live-label frame cadence gate observing passthrough
            // frames without touching `workbench.update(cx)`.
            snapshot
                .live_label_frame_gate
                .clone()
                .observe(cx.background_executor().now(), window.refresh_interval(cx));
            return render_timeline_passthrough_shell(&self.workbench, snapshot, window, cx);
        }
        self.sync_needed = false;
        self.last_rem_size = rem_size;
        let owner = cx.entity_id();
        let (element, snapshot) = motion::with_hover_owner(owner, || {
            workbench.update(cx, |this, cx| {
                let element = this.render_agent_workbench(window, cx);
                let snapshot = this.capture_timeline_shell_snapshot(cx);
                (element, snapshot)
            })
        });
        self.cached_shell = Some(snapshot);
        motion::schedule_hover_frames_for(owner, window);
        element
    }
}

#[derive(Clone)]
pub(in crate::app) struct ComposerFloatingCompanion {
    pub(in crate::app) companion: Entity<crate::arena::Companion>,
    pub(in crate::app) lane_height: f32,
    pub(in crate::app) inset: f32,
    pub(in crate::app) content_max_width: Option<f32>,
}

/// Isolated [`crate::arena::Companion`] state for a secondary session surface
/// (such as a Side Chat tab or a non-selected split pane) so its roaming
/// entrance, patrol clock, lane width, and duel overlay never collide with the
/// main session's companion.
pub(in crate::app) struct SessionCompanionSlot {
    pub(in crate::app) companion: Entity<crate::arena::Companion>,
    pub(in crate::app) battle_active: Rc<Cell<bool>>,
    pub(in crate::app) lane_mirror: crate::arena::CompanionLaneMirror,
    pub(in crate::app) _subscriptions: Vec<Subscription>,
}

pub(in crate::app) struct ComposerShellSnapshot {
    pub(in crate::app) passthrough_safe: bool,
    pub(in crate::app) floating_companion: Option<ComposerFloatingCompanion>,
}

/// Renders the composer surface body (input, generation status, plan/queue/goal,
/// runtime cascade, action buttons) isolated from the 30fps floating
/// [`crate::arena::Companion`] lane mounted as its sibling inside
/// [`ComposerView`].
///
/// Because `InputState` reads its internal `ScrollHandle::offset()` on every
/// layout, `gpui-fast`'s `splice_layout` cannot splice across a view containing
/// both `Input` and the 30fps companion. Splitting the floating companion out
/// to [`ComposerView`] lets every 30fps companion pose tick reuse this entire
/// body subtree untouched.
pub(in crate::app) struct ComposerBodyView {
    pub(in crate::app) workbench: WeakEntity<VibexWorkbench>,
    pub(in crate::app) session_id: Option<VibexSessionId>,
    pub(in crate::app) enabled: bool,
    pub(in crate::app) pane_focused: bool,
}

impl ComposerBodyView {
    pub(in crate::app) fn new(
        workbench: &Entity<VibexWorkbench>,
        session_id: Option<VibexSessionId>,
        enabled: bool,
        pane_focused: bool,
    ) -> Self {
        Self {
            workbench: workbench.downgrade(),
            session_id,
            enabled,
            pane_focused,
        }
    }
}

impl Render for ComposerBodyView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(workbench) = self.workbench.upgrade() else {
            return Empty.into_any_element();
        };
        let session_id = self.session_id.clone();
        let enabled = self.enabled;
        let pane_focused = self.pane_focused;
        let owner = cx.entity_id();
        let element = motion::with_hover_owner(owner, || {
            workbench.update(cx, |this, cx| {
                motion::with_height_owner(owner, || {
                    this.with_session_view_for_render(session_id.as_ref(), |this| {
                        this.composer_skip_floating_companion = true;
                        let rendered = this.render_composer(window, cx, enabled, pane_focused);
                        this.composer_skip_floating_companion = false;
                        rendered
                    })
                })
            })
        });
        motion::schedule_height_morph_frames(window);
        motion::schedule_hover_frames_for(owner, window);
        element
    }
}

pub(in crate::app) fn render_composer_passthrough_shell(
    body_view: &Entity<ComposerBodyView>,
    floating_companion: Option<&ComposerFloatingCompanion>,
) -> AnyElement {
    div()
        .relative()
        .w_full()
        .min_w_0()
        .flex_none()
        .child(body_view.clone())
        .when_some(floating_companion, |this, floating| {
            this.child(
                div()
                    .id("composer-companion-floats")
                    .debug_selector(|| "composer-companion-floats".into())
                    .absolute()
                    .bottom_full()
                    .left_0()
                    .right_0()
                    .px(px(floating.inset))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .when_some(floating.content_max_width, |this, max_width| {
                                this.max_w(px(max_width))
                            })
                            .child(
                                floating.companion.clone().cached(
                                    StyleRefinement::default()
                                        .w_full()
                                        .h(px(floating.lane_height)),
                                ),
                            ),
                    ),
            )
        })
        .into_any_element()
}

/// The composer's own render boundary.
///
/// The composer is one pane's surface, but it used to be built inside the pane
/// view's render: a streamed token notifies the timeline boundary, and the
/// composer's whole element tree was rebuilt with it. As an entity it is a
/// retained subtree of its own, so only a workbench notify — the state the
/// shell owns: the session, the runtime controls, the draft — builds it again.
///
/// The composer reads the borrowed view for its session (`view_session_id` and
/// everything derived from it), so it borrows that view for its own render, the
/// way the virtual list does for its rows.
pub(in crate::app) struct ComposerView {
    pub(in crate::app) workbench: WeakEntity<VibexWorkbench>,
    pub(in crate::app) session_id: Option<VibexSessionId>,
    pub(in crate::app) enabled: bool,
    /// Whether this composer belongs to the focused pane of a split.
    ///
    /// The composer is where a selected pane says so: its box wears the focus
    /// ring, and the pane frame around it stays a quiet card edge. The
    /// single-session column has no pane to mark, so it stays false there.
    pub(in crate::app) pane_focused: bool,
    pub(in crate::app) sync_needed: bool,
    pub(in crate::app) cached_shell: Option<ComposerShellSnapshot>,
    pub(in crate::app) body_view: Entity<ComposerBodyView>,
    #[cfg(test)]
    pub(in crate::app) render_count: Cell<usize>,
}

impl ComposerView {
    pub(in crate::app) fn new(
        workbench: &Entity<VibexWorkbench>,
        session_id: Option<VibexSessionId>,
        enabled: bool,
        pane_focused: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let body_view =
            cx.new(|_| ComposerBodyView::new(workbench, session_id.clone(), enabled, pane_focused));
        // The composer renders workbench state, so a workbench notify has to
        // refresh it. Dropping the subscription would freeze it on frame one.
        // Transcript scroll frames are isolated inside [`TimelineSurfaceView`]
        // and do not notify the workbench.
        cx.observe(workbench, |this, _, cx| {
            this.sync_needed = true;
            cx.notify();
        })
        .detach();
        cx.observe_self(|this, cx| {
            this.sync_needed = true;
            let enabled = this.enabled;
            let pane_focused = this.pane_focused;
            this.body_view.update(cx, |body, cx| {
                body.enabled = enabled;
                body.pane_focused = pane_focused;
                cx.notify();
            });
        })
        .detach();
        Self {
            workbench: workbench.downgrade(),
            session_id,
            enabled,
            pane_focused,
            sync_needed: true,
            cached_shell: None,
            body_view,
            #[cfg(test)]
            render_count: Cell::new(0),
        }
    }
}

impl Render for ComposerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        self.render_count.set(self.render_count.get() + 1);
        let Some(workbench) = self.workbench.upgrade() else {
            return Empty.into_any_element();
        };
        if !self.sync_needed
            && let Some(snapshot) = self.cached_shell.as_ref()
            && snapshot.passthrough_safe
        {
            return render_composer_passthrough_shell(
                &self.body_view,
                snapshot.floating_companion.as_ref(),
            );
        }
        self.sync_needed = false;
        let session_id = self.session_id.clone();
        let enabled = self.enabled;
        let pane_focused = self.pane_focused;
        let snapshot = workbench.update(cx, |this, cx| {
            this.with_session_view_for_render(session_id.as_ref(), |this| {
                this.sync_composer_shell_snapshot(enabled, window, cx)
            })
        });
        if snapshot.passthrough_safe {
            let element = render_composer_passthrough_shell(
                &self.body_view,
                snapshot.floating_companion.as_ref(),
            );
            self.cached_shell = Some(snapshot);
            return element;
        }
        self.cached_shell = Some(snapshot);
        // Expanded or terminal composer takes the full pane height (`flex_1`)
        // and mounts any companion inline rather than floating over a timeline.
        let owner = cx.entity_id();
        let element = motion::with_hover_owner(owner, || {
            workbench.update(cx, |this, cx| {
                motion::with_height_owner(owner, || {
                    this.with_session_view_for_render(session_id.as_ref(), |this| {
                        this.render_composer(window, cx, enabled, pane_focused)
                    })
                })
            })
        });
        motion::schedule_height_morph_frames(window);
        motion::schedule_hover_frames_for(owner, window);
        element
    }
}

/// The transcript's own render boundary.
///
/// The surface mounts everything a live conversation mounts: the list, its row
/// measurements, the disclosure springs and the bottom control. `gpui::list`
/// notifies the view that painted it from inside its own wheel handler, and that
/// notify goes straight to the view's invalidator — an `observe` callback cannot
/// refuse it. Built inline in the workbench's render, every scrolled frame
/// therefore rebuilt the workbench, and with it the sidebar, the composer and
/// every group pane.
///
/// A surface that owns its element tree re-renders alone. It observes the
/// workbench, so a workbench notify still refreshes it exactly as the inline
/// render did.
pub(in crate::app) struct TimelineSurfaceView {
    pub(in crate::app) workbench: WeakEntity<VibexWorkbench>,
    /// The session whose transcript this surface draws.
    ///
    /// The surface renders the transcript of the view that is borrowed when it
    /// draws, and it draws during the paint pass — after the pane loop has handed
    /// its borrowed views back. One surface shared by every pane therefore
    /// painted the *focused* pane's conversation into all of them, over that
    /// pane's `ListState`: every pane showed the same rows at the same scroll
    /// offset, and scrolling one moved them all. A surface per session is what
    /// makes a pane's own transcript the one it paints.
    pub(in crate::app) session_id: Option<VibexSessionId>,
    #[cfg(test)]
    pub(in crate::app) render_count: Cell<usize>,
}

impl TimelineSurfaceView {
    pub(in crate::app) fn new(
        workbench: &Entity<VibexWorkbench>,
        session_id: Option<VibexSessionId>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(workbench, |_, _, cx| cx.notify()).detach();
        Self {
            workbench: workbench.downgrade(),
            session_id,
            #[cfg(test)]
            render_count: Cell::new(0),
        }
    }
}

/// Next-frame scheduling intent collected once per [`TimelineSurfaceView`]
/// render so smooth scroll chases, live row entrances, and the 30Hz streaming
/// pacer share one narrow repaint boundary without triggering `owner_animating`
/// on `TimelineSurfaceView`.
#[derive(Default, Clone, Copy)]
pub(in crate::app) struct TimelineSurfaceMotionSchedule {
    pub(in crate::app) needs_animation_frame: bool,
    pub(in crate::app) pacer_delay: Option<Duration>,
}

impl Render for TimelineSurfaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        self.render_count.set(self.render_count.get() + 1);
        let Some(workbench) = self.workbench.upgrade() else {
            return Empty.into_any_element();
        };
        let owner = cx.entity_id();
        let session_id = self.session_id.clone();
        let mut motion_schedule = TimelineSurfaceMotionSchedule::default();
        // The element is wrapped so the view's own root is a sized container:
        // `cached` applies its style to the view, and a surface that sizes
        // itself through `flex_1` inside the pane needs the wrapper to take the
        // pane's height first.
        // Note: `contain_text_selection` in `gpui-base 1.1.0` mutates the
        // `TextSelectionScopeStacks` global via `cx.global_mut` during every
        // layout/prepaint/paint pass, which invalidates gpui-fast view
        // retention across the entire window.
        let element = div()
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .child(motion::with_hover_owner(owner, || {
                workbench.update(cx, |this, cx| {
                    if this.selection_menu.is_open() {
                        this.schedule_selection_translation_overlay_sync(window);
                    }
                    this.with_session_view_for_render(session_id.as_ref(), |this| {
                        let rendered = this.render_timeline_surface(cx);
                        motion_schedule = this.collect_timeline_surface_motion_schedule(cx);
                        rendered
                    })
                })
            }))
            .into_any_element();
        motion::schedule_hover_frames_for(owner, window);
        if motion_schedule.needs_animation_frame {
            let frame_workbench = self.workbench.clone();
            let frame_session_id = self.session_id.clone();
            window.on_next_frame(move |_window, cx| {
                let Some(workbench) = frame_workbench.upgrade() else {
                    return;
                };
                let should_notify = workbench.update(cx, |this, cx| {
                    this.should_notify_timeline_motion_frame(frame_session_id.as_ref(), cx)
                });
                if should_notify {
                    cx.notify(owner);
                }
            });
        } else if let Some(delay) = motion_schedule.pacer_delay {
            let timer_workbench = self.workbench.clone();
            let timer_session_id = self.session_id.clone();
            cx.spawn(async move |surface, cx| {
                cx.background_executor()
                    .timer(delay.max(Duration::from_millis(1)))
                    .await;
                let still_has_backlog = timer_workbench
                    .update(cx, |this, cx| {
                        this.with_session_view_for_render(timer_session_id.as_ref(), |this| {
                            this.timeline_streaming_pacer.clear_timer_armed();
                            let _ = this.flush_timeline_surface_state_outside_draw(cx);
                            this.timeline_streaming_pacer.has_backlog()
                        })
                    })
                    .unwrap_or(false);
                if still_has_backlog {
                    let _ = surface.update(cx, |_, cx| cx.notify());
                }
            })
            .detach();
        }
        element
    }
}

/// The child Agent rail's own render boundary.
///
/// The rail draws whole child timelines with the timeline's own builders, so it
/// mounts everything a live conversation mounts: the running label's shimmer,
/// the thinking indicator, the disclosure springs, and the row measurements
/// those trigger. Every one of those asks for its next frame through
/// `Window::request_animation_frame`, which notifies the view whose tree holds
/// the element. Built inline in the workbench's own render, that view was the
/// workbench — and a workbench notify refreshes the sidebar, the primary
/// timeline and every group pane, so a child Agent streaming behind an open rail
/// rebuilt the whole window, main timeline included, on every display refresh.
/// A rail that owns its element tree re-renders alone. It observes the
/// workbench, so a workbench notify still refreshes it exactly as the inline
/// render did.
pub(in crate::app) struct ChildAgentRailView {
    pub(in crate::app) workbench: WeakEntity<VibexWorkbench>,
}

impl ChildAgentRailView {
    pub(in crate::app) fn new(workbench: &Entity<VibexWorkbench>, cx: &mut Context<Self>) -> Self {
        // The rail renders workbench state, so a workbench notify has to
        // refresh it. Dropping the subscription would freeze it on frame one.
        cx.observe(workbench, |_, _, cx| cx.notify()).detach();
        Self {
            workbench: workbench.downgrade(),
        }
    }
}

impl Render for ChildAgentRailView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(workbench) = self.workbench.upgrade() else {
            return Empty.into_any_element();
        };
        let owner = cx.entity_id();
        let element = motion::with_hover_owner(owner, || {
            workbench.update(cx, |this, cx| {
                this.render_child_agent_timeline_panel(window, cx)
            })
        });
        motion::schedule_hover_frames_for(owner, window);
        element
    }
}

/// The conversation turn preview rail's own retained render boundary.
///
/// Kept as a non-cached view so the hovered preview card (which overhangs to
/// the right of the narrow rail strip) paints and hit-tests natively without
/// clipping, while isolating rail hover transitions and scroll-position tick
/// highlights from `VibexWorkbench`, `TimelineView`, and `ComposerView`.
pub(in crate::app) struct TurnPreviewRailView {
    pub(in crate::app) workbench: WeakEntity<VibexWorkbench>,
    pub(in crate::app) session_id: Option<VibexSessionId>,
}

impl TurnPreviewRailView {
    pub(in crate::app) fn new(
        workbench: &Entity<VibexWorkbench>,
        session_id: Option<VibexSessionId>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(workbench, |_, _, cx| cx.notify()).detach();
        Self {
            workbench: workbench.downgrade(),
            session_id,
        }
    }
}

impl Render for TurnPreviewRailView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(workbench) = self.workbench.upgrade() else {
            return Empty.into_any_element();
        };
        let owner = cx.entity_id();
        let session_id = self.session_id.clone();
        let element = motion::with_hover_owner(owner, || {
            workbench.update(cx, |this, cx| {
                this.with_session_view_for_render(session_id.as_ref(), |this| {
                    this.render_session_pane_rail_content(cx)
                        .unwrap_or_else(|| Empty.into_any_element())
                })
            })
        });
        motion::schedule_hover_frames_for(owner, window);
        element
    }
}

/// One turn height observed during prepaint, parked under its session id until
/// that session's own view is borrowed for rendering.
pub(in crate::app) struct PendingTimelineTurnMeasurement {
    pub(in crate::app) turn_id: String,
    pub(in crate::app) measured_height: f32,
    pub(in crate::app) settled_geometry_fingerprint: Option<u64>,
}

/// Turn heights prepaint observed for a session, keyed by turn index.
pub(in crate::app) type PendingTimelineTurnMeasurements =
    BTreeMap<usize, PendingTimelineTurnMeasurement>;

#[derive(Clone)]
pub(in crate::app) struct TimelineTurnRenderParams {
    pub(in crate::app) turn: Rc<TimelineConversationTurn>,
    pub(in crate::app) turn_index: usize,
    pub(in crate::app) is_first: bool,
    pub(in crate::app) is_last: bool,
    pub(in crate::app) expected_row_height: f32,
    pub(in crate::app) geometry_fingerprint: u64,
}

/// Retained `.cached()` view boundary for a single settled conversation turn.
///
/// Settled turns contain no 30fps animations and rarely change once finalized.
/// Wrapping each settled turn whose height has converged in its own `.cached()`
/// view lets streaming delta repaints of the active tail turn reuse every
/// visible settled turn's retained prepaint and paint records untouched, while
/// keeping nested `TimelineSurfaceView::splice_cached` intact because every
/// retained turn boundary is itself `.cached()`.
pub(in crate::app) struct TimelineTurnView {
    pub(in crate::app) workbench: WeakEntity<VibexWorkbench>,
    pub(in crate::app) session_id: Option<VibexSessionId>,
    pub(in crate::app) params: Rc<RefCell<TimelineTurnRenderParams>>,
    #[cfg(test)]
    pub(in crate::app) render_count: Cell<usize>,
}

impl Render for TimelineTurnView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        self.render_count.set(self.render_count.get() + 1);
        let Some(workbench) = self.workbench.upgrade() else {
            return Empty.into_any_element();
        };
        let owner = cx.entity_id();
        let session_id = self.session_id.clone();
        let params = self.params.borrow().clone();
        let element = motion::with_hover_owner(owner, || {
            workbench.update(cx, |this, cx| {
                this.with_session_view_for_render(session_id.as_ref(), |this| {
                    this.render_timeline_turn(
                        &params.turn,
                        params.turn_index,
                        params.is_first,
                        params.is_last,
                        window,
                        cx,
                    )
                })
            })
        });
        motion::schedule_hover_frames_for(owner, window);
        let expected_row_height = params.expected_row_height;
        let geometry_fingerprint = params.geometry_fingerprint;
        let turn_index = params.turn_index;
        let turn_id = params.turn.id.clone();
        let measure_workbench = self.workbench.clone();
        let measure_session_id: Option<SharedString> = session_id
            .as_ref()
            .map(|id| SharedString::from(id.as_str()));
        // Safety net: `.cached(w_full().h(row_height))` hides the turn's true
        // intrinsic height from the outer list row wrapper. If a rebuilt
        // `TimelineTurnView` ever lays out taller or shorter than
        // `expected_row_height` (e.g. after an async image load, font change,
        // or direct UI surface state mutation), defer the true height so the
        // row resizes instead of clipping or leaving blank space. When the
        // height still matches, this reads zero entities and adds zero
        // retained dependencies.
        div()
            .w_full()
            .min_w_0()
            .on_prepaint(move |bounds, _, cx| {
                let measured_height = f32::from(bounds.size.height);
                if !measured_height.is_finite() || measured_height <= 0.0 {
                    return;
                }
                let normalized = measured_height.ceil().max(72.0);
                if (normalized - expected_row_height).abs() < 1.0 {
                    return;
                }
                let Some(entity) = measure_workbench.upgrade() else {
                    return;
                };
                entity.update(cx, |this, cx| {
                    this.defer_timeline_turn_height(
                        measure_session_id.as_deref(),
                        turn_index,
                        turn_id.clone(),
                        measured_height,
                        Some(geometry_fingerprint),
                        cx,
                    );
                });
            })
            .child(element)
            .into_any_element()
    }
}

pub(in crate::app) struct CachedTimelineTurnView {
    pub(in crate::app) entity: Entity<TimelineTurnView>,
    pub(in crate::app) params: Rc<RefCell<TimelineTurnRenderParams>>,
    pub(in crate::app) fingerprint: u64,
}

#[derive(Clone)]
pub(in crate::app) struct ElapsedDurationPayload {
    pub(in crate::app) prefix: SharedString,
    pub(in crate::app) started_at_ms: i64,
}

/// Isolated `.cached()` elapsed-time label (`Worked for Xs`) for an active turn.
///
/// Sits over an invisible layout sizer inside the turn header so 1s duration
/// ticks splice only this tiny text label inside `TimelineSurfaceView` whenever
/// the formatted label keeps its character width, falling back to a full
/// surface refresh only on digit-count transitions (`9s` -> `10s`, `59s` -> `1m 0s`).
pub(in crate::app) struct ElapsedDurationView {
    pub(in crate::app) payload: Rc<RefCell<ElapsedDurationPayload>>,
    #[cfg(test)]
    pub(in crate::app) render_count: Cell<usize>,
}

impl Render for ElapsedDurationView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        self.render_count.set(self.render_count.get() + 1);
        let payload = self.payload.borrow().clone();
        let duration = format_compact_duration(payload.started_at_ms, None);
        let label = format!("{} {duration}", payload.prefix);
        div()
            .size_full()
            .flex()
            .items_center()
            .whitespace_nowrap()
            .child(label)
    }
}

pub(in crate::app) struct CachedElapsedDurationView {
    pub(in crate::app) entity: Entity<ElapsedDurationView>,
    pub(in crate::app) payload: Rc<RefCell<ElapsedDurationPayload>>,
    pub(in crate::app) sized_label_chars: usize,
}

/// Where a session tab would land inside a group workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum SessionGroupPaneDropRegion {
    /// Merge into the pane's tab strip.
    TabGroup,
    /// Replace the pane's visible session.
    Content,
    Right,
    Bottom,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct SessionGroupPaneDropTarget {
    pub(in crate::app) pane_id: String,
    pub(in crate::app) region: SessionGroupPaneDropRegion,
}

/// The pane the plain session view answers to while a drag hovers it.
///
/// The view is not a workspace, but a drop on it seeds the ad-hoc split with
/// the selected session in this pane, so the target a drag claims names the
/// pane the dropped session will land beside.
pub(in crate::app) const SINGLE_SESSION_DROP_PANE_ID: &str =
    vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID;

/// Whether a sidebar row can open in a new pane of the ad-hoc split.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum OpenInSplitAvailability {
    Available,
    /// No session is selected, the row is the selected session, or the row's
    /// session is on its way out. A click on the row is an ordinary click.
    NothingToSplitBeside,
    /// The split in front already has `SESSION_GROUP_PANE_LIMIT` panes. The
    /// gesture is refused in place: the reader stays on the split.
    PaneLimitReached,
}

/// Whether the ad-hoc split on screen can become a session group, and why not
/// when it cannot.
///
/// A group is single-Worktree — `RemoteSessionGroup.workspace_id` and the
/// mobile Worktree cards depend on it — so only a split whose every session
/// shares one Worktree qualifies, even though the split itself may mix them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) enum SaveSplitAsGroupAvailability {
    /// Every session shares `workspace_id` of `project_id`; `session_ids` are
    /// the split's sessions in reading order.
    Available {
        project_id: String,
        workspace_id: String,
        session_ids: Vec<String>,
    },
    /// The split holds fewer than two sessions; a group of one is not a
    /// workspace.
    TooFewSessions,
    /// The split's sessions span more than one Worktree.
    MixedWorktrees,
    /// One of the split's sessions already belongs to a session group, which
    /// a session can only do once.
    AlreadyGrouped,
}

impl SaveSplitAsGroupAvailability {
    /// The reason the action is disabled, for its tooltip.
    pub(in crate::app) fn disabled_reason(&self) -> Option<&'static str> {
        match self {
            Self::Available { .. } => None,
            Self::TooFewSessions => Some(locale::text(
                "Save as group needs at least two sessions in the split.",
                "至少需要两个会话才能存为会话组。",
                "至少需要兩個會話才能存為會話組。",
            )),
            Self::MixedWorktrees => Some(locale::text(
                "Save as group needs every pane in one Worktree.",
                "所有面板都在同一个 Worktree 下时才能存为会话组。",
                "所有面板都在同一個 Worktree 下時才能存為會話組。",
            )),
            Self::AlreadyGrouped => Some(locale::text(
                "A session in this split already belongs to a session group.",
                "此分屏中有会话已属于某个会话组。",
                "此分割中有會話已屬於某個會話組。",
            )),
        }
    }
}

/// Which tab of which pane a dragged session tab would land next to.
///
/// The preview panel resolves the same question with its own
/// `PreviewTabDropTarget`; a group pane keeps a separate one because the two
/// surfaces hold different tab sets and never share a strip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct SessionGroupTabDropTarget {
    pub(in crate::app) pane_id: String,
    pub(in crate::app) session_id: String,
    pub(in crate::app) after: bool,
}

/// The region of `pane_bounds` a drag at `position` asks for, or `None` when
/// the pointer is not inside that pane.
///
/// GPUI calls every `on_drag_move` listener in the window on every move, so all
/// panes resolve the same pointer against their own bounds and the answer has to
/// say which pane owns the move. Without that, the pane painted last claimed the
/// shared drop target, and the pane actually under the pointer fell back to
/// "merge into this pane" — a no-op for the pane a tab came from, which is why a
/// drag inside its own pane did nothing while a drag onto another pane split it.
///
/// `same_pane` is whether the dragged session already lives in this pane. Such a
/// drag cannot reorder anything, so the middle of its own pane reads as a
/// request to split on the axis the pointer left the pane's center along.
pub(in crate::app) fn session_group_pane_drop_region(
    pane_bounds: Bounds<Pixels>,
    position: Point<Pixels>,
    same_pane: bool,
) -> Option<SessionGroupPaneDropRegion> {
    if !pane_bounds.contains(&position) {
        return None;
    }
    let region = if position.y >= pane_bounds.origin.y + pane_bounds.size.height * 0.72 {
        SessionGroupPaneDropRegion::Bottom
    } else if position.x >= pane_bounds.origin.x + pane_bounds.size.width * 0.5 {
        SessionGroupPaneDropRegion::Right
    } else if position.y <= pane_bounds.origin.y + pane_bounds.size.height * 0.28 {
        SessionGroupPaneDropRegion::TabGroup
    } else {
        SessionGroupPaneDropRegion::Content
    };
    if same_pane && region == SessionGroupPaneDropRegion::Content {
        let center = pane_bounds.center();
        return Some(
            if (position.x - center.x).abs() >= (position.y - center.y).abs() {
                SessionGroupPaneDropRegion::Right
            } else {
                SessionGroupPaneDropRegion::Bottom
            },
        );
    }
    Some(region)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct SidebarGroupDragState {
    pub(in crate::app) runtime_id: String,
    pub(in crate::app) group_id: String,
    pub(in crate::app) scope: SidebarOrganizationScope,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum SidebarOrganizationDropPosition {
    Before,
    Into,
    After,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct SidebarOrganizationDropTarget {
    pub(in crate::app) runtime_id: String,
    pub(in crate::app) moving: Vec<SidebarOrganizationItem>,
    pub(in crate::app) target: SidebarOrganizationItem,
    pub(in crate::app) position: SidebarOrganizationDropPosition,
}

#[derive(Clone)]
pub(in crate::app) struct SidebarProjectMenuTarget {
    pub(in crate::app) runtime_id: String,
    pub(in crate::app) is_focal: bool,
    pub(in crate::app) editable: bool,
    pub(in crate::app) project_id: ProjectId,
    /// The name the menu shows, which is the reader's language for the
    /// temporary session project.
    pub(in crate::app) project_name: String,
    /// The project's own recorded name, used where a filesystem name is what is
    /// being matched — the history importer's search field is seeded with it.
    pub(in crate::app) project_search_name: String,
    pub(in crate::app) import_workspace: (String, WorkspaceMode),
    pub(in crate::app) auto_continue_enabled: bool,
}

pub(in crate::app) struct SidebarFolderMenuTarget {
    pub(in crate::app) runtime_id: String,
    pub(in crate::app) is_focal: bool,
    pub(in crate::app) editable: bool,
    pub(in crate::app) folder_id: String,
    pub(in crate::app) folder_name: String,
    pub(in crate::app) project_id: Option<String>,
    pub(in crate::app) workspace_id: Option<String>,
    pub(in crate::app) auto_archive_after_days: Option<u8>,
}

#[derive(Clone)]
pub(in crate::app) struct SidebarToolbarMoreMenuState {
    pub(in crate::app) strings: &'static Strings,
    pub(in crate::app) hierarchy_mode: SidebarHierarchyMode,
    pub(in crate::app) batch_mode: bool,
    pub(in crate::app) sessions_empty: bool,
    pub(in crate::app) import_disabled: bool,
    pub(in crate::app) target_runtime_id: Option<String>,
    pub(in crate::app) target_editable: bool,
    pub(in crate::app) is_grouped_mode: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum SidebarContextMenuTarget {
    Project(String),
    Session(String),
    Folder(String),
    Group(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum SidebarRenameTarget {
    Session(VibexSessionId),
    TitleSession(VibexSessionId),
    Project(ProjectId),
    Folder(String),
    Group(String),
}

#[derive(Clone)]
pub(in crate::app) struct NewSessionAgentDrag {
    pub(in crate::app) agent_id: String,
    pub(in crate::app) label: SharedString,
    pub(in crate::app) brand_identity: String,
}

impl Render for NewSessionAgentDrag {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_2()
            .px_3()
            .py_1()
            .rounded(px(18.0))
            .border_1()
            .border_color(cx.theme().drag_border)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .shadow_md()
            .child(runtime_agent_icon(&self.brand_identity))
            .child(self.label.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct NewSessionAgentDropTarget {
    pub(in crate::app) agent_id: String,
    pub(in crate::app) after: bool,
}

/// A change of the Agent the new-session sentence is wearing.
///
/// The page's mark is the one picture of the Agent the reader has before the
/// session exists, so it cross-cuts rather than swaps: the outgoing mark stays
/// in place and falls away while the incoming one arrives from above it. Only
/// one mark-sized box is involved, because the sentence around it must not move
/// under the reader's hand.
///
/// The entry keeps the two identities rather than the two icons: an identity is
/// the string the desktop, the phone and the terminal all agree a mark is found
/// by, so the cut cannot draw one Agent's face where another's was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct NewSessionLogoSwap {
    /// The Agent the sentence was wearing when the switch began.
    pub(in crate::app) from: String,
    /// The Agent it is changing to.
    pub(in crate::app) to: String,
    /// When the switch began.
    ///
    /// The pair is held for exactly as long as the cut runs: an element's own
    /// animation clock is stable across re-renders, but the *pair* is state, and
    /// a page that repainted for some other reason must not find the switch
    /// gone. Reading the clock here is what ends it, once, on the right frame.
    pub(in crate::app) started: Instant,
}

impl NewSessionLogoSwap {
    /// Whether the cut has run its course.
    pub(in crate::app) fn settled(&self) -> bool {
        self.started.elapsed() >= NEW_SESSION_LOGO_SWAP.total().mul_f32(motion::speed_scale())
    }
}

/// Per-runtime snapshot of new-session state preserved across focal instance
/// switches so switching between visited instances does not flash an empty
/// initial new-session page while the fresh overview is in flight.
#[derive(Clone)]
pub(in crate::app) struct CachedAuthorityNewSessionState {
    pub(in crate::app) agent_snapshots: Vec<AgentSnapshotEntry>,
    pub(in crate::app) runtime_provider_profiles: Vec<ProviderProfileSummary>,
    pub(in crate::app) runtime_catalog: Option<Arc<SessionRuntimeOptionCatalog>>,
    pub(in crate::app) agent_auth_contexts: BTreeMap<String, AgentAuthContext>,
    pub(in crate::app) agent_subscription_quotas: BTreeMap<String, AgentSubscriptionQuota>,
    pub(in crate::app) new_session_agent_id: Option<AgentId>,
    pub(in crate::app) new_session_runtime_selection: Option<SessionRuntimeSelection>,
    pub(in crate::app) new_session_workspace: NewSessionWorkspaceState,
    pub(in crate::app) new_session_folder_id: Option<String>,
    pub(in crate::app) new_session_group_id: Option<String>,
}

pub(in crate::app) const AUTHORITY_WORKBENCH_CACHE_LIMIT: usize = 6;
pub(in crate::app) const AUTHORITY_PARKED_SESSION_VIEW_LIMIT: usize = 4;

pub(in crate::app) struct CachedAuthorityWorkbenchState {
    pub(in crate::app) sessions: Vec<AgentSession>,
    pub(in crate::app) workspaces: Vec<(ProjectRecord, WorkspaceRecord)>,
    pub(in crate::app) workspace_contexts: BTreeMap<String, WorkspaceContextProjection>,
    pub(in crate::app) selected_session_id: Option<VibexSessionId>,
    pub(in crate::app) view_session_id: Option<VibexSessionId>,
    pub(in crate::app) active_view: Option<SessionView>,
    pub(in crate::app) session_views: BTreeMap<String, SessionView>,
    pub(in crate::app) session_view_lru: VecDeque<String>,
    pub(in crate::app) session_search_index: BTreeMap<String, SessionSearchIndexEntry>,
}

#[derive(Clone)]
pub(in crate::app) enum RemoteWorkspaceImageCacheEntry {
    Loading,
    Ready(PathBuf),
    Failed,
}

#[derive(Clone)]
pub(in crate::app) struct ComposerTerminalDrag {
    pub(in crate::app) terminal_id: String,
    pub(in crate::app) label: SharedString,
}

impl Render for ComposerTerminalDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_2()
            .px_3()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(cx.theme().drag_border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .shadow_md()
            .child(Icon::new(IconName::SquareTerminal).small())
            .child(self.label.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct ComposerTerminalDropTarget {
    pub(in crate::app) pane_id: String,
    pub(in crate::app) terminal_id: String,
    pub(in crate::app) after: bool,
}

pub(in crate::app) const COMPOSER_TERMINAL_MAIN_PANE_ID: &str = "composer-terminal-pane-main";
pub(in crate::app) const COMPOSER_TERMINAL_PANE_LIMIT: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct ComposerTerminalPane {
    pub(in crate::app) id: String,
    pub(in crate::app) terminal_ids: Vec<String>,
    pub(in crate::app) active_terminal_id: Option<String>,
}

impl ComposerTerminalPane {
    pub(in crate::app) fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            terminal_ids: Vec::new(),
            active_terminal_id: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::app) enum ComposerTerminalSplitNode {
    Pane {
        pane: ComposerTerminalPane,
    },
    Split {
        id: String,
        direction: SplitDirection,
        children: Vec<ComposerTerminalSplitNode>,
        sizes: Vec<f32>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum ComposerTerminalPaneDropRegion {
    TabGroup,
    Left,
    Right,
    Top,
    Bottom,
    Content,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct ComposerTerminalPaneDropTarget {
    pub(in crate::app) pane_id: String,
    pub(in crate::app) region: ComposerTerminalPaneDropRegion,
}

/// Resolves which split or merge region a dragged terminal tab targets inside a
/// pane's content bounds, or `None` when the pointer is outside or the drop
/// would be a no-op (such as splitting a single-tab pane with itself).
pub(in crate::app) fn composer_terminal_pane_drop_region(
    content_bounds: Bounds<Pixels>,
    position: Point<Pixels>,
    same_pane: bool,
    same_pane_tab_count: usize,
    can_split_more: bool,
) -> Option<ComposerTerminalPaneDropRegion> {
    if !content_bounds.contains(&position) {
        return None;
    }
    let w = content_bounds.size.width.max(px(1.0));
    let h = content_bounds.size.height.max(px(1.0));
    let rel_x = (position.x - content_bounds.origin.x) / w;
    let rel_y = (position.y - content_bounds.origin.y) / h;

    if same_pane {
        if same_pane_tab_count <= 1 || !can_split_more {
            return None;
        }
        return Some(if rel_y <= 0.25 {
            ComposerTerminalPaneDropRegion::Top
        } else if rel_y >= 0.75 {
            ComposerTerminalPaneDropRegion::Bottom
        } else if rel_x < 0.50 {
            ComposerTerminalPaneDropRegion::Left
        } else {
            ComposerTerminalPaneDropRegion::Right
        });
    }

    if can_split_more {
        if rel_y <= 0.25 {
            return Some(ComposerTerminalPaneDropRegion::Top);
        }
        if rel_y >= 0.75 {
            return Some(ComposerTerminalPaneDropRegion::Bottom);
        }
        if rel_x <= 0.28 {
            return Some(ComposerTerminalPaneDropRegion::Left);
        }
        if rel_x >= 0.72 {
            return Some(ComposerTerminalPaneDropRegion::Right);
        }
    }
    Some(ComposerTerminalPaneDropRegion::Content)
}

/// Manages split panes for the bottom / composer terminal bar.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::app) struct ComposerTerminalSplitState {
    pub(in crate::app) root: ComposerTerminalSplitNode,
    pub(in crate::app) focused_pane_id: String,
    next_id: u64,
}

impl Default for ComposerTerminalSplitState {
    fn default() -> Self {
        Self {
            root: ComposerTerminalSplitNode::Pane {
                pane: ComposerTerminalPane::new(COMPOSER_TERMINAL_MAIN_PANE_ID),
            },
            focused_pane_id: COMPOSER_TERMINAL_MAIN_PANE_ID.to_string(),
            next_id: 1,
        }
    }
}

impl ComposerTerminalSplitState {
    pub(in crate::app) fn clear(&mut self) {
        self.root = ComposerTerminalSplitNode::Pane {
            pane: ComposerTerminalPane::new(COMPOSER_TERMINAL_MAIN_PANE_ID),
        };
        self.focused_pane_id = COMPOSER_TERMINAL_MAIN_PANE_ID.to_string();
    }

    pub(in crate::app) fn pane_count(&self) -> usize {
        fn count(node: &ComposerTerminalSplitNode) -> usize {
            match node {
                ComposerTerminalSplitNode::Pane { .. } => 1,
                ComposerTerminalSplitNode::Split { children, .. } => {
                    children.iter().map(count).sum()
                }
            }
        }
        count(&self.root)
    }

    pub(in crate::app) fn is_split(&self) -> bool {
        self.pane_count() > 1
    }

    pub(in crate::app) fn find_pane(&self, pane_id: &str) -> Option<&ComposerTerminalPane> {
        fn find<'a>(
            node: &'a ComposerTerminalSplitNode,
            pane_id: &str,
        ) -> Option<&'a ComposerTerminalPane> {
            match node {
                ComposerTerminalSplitNode::Pane { pane } => (pane.id == pane_id).then_some(pane),
                ComposerTerminalSplitNode::Split { children, .. } => {
                    children.iter().find_map(|child| find(child, pane_id))
                }
            }
        }
        find(&self.root, pane_id)
    }

    fn find_pane_mut(&mut self, pane_id: &str) -> Option<&mut ComposerTerminalPane> {
        fn find_mut<'a>(
            node: &'a mut ComposerTerminalSplitNode,
            pane_id: &str,
        ) -> Option<&'a mut ComposerTerminalPane> {
            match node {
                ComposerTerminalSplitNode::Pane { pane } => (pane.id == pane_id).then_some(pane),
                ComposerTerminalSplitNode::Split { children, .. } => children
                    .iter_mut()
                    .find_map(|child| find_mut(child, pane_id)),
            }
        }
        find_mut(&mut self.root, pane_id)
    }

    pub(in crate::app) fn first_pane_id(&self) -> String {
        fn first(node: &ComposerTerminalSplitNode) -> Option<&str> {
            match node {
                ComposerTerminalSplitNode::Pane { pane } => Some(pane.id.as_str()),
                ComposerTerminalSplitNode::Split { children, .. } => {
                    children.iter().find_map(first)
                }
            }
        }
        first(&self.root)
            .unwrap_or(COMPOSER_TERMINAL_MAIN_PANE_ID)
            .to_string()
    }

    pub(in crate::app) fn pane_containing_terminal(&self, terminal_id: &str) -> Option<String> {
        fn find(node: &ComposerTerminalSplitNode, terminal_id: &str) -> Option<String> {
            match node {
                ComposerTerminalSplitNode::Pane { pane } => pane
                    .terminal_ids
                    .iter()
                    .any(|id| id == terminal_id)
                    .then(|| pane.id.clone()),
                ComposerTerminalSplitNode::Split { children, .. } => {
                    children.iter().find_map(|child| find(child, terminal_id))
                }
            }
        }
        find(&self.root, terminal_id)
    }

    pub(in crate::app) fn focused_active_terminal_id(&self) -> Option<String> {
        self.find_pane(&self.focused_pane_id)
            .and_then(|pane| pane.active_terminal_id.clone())
            .or_else(|| {
                let first_id = self.first_pane_id();
                self.find_pane(&first_id)
                    .and_then(|pane| pane.active_terminal_id.clone())
            })
    }

    pub(in crate::app) fn visible_active_terminal_ids(&self) -> BTreeSet<String> {
        fn collect(node: &ComposerTerminalSplitNode, out: &mut BTreeSet<String>) {
            match node {
                ComposerTerminalSplitNode::Pane { pane } => {
                    if let Some(active) = pane.active_terminal_id.as_ref() {
                        out.insert(active.clone());
                    }
                }
                ComposerTerminalSplitNode::Split { children, .. } => {
                    for child in children {
                        collect(child, out);
                    }
                }
            }
        }
        let mut active = BTreeSet::new();
        collect(&self.root, &mut active);
        active
    }

    pub(in crate::app) fn ordered_terminal_ids(&self) -> Vec<String> {
        fn collect(node: &ComposerTerminalSplitNode, out: &mut Vec<String>) {
            match node {
                ComposerTerminalSplitNode::Pane { pane } => {
                    out.extend(pane.terminal_ids.iter().cloned());
                }
                ComposerTerminalSplitNode::Split { children, .. } => {
                    for child in children {
                        collect(child, out);
                    }
                }
            }
        }
        let mut ids = Vec::new();
        collect(&self.root, &mut ids);
        ids
    }

    pub(in crate::app) fn can_split_from_pane(
        &self,
        source_pane_id: &str,
        target_pane_id: &str,
    ) -> bool {
        let Some(source) = self.find_pane(source_pane_id) else {
            return false;
        };
        if source_pane_id == target_pane_id {
            source.terminal_ids.len() > 1 && self.pane_count() < COMPOSER_TERMINAL_PANE_LIMIT
        } else {
            source.terminal_ids.len() <= 1 || self.pane_count() < COMPOSER_TERMINAL_PANE_LIMIT
        }
    }

    /// Reconciles the split tree against the live ordered list of composer
    /// terminal ids, pruning dead terminals and empty panes while keeping
    /// existing splits intact.
    pub(in crate::app) fn sync_terminals(
        &mut self,
        ordered_terminal_ids: &[String],
        preferred_active_id: Option<&str>,
    ) {
        let live: BTreeSet<&str> = ordered_terminal_ids.iter().map(String::as_str).collect();
        if live.is_empty() {
            self.clear();
            return;
        }

        // Single-pane layout mirrors `ordered_terminal_ids` directly so tab
        // order changes stay exact without split drift.
        if !self.is_split() {
            let pane_id = self.first_pane_id();
            if let Some(pane) = self.find_pane_mut(&pane_id) {
                pane.terminal_ids = ordered_terminal_ids.to_vec();
                if let Some(preferred) = preferred_active_id.filter(|id| live.contains(*id)) {
                    pane.active_terminal_id = Some(preferred.to_string());
                } else if !pane
                    .active_terminal_id
                    .as_deref()
                    .is_some_and(|id| live.contains(id))
                {
                    pane.active_terminal_id = pane.terminal_ids.first().cloned();
                }
            }
            self.focused_pane_id = pane_id;
            return;
        }

        let mut placed = BTreeSet::new();
        fn filter_node(
            node: &mut ComposerTerminalSplitNode,
            live: &BTreeSet<&str>,
            placed: &mut BTreeSet<String>,
        ) {
            match node {
                ComposerTerminalSplitNode::Pane { pane } => {
                    pane.terminal_ids
                        .retain(|id| live.contains(id.as_str()) && placed.insert(id.clone()));
                    if !pane
                        .active_terminal_id
                        .as_deref()
                        .is_some_and(|id| pane.terminal_ids.iter().any(|item| item == id))
                    {
                        pane.active_terminal_id = pane.terminal_ids.first().cloned();
                    }
                }
                ComposerTerminalSplitNode::Split { children, .. } => {
                    for child in children {
                        filter_node(child, live, placed);
                    }
                }
            }
        }
        filter_node(&mut self.root, &live, &mut placed);
        self.prune_empty_panes();

        let target_pane = if self.find_pane(&self.focused_pane_id).is_some() {
            self.focused_pane_id.clone()
        } else {
            self.first_pane_id()
        };
        if let Some(pane) = self.find_pane_mut(&target_pane) {
            for id in ordered_terminal_ids {
                if placed.insert(id.clone()) {
                    pane.terminal_ids.push(id.clone());
                }
            }
            if pane.active_terminal_id.is_none() {
                pane.active_terminal_id = pane.terminal_ids.first().cloned();
            }
        }
        if self.find_pane(&self.focused_pane_id).is_none() {
            self.focused_pane_id = self.first_pane_id();
        }
        if let Some(preferred) = preferred_active_id
            && self.focused_active_terminal_id().as_deref() != Some(preferred)
        {
            self.focus_terminal(preferred);
        }
    }

    pub(in crate::app) fn add_terminal_to_pane(
        &mut self,
        terminal_id: &str,
        target_pane_id: Option<&str>,
    ) {
        self.remove_terminal_from_other_panes(terminal_id, None);
        let pane_id = target_pane_id
            .filter(|id| self.find_pane(id).is_some())
            .map(str::to_string)
            .or_else(|| {
                self.find_pane(&self.focused_pane_id)
                    .map(|pane| pane.id.clone())
            })
            .unwrap_or_else(|| self.first_pane_id());
        if let Some(pane) = self.find_pane_mut(&pane_id) {
            if !pane.terminal_ids.iter().any(|id| id == terminal_id) {
                pane.terminal_ids.push(terminal_id.to_string());
            }
            pane.active_terminal_id = Some(terminal_id.to_string());
        }
        self.focused_pane_id = pane_id;
        self.prune_empty_panes();
    }

    pub(in crate::app) fn focus_terminal(&mut self, terminal_id: &str) -> bool {
        let Some(pane_id) = self.pane_containing_terminal(terminal_id) else {
            return false;
        };
        if let Some(pane) = self.find_pane_mut(&pane_id) {
            pane.active_terminal_id = Some(terminal_id.to_string());
        }
        self.focused_pane_id = pane_id;
        true
    }

    pub(in crate::app) fn focus_pane(&mut self, pane_id: &str) -> Option<String> {
        let active = self.find_pane(pane_id)?.active_terminal_id.clone();
        self.focused_pane_id = pane_id.to_string();
        active
    }

    pub(in crate::app) fn move_terminal_to_pane(
        &mut self,
        terminal_id: &str,
        target_pane_id: &str,
    ) -> bool {
        if self.pane_containing_terminal(terminal_id).is_none()
            || self.find_pane(target_pane_id).is_none()
        {
            return false;
        }
        self.remove_terminal_from_other_panes(terminal_id, Some(target_pane_id));
        if let Some(pane) = self.find_pane_mut(target_pane_id) {
            if !pane.terminal_ids.iter().any(|id| id == terminal_id) {
                pane.terminal_ids.push(terminal_id.to_string());
            }
            pane.active_terminal_id = Some(terminal_id.to_string());
        }
        self.focused_pane_id = target_pane_id.to_string();
        self.prune_empty_panes();
        true
    }

    pub(in crate::app) fn move_terminal_relative_in_pane(
        &mut self,
        moving_id: &str,
        target_pane_id: &str,
        target_terminal_id: &str,
        after: bool,
    ) -> bool {
        if moving_id == target_terminal_id
            || self.pane_containing_terminal(moving_id).is_none()
            || self.find_pane(target_pane_id).is_none()
        {
            return false;
        }
        self.remove_terminal_from_other_panes(moving_id, Some(target_pane_id));
        let moved = if let Some(pane) = self.find_pane_mut(target_pane_id) {
            pane.terminal_ids.retain(|id| id != moving_id);
            if let Some(index) = pane
                .terminal_ids
                .iter()
                .position(|id| id == target_terminal_id)
            {
                let insert_at = (index + usize::from(after)).min(pane.terminal_ids.len());
                pane.terminal_ids.insert(insert_at, moving_id.to_string());
            } else {
                pane.terminal_ids.push(moving_id.to_string());
            }
            pane.active_terminal_id = Some(moving_id.to_string());
            true
        } else {
            false
        };
        if moved {
            self.focused_pane_id = target_pane_id.to_string();
            self.prune_empty_panes();
        }
        moved
    }

    pub(in crate::app) fn split_terminal(
        &mut self,
        terminal_id: &str,
        target_pane_id: &str,
        position: PreviewSplitPosition,
    ) -> bool {
        let Some(source_pane_id) = self.pane_containing_terminal(terminal_id) else {
            return false;
        };
        if self.find_pane(target_pane_id).is_none()
            || !self.can_split_from_pane(&source_pane_id, target_pane_id)
        {
            return false;
        }
        self.remove_terminal_from_other_panes(terminal_id, None);
        let id_num = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let new_pane_id = format!("composer-terminal-pane-{id_num}");
        let new_split_id = format!("composer-terminal-split-{id_num}");
        let new_pane = ComposerTerminalPane {
            id: new_pane_id.clone(),
            terminal_ids: vec![terminal_id.to_string()],
            active_terminal_id: Some(terminal_id.to_string()),
        };
        let direction = match position {
            PreviewSplitPosition::Left | PreviewSplitPosition::Right => SplitDirection::Horizontal,
            PreviewSplitPosition::Top | PreviewSplitPosition::Bottom => SplitDirection::Vertical,
        };
        let before = matches!(
            position,
            PreviewSplitPosition::Left | PreviewSplitPosition::Top
        );

        fn insert_split(
            node: &mut ComposerTerminalSplitNode,
            target_pane_id: &str,
            direction: SplitDirection,
            before: bool,
            new_pane: ComposerTerminalPane,
            new_split_id: &str,
        ) -> bool {
            match node {
                ComposerTerminalSplitNode::Pane { pane } if pane.id == target_pane_id => {
                    let existing = std::mem::replace(
                        pane,
                        ComposerTerminalPane::new(COMPOSER_TERMINAL_MAIN_PANE_ID),
                    );
                    let existing_node = ComposerTerminalSplitNode::Pane { pane: existing };
                    let new_node = ComposerTerminalSplitNode::Pane { pane: new_pane };
                    let children = if before {
                        vec![new_node, existing_node]
                    } else {
                        vec![existing_node, new_node]
                    };
                    *node = ComposerTerminalSplitNode::Split {
                        id: new_split_id.to_string(),
                        direction,
                        children,
                        sizes: vec![0.5, 0.5],
                    };
                    true
                }
                ComposerTerminalSplitNode::Pane { .. } => false,
                ComposerTerminalSplitNode::Split {
                    direction: split_dir,
                    children,
                    sizes,
                    ..
                } => {
                    if *split_dir == direction
                        && let Some(index) = children.iter().position(|child| {
                            matches!(
                                child,
                                ComposerTerminalSplitNode::Pane { pane }
                                    if pane.id == target_pane_id
                            )
                        })
                    {
                        let current = sizes.get(index).copied().unwrap_or(0.5);
                        let half = (current * 0.5).max(0.05);
                        if let Some(slot) = sizes.get_mut(index) {
                            *slot = half;
                        }
                        let insert_at = if before { index } else { index + 1 };
                        children.insert(
                            insert_at,
                            ComposerTerminalSplitNode::Pane { pane: new_pane },
                        );
                        sizes.insert(insert_at.min(sizes.len()), half);
                        normalize_split_ratios(sizes, children.len());
                        return true;
                    }
                    let mut pending = Some(new_pane);
                    for child in children.iter_mut() {
                        let Some(candidate) = pending.take() else {
                            break;
                        };
                        if insert_split(
                            child,
                            target_pane_id,
                            direction,
                            before,
                            candidate.clone(),
                            new_split_id,
                        ) {
                            return true;
                        }
                        pending = Some(candidate);
                    }
                    false
                }
            }
        }

        let created = insert_split(
            &mut self.root,
            target_pane_id,
            direction,
            before,
            new_pane,
            &new_split_id,
        );
        if created {
            self.prune_empty_panes();
            self.focused_pane_id = if self.find_pane(&new_pane_id).is_some() {
                new_pane_id
            } else {
                self.first_pane_id()
            };
        }
        created
    }

    pub(in crate::app) fn resize_split(&mut self, split_id: &str, requested: Vec<f32>) -> bool {
        fn resize(node: &mut ComposerTerminalSplitNode, split_id: &str, requested: &[f32]) -> bool {
            match node {
                ComposerTerminalSplitNode::Pane { .. } => false,
                ComposerTerminalSplitNode::Split {
                    id,
                    children,
                    sizes,
                    ..
                } => {
                    if id == split_id && requested.len() == children.len() {
                        let mut next = requested.to_vec();
                        normalize_split_ratios(&mut next, children.len());
                        if *sizes != next {
                            *sizes = next;
                            return true;
                        }
                        return false;
                    }
                    children
                        .iter_mut()
                        .any(|child| resize(child, split_id, requested))
                }
            }
        }
        resize(&mut self.root, split_id, &requested)
    }

    fn remove_terminal_from_other_panes(&mut self, terminal_id: &str, keep_pane_id: Option<&str>) {
        fn remove(
            node: &mut ComposerTerminalSplitNode,
            terminal_id: &str,
            keep_pane_id: Option<&str>,
        ) {
            match node {
                ComposerTerminalSplitNode::Pane { pane } => {
                    if keep_pane_id == Some(pane.id.as_str()) {
                        return;
                    }
                    if let Some(index) = pane.terminal_ids.iter().position(|id| id == terminal_id) {
                        pane.terminal_ids.remove(index);
                        if pane.active_terminal_id.as_deref() == Some(terminal_id) {
                            pane.active_terminal_id = pane
                                .terminal_ids
                                .get(index.saturating_sub(1))
                                .or_else(|| pane.terminal_ids.first())
                                .cloned();
                        }
                    }
                }
                ComposerTerminalSplitNode::Split { children, .. } => {
                    for child in children {
                        remove(child, terminal_id, keep_pane_id);
                    }
                }
            }
        }
        remove(&mut self.root, terminal_id, keep_pane_id);
    }

    fn prune_empty_panes(&mut self) {
        fn prune(node: ComposerTerminalSplitNode) -> Option<ComposerTerminalSplitNode> {
            match node {
                ComposerTerminalSplitNode::Pane { pane } => (!pane.terminal_ids.is_empty())
                    .then_some(ComposerTerminalSplitNode::Pane { pane }),
                ComposerTerminalSplitNode::Split {
                    id,
                    direction,
                    children,
                    sizes,
                } => {
                    let mut next_children = Vec::with_capacity(children.len());
                    let mut next_sizes = Vec::with_capacity(children.len());
                    for (index, child) in children.into_iter().enumerate() {
                        if let Some(pruned) = prune(child) {
                            next_children.push(pruned);
                            next_sizes.push(sizes.get(index).copied().unwrap_or(1.0));
                        }
                    }
                    match next_children.len() {
                        0 => None,
                        1 => next_children.into_iter().next(),
                        len => {
                            normalize_split_ratios(&mut next_sizes, len);
                            Some(ComposerTerminalSplitNode::Split {
                                id,
                                direction,
                                children: next_children,
                                sizes: next_sizes,
                            })
                        }
                    }
                }
            }
        }

        let current = std::mem::replace(
            &mut self.root,
            ComposerTerminalSplitNode::Pane {
                pane: ComposerTerminalPane::new(COMPOSER_TERMINAL_MAIN_PANE_ID),
            },
        );
        self.root = prune(current).unwrap_or_else(|| ComposerTerminalSplitNode::Pane {
            pane: ComposerTerminalPane::new(COMPOSER_TERMINAL_MAIN_PANE_ID),
        });
        if self.find_pane(&self.focused_pane_id).is_none() {
            self.focused_pane_id = self.first_pane_id();
        }
    }
}

fn normalize_split_ratios(sizes: &mut Vec<f32>, len: usize) {
    if len == 0 {
        sizes.clear();
        return;
    }
    sizes.resize(len, 1.0 / len as f32);
    for value in sizes.iter_mut() {
        if !value.is_finite() || *value <= 0.0 {
            *value = 1.0 / len as f32;
        } else {
            *value = value.clamp(0.05, 0.95);
        }
    }
    let total: f32 = sizes.iter().sum();
    if total > 0.0 {
        for value in sizes.iter_mut() {
            *value /= total;
        }
    } else {
        let share = 1.0 / len as f32;
        for value in sizes.iter_mut() {
            *value = share;
        }
    }
}

#[derive(Clone)]
pub(in crate::app) struct ComposerQueueDrag {
    pub(in crate::app) message_id: u64,
    pub(in crate::app) session_id: VibexSessionId,
    pub(in crate::app) label: SharedString,
}

impl Render for ComposerQueueDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .max_w(px(420.0))
            .gap_2()
            .px_3()
            .py_2()
            .rounded_sm()
            .border_1()
            .border_color(cx.theme().drag_border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .shadow_md()
            .child(sidebar_icon("icons/vibex/grip-vertical.svg"))
            .child(div().min_w_0().truncate().child(self.label.clone()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct ComposerQueueDropTarget {
    pub(in crate::app) message_id: u64,
    pub(in crate::app) after: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::app) struct ComposerPlanIdentity {
    pub(in crate::app) session_id: String,
    pub(in crate::app) plan_sequence: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum NewSessionOpenTarget {
    Project(ProjectId),
    Workspace(vibex_core::WorkspaceId),
}

pub(in crate::app) enum NewSessionCreateSignal {
    PluginAuthoringReady {
        plugin_id: Option<vibex_core::PluginId>,
        directory: Option<String>,
    },
    WorkspaceReady(WorkspaceRecord),
    SessionReady(
        AgentSession,
        Option<Vec<(ProjectRecord, WorkspaceRecord)>>,
        bool,
    ),
    InitialTurnInterruptSettled(VibexSessionId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct PendingNewSession {
    pub(in crate::app) session_id: VibexSessionId,
    pub(in crate::app) previous_session_id: Option<VibexSessionId>,
}

/// Deferred remote sidebar filing for a new session created from a folder or
/// group action. The local organization places the optimistic session
/// immediately, while remote `MoveItems` / `SetGroupMembers` wait until
/// `create_session` succeeds (`NewSessionCreateSignal::SessionReady`) so the
/// remote host does not reject mutations referencing an unpersisted session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct PendingRemoteNewSessionFiling {
    pub(in crate::app) runtime_id: String,
    pub(in crate::app) authority_key: String,
    pub(in crate::app) session_id: VibexSessionId,
    pub(in crate::app) folder_id: Option<String>,
    pub(in crate::app) group_id: Option<String>,
}

#[derive(Clone)]
pub(in crate::app) struct SubmittedNewSessionDraft {
    pub(in crate::app) content: InputContent,
    pub(in crate::app) attachments: Vec<InlineComposerAttachment>,
    pub(in crate::app) command_entry: Option<AgentCommandEntry>,
    pub(in crate::app) schedule: Option<MessageSchedule>,
    pub(in crate::app) plugin_authoring: Option<PluginAuthoringDraft>,
}

pub(in crate::app) struct NewSessionFailure {
    pub(in crate::app) code: String,
    pub(in crate::app) message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct SessionSearchDocument {
    pub(in crate::app) turn_id: String,
    pub(in crate::app) item_id: Option<String>,
    pub(in crate::app) first_sequence: i64,
    pub(in crate::app) timestamp_ms: i64,
    pub(in crate::app) text: String,
}

/// The query one row's text should highlight, whether that row holds the match
/// the find bar is currently on, and where inside the row the first hit sits.
#[derive(Debug, Clone)]
pub(in crate::app) struct SessionSearchHighlight {
    pub(in crate::app) query: Arc<str>,
    pub(in crate::app) active: bool,
    pub(in crate::app) aim: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct SessionSearchIndexEntry {
    pub(in crate::app) session_id: VibexSessionId,
    pub(in crate::app) session_updated_at_ms: i64,
    /// Shared with the scan snapshots so handing the index to a background
    /// thread clones a pointer instead of the session's full text.
    pub(in crate::app) documents: Arc<Vec<SessionSearchDocument>>,
    /// The newest user message the indexed history held. Every document below
    /// it is final, so a changed session is re-read from here rather than
    /// from its first item.
    pub(in crate::app) resume_from_sequence: Option<i64>,
}

/// One session's slice of the search index, resolved on the UI thread and
/// cheap to clone, so the result scan can run off it.
pub(in crate::app) struct SessionSearchScanSession {
    pub(in crate::app) session_id: VibexSessionId,
    pub(in crate::app) agent_id: AgentId,
    pub(in crate::app) session_title: String,
    pub(in crate::app) project_name: String,
    pub(in crate::app) last_message_at_ms: i64,
    pub(in crate::app) documents: Arc<Vec<SessionSearchDocument>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct SessionSearchTarget {
    pub(in crate::app) session_id: VibexSessionId,
    pub(in crate::app) turn_id: String,
    pub(in crate::app) item_id: Option<String>,
    pub(in crate::app) first_sequence: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct SessionSearchResult {
    pub(in crate::app) session_id: VibexSessionId,
    pub(in crate::app) runtime_id: Option<String>,
    pub(in crate::app) host_badge: Option<String>,
    pub(in crate::app) agent_id: AgentId,
    pub(in crate::app) session_title: String,
    pub(in crate::app) project_name: String,
    pub(in crate::app) last_message_at_ms: i64,
    pub(in crate::app) excerpt: Option<String>,
    pub(in crate::app) target: Option<SessionSearchTarget>,
}

pub(in crate::app) enum SessionSearchIndexSignal {
    Indexed(SessionSearchIndexEntry),
    Finished,
}

/// One confirmable row of the command palette.
///
/// The palette's groups are rebuilt from live workbench state on every render,
/// so a row is addressed by where it sits — the group's index and the item's
/// index inside it — rather than by an id the component would have to carry.
#[derive(Clone)]
pub(in crate::app) enum CommandPaletteEntry {
    /// A session, or one message inside it, that matched the query.
    Session(SessionSearchResult),
    /// One supported Agent, confirmed by opening the Config Center on it.
    Agent(CommandPaletteAgentCandidate),
    /// One settings entry, confirmed by opening Settings on its section.
    Setting(SettingsSearchCandidate),
    /// A quick action, named by its id in [`COMMAND_PALETTE_ACTIONS`], and
    /// whether it can run right now. The row dispatches its own Action, so
    /// confirming it only has to dismiss the palette.
    Action(&'static str, bool),
    /// A command contributed by an enabled Vibex plugin (`contributes.commands`
    /// or `vibex.ui.registerCommand`).
    PluginCommand(crate::plugin_slots::PluginCommandItem),
}

/// One Agent the palette can hand over to the Config Center.
///
/// The label follows the live catalog when the Agent is configured, so a
/// renamed Agent is searchable under the name the user gave it, and falls back
/// to Vibex's own label for an Agent that is not installed yet.
#[derive(Clone)]
pub(in crate::app) struct CommandPaletteAgentCandidate {
    pub(in crate::app) agent_id: AgentId,
    pub(in crate::app) label: String,
}

/// A titled group of palette rows, in the order the `Command` receives them.
pub(in crate::app) struct CommandPaletteSection {
    pub(in crate::app) heading: SharedString,
    pub(in crate::app) entries: Vec<CommandPaletteEntry>,
}

/// The palette's quick actions, in reading order: start something, go
/// somewhere, then arrange the workbench.
///
/// Every one of them is a real [`gpui::Action`] registered on the workbench, so
/// the row shows its keybinding and the command stays reachable from the menu
/// bar, the toolbar, and the keyboard — not only from the palette.
pub(in crate::app) const COMMAND_PALETTE_ACTIONS: &[&str] = &[
    "new_session",
    "open_quick_open",
    "focus_workspace_search",
    "open_document_outline",
    "format_active_file",
    "open_settings",
    "open_runtime_manager",
    "open_conversation_find",
    "toggle_sidebar",
    "toggle_composer_mode",
    "toggle_preview",
    "toggle_right_rail",
    "split_session_right",
    "split_session_down",
    "focus_next_session_pane",
    "focus_prev_session_pane",
    "navigate_back",
    "navigate_forward",
    "pair_mobile_device",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum SidebarSelectionState {
    Unchecked,
    Checked,
    Indeterminate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum SidebarMoveSelectionKind {
    Project,
    Session,
}

/// One filter toggle the sidebar can narrow its session rows by.
///
/// The Provider column narrows its list by what a record still needs; a session
/// row is narrowed by the time window or posture its status column already
/// draws — whether it is from today, what the Agent is doing, and what still
/// asks for the reader. A filter never edits a session, it only decides which
/// rows the column paints, so every action the rows carry keeps working on the
/// sessions that remain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum SidebarSessionFilter {
    Today,
    UserSessions,
    BotSessions,
    Running,
    WaitingForYou,
    Unread,
    Failed,
    Pinned,
}

impl SidebarSessionFilter {
    /// The selectable filters, in the order the filter surface lists them.
    pub(in crate::app) const ALL: [Self; 8] = [
        Self::Today,
        Self::UserSessions,
        Self::BotSessions,
        Self::Running,
        Self::WaitingForYou,
        Self::Unread,
        Self::Failed,
        Self::Pinned,
    ];

    pub(in crate::app) fn is_control_scope(self) -> bool {
        matches!(self, Self::UserSessions | Self::BotSessions)
    }

    pub(in crate::app) fn label(self) -> &'static str {
        match self {
            Self::Today => locale::text("Today's sessions", "今日会话", "今日會話"),
            Self::UserSessions => locale::text("User sessions", "用户会话", "使用者會話"),
            Self::BotSessions => locale::text("Bot sessions", "Bot 会话", "Bot 會話"),
            Self::Running => locale::text("Running", "运行中", "執行中"),
            Self::WaitingForYou => locale::text("Waiting for you", "等待你处理", "等待你處理"),
            Self::Unread => locale::text("Unread", "未读", "未讀"),
            Self::Failed => locale::text("Failed", "失败", "失敗"),
            Self::Pinned => locale::text("Pinned", "已置顶", "已置頂"),
        }
    }

    pub(in crate::app) fn bit(self) -> u8 {
        match self {
            Self::Running => 1 << 0,
            Self::WaitingForYou => 1 << 1,
            Self::Unread => 1 << 2,
            Self::Failed => 1 << 3,
            Self::Pinned => 1 << 4,
            Self::Today => 1 << 5,
            Self::UserSessions => 1 << 6,
            Self::BotSessions => 1 << 7,
        }
    }
}

/// Control and origin classification of one project session for the sidebar's
/// `User sessions` and `Bot sessions` filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SidebarSessionControlKind {
    /// Whether the user currently controls this session (no Bot holds active
    /// write control over it).
    pub(super) user_controlled: bool,
    /// Whether a Bot created this session or currently holds write control over it.
    pub(super) bot_created_or_controllable: bool,
}

impl SidebarSessionControlKind {
    pub(super) const fn user_only() -> Self {
        Self {
            user_controlled: true,
            bot_created_or_controllable: false,
        }
    }

    pub(super) const fn from_bot_flags(bot_created: bool, bot_controlled: bool) -> Self {
        Self {
            user_controlled: !bot_controlled,
            bot_created_or_controllable: bot_created || bot_controlled,
        }
    }
}

/// The active session filters the sidebar keeps visible, held as independent
/// toggles.
///
/// An empty set means every session is shown, which is also the state the "All
/// sessions" row selects. Checked posture filters form a union rather than an
/// intersection: a session is kept when it matches any one of them, so checking
/// a second posture widens the column instead of leaving it empty.
/// [`SidebarSessionFilter::Today`] restricts visible sessions to today's local
/// calendar day, and [`SidebarSessionFilter::UserSessions`] /
/// [`SidebarSessionFilter::BotSessions`] form a mutually exclusive control-scope
/// axis; both intersect with any checked posture filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::app) struct SidebarSessionFilters {
    pub(in crate::app) bits: u8,
}

impl SidebarSessionFilters {
    pub(in crate::app) fn all_label() -> &'static str {
        locale::text("All sessions", "全部会话", "全部會話")
    }

    pub(in crate::app) fn contains(self, filter: SidebarSessionFilter) -> bool {
        self.bits & filter.bit() != 0
    }

    pub(in crate::app) fn without(self, filter: SidebarSessionFilter) -> Self {
        Self {
            bits: self.bits & !filter.bit(),
        }
    }

    pub(in crate::app) fn toggle(&mut self, filter: SidebarSessionFilter, checked: bool) {
        if checked {
            match filter {
                SidebarSessionFilter::UserSessions => {
                    self.bits &= !SidebarSessionFilter::BotSessions.bit();
                }
                SidebarSessionFilter::BotSessions => {
                    self.bits &= !SidebarSessionFilter::UserSessions.bit();
                }
                _ => {}
            }
            self.bits |= filter.bit();
        } else {
            self.bits &= !filter.bit();
        }
    }

    /// The checked postures, in the order the filter surface lists them.
    pub(in crate::app) fn selected(self) -> impl Iterator<Item = SidebarSessionFilter> {
        SidebarSessionFilter::ALL
            .into_iter()
            .filter(move |filter| self.contains(*filter))
    }

    /// Whether the column is narrowed at all, so an empty list means "nothing
    /// matches" rather than "there is nothing".
    pub(in crate::app) fn narrowed(self) -> bool {
        self.bits != 0
    }

    /// The checked postures as one caption, or "All sessions" when none are.
    ///
    /// Only the empty state asks for this, so building the joined label here
    /// keeps the frame path allocation-free while the column still has rows.
    pub(in crate::app) fn label(self) -> String {
        if !self.narrowed() {
            return Self::all_label().to_string();
        }
        self.selected()
            .map(SidebarSessionFilter::label)
            .collect::<Vec<_>>()
            .join(locale::text(", ", "、", "、"))
    }
}

pub(in crate::app) fn sidebar_session_sort_label(sort: SidebarSessionSort) -> &'static str {
    match sort {
        SidebarSessionSort::Created => locale::text("Creation time", "创建时间", "建立時間"),
        SidebarSessionSort::Updated => locale::text("Last updated", "更新时间", "更新時間"),
        SidebarSessionSort::Title => locale::text("Title", "名称", "名稱"),
        SidebarSessionSort::Manual => locale::text("Manual order", "手动排序", "手動排序"),
    }
}

pub(in crate::app) const DELEGATED_TREE_PAGE_SIZE: usize = 64;
pub(in crate::app) const DELEGATED_TREE_NODE_LIMIT: usize = 4_096;
pub(in crate::app) const DELEGATED_TREE_BRANCH_LIMIT: usize = 64;

pub(in crate::app) struct ComposerDelegationSubmission {
    pub(in crate::app) fingerprint: String,
    pub(in crate::app) idempotency_key: String,
    pub(in crate::app) pending: bool,
}

#[derive(Default)]
pub(in crate::app) struct DelegatedBranchPage {
    pub(in crate::app) session_ids: Vec<String>,
    pub(in crate::app) next_cursor: Option<String>,
    /// A fetch of this page is on the wire. It dedupes requests and is never
    /// rendered on its own; `loading` is the state the reader can see.
    pub(in crate::app) in_flight: bool,
    pub(in crate::app) loading: bool,
    pub(in crate::app) error: Option<String>,
}

/// Why a delegated page is being fetched.
///
/// The periodic metadata refresh runs every few seconds. It used to share the
/// interactive path, so every pass flipped the visible loading flag and the
/// sidebar's session list grew and dropped a "loading" row on each tick. A
/// background pass now stays invisible: it uploads data, not state.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum DelegatedPageLoad {
    /// The reader asked for this page: expanding a branch, locating a session
    /// or pressing the page action.
    Interactive,
    /// The periodic refresh, or a refresh triggered by an arriving event.
    Background,
}

/// What the settings page knows about same-machine client access.
///
/// The listener is a runtime fact rather than a stored preference, so the page
/// reads it the way the Device page reads the paired registry: when the page is
/// opened, and again after every switch. The intent and the listener are kept
/// apart because a port already in use has to read as "asked for, not
/// listening" instead of as a switch that silently does nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum LocalClientsSettingsState {
    /// Never read, or the read is in flight.
    Unloaded,
    Ready(LocalClientsSnapshot),
    /// The runtime did not answer, so the page cannot claim either answer.
    Unavailable,
}

/// A server artifact this build may install, and where it came from.
pub(in crate::app) struct ResolvedServerArtifact {
    pub(in crate::app) local: crate::ssh_connection::LocalArtifact,
    /// True when a development build took the artifact from the local
    /// override rather than the signed release manifest.
    ///
    /// Only a development artifact may replace the version already installed:
    /// the loop is "rebuild the server, upgrade the connection", and the
    /// version does not change between iterations. A release artifact keeps
    /// the strict newer-than rule, because downgrading or reinstalling a
    /// published build is not something the About page asked for.
    pub(in crate::app) development: bool,
}

/// The headless runtime artifact a debug or unsigned preview build should
/// install, if one was pointed at with `VIBEX_DEV_SERVER_ARTIFACT`.
///
/// RC, Stable, and signed release builds never resolve an artifact this way:
/// they compile the override out so the signed release manifest stays the only
/// trust anchor. Debug and unsigned preview builds carry no update verification
/// key, so without this they answer every provisioning attempt with
/// `app_update_verification_key_unavailable`.
pub(in crate::app) fn development_server_artifact(
    os: &str,
    arch: crate::ssh_connection::environment::RemoteArch,
) -> Result<Option<ResolvedServerArtifact>, String> {
    let local =
        crate::ssh_connection::dev_artifact::from_environment(os, arch, env!("CARGO_PKG_VERSION"))
            .map_err(|error| error.to_string())?;
    Ok(local.map(|local| ResolvedServerArtifact {
        local,
        development: true,
    }))
}

/// Where one stage of a release artifact resolution has reached.
///
/// The two halves are published separately because they take very different
/// amounts of time: the manifest is a small document, while the tarball is tens
/// of megabytes and reports its own byte progress.
pub(in crate::app) enum ReleaseArtifactStage {
    FetchingManifest,
    Downloading { done: u64, total: u64 },
}

/// Resolves the server artifact for `arch` from the signed release manifest.
///
/// This is the release path only; a debug or unsigned preview build may take
/// [`development_server_artifact`] instead. The caller keeps its own stage
/// publishing so each surface — the SSH progress dialog and the WSL dialog —
/// can word the same two steps for its own reader.
pub(in crate::app) fn update_channel_for_mode(
    mode: DesktopRuntimeMode,
) -> vibex_app_update::UpdateChannel {
    match mode {
        DesktopRuntimeMode::Stable | DesktopRuntimeMode::ReleaseStable => {
            vibex_app_update::UpdateChannel::Stable
        }
        DesktopRuntimeMode::ReleaseCandidate => vibex_app_update::UpdateChannel::Rc,
        DesktopRuntimeMode::Preview | DesktopRuntimeMode::Headless => {
            vibex_app_update::UpdateChannel::Preview
        }
    }
}

pub(in crate::app) fn effective_update_channel_for_preference(
    build_channel: ReleaseChannel,
    preference: Option<UpdateChannelPreference>,
    current_version: &str,
) -> UpdateChannel {
    match build_channel {
        ReleaseChannel::Stable => match preference {
            Some(UpdateChannelPreference::Nightly) => UpdateChannel::Nightly,
            Some(UpdateChannelPreference::Stable) => UpdateChannel::Stable,
            None => {
                if is_nightly_version_str(current_version) {
                    UpdateChannel::Nightly
                } else {
                    UpdateChannel::Stable
                }
            }
        },
        ReleaseChannel::ReleaseCandidate => UpdateChannel::Rc,
        ReleaseChannel::Preview => UpdateChannel::Preview,
    }
}

pub(in crate::app) fn maybe_backup_before_nightly_install(runtime: &DesktopRuntime) {
    let snapshot = runtime.app_update().snapshot();
    let installing_nightly = snapshot
        .state
        .release()
        .is_some_and(|release| is_nightly_version(&release.version));
    if installing_nightly && let Err(error) = runtime.create_pre_nightly_backup() {
        tracing::warn!(
            target: "vibex_desktop",
            error_code = error.code,
            "Automatic pre-nightly database backup failed before update install"
        );
    }
}

pub(in crate::app) fn ssh_tunnel_spec_matches_profile(
    spec: &TunnelSpec,
    profile: &SshConnectionProfile,
) -> bool {
    spec.local_port == profile.local_tunnel_port
        && (spec.destination == profile.ssh_destination()
            || (spec.destination.host == profile.host
                && spec.destination.port == profile.port
                && spec.destination.user == profile.user))
}

pub(in crate::app) async fn release_server_artifact(
    app_update: &vibex_app_update::AppUpdateService,
    artifact_os: &str,
    arch: crate::ssh_connection::environment::RemoteArch,
    cache_dir: &Path,
    mut on_stage: impl FnMut(ReleaseArtifactStage),
) -> Result<ResolvedServerArtifact, String> {
    on_stage(ReleaseArtifactStage::FetchingManifest);
    let verified = app_update
        .latest_verified_manifest()
        .await
        .map_err(|error| format!("{}: {}", error.code, error.message))?
        .ok_or_else(|| "the release manifest is unavailable".to_string())?;
    let version = verified.manifest.version.to_string();
    let artifact = select_server_artifact_for_os(&verified, artifact_os, arch)
        .map_err(|error| format!("{}: {}", error.code, error.message))?;
    let local = download_server_artifact_for_os(
        artifact,
        artifact_os,
        &version,
        arch,
        cache_dir,
        |done, total| on_stage(ReleaseArtifactStage::Downloading { done, total }),
    )
    .await
    .map_err(|error| format!("{}: {}", error.code, error.message))?;
    Ok(ResolvedServerArtifact {
        local,
        development: false,
    })
}

/// Wires one session's composer textarea to the workbench.
///
/// Every session owns a textarea, so the same wiring is used for the initial
/// session and for each session a group pane opens. The callback routes the
/// keyboard by the textarea's own session: a pane's Enter sends to the pane's
/// session even though the sidebar selected another one.
pub(in crate::app) fn subscribe_composer_input(
    input: &Entity<TextareaState>,
    session_id: Option<VibexSessionId>,
    window: &mut Window,
    cx: &mut Context<VibexWorkbench>,
) -> Subscription {
    cx.subscribe_in(input, window, move |this, _, event, window, cx| {
        // A textarea belongs to exactly one session, so its keystrokes are
        // handled against that session even if the borrowed view has moved on.
        // The borrow is handed back afterwards, leaving the primary workbench
        // pointed at the selected session.
        let switched = session_id
            .as_ref()
            .is_some_and(|session_id| this.focus_view_for_input(session_id));
        match event {
            InputEvent::Change => {
                // Typing into a recalled message turns it into live text, so
                // the arrows stop walking history and the preserved draft is
                // dropped instead of overwriting the edit later.
                this.reset_composer_history();
                // An edit retires the rephraser's Undo (restoring the old
                // draft now would throw the edit away), and an edit that
                // empties the draft puts the rephraser back to rest.
                this.composer_rephrase_draft_edited(cx);
                this.sync_inline_composer_attachments(false, cx);
                this.sync_composer_command_entry(ComposerTarget::Session, cx);
                this.refresh_suggestions(ComposerTarget::Session, window, cx);
                // The edit is saved under the textarea's own session, so
                // leaving the session cannot lose it with the view cache.
                this.remember_composer_draft(cx);
                // Editing inside `TextareaState` only notifies the textarea
                // itself. In the full box the textarea fills a fixed-height
                // band (`h_full`), so deleting or clearing the draft leaves its
                // `on_prepaint` bounds unchanged; repainting this session's
                // `ComposerView` lets density, height and the send gate follow
                // every edit without rebuilding the rest of the workbench.
                let target_session = session_id
                    .as_ref()
                    .or(this.timeline.session_id.as_ref())
                    .or(this.view_session_id.as_ref());
                this.notify_composer_view(target_session, cx);
                if !this.composer_attachments.is_empty() {
                    cx.notify();
                }
            }
            InputEvent::PressEnter { secondary, shift } if !shift => {
                let command_enter =
                    this.ui_state.composer.message_send_key == MessageSendKey::CommandEnter;
                if command_enter && !*secondary {
                    if let Some(input) = this.composer_input_entity() {
                        input.update(cx, |input, cx| input.replace("\n", window, cx));
                    }
                    this.sync_inline_composer_attachments(false, cx);
                } else if !command_enter || *secondary {
                    this.handle_composer_enter(window, cx)
                }
            }
            // Focusing a draft that already contains a `/`, `@` or `$` token
            // must not pop the menu open: only typing a trigger does that.
            InputEvent::Focus => this.refresh_active_suggestions(ComposerTarget::Session, cx),
            InputEvent::PressEnter { shift: true, .. } | InputEvent::Blur => {}
            InputEvent::PressEnter { shift: false, .. } => {}
        }
        // A caret entering or leaving the box changes none of the state this
        // subscription owns, but it does change what the surface's edge says:
        // the box lights its ring while it is the thing being typed into. Ask
        // only this composer (and active group panes, if split) to redraw so a
        // focus change never rebuilds the whole workbench.
        if matches!(event, InputEvent::Focus | InputEvent::Blur) {
            let target_session = session_id
                .as_ref()
                .or(this.timeline.session_id.as_ref())
                .or(this.view_session_id.as_ref());
            this.notify_composer_view(target_session, cx);
            if this.active_pane_host().is_some() {
                for view in this.session_group_pane_views.values() {
                    view.update(cx, |_, cx| cx.notify());
                }
            }
        }
        if switched {
            this.release_session_view();
        }
    })
}

/// Field access on the workbench resolves to the borrowed session view.
///
/// A session group renders one live conversation per pane, so the renderer
/// cannot read "the" timeline: it has to read *this pane's* timeline. Every
/// view-scoped field lives on [`SessionView`], and the renderer borrows the
/// pane's view before it paints. `Deref` is what lets the several hundred
/// existing `self.timeline` / `self.agent_loading` / … accesses keep working
/// unchanged while their meaning becomes "the view currently being rendered".
///
/// Only genuinely application-scoped state (the session list, the sidebar, the
/// runtime handles, tasks) stays on `VibexWorkbench` itself.
impl VibexWorkbench {
    /// The active backend facade, for the settings surfaces that own their own
    /// async state instead of mirroring it on the workbench.
    pub(crate) fn backend_facade(&self) -> Option<BackendFacade> {
        self.backend.clone()
    }

    /// Fetches one page of history above what the view already holds.
    ///
    /// The desktop used to read whole histories, so it had no older-history
    /// path at all; a windowed open needs one. The page is validated against
    /// the cursor it was asked for, because a backend that predates the cursor
    /// answers with its newest page and prepending that would move the reader
    /// to the wrong end of the conversation.
    /// Returns whether a read was really issued. The caller spends the view's
    /// in-flight budget with this answer, because a read that never started must
    /// not hold a slot that only a completion can release.
    pub(in crate::app) fn load_older_agent_timeline(
        &mut self,
        session_id: VibexSessionId,
        before_sequence: i64,
        generation: u64,
        turns: u32,
        cx: &mut Context<Self>,
    ) -> bool {
        let runtime = self.local_authority();
        let backend = self.backend.clone();
        if runtime.is_none() && backend.is_none() {
            return false;
        }
        let request_session_id = session_id.clone();
        let clipboard_bucket = self.clipboard_attachment_bucket();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let outcome = match runtime {
                Some(runtime) => {
                    fetch_timeline_page_before_window(
                        runtime,
                        request_session_id,
                        before_sequence,
                        false,
                        turns,
                    )
                    .await
                }
                None => {
                    let Some(backend) = backend else {
                        return Err(vibex_core::VibexError::storage(
                            "timeline_authority_missing",
                            "no Agent authority is available to read older history",
                        ));
                    };
                    fetch_timeline_page_before_via_backend_window(
                        backend,
                        request_session_id,
                        before_sequence,
                        false,
                        turns,
                    )
                    .await
                }
            };
            match (outcome, clipboard_bucket) {
                (Ok(mut page), Some(bucket))
                    if timeline_items_have_data_image_attachment(&page.items) =>
                {
                    match tokio::task::spawn_blocking(move || {
                        materialize_timeline_items_images(&mut page.items, Some(&bucket));
                        page
                    })
                    .await
                    {
                        Ok(page) => Ok(page),
                        Err(error) => Err(vibex_core::VibexError::storage(
                            "timeline_image_materialize_failed",
                            error.to_string(),
                        )),
                    }
                }
                (outcome, _) => outcome,
            }
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = match runner.await {
                    Ok(outcome) => outcome,
                    Err(error) => Err(vibex_core::VibexError::storage(
                        "timeline_read_task_failed",
                        error.to_string(),
                    )),
                };
                let _ = entity.update(cx, |this, cx| {
                    let merged = this.finish_older_timeline_load(
                        &session_id,
                        before_sequence,
                        generation,
                        outcome,
                    );
                    let has_view = this.view_session_id.as_ref() == Some(&session_id)
                        || this.session_views.contains_key(session_id.as_str());
                    if has_view {
                        this.with_session_view_for_render(Some(&session_id), |this| {
                            // A rail jump asked for this page; its completion is what
                            // moves the chase one step closer to the clicked turn.
                            if merged {
                                this.advance_rail_turn_jump(cx);
                            } else if this
                                .pending_rail_turn_jump
                                .as_ref()
                                .is_some_and(|jump| jump.session_id == session_id)
                            {
                                // The page did not land — a cursor the authority does
                                // not understand, or a read that failed — so the chase
                                // ends instead of reading the same page forever.
                                this.pending_rail_turn_jump = None;
                            }
                        });
                    }
                    cx.notify();
                });
            },
        )
        .detach();
        true
    }

    /// Merges an older page into the borrowed view.
    ///
    /// The page's slot in the in-flight budget is released whichever way the
    /// read ended, and on the view that spent it rather than on the one that
    /// happens to be borrowed now: a page that a session switch superseded has
    /// no other path to a release, so a view that kept one would believe a read
    /// is still travelling and never prefetch its history again.
    ///
    /// Returns whether a page was really merged: a superseded, refused, or
    /// failed read changes nothing, and the rail jump that asked for the page
    /// must not chase it again.
    pub(in crate::app) fn finish_older_timeline_load(
        &mut self,
        session_id: &VibexSessionId,
        before_sequence: i64,
        generation: u64,
        outcome: vibex_core::VibexResult<vibex_core::TimelinePage>,
    ) -> bool {
        if self.selected_session_id.as_ref() != Some(session_id)
            || self.session_generation != generation
        {
            // The reader has moved on. The page is dropped — its cursor
            // describes a window this view may already have replaced — but the
            // slot it spent still belongs to the view it was read for.
            self.release_older_timeline_in_flight(session_id);
            return false;
        }
        self.timeline_older_in_flight = self.timeline_older_in_flight.saturating_sub(1);
        let page = match outcome {
            Ok(page) => page,
            Err(error) => {
                self.agent_error = Some(format!("{}: {}", error.code, error.message));
                return false;
            }
        };
        if page.session_id != *session_id
            || page
                .items
                .iter()
                .any(|item| item.session_id != *session_id || item.sequence >= before_sequence)
        {
            // The authority answered a cursor it does not understand. Asking
            // again would return the same page forever, so the projection
            // stops claiming there is history below it.
            self.timeline_has_older = false;
            return false;
        }
        let added_history = !page.items.is_empty();
        let leading_turn_start = page.leading_turn_start;
        self.capture_timeline_scroll_anchor();
        if !self
            .timeline
            .prepend_authoritative_page(session_id, &page.items, leading_turn_start)
        {
            // The page cannot be proven contiguous below the window — two
            // in-flight older pages may share the cursor they were asked for —
            // so the full replacement re-derives the order instead of assuming
            // it. This is the slow path: it rebuilds every row the window
            // holds, which is why the proven-contiguous page above is worth
            // keeping off it.
            let mut merged = page
                .items
                .into_iter()
                .chain(self.timeline.items.iter().cloned())
                .collect::<Vec<_>>();
            merged.sort_by_key(|item| item.sequence);
            merged.dedup_by_key(|item| item.sequence);
            self.timeline.replace_authoritative_with_leading_turn_start(
                session_id.clone(),
                merged,
                leading_turn_start,
            );
        }
        self.timeline_has_older = page.has_older && added_history;
        self.timeline_starts_mid_turn = !page.starts_at_turn_start;
        self.timeline_item_index.get_mut().invalidate();
        self.conversation_turns_cache_key = None;
        self.timeline_scroll_anchor_pending = true;
        self.rebuild_timeline_sizes();
        added_history
    }

    /// Releases one older-page slot on the view that asked for the page.
    ///
    /// The read can finish while another pane is the borrowed one, so the
    /// budget is addressed by the session the page was read for and reaches a
    /// parked view through the store.
    pub(in crate::app) fn release_older_timeline_in_flight(&mut self, session_id: &VibexSessionId) {
        if self.view_session_id.as_ref() == Some(session_id) {
            self.timeline_older_in_flight = self.timeline_older_in_flight.saturating_sub(1);
            return;
        }
        if let Some(view) = self.session_views.get_mut(session_id.as_str()) {
            view.timeline_older_in_flight = view.timeline_older_in_flight.saturating_sub(1);
        }
    }

    /// Starts an older-history read when the reader is close enough to the top.
    ///
    /// Waiting for the literal top would show an empty band while the page
    /// travelled, so the prefetch starts about a screen and a half early and
    /// keeps up to two pages in flight.
    pub(in crate::app) fn prefetch_older_timeline_if_needed(&mut self, cx: &mut Context<Self>) {
        // Short-circuit before reading `logical_scroll_top()` / `scroll_px_offset_for_scrollbar()`
        // so streaming bottom-following frames and exhausted histories skip both
        // O(N) distance walks and `gpui-fast` scroll-offset dependency recording.
        if self.agent_loading
            || self.timeline_load_updates.upgrade().is_some()
            || !self.timeline_has_older
            || self.timeline_older_in_flight >= AGENT_TIMELINE_OLDER_MAX_IN_FLIGHT
        {
            return;
        }
        let viewport = f32::from(self.timeline_scroll.viewport_bounds().size.height);
        if viewport <= 0.0 {
            return;
        }
        let list_item_count = self.timeline_scroll.item_count();
        let scrollable = self.timeline_scroll.max_offset_for_scrollbar().y > px(0.0)
            || timeline_table_is_scrollable(&self.timeline_row_sizes, list_item_count, viewport);
        if self.timeline_follow.following_bottom && scrollable {
            return;
        }
        let distance_to_top = self
            .timeline_distance_to_top()
            .max(timeline_table_distance_to_top(
                &self.timeline_row_sizes,
                list_item_count,
                self.timeline_scroll.logical_scroll_top(),
            ));
        if !timeline_should_prefetch_older(TimelineOlderPrefetch {
            distance_to_top,
            viewport_height: viewport,
            has_older: self.timeline_has_older,
            in_flight: self.timeline_older_in_flight,
            following_bottom: self.timeline_follow.following_bottom,
            scrollable,
            // A restored view keeps the content it already holds on screen while
            // the window that replaces it travels, so `agent_loading` is false
            // there. The load's own buffer is what says a read is still coming:
            // a page asked for below a window that is about to be replaced is
            // merged against a cursor the replacement no longer has.
            loading: self.agent_loading || self.timeline_load_updates.upgrade().is_some(),
        }) {
            return;
        }
        let Some(before_sequence) = self.timeline.items.first().map(|item| item.sequence) else {
            return;
        };
        // Everything above was read off the borrowed view — its cursor, its
        // history flag, its budget — so the page is read for that view's
        // session, not for the selected one. A session group renders a pane
        // whose session is not the selection, and a page asked for below
        // another session's cursor would spend this pane's budget while
        // clearing the selected session's claim to its own history.
        let Some(session_id) = self.timeline.session_id.clone() else {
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
    }

    /// Asks for the tool detail of every activity the reader has opened.
    ///
    /// Pages carry summary payloads, so an opened activity shows its bounded
    /// header until its detail arrives. Sweeping the expansion map rather than
    /// hooking each toggle keeps one place responsible for the read, and the
    /// map only holds rows a reader actually opened.
    pub(in crate::app) fn request_expanded_timeline_details(&mut self, cx: &mut Context<Self>) {
        if self.agent_loading
            || self.timeline_load_updates.upgrade().is_some()
            || self.timeline_detail_in_flight.len() >= AGENT_TIMELINE_DETAIL_MAX_IN_FLIGHT
        {
            return;
        }
        let mut candidates = self
            .timeline_command_expansion
            .iter()
            .filter(|(_, expanded)| **expanded)
            .map(|(row_id, _)| row_id.clone())
            .filter(|row_id| !self.timeline_detail_in_flight.contains(row_id))
            .take(AGENT_TIMELINE_DETAIL_MAX_IN_FLIGHT - self.timeline_detail_in_flight.len())
            .collect::<Vec<_>>();
        let remaining = AGENT_TIMELINE_DETAIL_MAX_IN_FLIGHT
            .saturating_sub(self.timeline_detail_in_flight.len() + candidates.len());
        if remaining > 0
            && self.timeline_inline_attachment_scan_revision != Some(self.timeline.revision)
        {
            let inline_candidates = self
                .conversation_turns_cache
                .iter()
                .flat_map(|turn| {
                    turn.user_row.iter().chain(
                        turn.process_rows
                            .iter()
                            .filter(|row| row.kind == TimelineRowKind::UserMessage),
                    )
                })
                .filter(|row| {
                    !self.timeline_detail_in_flight.contains(&row.id)
                        && !candidates.contains(&row.id)
                })
                .filter(|row| {
                    self.timeline_row_latest_item(row).is_some_and(|item| {
                        timeline_item_needs_inline_attachment_detail(item)
                            && !self
                                .timeline_inline_attachment_detail_failed
                                .contains(&(item.session_id.as_str().to_string(), row.id.clone()))
                    })
                })
                .map(|row| row.id.clone())
                .take(remaining)
                .collect::<Vec<_>>();
            if inline_candidates.is_empty() && self.timeline_detail_in_flight.is_empty() {
                self.timeline_inline_attachment_scan_revision = Some(self.timeline.revision);
            }
            candidates.extend(inline_candidates);
        }
        for row_id in candidates {
            self.request_timeline_detail(&row_id, cx);
        }
    }

    /// Reads one activity's full payload back.
    pub(in crate::app) fn request_timeline_detail(&mut self, row_id: &str, cx: &mut Context<Self>) {
        let Some(sequence) = self.timeline_row_sequence(row_id) else {
            return;
        };
        let Some(item) = self
            .timeline
            .items
            .iter()
            .find(|item| item.sequence == sequence)
        else {
            return;
        };
        if item.has_complete_payload() {
            return;
        }
        let request = vibex_core::FetchTimelineItemRequest {
            session_id: item.session_id.clone(),
            sequence,
            include_full_detail: true,
        };
        let runtime = self.local_authority();
        let backend = self.backend.clone();
        let clipboard_bucket = self
            .config
            .as_ref()
            .map(|config| config.home_dir.join("clipboard-attachments"));
        // The row was resolved out of the borrowed view, so the session that
        // owns the read is the one whose timeline carries the item — not the
        // selection: a session group pane reads detail for its own session
        // while the selection names the focused one.
        let session_id = item.session_id.clone();
        let generation = self.session_generation;
        let row_id = row_id.to_string();
        self.timeline_detail_in_flight.insert(row_id.clone());
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let outcome = match runtime {
                Some(runtime) => runtime.agent().fetch_timeline_item(request).await,
                None => {
                    let Some(backend) = backend else {
                        return Err(vibex_core::VibexError::storage(
                            "timeline_authority_missing",
                            "no Agent authority is available to read tool detail",
                        ));
                    };
                    backend
                        .agent()
                        .fetch_timeline_item(request)
                        .await
                        .map_err(|error| vibex_core::VibexError::storage(error.code, error.message))
                }
            };
            match (outcome, clipboard_bucket) {
                (Ok(mut item), Some(bucket)) if timeline_item_has_data_image_attachment(&item) => {
                    match tokio::task::spawn_blocking(move || {
                        materialize_remote_timeline_item_images(&mut item, Some(&bucket));
                        item
                    })
                    .await
                    {
                        Ok(item) => Ok(item),
                        Err(error) => Err(vibex_core::VibexError::storage(
                            "timeline_image_materialize_failed",
                            error.to_string(),
                        )),
                    }
                }
                (outcome, _) => outcome,
            }
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = match runner.await {
                    Ok(outcome) => outcome,
                    Err(error) => Err(vibex_core::VibexError::storage(
                        "timeline_read_task_failed",
                        error.to_string(),
                    )),
                };
                let _ = entity.update(cx, |this, cx| {
                    this.finish_timeline_detail(row_id.as_str(), &session_id, generation, outcome);
                    cx.notify();
                });
            },
        )
        .detach();
    }

    /// Installs the full payload an activity read produced.
    pub(in crate::app) fn finish_timeline_detail(
        &mut self,
        row_id: &str,
        session_id: &VibexSessionId,
        generation: u64,
        outcome: vibex_core::VibexResult<vibex_core::TimelineItem>,
    ) {
        // The slot belongs to the view the row was opened in, which may not be
        // the borrowed one by the time the answer lands. Releasing it there is
        // what keeps a pane's budget from being spent twice on one read and
        // never returned: two of those and that session stops reading detail.
        self.release_timeline_detail_in_flight(session_id, row_id);
        if self.session_generation != generation {
            return;
        }
        if self.view_session_id.as_ref() == Some(session_id) {
            self.apply_timeline_detail_to_borrowed_view(row_id, session_id, outcome);
        } else if self.session_views.contains_key(session_id.as_str()) {
            // A session group pane reads detail for its own parked view while
            // another pane holds the selection. Borrow that pane's view to
            // install the hydrated payload instead of dropping it and looping.
            self.with_session_view(session_id, |this| {
                this.apply_timeline_detail_to_borrowed_view(row_id, session_id, outcome);
            });
        }
    }

    pub(in crate::app) fn apply_timeline_detail_to_borrowed_view(
        &mut self,
        row_id: &str,
        session_id: &VibexSessionId,
        outcome: vibex_core::VibexResult<vibex_core::TimelineItem>,
    ) {
        let item = match outcome {
            Ok(item) => {
                self.timeline_inline_attachment_detail_failed
                    .remove(&(session_id.as_str().to_string(), row_id.to_string()));
                item
            }
            Err(error) => {
                let is_inline_attachment_row = self
                    .timeline_row_sequence(row_id)
                    .and_then(|sequence| {
                        self.timeline
                            .items
                            .iter()
                            .find(|item| item.sequence == sequence)
                    })
                    .is_some_and(timeline_item_needs_inline_attachment_detail);
                if is_inline_attachment_row {
                    self.timeline_inline_attachment_detail_failed
                        .insert((session_id.as_str().to_string(), row_id.to_string()));
                } else {
                    self.agent_error = Some(format!("{}: {}", error.code, error.message));
                }
                return;
            }
        };
        let Ok(index) = self
            .timeline
            .items
            .binary_search_by_key(&item.sequence, |existing| existing.sequence)
        else {
            return;
        };
        if self.timeline.items[index].id != item.id {
            return;
        }
        self.timeline.items[index].payload = item.payload;
        self.timeline.items[index].payload_depth = vibex_core::TimelinePayloadDepth::Detail;
        self.timeline.revision = self.timeline.revision.wrapping_add(1);
        if let Some(updates) = self.timeline_load_updates.upgrade() {
            updates.borrow_mut().advance(self.timeline.revision);
        }
        // Both projections are keyed by the row's sequence, which did not
        // change, so they would keep answering with the summary they folded
        // before the detail arrived.
        self.timeline_tool_card_projections
            .retain(|_, (sequence, _)| *sequence != item.sequence);
        self.timeline_file_diff_previews
            .retain(|_, (sequence, _)| *sequence != item.sequence);
        self.timeline_item_index.get_mut().invalidate();
        // The row is open and usually still travelling. Its turn keeps the
        // extent it was last drawn at: an estimate in the row table for even
        // one frame moves the whole timeline when the viewport sits on the
        // bottom edge, which is the extent the scroll offset is resolved from.
        if let Some(turn_id) = self.timeline_row_turn_id(row_id) {
            self.remeasure_timeline_turn(&turn_id);
        }
        self.timeline_disclosure_animating = true;
        self.rebuild_timeline_sizes();
    }

    /// Releases one activity's read slot on the view the row was opened in.
    ///
    /// The answer can land while another pane is the borrowed one, so the set is
    /// addressed by the session the row belongs to and reaches a parked view
    /// through the store.
    pub(in crate::app) fn release_timeline_detail_in_flight(
        &mut self,
        session_id: &VibexSessionId,
        row_id: &str,
    ) {
        if self.view_session_id.as_ref() == Some(session_id) {
            self.timeline_detail_in_flight.remove(row_id);
            return;
        }
        if let Some(view) = self.session_views.get_mut(session_id.as_str()) {
            view.timeline_detail_in_flight.remove(row_id);
        }
    }

    /// Whether a rendered row's item still has tool detail to read.
    pub(in crate::app) fn timeline_row_detail_pending(&self, row: &TimelineRow) -> bool {
        self.timeline_row_latest_item(row)
            .is_some_and(|item| !item.has_complete_payload())
    }

    /// The sequence behind a rendered row.
    pub(in crate::app) fn timeline_row_sequence(&self, row_id: &str) -> Option<i64> {
        self.conversation_turns_cache.iter().find_map(|turn| {
            turn.user_row
                .as_ref()
                .filter(|row| row.id == row_id)
                .or_else(|| turn.conclusion_row.as_ref().filter(|row| row.id == row_id))
                .or_else(|| turn.process_rows.iter().find(|row| row.id == row_id))
                .map(|row| row.last_sequence)
        })
    }

    /// The turn a rendered row belongs to.
    pub(in crate::app) fn timeline_row_turn_id(&self, row_id: &str) -> Option<String> {
        self.conversation_turns_cache.iter().find_map(|turn| {
            let matches = turn.user_row.as_ref().is_some_and(|row| row.id == row_id)
                || turn
                    .conclusion_row
                    .as_ref()
                    .is_some_and(|row| row.id == row_id)
                || turn.process_rows.iter().any(|row| row.id == row_id);
            matches.then(|| turn.id.clone())
        })
    }

    /// How far the viewport is from the top of the transcript.
    pub(in crate::app) fn timeline_distance_to_top(&self) -> f32 {
        (-f32::from(self.timeline_scroll.scroll_px_offset_for_scrollbar().y)).max(0.0)
    }
}

impl std::ops::Deref for VibexWorkbench {
    type Target = SessionView;

    fn deref(&self) -> &Self::Target {
        &self.view
    }
}

impl std::ops::DerefMut for VibexWorkbench {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.view
    }
}
