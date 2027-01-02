use super::*;

pub(in crate::app) const LEFT_ACTIVITY_RAIL_WIDTH: f32 = 44.0;
pub(in crate::app) const FLOATING_SHEET_GAP: f32 = 6.0;
pub(in crate::app) const FLOATING_SHEET_OUTER_MARGIN: f32 = 6.0;
pub(in crate::app) const FLOATING_SHEET_RADIUS: f32 = 12.0;
pub(in crate::app) const UNIFIED_PINNED_FILE_TREE_WIDTH: f32 = 224.0;

/// Returns `(at_top, at_bottom, at_left, at_right)` indicating which outer
/// edges of the split workspace `target_id` touches, so multi-pane floating
/// `Sheet` splits keep `0 px` outer bounds (matching sibling Sheets' exact top
/// and bottom coordinates) while maintaining `FLOATING_SHEET_GAP` on internal
/// split seams.
pub(in crate::app) fn pane_outer_edges(
    tree: &PaneTree,
    target_id: &str,
) -> (bool, bool, bool, bool) {
    fn walk(
        node: &PaneTree,
        target_id: &str,
        edges: (bool, bool, bool, bool),
    ) -> Option<(bool, bool, bool, bool)> {
        match node {
            PaneTree::Pane { pane } => (pane.id == target_id).then_some(edges),
            PaneTree::Split {
                direction,
                children,
                ..
            } => {
                let len = children.len();
                let (top, bottom, left, right) = edges;
                for (idx, child) in children.iter().enumerate() {
                    let child_edges = match direction {
                        vibex_desktop_model::SplitDirection::Horizontal => {
                            (top, bottom, left && idx == 0, right && idx + 1 == len)
                        }
                        vibex_desktop_model::SplitDirection::Vertical => {
                            (top && idx == 0, bottom && idx + 1 == len, left, right)
                        }
                    };
                    if let Some(found) = walk(child, target_id, child_edges) {
                        return Some(found);
                    }
                }
                None
            }
        }
    }

    walk(tree, target_id, (true, true, true, true)).unwrap_or((true, true, true, true))
}

impl VibexWorkbench {
    pub(in crate::app) fn is_floating_sheets_style(&self) -> bool {
        self.ui_state.appearance.surface_style.is_floating_sheets()
    }

    pub(crate) fn is_unified_right_panel_style(&self) -> bool {
        self.ui_state.right_rail.style.is_unified_panel()
    }

    pub(in crate::app) fn left_activity_rail_docked(
        &self,
        visibility: WorkbenchVisibility,
    ) -> bool {
        visibility.sidebar_docked && self.ui_state.sidebar.layout_style.is_activity_rail()
    }

    /// Horizontal left padding for inner sidebar sections.
    ///
    /// When the docked left activity rail sits immediately beside the inline
    /// directory tree, the rail already supplies the outer edge gutter, so a
    /// tighter inner left inset avoids a wide empty channel while keeping
    /// room for the `-8 px` project icon slot overhang (`SIDEBAR_ROW_ICON_SLOT_OVERHANG`).
    pub(in crate::app) fn sidebar_inner_left_pad(&self) -> Pixels {
        if self.left_activity_rail_docked(self.last_visibility)
            && self.ui_state.workbench.sidebar_visible
        {
            px(10.0)
        } else {
            px(16.0)
        }
    }

    /// Whether the inner sidebar tree (`SidebarView` / `bot-nsh-sidebar`) sits
    /// directly over a shared window backdrop (`Desk` or frosted glass) and
    /// should therefore omit its own opaque `sidebar` background plate.
    pub(in crate::app) fn sidebar_uses_transparent_desk_plate(&self) -> bool {
        self.ui_state.appearance.sidebar_frosted_glass || self.is_floating_sheets_style()
    }

    /// Wraps a center workspace surface in an elevated rounded `Sheet` card
    /// when `WorkspaceSurfaceStyle::FloatingSheets` is active.
    pub(in crate::app) fn wrap_center_sheet_frame(
        &self,
        content: AnyElement,
        focused: bool,
        cx: &App,
    ) -> AnyElement {
        if !self.is_floating_sheets_style() {
            return content;
        }
        let is_dark = cx.theme().is_dark();
        let sheet_bg = theme::sheet_surface(is_dark);
        let border = theme::sheet_border_color(&self.ui_state.appearance, focused, is_dark);
        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .rounded(px(FLOATING_SHEET_RADIUS))
            .overflow_hidden()
            .border_1()
            .border_color(border)
            .bg(sheet_bg)
            .when(!is_dark, |this| this.shadow_xs())
            .child(content)
            .into_any_element()
    }

    /// Wraps the docked bottom terminal in a floating rounded card with
    /// surrounding margins when `WorkspaceSurfaceStyle::FloatingSheets` is
    /// active, mounting the vertical resize handle inside the top gap so the
    /// terminal's tab strip sits flush against the top edge of the card.
    pub(in crate::app) fn wrap_bottom_terminal_sheet_frame(
        &mut self,
        panel: AnyElement,
        left_pad: f32,
        right_pad: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.is_floating_sheets_style() {
            return panel;
        }
        let is_dark = cx.theme().is_dark();
        let border = theme::sheet_border_color(&self.ui_state.appearance, false, is_dark);
        let sheet_resize_handle =
            (!self.composer_terminal_expanded && self.composer_terminal_panel_open).then(|| {
                let resize_active = self.composer_terminal_resize_drag.is_some();
                let (min_height, max_height) = self.composer_terminal_height_limits();
                let drag_target = cx.weak_entity();
                let seam_key = resize_seam::seam_hover_key("composer-terminal");
                div()
                    .id("composer-terminal-sheet-resize-handle")
                    .role(Role::Splitter)
                    .aria_label(locale::text(
                        "Resize terminal height",
                        "调整终端高度",
                        "調整終端機高度",
                    ))
                    .aria_orientation(Orientation::Vertical)
                    .absolute()
                    .top_0()
                    .left(px(left_pad + FLOATING_SHEET_RADIUS))
                    .right(px(right_pad + FLOATING_SHEET_RADIUS))
                    .h(px(FLOATING_SHEET_GAP + 3.0))
                    .cursor_row_resize()
                    .occlude()
                    .on_hover(hover_listener(cx.entity_id(), seam_key.clone()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _: &MouseDownEvent, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        }),
                    )
                    .on_drag(ComposerTerminalResizeDrag, move |_, _, window, cx| {
                        let start_window_y = f32::from(window.mouse_position().y);
                        let _ = drag_target.update(cx, |this, cx| {
                            this.composer_terminal_resize_drag =
                                Some(ComposerTerminalResizeDragState {
                                    start_window_y,
                                    start_height: this
                                        .composer_terminal_height
                                        .clamp(min_height, max_height),
                                    min_height,
                                    max_height,
                                });
                            cx.notify();
                        });
                        cx.new(|_| ComposerTerminalResizeDrag)
                    })
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.finish_composer_terminal_resize(cx)),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.finish_composer_terminal_resize(cx)),
                    )
                    .child(
                        resize_seam::seam_line(
                            &seam_key,
                            cx.theme().border,
                            false,
                            resize_active,
                            true,
                        )
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(FLOATING_SHEET_GAP * 0.5))
                        .h(px(1.0)),
                    )
            });

        div()
            .relative()
            .w_full()
            .min_w_0()
            .flex_none()
            .pt(px(FLOATING_SHEET_GAP))
            .pb(px(FLOATING_SHEET_OUTER_MARGIN))
            .pl(px(left_pad))
            .pr(px(right_pad))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .rounded(px(FLOATING_SHEET_RADIUS))
                    .overflow_hidden()
                    .border_1()
                    .border_color(border)
                    .when(!is_dark, |this| this.shadow_xs())
                    .child(panel),
            )
            .when_some(sheet_resize_handle, |this, handle| this.child(handle))
            .into_any_element()
    }

    pub(in crate::app) fn set_sidebar_top_nav_item_hidden(
        &mut self,
        item: SidebarTopNavItem,
        hidden: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.ui_state.sidebar.set_top_nav_item_hidden(item, hidden) {
            return;
        }
        if hidden {
            let active_tab = self.ui_state.workbench.active_tab.as_str();
            let hiding_active = matches!(
                (item, active_tab),
                (SidebarTopNavItem::ConfigCenter, "management")
                    | (SidebarTopNavItem::UsageStatistics, "usage")
                    | (SidebarTopNavItem::RepoHub, "forge")
                    | (SidebarTopNavItem::Workflows, "workflows")
            );
            if hiding_active {
                self.ui_state.workbench.active_tab = "agent".to_string();
                self.sync_agent_streaming_surface_visibility();
                self.sync_activity_rail_stage_auto_collapse(false);
                self.sync_bot_browser_surface_activity(cx);
            }
        }
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        cx.notify();
    }

    /// Automatically folds or restores the inner directory sidebar when
    /// navigating into or out of full-stage pages in `ActivityRail` mode.
    pub(in crate::app) fn sync_activity_rail_stage_auto_collapse(
        &mut self,
        entering_stage_page: bool,
    ) {
        if !self.ui_state.sidebar.layout_style.is_activity_rail()
            || !self.ui_state.sidebar.auto_collapse_on_stage_page
        {
            if !entering_stage_page {
                self.sidebar_auto_collapsed_for_stage = false;
            }
            return;
        }
        if entering_stage_page {
            if self.ui_state.workbench.sidebar_visible {
                self.sidebar_auto_collapsed_for_stage = true;
                self.ui_state.workbench.sidebar_visible = false;
                self.queue_ui_state();
            }
        } else if self.sidebar_auto_collapsed_for_stage {
            self.sidebar_auto_collapsed_for_stage = false;
            if !self.ui_state.workbench.sidebar_visible {
                self.ui_state.workbench.sidebar_visible = true;
                self.queue_ui_state();
            }
        }
    }

    pub(in crate::app) fn is_bot_sidebar_active(&self) -> bool {
        self.ui_state.bot_sidebar.enabled && self.bot_shell.bot_mode
    }

    pub(in crate::app) fn is_stage_page_open(&self) -> bool {
        matches!(
            self.ui_state.workbench.active_tab.as_str(),
            "management" | "usage" | "forge"
        ) || (self.ui_state.developer.workflows_beta
            && self.ui_state.workbench.active_tab == "workflows")
    }

    pub(in crate::app) fn is_bot_stage_open(&self) -> bool {
        self.is_bot_sidebar_active() && !self.is_stage_page_open()
    }

    /// Dismisses transient Bot main-stage surfaces when opening a full-stage
    /// page (`Config Center`, `Usage Statistics`, `Repo Hub`, `Workflows`)
    /// while preserving `bot_shell.bot_mode` so the left sidebar stays on Bots.
    pub(in crate::app) fn prepare_leave_bot_stage_for_page(
        &mut self,
        cx: &mut Context<Self>,
    ) -> bool {
        let left_bot_stage = self.is_bot_stage_open();
        if left_bot_stage {
            self.bot_shell.nsh_idle_review_open = false;
            self.pause_bot_canvases(cx);
            if let Some(host) = self.bot_shell.nsh_host.as_ref() {
                host.bridge
                    .dismiss_overlays(vibex_bot_ui::OverlayDismissScope::Main);
            }
        }
        left_bot_stage
    }

    /// Leaves any full-stage page and restores the Bot Space center stage
    /// without altering the remembered `Bots` sidebar domain.
    pub(in crate::app) fn return_to_bot_stage(&mut self, cx: &mut Context<Self>) -> bool {
        let left_stage_page = self.ui_state.workbench.active_tab != "agent";
        if left_stage_page {
            self.sync_current_navigation_entry();
            self.usage_session_filter = None;
            self.ui_state.workbench.active_tab = "agent".to_string();
            self.sync_agent_streaming_surface_visibility();
            self.queue_ui_state();
            self.push_current_navigation_entry();
        }
        self.sync_activity_rail_stage_auto_collapse(false);
        self.sync_bot_browser_surface_activity(cx);
        left_stage_page
    }

    pub(in crate::app) fn activate_projects_domain_from_rail(&mut self, cx: &mut Context<Self>) {
        let bot_mode = self.is_bot_sidebar_active();
        let already_projects = !bot_mode && self.ui_state.workbench.active_tab == "agent";
        if already_projects {
            self.sidebar_auto_collapsed_for_stage = false;
            self.toggle_sidebar(cx);
            return;
        }
        self.bot_shell.mode_manually_chosen = true;
        let primary_tab_changed = self.ui_state.workbench.active_tab != "agent";
        if primary_tab_changed {
            self.sync_current_navigation_entry();
            self.usage_session_filter = None;
            self.ui_state.workbench.active_tab = "agent".to_string();
            self.sync_agent_streaming_surface_visibility();
            self.queue_ui_state();
        }
        if bot_mode {
            self.exit_bot_mode(cx);
        }
        if primary_tab_changed {
            self.push_current_navigation_entry();
        }
        self.sync_activity_rail_stage_auto_collapse(false);
        cx.notify();
    }

    pub(in crate::app) fn activate_bots_domain_from_rail(&mut self, cx: &mut Context<Self>) {
        if !self.ui_state.bot_sidebar.enabled {
            return;
        }
        if self.is_bot_stage_open() {
            self.sidebar_auto_collapsed_for_stage = false;
            self.toggle_sidebar(cx);
            return;
        }
        self.bot_shell.mode_manually_chosen = true;
        self.sync_activity_rail_stage_auto_collapse(false);
        self.enter_bot_mode(cx);
    }

    /// Renders the dedicated 44 px far-left vertical Activity Rail when
    /// `SidebarLayoutStyle::ActivityRail` is active.
    pub(in crate::app) fn render_left_activity_rail(
        &mut self,
        _visibility: WorkbenchVisibility,
        sidebar_docked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = cx.theme().is_dark();
        let floating_sheets = self.is_floating_sheets_style();
        let has_wallpaper = self.has_effective_wallpaper(cx);
        let rail_bg = theme::left_activity_rail_surface(
            &self.ui_state.appearance,
            has_wallpaper,
            floating_sheets,
            is_dark,
        );
        let rail_border = theme::left_activity_rail_border_color(
            &self.ui_state.appearance,
            floating_sheets,
            is_dark,
        );
        let bot_enabled = self.ui_state.bot_sidebar.enabled;
        let bot_mode = bot_enabled && self.bot_shell.bot_mode;
        let active_tab = self.ui_state.workbench.active_tab.as_str();
        let management_selected = active_tab == "management";
        let usage_selected = active_tab == "usage";
        let forge_selected = active_tab == "forge";
        let workflows_selected =
            self.ui_state.developer.workflows_beta && active_tab == "workflows";
        let stage_page_selected =
            management_selected || usage_selected || forge_selected || workflows_selected;
        let projects_selected = !bot_mode && !stage_page_selected;
        let bots_selected = bot_mode && !stage_page_selected;
        let strings = self.strings();
        let btn_variant = sidebar_ghost_variant(cx);

        let visible_items = self.visible_sidebar_top_nav_items();
        let visible_count = visible_items.len();
        let is_default_order = self.ui_state.sidebar.is_top_nav_default();
        let show_new_session = visible_items.contains(&SidebarTopNavItem::NewSession);

        let new_label = if bot_mode {
            locale::text("New Bot", "新建 Bot", "新建 Bot")
        } else {
            strings.sidebar_new_session
        };

        let projects_tip = if projects_selected && sidebar_docked {
            locale::text(
                "Projects (click to collapse sidebar)",
                "项目（点击收起目录栏）",
                "專案（點擊收起目錄欄）",
            )
        } else {
            locale::text("Projects", "项目", "專案")
        };
        let projects_pillar = div()
            .id("activity-rail-projects-hover")
            .w_full()
            .flex()
            .justify_center()
            .on_hover(cx.listener(|this, hovered, window, cx| {
                motion::set_hover(
                    "activity-rail-icon:projects",
                    *hovered,
                    cx.reduce_motion(),
                    cx.entity_id(),
                );
                motion::notify_hover_icon_host(
                    window.window_handle().window_id(),
                    "activity-rail-icon:projects",
                    cx,
                );
                this.handle_sidebar_hover(SidebarHoverSource::RailProjects, *hovered, cx);
                cx.notify();
            }))
            .child(
                Button::new("activity-rail-projects")
                    .small()
                    .with_variant(btn_variant)
                    .compact()
                    .size(px(34.0))
                    .px_0()
                    .rounded(gpui_component::button::ButtonRounded::Size(px(9.0)))
                    .selected(projects_selected)
                    .tooltip(projects_tip)
                    .child(
                        crate::animated_icon::AnimatedIcon::for_hover_key(
                            crate::animated_icon::AnimatedIconKind::MessageSquare,
                            "activity-rail-icon:projects",
                        )
                        .size(px(17.0)),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.activate_projects_domain_from_rail(cx);
                    })),
            )
            .into_any_element();

        let bots_pillar = bot_enabled.then(|| {
            let bot_unread = self.ui_state.bot_sidebar.show_unread_badge
                && self
                    .bot_shell
                    .statuses
                    .iter()
                    .any(|status| status.unread_count > 0);
            let bots_tip = if bots_selected && sidebar_docked {
                locale::text(
                    "Bots (click to collapse sidebar)",
                    "Bots（点击收起目录栏）",
                    "Bots（點擊收起目錄欄）",
                )
            } else {
                "Bots"
            };
            div()
                .id("activity-rail-bots-hover")
                .w_full()
                .flex()
                .justify_center()
                .on_hover(cx.listener(|this, hovered, window, cx| {
                    motion::set_hover(
                        "activity-rail-icon:bots",
                        *hovered,
                        cx.reduce_motion(),
                        cx.entity_id(),
                    );
                    motion::notify_hover_icon_host(
                        window.window_handle().window_id(),
                        "activity-rail-icon:bots",
                        cx,
                    );
                    this.handle_sidebar_hover(SidebarHoverSource::RailBots, *hovered, cx);
                    cx.notify();
                }))
                .child(
                    div()
                        .relative()
                        .child(
                            Button::new("activity-rail-bots")
                                .small()
                                .with_variant(btn_variant)
                                .compact()
                                .size(px(34.0))
                                .px_0()
                                .rounded(gpui_component::button::ButtonRounded::Size(px(9.0)))
                                .selected(bots_selected)
                                .tooltip(bots_tip)
                                .child(
                                    crate::animated_icon::AnimatedIcon::for_hover_key(
                                        crate::animated_icon::AnimatedIconKind::BotCircleFill,
                                        "activity-rail-icon:bots",
                                    )
                                    .size(px(16.0)),
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.activate_bots_domain_from_rail(cx);
                                })),
                        )
                        .when(bot_unread, |this| {
                            this.child(
                                div()
                                    .absolute()
                                    .top(px(4.0))
                                    .right(px(4.0))
                                    .size(px(7.0))
                                    .rounded_full()
                                    .bg(cx.theme().primary),
                            )
                        }),
                )
                .into_any_element()
        });

        let mut top_stack = v_flex().w_full().items_center().gap(px(5.0));
        if show_new_session {
            top_stack = top_stack.child(crate::animated_icon::hover_icon_wrapper(
                "activity-rail-icon:new-session",
                cx.entity_id(),
                Button::new("activity-rail-new-session")
                    .small()
                    .with_variant(btn_variant)
                    .compact()
                    .size(px(34.0))
                    .px_0()
                    .rounded(gpui_component::button::ButtonRounded::Size(px(9.0)))
                    .tooltip(new_label)
                    .child(
                        crate::animated_icon::AnimatedIcon::for_hover_key(
                            crate::animated_icon::AnimatedIconKind::Plus,
                            "activity-rail-icon:new-session",
                        )
                        .size(px(17.0)),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.ui_state.bot_sidebar.enabled && this.bot_shell.bot_mode {
                            this.open_create_bot_for_sidebar_target(cx);
                        } else if let Some(target_rt) =
                            this.selected_sidebar_instance_tab_runtime_id()
                        {
                            this.open_new_session_on_runtime(target_rt, window, cx);
                        } else {
                            this.open_new_session(None, window, cx);
                        }
                    })),
            ));
        }

        match self.ui_state.workbench.sidebar_mode_tab_order {
            SidebarModeTabOrder::ProjectsFirst => {
                top_stack = top_stack.child(projects_pillar);
                if let Some(bots) = bots_pillar {
                    top_stack = top_stack.child(bots);
                }
            }
            SidebarModeTabOrder::BotsFirst => {
                if let Some(bots) = bots_pillar {
                    top_stack = top_stack.child(bots);
                }
                top_stack = top_stack.child(projects_pillar);
            }
        }

        let page_items: Vec<(usize, SidebarTopNavItem)> = visible_items
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, item)| *item != SidebarTopNavItem::NewSession)
            .collect();

        if !page_items.is_empty() {
            top_stack = top_stack.child(
                div()
                    .w(px(18.0))
                    .h(px(1.0))
                    .my(px(2.0))
                    .bg(cx.theme().border),
            );
        }

        for (visible_index, item) in page_items {
            let menu_entity = cx.weak_entity();
            let (btn_id, hover_key, label_str, selected, icon_el, badge_count, badge_color): (
                &'static str,
                &'static str,
                &'static str,
                bool,
                AnyElement,
                usize,
                Hsla,
            ) = match item {
                SidebarTopNavItem::ConfigCenter => {
                    let count = if self.agent_update_surfaces_enabled() {
                        self.agent_update.snapshot.actionable_count()
                    } else {
                        0
                    };
                    let hover_key = "activity-rail-icon:config-center";
                    (
                        "activity-rail-config-center",
                        hover_key,
                        strings.sidebar_providers,
                        management_selected,
                        crate::animated_icon::AnimatedIcon::for_hover_key(
                            crate::animated_icon::AnimatedIconKind::Extensions,
                            hover_key,
                        )
                        .size(px(17.0))
                        .into_any_element(),
                        count,
                        cx.theme().success,
                    )
                }
                SidebarTopNavItem::UsageStatistics => {
                    let hover_key = "activity-rail-icon:usage";
                    (
                        "activity-rail-usage",
                        hover_key,
                        locale::text("Usage Statistics", "用量统计", "用量統計"),
                        usage_selected,
                        crate::animated_icon::AnimatedIcon::for_hover_key(
                            crate::animated_icon::AnimatedIconKind::Speedometer,
                            hover_key,
                        )
                        .size(px(17.0))
                        .into_any_element(),
                        0,
                        cx.theme().primary,
                    )
                }
                SidebarTopNavItem::RepoHub => {
                    let hover_key = "activity-rail-icon:repo-hub";
                    (
                        "activity-rail-repo-hub",
                        hover_key,
                        locale::text("Repo Hub", "仓库中心", "倉庫中心"),
                        forge_selected,
                        crate::animated_icon::AnimatedIcon::for_hover_key(
                            crate::animated_icon::AnimatedIconKind::GitBranch,
                            hover_key,
                        )
                        .size(px(17.0))
                        .into_any_element(),
                        0,
                        cx.theme().primary,
                    )
                }
                SidebarTopNavItem::Workflows => {
                    let hover_key = "activity-rail-icon:workflows";
                    (
                        "activity-rail-workflows",
                        hover_key,
                        locale::text("Workflows", "工作流", "工作流"),
                        workflows_selected,
                        crate::animated_icon::AnimatedIcon::for_hover_key(
                            crate::animated_icon::AnimatedIconKind::Workflow,
                            hover_key,
                        )
                        .size(px(17.0))
                        .into_any_element(),
                        self.workflow_running_count,
                        cx.theme().primary,
                    )
                }
                SidebarTopNavItem::NewSession => continue,
            };

            let menu_label = SharedString::from(label_str);
            let btn = Button::new(btn_id)
                .small()
                .with_variant(btn_variant)
                .compact()
                .size(px(34.0))
                .px_0()
                .rounded(gpui_component::button::ButtonRounded::Size(px(9.0)))
                .selected(selected)
                .tooltip(label_str)
                .child(icon_el)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sync_activity_rail_stage_auto_collapse(true);
                    match item {
                        SidebarTopNavItem::ConfigCenter => this.open_management(cx),
                        SidebarTopNavItem::UsageStatistics => this.open_usage(None, cx),
                        SidebarTopNavItem::RepoHub => this.open_forge_hub(None, None, false, cx),
                        SidebarTopNavItem::Workflows => this.open_workflows(cx),
                        SidebarTopNavItem::NewSession => {}
                    }
                }));

            top_stack = top_stack.child(
                div()
                    .id(SharedString::from(format!("{btn_id}-slot")))
                    .relative()
                    .on_hover(motion::hover_listener(cx.entity_id(), hover_key))
                    .context_menu(move |menu, window, cx| {
                        Self::build_sidebar_top_nav_menu(
                            menu,
                            item,
                            menu_label.clone(),
                            visible_index,
                            visible_count,
                            is_default_order,
                            menu_entity.clone(),
                            window,
                            cx,
                        )
                    })
                    .child(btn)
                    .when(badge_count > 0, |this| {
                        this.child(
                            div()
                                .absolute()
                                .top(px(1.5))
                                .right(px(2.0))
                                .px(px(3.5))
                                .py(px(1.0))
                                .rounded_full()
                                .bg(badge_color)
                                .text_color(cx.theme().primary_foreground)
                                .text_size(px(9.0))
                                .line_height(gpui::relative(1.0))
                                .font_semibold()
                                .child(badge_count.min(99).to_string()),
                        )
                    }),
            );
        }

        let show_update_dot =
            self.update_surfaces_enabled() && self.update_snapshot.state.should_show_update_entry();

        let bottom_stack = v_flex().items_center().gap(px(5.0)).child(
            div()
                .relative()
                .child(crate::animated_icon::hover_icon_wrapper(
                    "activity-rail-icon:settings",
                    cx.entity_id(),
                    Button::new("activity-rail-settings")
                        .small()
                        .with_variant(btn_variant)
                        .compact()
                        .size(px(34.0))
                        .px_0()
                        .rounded(gpui_component::button::ButtonRounded::Size(px(9.0)))
                        .tooltip(strings.open_settings)
                        .child(
                            crate::animated_icon::AnimatedIcon::for_hover_key(
                                crate::animated_icon::AnimatedIconKind::Settings,
                                "activity-rail-icon:settings",
                            )
                            .size(px(17.0)),
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_settings(window, cx);
                        })),
                ))
                .when(show_update_dot, |this| {
                    this.child(
                        div()
                            .absolute()
                            .top(px(4.0))
                            .right(px(4.0))
                            .size(px(6.5))
                            .rounded_full()
                            .bg(cx.theme().primary),
                    )
                }),
        );

        let window_radii = gpui_component::window_corner_radii(window, cx);
        v_flex()
            .id("left-activity-rail")
            .w(px(LEFT_ACTIVITY_RAIL_WIDTH))
            .h_full()
            .flex_none()
            .items_center()
            .justify_between()
            .pt(px(TITLE_BAR_HEIGHT + 6.0))
            .pb(px(10.0))
            .rounded_tl(window_radii.top_left)
            .rounded_bl(window_radii.bottom_left)
            .bg(rail_bg)
            .border_r_1()
            .border_color(rail_border)
            .child(top_stack)
            .child(bottom_stack)
            .into_any_element()
    }

    /// Renders the compact horizontal icon dock at the top of the single-column
    /// sidebar when `SidebarLayoutStyle::CompactDock` is active.
    pub(in crate::app) fn render_compact_sidebar_top_dock(
        &mut self,
        bot_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let strings = self.strings();
        let is_dark = cx.theme().is_dark();
        let active_tab = self.ui_state.workbench.active_tab.as_str();
        let management_selected = active_tab == "management";
        let usage_selected = active_tab == "usage";
        let forge_selected = active_tab == "forge";
        let workflows_selected =
            self.ui_state.developer.workflows_beta && active_tab == "workflows";
        let btn_variant = sidebar_ghost_variant(cx);

        let visible_items = self.visible_sidebar_top_nav_items();
        let visible_count = visible_items.len();
        let is_default_order = self.ui_state.sidebar.is_top_nav_default();
        let track_bg = if self.ui_state.appearance.sidebar_frosted_glass {
            theme::sidebar_frosted_track_surface(is_dark)
        } else {
            cx.theme().secondary.opacity(0.68)
        };

        let mut dock_row = h_flex()
            .id("sidebar-compact-top-dock")
            .w_full()
            .items_center()
            .justify_around()
            .gap(px(2.0))
            .p(px(3.0))
            .rounded(px(9.0))
            .bg(track_bg);

        for (visible_index, item) in visible_items.iter().copied().enumerate() {
            let menu_entity = cx.weak_entity();
            let (btn_id, hover_key, label_str, selected, icon_kind, has_dot): (
                &'static str,
                &'static str,
                &'static str,
                bool,
                crate::animated_icon::AnimatedIconKind,
                bool,
            ) = match item {
                SidebarTopNavItem::NewSession => (
                    "compact-dock-new-session",
                    "compact-dock-icon:new-session",
                    if bot_mode {
                        locale::text("New Bot", "新建 Bot", "新建 Bot")
                    } else {
                        strings.sidebar_new_session
                    },
                    false,
                    crate::animated_icon::AnimatedIconKind::Plus,
                    false,
                ),
                SidebarTopNavItem::ConfigCenter => (
                    "compact-dock-config-center",
                    "compact-dock-icon:config-center",
                    strings.sidebar_providers,
                    management_selected,
                    crate::animated_icon::AnimatedIconKind::Extensions,
                    self.agent_update_surfaces_enabled()
                        && self.agent_update.snapshot.actionable_count() > 0,
                ),
                SidebarTopNavItem::UsageStatistics => (
                    "compact-dock-usage",
                    "compact-dock-icon:usage",
                    locale::text("Usage Statistics", "用量统计", "用量統計"),
                    usage_selected,
                    crate::animated_icon::AnimatedIconKind::Speedometer,
                    false,
                ),
                SidebarTopNavItem::RepoHub => (
                    "compact-dock-repo-hub",
                    "compact-dock-icon:repo-hub",
                    locale::text("Repo Hub", "仓库中心", "倉庫中心"),
                    forge_selected,
                    crate::animated_icon::AnimatedIconKind::GitBranch,
                    false,
                ),
                SidebarTopNavItem::Workflows => (
                    "compact-dock-workflows",
                    "compact-dock-icon:workflows",
                    locale::text("Workflows", "工作流", "工作流"),
                    workflows_selected,
                    crate::animated_icon::AnimatedIconKind::Workflow,
                    self.workflow_running_count > 0,
                ),
            };
            let icon_el = crate::animated_icon::AnimatedIcon::for_hover_key(icon_kind, hover_key)
                .size(px(15.5))
                .into_any_element();

            let menu_label = SharedString::from(label_str);
            let btn = Button::new(btn_id)
                .small()
                .with_variant(btn_variant)
                .compact()
                .h(px(28.0))
                .flex_1()
                .rounded(gpui_component::button::ButtonRounded::Size(px(7.0)))
                .selected(selected)
                .tooltip(label_str)
                .child(icon_el)
                .on_click(cx.listener(move |this, _, window, cx| match item {
                    SidebarTopNavItem::NewSession => {
                        if this.ui_state.bot_sidebar.enabled && this.bot_shell.bot_mode {
                            this.open_create_bot_for_sidebar_target(cx);
                        } else if let Some(target_rt) =
                            this.selected_sidebar_instance_tab_runtime_id()
                        {
                            this.open_new_session_on_runtime(target_rt, window, cx);
                        } else {
                            this.open_new_session(None, window, cx);
                        }
                    }
                    SidebarTopNavItem::ConfigCenter => this.open_management(cx),
                    SidebarTopNavItem::UsageStatistics => this.open_usage(None, cx),
                    SidebarTopNavItem::RepoHub => this.open_forge_hub(None, None, false, cx),
                    SidebarTopNavItem::Workflows => this.open_workflows(cx),
                }));

            dock_row = dock_row.child(
                div()
                    .id(SharedString::from(format!("{btn_id}-slot")))
                    .relative()
                    .flex_1()
                    .flex()
                    .on_hover(motion::hover_listener(cx.entity_id(), hover_key))
                    .context_menu(move |menu, window, cx| {
                        Self::build_sidebar_top_nav_menu(
                            menu,
                            item,
                            menu_label.clone(),
                            visible_index,
                            visible_count,
                            is_default_order,
                            menu_entity.clone(),
                            window,
                            cx,
                        )
                    })
                    .child(btn)
                    .when(has_dot, |this| {
                        this.child(
                            div()
                                .absolute()
                                .top(px(3.0))
                                .right(px(5.0))
                                .size(px(6.0))
                                .rounded_full()
                                .bg(cx.theme().success),
                        )
                    }),
            );
        }

        v_flex()
            .flex_none()
            .gap_1p5()
            .px_4()
            .pt_2()
            .child(self.render_sidebar_instance_switcher(window, cx))
            .when(!visible_items.is_empty(), |this| this.child(dock_row))
            .into_any_element()
    }

    // -----------------------------------------------------------------------
    // Unified Right Workbench (`RightWorkbenchStyle::UnifiedPanel`)
    // -----------------------------------------------------------------------

    pub(in crate::app) fn unified_right_panel_open(&self) -> bool {
        self.preview_panel_open() || self.right_rail_panel_open()
    }

    pub(in crate::app) fn ensure_unified_right_panel_open(&mut self, cx: &mut Context<Self>) {
        let changed = self.set_preview_visible_flag(true);
        if !self.last_visibility.preview_docked {
            self.preview_overlay_open = true;
            self.right_rail_overlay_open = false;
        }
        if changed {
            self.queue_ui_state();
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_unified_right_panel(&mut self, cx: &mut Context<Self>) {
        if self.unified_right_panel_open() {
            self.collapse_code_preview(cx);
            self.close_right_rail(cx);
            return;
        }
        self.sync_unified_right_workbench_snapshot(cx);
        self.ensure_unified_right_panel_open(cx);
    }

    pub(in crate::app) fn toggle_unified_pinned_file_tree(&mut self, cx: &mut Context<Self>) {
        self.ui_state.right_rail.unified_pin_file_tree =
            !self.ui_state.right_rail.unified_pin_file_tree;
        if self.ui_state.right_rail.unified_pin_file_tree {
            self.code_right_rail
                .update(cx, |rail, cx| rail.set_mode(RightRailMode::Files, cx));
        }
        self.sync_unified_right_workbench_snapshot(cx);
        self.queue_ui_state();
        cx.notify();
    }

    pub(crate) fn open_unified_right_rail_tool_tab(
        &mut self,
        tool_id: String,
        label: Option<String>,
        pane_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.sync_unified_right_workbench_snapshot(cx);
        self.ensure_unified_right_panel_open(cx);
        self.code_workbench.update(cx, |wb, cx| {
            wb.open_right_rail_tool_tab(tool_id, label, pane_id, cx);
        });
    }

    pub(in crate::app) fn activate_unified_right_rail_tool_from_menu(
        &mut self,
        tool_id: String,
        label: Option<String>,
        pane_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match tool_id.as_str() {
            "files" => {
                self.code_right_rail
                    .update(cx, |rail, cx| rail.set_mode(RightRailMode::Files, cx));
                self.open_unified_right_rail_tool_tab(tool_id, None, pane_id, cx);
            }
            "git" => {
                let _ = self.ensure_code_git_rail(window, cx);
                self.open_unified_right_rail_tool_tab(tool_id, None, pane_id, cx);
            }
            "child-agents" => {
                if self.child_agent_tabs.is_empty() {
                    let child_session_id = self.timeline.rows().into_iter().rev().find_map(|row| {
                        timeline_row_delegation(&row, &self.timeline.items)
                            .map(|delegation| delegation.child_session_id)
                    });
                    if let Some(child_session_id) = child_session_id {
                        self.child_agent_tabs.push(child_session_id.clone());
                        self.child_agent_active_tab = Some(child_session_id.clone());
                        self.ensure_child_agent_timeline(child_session_id, false, cx);
                    }
                }
                self.child_agent_panel_active = true;
                self.open_unified_right_rail_tool_tab(tool_id, None, pane_id, cx);
            }
            "computer" => {
                let target = self.selected_session_id.clone();
                self.dock_computer_panel(target, cx);
            }
            "phone" => {
                if let Some(device_id) = self.selected_session_phone_device_id() {
                    self.dock_phone_panel(device_id, cx);
                }
            }
            _ => {
                let plugin_key = self
                    .plugin_slots
                    .entries_for_slot(vibex_core::PluginSlotKind::RightRail)
                    .into_iter()
                    .map(|entry| entry.key)
                    .find(|key| key.persisted_id() == tool_id);
                if let Some(key) = plugin_key {
                    let resolved_title = self
                        .ensure_right_rail_plugin_mounted(&key, window, cx)
                        .or(label);
                    self.open_unified_right_rail_tool_tab(tool_id, resolved_title, pane_id, cx);
                    self.leave_management_for_plugin_slot(cx);
                }
            }
        }
    }

    fn ensure_code_git_rail(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<CodeRightRail> {
        if let Some(existing) = self.code_git_rail.as_ref() {
            existing.update(cx, |rail, cx| rail.set_mode(RightRailMode::Git, cx));
            return existing.clone();
        }
        let code_wb = self.code_workbench.clone();
        let rail = cx.new(|cx| {
            let mut r = CodeRightRail::new(code_wb, window, cx);
            r.set_mode(RightRailMode::Git, cx);
            r
        });
        self.code_git_rail = Some(rail.clone());
        rail
    }

    pub(crate) fn render_unified_right_rail_tool_tab(
        &mut self,
        tool_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match tool_id {
            "files" => {
                self.code_right_rail
                    .update(cx, |rail, cx| rail.set_mode(RightRailMode::Files, cx));
                self.code_right_rail
                    .clone()
                    .cached(StyleRefinement::default().size_full())
                    .into_any_element()
            }
            "git" => self
                .ensure_code_git_rail(window, cx)
                .cached(StyleRefinement::default().size_full())
                .into_any_element(),
            "child-agents" => {
                if self.child_agent_tabs.is_empty() {
                    let child_session_id = self.timeline.rows().into_iter().rev().find_map(|row| {
                        timeline_row_delegation(&row, &self.timeline.items)
                            .map(|delegation| delegation.child_session_id)
                    });
                    if let Some(child_session_id) = child_session_id {
                        self.child_agent_tabs.push(child_session_id.clone());
                        self.child_agent_active_tab = Some(child_session_id.clone());
                        self.ensure_child_agent_timeline(child_session_id, false, cx);
                    }
                }
                self.ensure_child_agent_rail_view(cx)
                    .cached(StyleRefinement::default().size_full())
                    .into_any_element()
            }
            "computer" => {
                if let Some(surface) = self.computer_panel_embedded.clone() {
                    surface
                        .cached(StyleRefinement::default().size_full())
                        .into_any_element()
                } else {
                    EmptyState::new()
                        .size_full()
                        .header(EmptyHeader::new().title(EmptyTitle::new().text_sm().child(
                            locale::text(
                                "Computer preview is inactive",
                                "当前未开启电脑控制预览",
                                "目前未開啟電腦控制預覽",
                            ),
                        )))
                        .into_any_element()
                }
            }
            "phone" => {
                if let Some(surface) = self.phone_panel.embedded.clone() {
                    surface
                        .cached(StyleRefinement::default().size_full())
                        .into_any_element()
                } else {
                    EmptyState::new()
                        .size_full()
                        .header(EmptyHeader::new().title(EmptyTitle::new().text_sm().child(
                            locale::text(
                                "Phone preview is inactive",
                                "当前未开启手机控制预览",
                                "目前未開啟手機控制預覽",
                            ),
                        )))
                        .into_any_element()
                }
            }
            _ => {
                let plugin_key = self
                    .plugin_slots
                    .entries_for_slot(vibex_core::PluginSlotKind::RightRail)
                    .into_iter()
                    .map(|entry| entry.key)
                    .find(|key| key.persisted_id() == tool_id);
                if let Some(key) = plugin_key {
                    let _ = self.ensure_right_rail_plugin_mounted(&key, window, cx);
                    if let Some(panel) = self.plugin_slots.render_right_rail_plugin_tab(&key, cx) {
                        return panel;
                    }
                }
                EmptyState::new()
                    .size_full()
                    .header(EmptyHeader::new().title(EmptyTitle::new().text_sm().child(
                        locale::text(
                            "Plugin panel is unavailable",
                            "插件面板暂不可用",
                            "外掛面板暫不可用",
                        ),
                    )))
                    .into_any_element()
            }
        }
    }

    pub(in crate::app) fn sync_unified_right_workbench_snapshot(&self, cx: &mut Context<Self>) {
        let enabled = self.is_unified_right_panel_style();
        let workspace_available = self.active_right_rail_workspace_id().is_some();
        let git_available = workspace_available && self.selected_session_supports_git();
        let pending_commit_count = self.git_pending_commit_count;
        let show_git_badge =
            self.ui_state.workbench.show_git_change_count && pending_commit_count > 0;
        let child_agents_available = !self.new_session_open
            && (has_managed_child_agent_delegations(&self.timeline.items)
                || !self.child_agent_tabs.is_empty());
        let side_chat_supported = !self.new_session_open && self.selected_session_id.is_some();
        let side_chat_available = side_chat_supported && workspace_available;
        let computer_available = !self.new_session_open && self.selected_session_has_computer();
        let phone_available =
            !self.new_session_open && self.selected_session_phone_device_id().is_some();
        let is_dark = cx.theme().mode.is_dark();

        let mut entries = Vec::new();
        if enabled {
            let plugin_entries: HashMap<
                crate::plugin_slots::PluginSlotKey,
                crate::plugin_slots::PluginSlotEntry,
            > = self
                .plugin_slots
                .entries_for_slot(vibex_core::PluginSlotKind::RightRail)
                .into_iter()
                .map(|entry| (entry.key.clone(), entry))
                .collect();

            let no_workspace_hint = locale::text("No workspace", "未连接工作区", "未連接工作區");
            let not_git_hint = locale::text("Not a Git repo", "非 Git 仓库", "非 Git 倉庫");

            for item in self.right_rail_activity_order() {
                let id = item.id();
                if self.ui_state.right_rail.activity_hidden.contains(&id) {
                    continue;
                }
                match item {
                    RightRailBarItem::Builtin(RightRailActivity::Editor) => continue,
                    RightRailBarItem::Builtin(RightRailActivity::Files) => {
                        entries.push(crate::code_workbench::UnifiedRightRailEntrySnapshot {
                            tool_id: "files".to_string(),
                            label: locale::text("Files", "文件", "檔案").to_string(),
                            plugin_name: None,
                            custom_icon: None,
                            icon_fingerprint: 0,
                            badge_count: None,
                            disabled_hint: (!workspace_available).then_some(no_workspace_hint),
                            enabled: workspace_available,
                        });
                    }
                    RightRailBarItem::Builtin(RightRailActivity::Git) => {
                        entries.push(crate::code_workbench::UnifiedRightRailEntrySnapshot {
                            tool_id: "git".to_string(),
                            label: "Git".to_string(),
                            plugin_name: None,
                            custom_icon: None,
                            icon_fingerprint: 0,
                            badge_count: (git_available && show_git_badge)
                                .then_some(pending_commit_count as usize),
                            disabled_hint: (!git_available).then_some(not_git_hint),
                            enabled: git_available,
                        });
                    }
                    RightRailBarItem::Builtin(RightRailActivity::ChildAgents)
                        if child_agents_available =>
                    {
                        entries.push(crate::code_workbench::UnifiedRightRailEntrySnapshot {
                            tool_id: "child-agents".to_string(),
                            label: locale::text(
                                "Subagent timelines",
                                "子 Agent 时间线",
                                "子 Agent 時間線",
                            )
                            .to_string(),
                            plugin_name: None,
                            custom_icon: None,
                            icon_fingerprint: 0,
                            badge_count: None,
                            disabled_hint: None,
                            enabled: true,
                        });
                    }
                    RightRailBarItem::Builtin(RightRailActivity::SideChat)
                        if side_chat_supported =>
                    {
                        entries.push(crate::code_workbench::UnifiedRightRailEntrySnapshot {
                            tool_id: "side-chat".to_string(),
                            label: locale::text("Side Chat", "侧聊", "側聊").to_string(),
                            plugin_name: None,
                            custom_icon: None,
                            icon_fingerprint: 0,
                            badge_count: None,
                            disabled_hint: (!workspace_available).then_some(no_workspace_hint),
                            enabled: side_chat_available,
                        });
                    }
                    RightRailBarItem::Builtin(RightRailActivity::Computer)
                        if computer_available =>
                    {
                        entries.push(crate::code_workbench::UnifiedRightRailEntrySnapshot {
                            tool_id: "computer".to_string(),
                            label: locale::text("Computer preview", "电脑控制预览", "電腦控制預覽")
                                .to_string(),
                            plugin_name: None,
                            custom_icon: None,
                            icon_fingerprint: 0,
                            badge_count: None,
                            disabled_hint: None,
                            enabled: true,
                        });
                    }
                    RightRailBarItem::Builtin(RightRailActivity::Phone) if phone_available => {
                        entries.push(crate::code_workbench::UnifiedRightRailEntrySnapshot {
                            tool_id: "phone".to_string(),
                            label: locale::text("Phone preview", "手机控制预览", "手機控制預覽")
                                .to_string(),
                            plugin_name: None,
                            custom_icon: None,
                            icon_fingerprint: 0,
                            badge_count: None,
                            disabled_hint: None,
                            enabled: true,
                        });
                    }
                    RightRailBarItem::Plugin(key) => {
                        let Some(entry) = plugin_entries.get(&key) else {
                            continue;
                        };
                        let custom_icon = self.plugin_slots.icon_for_slot(&entry.key, is_dark);
                        let icon_fingerprint =
                            crate::plugin_slots::plugin_slot_icon_fingerprint(&custom_icon);
                        entries.push(crate::code_workbench::UnifiedRightRailEntrySnapshot {
                            tool_id: entry.key.persisted_id(),
                            label: entry.view_title.clone(),
                            plugin_name: Some(entry.plugin_name.clone()),
                            custom_icon,
                            icon_fingerprint,
                            badge_count: None,
                            disabled_hint: None,
                            enabled: true,
                        });
                    }
                    _ => {}
                }
            }
        }

        let next = crate::code_workbench::UnifiedRightWorkbenchSnapshot {
            enabled,
            pin_file_tree: self.ui_state.right_rail.unified_pin_file_tree && workspace_available,
            entries,
        };
        let changed = {
            let mut current = self.unified_right_workbench_snapshot.borrow_mut();
            if *current == next {
                false
            } else {
                *current = next;
                true
            }
        };
        if changed {
            let code_wb = self.code_workbench.clone();
            cx.defer(move |cx| {
                code_wb.update(cx, |wb, cx| {
                    wb.on_unified_right_workbench_updated(cx);
                });
            });
        }
    }

    /// Renders the unified rail-less right workbench Sheet using `CodeWorkbench`
    /// directly (with its folder-style on-demand tab bar and initial vertical
    /// entry list, plus an optional pinned workspace file-tree split).
    pub(in crate::app) fn render_unified_right_panel(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let workspace_available = self.active_right_rail_workspace_id().is_some();
        let pin_file_tree = self.ui_state.right_rail.unified_pin_file_tree && workspace_available;
        let main_pane = self
            .code_workbench
            .clone()
            .cached(StyleRefinement::default().size_full())
            .into_any_element();

        let floating_sheets = self.is_floating_sheets_style();
        if pin_file_tree {
            self.code_right_rail
                .update(cx, |rail, cx| rail.set_mode(RightRailMode::Files, cx));
            h_flex()
                .id("unified-right-workbench")
                .size_full()
                .min_w_0()
                .min_h_0()
                .when(!floating_sheets, |this| this.bg(cx.theme().background))
                .child(
                    div()
                        .w(px(UNIFIED_PINNED_FILE_TREE_WIDTH))
                        .h_full()
                        .flex_none()
                        .border_r_1()
                        .border_color(cx.theme().border)
                        .child(
                            self.code_right_rail
                                .clone()
                                .cached(StyleRefinement::default().size_full()),
                        ),
                )
                .child(div().flex_1().min_w_0().min_h_0().h_full().child(main_pane))
                .into_any_element()
        } else {
            div()
                .id("unified-right-workbench")
                .size_full()
                .min_w_0()
                .min_h_0()
                .when(!floating_sheets, |this| this.bg(cx.theme().background))
                .child(main_pane)
                .into_any_element()
        }
    }

    // -----------------------------------------------------------------------
    // Layout Settings Snapshot & Right-Workbench Tool Ordering Mutations
    // -----------------------------------------------------------------------

    pub(in crate::app) fn build_layout_settings_snapshot(
        &self,
    ) -> vibex_settings_ui::bridge::LayoutSettingsSnapshot {
        let plugin_entries: HashMap<
            crate::plugin_slots::PluginSlotKey,
            crate::plugin_slots::PluginSlotEntry,
        > = self
            .plugin_slots
            .entries_for_slot(vibex_core::PluginSlotKind::RightRail)
            .into_iter()
            .map(|entry| (entry.key.clone(), entry))
            .collect();

        let right_tools = self
            .right_rail_activity_order()
            .into_iter()
            .filter_map(|item| {
                let id = item.id();
                let visible = !self.ui_state.right_rail.activity_hidden.contains(&id);
                match item {
                    RightRailBarItem::Builtin(activity) => {
                        let label = match activity {
                            RightRailActivity::Editor => locale::text("Editor", "编辑器", "編輯器"),
                            RightRailActivity::Files => locale::text("Files", "文件树", "檔案樹"),
                            RightRailActivity::Git => "Git",
                            RightRailActivity::ChildAgents => locale::text(
                                "Subagent timelines",
                                "子 Agent 时间线",
                                "子 Agent 時間線",
                            ),
                            RightRailActivity::SideChat => {
                                locale::text("Side Chat", "侧聊", "側聊")
                            }
                            RightRailActivity::Computer => {
                                locale::text("Computer preview", "电脑操作预览", "電腦操作預覽")
                            }
                            RightRailActivity::Phone => {
                                locale::text("Phone preview", "手机控制预览", "手機控制預覽")
                            }
                        };
                        Some(vibex_settings_ui::bridge::RightWorkbenchToolRowSnapshot {
                            id,
                            label: label.to_string(),
                            plugin_name: None,
                            visible,
                        })
                    }
                    RightRailBarItem::Plugin(key) => {
                        let entry = plugin_entries.get(&key)?;
                        Some(vibex_settings_ui::bridge::RightWorkbenchToolRowSnapshot {
                            id,
                            label: entry.view_title.clone(),
                            plugin_name: Some(entry.plugin_name.clone()),
                            visible,
                        })
                    }
                }
            })
            .collect();

        let right_tools_customized = !self.ui_state.right_rail.activity_order.is_empty()
            || !self.ui_state.right_rail.activity_hidden.is_empty();

        vibex_settings_ui::bridge::LayoutSettingsSnapshot {
            sidebar_layout_style: self.ui_state.sidebar.layout_style,
            multi_instance_layout: self.ui_state.sidebar.multi_instance_layout,
            paired_instance_count: self.runtime_registry.runtimes.len(),
            top_nav_order: SidebarTopNavItem::normalize_order(&self.ui_state.sidebar.top_nav_order),
            top_nav_hidden: self.ui_state.sidebar.top_nav_hidden.clone(),
            top_nav_customized: !self.ui_state.sidebar.is_top_nav_default(),
            hover_peek_enabled: self.ui_state.sidebar.hover_peek_enabled,
            auto_follow_active_session: self.ui_state.sidebar.auto_follow_active_session,
            show_session_activity_time: self.ui_state.sidebar.show_session_activity_time,
            auto_collapse_on_stage_page: self.ui_state.sidebar.auto_collapse_on_stage_page,
            right_workbench_style: self.ui_state.right_rail.style,
            right_panel_split_policy: self.ui_state.right_rail.split_policy,
            right_unified_pin_file_tree: self.ui_state.right_rail.unified_pin_file_tree,
            right_tools,
            right_tools_customized,
        }
    }

    pub(in crate::app) fn move_sidebar_top_nav_item_in_full_order(
        &mut self,
        item: SidebarTopNavItem,
        move_up: bool,
        cx: &mut Context<Self>,
    ) {
        let workflows_enabled = self.ui_state.developer.workflows_beta;
        if item == SidebarTopNavItem::Workflows && !workflows_enabled {
            return;
        }
        let mut order = SidebarTopNavItem::normalize_order(&self.ui_state.sidebar.top_nav_order);
        let is_eligible = |candidate: SidebarTopNavItem| {
            candidate != SidebarTopNavItem::Workflows || workflows_enabled
        };
        let Some(idx) = order.iter().position(|&candidate| candidate == item) else {
            return;
        };
        let target_idx = if move_up {
            order[..idx].iter().rposition(|&c| is_eligible(c))
        } else {
            order[idx + 1..]
                .iter()
                .position(|&c| is_eligible(c))
                .map(|offset| idx + 1 + offset)
        };
        let Some(target_idx) = target_idx else {
            return;
        };
        order.swap(idx, target_idx);
        self.ui_state.sidebar.top_nav_order = if SidebarTopNavItem::is_default_order(&order) {
            Vec::new()
        } else {
            order
        };
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        cx.notify();
    }

    pub(in crate::app) fn move_right_workbench_tool(
        &mut self,
        id: &str,
        move_up: bool,
        cx: &mut Context<Self>,
    ) {
        let current_order = self.right_rail_activity_order();
        let Some(idx) = current_order.iter().position(|item| item.id() == id) else {
            return;
        };
        let target_idx = if move_up {
            if idx == 0 {
                return;
            }
            idx - 1
        } else {
            if idx + 1 >= current_order.len() {
                return;
            }
            idx + 1
        };
        let position = if move_up {
            RightRailActivityDropPosition::Before
        } else {
            RightRailActivityDropPosition::After
        };
        let next = reordered_right_rail_bar_ids(
            &self.ui_state.right_rail.activity_order,
            &current_order,
            &current_order[idx],
            &current_order[target_idx],
            position,
        );
        if self.ui_state.right_rail.activity_order != next {
            self.ui_state.right_rail.activity_order = next;
            self.sync_unified_right_workbench_snapshot(cx);
            self.queue_ui_state();
            cx.notify();
        }
    }

    pub(in crate::app) fn set_right_workbench_tool_visible(
        &mut self,
        id: String,
        visible: bool,
        cx: &mut Context<Self>,
    ) {
        let changed = if visible {
            self.ui_state.right_rail.activity_hidden.remove(&id)
        } else {
            self.ui_state.right_rail.activity_hidden.insert(id)
        };
        if changed {
            self.sync_unified_right_workbench_snapshot(cx);
            self.queue_ui_state();
            cx.notify();
        }
    }

    pub(in crate::app) fn reset_right_workbench_tools(&mut self, cx: &mut Context<Self>) {
        if self.ui_state.right_rail.activity_order.is_empty()
            && self.ui_state.right_rail.activity_hidden.is_empty()
        {
            return;
        }
        self.ui_state.right_rail.activity_order.clear();
        self.ui_state.right_rail.activity_hidden.clear();
        self.sync_unified_right_workbench_snapshot(cx);
        self.queue_ui_state();
        cx.notify();
    }
}
